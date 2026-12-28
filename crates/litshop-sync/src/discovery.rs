//! Authenticated recovery discovery over WebDAV Depth:1. PROPFIND is only
//! an untrusted hint for opaque unit IDs, not a library index or authority.
//! Every accepted entry is independently fetched and authenticated.
use super::*;
use std::collections::BTreeMap;

const MAX_DISCOVERY_XML: usize = 16 * 1024 * 1024;
const MAX_DISCOVERY_MANIFESTS: usize = 128 * 1024 * 1024;
const MAX_DISCOVERY_UNITS: usize = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteUnitError {
    /// None for a malformed/foreign listing entry that was never followed.
    pub unit_id: Option<String>,
    pub reason: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteUnitDiscovery {
    /// Each manifest was independently authenticated against that unit's
    /// DIRHEAD. These are not an atomic all-library snapshot.
    pub units: Vec<DirectoryManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_control: Option<DirectoryManifest>,
    /// Listed unit directory without a published directory HEAD (may contain
    /// an unpublished upload or only a legacy complete archive).
    pub unpublished: Vec<String>,
    /// A malformed listing, unavailable unit, invalid authentication, or
    /// resource bound failure. Do not describe discovery as complete when
    /// errors are present. Explicit per-ID recovery is still possible.
    pub errors: Vec<RemoteUnitError>,
}

fn direct_member_name(collection: &Url, href: &str) -> Result<Option<String>> {
    let href = href.trim();
    ensure!(
        !href.is_empty()
            && href.len() <= MAX_PATH_BYTES_LOCAL
            && !href.chars().any(|c| c.is_control() || c == '\\'),
        "invalid DAV href length or characters"
    );
    // Reject dot traversal even when URL normalization would keep the final
    // path under our collection. The only accepted target is a direct child.
    for raw in href.split('/') {
        let lower = raw.to_ascii_lowercase();
        ensure!(
            !matches!(
                lower.as_str(),
                "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e."
            ),
            "DAV href contains dot traversal"
        );
    }
    let target = collection.join(href).context("invalid DAV href")?;
    ensure!(
        target.scheme() == collection.scheme()
            && target.host_str() == collection.host_str()
            && target.port_or_known_default() == collection.port_or_known_default()
            && target.username().is_empty()
            && target.password().is_none()
            && target.query().is_none()
            && target.fragment().is_none(),
        "foreign or noncanonical DAV href"
    );
    let prefix = collection
        .path()
        .strip_suffix('/')
        .unwrap_or(collection.path());
    let path = target.path().strip_suffix('/').unwrap_or(target.path());
    if path == prefix {
        return Ok(None);
    }
    let prefix = format!("{prefix}/");
    let id = path
        .strip_prefix(&prefix)
        .context("DAV href outside unit collection")?;
    let lower = id.to_ascii_lowercase();
    ensure!(
        !id.is_empty() && !id.contains('/')
            && !lower.contains("%2f") && !lower.contains("%5c"),
        "DAV href is not a direct unambiguous collection member"
    );
    Ok(Some(id.to_owned()))
}

fn direct_unit_id(collection: &Url, href: &str) -> Result<Option<String>> {
    let id = direct_member_name(collection, href)?;
    if let Some(id) = &id {
        validate_unit(id).context("DAV href is not a direct opaque unit ID")?;
    }
    Ok(id)
}
const MAX_PATH_BYTES_LOCAL: usize = 4096;

/// A successful HTTP 207 envelope says nothing about individual response or
/// property status codes. In particular, a forbidden resourcetype is often
/// returned as an empty element inside a 403 propstat. That is not evidence
/// that the resource is an ordinary file.
fn status_code(node: roxmltree::Node<'_, '_>) -> Result<u16> {
    ensure!(
        !node.children().any(|x| x.is_element()),
        "DAV status is not plain text"
    );
    let text: String = node.children()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect();
    let mut fields = text.split_ascii_whitespace();
    let protocol = fields.next().unwrap_or("");
    let code = fields.next().unwrap_or("");
    ensure!(
        protocol.strip_prefix("HTTP/").is_some_and(|version| {
            !version.is_empty() && version.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        }) && code.len() == 3
            && code.bytes().all(|c| c.is_ascii_digit()),
        "malformed DAV status line"
    );
    let code: u16 = code.parse()?;
    ensure!((100..=599).contains(&code), "invalid DAV status code");
    Ok(code)
}

fn listed_collection(response: roxmltree::Node<'_, '_>) -> Result<bool> {
    let statuses: Vec<_> = response
        .children()
        .filter(|n| n.has_tag_name(("DAV:", "status")))
        .collect();
    let propstats: Vec<_> = response
        .children()
        .filter(|n| n.has_tag_name(("DAV:", "propstat")))
        .collect();
    if !statuses.is_empty() {
        ensure!(
            statuses.len() == 1 && propstats.is_empty(),
            "ambiguous DAV response status"
        );
        let code = status_code(statuses[0])?;
        ensure!((200..300).contains(&code), "DAV resource status {code}");
        bail!("DAV response lacks successful resourcetype property");
    }
    let mut result = None;
    for propstat in propstats {
        let statuses: Vec<_> = propstat
            .children()
            .filter(|n| n.has_tag_name(("DAV:", "status")))
            .collect();
        let props: Vec<_> = propstat
            .children()
            .filter(|n| n.has_tag_name(("DAV:", "prop")))
            .collect();
        ensure!(
            statuses.len() == 1 && props.len() == 1,
            "ambiguous or missing DAV propstat status/property"
        );
        let code = status_code(statuses[0])?;
        // We requested resourcetype only. A per-property failure means
        // this listing is not sufficient evidence of complete recovery.
        ensure!((200..300).contains(&code), "DAV property status {code}");
        for ty in props[0]
            .children()
            .filter(|n| n.has_tag_name(("DAV:", "resourcetype")))
        {
            ensure!(result.is_none(), "duplicate DAV resourcetype property");
            ensure!(
                ty.children().filter(|n| n.is_text()).filter_map(|n| n.text())
                    .all(|t| t.trim().is_empty()),
                "DAV resourcetype contains unexpected text"
            );
            let elements: Vec<_> = ty.children().filter(|n| n.is_element()).collect();
            let collections: Vec<_> = elements
                .iter()
                .filter(|n| n.has_tag_name(("DAV:", "collection")))
                .collect();
            ensure!(collections.len() <= 1, "duplicate DAV collection type");
            if let Some(collection) = collections.first() {
                ensure!(
                    collection.children().all(|n| {
                        !n.is_element() && (!n.is_text() || n.text().is_some_and(|t| t.trim().is_empty()))
                    }),
                    "malformed DAV collection type"
                );
                result = Some(true);
            } else {
                // A successful, empty resourcetype positively identifies a
                // regular resource. Unknown extended types alone are not
                // safe evidence for silently excluding a literature unit.
                ensure!(elements.is_empty(), "unrecognized DAV resourcetype");
                result = Some(false);
            }
        }
    }
    result.context("DAV response lacks successful resourcetype property")
}

fn listed_ids(collection: &Url, xml: &[u8]) -> Result<(Vec<String>, Vec<RemoteUnitError>)> {
    let xml = std::str::from_utf8(xml).context("DAV multistatus is not UTF-8")?;
    let document = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 1_000_000,
        },
    )
    .context("invalid DAV multistatus XML")?;
    let root = document.root_element();
    ensure!(
        root.has_tag_name(("DAV:", "multistatus")),
        "unexpected PROPFIND response root"
    );
    let mut ids = BTreeMap::<String, bool>::new();
    let mut seen_collection = false;
    let mut errors = vec![];
    let mut count = 0usize;
    for response in root
        .children()
        .filter(|x| x.has_tag_name(("DAV:", "response")))
    {
        count += 1;
        ensure!(
            count <= MAX_DISCOVERY_UNITS + 1,
            "DAV listing exceeds discovery entry limit"
        );
        let hrefs = response
            .children()
            .filter(|x| x.has_tag_name(("DAV:", "href")))
            .collect::<Vec<_>>();
        if hrefs.len() != 1 {
            errors.push(RemoteUnitError {
                unit_id: None,
                reason: "DAV listing response missing unique href".into(),
            });
            continue;
        }
        let href = hrefs[0];
        if href.children().any(|x| x.is_element()) {
            errors.push(RemoteUnitError {
                unit_id: None,
                reason: "DAV href is not plain text".into(),
            });
            continue;
        }
        let raw: String = href.children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect();
        let resource_type = listed_collection(response);
        // Non-unit ordinary files are permitted to have normal filenames
        // (e.g. README.txt). Only an explicit successful non-collection type
        // gets the weaker direct-member check, and its href is never fetched.
        let direct = if matches!(&resource_type, Ok(false)) {
            direct_member_name(collection, &raw)
        } else {
            direct_unit_id(collection, &raw)
        };
        let id = match direct {
            Ok(id) => id,
            Err(e) => {
                errors.push(RemoteUnitError {
                    unit_id: None,
                    reason: match resource_type {
                        Err(type_error) => format!("{e}; {type_error}"),
                        Ok(_) => e.to_string(),
                    },
                });
                continue;
            }
        };
        if id.is_none() {
            seen_collection = true;
        }
        match resource_type {
            Ok(is_collection) => {
                if let Some(id) = id {
                    if !is_collection && validate_unit(&id).is_err() {
                        continue;
                    }
                    if let Some(prior) = ids.insert(id.clone(), is_collection) {
                        if prior != is_collection {
                            // Preserve contradictory evidence as an error.
                            // The final quarantine excludes this ID from
                            // discovery even if another row was successful.
                            ids.insert(id.clone(), prior || is_collection);
                            errors.push(RemoteUnitError {
                                unit_id: Some(id),
                                reason: "DAV responses disagree on resource type".into(),
                            });
                        }
                    }
                } else if !is_collection {
                    errors.push(RemoteUnitError {
                        unit_id: None,
                        reason: "DAV units collection is not a collection".into(),
                    });
                }
            }
            Err(e) => errors.push(RemoteUnitError {
                unit_id: id,
                reason: e.to_string(),
            }),
        }
    }
    if !seen_collection {
        errors.push(RemoteUnitError {
            unit_id: None,
            reason: "DAV listing lacks the requested units collection".into(),
        });
    }
    // A provider may repeat the same canonical href with an ambiguous or
    // failed response. A successful duplicate must not override a denial
    // or conflicting type, regardless of row order. Explicit partial
    // recovery is limited to independently unambiguous members.
    for error in &errors {
        if let Some(id) = &error.unit_id { ids.remove(id); }
    }
    Ok((
        ids.into_iter()
            .filter_map(|(id, is_collection)| is_collection.then_some(id))
            .collect(),
        errors,
    ))
}

impl DavClient {
    /// Discover published literature units using standard read-only PROPFIND.
    /// Listing hrefs are untrusted; no href is followed. Only direct opaque
    /// IDs in the configured collection are queried, then each directory
    /// HEAD and revision manifest is independently AEAD authenticated.
    /// The result is not a single atomic library-wide commit; another
    /// device may advance one unit during the scan. Use expected plan IDs
    /// on subsequent writes, and download against committed history when
    /// exact snapshot revision is required.
    pub fn list_remote_units(&self, key: &dyn WireKey) -> Result<RemoteUnitDiscovery> {
        self.ensure_wire_key(key)?;
        let mut collection = self.url(&["units"])?;
        collection
            .path_segments_mut()
            .map_err(|_| anyhow!("invalid collection URL"))?
            .push("");
        let body = r#"<?xml version="1.0" encoding="utf-8"?>
<D:propfind xmlns:D="DAV:"><D:prop><D:resourcetype/></D:prop></D:propfind>"#;
        let response = self
            .request(Method::from_bytes(b"PROPFIND")?, &["units", ""])?
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body)
            .send()?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(RemoteUnitDiscovery::default());
        }
        ensure!(
            response.status() == StatusCode::MULTI_STATUS,
            "PROPFIND discovery failed with {}",
            response.status()
        );
        let xml = read_bounded(response, MAX_DISCOVERY_XML)?;
        let (ids, errors) = listed_ids(&collection, &xml)?;
        let mut result = RemoteUnitDiscovery {
            errors,
            ..RemoteUnitDiscovery::default()
        };
        let mut bytes = 0usize;
        for id in ids {
            match self.read_remote_unit_manifest(&id, key) {
                Ok(Some(manifest)) => {
                    let estimate = serde_json::to_vec(&manifest)?.len();
                    if bytes.saturating_add(estimate) > MAX_DISCOVERY_MANIFESTS {
                        result.errors.push(RemoteUnitError{
                            unit_id:Some(id),reason:"discovery manifest memory budget exceeded; recover this ID separately".into(),
                        });
                    } else {
                        bytes += estimate;
                        if manifest.unit_id == ORGANIZATION_CONTROL_UNIT_ID {
                            result.organization_control = Some(manifest);
                        } else {
                            result.units.push(manifest);
                        }
                    }
                }
                Ok(None) => result.unpublished.push(id),
                Err(e) => result.errors.push(RemoteUnitError {
                    unit_id: Some(id),
                    reason: e.to_string(),
                }),
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_direct_collection_href_validation() {
        let base = Url::parse("https://example.test/dav/units/").unwrap();
        assert_eq!(
            direct_unit_id(&base, "/dav/units/alpha/")
                .unwrap()
                .as_deref(),
            Some("alpha")
        );
        assert_eq!(
            direct_unit_id(&base, "alpha").unwrap().as_deref(),
            Some("alpha")
        );
        assert_eq!(direct_unit_id(&base, "/dav/units/").unwrap(), None);
        for href in [
            "https://evil.test/dav/units/alpha/",
            "//evil.test/unit/",
            "/dav/units/../other/",
            "/dav/units/a/b/",
            "/dav/units/%2e%2e/",
            "/dav/units/a%2Fb/",
            "/dav/units/alpha?x=1",
            "/dav/units/alpha#x",
        ] {
            assert!(direct_unit_id(&base, href).is_err(), "{href}");
        }
        let source=br#"<D:multistatus xmlns:D="DAV:">
          <D:response><D:href>/dav/units/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/alpha/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/alpha</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>https://evil.test/dav/units/x/</D:href></D:response>
        </D:multistatus>"#;
        let (ids, errors) = listed_ids(&base, source).unwrap();
        assert_eq!(ids, vec!["alpha"]);
        assert_eq!(errors.len(), 1);
        assert!(listed_ids(&base,br#"<!DOCTYPE D [<!ENTITY a SYSTEM "file:///tmp/secret">]><D:multistatus xmlns:D="DAV:">&a;</D:multistatus>"#).is_err());
    }
    #[test]
    fn duplicate_denial_is_quarantined_regardless_of_row_order() {
        let base = Url::parse("https://example.test/dav/units/").unwrap();
        let root = r#"<D:response><D:href>/dav/units/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"#;
        let ok = r#"<D:response><D:href>/dav/units/alpha/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"#;
        let denied = r#"<D:response><D:href>/dav/units/alpha</D:href><D:status>HTTP/1.1 403 Forbidden</D:status></D:response>"#;
        for pair in [[ok, denied], [denied, ok]] {
            let xml = format!(r#"<D:multistatus xmlns:D="DAV:">{root}{}{}</D:multistatus>"#, pair[0], pair[1]);
            let (ids, errors) = listed_ids(&base, xml.as_bytes()).unwrap();
            assert!(ids.is_empty());
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].unit_id.as_deref(), Some("alpha"));
        }
    }
    #[test]
    fn propfind_requires_successful_unambiguous_resource_type() {
        let base = Url::parse("https://example.test/dav/units/").unwrap();
        let source = br#"<D:multistatus xmlns:D="DAV:" xmlns:X="urn:test">
          <D:response><D:href>/dav/units/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/good/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/><X:type/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/ordinary</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/README.txt</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/%E6%96%87%E4%BB%B6.txt</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/denied/</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 403 Forbidden</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/failed/</D:href><D:status>HTTP/1.1 424 Failed Dependency</D:status></D:response>
          <D:response><D:href>/dav/units/no-status/</D:href><D:propstat><D:prop><D:resourcetype/></D:prop></D:propstat></D:response>
          <D:response><D:href>/dav/units/mixed/</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 403 Forbidden</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/contradiction/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/contradiction/</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/nested/</D:href><D:propstat><D:prop><X:other><D:resourcetype><D:collection/></D:resourcetype></X:other></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
          <D:response><D:href>/dav/units/unknown/</D:href><D:propstat><D:prop><D:resourcetype><X:type/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
        </D:multistatus>"#;
        let (ids, errors) = listed_ids(&base, source).unwrap();
        assert_eq!(ids, vec!["good"]);
        let error_ids: Vec<_> = errors.iter().map(|e| e.unit_id.as_deref()).collect();
        assert_eq!(error_ids, vec![
            Some("denied"), Some("failed"), Some("no-status"),
            Some("mixed"), Some("contradiction"), Some("nested"), Some("unknown"),
        ]);
        assert!(errors[0].reason.contains("403"));
        assert!(errors[1].reason.contains("424"));
        let ordinary_invalid_path = br#"<D:multistatus xmlns:D="DAV:"><D:response><D:href>/dav/units/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response><D:response><D:href>/dav/units/a%2Fb.txt</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#;
        let (ids, errors) = listed_ids(&base, ordinary_invalid_path).unwrap();
        assert!(ids.is_empty() && errors.len() == 1 && errors[0].unit_id.is_none());
        let root_denied = br#"<D:multistatus xmlns:D="DAV:"><D:response><D:href>/dav/units/</D:href><D:status>HTTP/1.1 403 Forbidden</D:status></D:response></D:multistatus>"#;
        let (ids, errors) = listed_ids(&base, root_denied).unwrap();
        assert!(ids.is_empty() && errors.len() == 1 && errors[0].unit_id.is_none());
        assert!(errors[0].reason.contains("403"));
        let root_missing = br#"<D:multistatus xmlns:D="DAV:"/>"#;
        let (ids, errors) = listed_ids(&base, root_missing).unwrap();
        assert!(ids.is_empty() && errors.len() == 1 && errors[0].unit_id.is_none());
    }

}
