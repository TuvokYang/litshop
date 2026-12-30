//! Citation-only native literature handler. Authorization remains in the
//! existing literature lease; all projections come from its exact manifest
//! witnesses. No raw notes, abstract, local paths, credentials, account data,
//! provider lookup, filesystem writing or arbitrary CSL style input.
use crate::{scope::EffectiveScope, tool_runtime::ToolId};
use anyhow::{ensure, Context, Result};
use litshop_citations::{
    export_projected_bibliography, render_projected, unit_to_csl, BibliographyFormat,
    CitationRequest, API_VERSION,
};
use litshop_core::{LibraryReader, UnitManifest};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use url::{Host, Url};

const MAX_PROJECTION: usize = 48 * 1024;
const MAX_INPUT: usize = 256 * 1024;
const MAX_OUTPUT: usize = 256 * 1024;

// Explicit bibliography metadata fields, not open-ended source CSL/extra.
// Author/editor names and dates use separate nested structural allowlists.
const SCALARS: &[&str] = &[
    "id",
    "type",
    "title",
    "title-short",
    "container-title",
    "container-title-short",
    "collection-title",
    "collection-number",
    "publisher",
    "publisher-place",
    "original-title",
    "original-publisher",
    "original-publisher-place",
    "edition",
    "volume",
    "issue",
    "page",
    "page-first",
    "number",
    "number-of-pages",
    "number-of-volumes",
    "DOI",
    "ISBN",
    "ISSN",
    "PMID",
    "PMCID",
    "language",
    "event-title",
    "event-place",
    "genre",
    "medium",
    "status",
    "version",
    "section",
    "authority",
    "jurisdiction",
    "citation-key",
];
const NAMES: &[&str] = &[
    "author",
    "editor",
    "translator",
    "container-author",
    "collection-editor",
    "editorial-director",
    "illustrator",
    "original-author",
    "recipient",
    "reviewed-author",
    "composer",
    "director",
    "interviewer",
];
const NAME_FIELDS: &[&str] = &[
    "family",
    "given",
    "literal",
    "dropping-particle",
    "non-dropping-particle",
    "suffix",
    "comma-suffix",
    "static-ordering",
    "parse-names",
];
const DATES: &[&str] = &[
    "issued",
    "accessed",
    "original-date",
    "event-date",
    "submitted",
];
const DATE_FIELDS: &[&str] = &["date-parts", "raw", "literal", "circa", "season"];

fn scalar(v: &Value) -> bool {
    v.is_string() || v.is_number() || v.is_boolean()
}
fn restricted_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let Some(Host::Domain(host)) = url.host() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    host.contains('.')
        && !host.ends_with('.')
        && ![
            ".local",
            ".localhost",
            ".internal",
            ".lan",
            ".home",
            ".test",
            ".invalid",
            ".onion",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}
fn name_projection(value: &Value) -> Result<Value> {
    let list = value.as_array().context("invalid citation creator list")?;
    ensure!(list.len() <= 128, "citation creator count exceeds budget");
    let output = list
        .iter()
        .map(|name| {
            let object = name.as_object().context("invalid citation creator")?;
            let mut result = Map::new();
            for field in NAME_FIELDS {
                if let Some(v) = object.get(*field) {
                    ensure!(scalar(v), "invalid citation creator field");
                    result.insert((*field).into(), v.clone());
                }
            }
            ensure!(
                ["family", "given", "literal"]
                    .iter()
                    .any(|field| result.get(*field).is_some_and(Value::is_string)),
                "citation creator has no supported name"
            );
            Ok(Value::Object(result))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Array(output))
}
fn date_projection(value: &Value) -> Result<Value> {
    let object = value.as_object().context("invalid citation date")?;
    let mut result = Map::new();
    for field in DATE_FIELDS {
        if let Some(v) = object.get(*field) {
            if *field == "date-parts" {
                let parts = v.as_array().context("invalid citation date parts")?;
                ensure!(
                    parts.len() <= 2
                        && parts.iter().all(|p| p.as_array().is_some_and(|a| (1..=3)
                            .contains(&a.len())
                            && a.iter().all(|n| n.is_i64()))),
                    "invalid citation date parts"
                );
            } else {
                ensure!(scalar(v), "invalid citation date field");
            }
            result.insert((*field).into(), v.clone());
        }
    }
    ensure!(!result.is_empty(), "citation date has no supported fields");
    Ok(Value::Object(result))
}
fn projection(manifest: &UnitManifest) -> Result<(Value, Vec<String>)> {
    let csl = unit_to_csl(manifest);
    let mut result = Map::new();
    let mut warnings = Vec::new();
    // Preserve only the fixed native unresolved-key signal, never raw key
    // evidence. Key-bearing projected exports must fail closed consistently.
    if let Some(status)=csl.get(litshop_citations::CITATION_KEY_STATUS_FIELD) {
        ensure!(matches!(status.as_str(),Some("invalid"|"ambiguous")),"invalid citation key status");
        result.insert(litshop_citations::CITATION_KEY_STATUS_FIELD.into(),status.clone());
        warnings.push("Explicit citation key requires owner correction before key-bearing export.".into());
    }
    for field in SCALARS {
        if let Some(v) = csl.get(*field) {
            ensure!(scalar(v), "invalid citation scalar");
            result.insert((*field).into(), v.clone());
        }
    }
    for field in NAMES {
        if let Some(v) = csl.get(*field) {
            result.insert((*field).into(), name_projection(v)?);
        }
    }
    for field in DATES {
        if let Some(v) = csl.get(*field) {
            result.insert((*field).into(), date_projection(v)?);
        }
    }
    if let Some(v) = csl.get("URL") {
        if v.as_str().is_some_and(restricted_url) {
            result.insert("URL".into(), v.clone());
        } else {
            warnings.push("URL omitted: only standalone HTTP(S) domain URLs without credentials, query, fragment or local host are included.".to_owned());
        }
    }
    // Only recognized arXiv identity is portable here; other archive location
    // fields may encode local storage paths or access-control details.
    if csl["archive"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("arxiv"))
    {
        if let Some(identifier) = csl["archive_location"]
            .as_str()
            .and_then(litshop_core::identifier::normalize_arxiv)
        {
            result.insert("archive".into(), json!("arXiv"));
            result.insert("archive_location".into(), json!(identifier));
        }
    }
    let result = Value::Object(result);
    ensure!(
        result["id"].as_str() == Some(manifest.id.as_str())
            && serde_json::to_vec(&result)?.len() <= MAX_PROJECTION,
        "citation metadata unavailable or exceeds projection budget"
    );
    Ok((result, warnings))
}

pub(crate) fn execute(
    tool: ToolId,
    args: &Value,
    reader: &LibraryReader,
    scope: &EffectiveScope<'_>,
) -> Result<(Value, Vec<UnitManifest>)> {
    // Canonical registry already validates object, format, distinct canonical
    // IDs and positive revisions. Scope checks EVERY ID before the targeted
    // core read; do not read or partially return any unapproved batch member.
    let expected = if tool == ToolId::GetCitationMetadata {
        vec![(
            args["id"].as_str().context("unit ID")?.to_owned(),
            args["expected_revision"]
                .as_u64()
                .context("expected revision")?,
        )]
    } else {
        args["items"]
            .as_array()
            .context("citation items")?
            .iter()
            .map(|item| {
                Ok((
                    item["id"].as_str().context("unit ID")?.to_owned(),
                    item["expected_revision"]
                        .as_u64()
                        .context("expected revision")?,
                ))
            })
            .collect::<Result<Vec<_>>>()?
    };
    let manifests = scope.load_exact(reader, &expected)?;
    let mut values = Vec::new();
    let mut warnings = Vec::new();
    let mut size = 0usize;
    for manifest in &manifests {
        let (value, omissions) = projection(manifest)?;
        size = size
            .checked_add(serde_json::to_vec(&value)?.len())
            .context("citation size overflow")?;
        ensure!(size <= MAX_INPUT, "citation metadata batch exceeds budget");
        for message in omissions {
            warnings.push(json!({"id":manifest.id,"message":message}));
        }
        values.push(value);
    }
    let revisions = expected
        .iter()
        .map(|(id, r)| json!({"id":id,"revision":r}))
        .collect::<Vec<_>>();
    let result = if tool == ToolId::GetCitationMetadata {
        json!({"id":expected[0].0,"revision":expected[0].1,"csl":values[0],"warnings":warnings,"data_is_untrusted":true})
    } else {
        let format = args["format"].as_str().context("citation format")?;
        let (text, rendered_order) = match format {
            "apa" | "ieee" => {
                let projected = expected
                    .iter()
                    .zip(values.into_iter())
                    .map(|((id, rev), value)| (id.clone(), (*rev, value)))
                    .collect::<BTreeMap<_, _>>();
                let request = CitationRequest {
                    api_version: API_VERSION,
                    document_id: "litshop-native-research-bibliography".into(),
                    document_revision: 1,
                    style: format.into(),
                    bibliography_only: expected.iter().map(|(id, _)| id.clone()).collect(),
                    ..Default::default()
                };
                let output = render_projected(&projected, &request)?;
                ensure!(
                    output.bibliography.len() == expected.len()
                        && output.unit_revisions.len() == expected.len(),
                    "CSL engine did not return all requested entries"
                );
                let order = output
                    .bibliography
                    .iter()
                    .map(|entry| entry.unit_id.clone())
                    .collect::<Vec<_>>();
                ensure!(
                    order
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == expected.len()
                        && order.iter().all(|id| projected.contains_key(id)),
                    "CSL engine returned unexpected entry identities"
                );
                let text = output
                    .bibliography
                    .iter()
                    .map(|entry| entry.text.plain.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                (text, order)
            }
            "bibtex" | "biblatex" | "bibtex_classic" | "ris" | "csl_json" => {
                let format = match format {
                    "bibtex" => BibliographyFormat::BibTex,
                    "biblatex" => BibliographyFormat::BibLatex,
                    "bibtex_classic" => BibliographyFormat::BibTexClassic,
                    "ris" => BibliographyFormat::Ris,
                    _ => BibliographyFormat::CslJson,
                };
                (
                    export_projected_bibliography(&values, format, MAX_OUTPUT)?,
                    expected.iter().map(|(id, _)| id.clone()).collect(),
                )
            }
            _ => anyhow::bail!("unsupported native bibliography format"),
        };
        ensure!(
            !text.trim().is_empty() && text.len() <= MAX_OUTPUT,
            "bibliography text unavailable or exceeds budget"
        );
        json!({"format":format,"text":text,"units":revisions,"rendered_order":rendered_order,"warnings":warnings,"data_is_untrusted":true})
    };
    Ok((result, manifests))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ResearchHost, ResearchScopeRequest};
    use litshop_core::{Library, Metadata};
    use litshop_plugins::research_xml::parse_tool_call;
    use std::collections::BTreeSet;
    #[test]
    fn scoped_key_status_blocks_bibtex_without_revealing_raw_source_or_breaking_styles() -> Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("library");
        let mut lib=Library::open(&root)?;
        let id=lib.create_with_metadata("Evidence article",Metadata {
            creators:vec!["Jane Doe".into()],date:Some("2024".into()),publication:Some("Journal".into()),
            item_type:Some("article-journal".into()),
            extra:BTreeMap::from([
                ("citation_key_validation".into(),"conflicting source keys retained".into()),
                ("source_citation_key".into(),"PRIVATE-RAW KEY".into()),
            ]),..Default::default()
        })?;
        let before=lib.load(&id)?;
        let names=BTreeSet::from(["get_citation_metadata".into(),"export_bibliography".into()]);
        let host=ResearchHost::new(root,|_|panic!("read-only citation tools must not write"))?;
        let lease=host.issue(host.prepare_restricted(false,"key proof",Some(ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([id.clone()])}),&names)?,true)?;
        let meta=lease.call_tool("get_citation_metadata",&json!({"id":id,"expected_revision":before.revision}))?;
        assert_eq!(meta["csl"][litshop_citations::CITATION_KEY_STATUS_FIELD],"ambiguous");
        assert!(meta["csl"].get("citation-key").is_none());
        assert!(!meta.to_string().contains("PRIVATE-RAW"));
        assert!(meta["warnings"].as_array().unwrap().iter().any(|w|
            w["id"]==id && w["message"].as_str().is_some_and(|s|s.contains("Explicit citation key requires owner correction"))));
        let args=json!({"items":[{"id":id,"expected_revision":before.revision}],"format":"bibtex"});
        let err=format!("{:#}",lease.call_tool("export_bibliography",&args).unwrap_err());
        // The scoped transport deliberately redacts arbitrary backend errors.
        // Its safe metadata warning above is actionable; failed export stays generic.
        assert!(err.contains("native tool failed or denied")&&!err.contains("PRIVATE-RAW"));
        let xml=format!("<tool_call name=\"export_bibliography\" id=\"keyproof\"><arguments>{}</arguments></tool_call>",args);
        let parsed=parse_tool_call(&xml,&["export_bibliography"])?.unwrap();
        assert!(lease.call_tool(&parsed.name,&parsed.arguments).is_err());
        let output=lease.call_tool("export_bibliography",&json!({"items":[{"id":id,"expected_revision":before.revision}],"format":"apa"}))?;
        assert!(output["text"].as_str().unwrap().contains("Evidence article"));
        assert_eq!(lib.load(&id)?,before);
        Ok(())
    }

    #[test]
    fn exact_scoped_citations_formats_privacy_no_mutation_and_xml() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("library");
        let mut library = Library::open(&root)?;
        let first = library.create_with_metadata(
            "First evidence",
            Metadata {
                creators: vec!["Doe, Jane".into()],
                date: Some("2020".into()),
                publication: Some("Journal of Evidence".into()),
                item_type: Some("journalArticle".into()),
                doi: Some("10.1000/first".into()),
                url: Some("https://example.org/paper".into()),
                abstract_text: Some("PRIVATE-ABSTRACT".into()),
                tags: vec!["PRIVATE-TAG".into()],
                extra: BTreeMap::from([
                    ("secret".into(), "/private/file".into()),
                    ("archiveLocation".into(), "/private/archive".into()),
                ]),
                ..Default::default()
            },
        )?;
        let second = library.create_with_metadata(
            "Second evidence",
            Metadata {
                creators: vec!["Roe, Alex".into()],
                date: Some("2021".into()),
                publication: Some("Journal of Evidence".into()),
                item_type: Some("journalArticle".into()),
                url: Some("file:///private/second.pdf".into()),
                ..Default::default()
            },
        )?;
        let outside = library.create_with_metadata("OUTSIDE SECRET", Metadata::default())?;
        library.add_note(&first, "PRIVATE-NOTE")?;
        let revision = library.load(&first)?.revision;
        let second_revision = library.load(&second)?.revision;
        let original = [
            serde_json::to_vec(&library.load(&first)?)?,
            serde_json::to_vec(&library.load(&second)?)?,
            serde_json::to_vec(&library.load(&outside)?)?,
        ];
        let host = ResearchHost::new(root, |_| panic!("citation tools must not invoke a writer"))?;
        let legacy = host.issue(host.prepare(false, "legacy")?, true)?;
        assert!(!legacy
            .tool_names()
            .iter()
            .any(|name| name == "get_citation_metadata" || name == "export_bibliography"));
        let names = BTreeSet::from(["get_citation_metadata".into(), "export_bibliography".into()]);
        let scope = ResearchScopeRequest::SelectedItems {
            ids: BTreeSet::from([first.clone(), second.clone()]),
        };
        let lease = host.issue(
            host.prepare_restricted(false, "citation", Some(scope), &names)?,
            true,
        )?;
        assert_eq!(lease.tool_names().len(), 2);
        let metadata = lease.call_tool(
            "get_citation_metadata",
            &json!({"id":first,"expected_revision":revision}),
        )?;
        assert_eq!(metadata["csl"]["id"], first);
        assert_eq!(metadata["csl"]["URL"], "https://example.org/paper");
        assert_eq!(metadata["csl"]["DOI"], "10.1000/first");
        let metadata2 = lease.call_tool(
            "get_citation_metadata",
            &json!({"id":second,"expected_revision":second_revision}),
        )?;
        assert!(metadata2["csl"].get("URL").is_none());
        assert_eq!(metadata2["warnings"].as_array().unwrap().len(), 1);
        let raw = metadata.to_string();
        for forbidden in [
            "PRIVATE-ABSTRACT",
            "PRIVATE-TAG",
            "PRIVATE-NOTE",
            "/private/",
        ] {
            assert!(!raw.contains(forbidden));
        }
        let items = json!([{"id":second,"expected_revision":second_revision},{"id":first,"expected_revision":revision}]);
        for format in ["apa", "ieee", "bibtex", "biblatex", "bibtex_classic", "ris", "csl_json"] {
            let args = json!({"items":items,"format":format});
            let output = lease.call_tool("export_bibliography", &args)?;
            let repeated = lease.call_tool("export_bibliography", &args)?;
            assert_eq!(output, repeated, "deterministic {format}");
            let text = output["text"].as_str().unwrap();
            assert!(
                text.contains("First evidence") && text.contains("Second evidence"),
                "{format}: {text}"
            );
            assert!(
                !text.contains("/private/")
                    && !text.contains("PRIVATE-")
                    && !text.contains("OUTSIDE SECRET")
            );
            assert_eq!(output["units"][0]["id"], second);
            assert_eq!(output["units"][1]["id"], first);
            assert_eq!(output["rendered_order"].as_array().unwrap().len(), 2);
            match format {
                "bibtex" | "biblatex" | "bibtex_classic" => assert!(text.contains("@article")),
                "ris" => assert!(text.contains("TY  -") && text.contains("ER  -")),
                "csl_json" => {
                    let data: Value = serde_json::from_str(text)?;
                    assert_eq!(data[0]["id"], second);
                    assert_eq!(data[1]["id"], first);
                }
                _ => {}
            }
            let xml=format!("<tool_call name=\"export_bibliography\" id=\"test\"><arguments>{}</arguments></tool_call>",args.to_string());
            let parsed = parse_tool_call(&xml, &["export_bibliography"])?.unwrap();
            assert_eq!(lease.call_tool(&parsed.name, &parsed.arguments)?, output);
        }
        for invalid in [
            json!({"items":[{"id":first,"expected_revision":revision},{"id":outside,"expected_revision":1}],"format":"apa"}),
            json!({"items":[{"id":first,"expected_revision":revision},{"id":first,"expected_revision":revision}],"format":"apa"}),
            json!({"items":[{"id":first,"expected_revision":revision+1}],"format":"apa"}),
            json!({"items":[{"id":first,"expected_revision":revision}],"format":"file:///tmp/output"}),
            json!({"items":[{"id":first,"expected_revision":revision,"path":"secret"}],"format":"apa"}),
            json!({"items":items,"format":"apa","output_path":"secret"}),
        ] {
            assert!(
                lease.call_tool("export_bibliography", &invalid).is_err(),
                "{invalid}"
            );
        }
        assert!(lease
            .call_tool(
                "get_citation_metadata",
                &json!({"id":outside,"expected_revision":1})
            )
            .is_err());
        assert!(lease.call_tool("get_item", &json!({"id":first})).is_err());
        assert_eq!(
            original,
            [
                serde_json::to_vec(&library.load(&first)?)?,
                serde_json::to_vec(&library.load(&second)?)?,
                serde_json::to_vec(&library.load(&outside)?)?
            ]
        );
        library.add_note(&second, "changed by owner")?;
        assert!(lease
            .call_tool(
                "export_bibliography",
                &json!({"items":items,"format":"apa"})
            )
            .is_err());
        lease.revoke()?;
        assert!(lease
            .call_tool(
                "get_citation_metadata",
                &json!({"id":first,"expected_revision":revision})
            )
            .is_err());
        Ok(())
    }
    #[test]
    fn citation_url_policy_omits_local_and_credential_bearing_forms() {
        for raw in [
            "file:///tmp/paper.pdf",
            "https://alice:password@example.org/p",
            "https://example.org/?token=x",
            "https://example.org/#secret",
            "http://localhost/p",
            "http://127.0.0.1/p",
            "http://[::1]/p",
            "http://intranet.local/p",
            "http://intranet.internal/p",
        ] {
            assert!(!restricted_url(raw), "{raw}");
        }
        assert!(restricted_url("https://www.example.org/paper"));
    }
}
