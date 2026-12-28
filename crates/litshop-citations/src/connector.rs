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
            json!({"api_version":API_VERSION,"ready":true,"citation_backend":backend.capabilities()}),
        ),
        (&Method::Get, "/v1/styles") => Ok(json!({"styles":list_styles()})),
        (&Method::Get, "/v1/items") => {
            let q = url
                .query_pairs()
                .find(|(k, _)| k == "q")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            if q.len() > 4096 {
                bail!("search too long")
            };
            reader.search(&q).map(|items|json!({"items":items.into_iter().take(100).map(|i|json!({"id":i.id,"title":i.title,"revision":i.revision})).collect::<Vec<_>>()}))
        }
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
    let backend = match backend {
        CitationBackend::Pandoc(path) => CitationBackend::Pandoc(path.canonicalize()?),
        native => native,
    };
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
        let id = l.create("Live reference")?;
        let reader = LibraryReader::open(dir.path())?;
        let s = Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let port = s.server_addr().to_ip().unwrap().port();
        let token = "local_test_token_123456789012345678901234";
        let thread = std::thread::spawn(move || -> Result<()> {
            for _ in 0..3 {
                let r = s.recv()?;
                handle(r, &reader, token, port, false, &CitationBackend::Native)?;
            }
            Ok(())
        });
        let client = reqwest::blocking::Client::new();
        let base = format!("http://127.0.0.1:{port}");
        assert_eq!(client.get(format!("{base}/v1/items")).send()?.status(), 401);
        let res = client
            .get(format!("{base}/v1/items?q=Live"))
            .bearer_auth(token)
            .send()?
            .json::<Value>()?;
        assert_eq!(res["items"][0]["id"], id);
        let req = json!({"api_version":1,"document_id":"fixture","document_revision":1,"style":"ieee","clusters":[{"id":"insert","items":[{"unit_id":id}]}]});
        let render = client
            .post(format!("{base}/v1/render"))
            .bearer_auth(token)
            .json(&req)
            .send()?
            .json::<Value>()?;
        assert_eq!(render["document_id"], "fixture");
        assert_eq!(render["clusters"][0]["id"], "insert");
        thread.join().unwrap()?;
        Ok(())
    }

    #[test]
    #[ignore = "requires explicitly trusted LIT_TEST_PANDOC executable"]
    fn actual_operator_selected_backend_http_and_empty_refresh() -> Result<()> {
        let path = std::path::PathBuf::from(
            std::env::var_os("LIT_TEST_PANDOC").context("trusted LIT_TEST_PANDOC required")?,
        );
        let backend = CitationBackend::Pandoc(path);
        backend.validate()?;
        let dir = tempfile::tempdir()?;
        let mut library = Library::open(dir.path())?;
        let id = library.create_with_metadata(
            "Local interval",
            litshop_core::Metadata {
                creators: vec!["Jane Doe".into()],
                date: Some("2022-11/2023-02-03".into()),
                publication: Some("Fixture Journal".into()),
                item_type: Some("article-journal".into()),
                ..Default::default()
            },
        )?;
        let revision = library.load(&id)?.revision;
        let reader = LibraryReader::open(dir.path())?;
        let server = Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let port = server.server_addr().to_ip().unwrap().port();
        let token = "local_test_token_123456789012345678901234";
        let worker = std::thread::spawn(move || -> Result<()> {
            for _ in 0..5 {
                handle(server.recv()?, &reader, token, port, false, &backend)?;
            }
            Ok(())
        });
        let client = reqwest::blocking::Client::new();
        let base = format!("http://127.0.0.1:{port}");
        assert_eq!(
            client.get(format!("{base}/v1/status")).send()?.status(),
            401
        );
        let status = client
            .get(format!("{base}/v1/status"))
            .bearer_auth(token)
            .send()?
            .json::<Value>()?;
        assert_eq!(status["citation_backend"]["engine"], "pandoc");
        assert_eq!(status["citation_backend"]["date_intervals"], true);
        assert!(!status.to_string().contains("executable"));
        let mut request = json!({"api_version":1,"document_id":"office-interval","document_revision":8,"style":"apa","locale":"en-US","clusters":[{"id":"c1","items":[{"unit_id":id,"locator":"42"}]}]});
        request["pandoc"] = json!("/untrusted/document/executable");
        let injected = client
            .post(format!("{base}/v1/render"))
            .bearer_auth(token)
            .json(&request)
            .send()?;
        assert_eq!(injected.status(), 422);
        assert!(injected.text()?.contains("server operator"));
        request.as_object_mut().unwrap().remove("pandoc");
        let response = client
            .post(format!("{base}/v1/render"))
            .bearer_auth(token)
            .json(&request)
            .send()?;
        assert_eq!(response.status(), 200);
        let output: Value = response.json()?;
        assert_eq!(
            output["clusters"][0]["text"]["plain"],
            "(Doe, 2022–2023, p. 42)"
        );
        assert_eq!(output["unit_revisions"][&id], revision);
        assert!(output["bibliography"][0]["text"]["html"]
            .as_str()
            .unwrap()
            .contains("<i>Fixture Journal</i>"));
        request["document_revision"] = json!(9);
        request["clusters"] = json!([]);
        let cleared = client
            .post(format!("{base}/v1/render"))
            .bearer_auth(token)
            .json(&request)
            .send()?;
        assert_eq!(cleared.status(), 200);
        let cleared: Value = cleared.json()?;
        assert_eq!(cleared["clusters"], json!([]));
        assert_eq!(cleared["bibliography"], json!([]));
        assert_eq!(cleared["document_revision"], 9);
        assert_eq!(library.load(&id)?.revision, revision);
        library.verify_unit(&id)?;
        worker.join().unwrap()?;
        println!("Actual authenticated local HTTP citeproc: exact interval/locator and italic bibliography, immutable unit, document executable injection denied, empty refresh clears last bibliography");
        Ok(())
    }
}
