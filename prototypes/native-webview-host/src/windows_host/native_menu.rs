//! Actual WebView2 top-level menu event lane. No Wry generic IPC callback, no
//! fetch/HTTP action endpoint, no daemon/read-worker dispatch, no raw path.
//! The accepted intent is a presentation receipt, never native authority.
use super::{denied,Result,ENTRY_URL};
use super::owner_guard::{OwnerState,SurfacePermit};
use crate::protocol::{MenuProjectionGate,NativeMenuAction,NativeMenuCapability,NativeMenuOutcome,NativeMenuRequest,MAX_MENU_BODY,parse_native_menu_request};
use std::{cell::RefCell,collections::VecDeque,rc::Rc,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*,WebMessageReceivedEventHandler};
use windows::{core::{HSTRING,Interface,PWSTR},Win32::System::Com::CoTaskMemFree};
use wry::{WebView,WebViewExtWindows};
const MAX_PENDING:usize=4;
const MENU_TTL:Duration=Duration::from_secs(10);

/// UI-STA job only; neither the queue nor its admitted action enters the
/// serial read worker. Exact body has already passed closed typed grammar.
pub struct MenuJob{
    request:NativeMenuRequest,body:Vec<u8>,ticket:Arc<()>,
    live:Arc<AtomicBool>,surface:SurfacePermit,document:u64,deadline:Instant,admitted:bool,
}
impl MenuJob{
    pub fn request(&self)->&NativeMenuRequest{&self.request}
    pub fn body(&self)->&[u8]{&self.body}
    pub(super) fn admitted(&self)->bool{self.admitted}
    /// Before actual owner preparation/admission only. Deliberate physical
    /// conceal revokes this view permit; the real owner needs its separately
    /// prepared exact one-use admission to execute the selected handler.
    pub fn current(&self)->bool{self.live.load(Ordering::Acquire)&&self.surface.current()&&Instant::now()<self.deadline}
}
struct Inflight{ticket:Arc<()>,live:Arc<AtomicBool>,surface:SurfacePermit,deadline:Instant,intent:bool}
pub enum MenuReply{Capability(Vec<u8>),Intent(NativeMenuOutcome),Unavailable}

pub(super) struct MenuLane{
    owner:Rc<OwnerState>, enabled:bool,visible:bool,closed:bool,document:u64,
    queue:VecDeque<MenuJob>,inflight:Option<Inflight>,projection:MenuProjectionGate,
    admitted_action:Option<(Arc<()>,SurfacePermit,Instant)>,
}
impl MenuLane{
    pub(super) fn new(owner:Rc<OwnerState>)->Self{
        Self{owner,enabled:false,visible:false,closed:false,document:1,
            queue:VecDeque::new(),inflight:None,projection:Default::default(),admitted_action:None}
    }
    fn active(&self)->bool{self.enabled&&self.visible&&!self.closed&&self.owner.read_current()&&self.owner.menu_surface_visible()}
    pub(super) fn enable(&mut self)->bool{
        if self.closed||!self.visible||!self.owner.read_current()||!self.owner.menu_surface_visible(){return false}
        self.enabled=true;true
    }
    pub(super) fn visibility(&mut self,shown:bool){
        if !shown{self.invalidate();}
        self.visible=shown;
    }
    pub(super) fn invalidate(&mut self){
        self.projection.clear();self.admitted_action=None;
        self.queue.drain(..).for_each(|j|j.live.store(false,Ordering::Release));
        if let Some(j)=self.inflight.take(){j.live.store(false,Ordering::Release);}
    }
    pub(super) fn new_document(&mut self){
        self.invalidate();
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
        self.admitted_action.as_ref().is_some_and(|(_,surface,deadline)|surface.current()&&Instant::now()<*deadline)
        ||self.inflight.as_ref().is_some_and(|i|i.intent&&i.live.load(Ordering::Acquire)&&i.surface.current()&&Instant::now()<i.deadline)
        ||self.queue.iter().any(|j|matches!(j.request,NativeMenuRequest::Intent(_))&&j.current())
    }
    pub(super) fn settle_admitted(&mut self,job:&MenuJob){
        if self.admitted_action.as_ref().is_some_and(|(ticket,_,_)|Arc::ptr_eq(ticket,&job.ticket)){self.admitted_action=None;}
    }
    fn offer(&mut self,body:Vec<u8>){
        if !self.active(){return}
        self.expire();
        if self.queue.len()+usize::from(self.inflight.is_some())>=MAX_PENDING{return}
        let Some(request)=parse_native_menu_request(&body)else{return};
        let Some(surface)=self.owner.read_permit()else{return};
        let intent=matches!(request,NativeMenuRequest::Intent(_));
        if intent&&(self.inflight.as_ref().is_some_and(|x|x.intent)||
            self.queue.iter().any(|j|matches!(j.request,NativeMenuRequest::Intent(_)))){return}
        if !intent&&(self.inflight.as_ref().is_some_and(|x|!x.intent)||
            self.queue.iter().any(|j|matches!(j.request,NativeMenuRequest::Read))){return}
        if let NativeMenuRequest::Intent(i)=&request{
            if !self.projection.admit(i){return}
        }
        self.queue.push_back(MenuJob{request,body,ticket:Arc::new(()),live:Arc::new(AtomicBool::new(true)),
            surface,document:self.document,deadline:Instant::now()+MENU_TTL,admitted:false});
    }
    pub(super) fn take(&mut self)->Option<MenuJob>{
        if !self.active(){self.invalidate();return None}
        self.expire();if self.inflight.is_some(){return None}
        while let Some(job)=self.queue.pop_front(){
            if !job.current()||job.document!=self.document{job.live.store(false,Ordering::Release);continue}
            self.inflight=Some(Inflight{ticket:job.ticket.clone(),live:job.live.clone(),surface:job.surface.clone(),deadline:job.deadline,intent:matches!(job.request,NativeMenuRequest::Intent(_))});
            return Some(job)
        }None
    }
    fn exact(&self,job:&MenuJob)->bool{
        self.active()&&job.document==self.document&&job.current()&&
            self.inflight.as_ref().is_some_and(|i|Arc::ptr_eq(&i.ticket,&job.ticket))
    }
    pub(super) fn consume(&mut self,job:&MenuJob)->bool{
        if !self.exact(job){return false}
        self.inflight.take();job.live.store(false,Ordering::Release);true
    }
    pub(super) fn admit_intent(&mut self,job:&mut MenuJob)->bool{
        let NativeMenuRequest::Intent(i)=&job.request else{return false};
        if job.admitted||!self.projection.matches(i)||!self.consume(job){return false}
        // Consume the current presentation capability before any actual
        // native handler/intentional conceal. Further actions wait for a
        // new real owner projection, not the previously displayed button.
        self.projection.clear();self.admitted_action=Some((job.ticket.clone(),job.surface.clone(),job.deadline));job.admitted=true;true
    }
    pub(super) fn reply_current(&self,job:&MenuJob)->bool{
        job.admitted&&self.active()&&job.document==self.document&&job.surface.current()&&Instant::now()<job.deadline
    }
    pub(super) fn publication_context(&self,cap:&NativeMenuCapability)->Option<(u64,SurfacePermit)>{
        if !self.active()||!self.projection.can_publish(cap){return None}
        Some((self.document,self.owner.read_permit()?))
    }
    pub(super) fn publish_after_post(&mut self,cap:NativeMenuCapability,document:u64,surface:SurfacePermit)->bool{
        self.active()&&self.document==document&&surface.current()&&self.projection.publish(cap)
    }
}

/// Read an actual null-terminated COM wide string without unbounded Rust
/// allocation. COM allocates it before our callback; the existing trusted
/// immutable page/CSP boundary still matters. Free even invalid/oversized.
pub(super) fn bounded_text(raw:PWSTR,max:usize)->Option<String>{
    if raw.is_null(){return None}
    let result=(||{
        let mut units=Vec::with_capacity(max.min(128));
        for offset in 0..=max {
            // Native COM ABI promises a null-terminated allocation.
            let unit=unsafe{*raw.0.add(offset)};
            if unit==0{return String::from_utf16(&units).ok().filter(|s|s.len()<=max)}
            if offset==max{return None}units.push(unit);
        }None
    })();
    unsafe{CoTaskMemFree(Some(raw.0.cast()));}
    result
}
pub(super) fn sender_source(web:&ICoreWebView2)->bool{
    let mut raw=PWSTR::null();
    let ok=unsafe{web.Source(&mut raw)}.is_ok();
    let source=bounded_text(raw,128);
    ok&&source.as_deref()==Some(ENTRY_URL)
}
pub(super) fn current_document(view:&WebView)->bool{sender_source(&view.webview())}
pub(super) fn event_source(args:&ICoreWebView2WebMessageReceivedEventArgs)->bool{
    let mut raw=PWSTR::null();
    let ok=unsafe{args.Source(&mut raw)}.is_ok();
    let source=bounded_text(raw,128);
    ok&&source.as_deref()==Some(ENTRY_URL)
}
pub(super) fn no_additional_objects(args:&ICoreWebView2WebMessageReceivedEventArgs)->bool{
    // The newer Runtime required by the existing all-source filter also
    // supports this interface. Permit a successful null collection or an
    // actual empty collection; never inspect/unwrap a transferred File or
    // other native additional object.
    let Ok(args2)=args.cast::<ICoreWebView2WebMessageReceivedEventArgs2>()else{return false};
    let mut collection=std::ptr::null_mut();
    let status=unsafe{(Interface::vtable(&args2).AdditionalObjects)(Interface::as_raw(&args2),&mut collection)};
    if status.is_err(){return false}
    if collection.is_null(){return true}
    let collection=unsafe{ICoreWebView2ObjectCollectionView::from_raw(collection)};
    let mut count=0;
    unsafe{collection.Count(&mut count)}.is_ok()&&count==0
}
/// Official CoreWebView2 WebMessageReceived is the *top-level* document
/// event; frame events are separate CoreWebView2Frame2 handlers, never
/// registered here. Check Source of actual sender and event independently;
/// CSP already excludes arbitrary frames/workers/script/load/navigation.
pub(super) fn install(view:&WebView,menu:Rc<RefCell<MenuLane>>,reader_busy:Rc<std::cell::Cell<bool>>,task_busy:Rc<std::cell::Cell<bool>>,artifact_busy:Rc<std::cell::Cell<bool>>)->Result<()>{
    let web=view.webview();let mut token=0i64;
    unsafe{
        let settings=web.Settings()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(true)?;
        web.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
            let (Some(sender),Some(args))=(sender,args)else{return Ok(())};
            if artifact_busy.get()||reader_busy.get()||task_busy.get()||!menu.borrow().active()||!sender_source(&sender)||!event_source(&args)||!no_additional_objects(&args){return Ok(())}
            let mut raw=PWSTR::null();let ok=args.WebMessageAsJson(&mut raw).is_ok();
            let body=bounded_text(raw,MAX_MENU_BODY);
            if ok&&!artifact_busy.get()&&!reader_busy.get()&&!task_busy.get(){if let Some(body)=body{menu.borrow_mut().offer(body.into_bytes());}}
            Ok(())
        })),&mut token)?;
    }
    Ok(())
}
/// Exact top-level response only. The caller separately checks current
/// physical owner/read surface before any capability or outcome. No arbitrary
/// JavaScript evaluation, host object exposure, or response from a foreign page.
pub(super) fn post(view:&WebView,value:serde_json::Value)->Result<bool>{
    let web=view.webview();if !sender_source(&web){return Ok(false)}
    let wire=serde_json::to_string(&value)?;
    if wire.len()>MAX_MENU_BODY{return Err(denied("native menu response too large").into())}
    unsafe{web.PostWebMessageAsJson(&HSTRING::from(wire))?;}
    Ok(true)
}
pub(super) fn capability_wire(cap:&NativeMenuCapability)->serde_json::Value{
    serde_json::json!({"version":1,"type":"workbench.menu.capability","capability":{"version":1,
        "binding":cap.binding(),"revision":cap.revision(),"actions":cap.actions().iter().map(|a|a.as_str()).collect::<Vec<_>>()}})
}
pub(super) fn parse_capability(bytes:&[u8])->Option<NativeMenuCapability>{
    if bytes.len()>MAX_MENU_BODY{return None}
    // Host provides actual typed owner projection; reconstruct an exact
    // whitelist-only wire object rather than post arbitrary supplied bytes.
    let value:serde_json::Value=serde_json::from_slice(bytes).ok()?;
    let map=value.as_object()?;
    if map.len()!=4||map.get("version")?.as_u64()!=Some(1){return None}
    let binding=map.get("binding")?.as_str()?.to_owned();
    let revision=map.get("revision")?.as_u64()?;
    let actions=map.get("actions")?.as_array()?.iter()
        .map(|v|NativeMenuAction::parse(v.as_str()?)).collect::<Option<Vec<_>>>()?;
    NativeMenuCapability::new(binding,revision,actions)
}
pub(super) fn result_wire(job:&MenuJob,outcome:NativeMenuOutcome)->Option<serde_json::Value>{
    let NativeMenuRequest::Intent(i)=job.request()else{return None};
    Some(serde_json::json!({"version":1,"type":"workbench.menu.result","binding":i.binding(),
        "revision":i.revision(),"requestId":i.request_id(),"outcome":outcome.as_str()}))
}
pub(super) fn clear_wire()->serde_json::Value{serde_json::json!({"version":1,"type":"workbench.menu.clear"})}
