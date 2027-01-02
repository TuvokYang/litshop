//! Real WebView2 child construction, separated from the shipped GPUI crate.
//! The GPUI owner must invoke this only from its STA after the render/defer
//! borrow is released. In particular Wry can pump messages during creation.
use crate::protocol::{self, ReadRoute, RequestKind, PhysicalBounds};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{borrow::Cow,cell::RefCell,collections::BTreeMap,io,rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, PermissionRequestedEventHandler, WebResourceRequestedEventHandler};
use windows::{core::{HSTRING,Interface,PWSTR},Win32::{
    Foundation::{HWND,RECT},
    System::{Com::{CoGetApartmentType,CoTaskMemFree,APTTYPE,APTTYPEQUALIFIER,APTTYPE_STA,APTTYPE_MAINSTA},
        Threading::{GetCurrentProcessId,GetCurrentThreadId}},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled,WindowsAndMessaging::{GetClientRect,GetWindowThreadProcessId,IsWindow}},
}};
use wry::{http::{Request,Response}, NewWindowResponse, Rect, RequestAsyncResponder, WebView,
    WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};
include!(concat!(env!("OUT_DIR"),"/approved_assets.rs"));
mod owner_guard;
mod native_menu;
mod native_notify;
mod native_reader;
mod native_task;
mod native_artifact;
pub use native_artifact::{ArtifactJob,ArtifactReply};
use native_artifact::ArtifactLane;
mod native_task_display;
mod native_settings_snapshot;
mod native_settings;
mod native_reader_assistant;
pub use native_reader_assistant::{ReaderAssistantJob,ReaderAssistantSurface};
mod native_archived_task;
mod native_add_agent;
pub use native_add_agent::{AddAgentSurface,AddAgentJob};
pub use native_archived_task::{ArchivedTaskJob,ArchivedTaskSurface};
pub use native_settings::{SettingsJob,SettingsSurface};
pub use native_task::{TaskJob,TaskReply};
use native_task::TaskLane;
use crate::protocol::NativeTaskRequest;
pub use native_reader::{ReaderJob,ReaderReply};
use native_reader::ReaderLane;
pub use native_notify::{NotifyJob,NotifyReply};
use native_notify::NotifyLane;
use crate::protocol::NativeNotifyRequest;
pub use native_menu::{MenuJob,MenuReply};
use native_menu::MenuLane;
use crate::protocol::{NativeMenuCapability,NativeMenuOutcome,NativeMenuRequest};
pub use owner_guard::{OwnerBinding,CapturedOwnerWindow};
pub use wry::WebContext;
use owner_guard::{OwnerState,NativePin,PrivateContainer,SurfacePermit};

type Result<T> = std::result::Result<T,Box<dyn std::error::Error>>;
type Reply = Response<Cow<'static,[u8]>>;
const ENTRY_URL: &str = "https://litshop.localhost/browser.html";
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-src 'none'; worker-src 'none'; frame-ancestors 'none'";
const TIMEOUT: Duration = Duration::from_secs(15);
fn denied(s:&'static str)->io::Error { io::Error::new(io::ErrorKind::PermissionDenied,s) }

/// Read-side dispatch only. On the owner UI lane, take a job, bind it to the
/// current actual project/library native read scope; the adapter validates all
/// raw JSON fields/revisions using its existing authoritative read implementation.
/// This type does not authorize a DB open or accept a path/command.
pub struct ReadJob { id:u64, epoch:u64, ticket:Arc<()>, live:Arc<AtomicBool>, surface:SurfacePermit, route:ReadRoute, body:Vec<u8>, reader_serial:u64 }
impl ReadJob {
    pub fn route(&self)->ReadRoute {self.route}
    pub fn body(&self)->&[u8] {&self.body}
    pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.surface.current()}
    /// Native-only read admission serial; do not serialize as renderer authority.
    pub fn selection_serial(&self)->u64{self.reader_serial}
}
pub enum ReadReply { Json(Vec<u8>), Stale, Unavailable, Invalid, Unsupported }
struct Pending { epoch:u64, ticket:Arc<()>, live:Arc<AtomicBool>, deadline:Instant, job:Option<ReadJob>, responder:RequestAsyncResponder }
struct Router { owner:Rc<OwnerState>, epoch:u64, open:bool, closed:bool, next:u64, pending:BTreeMap<u64,Pending>, reader_busy:Rc<std::cell::Cell<bool>>, task_busy:Rc<std::cell::Cell<bool>>, artifact_busy:Rc<std::cell::Cell<bool>>, reader_fence:Rc<std::cell::Cell<u64>> }
impl Router {
    fn active(&self)->bool { self.owner.read_current() && self.open && !self.closed }
    fn suspend(&mut self, close:bool)->Vec<Pending> {
        self.open=false; self.closed |= close;
        match self.epoch.checked_add(1) {Some(next)=>self.epoch=next,None=>self.closed=true}
        std::mem::take(&mut self.pending).into_values().map(|p|{p.live.store(false,Ordering::Release);p}).collect()
    }
    fn expire(&mut self)->Vec<Pending> {
        let now=Instant::now();
        let ids=self.pending.iter().filter(|(_,p)|now>=p.deadline).map(|(id,_)|*id).collect::<Vec<_>>();
        ids.into_iter().filter_map(|id|self.pending.remove(&id)).map(|p|{p.live.store(false,Ordering::Release);p}).collect()
    }
}
fn response(status:u16, mime:&str, bytes:Cow<'static,[u8]>)->Reply {
    Response::builder().status(status).header("Content-Type",mime)
        .header("Cache-Control","no-store").header("X-Content-Type-Options","nosniff")
        .header("Content-Security-Policy",CSP)
        .header("Permissions-Policy","camera=(), microphone=(), geolocation=(), payment=(), usb=(), serial=(), display-capture=(), clipboard-read=()")
        .header("Referrer-Policy","no-referrer")
        .body(bytes).expect("constant response headers")
}
fn failure(status:u16)->Reply {response(status,"text/plain; charset=utf-8",Cow::Borrowed(b"Unavailable"))}
fn json(bytes:Vec<u8>)->Reply {response(200,"application/json; charset=utf-8",Cow::Owned(bytes))}
fn respond_pending(items:Vec<Pending>,status:u16) {
    // Never hold RefCell borrow while calling back into Wry.
    for p in items {p.responder.respond(failure(status))}
}
fn route_request(router:&Rc<RefCell<Router>>, request:Request<Vec<u8>>, responder:RequestAsyncResponder) {
    let uri=request.uri();
    // Wry's Win32 custom-protocol workaround restores litshop://localhost.
    // Never allow a foreign authority, userinfo, alternate port or wildcard.
    if uri.scheme_str()!=Some(protocol::SCHEME) || uri.authority().map(|a|a.as_str())!=Some("localhost") {
        responder.respond(failure(403)); return;
    }
    let preview=request.headers().get("X-Litshop-Preview").and_then(|v|v.to_str().ok())==Some("1");
    let is_json=request.headers().get("Content-Type").and_then(|v|v.to_str().ok())==Some("application/json");
    let kind=protocol::classify(request.method().as_str(),uri.path(),uri.query(),preview,is_json,request.body().len());
    match kind {
        Some(RequestKind::Asset(name)) => {
            let state=router.borrow();
            let allow=state.owner.live.get()&&!state.closed;
            drop(state);
            let reply=if !allow {failure(409)} else if let Some((_,mime,bytes))=ASSETS.iter().find(|(key,_,_)|*key==name) {
                response(200,mime,Cow::Borrowed(bytes))
            } else {failure(404)};
            responder.respond(reply);
        }
        Some(RequestKind::AssetVersion) => {
            let active=router.borrow().active();
            responder.respond(if active {json(ASSET_VERSION.as_bytes().to_vec())} else {failure(409)})
        }
        Some(RequestKind::Read(route)) => {
            let mut state=router.borrow_mut();
            if !state.active() || state.reader_busy.get() || state.task_busy.get() || state.artifact_busy.get() || state.pending.len()>=protocol::MAX_PENDING || state.next==u64::MAX {
                drop(state); responder.respond(failure(409)); return;
            }
            let Some(surface)=state.owner.read_permit() else{drop(state);responder.respond(failure(409));return};
            // Any admitted noncapability read invalidates prior selected document authority.
            if route!=ReadRoute::Capabilities{let Some(serial)=state.reader_fence.get().checked_add(1)else{drop(state);responder.respond(failure(409));return};state.reader_fence.set(serial);}
            let reader_serial=state.reader_fence.get();
            let id=state.next; state.next+=1; let epoch=state.epoch; let ticket=Arc::new(());let live=Arc::new(AtomicBool::new(true));
            state.pending.insert(id,Pending{epoch,ticket:ticket.clone(),live:live.clone(),deadline:Instant::now()+TIMEOUT,
                job:Some(ReadJob{id,epoch,ticket,live,surface,route,body:request.into_body(),reader_serial}),responder});
        }
        None => responder.respond(failure(403)),
    }
}

fn exact_hwnd(window:&impl HasWindowHandle)->Result<HWND> {
    let h=match window.window_handle()?.as_raw() {
        RawWindowHandle::Win32(h)=>HWND(h.hwnd.get() as *mut _),
        _=>return Err(denied("Win32 owner window required").into()),
    };
    unsafe {
        let mut pid=0;
        if !IsWindow(Some(h)).as_bool() || GetWindowThreadProcessId(h,Some(&mut pid))!=GetCurrentThreadId()
            || pid!=GetCurrentProcessId() {return Err(denied("current native owner HWND required").into());}
        let mut apt=APTTYPE::default(); let mut qualifier=APTTYPEQUALIFIER::default();
        CoGetApartmentType(&mut apt,&mut qualifier)?;
        if apt!=APTTYPE_STA && apt!=APTTYPE_MAINSTA {return Err(denied("STA UI thread required").into());}
    }
    Ok(h)
}
fn rect(b:PhysicalBounds)->Rect {
    Rect{position:wry::dpi::PhysicalPosition::new(b.x,b.y).into(),size:wry::dpi::PhysicalSize::new(b.width,b.height).into()}
}

/// Pinned WebView2 filters: Wry handles only the exact private scheme; deny
/// other browser requests at the actual resource event as well as CSP.
/// This is not process-level network isolation or a claim that Edge runtime
/// has no vendor background traffic. Runtime capability failures abort attach.
fn install_filters(view:&WebView)->Result<()> {
    let web=view.webview(); let env=view.environment();
    unsafe {
        let mut token=0i64;
        web.add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new(|_,args|{
            if let Some(args)=args {args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;} Ok(())
        })),&mut token)?;
        // Require all resource source kinds, including service workers, not
        // old WebView2's incomplete legacy filter. Fail closed on old runtime.
        let all=web.cast::<ICoreWebView2_22>()?;
        all.AddWebResourceRequestedFilterWithRequestSourceKinds(
            &HSTRING::from("*"),COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)?;
        web.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(move|_,args|{
            let Some(args)=args else{return Ok(())};
            let mut raw=PWSTR::null();
            args.Request()?.Uri(&mut raw)?;
            let uri=if raw.is_null(){None}else{raw.to_string().ok()};
            CoTaskMemFree(Some(raw.0.cast()));
            // Exact authority prefix + slash; custom-protocol route validation
            // independently rejects unknown paths/schemes/methods.
            if uri.as_ref().is_some_and(|s|s.starts_with("https://litshop.localhost/") || s.starts_with("data:image/png;base64,") || (s.starts_with("data:image/svg+xml,")&&s.len()<=4096)){
                return Ok(());
            }
            let reply=env.CreateWebResourceResponse(None,403,&HSTRING::from("Forbidden"),&HSTRING::from("Cache-Control: no-store\r\n"))?;
            args.SetResponse(&reply)?;
            Ok(())
        })),&mut token)?;
    }
    Ok(())
}

/// Wry's Drop targets its captured native parent even after an abnormal
/// external DestroyWindow. Never execute that Drop on a recycled private HWND.
/// Normal lifecycle retains and closes the exact child; forced destruction
/// faults the owner and quarantines the COM object until process exit.
struct ProvisionalView<'a>{view:Option<WebView>,container:&'a PrivateContainer,owner:Rc<OwnerState>}
impl ProvisionalView<'_>{
    fn take(&mut self)->WebView{self.view.take().expect("live provisional view")}
}
impl Drop for ProvisionalView<'_>{
    fn drop(&mut self){
        if let Some(view)=self.view.take(){
            if self.container.current(){drop(view)}
            else{self.owner.fault();std::mem::forget(view);}
        }
    }
}
/// Hold in the exact GPUI root entity, never in an unrelated detached modal.
pub struct NativeWebViewHost {
    owner:Rc<OwnerState>, hwnd:HWND, router:Rc<RefCell<Router>>, view:Option<WebView>, container:Option<PrivateContainer>, owner_pin:Rc<NativePin>, menu:Rc<RefCell<MenuLane>>, notify:Rc<RefCell<NotifyLane>>, reader:Rc<RefCell<ReaderLane>>,reader_busy:Rc<std::cell::Cell<bool>>,task:Rc<RefCell<TaskLane>>,task_busy:Rc<std::cell::Cell<bool>>,artifact:Rc<RefCell<ArtifactLane>>,artifact_busy:Rc<std::cell::Cell<bool>>,artifact_was_posted:bool,artifact_presented:Option<native_artifact::PresentationStamp>,artifact_withdrawn_mode:Option<bool>,task_delivered_offer:Option<(u64,String)>,settings_clear_pending:bool, started:bool, page_loaded:Rc<std::cell::Cell<bool>>, library_ready:bool, capabilities_ready:bool, visible:bool,
}
impl NativeWebViewHost {
    /// # Safety
    /// GPUI owner must retain its live HWND until close/drop (including during
    /// Wry's reentrant controller creation), and invalidate the same
    /// OwnerBinding on close. Never call from Render or with a held GPUI borrow.
    /// Use one private reviewed WebContext, no shared arbitrary browser profile.
    pub unsafe fn attach(window:&impl HasWindowHandle, owner:&OwnerBinding, context:&mut WebContext)->Result<Self> {
        let hwnd=exact_hwnd(window)?;
        // Pin native WM_CLOSE before Wry can pump messages. The owner's
        // native callback never enters a borrowed GPUI Window or App.
        let owner_pin=owner.pin(hwnd)?;
        let mut creation=owner.creation()?;
        let reader_busy=Rc::new(std::cell::Cell::new(false));let task_busy=Rc::new(std::cell::Cell::new(false));let artifact_busy=Rc::new(std::cell::Cell::new(false));let reader_fence=Rc::new(std::cell::Cell::new(1));
        let router=Rc::new(RefCell::new(Router{owner:owner.inner.clone(),epoch:1,open:false,closed:false,next:1,pending:BTreeMap::new(),reader_busy:reader_busy.clone(),task_busy:task_busy.clone(),artifact_busy:artifact_busy.clone(),reader_fence:reader_fence.clone()}));
        // Private invisible child parent ensures partial Wry setup failure
        // cannot leave a child attached directly to the ordinary owner HWND.
        let container=PrivateContainer::new(hwnd,owner.inner.clone())?;
        let protocol_router=router.clone(); let nav_router=router.clone();
        let page_loaded=Rc::new(std::cell::Cell::new(false));let page_state=page_loaded.clone();
        let menu=Rc::new(RefCell::new(MenuLane::new(owner.inner.clone())));
        let nav_menu=menu.clone();let load_menu=menu.clone();
        let notify=Rc::new(RefCell::new(NotifyLane::new(owner.inner.clone())));
        let nav_notify=notify.clone();let load_notify=notify.clone();
        let reader=Rc::new(RefCell::new(ReaderLane::new(owner.inner.clone(),reader_busy.clone(),reader_fence.clone())));
        let nav_reader=reader.clone();let load_reader=reader.clone();
        let task=Rc::new(RefCell::new(TaskLane::new(owner.inner.clone(),task_busy.clone(),reader_fence.clone())));
        let nav_task=task.clone();let load_task=task.clone();
        let artifact=Rc::new(RefCell::new(ArtifactLane::new(owner.inner.clone(),task.clone(),artifact_busy.clone(),reader_fence)));
        let nav_artifact=artifact.clone();let load_artifact=artifact.clone();
        let view=WebViewBuilder::new_with_web_context(context)
            .with_https_scheme(true).with_visible(false).with_devtools(false)
            .with_incognito(true).with_clipboard(false).with_autoplay(false)
            .with_default_context_menus(false).with_browser_accelerator_keys(false)
            .with_new_window_req_handler(|_,_|NewWindowResponse::Deny)
            .with_download_started_handler(|_,_|false)
            .with_navigation_handler(move|url|{let allow=url==ENTRY_URL && nav_router.borrow().active();if allow{nav_menu.borrow_mut().new_document();nav_notify.borrow_mut().new_document();nav_reader.borrow_mut().new_document();nav_artifact.borrow_mut().new_document();nav_task.borrow_mut().new_document();}allow})
            .with_on_page_load_handler(move|event,url|{if url==ENTRY_URL||url=="litshop://localhost/browser.html"{let done=matches!(event,wry::PageLoadEvent::Finished);page_state.set(done);if !done{load_menu.borrow_mut().new_document();load_notify.borrow_mut().new_document();load_reader.borrow_mut().new_document();load_artifact.borrow_mut().new_document();load_task.borrow_mut().new_document();}}})
            .with_asynchronous_custom_protocol(protocol::SCHEME.into(),move|_,request,responder|route_request(&protocol_router,request,responder))
            .build_as_child(&container)?;
        let mut provisional=ProvisionalView{view:Some(view),container:&container,owner:owner.inner.clone()};
        if !container.current(){return Err(denied("private child destroyed during creation; teardown uncertain").into())}
        if !owner.inner.live.get()||!owner.pin_current(hwnd)||exact_hwnd(window)?!=hwnd{
            return Err(denied("owner changed during attach").into())
        }
        install_filters(provisional.view.as_ref().expect("provisional view"))?;
        native_menu::install(provisional.view.as_ref().expect("provisional view"),menu.clone(),reader_busy.clone(),task_busy.clone(),artifact_busy.clone())?;
        native_notify::install(provisional.view.as_ref().expect("provisional view"),notify.clone(),reader_busy.clone(),task_busy.clone(),artifact_busy.clone())?;
        native_reader::install(provisional.view.as_ref().expect("provisional view"),reader.clone(),router.clone(),menu.clone(),notify.clone(),task_busy.clone(),artifact_busy.clone())?;
        native_task::install(provisional.view.as_ref().expect("provisional view"),task.clone(),router.clone(),menu.clone(),notify.clone(),reader_busy.clone(),artifact_busy.clone())?;
        native_artifact::install(provisional.view.as_ref().expect("provisional view"),artifact.clone(),router.clone(),menu.clone(),notify.clone(),reader_busy.clone(),task_busy.clone())?;
        if !container.current()||!owner.pin_current(hwnd){return Err(denied("native owner changed while installing filters").into())}
        // Close request during construction: drop actual view/container while
        // the native creation guard still holds; no child publication. The
        // owner subsequently replays the exact deferred ordinary close.
        if !creation.publish(){return Err(denied("owner close deferred during attach").into())}
        let view=provisional.take();drop(provisional);
        Ok(Self{owner:owner.inner.clone(),hwnd,router,view:Some(view),container:Some(container),owner_pin,menu,notify,reader,reader_busy,task,task_busy,artifact,artifact_busy,artifact_was_posted:false,artifact_presented:None,artifact_withdrawn_mode:None,task_delivered_offer:None,settings_clear_pending:false,started:false,page_loaded,library_ready:false,capabilities_ready:false,visible:false})
    }
    fn check(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<&WebView>{
        if !Rc::ptr_eq(&self.owner,&owner.inner)||!self.owner.live.get()||!owner.pin_current(self.hwnd)||!self.owner_pin.current(self.hwnd)||exact_hwnd(window)?!=self.hwnd {
            return Err(denied("stale native owner").into());
        }
        if !self.container.as_ref().is_some_and(|c|c.current()){return Err(denied("private child incarnation changed").into())}
        self.view.as_ref().ok_or_else(||denied("closed child").into())
    }
    /// Before an owned native modal, native PDF/editor takeover, owner
    /// deactivation or destruction: reject pending reads and hide true HWND.
    /// Failure => drop/close child before opening modal; never rely on an
    /// overlapping GPUI overlay to prevent child-window input.
    /// Fixed presentation-only event for the actual current native top
    /// document. Never a settings write/capability. A required immediate
    /// HWND conceal under an App borrow cannot call COM; the foreground
    /// suspend below posts before Wry visibility changes, or keeps the
    /// surface hidden until a real clear can be delivered on resume.
    fn clear_settings_presentation(&mut self)->Result<bool>{
        if !self.owner.live.get()||!self.owner_pin.current(self.hwnd)||!self.container.as_ref().is_some_and(|c|c.current()){return Ok(false)}
        let Some(view)=self.view.as_ref()else{return Ok(false)};
        let _call=self.owner.call(true)?;
        let posted=native_menu::post(view,serde_json::json!({"version":1,"type":"workbench.settings.clear"}))?;
        if posted{self.settings_clear_pending=false;}
        Ok(posted)
    }
    pub fn suspend(&mut self)->Result<()>{
        let _=self.clear_artifact();
        self.visible=false;self.menu.borrow_mut().visibility(false);self.notify.borrow_mut().visibility(false);self.reader.borrow_mut().visibility(false);self.artifact.borrow_mut().visibility(false);self.task.borrow_mut().visibility(false);self.task_delivered_offer=None;self.owner.fence_reads();let pending=self.router.borrow_mut().suspend(false);
        self.settings_clear_pending=true;
        // Physical hide is mandatory even on a failed presentation event.
        let _=self.clear_settings_presentation();
        if let Some(view)=&self.view {
            let _call=self.owner.call(true)?;
            let container=self.container.as_ref().ok_or_else(||denied("private child missing"))?;
            container.visible(false)?;
            respond_pending(pending,409);
            view.set_visible(false)?;
            // GPUI owner (or actual owned modal) restores its own exact focus;
            // the private container is not the parent text editor focus target.
        }
        Ok(())
    }
    /// At actual GPUI post-layout/owner completion, with measured logical
    /// client endpoints and actual window.scale_factor(), not a guessed size.
    /// Host must call suspend when owner modal opens even on platforms that
    /// temporarily re-enable the parent behind an owned dialog.
    pub fn ready(&self)->bool{self.page_loaded.get()&&self.library_ready&&self.capabilities_ready}
    pub fn visible(&self)->bool{self.visible}
    pub fn admission_current(&self)->bool{self.owner.read_current()}
    /// Fixed presentation edge only after the actual owner verifies its durable
    /// initial chat receipt. No row ID, path, profile or action permission.
    pub fn publish_independent_created(&self)->Result<bool>{
        if !self.visible||!self.owner.live.get()||!self.owner.read_current()||!self.owner_pin.current(self.hwnd)||!self.container.as_ref().is_some_and(|c|c.current()){return Ok(false)}
        let Some(view)=self.view.as_ref()else{return Ok(false)};let _call=self.owner.call(false)?;
        native_menu::post(view,serde_json::json!({"version":1,"type":"workbench.independent.created"}))
    }
    /// Warm the actual hidden document with the actual owner read facade;
    /// no native shell is replaced until its navigation and boot read succeed.
    pub fn warm_hidden(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,logical_rect:[f64;4],scale:f64)->Result<()>{
        self.layout(window,owner,logical_rect,scale,false)
    }
    pub fn resume(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,
                  logical_rect:[f64;4],scale:f64)->Result<()>{
        self.layout(window,owner,logical_rect,scale,true)
    }
    fn layout(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,logical_rect:[f64;4],scale:f64,show:bool)->Result<()>{
        if show&&self.settings_clear_pending{
            self.check(window,owner)?;
            if !self.clear_settings_presentation()?{return Err(denied("native settings presentation retirement pending").into())}
        }
        let result=(||->Result<()>{
            let view=self.check(window,owner)?;
            let _call=self.owner.call(false)?;
            let container=self.container.as_ref().ok_or_else(||denied("private child missing"))?;
            let mut client=RECT::default();
            unsafe {
                if !IsWindowEnabled(self.hwnd).as_bool(){return Err(denied("native owner disabled").into());}
                GetClientRect(self.hwnd,&mut client)?;
            }
            let width=u32::try_from(client.right-client.left)?;
            let height=u32::try_from(client.bottom-client.top)?;
            let bounds=protocol::measure(logical_rect,scale,[width,height]).ok_or_else(||denied("empty or invalid measured child"))?;
            container.position(bounds)?;
            view.set_bounds(rect(PhysicalBounds{x:0,y:0,width:bounds.width,height:bounds.height}))?;
            unsafe {view.controller().NotifyParentWindowPositionChanged()?;}
            // Actual private parent stays hidden during the boot read.
            view.set_visible(true)?;
            container.visible(show)?;
            let mut r=self.router.borrow_mut();
            if r.closed {return Err(denied("closed router").into());}
            r.open=true;
            drop(r);
            if !self.owner.admit_reads(){return Err(denied("read surface not admitted").into());}
            if !self.started {view.load_url(ENTRY_URL)?;}
            Ok(())
        })();
        if result.is_ok(){self.started=true;self.visible=show;self.menu.borrow_mut().visibility(show);self.notify.borrow_mut().visibility(show);self.reader.borrow_mut().visibility(show);self.task.borrow_mut().visibility(show);self.artifact.borrow_mut().visibility(show);} else if self.suspend().is_err(){let _=self.close_inner();}
        result
    }
    pub fn focus(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<()>{
        if !self.router.borrow().active(){return Err(denied("hidden child").into());}
        let _call=self.owner.call(false)?;
        self.check(window,owner)?.focus()?;Ok(())
    }
    /// Exact owner UI timer: expire bounded jobs, then hand a plain ReadJob
    /// to the actual serial read adapter. No GPUI or Wry responder on worker.
    pub fn take_read(&mut self)->Option<ReadJob>{
        self.reader.borrow_mut().expire();self.task.borrow_mut().expire();self.artifact.borrow_mut().expire();if self.reader_busy.get()||self.task_busy.get()||self.artifact_busy.get(){return None;}
        let _call=self.owner.call(true).ok()?;
        if !self.container.as_ref().is_some_and(|c|c.current()){self.owner.fault();return None;}
        let expired=self.router.borrow_mut().expire(); respond_pending(expired,503);
        let mut state=self.router.borrow_mut();
        if !state.active(){return None;}
        state.pending.values_mut().find_map(|p|p.job.take())
    }
    /// UI thread only. Completion from background owner-side read; stale
    /// generation, timeout, consumed token, hidden/closed owner all deny.
    /// Facade returns bounded DTO JSON, not arbitrary response headers/URLs.
    pub fn complete_read(&mut self,job:ReadJob,reply:ReadReply)->bool{self.complete_read_with_task_offer(job,reply,None)}
    /// Only the actual host may correlate a receipt-bearing actor read. An
    /// opaque v4 offer ID is presentation correlation, not actor or grant.
    /// It is attached to the exact successful native private HTTP response.
    pub fn complete_read_with_task_offer(&mut self,job:ReadJob,reply:ReadReply,offer_id:Option<&str>)->bool{
        self.task_delivered_offer=None;
        let Ok(_call)=self.owner.call(true) else{return false;};
        if !self.container.as_ref().is_some_and(|c|c.current()){self.owner.fault();return false;}
        let mut state=self.router.borrow_mut();
        if !state.pending.get(&job.id).is_some_and(|p|Arc::ptr_eq(&p.ticket,&job.ticket)) {return false;}
        let valid=job.current()&&state.active()&&state.epoch==job.epoch&&state.pending.get(&job.id)
            .is_some_and(|p|p.epoch==job.epoch&&p.job.is_none()&&Instant::now()<p.deadline);
        let pending=state.pending.remove(&job.id); drop(state);
        let Some(p)=pending else{return false};p.live.store(false,Ordering::Release);
        let mut reader_publication=None;let mut reader_rejected=false;
        let mut reply=if !valid {failure(409)} else {match reply {
            ReadReply::Json(mut bytes) if !bytes.is_empty()&&bytes.len()<=protocol::MAX_REPLY=>{
                if job.route==ReadRoute::Capabilities {
                    // Never advertise the preview\'s optional write route.
                    let ok=serde_json::from_slice::<serde_json::Value>(&bytes).ok().is_some_and(|v|{
                        v.get("version").and_then(|x|x.as_u64())==Some(1)&&v.get("readOnly").and_then(|x|x.as_bool())==Some(true)
                        &&v.get("library").and_then(|x|x.as_bool())==Some(true)&&v.get("independentChatCreate").is_none()
                    });
                    if ok {json(bytes)}else{failure(503)}
                } else {
                    // Reader affordance only from the actual successful selected-row
                    // reply, on the same physical document/read serial. Strip an
                    // unusable native projection, preserving ordinary detail read.
                    if job.route==ReadRoute::LibrarySelect{
                        if let Ok(mut value)=serde_json::from_slice::<serde_json::Value>(&bytes){
                            if value.get("snapshot").and_then(|s|s.get("nativeReader")).is_some(){
                                let context={self.reader.borrow().publication_context(job.reader_serial)};
                                match (native_reader::checked_projection(&value,job.reader_serial),context){
                                    (Some(projection),Some((document,surface)))=>{reader_publication=Some((projection,document,surface));},
                                    _=>{native_reader::strip_projection(&mut value);reader_rejected=true;}
                                }
                                match serde_json::to_vec(&value){Ok(exact) if exact.len()<=protocol::MAX_REPLY=>bytes=exact,_=>{reader_publication=None;bytes.clear();reader_rejected=true;}}
                            }
                        }
                    }
                    if bytes.is_empty(){failure(503)}else{json(bytes)}
                }
            },
            ReadReply::Stale=>failure(409),ReadReply::Invalid=>failure(400),ReadReply::Unsupported=>failure(404), _=>failure(503),
        }};
        let delivered=valid&&reply.status().is_success();
        let token=offer_id.filter(|id|delivered&&protocol::valid_task_offer_id(id)&&matches!(job.route,ReadRoute::Task|ReadRoute::TaskHistory|ReadRoute::Coordinator|ReadRoute::CoordinatorHistory|ReadRoute::Events|ReadRoute::Handoffs|ReadRoute::HandoffDetail|ReadRoute::ChatHistory)
            &&self.task.borrow().selection_read_current(job.reader_serial));
        if let Some(id)=token{reply.headers_mut().insert("x-litshop-task-offer",id.parse().expect("canonical ASCII offer ID"));}
        if delivered{match job.route{ReadRoute::Capabilities=>self.capabilities_ready=true,ReadRoute::Library=>self.library_ready=true,_=>{}}}
        p.responder.respond(reply);
        if !delivered||reader_rejected{return false}
        if let Some(id)=token{if self.task.borrow().selection_read_current(job.reader_serial){self.task_delivered_offer=Some((job.reader_serial,id.to_owned()));}}
        if let Some((projection,document,surface))=reader_publication{
            return self.reader.borrow_mut().publish_after_read(projection,document,surface)
        }
        true
    }
    fn menu_view(&self)->Option<&WebView>{
        if !self.visible||!self.ready()||!self.owner.read_current()||!self.owner.menu_surface_visible()||!self.owner_pin.current(self.hwnd)
            ||!self.container.as_ref().is_some_and(|c|c.current()){return None}
        self.view.as_ref()
    }
    /// Physical owner explicitly enables only its menu projection after
    /// actual page and boot read readiness. A page message cannot enable it.
    pub fn enable_menu(&mut self)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.menu.borrow_mut().invalidate();return Ok(false)}
        Ok(self.menu.borrow_mut().enable())
    }
    /// Actual UI-STA owner loop only: no generic IPC dispatch/read worker.
    pub fn take_menu(&mut self)->Option<MenuJob>{
        self.reader.borrow_mut().expire();self.task.borrow_mut().expire();self.artifact.borrow_mut().expire();if self.reader_busy.get()||self.task_busy.get()||self.artifact_busy.get(){return None;}
        let Some(view)=self.menu_view()else{self.menu.borrow_mut().invalidate();return None};
        let _call=self.owner.call(false).ok()?;
        if !native_menu::current_document(view){self.menu.borrow_mut().invalidate();return None}
        self.menu.borrow_mut().take()
    }
    /// After the real owner validates/prepares its exact menu action and
    /// BEFORE intentional physical conceal, consume the same live transport
    /// job once. This is NOT action approval or successful handler execution.
    pub fn admit_menu_intent(&mut self,job:&mut MenuJob)->Result<bool>{
        if self.reader_busy.get()||self.task_busy.get()||self.artifact_busy.get(){return Ok(false)}
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.menu.borrow_mut().invalidate();return Ok(false)}
        Ok(self.menu.borrow_mut().admit_intent(job))
    }
    /// Send a fresh actual owner's typed capability through precisely the
    /// current top-level private WebView; old/lost view gets no capability.
    pub fn publish_menu_capability(&mut self,capability:NativeMenuCapability)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.menu.borrow_mut().invalidate();return Ok(false)}
        let publication={self.menu.borrow().publication_context(&capability)};
        let Some((document,surface))=publication else{return Ok(false)};
        if !native_menu::post(view,native_menu::capability_wire(&capability))?{return Ok(false)}
        Ok(self.menu.borrow_mut().publish_after_post(capability,document,surface))
    }
    /// Invalidate locally even if the exact source vanished. Clear contains
    /// no private projection; send only to the still-matching real top page.
    pub fn clear_menu(&mut self)->Result<()>{
        self.menu.borrow_mut().invalidate();
        if !self.owner.live.get()||!self.owner_pin.current(self.hwnd)||
            !self.container.as_ref().is_some_and(|c|c.current()){return Ok(())}
        if let Some(view)=self.view.as_ref(){
            let _call=self.owner.call(true)?;
            let _=native_menu::post(view,native_menu::clear_wire())?;
        }
        Ok(())
    }
    /// A reply is an exact owner presentation/admission outcome, never
    /// inferred native completion. Failed/stale/hidden view returns false.
    /// Only a separately admitted intent may report handler-returned/failed.
    pub fn complete_menu(&mut self,job:MenuJob,reply:MenuReply)->Result<bool>{
        self.menu.borrow_mut().settle_admitted(&job);
        match reply{
            MenuReply::Capability(bytes) if matches!(job.request(),NativeMenuRequest::Read)=>{
                if !self.menu.borrow_mut().consume(&job){return Ok(false)}
                let Some(cap)=native_menu::parse_capability(&bytes)else{self.clear_menu()?;return Ok(false)};
                self.publish_menu_capability(cap)
            }
            MenuReply::Unavailable if matches!(job.request(),NativeMenuRequest::Read)=>{
                if !self.menu.borrow_mut().consume(&job){return Ok(false)}
                self.clear_menu()?;Ok(false)
            }
            MenuReply::Intent(outcome)=>{
                let Some(wire)=native_menu::result_wire(&job,outcome)else{return Ok(false)};
                let current=if job.admitted() {self.menu.borrow().reply_current(&job)}
                    else if outcome==NativeMenuOutcome::Rejected{self.menu.borrow_mut().consume(&job)}else{false};
                if !current{return Ok(false)}
                let Some(view)=self.menu_view()else{return Ok(false)};
                let _call=self.owner.call(false)?;
                native_menu::post(view,wire)
            }
            MenuReply::Unavailable=>{
                let Some(wire)=native_menu::result_wire(&job,NativeMenuOutcome::Rejected)else{return Ok(false)};
                if job.admitted()||!self.menu.borrow_mut().consume(&job){return Ok(false)}
                let Some(view)=self.menu_view()else{return Ok(false)};
                let _call=self.owner.call(false)?;
                native_menu::post(view,wire)
            }
            _=>Ok(false),
        }
    }
    /// Enable only after the actual Workbench has connected its same-window
    /// NativeNotifyBridge. Visibility and initial read readiness alone grant nothing.
    pub fn enable_notify(&mut self)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.notify.borrow_mut().disable();return Ok(false)}
        Ok(self.notify.borrow_mut().enable())
    }
    /// The existing view still holds an actual Notify projection. Repeated
    /// identical updates are unnecessary, but a new hidden/reloaded document
    /// must be re-projected even when the underlying Notify has not changed.
    pub fn notify_projection_current(&self)->bool{
        self.menu_view().is_some()&&self.notify.borrow().projection_current()
    }
    /// Owner STA only; not part of the serial read dispatcher.
    pub fn take_notify(&mut self)->Option<NotifyJob>{
        self.reader.borrow_mut().expire();self.task.borrow_mut().expire();self.artifact.borrow_mut().expire();if self.reader_busy.get()||self.task_busy.get()||self.artifact_busy.get(){return None;}
        let Some(view)=self.menu_view()else{self.notify.borrow_mut().disable();return None};
        let _call=self.owner.call(false).ok()?;
        if !native_menu::current_document(view){self.notify.borrow_mut().disable();return None}
        self.notify.borrow_mut().take()
    }
    /// Before actual NativeNotifyBridge::apply, consume this exact one-use
    /// displayed revision, without running any operation in this transport.
    /// Job.current remains the live physical permit for the owner's final check.
    pub fn admit_notify_intent(&mut self,job:&mut NotifyJob)->Result<bool>{
        if self.reader_busy.get()||self.task_busy.get()||self.artifact_busy.get(){return Ok(false)}
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.notify.borrow_mut().disable();return Ok(false)}
        Ok(self.notify.borrow_mut().admit_intent(job))
    }
    fn post_notify_snapshot(&self,bytes:&[u8],job:Option<&NotifyJob>)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.notify.borrow_mut().disable();return Ok(false)}
        let Some((snapshot,receipt))=native_notify::checked_snapshot(bytes)else{return Ok(false)};
        let publication={let lane=self.notify.borrow();if job.is_some_and(|j|!lane.same_document(j)){return Ok(false)}lane.publication_context(&receipt)};
        let Some((document,surface))=publication else{return Ok(false)};
        if !native_notify::post(view,native_notify::snapshot_wire(snapshot,job.map(|j|j.request().request_id())))?{return Ok(false)}
        Ok(self.notify.borrow_mut().publish_after_post(receipt,document,surface))
    }
    /// Push real actual owner projection only while no request is outstanding.
    /// The owner compares NativeNotifyView revision before periodic publication.
    pub fn publish_notify_snapshot(&mut self,bytes:&[u8])->Result<bool>{
        if !self.notify.borrow_mut().idle(){return Ok(false)}
        self.post_notify_snapshot(bytes,None)
    }
    /// Retire actual Notify presentation explicitly, not clear the real inbox.
    /// No old actions on resume until owner explicitly reconnects and projects.
    pub fn clear_notify(&mut self)->Result<()>{
        self.notify.borrow_mut().disable();
        if !self.owner.live.get()||!self.owner_pin.current(self.hwnd)||!self.container.as_ref().is_some_and(|c|c.current()){return Ok(())}
        if let Some(view)=self.view.as_ref(){let _call=self.owner.call(true)?;let _=native_notify::post(view,native_notify::clear_wire())?;}
        Ok(())
    }
    /// An action response requires the actual owner's higher revision, not an
    /// inferred empty inbox or acknowledgement. On stale/read failure send
    /// unavailable if still current. Never retry a mutation automatically.
    pub fn complete_notify(&mut self,job:NotifyJob,reply:NotifyReply)->Result<bool>{
        if !self.notify.borrow_mut().consume(&job){return Ok(false)}
        let request_id=job.request().request_id();
        if let NotifyReply::Snapshot(bytes)=reply{
            let checked=native_notify::checked_snapshot(&bytes);
            let valid=match (job.request(),checked.as_ref()){
                (NativeNotifyRequest::Read{..},Some(_))=>true,
                (NativeNotifyRequest::Intent{intent,..},Some((_,receipt)))=>job.admitted()&&receipt.scope==intent.scope()&&receipt.epoch==intent.epoch()&&receipt.revision>intent.revision(),
                _=>false,
            };
            if valid&&self.post_notify_snapshot(&bytes,Some(&job))?{return Ok(true)}
        }
        // Drop locally displayed capability on an unavailable/invalid owner
        // reply; a fresh explicit read may restore verified current revision.
        if !self.notify.borrow().same_document(&job){return Ok(false)}
        self.notify.borrow_mut().invalidate();
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view)||!self.notify.borrow().same_document(&job){return Ok(false)}
        let _=native_notify::post(view,native_notify::unavailable_wire(request_id))?;
        Ok(false)
    }
    /// Actual owner opens the native reader offer lane only after its
    /// independently reviewed selection-receipt worker is connected and
    /// the real canonical document is visible. Ready means read affordance,
    /// not a file or successful open. Renderer may reselect its current row.
    pub fn enable_reader(&mut self)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.reader.borrow_mut().disable();return Ok(false)}
        let already={self.reader.borrow().enabled()};
        if !self.reader.borrow_mut().enable(){return Ok(false)}
        if !already{match native_reader::post(view,native_reader::ready_wire()){
            Ok(true)=>{},Ok(false)=>{self.reader.borrow_mut().disable();return Ok(false)},Err(e)=>{self.reader.borrow_mut().disable();return Err(e)}
        }}
        Ok(self.reader.borrow().enabled())
    }
    /// The physical transport still retains the exact delivered selection's
    /// opaque choices. This does not guarantee actual source still opens.
    pub fn reader_projection_current(&self)->bool{self.menu_view().is_some()&&self.reader.borrow().projection_current()}
    /// Future separate owner action lanes must deny overlap with this actual
    /// pending/claimed reader transport. No provider/operation permit.
    pub fn reader_action_pending(&self)->bool{self.reader_busy.get()}
    fn reader_no_overlap(&self)->bool{!self.task_busy.get()&&!self.artifact_busy.get()&&self.router.borrow().pending.is_empty()&&!self.menu.borrow().intent_pending()&&!self.notify.borrow().intent_pending()}
    pub fn take_reader(&mut self)->Option<ReaderJob>{
        let Some(view)=self.menu_view()else{self.reader.borrow_mut().disable();return None};
        let _call=self.owner.call(false).ok()?;
        if !native_menu::current_document(view){self.reader.borrow_mut().disable();return None}
        if !self.reader_no_overlap(){return None}
        self.reader.borrow_mut().take()
    }
    /// Actual native owner prepared the exact same held read choice before
    /// calling this. Transport consumes it once; then owner claims the real
    /// retained read receipt and physically conceals before native open.
    pub fn admit_reader_intent(&mut self,job:&mut ReaderJob)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.reader.borrow_mut().disable();return Ok(false)}
        if !self.reader_no_overlap(){return Ok(false)}
        Ok(self.reader.borrow_mut().admit(job))
    }
    /// Invalidate physical presentation only; never open/close a document.
    pub fn clear_reader(&mut self)->Result<()>{
        self.reader.borrow_mut().disable();
        if !self.owner.live.get()||!self.owner_pin.current(self.hwnd)||!self.container.as_ref().is_some_and(|c|c.current()){return Ok(())}
        if let Some(view)=self.view.as_ref(){let _call=self.owner.call(true)?;let _=native_reader::post(view,native_reader::clear_wire())?;}
        Ok(())
    }
    /// Explicit admission outcome, not file opened. Intentional physical
    /// conceal/owner change forfeits old reply. No automatic replay.
    pub fn complete_reader(&mut self,job:ReaderJob,reply:ReaderReply)->Result<bool>{
        if !self.reader.borrow_mut().consume(&job){return Ok(false)}
        if reply==ReaderReply::Admitted&&!job.admitted(){return Ok(false)}
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view)||!self.reader.borrow().same_document(&job){return Ok(false)}
        native_reader::post(view,native_reader::result_wire(&job,reply))
    }
    /// Owner has connected the actual same Workbench's task gate. No select
    /// or live prompt control is available merely by loading the page.
    pub fn enable_task(&mut self)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.task.borrow_mut().disable();return Ok(false)}
        let already={self.task.borrow().enabled()};
        if !self.task.borrow_mut().enable(){return Ok(false)}
        if !already{match native_task::post(view,native_task::ready_wire()){
            Ok(true)=>{},Ok(false)=>{self.task.borrow_mut().disable();return Ok(false)},Err(e)=>{self.task.borrow_mut().disable();return Err(e)}
        }}
        Ok(self.task.borrow().enabled())
    }
    /// Actual host supplies the exact already-issued CURRENT public row from a
    /// retained independently verified native read-scope receipt. Must use the
    /// original successful ReadJob.selection_serial(), never a renderer input
    /// or new caller path. Physical task scope is still independently checked
    /// by NativeWebviewTaskOwner before native navigation or live action.
    pub fn offer_task_selection(&mut self,selection:&[u8],read_serial:u64,offer_id:&str)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.task.borrow_mut().disable();return Ok(false)}
        let Some(selection)=protocol::parse_task_selection(selection)else{return Ok(false)};
        if self.task_delivered_offer.take()!=Some((read_serial,offer_id.to_owned())){return Ok(false)}
        Ok(self.task.borrow_mut().offer_selection(selection,read_serial,offer_id))
    }
    /// Post the exact public already-issued actor coordinate only AFTER the
    /// real owner has installed the corresponding retained read receipt.
    /// Before this confirmation no TaskSelect or action can be admitted.
    pub fn publish_task_selection_offer(&mut self,bytes:&[u8],read_serial:u64,offer_id:&str)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.task.borrow_mut().disable();return Ok(false)}
        let Some(selection)=protocol::parse_task_selection(bytes)else{return Ok(false)};
        let value:serde_json::Value=serde_json::from_slice(bytes)?;
        let confirmation={self.task.borrow_mut().confirm_offer(&selection,read_serial,offer_id)};
        let Some((document,surface))=confirmation else{return Ok(false)};
        match native_task::post(view,native_task::offered_wire(value,offer_id)){
            Ok(true) if self.task.borrow().offer_current(&selection,read_serial,offer_id,document,&surface)=>Ok(true),
            Ok(_)=>{self.task.borrow_mut().invalidate();Ok(false)},
            Err(e)=>{self.task.borrow_mut().invalidate();Err(e)},
        }
    }
    pub fn task_projection_current(&self)->bool{self.menu_view().is_some()&&self.task.borrow().projection_current()}
    pub fn task_action_pending(&self)->bool{self.task_busy.get()||self.artifact_busy.get()}
    fn task_no_overlap(&self)->bool{!self.reader_busy.get()&&!self.artifact_busy.get()&&self.router.borrow().pending.is_empty()&&!self.menu.borrow().intent_pending()&&!self.notify.borrow().intent_pending()}
    pub fn take_task(&mut self)->Option<TaskJob>{
        let Some(view)=self.menu_view()else{self.task.borrow_mut().disable();return None};
        let _call=self.owner.call(false).ok()?;
        if !native_menu::current_document(view){self.task.borrow_mut().disable();return None}
        if !self.task_no_overlap(){return None}
        self.task.borrow_mut().take()
    }
    /// Consumes the exact physical one-use request before actual native
    /// selection or owner action. Job.current remains the physical permit;
    /// real task owner still rechecks actor/route/control revision.
    pub fn admit_task_request(&mut self,job:&mut TaskJob)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.task.borrow_mut().disable();return Ok(false)}
        if !self.task_no_overlap(){return Ok(false)}
        Ok(self.task.borrow_mut().admit(job))
    }
    fn post_task_snapshot(&self,bytes:&[u8],job:Option<&TaskJob>)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.task.borrow_mut().disable();return Ok(false)}
        let Some((snapshot,projection))=native_task::checked_snapshot(bytes)else{return Ok(false)};
        let publication={let lane=self.task.borrow();if job.is_some_and(|j|!lane.same_document(j)){return Ok(false)}lane.publication_context(&projection)};
        let Some((document,surface,serial))=publication else{return Ok(false)};
        if !native_task::post(view,native_task::snapshot_wire(snapshot,job.map(|j|j.request().request_id())))?{return Ok(false)}
        Ok(self.task.borrow_mut().publish_after_post(projection,document,surface,serial))
    }
    /// Push only an actual changed/reconnected current selected owner projection.
    pub fn publish_task_snapshot(&mut self,bytes:&[u8])->Result<bool>{self.post_task_snapshot(bytes,None)}
    /// Only live-action projection withdrawn. Keep the exact current read
    /// offer for explicit user selection, never an old action revision.
    pub fn withdraw_task_snapshot(&mut self)->Result<()> {
        let _=self.withdraw_artifact(false);
        self.task.borrow_mut().withdraw_actions();
        let Some(view)=self.menu_view()else{return Ok(())};
        let _call=self.owner.call(false)?;let _=native_task::post(view,native_task::withdraw_wire())?;Ok(())
    }
    /// Presentation retirement, not actor stop/close. Real owner controls
    /// native review/modal and provider lifecycle through existing handlers.
    pub fn clear_task(&mut self)->Result<()>{
        let _=self.clear_artifact();
        self.task_delivered_offer=None;self.task.borrow_mut().disable();
        if !self.owner.live.get()||!self.owner_pin.current(self.hwnd)||!self.container.as_ref().is_some_and(|c|c.current()){return Ok(())}
        if let Some(view)=self.view.as_ref(){let _call=self.owner.call(true)?;let _=native_task::post(view,native_task::clear_wire())?;}
        Ok(())
    }
    /// Replies are actual selected actor projection or exact native action
    /// receipt (prompt admitted / requested / unknown), never fake completion.
    pub fn complete_task(&mut self,job:TaskJob,reply:TaskReply)->Result<bool>{
        if !self.task.borrow_mut().consume(&job){return Ok(false)}
        let request_id=job.request().request_id();
        match reply{
            TaskReply::Snapshot(bytes) if matches!(job.request(),NativeTaskRequest::Select{..})&&job.admitted()=>{
                if self.post_task_snapshot(&bytes,Some(&job))?{return Ok(true)}
            }
            TaskReply::Receipt(bytes)=>{
                if let Some(receipt)=native_task::checked_receipt(&job,&bytes){
                    let Some(view)=self.menu_view()else{return Ok(false)};
                    let _call=self.owner.call(false)?;
                    if !native_menu::current_document(view)||!self.task.borrow().same_document(&job){return Ok(false)}
                    return native_task::post(view,native_task::result_wire(receipt,request_id))
                }
            }
            _=>{}
        }
        if !self.task.borrow().same_document(&job){return Ok(false)}
        let Some(view)=self.menu_view()else{return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view)||!self.task.borrow().same_document(&job){return Ok(false)}
        let _=native_task::post(view,native_task::unavailable_wire(request_id))?;
        Ok(false)
    }
    pub fn current_running_artifact_selection(&self)->Option<protocol::NativeTaskSelection>{
        let view=self.menu_view()?;let _call=self.owner.call(false).ok()?;
        if !native_menu::current_document(view){return None}
        self.artifact.borrow().selected()
    }
    pub fn artifact_action_pending(&self)->bool{self.artifact_busy.get()}
    pub fn artifact_projection_current(&self)->bool{self.menu_view().is_some()&&self.artifact.borrow().publication_current()}
    fn artifact_no_overlap(&self)->bool{!self.reader_busy.get()&&!self.task_busy.get()&&self.router.borrow().pending.is_empty()&&!self.menu.borrow().intent_pending()&&!self.notify.borrow().intent_pending()}
    pub fn publish_artifact_snapshot(&mut self,bytes:&[u8])->Result<protocol::ArtifactPublicationOutcome>{
        use protocol::ArtifactPublicationOutcome::{Published,BusyBeforePost,Rejected};
        // This is the ONLY retryable return, before parsing/COM or changing
        // any previously presented stamp. Once an actual host publication
        // path is entered, even a failed COM/withdrawal is never replayed.
        if self.artifact_busy.get()||!self.artifact_no_overlap(){return Ok(BusyBeforePost)}
        let serial=self.router.borrow().reader_fence.get();
        let Some((value,p,expected))=native_artifact::checked_projection(bytes,serial)else{return Ok(Rejected)};
        let stamp=native_artifact::PresentationStamp::from_projection(&p);
        if self.artifact_presented.as_ref().is_some_and(|old|old.lineage!=stamp.lineage){
            self.clear_artifact()?;if self.artifact_presented.is_some(){return Ok(Rejected)}
        }else if self.artifact_was_posted{
            self.withdraw_artifact(false)?;if self.artifact_was_posted{return Ok(Rejected)}
        }
        let Some(view)=self.menu_view()else{return Ok(Rejected)};let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.artifact.borrow_mut().invalidate();return Ok(Rejected)}
        let context={self.artifact.borrow().publication_context(&p)};
        let Some((document,surface,serial))=context else{return Ok(Rejected)};
        if !native_artifact::post(view,value)?{self.artifact.borrow_mut().invalidate();return Ok(Rejected)}
        let installed=self.artifact.borrow_mut().publish_after_post(p,expected,document,surface,serial);
        let mut needs_clear=true;
        if !installed{
            self.artifact.borrow_mut().invalidate();
            needs_clear=!native_artifact::post(view,stamp.clear_wire()).unwrap_or(false);
        }
        self.artifact_was_posted=needs_clear;
        self.artifact_presented=needs_clear.then_some(stamp);self.artifact_withdrawn_mode=None;Ok(if installed{Published}else{Rejected})
    }
    pub fn take_artifact(&mut self)->Option<ArtifactJob>{
        let Some(view)=self.menu_view()else{self.artifact.borrow_mut().invalidate();return None};
        let _call=self.owner.call(false).ok()?;
        if !native_menu::current_document(view){self.artifact.borrow_mut().invalidate();return None}
        if !self.artifact_no_overlap(){return None}self.artifact.borrow_mut().take()
    }
    pub fn admit_artifact(&mut self,job:&mut ArtifactJob)->Result<bool>{
        let Some(view)=self.menu_view()else{return Ok(false)};let _call=self.owner.call(false)?;
        if !native_menu::current_document(view){self.artifact.borrow_mut().invalidate();return Ok(false)}
        if !self.artifact_no_overlap(){return Ok(false)}Ok(self.artifact.borrow_mut().admit(job))
    }
    pub fn complete_artifact(&mut self,job:ArtifactJob,reply:ArtifactReply)->Result<bool>{
        if !self.artifact.borrow().reply_current(&job){self.artifact.borrow_mut().invalidate();return Ok(false)}
        let Some(view)=self.menu_view()else{self.artifact.borrow_mut().invalidate();return Ok(false)};
        let _call=self.owner.call(false)?;
        if !native_menu::current_document(view)||!self.artifact.borrow().reply_current(&job){self.artifact.borrow_mut().invalidate();return Ok(false)}
        let (value,success)=native_artifact::result_wire(&job,reply);
        let posted=native_artifact::post(view,value);
        let accepted=self.artifact.borrow_mut().consume_after_post(&job,success&&posted.as_ref().is_ok_and(|v|*v));
        posted?;Ok(accepted)
    }
    /// Temporary projection withdrawal. Keep exact posted lineage only
    /// as a display stamp; all physical action/choice permits are gone.
    pub fn withdraw_artifact(&mut self,historical:bool)->Result<()>{
        self.artifact.borrow_mut().invalidate();
        if self.artifact_withdrawn_mode==Some(historical){return Ok(())}
        let Some(stamp)=self.artifact_presented.clone()else{return Ok(())};
        let posted=if let Some(view)=self.menu_view(){let _call=self.owner.call(false)?;if native_menu::current_document(view){native_artifact::post(view,stamp.withdraw_wire(historical))?}else{false}}else{false};
        if !posted{return Err(denied("native artifact withdrawal unavailable").into())}
        self.artifact_was_posted=false;self.artifact_withdrawn_mode=Some(historical);Ok(())
    }
    /// Definitive owner/selection/attempt loss, including a previously
    /// withdrawn view: target the exact posted stamp, not a newer display.
    pub fn clear_artifact(&mut self)->Result<()>{
        self.artifact.borrow_mut().invalidate();
        let Some(stamp)=self.artifact_presented.clone()else{return Ok(())};
        if !self.owner.live.get()||!self.owner_pin.current(self.hwnd)||!self.container.as_ref().is_some_and(|c|c.current()){return Ok(())}
        let posted=if let Some(view)=self.view.as_ref(){let _call=self.owner.call(true)?;native_artifact::post(view,stamp.clear_wire())?}else{false};
        if posted{self.artifact_was_posted=false;self.artifact_presented=None;self.artifact_withdrawn_mode=None;}
        Ok(())
    }
    /// Existing native close/dirty guard calls this only after it has itself
    /// approved closure. A failed child cleanup remains observable; ordinary
    /// user close must not be silently converted to a direct window removal.
    pub fn close(&mut self)->Result<()>{self.close_inner()}
    fn close_inner(&mut self)->Result<()>{
        self.visible=false;self.menu.borrow_mut().close();self.notify.borrow_mut().close();self.reader.borrow_mut().close();self.artifact.borrow_mut().close();self.task.borrow_mut().close();self.task_delivered_offer=None;self.owner.fence_reads();let pending=self.router.borrow_mut().suspend(true);
        // Last best-effort exact private page presentation retirement. A
        // genuinely closing/destroyed page never resumes even if this fails.
        self.settings_clear_pending=true;let _=self.clear_settings_presentation();
        if self.view.is_none()&&self.container.is_none(){return Ok(())}
        self.owner.begin_drop();
        if self.container.as_ref().is_some_and(|c|c.current()){respond_pending(pending,409);}else{drop(pending);}
        if let Some(view)=self.view.take(){
            if self.container.as_ref().is_some_and(|c|c.current()){
                let _=view.set_visible(false);drop(view);
            }else{
                // Abnormal forced destruction, not a successful native close.
                self.owner.fault();std::mem::forget(view);
                self.owner.finish_drop();
                return Err(denied("native child destroyed before orderly teardown").into());
            }
        }
        let result=if let Some(container)=self.container.as_mut(){container.close()}else{Ok(())};
        self.owner.finish_drop();
        if result.is_ok(){self.container.take();self.owner.occupied.set(false);}else{self.owner.fault();}
        result
    }
}
impl Drop for NativeWebViewHost {fn drop(&mut self){let _=self.close_inner();}}
