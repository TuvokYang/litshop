//! Shared loopback WebDAV integration fixture. Not a production server.
use std::{
    collections::{BTreeSet, HashMap},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Default)]
pub struct State {
    /// Counts every parsed HTTP operation, including MKCOL/LOCK/PROPFIND.
    pub request_count: usize,
    pub files: HashMap<String, (Vec<u8>, String)>,
    pub puts: HashMap<String, usize>,
    pub gets: HashMap<String, usize>,
    pub heads: HashMap<String, usize>,
    pub delete_paths: Vec<String>,
    pub allow_reclaim_delete: bool,
    pub ignore_delete_condition: bool,
    pub fail_after_reclaim_delete_head: bool,
    pub pause_reclaim_delete_ack_ms: u64,
    pub pending_failed_heads: HashMap<String, usize>,
    pub range_mode: u8, // 0 ignore, 1 correct 206, 2 malformed Content-Range, 3 corrupt body
    pub range_requests: usize,
    pub range_body_bytes: u64,
    pub put_body_bytes: u64,
    pub get_body_bytes: u64,
    pub fail_directory_parts: bool,
    pub fail_catalog_lock: bool,
    pub fail_after_unit_commit_get: bool,
    pub fail_dir_head_put: bool,
    pub drop_dir_head_before_commit: bool,
    pub drop_dir_head_after_commit: bool,
    pub drop_workspace_head_before_commit: bool,
    pub drop_workspace_head_after_commit: bool,
    pub hold_gate_put_before_commit: bool,
    pub gate_put_waiting: bool,
    pub release_gate_put: bool,
    pub hold_manifest_ack: bool,
    pub manifest_ack_waiting: bool,
    pub release_manifest_ack: bool,
    pub fail_after_catalog_commit_get: bool,
    pub fail_after_storage_commit_get: bool,
    pub fail_storage_containers: bool,
    pub fail_legacy_containers: bool,
    pub direct_bundle_put_limit: Option<usize>,
    pub fail_storage_map: bool,
    pub fail_storage_pages: bool,
    pub fail_after_container_put_get: bool,
    pub container_put_limit: Option<usize>,
    pub ancestry_pack_put_limit: Option<usize>,
    pub fail_ancestry_index: bool,
    pub fail_after_ancestry_pack_get: bool,
    pub drop_after_ancestry_index_put: bool,
    pub fail_after_ancestry_ledger_commit_get: bool,
    pub fail_after_ancestry_delete_get: bool,
    pub pending_failed_gets: HashMap<String, usize>,
    pub change_tag_after_get: Option<String>,
    /// Synthetic publisher commits an already-authenticated newer HEAD on an exact payload GET.
    pub replace_head_on_get: Option<(String, String, (Vec<u8>, String))>,
    /// Test-only local race: occupy the absent target after receive preflight.
    pub block_local_recovery_on_get: Option<(String, std::path::PathBuf)>,
    pub max_put_bytes: usize,
    pub reject_directory_manifest_413:bool,
    pub reject_catalog_manifest_413:bool,
    pub etag: u64,
    pub locks: HashMap<String, String>,
    pub fail_second: bool,
    pub rejected: usize,
    pub successful_conditional_commits: usize,
    pub head_delay_ms: u64,
    pub head_active: usize,
    pub head_max_active: usize,
    pub ignore_probe_conditions: bool,
    /// Ordinary positive discovery by default. Adversarial tests explicitly
    /// disable this to append a malicious foreign listing.
    pub clean_listing: bool,
    /// Faults inside a successful HTTP 207 Depth:1 envelope.
    pub discovery_propstat_status: HashMap<String, u16>,
    pub discovery_resource_status: HashMap<String, u16>,
    pub discovery_ordinary_resource: bool,
    /// Append a denied duplicate href after its genuine successful row.
    pub discovery_duplicate_denial: Option<String>,
    /// Track the explicit child namespace for no-secret loopback tests.
    pub created_plaintext_namespace: bool,
}
pub struct Server {
    pub addr: String,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    pub state: Arc<Mutex<State>>,
}
impl Server {
    pub fn start() -> Self {
        Self::start_impl(false)
    }
    pub fn start_parallel() -> Self {
        Self::start_impl(true)
    }
    fn start_impl(parallel: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(State {
            fail_second: true,
            clean_listing: true,
            max_put_bytes: 10 * 1024 * 1024,
            ..State::default()
        }));
        let end = stop.clone();
        let data = state.clone();
        let handle = thread::spawn(move || {
            let mut workers: Vec<JoinHandle<()>> = vec![];
            while !end.load(Ordering::Acquire) {
                let mut i = 0;
                while i < workers.len() {
                    if workers[i].is_finished() {
                        let _ = workers.swap_remove(i).join();
                    } else {
                        i += 1;
                    }
                }
                match listener.accept() {
                    Ok((socket, _)) => {
                        if parallel {
                            let data = data.clone();
                            workers.push(thread::spawn(move || {
                                let _ = handle_connection(socket, &data);
                            }));
                        } else {
                            let _ = handle_connection(socket, &data);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
            for worker in workers {
                let _ = worker.join();
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
            state,
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.handle.take().unwrap().join().unwrap();
    }
}
fn reply(
    socket: &mut TcpStream,
    status: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    )?;
    for (k, v) in headers {
        write!(socket, "{k}: {v}\r\n")?;
    }
    write!(socket, "\r\n")?;
    socket.write_all(body)?;
    socket.flush()
}
fn handle_connection(mut socket: TcpStream, data: &Arc<Mutex<State>>) -> std::io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut line = String::new();
    let mut reader = BufReader::new(socket.try_clone()?);
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let request = line
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if request.len() < 2 {
        return Ok(());
    }
    let (method, path) = (request[0].as_str(), request[1].as_str());
    // Keep wire paths intact in files, locks, and metrics. Only relative
    // classification of operations/listings depends on the child namespace.
    let (namespace, relative_path) = if path == "/lit-plaintext-v1" {
        ("/lit-plaintext-v1", "")
    } else if path.starts_with("/lit-plaintext-v1/") {
        ("/lit-plaintext-v1", path.strip_prefix("/lit-plaintext-v1").unwrap())
    } else {
        ("", path)
    };
    let is_probe = relative_path.starts_with("/lit-sync-capability-probes/");
    let mut headers = HashMap::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    if headers.get("expect").map(String::as_str) == Some("100-continue") {
        socket.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let len = headers
        .get("content-length")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; len];
    reader.read_exact(&mut body)?;
    if method == "HEAD" && path.ends_with(".part.enc") {
        let delay = {
            let mut s = data.lock().unwrap();
            s.head_active += 1;
            s.head_max_active = s.head_max_active.max(s.head_active);
            s.head_delay_ms
        };
        thread::sleep(Duration::from_millis(delay));
        data.lock().unwrap().head_active -= 1;
    }
    let mut s = data.lock().unwrap();
    s.request_count += 1;
    let status = match method {
        "MKCOL" if path == "/lit-plaintext-v1" => {
            if s.created_plaintext_namespace
                || s.files.keys().any(|p| p.starts_with("/lit-plaintext-v1/"))
            {
                "405 Method Not Allowed"
            } else {
                s.created_plaintext_namespace = true;
                "201 Created"
            }
        }
        "MKCOL" => "201 Created",
        "PROPFIND" => {
            let units_prefix = format!("{namespace}/units/");
            let plaintext_root = namespace == "/lit-plaintext-v1"
                && matches!(relative_path, "" | "/");
            if plaintext_root && !s.created_plaintext_namespace {
                "404 Not Found"
            } else if plaintext_root {
                // The explicit create API verifies an empty Depth:1 listing
                // before publishing its public marker. Report actual self
                // plus any already populated direct members.
                let mut doc = String::from(
                    r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>/lit-plaintext-v1/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"#,
                );
                let mut direct = std::collections::BTreeMap::<&str, bool>::new();
                for child in s.files.keys().filter_map(|p| p.strip_prefix("/lit-plaintext-v1/")) {
                    if let Some((name, _)) = child.split_once('/') {
                        direct.insert(name, true);
                    } else {
                        direct.entry(child).or_insert(false);
                    }
                }
                for (name, collection) in direct {
                    let ty = if collection { "<D:collection/>" } else { "" };
                    doc.push_str(&format!("<D:response><D:href>/lit-plaintext-v1/{name}</D:href><D:propstat><D:prop><D:resourcetype>{ty}</D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"));
                }
                doc.push_str("</D:multistatus>");
                return reply(&mut socket, "207 Multi-Status", &[("Content-Type", "application/xml")], doc.as_bytes());
            } else if !matches!(relative_path, "/units/" | "/units") {
                "404 Not Found"
            } else {
                let ids = s
                    .files
                    .keys()
                    .filter_map(|p| p.strip_prefix(&units_prefix))
                    .filter_map(|p| p.split_once('/').map(|(id, _)| id))
                    .collect::<BTreeSet<_>>();
                let mut doc = format!(
                    r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>{units_prefix}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"#,
                );
                for id in ids {
                    if let Some(code) = s.discovery_resource_status.get(id) {
                        doc.push_str(&format!("<D:response><D:href>{units_prefix}{id}/</D:href><D:status>HTTP/1.1 {code} Injected failure</D:status></D:response>"));
                    } else if let Some(code) = s.discovery_propstat_status.get(id) {
                        doc.push_str(&format!("<D:response><D:href>{units_prefix}{id}/</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 {code} Injected failure</D:status></D:propstat></D:response>"));
                    } else {
                        doc.push_str(&format!("<D:response><D:href>{units_prefix}{id}/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"));
                    }
                }
                if let Some(id) = &s.discovery_duplicate_denial {
                    doc.push_str(&format!("<D:response><D:href>{units_prefix}{id}/</D:href><D:status>HTTP/1.1 403 Injected duplicate failure</D:status></D:response>"));
                }
                if s.discovery_ordinary_resource {
                    doc.push_str(&format!("<D:response><D:href>{units_prefix}ordinary.txt</D:href><D:propstat><D:prop><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"));
                }
                // Malicious listing entry cannot cause an external GET.
                if !s.clean_listing {
                    doc.push_str("<D:response><D:href>https://untrusted.example/units/evil/</D:href></D:response>");
                }
                doc.push_str("</D:multistatus>");
                return reply(
                    &mut socket,
                    "207 Multi-Status",
                    &[("Content-Type", "application/xml")],
                    doc.as_bytes(),
                );
            }
        }
        "GET" => {
            if let Some(pending) = s.pending_failed_gets.get_mut(path) {
                if *pending > 0 {
                    *pending -= 1;
                    return reply(&mut socket, "500 Internal Server Error", &[], b"");
                }
            }
            if let Some(length) = s.files.get(path).map(|(data, _)| data.len()) {
                if let Some(range) = headers.get("range") {
                    s.range_requests += 1;
                    if s.range_mode != 0 {
                        let (start, end) = range
                            .strip_prefix("bytes=")
                            .unwrap()
                            .split_once('-')
                            .unwrap();
                        let start = start.parse::<usize>().unwrap();
                        let end = end.parse::<usize>().unwrap();
                        let (bytes, tag) = s.files.get(path).unwrap();
                        if headers.get("if-match") != Some(tag) {
                            return reply(&mut socket, "412 Precondition Failed", &[], b"");
                        }
                        if end >= length || start > end {
                            return reply(&mut socket, "416 Range Not Satisfiable", &[], b"");
                        }
                        let mut part = bytes[start..=end].to_vec();
                        let tag = tag.clone();
                        if s.range_mode == 3 {
                            part[0] ^= 1;
                        }
                        let content_range = if s.range_mode == 2 {
                            format!("bytes {}-{}/{length}", start + 1, end)
                        } else {
                            format!("bytes {start}-{end}/{length}")
                        };
                        s.get_body_bytes += part.len() as u64;
                        s.range_body_bytes += part.len() as u64;
                        *s.gets.entry(path.into()).or_default() += 1;
                        return reply(
                            &mut socket,
                            "206 Partial Content",
                            &[("ETag", &tag), ("Content-Range", &content_range)],
                            &part,
                        );
                    }
                }
                *s.gets.entry(path.into()).or_default() += 1;
                s.get_body_bytes += length as u64;
                if s.block_local_recovery_on_get.as_ref().is_some_and(|(trigger, _)| trigger == path) {
                    let (_, blocker) = s.block_local_recovery_on_get.take().unwrap();
                    std::fs::create_dir(&blocker).expect("synthetic local recovery blocker");
                }
                if s.replace_head_on_get.as_ref().is_some_and(|(trigger, _, _)| trigger == path) {
                    let (_, head_path, newer_head) = s.replace_head_on_get.take().unwrap();
                    s.files.insert(head_path, newer_head);
                }
                if s.change_tag_after_get.as_deref() == Some(path) {
                    s.change_tag_after_get = None;
                    let (bytes, tag) = s.files.get_mut(path).unwrap();
                    let prior_tag =
                        std::mem::replace(tag, "\"synthetic-changed-after-read\"".into());
                    return reply(&mut socket, "200 OK", &[("ETag", &prior_tag)], bytes);
                }
                let (bytes, tag) = s.files.get(path).unwrap();
                return reply(&mut socket, "200 OK", &[("ETag", tag)], bytes);
            }
            "404 Not Found"
        }
        "HEAD" => {
            if let Some(n) = s.pending_failed_heads.get_mut(path) {
                if *n > 0 {
                    *n -= 1;
                    return reply(&mut socket, "500 Internal Server Error", &[], b"");
                }
            }
            *s.heads.entry(path.into()).or_default() += 1;
            if let Some((bytes, tag)) = s.files.get(path) {
                if headers.get("if-match").is_some_and(|x| x != tag) {
                    return reply(&mut socket, "412 Precondition Failed", &[], b"");
                }
                // HEAD includes representation length but absolutely no body.
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\nETag: {tag}\r\n\r\n",bytes.len())?;
                return socket.flush();
            }
            "404 Not Found"
        }
        "PUT" => {
            s.put_body_bytes += len as u64;
            if path.ends_with("/DIRHEAD.enc") && s.hold_gate_put_before_commit {
                s.hold_gate_put_before_commit = false;
                s.gate_put_waiting = true;
                drop(s);
                let deadline = std::time::Instant::now() + Duration::from_secs(30);
                while !data.lock().unwrap().release_gate_put && std::time::Instant::now() < deadline
                {
                    thread::sleep(Duration::from_millis(10));
                }
                // Simulate the interrupted request not committing. No
                // bytes or pointer touched, parent may kill blocked client.
                return Ok(());
            }
            if (path.ends_with("/DIRHEAD.enc") && s.drop_dir_head_before_commit) ||
                (path.starts_with("/litshop-workspaces-v1/") && path.ends_with("/HEAD.json") &&
                 s.files.contains_key(path) && s.drop_workspace_head_before_commit) {
                // Actual TCP response lost; do not mutate remote file.
                return Ok(());
            }
            // Emulate a proxy that caps the entire encrypted request at 10 MiB.
            if len > s.max_put_bytes
                || (s.reject_directory_manifest_413 && relative_path.starts_with("/units/") && path.ends_with("/manifest.enc"))
                || (s.reject_catalog_manifest_413 && relative_path.starts_with("/catalog/commits/"))
                || (path.contains("/storage/ancestry-staging/v1/")
                    && path.contains("/packs/")
                    && s.ancestry_pack_put_limit.is_some_and(|limit| len > limit))
                || (path.contains("/storage/v4/direct-bundles/")
                    && s.direct_bundle_put_limit.is_some_and(|limit| len > limit))
                || ((path.contains("/storage/v3/containers/")
                    || path.contains("/storage/v4/direct-bundles/"))
                    && s.container_put_limit.is_some_and(|limit| len > limit))
            {
                s.rejected += 1;
                "413 Payload Too Large"
            } else if (s.fail_ancestry_index
                && path.contains("/storage/ancestry-staging/v1/")
                && path.ends_with("/index.enc"))
                || (s.fail_dir_head_put && path.ends_with("/DIRHEAD.enc"))
                || (s.fail_storage_map && path.contains("/storage/v3/maps/"))
                || (s.fail_storage_pages && path.contains("/storage/v3/pages/"))
                || (s.fail_legacy_containers && path.contains("/storage/v3/containers/"))
                || (s.fail_storage_containers
                    && (path.contains("/storage/v3/containers/")
                        || path.contains("/storage/v4/direct-bundles/")))
                || (s.fail_second && path.ends_with("000000000001.part.enc"))
                || (s.fail_directory_parts
                    && path.contains("/files/")
                    && path.ends_with(".part.enc"))
            {
                "500 Internal Server Error"
            } else if is_probe {
                let existing = s.files.get(path);
                let wrong_create = headers.get("if-none-match").map(String::as_str) == Some("*")
                    && existing.is_some();
                let wrong_tag = headers
                    .get("if-match")
                    .is_some_and(|v| existing.map(|(_, tag)| tag) != Some(v));
                let wrong_lock = s
                    .locks
                    .get(path)
                    .is_some_and(|t| headers.get("if") != Some(&format!("({t})")));
                if !s.ignore_probe_conditions && (wrong_create || wrong_tag) {
                    "412 Precondition Failed"
                } else if !s.ignore_probe_conditions && wrong_lock {
                    "423 Locked"
                } else {
                    s.etag += 1;
                    let tag = format!("\"{}\"", s.etag);
                    s.files.insert(path.into(), (body, tag));
                    "201 Created"
                }
            } else if headers.get("if-none-match").map(String::as_str) == Some("*")
                && s.files.contains_key(path)
            {
                "412 Precondition Failed"
            } else if (path.ends_with("HEAD.enc") || path.contains("/storage/ancestry-reclaim/v1/") ||
                (path.starts_with("/litshop-workspaces-v1/") && path.ends_with("/HEAD.json")))
                && s.files.contains_key(path)
            {
                let valid_tag = s.files.get(path).map(|(_, tag)| tag) == headers.get("if-match");
                let valid_lock = s.locks.get(path).map(|t| format!("({t})"))
                    == headers.get("if").cloned()
                    && s.locks.contains_key(path);
                if !valid_tag {
                    "412 Precondition Failed"
                } else if !valid_lock {
                    "423 Locked"
                } else {
                    s.etag += 1;
                    let tag = format!("\"{}\"", s.etag);
                    s.files.insert(path.into(), (body, tag));
                    *s.puts.entry(path.into()).or_default() += 1;
                    s.successful_conditional_commits += 1;
                    if path.contains("/storage/ancestry-reclaim/v1/")
                        && s.fail_after_ancestry_ledger_commit_get
                    {
                        s.fail_after_ancestry_ledger_commit_get = false;
                        s.pending_failed_gets.insert(path.into(), 3);
                    }
                    if relative_path == "/catalog/CATALOGHEAD.enc" && s.fail_after_catalog_commit_get {
                        s.fail_after_catalog_commit_get = false;
                        s.pending_failed_gets.insert(path.to_owned(), 1);
                    } else if path.ends_with("/STORAGEHEAD.enc") && s.fail_after_storage_commit_get
                    {
                        s.fail_after_storage_commit_get = false;
                        s.pending_failed_gets.insert(path.to_owned(), 1);
                    } else if path.ends_with("/DIRHEAD.enc") && s.fail_after_unit_commit_get {
                        s.fail_after_unit_commit_get = false;
                        s.pending_failed_gets.insert(path.to_owned(), 1);
                    }
                    if (path.ends_with("/DIRHEAD.enc") && s.drop_dir_head_after_commit) ||
                       (path.starts_with("/litshop-workspaces-v1/") && path.ends_with("/HEAD.json") && s.drop_workspace_head_after_commit) {
                        s.drop_dir_head_after_commit = false;
                        s.drop_workspace_head_after_commit = false;
                        // Commit really happened, then sever the socket.
                        return Ok(());
                    }
                    "204 No Content"
                }
            } else {
                s.etag += 1;
                let tag = format!("\"{}\"", s.etag);
                s.files.insert(path.into(), (body, tag));
                *s.puts.entry(path.into()).or_default() += 1;
                if path.contains("/revisions/")
                    && (path.ends_with("/manifest.enc") || (path.starts_with("/litshop-workspaces-v1/") && path.ends_with("/manifest.json")))
                    && s.hold_manifest_ack
                {
                    s.hold_manifest_ack = false;
                    s.manifest_ack_waiting = true;
                    drop(s);
                    let deadline = std::time::Instant::now() + Duration::from_secs(30);
                    while !data.lock().unwrap().release_manifest_ack
                        && std::time::Instant::now() < deadline
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    return reply(&mut socket, "201 Created", &[], b"");
                }
                if path.contains("/storage/ancestry-staging/v1/")
                    && path.contains("/packs/")
                    && s.fail_after_ancestry_pack_get
                {
                    s.fail_after_ancestry_pack_get = false;
                    s.pending_failed_gets.insert(path.into(), 9);
                }
                if path.contains("/storage/ancestry-staging/v1/")
                    && path.ends_with("/index.enc")
                    && s.drop_after_ancestry_index_put
                {
                    s.drop_after_ancestry_index_put = false;
                    return Ok(());
                }
                if (path.contains("/storage/v3/containers/")
                    || path.contains("/storage/v4/direct-bundles/"))
                    && s.fail_after_container_put_get
                {
                    s.fail_after_container_put_get = false;
                    s.pending_failed_gets.insert(path.into(), 9);
                }
                "201 Created"
            }
        }
        "LOCK" => {
            if s.fail_catalog_lock && relative_path == "/catalog/CATALOGHEAD.enc" {
                "423 Locked"
            } else if s.locks.contains_key(path) {
                if len == 0
                    && s.locks
                        .get(path)
                        .is_some_and(|token| headers.get("if") == Some(&format!("({token})")))
                {
                    let token = s.locks.get(path).unwrap();
                    return reply(
                        &mut socket,
                        "200 OK",
                        &[("Lock-Token", token), ("Timeout", "Second-300")],
                        b"",
                    );
                }
                "423 Locked"
            } else {
                let token = "<opaquelocktoken:fixture>".to_string();
                s.locks.insert(path.into(), token.clone());
                return reply(&mut socket, "200 OK", &[("Lock-Token", &token)], b"");
            }
        }
        "UNLOCK" => {
            if s.locks.get(path) == headers.get("lock-token") && s.locks.contains_key(path) {
                s.locks.remove(path);
                "204 No Content"
            } else {
                "409 Conflict"
            }
        }
        "DELETE" if is_probe || s.allow_reclaim_delete => {
            s.delete_paths.push(path.into());
            let locked = s
                .locks
                .get(path)
                .is_some_and(|t| headers.get("if") != Some(&format!("({t})")));
            let stale = headers
                .get("if-match")
                .is_some_and(|v| s.files.get(path).map(|(_, t)| t) != Some(v));
            if stale && !s.ignore_delete_condition {
                "412 Precondition Failed"
            } else if locked {
                "423 Locked"
            } else if s.files.remove(path).is_some() {
                s.locks.remove(path);
                if (path.contains("/storage/v3/maps/") || path.contains("/storage/v3/pages/"))
                    && s.fail_after_ancestry_delete_get
                {
                    s.fail_after_ancestry_delete_get = false;
                    s.pending_failed_gets.insert(path.into(), 3);
                }
                if !is_probe
                    && s.pause_reclaim_delete_ack_ms > 0
                {
                    let delay = s.pause_reclaim_delete_ack_ms;
                    s.pause_reclaim_delete_ack_ms = 0;
                    drop(s);
                    thread::sleep(Duration::from_millis(delay));
                    return Ok(()); // parent can kill worker while DELETE ACK is withheld
                }
                if !is_probe
                    && s.fail_after_reclaim_delete_head
                {
                    s.fail_after_reclaim_delete_head = false;
                    s.pending_failed_heads.insert(path.into(), 1);
                    return Ok(()); // actual lost DELETE response, then failed confirmation
                }
                "204 No Content"
            } else {
                "404 Not Found"
            }
        }
        "DELETE" => {
            s.delete_paths.push(path.into());
            "405 Method Not Allowed"
        }
        _ => "405 Method Not Allowed",
    };
    reply(&mut socket, status, &[], b"")
}
