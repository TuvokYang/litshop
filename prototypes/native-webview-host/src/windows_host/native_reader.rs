//! One dedicated actual WebView2 top-document attachment-open lane. Only
//! the native owner may consume its separately retained library receipt.
use super::{denied,Result,Router};
use super::native_menu::{MenuLane,bounded_text,sender_source,event_source,no_additional_objects};
use super::native_notify::NotifyLane;
use super::owner_guard::{OwnerState,SurfacePermit};
use crate::protocol::{NativeReaderIntent,ReaderProjection,ReaderProjectionGate,parse_native_reader_intent,MAX_READER_BODY};
use std::{cell::{Cell,RefCell},rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use serde_json::{Value,json};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::core::{HSTRING,PWSTR};
use wry::{WebView,WebViewExtWindows};
const READER_TTL:Duration=Duration::from_secs(10);

pub struct ReaderJob{intent:NativeReaderIntent,body:Vec<u8>,ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,read_fence:Rc<Cell<u64>>,serial:u64,document:u64,deadline:Instant,admitted:bool}
impl ReaderJob{
 pub fn intent(&self)->&NativeReaderIntent{&self.intent}
 pub fn body(&self)->&[u8]{&self.body}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.surface.current()&&self.read_fence.get()==self.serial&&Instant::now()<self.deadline}
 pub(super) fn admitted(&self)->bool{self.admitted}
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ReaderReply{Admitted,Rejected,Unavailable}
impl ReaderReply{fn as_str(self)->&'static str{match self{Self::Admitted=>"admitted",Self::Rejected=>"rejected",Self::Unavailable=>"unavailable"}}}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,serial:u64,deadline:Instant}
pub(super) struct ReaderLane{
 owner:Rc<OwnerState>,enabled:bool,visible:bool,closed:bool,document:u64,
 busy:Rc<Cell<bool>>,read_fence:Rc<Cell<u64>>,queue:Option<ReaderJob>,inflight:Option<Inflight>,projection:ReaderProjectionGate,
}
impl ReaderLane{
 pub(super) fn new(owner:Rc<OwnerState>,busy:Rc<Cell<bool>>,read_fence:Rc<Cell<u64>>)->Self{
  Self{owner,enabled:false,visible:false,closed:false,document:1,busy,read_fence,queue:None,inflight:None,projection:Default::default()}
 }
 fn active(&self)->bool{self.enabled&&self.visible&&!self.closed&&self.owner.read_current()&&self.owner.menu_surface_visible()}
 pub(super) fn enabled(&self)->bool{self.enabled}
 pub(super) fn enable(&mut self)->bool{
  if self.closed||!self.visible||!self.owner.read_current()||!self.owner.menu_surface_visible(){return false}
  self.enabled=true;true
 }
 pub(super) fn projection_current(&self)->bool{self.active()&&self.projection.current(self.read_fence.get())}
 pub(super) fn visibility(&mut self,shown:bool){if !shown{self.disable();}self.visible=shown;}
 pub(super) fn new_document(&mut self){self.disable();self.projection.new_document();match self.document.checked_add(1){Some(n)=>self.document=n,None=>self.closed=true}}
 pub(super) fn close(&mut self){self.disable();self.visible=false;self.closed=true;}
 pub(super) fn disable(&mut self){self.invalidate();self.enabled=false;}
 fn invalidate(&mut self){
  self.projection.clear();
  if let Some(job)=self.queue.take(){job.live.store(false,Ordering::Release)}
  if let Some(job)=self.inflight.take(){job.live.store(false,Ordering::Release)}
  self.busy.set(false);
 }
 pub(super) fn expire(&mut self){
  if self.queue.as_ref().is_some_and(|job|!job.current())
   ||self.inflight.as_ref().is_some_and(|job|!job.live.load(Ordering::Acquire)||!job.surface.current()||self.read_fence.get()!=job.serial||Instant::now()>=job.deadline){self.invalidate();}
 }
 pub(super) fn publication_context(&self,serial:u64)->Option<(u64,SurfacePermit)>{
  if !self.active()||self.busy.get()||self.read_fence.get()!=serial{return None}Some((self.document,self.owner.read_permit()?))
 }
 pub(super) fn publish_after_read(&mut self,p:ReaderProjection,document:u64,surface:SurfacePermit)->bool{
  self.active()&&!self.busy.get()&&self.document==document&&surface.current()&&self.projection.publish(p,self.read_fence.get())
 }
 fn offer(&mut self,raw:Vec<u8>){
  self.expire();if !self.active()||self.busy.get(){return}
  let Some(intent)=parse_native_reader_intent(&raw)else{return};
  let Some(surface)=self.owner.read_permit()else{return};
  let serial=self.read_fence.get();if !self.projection.offer(&intent,serial){return}
  // Only the 6 closed fields accepted by NativePresentedReaderRequest.
  let Ok(body)=serde_json::to_vec(&json!({"kind":"open_native_document","itemId":intent.item_id(),"expectedRevision":intent.item_revision(),
      "readerOwner":intent.reader_owner(),"readerViewRevision":intent.reader_view_revision(),"target":intent.target()}))else{return};
  self.busy.set(true);self.queue=Some(ReaderJob{intent,body,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),surface,
    read_fence:self.read_fence.clone(),serial,document:self.document,deadline:Instant::now()+READER_TTL,admitted:false});
 }
 pub(super) fn take(&mut self)->Option<ReaderJob>{
  self.expire();if !self.active(){self.disable();return None}if self.inflight.is_some(){return None}
  let job=self.queue.take()?;
  if !job.current()||job.document!=self.document{job.live.store(false,Ordering::Release);self.invalidate();return None}
  self.inflight=Some(Inflight{ticket:job.ticket.clone(),live:job.live.clone(),surface:job.surface.clone(),serial:job.serial,deadline:job.deadline});Some(job)
 }
 fn exact(&self,job:&ReaderJob)->bool{self.active()&&job.document==self.document&&job.current()&&self.inflight.as_ref().is_some_and(|i|Arc::ptr_eq(&i.ticket,&job.ticket))}
 pub(super) fn admit(&mut self,job:&mut ReaderJob)->bool{
  if job.admitted||!self.exact(job)||!self.projection.admit(&job.intent,job.serial){return false}
  job.admitted=true;true
 }
 pub(super) fn same_document(&self,job:&ReaderJob)->bool{self.active()&&job.document==self.document&&job.surface.current()&&self.read_fence.get()==job.serial&&Instant::now()<job.deadline}
 pub(super) fn consume(&mut self,job:&ReaderJob)->bool{
  if !self.exact(job){self.expire();return false}self.invalidate();true
 }
}
/// Same top-level mainframe/source/AdditionalObjects check as menu/Notify.
/// Reader is exclusive while waiting for actual GUI owner action. Later
/// noncapability reads cannot replace the selected row between its admission
/// and claim; overlap with an already pending read or action is denied.
pub(super) fn install(view:&WebView,reader:Rc<RefCell<ReaderLane>>,router:Rc<RefCell<Router>>,menu:Rc<RefCell<MenuLane>>,notify:Rc<RefCell<NotifyLane>>,task_busy:Rc<Cell<bool>>,artifact_busy:Rc<std::cell::Cell<bool>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
  let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
  let active={reader.borrow().active()};
  if !active||artifact_busy.get()||task_busy.get()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
  let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();let body=bounded_text(raw,MAX_READER_BODY);
  if ok&&!artifact_busy.get()&&!task_busy.get(){if let Some(body)=body{
   // Do not hold any Rust lane borrow across native COM. Re-check the
   // current admission immediately before offering the exact bounded body.
   if router.borrow().pending.is_empty()&&!menu.borrow().intent_pending()&&!notify.borrow().intent_pending(){reader.borrow_mut().offer(body.into_bytes())}
  }}Ok(())
 })),&mut token)?;}Ok(())
}
/// Validate only the exact selected row descriptor the trusted Workbench
/// inserted into its real LibrarySelect response. A count, arbitrary JSON,
/// stale outer row or guessed title never creates a reader projection.
pub(super) fn checked_projection(value:&Value,serial:u64)->Option<ReaderProjection>{
 if value.get("version")?.as_u64()!=Some(1)||value.get("type")?.as_str()!=Some("library.snapshot"){return None}
 let snapshot=value.get("snapshot")?;
 if snapshot.get("mode")?.as_str()!=Some("detail"){return None}
 let row=snapshot.get("selectedItemId")?.as_str()?;
 let detail=snapshot.get("detail")?;
 let summary=detail.get("summary")?;
 if summary.get("id")?.as_str()!=Some(row){return None}
 let revision=summary.get("revision")?.as_str()?;
 let attachments=detail.get("attachments")?.as_u64()?;
 let notes=detail.get("notes").and_then(Value::as_u64).unwrap_or(0);
 let native=snapshot.get("nativeReader")?.as_object()?;
 let has_default=native.contains_key("defaultHandle");
 if native.len()!=(if has_default{7}else{6})||native.get("itemId")?.as_str()!=Some(row)||native.get("itemRevision")?.as_str()!=Some(revision){return None}
 let default=if has_default{Some(native.get("defaultHandle")?.as_str()?.to_owned())}else{None};
 let choices=native.get("choices")?.as_array()?;
 let truncated=native.get("truncated")?.as_bool()?;
 if choices.is_empty()&&default.is_none()||choices.len()>64||truncated&&(choices.len()!=64||choices.len() as u64>=attachments.saturating_add(notes)){return None}
 let mut targets=Vec::with_capacity(choices.len());let mut note_count=0u64;let mut attachment_count=0u64;
 for choice in choices{
  let choice=choice.as_object()?;if choice.len()!=3{return None}
  match choice.get("kind")?.as_str()?{
   "pdf"|"publication"|"epub"=>attachment_count+=1,
   "rich_note"=>note_count+=1,
   _=>return None,
  }
  let title=choice.get("title")?.as_str()?;
  if title.trim().is_empty()||matches!(title,"."|"..")||title.len()>512||title.contains(['/','\\'])||title.chars().any(char::is_control){return None}
  targets.push(choice.get("handle")?.as_str()?.to_owned());
 }
 if note_count>notes||attachment_count>attachments{return None}
 ReaderProjection::checked(serial,row.into(),revision.into(),native.get("owner")?.as_str()?.into(),native.get("viewRevision")?.as_u64()?,targets,default)
}
/// An unavailable reader affordance does not break the read-only detail.
pub(super) fn strip_projection(value:&mut Value)->bool{
 value.get_mut("snapshot").and_then(Value::as_object_mut).and_then(|s|s.remove("nativeReader")).is_some()
}
pub(super) fn post(view:&WebView,value:Value)->Result<bool>{
 let web=view.webview();if !sender_source(&web){return Ok(false)}
 let wire=serde_json::to_string(&value)?;
 if wire.len()>MAX_READER_BODY{return Err(denied("native reader response too large").into())}
 unsafe{web.PostWebMessageAsJson(&HSTRING::from(wire))?;}Ok(true)
}
pub(super) fn result_wire(job:&ReaderJob,reply:ReaderReply)->Value{json!({"version":1,"type":"workbench.reader.result","requestId":job.intent.request_id(),"outcome":reply.as_str()})}
pub(super) fn ready_wire()->Value{json!({"version":1,"type":"workbench.reader.ready"})}
pub(super) fn clear_wire()->Value{json!({"version":1,"type":"workbench.reader.clear"})}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn only_exact_delivered_selected_attachment_projection(){
  let row="12345678-aaaa-bbbb-cccc-123456789abc";let choice="12345678-aaaa-4bbb-9ccc-123456789abc";
  let v=json!({"version":1,"type":"library.snapshot","snapshot":{"mode":"detail","selectedItemId":row,"detail":{"summary":{"id":row,"revision":"5"},"attachments":1},
      "nativeReader":{"owner":"12345678-aaaa-4bbb-8ccc-123456789abc","viewRevision":1,"itemId":row,"itemRevision":"5","choices":[{"handle":choice,"title":"Paper.pdf","kind":"pdf"}],"truncated":false}}});
  assert!(checked_projection(&v,7).is_some());for (key,bad) in [("itemRevision",json!("6")),("itemId",json!("foreign")),("owner",json!("/private")),("viewRevision",json!(0))]{
   let mut invalid=v.clone();invalid["snapshot"]["nativeReader"][key]=bad;assert!(checked_projection(&invalid,7).is_none());}
  let mut invalid=v.clone();invalid["snapshot"]["nativeReader"]["choices"][0]["title"]=json!("/private/Paper.pdf");assert!(checked_projection(&invalid,7).is_none());
  let mut invalid=v.clone();invalid["snapshot"]["nativeReader"]["choices"][0]["path"]=json!("private");assert!(checked_projection(&invalid,7).is_none());
  let mut note=v.clone();note["snapshot"]["detail"]["notes"]=json!(1);
  note["snapshot"]["nativeReader"]["choices"]=json!([{"handle":choice,"title":"Note heading","kind":"rich_note"}]);
  let default="12345678-aaaa-4bbb-accc-123456789abc";
  note["snapshot"]["nativeReader"]["defaultHandle"]=json!(default);
  assert!(checked_projection(&note,8).is_some());
  note["snapshot"]["detail"]["notes"]=json!(0);assert!(checked_projection(&note,8).is_none());
  note["snapshot"]["nativeReader"]["choices"]=json!([]);assert!(checked_projection(&note,8).is_some());
  note["snapshot"]["nativeReader"]["defaultHandle"]=json!("/private");assert!(checked_projection(&note,8).is_none());
  let mut stripped=v.clone();assert!(strip_projection(&mut stripped));assert!(checked_projection(&stripped,7).is_none());assert_eq!(stripped["snapshot"]["detail"],v["snapshot"]["detail"]);
 }
}
