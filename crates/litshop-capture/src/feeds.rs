//! Persisted, device-local subscriptions scoped to a single native library.
//! Feed URLs/validators may contain private configuration and are never part of
//! shared literature units. Imported entries become ordinary self-contained units.
//! Every mutating API takes the core's exclusive Library writer, so the local
//! generation files cannot be concurrently committed by two app processes.
use super::{csl_record, parse_feed, FeedEntry};
use anyhow::{anyhow, bail, ensure, Context, Result};
use litshop_core::Library;
use reqwest::{
    header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED},
    StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

const FORMAT: u32 = 1;
const MAX_STATE: u64 = 64 * 1024 * 1024;
const MAX_FEED: u64 = 16 * 1024 * 1024;
const MAX_SUBSCRIPTIONS: usize = 256;
const MAX_ENTRIES: usize = 50_000;
const KEEP_GENERATIONS: usize = 4;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn digest(s: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(s.as_ref()))
}
fn feed_url(input: &str) -> Result<Url> {
    let mut url = Url::parse(input.trim())?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "feed URL must be HTTP(S) without embedded user/password"
    );
    url.set_fragment(None);
    ensure!(url.as_str().len() <= 8192, "feed URL too long");
    Ok(url)
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionEntry {
    pub id: String,
    pub record: FeedEntry,
    pub read: bool,
    pub first_seen: u64,
    pub last_seen: u64,
    pub imported_unit_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    pub url: String,
    pub title: String,
    pub enabled: bool,
    pub created: u64,
    pub last_checked: Option<u64>,
    pub last_success: Option<u64>,
    pub last_error: Option<String>,
    pub failures: u32,
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    last_modified: Option<String>,
    entries: BTreeMap<String, SubscriptionEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionSummary {
    pub id: String,
    pub title: String,
    pub url: String,
    pub enabled: bool,
    pub entries: usize,
    pub unread: usize,
    pub imported: usize,
    pub last_checked: Option<u64>,
    pub last_success: Option<u64>,
    pub last_error: Option<String>,
    pub failures: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefreshReport {
    pub subscription_id: String,
    pub checked_at: u64,
    pub status: String,
    pub new_entries: usize,
    pub updated_entries: usize,
    pub total_entries: usize,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct FeedState {
    format_version: u32,
    generation: u64,
    subscriptions: BTreeMap<String, Subscription>,
}
#[derive(Debug, Serialize, Deserialize)]
struct Envelope {
    format_version: u32,
    sha256: String,
    state: FeedState,
}
struct Store {
    dir: PathBuf,
    state: FeedState,
    max_generation: u64,
    diagnostics: Vec<String>,
}
fn checked_directory(root: &Path, path: &Path) -> Result<()> {
    if path.exists() {
        let m = fs::symlink_metadata(path)?;
        ensure!(
            m.is_dir() && !m.file_type().is_symlink(),
            "invalid feed-state directory"
        );
        ensure!(
            path.canonicalize()?.starts_with(root),
            "feed-state path escapes library"
        );
    } else {
        fs::create_dir(path)?;
    }
    Ok(())
}
fn dir(root: &Path, create: bool) -> Result<Option<PathBuf>> {
    let root = root.canonicalize()?;
    let device = root.join("device");
    let folder = device.join("feed-subscriptions");
    if !create && !folder.exists() {
        return Ok(None);
    }
    checked_directory(&root, &device)?;
    checked_directory(&root, &folder)?;
    Ok(Some(folder))
}
fn generations(path: &Path) -> Result<Vec<(u64, PathBuf)>> {
    let mut entries = vec![];
    for e in fs::read_dir(path)? {
        let e = e?;
        let n = e.file_name();
        let Some(s) = n.to_str() else { continue };
        if let Some(v) = s
            .strip_prefix("state-")
            .and_then(|x| x.strip_suffix(".json"))
            .and_then(|x| x.parse::<u64>().ok())
        {
            ensure!(
                e.file_type()?.is_file() && !e.file_type()?.is_symlink(),
                "invalid state generation file"
            );
            entries.push((v, e.path()));
        }
    }
    entries.sort_unstable_by_key(|(n, _)| std::cmp::Reverse(*n));
    Ok(entries)
}
fn read_generation(path: &Path, n: u64) -> Result<FeedState> {
    let mut bytes = vec![];
    fs::File::open(path)?
        .take(MAX_STATE + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_STATE, "feed generation too large");
    let raw: serde_json::Value = serde_json::from_slice(&bytes)?;
    let version = raw
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| anyhow!("invalid feed-state format"))?;
    ensure!(
        version == FORMAT as u64,
        "unsupported future feed-state format {version}"
    );
    let envelope: Envelope = serde_json::from_value(raw)?;
    ensure!(
        envelope.state.format_version == FORMAT && envelope.state.generation == n,
        "feed-state generation/version mismatch"
    );
    ensure!(
        digest(serde_json::to_vec(&envelope.state)?) == envelope.sha256,
        "feed-state checksum mismatch"
    );
    Ok(envelope.state)
}
impl Store {
    fn open(library: &Library, create: bool) -> Result<Option<Self>> {
        let Some(dir) = dir(library.root(), create)? else {
            return Ok(None);
        };
        let generations = generations(&dir)?;
        let max_generation = generations.first().map(|(g, _)| *g).unwrap_or(0);
        let mut diagnostics = vec![];
        if generations.is_empty() {
            return Ok(Some(Self {
                dir,
                state: FeedState {
                    format_version: FORMAT,
                    generation: 0,
                    subscriptions: BTreeMap::new(),
                },
                max_generation,
                diagnostics,
            }));
        }
        for (n, path) in generations {
            match read_generation(&path, n) {
                Ok(state) => {
                    return Ok(Some(Self {
                        dir,
                        state,
                        max_generation,
                        diagnostics,
                    }))
                }
                Err(e) => {
                    if e.to_string().contains("unsupported future") {
                        return Err(e);
                    }
                    diagnostics.push(format!("feed-state generation {n} invalid, preserved: {e}"));
                }
            }
        }
        bail!("all retained subscription-state generations are invalid; refusing to overwrite history")
    }
    fn save(&mut self) -> Result<()> {
        self.state.generation = self
            .max_generation
            .checked_add(1)
            .ok_or_else(|| anyhow!("feed generation overflow"))?;
        let envelope = Envelope {
            format_version: FORMAT,
            sha256: digest(serde_json::to_vec(&self.state)?),
            state: self.state.clone(),
        };
        let bytes = serde_json::to_vec(&envelope)?;
        ensure!(
            bytes.len() as u64 <= MAX_STATE,
            "feed-state limit reached; existing history retained"
        );
        let final_path = self
            .dir
            .join(format!("state-{:020}.json", self.state.generation));
        ensure!(!final_path.exists(), "feed generation already exists");
        let mut temporary = tempfile::NamedTempFile::new_in(&self.dir)?;
        temporary.write_all(&bytes)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist_noclobber(&final_path)
            .map_err(|e| e.error)?;
        #[cfg(unix)]
        fs::File::open(&self.dir)?.sync_all()?;
        self.max_generation = self.state.generation;
        // Retain at least 4 *valid* generations; corrupted generations remain for
        // diagnosis and are never silently erased by automatic cleanup.
        let mut valid = 0;
        for (n, path) in generations(&self.dir)? {
            if read_generation(&path, n).is_ok() {
                valid += 1;
                if valid > KEEP_GENERATIONS {
                    let _ = fs::remove_file(path);
                }
            }
        }
        Ok(())
    }
}
fn summary(s: &Subscription) -> SubscriptionSummary {
    SubscriptionSummary {
        id: s.id.clone(),
        title: s.title.clone(),
        url: s.url.clone(),
        enabled: s.enabled,
        entries: s.entries.len(),
        unread: s.entries.values().filter(|e| !e.read).count(),
        imported: s
            .entries
            .values()
            .filter(|e| e.imported_unit_id.is_some())
            .count(),
        last_checked: s.last_checked,
        last_success: s.last_success,
        last_error: s.last_error.clone(),
        failures: s.failures,
    }
}
/// Local-only diagnostics, including recovery from a corrupt latest generation.
pub fn feed_diagnostics(library: &Library) -> Result<Vec<String>> {
    Ok(Store::open(library, false)?
        .map(|s| s.diagnostics)
        .unwrap_or_default())
}
pub fn list_feeds(library: &Library) -> Result<Vec<SubscriptionSummary>> {
    Ok(Store::open(library, false)?
        .map(|s| s.state.subscriptions.values().map(summary).collect())
        .unwrap_or_default())
}
pub fn subscribe(
    library: &mut Library,
    url: &str,
    title: Option<&str>,
) -> Result<SubscriptionSummary> {
    let url = feed_url(url)?;
    let title_explicit = title.is_some();
    let title = title
        .unwrap_or_else(|| url.host_str().unwrap_or("Feed"))
        .trim();
    ensure!(
        !title.is_empty() && title.len() <= 1024,
        "invalid subscription title"
    );
    let id = digest(url.as_str());
    let mut store = Store::open(library, true)?.unwrap();
    if let Some(s) = store.state.subscriptions.get_mut(&id) {
        s.enabled = true;
        if title_explicit {
            s.title = title.to_owned();
        }
        let result = summary(s);
        store.save()?;
        return Ok(result);
    }
    ensure!(
        store.state.subscriptions.len() < MAX_SUBSCRIPTIONS,
        "subscription limit reached"
    );
    let s = Subscription {
        id: id.clone(),
        url: url.to_string(),
        title: title.to_owned(),
        enabled: true,
        created: now(),
        last_checked: None,
        last_success: None,
        last_error: None,
        failures: 0,
        etag: None,
        last_modified: None,
        entries: BTreeMap::new(),
    };
    let result = summary(&s);
    store.state.subscriptions.insert(id, s);
    store.save()?;
    Ok(result)
}
pub fn set_enabled(library: &mut Library, id: &str, enabled: bool) -> Result<SubscriptionSummary> {
    let mut store = Store::open(library, false)?.ok_or_else(|| anyhow!("no subscriptions"))?;
    let s = store
        .state
        .subscriptions
        .get_mut(id)
        .ok_or_else(|| anyhow!("subscription not found"))?;
    s.enabled = enabled;
    let result = summary(s);
    store.save()?;
    Ok(result)
}
pub fn entries(library: &Library, id: &str, unread_only: bool) -> Result<Vec<SubscriptionEntry>> {
    let store = Store::open(library, false)?.ok_or_else(|| anyhow!("no subscriptions"))?;
    let s = store
        .state
        .subscriptions
        .get(id)
        .ok_or_else(|| anyhow!("subscription not found"))?;
    let mut entries = s
        .entries
        .values()
        .filter(|e| !unread_only || !e.read)
        .cloned()
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| {
        b.record
            .published
            .cmp(&a.record.published)
            .then_with(|| b.first_seen.cmp(&a.first_seen))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(entries)
}
pub fn mark_read(
    library: &mut Library,
    id: &str,
    entry_id: &str,
    read: bool,
) -> Result<SubscriptionEntry> {
    let mut store = Store::open(library, false)?.ok_or_else(|| anyhow!("no subscriptions"))?;
    let entry = store
        .state
        .subscriptions
        .get_mut(id)
        .and_then(|s| s.entries.get_mut(entry_id))
        .ok_or_else(|| anyhow!("subscription entry not found"))?;
    entry.read = read;
    let result = entry.clone();
    store.save()?;
    Ok(result)
}
fn entry_key(subscription: &str, e: &FeedEntry) -> String {
    let identity = if !e.id.trim().is_empty() {
        e.id.clone()
    } else if let Some(s) = &e.url {
        s.clone()
    } else {
        format!("{}\n{}", e.title, e.published.as_deref().unwrap_or(""))
    };
    digest(format!("{subscription}\n{identity}"))
}
fn canonical_article_url(raw: Option<&str>, base: &Url) -> Option<String> {
    let mut u = base.join(raw?).ok()?;
    if !matches!(u.scheme(), "http" | "https") || !u.username().is_empty() || u.password().is_some()
    {
        return None;
    }
    u.set_fragment(None);
    Some(u.to_string())
}
fn fetch(s: &Subscription) -> Result<(Option<Vec<FeedEntry>>, Option<String>, Option<String>)> {
    let url = feed_url(&s.url)?;
    let origin = url.origin();
    let host = url.host_str().unwrap().to_owned();
    // Explicitly configured source only: refuse an unexpected cross-origin
    // redirect rather than making a hidden second subscription/credential hop.
    let client = super::metadata_http_client_builder()?
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(move |a| {
            let u = a.url();
            if a.previous().len() >= 4 {
                return a.error("too many feed redirects");
            }
            if u.origin() == origin
                || u.scheme() == "https"
                    && u.host_str() == Some(host.as_str())
                    && a.previous().first().is_some_and(|p| p.scheme() == "http")
            {
                a.follow()
            } else {
                a.error("feed redirected to another origin; configure the new URL explicitly")
            }
        }))
        .user_agent("litshop/0.2 feed reader")
        .build()?;
    let mut request = client.get(url);
    if let Some(value) = &s.etag {
        request = request.header(IF_NONE_MATCH, value);
    }
    if let Some(value) = &s.last_modified {
        request = request.header(IF_MODIFIED_SINCE, value);
    }
    let response = request.send().map_err(|e| e.without_url())?;
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok((None, s.etag.clone(), s.last_modified.clone()));
    }
    let response = response.error_for_status().map_err(|e| e.without_url())?;
    let actual_url = response.url().clone();
    let h = |key| {
        response
            .headers()
            .get(key)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.len() <= 4096)
            .map(str::to_owned)
    };
    let etag = h(ETAG);
    let last_modified = h(LAST_MODIFIED);
    ensure!(
        response.content_length().unwrap_or(0) <= MAX_FEED,
        "feed response too large"
    );
    let mut bytes = vec![];
    response.take(MAX_FEED + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_FEED, "feed response too large");
    let mut entries = parse_feed(&bytes)?;
    for e in &mut entries {
        e.url = canonical_article_url(e.url.as_deref(), &actual_url);
    }
    Ok((Some(entries), etag, last_modified))
}
/// Explicit refresh only. Failures are recorded and return `status:"failed"`
/// without discarding the last good feed entries or conditional validators.
pub fn refresh(library: &mut Library, id: &str) -> Result<RefreshReport> {
    let mut store = Store::open(library, false)?.ok_or_else(|| anyhow!("no subscriptions"))?;
    let s = store
        .state
        .subscriptions
        .get(id)
        .ok_or_else(|| anyhow!("subscription not found"))?;
    ensure!(s.enabled, "subscription disabled; enable explicitly first");
    let checked = now();
    let fetched = fetch(s);
    let total_before: usize = store
        .state
        .subscriptions
        .values()
        .map(|s| s.entries.len())
        .sum();
    let s = store.state.subscriptions.get_mut(id).unwrap();
    s.last_checked = Some(checked);
    let mut report = RefreshReport {
        subscription_id: id.to_owned(),
        checked_at: checked,
        status: "unchanged".into(),
        new_entries: 0,
        updated_entries: 0,
        total_entries: s.entries.len(),
        error: None,
    };
    match fetched {
        Ok((None, _, _)) => {
            s.last_success = Some(checked);
            s.last_error = None;
            s.failures = 0;
        }
        Ok((Some(records), etag, last_modified)) => {
            let mut unique = BTreeMap::new();
            for e in records {
                unique.entry(entry_key(id, &e)).or_insert(e);
            }
            let new_count = unique
                .keys()
                .filter(|k| !s.entries.contains_key(*k))
                .count();
            if total_before.saturating_add(new_count) > MAX_ENTRIES {
                let msg = "feed history limit reached; existing entries retained".to_owned();
                s.last_error = Some(msg.clone());
                s.failures = s.failures.saturating_add(1);
                report.error = Some(msg);
                report.status = "failed".into();
            } else {
                for (entry_id, record) in unique {
                    if let Some(e) = s.entries.get_mut(&entry_id) {
                        if serde_json::to_vec(&e.record)? != serde_json::to_vec(&record)? {
                            report.updated_entries += 1;
                            e.record = record;
                        }
                        e.last_seen = checked;
                    } else {
                        s.entries.insert(
                            entry_id.clone(),
                            SubscriptionEntry {
                                id: entry_id,
                                record,
                                read: false,
                                first_seen: checked,
                                last_seen: checked,
                                imported_unit_id: None,
                            },
                        );
                        report.new_entries += 1;
                    }
                }
                s.last_success = Some(checked);
                s.last_error = None;
                s.failures = 0;
                s.etag = etag;
                s.last_modified = last_modified;
                report.total_entries = s.entries.len();
                report.status = if report.new_entries > 0 || report.updated_entries > 0 {
                    "updated"
                } else {
                    "unchanged"
                }
                .into();
            }
        }
        Err(e) => {
            let msg = e.to_string();
            s.last_error = Some(msg.clone());
            s.failures = s.failures.saturating_add(1);
            report.error = Some(msg);
            report.status = "failed".into();
        }
    }
    store.save()?;
    Ok(report)
}
/// User-selected entry import. Idempotent across retries and even a crash after
/// native unit commit but before subscription generation publication.
pub fn import_entry(library: &mut Library, id: &str, entry_id: &str) -> Result<String> {
    let mut store = Store::open(library, false)?.ok_or_else(|| anyhow!("no subscriptions"))?;
    let sub = store
        .state
        .subscriptions
        .get(id)
        .ok_or_else(|| anyhow!("subscription not found"))?;
    let entry = sub
        .entries
        .get(entry_id)
        .ok_or_else(|| anyhow!("subscription entry missing"))?;
    if let Some(unit) = &entry.imported_unit_id {
        library.load(unit).with_context(||"Entry was already imported but its unit is no longer visible; restore the deleted unit rather than silently recreate it")?;
        return Ok(unit.clone());
    }
    let source_key = entry.id.clone();
    let article_key = entry.record.url.as_deref().map(digest);
    let mut unit = None;
    for item in library.list()? {
        let m = library.load(&item.id)?;
        let x = &m.metadata.extra;
        if x.get("feed_entry_key") == Some(&source_key)
            || article_key
                .as_ref()
                .is_some_and(|k| x.get("feed_article_key") == Some(k))
        {
            unit = Some(m.id);
            break;
        }
    }
    let unit = if let Some(unit) = unit {
        unit
    } else {
        let e = &entry.record;
        let mut r = csl_record(
            &json!({"title":e.title,"type":"webpage","date":e.published,"URL":e.url,"abstract":e.summary,"author":e.authors.iter().map(|a|json!({"literal":a})).collect::<Vec<_>>() }),
        )?;
        r.metadata.extra.insert("feed_entry_key".into(), source_key);
        if let Some(k) = article_key {
            r.metadata.extra.insert("feed_article_key".into(), k);
        }
        library.create_with_metadata(&r.title, r.metadata)?
    };
    store
        .state
        .subscriptions
        .get_mut(id)
        .unwrap()
        .entries
        .get_mut(entry_id)
        .unwrap()
        .imported_unit_id = Some(unit.clone());
    store.save()?;
    Ok(unit)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn atom(title: &str, additional: bool) -> String {
        format!("<feed xmlns=\"http://www.w3.org/2005/Atom\"><title>Fixture</title><id>urn:feed</id><updated>2024-01-01T00:00:00Z</updated><entry><title>{title}</title><id>urn:item1</id><updated>2024-01-01T00:00:00Z</updated><link href=\"https://example.org/paper1\"/></entry>{}</feed>",if additional{"<entry><title>New article</title><id>urn:item2</id><updated>2024-01-02T00:00:00Z</updated><link href=\"https://example.org/paper2\"/></entry>"}else{""})
    }
    #[test]
    fn persisted_conditional_refresh_read_state_and_idempotent_import() -> Result<()> {
        let s = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let url = format!("http://{}/feed", s.server_addr().to_ip().unwrap());
        let worker = std::thread::spawn(move || -> Result<()> {
            for n in 0..4 {
                let req = s.recv()?;
                if n > 0 {
                    assert!(req.headers().iter().any(|h| h.field.equiv("If-None-Match")));
                }
                let (status, body, etag) = match n {
                    0 => (200, atom("Article", false), Some("\"v1\"")),
                    1 => (304, String::new(), None),
                    2 => (200, atom("Updated article", true), Some("\"v2\"")),
                    _ => (500, String::new(), None),
                };
                let mut response = tiny_http::Response::from_string(body).with_status_code(status);
                if let Some(tag) = etag {
                    response.add_header(tiny_http::Header::from_bytes("ETag", tag).unwrap());
                }
                req.respond(response)?;
            }
            Ok(())
        });
        let root = tempfile::tempdir()?;
        let mut library = Library::open(root.path())?;
        let sub = subscribe(&mut library, &url, Some("Reader"))?;
        assert_eq!(sub.unread, 0);
        assert_eq!(subscribe(&mut library, &url, None)?.id, sub.id);
        let first = refresh(&mut library, &sub.id)?;
        assert_eq!(first.new_entries, 1);
        let entry = entries(&library, &sub.id, true)?[0].clone();
        mark_read(&mut library, &sub.id, &entry.id, true)?;
        assert!(entries(&library, &sub.id, true)?.is_empty());
        let imported = import_entry(&mut library, &sub.id, &entry.id)?;
        assert_eq!(import_entry(&mut library, &sub.id, &entry.id)?, imported);
        assert_eq!(library.list()?.len(), 1);
        assert_eq!(refresh(&mut library, &sub.id)?.status, "unchanged");
        let changed = refresh(&mut library, &sub.id)?;
        assert_eq!(changed.updated_entries, 1);
        assert_eq!(changed.new_entries, 1);
        assert_eq!(entries(&library, &sub.id, true)?.len(), 1);
        assert_eq!(refresh(&mut library, &sub.id)?.status, "failed");
        assert_eq!(entries(&library, &sub.id, false)?.len(), 2);
        worker.join().unwrap()?;
        set_enabled(&mut library, &sub.id, false)?;
        assert!(refresh(&mut library, &sub.id).is_err());
        drop(library);
        let library = Library::open(root.path())?;
        let summary = list_feeds(&library)?;
        assert_eq!(summary[0].unread, 1);
        assert_eq!(summary[0].imported, 1);
        assert_eq!(summary[0].failures, 1);
        assert!(summary[0].last_error.is_some());
        assert_eq!(library.list()?.len(), 1);
        Ok(())
    }
    #[test]
    fn damaged_generation_falls_back_to_valid_history() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut library = Library::open(root.path())?;
        let sub = subscribe(&mut library, "https://example.org/feed", None)?;
        set_enabled(&mut library, &sub.id, false)?;
        let path = dir(library.root(), false)?.unwrap();
        let gen = generations(&path)?;
        fs::write(&gen[0].1, b"broken")?;
        assert_eq!(list_feeds(&library)?[0].enabled, true);
        assert!(!feed_diagnostics(&library)?.is_empty());
        set_enabled(&mut library, &sub.id, false)?;
        assert!(!list_feeds(&library)?[0].enabled);
        assert!(gen[0].1.exists());
        Ok(())
    }
}
