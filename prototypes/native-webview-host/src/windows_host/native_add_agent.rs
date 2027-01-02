//! Dedicated physical Add Agent owner, separate from workbench and
//! settings. UI STA, exact HWND, bound private assets and one request lane.
use super::{denied,exact_hwnd,rect,response,failure,install_filters,ProvisionalView,Result,ASSETS};
use super::native_menu::{bounded_text,no_additional_objects};
use super::owner_guard::{NativePin,OwnerState,PrivateContainer,SurfacePermit,OwnerBinding};
use crate::protocol::{self,AddAgentRequest,parse_add_agent_request,MAX_ADD_AGENT_REQUEST,MAX_ADD_AGENT_SNAPSHOT};
use raw_window_handle::HasWindowHandle;
use serde_json::json;
use std::{borrow::Cow,cell::{Cell,RefCell},rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::{core::{HSTRING,PWSTR},Win32::{Foundation::{HWND,RECT},UI::{Input::KeyboardAndMouse::IsWindowEnabled,WindowsAndMessaging::{GetClientRect,GetForegroundWindow}}}};
use wry::{WebContext,WebView,WebViewBuilder,WebViewBuilderExtWindows,WebViewExtWindows,NewWindowResponse,http::Request,RequestAsyncResponder};
const ENTRY:&str="https://litshop.localhost/add-agent/add.html";
const SCHEME_ENTRY:&str="litshop://localhost/add-agent/add.html";
const TTL:Duration=Duration::from_secs(15);
pub struct AddAgentJob{
 request:AddAgentRequest,body:Option<Vec<u8>>,ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant,
}
impl AddAgentJob{
 pub fn request(&self)->&AddAgentRequest{&self.request}
 pub fn intent_body(&self)->Option<&[u8]>{self.body.as_deref()}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.permit.current()&&Instant::now()<self.deadline}
}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant}
struct AddAgentLane{
 owner:Rc<OwnerState>,hwnd:HWND,binding:String,scope:String,ready:bool,last:u64,last_revision:u64,retired:bool,shown:bool,seen:std::collections::BTreeSet<String>,queue:Option<AddAgentJob>,inflight:Option<Inflight>,
}
impl AddAgentLane{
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
  self.expire();if self.retired{return}
  if !self.active()||!self.ready||self.queue.is_some()||self.inflight.is_some(){self.retire();return}
  let Some((request,body))=parse_add_agent_request(raw)else{self.retire();return};
  if request.binding()!=self.binding||request.request_id()<=self.last{self.retire();return}
  if let AddAgentRequest::Command{scope,revision,intent_id,..}=&request{
   if scope!=&self.scope||*revision!=self.last_revision||self.last_revision==0||self.seen.len()>=256||
      self.seen.contains(intent_id)||unsafe{GetForegroundWindow()}!=self.hwnd{self.retire();return}
   self.seen.insert(intent_id.clone());
  }
  let Some(permit)=self.owner.read_permit()else{self.retire();return};
  self.last=request.request_id();
  self.queue=Some(AddAgentJob{request,body:body.map(|s|s.to_vec()),ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),permit,deadline:Instant::now()+TTL});
 }
 fn take(&mut self)->Option<AddAgentJob>{
  self.expire();if !self.active()||self.inflight.is_some(){return None}
  let j=self.queue.take()?;
  if !j.current(){self.retire();return None}
  self.inflight=Some(Inflight{ticket:j.ticket.clone(),live:j.live.clone(),permit:j.permit.clone(),deadline:j.deadline});Some(j)
 }
 fn exact(&self,j:&AddAgentJob)->bool{self.active()&&j.current()&&self.inflight.as_ref().is_some_and(|x|Arc::ptr_eq(&x.ticket,&j.ticket))}
 fn consume(&mut self,j:&AddAgentJob)->bool{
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
fn install(view:&WebView,lane:Rc<RefCell<AddAgentLane>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{
  let settings=web.Settings()?;settings.SetAreHostObjectsAllowed(false)?;settings.SetIsWebMessageEnabled(true)?;
  web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
    let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
    if !lane.borrow().active()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
    let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();let value=bounded_text(raw,MAX_ADD_AGENT_REQUEST);
    if ok{if let Some(value)=value{lane.borrow_mut().offer(value.as_bytes())}}
    Ok(())
  })),&mut token)?;
 }
 Ok(())
}
fn asset(owner:&Rc<OwnerState>,request:Request<Vec<u8>>,responder:RequestAsyncResponder){
 let uri=request.uri();
 if uri.scheme_str()!=Some(protocol::SCHEME)||uri.authority().map(|a|a.as_str())!=Some("localhost")||!owner.live.get(){responder.respond(failure(403));return}
 let key=protocol::classify_add_agent_asset(request.method().as_str(),uri.path(),uri.query(),request.body().len());
 let reply=key.and_then(|key|ASSETS.iter().find(|(name,_,_)|*name==key)).map(|(_,mime,bytes)|response(200,mime,Cow::Borrowed(bytes))).unwrap_or_else(||failure(403));
 responder.respond(reply);
}
fn post(view:&WebView,value:serde_json::Value)->Result<bool>{
 let web=view.webview();if !sender_source(&web){return Ok(false)}
 let text=serde_json::to_string(&value)?;if text.len()>MAX_ADD_AGENT_SNAPSHOT{return Err(denied("Add Agent response bound").into())}
 unsafe{web.PostWebMessageAsJson(&HSTRING::from(text))?};Ok(true)
}
/// Exclusive private child of the actual owned Add Agent dialog. Construction,
/// COM calls, visibility and teardown must run outside GPUI App/Window borrows
/// on its pinned UI STA. The bridge's real root/revision checks remain separate.
pub struct AddAgentSurface{
 owner:Rc<OwnerState>,hwnd:HWND,owner_pin:Rc<NativePin>,view:Option<WebView>,container:Option<PrivateContainer>,
 lane:Rc<RefCell<AddAgentLane>>,loaded:Rc<Cell<bool>>,navigation:Rc<Cell<bool>>,started:bool,ready_sent:bool,has_snapshot:bool,
}
impl AddAgentSurface{
 /// # Safety: same exact owner/STA and close-veto lifecycle as NativeWebViewHost.
 pub unsafe fn attach(window:&impl HasWindowHandle,owner:&OwnerBinding,context:&mut WebContext,binding:String,scope:String)->Result<Self>{
  if !protocol::valid_settings_binding(&binding)||!protocol::valid_add_agent_scope(&scope){return Err(denied("invalid Add Agent binding").into())}
  if !ASSETS.iter().any(|(k,_,_)|*k=="add-agent/add.html"){return Err(denied("Add Agent assets unavailable").into())}
  let hwnd=exact_hwnd(window)?;let owner_pin=owner.pin(hwnd)?;let mut creation=owner.creation()?;
  let container=PrivateContainer::new(hwnd,owner.inner.clone())?;
  let lane=Rc::new(RefCell::new(AddAgentLane{owner:owner.inner.clone(),hwnd,binding,scope,ready:false,last:0,last_revision:0,retired:false,shown:false,seen:Default::default(),queue:None,inflight:None}));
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
  if !container.current()||!owner.pin_current(hwnd)||exact_hwnd(window)?!=hwnd{return Err(denied("Add Agent owner changed during attach").into())}
  let view=provisional.view.as_ref().expect("provisional Add Agent view");install_filters(view)?;install(view,lane.clone())?;
  if !container.current()||!owner.pin_current(hwnd)||!creation.publish(){return Err(denied("Add Agent owner retired during attach").into())}
  let view=provisional.take();drop(provisional);
  Ok(Self{owner:owner.inner.clone(),hwnd,owner_pin,view:Some(view),container:Some(container),lane,loaded,navigation,started:false,ready_sent:false,has_snapshot:false})
 }
 fn check(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<&WebView>{
  if !Rc::ptr_eq(&self.owner,&owner.inner)||!owner.owner_window_live()||!owner.pin_current(self.hwnd)||!self.owner_pin.current(self.hwnd)||exact_hwnd(window)?!=self.hwnd||
   !self.container.as_ref().is_some_and(|c|c.current()){return Err(denied("stale Add Agent HWND").into())}
  self.view.as_ref().ok_or_else(||denied("retired Add Agent child").into())
 }
 pub fn show(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,logical_rect:[f64;4],scale:f64)->Result<()>{
  let view=self.check(window,owner)?;if self.lane.borrow().retired{return Err(denied("Add Agent surface retired").into())}
  let _call=self.owner.call(false)?;let container=self.container.as_ref().ok_or_else(||denied("Add Agent child missing"))?;
  let mut client=RECT::default();unsafe{if !IsWindowEnabled(self.hwnd).as_bool(){return Err(denied("Add Agent owner disabled").into())}GetClientRect(self.hwnd,&mut client)?;}
  let size=[u32::try_from(client.right-client.left)?,u32::try_from(client.bottom-client.top)?];
  let b=protocol::measure(logical_rect,scale,size).ok_or_else(||denied("invalid Add Agent bounds"))?;
  container.position(b)?;view.set_bounds(rect(protocol::PhysicalBounds{x:0,y:0,width:b.width,height:b.height}))?;
  unsafe{view.controller().NotifyParentWindowPositionChanged()?;}
  view.set_visible(true)?;container.visible(true)?;
  if !self.owner.admit_reads(){return Err(denied("Add Agent surface unavailable").into())}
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
  if !post(view,json!({"version":1,"type":"add.agent.owner.ready","binding":binding,"scope":scope}))?{self.lane.borrow_mut().retire();return Ok(false)}
  self.ready_sent=true;Ok(true)
 }
 pub fn has_snapshot(&self)->bool{self.has_snapshot}
 pub fn take(&mut self)->Option<AddAgentJob>{self.lane.borrow_mut().take()}
 /// The same actual Rust draft owner produced the closed current view.
 pub fn complete_read(&mut self,job:AddAgentJob,snapshot:serde_json::Value)->Result<bool>{
  if !matches!(job.request(),AddAgentRequest::Read{..})||!self.lane.borrow().exact(&job){return Ok(false)}
  let (binding,scope,last)={let lane=self.lane.borrow();(lane.binding.clone(),lane.scope.clone(),lane.last_revision)};
  let Some(revision)=snapshot.get("revision").and_then(|v|v.as_u64()).filter(|n|*n>0&&*n<=9_007_199_254_740_991&&*n>=last)else{return Ok(false)};
  if snapshot.get("version").and_then(|v|v.as_u64())!=Some(1)||snapshot.get("scope").and_then(|v|v.as_str())!=Some(scope.as_str()){return Ok(false)}
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
  if !post(view,json!({"version":1,"type":"add.agent.owner.snapshot","binding":binding,"requestId":job.request().request_id(),"snapshot":snapshot}))?||
     !self.lane.borrow_mut().consume(&job){self.lane.borrow_mut().retire();return Ok(false)}
  self.lane.borrow_mut().last_revision=revision;self.has_snapshot=true;Ok(true)
 }
 /// Only after the actual Add draft bridge has prepared its move-only
 /// receipt. Consume the physical job, then hide and fence the exact HWND.
 /// The caller must close this child successfully before native dispatch.
 pub fn conceal_for_handoff(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,job:AddAgentJob)->Result<bool>{
  if !matches!(job.request(),AddAgentRequest::Command{..})||!self.lane.borrow().exact(&job)||unsafe{GetForegroundWindow()}!=self.hwnd{return Ok(false)}
  let _=self.check(window,owner)?;
  let (binding,id)={let lane=self.lane.borrow();(lane.binding.clone(),job.request().request_id())};
  if !self.lane.borrow_mut().consume(&job){return Ok(false)}
  owner.conceal_surface()?;self.lane.borrow_mut().shown=false;
  // Admission only, not a claim action was executed or profile saved.
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(true)?;
  if !post(view,json!({"version":1,"type":"add.agent.owner.command-result","binding":binding,"requestId":id,"accepted":true}))?{return Ok(false)}
  Ok(true)
 }
 pub fn close(&mut self)->Result<()>{
  let clear={let lane=self.lane.borrow();(!lane.retired).then(||lane.binding.clone())};
  self.lane.borrow_mut().retire();self.owner.fence_reads();
  if self.view.is_none()&&self.container.is_none(){return Ok(())}
  if let (Some(binding),Some(view))=(clear,self.view.as_ref()){
   if self.owner_pin.current(self.hwnd)&&self.container.as_ref().is_some_and(|c|c.current()){
    if let Ok(_call)=self.owner.call(true){let _=post(view,json!({"version":1,"type":"add.agent.owner.clear","binding":binding}));}
   }
  }
  self.owner.begin_drop();
  if let Some(view)=self.view.take(){
   if self.container.as_ref().is_some_and(|c|c.current()){let _=view.set_visible(false);drop(view)}
   else{self.owner.fault();std::mem::forget(view);self.owner.finish_drop();return Err(denied("Add Agent child destroyed before teardown").into())}
  }
  let result=if let Some(c)=self.container.as_mut(){c.close()}else{Ok(())};
  self.owner.finish_drop();
  if result.is_ok(){self.container.take();self.owner.occupied.set(false)}else{self.owner.fault()}
  result
 }
}
impl Drop for AddAgentSurface{fn drop(&mut self){let _=self.close();}}
