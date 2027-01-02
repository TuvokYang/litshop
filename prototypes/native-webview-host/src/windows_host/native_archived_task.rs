//! Dedicated physical archived task owner, separate from workbench and
//! settings. UI STA, exact HWND, bound private assets and one request lane.
use super::{denied,exact_hwnd,rect,response,failure,install_filters,ProvisionalView,Result,ASSETS};
use super::native_menu::{bounded_text,no_additional_objects};
use super::owner_guard::{NativePin,OwnerState,PrivateContainer,SurfacePermit,OwnerBinding};
use crate::protocol::{self,ArchivedTaskRequest,parse_archived_task_request,MAX_ARCHIVED_TASK_REQUEST,MAX_ARCHIVED_TASK_SNAPSHOT};
use raw_window_handle::HasWindowHandle;
use serde_json::json;
use std::{collections::BTreeSet,borrow::Cow,cell::{Cell,RefCell},rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::{core::{HSTRING,PWSTR},Win32::{Foundation::{HWND,RECT},UI::{Input::KeyboardAndMouse::IsWindowEnabled,WindowsAndMessaging::{GetClientRect,GetForegroundWindow}}}};
use wry::{WebContext,WebView,WebViewBuilder,WebViewBuilderExtWindows,WebViewExtWindows,NewWindowResponse,http::Request,RequestAsyncResponder};
const ENTRY:&str="https://litshop.localhost/archived-task/artifacts.html";
const SCHEME_ENTRY:&str="litshop://localhost/archived-task/artifacts.html";
const TTL:Duration=Duration::from_secs(30);
pub struct ArchivedTaskJob{
 request:ArchivedTaskRequest,ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant,
}
impl ArchivedTaskJob{
 pub fn request(&self)->&ArchivedTaskRequest{&self.request}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.permit.current()&&Instant::now()<self.deadline}
 pub fn worker_current(&self)->impl Fn()->bool+Send+Sync+'static{
  let live=self.live.clone();let permit=self.permit.clone();let deadline=self.deadline;
  move||live.load(Ordering::Acquire)&&permit.current()&&Instant::now()<deadline
 }
}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant}
struct ArchivedTaskLane{
 owner:Rc<OwnerState>,hwnd:HWND,binding:String,scope:String,ready:bool,last:u64,retired:bool,shown:bool,
 seen:BTreeSet<String>,queue:Option<ArchivedTaskJob>,inflight:Option<Inflight>,
}
impl ArchivedTaskLane{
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
  let Some(request)=parse_archived_task_request(raw)else{self.retire();return};
  if request.binding()!=self.binding||request.result_view()!=self.scope{self.retire();return}
  match &request{
   ArchivedTaskRequest::Initial{..} if self.last==0=>{},
   ArchivedTaskRequest::Command{expected_revision,request_id,..} if self.last>0&&*expected_revision==self.last&&self.seen.len()<4096&&
       !self.seen.contains(request_id)&&unsafe{GetForegroundWindow()}==self.hwnd=>{},
   _=>{self.retire();return},
  }
  let Some(permit)=self.owner.read_permit()else{self.retire();return};
  if let ArchivedTaskRequest::Command{request_id,..}=&request{self.seen.insert(request_id.clone());}
  self.queue=Some(ArchivedTaskJob{request,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),permit,deadline:Instant::now()+TTL});
 }
 fn take(&mut self)->Option<ArchivedTaskJob>{
  self.expire();if !self.active()||self.inflight.is_some(){return None}
  let j=self.queue.take()?;
  if !j.current(){self.retire();return None}
  self.inflight=Some(Inflight{ticket:j.ticket.clone(),live:j.live.clone(),permit:j.permit.clone(),deadline:j.deadline});Some(j)
 }
 fn exact(&self,j:&ArchivedTaskJob)->bool{self.active()&&j.current()&&self.inflight.as_ref().is_some_and(|x|Arc::ptr_eq(&x.ticket,&j.ticket))}
 fn consume(&mut self,j:&ArchivedTaskJob)->bool{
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
fn install(view:&WebView,lane:Rc<RefCell<ArchivedTaskLane>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{
  let settings=web.Settings()?;settings.SetAreHostObjectsAllowed(false)?;settings.SetIsWebMessageEnabled(true)?;
  web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
    let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
    if !lane.borrow().active()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
    let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();let value=bounded_text(raw,MAX_ARCHIVED_TASK_REQUEST);
    if ok{if let Some(value)=value{lane.borrow_mut().offer(value.as_bytes())}}
    Ok(())
  })),&mut token)?;
 }
 Ok(())
}
fn asset(owner:&Rc<OwnerState>,request:Request<Vec<u8>>,responder:RequestAsyncResponder){
 let uri=request.uri();
 if uri.scheme_str()!=Some(protocol::SCHEME)||uri.authority().map(|a|a.as_str())!=Some("localhost")||!owner.live.get(){responder.respond(failure(403));return}
 let key=protocol::classify_archived_task_asset(request.method().as_str(),uri.path(),uri.query(),request.body().len());
 let reply=key.and_then(|key|ASSETS.iter().find(|(name,_,_)|*name==key)).map(|(_,mime,bytes)|response(200,mime,Cow::Borrowed(bytes))).unwrap_or_else(||failure(403));
 responder.respond(reply);
}
fn post(view:&WebView,value:serde_json::Value)->Result<bool>{
 let web=view.webview();if !sender_source(&web){return Ok(false)}
 let text=serde_json::to_string(&value)?;if text.len()>MAX_ARCHIVED_TASK_SNAPSHOT{return Err(denied("archived task response bound").into())}
 unsafe{web.PostWebMessageAsJson(&HSTRING::from(text))?};Ok(true)
}
/// Exclusive private child of the actual owned sealed-result detail child. Construction,
/// COM calls, visibility and teardown must run outside GPUI App/Window borrows
/// on its pinned UI STA. The bridge's real root/revision checks remain separate.
pub struct ArchivedTaskSurface{
 owner:Rc<OwnerState>,hwnd:HWND,owner_pin:Rc<NativePin>,view:Option<WebView>,container:Option<PrivateContainer>,
 lane:Rc<RefCell<ArchivedTaskLane>>,loaded:Rc<Cell<bool>>,navigation:Rc<Cell<bool>>,started:bool,ready_sent:bool,has_snapshot:bool,
}
impl ArchivedTaskSurface{
 /// # Safety: same exact owner/STA and close-veto lifecycle as NativeWebViewHost.
 pub unsafe fn attach(window:&impl HasWindowHandle,owner:&OwnerBinding,context:&mut WebContext,binding:String,scope:String)->Result<Self>{
  if !protocol::valid_settings_binding(&binding)||!protocol::valid_archived_task_view(&scope){return Err(denied("invalid archived task binding").into())}
  if !ASSETS.iter().any(|(k,_,_)|*k=="archived-task/artifacts.html"){return Err(denied("archived task assets unavailable").into())}
  let hwnd=exact_hwnd(window)?;let owner_pin=owner.pin(hwnd)?;let mut creation=owner.creation()?;
  let container=PrivateContainer::new(hwnd,owner.inner.clone())?;
  let lane=Rc::new(RefCell::new(ArchivedTaskLane{owner:owner.inner.clone(),hwnd,binding,scope,ready:false,last:0,retired:false,shown:false,seen:BTreeSet::new(),queue:None,inflight:None}));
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
  if !container.current()||!owner.pin_current(hwnd)||exact_hwnd(window)?!=hwnd{return Err(denied("archived task owner changed during attach").into())}
  let view=provisional.view.as_ref().expect("provisional archived task view");install_filters(view)?;install(view,lane.clone())?;
  if !container.current()||!owner.pin_current(hwnd)||!creation.publish(){return Err(denied("archived task owner retired during attach").into())}
  let view=provisional.take();drop(provisional);
  Ok(Self{owner:owner.inner.clone(),hwnd,owner_pin,view:Some(view),container:Some(container),lane,loaded,navigation,started:false,ready_sent:false,has_snapshot:false})
 }
 fn check(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<&WebView>{
  if !Rc::ptr_eq(&self.owner,&owner.inner)||!owner.owner_window_live()||!owner.pin_current(self.hwnd)||!self.owner_pin.current(self.hwnd)||exact_hwnd(window)?!=self.hwnd||
   !self.container.as_ref().is_some_and(|c|c.current()){return Err(denied("stale archived task HWND").into())}
  self.view.as_ref().ok_or_else(||denied("retired archived task child").into())
 }
 pub fn show(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,logical_rect:[f64;4],scale:f64)->Result<()>{
  let view=self.check(window,owner)?;if self.lane.borrow().retired{return Err(denied("archived task surface retired").into())}
  let _call=self.owner.call(false)?;let container=self.container.as_ref().ok_or_else(||denied("archived task child missing"))?;
  let mut client=RECT::default();unsafe{if !IsWindowEnabled(self.hwnd).as_bool(){return Err(denied("archived task owner disabled").into())}GetClientRect(self.hwnd,&mut client)?;}
  let size=[u32::try_from(client.right-client.left)?,u32::try_from(client.bottom-client.top)?];
  let b=protocol::measure(logical_rect,scale,size).ok_or_else(||denied("invalid archived task bounds"))?;
  container.position(b)?;view.set_bounds(rect(protocol::PhysicalBounds{x:0,y:0,width:b.width,height:b.height}))?;
  unsafe{view.controller().NotifyParentWindowPositionChanged()?;}
  view.set_visible(true)?;container.visible(true)?;
  if !self.owner.admit_reads(){return Err(denied("archived task surface unavailable").into())}
  self.lane.borrow_mut().shown=true;
  if !self.started{view.load_url(ENTRY)?;}
  self.started=true;Ok(())
 }
 pub fn tick(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<bool>{
  self.lane.borrow_mut().expire();if self.lane.borrow().retired{return Ok(false)}
  if self.started&&!self.lane.borrow().active(){self.lane.borrow_mut().retire();return Ok(false)}
  if self.ready_sent||!self.loaded.get()||!self.navigation.get(){return Ok(true)}
  let view=self.check(window,owner)?;if !self.lane.borrow().active()||!sender_source(&view.webview()){return Ok(true)}
  let (binding,scope)={let mut lane=self.lane.borrow_mut();if lane.ready{return Ok(false)}lane.ready=true;(lane.binding.clone(),lane.scope.clone())};
  let _call=self.owner.call(false)?;
  if !post(view,json!({"version":1,"type":"sealed-task-artifact.ready","binding":binding,"resultView":scope}))?{self.lane.borrow_mut().retire();return Ok(false)}
  self.ready_sent=true;Ok(true)
 }
 pub fn has_snapshot(&self)->bool{self.has_snapshot}
 pub fn take(&mut self)->Option<ArchivedTaskJob>{self.lane.borrow_mut().take()}
 /// Only terminal projection from the actual bound result detail. Initial
 /// metadata and one genuine command each consume one exact physical job.
 pub fn complete(&mut self,job:ArchivedTaskJob,projection:serde_json::Value)->Result<bool>{
  if !self.lane.borrow().exact(&job){return Ok(false)}
  let (binding,scope,last)={let lane=self.lane.borrow();(lane.binding.clone(),lane.scope.clone(),lane.last)};
  if projection.get("resultView").and_then(|v|v.as_str())!=Some(scope.as_str()){self.lane.borrow_mut().retire();return Ok(false)}
  let request_id=match job.request(){ArchivedTaskRequest::Initial{..} if last==0=>None,
   ArchivedTaskRequest::Command{expected_revision,request_id,..} if *expected_revision==last&&last>0=>Some(request_id.clone()),_=>return Ok(false)};
  let Some(revision)=last.checked_add(1).filter(|n|*n<=9_007_199_254_740_991)else{return Ok(false)};
  let reply=json!({"version":1,"type":"sealed-task-artifact.snapshot","binding":binding,"resultView":scope,"revision":revision,"requestId":request_id,"projection":projection});
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
  if !post(view,reply)?||!self.lane.borrow_mut().consume(&job){self.lane.borrow_mut().retire();return Ok(false)}
  self.lane.borrow_mut().last=revision;self.has_snapshot=true;Ok(true)
 }
 pub fn close(&mut self)->Result<()>{
  let clear={let lane=self.lane.borrow();Some((lane.binding.clone(),lane.scope.clone(),lane.last.max(1)))};
  self.lane.borrow_mut().retire();self.owner.fence_reads();
  if self.view.is_none()&&self.container.is_none(){return Ok(())}
  if let (Some((binding,scope,revision)),Some(view))=(clear,self.view.as_ref()){
   if self.owner_pin.current(self.hwnd)&&self.container.as_ref().is_some_and(|c|c.current()){
    if let Ok(_call)=self.owner.call(true){let _=post(view,json!({"version":1,"type":"sealed-task-artifact.clear","binding":binding,"resultView":scope,"revision":revision}));}
   }
  }
  self.owner.begin_drop();
  if let Some(view)=self.view.take(){
   if self.container.as_ref().is_some_and(|c|c.current()){let _=view.set_visible(false);drop(view)}
   else{self.owner.fault();std::mem::forget(view);self.owner.finish_drop();return Err(denied("archived task child destroyed before teardown").into())}
  }
  let result=if let Some(c)=self.container.as_mut(){c.close()}else{Ok(())};
  self.owner.finish_drop();
  if result.is_ok(){self.container.take();self.owner.occupied.set(false)}else{self.owner.fault()}
  result
 }
}
impl Drop for ArchivedTaskSurface{fn drop(&mut self){let _=self.close();}}
