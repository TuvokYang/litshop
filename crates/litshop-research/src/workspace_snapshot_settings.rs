//! Device-local preference only. It is not a mount, a workspace binding, a
//! sandbox or permission. New operations must independently admit the chosen
//! backend; a saved LayerFS choice never silently falls back to Native.
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SnapshotPreference {
    #[default]
    Native,
    LayerFs { endpoint: LayerFsEndpoint },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "platform", rename_all = "snake_case", deny_unknown_fields)]
pub enum LayerFsEndpoint {
    Native { executable: PathBuf },
    Wsl { distro: String, executable: String, linux_home: String },
}
impl LayerFsEndpoint {
    pub fn validate(&self) -> Result<()> {
        fn plain(s: &str) -> bool { !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control) }
        fn linux_path(s: &str) -> bool {
            plain(s) && s.starts_with('/') && s != "/" && !s.starts_with("/mnt/") &&
                !s.contains('\\') && s.split('/').skip(1).all(|p| !p.is_empty() && p != "." && p != "..")
        }
        match self {
            Self::Native { executable } => ensure!(executable.is_absolute() && executable.to_str().is_some_and(plain), "LayerFS requires an explicit absolute executable"),
            Self::Wsl { distro, executable, linux_home } => ensure!(plain(distro) && distro.len() <= 128 && distro.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric) && distro.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'|b'.')) && linux_path(executable) && linux_path(linux_home) && linux_home.starts_with("/home/") && linux_home.split('/').count() >= 4, "LayerFS requires an explicit WSL2 distribution and absolute Linux paths"),
        }
        Ok(())
    }
}
impl SnapshotPreference {
    pub fn validate(&self) -> Result<()> {
        if let Self::LayerFs { endpoint } = self { endpoint.validate()?; }
        Ok(())
    }
    /// Effective backend selection for future operations. Callers must prove
    /// admission by the exact endpoint via the actual backend adapter; a UI
    /// probe or stored JSON value is not admission. Existing descriptors
    /// always use their original backend independent of this default.
    pub fn for_new_operation<'a>(&'a self, project_override: Option<&'a Self>, admitted: Option<&LayerFsEndpoint>) -> Result<&'a Self> {
        let preferred = project_override.unwrap_or(self);
        preferred.validate()?;
        if let Self::LayerFs { endpoint } = preferred {
            ensure!(admitted == Some(endpoint), "Preferred LayerFS backend is not admitted; explicitly select Native or repair the LayerFS configuration");
        }
        Ok(preferred)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SnapshotSettings { pub revision: u64, pub preference: SnapshotPreference }
const APPLICATION_ID: i32 = 0x4c53534e; // LSSN
impl SnapshotSettings {
    pub fn default_path() -> Result<PathBuf> {
        Ok(litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("workspace-snapshots.sqlite"))
    }
    pub fn load_device() -> Result<Self> { Self::load(&Self::default_path()?) }
    pub fn save_device(&self, next: SnapshotPreference) -> Result<Self> { self.save(&Self::default_path()?, next) }
    pub fn load(path: &Path) -> Result<Self> {
        validate_path(path)?;
        if !ordinary_file(path)? { return Ok(Self::default()); }
        let db = open(path, false)?;
        read(&db)
    }
    pub fn save(&self, path: &Path, preference: SnapshotPreference) -> Result<Self> {
        validate_path(path)?;
        preference.validate()?;
        let parent = path.parent().context("Missing preference directory")?;
        fs::create_dir_all(parent)?;
        ensure_directory(parent)?;
        ordinary_file(path)?;
        let mut db = open(path, true)?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let initial = read(&tx)?;
        ensure!(&initial == self, "Snapshot preference changed; reopen and retry");
        if initial.preference == preference { return Ok(initial); }
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.pragma_update(None, "user_version", 1)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS snapshot_default (singleton INTEGER PRIMARY KEY CHECK(singleton=1),revision INTEGER NOT NULL CHECK(revision>0),preference TEXT NOT NULL)")?;
        let revision = initial.revision.checked_add(1).context("Snapshot preference revision exhausted")?;
        ensure!(revision <= i64::MAX as u64, "Snapshot preference revision exhausted");
        let bytes = serde_json::to_string(&preference)?;
        ensure!(bytes.len() <= 16384, "Snapshot preference exceeds limit");
        tx.execute("INSERT INTO snapshot_default VALUES (1,?1,?2) ON CONFLICT(singleton) DO UPDATE SET revision=excluded.revision,preference=excluded.preference", params![revision as i64, bytes])?;
        tx.commit()?;
        Ok(Self { revision, preference })
    }
}
fn validate_path(path: &Path) -> Result<()> {
    ensure!(path.is_absolute() && path.file_name().is_some(), "Snapshot preference path must be absolute");
    if let Some(parent) = path.parent() { if parent.exists() { ensure_directory(parent)?; } }
    Ok(())
}
fn ensure_directory(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(m.is_dir() && !m.file_type().is_symlink(), "Snapshot preference directory is not ordinary");
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; ensure!(m.file_attributes() & 0x400 == 0, "Snapshot preference directory is a reparse point"); }
    Ok(())
}
fn ordinary_file(path: &Path) -> Result<bool> {
    let m = match fs::symlink_metadata(path) { Ok(m) => m, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false), Err(e) => return Err(e.into()) };
    ensure!(m.is_file() && !m.file_type().is_symlink() && m.len() <= 256 * 1024, "Invalid snapshot preference file");
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; ensure!(m.file_attributes() & 0x400 == 0, "Snapshot preference file is a reparse point"); }
    Ok(true)
}
fn open(path: &Path, write: bool) -> Result<Connection> {
    let mode = if write { OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE } else { OpenFlags::SQLITE_OPEN_READ_ONLY };
    let db = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_millis(250))?;
    db.pragma_update(None, "trusted_schema", "OFF")?;
    Ok(db)
}
fn read(db: &Connection) -> Result<SnapshotSettings> {
    // A failed first transaction may leave a new SQLite file with no table.
    let table: i64 = db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='snapshot_default'", [], |r| r.get(0))?;
    let application: i32 = db.pragma_query_value(None, "application_id", |r|r.get(0))?;
    let schema: i32 = db.pragma_query_value(None, "user_version", |r|r.get(0))?;
    if table == 0 {
        let count:i64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get(0))?;
        ensure!(application==0 && schema==0 && count==0,"Not a snapshot preference store");
        return Ok(SnapshotSettings::default());
    }
    ensure!(application==APPLICATION_ID && schema==1, "Unknown snapshot preference store format");
    let row: Option<(i64, String)> = db.query_row("SELECT revision,preference FROM snapshot_default WHERE singleton=1 AND length(preference)<=16384", [], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((revision, data)) = row else {
        let count:i64=db.query_row("SELECT count(*) FROM snapshot_default",[],|r|r.get(0))?;
        ensure!(count==0,"Invalid snapshot preference record");
        return Ok(SnapshotSettings::default());
    };
    ensure!(revision > 0, "Invalid snapshot revision");
    let preference: SnapshotPreference = serde_json::from_str(&data)?;
    preference.validate()?;
    Ok(SnapshotSettings { revision: revision as u64, preference })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_explicit_preference_without_activation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.sqlite");
        let empty = SnapshotSettings::load(&path)?;
        assert_eq!(empty.preference, SnapshotPreference::Native);
        assert!(!path.exists());
        let endpoint = LayerFsEndpoint::Wsl { distro:"Ubuntu".into(), executable:"/usr/bin/layerfs".into(), linux_home:"/home/local/.layerfs".into() };
        let preference = SnapshotPreference::LayerFs { endpoint: endpoint.clone() };
        let saved = empty.save(&path, preference.clone())?;
        assert_eq!(SnapshotSettings::load(&path)?, saved);
        assert!(saved.preference.for_new_operation(None, None).is_err());
        assert_eq!(saved.preference.for_new_operation(None, Some(&endpoint))?, &preference);
        assert_eq!(saved.preference.for_new_operation(Some(&SnapshotPreference::Native), None)?, &SnapshotPreference::Native);
        assert!(empty.save(&path, SnapshotPreference::Native).is_err());
        let reverted = saved.save(&path, SnapshotPreference::Native)?;
        assert_eq!(reverted.revision, 2);
        assert_eq!(SnapshotSettings::load(&path)?, reverted);
        Ok(())
    }
    #[test]
    fn rejects_unsafe_endpoint_and_corruption() -> Result<()> {
        let dir = tempfile::tempdir()?; let path = dir.path().join("settings.sqlite");
        let empty = SnapshotSettings::load(&path)?;
        let wsl = SnapshotPreference::LayerFs { endpoint: LayerFsEndpoint::Wsl {distro:"--exec".into(),executable:"/usr/bin/layerfs".into(),linux_home:"/mnt/c/Users/owner".into()} };
        assert!(empty.save(&path, wsl).is_err()); assert!(!path.exists());
        fs::write(&path, b"bad content")?;
        assert!(SnapshotSettings::load(&path).is_err());
        assert!(empty.save(&path, SnapshotPreference::Native).is_err());
        assert_eq!(fs::read(&path)?, b"bad content"); Ok(())
    }
}
