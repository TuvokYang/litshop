//! Native owner lifetime guard. No GPUI/App borrow in the subclass callback.
//! The actual owner still decides close (including dirty editor/session veto).
use super::{denied,exact_hwnd,Result};
use crate::protocol::OwnerLifecycle;
use std::{cell::{Cell,RefCell},num::NonZeroIsize,rc::Rc,sync::{Arc,atomic::{AtomicBool,AtomicU64,AtomicUsize,Ordering}}};
use raw_window_handle::{HasWindowHandle,HandleError,RawWindowHandle,WindowHandle,Win32WindowHandle};
use windows::{core::w,Win32::{Foundation::{HWND,LPARAM,LRESULT,WPARAM},
    UI::{Input::KeyboardAndMouse::IsWindowEnabled,Shell::{DefSubclassProc,GetWindowSubclass,RemoveWindowSubclass,SetWindowSubclass},
        WindowsAndMessaging::{CreateWindowExW,DestroyWindow,GetParent,IsIconic,IsWindow,IsWindowVisible,PostMessageW,RegisterWindowMessageW,SetWindowPos,ShowWindow,
            SC_CLOSE,SWP_NOACTIVATE,SWP_NOZORDER,SW_HIDE,SW_SHOWNOACTIVATE,WINDOW_EX_STYLE,WM_CLOSE,WM_NCDESTROY,
            WM_SYSCOMMAND,WS_CHILD,WS_CLIPCHILDREN,WS_CLIPSIBLINGS}}}};

pub(super) struct OwnerState {
    pub(super) live:Cell<bool>,
    pub(super) occupied:Cell<bool>,
    pub(super) lifecycle:Cell<OwnerLifecycle>,
    cleanup_fault:Cell<bool>,
    admission:Arc<SurfaceAdmission>,
    surface:RefCell<Option<std::rc::Weak<NativePin>>>,
}
impl OwnerState {
    fn new()->Self{Self{live:Cell::new(true),occupied:Cell::new(false),lifecycle:Cell::new(OwnerLifecycle::default()),cleanup_fault:Cell::new(false),admission:Arc::new(SurfaceAdmission::new()),surface:RefCell::new(None)}}
    pub(super) fn read_current(&self)->bool {self.live.get()&&self.lifecycle.get().allow_reads()&&!self.cleanup_fault.get()&&self.admission.enabled.load(Ordering::Acquire)}
    fn change<T>(&self,f:impl FnOnce(&mut OwnerLifecycle)->T)->T{
        let mut state=self.lifecycle.get(); let result=f(&mut state); self.lifecycle.set(state); result
    }
    pub(super) fn call(self:&Rc<Self>,cleanup:bool)->Result<NativeCall>{
        let entered=self.change(|s|if cleanup{s.enter_native_cleanup()}else{s.enter_native_call()});
        if !entered{return Err(denied("native owner call unavailable").into())}
        Ok(NativeCall(self.clone()))
    }
    pub(super) fn begin_drop(&self){self.change(|s|s.begin_drop_child());}
    pub(super) fn finish_drop(&self){self.change(|s|s.finish_drop_child());}
    pub(super) fn fault(&self){self.cleanup_fault.set(true);self.fence_reads();}
    pub(super) fn fence_reads(&self){self.admission.fence();}
    pub(super) fn admit_reads(&self)->bool{if !self.live.get()||self.cleanup_fault.get()||!self.lifecycle.get().allow_reads(){return false}self.admission.enable()}
    pub(super) fn menu_surface_visible(&self)->bool{
        let pin=self.surface.borrow().as_ref().and_then(|p|p.upgrade());
        let Some(pin)=pin else{return false};
        if !pin.current(pin.hwnd){return false}
        // Independently check the real native child and actual enabled
        // parent as well as the logical read admission. A missed modal hide
        // or minimized/hidden root never admits a native menu operation.
        unsafe{IsWindowVisible(pin.hwnd).as_bool()&&GetParent(pin.hwnd).is_ok_and(|parent|IsWindowEnabled(parent).as_bool()&&!IsIconic(parent).as_bool())}
    }
    pub(super) fn read_permit(&self)->Option<SurfacePermit>{self.read_current().then(||SurfacePermit{state:self.admission.clone(),epoch:self.admission.epoch.load(Ordering::Acquire)})}
}
/// Cross-thread read witness; never carries HWND or permission to acquire a
/// different project/library. Once fenced the old generation cannot revive.
struct SurfaceAdmission{enabled:AtomicBool,epoch:AtomicU64}
impl SurfaceAdmission{
    fn new()->Self{Self{enabled:AtomicBool::new(false),epoch:AtomicU64::new(1)}}
    fn fence(&self){
        self.enabled.store(false,Ordering::Release);
        let mut previous=self.epoch.load(Ordering::Acquire);
        loop{let Some(next)=previous.checked_add(1) else{return};
            match self.epoch.compare_exchange_weak(previous,next,Ordering::AcqRel,Ordering::Acquire){Ok(_)=>break,Err(now)=>previous=now}}
    }
    fn enable(&self)->bool{if self.epoch.load(Ordering::Acquire)==u64::MAX{return false}self.enabled.store(true,Ordering::Release);true}
}
#[derive(Clone)]
pub(super) struct SurfacePermit{state:Arc<SurfaceAdmission>,epoch:u64}
impl SurfacePermit{pub(super) fn current(&self)->bool{self.state.enabled.load(Ordering::Acquire)&&self.state.epoch.load(Ordering::Acquire)==self.epoch}}
pub(super) struct NativeCall(Rc<OwnerState>);
impl Drop for NativeCall {fn drop(&mut self){self.0.change(|s|s.leave_native_call());}}

/// One owner-window incarnation, not a grant. Store outside a transient
/// Workbench/modal render lease. Cannot be moved to another HWND or cloned.
pub struct OwnerBinding {pub(super) inner:Rc<OwnerState>, pin:RefCell<Option<Rc<NativePin>>>}
impl OwnerBinding {
    pub fn new()->Self{Self{inner:Rc::new(OwnerState::new()),pin:RefCell::new(None)}}
    pub fn revoke(&self){self.inner.live.set(false);self.inner.fence_reads();}
    /// Direct owner removal (including relocation) must first retire the
    /// actual child successfully and never bypass a deferred user close.
    /// This is only a lifetime precondition; existing dirty/transfer guards
    /// are still independently required.
    pub fn may_remove_window(&self)->bool{
        !self.inner.occupied.get()&&!self.inner.cleanup_fault.get()&&self.inner.lifecycle.get().may_remove()
    }
    /// Native WM_CLOSE already forwarded to the real owner callback: ignore
    /// queued/forwarding flag only for this close decision, not direct removal.
    pub fn ordinary_close_ready(&self)->bool{!self.inner.occupied.get()&&!self.inner.lifecycle.get().platform_busy()}
    pub fn owner_window_live(&self)->bool{self.inner.live.get()&&self.pin.borrow().as_ref().is_none_or(|p|p.current(p.hwnd))}
    pub fn deferred_close_pending(&self)->bool{self.inner.lifecycle.get().deferred_ready()}
    pub fn close_dispatch_pending(&self)->bool{self.inner.lifecycle.get().close_dispatch_pending()}
    pub fn cleanup_uncertain(&self)->bool{self.inner.cleanup_fault.get()}
    /// Capture the exact real GPUI HWND cookie during a short owner borrow.
    /// The resulting handle is !Send; Wry can be created later on the same
    /// foreground STA with no App/Window/entity borrow held.
    pub fn capture(&self,window:&impl HasWindowHandle)->Result<CapturedOwnerWindow>{
        let hwnd=exact_hwnd(window)?;let pin=self.pin(hwnd)?;
        Ok(CapturedOwnerWindow{state:self.inner.clone(),pin,hwnd})
    }
    /// Host-only identity for a future actual UI-STA action gate. Never
    /// expose this native cookie to JavaScript or use it as a grant.
    pub fn current_native_cookie(&self,window:&impl HasWindowHandle)->Result<u64>{
        let hwnd=exact_hwnd(window)?;let pin=self.pin.borrow();let pin=pin.as_ref().filter(|p|p.current(hwnd)).ok_or_else(||denied("native cookie unavailable"))?;
        if !self.inner.live.get(){return Err(denied("native owner revoked").into())}
        Ok(u64::try_from(pin.id())?)
    }
    /// Called only before actual native modal/takeover. No Wry COM or App
    /// callback: stop worker admission immediately and hide the exact private
    /// child HWND. Busy means the native action must explicitly wait/retry.
    pub fn conceal_surface(&self)->Result<()>{
        if self.inner.lifecycle.get().platform_busy(){return Err(denied("native webview operation in progress").into())}
        self.inner.fence_reads();
        if let Some(pin)=self.inner.surface.borrow().as_ref().and_then(|p|p.upgrade()){
            if !pin.current(pin.hwnd){return Err(denied("native surface cookie changed").into())}
            unsafe{let _=ShowWindow(pin.hwnd,SW_HIDE);if IsWindowVisible(pin.hwnd).as_bool(){return Err(denied("native surface remains visible").into())}}
        }
        Ok(())
    }
    /// Existing actual native WM_CLOSE handler has run its dirty/session
    /// review and must defer until the host worker and child retire. This
    /// only records the already-forwarded native close, not an arbitrary UI
    /// request or a permission to bypass its later veto.
    pub fn defer_forwarded_close(&self)->bool{self.inner.fence_reads();self.inner.change(|s|s.intercept_close())}
    pub(super) fn pin(&self,hwnd:HWND)->Result<Rc<NativePin>>{
        if !self.inner.live.get(){return Err(denied("revoked owner").into())}
        let mut pin=self.pin.borrow_mut();
        if let Some(pin)=pin.as_ref(){
            if !pin.current(hwnd){return Err(denied("native window incarnation changed").into())}
        }else{*pin=Some(Rc::new(NativePin::new(hwnd,self.inner.clone(),true)?));}
        Ok(pin.as_ref().expect("native owner pin").clone())
    }
    pub(super) fn pin_current(&self,hwnd:HWND)->bool{self.pin.borrow().as_ref().is_some_and(|p|p.current(hwnd))}
    pub(super) fn creation(&self)->Result<Creation>{
        if !self.inner.live.get()||self.inner.occupied.get()||self.inner.cleanup_fault.get()
            || !self.inner.change(|s|s.start_creation()){return Err(denied("owner unavailable, deferred close, or already attached").into())}
        self.inner.occupied.set(true);Ok(Creation{state:self.inner.clone(),published:false})
    }
    /// Call from a later ordinary GPUI owner event after creation/teardown
    /// has returned, *outside* the reentrant Wry operation. On true a genuine
    /// owner-cookie close replay was queued once, not a successful close. Dirty/editor/Agent
    /// guards must run normally; no direct remove or simulated approval.
    /// A PostMessage failure leaves the pending intent intact for retry.
    pub fn replay_deferred_close(&self,window:&impl HasWindowHandle)->Result<bool>{
        let hwnd=exact_hwnd(window)?;
        if !self.inner.live.get()||!self.pin_current(hwnd){return Err(denied("stale close replay owner").into())}
        if !self.inner.lifecycle.get().deferred_ready(){return Ok(false)}
        let (message,id)={let pin=self.pin.borrow();let pin=pin.as_ref().expect("checked native pin");(pin.data().replay_message,pin.id())};
        // Registered owner-only replay message carries a never-reused cookie.
        // A recycled HWND cannot receive a bare queued WM_CLOSE from us.
        unsafe {PostMessageW(Some(hwnd),message,WPARAM(id),LPARAM(0))?;}
        self.inner.change(|s|s.confirm_close_post());Ok(true)
    }
}
pub struct CapturedOwnerWindow{state:Rc<OwnerState>,pin:Rc<NativePin>,hwnd:HWND}
impl HasWindowHandle for CapturedOwnerWindow{
    fn window_handle(&self)->std::result::Result<WindowHandle<'_>,HandleError>{
        if !self.state.live.get()||!self.pin.current(self.hwnd){return Err(HandleError::Unavailable)}
        let hwnd=NonZeroIsize::new(self.hwnd.0 as isize).ok_or(HandleError::Unavailable)?;
        Ok(unsafe{WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)))})
    }
}
impl Default for OwnerBinding{fn default()->Self{Self::new()}}
impl Drop for OwnerBinding{fn drop(&mut self){self.revoke();}}
pub(super) struct Creation{state:Rc<OwnerState>,published:bool}
impl Creation{
    pub(super) fn publish(&mut self)->bool{
        if !self.state.live.get()||!self.state.lifecycle.get().creation_publishable(){return false;}
        self.published=self.state.change(|s|s.finish_creation(true));
        self.published
    }
}
impl Drop for Creation{
    fn drop(&mut self){
        if !self.published{self.state.change(|s|s.finish_creation(false));self.state.occupied.set(false);}
    }
}

static NEXT_COOKIE:AtomicUsize=AtomicUsize::new(1);
struct PinData{state:Rc<OwnerState>,owner:bool,destroyed:Cell<bool>,id:usize,replay_message:u32}
pub(super) struct NativePin{hwnd:HWND,data:Option<Box<PinData>>}
impl NativePin{
    fn data(&self)->&PinData{self.data.as_deref().expect("held native cookie")}
    fn id(&self)->usize{self.data().id}
    fn data_ptr(&self)->usize{self.data() as *const PinData as usize}
    fn new(hwnd:HWND,state:Rc<OwnerState>,owner:bool)->Result<Self>{
        let id=NEXT_COOKIE.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|denied("native cookie exhausted"))?;
        let replay_message=unsafe{RegisterWindowMessageW(w!("Litshop.NativeWebview.OwnerClose.v1"))};
        if replay_message==0{return Err(denied("cannot register native close replay").into())}
        let pin=Self{hwnd,data:Some(Box::new(PinData{state,owner,destroyed:Cell::new(false),id,replay_message}))};
        unsafe {if !SetWindowSubclass(hwnd,Some(subclass),id,pin.data_ptr()).as_bool(){
            return Err(denied("cannot pin native owner incarnation").into())
        }}
        Ok(pin)
    }
    pub(super) fn current(&self,hwnd:HWND)->bool{
        if self.hwnd!=hwnd||self.data().destroyed.get(){return false}
        let mut value=0usize;
        unsafe {IsWindow(Some(hwnd)).as_bool()&&GetWindowSubclass(hwnd,Some(subclass),self.id(),Some(&mut value)).as_bool()&&value==self.data_ptr()}
    }
}
impl Drop for NativePin{
    fn drop(&mut self){
        if self.current(self.hwnd)&&!unsafe {RemoveWindowSubclass(self.hwnd,Some(subclass),self.id()).as_bool()}{
            // The callback still owns this raw stable cookie. Never free it
            // while native code could enter it. Leak only on this exceptional
            // OS failure; fault the owner and forbid a new attach.
            let data=self.data.take().unwrap();data.state.fault();let _=Box::into_raw(data);
        }
    }
}
unsafe extern "system" fn subclass(hwnd:HWND,msg:u32,wparam:WPARAM,lparam:LPARAM,id:usize,data:usize)->LRESULT{
    if data==0{return DefSubclassProc(hwnd,msg,wparam,lparam)}
    let data=&*(data as *const PinData);
    if data.id!=id{return DefSubclassProc(hwnd,msg,wparam,lparam)}
    // No GPUI/App/entity access and no borrowed Cell/RefCell across the actual
    // native dispatch. Only the cookie's pure lifecycle is touched.
    if msg==WM_NCDESTROY {
        data.destroyed.set(true);
        if data.owner{data.state.live.set(false);data.state.fence_reads();data.state.change(|s|s.destroy());}
        let _=RemoveWindowSubclass(hwnd,Some(subclass),id);
        return DefSubclassProc(hwnd,msg,wparam,lparam)
    }
    let replay=data.owner&&msg==data.replay_message;
    if replay&&(wparam.0!=id||lparam.0!=0||!data.state.lifecycle.get().replay_posted()){
        // Stale/foreign queued replay, not a user action; never turn into close.
        return LRESULT(0)
    }
    let user_close=replay||msg==WM_CLOSE||(msg==WM_SYSCOMMAND&&(wparam.0&0xfff0)==SC_CLOSE as usize);
    if data.owner&&user_close&&data.state.change(|s|s.intercept_close()){
        data.state.fence_reads();return LRESULT(0)
    }
    if data.owner&&(msg==WM_CLOSE||replay) {
        // The existing GPUI dirty/Agent close decision runs now. Its native
        // callback may remove this cookie/window; keep only the pure Rc state.
        let state=data.state.clone();state.fence_reads();state.change(|s|s.begin_forward_close());
        let result=DefSubclassProc(hwnd,WM_CLOSE,if replay{WPARAM(0)}else{wparam},if replay{LPARAM(0)}else{lparam});
        state.change(|s|s.finish_forward_close());return result;
    }
    DefSubclassProc(hwnd,msg,wparam,lparam)
}

/// Owned hidden native child boundary. Wry creates its own container before
/// WebView2 environment/controller setup, so a failing build can leave that
/// child HWND behind. Destroying only our exact private parent retires its
/// descendants even on partial construction. Never destroy a foreign owner.
pub(super) struct PrivateContainer{owner:HWND,pin:Rc<NativePin>,closed:bool}
impl PrivateContainer{
    pub(super) fn new(owner:HWND,state:Rc<OwnerState>)->Result<Self>{
        let hwnd=unsafe{CreateWindowExW(WINDOW_EX_STYLE(0),w!("STATIC"),w!(""),
            WS_CHILD|WS_CLIPCHILDREN|WS_CLIPSIBLINGS,0,0,1,1,Some(owner),None,None,None)?};
        match NativePin::new(hwnd,state.clone(),false){
            Ok(pin)=>{let pin=Rc::new(pin);*state.surface.borrow_mut()=Some(Rc::downgrade(&pin));Ok(Self{owner,pin,closed:false})},
            Err(e)=>{if unsafe{DestroyWindow(hwnd)}.is_err(){state.fault();}Err(e)}
        }
    }
    pub(super) fn current(&self)->bool{
        !self.closed&&self.pin.current(self.pin.hwnd)&&unsafe{GetParent(self.pin.hwnd)}.ok()==Some(self.owner)
    }
    pub(super) fn position(&self,b:crate::protocol::PhysicalBounds)->Result<()>{
        if !self.current(){return Err(denied("private child incarnation changed").into())}
        unsafe{SetWindowPos(self.pin.hwnd,None,b.x,b.y,i32::try_from(b.width)?,i32::try_from(b.height)?,SWP_NOACTIVATE|SWP_NOZORDER)?;}
        Ok(())
    }
    pub(super) fn visible(&self,visible:bool)->Result<()>{
        if !self.current(){return Err(denied("private child incarnation changed").into())}
        unsafe{let _=ShowWindow(self.pin.hwnd,if visible{SW_SHOWNOACTIVATE}else{SW_HIDE});
            if IsWindowVisible(self.pin.hwnd).as_bool()!=visible{return Err(denied("native child visibility unavailable").into())}}
        Ok(())
    }
    pub(super) fn close(&mut self)->Result<()>{
        if self.closed{return Ok(())}
        if self.pin.data().destroyed.get(){self.closed=true;return Ok(())}
        if !self.current(){self.pin.data().state.fault();return Err(denied("private child cleanup uncertain").into())}
        self.visible(false)?;
        unsafe{DestroyWindow(self.pin.hwnd)?;}
        if !self.pin.data().destroyed.get(){self.pin.data().state.fault();return Err(denied("private child destruction unobserved").into())}
        self.closed=true;Ok(())
    }
}
impl Drop for PrivateContainer{
    fn drop(&mut self){if self.close().is_err(){self.pin.data().state.fault();}}
}
impl HasWindowHandle for PrivateContainer{
    fn window_handle(&self)->std::result::Result<WindowHandle<'_>,HandleError>{
        if !self.current(){return Err(HandleError::Unavailable)}
        let hwnd=NonZeroIsize::new(self.pin.hwnd.0 as isize).ok_or(HandleError::Unavailable)?;
        // Borrowed only while the exact private native cookie is current.
        Ok(unsafe{WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)))})
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW,PeekMessageW,SendMessageW,MSG,PM_REMOVE,WS_OVERLAPPED};
    unsafe extern "system" fn veto(hwnd:HWND,msg:u32,wparam:WPARAM,lparam:LPARAM,_:usize,data:usize)->LRESULT{
        if msg==WM_CLOSE{(*(data as *const Cell<u32>)).set((*(data as *const Cell<u32>)).get()+1);return LRESULT(0)}
        DefSubclassProc(hwnd,msg,wparam,lparam)
    }
    struct TestWindow{hwnd:HWND,count:Box<Cell<u32>>}
    impl TestWindow{fn new()->Result<Self>{Ok(Self{hwnd:unsafe{CreateWindowExW(WINDOW_EX_STYLE(0),w!("STATIC"),w!(""),WS_OVERLAPPED,0,0,10,10,None,None,None,None)?},count:Box::new(Cell::new(0))})}}
    impl Drop for TestWindow{fn drop(&mut self){unsafe{if IsWindow(Some(self.hwnd)).as_bool(){let _=DestroyWindow(self.hwnd);}}}}
    /// Actual Windows native hidden-window subclass fixture. No GPUI or
    /// WebView2 runtime required for this close-gate primitive.
    #[test]
    fn native_close_is_coalesced_and_replayed_to_original_veto()->Result<()>{
        let fixture=TestWindow::new()?;let hwnd=fixture.hwnd;
        let owner=OwnerBinding::new();let count=&fixture.count;
        unsafe{assert!(SetWindowSubclass(hwnd,Some(veto),1,&**count as *const _ as usize).as_bool());}
        owner.pin(hwnd)?;
        let creation=owner.creation()?;
        unsafe{SendMessageW(hwnd,WM_CLOSE,None,None);SendMessageW(hwnd,WM_CLOSE,None,None);}
        assert_eq!(count.get(),0);assert!(owner.pin_current(hwnd));assert!(!owner.may_remove_window());
        drop(creation);assert!(owner.deferred_close_pending());
        // Mirror the exact post step after the native creation guard returns.
        let (message,id)={let pin=owner.pin.borrow();let pin=pin.as_ref().unwrap();(pin.data().replay_message,pin.id())};
        unsafe{SendMessageW(hwnd,message,Some(WPARAM(id+1)),Some(LPARAM(0)));}
        assert_eq!(count.get(),0);assert!(owner.deferred_close_pending());
        unsafe{PostMessageW(Some(hwnd),message,WPARAM(id),LPARAM(0))?;}
        owner.inner.change(|s|s.confirm_close_post());
        let mut msg=MSG::default();
        unsafe{assert!(PeekMessageW(&mut msg,Some(hwnd),message,message,PM_REMOVE).as_bool());DispatchMessageW(&msg);}
        assert_eq!(count.get(),1);assert!(owner.pin_current(hwnd));assert!(!owner.deferred_close_pending());
        unsafe{DestroyWindow(hwnd)?;}
        assert!(!owner.pin_current(hwnd));assert!(!owner.inner.live.get());
        Ok(())
    }
    #[test]
    fn native_owner_destruction_during_creation_invalidates_cookie()->Result<()>{
        let fixture=TestWindow::new()?;let hwnd=fixture.hwnd;
        let owner=OwnerBinding::new();owner.pin(hwnd)?;let mut creation=owner.creation()?;
        unsafe{SendMessageW(hwnd,WM_CLOSE,None,None);DestroyWindow(hwnd)?;}
        assert!(!owner.pin_current(hwnd));assert!(!creation.publish());drop(creation);
        assert!(!owner.deferred_close_pending());assert!(!owner.inner.live.get());
        assert!(owner.creation().is_err());
        Ok(())
    }
}
