//! Static configuration revisions live in a separate private project catalog.
//! This is not the task/event journal. Signal routes point into the existing
//! Handoff journal; no message is transmitted or replayed by this module.
use super::*;
use crate::{study_project::{StudyProject,StudySnapshot,StudyAgentBinding},study_scheduler::{StudyStore,StudySnapshot as ScheduleSnapshot,StudyTask,TaskStatus,AttemptAgentReceipt,HandoffEndpoint,HandoffKind,HandoffSubmission,VerificationFindingOutcome}};
use litshop_plugins::execution_result_guard::ResultGuard;
use rusqlite::{params,Connection,OpenFlags,OptionalExtension,TransactionBehavior};
use std::{fs,path::{Path,PathBuf},time::Duration};
const DB:&str="prompt-graphs.sqlite3";
const APP:i64=0x4c505247;
const SCHEMA:i64=2;
const LEGACY_SCHEMA:i64=1;
const MAX_REVISIONS:u64=128;
const MAX_BYTES:usize=512*1024;
/// Portable canonical graph history is bounded independently of large workspace files.
pub const MAX_PORTABLE_PROMPT_GRAPH_BYTES:usize=64*1024*1024;
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn digest_valid(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
/// Structural identity, not a progress revision. Runtime status/checklist,
/// counters, outputs, attempts and authored user input are not configuration.
pub(crate) fn task_config_digest(task:&StudyTask)->Result<String>{
    Ok(sha(&serde_json::to_vec(&(&task.id,&task.dependencies,&task.parent_id,&task.assigned_agent,&task.prompt_config))?))
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptGraphAttemptReceipt{pub revision:u64,pub graph_digest:String,pub task_config_digest:String}
impl PromptGraphAttemptReceipt{pub(crate) fn validate(&self)->Result<()>{ensure!(self.revision>0&&self.revision<=MAX_REVISIONS&&digest_valid(&self.graph_digest)&&digest_valid(&self.task_config_digest),"Invalid prompt graph attempt receipt");Ok(())}}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct PromptGraphRevision{pub revision:u64,pub digest:String,pub changed:bool}
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct GraphDocument{version:u16,scope:PromptGraphScope,contracts:BTreeMap<Uuid,TaskContract>,links:Vec<TaskLink>,fingerprints:BTreeMap<Uuid,String>}
impl GraphDocument{
    fn semantic_digest(&self)->Result<String>{
        // Audit preserves the observed journal revisions; configuration
        // identity normalizes those progress counters. New revision only
        // when a role/port/rules/topology/structural binding changes.
        let mut scope=self.scope;scope.schedule_revision=1;
        let mut contracts=self.contracts.clone();for c in contracts.values_mut(){c.task_revision=1;}
        Ok(sha(&serde_json::to_vec(&(self.version,scope,contracts,&self.links,&self.fingerprints))?))
    }
    fn validate(&self)->Result<FrozenPromptGraph>{
        ensure!(self.version==1&&self.contracts.len()==self.fingerprints.len()&&self.contracts.keys().all(|id|self.fingerprints.get(id).is_some_and(|s|digest_valid(s))),"Invalid persisted graph identity");
        let graph=FrozenPromptGraph::freeze(self.scope,self.contracts.values().cloned().collect(),self.links.clone(),true,&|s|*s==self.scope,&|_,c|self.contracts.get(&c.task_id)==Some(c),&|_,x,y|self.links.iter().any(|l|l.source_task==x&&l.target_task==y))?;
        ensure!(graph.links==self.links,"Noncanonical graph link ordering");Ok(graph)
    }
    fn bind(&self,revision:u64,task_id:Uuid)->Result<FrozenTaskBinding>{
        let mut binding=self.validate()?.for_task(task_id)?;
        let receipt=PromptGraphAttemptReceipt{revision,graph_digest:self.semantic_digest()?,task_config_digest:self.fingerprints.get(&task_id).context("Missing graph task identity")?.clone()};receipt.validate()?;
        binding.digest=receipt.graph_digest.clone();binding.durable=Some(receipt);Ok(binding)
    }
}
/// Immutable preflight shown to owner before saving. No registry write during
/// prepare; compare-and-swap and structural revalidation occur at Apply.
pub struct ReviewedPromptGraphConfig{root:PathBuf,document:GraphDocument,expected_revision:u64,digest:String}
impl ReviewedPromptGraphConfig{
    pub fn expected_revision(&self)->u64{self.expected_revision}
    pub fn digest(&self)->&str{&self.digest}
    pub fn contract_count(&self)->usize{self.document.contracts.len()}
    pub fn scope(&self)->PromptGraphScope{self.document.scope}
    pub fn contracts(&self)->impl Iterator<Item=&TaskContract>{self.document.contracts.values()}
    pub fn task_preview(&self,id:Uuid)->Result<String>{self.document.validate()?.for_task(id)?.prompt_fragment()}
    pub fn links(&self)->&[TaskLink]{&self.document.links}
}
fn checked_path(project:&StudyProject)->Result<PathBuf>{
    let p=project.root().join(DB);
    for suffix in ["","-journal","-wal","-shm"]{let mut name=p.as_os_str().to_owned();name.push(suffix);crate::agent_chat_catalog::regular(Path::new(&name))?;}
    Ok(p)
}
struct CheckedGraphDb{db:Connection,path:PathBuf,identity:(u64,u64)}
impl std::ops::Deref for CheckedGraphDb{type Target=Connection;fn deref(&self)->&Connection{&self.db}}
impl std::ops::DerefMut for CheckedGraphDb{fn deref_mut(&mut self)->&mut Connection{&mut self.db}}
impl CheckedGraphDb{fn verify(&self)->Result<()>{ensure!(crate::study_scheduler::path_identity(&self.path)?==self.identity,"Prompt graph catalog physical identity changed");Ok(())}}
fn open(project:&StudyProject,writable:bool)->Result<Option<CheckedGraphDb>>{
    let path=checked_path(project)?;
    if !path.try_exists()?{
        if !writable{return Ok(None)}
        let mut options=fs::OpenOptions::new();options.write(true).create_new(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        match options.open(&path){Ok(f)=>f.sync_all()?,Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(e.into())}
    }
    let identity=crate::study_scheduler::path_identity(&path)?;
    let flags=if writable{OpenFlags::SQLITE_OPEN_READ_WRITE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    let db=Connection::open_with_flags(&path,flags|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_millis(350))?;db.pragma_update(None,"trusted_schema","OFF")?;
    if writable{db.pragma_update(None,"synchronous","FULL")?;}
    let app:i64=db.pragma_query_value(None,"application_id",|r|r.get(0))?;
    if app==0&&writable{
        ensure!(db.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0))?==0,"Foreign prompt graph catalog");
        db.execute_batch(&format!("BEGIN IMMEDIATE; CREATE TABLE revision(revision INTEGER PRIMARY KEY,project_id TEXT NOT NULL,digest TEXT NOT NULL,document_sha256 TEXT NOT NULL,document BLOB NOT NULL, imported_unresolved INTEGER NOT NULL DEFAULT 0 CHECK(imported_unresolved IN (0,1))); PRAGMA application_id={APP}; PRAGMA user_version={SCHEMA}; COMMIT;"))?;
    }else{
        let version=db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?;
        ensure!(app==APP&&matches!(version,LEGACY_SCHEMA|SCHEMA),"Invalid prompt graph catalog");
        if writable&&version==LEGACY_SCHEMA{
            // Version 1 remains readable; writable migration is local and
            // atomic. Older runtimes refuse v2 rather than silently treating
            // an imported unresolved revision as an admitted local graph.
            db.execute_batch("BEGIN IMMEDIATE;")?;
            let current=db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?;
            if current==LEGACY_SCHEMA{db.execute_batch(&format!("ALTER TABLE revision ADD COLUMN imported_unresolved INTEGER NOT NULL DEFAULT 0 CHECK(imported_unresolved IN (0,1)); PRAGMA user_version={SCHEMA};"))?;}
            else{ensure!(current==SCHEMA,"Graph catalog version changed");}
            db.execute_batch("COMMIT;")?;
        }
    }
    checked_path(project)?;let db=CheckedGraphDb{db,path,identity};db.verify()?;Ok(Some(db))
}
fn latest(db:&Connection,project_id:&str)->Result<(u64,Option<String>)>{
    let foreign:i64=db.query_row("SELECT count(*) FROM revision WHERE project_id<>?1",[project_id],|r|r.get(0))?;ensure!(foreign==0,"Prompt graph catalog project mismatch");
    let newest=db.query_row("SELECT revision,digest FROM revision ORDER BY revision DESC LIMIT 1",[],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,String>(1)?))).optional()?;
    match newest{None=>Ok((0,None)),Some((rev,digest))=>{let count:u64=db.query_row("SELECT count(*) FROM revision",[],|r|r.get(0))?;ensure!(rev==count&&rev<=MAX_REVISIONS&&digest_valid(&digest),"Prompt graph catalog revision gap");Ok((rev,Some(digest)))}}
}
fn read(db:&Connection,project_id:&str,revision:u64)->Result<GraphDocument>{
    ensure!(revision>0&&revision<=MAX_REVISIONS,"Invalid graph revision");
    let (id,digest,checksum,length):(String,String,String,u64)=db.query_row("SELECT project_id,digest,document_sha256,length(document) FROM revision WHERE revision=?1",[revision],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    ensure!(id==project_id&&digest_valid(&digest)&&digest_valid(&checksum)&&length>0&&length<=MAX_BYTES as u64,"Invalid graph revision descriptor");
    let bytes:Vec<u8>=db.query_row("SELECT document FROM revision WHERE revision=?1 AND document_sha256=?2",params![revision,checksum],|r|r.get(0))?;
    ensure!(bytes.len()==length as usize&&sha(&bytes)==checksum,"Prompt graph revision data changed");
    let doc:GraphDocument=serde_json::from_slice(&bytes)?;
    ensure!(doc.scope.project_id.to_string()==project_id&&doc.semantic_digest()?==digest&&serde_json::to_vec(&doc)?==bytes,"Prompt graph revision integrity failed");doc.validate()?;Ok(doc)
}
fn unresolved(db:&Connection,revision:u64)->Result<bool>{
    let version:i64=db.pragma_query_value(None,"user_version",|r|r.get(0))?;
    if version==LEGACY_SCHEMA{return Ok(false)}
    ensure!(version==SCHEMA,"Unsupported prompt graph catalog version");
    let state:i64=db.query_row("SELECT imported_unresolved FROM revision WHERE revision=?1",[revision],|r|r.get(0))?;
    ensure!(matches!(state,0|1),"Invalid graph admission state");Ok(state==1)
}
fn read_admitted(db:&Connection,project_id:&str,revision:u64)->Result<GraphDocument>{
    let document=read(db,project_id,revision)?;
    ensure!(!unresolved(db,revision)?,"Imported prompt graph requires explicit local role rebinding and a new reviewed revision");
    Ok(document)
}

/// Typed portable history, never a ready-to-run registry or a role/profile
/// authorization. Task and binding UUIDs and semantic digests remain exact;
/// device registry paths, executable configuration and secrets are absent.
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableRevision{revision:u64,digest:String,document_sha256:String,document:GraphDocument}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableDocument{version:u16,project_id:String,project_generation:u64,revisions:Vec<PortableRevision>}
pub struct PortablePromptGraphs{document:PortableDocument}
impl PortablePromptGraphs{
    pub fn project_id(&self)->&str{&self.document.project_id}
    pub fn project_generation(&self)->u64{self.document.project_generation}
    pub fn revision_count(&self)->usize{self.document.revisions.len()}
    pub fn revision(&self,revision:u64)->Option<PortablePromptGraphRevision>{self.document.revisions.iter().find(|r|r.revision==revision).map(|r|PortablePromptGraphRevision::from_row(r,true))}
}
/// Owner-only readback for an explicit rebind review. No FrozenTaskBinding
/// is returned, and these UUIDs alone cannot authorize an actual launch.
pub struct PortablePromptGraphRevision{
    pub revision:u64,pub digest:String,pub scope:PromptGraphScope,
    pub contracts:Vec<TaskContract>,pub links:Vec<TaskLink>,pub requires_role_rebind:bool,
}
impl PortablePromptGraphRevision{fn from_row(r:&PortableRevision,unresolved:bool)->Self{Self{revision:r.revision,digest:r.digest.clone(),scope:r.document.scope,contracts:r.document.contracts.values().cloned().collect(),links:r.document.links.clone(),requires_role_rebind:unresolved}}}
pub(crate) fn portable_text_has_local_path(rule:&str)->bool{
    let lower=rule.to_ascii_lowercase();
    if ["file:","~/","~\\","$home","${home}","$userprofile","${userprofile}","%userprofile%","%appdata%","%localappdata%","\\\\?\\","\\\\.\\","http://localhost","https://localhost","http://127.0.0.1","https://127.0.0.1","http://[::1]","https://[::1]"].iter().any(|v|lower.contains(v)){return true}
    let b=rule.as_bytes();let boundary=|i:usize|i==0||rule.get(..i).and_then(|v|v.chars().next_back()).is_some_and(|c|c.is_whitespace()||matches!(c,'"'|'\''|'`'|'('|'['|'{'|'<'|'='|','|';'|':'|'。'|'，'|'：'|'；'|'（'|'【'|'“'|'‘'|'《'));
    let previous_non_ascii=|i:usize|rule.get(..i).and_then(|v|v.chars().next_back()).is_some_and(|c|!c.is_ascii());
    let unc_segment=|c:u8|c.is_ascii_alphanumeric()||matches!(c,b'.'|b'_'|b'-')||c>=128;
    for i in 0..b.len(){
        if (boundary(i)||previous_non_ascii(i))&&b[i].is_ascii_alphabetic()&&b.get(i+1)==Some(&b':')&&b.get(i+2).is_some_and(|v|matches!(*v,b'/'|b'\\')){return true}
        if b[i]==b'/'{
            let known_local=previous_non_ascii(i)&&lower.get(i..).is_some_and(|suffix|["/home/","/users/","/workspace/","/root/","/tmp/","/private/","/volumes/","/mnt/","/var/","/etc/","/usr/","/opt/"].iter().any(|p|suffix.starts_with(p)));
            if known_local{return true}
            if boundary(i){
                // A division slash, public URL or normal HTML closing tag
                // is not itself an absolute device pathname. Keep exact
                // Math/LaTeX/HTML transcript bytes instead of blanket refusal.
                let http=lower.get(..i).is_some_and(|prefix|prefix.ends_with("http:")||prefix.ends_with("https:"))&&b.get(i+1)==Some(&b'/');
                let isolated=b.get(i+1).is_none_or(|v|v.is_ascii_whitespace()||matches!(*v,b')'|b']'|b'}'|b','|b';'));
                let closing_tag=i>0&&b[i-1]==b'<'&&b.get(i+1).is_some_and(u8::is_ascii_alphabetic)&&b[i+1..].iter().position(|v|*v==b'>').is_some_and(|end|b[i+1..i+1+end].iter().all(|v|v.is_ascii_alphanumeric()||matches!(*v,b':'|b'-'|b'_'|b' ')));
                if !http&&!isolated&&!closing_tag{return true}
            }
        }
        if b[i]==b'\\'&&(boundary(i)||previous_non_ascii(i)){
            // UNC must name a server/share or a Windows device prefix;
            // LaTeX backslash commands and a plain line break do not.
            if b.get(i+1)==Some(&b'\\'){
                let server=&b[i+2..];let n=server.iter().take_while(|c|unc_segment(**c)).count();
                if n>0&&server.get(n).is_some_and(|v|matches!(*v,b'/'|b'\\'))&&server.get(n+1).is_some_and(|v|unc_segment(*v)){return true}
            }
            let local=lower.get(i..).is_some_and(|suffix|["\\users\\","\\windows\\","\\programdata\\","\\program files\\","\\appdata\\","\\temp\\","\\workspace\\"].iter().any(|p|suffix.starts_with(p)));
            if local{return true}
        }
    }
    false
}
fn portable_row_guard(row:&PortableRevision,project_id:&str,generation:u64,result_guard:&ResultGuard)->Result<()> {
    let document=&row.document;let bytes=serde_json::to_vec(document)?;
    ensure!(row.revision>0&&row.revision<=MAX_REVISIONS&&document.scope.project_id.to_string()==project_id&&document.scope.project_generation>0&&document.scope.project_generation<=generation&&bytes.len()<=MAX_BYTES&&digest_valid(&row.digest)&&digest_valid(&row.document_sha256)&&document.semantic_digest()?==row.digest&&sha(&bytes)==row.document_sha256,"Portable prompt graph revision integrity failed");
    document.validate()?;
    for contract in document.contracts.values(){
        ensure!(contract.role.is_delegatable(),"Unsupported portable task role");
        for rule in contract.rules.global.iter().chain(&contract.rules.research).chain(&contract.rules.task).chain(&contract.coordinator_rules).chain(contract.role_prompt_override.iter()){
            ensure!(!portable_text_has_local_path(rule),"Prompt graph rule contains a device-local locator; revise it to a workspace-relative rule before export");
        }
    }
    // Refuse instead of redact/change semantic digests. Uses caller's live
    // secret matcher + baseline checks; no raw unsafe text in the error.
    result_guard.check_json(&serde_json::to_value(document)?)?;Ok(())
}
fn validate_portable_document(d:&PortableDocument,project_id:&str,generation:u64,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<()>{
    ensure!(guard()&&d.version==1&&canonical_uuid(project_id)&&d.project_id==project_id&&d.project_generation==generation&&generation>0&&!d.revisions.is_empty()&&d.revisions.len()<=MAX_REVISIONS as usize,"Portable prompt graph project or format mismatch");
    for (i,r) in d.revisions.iter().enumerate(){ensure!(guard()&&r.revision==i as u64+1,"Portable graph revision gap or cancellation");portable_row_guard(r,project_id,generation,result_guard)?;}
    ensure!(guard(),"Portable graph review changed");Ok(())
}
fn portable_row(revision:u64,document:GraphDocument)->Result<PortableRevision>{
    let digest=document.semantic_digest()?;let document_sha256=sha(&serde_json::to_vec(&document)?);Ok(PortableRevision{revision,digest,document_sha256,document})
}

fn task<'a>(snapshot:&'a ScheduleSnapshot,id:Uuid)->Result<&'a StudyTask>{snapshot.tasks.iter().find(|t|t.id==id.to_string()&&t.status!=TaskStatus::Invalidated).context("Task contract unavailable")}
fn role_matches(binding:&StudyAgentBinding,c:&TaskContract,t:&StudyTask)->bool{
    !binding.retired&&binding.role==c.role&&binding.id==c.binding_id.to_string()&&binding.revision==c.binding_revision&&t.assigned_agent.as_ref().is_some_and(|a|a.profile_id==binding.profile_id&&a.binding.as_ref().is_some_and(|(id,rev)|id==&binding.id&&*rev==binding.revision))
}
fn check_project_store(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore)->Result<()>{ensure!(store.root()==project.root().join("schedule")&&canonical_uuid(&snapshot.id)&&snapshot.generation>0,"Prompt graph belongs to a different project schedule");Ok(())}
fn check_doc(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,doc:&GraphDocument,require_coordinator:bool)->Result<()>{
    check_project_store(project,snapshot,store)?;
    ensure!(store.resident_task_id()?.is_none_or(|id|!doc.contracts.keys().any(|key|key.to_string()==id)),"Dedicated resident is not a graph participant");
    ensure!(doc.scope.project_id.to_string()==snapshot.id&&doc.scope.project_generation==snapshot.generation,"Prompt graph project generation changed");
    let routes=project.role_routing()?;let current=store.snapshot()?;
    if require_coordinator{let c=routes.find(snapshot,&doc.scope.coordinator_binding_id.to_string()).context("Coordinator binding unavailable")?;ensure!(c.role==StudyAgentRole::Coordinator&&!c.retired&&c.revision==doc.scope.coordinator_binding_revision,"Coordinator binding changed");}
    for c in doc.contracts.values(){let t=task(&current,c.task_id)?;let binding=routes.find(snapshot,&c.binding_id.to_string()).context("Registered task role unavailable")?;ensure!(role_matches(binding,c,t)&&doc.fingerprints.get(&c.task_id)==Some(&task_config_digest(t)?),"Task structural binding changed");}
    for l in &doc.links{ensure!(task(&current,l.target_task)?.dependencies.contains(&l.source_task.to_string()),"Graph dependency changed");}Ok(())
}
/// Host entry points: prepare a graph from the sole real scheduler, explicit
/// owner Apply via CAS, and load a specific immutable verified revision.
/// No graph is launched or modified by a tool call or progress event.
pub struct PromptGraphRegistry;
impl PromptGraphRegistry{
    /// Capture the immutable source graph history under an exact project
    /// snapshot and SQLite read transaction. Never copy the physical native
    /// SQLite file or its journal, and never mutate the exporting registry.
    pub fn export_portable(project:&StudyProject,snapshot:&StudySnapshot,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<Option<Vec<u8>>>{
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard(),"Portable prompt graph export cancelled");let Some(db)=open(project,false)?else{return Ok(None)};
            let tx=db.unchecked_transaction()?;let count=latest(&tx,&snapshot.id)?.0;
            if count==0{tx.commit()?;db.verify()?;return Ok(None)}
            let mut rows=Vec::with_capacity(count as usize);let mut total=0usize;
            for rev in 1..=count{ensure!(guard(),"Portable prompt graph export cancelled");let row=portable_row(rev,read(&tx,&snapshot.id,rev)?)?;portable_row_guard(&row,&snapshot.id,snapshot.generation,result_guard)?;total=total.checked_add(serde_json::to_vec(&row)?.len()+1).context("Portable graph size overflow")?;ensure!(total+4096<=MAX_PORTABLE_PROMPT_GRAPH_BYTES,"Portable graph history exceeds 64 MiB");rows.push(row);}
            let doc=PortableDocument{version:1,project_id:snapshot.id.clone(),project_generation:snapshot.generation,revisions:rows};
            let bytes=serde_json::to_vec(&doc)?;ensure!(bytes.len()<=MAX_PORTABLE_PROMPT_GRAPH_BYTES&&guard(),"Portable graph export exceeds bound or was cancelled");tx.commit()?;db.verify()?;Ok(Some(bytes))
        })
    }
    /// Decode bounded canonical bytes before the archive can publish anything.
    /// Archived old-generation revisions are valid evidence, but an archive
    /// claiming a different project/incarnation or tampered digest is refused.
    pub fn validate_portable(bytes:&[u8],project_id:&str,generation:u64,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<PortablePromptGraphs>{
        ensure!(!bytes.is_empty()&&bytes.len()<=MAX_PORTABLE_PROMPT_GRAPH_BYTES&&guard(),"Portable graph archive outside bounds");
        let document:PortableDocument=serde_json::from_slice(bytes).map_err(|_|anyhow::anyhow!("Invalid portable prompt graph representation"))?;
        validate_portable_document(&document,project_id,generation,result_guard,guard)?;
        ensure!(serde_json::to_vec(&document)?==bytes,"Noncanonical portable graph archive");Ok(PortablePromptGraphs{document})
    }
    /// Restore only into an empty registry (or repeat an exact previously
    /// imported operation). Every row is unresolved even if a matching role
    /// UUID exists on the destination device. The owner may review a new
    /// graph revision through normal prepare/commit, not mutate the old one.
    pub fn import_portable(project:&StudyProject,snapshot:&StudySnapshot,archive:&PortablePromptGraphs,approved:bool,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<usize>{
        ensure!(approved&&guard(),"Portable graph import requires exact archive review");
        validate_portable_document(&archive.document,&snapshot.id,snapshot.generation,result_guard,guard)?;
        project.try_with_reviewed_snapshot(snapshot,||{
            let mut db=open(project,true)?.context("Prompt graph import destination unavailable")?;
            let file=db.path.clone();let identity=db.identity;let same_file=||crate::study_scheduler::path_identity(&file).is_ok_and(|v|v==identity);
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;let count=latest(&tx,&snapshot.id)?.0;
            let rows=&archive.document.revisions;
            if count>0{
                ensure!(count==rows.len() as u64,"Destination graph history differs; no overwrite");
                for row in rows{ensure!(guard()&&unresolved(&tx,row.revision)?&&serde_json::to_vec(&read(&tx,&snapshot.id,row.revision)?)?==serde_json::to_vec(&row.document)?,"Destination graph history differs; no overwrite");}
            }else{
                for row in rows{ensure!(guard(),"Portable graph import cancelled");let bytes=serde_json::to_vec(&row.document)?;
                    tx.execute("INSERT INTO revision(revision,project_id,digest,document_sha256,document,imported_unresolved) VALUES(?1,?2,?3,?4,?5,1)",params![row.revision,snapshot.id,row.digest,row.document_sha256,bytes])?;
                }
            }
            // Repeat the live guard immediately before atomic commit; never
            // convert a previously validated archive into device authority.
            validate_portable_document(&archive.document,&snapshot.id,snapshot.generation,result_guard,guard)?;
            ensure!(guard()&&same_file(),"Portable graph import revoked");tx.commit()?;db.verify()?;Ok(rows.len())
        })
    }
    /// Review metadata for an exact historical revision, including whether
    /// this device requires explicit rebinding. This is not load_task().
    pub fn portable_revision(project:&StudyProject,snapshot:&StudySnapshot,revision:u64,result_guard:&ResultGuard)->Result<PortablePromptGraphRevision>{
        project.try_with_reviewed_snapshot(snapshot,||{let db=open(project,false)?.context("Prompt graph catalog missing")?;let row=portable_row(revision,read(&db,&snapshot.id,revision)?)?;
            result_guard.check_json(&serde_json::to_value(&row.document)?)?;let result=PortablePromptGraphRevision::from_row(&row,unresolved(&db,revision)?||row.document.scope.project_generation!=snapshot.generation);db.verify()?;Ok(result)})
    }
    pub fn latest_revision(project:&StudyProject,snapshot:&StudySnapshot)->Result<u64>{
        project.try_with_reviewed_snapshot(snapshot,||Ok(match open(project,false)?{Some(db)=>{let rev=latest(&db,&snapshot.id)?.0;if rev>0{read(&db,&snapshot.id,rev)?;}db.verify()?;rev},None=>0}))
    }
    pub fn prepare(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,coordinator_binding_id:&str,contracts:Vec<TaskContract>,links:Vec<TaskLink>,result_guard:&ResultGuard)->Result<ReviewedPromptGraphConfig>{
        check_project_store(project,snapshot,store)?;
        ensure!(store.resident_task_id()?.is_none_or(|id|!contracts.iter().any(|c|c.task_id.to_string()==id)),"Dedicated resident is not a graph participant");
        project.try_with_reviewed_snapshot(snapshot,||{
            let schedule=store.snapshot()?;let routes=project.role_routing()?;
            let coordinator=routes.find(snapshot,coordinator_binding_id).filter(|c|c.role==StudyAgentRole::Coordinator&&!c.retired).context("Current Coordinator binding required")?;
            let scope=PromptGraphScope{project_id:Uuid::parse_str(&snapshot.id)?,project_generation:snapshot.generation,schedule_revision:schedule.revision,coordinator_binding_id:Uuid::parse_str(&coordinator.id)?,coordinator_binding_revision:coordinator.revision};
            let graph=FrozenPromptGraph::freeze(scope,contracts,links,true,&|s|*s==scope,&|_,c|task(&schedule,c.task_id).is_ok_and(|t|t.revision==c.task_revision&&routes.find(snapshot,&c.binding_id.to_string()).is_some_and(|b|role_matches(b,c,t))),&|_,x,y|task(&schedule,y).is_ok_and(|t|t.dependencies.contains(&x.to_string())))?;
            let mut fingerprints=BTreeMap::new();for c in graph.contracts.values(){fingerprints.insert(c.task_id,task_config_digest(task(&schedule,c.task_id)?)?);}
            let doc=GraphDocument{version:1,scope,contracts:graph.contracts,links:graph.links,fingerprints};
            let digest=doc.semantic_digest()?;let payload=serde_json::to_value(&doc)?;result_guard.check_json(&payload)?;
            ensure!(serde_json::to_vec(&doc)?.len()<=MAX_BYTES,"Graph revision exceeds bound");
            let expected_revision=match open(project,false)?{Some(db)=>{let rev=latest(&db,&snapshot.id)?.0;if rev>0{read(&db,&snapshot.id,rev)?;}db.verify()?;rev},None=>0};
            Ok(ReviewedPromptGraphConfig{root:project.root().to_owned(),document:doc,expected_revision,digest})
        })
    }
    pub fn commit(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,review:ReviewedPromptGraphConfig,approved:bool,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<PromptGraphRevision>{
        ensure!(approved&&guard()&&review.root==project.root(),"Explicit graph configuration review required");
        project.try_with_reviewed_snapshot(snapshot,||{
            check_doc(project,snapshot,store,&review.document,true)?;
            let bytes=serde_json::to_vec(&review.document)?;let payload=serde_json::to_value(&review.document)?;
            let current=||guard()&&result_guard.check_json(&payload).is_ok()&&check_doc(project,snapshot,store,&review.document,true).is_ok();
            ensure!(current()&&bytes.len()<=MAX_BYTES&&review.document.semantic_digest()?==review.digest,"Graph review changed");
            let mut db=open(project,true)?.context("Graph catalog unavailable")?;
            let file=db.path.clone();let identity=db.identity;let same_file=||crate::study_scheduler::path_identity(&file).is_ok_and(|v|v==identity);
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (latest_revision,digest)=latest(&tx,&snapshot.id)?;
            if latest_revision>0{read(&tx,&snapshot.id,latest_revision)?;}
            ensure!(latest_revision==review.expected_revision,"Graph configuration changed; review again");
            if digest.as_ref()==Some(&review.digest)&&!unresolved(&tx,latest_revision)?{ensure!(current()&&same_file(),"Graph review revoked");tx.commit()?;db.verify()?;return Ok(PromptGraphRevision{revision:latest_revision,digest:review.digest,changed:false})}
            let next=latest_revision+1;ensure!(next<=MAX_REVISIONS,"Graph revision capacity reached");
            tx.execute("INSERT INTO revision(revision,project_id,digest,document_sha256,document) VALUES(?1,?2,?3,?4,?5)",params![next,snapshot.id,review.digest,sha(&bytes),bytes])?;
            ensure!(current()&&same_file(),"Graph review revoked");tx.commit()?;db.verify()?;
            Ok(PromptGraphRevision{revision:next,digest:review.digest,changed:true})
        })
    }
    /// Explicit pinned revision. Later progress never changes it; later
    /// configuration revisions are not automatically substituted. Caller
    /// still obtains the actual launch review and exact role/tool authority.
    pub fn load_task(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,revision:u64,task_id:&str,result_guard:&ResultGuard)->Result<FrozenTaskBinding>{
        check_project_store(project,snapshot,store)?;
        project.try_with_reviewed_snapshot(snapshot,||{
            let db=open(project,false)?.context("Prompt graph catalog missing")?;latest(&db,&snapshot.id)?;let doc=read_admitted(&db,&snapshot.id,revision)?;
            ensure!(doc.scope.project_generation==snapshot.generation,"Prompt graph belongs to old project generation");
            ensure!(store.resident_task_id()?.is_none_or(|id|!doc.contracts.keys().any(|key|key.to_string()==id)),"Graph contains a dedicated resident; explicit cleanup required");
            let binding=doc.bind(revision,Uuid::parse_str(task_id)?)?;
            let ct=store.snapshot()?;let t=task(&ct,binding.contract.task_id)?;binding.validate_task_config(t)?;
            let routes=project.role_routing()?;let role=routes.find(snapshot,&binding.contract.binding_id.to_string()).context("Registered graph role unavailable")?;
            ensure!(role_matches(role,&binding.contract,t),"Registered graph role changed");
            result_guard.check_bytes(binding.prompt_fragment()?.as_bytes())?;db.verify()?;Ok(binding)
        })
    }
    /// Recheck the selected immutable registry revision at final launch
    /// approval, without selecting a newer graph or reassembling rules.
    pub(crate) fn validate_frozen(project:&StudyProject,snapshot:&StudySnapshot,binding:&FrozenTaskBinding)->Result<()>{
        let receipt=binding.durable_receipt().context("Missing persisted graph receipt")?;
        project.try_with_reviewed_snapshot(snapshot,||{
            let db=open(project,false)?.context("Prompt graph catalog missing")?;latest(&db,&snapshot.id)?;
            let doc=read_admitted(&db,&snapshot.id,receipt.revision)?;
            ensure!(doc.scope.project_generation==snapshot.generation,"Prompt graph project generation changed");
            let persisted=doc.bind(receipt.revision,binding.contract.task_id)?;
            ensure!(persisted.durable_receipt()==Some(receipt)&&persisted.prompt_fragment()?==binding.prompt_fragment()?,"Frozen prompt graph document changed; review again");db.verify()?;Ok(())
        })
    }
    /// Derive every destination of the pinned named output from the real
    /// source attempt's immutable graph, not from a model supplied target
    /// list. No event is committed until the complete bounded batch is
    /// validated and consumed by the one Handoff journal transaction.
    pub fn authorize_signal_fanout(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,source_task:&str,source_attempt:&str,output_port:&str,guard:&dyn Fn()->bool)->Result<Vec<AuthorizedSignalRoute>>{
        ensure!(guard()&&canonical_uuid(source_attempt)&&port_id(output_port),"Invalid signal request");check_project_store(project,snapshot,store)?;
        let source=Uuid::parse_str(source_task)?;
        let links=project.try_with_reviewed_snapshot(snapshot,||{
            let board=store.dashboard()?;let t=board.timelines.get(source_task).context("Missing source attempt")?;
            ensure!(t.last_run.as_deref()==Some(source_attempt),"Source attempt changed");
            let receipt=t.last_agent.as_ref().and_then(|a|a.prompt_graph.as_ref()).context("Source attempt has no pinned graph")?;
            let db=open(project,false)?.context("Prompt graph catalog missing")?;let doc=read_admitted(&db,&snapshot.id,receipt.revision)?;
            ensure!(doc.scope.project_generation==snapshot.generation&&doc.semantic_digest()?==receipt.graph_digest,"Source graph changed");
            let links=doc.links.into_iter().filter(|l|l.source_task==source&&l.output_port==output_port).collect::<Vec<_>>();
            ensure!(!links.is_empty()&&links.len()<=8,"Signal fanout is unbound or exceeds batch limit");db.verify()?;Ok(links)
        })?;
        let routes=links.iter().map(|l|Self::authorize_signal(project,snapshot,store,source_task,source_attempt,output_port,&l.target_task.to_string(),&l.input_slot,guard)).collect::<Result<Vec<_>>>()?;
        ensure!(guard(),"Signal fanout revoked");Ok(routes)
    }
    /// Verify actual admitted source attempt and immutable exact route. The
    /// returned seal is not a permission, data delivery or event queue. It is
    /// consumed by the existing Handoff enqueue adapter.
    pub fn authorize_signal(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,source_task:&str,source_attempt:&str,output_port:&str,target_task:&str,input_slot:&str,guard:&dyn Fn()->bool)->Result<AuthorizedSignalRoute>{
        ensure!(guard()&&canonical_uuid(source_attempt)&&port_id(output_port)&&port_id(input_slot),"Invalid signal request");check_project_store(project,snapshot,store)?;
        project.try_with_reviewed_snapshot(snapshot,||{
            let board=store.dashboard()?;let a=task(&board.schedule,Uuid::parse_str(source_task)?)?;let b=task(&board.schedule,Uuid::parse_str(target_task)?)?;
            let timeline=board.timelines.get(source_task).context("Missing source attempt")?;
            ensure!(timeline.last_run.as_deref()==Some(source_attempt)&&matches!(a.status,TaskStatus::Running|TaskStatus::Succeeded|TaskStatus::Failed)&&matches!(b.status,TaskStatus::Pending|TaskStatus::Claimed|TaskStatus::Running),"Stale or unavailable signal endpoint");
            let agent=timeline.last_agent.as_ref().context("Source agent was not admitted")?;
            let frozen=agent.prompt_graph.as_ref().context("Source attempt did not pin a graph configuration")?;frozen.validate()?;
            let db=open(project,false)?.context("Prompt graph catalog missing")?;latest(&db,&snapshot.id)?;let doc=read_admitted(&db,&snapshot.id,frozen.revision)?;
            ensure!(doc.scope.project_generation==snapshot.generation&&doc.semantic_digest()?==frozen.graph_digest,"Source graph changed");
            let src=doc.bind(frozen.revision,Uuid::parse_str(source_task)?)?;let target=doc.bind(frozen.revision,Uuid::parse_str(target_task)?)?;
            src.validate_task_config(a)?;target.validate_task_config(b)?;
            let role=agent.role.as_ref().context("Actual source role unavailable")?;
            ensure!(role.project_id==snapshot.id&&role.project_generation==snapshot.generation&&role.binding_id==src.contract.binding_id.to_string()&&role.binding_revision==src.contract.binding_revision&&role.role==src.contract.role&&src.durable_receipt()==Some(frozen),"Source role or frozen graph attempt changed");
            let route=doc.links.iter().find(|l|l.source_task==src.contract.task_id&&l.output_port==output_port&&l.target_task==target.contract.task_id&&l.input_slot==input_slot).context("No exact declared signal link")?;
            ensure!(b.dependencies.contains(&a.id),"Signal target dependency changed");
            let schema=src.contract.outputs.iter().find(|p|p.id==route.output_port).context("SignalPort missing")?.schema.clone();
            let target_receipt=target.durable_receipt().context("Missing target graph receipt")?;
            // The source's immutable attempt does not acquire a new route
            // when a pending recipient is explicitly repinned. An unpinned
            // recipient can still review the exact old routed graph; an
            // already pinned recipient cannot, so do not create an orphan
            // handoff that would also prevent any subsequent repin.
            if store.task_graph_pin(target_task)?.as_ref().is_some_and(|pin|pin.project_id!=snapshot.id||pin.project_generation!=snapshot.generation||&pin.graph!=target_receipt){
                return Err(litshop_plugins::acp::native_research_denied());
            }
            let receipt=SignalRouteReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,graph_revision:frozen.revision,graph_digest:frozen.graph_digest.clone(),source_task:source_task.into(),source_attempt:source_attempt.into(),output_port:output_port.into(),schema,target_task:target_task.into(),input_slot:input_slot.into(),source_config_digest:frozen.task_config_digest.clone(),target_config_digest:target_receipt.task_config_digest.clone()};
            receipt.validate_source_agent(agent)?;
            if b.status==TaskStatus::Running{let actual=board.timelines.get(target_task).and_then(|t|t.last_agent.as_ref()).context("Target attempt not admitted")?;receipt.validate_target_agent(actual)?;}
            ensure!(guard(),"Signal request revoked");db.verify()?;Ok(AuthorizedSignalRoute{receipt})
        })
    }
}
/// Durable route provenance shared with Handoff. Does not contain owner
/// rules, private paths, actual payload bytes or tool permissions.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalRouteReceipt{
    pub project_id:String,pub project_generation:u64,pub graph_revision:u64,pub graph_digest:String,
    pub source_task:String,pub source_attempt:String,pub output_port:String,pub schema:SignalSchema,
    pub target_task:String,pub input_slot:String,pub source_config_digest:String,pub target_config_digest:String,
}
impl SignalRouteReceipt{
    fn source_receipt(&self)->PromptGraphAttemptReceipt{PromptGraphAttemptReceipt{revision:self.graph_revision,graph_digest:self.graph_digest.clone(),task_config_digest:self.source_config_digest.clone()}}
    fn target_receipt(&self)->PromptGraphAttemptReceipt{PromptGraphAttemptReceipt{revision:self.graph_revision,graph_digest:self.graph_digest.clone(),task_config_digest:self.target_config_digest.clone()}}
    fn validate(&self)->Result<()>{self.source_receipt().validate()?;self.target_receipt().validate()?;ensure!(canonical_uuid(&self.project_id)&&self.project_generation>0&&canonical_uuid(&self.source_task)&&canonical_uuid(&self.source_attempt)&&canonical_uuid(&self.target_task)&&self.source_task!=self.target_task&&port_id(&self.output_port)&&port_id(&self.input_slot)&&self.schema==SignalSchema::handoff(self.schema.kind),"Invalid or unsupported signal route schema");Ok(())}
    pub fn validate_submission(&self,project:&str,generation:u64,submission:&HandoffSubmission)->Result<()>{
        self.validate()?;
        let kind=match self.schema.kind{SignalKind::ExperimentPlan=>HandoffKind::ExperimentPlan,SignalKind::Result=>HandoffKind::Result,SignalKind::Verification|SignalKind::VerificationFailed|SignalKind::VerificationSupported|SignalKind::VerificationInconclusive=>HandoffKind::Verification,SignalKind::Note=>HandoffKind::Evidence};
        ensure!(self.project_id==project&&self.project_generation==generation&&submission.kind==kind&&matches!(&submission.source,HandoffEndpoint::Task{task_id,attempt_id:Some(attempt),..} if task_id==&self.source_task&&attempt==&self.source_attempt)&&matches!(&submission.target,HandoffEndpoint::Task{task_id,..} if task_id==&self.target_task),"Signal submission does not match exact port route");
        let required=match self.schema.kind{SignalKind::VerificationFailed=>Some(VerificationFindingOutcome::NotSupported),SignalKind::VerificationSupported=>Some(VerificationFindingOutcome::Supported),SignalKind::VerificationInconclusive=>Some(VerificationFindingOutcome::Inconclusive),_=>None};
        ensure!(required.is_none_or(|outcome|submission.verification.as_ref().is_some_and(|v|v.outcome==outcome)),"Verification finding does not match declared signal discriminator");Ok(())
    }
    pub fn validate_source_agent(&self,agent:&AttemptAgentReceipt)->Result<()>{self.validate()?;ensure!(agent.prompt_graph.as_ref()==Some(&self.source_receipt())&&agent.role.as_ref().is_some_and(|r|r.project_id==self.project_id&&r.project_generation==self.project_generation),"Source attempt graph receipt differs");Ok(())}
    pub fn validate_source_task(&self,task:&StudyTask)->Result<()>{self.validate()?;ensure!(task.id==self.source_task&&task_config_digest(task)?==self.source_config_digest,"Source task structural configuration changed");Ok(())}
    pub fn validate_target_task(&self,task:&StudyTask)->Result<()>{self.validate()?;ensure!(task.id==self.target_task&&task_config_digest(task)?==self.target_config_digest,"Target task structural configuration changed");Ok(())}
    pub fn validate_target_config(&self,receipt:&PromptGraphAttemptReceipt)->Result<()>{self.validate()?;ensure!(*receipt==self.target_receipt(),"Target reviewed graph configuration differs");Ok(())}
    pub fn validate_target_agent(&self,agent:&AttemptAgentReceipt)->Result<()>{self.validate()?;ensure!(agent.prompt_graph.as_ref()==Some(&self.target_receipt())&&agent.role.as_ref().is_some_and(|r|r.project_id==self.project_id&&r.project_generation==self.project_generation),"Target attempt graph receipt differs");Ok(())}
}
pub struct AuthorizedSignalRoute{receipt:SignalRouteReceipt}
impl AuthorizedSignalRoute{pub fn receipt(&self)->&SignalRouteReceipt{&self.receipt}pub(crate) fn into_receipt(self)->SignalRouteReceipt{self.receipt}}

#[cfg(test)]mod tests{
    use super::*;
    use crate::study_scheduler::{TaskSpec,TaskAgentChoice,AttemptRoleReceipt};
    fn spec(title:&str,deps:Vec<String>)->TaskSpec{TaskSpec{title:title.into(),prompt:"Synthetic assignment".into(),dependencies:deps,parent_id:None,prompt_config:None}}
    fn contract(store:&StudyStore,id:&str,b:&StudyAgentBinding)->Result<TaskContract>{let ts=store.snapshot()?;let t=task(&ts,Uuid::parse_str(id)?)?;Ok(TaskContract{task_id:Uuid::parse_str(id)?,task_revision:t.revision,role:b.role,binding_id:Uuid::parse_str(&b.id)?,binding_revision:b.revision,inputs:vec![],outputs:vec![],rules:Default::default(),coordinator_rules:vec![],role_prompt_override:None})}
    fn agent(project:&StudySnapshot,b:&StudyAgentBinding,receipt:PromptGraphAttemptReceipt)->AttemptAgentReceipt{AttemptAgentReceipt{profile_id:b.profile_id.clone(),profile_revision:1,profile_name:b.name.clone(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),role:Some(AttemptRoleReceipt{project_id:project.id.clone(),project_generation:project.generation,binding_id:b.id.clone(),binding_revision:b.revision,role:b.role,name:b.name.clone()}),prompt_graph:Some(receipt)}}
    #[test]
    fn verification_signal_discriminator_checks_actual_finding_not_port_name()->Result<()>{
        use crate::study_scheduler::{VerificationFinding,VerificationCategory};
        let project=Uuid::new_v4().to_string();let source=Uuid::new_v4().to_string();let target=Uuid::new_v4().to_string();let attempt=Uuid::new_v4().to_string();
        let mut route=SignalRouteReceipt{project_id:project.clone(),project_generation:1,graph_revision:1,graph_digest:"a".repeat(64),source_task:source.clone(),source_attempt:attempt.clone(),output_port:"verification_failed".into(),schema:SignalSchema::handoff(SignalKind::VerificationFailed),target_task:target.clone(),input_slot:"correction_input".into(),source_config_digest:"b".repeat(64),target_config_digest:"c".repeat(64)};
        let mut event=HandoffSubmission{idempotency_key:Uuid::new_v4().to_string(),source:HandoffEndpoint::Task{task_id:source,revision:2,attempt_id:Some(attempt)},target:HandoffEndpoint::Task{task_id:target,revision:3,attempt_id:None},kind:HandoffKind::Verification,summary:"Synthetic finding".into(),references:vec![],artifacts:vec![],remaining_todo_ids:vec![],verification:Some(VerificationFinding{category:VerificationCategory::CitationSupport,outcome:VerificationFindingOutcome::Supported,summary:"Synthetic finding".into(),reference_ids:vec![],artifact_paths:vec![]})};
        assert!(route.validate_submission(&project,1,&event).is_err());event.verification.as_mut().unwrap().outcome=VerificationFindingOutcome::NotSupported;route.validate_submission(&project,1,&event)?;
        route.schema=SignalSchema::handoff(SignalKind::VerificationSupported);assert!(route.validate_submission(&project,1,&event).is_err());
        route.schema=SignalSchema::handoff(SignalKind::VerificationInconclusive);assert!(route.validate_submission(&project,1,&event).is_err());event.verification.as_mut().unwrap().outcome=VerificationFindingOutcome::Inconclusive;route.validate_submission(&project,1,&event)?;
        route.schema=SignalSchema::handoff(SignalKind::Verification);route.validate_submission(&project,1,&event)?;Ok(())
    }
    #[test]
    fn durable_prompt_graph_revision_isolated_from_progress_and_signal_attempt_bound()->Result<()>{
        let temp=tempfile::tempdir()?;let lib=temp.path().join("library");fs::create_dir(&lib)?;
        let project=StudyProject::create(&temp.path().join("studies"),&lib,"Graph fixture","")?;let mut snapshot=project.snapshot()?;
        for (role,name,id) in [(StudyAgentRole::Coordinator,"Coordinator","coordinator"),(StudyAgentRole::Researcher,"Researcher","researcher"),(StudyAgentRole::Executor,"Executor","executor")]{snapshot=project.declare_agent(snapshot.generation,role,name,id,name)?;}
        let coordinator=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).unwrap();let researcher=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Researcher).unwrap();let executor=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Executor).unwrap();
        let control=project.root().join("schedule");fs::create_dir(&control)?;let mut store=StudyStore::create(&control,"Graph fixture","")?;
        let source=store.add_task(spec("Research",vec![]))?;let target=store.add_task(spec("Execute",vec![source.clone()]))?;
        for (id,b) in [(&source,researcher),(&target,executor)]{let revision=task(&store.snapshot()?,Uuid::parse_str(id)?)?.revision;store.assign_agent(id,revision,TaskAgentChoice{profile_id:b.profile_id.clone(),profile_revision:1,binding:Some((b.id.clone(),b.revision))})?;}
        let contracts=|s:&StudyStore,changed:bool|->Result<Vec<TaskContract>>{let mut a=contract(s,&source,researcher)?;let mut b=contract(s,&target,executor)?;let schema=SignalSchema::handoff(SignalKind::ExperimentPlan);a.outputs.push(SignalPort{id:"plan_ready".into(),schema:schema.clone()});b.inputs.push(TaskSlot{id:"experiment_plan".into(),schema});a.rules.task.push("research only".into());b.rules.task.push(if changed{"new executor rule"}else{"original executor rule"}.into());Ok(vec![a,b])};
        let links=vec![TaskLink{source_task:Uuid::parse_str(&source)?,output_port:"plan_ready".into(),target_task:Uuid::parse_str(&target)?,input_slot:"experiment_plan".into()}];
        let guard=ResultGuard::default();
        assert_eq!(PromptGraphRegistry::latest_revision(&project,&snapshot)?,0);assert!(!project.root().join(DB).exists());
        let prepare=|s:&StudyStore,changed|PromptGraphRegistry::prepare(&project,&snapshot,s,&coordinator.id,contracts(s,changed)?,links.clone(),&guard);
        let stale=prepare(&store,false)?;assert!(!project.root().join(DB).exists());assert!(PromptGraphRegistry::commit(&project,&snapshot,&store,prepare(&store,false)?,false,&guard,&||true).is_err());
        assert!(!project.root().join(DB).exists());
        let rev=PromptGraphRegistry::commit(&project,&snapshot,&store,prepare(&store,false)?,true,&guard,&||true)?;assert!(rev.changed&&rev.revision==1);
        assert!(PromptGraphRegistry::commit(&project,&snapshot,&store,stale,true,&guard,&||true).is_err());
        let binding=PromptGraphRegistry::load_task(&project,&snapshot,&store,1,&source,&guard)?;assert!(binding.prompt_fragment()?.contains("research only")&&!binding.prompt_fragment()?.contains("original executor rule"));
        let claim=store.claim_ready(1,&BTreeMap::from([(source.clone(),task(&store.snapshot()?,Uuid::parse_str(&source)?)?.revision)]))?.remove(0);
        store.mark_running_with_agent(&source,&claim.run_id,Some(agent(&snapshot,researcher,binding.durable_receipt().unwrap().clone())))?;
        let same=PromptGraphRegistry::commit(&project,&snapshot,&store,prepare(&store,false)?,true,&guard,&||true)?;assert!(!same.changed&&same.revision==1&&same.digest==rev.digest);
        let newer=PromptGraphRegistry::commit(&project,&snapshot,&store,prepare(&store,true)?,true,&guard,&||true)?;assert!(newer.changed&&newer.revision==2&&newer.digest!=rev.digest);
        let seal=PromptGraphRegistry::authorize_signal(&project,&snapshot,&store,&source,&claim.run_id,"plan_ready",&target,"experiment_plan",&||true)?;
        assert_eq!(seal.receipt().graph_revision,1);let all=PromptGraphRegistry::authorize_signal_fanout(&project,&snapshot,&store,&source,&claim.run_id,"plan_ready",&||true)?;assert_eq!(all.len(),1);assert_eq!(all[0].receipt(),seal.receipt());assert!(PromptGraphRegistry::authorize_signal(&project,&snapshot,&store,&source,&claim.run_id,"undeclared",&target,"experiment_plan",&||true).is_err());
        assert!(PromptGraphRegistry::authorize_signal(&project,&snapshot,&store,&source,&Uuid::new_v4().to_string(),"plan_ready",&target,"experiment_plan",&||true).is_err());
        let before=PromptGraphRegistry::load_task(&project,&snapshot,&store,1,&target,&guard)?;let after=PromptGraphRegistry::load_task(&project,&snapshot,&store,2,&target,&guard)?;
        assert!(before.prompt_fragment()?.contains("original executor rule")&&!before.prompt_fragment()?.contains("new executor rule"));
        assert!(after.prompt_fragment()?.contains("new executor rule"));
        assert!(seal.receipt().validate_target_config(before.durable_receipt().unwrap()).is_ok());assert!(seal.receipt().validate_target_config(after.durable_receipt().unwrap()).is_err());
        // Explicit saved pin matching the source is eligible, as was the
        // unpinned old target above. Repinning to graph2 before enqueue
        // refuses a stale source route without replacing the frozen graph.
        use crate::study_scheduler::GraphPinRequest;
        let request=|s:&StudyStore|->Result<GraphPinRequest>{Ok(GraphPinRequest{task_id:target.clone(),expected_task_revision:task(&s.snapshot()?,Uuid::parse_str(&target)?)?.revision})};
        let pins=store.review_graph_pins(&project,&snapshot,1,vec![request(&store)?],&guard,&||true)?;store.apply_graph_pins(&project,pins,true,&guard,&||true)?;
        assert_eq!(PromptGraphRegistry::authorize_signal(&project,&snapshot,&store,&source,&claim.run_id,"plan_ready",&target,"experiment_plan",&||true)?.receipt(),seal.receipt());
        let pins=store.review_graph_pins(&project,&snapshot,2,vec![request(&store)?],&guard,&||true)?;store.apply_graph_pins(&project,pins,true,&guard,&||true)?;
        let denied=PromptGraphRegistry::authorize_signal(&project,&snapshot,&store,&source,&claim.run_id,"plan_ready",&target,"experiment_plan",&||true).err().context("Stale saved target pin was accepted")?;
        assert!(litshop_plugins::acp::is_definite_precommit_denial(&denied));assert!(PromptGraphRegistry::authorize_signal_fanout(&project,&snapshot,&store,&source,&claim.run_id,"plan_ready",&||true).is_err());
        let receipt=seal.into_receipt();drop(store);let store=StudyStore::open(&control)?;assert_eq!(PromptGraphRegistry::latest_revision(&project,&snapshot)?,2);
        // Reopening after interruption cannot authorize an expired source
        // attempt; nevertheless immutable graph revisions remain readable.
        assert!(PromptGraphRegistry::authorize_signal(&project,&snapshot,&store,&source,&claim.run_id,"plan_ready",&target,"experiment_plan",&||true).is_err());
        let old=PromptGraphRegistry::load_task(&project,&snapshot,&store,1,&target,&guard)?;assert!(receipt.validate_target_config(old.durable_receipt().unwrap()).is_ok());
        let db=Connection::open(project.root().join(DB))?;db.execute("UPDATE revision SET document=x'00' WHERE revision=2",[])?;drop(db);
        assert!(PromptGraphRegistry::latest_revision(&project,&snapshot).is_err());assert!(prepare(&store,true).is_err());
        assert!(PromptGraphRegistry::load_task(&project,&snapshot,&store,1,&target,&guard).is_ok());Ok(())
    }
    #[test]
    fn portable_locator_guard_retains_math_html_latex_and_relative_paths(){
        for text in ["x / y","</p>","</section>",r"\frac{a}{b}",r"\alpha\beta",r"a \\ b","src/workspace/input.csv","https://example.org/users/paper"]{assert!(!portable_text_has_local_path(text),"ordinary portable text must remain intact");}
        for text in ["/home/owner/input",r"C:\Users\owner\private",r"\\server\share",r"\\?\C:\private",r"\Users\owner\file","file:///etc/passwd","使用/home/owner/data","从：/private/data","http://localhost:1234"]{assert!(portable_text_has_local_path(text),"recognized native locator must be denied");}
    }
    #[test]
    fn portable_graph_preserves_exact_revisions_but_requires_local_rebind()->Result<()>{
        let temp=tempfile::tempdir()?;let lib=temp.path().join("library");fs::create_dir(&lib)?;
        let source=StudyProject::create(&temp.path().join("source"),&lib,"Portable graph","")?;let mut snapshot=source.snapshot()?;
        for (role,name,id) in [(StudyAgentRole::Coordinator,"Coordinator","coordinator"),(StudyAgentRole::Researcher,"Researcher","researcher"),(StudyAgentRole::Executor,"Executor","executor")]{snapshot=source.declare_agent(snapshot.generation,role,name,id,name)?;}
        let coordinator=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).unwrap();let researcher=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Researcher).unwrap();let executor=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Executor).unwrap();
        let control=source.root().join("schedule");fs::create_dir(&control)?;let mut store=StudyStore::create(&control,"Portable graph","")?;
        let a=store.add_task(spec("Research",vec![]))?;let b=store.add_task(spec("Execute",vec![a.clone()]))?;
        for (id,binding) in [(&a,researcher),(&b,executor)]{let revision=task(&store.snapshot()?,Uuid::parse_str(id)?)?.revision;store.assign_agent(id,revision,TaskAgentChoice{profile_id:binding.profile_id.clone(),profile_revision:1,binding:Some((binding.id.clone(),binding.revision))})?;}
        let schema=SignalSchema::handoff(SignalKind::ExperimentPlan);let mut left=contract(&store,&a,researcher)?;let mut right=contract(&store,&b,executor)?;
        left.outputs.push(SignalPort{id:"plan_ready".into(),schema:schema.clone()});right.inputs.push(TaskSlot{id:"plan_input".into(),schema});left.rules.task.push("Review src/workspace/input.csv and DOI https://example.org/users/paper".into());left.rules.task.push(r"Render x / y, </p>, and \frac{a}{b} in the report; use \\ for a LaTeX line break".into());right.rules.task.push("Use src/python and retain results".into());
        let links=vec![TaskLink{source_task:left.task_id,output_port:"plan_ready".into(),target_task:right.task_id,input_slot:"plan_input".into()}];let guard=ResultGuard::default();
        assert!(PromptGraphRegistry::export_portable(&source,&snapshot,&guard,&||true)?.is_none());
        let review=PromptGraphRegistry::prepare(&source,&snapshot,&store,&coordinator.id,vec![left.clone(),right.clone()],links.clone(),&guard)?;let rev1=PromptGraphRegistry::commit(&source,&snapshot,&store,review,true,&guard,&||true)?;
        // Simulate legacy v1 on-disk layout, then verify read+CAS migration
        // preserves the original row and its exact semantic digest.
        let db=Connection::open(source.root().join(DB))?;db.execute_batch("ALTER TABLE revision DROP COLUMN imported_unresolved; PRAGMA user_version=1;")?;drop(db);
        assert_eq!(PromptGraphRegistry::load_task(&source,&snapshot,&store,1,&a,&guard)?.digest(),rev1.digest);
        right.rules.task.push("Second immutable rule revision".into());
        let review=PromptGraphRegistry::prepare(&source,&snapshot,&store,&coordinator.id,vec![left.clone(),right.clone()],links.clone(),&guard)?;let rev2=PromptGraphRegistry::commit(&source,&snapshot,&store,review,true,&guard,&||true)?;assert_eq!(rev2.revision,2);
        let bytes=PromptGraphRegistry::export_portable(&source,&snapshot,&guard,&||true)?.unwrap();
        assert!(PromptGraphRegistry::validate_portable(&bytes,&Uuid::new_v4().to_string(),snapshot.generation,&guard,&||true).is_err());
        assert!(PromptGraphRegistry::validate_portable(&bytes,&snapshot.id,snapshot.generation+1,&guard,&||true).is_err());
        let archive=PromptGraphRegistry::validate_portable(&bytes,&snapshot.id,snapshot.generation,&guard,&||true)?;
        assert_eq!(archive.revision_count(),2);assert_eq!(archive.revision(1).unwrap().digest,rev1.digest);assert_eq!(archive.revision(2).unwrap().digest,rev2.digest);assert!(!String::from_utf8_lossy(&bytes).contains(source.root().to_str().unwrap()));
        let mut tampered:PortableDocument=serde_json::from_slice(&bytes)?;tampered.revisions[0].digest="0".repeat(64);assert!(PromptGraphRegistry::validate_portable(&serde_json::to_vec(&tampered)?,&snapshot.id,snapshot.generation,&guard,&||true).is_err());
        for unsafe_rule in ["Use /home/private/data",r"Read C:\Users\owner\private",r"Read \\server\share","从：/private/data", "使用/home/private/data", "Read file:///etc/passwd", "Connect http://localhost:1234"]{
            let mut bad:PortableDocument=serde_json::from_slice(&bytes)?;let mut doc=bad.revisions[0].document.clone();doc.contracts.get_mut(&left.task_id).unwrap().rules.task.push(unsafe_rule.into());bad.revisions[0]=portable_row(1,doc)?;
            assert!(PromptGraphRegistry::validate_portable(&serde_json::to_vec(&bad)?,&snapshot.id,snapshot.generation,&guard,&||true).is_err());
        }
        for set_override in [false,true]{
            let mut bad:PortableDocument=serde_json::from_slice(&bytes)?;
            let mut doc=bad.revisions[0].document.clone();let c=doc.contracts.get_mut(&left.task_id).unwrap();
            if set_override{c.role_prompt_override=Some("Read /home/private/template".into());}
            else{c.coordinator_rules.push("Read /home/private/rule".into());}
            bad.revisions[0]=portable_row(1,doc)?;
            assert!(PromptGraphRegistry::validate_portable(&serde_json::to_vec(&bad)?,&snapshot.id,snapshot.generation,&guard,&||true).is_err());
        }
        assert!(PromptGraphRegistry::validate_portable(&bytes,&snapshot.id,snapshot.generation,&guard,&||false).is_err());
        // Exact project incarnation on another device/path. Preserve even
        // the historical role identifiers to prove matching IDs alone do
        // NOT let imported graphs pass load_task or the signal authority.
        let dest_root=temp.path().join("destination").join(&snapshot.id);fs::create_dir_all(dest_root.join("workspace/tmp"))?;fs::create_dir(dest_root.join("schedule"))?;
        fs::write(dest_root.join("study.json"),crate::study_project::archive_metadata(&snapshot)?)?;
        store.archive_sqlite(|input|{let mut out=fs::File::create_new(dest_root.join("schedule/study-scheduler.sqlite3"))?;std::io::copy(input,&mut out)?;out.sync_all()?;Ok(())})?;
        fs::File::create_new(dest_root.join("schedule/.study-scheduler.lock"))?.sync_all()?;
        let dest=StudyProject::archive_bind(&dest_root,&lib)?;let ds=dest.snapshot()?;let ds_store=StudyStore::open(&dest_root.join("schedule"))?;
        assert!(PromptGraphRegistry::import_portable(&dest,&ds,&archive,false,&guard,&||true).is_err());assert!(!dest_root.join(DB).exists());
        assert!(PromptGraphRegistry::import_portable(&dest,&ds,&archive,true,&guard,&||false).is_err());assert!(!dest_root.join(DB).exists());
        assert_eq!(PromptGraphRegistry::import_portable(&dest,&ds,&archive,true,&guard,&||true)?,2);assert_eq!(PromptGraphRegistry::import_portable(&dest,&ds,&archive,true,&guard,&||true)?,2);
        assert_eq!(PromptGraphRegistry::export_portable(&dest,&ds,&guard,&||true)?.unwrap(),bytes);
        let old=PromptGraphRegistry::portable_revision(&dest,&ds,2,&guard)?;assert!(old.requires_role_rebind);assert_eq!(old.digest,rev2.digest);assert_eq!(old.links.len(),1);
        assert!(PromptGraphRegistry::load_task(&dest,&ds,&ds_store,1,&a,&guard).is_err());assert!(PromptGraphRegistry::load_task(&dest,&ds,&ds_store,2,&b,&guard).is_err());
        let source_pin=PromptGraphRegistry::load_task(&source,&snapshot,&store,2,&b,&guard)?;assert!(PromptGraphRegistry::validate_frozen(&dest,&ds,&source_pin).is_err());
        // Existing prepare+commit is the explicit local owner rebind. Even
        // when all verified role IDs/configuration happen to match, append
        // a new local revision rather than flipping the historical receipt.
        let rer=PromptGraphRegistry::prepare(&dest,&ds,&ds_store,&coordinator.id,old.contracts,old.links,&guard)?;
        let rebound=PromptGraphRegistry::commit(&dest,&ds,&ds_store,rer,true,&guard,&||true)?;assert!(rebound.changed);assert_eq!(rebound.revision,3);assert_eq!(rebound.digest,rev2.digest);
        assert!(PromptGraphRegistry::load_task(&dest,&ds,&ds_store,2,&b,&guard).is_err());assert!(PromptGraphRegistry::load_task(&dest,&ds,&ds_store,3,&b,&guard)?.prompt_fragment()?.contains("Second immutable rule revision"));
        assert!(!PromptGraphRegistry::portable_revision(&dest,&ds,3,&guard)?.requires_role_rebind);
        assert!(PromptGraphRegistry::import_portable(&dest,&ds,&archive,true,&guard,&||true).is_err());assert_eq!(PromptGraphRegistry::latest_revision(&dest,&ds)?,3);
        assert_eq!(PromptGraphRegistry::latest_revision(&source,&snapshot)?,2);assert_eq!(PromptGraphRegistry::export_portable(&source,&snapshot,&guard,&||true)?.unwrap(),bytes);
        drop(store);drop(ds_store);
        let mut library=litshop_core::Library::open(&lib)?;
        let device=temp.path().join("empty-device");fs::create_dir(&device)?;
        let new_device=temp.path().join("new-device");fs::create_dir(&new_device)?;
        let package=temp.path().join("graph.research");
        let review=crate::research_archive::export_research_from_device(&library,&source,&package,&device,&||true,&mut |_|{})?;
        let mut z=zip::ZipArchive::new(fs::File::open(&package)?)?;
        let mut got=vec![];std::io::Read::read_to_end(&mut z.by_name("control/prompt-graphs.json")?,&mut got)?;assert_eq!(got,bytes);drop(z);
        let restored=crate::research_archive::restore_research_into_device(&mut library,&package,&temp.path().join("archive-destination"),&review.sha256,&new_device,&||true,&mut |_|{})?;
        let restored_snapshot=restored.snapshot()?;
        assert_eq!(PromptGraphRegistry::export_portable(&restored,&restored_snapshot,&guard,&||true)?.unwrap(),bytes);
        assert!(PromptGraphRegistry::portable_revision(&restored,&restored_snapshot,2,&guard)?.requires_role_rebind);
        let restored_store=StudyStore::open(&restored.root().join("schedule"))?;
        assert!(PromptGraphRegistry::load_task(&restored,&restored_snapshot,&restored_store,2,&b,&guard).is_err());
        Ok(())
    }

}

/// Explicit base-registered revision edits. The model can name project task
/// IDs and typed ports, not choose role/profile bindings or invent edges.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="snake_case",deny_unknown_fields)]
pub enum PromptGraphEdit{
    IncludeTask{task_id:String},RemoveTask{task_id:String},
    DeclareInput{task_id:String,slot_id:String,kind:SignalKind},
    DeclareOutput{task_id:String,port_id:String,kind:SignalKind},
    RemoveInput{task_id:String,slot_id:String},RemoveOutput{task_id:String,port_id:String},
    Link{source_task:String,output_port:String,target_task:String,input_slot:String},
    Unlink{source_task:String,output_port:String,target_task:String,input_slot:String},
    SetTaskRules{task_id:String,rules:Vec<String>},
    SetRolePromptOverride{task_id:String,text:Option<String>},
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptGraphEditRequest{
    pub base_revision:u64,pub edits:Vec<PromptGraphEdit>,
    /// Explicit pending tasks to select this new graph; no implicit all/latest.
    pub pin_task_ids:Vec<String>,
}
impl PromptGraphEditRequest{
    /// Only removal/unlink cleanup of legacy historical graph references is
    /// allowed. A final prepared/committed graph must exclude the resident.
    pub(crate) fn admits_resident_exclusion(&self,id:&str)->bool{
        !self.pin_task_ids.iter().any(|x|x==id)&&self.edits.iter().all(|e|match e{
            PromptGraphEdit::RemoveTask{..}|PromptGraphEdit::RemoveInput{..}|PromptGraphEdit::RemoveOutput{..}|PromptGraphEdit::Unlink{..}=>true,
            PromptGraphEdit::Link{source_task,target_task,..}=>source_task!=id&&target_task!=id,
            PromptGraphEdit::IncludeTask{task_id}|PromptGraphEdit::DeclareInput{task_id,..}|PromptGraphEdit::DeclareOutput{task_id,..}|PromptGraphEdit::SetTaskRules{task_id,..}|PromptGraphEdit::SetRolePromptOverride{task_id,..}=>task_id!=id,
        })
    }
    pub fn validate(&self)->Result<()>{
        ensure!(self.base_revision<=MAX_REVISIONS&&(1..=64).contains(&self.edits.len())&&self.pin_task_ids.len()<=32
            &&self.pin_task_ids.iter().all(|id|canonical_uuid(id))
            &&self.pin_task_ids.iter().collect::<BTreeSet<_>>().len()==self.pin_task_ids.len()
            &&serde_json::to_vec(self)?.len()<=64*1024,"Invalid or oversized graph edit proposal");
        for edit in &self.edits{
            let id=match edit{
                PromptGraphEdit::IncludeTask{task_id}|PromptGraphEdit::RemoveTask{task_id}=>task_id,
                PromptGraphEdit::DeclareInput{task_id,slot_id,..}|PromptGraphEdit::RemoveInput{task_id,slot_id}=>{
                    ensure!(port_id(slot_id),"Invalid input slot");task_id
                },
                PromptGraphEdit::DeclareOutput{task_id,port_id:port,..}|PromptGraphEdit::RemoveOutput{task_id,port_id:port}=>{
                    ensure!(port_id(port),"Invalid signal port");task_id
                },
                PromptGraphEdit::Link{source_task,output_port,target_task,input_slot}|PromptGraphEdit::Unlink{source_task,output_port,target_task,input_slot}=>{
                    ensure!(canonical_uuid(target_task)&&source_task!=target_task&&port_id(output_port)&&port_id(input_slot),"Invalid signal link");source_task
                },
                PromptGraphEdit::SetTaskRules{task_id,rules}=>{validate_rules(rules)?;task_id},
                PromptGraphEdit::SetRolePromptOverride{task_id,text}=>{
                    ensure!(text.as_ref().is_none_or(|v|safe_text(v,MAX_ROLE_OVERRIDE)),"Invalid role template override");task_id
                },
            };
            ensure!(canonical_uuid(id),"Invalid graph task identity");
        }
        Ok(())
    }
}
#[derive(Clone,Serialize)]
pub struct PromptGraphTaskSummary{
    pub task_id:String,pub role:StudyAgentRole,pub inputs:Vec<TaskSlot>,pub outputs:Vec<SignalPort>,pub task_rule_count:usize,pub coordinator_rule_count:usize,pub role_overridden:bool,
}
#[derive(Clone,Serialize)]
pub struct PromptGraphInspection{
    pub revision:u64,pub digest:String,pub project_id:String,pub project_generation:u64,
    pub tasks:Vec<PromptGraphTaskSummary>,pub links:Vec<TaskLink>,pub requires_role_rebind:bool,
}
impl PromptGraphRegistry{
    /// Explicit historic revision only; never resolves "latest" for the agent.
    /// Returns port layout and role but not owner rule bodies/profile IDs.
    pub fn inspect_revision(project:&StudyProject,snapshot:&StudySnapshot,revision:u64,result_guard:&ResultGuard)->Result<PromptGraphInspection>{
        ensure!(revision>0,"Explicit registered graph revision required");
        project.try_with_reviewed_snapshot(snapshot,||{
            let db=open(project,false)?.context("Prompt graph registry missing")?;
            let doc=read(&db,&snapshot.id,revision)?;let requires_role_rebind=unresolved(&db,revision)?||doc.scope.project_generation!=snapshot.generation;db.verify()?;
            ensure!(doc.scope.project_generation<=snapshot.generation,"Foreign graph generation");
            let view=PromptGraphInspection{revision,digest:doc.semantic_digest()?,project_id:snapshot.id.clone(),project_generation:doc.scope.project_generation,requires_role_rebind,
                tasks:doc.contracts.values().map(|c|PromptGraphTaskSummary{task_id:c.task_id.to_string(),role:c.role,inputs:c.inputs.clone(),outputs:c.outputs.clone(),task_rule_count:c.rules.task.len(),coordinator_rule_count:c.coordinator_rules.len(),role_overridden:c.role_prompt_override.is_some()}).collect(),links:doc.links};
            result_guard.check_json(&serde_json::to_value(&view)?)?;Ok(view)
        })
    }
    /// Reconstruct proposed graph from one explicit immutable base and typed
    /// edits, with current task identity/binding from the sole scheduler.
    /// No writes; owner Apply later commits the exact reviewed digest.
    pub fn prepare_edits(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,coordinator_binding_id:&str,request:&PromptGraphEditRequest,result_guard:&ResultGuard)->Result<ReviewedPromptGraphConfig>{
        request.validate()?;check_project_store(project,snapshot,store)?;
        ensure!(store.resident_task_id()?.is_none_or(|id|request.admits_resident_exclusion(&id)),"Dedicated resident cannot join or be configured as a task graph participant");
        result_guard.check_json(&serde_json::to_value(request)?)?;
        let (mut contracts,mut links,mut base_fingerprints)=project.try_with_reviewed_snapshot(snapshot,||{
            let db=open(project,false)?;
            let base=match db{Some(db)=>{let (latest,_)=latest(&db,&snapshot.id)?;
                ensure!(latest==request.base_revision,"Graph base revision changed; inspect and re-propose");
                let doc=if latest==0{None}else{let doc=read_admitted(&db,&snapshot.id,latest)?;ensure!(doc.scope.project_generation==snapshot.generation,"Historical graph generation requires explicit owner rebinding");Some(doc)};db.verify()?;doc},None=>{ensure!(request.base_revision==0,"Registered graph base missing");None}};
            Ok(base.map(|d|(d.contracts,d.links,d.fingerprints)).unwrap_or_default())
        })?;
        let original_task_rules=contracts.iter().map(|(id,c)|(*id,c.rules.task.clone())).collect::<BTreeMap<_,_>>();
        let owner_rules=contracts.values().next().map(|c|OwnerRuleLayers{global:c.rules.global.clone(),research:c.rules.research.clone(),task:vec![]}).unwrap_or_default();
        let board=store.snapshot()?;
        let routes=project.role_routing()?;
        let parse_task=|s:&str|Ok::<_,anyhow::Error>(Uuid::parse_str(s)?);
        for edit in &request.edits{
            match edit{
                PromptGraphEdit::IncludeTask{task_id}=>{
                    let id=parse_task(task_id)?;ensure!(!contracts.contains_key(&id),"Task already present");
                    let t=task(&board,id)?;
                    let (binding_id,binding_revision)=t.assigned_agent.as_ref().and_then(|a|a.binding.as_ref()).context("Task has no registered role assignment")?;
                    let role=routes.find(snapshot,binding_id).filter(|b|!b.retired&&b.revision==*binding_revision).context("Task role binding unavailable")?;
                    contracts.insert(id,TaskContract{task_id:id,task_revision:t.revision,role:role.role,binding_id:parse_task(binding_id)?,binding_revision:*binding_revision,inputs:vec![],outputs:vec![],rules:OwnerRuleLayers{task:original_task_rules.get(&id).cloned().unwrap_or_default(),..owner_rules.clone()},coordinator_rules:vec![],role_prompt_override:None});
                }
                PromptGraphEdit::RemoveTask{task_id}=>{
                    let id=parse_task(task_id)?;ensure!(!links.iter().any(|l|l.source_task==id||l.target_task==id),"Unlink connected ports before removing task");
                    ensure!(contracts.get(&id).is_some_and(|c|c.rules.task.is_empty()),"Task absent or contains owner-authored rules; explicit owner registry edit required");
                    contracts.remove(&id);base_fingerprints.remove(&id);
                }
                PromptGraphEdit::DeclareInput{task_id,slot_id,kind}=>{
                    let c=contracts.get_mut(&parse_task(task_id)?).context("Task absent")?;
                    ensure!(!c.inputs.iter().any(|p|p.id==*slot_id),"TaskSlot already declared");
                    c.inputs.push(TaskSlot{id:slot_id.clone(),schema:SignalSchema::handoff(*kind)});
                }
                PromptGraphEdit::DeclareOutput{task_id,port_id,kind}=>{
                    let c=contracts.get_mut(&parse_task(task_id)?).context("Task absent")?;
                    ensure!(!c.outputs.iter().any(|p|p.id==*port_id),"SignalPort already declared");
                    c.outputs.push(SignalPort{id:port_id.clone(),schema:SignalSchema::handoff(*kind)});
                }
                PromptGraphEdit::RemoveInput{task_id,slot_id}=>{
                    let id=parse_task(task_id)?;ensure!(!links.iter().any(|l|l.target_task==id&&l.input_slot==*slot_id),"Unlink TaskSlot before removing");
                    let c=contracts.get_mut(&id).context("Task absent")?;let old=c.inputs.len();c.inputs.retain(|p|p.id!=*slot_id);ensure!(old>c.inputs.len(),"TaskSlot absent");
                }
                PromptGraphEdit::RemoveOutput{task_id,port_id}=>{
                    let id=parse_task(task_id)?;ensure!(!links.iter().any(|l|l.source_task==id&&l.output_port==*port_id),"Unlink SignalPort before removing");
                    let c=contracts.get_mut(&id).context("Task absent")?;let old=c.outputs.len();c.outputs.retain(|p|p.id!=*port_id);ensure!(old>c.outputs.len(),"SignalPort absent");
                }
                PromptGraphEdit::Link{source_task,output_port,target_task,input_slot}|PromptGraphEdit::Unlink{source_task,output_port,target_task,input_slot}=>{
                    let link=TaskLink{source_task:parse_task(source_task)?,output_port:output_port.clone(),target_task:parse_task(target_task)?,input_slot:input_slot.clone()};
                    if matches!(edit,PromptGraphEdit::Link{..}){ensure!(!links.contains(&link),"Duplicate link");links.push(link);}
                    else{let old=links.len();links.retain(|l|l!=&link);ensure!(old>links.len(),"Link absent");}
                }
                PromptGraphEdit::SetTaskRules{task_id,rules}=>contracts.get_mut(&parse_task(task_id)?).context("Task absent")?.coordinator_rules=rules.clone(),
                PromptGraphEdit::SetRolePromptOverride{task_id,text}=>contracts.get_mut(&parse_task(task_id)?).context("Task absent")?.role_prompt_override=text.clone(),
            }
        }
        // Refresh only journal progress revisions (not structural config or
        // the assigned role). Exact current Pending targets selected by owner.
        for (id,c) in &mut contracts{let current=task(&board,*id)?;if let Some(old)=base_fingerprints.get(id){ensure!(&task_config_digest(current)?==old,"Task structural configuration changed; explicitly remove and include it again");}c.task_revision=current.revision;}
        for id in &request.pin_task_ids{let id=parse_task(id)?;ensure!(contracts.contains_key(&id)&&task(&board,id)?.status==TaskStatus::Pending,"Selected graph pin task is no longer Pending");}
        let reviewed=Self::prepare(project,snapshot,store,coordinator_binding_id,contracts.into_values().collect(),links,result_guard)?;
        ensure!(reviewed.expected_revision()==request.base_revision,"Graph base changed; re-propose");
        Ok(reviewed)
    }
}
