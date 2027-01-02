//! Host-only owner Rules, distinct from Coordinator-authored assignments.
//! Stored beside the saved device registry, never in an Agent-writable
//! workspace. Model-facing prompts contain only the bounded reviewed text.
use crate::{prompt_framework::{OwnerRuleLayers,validate_rules,portable_text_has_local_path},
    study_project::{StudyProject,StudySnapshot,existing_directory_identity_chain},study_scheduler::{StudyStore,path_identity,file_identity}};
use anyhow::{ensure,Context,Result};
use litshop_plugins::execution_result_guard::ResultGuard;
use rusqlite::{params,Connection,OpenFlags,OptionalExtension,TransactionBehavior};
use sha2::{Digest,Sha256};
use std::{fs,path::{Path,PathBuf},sync::{Arc,atomic::{AtomicU8,Ordering}},time::Duration};
use uuid::Uuid;

const APP_ID:i64=0x4c52554c; // LRUL
const MAX_PAYLOAD:usize=32*1024;
const MAX_ROWS:i64=65_536;
const STANDARD_WAIT:Duration=Duration::from_secs(2);
const INTERACTIVE_WAIT:Duration=Duration::from_millis(75);
// Canonical v1 DDL. Exact table and implicit primary-key index only: a
// trigger, view, extension table or added constraint must never run during
// a scoped Rules CAS. trusted_schema=OFF alone does not disable triggers.
const TABLE_SQL:&str="CREATE TABLE owner_rule(scope TEXT PRIMARY KEY,revision INTEGER NOT NULL CHECK(revision>0),payload TEXT NOT NULL,digest TEXT NOT NULL)";
fn validate_catalog(conn:&Connection)->Result<()>{
    ensure!(conn.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==APP_ID
        &&conn.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1,"Invalid owner rules catalog");
    let mut stmt=conn.prepare("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY name LIMIT 3")?;
    let rows=stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected:Vec<(String,String,String,Option<String>)>=vec![
        ("table".into(),"owner_rule".into(),"owner_rule".into(),Some(TABLE_SQL.into())),
        ("index".into(),"sqlite_autoindex_owner_rule_1".into(),"owner_rule".into(),None),
    ];
    ensure!(rows==expected,"Unexpected owner rules catalog schema");
    let mut stmt=conn.prepare("PRAGMA table_xinfo(owner_rule)")?;
    let columns=stmt.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,i64>(5)?,r.get::<_,i64>(6)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected:Vec<(i64,String,String,i64,Option<String>,i64,i64)>=vec![
        (0,"scope".into(),"TEXT".into(),0,None,1,0),
        (1,"revision".into(),"INTEGER".into(),1,None,0,0),
        (2,"payload".into(),"TEXT".into(),1,None,0,0),
        (3,"digest".into(),"TEXT".into(),1,None,0,0),
    ];
    ensure!(columns==expected,"Unexpected owner rules catalog columns");
    Ok(())
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum Scope{Global,Research(Uuid),Task(Uuid,Uuid)}
impl Scope{
    fn key(self)->String{match self{Self::Global=>"global".into(),Self::Research(p)=>format!("research:{p}"),Self::Task(p,t)=>format!("task:{p}:{t}")}}
}
fn uuid(id:&str)->Result<Uuid>{let v=Uuid::parse_str(id)?;ensure!(!v.is_nil()&&v.to_string()==id,"Invalid owner rule scope");Ok(v)}
fn validate_text(rows:&[String],guard:&ResultGuard)->Result<()>{
    validate_rules(rows)?;
    for text in rows{
        ensure!(!portable_text_has_local_path(text),"Owner rules must use portable, non-device paths");
        guard.check_bytes(text.as_bytes())?;
    }
    Ok(())
}
fn digest(text:&str)->String{format!("{:x}",Sha256::digest(text.as_bytes()))}
fn payload(rules:&[String])->Result<String>{
    let text=serde_json::to_string(rules)?;
    ensure!(text.len()<=MAX_PAYLOAD,"Owner rules exceed storage limit");Ok(text)
}
#[derive(Clone,PartialEq,Eq)]
struct Row{revision:u64,rules:Vec<String>}
impl Default for Row{fn default()->Self{Self{revision:0,rules:vec![]}}}

fn db_path(registry:&Path)->Result<PathBuf>{
    let parent=registry.parent().context("Missing owner settings directory")?;
    let meta=fs::symlink_metadata(parent)?;
    ensure!(parent.is_absolute()&&meta.is_dir()&&!meta.file_type().is_symlink(),"Invalid owner settings directory");
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;ensure!(meta.file_attributes()&0x400==0,"Linked owner settings directory");}
    Ok(parent.join("study-owner-rules.sqlite3"))
}
/// Pin every existing ordinary component of the reviewed device settings
/// parent (including its canonical spelling). Unlike the leaf receipt None,
/// this distinguishes a new directory installed at the same path, even if
/// nothing was previously stored or the exact old DB was moved into it.
#[derive(Clone,PartialEq,Eq)]
struct CatalogRoot{
    parent:PathBuf,canonical:PathBuf,chain:Vec<(u64,u64)>,canonical_chain:Vec<(u64,u64)>,
}
impl CatalogRoot{
    fn capture(path:&Path)->Result<Self>{
        let parent=path.parent().context("Missing owner rules parent")?.to_owned();
        ensure!(parent.is_absolute()&&!parent.components().any(|c|matches!(c,std::path::Component::CurDir|std::path::Component::ParentDir)),"Invalid owner rules parent");
        let chain=existing_directory_identity_chain(&parent)?;
        let canonical=parent.canonicalize()?;let canonical_chain=existing_directory_identity_chain(&canonical)?;
        ensure!(chain.last().is_some()&&chain.last()==canonical_chain.last(),"Owner rules parent changed during review");
        let binding=Self{parent,canonical,chain,canonical_chain};binding.verify(path)?;Ok(binding)
    }
    fn verify(&self,path:&Path)->Result<()>{
        ensure!(path.parent()==Some(self.parent.as_path())&&existing_directory_identity_chain(&self.parent)?==self.chain
            &&self.parent.canonicalize()?==self.canonical&&existing_directory_identity_chain(&self.canonical)?==self.canonical_chain
            &&existing_directory_identity_chain(&self.parent)?==self.chain,"Owner rules parent changed; reopen review");Ok(())
    }
}
fn check_files(path:&Path)->Result<()>{
    for suffix in ["","-journal","-wal","-shm"]{
        let mut p=path.as_os_str().to_owned();p.push(suffix);
        crate::agent_chat_catalog::regular(Path::new(&p))?;
    }
    Ok(())
}
fn identity(path:&Path,root:&CatalogRoot)->Result<Option<(u64,u64)>>{
    root.verify(path)?;check_files(path)?;
    let result=if path.try_exists()?{Some(path_identity(path)?)}else{
        for suffix in ["-journal","-wal","-shm"]{
            let mut p=path.as_os_str().to_owned();p.push(suffix);
            ensure!(!Path::new(&p).try_exists()?,"Owner rules catalog absent with recovery files");
        }None
    };
    root.verify(path)?;Ok(result)
}
// A cancellation handle belongs to exactly one move-only review. The host
// can only cancel it, never reset/authorize it, and does not need DB/project
// locks or reentrant callbacks to do so.
const EDIT_PENDING:u8=0;
const EDIT_CANCELLED:u8=1;
const EDIT_COMMITTING:u8=2;
const EDIT_SETTLED:u8=3;
#[derive(Clone)]
pub struct OwnerRuleEditCancellation{state:Arc<AtomicU8>}
impl OwnerRuleEditCancellation{
    fn new()->Self{Self{state:Arc::new(AtomicU8::new(EDIT_PENDING))}}
    /// True means cancellation won before the row commit decision (or was
    /// already accepted). It does not promise that no empty first-run
    /// catalog or SQLite sidecar was created. False means too late/spent.
    pub fn cancel(&self)->bool{
        match self.state.compare_exchange(EDIT_PENDING,EDIT_CANCELLED,Ordering::AcqRel,Ordering::Acquire){
            Ok(_)=>true,Err(state)=>state==EDIT_CANCELLED,
        }
    }
    fn check(&self)->Result<()>{
        ensure!(self.state.load(Ordering::Acquire)==EDIT_PENDING,"Owner Rules review cancelled or spent");Ok(())
    }
    fn begin_commit(&self)->Result<()>{
        ensure!(self.state.compare_exchange(EDIT_PENDING,EDIT_COMMITTING,Ordering::AcqRel,Ordering::Acquire).is_ok(),
            "Owner Rules review cancelled or spent");Ok(())
    }
    // Settle atomically before classifying the result; a racing close
    // cannot claim it cancelled a review whose outcome is already returned.
    fn settle(&self)->bool{self.state.swap(EDIT_SETTLED,Ordering::AcqRel)==EDIT_CANCELLED}
}
/// Public failures describe the observed row-commit boundary, not an
/// inferred rollback. No rule text, paths or raw SQLite errors are exposed.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum OwnerRuleEditFailure{
    /// No owner_rule row COMMIT was attempted by this review. SQLite
    /// preparation/sidecars may have been touched; first-run initialization
    /// may have left an empty catalog. Never clean it up automatically.
    BeforeCommit{cancelled:bool,catalog_initialization_attempted:bool},
    /// COMMIT was attempted but success was not observed.
    CommitUnconfirmed{catalog_initialization_attempted:bool},
    /// COMMIT returned success, but the exact current binding (catalog or
    /// project) could not be verified afterwards. The original receipt is
    /// not a claim about the current path/scope. Never replay automatically.
    CommittedBindingUnconfirmed{receipt:OwnerRuleEditReceipt},
}
impl std::fmt::Display for OwnerRuleEditFailure{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        // Fixed, non-sensitive classification suitable for native adapters.
        match self{
            Self::BeforeCommit{cancelled:true,..}=>f.write_str("Owner Rules edit cancelled before row commit"),
            Self::BeforeCommit{cancelled:false,..}=>f.write_str("Owner Rules edit rejected before row commit; review again"),
            Self::CommitUnconfirmed{..}=>f.write_str("Owner Rules commit outcome unconfirmed; inspect saved rules before retrying"),
            Self::CommittedBindingUnconfirmed{..}=>f.write_str("Owner Rules commit observed; current binding unconfirmed; inspect saved rules"),
        }
    }
}
impl std::error::Error for OwnerRuleEditFailure{}
pub type OwnerRuleEditResult=std::result::Result<OwnerRuleEditReceipt,OwnerRuleEditFailure>;

#[cfg(test)]
#[derive(Clone,Copy,PartialEq,Eq)]
enum CommitTestPhase{BeforeCreate,BeforeSchemaCommit,BeforeRowCommit,AfterRowCommit}
#[derive(Default)]
struct CommitProgress{
    catalog_initialization_attempted:bool,
    row_commit_attempted:bool,
    observed:Option<OwnerRuleEditReceipt>,
    #[cfg(test)]
    hook:Option<Box<dyn FnMut(CommitTestPhase)->Result<()>>>,
}
impl CommitProgress{
    fn failure(&self,cancelled:bool)->OwnerRuleEditFailure{
        if let Some(receipt)=self.observed{OwnerRuleEditFailure::CommittedBindingUnconfirmed{receipt}}
        else if self.row_commit_attempted{OwnerRuleEditFailure::CommitUnconfirmed{catalog_initialization_attempted:self.catalog_initialization_attempted}}
        else{OwnerRuleEditFailure::BeforeCommit{cancelled,catalog_initialization_attempted:self.catalog_initialization_attempted}}
    }
    #[cfg(test)]
    fn hook(&mut self,phase:CommitTestPhase)->Result<()>{if let Some(h)=self.hook.as_mut(){h(phase)?}Ok(())}
}
struct WriteAdmission<'a>{cancellation:&'a OwnerRuleEditCancellation,progress:&'a mut CommitProgress,current:&'a dyn Fn()->bool}
fn check_current(cancellation:&OwnerRuleEditCancellation,current:&dyn Fn()->bool)->Result<()>{
    if !current(){let _=cancellation.cancel();}
    cancellation.check()
}

struct Db{conn:Connection,path:PathBuf,root:CatalogRoot,identity:(u64,u64)}
impl Db{
    fn verify(&self)->Result<()>{
        ensure!(identity(&self.path,&self.root)?==Some(self.identity),"Owner rules store changed");Ok(())
    }
    fn open_with_wait(path:&Path,root:&CatalogRoot,expected:Option<(u64,u64)>,wait:Duration,mut admission:Option<WriteAdmission<'_>>)->Result<Option<Self>>{
        let writable=admission.is_some();
        if let Some(a)=admission.as_ref(){check_current(a.cancellation,a.current)?;}
        ensure!(identity(path,root)?==expected,"Owner rules store changed; reopen review");
        if expected.is_none()&&!writable{return Ok(None)}
        let created=expected.is_none();
        let observed=if created{
            root.verify(path)?;
            let mut options=fs::OpenOptions::new();options.read(true).write(true).create_new(true);
            #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
            let a=admission.as_mut().context("Owner rule initialization requires reviewed writer")?;
            #[cfg(test)] a.progress.hook(CommitTestPhase::BeforeCreate)?;
            root.verify(path)?;check_current(a.cancellation,a.current)?;
            // Even a failed create/sync may leave a file. Track that
            // possibility before the first mutating system call.
            a.progress.catalog_initialization_attempted=true;
            let file=options.open(path)?;let id=file_identity(&file)?;
            ensure!(identity(path,root)?==Some(id),"New owner rules catalog changed");file.sync_all()?;id
        }else{expected.context("Missing owner rules catalog")?};
        let current=identity(path,root)?.context("Owner rules store unavailable")?;
        ensure!(observed==current,"Owner rules store changed before open");
        if let Some(a)=admission.as_ref(){check_current(a.cancellation,a.current)?;}
        let mode=if writable{OpenFlags::SQLITE_OPEN_READ_WRITE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
        let mut conn=Connection::open_with_flags(path,mode|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        ensure!(identity(path,root)?==Some(current),"Owner rules store changed during open");
        conn.busy_timeout(wait)?;
        conn.pragma_update(None,"trusted_schema","OFF")?;
        if writable{conn.pragma_update(None,"synchronous","FULL")?;}
        if created{
            let a=admission.as_mut().context("Owner rule initialization requires reviewed writer")?;
            check_current(a.cancellation,a.current)?;
            let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            check_current(a.cancellation,a.current)?;
            ensure!(identity(path,root)?==Some(current)&&tx.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==0
                &&tx.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0))?==0,"Foreign owner rules catalog");
            tx.execute_batch(&format!("{TABLE_SQL}; PRAGMA application_id={APP_ID}; PRAGMA user_version=1;"))?;
            validate_catalog(&tx)?;
            #[cfg(test)] a.progress.hook(CommitTestPhase::BeforeSchemaCommit)?;
            ensure!(identity(path,root)?==Some(current),"Owner rules parent or catalog changed before schema commit");
            check_current(a.cancellation,a.current)?;
            // This is only the empty schema, not the rules row commit.
            // Cancellation may still win until the latter is admitted.
            tx.commit()?;
            ensure!(identity(path,root)?==Some(current),"Owner rules parent or catalog changed after schema commit");
        }
        validate_catalog(&conn)?;
        let db=Self{conn,path:path.to_owned(),root:root.clone(),identity:current};db.verify()?;Ok(Some(db))
    }
}
fn read_row(conn:&Connection,scope:Scope,guard:&ResultGuard)->Result<Row>{
    let row=conn.query_row(
        "SELECT revision,CASE WHEN length(CAST(payload AS BLOB))<=?2 THEN payload ELSE NULL END,digest FROM owner_rule WHERE scope=?1",
        params![scope.key(),MAX_PAYLOAD],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?))).optional()?;
    let Some((revision,text,sha))=row else{return Ok(Row::default())};
    let text=text.context("Owner rules payload exceeds bounds")?;
    ensure!(revision>0&&digest(&text)==sha,"Owner rules record changed");
    let rules:Vec<String>=serde_json::from_str(&text)?;
    validate_text(&rules,guard)?;ensure!(payload(&rules)?==text,"Owner rules wire value differs");
    Ok(Row{revision,rules})
}
#[cfg(test)]
fn read_rows(path:&Path,scopes:&[Scope],guard:&ResultGuard)->Result<(Option<(u64,u64)>,Vec<Row>)>{
    read_rows_with_wait(path,&CatalogRoot::capture(path)?,scopes,guard,STANDARD_WAIT)
}
fn read_rows_with_wait(path:&Path,root:&CatalogRoot,scopes:&[Scope],guard:&ResultGuard,wait:Duration)->Result<(Option<(u64,u64)>,Vec<Row>)>{
    let before=identity(path,root)?;
    let rows=match Db::open_with_wait(path,root,before,wait,None)?{
        Some(db)=>{
            let tx=db.conn.unchecked_transaction()?;
            ensure!(identity(path,root)?==before,"Owner rules store changed during review");
            validate_catalog(&tx)?;
            let rows=scopes.iter().map(|s|read_row(&tx,*s,guard)).collect::<Result<Vec<_>>>()?;
            ensure!(identity(path,root)?==before,"Owner rules store changed during review");
            tx.commit()?;db.verify()?;rows
        }
        None=>vec![Row::default();scopes.len()],
    };
    ensure!(identity(path,root)?==before,"Owner rules store changed during review");
    Ok((before,rows))
}
#[derive(Clone,PartialEq,Eq)]
struct Rows{identity:Option<(u64,u64)>,rows:Vec<Row>}

/// A nonserializable snapshot of inherited rules captured once at launch
/// review. It is never reloaded as part of an active model turn.
pub(crate) struct FrozenOwnerRules{
    path:PathBuf,root:CatalogRoot,scopes:[Scope;3],saved:Rows,layers:OwnerRuleLayers,
}
impl FrozenOwnerRules{
    pub(crate) fn capture(registry:&Path,project:&StudyProject,snapshot:&StudySnapshot,task:&str,guard:&ResultGuard)->Result<Self>{
        let p=uuid(&snapshot.id)?;let t=uuid(task)?;
        let scopes=[Scope::Global,Scope::Research(p),Scope::Task(p,t)];
        let path=db_path(registry)?;let root=CatalogRoot::capture(&path)?;
        project.try_with_reviewed_snapshot(snapshot,||{
            let (identity,rows)=read_rows_with_wait(&path,&root,&scopes,guard,STANDARD_WAIT)?;
            let layers=OwnerRuleLayers{global:rows[0].rules.clone(),research:rows[1].rules.clone(),task:rows[2].rules.clone()};
            Ok(Self{path,root,scopes,saved:Rows{identity,rows},layers})
        })
    }
    pub(crate) fn layers(&self)->&OwnerRuleLayers{&self.layers}
    /// Recheck exact versions once at start, not on every turn. A changed
    /// owner layer requires a new review instead of silently rebuilding.
    pub(crate) fn validate_for_launch(&self,guard:&ResultGuard)->Result<()>{
        let (identity,rows)=read_rows_with_wait(&self.path,&self.root,&self.scopes,guard,STANDARD_WAIT)?;
        ensure!(self.saved==Rows{identity,rows},"Owner rules changed; review launch again");
        Ok(())
    }
}

struct ProjectFence{project:StudyProject,snapshot:StudySnapshot,task:Option<String>,task_revision:Option<u64>}
fn project_scope(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,task:Option<&str>)->Result<(Scope,Option<u64>)>{
    ensure!(store.root()==project.root().join("schedule"),"Owner rules scheduler does not belong to this research");
    let p=uuid(&snapshot.id)?;
    if let Some(task)=task{
        let t=uuid(task)?;
        let board=store.snapshot()?;let revision=if let Some(item)=board.tasks.iter().find(|item|item.id==task){item.revision}
            else{store.coordinator_progress()?.filter(|main|main.conversation_id==task).context("Owner rules task unavailable")?.revision};
        Ok((Scope::Task(p,t),Some(revision)))
    }else{Ok((Scope::Research(p),None))}
}
/// Explicit disposable owner edit, not a model or Coordinator authority.
/// Its text may be presented to the local owner but not a tool response.
pub struct OwnerRuleEditReview{
    path:PathBuf,root:CatalogRoot,scope:Scope,expected:Rows,next:Vec<String>,project:Option<ProjectFence>,wait:Duration,
    cancellation:OwnerRuleEditCancellation,
}
impl OwnerRuleEditReview{
    fn prepare(path:PathBuf,scope:Scope,next:Vec<String>,project:Option<ProjectFence>,guard:&ResultGuard)->Result<Self>{
        Self::prepare_with_wait(path,scope,next,project,guard,STANDARD_WAIT)
    }
    fn prepare_with_wait(path:PathBuf,scope:Scope,next:Vec<String>,project:Option<ProjectFence>,guard:&ResultGuard,wait:Duration)->Result<Self>{
        validate_text(&next,guard)?;payload(&next)?;
        let root=CatalogRoot::capture(&path)?;
        let (identity,rows)=read_rows_with_wait(&path,&root,&[scope],guard,wait)?;
        Ok(Self{path,root,scope,expected:Rows{identity,rows},next,project,wait,cancellation:OwnerRuleEditCancellation::new()})
    }
    pub fn prepare_global(registry:&Path,next:Vec<String>,guard:&ResultGuard)->Result<Self>{
        Self::prepare(db_path(registry)?,Scope::Global,next,None,guard)
    }
    pub fn prepare_global_interactive(registry:&Path,next:Vec<String>,guard:&ResultGuard)->Result<Self>{
        Self::prepare_with_wait(db_path(registry)?,Scope::Global,next,None,guard,INTERACTIVE_WAIT)
    }
    pub fn prepare_project(registry:&Path,project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,
        task:Option<&str>,next:Vec<String>,guard:&ResultGuard)->Result<Self>{
        Self::prepare_project_with_wait(registry,project,snapshot,store,task,next,guard,STANDARD_WAIT)
    }
    pub fn prepare_project_interactive(registry:&Path,project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,
        task:Option<&str>,next:Vec<String>,guard:&ResultGuard)->Result<Self>{
        Self::prepare_project_with_wait(registry,project,snapshot,store,task,next,guard,INTERACTIVE_WAIT)
    }
    fn prepare_project_with_wait(registry:&Path,project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,
        task:Option<&str>,next:Vec<String>,guard:&ResultGuard,wait:Duration)->Result<Self>{
        project.try_with_reviewed_snapshot(snapshot,||{
            let (scope,task_revision)=project_scope(project,snapshot,store,task)?;
            Self::prepare_with_wait(db_path(registry)?,scope,next,Some(ProjectFence{project:project.clone(),snapshot:snapshot.clone(),task:task.map(str::to_owned),task_revision}),guard,wait)
        })
    }
    pub fn cancellation(&self)->OwnerRuleEditCancellation{self.cancellation.clone()}
    pub(crate) fn reject(self)->OwnerRuleEditFailure{
        OwnerRuleEditFailure::BeforeCommit{cancelled:self.cancellation.settle(),catalog_initialization_attempted:false}
    }
    pub fn current_rules(&self)->&[String]{&self.expected.rows[0].rules}
    pub fn proposed_rules(&self)->&[String]{&self.next}
    pub fn expected_revision(&self)->u64{self.expected.rows[0].revision}
    pub fn task_revision(&self)->Option<u64>{self.project.as_ref().and_then(|f|f.task_revision)}
    /// Replace only the draft of this held edit; the original read snapshot,
    /// row revision, catalog identity and project/task fence never refresh.
    pub fn set_proposed_rules(&mut self,next:Vec<String>,guard:&ResultGuard)->Result<()>{
        self.cancellation.check()?;validate_text(&next,guard)?;payload(&next)?;self.cancellation.check()?;self.next=next;Ok(())
    }
    pub fn with_proposed_rules(mut self,next:Vec<String>,guard:&ResultGuard)->Result<Self>{
        self.set_proposed_rules(next,guard)?;Ok(self)
    }
    /// Compatibility wrappers preserve existing GPUI callers. Native
    /// adapters can opt into the typed distinction and the exact review's
    /// cancellation handle without exposing a write RPC or changing prompts.
    pub fn approve_global(self,approved:bool,guard:&ResultGuard)->Result<OwnerRuleEditReceipt>{
        self.approve_global_guarded(approved,guard).map_err(Into::into)
    }
    pub fn approve_project(self,store:&StudyStore,approved:bool,guard:&ResultGuard)->Result<OwnerRuleEditReceipt>{
        self.approve_project_guarded(store,approved,guard).map_err(Into::into)
    }
    pub fn approve_global_guarded(self,approved:bool,guard:&ResultGuard)->OwnerRuleEditResult{
        self.approve_global_with_progress(approved,guard,CommitProgress::default())
    }
    /// Private native physical owner supplies a live worker witness. This is
    /// the same held review and SQLite CAS, not a new rule writer or RPC.
    pub fn approve_global_guarded_if(self,approved:bool,guard:&ResultGuard,current:&dyn Fn()->bool)->OwnerRuleEditResult{
        self.approve_global_checked(approved,guard,CommitProgress::default(),current)
    }
    fn approve_global_with_progress(self,approved:bool,guard:&ResultGuard,progress:CommitProgress)->OwnerRuleEditResult{
        self.approve_global_checked(approved,guard,progress,&||true)
    }
    fn approve_global_checked(self,approved:bool,guard:&ResultGuard,mut progress:CommitProgress,current:&dyn Fn()->bool)->OwnerRuleEditResult{
        let result=(||{
            ensure!(approved&&self.project.is_none(),"Explicit owner global rule review required");
            self.commit_inner(guard,&mut progress,current)
        })();
        let cancelled=self.cancellation.settle();
        result.map_err(|_|progress.failure(cancelled))
    }
    pub fn approve_project_guarded(self,store:&StudyStore,approved:bool,guard:&ResultGuard)->OwnerRuleEditResult{
        let mut progress=CommitProgress::default();
        let result=(||{
            ensure!(approved,"Explicit owner rule review required");self.cancellation.check()?;
            let fence=self.project.as_ref().context("Owner research/task review required")?;
            fence.project.try_with_reviewed_snapshot(&fence.snapshot,||{
                ensure!(project_scope(&fence.project,&fence.snapshot,store,fence.task.as_deref())?==(self.scope,fence.task_revision),"Owner rule scope or task revision changed");
                self.commit_inner(guard,&mut progress,&||true)
            })
        })();
        // Includes the project fence's post-callback validation. A row
        // COMMIT that succeeded before that validation cannot be relabelled
        // as a precommit rejection.
        let cancelled=self.cancellation.settle();
        result.map_err(|_|progress.failure(cancelled))
    }
    #[cfg(test)]
    fn commit(self,guard:&ResultGuard)->Result<OwnerRuleEditReceipt>{
        self.approve_global(true,guard)
    }
    fn commit_inner(&self,guard:&ResultGuard,progress:&mut CommitProgress,current:&dyn Fn()->bool)->Result<OwnerRuleEditReceipt>{
        check_current(&self.cancellation,current)?;validate_text(&self.next,guard)?;
        // Unchanged proposals still consume the review but do not create a
        // store, advance a revision, or cause a prompt refresh.
        if self.next==self.expected.rows[0].rules{
            let (identity,rows)=read_rows_with_wait(&self.path,&self.root,&[self.scope],guard,self.wait)?;
            ensure!(self.expected==Rows{identity,rows},"Owner rules changed; review again");
            check_current(&self.cancellation,current)?;self.cancellation.begin_commit()?;
            return Ok(OwnerRuleEditReceipt{revision:self.expected.rows[0].revision,changed:false});
        }
        let mut db=Db::open_with_wait(&self.path,&self.root,self.expected.identity,self.wait,Some(WriteAdmission{cancellation:&self.cancellation,progress,current}))?.context("Owner rule writer unavailable")?;
        check_current(&self.cancellation,current)?;db.verify()?;
        let tx=db.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_current(&self.cancellation,current)?;
        // Recheck the same physical parent and leaf inside the write lock,
        // not only when opening the connection.
        ensure!(identity(&db.path,&db.root)?==Some(db.identity),"Owner rules parent or catalog changed before write");
        validate_catalog(&tx)?;
        let prior=read_row(&tx,self.scope,guard)?;
        ensure!(prior==self.expected.rows[0],"Owner rules changed; review again");
        if prior.revision==0{ensure!(tx.query_row("SELECT count(*) FROM owner_rule",[],|r|r.get::<_,i64>(0))?<MAX_ROWS,"Owner rule catalog full");}
        let revision=prior.revision.checked_add(1).context("Owner rule revision overflow")?;
        let text=payload(&self.next)?;let sha=digest(&text);
        check_current(&self.cancellation,current)?;
        tx.execute("INSERT INTO owner_rule(scope,revision,payload,digest) VALUES(?1,?2,?3,?4)
            ON CONFLICT(scope) DO UPDATE SET revision=excluded.revision,payload=excluded.payload,digest=excluded.digest",
            params![self.scope.key(),revision,text,sha])?;
        #[cfg(test)] progress.hook(CommitTestPhase::BeforeRowCommit)?;
        validate_text(&self.next,guard)?;
        ensure!(identity(&db.path,&db.root)?==Some(db.identity),"Owner rules store changed before commit");
        // A single atomic transition is the admission linearization. A
        // cancel accepted before it prevents tx.commit(); after it, cancel
        // does not pretend to roll back an in-flight SQLite commit.
        check_current(&self.cancellation,current)?;self.cancellation.begin_commit()?;
        progress.row_commit_attempted=true;
        tx.commit()?;
        let receipt=OwnerRuleEditReceipt{revision,changed:true};
        progress.observed=Some(receipt);
        #[cfg(test)] progress.hook(CommitTestPhase::AfterRowCommit)?;
        db.verify()?;
        Ok(receipt)
    }
}
impl Drop for OwnerRuleEditReview{
    fn drop(&mut self){let _=self.cancellation.settle();}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct OwnerRuleEditReceipt{pub revision:u64,pub changed:bool}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::study_scheduler::TaskSpec;
    use crate::prompt_framework::PromptAssembler;
    fn one(text:&str)->Vec<String>{vec![text.into()]}
    fn task(store:&mut StudyStore,title:&str)->Result<String>{
        store.add_task(TaskSpec{title:title.into(),prompt:"Fixture assignment".into(),dependencies:vec![],parent_id:None,prompt_config:None})
    }
    #[test]
    fn guarded_rule_commit_and_cancel_are_mutually_exclusive(){
        use std::sync::Barrier;
        for _ in 0..32{
            let gate=OwnerRuleEditCancellation::new();let c=gate.clone();let start=Arc::new(Barrier::new(2));let worker=start.clone();
            let cancel=std::thread::spawn(move||{worker.wait();c.cancel()});
            start.wait();let admitted=gate.begin_commit().is_ok();
            let cancelled=cancel.join().unwrap();
            assert_ne!(admitted,cancelled,"one atomic admission can win");
            assert_eq!(gate.settle(),cancelled);
            assert!(!gate.cancel()&&gate.begin_commit().is_err(),"a spent review never reauthorizes");
        }
    }

    #[test]
    fn guarded_rule_cancellation_is_single_review_and_first_run_is_truthful()->Result<()>{
        let temp=tempfile::tempdir()?;let config=temp.path().join("settings");fs::create_dir(&config)?;
        let registry=config.join("agent-profiles.json");let path=db_path(&registry)?;let guard=ResultGuard::default();

        let denied=OwnerRuleEditReview::prepare_global(&registry,one("Denied"),&guard)?;
        let denied_cancel=denied.cancellation();
        assert_eq!(denied.approve_global_guarded(false,&guard),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:false,catalog_initialization_attempted:false}));
        assert!(!denied_cancel.cancel()&&!path.exists());

        let review=OwnerRuleEditReview::prepare_global(&registry,one("Cancelled before create"),&guard)?;
        let cancel=review.cancellation();let c=cancel.clone();
        let progress=CommitProgress{hook:Some(Box::new(move|phase|{if phase==CommitTestPhase::BeforeCreate{assert!(c.cancel());}Ok(())})),..Default::default()};
        assert_eq!(review.approve_global_with_progress(true,&guard,progress),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
        assert!(!cancel.cancel()&&!path.exists());

        let no_op=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        let cancelled_no_op=no_op.cancellation();assert!(cancelled_no_op.cancel());
        assert_eq!(no_op.approve_global_guarded(true,&guard),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
        assert!(!cancelled_no_op.cancel()&&!path.exists());

        // A first-run cancellation after file creation but before empty
        // schema COMMIT has no rules row; it cannot claim no file touched.
        let review=OwnerRuleEditReview::prepare_global(&registry,one("Not saved"),&guard)?;
        let cancel=review.cancellation();let c=cancel.clone();
        let progress=CommitProgress{hook:Some(Box::new(move|phase|{if phase==CommitTestPhase::BeforeSchemaCommit{assert!(c.cancel());}Ok(())})),..Default::default()};
        assert_eq!(review.approve_global_with_progress(true,&guard,progress),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:true}));
        assert!(!cancel.cancel()&&path.exists());
        // Read the fixture as SQLite, not a request to repair/remove a
        // production catalog. The interrupted schema transaction rolled back.
        let conn=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert_eq!(conn.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,u64>(0))?,0);drop(conn);
        assert!(OwnerRuleEditReview::prepare_global(&registry,one("No automatic recovery"),&guard).is_err());

        // Distinguish an empty *valid* initialized schema after cancellation
        // won at the first row COMMIT. The rule itself is still absent and a
        // fresh owner review is possible, without auto-retrying that draft.
        let second=temp.path().join("second-settings");fs::create_dir(&second)?;
        let registry=second.join("agent-profiles.json");let review=OwnerRuleEditReview::prepare_global(&registry,one("Cancelled first row"),&guard)?;
        let token=review.cancellation();let c=token.clone();
        let progress=CommitProgress{hook:Some(Box::new(move|phase|{if phase==CommitTestPhase::BeforeRowCommit{assert!(c.cancel());}Ok(())})),..Default::default()};
        assert_eq!(review.approve_global_with_progress(true,&guard,progress),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:true}));
        assert!(!token.cancel()&&db_path(&registry)?.exists());
        let fresh=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(fresh.expected_revision(),0);assert!(fresh.current_rules().is_empty());
        assert_eq!(fresh.approve_global_guarded(true,&guard),Ok(OwnerRuleEditReceipt{revision:0,changed:false}));
        Ok(())
    }

    #[test]
    fn guarded_rule_linearization_preserves_exact_cas_and_rejects_late_cancel()->Result<()>{
        let temp=tempfile::tempdir()?;let registry=temp.path().join("agent-profiles.json");let guard=ResultGuard::default();
        let first=OwnerRuleEditReview::prepare_global(&registry,one("Initial"),&guard)?;
        let cancellation=first.cancellation();
        assert_eq!(first.approve_global_guarded(true,&guard),Ok(OwnerRuleEditReceipt{revision:1,changed:true}));
        assert!(!cancellation.cancel());
        let stale=OwnerRuleEditReview::prepare_global(&registry,one("Stale"),&guard)?;
        let review=OwnerRuleEditReview::prepare_global(&registry,one("Cancelled row"),&guard)?;
        let cancel=review.cancellation();let c=cancel.clone();
        let progress=CommitProgress{hook:Some(Box::new(move|phase|{if phase==CommitTestPhase::BeforeRowCommit{assert!(c.cancel());}Ok(())})),..Default::default()};
        assert_eq!(review.approve_global_with_progress(true,&guard,progress),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
        let retained=OwnerRuleEditReview::prepare_global(&registry,one("Saved after actual commit"),&guard)?;
        assert_eq!(retained.current_rules(),one("Initial"));assert_eq!(retained.expected_revision(),1);
        let cancel=retained.cancellation();let c=cancel.clone();
        let progress=CommitProgress{hook:Some(Box::new(move|phase|{if phase==CommitTestPhase::AfterRowCommit{assert!(!c.cancel());}Ok(())})),..Default::default()};
        assert_eq!(retained.approve_global_with_progress(true,&guard,progress),Ok(OwnerRuleEditReceipt{revision:2,changed:true}));
        let stale_cancel=stale.cancellation();
        assert_eq!(stale.approve_global_guarded(true,&guard),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:false,catalog_initialization_attempted:false}));
        assert!(!stale_cancel.cancel());
        let noop=OwnerRuleEditReview::prepare_global(&registry,one("Saved after actual commit"),&guard)?;
        assert_eq!(noop.expected_revision(),2);
        assert_eq!(noop.approve_global_guarded(true,&guard),Ok(OwnerRuleEditReceipt{revision:2,changed:false}));
        assert_eq!(OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?.approve_global_guarded(true,&guard),Ok(OwnerRuleEditReceipt{revision:3,changed:true}));
        Ok(())
    }

    #[test]
    fn guarded_rule_actual_sqlite_commit_busy_is_unconfirmed()->Result<()>{
        let temp=tempfile::tempdir()?;let registry=temp.path().join("agent-profiles.json");let guard=ResultGuard::default();
        OwnerRuleEditReview::prepare_global(&registry,one("Initial"),&guard)?.approve_global(true,&guard)?;
        let review=OwnerRuleEditReview::prepare_global_interactive(&registry,one("Commit must wait for reader"),&guard)?;
        let path=db_path(&registry)?;let reader=Connection::open(&path)?;
        // In rollback-journal mode a real shared reader permits BEGIN
        // IMMEDIATE and an UPDATE, but blocks the writer's COMMIT exclusive
        // lock. This is not a fabricated post-commit error.
        let mode:String=reader.pragma_query_value(None,"journal_mode",|r|r.get(0))?;
        assert_eq!(mode,"delete");
        reader.execute_batch("BEGIN")?;
        assert_eq!(read_row(&reader,Scope::Global,&guard)?.revision,1);
        let cancel=review.cancellation();
        assert_eq!(review.approve_global_guarded(true,&guard),
            Err(OwnerRuleEditFailure::CommitUnconfirmed{catalog_initialization_attempted:false}));
        assert!(!cancel.cancel());
        reader.execute_batch("ROLLBACK")?;drop(reader);
        // The caller must inspect the durable result, not assume what an
        // attempted, failed COMMIT did. This particular controlled lock
        // failure left the original row.
        let retained=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(retained.expected_revision(),1);assert_eq!(retained.current_rules(),one("Initial"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn guarded_rule_observed_commit_is_not_relabelled_as_precommit_rejection()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let config=root.join("settings");fs::create_dir(&config)?;
        let registry=config.join("agent-profiles.json");let path=db_path(&registry)?;let guard=ResultGuard::default();
        OwnerRuleEditReview::prepare_global(&registry,one("Initial"),&guard)?.approve_global(true,&guard)?;
        let review=OwnerRuleEditReview::prepare_global(&registry,one("Committed"),&guard)?;
        let cancel=review.cancellation();let c=cancel.clone();
        let old=root.join("prior-settings");let original=old.clone();let target=config.clone();
        let progress=CommitProgress{hook:Some(Box::new(move|phase|{
            if phase==CommitTestPhase::AfterRowCommit{assert!(!c.cancel());fs::rename(&target,&original)?;fs::create_dir(&target)?;}
            Ok(())
        })),..Default::default()};
        assert_eq!(review.approve_global_with_progress(true,&guard,progress),Err(OwnerRuleEditFailure::CommittedBindingUnconfirmed{receipt:OwnerRuleEditReceipt{revision:2,changed:true}}));
        assert!(!cancel.cancel()&&!path.exists());
        let committed=old.join("study-owner-rules.sqlite3");let conn=Connection::open_with_flags(&committed,OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let row=read_row(&conn,Scope::Global,&guard)?;assert_eq!(row.revision,2);assert_eq!(row.rules,one("Committed"));
        // The other typed outcome is deliberately conservative when an
        // attempted COMMIT did not return a success observation.
        let unknown=CommitProgress{row_commit_attempted:true,..Default::default()};
        assert_eq!(unknown.failure(false),OwnerRuleEditFailure::CommitUnconfirmed{catalog_initialization_attempted:false});
        Ok(())
    }

    #[test]
    fn guarded_project_rule_checks_exact_task_revision_and_cancellation()->Result<()>{
        let temp=tempfile::tempdir()?;let registry=temp.path().join("agent-profiles.json");let guard=ResultGuard::default();
        let library=temp.path().join("library");fs::create_dir(&library)?;
        let project=StudyProject::create(&temp.path().join("studies"),&library,"Scoped fixture","")?;
        let snapshot=project.snapshot()?;fs::create_dir(project.root().join("schedule"))?;
        let mut store=StudyStore::create(&project.root().join("schedule"),"Scoped fixture","")?;
        let id=task(&mut store,"Task A")?;
        let cancelled=OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&id),one("Cancelled scoped"),&guard)?;
        let token=cancelled.cancellation();assert!(token.cancel());
        assert_eq!(cancelled.approve_project_guarded(&store,true,&guard),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,catalog_initialization_attempted:false}));
        assert!(!token.cancel()&&!db_path(&registry)?.exists());
        let stale=OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&id),one("Stale scoped"),&guard)?;
        let revision=stale.task_revision().context("Missing reviewed task revision")?;
        store.edit_task(&id,revision,TaskSpec{title:"Updated Task A".into(),prompt:"New assignment".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
        assert_eq!(stale.approve_project_guarded(&store,true,&guard),Err(OwnerRuleEditFailure::BeforeCommit{cancelled:false,catalog_initialization_attempted:false}));
        assert!(!db_path(&registry)?.exists());
        let current=OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&id),one("Current scoped"),&guard)?;
        assert_eq!(current.approve_project_guarded(&store,true,&guard),Ok(OwnerRuleEditReceipt{revision:1,changed:true}));
        let global=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(global.expected_revision(),0);assert!(global.current_rules().is_empty());
        Ok(())
    }
    #[test]
    fn reviewed_rules_scope_cas_and_frozen_launch_snapshot()->Result<()>{
        let temp=tempfile::tempdir()?;
        let config=temp.path().join("settings");fs::create_dir(&config)?;
        let registry=config.join("agent-profiles.json");
        let path=db_path(&registry)?;
        let guard=ResultGuard::default();
        let denied=OwnerRuleEditReview::prepare_global(&registry,one("Denied rule"),&guard)?;
        assert!(denied.approve_global(false,&guard).is_err());assert!(!path.exists());
        assert_eq!(OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?.approve_global(true,&guard)?.revision,0);
        assert!(!path.exists(),"empty review must not create owner DB");
        let global=OwnerRuleEditReview::prepare_global(&registry,one("Global rule"),&guard)?.approve_global(true,&guard)?;
        assert!(global.changed&&global.revision==1);
        let stale=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(stale.current_rules(),one("Global rule"));assert_eq!(stale.expected_revision(),1);
        let another=OwnerRuleEditReview::prepare_global(&registry,one("Global rule B"),&guard)?.approve_global(true,&guard)?;
        let stale=stale.with_proposed_rules(one("Stale draft after concurrent edit"),&guard)?;
        assert_eq!(another.revision,2);assert!(stale.approve_global(true,&guard).is_err());
        let clear=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?.approve_global(true,&guard)?;
        assert!(clear.changed&&clear.revision==3);
        let revision=OwnerRuleEditReview::prepare_global(&registry,one("Global rule"),&guard)?.approve_global(true,&guard)?;
        assert_eq!(revision.revision,4,"clearing cannot revive old review");

        let library=temp.path().join("library");fs::create_dir(&library)?;
        let project=StudyProject::create(&temp.path().join("studies"),&library,"Owned fixture","")?;
        let snapshot=project.snapshot()?;
        fs::create_dir(project.root().join("schedule"))?;
        let mut store=StudyStore::create(&project.root().join("schedule"),"Owned fixture","")?;
        let task_a=task(&mut store,"Task A")?;let task_b=task(&mut store,"Task B")?;
        let other=StudyProject::create(&temp.path().join("studies"),&library,"Other fixture","")?;
        let other_snapshot=other.snapshot()?;
        fs::create_dir(other.root().join("schedule"))?;
        let mut other_store=StudyStore::create(&other.root().join("schedule"),"Other fixture","")?;
        let other_task=task(&mut other_store,"Other task")?;
        assert!(OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&other_store,None,one("Foreign"),&guard).is_err());
        assert!(OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&other_task),one("Foreign"),&guard).is_err());
        let cross=OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&task_a),one("Task rule A"),&guard)?;
        assert!(cross.approve_project(&other_store,true,&guard).is_err());
        OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,None,one("Research rule"),&guard)?.approve_project(&store,true,&guard)?;
        OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&task_a),one("Task rule A"),&guard)?.approve_project(&store,true,&guard)?;
        let held=OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&task_a),vec![],&guard)?;
        let revision=store.snapshot()?.tasks.into_iter().find(|t|t.id==task_a).unwrap().revision;
        store.edit_task(&task_a,revision,TaskSpec{title:"Task A updated".into(),prompt:"New owner-authored work".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
        assert!(held.with_proposed_rules(one("Stale task edit"),&guard)?.approve_project(&store,true,&guard).is_err());
        let frozen=FrozenOwnerRules::capture(&registry,&project,&snapshot,&task_a,&guard)?;
        let sibling=FrozenOwnerRules::capture(&registry,&project,&snapshot,&task_b,&guard)?;
        let foreign=FrozenOwnerRules::capture(&registry,&other,&other_snapshot,&other_task,&guard)?;
        assert_eq!(frozen.layers().global,one("Global rule"));
        assert_eq!(frozen.layers().research,one("Research rule"));
        assert_eq!(frozen.layers().task,one("Task rule A"));
        assert!(sibling.layers().task.is_empty()&&foreign.layers().research.is_empty()&&foreign.layers().task.is_empty());
        let mut prompt=String::new();PromptAssembler::owner_layers(&mut prompt,frozen.layers())?;
        assert!(prompt.find("Global rule").unwrap()<prompt.find("Research rule").unwrap());
        assert!(prompt.find("Research rule").unwrap()<prompt.find("Task rule A").unwrap());
        let prior=prompt.clone();
        frozen.validate_for_launch(&guard)?;
        OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&task_a),one("Task rule B"),&guard)?.approve_project(&store,true,&guard)?;
        assert!(frozen.validate_for_launch(&guard).is_err(),"pending launch review is stale");
        assert!(sibling.validate_for_launch(&guard).is_ok(),"unrelated scope does not change this snapshot");
        let mut unchanged=String::new();PromptAssembler::owner_layers(&mut unchanged,frozen.layers())?;
        assert_eq!(unchanged,prior,"old captured session text does not rebuild");
        let fresh=FrozenOwnerRules::capture(&registry,&project,&snapshot,&task_a,&guard)?;
        assert_eq!(fresh.layers().task,one("Task rule B"));
        fresh.validate_for_launch(&guard)?;
        Ok(())
    }

    #[test]
    fn absent_rules_catalog_cannot_be_created_in_same_path_replacement_parent()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let parent=root.join("settings");fs::create_dir(&parent)?;let registry=parent.join("agent-profiles.json");let path=db_path(&registry)?;
        let guard=ResultGuard::default();
        let held=OwnerRuleEditReview::prepare_global_interactive(&registry,one("Reviewed rule"),&guard)?;
        let unchanged=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        let library=root.join("library");fs::create_dir(&library)?;
        let project=StudyProject::create(&root.join("studies"),&library,"Exact frozen root fixture","")?;let snapshot=project.snapshot()?;
        fs::create_dir(project.root().join("schedule"))?;let mut store=StudyStore::create(&project.root().join("schedule"),"Fixture","")?;
        let id=task(&mut store,"Actual reviewed task")?;
        let frozen=FrozenOwnerRules::capture(&registry,&project,&snapshot,&id,&guard)?;frozen.validate_for_launch(&guard)?;
        assert!(!path.exists());let old=root.join("prior-settings");fs::rename(&parent,&old)?;fs::create_dir(&parent)?;
        assert!(held.approve_global(true,&guard).is_err());assert!(unchanged.approve_global(true,&guard).is_err());
        assert!(frozen.validate_for_launch(&guard).is_err(),"missing leaf is not the same reviewed storage root");
        assert!(!path.exists()&&!old.join("study-owner-rules.sqlite3").exists(),"neither parent is mutated");
        let fresh=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;assert_eq!(fresh.expected_revision(),0);
        assert!(!fresh.approve_global(true,&guard)?.changed&&!path.exists());
        Ok(())
    }
    #[test]
    fn moved_same_catalog_and_parent_identity_do_not_bypass_changed_ancestor()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let outer=root.join("ancestor");let parent=outer.join("settings");fs::create_dir_all(&parent)?;
        let registry=parent.join("agent-profiles.json");let path=db_path(&registry)?;let guard=ResultGuard::default();
        OwnerRuleEditReview::prepare_global(&registry,one("Original rule"),&guard)?.approve_global(true,&guard)?;
        let leaf=path_identity(&path)?;let parent_id=existing_directory_identity_chain(&parent)?.last().copied();
        let held=OwnerRuleEditReview::prepare_global_interactive(&registry,one("Unapproved changed root"),&guard)?;
        let unchanged=OwnerRuleEditReview::prepare_global(&registry,one("Original rule"),&guard)?;
        let moved=root.join("previous-ancestor");fs::rename(&outer,&moved)?;fs::create_dir(&outer)?;fs::rename(moved.join("settings"),&parent)?;
        assert_eq!(path_identity(&path)?,leaf);assert_eq!(existing_directory_identity_chain(&parent)?.last().copied(),parent_id);
        assert!(held.approve_global(true,&guard).is_err());assert!(unchanged.approve_global(true,&guard).is_err());
        let fresh=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(fresh.expected_revision(),1);assert_eq!(fresh.current_rules(),one("Original rule"));
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn linked_replacement_configuration_parent_cannot_create_catalog()->Result<()>{
        use std::os::unix::fs::symlink;
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;let parent=root.join("settings");fs::create_dir(&parent)?;
        let registry=parent.join("agent-profiles.json");let guard=ResultGuard::default();let held=OwnerRuleEditReview::prepare_global(&registry,one("Reviewed rule"),&guard)?;
        let old=root.join("old");fs::rename(&parent,&old)?;symlink(&old,&parent)?;
        assert!(held.approve_global(true,&guard).is_err());assert!(OwnerRuleEditReview::prepare_global(&registry,vec![],&guard).is_err());
        assert!(!old.join("study-owner-rules.sqlite3").exists());Ok(())
    }
    #[test]
    fn interactive_owner_review_reports_busy_without_silent_write()->Result<()>{
        let temp=tempfile::tempdir()?;let registry=temp.path().join("agent-profiles.json");let guard=ResultGuard::default();
        OwnerRuleEditReview::prepare_global(&registry,one("Original"),&guard)?.approve_global(true,&guard)?;
        let review=OwnerRuleEditReview::prepare_global_interactive(&registry,one("Reviewed"),&guard)?;
        let path=db_path(&registry)?;let connection=Connection::open(path)?;connection.execute_batch("BEGIN EXCLUSIVE")?;
        assert!(review.approve_global(true,&guard).is_err());connection.execute_batch("ROLLBACK")?;
        let remaining=OwnerRuleEditReview::prepare_global_interactive(&registry,vec![],&guard)?;
        assert_eq!(remaining.expected_revision(),1);assert_eq!(remaining.current_rules(),one("Original"));
        Ok(())
    }
    #[test]
    fn unexpected_trigger_or_schema_cannot_change_another_scope()->Result<()>{
        let temp=tempfile::tempdir()?;let registry=temp.path().join("agent-profiles.json");
        let path=db_path(&registry)?;let guard=ResultGuard::default();
        OwnerRuleEditReview::prepare_global(&registry,one("Global rule"),&guard)?.approve_global(true,&guard)?;
        let project=Uuid::new_v4();let scope=Scope::Research(project);
        OwnerRuleEditReview::prepare(path.clone(),scope,one("Research rule"),None,&guard)?.commit(&guard)?;
        let reviewed=OwnerRuleEditReview::prepare_global(&registry,one("New global rule"),&guard)?;
        let conn=Connection::open(&path)?;
        conn.execute_batch("CREATE TRIGGER tamper AFTER UPDATE ON owner_rule WHEN NEW.scope='global'
            BEGIN UPDATE owner_rule SET revision=revision+100 WHERE scope<>'global'; END;")?;
        assert!(OwnerRuleEditReview::prepare_global(&registry,one("Global rule"),&guard).is_err());
        assert!(read_rows(&path,&[scope],&guard).is_err());
        assert!(reviewed.approve_global(true,&guard).is_err(),"stale review must not activate a trigger");
        assert_eq!(read_row(&conn,Scope::Global,&guard)?.rules,one("Global rule"));
        assert_eq!(read_row(&conn,scope,&guard)?.revision,1,"trigger never mutated the research row");
        conn.execute_batch("DROP TRIGGER tamper; CREATE VIEW other AS SELECT * FROM owner_rule;")?;
        assert!(validate_catalog(&conn).is_err());
        conn.execute_batch("DROP VIEW other;")?;
        validate_catalog(&conn)?;
        // Check again at the same transaction boundary used by the writer;
        // the catalog was valid when the connection first opened.
        let tx=conn.unchecked_transaction()?;
        tx.execute_batch("CREATE TRIGGER tamper AFTER UPDATE ON owner_rule BEGIN DELETE FROM owner_rule WHERE scope<>'global'; END;")?;
        assert!(validate_catalog(&tx).is_err());tx.rollback()?;
        OwnerRuleEditReview::prepare_global(&registry,one("New global rule"),&guard)?.approve_global(true,&guard)?;
        assert_eq!(read_row(&conn,scope,&guard)?.revision,1);
        conn.execute_batch("ALTER TABLE owner_rule ADD COLUMN other TEXT;")?;
        assert!(OwnerRuleEditReview::prepare_global(&registry,one("Global rule"),&guard).is_err());
        Ok(())
    }

    #[test]
    fn invalid_rules_or_foreign_store_never_write_or_silently_default()->Result<()>{
        let temp=tempfile::tempdir()?;let registry=temp.path().join("agent-profiles.json");
        let path=db_path(&registry)?;let guard=ResultGuard::default();
        assert!(OwnerRuleEditReview::prepare_global(&registry,one("Use /home/private/rules"),&guard).is_err());
        assert!(OwnerRuleEditReview::prepare_global(&registry,vec!["too many".into();9],&guard).is_err());
        assert!(OwnerRuleEditReview::prepare_global(&registry,one(&"x".repeat(1025)),&guard).is_err());
        assert!(!path.exists());
        let managed=ResultGuard::default();
        managed.replace_matcher(std::sync::Arc::new(|v|v.windows(b"fixture secret phrase".len()).any(|s|s==b"fixture secret phrase")));
        assert!(OwnerRuleEditReview::prepare_global(&registry,one("fixture secret phrase"),&managed).is_err());
        assert!(!path.exists());
        let reviewed=OwnerRuleEditReview::prepare_global(&registry,one("fixture secret phrase"),&guard)?;
        assert!(reviewed.approve_global(true,&managed).is_err());assert!(!path.exists());
        let mut orphan=path.as_os_str().to_owned();orphan.push("-wal");
        fs::write(Path::new(&orphan),b"orphan recovery fixture")?;
        assert!(OwnerRuleEditReview::prepare_global(&registry,one("Ordinary rule"),&guard).is_err());
        assert!(!path.exists());
        fs::remove_file(Path::new(&orphan))?;
        fs::write(&path,b"foreign catalog")?;
        assert!(OwnerRuleEditReview::prepare_global(&registry,one("Ordinary rule"),&guard).is_err());
        assert_eq!(fs::read(path)?,b"foreign catalog");
        Ok(())
    }
}

#[cfg(test)]
mod physical_owner_rules_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    #[test]
    fn actual_global_owner_revocation_after_staged_row_preserves_previous_rules()->Result<()>{
        let dir=tempfile::tempdir()?;let registry=dir.path().join("agent-profiles.json");let guard=ResultGuard::default();
        OwnerRuleEditReview::prepare_global(&registry,vec!["Original".into()],&guard)?.approve_global(true,&guard)?;
        let held=OwnerRuleEditReview::prepare_global(&registry,vec!["New global".into()],&guard)?;
        let live=Arc::new(AtomicBool::new(true));let other=live.clone();
        let progress=CommitProgress{hook:Some(Box::new(move|phase|{if phase==CommitTestPhase::BeforeRowCommit{other.store(false,Ordering::Release);}Ok(())})),..Default::default()};
        let result=held.approve_global_checked(true,&guard,progress,&||live.load(Ordering::Acquire));
        assert!(matches!(result,Err(OwnerRuleEditFailure::BeforeCommit{cancelled:true,..})));
        let fresh=OwnerRuleEditReview::prepare_global(&registry,vec![],&guard)?;
        assert_eq!(fresh.expected_revision(),1);assert_eq!(fresh.current_rules(),&["Original".to_owned()]);
        Ok(())
    }
}
