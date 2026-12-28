//! Plugin-private scalar preferences. No access to native app/global settings.
use super::*;
use std::collections::BTreeMap;
const PREF_BYTES: usize = 256 * 1024;
const MAX_PREFS: usize = 256;
/// Own the exclusive lock, not merely the file handle. On Unix flock locks
/// belong to an open-file description, and a concurrent fork (even with
/// close-on-exec) can temporarily retain a duplicate after the original closes.
/// Explicit unlock releases that description's lock before closing our handle.
/// It does not remove the sentinel, retry contention, or weaken mutual exclusion.
struct PreferenceLock {
    file: File,
    held: bool,
}
impl PreferenceLock {
    fn acquire(path:&Path)->Result<Self>{
        let file=OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        file.try_lock().map_err(|e|anyhow!("plugin preferences locked by another invocation: {e}"))?;
        Ok(Self{file,held:true})
    }
    fn release(&mut self)->Result<()>{
        if self.held{
            // Keep held=true on error so the guard still attempts cleanup.
            self.file.unlock().context("release plugin preferences lock")?;
            self.held=false;
        }
        Ok(())
    }
}
impl Drop for PreferenceLock{
    fn drop(&mut self){
        // Error paths (failed preference validation, launch, timeout, etc.)
        // release explicitly too; falling back to close alone can retain flock
        // in an unrelated child until its pending exec completes.
        let _=self.release();
    }
}
pub(crate) struct PreferenceTxn {
    path: PathBuf,
    lock: PreferenceLock,
    values: BTreeMap<String, Value>,
}
fn validate(v: BTreeMap<String, Value>) -> Result<BTreeMap<String, Value>> {
    ensure!(v.len() <= MAX_PREFS, "plugin preference count exceeded");
    for (key, value) in &v {
        ensure!(
            !key.is_empty() && key.len() <= 256 && !key.chars().any(char::is_control),
            "invalid private preference key"
        );
        ensure!(
            value.is_boolean()
                || value
                    .as_i64()
                    .map(|n| i32::try_from(n).is_ok())
                    .unwrap_or(false)
                || value
                    .as_str()
                    .map(|s| s.len() <= 16 * 1024 && !s.contains('\0'))
                    .unwrap_or(false),
            "unsupported private preference value"
        );
    }
    ensure!(
        serde_json::to_vec(&v)?.len() <= PREF_BYTES,
        "private preference size exceeded"
    );
    Ok(v)
}
impl PreferenceTxn {
    pub(crate) fn open(root: &Path, id: &str) -> Result<Self> {
        let dir = root.join(digest(id));
        let m = fs::symlink_metadata(&dir)?;
        ensure!(
            m.is_dir() && !m.file_type().is_symlink() && fs::canonicalize(&dir)?.starts_with(root),
            "unsafe plugin preferences directory"
        );
        let lock = dir.join("preferences.lock");
        match fs::symlink_metadata(&lock) {
            Ok(m)=>ensure!(m.is_file()&&!m.file_type().is_symlink(),"unsafe plugin preference lock"),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
        // Guard is constructed immediately after acquisition, before reading
        // preferences: malformed state must release through the same path.
        let lock=PreferenceLock::acquire(&lock)?;
        let path = dir.join("preferences.json");
        let values = if path.exists() {
            validate(serde_json::from_slice::<BTreeMap<String, Value>>(
                &read_bounded(&path, PREF_BYTES as u64)?,
            )?)?
        } else {
            BTreeMap::new()
        };
        Ok(Self {
            path,
            lock,
            values,
        })
    }
    /// Called on normal worker completion after all child/process cleanup.
    /// Return a real release error to the caller; Drop covers early returns.
    pub(crate) fn release(&mut self)->Result<()>{self.lock.release()}
    pub(crate) fn context(&self) -> Value {
        json!(self.values)
    }
    pub(crate) fn commit(&mut self, value: &Value) -> Result<()> {
        ensure!(self.lock.held,"plugin preference transaction already released");
        let next = validate(serde_json::from_value::<BTreeMap<String, Value>>(
            value.clone(),
        )?)?;
        if next == self.values {
            return Ok(());
        }
        let parent = self.path.parent().context("preference directory missing")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), &next)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)
            .map_err(|e| anyhow!("save private plugin preferences: {}", e.error))?;
        #[cfg(unix)]
        {
            File::open(parent)?.sync_all()?;
        }
        self.values = next;
        Ok(())
    }
}


#[cfg(test)]
mod tests{
    use super::*;
    fn setup()->(tempfile::TempDir,String){
        let td=tempfile::tempdir().unwrap();let id="prefs-lock-fixture@lit.local".to_owned();
        fs::create_dir(td.path().join(digest(&id))).unwrap();(td,id)
    }
    #[test]
    fn malformed_preferences_and_explicit_release_keep_exclusive_semantics(){
        let(td,id)=setup();
        let path=td.path().join(digest(&id)).join("preferences.json");
        fs::write(&path,b"{invalid-json").unwrap();
        assert!(PreferenceTxn::open(td.path(),&id).is_err());
        fs::remove_file(&path).unwrap();
        let mut first=PreferenceTxn::open(td.path(),&id).unwrap();
        assert!(PreferenceTxn::open(td.path(),&id).is_err());
        first.commit(&json!({"counter":1})).unwrap();
        first.release().unwrap();
        assert!(first.commit(&json!({"counter":2})).is_err());
        // Explicitly released guard can be dropped after the next invocation
        // acquires; its Drop must not unlock the new independent description.
        let second=PreferenceTxn::open(td.path(),&id).unwrap();
        assert_eq!(second.context()["counter"],1);
        drop(first);
        assert!(PreferenceTxn::open(td.path(),&id).is_err());
        drop(second);
        PreferenceTxn::open(td.path(),&id).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn inherited_open_description_does_not_retain_released_preference_lock(){
        let(td,id)=setup();
        let mut first=PreferenceTxn::open(td.path(),&id).unwrap();
        // File::try_clone duplicates the same open-file description, exactly
        // the flock-lifetime mechanism of an overlapping pre-exec fork.
        // Keep it alive after the owner returns, without unsafe multithreaded fork.
        let inherited=first.lock.file.try_clone().unwrap();
        assert!(PreferenceTxn::open(td.path(),&id).is_err());
        first.commit(&json!({"counter":7})).unwrap();
        drop(first);
        // Pre-fix: this was WouldBlock until inherited closed, even though the
        // actual invocation had returned. No sleeps/retries in this regression.
        let second=PreferenceTxn::open(td.path(),&id).unwrap();
        assert_eq!(second.context()["counter"],7);
        assert!(PreferenceTxn::open(td.path(),&id).is_err());
        drop(inherited);
        assert!(PreferenceTxn::open(td.path(),&id).is_err());
        drop(second);
        PreferenceTxn::open(td.path(),&id).unwrap();
    }
}
