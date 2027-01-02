//! Dedicated physical Agent settings surface. Separate exact document,
//! private child HWND, owner pin and UI-STA lane. No mainframe router, daemon,
//! HTTP settings endpoint or generic IPC. Native owner prepares its existing
//! move-only handoff before the physical surface is concealed.
use super::{denied,exact_hwnd,rect,response,failure,install_filters,ProvisionalView,Result,ASSETS};
use super::native_menu::{bounded_text,no_additional_objects};
use super::owner_guard::{NativePin,OwnerState,PrivateContainer,SurfacePermit,OwnerBinding};
use super::native_settings_snapshot::checked_snapshot;
use crate::protocol::{self,SettingsGate,SettingsRequest,SettingsReview,SettingsDefaultsResult,SettingsGlobalBuiltinResult,SettingsGlobalRulesResult,parse_settings_request,MAX_SETTINGS_REQUEST,MAX_SETTINGS_SNAPSHOT};
use raw_window_handle::HasWindowHandle;
use serde_json::json;
use std::{borrow::Cow,cell::{Cell,RefCell},rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::{core::{HSTRING,PWSTR},Win32::{Foundation::{HWND,RECT},UI::{Input::KeyboardAndMouse::IsWindowEnabled,WindowsAndMessaging::GetClientRect}}};
use wry::{WebContext,WebView,WebViewBuilder,WebViewBuilderExtWindows,WebViewExtWindows,NewWindowResponse,http::Request,RequestAsyncResponder};
const ENTRY:&str="https://litshop.localhost/settings/settings.html";
const SCHEME_ENTRY:&str="litshop://localhost/settings/settings.html";
const TTL:Duration=Duration::from_secs(15);

pub struct SettingsJob{
 request:SettingsRequest,body:Option<Vec<u8>>,ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant,
}
impl SettingsJob{
 pub fn request(&self)->&SettingsRequest{&self.request}
 pub fn intent_body(&self)->Option<&[u8]>{self.body.as_deref()}
 pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.permit.current()&&Instant::now()<self.deadline}
 /// Send-only lifetime of the exact private physical request. No HWND,
 /// owner Rc, callback, mutable state or alternate request can cross worker.
 pub fn worker_current(&self)->impl Fn()->bool+Send+Sync+'static{
  let live=self.live.clone();let permit=self.permit.clone();let deadline=self.deadline;
  move||live.load(Ordering::Acquire)&&permit.current()&&Instant::now()<deadline
 }
}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,permit:SurfacePermit,deadline:Instant}
struct SettingsLane{
 owner:Rc<OwnerState>,gate:SettingsGate,shown:bool,queue:Option<SettingsJob>,inflight:Option<Inflight>,
}
impl SettingsLane{
 fn active(&self)->bool{self.shown&&!self.gate.retired()&&self.owner.read_current()&&self.owner.menu_surface_visible()}
 fn retire(&mut self){
  self.gate.retire();self.shown=false;
  if let Some(j)=self.queue.take(){j.live.store(false,Ordering::Release)}
  if let Some(j)=self.inflight.take(){j.live.store(false,Ordering::Release)}
 }
 fn expire(&mut self){
  if self.queue.as_ref().is_some_and(|j|!j.current())||self.inflight.as_ref().is_some_and(|j|!j.live.load(Ordering::Acquire)||!j.permit.current()||Instant::now()>=j.deadline){self.retire()}
 }
 fn offer(&mut self,raw:&[u8]){
  self.expire();if !self.active()||self.queue.is_some()||self.inflight.is_some(){return}
  let Some((request,body))=parse_settings_request(raw)else{return};
  let Some(permit)=self.owner.read_permit()else{return};
  if !self.gate.offer(&request){return}
  self.queue=Some(SettingsJob{request,body:body.map(|s|s.to_vec()),ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),permit,deadline:Instant::now()+TTL});
 }
 fn take(&mut self)->Option<SettingsJob>{
  self.expire();if !self.active()||self.inflight.is_some(){return None}
  let j=self.queue.take()?;
  if !j.current(){self.retire();return None}
  self.inflight=Some(Inflight{ticket:j.ticket.clone(),live:j.live.clone(),permit:j.permit.clone(),deadline:j.deadline});Some(j)
 }
 fn exact(&self,j:&SettingsJob)->bool{self.active()&&j.current()&&self.inflight.as_ref().is_some_and(|x|Arc::ptr_eq(&x.ticket,&j.ticket))}
 fn consume(&mut self,j:&SettingsJob)->bool{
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
fn install(view:&WebView,lane:Rc<RefCell<SettingsLane>>)->Result<()>{
 let web=view.webview();let mut token=0i64;
 unsafe{
  let settings=web.Settings()?;settings.SetAreHostObjectsAllowed(false)?;settings.SetIsWebMessageEnabled(true)?;
  web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
    let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
    if !lane.borrow().active()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
    let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();let value=bounded_text(raw,MAX_SETTINGS_REQUEST);
    if ok{if let Some(value)=value{lane.borrow_mut().offer(value.as_bytes())}}
    Ok(())
  })),&mut token)?;
 }
 Ok(())
}
fn asset(owner:&Rc<OwnerState>,request:Request<Vec<u8>>,responder:RequestAsyncResponder){
 let uri=request.uri();
 if uri.scheme_str()!=Some(protocol::SCHEME)||uri.authority().map(|a|a.as_str())!=Some("localhost")||!owner.live.get(){responder.respond(failure(403));return}
 let key=protocol::classify_settings_asset(request.method().as_str(),uri.path(),uri.query(),request.body().len());
 let reply=key.and_then(|key|ASSETS.iter().find(|(name,_,_)|*name==key)).map(|(_,mime,bytes)|response(200,mime,Cow::Borrowed(bytes))).unwrap_or_else(||failure(403));
 responder.respond(reply);
}
fn post(view:&WebView,value:serde_json::Value)->Result<bool>{
 let web=view.webview();if !sender_source(&web){return Ok(false)}
 let text=serde_json::to_string(&value)?;if text.len()>MAX_SETTINGS_SNAPSHOT{return Err(denied("settings response bound").into())}
 unsafe{web.PostWebMessageAsJson(&HSTRING::from(text))?};Ok(true)
}
/// Exclusive private child of the actual dedicated AgentWindow. Construction,
/// COM calls, visibility and teardown must run outside GPUI App/Window borrows
/// on its pinned UI STA. The bridge's real root/revision checks remain separate.
pub struct SettingsSurface{
 owner:Rc<OwnerState>,hwnd:HWND,owner_pin:Rc<NativePin>,view:Option<WebView>,container:Option<PrivateContainer>,
 lane:Rc<RefCell<SettingsLane>>,loaded:Rc<Cell<bool>>,navigation:Rc<Cell<bool>>,started:bool,ready_sent:bool,review:Option<SettingsReview>,
}
impl SettingsSurface{
 /// # Safety: same exact owner/STA and close-veto lifecycle as NativeWebViewHost.
 pub unsafe fn attach(window:&impl HasWindowHandle,owner:&OwnerBinding,context:&mut WebContext,binding:String)->Result<Self>{
  let gate=SettingsGate::new(binding).ok_or_else(||denied("invalid settings document binding"))?;
  if !ASSETS.iter().any(|(k,_,_)|*k=="settings/settings.html"){return Err(denied("settings assets unavailable").into())}
  let hwnd=exact_hwnd(window)?;let owner_pin=owner.pin(hwnd)?;let mut creation=owner.creation()?;
  let container=PrivateContainer::new(hwnd,owner.inner.clone())?;
  let lane=Rc::new(RefCell::new(SettingsLane{owner:owner.inner.clone(),gate,shown:false,queue:None,inflight:None}));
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
  if !container.current()||!owner.pin_current(hwnd)||exact_hwnd(window)?!=hwnd{return Err(denied("settings owner changed during attach").into())}
  let view=provisional.view.as_ref().expect("provisional settings view");install_filters(view)?;install(view,lane.clone())?;
  if !container.current()||!owner.pin_current(hwnd)||!creation.publish(){return Err(denied("settings owner retired during attach").into())}
  let view=provisional.take();drop(provisional);
  Ok(Self{owner:owner.inner.clone(),hwnd,owner_pin,view:Some(view),container:Some(container),lane,loaded,navigation,started:false,ready_sent:false,review:None})
 }
 fn check(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<&WebView>{
  if !Rc::ptr_eq(&self.owner,&owner.inner)||!owner.owner_window_live()||!owner.pin_current(self.hwnd)||!self.owner_pin.current(self.hwnd)||exact_hwnd(window)?!=self.hwnd||
   !self.container.as_ref().is_some_and(|c|c.current()){return Err(denied("stale settings HWND").into())}
  self.view.as_ref().ok_or_else(||denied("retired settings child").into())
 }
 pub fn show(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,logical_rect:[f64;4],scale:f64)->Result<()>{
  let view=self.check(window,owner)?;if self.lane.borrow().gate.retired()||self.review.is_some(){return Err(denied("settings surface retired").into())}
  let _call=self.owner.call(false)?;let container=self.container.as_ref().ok_or_else(||denied("settings child missing"))?;
  let mut client=RECT::default();unsafe{if !IsWindowEnabled(self.hwnd).as_bool(){return Err(denied("settings owner disabled").into())}GetClientRect(self.hwnd,&mut client)?;}
  let size=[u32::try_from(client.right-client.left)?,u32::try_from(client.bottom-client.top)?];
  let b=protocol::measure(logical_rect,scale,size).ok_or_else(||denied("invalid settings bounds"))?;
  container.position(b)?;view.set_bounds(rect(protocol::PhysicalBounds{x:0,y:0,width:b.width,height:b.height}))?;
  unsafe{view.controller().NotifyParentWindowPositionChanged()?;}
  view.set_visible(true)?;container.visible(true)?;
  if !self.owner.admit_reads(){return Err(denied("settings surface unavailable").into())}
  self.lane.borrow_mut().shown=true;
  if !self.started{view.load_url(ENTRY)?;}
  self.started=true;Ok(())
 }
 pub fn tick(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<bool>{
  self.lane.borrow_mut().expire();if self.lane.borrow().gate.retired(){return Ok(false)}
  if self.ready_sent||!self.loaded.get()||!self.navigation.get(){return Ok(true)}
  let view=self.check(window,owner)?;if !self.lane.borrow().active()||!sender_source(&view.webview()){return Ok(true)}
  let binding={let mut lane=self.lane.borrow_mut();if !lane.gate.ready(){return Ok(false)}lane.gate.binding().to_owned()};
  let _call=self.owner.call(false)?;
  if !post(view,json!({"version":1,"type":"agent.settings.owner.ready","binding":binding}))?{self.lane.borrow_mut().retire();return Ok(false)}
  self.ready_sent=true;Ok(true)
 }
 pub fn has_snapshot(&self)->bool{self.lane.borrow().gate.last()>0}
 pub fn take(&mut self)->Option<SettingsJob>{self.lane.borrow_mut().take()}
 /// Called after the actual bridge's background read returned and owner
 /// scope was rechecked on the GUI. Publish only the exact new sanitized view.
 pub fn complete_read(&mut self,job:SettingsJob,bytes:Vec<u8>)->Result<bool>{
  if !matches!(job.request(),SettingsRequest::Read{..})||!self.lane.borrow().exact(&job){return Ok(false)}
  let Some((snapshot,p))=checked_snapshot(&bytes)else{self.lane.borrow_mut().retire();return Ok(false)};
  let binding={let lane=self.lane.borrow();if !lane.gate.can_publish(&p){return Ok(false)}lane.gate.binding().to_owned()};
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
  if !post(view,json!({"version":1,"type":"agent.settings.owner.snapshot","binding":binding,"snapshot":snapshot}))?{self.lane.borrow_mut().retire();return Ok(false)}
  let mut lane=self.lane.borrow_mut();Ok(lane.consume(&job)&&lane.gate.publish(p))
 }
 /// Actual explicit Apply settlement. Job was consumed by the same owner UI
 /// action, never by the WebMessage callback. Return exact receipt first,
 /// then queue only one internal fresh read of the real registry. No
 /// renderer re-read/retry/optimistic save, even when result is uncertain.
 pub fn complete_defaults(&mut self,job:SettingsJob,result:SettingsDefaultsResult)->Result<bool>{
  let SettingsRequest::Review{review,..}=job.request()else{return Ok(false)};
  if !result.matches(review)||!self.lane.borrow().exact(&job)||!self.lane.borrow().gate.review_current(review){return Ok(false)}
  let review=review.clone();
  let binding=self.lane.borrow().gate.binding().to_owned();
  let mut value=json!({"version":1,"type":"agent.settings.owner.defaults-result","binding":binding,"viewId":review.view_id,"requestId":review.request_id,
    "outcome":match result{SettingsDefaultsResult::Applied{..}=>"applied",SettingsDefaultsResult::Rejected=>"rejected",SettingsDefaultsResult::Uncertain=>"uncertain"}});
  if let SettingsDefaultsResult::Applied{profile_revision}=result{value["profileRevision"]=json!(profile_revision);}
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
  if !post(view,value)?{self.lane.borrow_mut().retire();return Ok(false)}
  let mut lane=self.lane.borrow_mut();
  if !lane.consume(&job)||!lane.gate.defaults_result(&review,result){lane.retire();return Ok(false)}
  let Some(permit)=lane.owner.read_permit()else{lane.retire();return Ok(false)};
  // This is a new owner-side read, not permission to re-submit the Apply.
  let binding=lane.gate.binding().to_owned();
  lane.queue=Some(SettingsJob{request:SettingsRequest::Read{binding},body:None,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),permit,deadline:Instant::now()+TTL});
  Ok(true)
 }
 /// Dedicated one-row Apply completion, never a native form return or
 /// a profile revision. Only one actual internal refresh follows receipt.
 pub fn complete_global_builtin(&mut self,job:SettingsJob,result:SettingsGlobalBuiltinResult)->Result<bool>{
  let SettingsRequest::Review{review,..}=job.request()else{return Ok(false)};
  if !result.matches(review)||!self.lane.borrow().exact(&job)||!self.lane.borrow().gate.review_current(review){return Ok(false)}
  let review=review.clone();let binding=self.lane.borrow().gate.binding().to_owned();
  let value=json!({"version":1,"type":"agent.settings.owner.global-builtin-result","binding":binding,"viewId":review.view_id,"requestId":review.request_id,
    "outcome":match result{SettingsGlobalBuiltinResult::Applied=>"applied",SettingsGlobalBuiltinResult::Rejected=>"rejected",SettingsGlobalBuiltinResult::Uncertain=>"uncertain"}});
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
  if !post(view,value)?{self.lane.borrow_mut().retire();return Ok(false)}
  let mut lane=self.lane.borrow_mut();
  if !lane.consume(&job)||!lane.gate.global_builtin_result(&review,result){lane.retire();return Ok(false)}
  let Some(permit)=lane.owner.read_permit()else{lane.retire();return Ok(false)};
  let binding=lane.gate.binding().to_owned();
  lane.queue=Some(SettingsJob{request:SettingsRequest::Read{binding},body:None,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),permit,deadline:Instant::now()+TTL});
  Ok(true)
 }
 pub fn complete_global_rules(&mut self,job:SettingsJob,result:SettingsGlobalRulesResult)->Result<bool>{
  let SettingsRequest::Review{review,..}=job.request()else{return Ok(false)};
  if !result.matches(review)||!self.lane.borrow().exact(&job)||!self.lane.borrow().gate.review_current(review){return Ok(false)}
  let review=review.clone();let binding=self.lane.borrow().gate.binding().to_owned();
  let value=json!({"version":1,"type":"agent.settings.owner.global-rules-result","binding":binding,"viewId":review.view_id,"requestId":review.request_id,
    "outcome":match result{SettingsGlobalRulesResult::Applied=>"applied",SettingsGlobalRulesResult::Rejected=>"rejected",SettingsGlobalRulesResult::Uncertain=>"uncertain"}});
  let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
  if !post(view,value)?{self.lane.borrow_mut().retire();return Ok(false)}
  let mut lane=self.lane.borrow_mut();
  if !lane.consume(&job)||!lane.gate.global_rules_result(&review,result){lane.retire();return Ok(false)}
  let Some(permit)=lane.owner.read_permit()else{lane.retire();return Ok(false)};
  let binding=lane.gate.binding().to_owned();
  lane.queue=Some(SettingsJob{request:SettingsRequest::Read{binding},body:None,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),permit,deadline:Instant::now()+TTL});
  Ok(true)
 }
 /// Host already holds the exact existing bridge's move-only form receipt.
 /// Consume projection, conceal real HWND before the caller dispatches native
 /// form, and never let a renderer-supplied token authorize persistence.
 pub fn conceal_for_review(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,job:SettingsJob)->Result<bool>{
  let SettingsRequest::Review{review,..}=job.request()else{return Ok(false)};
  if matches!(&review.command,protocol::SettingsCommand::ApplyProfileDefaults{..}|protocol::SettingsCommand::ApplyProfileConfiguration{..}|protocol::SettingsCommand::ApplyGlobalBuiltin{..}|protocol::SettingsCommand::ApplyGlobalRules{..}){return Ok(false)}
  self.check(window,owner)?;
  if !self.lane.borrow().exact(&job)||!self.lane.borrow().gate.review_current(review){return Ok(false)}
  let review=review.clone();
  if !self.lane.borrow_mut().consume(&job){return Ok(false)}
  // Actual HWND hide and permit fence. No COM from the GPUI prepare borrow.
  owner.conceal_surface()?;
  self.lane.borrow_mut().shown=false;self.review=Some(review);Ok(true)
 }
 /// Native form dispatch completed (not saved). The exact old document is
 /// concealed and retired after its one matching review-ended event. The
 /// existing native editor remains visible; no silent automatic replay.
 pub fn finish_review(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<()>{
  let Some(review)=self.review.take()else{return Err(denied("settings review unavailable").into())};
  let current={let lane=self.lane.borrow();lane.gate.review_current(&review)};
  if current{
   let view=self.check(window,owner)?;let _call=self.owner.call(true)?;
   let binding=self.lane.borrow().gate.binding().to_owned();
   let _=post(view,json!({"version":1,"type":"agent.settings.owner.review-ended","binding":binding,"viewId":review.view_id,"requestId":review.request_id}))?;
   let _=self.lane.borrow_mut().gate.review_ended(&review);
  }
  self.close()
 }
 pub fn close(&mut self)->Result<()>{
  let clear={let mut lane=self.lane.borrow_mut();let revision=lane.gate.last();let binding=lane.gate.binding().to_owned();if revision>0&&!lane.gate.retired(){let _=lane.gate.clear(revision);Some((binding,revision))}else{None}};
  self.lane.borrow_mut().retire();self.review=None;self.owner.fence_reads();
  if self.view.is_none()&&self.container.is_none(){return Ok(())}
  if let (Some((binding,revision)),Some(view))=(clear,self.view.as_ref()){
   if self.owner_pin.current(self.hwnd)&&self.container.as_ref().is_some_and(|c|c.current()){
    if let Ok(_call)=self.owner.call(true){let _=post(view,json!({"version":1,"type":"agent.settings.owner.clear","binding":binding,"revision":revision}));}
   }
  }
  self.owner.begin_drop();
  if let Some(view)=self.view.take(){
   if self.container.as_ref().is_some_and(|c|c.current()){let _=view.set_visible(false);drop(view)}
   else{self.owner.fault();std::mem::forget(view);self.owner.finish_drop();return Err(denied("settings child destroyed before teardown").into())}
  }
  let result=if let Some(c)=self.container.as_mut(){c.close()}else{Ok(())};
  self.owner.finish_drop();
  if result.is_ok(){self.container.take();self.owner.occupied.set(false)}else{self.owner.fault()}
  result
 }
}
impl Drop for SettingsSurface{fn drop(&mut self){let _=self.close();}}
