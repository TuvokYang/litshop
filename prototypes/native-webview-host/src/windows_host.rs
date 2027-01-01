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
pub struct ReadJob { id:u64, epoch:u64, ticket:Arc<()>, live:Arc<AtomicBool>, surface:SurfacePermit, route:ReadRoute, body:Vec<u8> }
impl ReadJob {
    pub fn route(&self)->ReadRoute {self.route}
    pub fn body(&self)->&[u8] {&self.body}
    pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.surface.current()}
}
pub enum ReadReply { Json(Vec<u8>), Stale, Unavailable, Invalid, Unsupported }
struct Pending { epoch:u64, ticket:Arc<()>, live:Arc<AtomicBool>, deadline:Instant, job:Option<ReadJob>, responder:RequestAsyncResponder }
struct Router { owner:Rc<OwnerState>, epoch:u64, open:bool, closed:bool, next:u64, pending:BTreeMap<u64,Pending> }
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
            if !state.active() || state.pending.len()>=protocol::MAX_PENDING || state.next==u64::MAX {
                drop(state); responder.respond(failure(409)); return;
            }
            let Some(surface)=state.owner.read_permit() else{drop(state);responder.respond(failure(409));return};
            let id=state.next; state.next+=1; let epoch=state.epoch; let ticket=Arc::new(());let live=Arc::new(AtomicBool::new(true));
            state.pending.insert(id,Pending{epoch,ticket:ticket.clone(),live:live.clone(),deadline:Instant::now()+TIMEOUT,
                job:Some(ReadJob{id,epoch,ticket,live,surface,route,body:request.into_body()}),responder});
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
    owner:Rc<OwnerState>, hwnd:HWND, router:Rc<RefCell<Router>>, view:Option<WebView>, container:Option<PrivateContainer>, owner_pin:Rc<NativePin>, started:bool, page_loaded:Rc<std::cell::Cell<bool>>, library_ready:bool, capabilities_ready:bool, visible:bool,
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
        let router=Rc::new(RefCell::new(Router{owner:owner.inner.clone(),epoch:1,open:false,closed:false,next:1,pending:BTreeMap::new()}));
        // Private invisible child parent ensures partial Wry setup failure
        // cannot leave a child attached directly to the ordinary owner HWND.
        let container=PrivateContainer::new(hwnd,owner.inner.clone())?;
        let protocol_router=router.clone(); let nav_router=router.clone();
        let page_loaded=Rc::new(std::cell::Cell::new(false));let page_state=page_loaded.clone();
        let view=WebViewBuilder::new_with_web_context(context)
            .with_https_scheme(true).with_visible(false).with_devtools(false)
            .with_incognito(true).with_clipboard(false).with_autoplay(false)
            .with_default_context_menus(false).with_browser_accelerator_keys(false)
            .with_new_window_req_handler(|_,_|NewWindowResponse::Deny)
            .with_download_started_handler(|_,_|false)
            .with_navigation_handler(move|url|url==ENTRY_URL && nav_router.borrow().active())
            .with_on_page_load_handler(move|event,url|{if url==ENTRY_URL||url=="litshop://localhost/browser.html"{page_state.set(matches!(event,wry::PageLoadEvent::Finished));}})
            .with_asynchronous_custom_protocol(protocol::SCHEME.into(),move|_,request,responder|route_request(&protocol_router,request,responder))
            .build_as_child(&container)?;
        let mut provisional=ProvisionalView{view:Some(view),container:&container,owner:owner.inner.clone()};
        if !container.current(){return Err(denied("private child destroyed during creation; teardown uncertain").into())}
        if !owner.inner.live.get()||!owner.pin_current(hwnd)||exact_hwnd(window)?!=hwnd{
            return Err(denied("owner changed during attach").into())
        }
        install_filters(provisional.view.as_ref().expect("provisional view"))?;
        if !container.current()||!owner.pin_current(hwnd){return Err(denied("native owner changed while installing filters").into())}
        // Close request during construction: drop actual view/container while
        // the native creation guard still holds; no child publication. The
        // owner subsequently replays the exact deferred ordinary close.
        if !creation.publish(){return Err(denied("owner close deferred during attach").into())}
        let view=provisional.take();drop(provisional);
        Ok(Self{owner:owner.inner.clone(),hwnd,router,view:Some(view),container:Some(container),owner_pin,started:false,page_loaded,library_ready:false,capabilities_ready:false,visible:false})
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
    pub fn suspend(&mut self)->Result<()>{
        self.visible=false;self.owner.fence_reads();let pending=self.router.borrow_mut().suspend(false);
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
        if result.is_ok(){self.started=true;self.visible=show;} else if self.suspend().is_err(){let _=self.close_inner();}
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
    pub fn complete_read(&mut self,job:ReadJob,reply:ReadReply)->bool{
        let Ok(_call)=self.owner.call(true) else{return false;};
        if !self.container.as_ref().is_some_and(|c|c.current()){self.owner.fault();return false;}
        let mut state=self.router.borrow_mut();
        if !state.pending.get(&job.id).is_some_and(|p|Arc::ptr_eq(&p.ticket,&job.ticket)) {return false;}
        let valid=job.current()&&state.active()&&state.epoch==job.epoch&&state.pending.get(&job.id)
            .is_some_and(|p|p.epoch==job.epoch&&p.job.is_none()&&Instant::now()<p.deadline);
        let pending=state.pending.remove(&job.id); drop(state);
        let Some(p)=pending else{return false};p.live.store(false,Ordering::Release);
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
            ReadReply::Stale=>failure(409),ReadReply::Invalid=>failure(400),ReadReply::Unsupported=>failure(404), _=>failure(503),
        }};
        if valid&&reply.status().is_success(){match job.route{ReadRoute::Capabilities=>self.capabilities_ready=true,ReadRoute::Library=>self.library_ready=true,_=>{}}}
        p.responder.respond(reply); valid
    }
    /// Existing native close/dirty guard calls this only after it has itself
    /// approved closure. A failed child cleanup remains observable; ordinary
    /// user close must not be silently converted to a direct window removal.
    pub fn close(&mut self)->Result<()>{self.close_inner()}
    fn close_inner(&mut self)->Result<()>{
        self.visible=false;self.owner.fence_reads();let pending=self.router.borrow_mut().suspend(true);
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
