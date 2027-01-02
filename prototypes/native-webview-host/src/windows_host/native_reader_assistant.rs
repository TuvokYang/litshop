//! Dedicated physical reader assistant owner, separate from workbench and
//! settings. UI STA, exact HWND, bound private assets and one request lane.
use super::{denied,exact_hwnd,rect,response,failure,install_filters,ProvisionalView,Result,ASSETS};
use super::native_menu::{bounded_text,no_additional_objects};
use super::owner_guard::{NativePin,OwnerState,PrivateContainer,SurfacePermit,OwnerBinding};
use crate::protocol::{self,ReaderAssistantRequest,parse_reader_assistant_request,MAX_READER_ASSISTANT_REQUEST,MAX_READER_ASSISTANT_SNAPSHOT};
use raw_window_handle::HasWindowHandle;
use serde_json::json;
use std::{borrow::Cow,cell::{Cell,RefCell},rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::{core::{HSTRING,PWSTR},Win32::{Foundation::{HWND,RECT},UI::{Input::KeyboardAndMouse::IsWindowEnabled,WindowsAndMessaging::GetClientRect}}};
use wry::{WebContext,WebView,WebViewBuilder,WebViewBuilderExtWindows,WebViewExtWindows,NewWindowResponse,http::Request,RequestAsyncResponder};
const ENTRY:&str="https://litshop.localhost/reader-assistant/assistant.html";
const SCHEME_ENTRY:&str="litshop://localhost/reader-assistant/assistant.html";
const TTL:Duration=Duration::from_secs(15);
pub struct ReaderAssistantJob{
 request:ReaderAssistantRequest,body:Option<Vec<u8>>,ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant,
}
impl ReaderAssistantJob{
 pub fn request(&self)->&ReaderAssistantRequest{&self.request}
 pub fn intent_body(&self)->Option<&[u8]>{self.body.as_deref()}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.permit.current()&&Instant::now()<self.deadline}
}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant}
struct ReaderAssistantLane{
 owner:Rc<OwnerState>,binding:String,scope:String,ready:bool,last:u64,retired:bool,shown:bool,queue:Option<ReaderAssistantJob>,inflight:Option<Inflight>,
}
impl ReaderAssistantLane{
 fn active(&self)->bool{self.shown&&!self.retired&&self.owner.read_current()&&self.owner.menu_surface_visible()}
 fn retire(&mut self){
  self.retired=true;self.shown=false;
  if let Some(j)=self.queue.take(){j.live.store(false,Ordering::Release)}
  if let Some(j)=self.inflight.take(){j.live.store(false,Ordering::Release)}
 }
 fn expire(&mut self){
  if self.queue.as_ref().is_some_and(|j|!j.current())||self.inflight.as_ref().is_some_and(|j|!j.live.load(Ordering::Acquire)||!j.permit.current()||Instant::now()>=j.deadline){self.retire()}
 }
 fn offer(&mut self,raw:&[u8]){
  self.expire();if !self.active()||!self.ready||self.queue.is_some()||self.inflight.is_some(){return}
  let Some((request,body))=parse_reader_assistant_request(raw)else{return};
  if request.binding()!=self.binding||request.request_id()<=self.last{return}
  if let ReaderAssistantRequest::Command{scope,..}=&request{if scope!=&self.scope{return}}
  let Some(permit)=self.owner.read_permit()else{return};
  self.last=request.request_id();
  self.queue=Some(ReaderAssistantJob{request,body:body.map(|s|s.to_vec()),ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),permit,deadline:Instant::now()+TTL});
 }
 fn take(&mut self)->Option<ReaderAssistantJob>{
  self.expire();if !self.active()||self.inflight.is_some(){return None}
  let j=self.queue.take()?;
  if !j.current(){self.retire();return None}
  self.inflight=Some(Inflight{ticket:j.ticket.clone(),live:j.live.clone(),permit:j.permit.clone(),deadline:j.deadline});Some(j)
 }
 fn exact(&self,j:&ReaderAssistantJob)->bool{self.active()&&j.current()&&self.inflight.as_ref().is_some_and(|x|Arc::ptr_eq(&x.ticket,&j.ticket))}
 fn consume(&mut self,j:&ReaderAssistantJob)->bool{
  if !self.exact(j){return false}
  self.inflight.take();j.live.store(false,Ordering::Release);true
 }
}
fn sender_source(web:&ICoreWebView2)->bool{
 let mut raw=PWSTR::null();let ok=unsafe{web.Source(&mut raw)}.is_ok();
 let text=bounded_text(raw,160);ok&&text.as_deref()==Some(ENTRY)
}
fn event_source(args:&ICoreWebView2WebMessageReceivedEventArgs)->bool{
 let mut raw=PWSTR::null();let ok=unsafe{args.Source(&mut raw)}.is_ok();
 let text=bounded_text(raw,160);ok&&text.as_deref()==Some(ENTRY)
}
fn install(view:&WebView,lane:Rc<RefCell<ReaderAssistantLane>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{
  let settings=web.Settings()?;settings.SetAreHostObjectsAllowed(false)?;settings.SetIsWebMessageEnabled(true)?;
  web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
    let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
    if !lane.borrow().active()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
    let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();let value=bounded_text(raw,MAX_READER_ASSISTANT_REQUEST);
    if ok{if let Some(value)=value{lane.borrow_mut().offer(value.as_bytes())}}
    Ok(())
  })),&mut token)?;
 }
 Ok(())
}
fn asset(owner:&Rc<OwnerState>,request:Request<Vec<u8>>,responder:RequestAsyncResponder){
 let uri=request.uri();
 if uri.scheme_str()!=Some(protocol::SCHEME)||uri.authority().map(|a|a.as_str())!=Some("localhost")||!owner.live.get(){responder.respond(failure(403));return}
 let key=protocol::classify_reader_assistant_asset(request.method().as_str(),uri.path(),uri.query(),request.body().len());
 let reply=key.and_then(|key|ASSETS.iter().find(|(name,_,_)|*name==key)).map(|(_,mime,bytes)|response(200,mime,Cow::Borrowed(bytes))).unwrap_or_else(||failure(403));
 responder.respond(reply);
}
fn post(view:&WebView,value:serde_json::Value)->Result<bool>{
 let web=view.webview();if !sender_source(&web){return Ok(false)}
 let text=serde_json::to_string(&value)?;if text.len()>MAX_READER_ASSISTANT_SNAPSHOT{return Err(denied("reader assistant response bound").into())}
 unsafe{web.PostWebMessageAsJson(&HSTRING::from(text))?};Ok(true)
}
/// Exclusive private child of the actual owned reader dialog. Construction,
/// COM calls, visibility and teardown must run outside GPUI App/Window borrows
/// on its pinned UI STA. The bridge's real root/revision checks remain separate.
pub struct ReaderAssistantSurface{
 owner:Rc<OwnerState>,hwnd:HWND,owner_pin:Rc<NativePin>,view:Option<WebView>,container:Option<PrivateContainer>,
 lane:Rc<RefCell<ReaderAssistantLane>>,loaded:Rc<Cell<bool>>,navigation:Rc<Cell<bool>>,started:bool,ready_sent:bool,has_snapshot:bool,
}
impl ReaderAssistantSurface{
 /// # Safety: same exact owner/STA and close-veto lifecycle as NativeWebViewHost.
 pub unsafe fn attach(window:&impl HasWindowHandle,owner:&OwnerBinding,context:&mut WebContext,binding:String,scope:String)->Result<Self>{
  if !protocol::valid_settings_binding(&binding)||!protocol::valid_reader_assistant_scope(&scope){return Err(denied("invalid reader assistant binding").into())}
  if !ASSETS.iter().any(|(k,_,_)|*k=="reader-assistant/assistant.html"){return Err(denied("reader assistant assets unavailable").into())}
  let hwnd=exact_hwnd(window)?;let owner_pin=owner.pin(hwnd)?;let mut creation=owner.creation()?;
  let container=PrivateContainer::new(hwnd,owner.inner.clone())?;
  let lane=Rc::new(RefCell::new(ReaderAssistantLane{owner:owner.inner.clone(),binding,scope,ready:false,last:0,retired:false,shown:false,queue:None,inflight:None}));
  let loaded=Rc::new(Cell::new(false));let navigation=Rc::new(Cell::new(false));let nav=navigation.clone();let nav_owner=owner.inner.clone();
  let asset_owner=owner.inner.clone();let load=loaded.clone();
  let view=WebViewBuilder::new_with_web_context(context).with_https_scheme(true).with_visible(false).with_devtools(false)
    .with_incognito(true).with_clipboard(false).with_autoplay(false).with_default_context_menus(false).with_browser_accelerator_keys(false)
    .with_new_window_req_handler(|_,_|NewWindowResponse::Deny).with_download_started_handler(|_,_|false)
    // New physical document per surface; same-URL reload is not a rebind.
    .with_navigation_handler(move|url|url==ENTRY&&nav_owner.read_current()&&!nav.replace(true))
    .with_on_page_load_handler(move|event,url|{if url==ENTRY||url==SCHEME_ENTRY{load.set(matches!(event,wry::PageLoadEvent::Finished))}})
    .with_asynchronous_custom_protocol(protocol::SCHEME.into(),move|_,request,responder|asset(&asset_owner,request,responder))
    .build_as_child(&container)?;
  let mut provisional=ProvisionalView{view:Some(view),container:&container,owner:owner.inner.clone()};
  if !container.current()||!owner.pin_current(hwnd)||exact_hwnd(window)?!=hwnd{return Err(denied("reader assistant owner changed during attach").into())}
  let view=provisional.view.as_ref().expect("provisional reader assistant view");install_filters(view)?;install(view,lane.clone())?;
  if !container.current()||!owner.pin_current(hwnd)||!creation.publish(){return Err(denied("reader assistant owner retired during attach").into())}
  let view=provisional.take();drop(provisional);
  Ok(Self{owner:owner.inner.clone(),hwnd,owner_pin,view:Some(view),container:Some(container),lane,loaded,navigation,started:false,ready_sent:false,has_snapshot:false})
 }
 fn check(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<&WebView>{
  if !Rc::ptr_eq(&self.owner,&owner.inner)||!owner.owner_window_live()||!owner.pin_current(self.hwnd)||!self.owner_pin.current(self.hwnd)||exact_hwnd(window)?!=self.hwnd||
   !self.container.as_ref().is_some_and(|c|c.current()){return Err(denied("stale reader assistant HWND").into())}
  self.view.as_ref().ok_or_else(||denied("retired reader assistant child").into())
 }
 pub fn show(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,logical_rect:[f64;4],scale:f64)->Result<()>{
  let view=self.check(window,owner)?;if self.lane.borrow().retired{return Err(denied("reader assistant surface retired").into())}
  let _call=self.owner.call(false)?;let container=self.container.as_ref().ok_or_else(||denied("reader assistant child missing"))?;
  let mut client=RECT::default();unsafe{if !IsWindowEnabled(self.hwnd).as_bool(){return Err(denied("reader assistant owner disabled").into())}GetClientRect(self.hwnd,&mut client)?;}
  let size=[u32::try_from(client.right-client.left)?,u32::try_from(client.bottom-client.top)?];
  let b=protocol::measure(logical_rect,scale,size).ok_or_else(||denied("invalid reader assistant bounds"))?;
  container.position(b)?;view.set_bounds(rect(protocol::PhysicalBounds{x:0,y:0,width:b.width,height:b.height}))?;
  unsafe{view.controller().NotifyParentWindowPositionChanged()?;}
  view.set_visible(true)?;container.visible(true)?;
  if !self.owner.admit_reads(){return Err(denied("reader assistant surface unavailable").into())}
  self.lane.borrow_mut().shown=true;
  if !self.started{view.load_url(ENTRY)?;}
  self.started=true;Ok(())
 }
 pub fn tick(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<bool>{
  self.lane.borrow_mut().expire();if self.lane.borrow().retired{return Ok(false)}
  if self.ready_sent||!self.loaded.get()||!self.navigation.get(){return Ok(true)}
  let view=self.check(window,owner)?;if !self.lane.borrow().active()||!sender_source(&view.webview()){return Ok(true)}
  let (binding,scope)={let mut lane=self.lane.borrow_mut();if lane.ready{return Ok(false)}lane.ready=true;(lane.binding.clone(),lane.scope.clone())};
  let _call=self.owner.call(false)?;
  if !post(view,json!({"version":1,"type":"reader.assistant.owner.ready","binding":binding,"scope":scope}))?{self.lane.borrow_mut().retire();return Ok(false)}
  self.ready_sent=true;Ok(true)
 }
 pub fn has_snapshot(&self)->bool{self.has_snapshot}
 pub fn take(&mut self)->Option<ReaderAssistantJob>{self.lane.borrow_mut().take()}
  /// Snapshot is produced by the same live Dialog. Unchanged means the
 /// exact current state generation was already delivered to this document.
 pub fn complete_read(&mut self,job:ReaderAssistantJob,snapshot:Option<serde_json::Value>)->Result<bool>{
  if !matches!(job.request(),ReaderAssistantRequest::Read{..})||!self.lane.borrow().exact(&job){return Ok(false)}
  let (binding,scope)={let lane=self.lane.borrow();(lane.binding.clone(),lane.scope.clone())};
  if snapshot.as_ref().is_some_and(|v|v.get("version").and_then(|v|v.as_u64())!=Some(1)||v.get("scope").and_then(|v|v.as_str())!=Some(scope.as_str())){self.lane.borrow_mut().retire();return Ok(false)}
  if snapshot.is_none()&&!self.has_snapshot{return Ok(false)}
  let supplied=snapshot.is_some();
  let reply=match snapshot{Some(snapshot)=>json!({"version":1,"type":"reader.assistant.owner.snapshot","binding":binding,"requestId":job.request().request_id(),"snapshot":snapshot}),None=>json!({"version":1,"type":"reader.assistant.owner.unchanged","binding":binding,"requestId":job.request().request_id()})};
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
  if !post(view,reply)?||!self.lane.borrow_mut().consume(&job){self.lane.borrow_mut().retire();return Ok(false)}
  self.has_snapshot|=supplied;Ok(true)
 }
 /// Acceptance is only exact dispatch of the existing native preparation/
 /// cancellation. It neither claims provider completion nor grants review.
 pub fn complete_command(&mut self,job:ReaderAssistantJob,accepted:bool)->Result<bool>{
  if !matches!(job.request(),ReaderAssistantRequest::Command{..})||!self.lane.borrow().exact(&job){return Ok(false)}
  let binding=self.lane.borrow().binding.clone();let Some(view)=self.view.as_ref()else{return Ok(false)};
  let _call=self.owner.call(false)?;
  if !post(view,json!({"version":1,"type":"reader.assistant.owner.command-result","binding":binding,"requestId":job.request().request_id(),"accepted":accepted}))?{self.lane.borrow_mut().retire();return Ok(false)}
  Ok(self.lane.borrow_mut().consume(&job))
 }
 pub fn close(&mut self)->Result<()>{
  let clear={let lane=self.lane.borrow();(!lane.retired).then(||lane.binding.clone())};
  self.lane.borrow_mut().retire();self.owner.fence_reads();
  if self.view.is_none()&&self.container.is_none(){return Ok(())}
  if let (Some(binding),Some(view))=(clear,self.view.as_ref()){
   if self.owner_pin.current(self.hwnd)&&self.container.as_ref().is_some_and(|c|c.current()){
    if let Ok(_call)=self.owner.call(true){let _=post(view,json!({"version":1,"type":"reader.assistant.owner.clear","binding":binding}));}
   }
  }
  self.owner.begin_drop();
  if let Some(view)=self.view.take(){
   if self.container.as_ref().is_some_and(|c|c.current()){let _=view.set_visible(false);drop(view)}
   else{self.owner.fault();std::mem::forget(view);self.owner.finish_drop();return Err(denied("reader assistant child destroyed before teardown").into())}
  }
  let result=if let Some(c)=self.container.as_mut(){c.close()}else{Ok(())};
  self.owner.finish_drop();
  if result.is_ok(){self.container.take();self.owner.occupied.set(false)}else{self.owner.fault()}
  result
 }
}
impl Drop for ReaderAssistantSurface{fn drop(&mut self){let _=self.close();}}
