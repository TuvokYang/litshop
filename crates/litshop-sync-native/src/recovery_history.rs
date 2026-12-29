//! Owner-local recovery receipts. Historical observations are never a current
//! remote authorization, a catalog approval, or a trusted source of paths.
use super::{checked_dir, private_dir, sync_parent};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap},
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_REPORT: u64 = 32 * 1024 * 1024;
const MAX_READ: u64 = 64 * 1024 * 1024;
const MAX_ROWS: usize = 100;
const MAX_NAMES: usize = 100_000;
const RECEIPT: &str = "history_receipt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportKind {
    Independent,
    LocalIndex,
}
impl ReportKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Independent => "independent-recovery",
            Self::LocalIndex => "local-index",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportStatus {
    Complete,
    Paused,
    Incomplete,
    Damaged,
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetScope {
    CurrentLocation,
    OtherLocation,
    Legacy,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteScope {
    SameOriginUnknownIdentity,
    SameOriginMarker,
    OtherOriginOrMarker,
    Unknown,
    LocalOnly,
    Legacy,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub restored: usize,
    pub unchanged: usize,
    pub unstarted: usize,
    pub failures: usize,
    pub unpublished: usize,
    pub discovery_errors: usize,
    pub pending_index: usize,
    pub pdf_pages: usize,
}
#[derive(Clone, Debug)]
pub struct HistoryRow {
    pub kind: ReportKind,
    pub timestamp_ns: u128,
    pub status: ReportStatus,
    pub target: TargetScope,
    pub remote: RemoteScope,
    pub counts: Option<Counts>,
    /// Verified only means the local report's checksum matches, NOT proof of
    /// authenticity or current local/remote health.
    pub checksum_matches: bool,
    /// Safe report filename and bounded, validated recorded IDs only; never a path to open.
    pub report_name: String,
    pub candidate: Option<String>,
    pub unstarted_ids: Vec<String>,
}
#[derive(Clone, Debug, Default)]
pub struct History {
    pub rows: Vec<HistoryRow>,
    pub truncated: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u32,
    kind: String,
    target_location_sha256: String,
    remote_locator: Option<RemoteLocator>,
    created_ns: u64,
    payload_sha256: String,
}
fn digest(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p);
    }
    hex::encode(h.finalize())
}
fn root_digest(root: &Path) -> String {
    digest(&[
        b"lit-recovery-history-location-v1",
        root.as_os_str().as_encoded_bytes(),
    ])
}
/// A non-secret hint: exactly HTTP(S) origin and encoding mode, plus an
/// optional verified-public canonical plaintext marker ID. No endpoint path,
/// userinfo, username, key, or credential hash participates in the digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteLocator {
    sha256: String,
    public_marker: bool,
}
pub fn remote_locator_digest(
    endpoint: &str,
    encrypted: bool,
    public_library_id: Option<&str>,
) -> Result<RemoteLocator> {
    let url = url::Url::parse(endpoint)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid remote origin"
    );
    ensure!(
        !encrypted || public_library_id.is_none(),
        "unexpected marker for encrypted wire mode"
    );
    if let Some(id) = public_library_id {
        super::canonical_id(id)?;
    }
    let origin = url.origin().ascii_serialization();
    ensure!(origin != "null", "invalid remote origin");
    Ok(RemoteLocator {
        sha256: digest(&[
            b"lit-recovery-history-remote-origin-v1",
            origin.as_bytes(),
            if encrypted {
                b"encrypted"
            } else {
                b"plaintext"
            },
            public_library_id.unwrap_or_default().as_bytes(),
        ]),
        public_marker: public_library_id.is_some(),
    })
}
fn is_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn directory(root: &Path, create: bool) -> Result<Option<(PathBuf, PathBuf)>> {
    let root = root.canonicalize()?;
    checked_dir(&root)?;
    let device = root.join("device");
    let dir = device.join("recovery-reports");
    for path in [&device, &dir] {
        if create {
            private_dir(path)?;
        } else {
            match fs::symlink_metadata(path) {
                Ok(_) => checked_dir(path)?,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            }
        }
    }
    ensure!(dir.canonicalize()? == dir, "linked report directory");
    Ok(Some((root, dir)))
}
/// Append one self-checking JSON document, no sidecar and no credentials.
/// The original report schema remains at top level for older consumers.
pub fn persist(
    root: &Path,
    kind: ReportKind,
    value: &Value,
    remote: Option<RemoteLocator>,
) -> Result<PathBuf> {
    ensure!(
        kind == ReportKind::Independent || remote.is_none(),
        "local report cannot have remote locator"
    );
    ensure!(
        remote.as_ref().is_none_or(|s| is_digest(&s.sha256)),
        "invalid remote locator digest"
    );
    let (root, dir) = directory(root, true)?.context("missing report directory")?;
    let mut value = value.clone();
    let object = value.as_object_mut().context("report object required")?;
    ensure!(!object.contains_key(RECEIPT), "duplicate report receipt");
    // The live report's candidate path is owner-local; new persisted receipts
    // retain only the relative location, not the user's absolute directory.
    if kind == ReportKind::Independent {
        if let Some(path) = object
            .get_mut("recovery")
            .and_then(|r| r.get_mut("recovery_directory"))
        {
            if let Some(raw) = path.as_str() {
                let location = PathBuf::from(raw);
                let relative = location.strip_prefix(&root).ok().filter(|p| {
                    p.components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                });
                *path = relative
                    .map(|p| serde_json::to_value(p).unwrap_or(Value::Null))
                    .unwrap_or(Value::Null);
            }
        }
    }
    let payload = serde_json::to_vec(&value)?;
    let created_ns = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos())?;
    let mut receipt = Receipt {
        version: 1,
        kind: kind.prefix().into(),
        target_location_sha256: root_digest(&root),
        remote_locator: remote,
        created_ns,
        payload_sha256: String::new(),
    };
    // Include receipt scope itself in the local integrity digest. This is
    // not a MAC/signature; someone able to rewrite all bytes can recompute it.
    receipt.payload_sha256 = digest(&[
        b"lit-recovery-history-envelope-v1",
        &serde_json::to_vec(&receipt)?,
        &payload,
    ]);
    value
        .as_object_mut()
        .unwrap()
        .insert(RECEIPT.into(), serde_json::to_value(receipt)?);
    let name = format!("{}-{}.json", kind.prefix(), created_ns);
    let dest = dir.join(name);
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    let bytes = serde_json::to_vec_pretty(&value)?;
    temp.write_all(&bytes)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(&dest)
        .context("publish local recovery report")?;
    sync_parent(&dir)?;
    Ok(dest)
}
fn name_of(p: &Path) -> Option<(u128, ReportKind)> {
    let s = p.file_name()?.to_str()?.strip_suffix(".json")?;
    [ReportKind::Independent, ReportKind::LocalIndex]
        .into_iter()
        .find_map(|kind| {
            let n = s.strip_prefix(kind.prefix())?.strip_prefix('-')?;
            let t = n.parse::<u128>().ok()?;
            if n != t.to_string() || t == 0 {
                return None;
            }
            Some((t, kind))
        })
}
/// Never follow symlinks/reparse points into arbitrary paths. Check the
/// opened file itself before reading its bounded contents.
fn read_report(path: &Path, remaining: &mut u64) -> Result<Vec<u8>> {
    let before = fs::symlink_metadata(path)?;
    ensure!(
        before.is_file() && !before.file_type().is_symlink(),
        "not a regular receipt"
    );
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        ensure!(before.file_attributes() & 0x400 == 0, "linked receipt");
        opts.custom_flags(0x00200000);
    }
    let mut file = opts.open(path)?;
    let md = file.metadata()?;
    ensure!(md.is_file() && md.len() == before.len(), "receipt changed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            md.dev() == before.dev() && md.ino() == before.ino() && md.nlink() == 1,
            "linked or replaced receipt"
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            md.file_attributes() & 0x400 == 0
                && unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } != 0
                && info.nNumberOfLinks == 1,
            "linked receipt"
        );
    }
    ensure!(
        md.len() <= MAX_REPORT && md.len() <= *remaining,
        "receipt exceeds read limit"
    );
    *remaining -= md.len();
    let mut bytes = Vec::with_capacity(md.len() as usize);
    Read::by_ref(&mut file)
        .take(md.len() + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == md.len(),
        "receipt changed during read"
    );
    Ok(bytes)
}
fn receipt_status(kind: ReportKind, value: &Value) -> Result<(ReportStatus, Counts)> {
    let bool_at = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_bool)
            .context("missing report boolean")
    };
    let count_at = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_array)
            .map(Vec::len)
            .context("missing report array")
    };
    let map_at = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_object)
            .map(|m| m.len())
            .context("missing report map")
    };
    let optional_bool = |v: &Value, k: &str| match v.get(k) {
        None => Ok(false),
        Some(b) => b.as_bool().context("invalid report boolean"),
    };
    let optional_array = |v: &Value, k: &str| match v.get(k) {
        None => Ok(0),
        Some(a) => a.as_array().map(Vec::len).context("invalid report array"),
    };
    let text = if kind == ReportKind::Independent {
        value.get("text").context("missing text report")?
    } else {
        value
    };
    let mut counts = Counts {
        pending_index: map_at(text, "pending")?,
        pdf_pages: usize::try_from(
            text.get("indexed_pages")
                .and_then(Value::as_u64)
                .context("invalid page count")?,
        )?,
        ..Counts::default()
    };
    let text_cancel = bool_at(text, "cancelled")?;
    let index = bool_at(text, "index_verified")?;
    let coverage = bool_at(text, "source_coverage_complete")?;
    let mut complete = index && coverage && counts.pending_index == 0 && !text_cancel;
    let mut paused = text_cancel;
    if kind == ReportKind::Independent {
        let r = value
            .get("recovery")
            .context("missing native recovery report")?;
        counts.restored = count_at(r, "restored")?;
        counts.unchanged = count_at(r, "unchanged")?;
        counts.unstarted = optional_array(r, "unprocessed")?;
        counts.failures = map_at(r, "failures")?;
        counts.unpublished = count_at(r, "unpublished")?;
        counts.discovery_errors = count_at(r, "discovery_errors")?;
        // Detect contradictory ID lists rather than presenting inflated counts.
        let mut distinct = BTreeSet::new();
        for k in ["restored", "unchanged", "unprocessed", "unpublished"] {
            if let Some(a) = r.get(k) {
                for id in a.as_array().context("invalid ID array")? {
                    let id = id.as_str().context("invalid unit ID")?;
                    super::canonical_id(id)?;
                    ensure!(distinct.insert(id), "duplicate report ID");
                }
            }
        }
        if let Some(map) = r["failures"].as_object() {
            for id in map.keys() {
                super::canonical_id(id)?;
                ensure!(distinct.insert(id), "contradictory failure ID");
            }
        }
        let receive_cancel = optional_bool(r, "cancelled")?;
        ensure!(
            receive_cancel || counts.unstarted == 0,
            "unstarted units without cancellation"
        );
        paused |= receive_cancel;
        complete &= !receive_cancel
            && counts.unstarted == 0
            && counts.failures == 0
            && counts.unpublished == 0
            && counts.discovery_errors == 0
            && bool_at(r, "organization_restored")?
            && bool_at(r, "index_verified")?
            && optional_array(r, "index_warnings")? == 0;
        ensure!(
            !bool_at(r, "atomic_library_snapshot")? && !bool_at(value, "atomic_library_snapshot")?,
            "contradictory independent atomic claim"
        );
        ensure!(
            bool_at(value, "complete_discovered_native_pdf_index")? == complete,
            "contradictory complete-index claim"
        );
    }
    Ok((
        if paused {
            ReportStatus::Paused
        } else if complete {
            ReportStatus::Complete
        } else {
            ReportStatus::Incomplete
        },
        counts,
    ))
}
// A checksum over canonical JSON cannot distinguish ambiguous duplicate
// keys if the decoder silently keeps the last value. Reject duplicates at
// every depth before interpreting either legacy or checksummed receipts.
struct UniqueValue(Value);
impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = UniqueValue;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("unambiguous JSON value")
            }
            fn visit_bool<E: Error>(self, v: bool) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Bool(v)))
            }
            fn visit_i64<E: Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(v)))
            }
            fn visit_u64<E: Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(v)))
            }
            fn visit_f64<E: Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| UniqueValue(Value::Number(n)))
                    .ok_or_else(|| E::custom("non-finite JSON number"))
            }
            fn visit_str<E: Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(v.into())))
            }
            fn visit_string<E: Error>(self, v: String) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(v)))
            }
            fn visit_unit<E: Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_none<E: Error>(self) -> std::result::Result<Self::Value, E> {
                self.visit_unit()
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(UniqueValue(v)) = a.next_element()? {
                    items.push(v);
                }
                Ok(UniqueValue(Value::Array(items)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut m = serde_json::Map::new();
                while let Some((key, UniqueValue(v))) = a.next_entry::<String, UniqueValue>()? {
                    if m.insert(key, v).is_some() {
                        return Err(A::Error::custom("duplicate report key"));
                    }
                }
                Ok(UniqueValue(Value::Object(m)))
            }
        }
        d.deserialize_any(V)
    }
}
fn classify(
    bytes: &[u8],
    row: &mut HistoryRow,
    root: &Path,
    target: &str,
    remote: Option<&RemoteLocator>,
) -> Result<()> {
    let UniqueValue(mut value) = serde_json::from_slice(bytes)?;
    if let Some(receipt) = value
        .as_object_mut()
        .context("invalid report object")?
        .remove(RECEIPT)
    {
        let mut receipt: Receipt = serde_json::from_value(receipt)?;
        ensure!(
            receipt.version == 1
                && receipt.kind == row.kind.prefix()
                && receipt.created_ns as u128 == row.timestamp_ns
                && is_digest(&receipt.target_location_sha256)
                && is_digest(&receipt.payload_sha256)
                && receipt
                    .remote_locator
                    .as_ref()
                    .is_none_or(|s| is_digest(&s.sha256)),
            "invalid receipt scope"
        );
        ensure!(
            row.kind == ReportKind::Independent || receipt.remote_locator.is_none(),
            "unexpected remote locator"
        );
        let hash = std::mem::take(&mut receipt.payload_sha256);
        ensure!(
            hash == digest(&[
                b"lit-recovery-history-envelope-v1",
                &serde_json::to_vec(&receipt)?,
                &serde_json::to_vec(&value)?
            ]),
            "receipt checksum mismatch"
        );
        row.checksum_matches = true;
        row.target = if receipt.target_location_sha256 == target {
            TargetScope::CurrentLocation
        } else {
            TargetScope::OtherLocation
        };
        row.remote = match (row.kind, receipt.remote_locator.as_ref(), remote) {
            (ReportKind::LocalIndex, _, _) => RemoteScope::LocalOnly,
            (_, Some(a), Some(b)) if a == b && !a.public_marker => {
                RemoteScope::SameOriginUnknownIdentity
            }
            (_, Some(a), Some(b)) if a == b && a.public_marker => RemoteScope::SameOriginMarker,
            (_, Some(_), Some(_)) => RemoteScope::OtherOriginOrMarker,
            _ => RemoteScope::Unknown,
        };
    } else {
        row.target = TargetScope::Legacy;
        row.remote = if row.kind == ReportKind::LocalIndex {
            RemoteScope::LocalOnly
        } else {
            RemoteScope::Legacy
        };
    }
    let (status, counts) = receipt_status(row.kind, &value)?;
    if row.kind == ReportKind::Independent {
        let r = &value["recovery"];
        if let Some(raw) = r.get("recovery_directory").and_then(Value::as_str) {
            let recorded = Path::new(raw);
            let safe = if recorded.is_absolute() {
                recorded.strip_prefix(root).ok()
            } else {
                Some(recorded)
            };
            if let Some(safe) = safe {
                let mut parts = safe.components();
                if let (
                    Some(std::path::Component::Normal(prefix)),
                    Some(std::path::Component::Normal(id)),
                    None,
                ) = (parts.next(), parts.next(), parts.next())
                {
                    if prefix == "sync-recovery-inbox" {
                        if let Some(id) = id.to_str().filter(|id| super::canonical_id(id).is_ok()) {
                            row.candidate = Some(format!("sync-recovery-inbox/{id}"));
                        }
                    }
                }
            }
        }
        row.unstarted_ids = r
            .get("unprocessed")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(100)
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    row.status = status;
    row.counts = Some(counts);
    Ok(())
}
/// Latest 100 recognized files, bounded total reads. Unknown files are never
/// opened; unreadable/oversized known files remain visible, no repair/deletion.
/// A historical success is only a report of a past run, never current health.
pub fn list(root: &Path, remote: Option<&RemoteLocator>) -> Result<History> {
    let Some((root, dir)) = directory(root, false)? else {
        return Ok(History::default());
    };
    let target = root_digest(&root);
    let mut latest = BinaryHeap::new();
    let mut count = 0usize;
    let mut truncated = false;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        count += 1;
        if count > MAX_NAMES {
            truncated = true;
            break;
        }
        let path = entry.path();
        if let Some((time, _)) = name_of(&path) {
            latest.push(Reverse((time, path)));
            if latest.len() > MAX_ROWS {
                latest.pop();
                truncated = true;
            }
        }
    }
    let mut paths = latest.into_iter().map(|Reverse(x)| x).collect::<Vec<_>>();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    let mut remaining = MAX_READ;
    let mut rows = Vec::with_capacity(paths.len());
    for (time, path) in paths {
        let Some((_, kind)) = name_of(&path) else {
            continue;
        };
        let mut row = HistoryRow {
            timestamp_ns: time,
            kind,
            status: ReportStatus::Unavailable,
            target: TargetScope::Unknown,
            remote: RemoteScope::Unknown,
            counts: None,
            checksum_matches: false,
            report_name: path
                .file_name()
                .and_then(|p| p.to_str())
                .unwrap_or_default()
                .to_owned(),
            candidate: None,
            unstarted_ids: Vec::new(),
        };
        if dir.canonicalize().ok().as_ref() != Some(&dir) {
            rows.push(row);
            continue;
        }
        if let Ok(bytes) = read_report(&path, &mut remaining) {
            if classify(&bytes, &mut row, &root, &target, remote).is_err() {
                row.status = ReportStatus::Damaged;
                row.target = TargetScope::Unknown;
                row.remote = RemoteScope::Unknown;
                row.counts = None;
                row.checksum_matches = false;
                row.candidate = None;
                row.unstarted_ids.clear();
            }
        }
        rows.push(row);
    }
    Ok(History { rows, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const A: &str = "00000000-0000-4000-8000-000000000002";
    const B: &str = "00000000-0000-4000-8000-000000000003";
    fn independent(paused: bool, complete: bool, root: &Path) -> Value {
        let remaining = if paused { vec![B] } else { vec![] };
        json!({"recovery":{"restored":[A],"unchanged":[],"failures":{},"cancelled":paused,"unprocessed":remaining,"unpublished":[],"discovery_errors":[],"organization_restored":true,"organization_issue":null,"index_verified":true,"index_warnings":[],"atomic_library_snapshot":false,"recovery_directory":root.join("sync-recovery-inbox/test")},"text":{"indexed_pdf_attachments":0,"indexed_pages":0,"pending":if complete{json!({})}else{json!({"pending":"incomplete"})},"cancelled":paused,"index_verified":true,"source_coverage_complete":complete},"complete_discovered_native_pdf_index":complete&&!paused,"atomic_library_snapshot":false})
    }
    #[test]
    fn recovery_history_reopen_scope_damage_and_legacy_are_not_authority() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        assert!(list(&root, None)?.rows.is_empty());
        assert!(!root.join("device").exists());
        let locator = remote_locator_digest("https://local.test/private/dav/", true, None)?;
        let other = remote_locator_digest("https://other.test/dav", true, None)?;
        assert_eq!(
            locator,
            remote_locator_digest("https://LOCAL.test:443/different/path-secret", true, None)?
        );
        assert_ne!(
            locator,
            remote_locator_digest("https://local.test:444/private/dav", true, None)?
        );
        assert!(
            remote_locator_digest("https://user:password@local.test/path", true, None).is_err()
        );
        assert!(remote_locator_digest("https://local.test/path?token=secret", true, None).is_err());
        assert!(
            remote_locator_digest("https://local.test/path", false, Some("bad-marker")).is_err()
        );
        let plain = remote_locator_digest("https://local.test/pathA", false, Some(A))?;
        assert_eq!(
            plain,
            remote_locator_digest("https://local.test/pathB", false, Some(A))?
        );
        assert_ne!(
            plain,
            remote_locator_digest("https://local.test/pathB", false, Some(B))?
        );

        let paused = persist(
            &root,
            ReportKind::Independent,
            &independent(true, false, &root),
            Some(locator.clone()),
        )?;
        let done = persist(
            &root,
            ReportKind::Independent,
            &independent(false, true, &root),
            Some(locator.clone()),
        )?;
        let incomplete = persist(
            &root,
            ReportKind::Independent,
            &independent(false, false, &root),
            Some(locator.clone()),
        )?;
        let local = persist(
            &root,
            ReportKind::LocalIndex,
            &json!({"indexed_pages":8,"pending":{},"cancelled":false,"index_verified":true,"source_coverage_complete":true}),
            None,
        )?;
        let bytes = fs::read(&done)?;
        let data = String::from_utf8(bytes.clone())?;
        assert!(
            !data.contains("local.test") && !data.contains(&root.to_string_lossy().to_string())
        );
        assert!(data.contains("sync-recovery-inbox"));
        let before = list(&root, Some(&locator))?;
        assert_eq!(before.rows.len(), 4);
        assert_eq!(
            before
                .rows
                .iter()
                .filter(|r| r.status == ReportStatus::Complete)
                .count(),
            2
        );
        let pause = before
            .rows
            .iter()
            .find(|r| r.status == ReportStatus::Paused)
            .unwrap();
        assert_eq!(pause.counts.as_ref().unwrap().unstarted, 1);
        assert!(pause.checksum_matches);
        assert_eq!(pause.remote, RemoteScope::SameOriginUnknownIdentity);
        assert_eq!(pause.target, TargetScope::CurrentLocation);
        assert!(before
            .rows
            .iter()
            .any(|r| r.status == ReportStatus::Incomplete));
        assert!(list(&root, Some(&other))?
            .rows
            .iter()
            .filter(|r| r.kind == ReportKind::Independent)
            .all(|r| r.remote == RemoteScope::OtherOriginOrMarker));
        assert!(list(&root, None)?
            .rows
            .iter()
            .filter(|r| r.kind == ReportKind::Independent)
            .all(|r| r.remote == RemoteScope::Unknown));
        let dir = done.parent().unwrap();
        fs::write(
            dir.join("independent-recovery-1.json"),
            serde_json::to_vec(&independent(false, true, &root))?,
        )?;
        fs::write(dir.join("independent-recovery-2.json"), b"{\"broken\":")?;
        fs::write(
            dir.join("not-a-recovery-report.json"),
            b"private-not-a-report",
        )?;
        let mut changed: Value = serde_json::from_slice(&bytes)?;
        changed["recovery"]["restored"] = json!([B]);
        fs::write(&done, serde_json::to_vec(&changed)?)?;
        let mut scope: Value = serde_json::from_slice(&fs::read(&incomplete)?)?;
        scope[RECEIPT]["target_location_sha256"] = json!("a".repeat(64));
        fs::write(&incomplete, serde_json::to_vec(&scope)?)?;
        let report_bytes = fs::read(&paused)?;
        let rows = list(&root, Some(&locator))?.rows;
        assert_eq!(rows.len(), 6);
        assert_eq!(
            rows.iter()
                .filter(|r| r.status == ReportStatus::Damaged)
                .count(),
            3
        );
        assert!(rows.iter().any(|r| r.target == TargetScope::Legacy
            && r.remote == RemoteScope::Legacy
            && !r.checksum_matches
            && r.status == ReportStatus::Complete));
        let target = tmp.path().join("new-location");
        fs::create_dir_all(target.join("device/recovery-reports"))?;
        fs::copy(
            &paused,
            target
                .join("device/recovery-reports")
                .join(paused.file_name().unwrap()),
        )?;
        fs::copy(
            &paused,
            target.join("device/recovery-reports/independent-recovery-1.json"),
        )?;
        let copied = list(&target, Some(&locator))?;
        assert_eq!(copied.rows[0].target, TargetScope::OtherLocation);
        assert!(copied.rows[0].checksum_matches);
        assert_eq!(copied.rows[1].status, ReportStatus::Damaged);
        assert_eq!(fs::read(paused)?, report_bytes);
        assert!(local.is_file());
        Ok(())
    }
    #[test]
    fn recovery_history_rejects_ambiguous_json() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("device/recovery-reports");
        fs::create_dir_all(&dir)?;
        let original = serde_json::to_string(&independent(false, true, tmp.path()))?;
        let duplicate = original.replacen("\"restored\":", "\"restored\":[],\"restored\":", 1);
        fs::write(dir.join("independent-recovery-1.json"), duplicate)?;
        let rows = list(tmp.path(), None)?.rows;
        assert_eq!(rows[0].status, ReportStatus::Damaged);
        assert!(rows[0].counts.is_none());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn recovery_history_refuses_links_and_preserves_foreign_and_large_files() -> Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("library");
        let dir = root.join("device/recovery-reports");
        fs::create_dir_all(&dir)?;
        let foreign = tmp.path().join("foreign");
        fs::write(&foreign, b"not a receipt")?;
        symlink(&foreign, dir.join("independent-recovery-1.json"))?;
        fs::hard_link(&foreign, dir.join("independent-recovery-2.json"))?;
        let huge = fs::File::create(dir.join("independent-recovery-3.json"))?;
        huge.set_len(MAX_REPORT + 1)?;
        let rows = list(&root, None)?.rows;
        assert_eq!(rows.len(), 3);
        assert!(rows
            .iter()
            .all(|r| r.status == ReportStatus::Unavailable && r.counts.is_none()));
        assert_eq!(fs::read(&foreign)?, b"not a receipt");
        let other = tmp.path().join("other");
        fs::create_dir(&other)?;
        symlink(&dir, other.join("device"))?;
        assert!(list(&other, None).is_err());
        Ok(())
    }
}
