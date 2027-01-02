//! Actual visible mainframe task action lane. Separate from every read
//! worker and from native authority. Only explicit selected-row navigation
//! and live Send/Stop/Close are represented; never launch/approve/review.
use super::{denied,Result,Router};
use super::native_menu::{MenuLane,bounded_text,sender_source,event_source,no_additional_objects};
use super::native_notify::NotifyLane;
use super::owner_guard::{OwnerState,SurfacePermit};
use crate::protocol::{NativeTaskRequest,NativeTaskOperation,NativeTaskSelection,TaskProjection,TaskProjectionGate,parse_native_task_request,parse_task_selection,MAX_TASK_WIRE,MAX_TASK_TEXT};
use std::{cell::{Cell,RefCell},rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Instant,Duration}};
use serde_json::{Value,json};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::core::{HSTRING,PWSTR};
use wry::{WebView,WebViewExtWindows};
const TASK_TTL:Duration=Duration::from_secs(10);
const MAX_TASK_SNAPSHOT:usize=4096;
const MAX_TASK_DIRECTORY_SNAPSHOT:usize=512*1024;
const MAX_TASK_CONFIG_SNAPSHOT:usize=32*1024;

pub struct TaskJob{request:NativeTaskRequest,body:Vec<u8>,ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,read_fence:Rc<Cell<u64>>,serial:u64,document:u64,deadline:Instant,admitted:bool}
impl TaskJob{
 pub fn request(&self)->&NativeTaskRequest{&self.request}
 /// Original nested closed NativeWebviewOwnerIntent or select object.
 pub fn body(&self)->&[u8]{&self.body}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.surface.current()&&self.read_fence.get()==self.serial&&Instant::now()<self.deadline}
 pub(super) fn admitted(&self)->bool{self.admitted}
}
/// Actual owner serialized observation/receipt only. Unavailable is not
/// successful navigation/send/stop/close and never triggers automatic replay.
pub enum TaskReply{Snapshot(Vec<u8>),Receipt(Vec<u8>),Unavailable}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,serial:u64,deadline:Instant}
pub(super) struct TaskLane{
 owner:Rc<OwnerState>,enabled:bool,visible:bool,closed:bool,document:u64,
 busy:Rc<Cell<bool>>,read_fence:Rc<Cell<u64>>,queue:Option<TaskJob>,inflight:Option<Inflight>,projection:TaskProjectionGate,
}
impl TaskLane{
 pub(super) fn new(owner:Rc<OwnerState>,busy:Rc<Cell<bool>>,read_fence:Rc<Cell<u64>>)->Self{
  Self{owner,enabled:false,visible:false,closed:false,document:1,busy,read_fence,queue:None,inflight:None,projection:Default::default()}
 }
 fn active(&self)->bool{self.enabled&&self.visible&&!self.closed&&self.owner.read_current()&&self.owner.menu_surface_visible()}
 pub(super) fn enabled(&self)->bool{self.enabled}
 pub(super) fn enable(&mut self)->bool{
  if self.closed||!self.visible||!self.owner.read_current()||!self.owner.menu_surface_visible(){return false}
  self.enabled=true;true
 }
 pub(super) fn running_selection(&self)->Option<NativeTaskSelection>{
  if !self.active(){return None}self.projection.current_running_selection(self.read_fence.get()).cloned()
 }
 pub(super) fn projection_current(&self)->bool{self.active()&&self.projection.current(self.read_fence.get())}
 pub(super) fn visibility(&mut self,shown:bool){if !shown{self.disable()}self.visible=shown;}
 pub(super) fn new_document(&mut self){self.disable();self.projection.new_document();match self.document.checked_add(1){Some(v)=>self.document=v,None=>self.closed=true}}
 pub(super) fn close(&mut self){self.disable();self.visible=false;self.closed=true;}
 pub(super) fn disable(&mut self){self.invalidate();self.enabled=false;}
 pub(super) fn withdraw_actions(&mut self){self.projection.withdraw_actions();}
 pub(super) fn invalidate(&mut self){
  self.projection.clear();
  if let Some(j)=self.queue.take(){j.live.store(false,Ordering::Release);}
  if let Some(j)=self.inflight.take(){j.live.store(false,Ordering::Release);}
  self.busy.set(false);
 }
 pub(super) fn expire(&mut self){
  if self.queue.as_ref().is_some_and(|j|!j.current())||self.inflight.as_ref().is_some_and(|j|!j.live.load(Ordering::Acquire)||!j.surface.current()||j.serial!=self.read_fence.get()||Instant::now()>=j.deadline){self.invalidate();}
 }
 pub(super) fn selection_read_current(&self,serial:u64)->bool{self.active()&&!self.busy.get()&&serial==self.read_fence.get()}
 pub(super) fn offer_selection(&mut self,selection:NativeTaskSelection,serial:u64,offer_id:&str)->bool{
  self.selection_read_current(serial)&&self.projection.offer_selection(selection,serial,offer_id)
 }
 pub(super) fn confirm_offer(&mut self,selection:&NativeTaskSelection,serial:u64,offer_id:&str)->Option<(u64,SurfacePermit)>{
  if !self.active()||self.busy.get()||self.read_fence.get()!=serial{return None}
  let surface=self.owner.read_permit()?;
  if !self.projection.confirm_offer(selection,serial,offer_id){return None}Some((self.document,surface))
 }
 pub(super) fn offer_current(&self,selection:&NativeTaskSelection,serial:u64,offer_id:&str,document:u64,surface:&SurfacePermit)->bool{
  self.active()&&self.document==document&&surface.current()&&self.read_fence.get()==serial&&self.projection.offer_current(selection,serial,offer_id)
 }
 pub(super) fn publication_context(&self,p:&TaskProjection)->Option<(u64,SurfacePermit,u64)>{
  let serial=self.read_fence.get();if !self.active()||self.busy.get()||!self.projection.can_publish(p,serial){return None}
  Some((self.document,self.owner.read_permit()?,serial))
 }
 pub(super) fn publish_after_post(&mut self,p:TaskProjection,document:u64,surface:SurfacePermit,serial:u64)->bool{
  self.active()&&!self.busy.get()&&self.document==document&&surface.current()&&self.read_fence.get()==serial&&self.projection.publish(p,serial)
 }
 fn offer(&mut self,raw:Vec<u8>){
  self.expire();if !self.active()||self.busy.get(){return}
  let Some((request,payload))=parse_native_task_request(&raw)else{return};
  if !checked_payload(&request,payload){return}
  let Some(surface)=self.owner.read_permit()else{return};
  let serial=self.read_fence.get();if !self.projection.offer_request(&request,serial){return}
  self.busy.set(true);self.queue=Some(TaskJob{request,body:payload.to_vec(),ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),surface,
   read_fence:self.read_fence.clone(),serial,document:self.document,deadline:Instant::now()+TASK_TTL,admitted:false});
 }
 pub(super) fn take(&mut self)->Option<TaskJob>{
  self.expire();if !self.active(){self.disable();return None}if self.inflight.is_some(){return None}
  let job=self.queue.take()?;if !job.current()||job.document!=self.document{job.live.store(false,Ordering::Release);self.invalidate();return None}
  self.inflight=Some(Inflight{ticket:job.ticket.clone(),live:job.live.clone(),surface:job.surface.clone(),serial:job.serial,deadline:job.deadline});Some(job)
 }
 fn exact(&self,job:&TaskJob)->bool{self.active()&&job.document==self.document&&job.current()&&self.inflight.as_ref().is_some_and(|i|Arc::ptr_eq(&i.ticket,&job.ticket))}
 pub(super) fn admit(&mut self,job:&mut TaskJob)->bool{
  if job.admitted||!self.exact(job)||!self.projection.admit(&job.request,job.serial){return false}
  job.admitted=true;true
 }
 pub(super) fn same_document(&self,job:&TaskJob)->bool{self.active()&&job.document==self.document&&job.surface.current()&&job.serial==self.read_fence.get()&&Instant::now()<job.deadline}
 pub(super) fn consume(&mut self,job:&TaskJob)->bool{
  if !self.exact(job){self.expire();return false}
  self.inflight.take();job.live.store(false,Ordering::Release);self.busy.set(false);true
 }
}
fn checked_payload(request:&NativeTaskRequest,payload:&[u8])->bool{
 let Ok(v)=serde_json::from_slice::<Value>(payload)else{return false};
 if let NativeTaskRequest::Intent{operation:NativeTaskOperation::Send,..}=request{
  return v.get("text").and_then(Value::as_str).is_some_and(|s|!s.trim().is_empty()&&s.len()<=MAX_TASK_TEXT&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t')))
 }
 if let NativeTaskRequest::Intent{operation:NativeTaskOperation::ChooseModel(slot)|NativeTaskOperation::ChooseThinking(slot),..}=request{
  return v.get("choice").and_then(Value::as_u64)==Some(*slot)
 }true
}
pub(super) fn install(view:&WebView,task:Rc<RefCell<TaskLane>>,router:Rc<RefCell<Router>>,menu:Rc<RefCell<MenuLane>>,notify:Rc<RefCell<NotifyLane>>,reader_busy:Rc<Cell<bool>>,artifact_busy:Rc<std::cell::Cell<bool>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
  let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
  let active={task.borrow().active()};
  if !active||artifact_busy.get()||reader_busy.get()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
  let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();let body=bounded_text(raw,MAX_TASK_WIRE);
  if ok&&!artifact_busy.get()&&!reader_busy.get(){if let Some(body)=body{
   if router.borrow().pending.is_empty()&&!menu.borrow().intent_pending()&&!notify.borrow().intent_pending(){task.borrow_mut().offer(body.into_bytes())}
  }}Ok(())
 })),&mut token)?;}Ok(())
}
pub(super) fn checked_snapshot(bytes:&[u8])->Option<(Value,TaskProjection)>{
 if bytes.is_empty()||bytes.len()>MAX_TASK_DIRECTORY_SNAPSHOT{return None}
 let value:Value=serde_json::from_slice(bytes).ok()?;let object=value.as_object()?;
 let limit=if object.contains_key("capabilityDirectory"){MAX_TASK_DIRECTORY_SNAPSHOT}else if object.contains_key("configuration"){MAX_TASK_CONFIG_SNAPSHOT}else{MAX_TASK_SNAPSHOT};
 if !(4..=7).contains(&object.len())||bytes.len()>limit||object.keys().any(|key|!["version","type","selection","projection","display","capabilityDirectory","configuration"].contains(&key.as_str()))||
   object.get("version")?.as_u64()!=Some(1)||object.get("type")?.as_str()!=Some("nativeOwner.snapshot"){return None}
 let selection=parse_task_selection(&serde_json::to_vec(object.get("selection")?).ok()?)?;
 let p=object.get("projection")?.as_object()?;if p.len()!=8||p.get("canReviewTask")?.as_bool()?||p.get("canCancelTask")?.as_bool()?{return None}
 let projection=TaskProjection::checked(p.get("revision")?.as_u64()?,selection,p.get("kind")?.as_str()?.into(),
   p.get("canConnect")?.as_bool()?,p.get("canSend")?.as_bool()?,p.get("canStop")?.as_bool()?,p.get("canClose")?.as_bool()?)?;
 let projection=match object.get("display"){
  Some(raw)=>projection.with_display(super::native_task_display::decode(raw)?)?,None=>projection,
 };
 let projection=match object.get("capabilityDirectory"){Some(raw)=>projection.with_capability_directory(super::native_task_display::decode_directory(raw)?)?,None=>projection};
 let projection=match object.get("configuration"){Some(raw)=>projection.with_configuration(super::native_task_display::decode_configuration(raw)?)?,None=>projection};
 Some((value,projection))
}
pub(super) fn checked_receipt(job:&TaskJob,bytes:&[u8])->Option<Value>{
 if bytes.is_empty()||bytes.len()>MAX_TASK_SNAPSHOT{return None}
 let NativeTaskRequest::Intent{revision,operation,..}=job.request()else{return None};
 if !job.admitted(){return None}
 let v:Value=serde_json::from_slice(bytes).ok()?;let fields=v.as_object()?;
 if fields.len()!=2||fields.get("revision")?.as_u64()!=Some(*revision){return None}
 let outcome=fields.get("outcome")?.as_str()?;
 if outcome!="unknown"&&outcome!=match operation{NativeTaskOperation::Connect=>"review_opened",NativeTaskOperation::Send=>"prompt_admitted",NativeTaskOperation::Stop|NativeTaskOperation::Close|NativeTaskOperation::ChooseModel(_)|NativeTaskOperation::ChooseThinking(_)=>"requested"}{return None}
 Some(v)
}
pub(super) fn post(view:&WebView,value:Value)->Result<bool>{
 let web=view.webview();if !sender_source(&web){return Ok(false)}
 let snapshot=value.get("type").and_then(Value::as_str).filter(|v|*v=="workbench.task.snapshot").and_then(|_|value.get("snapshot"));
 let limit=if snapshot.and_then(|s|s.get("capabilityDirectory")).is_some(){MAX_TASK_DIRECTORY_SNAPSHOT}else if snapshot.and_then(|s|s.get("configuration")).is_some(){MAX_TASK_CONFIG_SNAPSHOT}else{MAX_TASK_SNAPSHOT};
 let wire=serde_json::to_string(&value)?;if wire.len()>limit{return Err(denied("native task response too large").into())}
 unsafe{web.PostWebMessageAsJson(&HSTRING::from(wire))?;}Ok(true)
}
pub(super) fn offered_wire(selection:Value,offer_id:&str)->Value{json!({"version":1,"type":"workbench.task.offered","selection":selection,"offerId":offer_id})}
pub(super) fn ready_wire()->Value{json!({"version":1,"type":"workbench.task.ready"})}
pub(super) fn withdraw_wire()->Value{json!({"version":1,"type":"workbench.task.withdraw"})}
pub(super) fn clear_wire()->Value{json!({"version":1,"type":"workbench.task.clear"})}
pub(super) fn snapshot_wire(snapshot:Value,request_id:Option<u64>)->Value{json!({"version":1,"type":"workbench.task.snapshot","requestId":request_id,"snapshot":snapshot})}
pub(super) fn result_wire(receipt:Value,request_id:u64)->Value{json!({"version":1,"type":"workbench.task.result","requestId":request_id,"receipt":receipt})}
pub(super) fn unavailable_wire(request_id:u64)->Value{json!({"version":1,"type":"workbench.task.unavailable","requestId":request_id})}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn rejects_fake_authority_and_checks_actual_live_snapshot(){
  let s=json!({"version":1,"type":"nativeOwner.snapshot","selection":{"kind":"independent","chatId":"12345678-aaaa-bbbb-cccc-123456789abc","catalogRevision":"1"},
    "projection":{"revision":2,"kind":"independent","canConnect":false,"canSend":true,"canStop":false,"canClose":true,"canReviewTask":false,"canCancelTask":false}});
  assert!(checked_snapshot(&serde_json::to_vec(&s).unwrap()).is_some());
  for key in ["canConnect","canReviewTask","canCancelTask"]{let mut bad=s.clone();bad["projection"][key]=json!(true);assert!(checked_snapshot(&serde_json::to_vec(&bad).unwrap()).is_none())}
  let mut disconnected=s.clone();disconnected["projection"]["canConnect"]=json!(true);
  disconnected["projection"]["canSend"]=json!(false);disconnected["projection"]["canClose"]=json!(false);
  assert!(checked_snapshot(&serde_json::to_vec(&disconnected).unwrap()).is_some());
  disconnected["projection"]["canStop"]=json!(true);
  assert!(checked_snapshot(&serde_json::to_vec(&disconnected).unwrap()).is_none());
  let mut bad=s.clone();bad["projection"]["profile"]=json!("private");assert!(checked_snapshot(&serde_json::to_vec(&bad).unwrap()).is_none());
  let request=NativeTaskRequest::Intent{request_id:1,revision:2,operation:NativeTaskOperation::Send};let p=serde_json::to_vec(&json!({"text":"a".repeat(MAX_TASK_TEXT+1)})).unwrap();
  assert!(!checked_payload(&request,&p));assert!(!checked_payload(&request,br#"{"text":"\u0000"}"#));assert!(checked_payload(&request,br#"{"text":"new\nline"}"#));
 }
}
