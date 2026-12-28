//! Local authorization metadata and audit ledger; never part of a .lit unit.
use super::*;
use anyhow::ensure;
use rusqlite::{params, Connection};
use crate::private_store::{create_private_base,validate_db_files,validate_local_filesystem};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuditMode {
    Durable,
    #[cfg(test)] LegacyDelete,
}
pub(crate) struct Store {
    conn: Connection,
    path:PathBuf,
    binding:LibraryBinding,
    read_fault:Arc<AtomicBool>,
    write_gate:Arc<audit_group::WriteGate>,
    #[cfg(test)] mode: AuditMode,
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct Disk {
    pub clients: HashMap<String, Client>,
    pub families: HashMap<String, Family>,
    pub refresh: HashMap<String, RefreshEntry>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEntry {
    pub time: u64,
    pub client_id: String,
    pub event: String,
    pub outcome: String,
    pub scope: String,
}
impl Store {
    pub fn open(base: &Path, root: &Path, issuer: &str) -> Result<Self> {
        Self::open_mode(base,root,issuer,AuditMode::Durable)
    }
    pub(crate) fn open_mode(base:&Path,root:&Path,issuer:&str,mode:AuditMode)->Result<Self>{
        ensure_absolute(base)?;
        create_private_base(base)?;
        let base = fs::canonicalize(base)?;
        validate_local_filesystem(&base)?;
        let root = fs::canonicalize(root)?;
        if base.starts_with(&root) || root.starts_with(&base) {
            bail!("MCP authorization store must be separate from synced library")
        }
        let binding = library_marker(&root)?;
        let mut digest = Sha256::new();
        digest.update(root.as_os_str().as_encoded_bytes());
        digest.update(b"\0");
        digest.update(binding.marker.as_bytes());
        digest.update(b"\0");
        digest.update(issuer.as_bytes());
        let key = hex(&digest.finalize());
        let path = base.join(format!("{key}.sqlite"));
        match fs::symlink_metadata(&path){
            Ok(_)=>{},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
                // Do not replace an existing file or follow a dangling symlink.
                let mut opt=fs::OpenOptions::new();
                opt.create_new(true).write(true);
                #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt;opt.mode(0o600); }
                opt.open(&path)?.sync_all()?;
            },
            Err(e)=>return Err(e.into()),
        }
        validate_db_files(&path)?;
        let conn=Connection::open(&path)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        conn.execute_batch("PRAGMA synchronous=FULL")?;
        let journal = match mode {
            AuditMode::Durable=>"WAL",
            #[cfg(test)] AuditMode::LegacyDelete=>"DELETE",
        };
        let actual:String=conn.query_row(&format!("PRAGMA journal_mode={journal}"),[],|r|r.get(0))?;
        if !actual.eq_ignore_ascii_case(journal) {
            bail!("authorization store cannot establish requested durable journal: {actual}");
        }
        conn.execute_batch("PRAGMA synchronous=FULL;PRAGMA wal_autocheckpoint=1000;PRAGMA journal_size_limit=67108864;CREATE TABLE IF NOT EXISTS auth_state(id INTEGER PRIMARY KEY CHECK(id=1), data TEXT NOT NULL);CREATE TABLE IF NOT EXISTS audit(id INTEGER PRIMARY KEY, time INTEGER NOT NULL, client_id TEXT NOT NULL,event TEXT NOT NULL,outcome TEXT NOT NULL,scope TEXT NOT NULL);")?;
        let sync:i64=conn.query_row("PRAGMA synchronous",[],|r|r.get(0))?;
        if sync!=2 { bail!("authorization store synchronous FULL not established"); }
        validate_db_files(&path)?;
        // On first creation, make directory entry durable as well as SQLite data.
        #[cfg(unix)] { fs::File::open(&base)?.sync_all()?; }
        Ok(Self{conn,path,binding,read_fault:Arc::new(AtomicBool::new(false)),write_gate:Arc::new(audit_group::WriteGate::default()),#[cfg(test)] mode})
    }
    pub(crate) fn stage_location(&self)->Result<(PathBuf,String)>{
        let base=self.path.parent().context("missing authorization directory")?.to_path_buf();
        let key=self.path.file_stem().and_then(|p|p.to_str()).context("missing authorization namespace")?;
        ensure!(key.len()==64&&key.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid authorization namespace");
        Ok((base,key.into()))
    }
    pub(crate) fn library_matches(&self)->bool{self.binding.current()}
    pub(crate) fn read_faulted(&self)->bool{self.read_fault.load(Ordering::Acquire)}
    pub(crate) fn group_connection(&self)->Result<Connection>{
        validate_db_files(&self.path)?;
        let conn=Connection::open_with_flags(&self.path,rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE|rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        let journal:String=conn.query_row("PRAGMA journal_mode",[],|r|r.get(0))?;
        ensure!(journal.eq_ignore_ascii_case("wal"),"read audit requires WAL");
        conn.execute_batch("PRAGMA synchronous=FULL;PRAGMA wal_autocheckpoint=1000;PRAGMA journal_size_limit=67108864;")?;
        let sync:i64=conn.query_row("PRAGMA synchronous",[],|r|r.get(0))?;
        ensure!(sync==2,"read audit synchronous FULL not established");
        validate_db_files(&self.path)?;
        Ok(conn)
    }
    pub(crate) fn start_group(&self)->Result<audit_group::GroupAudit>{
        audit_group::GroupAudit::start(self.group_connection()?,self.read_fault.clone(),self.write_gate.clone())
    }
    #[cfg(test)]
    pub(crate) fn read_fault_handle(&self)->Arc<AtomicBool>{self.read_fault.clone()}
    #[cfg(test)]
    pub(crate) fn write_gate_handle(&self)->Arc<audit_group::WriteGate>{self.write_gate.clone()}
    pub fn load(&self) -> Result<Disk> {
        use rusqlite::OptionalExtension;
        let row: Option<String> = self
            .conn
            .query_row("SELECT data FROM auth_state WHERE id=1", [], |r| r.get(0))
            .optional()?;
        match row {
            Some(s) => {
                if s.len() > 32 * 1024 * 1024 {
                    bail!("MCP authorization store exceeds size budget")
                }
                Ok(serde_json::from_str(&s)?)
            }
            None => Ok(Disk::default()),
        }
    }
    fn write_disk(conn:&Connection,disk:&Disk)->Result<()> {
        let data=serde_json::to_string(disk)?;
        if data.len()>32*1024*1024 {bail!("MCP authorization store exceeds size budget")}
        conn.execute("INSERT INTO auth_state(id,data) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET data=excluded.data",[data])?;
        Ok(())
    }
    #[cfg(test)]
    pub fn save(&self,disk:&Disk)->Result<()> {let _lease=self.write_gate.enter(true)?;Self::write_disk(&self.conn,disk)}
    pub(crate) fn append_audit(conn:&Connection,client:&str,event:&str,outcome:&str,scope:&str)->Result<()> {
        phase!("audit_insert_sql",conn.execute("INSERT INTO audit(time,client_id,event,outcome,scope) VALUES(?1,?2,?3,?4,?5)",params![now() as i64,client,event,outcome,scope]))?;
        let id=conn.last_insert_rowid();
        // Keep exactly the prior id-window policy, without a second commit or max scan.
        if id>10000 {phase!("audit_trim_sql",conn.execute("DELETE FROM audit WHERE id<=?1",[id-10000]))?;}
        Ok(())
    }
    /// Durable before/after request records remain separate commits. Within a
    /// record, append and bounded trim are one transaction.
    pub fn audit(&self,client:&str,event:&str,outcome:&str,scope:&str)->Result<()> {
        let _lease=self.write_gate.enter(true)?;
        #[cfg(test)]
        if self.mode==AuditMode::LegacyDelete {
            self.conn.execute("INSERT INTO audit(time,client_id,event,outcome,scope) VALUES(?1,?2,?3,?4,?5)",params![now() as i64,client,event,outcome,scope])?;
            self.conn.execute("DELETE FROM audit WHERE id < (SELECT max(id)-9999 FROM audit)",[])?;
            return Ok(());
        }
        let tx=phase!("audit_begin",self.conn.unchecked_transaction())?;
        Self::append_audit(&tx,client,event,outcome,scope)?;
        phase!("audit_commit",tx.commit())?;
        Ok(())
    }
    /// State changes and corresponding security audit are acknowledged together;
    /// a crash between them cannot leave a committed rotation without its log.
    pub fn save_and_audit(&self,disk:&Disk,client:&str,event:&str,outcome:&str,scope:&str)->Result<()> {
        #[cfg(test)]
        if self.mode==AuditMode::LegacyDelete {let _lease=self.write_gate.enter(true)?;Self::write_disk(&self.conn,disk)?;drop(_lease);return self.audit(client,event,outcome,scope);}
        let _lease=self.write_gate.enter(true)?;
        let tx=self.conn.unchecked_transaction()?;
        Self::write_disk(&tx,disk)?;
        Self::append_audit(&tx,client,event,outcome,scope)?;
        tx.commit()?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn seed_full_audit_for_profile(&self)->Result<()> {
        let _lease=self.write_gate.enter(true)?;
        let tx=self.conn.unchecked_transaction()?;
        let existing:i64=tx.query_row("SELECT count(*) FROM audit",[],|r|r.get(0))?;
        {let mut q=tx.prepare_cached("INSERT INTO audit(time,client_id,event,outcome,scope) VALUES(1,'synthetic','seed','ok','library:read')")?;
        for _ in existing..10000 {q.execute([])?;}}
        tx.commit()?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn profile_audit_count(&self)->Result<i64>{Ok(self.conn.query_row("SELECT count(*) FROM audit",[],|r|r.get(0))?)}
    #[cfg(test)]
    pub(crate) fn profile_event_count(&self,event:&str,outcome:&str)->Result<usize>{Ok(self.conn.query_row("SELECT count(*) FROM audit WHERE event=?1 AND outcome=?2",params![event,outcome],|r|r.get::<_,i64>(0))? as usize)}
    #[cfg(test)]
    pub(crate) fn profile_integrity(&self)->Result<String>{Ok(self.conn.query_row("PRAGMA integrity_check",[],|r|r.get(0))?)}
    pub fn audits(&self, limit: usize) -> Result<Vec<AuditEntry>> {
        let mut q = self.conn.prepare(
            "SELECT time,client_id,event,outcome,scope FROM audit ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = q.query_map([limit.min(1000) as i64], |r| {
            Ok(AuditEntry {
                time: r.get::<_, i64>(0)? as u64,
                client_id: r.get(1)?,
                event: r.get(2)?,
                outcome: r.get(3)?,
                scope: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
fn ensure_absolute(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        bail!("device-local authorization directory must be absolute")
    }
    Ok(())
}
pub(crate) fn default_base() -> Result<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let path = base
        .context("local application data directory unavailable")?
        .join("litshop")
        .join("mcp-auth");
    ensure_absolute(&path)?;
    Ok(path)
}

/// Runtime authority binds the marker's exact content and physical file
/// identity as observed at service startup. A copied marker into a replacement
/// directory cannot silently inherit a live session. Persistent profile keys
/// remain path+marker+issuer, preserving ordinary stop/start behavior.
#[derive(Debug,Clone,PartialEq,Eq)]
struct LibraryBinding{
    root:PathBuf,
    marker:String,
    marker_identity:(u64,u64),
    root_identity:(u64,u64),
}
impl LibraryBinding{
    fn current(&self)->bool{read_library_marker(&self.root).is_ok_and(|m|m==*self)}
}
fn real_dir(path:&Path)->Result<fs::Metadata>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"invalid device-local library directory");
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT==0,"library directory reparse point denied");
    }
    Ok(m)
}
fn directory_identity(path:&Path, metadata:&fs::Metadata)->Result<(u64,u64)>{
    #[cfg(unix)]{
        use std::os::unix::fs::MetadataExt;
        let _=path;
        return Ok((metadata.dev(),metadata.ino()));
    }
    #[cfg(windows)]{
        use std::os::windows::{fs::OpenOptionsExt,io::AsRawHandle};
        use windows_sys::Win32::{Foundation::HANDLE,Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION,GetFileInformationByHandle,FILE_FLAG_BACKUP_SEMANTICS,FILE_FLAG_OPEN_REPARSE_POINT,FILE_ATTRIBUTE_REPARSE_POINT}};
        let _=metadata;
        let f=fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        ensure!(unsafe{GetFileInformationByHandle(f.as_raw_handle() as HANDLE,&mut info)}!=0&&info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT==0,"invalid library directory identity");
        return Ok((info.dwVolumeSerialNumber as u64,((info.nFileIndexHigh as u64)<<32)|info.nFileIndexLow as u64));
    }
    #[cfg(not(any(unix,windows)))]bail!("library directory identity unavailable");
}
fn marker_identity(file:&fs::File)->Result<(u64,u64)>{
    #[cfg(unix)]{
        use std::os::unix::fs::MetadataExt;
        let m=file.metadata()?;
        ensure!(m.is_file()&&m.nlink()==1,"invalid library marker file identity");
        return Ok((m.dev(),m.ino()));
    }
    #[cfg(windows)]{
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::HANDLE,Storage::FileSystem::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION,FILE_ATTRIBUTE_REPARSE_POINT}};
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        ensure!(unsafe{GetFileInformationByHandle(file.as_raw_handle() as HANDLE,&mut info)}!=0&&info.nNumberOfLinks==1&&info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT==0,"invalid library marker file identity");
        return Ok((info.dwVolumeSerialNumber as u64,((info.nFileIndexHigh as u64)<<32)|info.nFileIndexLow as u64));
    }
    #[cfg(not(any(unix,windows)))]bail!("library marker identity unavailable");
}
fn read_library_marker(root:&Path)->Result<LibraryBinding>{
    let root_metadata=real_dir(root)?;
    let root_identity=directory_identity(root,&root_metadata)?;
    let device=root.join("device");
    real_dir(&device)?;
    let path=device.join("mcp-library-id");
    let metadata=fs::symlink_metadata(&path)?;
    ensure!(metadata.is_file()&&!metadata.file_type().is_symlink()&&metadata.len()==43,"invalid device-local MCP library marker");
    let mut opts=fs::OpenOptions::new();opts.read(true);
    #[cfg(unix)]{
        use std::os::unix::fs::OpenOptionsExt;opts.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]{
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file=opts.open(&path)?;
    let identity=marker_identity(&file)?;
    let mut bytes=Vec::new();file.take(44).read_to_end(&mut bytes)?;
    ensure!(bytes.len()==43&&bytes.iter().all(|b|b.is_ascii_alphanumeric()||*b==b'-'||*b==b'_'),"invalid device-local MCP library marker");
    let marker=String::from_utf8(bytes)?;
    Ok(LibraryBinding{root:root.to_owned(),marker,marker_identity:identity,root_identity})
}
fn library_marker(root:&Path)->Result<LibraryBinding> {
    real_dir(root)?;
    let device=root.join("device");
    if !device.exists(){fs::create_dir(&device)?;}
    real_dir(&device)?;
    let path=device.join("mcp-library-id");
    match fs::symlink_metadata(&path) {
        Ok(_)=>{},
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{
            let mut opt=fs::OpenOptions::new();opt.create_new(true).write(true);
            #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opt.mode(0o600);}
            let mut file=opt.open(&path)?;
            file.write_all(secret().as_bytes())?;file.sync_all()?;
            #[cfg(unix)]{fs::File::open(&device)?.sync_all()?;}
        },
        Err(e)=>return Err(e.into()),
    }
    read_library_marker(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    const ISSUER:&str="http://127.0.0.1:34534";
    fn paths(td:&Path)->(PathBuf,PathBuf){
        let root=td.join("library");fs::create_dir_all(&root).unwrap();
        (root,td.join("auth"))
    }
    fn state(revoked:bool)->Disk{
        let mut disk=Disk::default();
        disk.families.insert("family".into(),Family{client_id:"client".into(),resource:format!("{ISSUER}/mcp"),cap:Capability::library(),expires:now()+3600,revoked,rotations:1});
        disk.refresh.insert(hex(&hash("synthetic_refresh")),RefreshEntry{family:"family".into(),used:revoked});
        disk
    }
    fn db_path(base:&Path)->PathBuf{
        fs::read_dir(base).unwrap().map(|e|e.unwrap().path()).find(|p|p.extension().and_then(|s|s.to_str())==Some("sqlite")).unwrap()
    }
    fn suffix(path:&Path,suffix:&str)->PathBuf{let mut n=path.as_os_str().to_os_string();n.push(suffix);PathBuf::from(n)}
    #[test]
    fn wal_full_atomic_state_and_trim_roll_back_together() {
        let td=tempfile::tempdir().unwrap();let (root,base)=paths(td.path());
        let store=Store::open(&base,&root,ISSUER).unwrap();
        assert_eq!(store.conn.query_row("PRAGMA journal_mode",[],|r|r.get::<_,String>(0)).unwrap().to_lowercase(),"wal");
        assert_eq!(store.conn.query_row("PRAGMA synchronous",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        store.save_and_audit(&state(false),"client","token","issued","library:read").unwrap();
        store.conn.execute_batch("CREATE TRIGGER deny_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected audit fault'); END;").unwrap();
        assert!(store.save_and_audit(&state(true),"native-user","revoke_all","ok","").is_err());
        assert!(!store.load().unwrap().families["family"].revoked);
        assert_eq!(store.audits(100).unwrap().len(),1);
        store.conn.execute_batch("DROP TRIGGER deny_audit").unwrap();
        let tx=store.conn.unchecked_transaction().unwrap();
        {
            let mut q=tx.prepare_cached("INSERT INTO audit(time,client_id,event,outcome,scope) VALUES(1,'client','request','ok','library:read')").unwrap();
            for _ in 1..10000 {q.execute([]).unwrap();}
        }
        tx.commit().unwrap();
        store.save_and_audit(&state(true),"native-user","revoke_all","ok","").unwrap();
        let (count,min,max):(i64,i64,i64)=store.conn.query_row("SELECT count(*),min(id),max(id) FROM audit",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!((count,min,max),(10000,2,10001));
        assert!(store.load().unwrap().families["family"].revoked);
        assert_eq!(store.audits(1).unwrap()[0].event,"revoke_all");
        assert_eq!(store.conn.query_row("PRAGMA integrity_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    }

    #[test]
    fn legacy_delete_ledger_migrates_to_wal_without_losing_state_or_audit(){
        let td=tempfile::tempdir().unwrap();let (root,base)=paths(td.path());
        {
            let old=Store::open_mode(&base,&root,ISSUER,AuditMode::LegacyDelete).unwrap();
            old.save_and_audit(&state(false),"client","token","issued","library:read").unwrap();
            old.save_and_audit(&state(true),"native-user","revoke_all","ok","").unwrap();
            assert_eq!(old.conn.query_row("PRAGMA journal_mode",[],|r|r.get::<_,String>(0)).unwrap().to_lowercase(),"delete");
        }
        let new=Store::open(&base,&root,ISSUER).unwrap();
        assert!(new.load().unwrap().families["family"].revoked);
        assert_eq!(new.audits(10).unwrap().iter().map(|a|a.event.as_str()).collect::<Vec<_>>(),vec!["revoke_all","token"]);
        assert_eq!(new.conn.query_row("PRAGMA journal_mode",[],|r|r.get::<_,String>(0)).unwrap().to_lowercase(),"wal");
        new.audit("native-user","post_migration","ok","").unwrap();
        assert_eq!(new.audits(10).unwrap().iter().map(|a|a.event.as_str()).collect::<Vec<_>>(),vec!["post_migration","revoke_all","token"]);
        assert_eq!(new.conn.query_row("PRAGMA integrity_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    }

    /// Child is deliberately terminated without Connection::drop or checkpoint.
    #[test]
    fn wal_crash_child() {
        let Some(dir)=std::env::var_os("LIT_MCP_WAL_CRASH_FIXTURE") else {return};
        let (root,base)=paths(Path::new(&dir));
        let store=Store::open(&base,&root,ISSUER).unwrap();
        store.save_and_audit(&state(false),"client","token","issued","library:read").unwrap();
        store.save_and_audit(&state(true),"native-user","revoke_all","ok","").unwrap();
        assert!(fs::metadata(suffix(&db_path(&base),"-wal")).unwrap().len()>0);
        std::process::exit(0);
    }
    #[test]
    fn abrupt_process_exit_preserves_revocation_and_audit_in_wal() {
        let td=tempfile::tempdir().unwrap();
        let status=Command::new(std::env::current_exe().unwrap()).arg("--exact").arg("auth_store::tests::wal_crash_child").arg("--nocapture")
            .env("LIT_MCP_WAL_CRASH_FIXTURE",td.path()).status().unwrap();
        assert!(status.success());
        let (root,base)=paths(td.path());
        assert!(fs::metadata(suffix(&db_path(&base),"-wal")).unwrap().len()>0,"child must leave actual uncheckpointed WAL");
        let store=Store::open(&base,&root,ISSUER).unwrap();
        let disk=store.load().unwrap();
        assert!(disk.families["family"].revoked);
        assert!(disk.refresh[&hex(&hash("synthetic_refresh"))].used);
        assert!(!serde_json::to_string(&disk).unwrap().contains("synthetic_refresh"));
        let log=store.audits(2).unwrap();
        assert_eq!(log.len(),2);assert_eq!(log[0].event,"revoke_all");assert_eq!(log[1].event,"token");
        assert_eq!(store.conn.query_row("PRAGMA integrity_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_broad_permissions_symlinks_and_hardlinks_before_sqlite_open(){
        use std::os::unix::fs::{PermissionsExt,symlink};
        let td=tempfile::tempdir().unwrap();let (root,base)=paths(td.path());
        { let store=Store::open(&base,&root,ISSUER).unwrap();store.audit("c","test","ok","").unwrap(); }
        let db=db_path(&base);
        let wal=suffix(&db,"-wal");let shm=suffix(&db,"-shm");let journal=suffix(&db,"-journal");
        fs::set_permissions(&db,fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open(&base,&root,ISSUER).is_err());
        fs::set_permissions(&db,fs::Permissions::from_mode(0o600)).unwrap();
        let alias=base.join("hardlink");fs::hard_link(&db,&alias).unwrap();
        assert!(Store::open(&base,&root,ISSUER).is_err());fs::remove_file(alias).unwrap();
        symlink(td.path().join("missing-target"),&wal).unwrap();
        assert!(Store::open(&base,&root,ISSUER).is_err());fs::remove_file(&wal).unwrap();
        fs::write(&shm,b"bad").unwrap();fs::set_permissions(&shm,fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open(&base,&root,ISSUER).is_err());fs::remove_file(&shm).unwrap();
        fs::hard_link(&db,&journal).unwrap();
        assert!(Store::open(&base,&root,ISSUER).is_err());fs::remove_file(&journal).unwrap();
        let linked=td.path().join("linked-base");symlink(&base,&linked).unwrap();
        assert!(Store::open(&linked,&root,ISSUER).is_err());
        fs::set_permissions(&base,fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Store::open(&base,&root,ISSUER).is_err());fs::set_permissions(&base,fs::Permissions::from_mode(0o700)).unwrap();
        Store::open(&base,&root,ISSUER).unwrap();
    }
}
