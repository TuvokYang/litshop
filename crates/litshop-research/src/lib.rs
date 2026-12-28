//! In-process native research tools. No HTTP, MCP, bearer, or external process authority.
use anyhow::{anyhow, bail, ensure, Context, Result};
mod scope;
pub use scope::{ResearchScopeRequest,MAX_RESEARCH_SCOPE_ITEMS,MAX_RESEARCH_SCOPE_COLLECTIONS};
use scope::{GrantedScope,EffectiveScope};
mod attachment_source;
use attachment_source::{AgentAttachmentIdentity,AgentAttachmentSelection,AgentAttachmentInfo,AgentAttachmentSnapshot,
    capture_attachment_info,capture_attachment_excerpt,revalidate_attachment_info,revalidate_attachment_excerpt};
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
    handler:Box<dyn Fn(ResearchWriteRequest)->Result<Value>+Send+Sync>,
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
pub struct ResearchGrantReview{host:Arc<Host>,write:bool,label:String,scope:GrantedScope,defs:Vec<Value>,deadline:Instant}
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
    pub fn new(root:PathBuf,handler:impl Fn(ResearchWriteRequest)->Result<Value>+Send+Sync+'static)->Result<Self>{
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
        Ok(Self(Arc::new(Host{root,root_id,units_id,device_id,audit:Mutex::new(file),faulted:AtomicBool::new(false),handler:Box::new(handler)})))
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
    fn prepare_review(&self,write:bool,session_label:&str,scope:GrantedScope,names:Option<&BTreeSet<String>>)->Result<ResearchGrantReview>{
        self.0.current()?;ensure!(!session_label.trim().is_empty()&&session_label.len()<=128&&!session_label.chars().any(char::is_control),"invalid research session label");
        let mut defs=catalog(write,scope.is_library());
        if let Some(names)=names{
            ensure!(!names.is_empty()&&names.len()<=64&&names.iter().all(|n|defs.iter().any(|d|d["name"].as_str()==Some(n.as_str()))),"native tool selection is empty or unavailable");
            defs.retain(|d|d["name"].as_str().is_some_and(|n|names.contains(n)));
            // Metadata edits and creation also accept tags. Disabling the
            // tag tool must not be bypassed through overlapping fields.
            if !names.contains("update_tags"){
                for d in defs.iter_mut().filter(|d|matches!(d["name"].as_str(),Some("update_item"|"add_item"))){
                    d["inputSchema"]["properties"].as_object_mut().expect("catalog object").remove("tags");
                }
            }
        }
        let write=defs.iter().any(|d|d["name"].as_str().is_some_and(is_write_tool));
        Ok(ResearchGrantReview{host:self.0.clone(),write,label:session_label.into(),scope,defs,deadline:Instant::now()+Duration::from_secs(180)})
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
        let names:Vec<String>=defs.iter().map(|v|v["name"].as_str().expect("catalog name").to_owned()).collect();
        for name in &names{self.0.audit(&id,name,"consent_granted")?;}
        ensure!(Instant::now()<review.deadline,"research review expired recording exact tools");
        Ok(NativeResearchLease{authority:Arc::new(Authority{host:self.0.clone(),id,write:review.write,scope:review.scope,names:names.iter().cloned().collect(),deadline:Instant::now()+Duration::from_secs(3600),live:Mutex::new(true)}),defs,names})
    }
}
struct Authority{host:Arc<Host>,id:String,write:bool,scope:GrantedScope,names:BTreeSet<String>,deadline:Instant,live:Mutex<bool>}
impl Authority{
    fn check(&self,live:bool)->Result<()>{ensure!(live&&Instant::now()<self.deadline,"research authorization expired");self.host.current()}
}
enum ReadWitness {
    Source(AgentSourceSnapshot),
    AttachmentInfo(String,AgentAttachmentInfo),
    AttachmentExcerpt(String,AgentAttachmentSnapshot),
}
pub struct NativeResearchLease{authority:Arc<Authority>,defs:Vec<Value>,names:Vec<String>}
impl NativeResearchLease{
    pub fn tool_definitions(&self)->&[Value]{&self.defs}
    pub fn tool_names(&self)->&[String]{&self.names}
    pub fn is_live(&self)->bool{self.authority.live.lock().ok().is_some_and(|l|self.authority.check(*l).is_ok())}
    pub fn revoke(&self)->Result<()>{
        let mut l=self.authority.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;
        if *l{*l=false;self.authority.host.audit(&self.authority.id,"consent","revoked")?;}Ok(())
    }
    pub fn call_tool(&self,name:&str,args:&Value)->Result<Value>{
        let a=&self.authority;
        ensure!(a.names.contains(name)&&args.is_object()&&serde_json::to_vec(args)?.len()<=CAP,"native tool denied");
        {let l=a.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;a.check(*l)?;a.host.audit(&a.id,name,"request")?;}
        let result=self.run(name,args);
        let l=a.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;
        a.check(*l)?;
        a.host.audit(&a.id,name,if result.is_ok(){"result_prepared"}else{"denied_or_error"})?;
        let (v,witnesses,source)=result.map_err(|_|anyhow!("native tool failed or denied; inspect current state before retrying"))?;
        ensure!(serde_json::to_vec(&v)?.len()<=CAP,"native result too large");
        // Re-resolve the current collection definitions and re-prove every
        // returned witness after the native approval/audit path. A removed
        // member or revoked grant cannot leak a previously prepared result.
        let late=(||->Result<()>{
            let reader=LibraryReader::open(&a.host.root)?;
            let scope=a.scope.effective(&reader)?;
            if !witnesses.is_empty(){verify_current(&reader,&scope,&witnesses)?;}
            if let Some(source)=source{
                let (approved,keys)=scope.exact_params();
                match source{
                    ReadWitness::Source(s)=>{scope.ensure_id(&s.selection.unit_id)?;reader.revalidate_agent_source_exact(&s,approved,keys)?;}
                    ReadWitness::AttachmentInfo(id,s)=>{scope.ensure_id(&id)?;revalidate_attachment_info(&reader,&s,approved,keys)?;}
                    ReadWitness::AttachmentExcerpt(id,s)=>{scope.ensure_id(&id)?;revalidate_attachment_excerpt(&reader,&s,approved,keys)?;}
                }
            }
            ensure!(a.scope.effective(&reader)?.live_keys==scope.live_keys,"live collection scope changed before result release");
            Ok(())
        })();
        if late.is_err(){a.host.audit(&a.id,name,"stale_denied")?;bail!("native source or current scope changed before release");}
        a.check(*l)?;
        Ok(v)
    }
    fn run(&self,name:&str,args:&Value)->Result<(Value,Vec<UnitManifest>,Option<ReadWitness>)>{
        let a=&self.authority;
        let r=LibraryReader::open(&a.host.root)?;
        let scope=a.scope.effective(&r)?;
        match name{
            "search_library"=>{
                keys(args,&["query"])?;let q=string(args,"query",1024)?;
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
            "get_item"=>{
                keys(args,&["id"])?;let m=exact(&r,&scope,&string(args,"id",128)?)?;let data=project(&m);verify_current(&r,&scope,std::slice::from_ref(&m))?;Ok((data,vec![m],None))
            }
            "get_verified_excerpt"=>{
                keys(args,&["id","expected_revision","kind","source_id","comment","offset","length"])?;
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
            "get_attachment_info"|"get_attachment_excerpt"=>{
                let excerpt=name=="get_attachment_excerpt";
                let allowed:&[&str]=if excerpt{&["id","expected_revision","attachment_id","version","sha256","segment","offset","length"]}else{&["id","expected_revision","attachment_id","version","sha256"]};
                keys(args,allowed)?;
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
                    let snapshot=capture_attachment_excerpt(&r,&selection,approved,keys)?;
                    Ok((serde_json::to_value(&snapshot)?,vec![],Some(ReadWitness::AttachmentExcerpt(id,snapshot))))
                }else{
                    let snapshot=capture_attachment_info(&r,&identity,approved,keys)?;
                    Ok((serde_json::to_value(&snapshot)?,vec![],Some(ReadWitness::AttachmentInfo(id,snapshot))))
                }
            }
            "add_note"|"update_tags"|"update_item"|"add_item"=>{
                ensure!(a.write&&a.names.contains(name),"write not approved");
                ensure!(!matches!(name,"update_item"|"add_item")||args.get("tags").is_none()||a.names.contains("update_tags"),"tag replacement tool not approved");
                let request=plan(a.clone(),&r,&scope,name,args)?;
                let intended_id=request.id.clone();
                let intended_revision=request.expected.map(|(r,_)|r.checked_add(1).context("revision overflow")).transpose()?.unwrap_or(1);
                let result=(a.host.handler)(request)?;
                ensure!(result["committed"]==true,"native writer did not report commit");
                let id=string(&result,"id",128)?;
                ensure!(intended_id.as_ref().is_none_or(|expected|expected==&id)
                    &&result["revision"].as_u64()==Some(intended_revision),"native write witness differs");
                // The result of a committed write is itself in scope, even
                // after the asynchronous reviewed mutation. If a native
                // caller changed membership/revision again, fail closed;
                // caller must inspect current state before retrying.
                let after=a.scope.effective(&r)?;
                let m=exact(&r,&after,&id)?;
                ensure!(m.revision==intended_revision,"native write changed after commit");
                Ok((json!({"id":m.id,"revision":m.revision,"committed":true}),vec![m],None))
            }
            _=>bail!("unsupported tool"),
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
fn keys(args:&Value,allowed:&[&str])->Result<()>{ensure!(args.as_object().is_some_and(|m|m.keys().all(|k|allowed.contains(&k.as_str()))),"unknown argument");Ok(())}
fn string(a:&Value,k:&str,limit:usize)->Result<String>{let s=a[k].as_str().context("invalid text argument")?;ensure!(s.len()<=limit&&!s.contains('\0'),"invalid text length");Ok(s.to_owned())}
fn positive(a:&Value,key:&str)->Result<u64>{let v=a[key].as_u64().context("invalid positive integer argument")?;ensure!(v>0,"integer must be positive");Ok(v)}
fn tags(a:&Value)->Result<Vec<String>>{let list=a["tags"].as_array().context("invalid tags")?;ensure!(list.len()<=128,"tag count");list.iter().map(|v|{let s=v.as_str().context("invalid tag")?;ensure!(!s.trim().is_empty()&&s.len()<=256&&!s.chars().any(char::is_control),"invalid tag");Ok(s.to_owned())}).collect()}
enum Edit{Note(String),Fields(Option<String>,Metadata),Create(String,Metadata)}
pub struct ResearchWriteRequest{authority:Arc<Authority>,tool:String,id:Option<String>,expected:Option<(u64,[u8;32])>,edit:Edit,review:Value,deadline:Instant}
impl ResearchWriteRequest{
    pub fn review(&self)->&Value{&self.review}
    pub fn apply(self,library:&mut Library)->Result<Value>{
        let a=&self.authority;let l=a.live.lock().map_err(|_|anyhow!("authorization unavailable"))?;
        a.check(*l)?;ensure!(a.write&&a.names.contains(&self.tool)&&Instant::now()<self.deadline&&library.root()==a.host.root,"stale native write review");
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
        a.host.audit(&a.id,&self.tool,"native_apply_approved")?;
        // The audit fsync may block. Repeat the exact current authority check
        // immediately afterward, before invoking the sole native writer.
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
        let id=match self.edit{
            Edit::Note(text)=>{let id=self.id.context("review ID missing")?;library.add_note(&id,&text)?;id}
            Edit::Fields(title,meta)=>{let id=self.id.context("review ID missing")?;library.set_item_fields(&id,self.expected.unwrap().0,title.as_deref(),meta)?;id}
            Edit::Create(title,meta)=>library.create_with_metadata(&title,meta)?,
        };
        let m=library.load(&id)?;
        a.host.audit(&a.id,&self.tool,"committed")?;
        Ok(json!({"id":m.id,"revision":m.revision,"committed":true}))
    }
}
fn patch(a:&Value,m:&mut Metadata)->Result<()>{
    for (key,dst) in [("doi",&mut m.doi),("date",&mut m.date),("publication",&mut m.publication),("item_type",&mut m.item_type),("abstract_text",&mut m.abstract_text)]{
        if let Some(v)=a.get(key){*dst=if v.is_null(){None}else{Some(string(a,key,8192)?)};}
    }
    if a.get("tags").is_some(){m.tags=tags(a)?;}Ok(())
}
fn plan(a:Arc<Authority>,r:&LibraryReader,scope:&EffectiveScope<'_>,name:&str,args:&Value)->Result<ResearchWriteRequest>{
    let (id,expected,edit,review)=if name=="add_item"{
        ensure!(a.scope.is_library(),"creation requires whole-library approval");
        keys(args,&["title","doi","date","publication","item_type","abstract_text","tags"])?;
        let title=string(args,"title",8192)?;ensure!(!title.trim().is_empty(),"title required");
        let mut meta=Metadata::default();patch(args,&mut meta)?;
        (None,None,Edit::Create(title,meta),json!({"action":name,"new":args}))
    }else{
        let id=string(args,"id",128)?;let m=exact(r,scope,&id)?;
        let rev=args["expected_revision"].as_u64().context("expected revision required")?;
        ensure!(rev==m.revision,"stale item");
        let edit=match name{
            "add_note"=>{keys(args,&["id","expected_revision","text"])?;let text=string(args,"text",65536)?;ensure!(!text.trim().is_empty(),"note required");Edit::Note(text)}
            "update_tags"=>{keys(args,&["id","expected_revision","tags"])?;let mut meta=m.metadata.clone();meta.tags=tags(args)?;Edit::Fields(None,meta)}
            "update_item"=>{keys(args,&["id","expected_revision","title","doi","date","publication","item_type","abstract_text","tags"])?;ensure!(args.as_object().unwrap().len()>2,"no metadata fields provided");let mut meta=m.metadata.clone();patch(args,&mut meta)?;let title=if args.get("title").is_some(){let t=string(args,"title",8192)?;ensure!(!t.trim().is_empty(),"title required");Some(t)}else{None};Edit::Fields(title,meta)}
            _=>bail!("unsupported mutation"),
        };
        let mut old=json!({"title":m.title,"tags":m.metadata.tags,"doi":m.metadata.doi,"date":m.metadata.date,"publication":m.metadata.publication,"item_type":m.metadata.item_type,"abstract_text":m.metadata.abstract_text});
        old.as_object_mut().unwrap().retain(|k,_|args.get(k).is_some()||k=="title");
        let review=json!({"action":name,"id":id,"expected_revision":rev,"old":old,"new":args});
        (Some(id),Some((rev,digest(&m)?)),edit,review)
    };
    ensure!(serde_json::to_vec(&review)?.len()<=CAP,"review too large");
    Ok(ResearchWriteRequest{authority:a,tool:name.into(),id,expected,edit,review,deadline:Instant::now()+Duration::from_secs(120)})
}
fn is_write_tool(name:&str)->bool{matches!(name,"add_note"|"update_tags"|"update_item"|"add_item")}
fn tool(name:&str,desc:&str,props:Value,required:&[&str])->Value{json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}})}
/// Read-only public catalog for the native settings view. These schemas
/// describe possible capabilities; they carry no library scope or authority.
pub fn research_tool_catalog(write:bool,whole_library:bool)->Vec<Value>{catalog(write,whole_library)}
fn catalog(write:bool,whole_library:bool)->Vec<Value>{
    let id=json!({"type":"string","maxLength":128});
    let rev=json!({"type":"integer","minimum":1});
    let tags=json!({"type":"array","maxItems":128,"items":{"type":"string","maxLength":256}});
    let mut out=vec![
        tool("search_library","Search visible literature and sources; bounded 32 results.",json!({"query":{"type":"string","maxLength":1024}}),&["query"]),
        tool("get_item","Read verified current literature metadata, notes and annotations, without paths.",json!({"id":id}),&["id"]),
        tool("get_verified_excerpt","Read byte-exact bounded UTF-8 excerpt from title, abstract, note or annotation at current revision; no arbitrary paths. Use source_id for note/annotation, comment to select annotation comment.",json!({"id":id,"expected_revision":rev,"kind":{"type":"string","enum":["title","abstract","note","annotation"]},"source_id":id,"comment":{"type":"boolean"},"offset":{"type":"integer","minimum":0},"length":{"type":"integer","minimum":1,"maximum":65536}}),&["id","expected_revision","kind","offset","length"]),
        tool("get_attachment_info","Inspect exact attachment at current item revision, version and SHA-256. Verify source type, available segments and extraction coverage; no paths. A missing extractor or unsupported source is reported with explicit availability, never invented.",json!({"id":id,"expected_revision":rev,"attachment_id":id,"version":rev,"sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"}}),&["id","expected_revision","attachment_id","version","sha256"]),
        tool("get_attachment_excerpt","Read verified bounded UTF-8 attachment text at exact current revision, attachment version and source SHA-256. Segment is one-based page/chapter/section/cue when required; byte offset and length refer to the extracted text, not the binary source. Report actual source kind and coverage; no invented quotes or arbitrary paths.",json!({"id":id,"expected_revision":rev,"attachment_id":id,"version":rev,"sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"},"segment":rev,"offset":{"type":"integer","minimum":0},"length":{"type":"integer","minimum":1,"maximum":65536}}),&["id","expected_revision","attachment_id","version","sha256","offset","length"]),
    ];
    if write{
        out.push(tool("add_note","Propose exact note write; native confirmation required.",json!({"id":id,"expected_revision":rev,"text":{"type":"string","maxLength":65536}}),&["id","expected_revision","text"]));
        out.push(tool("update_tags","Propose replacing tags; native confirmation required.",json!({"id":id,"expected_revision":rev,"tags":tags}),&["id","expected_revision","tags"]));
        let mut fields=json!({"title":{"type":"string","maxLength":8192},"tags":tags});
        for k in ["doi","date","publication","item_type","abstract_text"]{fields[k]=json!({"type":["string","null"],"maxLength":8192});}
        if whole_library{out.push(tool("add_item","Propose adding literature; native confirmation required.",fields.clone(),&["title"]));}
        fields["id"]=id;fields["expected_revision"]=rev;
        out.push(tool("update_item","Propose metadata/title change at exact revision; native confirmation required.",fields,&["id","expected_revision"]));
    }out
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
            slot2.lock().unwrap().as_ref().unwrap().revoke()?;
            request.apply(&mut lib2.lock().unwrap())
        })?;
        let lease=Arc::new(host.issue(host.prepare(true,"Native agent")?,true)?);
        *lease_slot.lock().unwrap()=Some(lease.clone());
        assert!(lease.call_tool("add_note",&json!({"id":id,"expected_revision":1,"text":"revoked"})).is_err());
        assert_eq!(lib.lock().unwrap().load(&id)?.revision,1);
        *lease_slot.lock().unwrap()=None;
        Ok(())
    }
}
