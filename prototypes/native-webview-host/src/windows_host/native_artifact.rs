//! Physical native artifact job: separate busy bit, exact current task
//! publication, no custom HTTP or access to the workspace. The actual
//! owner holds and verifies the reviewed workspace receipt.
use super::*;
use super::native_menu::{sender_source,event_source,no_additional_objects,bounded_text};
use crate::protocol::{ArtifactIntent,ArtifactOperation,ArtifactProjection,ArtifactChoice,ArtifactGate,NativeTaskSelection,parse_artifact_intent,parse_task_selection,canonical_uuid,MAX_ARTIFACT_REQUEST};
use serde_json::{Value,json};
use std::cell::Cell;
use webview2_com::WebMessageReceivedEventHandler;
const TTL:Duration=Duration::from_secs(10);
const MAX_PROJECTION:usize=128*1024;
const MAX_PAYLOAD:usize=450*1024;
const MAX_REPLY:usize=512*1024;
type Expected=BTreeMap<String,(Value,Option<String>)>;
pub struct ArtifactJob{intent:ArtifactIntent,selection:NativeTaskSelection,expected_ref:Value,expected_before:Option<String>,ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,read_fence:Rc<Cell<u64>>,serial:u64,document:u64,deadline:Instant,admitted:bool}
impl ArtifactJob{
 pub fn intent(&self)->&ArtifactIntent{&self.intent}
 pub fn selection(&self)->&NativeTaskSelection{&self.selection}
 pub fn admitted(&self)->bool{self.admitted}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.surface.current()&&self.read_fence.get()==self.serial&&Instant::now()<self.deadline}
}
pub enum ArtifactReply{Document(Vec<u8>),Diff(Vec<u8>),Unavailable}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,serial:u64,deadline:Instant,selection:NativeTaskSelection}
pub(super) struct ArtifactLane{owner:Rc<OwnerState>,task:Rc<RefCell<TaskLane>>,visible:bool,closed:bool,document:u64,busy:Rc<Cell<bool>>,read_fence:Rc<Cell<u64>>,queue:Option<ArtifactJob>,inflight:Option<Inflight>,gate:ArtifactGate,expected:Expected}
impl ArtifactLane{
 pub(super) fn new(owner:Rc<OwnerState>,task:Rc<RefCell<TaskLane>>,busy:Rc<Cell<bool>>,read_fence:Rc<Cell<u64>>)->Self{Self{owner,task,visible:false,closed:false,document:1,busy,read_fence,queue:None,inflight:None,gate:Default::default(),expected:Default::default()}}
 pub(super) fn selected(&self)->Option<NativeTaskSelection>{if self.closed||!self.visible||!self.owner.read_current()||!self.owner.menu_surface_visible(){return None}self.task.borrow().running_selection()}
 fn active(&self)->bool{self.selected().is_some()}
 pub(super) fn visibility(&mut self,shown:bool){if !shown{self.invalidate()}self.visible=shown;}
 pub(super) fn new_document(&mut self){self.invalidate();self.gate.new_document();match self.document.checked_add(1){Some(v)=>self.document=v,None=>self.closed=true}}
 pub(super) fn close(&mut self){self.invalidate();self.visible=false;self.closed=true;}
 pub(super) fn invalidate(&mut self){
  self.gate.clear();self.expected.clear();
  if let Some(j)=self.queue.take(){j.live.store(false,Ordering::Release);}
  if let Some(j)=self.inflight.take(){j.live.store(false,Ordering::Release);}
  self.busy.set(false);
 }
 pub(super) fn expire(&mut self){
  let selection=self.selected();
  if selection.as_ref().is_none_or(|s|!self.gate.current(self.read_fence.get(),s))||self.queue.as_ref().is_some_and(|j|!j.current()||selection.as_ref()!=Some(&j.selection))||
   self.inflight.as_ref().is_some_and(|j|!j.live.load(Ordering::Acquire)||!j.surface.current()||j.serial!=self.read_fence.get()||Instant::now()>=j.deadline||selection.as_ref()!=Some(&j.selection)){self.invalidate()}
 }
 pub(super) fn publication_context(&self,p:&ArtifactProjection)->Option<(u64,SurfacePermit,u64)>{
  let serial=self.read_fence.get();let selection=self.selected()?;
  if self.busy.get()||!self.gate.can_publish(p,serial,&selection){return None}
  Some((self.document,self.owner.read_permit()?,serial))
 }
 pub(super) fn publish_after_post(&mut self,p:ArtifactProjection,expected:Expected,document:u64,surface:SurfacePermit,serial:u64)->bool{
  if self.busy.get()||document!=self.document||!surface.current()||serial!=self.read_fence.get(){return false}
  let Some(selection)=self.selected()else{return false};
  if !self.gate.publish(p,serial,&selection){return false}self.expected=expected;true
 }
 pub(super) fn publication_current(&self)->bool{self.selected().is_some_and(|s|self.gate.current(self.read_fence.get(),&s))}
 fn offer(&mut self,raw:&[u8]){
  self.expire();if self.busy.get(){return}
  let Some(intent)=parse_artifact_intent(raw)else{return};
  let Some(selection)=self.selected()else{return};
  let serial=self.read_fence.get();
  let Some((expected_ref,expected_before))=self.expected.get(&intent.choice).cloned()else{self.invalidate();return};
  let Some(surface)=self.owner.read_permit()else{return};
  if !self.gate.offer(&intent,serial,&selection){self.invalidate();return}
  self.busy.set(true);self.queue=Some(ArtifactJob{intent,selection,expected_ref,expected_before,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),surface,read_fence:self.read_fence.clone(),serial,document:self.document,deadline:Instant::now()+TTL,admitted:false});
 }
 pub(super) fn take(&mut self)->Option<ArtifactJob>{
  self.expire();if self.inflight.is_some(){return None}
  let job=self.queue.take()?;
  if !job.current()||job.document!=self.document||self.selected().as_ref()!=Some(&job.selection){job.live.store(false,Ordering::Release);self.invalidate();return None}
  self.inflight=Some(Inflight{ticket:job.ticket.clone(),live:job.live.clone(),surface:job.surface.clone(),serial:job.serial,deadline:job.deadline,selection:job.selection.clone()});Some(job)
 }
 pub(super) fn reply_current(&self,job:&ArtifactJob)->bool{job.current()&&job.document==self.document&&self.selected().as_ref()==Some(&job.selection)&&self.gate.current(job.serial,&job.selection)&&self.inflight.as_ref().is_some_and(|i|Arc::ptr_eq(&i.ticket,&job.ticket))}
 pub(super) fn admit(&mut self,job:&mut ArtifactJob)->bool{
  if job.admitted||!self.reply_current(job)||!self.gate.admit(&job.intent,job.serial,&job.selection){return false}job.admitted=true;true
 }
 pub(super) fn consume_after_post(&mut self,job:&ArtifactJob,success:bool)->bool{
  if !success||!self.reply_current(job){self.invalidate();return false}
  self.inflight.take();job.live.store(false,Ordering::Release);self.busy.set(false);true
 }
}
pub(super) fn install(view:&WebView,lane:Rc<RefCell<ArtifactLane>>,router:Rc<RefCell<Router>>,menu:Rc<RefCell<MenuLane>>,notify:Rc<RefCell<NotifyLane>>,reader_busy:Rc<Cell<bool>>,task_busy:Rc<Cell<bool>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
  let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
  if reader_busy.get()||task_busy.get()||!lane.borrow().active()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
  let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();let body=bounded_text(raw,MAX_ARTIFACT_REQUEST);
  if ok&&!reader_busy.get()&&!task_busy.get(){if let Some(body)=body{if router.borrow().pending.is_empty()&&!menu.borrow().intent_pending()&&!notify.borrow().intent_pending(){lane.borrow_mut().offer(body.as_bytes())}}}Ok(())
 })),&mut token)?;}Ok(())
}
fn digest(v:&Value)->bool{v.as_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)))}
fn text(v:&Value,max:usize)->bool{v.as_str().is_some_and(|s|s.len()<=max&&!s.contains('\0'))}
fn exact(v:&Value,keys:&[&str])->bool{v.as_object().is_some_and(|o|o.len()==keys.len()&&keys.iter().all(|k|o.contains_key(*k)))}
fn valid_relative_path(v:&Value)->bool{v.as_str().is_some_and(|s|!s.is_empty()&&s.len()<=1024&&!s.contains(['\\',':','\0'])&&!s.chars().any(char::is_control)&&s.split('/').all(|p|!p.is_empty()&&p!="."&&p!=".."))}
fn checked_reference(v:&Value,project:&str,generation:&str)->Option<bool>{
 if !exact(v,&["projectId","receiptId","file","kind","documentHandle","actions"])||v["projectId"].as_str()!=Some(project)||!canonical_uuid(v["receiptId"].as_str()?,false){return None}
 let file=&v["file"];let handle=v["documentHandle"].as_str()?;let workspace=file["workspaceId"].as_str()?;
 if !exact(file,&["workspaceId","generation","relativePath","sha256"])||file["generation"].as_u64()?.to_string()!=generation||!digest(&file["sha256"])||!valid_relative_path(&file["relativePath"])||
   ![workspace,handle].iter().all(|s|(16..=128).contains(&s.len())&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')){return None}
 let kind=v["kind"].as_str()?;if !matches!(kind,"source"|"svg"|"html"){return None}
 let actions=v["actions"].as_array()?;if actions.as_slice()==[json!("open")]{return Some(false)}
 (matches!(kind,"svg"|"html")&&actions.as_slice()==[json!("open"),json!("preview")]).then_some(true)
}
pub(super) fn checked_projection(bytes:&[u8],serial:u64)->Option<(Value,ArtifactProjection,Expected)>{
 if bytes.is_empty()||bytes.len()>MAX_PROJECTION{return None}
 let value:Value=serde_json::from_slice(bytes).ok()?;
 if !exact(&value,&["version","type","owner","lineage","viewRevision","selection","choices"])||value["version"]!=1||value["type"]!="nativeArtifact.snapshot"{return None}
 let selection=parse_task_selection(&serde_json::to_vec(&value["selection"]).ok()?)?;
 let NativeTaskSelection::Task{project_id,generation,..}=&selection else{return None};
 let choices=value["choices"].as_array()?;if choices.is_empty()||choices.len()>64{return None}
 let mut expected=Expected::new();let mut rows=Vec::new();
 for choice in choices{
  if !exact(choice,&["id","artifact"])&&!exact(choice,&["id","artifact","beforeSha256"]){return None}
  let id=choice["id"].as_str()?.to_owned();let preview=checked_reference(&choice["artifact"],project_id,generation)?;
  let before=if choice.get("beforeSha256").is_some(){if !digest(&choice["beforeSha256"]){return None}Some(choice["beforeSha256"].as_str()?.to_owned())}else{None};
  if expected.values().any(|(a,_)|a["documentHandle"]==choice["artifact"]["documentHandle"]||a["receiptId"]==choice["artifact"]["receiptId"]){return None}
  if expected.insert(id.clone(),(choice["artifact"].clone(),before.clone())).is_some(){return None}
  rows.push(ArtifactChoice{id,preview,diff:before.is_some()});
 }
 let projection=ArtifactProjection::checked(serial,selection,value["owner"].as_str()?.into(),value["lineage"].as_str()?.into(),value["viewRevision"].as_u64()?,rows)?;
 Some((value,projection,expected))
}
fn checked_payload(job:&ArtifactJob,bytes:&[u8],diff:bool)->Option<Value>{
 if !job.admitted||bytes.is_empty()||bytes.len()>MAX_PAYLOAD{return None}
 let v:Value=serde_json::from_slice(bytes).ok()?;let NativeTaskSelection::Task{project_id,task_id,..}=&job.selection else{return None};
 if v["projectId"].as_str()!=Some(project_id.as_str())||v["taskId"].as_str()!=Some(task_id.as_str())||v["viewRevision"].as_u64()!=Some(job.intent.view_revision)||v["artifact"]!=job.expected_ref{return None}
 if diff{
  if job.intent.operation!=ArtifactOperation::Diff||!exact(&v,&["projectId","taskId","viewRevision","artifact","beforeText","afterText","beforeSha256"])||
    v["beforeSha256"].as_str()!=job.expected_before.as_deref()||!digest(&v["beforeSha256"])||!text(&v["beforeText"],64*1024)||!text(&v["afterText"],64*1024){return None}
 }else{
  if !text(&v["sourceText"],64*1024){return None}
  match job.intent.operation{
   ArtifactOperation::Open if exact(&v,&["projectId","taskId","viewRevision","artifact","sourceText"])=>{},
   ArtifactOperation::Preview if exact(&v,&["projectId","taskId","viewRevision","artifact","sourceText","rendered"])&&v["rendered"].is_object()=>{},
   ArtifactOperation::Preview if exact(&v,&["projectId","taskId","viewRevision","artifact","sourceText","previewUnavailable"])&&v["previewUnavailable"]==true=>{},
   _=>return None,
  }
 }Some(v)
}
pub(super) fn result_wire(job:&ArtifactJob,reply:ArtifactReply)->(Value,bool){
 let payload=match reply{ArtifactReply::Document(bytes)=>checked_payload(job,&bytes,false).map(|v|("document",v)),ArtifactReply::Diff(bytes)=>checked_payload(job,&bytes,true).map(|v|("diff",v)),ArtifactReply::Unavailable=>None};
 let (outcome,content)=payload.map_or(("unavailable",None),|(kind,v)|(kind,Some(v)));
 let mut wire=json!({"version":1,"type":"workbench.artifact.result","requestId":job.intent.request_id,"owner":job.intent.owner,"viewRevision":job.intent.view_revision,"choice":job.intent.choice,"operation":job.intent.operation.wire(),"outcome":outcome});
 let success=content.is_some();if let Some(content)=content{wire["payload"]=content;} (wire,success)
}
/// The only renderer display continuity stamp, copied exclusively from
/// an actual posted host publication. It is not used to permit any request.
#[derive(Clone,Debug,Eq,PartialEq)]
pub(super) struct PresentationStamp{pub(super) owner:String,pub(super) lineage:String,pub(super) revision:u64}
impl PresentationStamp{
 pub(super) fn from_projection(p:&ArtifactProjection)->Self{Self{owner:p.owner.clone(),lineage:p.lineage.clone(),revision:p.revision}}
 pub(super) fn clear_wire(&self)->Value{json!({"version":1,"type":"workbench.artifact.clear","owner":self.owner,"lineage":self.lineage,"viewRevision":self.revision})}
 pub(super) fn withdraw_wire(&self,historical:bool)->Value{json!({"version":1,"type":"workbench.artifact.withdraw","owner":self.owner,"lineage":self.lineage,"viewRevision":self.revision,"mode":if historical{"historical"}else{"refresh"}})}
}
pub(super) fn post(view:&WebView,value:Value)->Result<bool>{
 if !sender_source(&view.webview()){return Ok(false)}let wire=serde_json::to_string(&value)?;
 if wire.len()>MAX_REPLY{return Err(denied("native artifact wire too large").into())}
 unsafe{view.webview().PostWebMessageAsJson(&HSTRING::from(wire))?;}Ok(true)
}
