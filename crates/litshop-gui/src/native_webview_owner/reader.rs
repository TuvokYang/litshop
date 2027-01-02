//! Actual foreground native reader lane. Keeps the typed selected-row
//! receipt together with the physical owner's current window cookie.
//! The worker never opens a document and the surface request never supplies
//! a raw path or attachment ID.
use super::*;
use crate::native_reader_host::{NativePresentedReader,NativePresentedReaderRequest,PreparedPresentedReaderOpen};
use litshop_rpc::native_webview_library::NativeLibrarySelectionReceipt;

#[derive(Default)]
pub(super) struct NativePresentedReaderLane{
    enabled:bool,held:Option<StagedReaderReply>,
}
pub(super) struct StagedReaderReply{cookie:u64,owner:NativePresentedReader,amended:Option<Vec<u8>>}
impl StagedReaderReply{pub(super) fn take_amended(&mut self)->Option<Vec<u8>>{self.amended.take()}}
pub(super) struct PreparedReaderAdmission{cookie:u64,prepared:PreparedPresentedReaderOpen}
fn current_cookie(w:&Workbench,window:&Window,cx:&Context<Workbench>)->Option<u64>{
    w.actual_menu_available(window,cx).then(||w.native_webview_owner.0.binding.current_native_cookie(window).ok()).flatten()
}
impl NativePresentedReaderLane{
    /// Only a successfully enabled actual physical reader route may set
    /// this; ordinary read startup alone never presents a reader choice.
    pub(super) fn set_enabled(&mut self,enabled:bool){
        self.enabled=enabled;if !enabled{self.held.take();}
    }
    pub(super) fn retire(&mut self){self.set_enabled(false);}
    /// Retire prior aliases when an actual new non-capabilities read is
    /// taken from the physical queue, before it reaches the background
    /// dispatcher. This closes the queue-before-worker selection gap.
    pub(super) fn read_taken(&mut self,route:ReadRoute){
        if route!=ReadRoute::Capabilities{self.held.take();}
    }
    /// Process the exact move-only receipt from the same actual successful
    /// LibrarySelect response while that physical read job is still current.
    /// Returns no owner when the capability is not actually enabled.
    pub(super) fn stage(&mut self,w:&Workbench,window:&Window,cx:&Context<Workbench>,job:&ReadJob,
        reply:&ReadReply,receipt:Option<NativeLibrarySelectionReceipt>)->Option<StagedReaderReply>{
        if !self.enabled||job.route()!=ReadRoute::LibrarySelect||!job.current(){return None}
        let receipt=receipt?;
        let cookie=current_cookie(w,window,cx)?;
        let ReadReply::Json(bytes)=reply else{return None};
        let (owner,projection)=NativePresentedReader::prepare(w,window,cx,receipt).ok()??;
        let amended=owner.bind_read_reply(&projection,bytes,w,window,cx).ok()?;
        if !job.current()||current_cookie(w,window,cx)!=Some(cookie){return None}
        Some(StagedReaderReply{cookie,owner,amended:Some(amended)})
    }
    /// Call only after the actual current physical read response was
    /// accepted by complete_read, outside any GPUI borrow. A failed post,
    /// concealed child or late owner update drops this receipt instead.
    pub(super) fn install(&mut self,w:&Workbench,window:&Window,cx:&Context<Workbench>,staged:StagedReaderReply){
        if self.enabled&&staged.amended.is_none()&&current_cookie(w,window,cx)==Some(staged.cookie)
            &&staged.owner.presentation_current(w,window,cx){
            self.held=Some(staged);
        }
    }
    pub(super) fn prepare_open(&mut self,w:&Workbench,window:&Window,cx:&Context<Workbench>,body:&[u8])->Option<PreparedReaderAdmission>{
        if !self.enabled{return None}
        let staged=self.held.take()?;
        if current_cookie(w,window,cx)!=Some(staged.cookie){return None}
        let request=NativePresentedReaderRequest::decode(body).ok()?;
        let prepared=staged.owner.prepare_open(request,w,window,cx).ok()?;
        Some(PreparedReaderAdmission{cookie:staged.cookie,prepared})
    }
}
impl PreparedReaderAdmission{
    /// Invoke only after the separate physical reader transport consumed
    /// the same one-use job OUTSIDE the GPUI App borrow. This method uses
    /// the actual private child HWND conceal, never a UI boolean.
    pub(super) fn dispatch(self,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>)->Result<()>{
        anyhow::ensure!(current_cookie(w,window,cx)==Some(self.cookie),"Native reader owner changed");
        let admitted=self.prepared.claim_after_transport(w,window,cx)?;
        // Conceal retires held reader aliases and physical read permits.
        // The moved admission remains only for this exact native open.
        // No persistent takeover flag: actual native reader/job ownership
        // keeps this child hidden until that real view closes, then the
        // existing shell resume code may re-present the canonical surface.
        w.native_webview_owner.0.conceal()?;
        let control=&w.native_webview_owner.0;
        anyhow::ensure!(!control.visible.get()&&control.binding.current_native_cookie(window).ok()==Some(self.cookie),
            "Native reader conceal or owner changed");
        cx.notify();
        admitted.activate_after_takeover(w,window,cx)
    }
}
