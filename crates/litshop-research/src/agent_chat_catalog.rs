//! Device-local ownership of research conversations. This catalog is not an
//! Agent grant, an ACP session store, or a substitute for transcript archives.
//! A cross-project drop is a CAS of the association; previous scope and body
//! remain in the ownership history. No file in the original archive is touched.
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use uuid::Uuid;

const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_ROWS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatProject {
    pub id: String,
    pub root: PathBuf,
    pub generation: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatBody {
    pub title: String,
    pub draft: String,
    pub messages: Vec<(bool, String)>,
    /// Owner request only; never grants tools or file access by itself.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub workspace_policy:Option<litshop_plugins::approval_policy::WorkspaceAccessPolicy>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatRecord {
    pub id: String,
    pub revision: u64,
    pub project: Option<ChatProject>,
    pub readonly: bool,
    pub body: ChatBody,
}
fn uuid(id: &str) -> Result<()> {
    ensure!(Uuid::parse_str(id)?.hyphenated().to_string() == id, "Invalid chat or project identity");
    Ok(())
}
fn valid_project(project: &ChatProject) -> Result<()> {
    uuid(&project.id)?;
    ensure!(project.root.is_absolute() && project.generation > 0, "Missing exact project scope");
    Ok(())
}
fn valid_body(body: &ChatBody) -> Result<()> {
    ensure!(body.title.len() <= 4096 && body.draft.len() <= 512 * 1024 && body.messages.len() <= 8192
        && body.messages.iter().try_fold(body.title.len() + body.draft.len(),
            |sum, (_, msg)| sum.checked_add(msg.len())).is_some_and(|n| n <= MAX_BODY),
        "Conversation exceeds the local record limit");
    Ok(())
}
fn encode(record: &ChatRecord) -> Result<Vec<u8>> {
    uuid(&record.id)?;
    ensure!(record.revision > 0 && record.revision <= i64::MAX as u64 && (record.project.is_some() || record.readonly),
        "Unsupported chat revision or unowned writable conversation");
    if let Some(p)=&record.project { valid_project(p)?; }
    valid_body(&record.body)?;
    Ok(serde_json::to_vec(&record)?)
}
pub(crate) fn regular(path:&Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(m.is_file() && !m.file_type().is_symlink(), "Refusing a linked or non-file chat catalog");
            #[cfg(unix)] { use std::os::unix::fs::MetadataExt; ensure!(m.nlink()==1, "Refusing a linked chat catalog"); }
            #[cfg(windows)] { use std::os::windows::fs::MetadataExt; ensure!(m.file_attributes() & 0x400 == 0, "Refusing a reparse-point chat catalog"); }
        }
        Err(e) if e.kind()==std::io::ErrorKind::NotFound => {}
        Err(e)=>return Err(e.into()),
    }
    Ok(())
}
pub struct ChatPresence { file: fs::File, id: String, db: PathBuf }
pub struct ChatCatalog { db: Connection, path: PathBuf }
impl ChatCatalog {
    pub fn device() -> Result<Self> {
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        let root=registry.parent().context("Missing device config directory")?;
        let mut builder=fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)] { use std::os::unix::fs::DirBuilderExt; builder.mode(0o700); }
        builder.create(root)?;
        let metadata=fs::symlink_metadata(root)?;
        ensure!(metadata.is_dir() && !metadata.file_type().is_symlink(),"Invalid device config folder");
        Self::open(&root.join("research-chats.sqlite3"))
    }
    pub fn hold(&self,id:&str) -> Result<ChatPresence> {
        uuid(id)?;
        let path=self.path.with_extension(format!("chat-{id}.lock"));
        regular(&path)?;
        let mut options=fs::OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt; options.mode(0o600);}
        let file=options.open(&path)?;
        file.try_lock().context("Conversation is already open for writing in another window")?;
        regular(&path)?;
        Ok(ChatPresence{file,id:id.into(),db:self.path.clone()})
    }
    fn require_presence(&self,p:&ChatPresence)->Result<()> {
        ensure!(p.db==self.path && p.file.metadata()?.is_file(),"Conversation lease does not belong to this catalog");
        Ok(())
    }
    pub fn new_id()->String { Uuid::new_v4().to_string() }
    pub fn open(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute() && path.parent().is_some_and(Path::is_dir), "Missing chat catalog directory");
        regular(path)?;
        for ext in ["-journal","-wal","-shm"] {
            let mut side=path.as_os_str().to_os_string();side.push(ext);regular(Path::new(&side))?;
        }
        let mut options=fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt; options.mode(0o600);}
        match options.open(path) {
            Ok(f) => f.sync_all()?,
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>regular(path)?,
            Err(e)=>return Err(e.into()),
        }
        let mut db=Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(Duration::from_millis(350))?;
        db.pragma_update(None,"synchronous","FULL")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let schema:i64=tx.pragma_query_value(None,"user_version",|r|r.get(0))?;
        if schema==0 {
            let names:i64=tx.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get(0))?;
            ensure!(names==0, "Not a litshop chat catalog");
            tx.execute_batch("CREATE TABLE chat(id TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL CHECK(revision>0), owner TEXT, changed INTEGER NOT NULL, record BLOB NOT NULL);
                CREATE INDEX chat_by_owner ON chat(owner,changed DESC);
                CREATE TABLE association(seq INTEGER PRIMARY KEY, id TEXT NOT NULL, revision INTEGER NOT NULL, prior BLOB, next BLOB NOT NULL, UNIQUE(id,revision));
                PRAGMA application_id=1280525123; PRAGMA user_version=1;")?;
        } else {
            let app:i64=tx.pragma_query_value(None,"application_id",|r|r.get(0))?;
            ensure!(schema==1 && app==1280525123,"Unsupported chat catalog");
        }
        tx.commit()?;
        Ok(Self { db, path:fs::canonicalize(path)? })
    }
    fn read(db:&Connection,id:&str)->Result<Option<ChatRecord>> {
        uuid(id)?;
        let raw:Option<(u64,Option<String>,Vec<u8>)>=db.query_row("SELECT revision,owner,record FROM chat WHERE id=?",[id],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        raw.map(|(revision,owner,bytes)| {
            ensure!(bytes.len()<=MAX_BODY*6+128*1024,"Oversize chat record");
            let record:ChatRecord=serde_json::from_slice(&bytes)?;
            ensure!(record.id==id && record.revision==revision && record.project.as_ref().map(|p|p.id.as_str())==owner.as_deref(),
                "Chat catalog projection mismatch");
            valid_body(&record.body)?;
            if let Some(p)=&record.project {valid_project(p)?;} else {ensure!(record.readonly,"Invalid unowned chat");}
            Ok(record)
        }).transpose()
    }
    pub fn get(&self,id:&str)->Result<Option<ChatRecord>> {Self::read(&self.db,id)}
    fn create(&mut self,id:&str,p:Option<&ChatProject>,readonly:bool,b:&ChatBody)->Result<ChatRecord> {
        let result=ChatRecord{id:id.to_string(),revision:1,project:p.cloned(),readonly,body:b.clone()};
        let bytes=encode(&result)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO chat(id,revision,owner,changed,record) VALUES(?1,1,?2,(SELECT coalesce(max(changed),0)+1 FROM chat),?3)",
            params![id,p.map(|p|p.id.as_str()),&bytes])?;
        tx.execute("INSERT INTO association(id,revision,next) VALUES(?1,1,?2)",params![id,bytes])?;
        tx.commit()?;Ok(result)
    }
    pub fn insert(&mut self,id:&str,p:&ChatProject,b:&ChatBody)->Result<ChatRecord> {self.create(id,Some(p),false,b)}
    /// Only a read-only historical import may start without a project.
    pub fn import_legacy(&mut self,id:&str,b:&ChatBody)->Result<ChatRecord> {self.create(id,None,true,b)}
    pub fn save(&mut self,id:&str,expected_revision:u64,body:&ChatBody)->Result<ChatRecord> {
        let lease=self.hold(id)?;
        self.save_held(&lease,expected_revision,body)
    }
    pub fn save_held(&mut self,p:&ChatPresence,expected_revision:u64,body:&ChatBody)->Result<ChatRecord> {
        self.require_presence(p)?;
        let id=&p.id;
        valid_body(body)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut next=Self::read(&tx,id)?.context("Chat no longer exists")?;
        ensure!(!next.readonly && next.revision==expected_revision,"Chat changed or is read-only; reload");
        if next.body==*body {return Ok(next);}
        ensure!(body.messages.starts_with(&next.body.messages),"Previously saved messages cannot be removed or rewritten");
        next.revision+=1;next.body=body.clone();
        let n=tx.execute("UPDATE chat SET revision=?1,changed=(SELECT max(changed)+1 FROM chat),record=?2 WHERE id=?3 AND revision=?4",
            params![next.revision,encode(&next)?,id,expected_revision])?;
        ensure!(n==1,"Chat changed; reload");tx.commit()?;Ok(next)
    }
    pub fn associate(&mut self,id:&str,expected_revision:u64,expected_project:Option<&ChatProject>,target:&ChatProject,readonly:bool,body:&ChatBody)->Result<ChatRecord> {
        let lease=self.hold(id)?;
        self.associate_held(&lease,expected_revision,expected_project,target,readonly,body)
    }
    pub fn associate_held(&mut self,p:&ChatPresence,expected_revision:u64,expected_project:Option<&ChatProject>,target:&ChatProject,readonly:bool,body:&ChatBody)->Result<ChatRecord> {
        self.require_presence(p)?;
        let id=p.id.as_str();
        valid_project(target)?;valid_body(body)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior=Self::read(&tx,id)?.context("Chat no longer exists")?;
        ensure!(prior.revision==expected_revision && prior.project.as_ref()==expected_project,"Chat ownership changed; reload");
        ensure!(!prior.project.as_ref().is_some_and(|p|p.id==target.id || p.root==target.root),"Same or conflicting project identity");
        ensure!(if prior.readonly { body==&prior.body } else { body.messages.starts_with(&prior.body.messages) },
            "A prior transcript cannot be replaced during association");
        let next=ChatRecord{id:id.into(),revision:prior.revision+1,project:Some(target.clone()),
            readonly:readonly || prior.readonly || !body.messages.is_empty(),body:body.clone()};
        let bytes=encode(&next)?;
        let n=tx.execute("UPDATE chat SET revision=?1,owner=?2,changed=(SELECT max(changed)+1 FROM chat),record=?3 WHERE id=?4 AND revision=?5",
            params![next.revision,target.id,&bytes,id,expected_revision])?;
        ensure!(n==1,"Chat changed; reload");
        tx.execute("INSERT INTO association(id,revision,prior,next) VALUES(?1,?2,?3,?4)",params![id,next.revision,encode(&prior)?,bytes])?;
        tx.commit()?;Ok(next)
    }
    /// Only the host-reviewed physical relocation calls this method. One
    /// bounded transaction updates roots and records the historical association
    /// with messages and readonly semantics unchanged. Presence lease retries
    /// never rewrite the transcript.
    pub(crate) fn relocate_project(&mut self,project_id:&str,from:&Path,to:&Path,generation:u64)->Result<usize>{
        uuid(project_id)?;
        ensure!(from.is_absolute()&&to.is_absolute()&&from!=to
            &&from.file_name().and_then(|s|s.to_str())==Some(project_id)
            &&to.file_name().and_then(|s|s.to_str())==Some(project_id)
            &&generation>0,"invalid relocated project scope");
        const MAX_CHATS:usize=4096;
        let ids= {
            let mut q=self.db.prepare("SELECT id FROM chat WHERE owner=?1 ORDER BY id LIMIT ?2")?;
            let rows=q.query_map(params![project_id,MAX_CHATS+1],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(rows.len()<=MAX_CHATS,"too many project conversations for one relocation");
            rows
        };
        let _presence=ids.iter().map(|id|self.hold(id)).collect::<Result<Vec<_>>>()?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count:usize=tx.query_row("SELECT count(*) FROM chat WHERE owner=?1",[project_id],|r|r.get(0))?;
        ensure!(count==ids.len(),"conversation ownership changed; retry");
        let mut moved=0;
        for id in &ids{
            let prior=Self::read(&tx,id)?.context("missing conversation")?;
            let p=prior.project.as_ref().context("unowned conversation")?;
            ensure!(p.id==project_id && p.generation<=generation && (p.root==from || p.root==to),"conflicting project conversation; inspect ownership");
            if p.root==to {continue;}
            let next=ChatRecord{id:id.clone(),revision:prior.revision.checked_add(1).context("revision overflow")?,
                project:Some(ChatProject{id:project_id.into(),root:to.into(),generation}),readonly:prior.readonly,body:prior.body.clone()};
            let bytes=encode(&next)?;
            let n=tx.execute("UPDATE chat SET revision=?1,record=?2 WHERE id=?3 AND revision=?4 AND owner=?5",
                params![next.revision,&bytes,id,prior.revision,project_id])?;
            ensure!(n==1,"conversation changed during relocation");
            tx.execute("INSERT INTO association(id,revision,prior,next) VALUES(?1,?2,?3,?4)",
                params![id,next.revision,encode(&prior)?,bytes])?;
            moved+=1;
        }
        tx.commit()?;Ok(moved)
    }
    pub fn list_recent(&self,limit:usize)->Result<Vec<ChatRecord>> {
        ensure!((1..=MAX_ROWS).contains(&limit),"Invalid page size");
        let mut q=self.db.prepare("SELECT id FROM chat ORDER BY changed DESC,id LIMIT ?")?;
        let ids=q.query_map([limit],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id|self.get(id)?.context("Missing chat")).collect()
    }
    pub fn list_project(&self,p:&ChatProject)->Result<Vec<ChatRecord>> {
        Ok(self.list_project_page(p,None,MAX_ROWS)?.0)
    }
    pub fn list_project_page(&self,p:&ChatProject,before:Option<i64>,limit:usize)->Result<(Vec<ChatRecord>,Option<i64>)> {
        valid_project(p)?;
        ensure!((1..=MAX_ROWS).contains(&limit)&&before.is_none_or(|v|v>0),"Invalid page cursor");
        let mut q=self.db.prepare("SELECT id,changed FROM chat WHERE owner=?1 AND (?2 IS NULL OR changed<?2) ORDER BY changed DESC,id LIMIT ?3")?;
        let mut ids=q.query_map(params![p.id,before,limit+1],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more=ids.len()>limit;
        ids.truncate(limit);
        let next=if more{ids.last().map(|(_,stamp)|*stamp)}else{None};
        let mut result=Vec::new();
        for (id,_) in ids {
            let record=self.get(&id)?.context("Missing chat")?;
            if record.project.as_ref().is_some_and(|x|x.root==p.root && x.id==p.id){result.push(record);}
        }
        Ok((result,next))
    }
}

pub(crate) fn validate_archived_chat(row:&ChatRecord)->Result<()>{
    ensure!(row.project.is_none()&&row.readonly&&row.body.workspace_policy.is_none(),"Invalid archived chat");encode(row)?;Ok(())
}
impl ChatCatalog {
    /// Read-only exact project export; ownership paths never leave this function.
    pub(crate) fn export_project_records(path:&Path, project:&ChatProject)->Result<Vec<ChatRecord>> {
        valid_project(project)?;
        if !path.try_exists()? {return Ok(vec![])}
        regular(path)?;
        for ext in ["-journal","-wal","-shm"]{let mut side=path.as_os_str().to_os_string();side.push(ext);regular(Path::new(&side))?;}
        let mut db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.pragma_update(None,"trusted_schema","OFF")?;
        ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==1280525123
            &&db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1,"Invalid local chat catalog");
        let tx=db.transaction()?;
        let ids={let mut q=tx.prepare("SELECT id FROM chat WHERE owner=? LIMIT 1025")?;
            let rows=q.query_map([&project.id],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;rows};
        ensure!(ids.len()<=1024,"Research chat export exceeds limit");
        let mut records=Vec::new();let mut bytes=0usize;
        for id in ids{
            let mut row=Self::read(&tx,&id)?.context("Chat export changed")?;
            ensure!(row.project.as_ref().is_some_and(|p|p.id==project.id&&p.root==project.root),"Chat ownership changed");
            row.project=None;row.readonly=true;row.body.workspace_policy=None;
            bytes+=encode(&row)?.len();ensure!(bytes<=128*1024*1024,"Research chat export exceeds byte limit");
            records.push(row);
        }Ok(records)
    }
    /// Preserve stable imported IDs and text, but no prior execution grants. All
    /// new rows commit together; already identical rows make retries harmless.
    pub(crate) fn restore_archived_records(&mut self,target:&ChatProject,rows:&[ChatRecord],apply:bool)->Result<()>{
        valid_project(target)?;let mut seen=std::collections::BTreeSet::new();
        for row in rows {ensure!(row.project.is_none()&&row.readonly&&row.body.workspace_policy.is_none()&&seen.insert(&row.id),"Invalid archived chat");encode(row)?;}
        let held=rows.iter().map(|r|self.hold(&r.id)).collect::<Result<Vec<_>>>()?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for row in rows {
            let mut next=row.clone();next.project=Some(target.clone());
            if let Some(existing)=Self::read(&tx,&row.id)?{ensure!(existing==next,"Existing conversation conflicts with archive");continue}
            let bytes=encode(&next)?;
            if apply{
                tx.execute("INSERT INTO chat(id,revision,owner,changed,record) VALUES(?1,?2,?3,(SELECT coalesce(max(changed),0)+1 FROM chat),?4)",params![next.id,next.revision,target.id,&bytes])?;
                tx.execute("INSERT INTO association(id,revision,next) VALUES(?1,?2,?3)",params![next.id,next.revision,bytes])?;
            }
        }
        tx.commit()?;drop(held);Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn project(root:&Path)->ChatProject { ChatProject{id:ChatCatalog::new_id(),root:root.into(),generation:1} }
    #[test]
    fn legacy_body_does_not_gain_new_session_policy_and_preferences_roundtrip()->Result<()>{
        use litshop_plugins::approval_policy::WorkspaceAccessPolicy;
        let old:ChatBody=serde_json::from_str(r#"{"title":"Old","draft":"","messages":[]}"#)?;
        assert_eq!(old.workspace_policy,None);
        let d=tempfile::tempdir()?;
        let path=d.path().join("catalog.db");
        let project=project(&d.path().join("research"));let id=ChatCatalog::new_id();
        let mut body=old;body.workspace_policy=Some(WorkspaceAccessPolicy::new_session());
        {let mut db=ChatCatalog::open(&path)?;db.insert(&id,&project,&body)?;}
        let db=ChatCatalog::open(&path)?;
        let row=db.get(&id)?.unwrap();assert_eq!(row.body,body);
        Ok(())
    }
    #[test]
    fn owner_drag_survives_restart_without_changing_legacy_bytes_or_granting_write()->Result<()> {
        let d=tempfile::tempdir()?;
        let path=d.path().join("catalog.db");
        let old=d.path().join("old.json");
        let raw=b"{\"messages\":[\"owner material\"]}";
        fs::write(&old,raw)?;
        let p=project(&d.path().join("B"));
        let body=ChatBody{title:"Evidence".into(),draft:String::new(),messages:vec![(true,"owner material".into())],workspace_policy:None};
        let id=ChatCatalog::new_id();
        {
            let mut db=ChatCatalog::open(&path)?;
            let existing=db.import_legacy(&id,&body)?;
            let mut bad=body.clone();bad.messages.clear();
            assert!(db.associate(&id,1,None,&p,false,&bad).is_err());
            let moved=db.associate(&id,existing.revision,None,&p,false,&body)?;
            assert!(moved.readonly);
            assert!(db.insert(&id,&p,&body).is_err());
            assert!(db.associate(&id,1,None,&project(d.path()),false,&body).is_err());
        }
        let mut db=ChatCatalog::open(&path)?;
        let record=db.list_project(&p)?.pop().unwrap();
        assert_eq!(record.id,id);assert_eq!(record.body,body);
        assert!(db.save(&id,2,&body).is_err());
        let raw_record:Vec<u8>=db.db.query_row("SELECT prior FROM association WHERE revision=2 AND id=?",[&id],|r|r.get(0))?;
        assert_eq!(serde_json::from_slice::<ChatRecord>(&raw_record)?.project,None);
        assert_eq!(fs::read(old)?,raw);
        Ok(())
    }
    #[test]
    fn stable_pages_skip_previously_read_rows_when_another_chat_is_added()->Result<()> {
        let d=tempfile::tempdir()?;let p=project(&d.path().join("project"));
        let mut db=ChatCatalog::open(&d.path().join("catalog.db"))?;
        let mut ids=Vec::new();
        for _ in 0..4 {let id=ChatCatalog::new_id();db.insert(&id,&p,&ChatBody::default())?;ids.push(id);}
        let (first,cursor)=db.list_project_page(&p,None,2)?;
        assert_eq!(first.iter().map(|r|&r.id).collect::<Vec<_>>(),vec![&ids[3],&ids[2]]);
        db.insert(&ChatCatalog::new_id(),&p,&ChatBody::default())?;
        let (older,end)=db.list_project_page(&p,cursor,2)?;
        assert_eq!(older.iter().map(|r|&r.id).collect::<Vec<_>>(),vec![&ids[1],&ids[0]]);
        assert!(end.is_none());
        let copied=ChatProject{root:d.path().join("copy"),..p};
        assert!(db.list_project(&copied)?.is_empty());
        Ok(())
    }
    #[test]
    fn drafts_keep_identity_but_live_windows_and_stale_moves_do_not_share_authority()->Result<()> {
        let d=tempfile::tempdir()?;let path=d.path().join("catalog.db");
        let a=project(&d.path().join("A"));let b=project(&d.path().join("B"));
        let mut one=ChatCatalog::open(&path)?;let mut two=ChatCatalog::open(&path)?;
        let id=ChatCatalog::new_id();
        let mut body=ChatBody{title:"Draft".into(),..Default::default()};
        one.insert(&id,&a,&body)?;
        let lease=one.hold(&id)?;
        assert!(two.hold(&id).is_err());
        assert!(two.associate(&id,1,Some(&a),&b,false,&body).is_err());
        body.draft="sketch".into();
        let saved=one.save_held(&lease,1,&body)?;
        drop(lease);
        assert!(two.associate(&id,1,Some(&a),&b,false,&body).is_err());
        let moved=two.associate(&id,saved.revision,Some(&a),&b,false,&body)?;
        assert!(!moved.readonly);assert_eq!(moved.id,id);
        assert!(one.save(&id,saved.revision,&body).is_err());
        assert!(one.list_project(&a)?.is_empty());
        assert_eq!(one.list_project(&b)?,vec![moved]);
        assert!(one.insert("1",&a,&body).is_err());
        Ok(())
    }
}
