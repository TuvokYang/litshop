//! Separate, presentation-only Notify lane on the actual WebView2 top-level
//! document. No generic RPC, no daemon mutation, no arbitrary message string.
use super::{denied,Result};
use super::native_menu::{bounded_text,sender_source,event_source,no_additional_objects};
use super::owner_guard::{OwnerState,SurfacePermit};
use crate::protocol::{NativeNotifyRequest,NativeNotifyCommand,NotifyReceipt,NotifyProjectionGate,parse_native_notify_request,MAX_NOTIFY_BODY,MAX_NOTIFY_REPLY,notify_decimal};
use std::{cell::RefCell,collections::{VecDeque,BTreeSet},rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::core::{HSTRING,PWSTR};
use wry::{WebView,WebViewExtWindows};
use serde_json::{Value,json};
const MAX_PENDING:usize=4;
const NOTIFY_TTL:Duration=Duration::from_secs(10);
pub struct NotifyJob{
 request:NativeNotifyRequest,ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,document:u64,deadline:Instant,admitted:bool,
}
impl NotifyJob{
 pub fn request(&self)->&NativeNotifyRequest{&self.request}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.surface.current()&&Instant::now()<self.deadline}
 pub(super) fn admitted(&self)->bool{self.admitted}
 /// Reconstruct only the exact typed NativeNotifyBridge owner intent. No
 /// arbitrary renderer field survives the private transport parser.
 pub fn intent_body(&self)->Option<Vec<u8>>{
  let NativeNotifyRequest::Intent{intent,..}=&self.request else{return None};
  let command=match intent.command(){NativeNotifyCommand::Remove(id)=>json!({"kind":"remove","id":id.to_string()}),c=>json!({"kind":c.kind()})};
  serde_json::to_vec(&json!({"version":1,"scope":intent.scope(),"epoch":intent.epoch().to_string(),"revision":intent.revision().to_string(),"command":command})).ok()
 }
}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,deadline:Instant,intent:bool}
/// Actual native owner supplies its existing exact sanitized NativeNotifyView,
/// serialized as the bare snapshot bytes. Unavailable never means empty or success.
pub enum NotifyReply{Snapshot(Vec<u8>),Unavailable}
pub(super) struct NotifyLane{
    owner:Rc<OwnerState>, enabled:bool,visible:bool,closed:bool,document:u64,
    queue:VecDeque<NotifyJob>,inflight:Option<Inflight>,projection:NotifyProjectionGate,
}
impl NotifyLane{
    pub(super) fn new(owner:Rc<OwnerState>)->Self{
        Self{owner,enabled:false,visible:false,closed:false,document:1,
            queue:VecDeque::new(),inflight:None,projection:Default::default()}
    }
    fn active(&self)->bool{self.enabled&&self.visible&&!self.closed&&self.owner.read_current()&&self.owner.menu_surface_visible()}
    pub(super) fn projection_current(&self)->bool{self.active()&&self.projection.current()}
    pub(super) fn enable(&mut self)->bool{
        if self.closed||!self.visible||!self.owner.read_current()||!self.owner.menu_surface_visible(){return false}
        self.enabled=true;true
    }
    pub(super) fn visibility(&mut self,shown:bool){
        if !shown{self.invalidate();self.enabled=false;}
        self.visible=shown;
    }
    pub(super) fn invalidate(&mut self){
        self.projection.clear();
        self.queue.drain(..).for_each(|j|j.live.store(false,Ordering::Release));
        if let Some(j)=self.inflight.take(){j.live.store(false,Ordering::Release);}
    }
    pub(super) fn new_document(&mut self){
        self.invalidate();self.enabled=false;self.projection.new_document();
        match self.document.checked_add(1){Some(v)=>self.document=v,None=>self.closed=true}
    }
    pub(super) fn close(&mut self){self.invalidate();self.visible=false;self.enabled=false;self.closed=true;}
    fn expire(&mut self){
        self.queue.retain(|job|{let current=job.current();if !current{job.live.store(false,Ordering::Release);}current});
        if self.inflight.as_ref().is_some_and(|j|!j.live.load(Ordering::Acquire)||!j.surface.current()||Instant::now()>=j.deadline){
            if let Some(j)=self.inflight.take(){j.live.store(false,Ordering::Release);}
        }
    }
    pub(super) fn intent_pending(&self)->bool{
        self.inflight.as_ref().is_some_and(|i|i.intent&&i.live.load(Ordering::Acquire)&&i.surface.current()&&Instant::now()<i.deadline)
        ||self.queue.iter().any(|j|matches!(j.request,NativeNotifyRequest::Intent{..})&&j.current())
    }
    fn offer(&mut self,body:Vec<u8>){
        if !self.active(){return}
        self.expire();
        if self.queue.len()+usize::from(self.inflight.is_some())>=MAX_PENDING{return}
        let Some(request)=parse_native_notify_request(&body)else{return};
        let Some(surface)=self.owner.read_permit()else{return};
        let intent=matches!(request,NativeNotifyRequest::Intent{..});
        if intent&&(self.inflight.as_ref().is_some_and(|x|x.intent)||
            self.queue.iter().any(|j|matches!(j.request,NativeNotifyRequest::Intent{..}))){return}
        if !intent&&(self.inflight.as_ref().is_some_and(|x|!x.intent)||
            self.queue.iter().any(|j|matches!(j.request,NativeNotifyRequest::Read{..}))){return}
        if !self.projection.offer(&request){return}
        self.queue.push_back(NotifyJob{request,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),
            surface,document:self.document,deadline:Instant::now()+NOTIFY_TTL,admitted:false});
    }
    pub(super) fn take(&mut self)->Option<NotifyJob>{
        if !self.active(){self.invalidate();return None}
        self.expire();if self.inflight.is_some(){return None}
        while let Some(job)=self.queue.pop_front(){
            if !job.current()||job.document!=self.document{job.live.store(false,Ordering::Release);continue}
            self.inflight=Some(Inflight{ticket:job.ticket.clone(),live:job.live.clone(),surface:job.surface.clone(),deadline:job.deadline,intent:matches!(job.request,NativeNotifyRequest::Intent{..})});
            return Some(job)
        }None
    }
    fn exact(&self,job:&NotifyJob)->bool{
        self.active()&&job.document==self.document&&job.current()&&
            self.inflight.as_ref().is_some_and(|i|Arc::ptr_eq(&i.ticket,&job.ticket))
    }
    pub(super) fn consume(&mut self,job:&NotifyJob)->bool{
        if !self.exact(job){return false}
        self.inflight.take();job.live.store(false,Ordering::Release);true
    }
    pub(super) fn admit_intent(&mut self,job:&mut NotifyJob)->bool{
        let NativeNotifyRequest::Intent{intent,..}=&job.request else{return false};
        if job.admitted||!self.projection.matches(intent)||!self.exact(job){return false}
        // Keep this exact live turn until the actual owner action responds;
        // do not run a second mutation on the same displayed revision.
        self.projection.clear();job.admitted=true;true
    }
    pub(super) fn same_document(&self,job:&NotifyJob)->bool{self.active()&&self.document==job.document&&job.surface.current()&&Instant::now()<job.deadline}
    pub(super) fn idle(&mut self)->bool{self.expire();self.inflight.is_none()&&self.queue.is_empty()}
    pub(super) fn disable(&mut self){self.invalidate();self.enabled=false;}
    pub(super) fn publication_context(&self,cap:&NotifyReceipt)->Option<(u64,SurfacePermit)>{
        if !self.active()||!self.projection.can_publish(cap){return None}
        Some((self.document,self.owner.read_permit()?))
    }
    pub(super) fn publish_after_post(&mut self,cap:NotifyReceipt,document:u64,surface:SurfacePermit)->bool{
        self.active()&&self.document==document&&surface.current()&&self.projection.publish(cap)
    }
}


/// Separate top-level event listener. Reuse EXACT menu source/frame and
/// AdditionalObjects checks; no general Wry IPC callbacks or frame handlers.
pub(super) fn install(view:&WebView,notify:Rc<RefCell<NotifyLane>>,reader_busy:Rc<std::cell::Cell<bool>>,task_busy:Rc<std::cell::Cell<bool>>,artifact_busy:Rc<std::cell::Cell<bool>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
  let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
  let active={notify.borrow().active()};
  if artifact_busy.get()||reader_busy.get()||task_busy.get()||!active||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
  let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();
  let body=bounded_text(raw,MAX_NOTIFY_BODY);
  if ok&&!artifact_busy.get()&&!reader_busy.get()&&!task_busy.get(){if let Some(body)=body{notify.borrow_mut().offer(body.into_bytes())}}
  Ok(())
 })),&mut token)?;}Ok(())
}
pub(super) fn post(view:&WebView,value:Value)->Result<bool>{
 let web=view.webview();if !sender_source(&web){return Ok(false)}
 let wire=serde_json::to_string(&value)?;
 if wire.len()>MAX_NOTIFY_REPLY{return Err(denied("native notification response too large").into())}
 unsafe{web.PostWebMessageAsJson(&HSTRING::from(wire))?;}Ok(true)
}
/// Whitelist the existing native projection's entire shape, including closed
/// descriptions and source codes. No raw message, string title/body, path or
/// error is ever forwarded even if the owner accidentally supplies one.
pub(super) fn checked_snapshot(bytes:&[u8])->Option<(Value,NotifyReceipt)>{
 if bytes.is_empty()||bytes.len()>MAX_NOTIFY_REPLY{return None}
 let value:Value=serde_json::from_slice(bytes).ok()?;
 let object=value.as_object()?;
 if object.len()!=9||object.get("version")?.as_u64()!=Some(1){return None}
 let scope=object.get("scope")?.as_str()?.to_owned();
 let epoch=notify_decimal(object.get("epoch")?.as_str()?,false)?;
 let revision=notify_decimal(object.get("revision")?.as_str()?,false)?;
 let open=object.get("open")?.as_bool()?;
 let muted=object.get("muted")?.as_bool()?;
 let badge=object.get("badge")?.as_str()?;
 let transient=object.get("transientId")?;
 let rows=object.get("entries")?.as_array()?;
 if rows.len()>64{return None}
 let mut seen=BTreeSet::new();let mut level=0;
 for row in rows{
  let row=row.as_object()?;if row.len()!=6{return None}
  let id=notify_decimal(row.get("id")?.as_str()?,true)?;if !seen.insert(id){return None}
  let source=row.get("source")?.as_str()?;
  if !matches!(source,"workbench"|"library"|"research"|"index"){return None}
  let severity=row.get("severity")?.as_str()?;
  let code=row.get("code")?.as_str()?;
  let (expected,expected_source)=match code{
   "native-normal"=>("normal",None),"native-warning"=>("warning",None),"native-error"=>("error",None),
   "reader-fallback"=>("warning",Some("library")),"claim-enqueued"=>("normal",Some("research")),
   "claim-region-failed"=>("warning",Some("research")),"clear-index-warning"|"annotation-index-warning"=>("warning",Some("index")),
   _=>return None,
  };
  if severity!=expected||expected_source.is_some_and(|s|s!=source){return None}
  let time=row.get("time")?;if !time.is_null()&&time.as_u64().is_none_or(|t|t>8_640_000_000_000_000){return None}
  let unread=row.get("unread")?.as_bool()?;if open&&unread{return None}
  if unread{level=level.max(match severity{"error"=>2,"warning"=>1,_=>0});}
 }
 if badge!=match level{2=>"error",1=>"warning",_=>"normal"}{return None}
 if !transient.is_null()&&(open||muted||rows.first()?.get("id")?!=transient){return None}
 let canonical=serde_json::to_vec(&value).ok()?;
 let receipt=NotifyReceipt::checked(scope,epoch,revision,canonical)?;
 Some((value,receipt))
}
pub(super) fn snapshot_wire(snapshot:Value,request_id:Option<u64>)->Value{json!({"version":1,"type":"workbench.notify.snapshot","requestId":request_id,"snapshot":snapshot})}
pub(super) fn unavailable_wire(request_id:u64)->Value{json!({"version":1,"type":"workbench.notify.unavailable","requestId":request_id})}
pub(super) fn clear_wire()->Value{json!({"version":1,"type":"workbench.notify.clear"})}
#[cfg(test)]mod tests{
 use super::*;
 fn snapshot()->Value{json!({"version":1,"scope":"a".repeat(64),"epoch":"1","revision":"2","open":false,"muted":false,"badge":"warning","transientId":"0","entries":[{"id":"0","source":"index","severity":"warning","code":"native-warning","time":10,"unread":true}]})}
 #[test]fn exact_sanitized_owner_projection_only(){
  let good=snapshot();assert!(checked_snapshot(&serde_json::to_vec(&good).unwrap()).is_some());
  for (key,val) in [("message",json!("secret /private")),("code",json!("unsafe path")),("source",json!("external")),("time",json!(-1)),("id",json!("00"))]{
   let mut bad=good.clone();bad["entries"][0][key]=val;assert!(checked_snapshot(&serde_json::to_vec(&bad).unwrap()).is_none());
  }
  let mut bad=good.clone();bad["badge"]=json!("normal");assert!(checked_snapshot(&serde_json::to_vec(&bad).unwrap()).is_none());
  let mut bad=good.clone();bad["open"]=json!(true);assert!(checked_snapshot(&serde_json::to_vec(&bad).unwrap()).is_none());
  let mut bad=good.clone();bad["entries"]=json!(vec![good["entries"][0].clone();2]);assert!(checked_snapshot(&serde_json::to_vec(&bad).unwrap()).is_none());
 }
}
