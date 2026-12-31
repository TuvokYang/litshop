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
const SCHEMA:i64=1;
const MAX_REVISIONS:u64=128;
const MAX_BYTES:usize=512*1024;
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
        db.execute_batch(&format!("BEGIN IMMEDIATE; CREATE TABLE revision(revision INTEGER PRIMARY KEY,project_id TEXT NOT NULL,digest TEXT NOT NULL,document_sha256 TEXT NOT NULL,document BLOB NOT NULL); PRAGMA application_id={APP}; PRAGMA user_version={SCHEMA}; COMMIT;"))?;
    }else{ensure!(app==APP&&db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==SCHEMA,"Invalid prompt graph catalog")}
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
fn task<'a>(snapshot:&'a ScheduleSnapshot,id:Uuid)->Result<&'a StudyTask>{snapshot.tasks.iter().find(|t|t.id==id.to_string()&&t.status!=TaskStatus::Invalidated).context("Task contract unavailable")}
fn role_matches(binding:&StudyAgentBinding,c:&TaskContract,t:&StudyTask)->bool{
    !binding.retired&&binding.role==c.role&&binding.id==c.binding_id.to_string()&&binding.revision==c.binding_revision&&t.assigned_agent.as_ref().is_some_and(|a|a.profile_id==binding.profile_id&&a.binding.as_ref().is_some_and(|(id,rev)|id==&binding.id&&*rev==binding.revision))
}
fn check_project_store(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore)->Result<()>{ensure!(store.root()==project.root().join("schedule")&&canonical_uuid(&snapshot.id)&&snapshot.generation>0,"Prompt graph belongs to a different project schedule");Ok(())}
fn check_doc(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,doc:&GraphDocument,require_coordinator:bool)->Result<()>{
    check_project_store(project,snapshot,store)?;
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
    pub fn latest_revision(project:&StudyProject,snapshot:&StudySnapshot)->Result<u64>{
        project.try_with_reviewed_snapshot(snapshot,||Ok(match open(project,false)?{Some(db)=>{let rev=latest(&db,&snapshot.id)?.0;if rev>0{read(&db,&snapshot.id,rev)?;}db.verify()?;rev},None=>0}))
    }
    pub fn prepare(project:&StudyProject,snapshot:&StudySnapshot,store:&StudyStore,coordinator_binding_id:&str,contracts:Vec<TaskContract>,links:Vec<TaskLink>,result_guard:&ResultGuard)->Result<ReviewedPromptGraphConfig>{
        check_project_store(project,snapshot,store)?;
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
            if digest.as_ref()==Some(&review.digest){ensure!(current()&&same_file(),"Graph review revoked");tx.commit()?;db.verify()?;return Ok(PromptGraphRevision{revision:latest_revision,digest:review.digest,changed:false})}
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
            let db=open(project,false)?.context("Prompt graph catalog missing")?;latest(&db,&snapshot.id)?;let doc=read(&db,&snapshot.id,revision)?;
            ensure!(doc.scope.project_generation==snapshot.generation,"Prompt graph belongs to old project generation");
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
            let doc=read(&db,&snapshot.id,receipt.revision)?;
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
            let db=open(project,false)?.context("Prompt graph catalog missing")?;let doc=read(&db,&snapshot.id,receipt.revision)?;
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
            let db=open(project,false)?.context("Prompt graph catalog missing")?;latest(&db,&snapshot.id)?;let doc=read(&db,&snapshot.id,frozen.revision)?;
            ensure!(doc.scope.project_generation==snapshot.generation&&doc.semantic_digest()?==frozen.graph_digest,"Source graph changed");
            let src=doc.bind(frozen.revision,Uuid::parse_str(source_task)?)?;let target=doc.bind(frozen.revision,Uuid::parse_str(target_task)?)?;
            src.validate_task_config(a)?;target.validate_task_config(b)?;
            let role=agent.role.as_ref().context("Actual source role unavailable")?;
            ensure!(role.project_id==snapshot.id&&role.project_generation==snapshot.generation&&role.binding_id==src.contract.binding_id.to_string()&&role.binding_revision==src.contract.binding_revision&&role.role==src.contract.role&&src.durable_receipt()==Some(frozen),"Source role or frozen graph attempt changed");
            let route=doc.links.iter().find(|l|l.source_task==src.contract.task_id&&l.output_port==output_port&&l.target_task==target.contract.task_id&&l.input_slot==input_slot).context("No exact declared signal link")?;
            ensure!(b.dependencies.contains(&a.id),"Signal target dependency changed");
            let schema=src.contract.outputs.iter().find(|p|p.id==route.output_port).context("SignalPort missing")?.schema.clone();
            let target_receipt=target.durable_receipt().context("Missing target graph receipt")?;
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
    fn contract(store:&StudyStore,id:&str,b:&StudyAgentBinding)->Result<TaskContract>{let ts=store.snapshot()?;let t=task(&ts,Uuid::parse_str(id)?)?;Ok(TaskContract{task_id:Uuid::parse_str(id)?,task_revision:t.revision,role:b.role,binding_id:Uuid::parse_str(&b.id)?,binding_revision:b.revision,inputs:vec![],outputs:vec![],rules:Default::default()})}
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
        let receipt=seal.into_receipt();drop(store);let store=StudyStore::open(&control)?;assert_eq!(PromptGraphRegistry::latest_revision(&project,&snapshot)?,2);
        // Reopening after interruption cannot authorize an expired source
        // attempt; nevertheless immutable graph revisions remain readable.
        assert!(PromptGraphRegistry::authorize_signal(&project,&snapshot,&store,&source,&claim.run_id,"plan_ready",&target,"experiment_plan",&||true).is_err());
        let old=PromptGraphRegistry::load_task(&project,&snapshot,&store,1,&target,&guard)?;assert!(receipt.validate_target_config(old.durable_receipt().unwrap()).is_ok());
        let db=Connection::open(project.root().join(DB))?;db.execute("UPDATE revision SET document=x'00' WHERE revision=2",[])?;drop(db);
        assert!(PromptGraphRegistry::latest_revision(&project,&snapshot).is_err());assert!(prepare(&store,true).is_err());
        assert!(PromptGraphRegistry::load_task(&project,&snapshot,&store,1,&target,&guard).is_ok());Ok(())
    }
}
