//! Device-local ownership of standalone and research-filed conversations. This catalog is not an
//! Agent grant, an ACP session store, or a substitute for transcript archives.
//! A cross-project drop is a CAS of the association; previous scope and body
//! remain in the ownership history. No file in the original archive is touched.
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use uuid::Uuid;
#[path="chat_message_storage.rs"]
mod message_storage;
#[path="quick_chat_archive.rs"]
mod quick_chat_archive;
pub use quick_chat_archive::{FinalizedQuickChat,QuickChatArchiveWitness,QuickChatOutcome,QuickChatWriter};
#[path="quick_chat_artifact.rs"]
mod quick_chat_artifact;
#[path="quick_catalog_identity.rs"]
mod quick_catalog_identity;
pub(crate) use quick_catalog_identity::QuickCatalogBinding;
pub use quick_chat_artifact::{QuickArtifactHeader,QuickArtifactReview,QuickArtifactSeal,MAX_QUICK_ARTIFACT_BYTES,MAX_QUICK_ARTIFACTS,MAX_QUICK_ARTIFACT_TOTAL_BYTES};
#[path="task_manual_chat_storage.rs"]
mod manual_storage;
// Inert owner journal foundation. No production caller until an independent
// summary receipt, private staged actor and physical input admission witness
// are wired to this existing catalog writer.
#[path="independent_compaction_journal.rs"]
#[allow(dead_code)]
mod independent_compaction_journal;
pub use manual_storage::{ManualTaskSource,ManualChatHeader,ManualEpochReceipt,ManualTurnReceipt};
pub(crate) use manual_storage::{ManualCatalog,ManualActivityLease,ManualArchiveLease,hold_manual_activity,export_manual_history,restore_manual_history,MAX_PORTABLE_MANUAL_BYTES};

// Distinct admission, transport and compatibility budgets. The v3 SQL
// constraints and full-record GPUI/portable v1 readers still require the
// historical record cap. Raising that cap needs a schema migration and
// bounded reopen/restore; it is deliberately not coupled to page size.
pub const MAX_CHAT_TITLE_BYTES:usize=4096;
pub const MAX_CHAT_DRAFT_BYTES:usize=512*1024;
pub const MAX_CHAT_MESSAGE_BYTES:usize=2*1024*1024;
pub const MAX_CHAT_RECORD_BYTES:usize=2*1024*1024;
pub const MAX_CHAT_RECORD_MESSAGES:usize=8192;
pub(crate) const MAX_CHAT_V1_JSON_BYTES:usize=MAX_CHAT_RECORD_BYTES*6+128*1024;
const MAX_PROJECT_CHAT_EXPORT_BYTES:usize=128*1024*1024;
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
/// Lightweight owner-local receipt for an explicitly appended suffix. The
/// immutable earlier messages are not returned or reloaded by this operation.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ChatAppendReceipt{
    pub id:String,
    pub revision:u64,
    pub project:Option<ChatProject>,
    pub message_count:usize,
}
/// Owner-side lightweight metadata. No draft, message payload or agent grant
/// is exposed just to list a conversation.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ChatHeader{
    pub id:String,pub revision:u64,pub project:Option<ChatProject>,pub readonly:bool,
    pub title:String,pub message_count:usize,
}
impl ChatHeader{
    pub fn is_independent(&self)->bool{self.project.is_none()&&!self.readonly}
    fn from_record(row:&ChatRecord)->Self{
        Self{id:row.id.clone(),revision:row.revision,project:row.project.clone(),readonly:row.readonly,
            title:row.body.title.clone(),message_count:row.body.messages.len()}
    }
}
pub const MAX_CHAT_PAGE_CHUNKS:usize=32;
pub const MAX_CHAT_CHUNK_BYTES:usize=32*1024;
pub const MAX_CHAT_PAGE_BYTES:usize=128*1024;
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct ChatMessageCursor{pub message_index:usize,pub byte_offset:usize}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ChatMessageChunk{
    pub message_index:usize,pub byte_offset:usize,pub human:bool,pub text:String,pub message_complete:bool,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ChatMessagePage{pub header:ChatHeader,pub chunks:Vec<ChatMessageChunk>,pub next:Option<ChatMessageCursor>}
impl ChatRecord {
    /// Writable ordinary conversation, not an unowned historical import.
    /// This record classification alone is never filesystem authority.
    pub fn is_independent(&self)->bool{self.project.is_none()&&!self.readonly}
}

/// Platform default only; no directories or grants are created by this call.
pub fn default_independent_chat_base()->Result<PathBuf>{
    Ok(crate::study_project::default_project_base()?.with_file_name("litshop-chats"))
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
    ensure!(body.title.len() <= MAX_CHAT_TITLE_BYTES && body.draft.len() <= MAX_CHAT_DRAFT_BYTES
        && body.messages.len() <= MAX_CHAT_RECORD_MESSAGES
        && body.messages.iter().all(|(_,msg)|msg.len()<=MAX_CHAT_MESSAGE_BYTES)
        && body.messages.iter().try_fold(body.title.len() + body.draft.len(),
            |sum, (_, msg)| sum.checked_add(msg.len())).is_some_and(|n| n <= MAX_CHAT_RECORD_BYTES),
        "Conversation exceeds the local record limit");
    Ok(())
}
fn encode(record: &ChatRecord) -> Result<Vec<u8>> {
    uuid(&record.id)?;
    ensure!(record.revision > 0 && record.revision <= i64::MAX as u64,
        "Unsupported chat revision");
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
pub struct ChatCatalog { db: Connection, path: PathBuf, writable:bool,quick_binding:Option<QuickCatalogBinding> }
impl ChatPresence {
    pub fn id(&self)->&str{&self.id}
    /// Revalidate the live owner-only lock and persisted scope without opening
    /// a writer transaction or reading/rewriting the conversation transcript.
    pub(crate) fn verify_independent_workspace(&self,root:&Path)->Result<()>{
        ensure!(self.file.metadata()?.is_file(),"Chat presence invalid");
        regular(&self.db)?;
        let db=Connection::open_with_flags(&self.db,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(Duration::from_millis(350))?;
        db.pragma_update(None,"trusted_schema","OFF")?;
        ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==1280525123
            &&matches!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?,2|3),"Invalid chat catalog");
        let (bound,identity):(String,String)=db.query_row("SELECT root,identity FROM independent_workspace w JOIN chat c ON c.id=w.id WHERE c.id=? AND c.owner IS NULL",[&self.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(Path::new(&bound)==root&&crate::study_project::independent_chat_workspace_identity(root,&self.id)?==identity,
            "Independent workspace scope changed");
        Ok(())
    }
}

impl ChatCatalog {
    /// Internal native lease/archival boundary, never a model locator.
    pub(crate) fn physical_catalog_path(&self)->&Path{&self.path}
    pub(crate) fn quick_catalog_binding(&self)->Result<QuickCatalogBinding>{
        let binding=self.quick_binding.as_ref().context("Quick archive physical catalog unavailable")?;
        ensure!(binding.path()==self.path,"Quick archive catalog path changed");binding.verify()?;Ok(binding.clone())
    }
    pub(super) fn verify_quick_binding(&self,expected:&QuickCatalogBinding)->Result<()>{
        let actual=self.quick_catalog_binding()?;
        ensure!(actual.same(expected),"Quick archive catalog physical identity changed");expected.verify()
    }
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
        ensure!(self.writable,"Read-only chat catalog");
        self.hold_presence_file(id)
    }
    // Archive freeze only: lock the old per-chat writer lane while keeping
    // the SQLite reader genuinely read-only. This never enables save APIs.
    fn hold_presence_file(&self,id:&str)->Result<ChatPresence>{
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
        let quick_binding=QuickCatalogBinding::capture(path).ok();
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
                CREATE TABLE independent_workspace(id TEXT PRIMARY KEY NOT NULL REFERENCES chat(id), root TEXT NOT NULL, identity TEXT NOT NULL);
                PRAGMA application_id=1280525123; PRAGMA user_version=2;")?;
        } else {
            let app:i64=tx.pragma_query_value(None,"application_id",|r|r.get(0))?;
            ensure!(matches!(schema,1|2|3) && app==1280525123,"Unsupported chat catalog");
            if schema==1{
                tx.execute_batch("CREATE TABLE independent_workspace(id TEXT PRIMARY KEY NOT NULL REFERENCES chat(id), root TEXT NOT NULL, identity TEXT NOT NULL);
                    PRAGMA user_version=2;")?;
            }
        }
        if schema<3{message_storage::migrate(&tx)?;}
        // Additive owner-only quick origin ledger. Keep normalized v3
        // transcript/association encoding and legacy read-only readers intact.
        quick_chat_archive::ensure_schema(&tx)?;
        quick_chat_artifact::ensure_schema(&tx)?;
        tx.commit()?;
        let path=fs::canonicalize(path)?;
        let quick_binding=quick_binding.filter(|b|b.path()==path&&b.verify().is_ok());
        Ok(Self { db, path, writable:true,quick_binding })
    }
    /// Read-only owner inspection: no schema migration, directory creation
    /// or lock publication. A legacy v1 catalog has no standalone chats.
    pub fn open_readonly(path:&Path)->Result<Self>{
        ensure!(path.is_absolute()&&path.parent().is_some_and(Path::is_dir),"Missing chat catalog directory");
        regular(path)?;
        for ext in ["-journal","-wal","-shm"]{
            let mut side=path.as_os_str().to_os_string();side.push(ext);regular(Path::new(&side))?;
        }
        let quick_binding=QuickCatalogBinding::capture(path).ok();
        let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(Duration::from_millis(350))?;
        db.pragma_update(None,"trusted_schema","OFF")?;
        let schema:i64=db.pragma_query_value(None,"user_version",|r|r.get(0))?;
        let app:i64=db.pragma_query_value(None,"application_id",|r|r.get(0))?;
        ensure!(matches!(schema,1|2|3)&&app==1280525123,"Unsupported chat catalog");
        let path=fs::canonicalize(path)?;
        let quick_binding=quick_binding.filter(|b|b.path()==path&&b.verify().is_ok());
        Ok(Self{db,path,writable:false,quick_binding})
    }
    fn read_legacy(db:&Connection,id:&str)->Result<Option<ChatRecord>> {
        uuid(id)?;
        let mut q=db.prepare("SELECT revision,owner,record FROM chat WHERE id=?")?;
        let mut rows=q.query([id])?;
        let Some(raw)=rows.next()? else{return Ok(None)};
        let revision:u64=raw.get(0)?;let owner:Option<String>=raw.get(1)?;
        // Check borrowed SQL bytes before allocating a legacy record.
        let bytes=raw.get_ref(2)?.as_blob()?;
        ensure!(bytes.len()<=MAX_CHAT_V1_JSON_BYTES,"Oversize chat record");
        let record:ChatRecord=serde_json::from_slice(bytes)?;
        ensure!(record.id==id && record.revision==revision && record.project.as_ref().map(|p|p.id.as_str())==owner.as_deref(),
            "Chat catalog projection mismatch");
        valid_body(&record.body)?;
        if let Some(p)=&record.project {valid_project(p)?;}
        else if record.is_independent(){
            let bound:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM independent_workspace WHERE id=?)",[id],|r|r.get(0))?;
            ensure!(bound,"Independent conversation has no persisted workspace");
        }
        Ok(Some(record))
    }
    fn read(db:&Connection,id:&str)->Result<Option<ChatRecord>>{
        if db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==3{
            message_storage::read(db,id)
        }else{Self::read_legacy(db,id)}
    }
    pub fn get(&self,id:&str)->Result<Option<ChatRecord>>{
        // Multiple normalized rows form one coherent read generation.
        // Existing owner transactions use Self::read directly.
        let tx=self.db.unchecked_transaction()?;
        let value=Self::read(&tx,id)?;
        tx.commit()?;Ok(value)
    }
    fn read_header(db:&Connection,id:&str)->Result<Option<ChatHeader>>{
        if db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==3{
            Ok(message_storage::page_header(db,id)?.map(|h|h.header))
        }else{Ok(Self::read_legacy(db,id)?.as_ref().map(ChatHeader::from_record))}
    }
    pub fn get_header(&self,id:&str)->Result<Option<ChatHeader>>{
        let tx=self.db.unchecked_transaction()?;
        let value=Self::read_header(&tx,id)?;
        tx.commit()?;Ok(value)
    }
    /// Bounded UTF-8 display page from the exact revision. Normalized
    /// catalogs inspect only requested indexed rows, the preceding chain
    /// boundary and the final tail fence, not the whole transcript. The old
    /// readonly schema fallback is used only before the first owner migration.
    pub fn read_message_page(&self,id:&str,expected_revision:u64,cursor:ChatMessageCursor,limit:usize)->Result<Option<ChatMessagePage>>{
        ensure!((1..=MAX_CHAT_PAGE_CHUNKS).contains(&limit)&&expected_revision>0,"Invalid chat message page");
        let tx=self.db.unchecked_transaction()?;
        let result=if tx.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==3{
            message_storage::page_header(&tx,id)?
                .filter(|h|h.header.revision==expected_revision)
                .map(|h|message_storage::page(&tx,h,cursor,limit)).transpose()?
        }else{
            Self::read_legacy(&tx,id)?.filter(|r|r.revision==expected_revision)
                .map(|row|message_storage::legacy_page(row,cursor,limit)).transpose()?
        };
        tx.commit()?;Ok(result)
    }
    /// Host-side bounded sequential visitor at one read-transaction revision.
    /// Unlike independent random-access display pages, verifies the full
    /// ordered hash chain, including total bytes/count and absence of extra
    /// rows. Text is borrowed only for the callback. The callback must stage
    /// results: only a successful Some(header) proves the *entire* stream.
    /// Missing/stale revision returns None without invoking it. Legacy
    /// read-only v1/v2 catalogs retain their bounded record fallback.
    pub fn visit_messages(&self,id:&str,expected_revision:u64,guard:&dyn Fn()->bool,
        visitor:&mut dyn FnMut(usize,bool,&str)->Result<()>)->Result<Option<ChatHeader>>{
        ensure!(expected_revision>0&&guard(),"Chat history read cancelled or invalid revision");
        let tx=self.db.unchecked_transaction()?;
        let result=if tx.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==3{
            match message_storage::header(&tx,id)?.filter(|h|h.record.revision==expected_revision){
                Some(h)=>{
                    let result=message_storage::visit(&tx,&h,true,&mut |seq,human,text|{
                        ensure!(guard(),"Chat history read cancelled");visitor(seq,human,text)
                    })?;
                    Some(result)
                }
                None=>None,
            }
        }else{
            match Self::read_legacy(&tx,id)?.filter(|r|r.revision==expected_revision){
                Some(row)=>{
                    for (seq,(human,text)) in row.body.messages.iter().enumerate(){
                        ensure!(guard(),"Chat history read cancelled");visitor(seq,*human,text)?;
                    }
                    Some(ChatHeader::from_record(&row))
                }
                None=>None,
            }
        };
        ensure!(guard(),"Chat history read cancelled");tx.commit()?;Ok(result)
    }
    fn create(&mut self,id:&str,p:Option<&ChatProject>,readonly:bool,b:&ChatBody)->Result<ChatRecord> {
        let result=ChatRecord{id:id.to_string(),revision:1,project:p.cloned(),readonly,body:b.clone()};
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        message_storage::insert(&tx,&result)?;
        message_storage::association(&tx,None,&result)?;
        tx.commit()?;Ok(result)
    }
    pub fn insert(&mut self,id:&str,p:&ChatProject,b:&ChatBody)->Result<ChatRecord> {self.create(id,Some(p),false,b)}
    /// Create a standalone chat without requiring a study or a selected model.
    /// Root layout follows the platform Documents default, independently of
    /// literature and research storage. Creation does not confer any grant.
    pub fn insert_independent(&mut self,id:&str,b:&ChatBody)->Result<ChatRecord>{
        let library=litshop_core::default_library_root()?;
        self.insert_independent_in(id,b,&library)
    }
    pub fn insert_independent_in(&mut self,id:&str,b:&ChatBody,library:&Path)->Result<ChatRecord>{
        self.create_independent_at(id,b,&default_independent_chat_base()?,library)
    }
    /// Explicit owner-approved host location override. No RPC/model-provided
    /// path is accepted by the dispatcher; the host must supply its previously
    /// reviewed startup fixture or configured base and current library.
    pub fn insert_independent_at(&mut self,id:&str,b:&ChatBody,base:&Path,library:&Path,approved:bool)->Result<ChatRecord>{
        ensure!(approved,"Standalone workspace base approval required");
        self.create_independent_at(id,b,base,library)
    }
    pub(crate) fn create_independent_at(&mut self,id:&str,b:&ChatBody,base:&Path,library:&Path)->Result<ChatRecord>{
        ensure!(self.writable,"Read-only chat catalog");
        uuid(id)?;valid_body(b)?;
        let result=ChatRecord{id:id.into(),revision:1,project:None,readonly:false,body:b.clone()};
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM chat WHERE id=?)",[id],|r|r.get(0))?;
        ensure!(!exists,"Conversation already exists");
        let (workspace,identity)=crate::study_project::create_independent_chat_workspace(base,id,library)?;
        let root=workspace.to_str().context("Invalid independent workspace path")?;
        message_storage::insert(&tx,&result)?;
        tx.execute("INSERT INTO independent_workspace(id,root,identity) VALUES(?1,?2,?3)",params![id,root,identity])?;
        message_storage::association(&tx,None,&result)?;
        tx.commit()?;Ok(result)
    }

    /// Explicit host action to make an unfiled legacy transcript writable in
    /// a newly created standalone workspace. Text and provenance remain intact.
    pub fn activate_legacy_independent(&mut self,id:&str,expected_revision:u64,library:&Path,approved:bool)->Result<ChatRecord>{
        ensure!(approved,"Legacy conversation conversion requires approval");
        let lease=self.hold(id)?;
        self.activate_legacy_at(&lease,expected_revision,&default_independent_chat_base()?,library)
    }
    fn activate_legacy_at(&mut self,p:&ChatPresence,expected_revision:u64,base:&Path,library:&Path)->Result<ChatRecord>{
        self.require_presence(p)?;
        let id=&p.id;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior=Self::read(&tx,id)?.context("Conversation no longer exists")?;
        ensure!(prior.project.is_none()&&prior.readonly&&prior.revision==expected_revision
            &&!quick_chat_archive::has_origin(&tx,id)?,"Legacy conversation changed or has a retained quick-assistant origin");
        let (workspace,identity)=crate::study_project::create_independent_chat_workspace(base,id,library)?;
        let root=workspace.to_str().context("Invalid independent workspace path")?;
        let mut next=prior.clone();
        next.readonly=false;
        next.revision=next.revision.checked_add(1).context("Revision overflow")?;
        // A persisted request does not automatically become a live grant.
        next.body.workspace_policy=None;
        let header=message_storage::header(&tx,id)?.context("Legacy conversation changed")?;
        tx.execute("INSERT INTO independent_workspace(id,root,identity) VALUES(?1,?2,?3)",params![id,root,identity])?;
        message_storage::replace(&tx,&header,&next,true)?;
        message_storage::association(&tx,Some(&prior),&next)?;
        tx.commit()?;Ok(next)
    }

    /// Stable host-only workspace locator. Do not recreate missing directories
    /// or adopt replacements after restart. An independent record filed into
    /// a study retains its original files but loses standalone root access.
    pub fn independent_workspace(&self,id:&str)->Result<PathBuf>{
        let independent=if self.db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==3{
            message_storage::page_header(&self.db,id)?.context("Conversation no longer exists")?.header.is_independent()
        }else{self.get(id)?.context("Conversation no longer exists")?.is_independent()};
        ensure!(independent,"Not an independent conversation");
        let (root,identity):(String,String)=self.db.query_row("SELECT root,identity FROM independent_workspace WHERE id=?",[id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let root=PathBuf::from(root);
        ensure!(root.is_absolute(),"Invalid independent workspace binding");
        ensure!(crate::study_project::independent_chat_workspace_identity(&root,id)?==identity,
            "Independent chat workspace changed; inspect before resuming");
        Ok(root)
    }
    pub fn review_independent_workspace(&self,id:&str,library:&Path)->Result<crate::study_workspace::WorkspaceRootReview>{
        let root=self.independent_workspace(id)?;
        crate::study_project::validate_disjoint(&root,library)?;
        crate::study_workspace::WorkspaceRootReview::new(Uuid::parse_str(id)?,&root,library)
    }
    /// The owner UI holds the per-chat presence for the full active session;
    /// association cannot race the workspace approval/dispatch.
    pub fn review_independent_workspace_held(&self,p:&ChatPresence,library:&Path)->Result<crate::study_workspace::WorkspaceRootReview>{
        self.require_presence(p)?;
        self.review_independent_workspace(&p.id,library)
    }
    pub fn approve_independent_workspace(&self,id:&str,library:&Path,approved:bool,rights:crate::study_workspace::WorkspaceRights)->Result<crate::study_workspace::WorkspaceLease>{
        ensure!(approved,"Workspace root approval required");
        self.review_independent_workspace(id,library)?.approve(true,rights)
    }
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
        let next=message_storage::save(&tx,id,expected_revision,body)?;
        tx.commit()?;Ok(next)
    }
    /// Exact append-only owner operation for a previously loaded live chat.
    /// Prior text is immutable and cannot be supplied or changed here. Count
    /// and revision are fenced together under the same immediate transaction.
    pub fn append_held(&mut self,p:&ChatPresence,expected_revision:u64,expected_count:usize,
        title:&str,draft:&str,workspace_policy:Option<litshop_plugins::approval_policy::WorkspaceAccessPolicy>,
        tail:&[(bool,String)])->Result<ChatAppendReceipt>{
        self.require_presence(p)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipt=message_storage::save_delta(&tx,&p.id,expected_revision,expected_count,title,draft,workspace_policy,tail)?;
        tx.commit()?;Ok(receipt)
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
        ensure!(prior.revision==expected_revision && prior.project.as_ref()==expected_project
            &&!quick_chat_archive::has_origin(&tx,id)?,"Chat ownership changed or is a retained quick-assistant conversation; reload");
        ensure!(!prior.project.as_ref().is_some_and(|p|p.id==target.id || p.root==target.root),"Same or conflicting project identity");
        ensure!(if prior.readonly { body==&prior.body } else { body.messages.starts_with(&prior.body.messages) },
            "A prior transcript cannot be replaced during association");
        let next=ChatRecord{id:id.into(),revision:prior.revision+1,project:Some(target.clone()),
            readonly:readonly || prior.readonly || !body.messages.is_empty(),body:body.clone()};
        let header=message_storage::header(&tx,id)?.context("Chat changed")?;
        message_storage::replace(&tx,&header,&next,true)?;
        message_storage::association(&tx,Some(&prior),&next)?;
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
            let header=message_storage::header(&tx,id)?.context("Missing conversation during relocation")?;
            message_storage::replace(&tx,&header,&next,false)?;
            message_storage::association(&tx,Some(&prior),&next)?;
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
    /// Same cursor and owner filtering as the full compatibility API, but
    /// does not read any normalized message payload.
    pub fn list_independent_headers_page(&self,before:Option<i64>,limit:usize)->Result<(Vec<ChatHeader>,Option<i64>)>{
        ensure!((1..=MAX_ROWS).contains(&limit)&&before.is_none_or(|v|v>0),"Invalid page cursor");
        let tx=self.db.unchecked_transaction()?;
        if tx.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1{return Ok((vec![],None))}
        let mut ids={
            let mut q=tx.prepare("SELECT chat.id,changed FROM chat JOIN independent_workspace w ON w.id=chat.id WHERE owner IS NULL AND (?1 IS NULL OR changed<?1) ORDER BY changed DESC,chat.id LIMIT ?2")?;
            let rows=q.query_map(params![before,limit+1],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;rows
        };
        let more=ids.len()>limit;ids.truncate(limit);
        let next=if more{ids.last().map(|(_,stamp)|*stamp)}else{None};
        let rows=ids.iter().map(|(id,_)|{let row=Self::read_header(&tx,id)?.context("Missing chat")?;
            ensure!(row.is_independent(),"Invalid independent conversation");Ok(row)}).collect::<Result<Vec<_>>>()?;
        tx.commit()?;Ok((rows,next))
    }
    pub fn list_project_headers_page(&self,p:&ChatProject,before:Option<i64>,limit:usize)->Result<(Vec<ChatHeader>,Option<i64>)>{
        valid_project(p)?;
        ensure!((1..=MAX_ROWS).contains(&limit)&&before.is_none_or(|v|v>0),"Invalid page cursor");
        let tx=self.db.unchecked_transaction()?;
        let mut ids={
            let mut q=tx.prepare("SELECT id,changed FROM chat WHERE owner=?1 AND (?2 IS NULL OR changed<?2) ORDER BY changed DESC,id LIMIT ?3")?;
            let rows=q.query_map(params![p.id,before,limit+1],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;rows
        };
        let more=ids.len()>limit;ids.truncate(limit);
        let next=if more{ids.last().map(|(_,stamp)|*stamp)}else{None};
        let mut headers=vec![];
        for (id,_) in ids{
            let row=Self::read_header(&tx,&id)?.context("Missing chat")?;
            if row.project.as_ref().is_some_and(|x|x.root==p.root&&x.id==p.id){headers.push(row);}
        }
        tx.commit()?;Ok((headers,next))
    }
    pub fn list_independent(&self,limit:usize)->Result<Vec<ChatRecord>> {
        Ok(self.list_independent_page(None,limit)?.0)
    }
    pub fn list_independent_page(&self,before:Option<i64>,limit:usize)->Result<(Vec<ChatRecord>,Option<i64>)>{
        ensure!((1..=MAX_ROWS).contains(&limit)&&before.is_none_or(|v|v>0),"Invalid page cursor");
        if self.db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1{return Ok((vec![],None))}
        let mut q=self.db.prepare("SELECT chat.id,changed FROM chat JOIN independent_workspace w ON w.id=chat.id WHERE owner IS NULL AND (?1 IS NULL OR changed<?1) ORDER BY changed DESC,chat.id LIMIT ?2")?;
        let mut ids=q.query_map(params![before,limit+1],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let more=ids.len()>limit;
        ids.truncate(limit);
        let next=if more{ids.last().map(|(_,stamp)|*stamp)}else{None};
        let rows=ids.iter().map(|(id,_)|{let row=self.get(id)?.context("Missing chat")?;ensure!(row.is_independent(),"Invalid independent conversation");Ok(row)}).collect::<Result<Vec<_>>>()?;
        Ok((rows,next))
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
    /// Read-only exact project export. One bounded portable v1 record at
    /// a time; neither prior records nor source ownership paths are retained.
    /// Consumer must stage all writes until this returns success; a later
    /// row can still fail integrity/scope or the total encoded-byte budget.
    pub(crate) fn visit_project_archive_records(path:&Path,project:&ChatProject,
        guard:&dyn Fn()->bool,visitor:&mut dyn FnMut(&str,&[u8])->Result<()>)->Result<()> {
        valid_project(project)?;
        ensure!(guard(),"History export cancelled");
        if !path.try_exists()? {return Ok(())}
        regular(path)?;
        for ext in ["-journal","-wal","-shm"]{let mut side=path.as_os_str().to_os_string();side.push(ext);regular(Path::new(&side))?;}
        let mut db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.pragma_update(None,"trusted_schema","OFF")?;
        ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==1280525123
            &&matches!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?,1|2|3),"Invalid local chat catalog");
        let tx=db.transaction()?;
        let ids={let mut q=tx.prepare("SELECT id FROM chat WHERE owner=? ORDER BY id LIMIT 1025")?;
            let rows=q.query_map([&project.id],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;rows};
        ensure!(ids.len()<=1024,"Research chat export exceeds limit");
        let mut bytes=0usize;
        for id in ids{
            ensure!(guard(),"History export cancelled");
            let mut row=Self::read(&tx,&id)?.context("Chat export changed")?;
            ensure!(row.project.as_ref().is_some_and(|p|p.id==project.id&&p.root==project.root),"Chat ownership changed");
            row.project=None;row.readonly=true;row.body.workspace_policy=None;
            let body=encode(&row)?;
            bytes=bytes.checked_add(body.len()).context("Research chat export byte overflow")?;
            ensure!(body.len()<=MAX_CHAT_V1_JSON_BYTES&&bytes<=MAX_PROJECT_CHAT_EXPORT_BYTES,"Research chat export exceeds byte limit");
            visitor(&row.id,&body)?;
        }
        ensure!(guard(),"History export cancelled");tx.commit()?;Ok(())
    }
    #[cfg(test)]
    pub(crate) fn export_project_records(path:&Path,project:&ChatProject)->Result<Vec<ChatRecord>>{
        let mut records=vec![];
        Self::visit_project_archive_records(path,project,&||true,&mut |_,body|{
            records.push(serde_json::from_slice(body)?);Ok(())
        })?;
        Ok(records)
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
            if apply{
                message_storage::insert(&tx,&next)?;
                message_storage::association(&tx,None,&next)?;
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
    fn normalized_long_chat_updates_only_new_rows_and_draft_metadata()->Result<()>{
        let d=tempfile::tempdir()?;
        let path=d.path().join("chat.db");
        let p=project(&d.path().join("research"));let id=ChatCatalog::new_id();
        let mut body=ChatBody{title:"Long research".into(),
            messages:(0..1024).map(|i|(i%2==0,format!("{i}:{}", "准确的证据".repeat(24)))).collect(),..Default::default()};
        let mut db=ChatCatalog::open(&path)?;
        let initial=db.insert(&id,&p,&body)?;
        let old_chain:Vec<u8>=db.db.query_row("SELECT chain FROM chat_message WHERE chat_id=? AND seq=1023",[&id],|r|r.get(0))?;
        // A physical database trigger makes this fail if the implementation
        // rewrites, deletes, or reinserts any previously admitted message.
        db.db.execute_batch("CREATE TRIGGER preserve_message_update BEFORE UPDATE ON chat_message BEGIN SELECT RAISE(ABORT,'message rewrite'); END;
            CREATE TRIGGER preserve_message_delete BEFORE DELETE ON chat_message BEGIN SELECT RAISE(ABORT,'message deletion'); END;
            CREATE TRIGGER preserve_message_insert BEFORE INSERT ON chat_message WHEN NEW.seq<1024 BEGIN SELECT RAISE(ABORT,'prior message reinsertion'); END;")?;
        let held=db.hold(&id)?;
        body.draft="new draft".into();
        let receipt=db.append_held(&held,initial.revision,1024,&body.title,&body.draft,body.workspace_policy,&[])?;
        assert_eq!(receipt.revision,initial.revision+1);
        assert_eq!(receipt.message_count,1024);
        let draft=db.get(&id)?.unwrap();
        assert_eq!(db.save_held(&held,draft.revision,&body)?.revision,draft.revision);
        let mut forged=body.clone();forged.messages[500].1.push_str(" revised");
        assert!(db.save_held(&held,draft.revision,&forged).is_err());
        assert_eq!(db.get(&id)?.unwrap(),draft);
        body.messages.push((false,"one actual append".into()));
        assert!(db.append_held(&held,draft.revision,1023,&body.title,&body.draft,body.workspace_policy,&body.messages[1024..]).is_err());
        let receipt=db.append_held(&held,draft.revision,1024,&body.title,&body.draft,body.workspace_policy,&body.messages[1024..])?;
        assert_eq!(receipt.message_count,1025);
        let appended=db.get(&id)?.unwrap();
        assert!(db.save_held(&held,draft.revision,&body).is_err());
        let count:i64=db.db.query_row("SELECT count(*) FROM chat_message WHERE chat_id=?",[&id],|r|r.get(0))?;
        assert_eq!(count,1025);
        assert_eq!(db.db.query_row("SELECT length(record) FROM chat WHERE id=?",[&id],|r|r.get::<_,i64>(0))?,0);
        assert_eq!(db.db.query_row("SELECT chain FROM chat_message WHERE chat_id=? AND seq=1023",[&id],|r|r.get::<_,Vec<u8>>(0))?,old_chain);
        drop(held);drop(db);
        let db=ChatCatalog::open_readonly(&path)?;
        assert_eq!(db.get(&id)?.unwrap(),appended);
        // Portable archive contract still returns the exact text, without
        // owner binding or any workspace preferences.
        let exported=ChatCatalog::export_project_records(&path,&p)?.pop().unwrap();
        assert_eq!(exported.body.messages,body.messages);assert!(exported.project.is_none()&&exported.readonly);
        assert_eq!(message_storage::associated_record(&db.db,&id,1,1)?.unwrap(),initial);
        Ok(())
    }
    #[test]
    fn exact_indexed_utf8_message_pages_and_lightweight_headers()->Result<()>{
        let d=tempfile::tempdir()?;let path=d.path().join("chat.db");
        let p=project(&d.path().join("research"));let id=ChatCatalog::new_id();
        let body=ChatBody{title:"UTF8 pages".into(),draft:"large draft".repeat(1000),messages:vec![
            (true,format!("{}汉{}", "a".repeat(MAX_CHAT_CHUNK_BYTES-1),"研究🧪".repeat(15000))),
            (false,"answer".into()),(true,String::new()),(false,"last".into()),
        ],workspace_policy:None};
        let mut db=ChatCatalog::open(&path)?;
        let row=db.insert(&id,&p,&body)?;
        let header=db.get_header(&id)?.unwrap();
        assert_eq!(header,ChatHeader::from_record(&row));
        assert_eq!(db.list_project_headers_page(&p,None,8)?.0,vec![header.clone()]);
        let first=db.read_message_page(&id,row.revision,ChatMessageCursor::default(),1)?.unwrap();
        assert_eq!(first.chunks[0].text.len(),MAX_CHAT_CHUNK_BYTES-1);
        assert_eq!(first.next,Some(ChatMessageCursor{message_index:0,byte_offset:MAX_CHAT_CHUNK_BYTES-1}));
        assert!(db.read_message_page(&id,row.revision,ChatMessageCursor{message_index:0,byte_offset:MAX_CHAT_CHUNK_BYTES},1).is_err());
        let mut cursor=Some(ChatMessageCursor::default());let mut restored:Vec<(bool,String)>=vec![(false,String::new());body.messages.len()];
        while let Some(at)=cursor{
            let page=db.read_message_page(&id,row.revision,at,MAX_CHAT_PAGE_CHUNKS)?.unwrap();
            assert_eq!(page.header,header);
            assert!(page.chunks.len()<=MAX_CHAT_PAGE_CHUNKS);
            assert!(page.chunks.iter().map(|c|c.text.len()).sum::<usize>()<=MAX_CHAT_PAGE_BYTES);
            for c in page.chunks{
                let recovered=&mut restored[c.message_index];
                assert_eq!(recovered.1.len(),c.byte_offset);recovered.0=c.human;recovered.1.push_str(&c.text);
                assert!(c.text.len()<=MAX_CHAT_CHUNK_BYTES);
            }
            cursor=page.next;
        }
        assert_eq!(restored,body.messages);
        assert!(db.read_message_page(&id,row.revision+1,ChatMessageCursor::default(),1)?.is_none());
        let end=db.read_message_page(&id,row.revision,ChatMessageCursor{message_index:body.messages.len(),byte_offset:0},1)?.unwrap();
        assert!(end.chunks.is_empty()&&end.next.is_none());
        assert!(db.read_message_page(&id,row.revision,ChatMessageCursor{message_index:body.messages.len(),byte_offset:1},1).is_err());
        // Demonstrate the metadata and bounded late page do not decode an
        // unrelated earlier payload. Full history and its own page still
        // detect the corrupted row; we do not claim a full integrity scan
        // on a metadata-only listing.
        db.db.execute("UPDATE chat_message SET text='corrupted unrelated earlier row' WHERE chat_id=?1 AND seq=0",[&id])?;
        assert_eq!(db.get_header(&id)?.unwrap(),header);
        assert_eq!(db.list_project_headers_page(&p,None,8)?.0,vec![header]);
        let late=db.read_message_page(&id,row.revision,ChatMessageCursor{message_index:3,byte_offset:0},1)?.unwrap();
        assert_eq!(late.chunks[0].text,"last");
        assert!(db.get(&id).is_err());
        assert!(db.read_message_page(&id,row.revision,ChatMessageCursor::default(),1).is_err());
        Ok(())
    }
    #[test]
    fn stream_exact_revision_cancellation_and_complete_chain()->Result<()>{
        use std::cell::Cell;
        let d=tempfile::tempdir()?;let path=d.path().join("chat.db");
        let p=project(&d.path().join("research"));let id=ChatCatalog::new_id();
        let body=ChatBody{title:"Long stream".into(),draft:"private draft".into(),messages:
            (0..15).map(|i|(i%2==0,format!("{i}:{}","准确🧪".repeat(11000)))).chain(std::iter::once((true,String::new()))).collect(),..Default::default()};
        let mut db=ChatCatalog::open(&path)?;
        let row=db.insert(&id,&p,&body)?;
        let mut seen=0;
        assert_eq!(db.visit_messages(&id,row.revision,&||true,&mut |seq,human,text|{
            assert_eq!(seq,seen);assert_eq!((human,text),(body.messages[seq].0,body.messages[seq].1.as_str()));
            seen+=1;Ok(())
        })?.unwrap(),ChatHeader::from_record(&row));
        assert_eq!(seen,body.messages.len());
        assert!(db.visit_messages(&id,row.revision+1,&||true,&mut |_,_,_|panic!("stale callback"))?.is_none());
        let called=Cell::new(0);
        assert!(db.visit_messages(&id,row.revision,&||called.get()<1,&mut |_,_,_|{
            called.set(called.get()+1);Ok(())
        }).is_err());
        assert_eq!(called.get(),1);
        // A final corrupt row invalidates the complete stream, even though
        // the caller received an earlier staged prefix.
        db.db.execute("UPDATE chat_message SET text='corrupt' WHERE chat_id=? AND seq=15",[&id])?;
        let mut prefix=0;
        assert!(db.visit_messages(&id,row.revision,&||true,&mut |_,_,_|{prefix+=1;Ok(())}).is_err());
        assert_eq!(prefix,15);
        assert!(db.get(&id).is_err());
        Ok(())
    }
    #[test]
    fn normalized_migration_v2_retains_standalone_and_legacy_association_bytes()->Result<()>{
        let d=tempfile::tempdir()?;let path=d.path().join("old.db");
        let library=d.path().join("library");fs::create_dir(&library)?;
        let id=ChatCatalog::new_id();let base=d.path().join("standalone");
        let (workspace,identity)=crate::study_project::create_independent_chat_workspace(&base,&id,&library)?;
        let row=ChatRecord{id:id.clone(),revision:5,project:None,readonly:false,
            body:ChatBody{title:"Legacy".into(),draft:"draft".into(),messages:vec![(true,"旧消息".into()),(false,"保留".into())],
                workspace_policy:Some(litshop_plugins::approval_policy::WorkspaceAccessPolicy::new_session())}};
        let original=encode(&row)?;
        {
            let db=Connection::open(&path)?;
            db.execute_batch("CREATE TABLE chat(id TEXT PRIMARY KEY NOT NULL,revision INTEGER NOT NULL CHECK(revision>0),owner TEXT,changed INTEGER NOT NULL,record BLOB NOT NULL);
                CREATE INDEX chat_by_owner ON chat(owner,changed DESC);
                CREATE TABLE association(seq INTEGER PRIMARY KEY,id TEXT NOT NULL,revision INTEGER NOT NULL,prior BLOB,next BLOB NOT NULL,UNIQUE(id,revision));
                CREATE TABLE independent_workspace(id TEXT PRIMARY KEY NOT NULL REFERENCES chat(id),root TEXT NOT NULL,identity TEXT NOT NULL);
                PRAGMA application_id=1280525123; PRAGMA user_version=2;")?;
            db.execute("INSERT INTO chat VALUES(?1,5,NULL,1,?2)",params![id,&original])?;
            db.execute("INSERT INTO association(id,revision,next) VALUES(?1,5,?2)",params![id,&original])?;
            db.execute("INSERT INTO independent_workspace VALUES(?1,?2,?3)",params![id,workspace.to_str().unwrap(),identity])?;
        }
        {let read=ChatCatalog::open_readonly(&path)?;assert_eq!(read.get(&id)?.unwrap(),row);
            let mut actual=vec![];
            assert_eq!(read.visit_messages(&id,row.revision,&||true,&mut |_,human,text|{actual.push((human,text.to_owned()));Ok(())})?.unwrap(),ChatHeader::from_record(&row));
            assert_eq!(actual,row.body.messages);
        }
        let mut db=ChatCatalog::open(&path)?;
        assert_eq!(db.db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?,3);
        assert_eq!(db.get(&id)?.unwrap(),row);
        assert_eq!(db.independent_workspace(&id)?,workspace);
        assert_eq!(db.db.query_row("SELECT next FROM association WHERE id=? AND revision=5",[&id],|r|r.get::<_,Vec<u8>>(0))?,original);
        let mut changed=row.body.clone();changed.messages.push((true,"append after migration".into()));
        db.save(&id,5,&changed)?;
        assert_eq!(db.get(&id)?.unwrap().body,changed);
        assert_eq!(message_storage::associated_record(&db.db,&id,5,1)?.unwrap(),row);
        Ok(())
    }
    #[test]
    fn standalone_chat_persists_private_root_messages_and_catalog_scope()->Result<()> {
        let d=tempfile::tempdir()?;let library=d.path().join("library");fs::create_dir(&library)?;
        let base=d.path().join("Documents/litshop-chats");let path=d.path().join("catalog.db");
        let id=ChatCatalog::new_id();let other=ChatCatalog::new_id();let historical=ChatCatalog::new_id();
        let mut body=ChatBody{title:"Independent".into(),..Default::default()};
        let workspace;
        {
            let mut db=ChatCatalog::open(&path)?;
            let row=db.create_independent_at(&id,&body,&base,&library)?;
            assert!(row.is_independent());
            workspace=db.independent_workspace(&id)?;assert_eq!(workspace,base.join(&id).join("workspace"));
            assert!(workspace.join("tmp").is_dir());
            assert!(db.create_independent_at(&id,&body,&base,&library).is_err());
            db.create_independent_at(&other,&ChatBody::default(),&base,&library)?;
            db.import_legacy(&historical,&ChatBody::default())?;
            assert_ne!(workspace,db.independent_workspace(&other)?);
            assert!(db.independent_workspace(&historical).is_err());
            assert!(db.list_independent(10)?.iter().all(ChatRecord::is_independent));
            assert_eq!(db.list_independent(10)?.len(),2);
            let headers=db.list_independent_headers_page(None,10)?.0;
            assert_eq!(headers.len(),2);assert!(headers.iter().all(ChatHeader::is_independent));
            body.messages.push((true,"A standalone conversation".into()));
            db.save(&id,row.revision,&body)?;
        }
        let mut db=ChatCatalog::open(&path)?;
        assert_eq!(db.get(&id)?.unwrap().body,body);
        assert_eq!(db.independent_workspace(&id)?,workspace);
        assert!(db.list_project(&project(&d.path().join("study")))?.is_empty());
        // Missing or replaced directory never silently resets a chat.
        fs::rename(&workspace,workspace.with_file_name("preserved"))?;
        fs::create_dir(&workspace)?;
        assert!(db.independent_workspace(&id).is_err());
        body.messages.push((false,"Still retained".into()));
        assert_eq!(db.save(&id,2,&body)?.body,body);
        Ok(())
    }
    #[test]
    fn immediate_standalone_creates_have_unique_monotonic_page_cursors()->Result<()>{
        let d=tempfile::tempdir()?;let library=d.path().join("library");fs::create_dir(&library)?;
        let mut db=ChatCatalog::open(&d.path().join("chat.sqlite"))?;
        let base=d.path().join("chats");
        let mut ids=vec![];
        for _ in 0..8{
            let id=ChatCatalog::new_id();db.create_independent_at(&id,&ChatBody::default(),&base,&library)?;ids.push(id);
        }
        let mut seen=Vec::new();let mut cursor=None;
        loop{let (rows,next)=db.list_independent_page(cursor,2)?;seen.extend(rows.into_iter().map(|r|r.id));if next.is_none(){break;}cursor=next;}
        ids.reverse();assert_eq!(seen,ids);
        let unique:i64=db.db.query_row("SELECT count(DISTINCT changed) FROM chat",[],|r|r.get(0))?;assert_eq!(unique,8);
        Ok(())
    }
    #[test]
    fn v1_migration_and_explicit_legacy_conversion_preserve_history()->Result<()> {
        let d=tempfile::tempdir()?;let library=d.path().join("library");fs::create_dir(&library)?;
        let base=d.path().join("chats");let path=d.path().join("catalog.db");let id=ChatCatalog::new_id();
        let body=ChatBody{title:"Archived".into(),messages:vec![(true,"Original".into())],..Default::default()};
        let study=project(&d.path().join("study"));
        {
            let db=Connection::open(&path)?;
            db.execute_batch("CREATE TABLE chat(id TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL CHECK(revision>0), owner TEXT, changed INTEGER NOT NULL, record BLOB NOT NULL);
                CREATE INDEX chat_by_owner ON chat(owner,changed DESC);
                CREATE TABLE association(seq INTEGER PRIMARY KEY, id TEXT NOT NULL, revision INTEGER NOT NULL, prior BLOB, next BLOB NOT NULL, UNIQUE(id,revision));
                PRAGMA application_id=1280525123; PRAGMA user_version=1;")?;
            for row in [
                ChatRecord{id:id.clone(),revision:1,project:None,readonly:true,body:body.clone()},
                ChatRecord{id:ChatCatalog::new_id(),revision:1,project:Some(study.clone()),readonly:false,body:body.clone()}
            ]{
                let raw=encode(&row)?;
                db.execute("INSERT INTO chat(id,revision,owner,changed,record) VALUES(?1,1,?2,(SELECT coalesce(max(changed),0)+1 FROM chat),?3)",params![row.id,row.project.as_ref().map(|p|p.id.as_str()),&raw])?;
                db.execute("INSERT INTO association(id,revision,next) VALUES(?1,1,?2)",params![row.id,raw])?;
            }
        }
        assert_eq!(ChatCatalog::export_project_records(&path,&study)?.len(),1);
        {let mut readonly=ChatCatalog::open_readonly(&path)?;
            assert!(readonly.list_independent(10)?.is_empty());
            assert_eq!(readonly.db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?,1);
            assert!(readonly.hold(&id).is_err());
            assert!(readonly.insert_independent_at(&ChatCatalog::new_id(),&body,&base,&library,true).is_err());
            assert!(!base.exists());
        }
        let mut db=ChatCatalog::open(&path)?;
        let prior=db.get(&id)?.unwrap();assert!(prior.readonly&&!prior.is_independent());
        assert!(db.list_independent(10)?.is_empty());
        assert!(db.activate_legacy_independent(&id,prior.revision,&library,false).is_err());
        let lease=db.hold(&id)?;
        let now=db.activate_legacy_at(&lease,prior.revision,&base,&library)?;
        assert!(now.is_independent());assert_eq!(now.body,prior.body);
        assert!(db.activate_legacy_at(&lease,prior.revision,&base,&library).is_err());
        drop(lease);
        let stored=message_storage::associated_record(&db.db,&id,2,0)?.unwrap();
        assert_eq!(stored,prior);
        assert_eq!(ChatCatalog::export_project_records(&path,&study)?.len(),1);
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    fn standalone_provider_uses_exact_relative_tools_and_presence_fences()->Result<()>{
        use crate::study_workspace_tools::IndependentWorkspaceToolReview;
        use std::{collections::BTreeSet,sync::Arc};
        use serde_json::json;
        let d=tempfile::tempdir()?;let library=d.path().join("library");fs::create_dir(&library)?;
        let base=d.path().join("chats");let path=d.path().join("catalog.db");let id=ChatCatalog::new_id();
        let mut db=ChatCatalog::open(&path)?;
        db.create_independent_at(&id,&ChatBody::default(),&base,&library)?;
        let root=db.independent_workspace(&id)?;
        fs::write(root.join("source.txt"),b"hello")?;
        fs::write(root.join(".env"),b"SECRET=not visible")?;
        let held=Arc::new(db.hold(&id)?);
        let names=BTreeSet::from(["read_workspace_file".into(),"list_workspace".into()]);
        let review=IndependentWorkspaceToolReview::prepare(&db,held.clone(),&library,"Chat",&names)?;
        assert!(review.tool_names().iter().all(|n|names.contains(n)));
        let lease=review.approve(true,|_|Ok(false))?;
        let answer=lease.call_tool("read_workspace_file",&json!({"path":"source.txt","encoding":"utf8"}))?;
        assert_eq!(answer["data"],"hello");
        assert_eq!(answer["source"],"reviewed_chat_workspace");
        assert!(answer.get("project_id").is_none());
        assert!(lease.call_tool("read_workspace_file",&json!({"path":".env"})).is_err());
        assert!(lease.call_tool("read_workspace_file",&json!({"path":"../source.txt"})).is_err());
        assert!(lease.call_tool("write_workspace_file",&json!({})).is_err());
        assert!(lease.call_tool("create_study_task",&json!({})).is_err());
        assert!(lease.call_tool_guarded("list_workspace",&json!({}),&||false).is_err());
        let mut second=ChatCatalog::open(&path)?;
        assert!(second.associate(&id,1,None,&project(&d.path().join("study")),false,&ChatBody::default()).is_err());
        lease.revoke()?;
        assert!(lease.call_tool("list_workspace",&json!({})).is_err());
        drop(lease);drop(held);
        second.associate(&id,1,None,&project(&d.path().join("study")),false,&ChatBody::default())?;
        assert!(second.independent_workspace(&id).is_err());
        assert_eq!(fs::read(root.join("source.txt"))?,b"hello");
        Ok(())
    }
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
        let prior=message_storage::associated_record(&db.db,&id,2,0)?.unwrap();
        assert_eq!(prior.project,None);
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
