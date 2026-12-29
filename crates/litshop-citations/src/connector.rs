//! Read-only citation bridge, usable while the GPUI application owns the core's
//! exclusive writer lock. Only loopback and a user-provided bearer token.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read},
    path::Path,
};
use tiny_http::{Header, Method, Request, Response, Server, SslConfig};
use url::Url;
const MAX_BODY: u64 = 16 * 1024 * 1024;
const WORD_HTML: &str = include_str!("../../../integrations/office/word/taskpane.html");
const WORD_JS: &str = include_str!("../../../integrations/office/word/taskpane.js");
const WORD_ICON: &[u8] = include_bytes!("../../../integrations/office/word/icon.png");
fn validated_token(s: &str) -> bool {
    s.len() >= 32
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn match_token(a: &str, b: &str) -> bool {
    Sha256::digest(a.as_bytes())
        .iter()
        .zip(Sha256::digest(b.as_bytes()).iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}
fn extension(origin: &str) -> bool {
    Url::parse(origin).ok().is_some_and(|u| {
        matches!(u.scheme(), "chrome-extension" | "moz-extension")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && (u.path().is_empty() || u.path() == "/")
            && u.fragment().is_none()
            && u.query().is_none()
    })
}
fn reply(
    status: u16,
    mime: &str,
    bytes: Vec<u8>,
    origin: Option<&str>,
) -> Response<Cursor<Vec<u8>>> {
    let mut r = Response::from_data(bytes).with_status_code(status);
    for (name, val) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
    ] {
        r.add_header(Header::from_bytes(name, val).unwrap());
    }
    if let Some(origin) = origin {
        for (name, val) in [
            ("Access-Control-Allow-Origin", origin),
            ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
            (
                "Access-Control-Allow-Headers",
                "Authorization, Content-Type",
            ),
            ("Access-Control-Allow-Private-Network", "true"),
            ("Vary", "Origin"),
        ] {
            if let Ok(h) = Header::from_bytes(name, val) {
                r.add_header(h)
            }
        }
    }
    r
}
fn json_reply(status: u16, v: Value, origin: Option<&str>) -> Response<Cursor<Vec<u8>>> {
    reply(
        status,
        "application/json",
        serde_json::to_vec(&v).unwrap_or_default(),
        origin,
    )
}
fn header(request: &Request, name: &str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_owned())
}
/// Exact, bounded reference labels for editing a previously linked cluster.
/// This is not an item export API: only live ID/title/revision are returned.
fn item_labels(reader: &LibraryReader, url: &Url) -> Result<Value> {
    let pairs = url.query_pairs().collect::<Vec<_>>();
    if pairs.iter().any(|(key, _)| key == "id") {
        ensure!(
            !pairs.is_empty() && pairs.len() <= 128 && pairs.iter().all(|(key, _)| key == "id"),
            "exact item identity lookup requires 1–128 id parameters only"
        );
        let mut seen = BTreeSet::new();
        let mut items = Vec::with_capacity(pairs.len());
        let mut unavailable = vec![];
        for (_, id) in pairs {
            ensure!(
                id.len() == 36
                    && id.bytes().enumerate().all(|(i, b)| {
                        if matches!(i, 8 | 13 | 18 | 23) {
                            b == b'-'
                        } else {
                            b.is_ascii_digit() || matches!(b, b'a'..=b'f')
                        }
                    })
                    && seen.insert(id.clone()),
                "invalid or duplicate exact item identity"
            );
            match reader.load(&id) {
                Ok(item) if !item.deleted => items.push(json!({
                    "id":item.id,"title":item.title,"revision":item.revision
                })),
                // Do not reveal a tombstone or unrelated native path to the
                // document adapter. An unresolved reference can be removed
                // explicitly in the draft; it is never silently substituted.
                _ => unavailable.push(id.into_owned()),
            }
        }
        return Ok(json!({"items":items,"unavailable":unavailable}));
    }
    let q = pairs
        .iter()
        .find(|(key, _)| key == "q")
        .map(|(_, value)| value.as_ref())
        .unwrap_or("");
    ensure!(q.len() <= 4096, "search too long");
    reader.search(q).map(|items| {
        json!({"items":items.into_iter().take(100)
        .map(|i|json!({"id":i.id,"title":i.title,"revision":i.revision})).collect::<Vec<_>>()})
    })
}

fn handle(
    mut req: Request,
    reader: &LibraryReader,
    token: &str,
    port: u16,
    tls: bool,
    backend: &CitationBackend,
) -> Result<()> {
    let host = header(&req, "Host");
    let localhost = format!("localhost:{port}");
    let loopback = format!("127.0.0.1:{port}");
    let own_scheme = if tls { "https" } else { "http" };
    let origin = header(&req, "Origin");
    let allowed_origin = origin.as_deref().filter(|s| {
        extension(s)
            || *s == format!("{own_scheme}://{localhost}")
            || *s == format!("{own_scheme}://{loopback}")
    });
    if host.as_deref() != Some(&localhost) && host.as_deref() != Some(&loopback)
        || origin.is_some() && allowed_origin.is_none()
    {
        req.respond(json_reply(
            403,
            json!({"error":"origin or host denied"}),
            None,
        ))?;
        return Ok(());
    }
    let request_url = req.url().to_owned();
    let url = Url::parse(&format!("http://localhost{request_url}"))?;
    let path = url.path();
    if req.method() == &Method::Get
        && matches!(
            path,
            "/word/taskpane.html" | "/word/taskpane.js" | "/word/icon.png"
        )
    {
        let (mime, body) = match path {
            "/word/taskpane.html" => ("text/html; charset=utf-8", WORD_HTML.as_bytes()),
            "/word/taskpane.js" => ("application/javascript; charset=utf-8", WORD_JS.as_bytes()),
            _ => ("image/png", WORD_ICON),
        };
        // Static UI has no private data; runtime reads require the bearer token.
        req.respond(reply(200, mime, body.to_vec(), allowed_origin))?;
        return Ok(());
    }
    if !matches!(
        path,
        "/v1/status" | "/v1/items" | "/v1/styles" | "/v1/render"
    ) {
        req.respond(json_reply(
            404,
            json!({"error":"not found"}),
            allowed_origin,
        ))?;
        return Ok(());
    }
    if req.method() == &Method::Options && allowed_origin.is_some() {
        req.respond(reply(204, "application/json", vec![], allowed_origin))?;
        return Ok(());
    }
    let auth =
        header(&req, "Authorization").and_then(|h| h.strip_prefix("Bearer ").map(str::to_owned));
    if !auth.as_deref().is_some_and(|s| match_token(token, s)) {
        req.respond(json_reply(
            401,
            json!({"error":"authorization required"}),
            allowed_origin,
        ))?;
        return Ok(());
    }
    let result: Result<Value> = match (req.method(), path) {
        (&Method::Get, "/v1/status") => Ok(
            json!({"api_version":API_VERSION,"ready":true,"citation_backend":backend.capabilities(),"item_lookup_by_id":true}),
        ),
        (&Method::Get, "/v1/styles") => Ok(json!({"styles":list_styles()})),
        (&Method::Get, "/v1/items") => item_labels(reader, &url),
        (&Method::Post, "/v1/render") => {
            if !header(&req, "Content-Type")
                .is_some_and(|s| s.split(';').next() == Some("application/json"))
            {
                req.respond(json_reply(
                    415,
                    json!({"error":"JSON required"}),
                    allowed_origin,
                ))?;
                return Ok(());
            }
            if req.body_length().is_some_and(|n| n as u64 > MAX_BODY) {
                req.respond(json_reply(
                    413,
                    json!({"error":"request too large"}),
                    allowed_origin,
                ))?;
                return Ok(());
            }
            let mut bytes = Vec::new();
            req.as_reader().take(MAX_BODY + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_BODY {
                req.respond(json_reply(
                    413,
                    json!({"error":"request too large"}),
                    allowed_origin,
                ))?;
                return Ok(());
            }
            serde_json::from_slice::<Value>(&bytes)
                .map_err(anyhow::Error::from)
                .and_then(|value| {
                    // Never allow a document to choose, supply or switch an
                    // executable. The operator configures the server only.
                    ensure!(!["backend","citation_backend","engine","pandoc","executable"].iter()
                        .any(|key|value.get(key).is_some()),
                        "citation backend is selected by the local server operator, not the document request");
                    Ok(serde_json::from_value::<CitationRequest>(value)?)
                })
                .and_then(|r| render_with_backend(reader, &r, backend))
                .and_then(|v| serde_json::to_value(v).map_err(Into::into))
        }
        _ => {
            req.respond(json_reply(
                405,
                json!({"error":"method not allowed"}),
                allowed_origin,
            ))?;
            return Ok(());
        }
    };
    match result {
        Ok(v) => req.respond(json_reply(200, v, allowed_origin))?,
        Err(e) => req.respond(json_reply(
            422,
            json!({"error":format!("citation request failed: {e:#}")}),
            allowed_origin,
        ))?,
    };
    Ok(())
}
/// Start a read-only local citation service. For Word add-in installation, use
/// a certificate trusted by the host webview, with SAN localhost/127.0.0.1.
/// The user supplies PEM cert+key; no key is downloaded or trust bypassed.
pub fn serve_document_connector(
    root: &Path,
    port: u16,
    token: &str,
    tls: Option<(&Path, &Path)>,
) -> Result<()> {
    serve_document_connector_with_backend(root, port, token, tls, CitationBackend::Native)
}
/// Operator-selected local citation backend. The request data cannot change it.
pub fn serve_document_connector_with_backend(
    root: &Path,
    port: u16,
    token: &str,
    tls: Option<(&Path, &Path)>,
    backend: CitationBackend,
) -> Result<()> {
    backend.validate()?;
    ensure!(
        port != 0 && validated_token(token),
        "nonzero port and 32–256 character random URL-safe token required"
    );
    let reader = LibraryReader::open(root)?;
    let bind = format!("127.0.0.1:{port}");
    let secure = tls.is_some();
    let server = if let Some((certificate, key)) = tls {
        Server::https(
            &bind,
            SslConfig {
                certificate: fs::read(certificate)?,
                private_key: fs::read(key)?,
            },
        )
    } else {
        Server::http(&bind)
    }
    .map_err(|e| anyhow!("citation connector bind: {e}"))?;
    for req in server.incoming_requests() {
        if let Err(e) = handle(req, &reader, token, port, secure, &backend) {
            eprintln!("citation connector request: {e}");
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authenticated_document_endpoint_while_writer_open() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut l = Library::open(dir.path())?;
        let id = l.create_with_metadata("Live reference", litshop_core::Metadata {
            creators: vec!["Jane Doe".into()],
            date: Some("2024".into()),
            publication: Some("Fixture Journal".into()),
            item_type: Some("journalArticle".into()),
            ..Default::default()
        })?;
        let second = l.create_with_metadata("Another reference", litshop_core::Metadata {
            creators: vec!["Alice Other".into()],
            date: Some("2023".into()),
            item_type: Some("book".into()),
            ..Default::default()
        })?;
        let deleted = l.create("Private deleted reference")?;
        l.delete(&deleted)?;
        let before = [l.load(&id)?, l.load(&second)?, l.load(&deleted)?];
        let reader = LibraryReader::open(dir.path())?;
        let s = Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let port = s.server_addr().to_ip().unwrap().port();
        let token = "local_test_token_123456789012345678901234";
        let thread = std::thread::spawn(move || -> Result<()> {
            for _ in 0..9 {
                let r = s.recv()?;
                handle(r, &reader, token, port, false, &CitationBackend::Native)?;
            }
            Ok(())
        });
        let client = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(10)).build()?;
        let base = format!("http://127.0.0.1:{port}");
        assert_eq!(client.get(format!("{base}/v1/items")).send()?.status(), 401);
        let res = client
            .get(format!("{base}/v1/items?q=Live"))
            .bearer_auth(token)
            .send()?
            .json::<Value>()?;
        assert_eq!(res["items"][0]["id"], id);
        let missing = "00000000-0000-4000-8000-000000000099";
        let exact = client
            .get(format!(
                "{base}/v1/items?id={second}&id={deleted}&id={missing}&id={id}"
            ))
            .bearer_auth(token)
            .send()?
            .json::<Value>()?;
        assert_eq!(exact["items"][0]["id"], second);
        assert_eq!(exact["items"][1]["id"], id);
        assert_eq!(exact["unavailable"], json!([deleted, missing]));
        assert!(!exact.to_string().contains("Private deleted reference"));
        assert_eq!(
            client
                .get(format!("{base}/v1/items?id={id}&id={id}"))
                .bearer_auth(token)
                .send()?
                .status(),
            422
        );
        assert_eq!(
            client
                .get(format!("{base}/v1/items?id={id}&q=Live"))
                .bearer_auth(token)
                .send()?
                .status(),
            422
        );
        // Actual native CSL, not a synthetic text generator: one stable
        // cluster, independent locator types, Unicode literal affixes and
        // exact native revision mapping. A later edit uses the same identity.
        let mut req = json!({"api_version":1,"document_id":"fixture","document_revision":1,"style":"apa","locale":"en-US","clusters":[{"id":"insert","prefix":"参见 <&> ","suffix":"（综述）","items":[{"unit_id":id,"locator":"42","label":"page"},{"unit_id":second,"locator":"7","label":"chapter"}]}]});
        let post = |request: &Value| -> Result<reqwest::blocking::Response> {
            Ok(client.post(format!("{base}/v1/render")).bearer_auth(token).json(request).send()?)
        };
        let render = post(&req)?.error_for_status()?.json::<Value>()?;
        assert_eq!(render["document_id"], "fixture");
        assert_eq!(render["clusters"][0]["id"], "insert");
        assert_eq!(render["document_revision"],1);
        let plain = render["clusters"][0]["text"]["plain"].as_str().unwrap();
        let html = render["clusters"][0]["text"]["html"].as_str().unwrap();
        assert!(plain.starts_with("参见 <&> ") && plain.ends_with("（综述）"),"{plain}");
        for part in ["Doe","Other","42","7"] { assert!(plain.contains(part),"{plain}"); }
        assert!(html.starts_with("参见 &lt;&amp;&gt; ") && html.ends_with("（综述）"),"{html}");
        assert_eq!(render["unit_revisions"][&id],before[0].revision);
        assert_eq!(render["unit_revisions"][&second],before[1].revision);
        assert_eq!(render["unit_revisions"].as_object().unwrap().len(),2);
        assert_eq!(render["bibliography"].as_array().unwrap().len(),2);
        req["document_revision"]=json!(2);
        req["clusters"][0]["items"]=json!([{"unit_id":second,"locator":"8","label":"chapter"},{"unit_id":id,"locator":"43","label":"page"}]);
        let edited = post(&req)?.error_for_status()?.json::<Value>()?;
        assert_eq!(edited["document_revision"],2);
        assert_eq!(edited["clusters"].as_array().unwrap().len(),1);
        assert_eq!(edited["clusters"][0]["id"],"insert");
        let revised=edited["clusters"][0]["text"]["plain"].as_str().unwrap();
        for part in ["Doe","Other","43","8"] { assert!(revised.contains(part),"{revised}"); }
        assert!(revised.starts_with("参见 <&> ") && revised.ends_with("（综述）"));
        assert_eq!(edited["unit_revisions"],render["unit_revisions"]);
        assert_eq!(edited["bibliography"],render["bibliography"]);
        // A tombstone and a missing unit must both fail the native render,
        // even though the deleted unit's historical title is still retained.
        for unavailable in [deleted.as_str(),missing] {
            req["clusters"][0]["items"]=json!([{"unit_id":unavailable}]);
            let response=post(&req)?;
            assert_eq!(response.status(),422);
            let error=response.json::<Value>()?;
            assert!(!error.to_string().contains("Private deleted reference"));
            assert!(error.get("clusters").is_none());
        }
        for original in before {
            assert_eq!(serde_json::to_value(l.load(&original.id)?)?,serde_json::to_value(&original)?);
            l.verify_unit(&original.id)?;
        }
        thread.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn external_backend_refused_before_connector_start() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let configured = dir.path().join("configured-pandoc");
        fs::write(&configured,b"unused")?;
        // The root and TLS paths intentionally do not exist. Fail before
        // binding the port, touching an executable, or reading any source.
        let backend=CitationBackend::Pandoc(configured.clone());
        let error=serve_document_connector_with_backend(
            &dir.path().join("missing-library"),17654,
            "local_test_token_123456789012345678901234",
            Some((&dir.path().join("missing-cert"),&dir.path().join("missing-key"))),
            backend.clone(),
        ).unwrap_err();
        assert!(error.to_string().contains("MXC sandbox containment"));
        let capability=backend.capabilities();
        assert_eq!(capability["available"],false);
        assert_eq!(capability["reason"],"mxc_required");
        assert!(!capability.to_string().contains("configured-pandoc"));
        assert_eq!(fs::read(configured)?,b"unused");
        Ok(())
    }
}
