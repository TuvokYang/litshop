//! Disposable local verification evidence. Never authoritative, never exported.
//! A cache hit can only reuse a proof for the exact current immutable file on
//! a checked local Linux filesystem. Unsupported filesystems/platforms hash.
use super::*;
use rusqlite::OpenFlags;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CACHE_REL: &str = "indexes/verified-files.sqlite";
const CACHE_APP: i64 = 0x4c565243; // LVRC
const CACHE_VERSION: i64 = 1;
const MAX_AGE: i64 = 24 * 60 * 60;
const MAX_IDENTITY: usize = 512;

#[derive(Debug, Clone)]
pub(super) struct Scope {
    pub root: String,
    pub tree: String,
    pub local_device: Option<u64>,
}
pub(super) fn now() -> Option<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs()
        .try_into()
        .ok()
}
fn digest_fields(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for value in parts {
        h.update((value.len() as u64).to_be_bytes());
        h.update(value);
    }
    hex::encode(h.finalize())
}
#[cfg(target_os = "linux")]
fn unescape_mount(value: &[u8]) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        if value[i] == b'\\' {
            let digits = value.get(i + 1..i + 4)?;
            if !digits.iter().all(|c| (b'0'..=b'7').contains(c)) {
                return None;
            }
            let n = (digits[0] - b'0') as u16 * 64
                + (digits[1] - b'0') as u16 * 8
                + (digits[2] - b'0') as u16;
            output.push(n.try_into().ok()?);
            i += 4;
        } else {
            output.push(value[i]);
            i += 1;
        }
    }
    Some(output)
}
#[cfg(target_os = "linux")]
fn local_mount(path: &Path) -> Option<Vec<u8>> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let mut content = Vec::new();
    File::open("/proc/self/mountinfo")
        .ok()?
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut content)
        .ok()?;
    if content.len() > 2 * 1024 * 1024 {
        return None;
    }
    let mut best: Option<(usize, Vec<u8>, Vec<u8>)> = None;
    for line in content
        .split(|c| *c == b'\n')
        .filter(|line| !line.is_empty())
    {
        let fields: Vec<_> = line.split(|c| *c == b' ').collect();
        let split = fields.iter().position(|x| *x == b"-")?;
        if split < 6 || fields.len() < split + 4 {
            return None;
        }
        let root = PathBuf::from(std::ffi::OsString::from_vec(unescape_mount(fields[4])?));
        if path.starts_with(&root) {
            let n = root.as_os_str().as_bytes().len();
            // stacked mounts at the same path: later mount is topmost in mountinfo.
            if best.as_ref().map(|x| n >= x.0).unwrap_or(true) {
                best = Some((n, fields[0].to_vec(), fields[split + 1].to_vec()));
            }
        }
    }
    let (_, id, fs_type) = best?;
    // Only tested local filesystems. NFS, CIFS, FUSE, overlay, and unknown
    // are intentionally misses. A mount table failure is also a miss.
    if !matches!(fs_type.as_slice(), b"ext4" | b"tmpfs") {
        return None;
    }
    let boot = fs::read("/proc/sys/kernel/random/boot_id").ok()?;
    if boot.len() > 128 || boot.is_empty() {
        return None;
    }
    Some([boot, id, fs_type].concat())
}
fn scope_root(root: &Path) -> Result<(String, Option<u64>)> {
    checked_dir(root)?;
    let root = fs::canonicalize(root)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
        let m = fs::symlink_metadata(&root)?;
        let mount = local_mount(&root);
        let identifier = digest_fields(&[
            b"verified-local-root-v1",
            root.as_os_str().as_bytes(),
            &m.dev().to_be_bytes(),
            &m.ino().to_be_bytes(),
            mount.as_deref().unwrap_or(b"untrusted-mount"),
        ]);
        return Ok((identifier, mount.map(|_| m.dev())));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let root = root
            .to_str()
            .ok_or_else(|| anyhow!("non UTF-8 cache root"))?;
        // No persistent hash reuse on unverified platforms, even if DB exists.
        Ok((
            digest_fields(&[b"untrusted-local-root-v1", root.as_bytes()]),
            None,
        ))
    }
}
pub(super) fn scope(root: &Path, id: &str) -> Result<Scope> {
    validate_id(id)?;
    let (root_key, device) = scope_root(root)?;
    let unit = root.join("units").join(id);
    checked_dir(&unit)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::symlink_metadata(&unit)?;
        let dev = device.filter(|d| *d == m.dev());
        let tree = digest_fields(&[
            b"verified-unit-tree-v1",
            root_key.as_bytes(),
            id.as_bytes(),
            &m.dev().to_be_bytes(),
            &m.ino().to_be_bytes(),
        ]);
        return Ok(Scope {
            root: root_key,
            tree,
            local_device: dev,
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(Scope {
            root: root_key.clone(),
            tree: digest_fields(&[root_key.as_bytes(), id.as_bytes()]),
            local_device: device,
        })
    }
}
pub(super) fn cacheable(scope: &Scope, unit: &Path, rel: &str, identity: &str) -> bool {
    if scope.local_device.is_none()
        || identity.starts_with("pack-record:")
        || identity.len() > MAX_IDENTITY
    {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(path) = checked_file(unit, rel) else {
            return false;
        };
        // Require the identity from the exact opened file and current path.
        let Ok(file) = File::open(&path) else {
            return false;
        };
        let Ok(m) = file.metadata() else {
            return false;
        };
        let Ok(p) = fs::symlink_metadata(&path) else {
            return false;
        };
        m.is_file()
            && p.is_file()
            && !p.file_type().is_symlink()
            && Some(m.dev()) == scope.local_device
            && m.dev() == p.dev()
            && m.ino() == p.ino()
            && m.nlink() == 1
            && p.nlink() == 1
            && m.len() == p.len()
            && m.mtime() == p.mtime()
            && m.mtime_nsec() == p.mtime_nsec()
            && m.ctime() == p.ctime()
            && m.ctime_nsec() == p.ctime_nsec()
            && index::stat_identity(&path, false).ok().as_deref() == Some(identity)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (scope, unit, rel, identity);
        false
    }
}

fn prepare_indexes(root: &Path, write: bool) -> Result<Option<PathBuf>> {
    let dir = root.join("indexes");
    match fs::symlink_metadata(&dir) {
        Ok(_) => checked_dir(&dir)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !write => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&dir)?;
            sync_dir(root)?;
        }
        Err(e) => return Err(e.into()),
    }
    Ok(Some(dir))
}
fn create_database(dir: &Path, path: &Path, scope: &str) -> Result<()> {
    let stage = Stage {
        path: dir.join(format!(".verified-cache-{}", Uuid::new_v4())),
    };
    fs::create_dir(&stage.path)?;
    let temp = stage.path.join("cache.sqlite");
    create_new(&temp)?.sync_all()?;
    {
        let mut db = Connection::open_with_flags(
            &temp,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.execute_batch(
            "PRAGMA journal_mode=DELETE;PRAGMA synchronous=FULL;PRAGMA trusted_schema=OFF;",
        )?;
        let tx = db.transaction()?;
        tx.execute_batch("CREATE TABLE instance(singleton INTEGER PRIMARY KEY CHECK(singleton=1),root_scope TEXT NOT NULL);
            CREATE TABLE verified_file(unit_id TEXT NOT NULL,rel_path TEXT NOT NULL,
            size INTEGER NOT NULL CHECK(size>=0),sha256 TEXT NOT NULL,identity TEXT NOT NULL,
            verified_at INTEGER NOT NULL CHECK(verified_at>=0),unit_tree TEXT NOT NULL,
            proof_sha256 TEXT NOT NULL, PRIMARY KEY(unit_id,rel_path)) WITHOUT ROWID;")?;
        tx.execute("INSERT INTO instance VALUES(1,?1)", [scope])?;
        tx.pragma_update(None, "application_id", CACHE_APP)?;
        tx.pragma_update(None, "user_version", CACHE_VERSION)?;
        tx.commit()?;
    }
    File::open(&temp)?.sync_all()?;
    sync_dir(&stage.path)?;
    ensure!(!path.exists(), "verification cache unexpectedly appeared");
    fs::rename(&temp, path)?;
    sync_dir(dir)?;
    Ok(())
}
fn open_db(root: &Path, write: bool, root_scope: &str) -> Result<Option<Connection>> {
    let Some(dir) = prepare_indexes(root, write)? else {
        return Ok(None);
    };
    let path = root.join(CACHE_REL);
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            checked_file(root, CACHE_REL)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && !write => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Interrupted quarantine or an orphan journal is never interpreted
            // as proof for a new database. Explicit reset preserves it first.
            for suffix in ["-journal", "-wal", "-shm"] {
                let side = root.join(format!("{CACHE_REL}{suffix}"));
                match fs::symlink_metadata(side) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    _ => {
                        bail!("orphan verification-cache sidecar; reset derived cache before reuse")
                    }
                }
            }
            create_database(&dir, &path, root_scope)?;
        }
        Err(e) => return Err(e.into()),
    }
    for suffix in ["-journal", "-wal", "-shm"] {
        let rel = format!("{CACHE_REL}{suffix}");
        match fs::symlink_metadata(root.join(&rel)) {
            Ok(_) => {
                checked_file(root, &rel)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let flags = OpenFlags::SQLITE_OPEN_NO_MUTEX
        | if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
    let mut db = Connection::open_with_flags(&path, flags)?;
    db.busy_timeout(Duration::from_millis(200))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;
    ensure!(
        db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? == CACHE_APP
            && db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == CACHE_VERSION,
        "unknown or damaged verification-cache schema"
    );
    let stored: String = db.query_row(
        "SELECT root_scope FROM instance WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if stored != root_scope {
        if !write {
            return Ok(None);
        }
        // A copied/moved cache can never authorize a hit. Any replacement rows
        // come from real verification after the scope mismatch.
        let tx = db.transaction()?;
        tx.execute("DELETE FROM verified_file", [])?;
        tx.execute(
            "UPDATE instance SET root_scope=?1 WHERE singleton=1",
            [root_scope],
        )?;
        tx.commit()?;
    }
    if write {
        db.execute_batch("PRAGMA journal_mode=DELETE;PRAGMA synchronous=FULL;")?;
    }
    Ok(Some(db))
}
fn checksum(scope: &Scope, id: &str, entry: &VerifiedEntry, at: i64) -> String {
    digest_fields(&[
        b"lit-verified-receipt-v1",
        scope.root.as_bytes(),
        scope.tree.as_bytes(),
        id.as_bytes(),
        entry.file.relative_path.as_bytes(),
        &entry.file.size.to_be_bytes(),
        entry.file.sha256.as_bytes(),
        entry.identity.as_bytes(),
        &at.to_be_bytes(),
    ])
}
fn valid_at(at: i64, current: i64) -> bool {
    at >= 0 && current >= at && current - at <= MAX_AGE
}
pub(super) fn load(
    root: &Path,
    id: &str,
    scope: &Scope,
) -> Result<BTreeMap<String, VerifiedEntry>> {
    if scope.local_device.is_none() {
        return Ok(BTreeMap::new());
    }
    let Some(current) = now() else {
        return Ok(BTreeMap::new());
    };
    let Some(db) = open_db(root, false, &scope.root)? else {
        return Ok(BTreeMap::new());
    };
    let mut stmt = db.prepare(
        "SELECT rel_path,size,sha256,identity,verified_at,proof_sha256
        FROM verified_file WHERE unit_id=?1 AND unit_tree=?2
        AND verified_at>=?3 AND verified_at<=?4 AND length(rel_path)<=4096
        AND length(identity)<=512 AND length(sha256)=64 AND length(proof_sha256)=64
        LIMIT ?5",
    )?;
    let mut rows = stmt.query(params![
        id,
        scope.tree,
        current.saturating_sub(MAX_AGE),
        current,
        (MAX_PACKAGE_ENTRIES + 1) as i64
    ])?;
    let mut result = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let rel: String = row.get(0)?;
        let size: i64 = row.get(1)?;
        let sha256: String = row.get(2)?;
        let identity: String = row.get(3)?;
        let at: i64 = row.get(4)?;
        let proof: String = row.get(5)?;
        if validate_relative(&rel).is_err()
            || size < 0
            || size as u64 > MAX_PACKAGE_BYTES
            || sha256.len() != 64
            || !sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || identity.starts_with("pack-record:")
            || !valid_at(at, current)
        {
            continue;
        }
        let entry = VerifiedEntry {
            file: StoredFile {
                relative_path: rel.clone(),
                size: size as u64,
                sha256,
            },
            identity,
            verified_at: Some(at),
        };
        if checksum(scope, id, &entry, at) == proof {
            result.insert(rel, entry);
        }
        ensure!(
            result.len() <= MAX_PACKAGE_ENTRIES,
            "too many cached verification rows"
        );
    }
    Ok(result)
}
pub(super) fn write(
    root: &Path,
    id: &str,
    scope: &Scope,
    entries: &BTreeMap<String, VerifiedEntry>,
) -> Result<()> {
    let Some(mut db) = open_db(root, true, &scope.root)? else {
        return Ok(());
    };
    let tx = db.transaction()?;
    tx.execute("DELETE FROM verified_file WHERE unit_id=?1", [id])?;
    {
        let mut stmt =
            tx.prepare_cached("INSERT INTO verified_file VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")?;
        let unit = root.join("units").join(id);
        let current = now();
        for entry in entries.values() {
            let Some(at) = entry
                .verified_at
                .filter(|at| current.is_some_and(|now| valid_at(*at, now)))
            else {
                continue;
            };
            if !cacheable(scope, &unit, &entry.file.relative_path, &entry.identity) {
                continue;
            }
            stmt.execute(params![
                id,
                entry.file.relative_path,
                i64::try_from(entry.file.size)?,
                entry.file.sha256,
                entry.identity,
                at,
                scope.tree,
                checksum(scope, id, entry, at)
            ])?;
        }
    }
    tx.commit()?;
    // Legacy cache is NOT trusted or copied. Retire only the recognized
    // derived file for this unit, after a complete usable DB exists.
    let _ = retire_legacy(root, id);
    Ok(())
}
#[derive(Deserialize)]
struct LegacyReceipt {
    format: u32,
    id: String,
    entries: BTreeMap<String, LegacyEntry>,
}
#[derive(Deserialize)]
struct LegacyEntry {
    file: StoredFile,
    identity: String,
}
fn legacy_path(root: &Path, id: &str) -> PathBuf {
    root.join("indexes/verified-files")
        .join(format!("{id}.json"))
}
fn recognized_legacy(root: &Path, id: &str) -> Result<bool> {
    validate_id(id)?;
    let path = legacy_path(root, id);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let path = checked_file(root, &format!("indexes/verified-files/{id}.json"))?;
    let old: LegacyReceipt = read_json(&path)?;
    Ok(old.format == 1
        && old.id == id
        && old.entries.len() <= MAX_PACKAGE_ENTRIES
        && old.entries.iter().all(|(rel, e)| {
            validate_relative(rel).is_ok()
                && e.file.relative_path == *rel
                && e.identity.len() <= 4096
                && e.file.sha256.len() == 64
        }))
}
fn retire_legacy(root: &Path, id: &str) -> Result<bool> {
    if !recognized_legacy(root, id)? {
        return Ok(false);
    }
    let path = checked_file(root, &format!("indexes/verified-files/{id}.json"))?;
    fs::remove_file(&path)?;
    sync_dir(
        path.parent()
            .ok_or_else(|| anyhow!("legacy cache missing parent"))?,
    )?;
    Ok(true)
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationCacheReport {
    pub database_present: bool,
    pub database_bytes: u64,
    pub cached_physical_rows: u64,
    pub persistent_reuse_supported: bool,
    pub legacy_recognized: usize,
    pub legacy_unrecognized: usize,
    pub legacy_removed: usize,
    pub warning: Option<String>,
    pub preserved_cache: Option<String>,
}
pub(crate) fn report(root: &Path, consolidate: bool) -> Result<VerificationCacheReport> {
    let (key, device) = scope_root(root)?;
    let mut report = VerificationCacheReport {
        database_present: false,
        database_bytes: 0,
        cached_physical_rows: 0,
        persistent_reuse_supported: device.is_some(),
        legacy_recognized: 0,
        legacy_unrecognized: 0,
        legacy_removed: 0,
        warning: None,
        preserved_cache: None,
    };
    let usable = match open_db(root, consolidate, &key) {
        Ok(Some(db)) => {
            report.cached_physical_rows =
                db.query_row("SELECT count(*) FROM verified_file", [], |r| r.get(0))?;
            true
        }
        Ok(None) => false,
        Err(e) => {
            report.warning = Some(format!(
                "Disposable verification cache unavailable; all files will be hashed: {e:#}"
            ));
            false
        }
    };
    if let Ok(m) = fs::symlink_metadata(root.join(CACHE_REL)) {
        report.database_present = m.is_file() && !m.file_type().is_symlink();
        if report.database_present {
            report.database_bytes = m.len();
        }
    }
    let legacy = root.join("indexes/verified-files");
    match fs::symlink_metadata(&legacy) {
        Ok(_) => {
            checked_dir(&legacy)?; // never traverse a symlink
            for e in fs::read_dir(&legacy)? {
                let e = e?;
                let name = e.file_name();
                let Some(name) = name.to_str() else {
                    report.legacy_unrecognized += 1;
                    continue;
                };
                let Some(id) = name.strip_suffix(".json") else {
                    report.legacy_unrecognized += 1;
                    continue;
                };
                if validate_id(id).is_err() || !recognized_legacy(root, id).unwrap_or(false) {
                    report.legacy_unrecognized += 1;
                    continue;
                }
                if consolidate && usable && retire_legacy(root, id).unwrap_or(false) {
                    report.legacy_removed += 1;
                } else {
                    report.legacy_recognized += 1;
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(report)
}

/// Quarantine the exact disposable database and sidecars without deleting
/// them or traversing arbitrary paths. A partially completed reset leaves
/// either an unusable cache or orphan sidecars; no trust can be manufactured.
pub(crate) fn reset(root: &Path) -> Result<VerificationCacheReport> {
    let mut files = Vec::new();
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let rel = format!("{CACHE_REL}{suffix}");
        match fs::symlink_metadata(root.join(&rel)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => files.push(checked_file(root, &rel)?),
        }
    }
    let mut preserved = None;
    if !files.is_empty() {
        let recovery = root.join("recovery");
        match fs::symlink_metadata(&recovery) {
            Ok(_) => checked_dir(&recovery)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&recovery)?;
                sync_dir(root)?;
            }
            Err(e) => return Err(e.into()),
        }
        let name = format!("verification-cache-{}", Uuid::new_v4());
        let dest = recovery.join(&name);
        fs::create_dir(&dest)?;
        sync_dir(&recovery)?;
        // Only these named local derived files; deliberately preserve exact
        // bytes and use exclusive newly created destination.
        for file in files {
            let name = file
                .file_name()
                .ok_or_else(|| anyhow!("cache file has no name"))?;
            let target = dest.join(name);
            ensure!(!target.exists(), "verification cache quarantine collision");
            fs::rename(file, target)?;
            sync_dir(&dest)?;
            sync_dir(&root.join("indexes"))?;
        }
        preserved = Some(format!("recovery/{name}"));
    }
    let mut result = report(root, true)?;
    result.preserved_cache = preserved;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    fn fixture() -> Result<(
        tempfile::TempDir,
        Library,
        String,
        String,
        PathBuf,
        BTreeMap<String, StoredFile>,
    )> {
        // On Linux this project's actual checkout is local ext4; use the
        // system temp directory when testing other platforms.
        let t = tempdir()?;
        let mut l = Library::open(t.path().join("library"))?;
        let id = l.create("cache synthetic")?;
        let source = t.path().join("source.dat");
        fs::write(&source, b"exact immutable synthetic bytes")?;
        l.add_attachment(&id, &source)?;
        l.add_note(&id, "virtual packed record")?;
        let m = l.load(&id)?;
        let rel = m.attachments[0].relative_path.clone();
        let path = l.unit_path(&id)?.join(&rel);
        let files = l
            .unit_inventory(&id, true)?
            .files
            .into_iter()
            .map(|f| (f.relative_path.clone(), f))
            .collect();
        Ok((t, l, id, rel, path, files))
    }
    #[test]
    fn disposable_cache_exact_identity_ttl_corruption_reset_and_legacy() -> Result<()> {
        let (_t, l, id, rel, path, files) = fixture()?;
        let root = l.root();
        let unit = l.unit_path(&id)?;
        let s = scope(root, &id)?;
        let before = l.verification_cache_report()?;
        assert!(before.database_present);
        // On unsupported OS/filesystem no persistent receipts are trusted.
        let trusted = s.local_device.is_some();
        let old = load(root, &id, &s)?;
        if trusted {
            assert_eq!(old.len(), 1, "packed cache only contains real binary");
            assert!(old.contains_key(&rel));
            let prior = old[&rel].verified_at.unwrap();
            verify_existing(root, &id, &unit, &files)?;
            assert_eq!(
                load(root, &id, &s)?[&rel].verified_at,
                Some(prior),
                "warm hit may not renew TTL"
            );
            let mut expired = old[&rel].clone();
            let at = now().unwrap() - MAX_AGE - 2;
            expired.verified_at = Some(at);
            let db = Connection::open(root.join(CACHE_REL))?;
            db.execute(
                "UPDATE verified_file SET verified_at=?1,proof_sha256=?2 WHERE unit_id=?3",
                params![at, checksum(&s, &id, &expired, at), id],
            )?;
            assert!(
                load(root, &id, &s)?.is_empty(),
                "expired exact proof never renews without hash"
            );
            drop(db);
            verify_existing(root, &id, &unit, &files)?;
            assert!(load(root, &id, &s)?[&rel].verified_at.unwrap() > at);
            let db = Connection::open(root.join(CACHE_REL))?;
            db.execute(
                "UPDATE verified_file SET proof_sha256=?1 WHERE unit_id=?2",
                params!["0".repeat(64), id],
            )?;
            drop(db);
            assert!(
                load(root, &id, &s)?.is_empty(),
                "invalid checksum is a miss"
            );
            verify_existing(root, &id, &unit, &files)?;
            assert_eq!(load(root, &id, &s)?.len(), 1);
        } else {
            assert_eq!(before.cached_physical_rows, 0);
            assert!(old.is_empty());
        }
        // A recognized legacy receipt can be removed only as disposable data.
        // Even explicitly forged legacy identity/sha never grants trust.
        fs::create_dir(root.join("indexes/verified-files"))?;
        let legacy = legacy_path(root, &id);
        let file = &files[&rel];
        write_json_new(
            &legacy,
            &serde_json::json!({
                "format":1,"id":id,"entries":{rel.clone():{"file":file,"identity":"forged"}}
            }),
        )?;
        fs::write(
            root.join("indexes/verified-files/unknown.json"),
            b"do not touch unknown",
        )?;
        let rep = l.consolidate_verification_cache()?;
        assert_eq!(rep.legacy_removed, 1);
        assert_eq!(rep.legacy_unrecognized, 1);
        assert!(!legacy.exists());
        assert!(root.join("indexes/verified-files/unknown.json").exists());
        // Change original at same length; preserve mtime. Strong ctime/file
        // identity is changed, or unsupported platforms always hash.
        let original = fs::read(&path)?;
        let mt = fs::metadata(&path)?.modified()?;
        fs::write(&path, vec![b'x'; original.len()])?;
        let f = File::options().write(true).open(&path)?;
        f.set_times(std::fs::FileTimes::new().set_modified(mt))?;
        drop(f);
        assert!(verify_existing(root, &id, &unit, &files).is_err());
        fs::write(&path, &original)?;
        verify_existing(root, &id, &unit, &files)?;
        // Damaged cache fallback must hash and report unavailable, not block
        // reading or verification of healthy original. Reset preserves bytes.
        fs::write(root.join(CACHE_REL), b"damaged derived cache")?;
        verify_existing(root, &id, &unit, &files)?;
        let status = l.verification_cache_report()?;
        assert!(status.warning.is_some());
        let reset = l.reset_verification_cache()?;
        assert_eq!(reset.cached_physical_rows, 0);
        let preserved = reset.preserved_cache.unwrap();
        assert_eq!(
            fs::read(root.join(preserved).join("verified-files.sqlite"))?,
            b"damaged derived cache"
        );
        l.verify_unit(&id)?;
        assert_eq!(l.load(&id)?.attachments.len(), 1);
        Ok(())
    }
    #[test]
    fn verified_receipt_cannot_be_transferred_and_recheck_rejects_replacement() -> Result<()> {
        let (t, l, id, rel, path, files) = fixture()?;
        let original = fs::read(&path)?;
        let unit = l.unit_path(&id)?;
        let proof = verify_existing(l.root(), &id, &unit, &files)?;
        let old_time = fs::metadata(&path)?.modified()?;
        let replacement = t.path().join("replacement");
        fs::write(&replacement, vec![b'z'; original.len()])?;
        File::options()
            .write(true)
            .open(&replacement)?
            .set_times(std::fs::FileTimes::new().set_modified(old_time))?;
        // Windows rename over existing can fail, so remove the synthetic path first.
        fs::remove_file(&path)?;
        fs::rename(&replacement, &path)?;
        assert!(
            proof.recheck(&unit).is_err() || verify_existing(l.root(), &id, &unit, &files).is_err()
        );
        assert!(verify_existing(l.root(), &id, &unit, &files).is_err());
        fs::write(&path, &original)?;
        l.verify_unit(&id)?;
        let other = t.path().join("other");
        let mut copy = Library::open(&other)?;
        let packed = t.path().join("pack");
        l.export_unit_pack_directory(&id, &packed)?;
        copy.recover_unit_pack_expected(&packed, &id)?;
        fs::copy(l.root().join(CACHE_REL), copy.root().join(CACHE_REL))?;
        let sc = scope(copy.root(), &id)?;
        assert!(
            load(copy.root(), &id, &sc)?.is_empty(),
            "root-scoped proof not portable"
        );
        copy.verify_unit(&id)?;
        assert_eq!(copy.load(&id)?.attachments[0].relative_path, rel);
        Ok(())
    }
}

#[cfg(test)]
mod measured_cache_tests {
    use super::*;
    use std::time::Instant;

    fn actual_legacy_receipt(
        root: &Path,
        id: &str,
        files: &BTreeMap<String, StoredFile>,
        identities: &BTreeMap<String, String>,
    ) -> Result<u64> {
        let entries = files
            .iter()
            .map(|(p, f)| {
                (
                    p,
                    serde_json::json!({
                        "file":f,"identity":identities[p]
                    }),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let old = serde_json::json!({"format":1,"id":id,"entries":entries});
        let path = legacy_path(root, id);
        write_json_new(&path, &old)?;
        Ok(fs::metadata(path)?.len())
    }

    fn footprint(n: usize) -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut l = Library::open(d.path().join("library"))?;
        let source = d.path().join("original.bin");
        fs::write(&source, b"immutable resource")?;
        fs::create_dir_all(l.root().join("indexes/verified-files"))?;
        let mut before_bytes = 0u64;
        let start = Instant::now();
        for i in 0..n {
            let id = l.create(&format!("cache unit {i}"))?;
            l.add_attachment(&id, &source)?;
            l.add_note(&id, "virtual packed note")?;
            let unit = l.unit_path(&id)?;
            let mut identities = BTreeMap::new();
            let (_, files) = directory_inventory_record(&unit, true, Some(&mut identities))?;
            // Write the exact old receipt schema from actual fully hashed
            // bytes, then invoke new verified write after the independent
            // measurement. Recreate the legacy duplicate for sweep test.
            before_bytes += actual_legacy_receipt(l.root(), &id, &files, &identities)?;
            remember_verified(l.root(), &id, &files, &identities);
            assert!(!legacy_path(l.root(), &id).exists());
            actual_legacy_receipt(l.root(), &id, &files, &identities)?;
        }
        let before = l.verification_cache_report()?;
        assert_eq!(before.legacy_recognized, n);
        assert_eq!(before.legacy_unrecognized, 0);
        let sweep = l.consolidate_verification_cache()?;
        assert_eq!(sweep.legacy_removed, n);
        assert_eq!(sweep.legacy_recognized, 0);
        if sweep.persistent_reuse_supported {
            assert_eq!(sweep.cached_physical_rows, n as u64);
        } else {
            assert_eq!(sweep.cached_physical_rows, 0);
        }
        let db = Connection::open(l.root().join(CACHE_REL))?;
        let pages: u64 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        drop(db);
        assert_eq!(
            fs::read_dir(l.root().join("indexes/verified-files"))?.count(),
            0
        );
        println!("actual cache footprint: units={n}, old format1 files={n} bytes={before_bytes}, new SQLite files=1 rows={} physical_bytes={} pages={pages}, old legacy remaining=0, trusted_local={}, elapsed={:?}",
           sweep.cached_physical_rows,sweep.database_bytes,sweep.persistent_reuse_supported,start.elapsed());
        Ok(())
    }
    #[test]
    fn verified_cache_actual_footprint_20_units() -> Result<()> {
        footprint(20)
    }
    #[test]
    #[ignore = "actual 1000 fully verified packed units and legacy duplicate sweep, benchmark only"]
    fn verified_cache_actual_footprint_1000_units() -> Result<()> {
        footprint(1000)
    }
    #[test]
    #[ignore = "actual >64MiB locally verified immutable media hash/reuse/expiry"]
    fn verified_cache_actual_large_media_cold_warm_expired() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut l = Library::open(d.path().join("library"))?;
        let id = l.create("large verified media")?;
        let path = d.path().join("large.bin");
        let mut file = create_new(&path)?;
        let mut buf = vec![0u8; 1024 * 1024];
        for n in 0..65u8 {
            buf.fill(n);
            file.write_all(&buf)?;
        }
        file.sync_all()?;
        drop(file);
        l.add_attachment(&id, &path)?;
        l.add_note(&id, "native unchanged media note")?;
        let unit = l.unit_path(&id)?;
        let files = l
            .unit_inventory(&id, false)?
            .files
            .into_iter()
            .map(|f| (f.relative_path.clone(), f))
            .collect::<BTreeMap<_, _>>();
        let report = l.reset_verification_cache()?;
        let start = Instant::now();
        let cold = verify_existing(l.root(), &id, &unit, &files)?;
        let cold_elapsed = start.elapsed();
        let start = Instant::now();
        let warm = verify_existing(l.root(), &id, &unit, &files)?;
        let warm_elapsed = start.elapsed();
        let expected = 65 * 1024 * 1024u64;
        assert_eq!(cold.hashed_physical_bytes, expected);
        assert_eq!(cold.reused_physical, 0);
        if report.persistent_reuse_supported {
            assert_eq!(warm.reused_physical, 1);
            assert_eq!(warm.hashed_physical_bytes, 0);
            let s = scope(l.root(), &id)?;
            let entries = load(l.root(), &id, &s)?;
            let (rel, mut entry) = entries.into_iter().next().unwrap();
            let at = now().unwrap() - MAX_AGE - 1;
            entry.verified_at = Some(at);
            let db = Connection::open(l.root().join(CACHE_REL))?;
            db.execute("UPDATE verified_file SET verified_at=?1,proof_sha256=?2 WHERE unit_id=?3 AND rel_path=?4",
                params![at,checksum(&s,&id,&entry,at),id,rel])?;
            drop(db);
        } else {
            assert_eq!(warm.hashed_physical_bytes, expected);
        }
        let start = Instant::now();
        let expired = verify_existing(l.root(), &id, &unit, &files)?;
        let expired_elapsed = start.elapsed();
        assert_eq!(expired.hashed_physical_bytes, expected);
        assert_eq!(expired.reused_physical, 0);
        println!("actual local media hash/reuse/expiry: bytes={expected}; cold={:?}/{} hashed, warm={:?}/{} hashed/{} hits, expired={:?}/{} hashed; local={}",
          cold_elapsed,cold.hashed_physical_bytes,warm_elapsed,warm.hashed_physical_bytes,warm.reused_physical,
          expired_elapsed,expired.hashed_physical_bytes,report.persistent_reuse_supported);
        l.verify_unit(&id)?;
        Ok(())
    }
}
