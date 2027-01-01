//! Real WebView2 child construction, separated from the shipped GPUI crate.
//! The GPUI owner must invoke this only from its STA after the render/defer
//! borrow is released. In particular Wry can pump messages during creation.
use crate::protocol::{self, ReadRoute, RequestKind, PhysicalBounds};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{borrow::Cow,cell::{Cell,RefCell},collections::BTreeMap,io,rc::Rc,sync::Arc,time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, PermissionRequestedEventHandler, WebResourceRequestedEventHandler};
use windows::{core::{HSTRING,Interface,PWSTR},Win32::{
    Foundation::{HWND,RECT},
    System::{Com::{CoGetApartmentType,CoTaskMemFree,APTTYPE,APTTYPEQUALIFIER,APTTYPE_STA,APTTYPE_MAINSTA},
        Threading::{GetCurrentProcessId,GetCurrentThreadId}},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled,WindowsAndMessaging::{GetClientRect,GetWindowThreadProcessId,IsWindow}},
}};
use wry::{http::{Request,Response}, NewWindowResponse, Rect, RequestAsyncResponder, WebContext, WebView,
    WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};
include!(concat!(env!("OUT_DIR"),"/approved_assets.rs"));

type Result<T> = std::result::Result<T,Box<dyn std::error::Error>>;
type Reply = Response<Cow<'static,[u8]>>;
const ENTRY_URL: &str = "https://litshop.localhost/browser.html";
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-src 'none'; worker-src 'none'; frame-ancestors 'none'";
const TIMEOUT: Duration = Duration::from_secs(15);
fn denied(s:&'static str)->io::Error { io::Error::new(io::ErrorKind::PermissionDenied,s) }

/// Single native owner-window incarnation, NOT a grant. It must be revoked
/// before removing the GPUI window. Non-Send and non-clone public handle.
pub struct OwnerBinding { inner: Rc<OwnerState> }
struct OwnerState { live:Cell<bool>, occupied:Cell<bool> }
impl OwnerBinding {
    pub fn new()->Self { Self{inner:Rc::new(OwnerState{live:Cell::new(true),occupied:Cell::new(false)})} }
    pub fn revoke(&self) { self.inner.live.set(false); }
}
impl Default for OwnerBinding { fn default()->Self {Self::new()} }
impl Drop for OwnerBinding { fn drop(&mut self) {self.revoke()} }

/// Read-side dispatch only. On the owner UI lane, take a job, bind it to the
/// current actual project/library native read scope; the adapter validates all
/// raw JSON fields/revisions using its existing authoritative read implementation.
/// This type does not authorize a DB open or accept a path/command.
pub struct ReadJob { id:u64, epoch:u64, ticket:Arc<()>, route:ReadRoute, body:Vec<u8> }
impl ReadJob {
    pub fn route(&self)->ReadRoute {self.route}
    pub fn body(&self)->&[u8] {&self.body}
}
pub enum ReadReply { Json(Vec<u8>), Stale, Unavailable }
struct Pending { epoch:u64, ticket:Arc<()>, deadline:Instant, job:Option<ReadJob>, responder:RequestAsyncResponder }
struct Router { owner:Rc<OwnerState>, epoch:u64, open:bool, closed:bool, next:u64, pending:BTreeMap<u64,Pending> }
impl Router {
    fn active(&self)->bool { self.owner.live.get() && self.open && !self.closed }
    fn suspend(&mut self, close:bool)->Vec<Pending> {
        self.open=false; self.closed |= close;
        match self.epoch.checked_add(1) {Some(next)=>self.epoch=next,None=>self.closed=true}
        std::mem::take(&mut self.pending).into_values().collect()
    }
    fn expire(&mut self)->Vec<Pending> {
        let now=Instant::now();
        let ids=self.pending.iter().filter(|(_,p)|now>=p.deadline).map(|(id,_)|*id).collect::<Vec<_>>();
        ids.into_iter().filter_map(|id|self.pending.remove(&id)).collect()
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
            if !state.active() || state.pending.len()>=protocol::MAX_PENDING || state.next==u64::MAX {
                drop(state); responder.respond(failure(409)); return;
            }
            let id=state.next; state.next+=1; let epoch=state.epoch; let ticket=Arc::new(());
            state.pending.insert(id,Pending{epoch,ticket:ticket.clone(),deadline:Instant::now()+TIMEOUT,
                job:Some(ReadJob{id,epoch,ticket,route,body:request.into_body()}),responder});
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
            if uri.as_ref().is_some_and(|s|s.starts_with("https://litshop.localhost/") || s.starts_with("data:image/png;base64,")){
                return Ok(());
            }
            let reply=env.CreateWebResourceResponse(None,403,&HSTRING::from("Forbidden"),&HSTRING::from("Cache-Control: no-store\r\n"))?;
            args.SetResponse(&reply)?;
            Ok(())
        })),&mut token)?;
    }
    Ok(())
}

/// Hold in the exact GPUI root entity, never in an unrelated detached modal.
pub struct NativeWebViewHost {
    owner:Rc<OwnerState>, hwnd:HWND, router:Rc<RefCell<Router>>, view:Option<WebView>, started:bool,
}
impl NativeWebViewHost {
    /// # Safety
    /// GPUI owner must retain its live HWND until close/drop (including during
    /// Wry's reentrant controller creation), and invalidate the same
    /// OwnerBinding on close. Never call from Render or with a held GPUI borrow.
    /// Use one private reviewed WebContext, no shared arbitrary browser profile.
    pub unsafe fn attach(window:&impl HasWindowHandle, owner:&OwnerBinding, context:&mut WebContext)->Result<Self> {
        let hwnd=exact_hwnd(window)?;
        if !owner.inner.live.get() || owner.inner.occupied.replace(true) {
            return Err(denied("owner unavailable or already attached").into());
        }
        let router=Rc::new(RefCell::new(Router{owner:owner.inner.clone(),epoch:1,open:false,closed:false,next:1,pending:BTreeMap::new()}));
        let protocol_router=router.clone();
        let nav_router=router.clone();
        // No initial document URL: install resource/permission filters before
        // navigating to any HTML; hidden until the actual owner validates it.
        let built=WebViewBuilder::new_with_web_context(context)
            .with_https_scheme(true).with_visible(false).with_devtools(false)
            .with_incognito(true).with_clipboard(false).with_autoplay(false)
            .with_default_context_menus(false).with_browser_accelerator_keys(false)
            .with_new_window_req_handler(|_,_|NewWindowResponse::Deny)
            .with_download_started_handler(|_,_|false)
            .with_navigation_handler(move|url|url==ENTRY_URL && nav_router.borrow().active())
            .with_asynchronous_custom_protocol(protocol::SCHEME.into(),move|_,request,responder|route_request(&protocol_router,request,responder))
            .build_as_child(window);
        let result=(||->Result<Self>{
            let view=built?;
            if !owner.inner.live.get() || exact_hwnd(window)?!=hwnd {return Err(denied("owner changed during attach").into());}
            install_filters(&view)?;
            Ok(Self{owner:owner.inner.clone(),hwnd,router,view:Some(view),started:false})
        })();
        if result.is_err() {owner.inner.occupied.set(false);}
        result
    }
    fn check(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<&WebView>{
        if !Rc::ptr_eq(&self.owner,&owner.inner)||!self.owner.live.get()||exact_hwnd(window)?!=self.hwnd {
            return Err(denied("stale native owner").into());
        }
        self.view.as_ref().ok_or_else(||denied("closed child").into())
    }
    /// Before an owned native modal, native PDF/editor takeover, owner
    /// deactivation or destruction: reject pending reads and hide true HWND.
    /// Failure => drop/close child before opening modal; never rely on an
    /// overlapping GPUI overlay to prevent child-window input.
    pub fn suspend(&mut self)->Result<()>{
        let pending=self.router.borrow_mut().suspend(false);
        respond_pending(pending,409);
        if let Some(view)=&self.view {
            view.set_visible(false)?;
            view.focus_parent()?;
        }
        Ok(())
    }
    /// At actual GPUI post-layout/owner completion, with measured logical
    /// client endpoints and actual window.scale_factor(), not a guessed size.
    /// Host must call suspend when owner modal opens even on platforms that
    /// temporarily re-enable the parent behind an owned dialog.
    pub fn resume(&mut self,window:&impl HasWindowHandle,owner:&OwnerBinding,
                  logical_rect:[f64;4],scale:f64)->Result<()>{
        let result=(||->Result<()>{
            let view=self.check(window,owner)?;
            let mut client=RECT::default();
            unsafe {
                if !IsWindowEnabled(self.hwnd).as_bool(){return Err(denied("native owner disabled").into());}
                GetClientRect(self.hwnd,&mut client)?;
            }
            let width=u32::try_from(client.right-client.left)?;
            let height=u32::try_from(client.bottom-client.top)?;
            let bounds=protocol::measure(logical_rect,scale,[width,height]).ok_or_else(||denied("empty or invalid measured child"))?;
            view.set_bounds(rect(bounds))?;
            unsafe {view.controller().NotifyParentWindowPositionChanged()?;}
            view.set_visible(true)?;
            let mut r=self.router.borrow_mut();
            if r.closed {return Err(denied("closed router").into());}
            r.open=true;
            drop(r);
            if !self.started {view.load_url(ENTRY_URL)?;}
            Ok(())
        })();
        if result.is_ok(){self.started=true;} else if self.suspend().is_err(){self.close_inner();}
        result
    }
    pub fn focus(&self,window:&impl HasWindowHandle,owner:&OwnerBinding)->Result<()>{
        if !self.router.borrow().active(){return Err(denied("hidden child").into());}
        self.check(window,owner)?.focus()?;Ok(())
    }
    /// Exact owner UI timer: expire bounded jobs, then hand a plain ReadJob
    /// to the actual serial read adapter. No GPUI or Wry responder on worker.
    pub fn take_read(&mut self)->Option<ReadJob>{
        let expired=self.router.borrow_mut().expire(); respond_pending(expired,503);
        let mut state=self.router.borrow_mut();
        if !state.active(){return None;}
        state.pending.values_mut().find_map(|p|p.job.take())
    }
    /// UI thread only. Completion from background owner-side read; stale
    /// generation, timeout, consumed token, hidden/closed owner all deny.
    /// Facade returns bounded DTO JSON, not arbitrary response headers/URLs.
    pub fn complete_read(&mut self,job:ReadJob,reply:ReadReply)->bool{
        let mut state=self.router.borrow_mut();
        if !state.pending.get(&job.id).is_some_and(|p|Arc::ptr_eq(&p.ticket,&job.ticket)) {return false;}
        let valid=state.active()&&state.epoch==job.epoch&&state.pending.get(&job.id)
            .is_some_and(|p|p.epoch==job.epoch&&p.job.is_none()&&Instant::now()<p.deadline);
        let pending=state.pending.remove(&job.id); drop(state);
        let Some(p)=pending else{return false};
        let reply=if !valid {failure(409)} else {match reply {
            ReadReply::Json(bytes) if !bytes.is_empty()&&bytes.len()<=protocol::MAX_REPLY=>{
                if job.route==ReadRoute::Capabilities {
                    // Never advertise the preview\'s optional write route.
                    let ok=serde_json::from_slice::<serde_json::Value>(&bytes).ok().is_some_and(|v|{
                        v.get("version").and_then(|x|x.as_u64())==Some(1)&&v.get("readOnly").and_then(|x|x.as_bool())==Some(true)
                        &&v.get("library").and_then(|x|x.as_bool())==Some(true)&&v.get("independentChatCreate").is_none()
                    });
                    if ok {json(bytes)}else{failure(503)}
                } else {json(bytes)}
            },
            ReadReply::Stale=>failure(409), _=>failure(503),
        }};
        p.responder.respond(reply); valid
    }
    pub fn close(mut self){self.close_inner()}
    fn close_inner(&mut self){
        let pending=self.router.borrow_mut().suspend(true);
        respond_pending(pending,409);
        // Close and destroy the real child *before* owner's native HWND dies.
        if let Some(view)=self.view.take(){let _=view.set_visible(false);drop(view);self.owner.occupied.set(false);}
    }
}
impl Drop for NativeWebViewHost {fn drop(&mut self){self.close_inner()}}
