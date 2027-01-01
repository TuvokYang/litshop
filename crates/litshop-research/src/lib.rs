//! In-process native research tools. Public discovery requires separate reviewed network authority; no MCP, bearer or external process authority.
use anyhow::{anyhow, bail, ensure, Context, Result};
pub mod tool_runtime;
pub mod tool_registry;
pub mod lazy_capabilities;
pub mod lazy_transport;
pub mod independent_compaction_owner;
mod lazy_mcp_catalog;
pub mod study_project;
pub mod role_workspace_guidance;
pub mod prompt_framework;
pub mod owner_rule_policy;
pub mod recent_studies;
pub mod study_extensions;
pub mod study_ptc_compiler;
pub mod task_summary;
pub mod task_summary_provider;
pub mod reader_assistant_runtime;
pub mod environment_awareness;
pub mod workspace_resources;
pub mod toolchain_awareness;
pub mod reviewer_policy;
pub mod execution_security_alerts;
pub mod study_scheduler;
pub mod task_manual_session;
pub mod native_research_owner;
pub mod delegated_run_policy;
mod delegated_read_scope;
pub mod literature_verifier_port;
pub mod resident_associations;
pub mod reviewed_doi_source;
pub mod literature_verification_view;
pub mod research_evidence_view;
pub mod claim_assessment;
pub mod study_runner;
mod study_signal_runtime;
pub mod environment_sources;
pub mod python_environment;
mod missing_literature_context;
pub mod research_progress_service;
mod coordinator_history;
mod task_history;
pub mod task_projection_metadata;
mod task_usage;
pub mod study_tools;
pub mod study_todo_tools;
mod study_dependency_inspection;
pub mod study_reference_tools;
pub mod reference_reconciliation;
mod research_session;
pub mod lifecycle_tools;
pub mod lifecycle_archive;
pub mod public_search;
pub mod study_acquisition;
pub mod outbound_mcp;
pub mod browser_tools;
mod browser_identifiers;
pub use research_session::ResearchSessionLease;
pub mod study_workspace;
pub mod workspace_cleanup;
pub mod workspace_sync;
pub mod workspace_sync_service;
pub mod study_workspace_tools;
pub mod workspace_artifact;
pub mod artifact_preview;
pub mod research_result;
pub mod research_result_tools;
pub mod research_archive;
pub mod archive_collections;
pub mod literature_restore;
pub mod literature_identity;
pub mod research_result_service;
pub mod research_result_controller;
pub mod effective_work;
pub mod execution_availability;
pub mod execution_secrets;
use tool_runtime::{ToolId,ToolSelection,LiteratureInvocation};
mod scope;
pub use scope::{ResearchScopeRequest,MAX_RESEARCH_SCOPE_ITEMS,MAX_RESEARCH_SCOPE_COLLECTIONS};
use scope::{GrantedScope,EffectiveScope};
mod attachment_source;
mod evidence_search;
mod evidence_receipt;
mod evidence_quote;
mod evidence_note_write;
mod citation_tools;
mod child_tools;
use attachment_source::{AgentAttachmentIdentity,AgentAttachmentSelection,AgentAttachmentInfo,AgentAttachmentSnapshot,
    capture_attachment_info_guarded,capture_attachment_excerpt_guarded,revalidate_attachment_info_guarded,revalidate_attachment_excerpt_guarded};
use std::collections::BTreeSet;
use litshop_core::{Library, LibraryReader, UnitManifest, Metadata, AgentSourceLocator,AgentSourceSelection,AgentSourceSnapshot};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{path::{Path,PathBuf},fs::{self,File,OpenOptions},io::Write,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Instant,Duration,SystemTime,UNIX_EPOCH}};
const CAP:usize=1024*1024;
fn identity(path:&Path)->Result<(u64,u64)>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"invalid native research directory");
    #[cfg(unix)] { use std::os::unix::fs::MetadataExt; Ok((m.dev(),m.ino())) }
    #[cfg(windows)] {
        use std::os::windows::{fs::OpenOptionsExt,io::AsRawHandle};
        use windows_sys::Win32::{Foundation::HANDLE,Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION,GetFileInformationByHandle,FILE_FLAG_BACKUP_SEMANTICS,FILE_FLAG_OPEN_REPARSE_POINT,FILE_ATTRIBUTE_REPARSE_POINT}};
        let f=OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        ensure!(unsafe{GetFileInformationByHandle(f.as_raw_handle() as HANDLE,&mut info)}!=0&&info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT==0,"invalid native research directory identity");
        Ok((info.dwVolumeSerialNumber as u64,((info.nFileIndexHigh as u64)<<32)|info.nFileIndexLow as u64))
    }
    #[cfg(not(any(unix,windows)))] bail!("root identity unavailable")
}
struct Host {
    root:PathBuf, root_id:(u64,u64), units_id:(u64,u64), device_id:(u64,u64),
    audit:Mutex<File>, faulted:AtomicBool,
    handler:Box<dyn Fn(NativeWriteRequest)->Result<Value>+Send+Sync>,
    acquisition_writer:bool,
}
impl Host{
    fn current(&self)->Result<()>{
        ensure!(!self.faulted.load(Ordering::Acquire)&&identity(&self.root)?==self.root_id&&identity(&self.root.join("units"))?==self.units_id&&identity(&self.root.join("device"))?==self.device_id,"native research library changed");
        Ok(())
    }
    fn audit(&self,session:&str,tool:&str,outcome:&str)->Result<()>{
        self.current()?;
        let mut f=self.audit.lock().map_err(|_|anyhow!("audit unavailable"))?;
        let row=json!({"time":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),"session":session,"tool":tool,"outcome":outcome});
        let r=(||->Result<()>{serde_json::to_writer(&mut *f,&row)?;f.write_all(b"\n")?;f.sync_data()?;Ok(())})();
        if r.is_err(){self.faulted.store(true,Ordering::Release);}
        r
    }
}
#[derive(Clone)]
pub struct ResearchHost(Arc<Host>);
pub struct ResearchGrantReview{host:Arc<Host>,write:bool,label:String,scope:GrantedScope,selection:ToolSelection,defs:Vec<Value>,deadline:Instant}
impl ResearchGrantReview{
    pub fn scope(&self)->&'static str{self.scope.scope_name(self.write)}
    pub fn session_label(&self)->&str{&self.label}
    pub fn approved_ids(&self)->Option<&BTreeSet<String>>{self.scope.ids()}
    pub fn collection_keys(&self)->Option<&BTreeSet<String>>{self.scope.keys()}
    /// Full exact native consent data. Only render on the local launch review;
    /// do not include it as an authority-bearing prompt to an external agent.
    pub fn scope_details(&self)->Value{self.scope.details()}
    pub fn scope_description(&self)->String{self.scope_details().to_string()}
    pub fn tool_definitions(&self)->Vec<Value>{self.defs.clone()}
}
impl ResearchHost{
    /// Permanently invalidate this host and all previously issued native leases.
    /// A later explicit review requires a new host (e.g. after a library switch).
    pub fn revoke_all(&self) {
        self.0.faulted.store(true, Ordering::Release);
    }
    pub fn new(root:PathBuf,handler:impl Fn(ResearchWriteRequest)->Result<Value>+Send+Sync+'static)->Result<Self>{
        Self::new_inner(root,false,move|request|match request{
            NativeWriteRequest::Literature(r)=>handler(r),
            NativeWriteRequest::Acquisition(_)=>Err(litshop_plugins::acp::native_research_denied()),
        })
    }
    /// The application installs its one native owner writer. Older callers
    /// retain literature-only behavior; a model cannot select this host mode.
    pub fn new_with_native_writes(root:PathBuf,handler:impl Fn(NativeWriteRequest)->Result<Value>+Send+Sync+'static)->Result<Self>{
        Self::new_inner(root,true,handler)
    }
    fn new_inner(root:PathBuf,acquisition_writer:bool,handler:impl Fn(NativeWriteRequest)->Result<Value>+Send+Sync+'static)->Result<Self>{
        let root=LibraryReader::open(root)?.root().to_owned();
        let root_id=identity(&root)?;let units_id=identity(&root.join("units"))?;
        let device=root.join("device");
        if !device.exists(){match fs::create_dir(&device){Ok(())=>{},Err(e)if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}}
        let device_id=identity(&device)?;
        let path=device.join(format!("native-research-audit-{}.jsonl",uuid::Uuid::new_v4()));
        let mut opts=OpenOptions::new();opts.create_new(true).write(true);
        #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
        let file=opts.open(path)?;file.sync_all()?;
        #[cfg(unix)] {File::open(&device)?.sync_all()?;File::open(&root)?.sync_all()?;}
        Ok(Self(Arc::new(Host{root,root_id,units_id,device_id,audit:Mutex::new(file),faulted:AtomicBool::new(false),handler:Box::new(handler),acquisition_writer})))
    }
    pub fn can_commit_acquisition(&self)->bool{self.0.acquisition_writer&&!self.0.faulted.load(Ordering::Acquire)}
    /// Bridge an already reviewed move-only staged receipt into the existing
    /// owner writer; no agent-side library lock or arbitrary path.
    pub fn commit_acquisition(&self,request:study_acquisition::AcquisitionCommitRequest,observer:impl Fn(&Value)+Send+Sync+'static)->Result<Value>{
        ensure!(self.can_commit_acquisition(),"Acquisition writer unavailable");
        self.0.current()?;
        (self.0.handler)(NativeWriteRequest::Acquisition(NativeAcquisitionWrite{host:self.0.clone(),request,observer:Box::new(observer)}))
    }
    pub fn prepare(&self,write:bool,session_label:&str)->Result<ResearchGrantReview>{
        self.prepare_review(write,session_label,GrantedScope::Library,None)
    }
    pub fn prepare_scoped(&self,write:bool,session_label:&str,request:ResearchScopeRequest)->Result<ResearchGrantReview>{
        self.0.current()?;
        let reader=LibraryReader::open(&self.0.root)?;
        let scope=GrantedScope::prepare(&reader,request)?;
        self.prepare_review(write,session_label,scope,None)
    }
    /// Exact tool restriction for a reviewed native or XML session. A caller
    /// first intersects its profile/mode ceilings; this boundary rejects any
    /// empty, unknown, out-of-scope or write-only name instead of broadening it.
    pub fn prepare_restricted(&self,write:bool,session_label:&str,request:Option<ResearchScopeRequest>,names:&BTreeSet<String>)->Result<ResearchGrantReview>{
        self.0.current()?;
        let scope=match request{
            None=>GrantedScope::Library,
            Some(r)=>GrantedScope::prepare(&LibraryReader::open(&self.0.root)?,r)?,
        };
        self.prepare_review(write,session_label,scope,Some(names))
    }
    /// Project-linked literature is restricted to a reviewed active
    /// reference set. Neither whole-library creation nor an unrelated
    /// selected item is granted by project authority.
    pub fn prepare_project_intersection(&self,write:bool,session_label:&str,request:Option<ResearchScopeRequest>,project_ids:&BTreeSet<String>,names:&BTreeSet<String>)->Result<ResearchGrantReview>{
        self.0.current()?;
        let reader=LibraryReader::open(&self.0.root)?;
        let scope=GrantedScope::prepare_project_intersection(&reader,request,project_ids)?;
        self.prepare_review(write,session_label,scope,Some(names))
    }
    fn prepare_review(&self,write:bool,session_label:&str,scope:GrantedScope,names:Option<&BTreeSet<String>>)->Result<ResearchGrantReview>{
        self.0.current()?;ensure!(!session_label.trim().is_empty()&&session_label.len()<=128&&!session_label.chars().any(char::is_control),"invalid research session label");
        let selection=ToolSelection::prepare(write,scope.is_library(),names)?;
        let defs=selection.definitions();
        let write=selection.write();
        Ok(ResearchGrantReview{host:self.0.clone(),write,label:session_label.into(),scope,selection,defs,deadline:Instant::now()+Duration::from_secs(180)})
    }
    pub fn issue(&self,review:ResearchGrantReview,approved:bool)->Result<NativeResearchLease>{
        ensure!(approved&&Arc::ptr_eq(&self.0,&review.host)&&Instant::now()<review.deadline,"explicit current research approval required");
        self.0.current()?;
        review.scope.verify_review_current(&LibraryReader::open(&self.0.root)?)?;
        self.0.current()?;
        ensure!(Instant::now()<review.deadline,"research review expired preparing scope");
        let id=uuid::Uuid::new_v4().to_string();
        self.0.audit(&id,"consent",if review.write{"read_write"}else{"read_only"})?;
        let defs=review.defs;
        let names=review.selection.names();
        for name in &names{self.0.audit(&id,name,"consent_granted")?;}
        ensure!(Instant::now()<review.deadline,"research review expired recording exact tools");
        Ok(NativeResearchLease{authority:Arc::new(Authority{host:self.0.clone(),id,write:review.write,scope:review.scope,selection:review.selection,deadline:Instant::now()+Duration::from_secs(3600),live:Mutex::new(true),cancelled:AtomicBool::new(false)}),defs,names})
    }
}
struct Authority{host:Arc<Host>,id:String,write:bool,scope:GrantedScope,selection:ToolSelection,deadline:Instant,live:Mutex<bool>,cancelled:AtomicBool}
impl Authority{
    fn check(&self,live:bool)->Result<()>{ensure!(live&&!self.cancelled.load(Ordering::Acquire)&&Instant::now()<self.deadline,"research authorization expired");self.host.current()}
}
enum ReadWitness {
    Source(AgentSourceSnapshot),
    AttachmentInfo(String,AgentAttachmentInfo),
    AttachmentExcerpt(String,AgentAttachmentSnapshot),
    DeletedUnit(UnitManifest),
    EvidenceReceipt(evidence_receipt::EvidenceReceiptWitness),
    EvidenceQuote(evidence_quote::EvidenceQuoteWitness),
    PdfRegion(attachment_source::PdfRegionSnapshot),
}
pub struct NativeResearchLease{authority:Arc<Authority>,defs:Vec<Value>,names:Vec<String>}
struct DispatchLifetime(Arc<AtomicBool>);
impl Drop for DispatchLifetime{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
impl NativeResearchLease{
    pub fn tool_definitions(&self)->&[Value]{&self.defs}
    pub fn tool_names(&self)->&[String]{&self.names}
    pub fn is_live(&self)->bool{self.authority.live.lock().ok().is_some_and(|l|self.authority.check(*l).is_ok())}
    pub fn revoke(&self)->Result<()>{
        // Publish denial before waiting for any in-progress writer/audit lock.
        self.authority.cancelled.store(true,Ordering::Release);
        let mut l=self.authority.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;
        if *l{*l=false;self.authority.host.audit(&self.authority.id,"consent","revoked")?;}Ok(())
    }
    pub fn call_tool(&self,name:&str,args:&Value)->Result<Value>{
        self.call_tool_owned_guarded(name,args,Arc::new(||true))
    }
    pub(crate) fn call_tool_owned_guarded(&self,name:&str,args:&Value,turn_guard:litshop_plugins::acp::OwnedTurnGuard)->Result<Value>{
        self.call_tool_owned_guarded_in_project(name,args,turn_guard,None)
    }
    pub(crate) fn call_tool_owned_guarded_in_project(&self,name:&str,args:&Value,turn_guard:litshop_plugins::acp::OwnedTurnGuard,project_guard:Option<litshop_plugins::acp::OwnedTurnGuard>)->Result<Value>{
        let a=&self.authority;
        let alive=Arc::new(AtomicBool::new(true));
        let _lifetime=DispatchLifetime(alive.clone());
        let turn_guard:litshop_plugins::acp::OwnedTurnGuard=Arc::new(move||alive.load(Ordering::Acquire)&&turn_guard());
        if !turn_guard()||!project_guard.as_ref().is_none_or(|guard|guard()){return Err(litshop_plugins::acp::native_research_denied());}
        let id=a.selection.resolve(name)?;
        ensure!(args.is_object(),"native tool denied");
        {let l=a.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;a.check(*l)?;a.host.audit(&a.id,name,"request")?;}
        let result=a.selection.validate(id,args).map_err(|_|litshop_plugins::acp::native_research_denied()).and_then(|call|{
            let execute=||self.run(call,turn_guard.clone(),project_guard.clone());
            if id.descriptor().requires_write(){execute()}else{effective_work::measure(effective_work::WorkKind::LiteratureRead,execute)}
        });
        if result.as_ref().err().is_some_and(|e|e.is::<litshop_plugins::acp::NativeResearchDenied>()){
            let _=a.host.audit(&a.id,name,"denied_before_execution");
            return Err(litshop_plugins::acp::native_research_denied());
        }
        let l=a.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;
        a.check(*l)?;
        a.host.audit(&a.id,name,if result.is_ok(){"result_prepared"}else{"denied_or_error"})?;
        let (v,witnesses,source)=result.map_err(|e|if e.is::<litshop_plugins::acp::NativeResearchDenied>(){e}else{anyhow!("native tool failed or denied; inspect current state before retrying")})?;
        ensure!(serde_json::to_vec(&v)?.len()<=CAP,"native result too large");
        // Re-resolve the current collection definitions and re-prove every
        // returned witness after the native approval/audit path. A removed
        // member or revoked grant cannot leak a previously prepared result.
        let late=(||->Result<()>{
            let current=||!a.cancelled.load(Ordering::Acquire)&&Instant::now()<a.deadline&&!a.host.faulted.load(Ordering::Acquire);
            let reader=LibraryReader::open(&a.host.root)?;
            let scope=a.scope.effective(&reader)?;
            if !witnesses.is_empty(){verify_current(&reader,&scope,&witnesses)?;}
            if let Some(source)=source{
                let (approved,keys)=scope.exact_params();
                match source{
                    ReadWitness::Source(s)=>{scope.ensure_id(&s.selection.unit_id)?;reader.revalidate_agent_source_exact(&s,approved,keys)?;}
                    ReadWitness::AttachmentInfo(id,s)=>{scope.ensure_id(&id)?;revalidate_attachment_info_guarded(&reader,&s,approved,keys,&current)?;}
                    ReadWitness::AttachmentExcerpt(id,s)=>{scope.ensure_id(&id)?;revalidate_attachment_excerpt_guarded(&reader,&s,approved,keys,&current)?;}
                    ReadWitness::DeletedUnit(m)=>verify_deleted_receipt(&reader,&scope,&m)?,
                    ReadWitness::PdfRegion(w)=>{scope.ensure_id(w.unit_id())?;attachment_source::revalidate_pdf_region(&reader,&w,approved,keys,&current)?;}
                    ReadWitness::EvidenceQuote(w)=>w.revalidate(&reader,scope.ids,scope.live_keys.as_ref(),&||current()&&turn_guard())?,
                    ReadWitness::EvidenceReceipt(w)=>w.revalidate(&reader,scope.ids,scope.live_keys.as_ref(),a.selection.contains(ToolId::GetAttachmentExcerpt))?,
                }
            }
            ensure!(a.scope.effective(&reader)?.live_keys==scope.live_keys,"live collection scope changed before result release");
            Ok(())
        })();
        if late.is_err(){a.host.audit(&a.id,name,"stale_denied")?;bail!("native source or current scope changed before release");}
        a.check(*l)?;
        ensure!(turn_guard()&&project_guard.as_ref().is_none_or(|guard|guard()),"native turn or project changed before result release");
        Ok(v)
    }
    fn run(&self,call:LiteratureInvocation<'_>,turn_guard:litshop_plugins::acp::OwnedTurnGuard,project_guard:Option<litshop_plugins::acp::OwnedTurnGuard>)->Result<(Value,Vec<UnitManifest>,Option<ReadWitness>)>{
        let (tool,args)=call.into_parts();
        let a=&self.authority;
        let current=||!a.cancelled.load(Ordering::Acquire)&&Instant::now()<a.deadline&&!a.host.faulted.load(Ordering::Acquire);
        let r=LibraryReader::open(&a.host.root)?;
        let scope=a.scope.effective(&r)?;
        // A known item ID outside the exact selected/collection scope is
        // a definite local refusal before reads, review queues or mutation.
        // Do not change the later post-commit scope checks (their outcome
        // may already include a committed effect).
        if let Some(id)=args.get("id").and_then(Value::as_str){
            scope.ensure_id(id).map_err(|_|litshop_plugins::acp::native_research_denied())?;
        }
        if tool==ToolId::ExportBibliography{
            if let Some(items)=args.get("items").and_then(Value::as_array){
                for item in items{if let Some(id)=item.get("id").and_then(Value::as_str){scope.ensure_id(id).map_err(|_|litshop_plugins::acp::native_research_denied())?;}}
            }
        }
        match tool{
            ToolId::SearchLibrary=>{
                let q=string(args,"query",1024)?;
                ensure!(!q.trim().is_empty(),"query is empty");
                if scope.is_empty(){return Ok((json!({"items":[],"limit":32}),vec![],None));}
                let ids=scope.ids.map(|ids|ids.iter().cloned().collect::<Vec<_>>());
                let live=scope.live_keys.as_ref().map(|keys|keys.iter().cloned().collect::<Vec<_>>());
                // Both streams are scoped in SQL before pagination. No
                // whole-library search followed by an engine-side filter.
                let page=r.search_page_visible_metadata_scoped(&q,None,32,live.as_deref(),ids.as_deref())?;
                let source=r.search_page_non_metadata_scoped(&q,None,32,ids.as_deref(),live.as_deref())?;
                let mut summaries=page.items; summaries.extend(source.items);
                summaries.sort_by(|x,y|x.title.cmp(&y.title).then(x.id.cmp(&y.id)));
                let mut seen=std::collections::BTreeSet::new();summaries.retain(|s|seen.insert(s.id.clone()));summaries.truncate(32);
                let expected=summaries.iter().map(|s|(s.id.clone(),s.revision)).collect::<Vec<_>>();
                let manifests=scope.load_exact(&r,&expected)?;
                let data=json!({"items":manifests.iter().map(|m|json!({"id":m.id,"title":trunc(&m.title,8192),"revision":m.revision})).collect::<Vec<_>>(),"limit":32});
                verify_current(&r,&scope,&manifests)?;Ok((data,manifests,None))
            }
            ToolId::GetItem=>{
                let m=exact(&r,&scope,&string(args,"id",128)?)?;let data=project(&m);verify_current(&r,&scope,std::slice::from_ref(&m))?;Ok((data,vec![m],None))
            }
            ToolId::ListItemChildren=>{
                let id=string(args,"id",128)?;let revision=positive(args,"expected_revision")?;
                let m=scope.load_exact(&r,&[(id,revision)])?.pop().context("item unavailable")?;
                let data=child_tools::list(&m,args)?;
                verify_current(&r,&scope,std::slice::from_ref(&m))?;
                Ok((data,vec![m],None))
            }
            ToolId::GetCitationMetadata|ToolId::ExportBibliography=>{
                let (data,manifests)=citation_tools::execute(tool,args,&r,&scope)?;
                verify_current(&r,&scope,&manifests)?;
                Ok((data,manifests,None))
            }
            ToolId::GetVerifiedExcerpt=>{
                let id=string(args,"id",128)?;
                let revision=positive(args,"expected_revision")?;
                let offset=args["offset"].as_u64().context("byte offset required")?;
                let length=u32::try_from(args["length"].as_u64().context("byte length required")?)?;
                ensure!(length>0&&length<=65536&&offset.checked_add(length as u64).is_some(),"excerpt byte limit");
                let locator=match args["kind"].as_str().context("source kind required")?{
                    "title"|"abstract"=>{ensure!(args.get("source_id").is_none()&&args.get("comment").is_none(),"unneeded locator argument");if args["kind"]=="title"{AgentSourceLocator::Title}else{AgentSourceLocator::Abstract}},
                    "note"=>{ensure!(args.get("comment").is_none(),"invalid note locator");AgentSourceLocator::Note{note_id:string(args,"source_id",128)?}},
                    "annotation"=>AgentSourceLocator::Annotation{annotation_id:string(args,"source_id",128)?,comment:args.get("comment").map(|v|v.as_bool().context("invalid comment selector")).transpose()?.unwrap_or(false)},
                    _=>bail!("unsupported source locator"),
                };
                scope.ensure_id(&id)?;
                let selection=AgentSourceSelection{unit_id:id,revision,locator,offset,length};
                let (approved,keys)=scope.exact_params();
                let snap=r.capture_agent_source_exact(&selection,approved,keys)?;
                Ok((serde_json::to_value(&snap)?,vec![],Some(ReadWitness::Source(snap))))
            }
            ToolId::ReadPdfRegion=>{
                let args=litshop_plugins::pdf_region_wire::parse(args)?;scope.ensure_id(&args.id)?;
                let (approved,keys)=scope.exact_params();
                let witness=attachment_source::capture_pdf_region(&r,&args,approved,keys,&current)?;
                Ok((serde_json::to_value(&witness)?,vec![],Some(ReadWitness::PdfRegion(witness))))
            }
            ToolId::ReadEvidenceReceiptQuote=>{
                ensure!(a.selection.contains(ToolId::VerifyEvidenceNote),"independent evidence verification grant required");
                let args=litshop_plugins::evidence_quote_wire::parse(args)?;
                scope.ensure_id(&args.id)?;
                let witness=evidence_quote::EvidenceQuoteWitness::capture(&r,args,scope.ids,scope.live_keys.as_ref(),&||current()&&turn_guard())?;
                let result=witness.projection()?;
                Ok((result,vec![],Some(ReadWitness::EvidenceQuote(witness))))
            }
            ToolId::VerifyEvidenceNote=>{
                let args=litshop_plugins::evidence_receipt_wire::parse(args)?;
                let allow=a.selection.contains(ToolId::GetAttachmentExcerpt);
                if args.include_attachments&&!allow{return Err(litshop_plugins::acp::native_research_denied());}
                // Receipt sources are discovered inside Core, unlike a
                // single requested item. Preserve selected-only IDs as an
                // independent ceiling even with no collection keys.
                let witness=evidence_receipt::EvidenceReceiptWitness::capture(&r,&args,scope.ids,scope.live_keys.as_ref(),allow)?;
                let result=witness.projection()?;
                Ok((result,vec![],Some(ReadWitness::EvidenceReceipt(witness))))
            }
            ToolId::FindAttachmentText=>{
                let args=litshop_plugins::evidence_wire::parse(args)?;scope.ensure_id(&args.id)?;
                let selection=evidence_search::selection(&args);let (approved,keys)=scope.exact_params();
                let snapshot=capture_attachment_excerpt_guarded(&r,&selection,approved,keys,&current)?;
                let data=evidence_search::locate(&args,&snapshot)?;
                Ok((data,vec![],Some(ReadWitness::AttachmentExcerpt(args.id,snapshot))))
            }
            ToolId::GetAttachmentInfo|ToolId::GetAttachmentExcerpt=>{
                let excerpt=tool==ToolId::GetAttachmentExcerpt;
                let id=string(args,"id",128)?;
                scope.ensure_id(&id)?;
                let revision=positive(args,"expected_revision")?;
                let attachment_id=string(args,"attachment_id",128)?;
                ensure!(uuid::Uuid::parse_str(&attachment_id)?.to_string()==attachment_id,"invalid attachment UUID");
                let version=positive(args,"version")?;
                let sha256=string(args,"sha256",64)?;
                ensure!(sha256.len()==64&&sha256.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid attachment SHA-256");
                let identity=AgentAttachmentIdentity{unit_id:id.clone(),revision,attachment_id,version,sha256};
                let (approved,keys)=scope.exact_params();
                if excerpt{
                    let segment=args.get("segment").map(|_|positive(args,"segment")).transpose()?;
                    let offset=args["offset"].as_u64().context("byte offset required")?;
                    let length=u32::try_from(positive(args,"length")?)?;
                    ensure!(length<=65536&&offset.checked_add(length as u64).is_some(),"attachment excerpt byte limit");
                    let selection=AgentAttachmentSelection{identity,segment,offset,length};
                    let snapshot=capture_attachment_excerpt_guarded(&r,&selection,approved,keys,&current)?;
                    Ok((serde_json::to_value(&snapshot)?,vec![],Some(ReadWitness::AttachmentExcerpt(id,snapshot))))
                }else{
                    let snapshot=capture_attachment_info_guarded(&r,&identity,approved,keys,&current)?;
                    Ok((serde_json::to_value(&snapshot)?,vec![],Some(ReadWitness::AttachmentInfo(id,snapshot))))
                }
            }
            ToolId::AddNote|ToolId::AddEvidenceNote|ToolId::UpdateTags|ToolId::UpdateItem|ToolId::AddItem|ToolId::UpdateNoteText|ToolId::UpdateAnnotationComment|ToolId::DeleteItem=>{
                ensure!(a.write&&a.selection.contains(tool),"write not approved");
                ensure!(!matches!(tool,ToolId::UpdateItem|ToolId::AddItem)||args.get("tags").is_none()||a.selection.contains(ToolId::UpdateTags),"tag replacement tool not approved");
                let request=plan(a.clone(),&r,&scope,tool,args,turn_guard,project_guard)?;
                let deleted_witness=match &request.edit{Edit::Delete{tombstone}=>Some((**tombstone).clone()),_=>None};
                let evidence_witness=match &request.edit{Edit::EvidenceNote(plan)=>Some(plan.clone()),_=>None};
                let intended_id=request.id.clone();
                let intended_revision=request.expected.map(|(r,_)|r.checked_add(1).context("revision overflow")).transpose()?.unwrap_or(1);
                if !request.is_current()||!request.project_guard.as_ref().is_none_or(|guard|guard()){return Err(litshop_plugins::acp::native_research_denied());}
                let result=(a.host.handler)(NativeWriteRequest::Literature(request))?;
                ensure!(result["committed"]==true,"native writer did not report commit");
                let id=string(&result,"id",128)?;
                ensure!(intended_id.as_ref().is_none_or(|expected|expected==&id)
                    &&result["revision"].as_u64()==Some(intended_revision),"native write witness differs");
                // The result of a committed write is itself in scope, even
                // after the asynchronous reviewed mutation. If a native
                // caller changed membership/revision again, fail closed;
                // caller must inspect current state before retrying.
                let after=a.scope.effective(&r)?;
                if let Some(tombstone)=deleted_witness{
                    ensure!(tombstone.id==id && result["deleted"]==true &&
                        result["recoverable_revision"].as_u64()==tombstone.parent_revision,
                        "native trash receipt differs");
                    verify_deleted_receipt(&r,&after,&tombstone)?;
                    return Ok((json!({"id":id,"revision":intended_revision,"committed":true,
                        "deleted":true,"recoverable_revision":tombstone.parent_revision}),vec![],Some(ReadWitness::DeletedUnit(tombstone))));
                }
                let m=exact(&r,&after,&id)?;
                ensure!(m.revision==intended_revision,"native write changed after commit");
                if let Some(plan)=evidence_witness{
                    let note_id=string(&result,"note_id",36)?;
                    let receipt=plan.receipt(&m,&note_id)?;
                    ensure!(receipt==result,"native evidence note receipt differs");
                    return Ok((receipt,vec![m],None));
                }
                Ok((json!({"id":m.id,"revision":m.revision,"committed":true}),vec![m],None))
            }
        }
    }
}
impl Drop for NativeResearchLease{fn drop(&mut self){let _=self.revoke();}}
fn exact(r:&LibraryReader,scope:&EffectiveScope<'_>,id:&str)->Result<UnitManifest>{
    // Deny before any potentially revealing load of an unapproved item.
    scope.ensure_id(id)?;
    let m=r.load(id)?;scope.permit_manifest(&m)?;
    let mut rows=scope.load_exact(r,&[(id.into(),m.revision)])?;
    let exact=rows.pop().context("item missing")?;
    ensure!(digest(&m)?==digest(&exact)?,"item changed while verifying current scope");
    Ok(exact)
}
// Only the tombstone created by this exact approved write can witness a
// minimal receipt. It does not extend ordinary read authority into trash.
fn verify_deleted_receipt(r:&LibraryReader,scope:&EffectiveScope<'_>,expected:&UnitManifest)->Result<()>{
    scope.ensure_id(&expected.id)?;
    ensure!(expected.deleted && scope.live_keys.as_ref().is_none_or(|keys|expected.metadata.collections.iter().any(|k|keys.contains(k))),
        "deleted receipt outside reviewed scope");
    ensure!(r.load(&expected.id)?==*expected,"deleted revision changed after write");
    Ok(())
}
fn digest(m:&UnitManifest)->Result<[u8;32]>{Ok(Sha256::digest(serde_json::to_vec(m)?).into())}
fn verify_current(r:&LibraryReader,scope:&EffectiveScope<'_>,ms:&[UnitManifest])->Result<()>{
    let expected=ms.iter().map(|m|(m.id.clone(),m.revision)).collect::<Vec<_>>();
    let current=scope.load_exact(r,&expected)?;
    ensure!(ms.len()==current.len(),"native projection changed");
    for(m,n)in ms.iter().zip(current.iter()){ensure!(m.id==n.id&&digest(m)?==digest(n)?,"native revision changed");}
    Ok(())
}
fn trunc(s:&str,n:usize)->String{s.chars().take(n).collect()}
fn project(m:&UnitManifest)->Value{
    json!({"id":m.id,"title":trunc(&m.title,8192),"revision":m.revision,
        "metadata":{"creators":m.metadata.creators.iter().take(64).map(|s|trunc(s,512)).collect::<Vec<_>>(),"tags":m.metadata.tags.iter().take(128).map(|s|trunc(s,256)).collect::<Vec<_>>(),"doi":m.metadata.doi,"date":m.metadata.date,"publication":m.metadata.publication,"item_type":m.metadata.item_type,"abstract_text":m.metadata.abstract_text.as_ref().map(|s|trunc(s,8192))},
        "notes":m.notes.iter().take(32).map(|n|json!({"id":n.id,"text":trunc(&n.text,4096),"truncated":n.text.chars().nth(4096).is_some()})).collect::<Vec<_>>(),
        "annotations":m.annotations.iter().take(32).map(|x|json!({"id":x.id,"attachment_id":x.attachment_id,"page":x.page,"text":trunc(&x.text,2048),"comment":trunc(&x.comment,2048)})).collect::<Vec<_>>(),
        "attachments":m.attachments.iter().take(32).map(|x|json!({"id":x.id,"file_name":trunc(&x.file_name,512),"media_type":x.media_type,"version":x.version,"sha256":x.sha256,"size":x.size})).collect::<Vec<_>>(),
        "notes_count":m.notes.len(),"annotations_count":m.annotations.len(),"attachments_count":m.attachments.len()})
}
fn string(a:&Value,k:&str,limit:usize)->Result<String>{let s=a[k].as_str().context("invalid text argument")?;ensure!(s.len()<=limit&&!s.contains('\0'),"invalid text length");Ok(s.to_owned())}
fn positive(a:&Value,key:&str)->Result<u64>{let v=a[key].as_u64().context("invalid positive integer argument")?;ensure!(v>0,"integer must be positive");Ok(v)}
fn tags(a:&Value)->Result<Vec<String>>{let list=a["tags"].as_array().context("invalid tags")?;ensure!(list.len()<=128,"tag count");list.iter().map(|v|{let s=v.as_str().context("invalid tag")?;ensure!(!s.trim().is_empty()&&s.len()<=256&&!s.chars().any(char::is_control),"invalid tag");Ok(s.to_owned())}).collect()}
enum Edit{Note(String),EvidenceNote(evidence_note_write::EvidenceNoteWrite),NoteText{note_id:String,sha:String,text:String},AnnotationComment{annotation_id:String,annotation_sha:String,attachment_id:String,version:u64,sha:String,comment:String},Fields(Option<String>,Metadata),Create(String,Metadata),Delete{tombstone:Box<UnitManifest>}}
/// Queue payloads are move-only bindings, not model-visible activation data.
pub enum NativeWriteRequest{
    Literature(ResearchWriteRequest),
    Acquisition(NativeAcquisitionWrite),
}
pub struct NativeAcquisitionWrite{
    host:Arc<Host>,request:study_acquisition::AcquisitionCommitRequest,observer:Box<dyn Fn(&Value)+Send+Sync>,
}
impl NativeWriteRequest{
    pub fn review(&self)->&Value{match self{Self::Literature(r)=>r.review(),Self::Acquisition(r)=>r.request.review()}}
    pub fn is_current(&self)->bool{match self{Self::Literature(r)=>r.is_current(),Self::Acquisition(r)=>!r.host.faulted.load(Ordering::Acquire)&&r.request.is_locally_current()}}
    pub fn apply_guarded(self,library:&mut Library,review_current:&dyn Fn()->bool)->Result<Value>{
        match self{
            Self::Literature(r)=>r.apply_guarded(library,review_current),
            Self::Acquisition(r)=>{
                r.host.current()?;
                ensure!(library.root()==r.host.root,"Acquisition writer library changed");
                let guard=||review_current()&&!r.host.faulted.load(Ordering::Acquire);
                let value=r.request.apply_guarded(library,&guard)?;
                // Notify from the writer after actual durable commit, even if
                // its caller has timed out and cannot receive the terminal receipt.
                (r.observer)(&value);
                Ok(value)
            }
        }
    }
}
pub struct ResearchWriteRequest{authority:Arc<Authority>,tool:ToolId,id:Option<String>,expected:Option<(u64,[u8;32])>,edit:Edit,review:Value,deadline:Instant,turn_guard:litshop_plugins::acp::OwnedTurnGuard,project_guard:Option<litshop_plugins::acp::OwnedTurnGuard>,work:Option<effective_work::WorkRecorder>}
impl ResearchWriteRequest{
    pub fn review(&self)->&Value{&self.review}
    /// Cheap local availability for the pending owner dialog. Never
    /// substitutes for apply's exact current library/scope/digest checks.
    /// The project witness can require disk I/O; never poll it on GPUI.
    /// All authoritative dispatch/apply boundaries check it separately.
    pub fn is_current(&self)->bool{
        let a=&self.authority;
        (self.turn_guard)()&&Instant::now()<self.deadline&&Instant::now()<a.deadline
            &&!a.cancelled.load(Ordering::Acquire)&&!a.host.faulted.load(Ordering::Acquire)&&a.write&&a.selection.contains(self.tool)
            &&a.live.try_lock().is_ok_and(|live|*live)
    }
    pub fn apply(self,library:&mut Library)->Result<Value>{self.apply_guarded(library,&||true)}
    /// Independent owner-dialog lifetime gate. Checked before any native
    /// writer invocation and at the existing exact child commit fence.
    /// A caller may never use it to extend the original lease/deadline.
    pub fn apply_guarded(self,library:&mut Library,review_current:&dyn Fn()->bool)->Result<Value>{
        if !review_current()||!(self.turn_guard)()||!self.project_guard.as_ref().is_none_or(|guard|guard()){return Err(litshop_plugins::acp::native_research_denied());}
        let work=self.work.clone();
        if let Some(work)=work{work.measure(effective_work::WorkKind::LiteratureCommit,||self.apply_inner(library,review_current))}
        else{self.apply_inner(library,review_current)}
    }
    fn apply_inner(self,library:&mut Library,review_current:&dyn Fn()->bool)->Result<Value>{
        if !review_current()||!(self.turn_guard)()||!self.project_guard.as_ref().is_none_or(|guard|guard()){return Err(litshop_plugins::acp::native_research_denied());}
        let a=&self.authority;let l=a.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;
        a.check(*l)?;ensure!(a.write&&a.selection.contains(self.tool)&&Instant::now()<self.deadline&&library.root()==a.host.root,"stale native write review");
        let reader=LibraryReader::open(&a.host.root)?;
        let live=a.scope.effective(&reader)?;
        if let Some(id)=&self.id{
            live.ensure_id(id)?;
            let current=library.load(id)?;
            live.permit_manifest(&current)?;
            let (r,d)=self.expected.context("review missing")?;
            ensure!(current.revision==r&&digest(&current)?==d,"item changed after review");
        }else{ensure!(a.scope.is_library(),"creation requires whole-library approval");}
        ensure!(a.scope.effective(&reader)?.live_keys==live.live_keys,"live collection scope changed after review");
        a.check(*l)?;
        a.host.audit(&a.id,self.tool.name(),"native_apply_approved")?;
        // The audit fsync may block. Repeat the exact current authority check
        // immediately afterward, before invoking the sole native writer.
        // Deletion must preserve a verified recoverable unit, and this
        // potentially expensive verification precedes the final scope/guard.
        if matches!(&self.edit,Edit::Delete{..}){library.verify_unit(self.id.as_deref().context("review ID missing")?)?;}
        let final_scope=a.scope.effective(&reader)?;
        if let Some(id)=&self.id{
            final_scope.ensure_id(id)?;
            let current=library.load(id)?;
            final_scope.permit_manifest(&current)?;
            let (rev,d)=self.expected.context("review missing")?;
            ensure!(current.revision==rev&&digest(&current)?==d,"item changed before approved write");
        }else{ensure!(a.scope.is_library(),"creation requires whole-library approval");}
        ensure!(a.scope.effective(&reader)?.live_keys==final_scope.live_keys,"live collection scope changed before write");
        a.check(*l)?;
        if Instant::now()>=self.deadline||!review_current()||!(self.turn_guard)()||!self.project_guard.as_ref().is_none_or(|guard|guard()){return Err(litshop_plugins::acp::native_research_denied());}
        let id=match self.edit{
            Edit::Note(text)=>{let id=self.id.context("review ID missing")?;library.add_note(&id,&text)?;id}
            Edit::EvidenceNote(plan)=>{
                let id=self.id.context("review ID missing")?;
                let (rev,_)=self.expected.context("review missing")?;
                let guard=||review_current()&&(self.turn_guard)()&&self.project_guard.as_ref().is_none_or(|guard|guard())&&!a.cancelled.load(Ordering::Acquire)&&Instant::now()<self.deadline&&a.check(*l).is_ok();
                let note_id=plan.apply(library,&final_scope,&id,rev,&guard)?;
                let m=library.load(&id)?;
                ensure!(m.revision==rev.checked_add(1).context("revision overflow")?,"evidence note revision differs");
                let receipt=plan.receipt(&m,&note_id)?;
                a.host.audit(&a.id,self.tool.name(),"committed")?;
                return Ok(receipt);
            }
            Edit::NoteText{note_id,sha,text}=>{let id=self.id.context("review ID missing")?;let(rev,digest)=self.expected.context("review missing")?;library.update_reviewed_agent_note_text(&id,rev,digest,&note_id,&sha,&text,&||review_current()&&!a.cancelled.load(Ordering::Acquire)&&Instant::now()<self.deadline&&a.check(*l).is_ok())?;id}
            Edit::AnnotationComment{annotation_id,annotation_sha,attachment_id,version,sha,comment}=>{let id=self.id.context("review ID missing")?;let(rev,digest)=self.expected.context("review missing")?;library.update_reviewed_agent_annotation_comment(&id,rev,digest,&annotation_id,&annotation_sha,&attachment_id,version,&sha,&comment,&||review_current()&&!a.cancelled.load(Ordering::Acquire)&&Instant::now()<self.deadline&&a.check(*l).is_ok())?;id}
            Edit::Fields(title,meta)=>{let id=self.id.context("review ID missing")?;library.set_item_fields(&id,self.expected.unwrap().0,title.as_deref(),meta)?;id}
            Edit::Create(title,meta)=>library.create_with_metadata(&title,meta)?,
            Edit::Delete{tombstone}=>{
                let id=self.id.context("review ID missing")?;
                library.delete(&id)?;
                ensure!(library.load(&id)?==*tombstone,"trash write differs from reviewed revision");
                a.host.audit(&a.id,self.tool.name(),"committed")?;
                return Ok(json!({"id":id,"revision":tombstone.revision,"committed":true,
                    "deleted":true,"recoverable_revision":tombstone.parent_revision}));
            }
        };
        let m=library.load(&id)?;
        a.host.audit(&a.id,self.tool.name(),"committed")?;
        Ok(json!({"id":m.id,"revision":m.revision,"committed":true}))
    }
}
fn patch(a:&Value,m:&mut Metadata)->Result<()>{
    for (key,dst) in [("doi",&mut m.doi),("date",&mut m.date),("publication",&mut m.publication),("item_type",&mut m.item_type),("abstract_text",&mut m.abstract_text)]{
        if let Some(v)=a.get(key){*dst=if v.is_null(){None}else{Some(string(a,key,8192)?)};}
    }
    if a.get("tags").is_some(){m.tags=tags(a)?;}Ok(())
}
fn plan(a:Arc<Authority>,r:&LibraryReader,scope:&EffectiveScope<'_>,tool:ToolId,args:&Value,turn_guard:litshop_plugins::acp::OwnedTurnGuard,project_guard:Option<litshop_plugins::acp::OwnedTurnGuard>)->Result<ResearchWriteRequest>{
    let name=tool.name();
    let (id,expected,edit,review)=if tool==ToolId::AddItem{
        ensure!(a.scope.is_library(),"creation requires whole-library approval");
        let title=string(args,"title",8192)?;ensure!(!title.trim().is_empty(),"title required");
        let mut meta=Metadata::default();patch(args,&mut meta)?;
        (None,None,Edit::Create(title,meta),json!({"action":name,"new":args}))
    }else{
        let id=string(args,"id",128)?;let m=exact(r,scope,&id)?;
        let rev=args["expected_revision"].as_u64().context("expected revision required")?;
        ensure!(rev==m.revision,"stale item");
        let mut child_old=None;
        let edit=match tool{
            ToolId::DeleteItem=>{
                let mut tombstone=m.clone();
                tombstone.parent_revision=Some(rev);
                tombstone.revision=rev.checked_add(1).context("revision overflow")?;
                tombstone.deleted=true;
                child_old=Some(json!({"title":m.title,"revision":rev,"deleted":false,
                    "doi":m.metadata.doi,"attachments":m.attachments.len(),"notes":m.notes.len(),
                    "annotations":m.annotations.len()}));
                Edit::Delete{tombstone:Box::new(tombstone)}
            }
            ToolId::UpdateNoteText=>{
                let note_id=string(args,"note_id",36)?;let sha=string(args,"note_sha256",64)?;let text=string(args,"text",65536)?;
                let note=m.notes.iter().find(|n|n.id==note_id).context("note unavailable")?;
                ensure!(note.sha256==sha&&note.document.is_none()&&note.resources.is_empty()&&note.evidence.is_none()&&note.text.len()<=65536&&note.text!=text,"note identity, type or replacement not eligible");
                child_old=Some(json!({"title":m.title,"note_id":note.id,"note_sha256":note.sha256,"text":note.text,"ordinary_plain_note":true}));
                Edit::NoteText{note_id,sha,text}
            }
            ToolId::UpdateAnnotationComment=>{
                let annotation_id=string(args,"annotation_id",36)?;let annotation_sha=string(args,"annotation_sha256",64)?;
                let attachment_id=string(args,"attachment_id",36)?;let version=positive(args,"version")?;let sha=string(args,"sha256",64)?;let comment=string(args,"comment",65536)?;
                let ann=m.annotations.iter().find(|a|a.id==annotation_id).context("annotation unavailable")?;
                let attachment=m.attachments.iter().find(|a|a.id==attachment_id).context("annotation attachment unavailable")?;
                ensure!(ann.sha256==annotation_sha&&ann.attachment_id==attachment_id&&ann.attachment_version==version&&attachment.version==version&&attachment.sha256==sha&&ann.comment.len()<=65536&&ann.comment!=comment&&ann.size<=512*1024&&attachment.size<=128*1024*1024,"annotation binding or replacement not eligible");
                child_old=Some(json!({"title":m.title,"annotation_id":ann.id,"annotation_sha256":ann.sha256,"attachment_id":attachment.id,"version":attachment.version,"sha256":attachment.sha256,"page":ann.page,"timestamp_ms":ann.timestamp_ms,"kind":ann.kind,"comment":ann.comment,"quote":ann.text,"anchor":ann.anchor,"color":ann.color,"quote_and_anchor_unchanged":true}));
                Edit::AnnotationComment{annotation_id,annotation_sha,attachment_id,version,sha,comment}
            }
            ToolId::AddEvidenceNote=>{
                ensure!(a.selection.contains(ToolId::GetVerifiedExcerpt),"independent evidence read grant required");
                let exact=litshop_plugins::evidence_note_write_wire::parse(args)?;
                // Validate the entire next source set before offering owner consent.
                let plan=evidence_note_write::EvidenceNoteWrite::prepare(r,scope,exact)?;
                child_old=Some(json!({"title":m.title,"revision":rev,"notes_count":m.notes.len()}));
                Edit::EvidenceNote(plan)
            }
            ToolId::AddNote=>{let text=string(args,"text",65536)?;ensure!(!text.trim().is_empty(),"note required");Edit::Note(text)}
            ToolId::UpdateTags=>{let mut meta=m.metadata.clone();meta.tags=tags(args)?;Edit::Fields(None,meta)}
            ToolId::UpdateItem=>{ensure!(args.as_object().unwrap().len()>2,"no metadata fields provided");let mut meta=m.metadata.clone();patch(args,&mut meta)?;let title=if args.get("title").is_some(){let t=string(args,"title",8192)?;ensure!(!t.trim().is_empty(),"title required");Some(t)}else{None};Edit::Fields(title,meta)}
            _=>bail!("unsupported mutation"),
        };
        let mut old=json!({"title":m.title,"tags":m.metadata.tags,"doi":m.metadata.doi,"date":m.metadata.date,"publication":m.metadata.publication,"item_type":m.metadata.item_type,"abstract_text":m.metadata.abstract_text});
        old.as_object_mut().unwrap().retain(|k,_|args.get(k).is_some()||k=="title");
        if let Some(value)=child_old{old=value;}
        let review=if tool==ToolId::DeleteItem{
            json!({"action":name,"id":id,"expected_revision":rev,"old":old,
                "new":{"deleted":true,"recoverable_revision":rev,"permanent_erasure":false}})
        }else if let Edit::EvidenceNote(plan)=&edit{
            json!({"action":name,"id":id,"expected_revision":rev,"old":old,"new":plan.review()})
        }else{json!({"action":name,"id":id,"expected_revision":rev,"old":old,"new":args})};
        (Some(id),Some((rev,digest(&m)?)),edit,review)
    };
    ensure!(serde_json::to_vec(&review)?.len()<=CAP,"review too large");
    Ok(ResearchWriteRequest{authority:a,tool,id,expected,edit,review,deadline:Instant::now()+Duration::from_secs(120),turn_guard,project_guard,work:effective_work::current_recorder()})
}
/// Read-only public catalog for the native settings view. These schemas
/// describe possible capabilities; they carry no library scope or authority.
pub fn research_tool_catalog(write:bool,whole_library:bool)->Vec<Value>{
    tool_runtime::catalogue(write,whole_library)
}

#[cfg(test)]
mod tests{
    use super::*;
    fn initialized()->Result<(tempfile::TempDir,Arc<Mutex<Library>>,String,PathBuf)>{
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("library");
        let mut lib=Library::open(&root)?;
        let id=lib.create_with_metadata("Native paper",Metadata{abstract_text:Some("原始摘要".into()),extra:std::collections::BTreeMap::from([("secret".into(),"/private/location".into())]),..Default::default()})?;
        Ok((tmp,Arc::new(Mutex::new(lib)),id,root))
    }
    #[test]
    fn delete_item_requires_explicit_scoped_review_and_preserves_complete_history()->Result<()>{
        use litshop_plugins::research_xml::parse_tool_call;
        let (tmp,lib,id,root)=initialized()?;
        let (private,original,source_path,source_bytes)={
            let mut library=lib.lock().unwrap();
            let private=library.create("Out of scope specimen")?;
            let file=tmp.path().join("evidence.txt");fs::write(&file,b"original source payload")?;
            library.add_attachment(&id,&file)?;
            library.add_note(&id,"retained note")?;
            let attachment_id=library.load(&id)?.attachments[0].id.clone();
            library.add_annotation(&id,litshop_core::AnnotationInput{
                attachment_id,kind:"highlight".into(),text:"quoted source".into(),comment:"retained comment".into(),
                page:None,timestamp_ms:None,anchor:json!({}),color:None})?;
            library.verify_unit(&id)?;
            let original=library.load(&id)?;
            let path=root.join("units").join(&id).join(&original.attachments[0].relative_path);
            let bytes=fs::read(&path)?;
            (private,original,path,bytes)
        };
        let rev=original.revision;
        let approvals=Arc::new(AtomicBool::new(false));let approvals_inner=approvals.clone();
        let reviews=Arc::new(std::sync::atomic::AtomicUsize::new(0));let reviews_inner=reviews.clone();
        let stale=Arc::new(AtomicBool::new(false));let stale_inner=stale.clone();
        let writer=lib.clone();
        let host=ResearchHost::new(root.clone(),move|request|{
            reviews_inner.fetch_add(1,Ordering::SeqCst);
            let review=request.review();
            assert_eq!(review["action"],"delete_item");
            assert_eq!(review["old"]["deleted"],false);
            assert_eq!(review["new"]["deleted"],true);
            assert_eq!(review["new"]["permanent_erasure"],false);
            assert_eq!(review["old"]["attachments"],1);
            assert_eq!(review["old"]["notes"],1);
            assert_eq!(review["old"]["annotations"],1);
            if !approvals_inner.load(Ordering::SeqCst){return Err(litshop_plugins::acp::native_research_denied());}
            request.apply_guarded(&mut writer.lock().unwrap(),&||!stale_inner.load(Ordering::SeqCst))
        })?;
        let names=BTreeSet::from(["get_item".to_owned(),"delete_item".to_owned()]);
        let args=json!({"id":id,"expected_revision":rev});
        let legacy=host.issue(host.prepare(true,"Legacy no delete")?,true)?;
        assert!(!legacy.tool_names().iter().any(|n|n=="delete_item"));
        assert!(legacy.call_tool("delete_item",&args).is_err());
        assert!(host.prepare_restricted(false,"Read only",None,&names).is_err());
        let scope=ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([id.clone()])};
        let lease=host.issue(host.prepare_restricted(true,"Delete review",Some(scope),&names)?,true)?;
        assert!(lease.call_tool("delete_item",&json!({"id":private,"expected_revision":1})).is_err());
        assert!(lease.call_tool("delete_item",&json!({"id":id,"expected_revision":rev-1})).is_err());
        assert!(lease.call_tool("delete_item",&json!({"id":id,"expected_revision":rev,"permanent":true})).is_err());
        assert_eq!(reviews.load(Ordering::SeqCst),0);
        // Explicit refusal and expired final owner guard leave source untouched.
        assert!(lease.call_tool("delete_item",&args).is_err());
        approvals.store(true,Ordering::SeqCst);
        stale.store(true,Ordering::SeqCst);
        assert!(lease.call_tool("delete_item",&args).is_err());
        assert_eq!(lib.lock().unwrap().load(&id)?,original);
        stale.store(false,Ordering::SeqCst);
        let xml=format!(r#"<tool_call name="delete_item" id="trash-1"><arguments>{{&quot;id&quot;:&quot;{id}&quot;,&quot;expected_revision&quot;:{rev}}}</arguments></tool_call>"#);
        let parsed=parse_tool_call(&xml,&["delete_item"])?.context("missing XML deletion")?;
        assert!(parse_tool_call(&xml,&["get_item"]).is_err());
        let incomplete=r#"<tool_call name="delete_item" id="bad"><arguments>{&quot;id&quot;:&quot;bad&quot;}</arguments></tool_call>"#;
        assert!(parse_tool_call(incomplete,&["delete_item"]).is_err());
        assert_eq!(parsed.arguments,args);
        let receipt=lease.call_tool(&parsed.name,&parsed.arguments)?;
        assert_eq!(receipt,json!({"id":id,"revision":rev+1,"committed":true,"deleted":true,"recoverable_revision":rev}));
        assert_eq!(reviews.load(Ordering::SeqCst),3);
        assert!(lease.call_tool("delete_item",&args).is_err());
        assert!(lease.call_tool("get_item",&json!({"id":id})).is_err());
        let mut library=lib.lock().unwrap();
        let mut expected=original.clone();expected.deleted=true;expected.parent_revision=Some(rev);expected.revision=rev+1;
        assert_eq!(library.load(&id)?,expected);
        assert_eq!(library.load_revision(&id,rev)?,original);
        assert!(!library.load(&private)?.deleted);
        assert_eq!(fs::read(&source_path)?,source_bytes);
        library.verify_unit(&id)?;
        library.rebuild_index()?;
        assert!(library.list()?.iter().all(|m|m.id!=id));
        assert!(library.list_deleted_page(None,32)?.items.iter().any(|m|m.id==id&&m.revision==rev+1));
        library.restore_revision(&id,rev)?;
        let restored=library.load(&id)?;
        assert!(!restored.deleted);
        assert_eq!(restored.revision,rev+2);
        assert_eq!(restored.attachments,original.attachments);
        assert_eq!(restored.notes,original.notes);
        assert_eq!(restored.annotations,original.annotations);
        assert_eq!(library.load_revision(&id,rev+1)?,expected);
        assert_eq!(fs::read(&source_path)?,source_bytes);
        library.rebuild_index()?;
        assert!(library.list()?.iter().any(|m|m.id==id));
        library.verify_unit(&id)?;
        Ok(())
    }
    #[test]
    fn delete_item_review_rechecks_live_collection_and_retains_membership()->Result<()>{
        let (_tmp,lib,id,root)=initialized()?;
        let (collection,key,rev)={
            let mut library=lib.lock().unwrap();
            let collection=library.create_collection(0,"Reviewed",None)?;
            library.set_collection_membership(&id,1,&collection,true)?;
            let key=litshop_core::collection_membership_key(&collection)?;
            let rev=library.load(&id)?.revision;
            (collection,key,rev)
        };
        let mutate=Arc::new(AtomicBool::new(true));let mutate_inner=mutate.clone();
        let writer=lib.clone();let collection_copy=collection.clone();let id_copy=id.clone();
        let host=ResearchHost::new(root,move|request|{
            let mut library=writer.lock().unwrap();
            if mutate_inner.load(Ordering::SeqCst){
                let rev=library.load(&id_copy)?.revision;
                library.set_collection_membership(&id_copy,rev,&collection_copy,false)?;
            }
            request.apply(&mut library)
        })?;
        let scope=ResearchScopeRequest::Collections{keys:BTreeSet::from([key.clone()])};
        let names=BTreeSet::from(["delete_item".to_owned()]);
        let lease=host.issue(host.prepare_restricted(true,"Collection trash",Some(scope),&names)?,true)?;
        assert!(lease.call_tool("delete_item",&json!({"id":id,"expected_revision":rev})).is_err());
        let rev={
            let mut library=lib.lock().unwrap();
            let m=library.load(&id)?;
            assert!(!m.deleted);
            library.set_collection_membership(&id,m.revision,&collection,true)?;
            library.load(&id)?.revision
        };
        mutate.store(false,Ordering::SeqCst);
        let result=lease.call_tool("delete_item",&json!({"id":id,"expected_revision":rev}))?;
        assert_eq!(result["deleted"],true);
        let m=lib.lock().unwrap().load(&id)?;
        assert!(m.deleted&&m.metadata.collections.contains(&key));
        Ok(())
    }
    #[test]
    fn native_and_xml_transport_share_exact_registry_and_writer_admission()->Result<()>{
        use litshop_plugins::research_xml::{parse_tool_call,XML_LITERATURE_TOOLS};
        let (_tmp,lib,id,root)=initialized()?;
        let count=Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls=count.clone();
        let writer=lib.clone();
        let host=ResearchHost::new(root,move|request|{
            calls.fetch_add(1,Ordering::SeqCst);
            // Explicit denial in the native writer callback applies to both
            // wire formats, and only valid reviewed inputs reach it.
            assert_eq!(request.review()["action"],"add_note");
            let _writer=writer.lock().unwrap();
            bail!("user denied")
        })?;
        let all=research_tool_catalog(true,true);
        let names=all.iter().map(|d|d["name"].as_str().unwrap()).collect::<BTreeSet<_>>();
        assert_eq!(names,XML_LITERATURE_TOOLS.iter().copied().collect());
        let granted=BTreeSet::from(["get_item".to_owned(),"add_note".to_owned()]);
        let lease=host.issue(host.prepare_restricted(true,"wire test",None,&granted)?,true)?;
        let allowed=lease.tool_names().iter().map(String::as_str).collect::<Vec<_>>();
        fn xml(name:&str,args:&Value)->String{
            let raw=args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'',"&apos;");
            format!("<tool_call name=\"{name}\" id=\"test-1\"><arguments>{raw}</arguments></tool_call>")
        }
        let args=json!({"id":id});
        let parsed=parse_tool_call(&xml("get_item",&args),&allowed)?.context("XML tool frame")?;
        assert_eq!(lease.call_tool("get_item",&args)?,lease.call_tool(&parsed.name,&parsed.arguments)?);
        for args in [
            json!({"id":id,"expected_revision":1,"text":"", "unknown":"denied"}),
            json!({"id":id,"expected_revision":1,"text":false}),
            json!({"id":id,"expected_revision":1,"text":"甲".repeat(21846)}),
        ]{
            assert!(lease.call_tool("add_note",&args).is_err());
            if let Ok(Some(parsed))=parse_tool_call(&xml("add_note",&args),&allowed){
                assert!(lease.call_tool(&parsed.name,&parsed.arguments).is_err());
            }
        }
        assert_eq!(count.load(Ordering::SeqCst),0);
        let denied=json!({"id":id,"expected_revision":1,"text":"reviewed"});
        assert!(lease.call_tool("add_note",&denied).is_err());
        let parsed=parse_tool_call(&xml("add_note",&denied),&allowed)?.context("XML write frame")?;
        assert!(lease.call_tool(&parsed.name,&parsed.arguments).is_err());
        assert_eq!(count.load(Ordering::SeqCst),2);
        assert_eq!(lib.lock().unwrap().load(&id)?.revision,1);
        assert!(parse_tool_call(&xml("update_tags",&json!({"id":id,"expected_revision":1,"tags":[]})),&allowed).is_err());
        assert!(lease.call_tool("update_tags",&json!({"id":id,"expected_revision":1,"tags":[]})).is_err());
        // Duplicate keys are rejected in the XML transport before Value is
        // constructed. The ACP strict JSON decoder applies its own parser.
        let duplicate=r#"<tool_call name="get_item" id="test-2"><arguments>{&quot;id&quot;:&quot;first&quot;,&quot;id&quot;:&quot;second&quot;}</arguments></tool_call>"#;
        assert!(parse_tool_call(duplicate,&allowed).is_err());
        lease.revoke()?;
        assert!(lease.call_tool("get_item",&args).is_err());
        Ok(())
    }
    #[test]
    fn host_revocation_invalidates_existing_clones_and_pending_reviews()->Result<()> {
        let (_tmp,_lib,id,root)=initialized()?;
        let host=ResearchHost::new(root, |_|bail!("unexpected write"))?;
        let clone=host.clone();
        let lease=host.issue(host.prepare(false,"existing")?,true)?;
        let pending=clone.prepare(false,"pending")?;
        assert!(lease.call_tool("get_item",&json!({"id":id})).is_ok());
        host.revoke_all();
        assert!(!lease.is_live());
        assert!(lease.call_tool("get_item",&json!({"id":id})).is_err());
        assert!(clone.issue(pending,true).is_err());
        assert!(clone.prepare(false,"new").is_err());
        Ok(())
    }

    #[test]
    fn native_session_consent_and_exact_direct_read()->Result<()>{
        let (_tmp,_lib,id,root)=initialized()?;
        let host=ResearchHost::new(root.clone(), |_|bail!("unexpected write"))?;
        let review=host.prepare(false,"Native agent")?;
        assert_eq!(review.scope(),"library:read");
        assert!(host.issue(review,false).is_err());
        let lease=host.issue(host.prepare(false,"Native agent")?,true)?;
        assert_eq!(lease.tool_names(),&["search_library","get_item","get_verified_excerpt","get_attachment_info","get_attachment_excerpt"]);
        let search=lease.call_tool("search_library",&json!({"query":"Native paper"}))?;
        assert_eq!(search["items"][0]["id"],id);
        let item=lease.call_tool("get_item",&json!({"id":id}))?;
        assert_eq!(item["revision"],1);
        assert!(!item.to_string().contains("/private/location"));
        assert!(!item.to_string().contains("relative_path"));
        let excerpt=lease.call_tool("get_verified_excerpt",&json!({"id":id,"expected_revision":1,"kind":"abstract","offset":0,"length":6}))?;
        assert_eq!(excerpt["text"],"原始");
        assert_eq!(excerpt["text_sha256"].as_str().unwrap().len(),64);
        assert!(lease.call_tool("get_verified_excerpt",&json!({"id":id,"expected_revision":1,"kind":"abstract","offset":1,"length":6})).is_err());
        assert!(lease.call_tool("get_item",&json!({"id":"../../tmp"})).is_err());
        assert!(lease.call_tool("add_note",&json!({"id":id,"expected_revision":1,"text":"not allowed"})).is_err());
        lease.revoke()?;
        assert!(!lease.is_live());
        assert!(lease.call_tool("get_item",&json!({"id":id})).is_err());
        Ok(())
    }
    #[test]
    fn restricted_lease_is_exact_and_overlapping_tag_mutations_fail_closed()->Result<()>{
        let (_tmp,lib,id,root)=initialized()?;
        let writer=lib.clone();
        let approves=Arc::new(AtomicBool::new(false));let permits=approves.clone();
        let review_count=Arc::new(std::sync::atomic::AtomicUsize::new(0));let count=review_count.clone();
        let host=ResearchHost::new(root,move|request|{
            count.fetch_add(1,Ordering::SeqCst);
            ensure!(permits.load(Ordering::Acquire),"explicit native approval denied");
            request.apply(&mut *writer.lock().unwrap())
        })?;
        let names=|xs:&[&str]|xs.iter().map(|s|s.to_string()).collect::<BTreeSet<_>>();
        assert!(host.prepare_restricted(true,"empty",None,&BTreeSet::new()).is_err());
        assert!(host.prepare_restricted(false,"read",None,&names(&["add_note"])).is_err());
        assert!(host.prepare_restricted(true,"unknown",None,&names(&["future_tool"])).is_err());
        let scope=ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([id.clone()])};
        assert!(host.prepare_restricted(true,"scoped",Some(scope),&names(&["add_item"])).is_err());
        let mut chosen=names(&["get_item","update_item","add_item"]);
        let review=host.prepare_restricted(true,"explicit",None,&chosen)?;
        let defs=review.tool_definitions();
        for d in defs.iter().filter(|d|matches!(d["name"].as_str(),Some("update_item"|"add_item"))){
            assert!(d["inputSchema"]["properties"].get("tags").is_none());
        }
        // A later edit to the caller's set cannot expand a pending review.
        chosen.insert("update_tags".into());chosen.insert("add_note".into());
        assert!(host.issue(host.prepare_restricted(false,"deny",None,&names(&["get_item"]))?,false).is_err());
        let lease=host.issue(review,true)?;
        assert_eq!(lease.tool_definitions(),defs.as_slice());
        assert_eq!(lease.tool_names(), &["get_item","add_item","update_item"]);
        assert!(lease.call_tool("search_library",&json!({"query":"Native paper"})).is_err());
        assert!(lease.call_tool("add_note",&json!({"id":id,"expected_revision":1,"text":"Denied"})).is_err());
        assert!(lease.call_tool("update_tags",&json!({"id":id,"expected_revision":1,"tags":["deny"]})).is_err());
        assert!(lease.call_tool("update_item",&json!({"id":id,"expected_revision":1,"title":"Denied","tags":["deny"]})).is_err());
        assert!(lease.call_tool("add_item",&json!({"title":"Denied","tags":["deny"]})).is_err());
        assert_eq!(review_count.load(Ordering::SeqCst),0);
        let args=json!({"id":id,"expected_revision":1,"title":"Allowed after review"});
        assert!(lease.call_tool("update_item",&args).is_err());
        assert_eq!(review_count.load(Ordering::SeqCst),1);
        assert_eq!(lib.lock().unwrap().load(&id)?.revision,1);
        approves.store(true,Ordering::Release);
        assert_eq!(lease.call_tool("update_item",&args)?["committed"],true);
        let now=lib.lock().unwrap().load(&id)?;assert_eq!(now.revision,2);assert!(now.metadata.tags.is_empty());
        assert_eq!(lease.call_tool("add_item",&json!({"title":"New after review"}))?["committed"],true);
        assert_eq!(review_count.load(Ordering::SeqCst),3);
        // Future grant has different ceilings; old one cannot inherit them.
        let next=host.issue(host.prepare_restricted(true,"next",None,&chosen)?,true)?;
        assert!(next.tool_names().iter().any(|n|n=="update_tags"));
        assert!(next.tool_definitions().iter().find(|d|d["name"]=="update_item").unwrap()["inputSchema"]["properties"].get("tags").is_some());
        assert!(lease.call_tool("update_tags",&json!({"id":id,"expected_revision":2,"tags":["no"]})).is_err());
        assert_eq!(next.call_tool("update_tags",&json!({"id":id,"expected_revision":2,"tags":["yes"]}))?["committed"],true);
        Ok(())
    }
    #[test]
    fn approve_native_write_and_stale_revision_denial()->Result<()>{
        let (_tmp,lib,id,root)=initialized()?;
        let lib2=lib.clone();
        let approval=Arc::new(AtomicBool::new(false));
        let approval2=approval.clone();
        let host=ResearchHost::new(root.clone(),move|request|{
            assert_eq!(request.review()["action"],"add_note");
            if !approval2.load(Ordering::Acquire){bail!("native denied");}
            assert_eq!(request.review()["new"]["text"],"reviewed text");
            request.apply(&mut *lib2.lock().unwrap())
        })?;
        let lease=host.issue(host.prepare(true,"Native agent")?,true)?;
        let args=json!({"id":id,"expected_revision":1,"text":"reviewed text"});
        assert!(lease.call_tool("add_note",&args).is_err());
        assert_eq!(lib.lock().unwrap().load(&id)?.revision,1);
        approval.store(true,Ordering::Release);
        let changed=lease.call_tool("add_note",&args)?;
        assert_eq!(changed["committed"],true);
        let m=lib.lock().unwrap().load(&id)?;
        assert_eq!(m.revision,2);assert_eq!(m.notes[0].text,"reviewed text");
        assert!(lease.call_tool("add_note",&args).is_err());
        let log=fs::read_to_string(fs::read_dir(root.join("device"))?.next().unwrap()?.path())?;
        assert!(log.contains("native_apply_approved")&&log.contains("committed"));
        assert!(!log.contains("reviewed text")&&!log.contains(&id));
        Ok(())
    }
    #[test]
    fn pending_native_write_invalidated_by_revision_change()->Result<()>{
        let (_tmp,lib,id,root)=initialized()?;
        let lib2=lib.clone();let id2=id.clone();
        let host=ResearchHost::new(root,move|request|{
            let mut writer=lib2.lock().unwrap();
            writer.add_note(&id2,"concurrent change")?;
            request.apply(&mut writer)
        })?;
        let lease=host.issue(host.prepare(true,"Native agent")?,true)?;
        assert!(lease.call_tool("add_note",&json!({"id":id,"expected_revision":1,"text":"stale"})).is_err());
        let m=lib.lock().unwrap().load(&id)?;
        assert_eq!(m.notes.len(),1);assert_eq!(m.notes[0].text,"concurrent change");
        Ok(())
    }
    #[test]
    fn revoked_pending_native_write_has_no_effect()->Result<()>{
        let (_tmp,lib,id,root)=initialized()?;
        let lease_slot=Arc::new(Mutex::new(None::<Arc<NativeResearchLease>>));
        let slot2=lease_slot.clone();let lib2=lib.clone();
        let host=ResearchHost::new(root,move|request|{
            assert!(request.is_current());
            slot2.lock().unwrap().as_ref().unwrap().revoke()?;
            assert!(!request.is_current());
            request.apply(&mut lib2.lock().unwrap())
        })?;
        let lease=Arc::new(host.issue(host.prepare(true,"Native agent")?,true)?);
        *lease_slot.lock().unwrap()=Some(lease.clone());
        assert!(lease.call_tool("add_note",&json!({"id":id,"expected_revision":1,"text":"revoked"})).is_err());
        assert_eq!(lib.lock().unwrap().load(&id)?.revision,1);
        *lease_slot.lock().unwrap()=None;
        Ok(())
    }
    #[test]
    fn concurrent_native_revocation_publishes_before_blocked_writer_lock()->Result<()>{
        use std::sync::mpsc;
        let (_tmp,lib,id,root)=initialized()?;
        let host=ResearchHost::new(root,|_|bail!("not approved"))?;
        let lease=Arc::new(host.issue(host.prepare(true,"cancellation boundary")?,true)?);
        let worker_lease=lease.clone();
        let(entered_tx,entered_rx)=mpsc::sync_channel(0);
        let(resume_tx,resume_rx)=mpsc::sync_channel(0);
        let worker=std::thread::spawn(move||{
            let held=worker_lease.authority.live.lock().unwrap();
            entered_tx.send(()).unwrap();
            resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(worker_lease.authority.check(*held).is_err(),"revocation must be visible while writer lock held");
        });
        entered_rx.recv_timeout(Duration::from_secs(5))?;
        let revoker=lease.clone();let revoke=std::thread::spawn(move||revoker.revoke());
        let deadline=Instant::now()+Duration::from_secs(5);
        while !lease.authority.cancelled.load(Ordering::Acquire){ensure!(Instant::now()<deadline,"revocation flag not published");std::thread::yield_now();}
        resume_tx.send(())?;worker.join().unwrap();revoke.join().unwrap()?;
        assert_eq!(lib.lock().unwrap().load(&id)?.revision,1);
        Ok(())
    }

}

pub mod agent_chat_catalog;
pub mod quick_assistant_lifecycle;
#[cfg(target_os="linux")]
mod quick_assistant_private_root;
#[cfg(windows)]
#[path="quick_assistant_private_windows.rs"]
mod quick_assistant_private_root;
#[cfg(target_os="macos")]
#[path="quick_assistant_private_macos.rs"]
mod quick_assistant_private_root;
pub mod independent_subagents;
pub mod independent_lazy_tools;
pub mod archive_history;

pub mod prompt_attachments;
pub mod study_ptc;
pub mod study_ptc_runtime;
pub mod study_ptc_pins;
