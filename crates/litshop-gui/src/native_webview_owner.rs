//! Opt-in physical Workbench owner for the canonical embedded WebView.
//! No WebView creation, COM call or blocking DB read from a GPUI render/borrow.
//! The ordinary Workbench remains intact and is the actual native takeover;
//! the read renderer grants no menu/reader/write/agent capability.
use super::*;
use std::{cell::{Cell,RefCell},rc::{Rc,Weak},collections::HashMap,sync::atomic::{AtomicBool,Ordering},
    thread::{self,JoinHandle},time::{Duration,Instant}};
use litshop_native_webview_host_poc::{
    protocol::{ReadRoute,NativeMenuRequest,NativeMenuOutcome,NativeNotifyRequest,NativeTaskRequest,NativeTaskSelection,ArtifactOperation,ArtifactPublicationOutcome,ArtifactPublicationAttempt,PendingArtifactPublication,parse_task_selection},
    windows_host::{CapturedOwnerWindow,NativeWebViewHost,OwnerBinding,ReadJob,ReadReply,WebContext,MenuJob,MenuReply,NotifyJob,NotifyReply,ReaderJob,ReaderReply,TaskJob,TaskReply,ArtifactJob,ArtifactReply},
};
use crate::notify_bridge::NativeNotifyOwnerLane;
use crate::desktop_ui::menu_owner::{DesktopMenuAction,NativeMenuOwner,NativeMenuIntent,NativeMenuAdmission,NativeMenuDispatchOutcome};
use litshop_rpc::{ReadScope,native_webview_library::NativeWebviewLocale,native_webview_read::{NativeWebviewReadDispatcher,NativeWebviewMethod,NativeWebviewReadError}};
use gpui::Global;
use litshop_plugins::execution_result_guard::ResultGuard;
mod reader;
use reader::NativePresentedReaderLane;
mod task;
use task::{NativeTaskLane,TaskPresentation};
mod artifact;
use artifact::{NativePresentedArtifactLane,Staged,ReadDone,ArtifactObservation};
// Explicit local debug acceptance only. Neither the ordinary feature,
// release builds, nor renderer messages can activate this experimental lane.
// Every actual task/physical/receipt/lease owner check still runs.
const NATIVE_ARTIFACT_OWNER_ENABLED:bool=cfg!(all(feature="native-artifact-owner-test",debug_assertions));
use litshop_rpc::native_webview_read::NativeWebviewTaskSelectionReceipt;
use litshop_rpc::native_webview_library::NativeLibrarySelectionReceipt;
use litshop_rpc::native_webview_read::NativeWebviewRootWitness;

type NativeChatGuard=Arc<dyn Fn()->bool+Send+Sync>;
struct PendingIndependentCreate{agent:gpui::WeakEntity<crate::agent_ui::AgentWindow>,id:String,guard:NativeChatGuard}
#[derive(Default)]
struct Control{
    binding:Rc<OwnerBinding>,
    started:Cell<bool>,
    runtime_live:Cell<bool>,
    visible:Cell<bool>,
    suspend:Cell<bool>,
    takeover:Cell<bool>,
    retiring:Cell<bool>,
    close_requested:Cell<bool>,
    scope_live:RefCell<Option<Arc<AtomicBool>>>,
    bound_epoch:RefCell<Option<Arc<()>>>,
    chat_root:RefCell<Option<(Arc<NativeWebviewRootWitness>,PathBuf)>>,
    independent_create:RefCell<Option<PendingIndependentCreate>>,
    menu:RefCell<Option<NativeMenuOwner>>,
    notify:RefCell<Option<NativeNotifyOwnerLane>>,
    reader:RefCell<NativePresentedReaderLane>,
    task:RefCell<NativeTaskLane>,
    task_epoch:Cell<u64>,
    artifact:RefCell<NativePresentedArtifactLane>,
    artifact_work_live:RefCell<Option<Arc<AtomicBool>>>,
}
impl Control{
    // A native modal/worker view change must permanently revoke the route
    // even if the same window becomes visible again. Cell only: an actual
    // native handler can synchronously request conceal while task lane is
    // temporarily moved out for the owner UI update.
    fn cancel_artifact_worker(&self){
        if let Some(live)=self.artifact_work_live.borrow_mut().take(){live.store(false,Ordering::Release);}
    }
    fn retire_artifact_route(&self){
        self.cancel_artifact_worker();
        if let Ok(mut lane)=self.artifact.try_borrow_mut(){lane.retire();}
    }
    fn advance_task_epoch(&self){match self.task_epoch.get().checked_add(1){Some(epoch)=>self.task_epoch.set(epoch),None=>self.retiring.set(true)}}
    fn fence_task_route(&self){self.retire_artifact_route();self.advance_task_epoch();}
    fn fence_task_route_for_read(&self){
        self.cancel_artifact_worker();
        if let Ok(mut lane)=self.artifact.try_borrow_mut(){lane.suspend_for_refresh();}
        self.advance_task_epoch();
    }
    fn conceal(&self)->Result<()>{
        self.binding.conceal_surface().map_err(|_|anyhow!("Native WebView is busy; retry the native operation"))?;
        self.reader.borrow_mut().retire();self.fence_task_route();
        self.visible.set(false);self.suspend.set(true);Ok(())
    }
    fn retire(&self){
        self.retiring.set(true);self.visible.set(false);
        self.chat_root.borrow_mut().take();self.independent_create.borrow_mut().take();
        if let Some(mut menu)=self.menu.borrow_mut().take(){menu.retire();}
        if let Some(mut notify)=self.notify.borrow_mut().take(){notify.retire();}
        self.reader.borrow_mut().retire();self.fence_task_route();
        if let Ok(mut task)=self.task.try_borrow_mut(){task.retire();}
        if let Some(scope)=self.scope_live.borrow().as_ref(){scope.store(false,Ordering::Release);}
        let _=self.binding.conceal_surface(); // actual foreground retirement follows, never claim this closes.
    }
    fn chat_root_guard(&self)->Option<NativeChatGuard>{
        let (witness,path)=self.chat_root.borrow().as_ref()?.clone();
        let live=self.scope_live.borrow().as_ref()?.clone();
        Some(Arc::new(move||{
            let current=||live.load(Ordering::Acquire);
            let actual=litshop_plugins::agent_profiles::default_registry_path().ok().and_then(|p|p.parent().map(Path::to_path_buf));
            actual.is_some_and(|actual|witness.verify_native_chat_root(&path,&current).is_ok()
                &&witness.verify_native_chat_root(&actual,&current).is_ok())
        }))
    }
    fn may_remove(&self)->bool{!self.runtime_live.get()&&self.binding.may_remove_window()}
}
#[derive(Clone,Default)]
pub(super) struct NativeWebviewOwner(Rc<Control>);
impl NativeWebviewOwner{
    pub(super) fn visible(&self)->bool{self.0.visible.get()}
    pub(super) fn may_remove(&self)->bool{self.0.may_remove()}
    pub(super) fn cleanup_uncertain(&self)->bool{self.0.binding.cleanup_uncertain()}
    fn new_actual_open(&self,epoch:&Arc<()>)->bool{
        self.0.retiring.get()&&self.0.may_remove()&&!self.0.close_requested.get()
            &&self.0.bound_epoch.borrow().as_ref().is_some_and(|old|!Arc::ptr_eq(old,epoch))
    }
    pub(super) fn take_over(&self)->Result<()>{
        self.0.conceal()?;self.0.takeover.set(true);Ok(())
    }
    /// Explicit native return path (future actual menu/reader owner adapter).
    /// A retired scope never starts again under an old owner identity.
    pub(super) fn return_to_webview(&self)->Result<()>{
        anyhow::ensure!(!self.0.retiring.get()&&!self.0.binding.cleanup_uncertain(),"Native WebView owner retired");
        self.0.takeover.set(false);Ok(())
    }
    pub(super) fn retire_owner(&self){self.0.retire();}
    pub(super) fn prepare_relocation(&self)->Result<()>{
        if self.0.runtime_live.get(){
            self.0.takeover.set(true);self.0.retire();
            return Err(anyhow!("Native WebView is closing; retry library transfer after it finishes"));
        }
        anyhow::ensure!(self.0.may_remove(),"Native WebView cleanup remains pending");Ok(())
    }
    /// Invoke only after the ordinary dirty/Agent close checks have approved.
    /// False stops the current WM_CLOSE. The foreground loop actually reaps
    /// the WebView/read worker then posts the same pinned ordinary close.
    pub(super) fn close_may_proceed(&self)->bool{
        if !self.0.runtime_live.get()&&self.0.binding.ordinary_close_ready(){return true}
        if self.0.binding.cleanup_uncertain()&&!self.0.runtime_live.get(){
            // Ordinary OS owner destruction is permitted after the real dirty
            // veto; direct remove remains forbidden. No successful child cleanup claim.
            return true
        }
        self.0.close_requested.set(true);
        let _=self.0.binding.defer_forwarded_close();
        self.0.retire();false
    }
}
#[derive(Default)]struct PhysicalOwners(HashMap<u64,Weak<Control>>);
impl Global for PhysicalOwners{}
/// Generic actual owned_dialog hook. Hide child and revoke read permits before
/// its HWND can ever cover the modal or accept input. No Wry COM in this hook.
pub(crate) fn before_owned_modal(window:&Window,cx:&App)->Result<()>{
    let id=window.window_handle().window_id().as_u64();
    if let Some(control)=cx.try_global::<PhysicalOwners>().and_then(|g|g.0.get(&id)).and_then(Weak::upgrade){
        control.conceal()?;
    }
    Ok(())
}

struct Input{
    pinned:CapturedOwnerWindow,
    root:Option<PathBuf>,
    epoch:Arc<()>,
    allow:bool,
    rect:[f64;4],
    scale:f64,
}
impl Workbench{
    fn native_webview_input(&self,window:&Window,cx:&App)->Result<Input>{
        let pinned=self.native_webview_owner.0.binding.capture(window).map_err(|_|anyhow!("Native owner window unavailable"))?;
        let vp=window.viewport_size();
        let (canonical_task,task_attention)=self.native_webview_owner.0.task.try_borrow().ok()
            .map(|lane|(lane.canonical_present(self,window),lane.attention_required(self,window,cx)))
            .unwrap_or((false,true));
        // The exact native owner selected by a genuine canonical user action
        // retains canonical presentation even if its actor route fails.
        // Real attention and a physically lost/unbound owner remain native.
        let native_content=self.editable_text.active()||self.reader.is_some()||self.comparison_open()||self.media.is_some()
            ||self.publication.is_some()||self.rich_visible||self.records.active()||self.trash.open
            ||self.note_source_view.is_some()||self.note_backlink_view.is_some()||self.search_source.is_some()
            ||self.library_results.is_some()||self.note_citation_picker
            ||self.quick_assistant_requires_review_takeover(cx)
            ||task_attention||(self.mode==WorkbenchMode::Chat&&self.embedded_agent.is_some()&&!canonical_task);
        let root=self.library.as_ref().map(|lib|lib.root().to_path_buf());
        Ok(Input{pinned,root,epoch:self.library_open_epoch.clone(),
            allow:!native_content&&!self.pending_native_review()&&self.research_writes.is_empty()
                &&!crate::owned_dialog::active(window,cx)&&!crate::file_picker::active(window)&&self.profiles.superseded_target().is_none()
                &&!self.native_webview_owner.0.takeover.get()&&!self.native_webview_owner.0.retiring.get()
                &&self.job.is_none(),
            rect:[0.,0.,f64::from(f32::from(vp.width)),f64::from(f32::from(vp.height))],scale:f64::from(window.scale_factor())})
    }
    fn actual_menu_available(&self,window:&Window,cx:&App)->bool{
        let control=&self.native_webview_owner.0;
        control.visible.get()&&!control.retiring.get()&&!control.takeover.get()
            &&control.binding.owner_window_live()&&control.binding.current_native_cookie(window).is_ok()
            &&self.library.is_some()&&self.job.is_none()&&self.profiles.superseded_target().is_none()
            &&!self.pending_native_review()&&self.research_writes.is_empty()
            &&!crate::owned_dialog::active(window,cx)&&!crate::file_picker::active(window)
    }
    /// Same physical foreground owner and actual library-open identity,
    /// never a fresh Notify for WebView. Native takeover/modal conceal
    /// disables presentation; a new owner/root retires the scope.
    fn actual_notify_available(&self,window:&Window,cx:&App)->bool{
        self.actual_menu_available(window,cx)&&self.native_webview_owner.0.bound_epoch.borrow().as_ref()
            .is_some_and(|epoch|Arc::ptr_eq(epoch,&self.library_open_epoch))
    }
    fn actual_notify_snapshot(&self,window:&Window,cx:&App)->Option<Vec<u8>>{
        if !self.actual_notify_available(window,cx){return None;}
        let root=self.library.as_ref()?.root();
        let control=&self.native_webview_owner.0;
        let mut held=control.notify.borrow_mut();
        if held.is_none(){*held=Some(NativeNotifyOwnerLane::new(root,&self.library_open_epoch,&self.notifications).ok()?);}
        let view=held.as_mut()?.snapshot(root,&self.library_open_epoch,&self.notifications,Instant::now(),self.desktop.operation.is_none()).ok()?;
        serde_json::to_vec(&view).ok()
    }
    fn actual_notify_read(&self,window:&Window,cx:&App,job:&NotifyJob)->NotifyReply{
        if !job.current(){return NotifyReply::Unavailable;}
        self.actual_notify_snapshot(window,cx).map(NotifyReply::Snapshot).unwrap_or(NotifyReply::Unavailable)
    }
    fn actual_notify_apply(&mut self,window:&Window,cx:&mut Context<Self>,job:&NotifyJob)->NotifyReply{
        // The physical lane consumed the intent outside the GPUI borrow
        // and intentionally keeps this exact job live until settlement.
        // Recheck the HWND/cookie, scope, owner and real Notify revision
        // before its only synchronous presentation-state mutation.
        if !job.current()||!self.actual_notify_available(window,cx){return NotifyReply::Unavailable;}
        let Some(body)=job.intent_body()else{return NotifyReply::Unavailable};
        let Some(root)=self.library.as_ref().map(|library|library.root().to_path_buf())else{return NotifyReply::Unavailable};
        let control=self.native_webview_owner.0.clone();
        let view={
            let mut held=control.notify.borrow_mut();
            let Some(lane)=held.as_mut()else{return NotifyReply::Unavailable};
            lane.apply(&root,&self.library_open_epoch,&mut self.notifications,&body,Instant::now(),self.desktop.operation.is_none(),||job.current())
        };
        match view{
            Ok(view)=>{cx.notify();serde_json::to_vec(&view).map(NotifyReply::Snapshot).unwrap_or(NotifyReply::Unavailable)},
            Err(_)=>NotifyReply::Unavailable,
        }
    }
    /// Host-only witness from the same explicitly reviewed read config root.
    /// No renderer path, generic owner RPC or user-supplied profile.
    fn actual_chat_create_guard(&self,window:&Window,cx:&App)->Option<NativeChatGuard>{
        if !self.actual_menu_available(window,cx){return None}
        let control=&self.native_webview_owner.0;
        if control.independent_create.borrow().is_some()||!control.bound_epoch.borrow().as_ref().is_some_and(|e|Arc::ptr_eq(e,&self.library_open_epoch))
            ||self.embedded_agent.as_ref().is_some_and(|agent|!agent.read(cx).webview_can_create_independent()){return None}
        let guard=control.chat_root_guard()?;guard().then_some(guard)
    }
    fn poll_independent_created(&self,window:&Window,cx:&App)->Option<bool>{
        let control=&self.native_webview_owner.0;
        let held=control.independent_create.borrow();
        let pending=held.as_ref()?;
        let agent=match pending.agent.upgrade(){Some(agent)=>agent,None=>return Some(false)};
        if !(pending.guard)()||!control.binding.owner_window_live()||control.binding.current_native_cookie(window).is_err()
            ||!control.bound_epoch.borrow().as_ref().is_some_and(|e|Arc::ptr_eq(e,&self.library_open_epoch))
            ||self.embedded_agent.as_ref().is_none_or(|a|a.entity_id()!=agent.entity_id()){return Some(false)}
        agent.read(cx).webview_initial_chat_settlement(&pending.id)
    }
    fn actual_menu_capability(&self,window:&Window,cx:&App,job:&MenuJob)->MenuReply{
        if !job.current()||!self.actual_menu_available(window,cx){return MenuReply::Unavailable;}
        let control=&self.native_webview_owner.0;
        let mut held=control.menu.borrow_mut();
        let gate=held.get_or_insert_with(||NativeMenuOwner::new(self,window,cx));
        match gate.present_wired(self,window,cx,WIRED_MENU_ACTIONS,self.actual_chat_create_guard(window,cx).is_some()).and_then(|v|serde_json::to_vec(&v).ok()){
            Some(bytes)=>MenuReply::Capability(bytes),None=>MenuReply::Unavailable,
        }
    }
    fn actual_menu_prepare(&self,window:&Window,cx:&App,job:&MenuJob)->Option<NativeMenuAdmission>{
        if !job.current()||!self.actual_menu_available(window,cx){return None;}
        let request:NativeMenuIntent=serde_json::from_slice(job.body()).ok()?;
        let control=&self.native_webview_owner.0;
        let mut held=control.menu.borrow_mut();
        let admission=held.as_mut()?.prepare_wired(self,window,cx,request,self.actual_chat_create_guard(window,cx).is_some())?;
        (WIRED_MENU_ACTIONS.contains(&admission.action())||admission.action()==DesktopMenuAction::NewIndependentChat).then_some(admission)
    }
    fn actual_menu_dispatch(&mut self,window:&mut Window,cx:&mut Context<Self>,admission:NativeMenuAdmission)->NativeMenuOutcome{
        // Physical job admission was consumed outside the App borrow. Its
        // queue-current bit is intentionally false after consumption; never
        // demand it again. Re-check the same actual native HWND owner/cookie,
        // root, active modal/picker and owner admission before intentional conceal.
        if !self.actual_menu_available(window,cx){return NativeMenuOutcome::Rejected;}
        if admission.action()==DesktopMenuAction::NewIndependentChat{
            let Some(guard)=self.actual_chat_create_guard(window,cx)else{return NativeMenuOutcome::Rejected};
            if !admission.claim_independent(self,window,cx){return NativeMenuOutcome::Rejected}
            let created=self.update_native_task(window,cx,|lane,this,window,cx,control|lane.create_independent(this,window,cx,control,guard.clone()));
            match created{
                Ok((agent,id))=>{
                    *self.native_webview_owner.0.independent_create.borrow_mut()=Some(PendingIndependentCreate{agent,id,guard});
                    cx.notify();return NativeMenuOutcome::HandlerReturned // request admission only, no durable row yet
                }
                Err(error)=>{self.report(Err(error),"");cx.notify();return NativeMenuOutcome::HandlerFailed}
            }
        }
        if admission.action()!=DesktopMenuAction::OpenLibraryFolder{
            // Hide actual HWND before invoking any existing modal/editor,
            // including modeless Agent settings which is not an owned_dialog.
            // No persistent takeover flag: the foreground owner resumes the
            // same canonical shell when true native content/modal/picker ends.
            if self.native_webview_owner.0.conceal().is_err(){return NativeMenuOutcome::Rejected;}
            cx.notify();
        }
        match admission.dispatch(self,window,cx){
            NativeMenuDispatchOutcome::Rejected=>NativeMenuOutcome::Rejected,
            NativeMenuDispatchOutcome::HandlerReturned=>NativeMenuOutcome::HandlerReturned,
            NativeMenuDispatchOutcome::HandlerFailed=>NativeMenuOutcome::HandlerFailed,
        }
    }
    /// Existing actual AgentWindow presentation only. Do not call
    /// show_workspace(Chat) on it: that refreshes native research_context
    /// from potentially unrelated library selection and can revoke live
    /// project leases/reviews. This is the same existing UI-only mode change.
    fn show_existing_agent_presentation(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.embedded_agent.is_some()&&self.mode!=WorkbenchMode::Chat{
            self.clear_operation_feedback();
            self.picker_epoch=self.picker_epoch.wrapping_add(1);
            crate::file_picker::cancel(window);
            self.mode=WorkbenchMode::Chat;cx.notify();
        }
    }
    /// Actual AgentWindow attention is not a WebView popup. Preserve the
    /// original native owner surface, even if the canonical page had last
    /// shown the library. Existing workspace switch retains native drafts.
    fn reveal_task_attention(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let control=self.native_webview_owner.0.clone();
        let attention=control.task.try_borrow().ok().is_some_and(|lane|lane.attention_required(self,window,cx));
        if attention{
            if control.visible.get()&&control.conceal().is_err(){control.retire();control.takeover.set(true);}
            self.show_existing_agent_presentation(window,cx);
        }
    }
    // Temporarily move the exact local lane out of its RefCell: a real native
    // modal may synchronously conceal during a handler. It must never borrow
    // or resurrect a stale owner/task binding in that callback.
    fn update_native_task<R>(&mut self,window:&mut Window,cx:&mut Context<Self>,
        update:impl FnOnce(&mut NativeTaskLane,&mut Self,&mut Window,&mut Context<Self>,&Rc<Control>)->R)->R{
        let control=self.native_webview_owner.0.clone();
        let mut lane=std::mem::take(&mut *control.task.borrow_mut());
        let result=update(&mut lane,self,window,cx,&control);
        if !control.retiring.get()&&Rc::ptr_eq(&control,&self.native_webview_owner.0){
            *control.task.borrow_mut()=lane;
        }
        result
    }
    pub(super) fn native_webview_takeover(&mut self,cx:&mut Context<Self>)->Result<()>{
        self.native_webview_owner.take_over()?;cx.notify();Ok(())
    }
    pub(super) fn native_webview_return(&mut self,cx:&mut Context<Self>)->Result<()>{
        self.native_webview_owner.return_to_webview()?;cx.notify();Ok(())
    }
    /// Only a newly and actually opened Library (fresh native open epoch)
    /// can replace a retired controller. Same-path/same-epoch is not a new
    /// review. This schedules a task, never creates a WebView in Render.
    pub(super) fn rebind_native_webview_after_library_open(&mut self,window:&Window,cx:&mut Context<Self>){
        if self.library.is_some()&&!self.profiles.transfer_active()&&self.profiles.superseded_target().is_none()
            &&self.native_webview_owner.new_actual_open(&self.library_open_epoch){
            self.native_webview_owner=Default::default();self.start_native_webview_owner(window,cx);
        }
    }
    pub(super) fn start_native_webview_owner(&mut self,window:&Window,cx:&mut Context<Self>){
        let control=self.native_webview_owner.0.clone();
        if control.started.replace(true){return}
        if !cx.has_global::<PhysicalOwners>(){cx.set_global(PhysicalOwners::default());}
        let id=window.window_handle().window_id().as_u64();
        let registry=cx.global_mut::<PhysicalOwners>();
        registry.0.retain(|_,weak|weak.strong_count()!=0);registry.0.insert(id,Rc::downgrade(&control));
        let locale=match crate::i18n::locale(){crate::i18n::Locale::ZhCn=>NativeWebviewLocale::ZhCn,crate::i18n::Locale::EnUs=>NativeWebviewLocale::EnUs};
        let timer=cx.background_executor().clone();
        // The Task runs on the real UI foreground dispatcher. Each GPUI
        // update is short; all actual WebView setup/COM calls below run after
        // that closure returned, with no App/Window/Workbench borrow.
        cx.spawn_in(window,async move|weak,cx|{
            let mut runtime=Runtime::new();
            loop{
                // Existing physical job deadline and surface permit remain
                // alive during the one explicit asynchronous native selection.
                // No other read/operation runs through that short interval.
                if runtime.pending_task.as_ref().is_some_and(|job|!job.current()){
                    if let Some(job)=runtime.pending_task.take(){
                        control.fence_task_route();
                        let _=cx.update(|window,app|weak.update(app,|this,cx|this.update_native_task(window,cx,|lane,this,window,cx,_|lane.cancel_pending(this,window,cx))));
                        runtime.complete_task(job,TaskReply::Unavailable);
                    }
                }
                let input=cx.update(|window,app|weak.update(app,|this,cx|{this.reveal_task_attention(window,cx);this.native_webview_input(window,cx)})).ok().and_then(|v|v.ok()).and_then(|v|v.ok());
                let before=control.visible.get();
                let gone=weak.upgrade().is_none()||!control.binding.owner_window_live();
                if input.is_none()&&!gone&&!control.retiring.get(){timer.timer(Duration::from_millis(40)).await;continue}
                if gone{control.retire();}
                if control.binding.close_dispatch_pending()&&!control.retiring.get(){timer.timer(Duration::from_millis(40)).await;continue}
                let outcome=runtime.tick(&control,input.as_ref(),locale);
                if outcome.is_err(){
                    let user_close=control.binding.deferred_close_pending();
                    control.retire();control.takeover.set(true);if !user_close{runtime.failure=true;}
                }
                // Worker asked only after verifying the same actual opt-in
                // device config root and retained root witness. Capture the
                // original shared managed guard in the real owner UI, not a
                // new manager or on ordinary library-only startup.
                if let Some(witness)=runtime.take_settings_guard_request(){
                    let guard=cx.update(|window,app|weak.update(app,|this,cx|{
                        let modal_free=!crate::owned_dialog::active(window,cx)&&!crate::file_picker::active(window);
                        let current=||modal_free&&Rc::ptr_eq(&control,&this.native_webview_owner.0)&&!control.retiring.get()
                            &&control.bound_epoch.borrow().as_ref().is_some_and(|epoch|Arc::ptr_eq(epoch,&this.library_open_epoch))
                            &&control.scope_live.borrow().as_ref().is_some_and(|live|live.load(Ordering::Acquire))
                            &&control.binding.current_native_cookie(window).is_ok()&&this.library.as_ref().is_some_and(|lib|lib.root()==this.root.as_path())
                            &&this.profiles.superseded_target().is_none()&&!this.pending_native_review()&&this.job.is_none();
                        if witness.verify_current(&current).is_err(){return None}
                        // This same actual reviewed chat root may authorize a
                        // future explicit sidebar creation. No creation here.
                        if let Some(path)=litshop_plugins::agent_profiles::default_registry_path().ok().and_then(|p|p.parent().map(Path::to_path_buf)){
                            if witness.verify_native_chat_root(&path,&current).is_ok(){
                                *control.chat_root.borrow_mut()=Some((witness.clone(),path));
                            }
                        }
                        let guard=crate::agent_ui::shared_reader_result_guard(cx);
                        witness.verify_current(&current).ok().map(|_|guard)
                    })).ok().and_then(|v|v.ok()).flatten();
                    runtime.supply_settings_guard(guard);
                }
                // Enable only the current actual physical top-frame
                // reader lane; no read receipt alone grants an intent route.
                runtime.update_reader_enabled(&control);
                runtime.update_task_enabled(&control);
                // Move-only selected-row receipt travels with its actual
                // read reply. Prepare the native projection in a short
                // owner update, post OUTSIDE the App borrow, and retain the
                // exact same native owner only on an accepted physical reply.
                while let Some(mut completion)=runtime.take_read_completion(){
                    let mut staged=cx.update(|window,app|weak.update(app,|this,cx|{
                        this.native_webview_owner.0.reader.borrow_mut().stage(
                            this,window,cx,&completion.job,&completion.reply,completion.selection.take())
                    })).ok().and_then(|v|v.ok()).flatten();
                    if let Some(amended)=staged.as_mut().and_then(|view|view.take_amended()){
                        completion.reply=ReadReply::Json(amended);
                    }else if completion.job.route()==ReadRoute::LibrarySelect{
                        // A read receipt without current foreground presentation
                        // may return ordinary metadata, never saved private records.
                        if let ReadReply::Json(bytes)=&completion.reply{
                            completion.reply=crate::native_reader_host::strip_unpresented_inspector(bytes)
                                .map(ReadReply::Json).unwrap_or(ReadReply::Unavailable);
                        }
                    }
                    let read_serial=completion.job.selection_serial();
                    let offer_id=completion.task_selection.as_ref().map(|_|uuid::Uuid::new_v4().to_string());
                    let delivered=runtime.complete_read(completion.job,completion.reply,offer_id.as_deref());
                    if delivered&&runtime.reader_projection_current(){
                        if let Some(staged)=staged{let _=cx.update(|window,app|weak.update(app,|this,cx|{
                            this.native_webview_owner.0.reader.borrow_mut().install(this,window,cx,staged);
                        }));}
                    }
                    if delivered{
                        if let (Some(receipt),Some(offer_id))=(completion.task_selection.take(),offer_id.as_deref()){
                            // Exact actual public row offer after this read
                            // response (never infer native route from JS coordinates).
                            if let Ok(public)=serde_json::to_vec(&receipt.public_selection()){
                                if runtime.offer_task_selection(&public,read_serial,offer_id){
                                    let installed=cx.update(|window,app|weak.update(app,|this,cx|this.update_native_task(window,cx,|lane,this,window,cx,control|
                                        lane.install_read(this,window,cx,control,receipt)))).ok().and_then(|v|v.ok()).unwrap_or(false);
                                    if !installed||!runtime.publish_task_selection_offer(&public,read_serial,offer_id){
                                        control.fence_task_route();
                                        let _=cx.update(|_,app|weak.update(app,|this,_|this.native_webview_owner.0.task.borrow_mut().lose_read()));
                                        runtime.clear_task();
                                    }
                                }
                            }
                        }
                    }
                    // A failed delivery or failed native update drops the
                    // unpresented move-only receipt. No fabricated open or actor.
                }
                // Menu jobs are a distinct actual top-frame owner channel,
                // never forwarded to the serial read worker.
                if !control.retiring.get()&&runtime.pending_task.is_none(){
                    if let Some(mut job)=runtime.take_menu(){
                        let is_read=matches!(job.request(),NativeMenuRequest::Read);
                        let reply=if is_read{
                                cx.update(|window,app|weak.update(app,|this,cx|this.actual_menu_capability(window,cx,&job)))
                                    .ok().and_then(|v|v.ok()).unwrap_or(MenuReply::Unavailable)
                            }else{
                                let prepared=cx.update(|window,app|weak.update(app,|this,cx|this.actual_menu_prepare(window,cx,&job)))
                                    .ok().and_then(|v|v.ok()).flatten();
                                let outcome=if let Some(admission)=prepared{
                                    // Physical exact one-use admission outside
                                    // GPUI borrow; no tiny read fallback.
                                    if runtime.admit_menu_intent(&mut job){
                                        cx.update(|window,app|weak.update(app,|this,cx|this.actual_menu_dispatch(window,cx,admission)))
                                            .ok().and_then(|v|v.ok()).unwrap_or(NativeMenuOutcome::Rejected)
                                    }else{NativeMenuOutcome::Rejected}
                                }else{NativeMenuOutcome::Rejected};
                                MenuReply::Intent(outcome)
                        };
                        // Posting is outside GPUI borrow. Intentional modal
                        // conceal may invalidate the old physical response.
                        // No response in that case, never fabricated success.
                        runtime.complete_menu(job,reply);
                    }
                }
                // The initial conversation's original asynchronous SQLite
                // filing is the only positive creation witness. The menu
                // result is not a row and no old selected actor is restored.
                if !control.retiring.get()&&control.independent_create.borrow().is_some(){
                    runtime.clear_task(); // no old actor action or simultaneous new selection during filing
                    let settled=cx.update(|window,app|weak.update(app,|this,cx|this.poll_independent_created(window,cx))).ok().and_then(|v|v.ok()).flatten();
                    if settled==Some(true)&&runtime.publish_independent_created(){control.independent_create.borrow_mut().take();}
                    else if settled==Some(false){
                        control.independent_create.borrow_mut().take();
                        let _=cx.update(|_,app|weak.update(app,|this,cx|{this.report(Err(anyhow!("Independent conversation creation not confirmed; inspect saved conversations before retrying")),"");cx.notify();}));
                    }
                }
                // Notify uses the actual Workbench.Notify, not the read
                // worker or a browser-side inbox. Attach the actual owner
                // projection before enabling this separate physical lane.
                if !control.retiring.get()&&control.visible.get()&&runtime.pending_task.is_none(){
                    let snapshot=cx.update(|window,app|weak.update(app,|this,cx|this.actual_notify_snapshot(window,cx)))
                        .ok().and_then(|v|v.ok()).flatten();
                    if let Some(snapshot)=snapshot{
                        if runtime.enable_notify(){
                            if let Some(mut job)=runtime.take_notify(){
                                let is_read=matches!(job.request(),NativeNotifyRequest::Read{..});
                                let reply=if is_read{
                                    cx.update(|window,app|weak.update(app,|this,cx|this.actual_notify_read(window,cx,&job)))
                                        .ok().and_then(|v|v.ok()).unwrap_or(NotifyReply::Unavailable)
                                }else if runtime.admit_notify_intent(&mut job){
                                    cx.update(|window,app|weak.update(app,|this,cx|this.actual_notify_apply(window,cx,&job)))
                                        .ok().and_then(|v|v.ok()).unwrap_or(NotifyReply::Unavailable)
                                }else{NotifyReply::Unavailable};
                                runtime.complete_notify(job,reply);
                            }else{
                                runtime.publish_notify(&snapshot);
                            }
                        }
                    }else{runtime.clear_notify();}
                }else if runtime.pending_task.is_none(){runtime.clear_notify();}
                // Reader is its own closed top-frame physical lane, not a
                // generic menu action or a background read request.
                if !control.retiring.get()&&runtime.pending_task.is_none(){
                    if let Some(mut job)=runtime.take_reader(){
                        let prepared=if job.current(){
                            cx.update(|window,app|weak.update(app,|this,cx|{
                                this.native_webview_owner.0.reader.borrow_mut().prepare_open(this,window,cx,job.body())
                            })).ok().and_then(|v|v.ok()).flatten()
                        }else{None};
                        let reply=if let Some(prepared)=prepared{
                            // Exact physical transport admission is consumed
                            // OUTSIDE the App borrow. Then the same native
                            // owner claims the move-only selected receipt and
                            // conceals the real child before actual open.
                            if runtime.admit_reader_intent(&mut job){
                                cx.update(|window,app|weak.update(app,|this,cx|{
                                    match prepared.dispatch(this,window,cx){
                                        Ok(())=>ReaderReply::Admitted,
                                        Err(error)=>{this.report(Err(error),"");cx.notify();ReaderReply::Rejected}
                                    }
                                })).ok().and_then(|v|v.ok()).unwrap_or(ReaderReply::Unavailable)
                            }else{ReaderReply::Rejected}
                        }else{ReaderReply::Rejected};
                        // Actual successful conceal may forfeit the reply.
                        // The stable native UI, not a fake receipt, owns the
                        // asynchronous open outcome. Never retry.
                        runtime.complete_reader(job,reply);
                    }
                }
                // Task controls are a fourth closed physical STA lane. The
                // actual read receipt/owner gate is not the read worker itself.
                if !control.retiring.get()&&runtime.pending_task.is_none(){
                    if let Some(mut job)=runtime.take_task(){
                        match job.request(){
                            NativeTaskRequest::Select{..}=>{
                                let prepared=cx.update(|window,app|weak.update(app,|this,cx|{
                                    let control=&this.native_webview_owner.0;
                                    control.task.borrow().matches_select(this,window,cx,control,&job)
                                })).ok().and_then(|v|v.ok()).unwrap_or(false);
                                let admitted=prepared&&runtime.admit_task_request(&mut job);
                                let started=admitted&&cx.update(|window,app|weak.update(app,|this,cx|{
                                    this.update_native_task(window,cx,|lane,this,window,cx,control|lane.begin_select(this,window,cx,control,&job))
                                })).ok().and_then(|v|v.ok()).unwrap_or(false);
                                if started{runtime.pending_task=Some(job);}
                                else{runtime.complete_task(job,TaskReply::Unavailable);}
                            }
                            NativeTaskRequest::Intent{..}=>{
                                let prepared=cx.update(|window,app|weak.update(app,|this,cx|{
                                    let control=&this.native_webview_owner.0;
                                    control.task.borrow().prepare_action(this,window,cx,control,&job)
                                })).ok().and_then(|v|v.ok()).flatten();
                                let admitted=prepared.and_then(|p|p.admit(||runtime.admit_task_request(&mut job)));
                                let reply=if let Some(admitted)=admitted{
                                    cx.update(|window,app|weak.update(app,|this,cx|this.update_native_task(window,cx,|lane,this,window,cx,control|
                                        lane.dispatch_action(this,window,cx,control,admitted,&job)))).ok().and_then(|v|v.ok()).unwrap_or(TaskReply::Unavailable)
                                }else{TaskReply::Unavailable};
                                runtime.complete_task(job,reply);
                            }
                        }
                    }
                }
                if !control.retiring.get()&&control.visible.get(){
                    let pending=runtime.pending_task.as_ref();
                    let state=cx.update(|window,app|weak.update(app,|this,cx|this.update_native_task(window,cx,|lane,this,window,cx,control|
                        lane.poll(this,window,cx,control,&||pending.is_none_or(|job|job.current())))))
                        .ok().and_then(|v|v.ok()).unwrap_or(TaskPresentation::Unavailable);
                    match state{
                        TaskPresentation::Ready(bytes)=>{
                            if let Some(job)=runtime.pending_task.take(){runtime.complete_task(job,TaskReply::Snapshot(bytes));}
                            else{runtime.publish_task(&bytes);}
                        }
                        TaskPresentation::Selecting=>{}, // only one real pending native navigation, no premature receipt
                        TaskPresentation::Attention=>{
                            // Actual native review/secret/owner attention, never a WebView approval.
                            if control.visible.get()&&control.conceal().is_err(){control.retire();control.takeover.set(true);}
                            if let Some(job)=runtime.pending_task.take(){runtime.complete_task(job,TaskReply::Unavailable);}
                            runtime.clear_task();
                            let _=cx.update(|window,app|weak.update(app,|this,cx|{this.update_native_task(window,cx,|lane,this,window,cx,_|lane.cancel_pending(this,window,cx));this.reveal_task_attention(window,cx);cx.notify();}));
                        }
                        TaskPresentation::Failed|TaskPresentation::Unavailable=>{
                            if let Some(job)=runtime.pending_task.take(){
                                control.fence_task_route();
                                let _=cx.update(|window,app|weak.update(app,|this,cx|this.update_native_task(window,cx,|lane,this,window,cx,_|lane.cancel_pending(this,window,cx))));
                                runtime.complete_task(job,TaskReply::Unavailable);
                            }
                            runtime.withdraw_task();
                        }
                    }
                }
                // Only a successfully posted actual running task view can
                // stage a separate artifact owner. Filesystem/parse work is
                // background; no held GPUI or COM borrow crosses either job.
                if NATIVE_ARTIFACT_OWNER_ENABLED{
                    // Cheap physical permit loss is handled every tick; full
                    // task/project/store/registry observation is throttled
                    // when idle, and always repeated at actual completion.
                    let observe=runtime.artifact_observation_due();
                    let finishing=runtime.artifact_stage.as_ref().is_some_and(|w|w.join.is_finished())
                        ||runtime.artifact_read.as_ref().is_some_and(|w|w.join.is_finished());
                    let physical=if observe||finishing{runtime.running_artifact_selection()}else{None};
                    if observe||finishing{
                        let definitive_nonrunning=runtime.artifact_definitive_nonrunning();
                        let observation=cx.update(|window,app|weak.update(app,|this,cx|control.artifact.borrow_mut()
                            .withdraw_if_stale(this,window,cx,&control,physical.as_ref(),definitive_nonrunning)))
                            .ok().and_then(|v|v.ok()).unwrap_or(ArtifactObservation::Lost);
                        match observation{
                            ArtifactObservation::Current=>{},
                            ArtifactObservation::Refresh=>runtime.withdraw_artifact(&control,false),
                            ArtifactObservation::Historical=>runtime.withdraw_artifact(&control,true),
                            ArtifactObservation::Lost=>runtime.cancel_artifact(&control),
                        }
                    }
                    // Physical read/visibility may have expired after the
                    // owner was installed. Never re-use the retired revision.
                    if runtime.artifact_published&&!runtime.artifact_current(){
                        if control.artifact.borrow().refresh_pending(){runtime.withdraw_artifact(&control,false);}
                        else{runtime.cancel_artifact(&control);control.artifact.borrow_mut().fail_display();}
                    }
                    if !control.artifact.borrow().has_lineage(){runtime.clear_artifact_display();}
                    if runtime.artifact_read.as_ref().is_some_and(|work|!work.job.current()){
                        runtime.cancel_artifact(&control);
                    }
                    let stage_finished=runtime.artifact_stage.as_ref().is_some_and(|work|work.join.is_finished());
                    if stage_finished{
                        let work=runtime.artifact_stage.take().expect("finished artifact stage");
                        let result=work.join.join().ok().flatten();
                        if work.live.load(Ordering::Acquire){if let Some(stage)=result{
                            runtime.artifact_unposted=Some(ArtifactUnpostedStage{publication:PendingArtifactPublication::new(stage,Instant::now()),live:work.live});
                        }}
                        if runtime.artifact_unposted.is_none(){control.artifact_work_live.borrow_mut().take();}
                    }
                    // Completed stage can be held only for a proven no-post
                    // overlap. A retry cannot consume a user request or
                    // extend the deadline. Repeat the real scope check at
                    // each actual publication attempt, including epoch.
                    if observe||stage_finished{
                        if let Some(work)=runtime.artifact_unposted.take(){
                            let live=work.live;
                            let attempt=work.publication.attempt(Instant::now,|stage|{
                                live.load(Ordering::Acquire)&&physical.is_some()&&cx.update(|window,app|weak.update(app,|this,cx|
                                    control.artifact.borrow().staged_current(this,window,cx,&control,stage)))
                                    .ok().and_then(|v|v.ok()).unwrap_or(false)&&live.load(Ordering::Acquire)
                            },|stage|runtime.publish_artifact(&stage.wire));
                            match attempt{
                                ArtifactPublicationAttempt::Pending(publication)=>runtime.artifact_unposted=Some(ArtifactUnpostedStage{publication,live}),
                                ArtifactPublicationAttempt::Published(stage)=>{
                                    let installed=live.load(Ordering::Acquire)&&cx.update(|window,app|weak.update(app,|this,cx|
                                        control.artifact.borrow_mut().install(this,window,cx,&control,stage)))
                                        .ok().and_then(|v|v.ok()).unwrap_or(false);
                                    if !installed{runtime.cancel_artifact(&control);control.artifact.borrow_mut().fail_display();}
                                    control.artifact_work_live.borrow_mut().take();
                                }
                                ArtifactPublicationAttempt::Retired=>{
                                    runtime.cancel_artifact(&control);control.artifact.borrow_mut().fail_display();
                                    control.artifact_work_live.borrow_mut().take();
                                }
                            }
                        }
                    }
                    if runtime.artifact_read.as_ref().is_some_and(|work|work.join.is_finished()){
                        let work=runtime.artifact_read.take().expect("finished artifact read");
                        let result=work.join.join().ok().flatten();
                        let mut reply=ArtifactReply::Unavailable;let mut held=None;
                        if work.live.load(Ordering::Acquire)&&work.job.current(){if let Some(done)=result{
                            let valid=cx.update(|window,app|weak.update(app,|this,cx|
                                control.artifact.borrow().done_current(this,window,cx,&control,&done.held)))
                                .ok().and_then(|v|v.ok()).unwrap_or(false);
                            if valid{reply=done.reply;held=Some(done.held);}
                        }}
                        let accepted=runtime.complete_artifact(work.job,reply);
                        let restored=accepted&&held.is_some_and(|held|cx.update(|window,app|weak.update(app,|this,cx|
                            control.artifact.borrow_mut().restore(this,window,cx,&control,held)))
                            .ok().and_then(|v|v.ok()).unwrap_or(false));
                        if !restored{runtime.cancel_artifact(&control);control.artifact.borrow_mut().fail_display();}
                        control.artifact_work_live.borrow_mut().take();
                    }
                    if runtime.artifact_stage.is_none()&&runtime.artifact_unposted.is_none()&&runtime.artifact_read.is_none()&&!control.retiring.get()&&control.visible.get(){
                        if let Some(mut job)=runtime.take_artifact(){
                            let current=cx.update(|window,app|weak.update(app,|this,cx|control.artifact.borrow().can_admit(this,window,cx,&control,&job)))
                                .ok().and_then(|v|v.ok()).unwrap_or(false);
                            let admitted=current&&runtime.admit_artifact(&mut job);
                            let prepared=if admitted{cx.update(|window,app|weak.update(app,|this,cx|
                                control.artifact.borrow_mut().take_work(this,window,cx,&control,&job)))
                                .ok().and_then(|v|v.ok()).flatten()}else{None};
                            if let Some((held,choice))=prepared{
                                let live=Arc::new(AtomicBool::new(true));let guard=live.clone();let operation=job.intent().operation;
                                match thread::Builder::new().name("lit-native-artifact-read".into()).spawn(move||artifact::read(held,choice,operation,&guard)){
                                    Ok(join)=>{*control.artifact_work_live.borrow_mut()=Some(live.clone());runtime.artifact_read=Some(ArtifactReadWork{job,join,live});}
                                    Err(_)=>{let _=runtime.complete_artifact(job,ArtifactReply::Unavailable);runtime.cancel_artifact(&control);control.artifact.borrow_mut().fail_display();}
                                }
                            }else{let _=runtime.complete_artifact(job,ArtifactReply::Unavailable);runtime.cancel_artifact(&control);control.artifact.borrow_mut().fail_display();}
                        }else if let Some(physical)=physical.filter(|_|observe){
                            let prepared=cx.update(|window,app|weak.update(app,|this,cx|
                                control.artifact.borrow_mut().stage(this,window,cx,&control,&physical)))
                                .ok().and_then(|v|v.ok()).flatten();
                            if let Some(source)=prepared{
                                let live=Arc::new(AtomicBool::new(true));let guard=live.clone();
                                if let Ok(join)=thread::Builder::new().name("lit-native-artifact-stage".into()).spawn(move||source.build(&guard)){
                                    *control.artifact_work_live.borrow_mut()=Some(live.clone());runtime.artifact_stage=Some(ArtifactStageWork{join,live});
                                }
                            }
                        }
                    }
                }
                // Native subclass may have intercepted a real WM_CLOSE before
                // the borrowed GPUI callback ever ran. Replay its exact owner
                // cookie after native calls return, not only when the GPUI
                // close callback happened to set close_requested.
                if control.binding.deferred_close_pending()&&!control.retiring.get(){
                    if let Some(input)=input.as_ref(){if control.binding.replay_deferred_close(&input.pinned).is_err(){timer.timer(Duration::from_millis(250)).await;continue;}}
                }
                if !gone&&control.retiring.get(){
                    let reaped=!control.runtime_live.get();let closing=control.close_requested.get()||control.binding.deferred_close_pending();
                    let _=cx.update(|_,app|weak.update(app,|this,cx|this.poll_native_transfer_wait(reaped,closing,cx)));
                }
                if runtime.failure&&!runtime.reported&&!gone{
                    runtime.reported=true;
                    let _=cx.update(|_,app|weak.update(app,|this,cx|{
                        // No raw private paths/COM details from the host.
                        let msg=match crate::i18n::locale(){crate::i18n::Locale::ZhCn=>"原生 WebView 暂不可用，保留现有文献工作台",crate::i18n::Locale::EnUs=>"Native WebView unavailable; the existing workbench is retained"};
                        this.report(Err(anyhow!(msg)),"");cx.notify();
                    }));
                }
                if before!=control.visible.get()&&!gone{
                    let _=cx.update(|_,app|weak.update(app,|_,cx|cx.notify()));
                }
                if control.retiring.get()&&!control.runtime_live.get(){
                    if control.close_requested.get()||control.binding.deferred_close_pending(){
                        if let Some(input)=input.as_ref(){
                            if control.binding.replay_deferred_close(&input.pinned).is_err(){
                                if !runtime.reported{runtime.reported=true;let _=cx.update(|_,app|weak.update(app,|this,cx|{this.report(Err(anyhow!("Native close pending; retry close")),"");cx.notify();}));}
                                timer.timer(Duration::from_millis(250)).await;continue;
                            }
                        }else if !gone{timer.timer(Duration::from_millis(250)).await;continue;}
                    }
                    break
                }
                timer.timer(Duration::from_millis(40)).await;
            }
        }).detach();
    }
}

// These are existing native handlers that can act on the actual root
// without borrowing a selected item/collection/query from the independent
// canonical read projection. Local canonical navigation/inspector are NOT
// GPUI view switches. Export, Batch, Search result, Columns, ReaderNav and
// Reopen remain unavailable until exact canonical selection/result binding.
const WIRED_MENU_ACTIONS:&[DesktopMenuAction]=&[
    DesktopMenuAction::NewLiterature,DesktopMenuAction::ImportLiteraturePackage,DesktopMenuAction::ImportZotero,
    DesktopMenuAction::OpenLibraryFolder,DesktopMenuAction::OpenEditableText,DesktopMenuAction::DuplicateFinder,
    DesktopMenuAction::LibraryConfiguration,DesktopMenuAction::SyncAndBackup,DesktopMenuAction::Plugins,
    DesktopMenuAction::Citations,DesktopMenuAction::LiteratureSearch,DesktopMenuAction::AgentSettings,
    DesktopMenuAction::Settings,DesktopMenuAction::About,
];

fn wire_route(route:ReadRoute)->(&'static str,NativeWebviewMethod){
    use NativeWebviewMethod::{Get,Post};
    use ReadRoute::*;
    match route{
        Capabilities=>("capabilities",Get),AgentSettings=>("agent/settings",Get),Library=>("library",Get),LibraryPage=>("library/page",Post),LibraryTree=>("library/tree",Get),LibraryTreePage=>("library/tree/page",Post),LibraryCollection=>("library/collection",Post),LibraryCollectionPage=>("library/collection/page",Post),SealedResults=>("library/results",Get),
        SealedResultsPage=>("library/results/page",Post),LibrarySelect=>("library/select",Post),
        Research=>("research",Get),ResearchPage=>("research/page",Post),ResearchSelect=>("research/select",Post),Task=>("research/task",Post),
        TaskDetails=>("research/task-details",Post),Evidence=>("research/evidence",Post),Events=>("research/events",Post),
        Coordinator=>("research/coordinator",Post),CoordinatorHistory=>("research/coordinator-history",Post),
        TaskHistory=>("research/task-history",Post),Handoffs=>("research/handoffs",Post),HandoffDetail=>("research/handoff-detail",Post),
        Chats=>("chats",Get),ChatsPage=>("chats/page",Post),ChatHistory=>("chats/read",Post),
        ClearSelection=>("clear",Post),
    }
}
fn safe_reply(error:NativeWebviewReadError)->ReadReply{match error.status(){400=>ReadReply::Invalid,404=>ReadReply::Unsupported,409=>ReadReply::Stale,_=>ReadReply::Unavailable}}
/// Actual serial read scope worker. It constructs/drops ReadScope itself, never
/// shares Core's writer and never receives a raw path from the WebView.
struct NativeReadCompletion{job:ReadJob,reply:ReadReply,selection:Option<NativeLibrarySelectionReceipt>,task_selection:Option<NativeWebviewTaskSelectionReceipt>}
struct Worker{
    live:Arc<AtomicBool>,
    jobs:Option<mpsc::SyncSender<ReadJob>>,
    replies:mpsc::Receiver<NativeReadCompletion>,
    active:bool,
    ready:mpsc::Receiver<bool>,
    settings_guard_request:mpsc::Receiver<Arc<NativeWebviewRootWitness>>,
    settings_guard_reply:Option<mpsc::SyncSender<Option<ResultGuard>>>,
    settings_guard_waiting:Arc<AtomicBool>,
    join:Option<JoinHandle<()>>,
    opened:bool,
}
impl Worker{
    fn start(root:PathBuf,locale:NativeWebviewLocale)->Result<Self>{
        let live=Arc::new(AtomicBool::new(true));let current=live.clone();
        let (tx,rx)=mpsc::sync_channel::<ReadJob>(8);let (answers,replies)=mpsc::sync_channel(8);
        let (opened,ready)=mpsc::sync_channel(1);
        let (request_guard,settings_guard_request)=mpsc::sync_channel::<Arc<NativeWebviewRootWitness>>(1);
        let (settings_guard_reply,guard_answer)=mpsc::sync_channel::<Option<ResultGuard>>(1);
        let settings_guard_waiting=Arc::new(AtomicBool::new(false));let waiting=settings_guard_waiting.clone();
        let join=thread::Builder::new().name("native-webview-read".into()).spawn(move||{
            // Optional roots are explicitly supplied by the opted-in local
            // owner, and must equal the existing native application's
            // configured root. Do not probe/create a default just to show a
            // capability. No WebView request can choose either root.
            fn reviewed(var:&str,expected:impl FnOnce()->Result<PathBuf>)->Result<Option<PathBuf>>{
                let Some(raw)=std::env::var_os(var) else{return Ok(None)};
                let path=PathBuf::from(raw);anyhow::ensure!(path.is_absolute()&&path.is_dir(),"Reviewed read root unavailable");
                let canonical=path.canonicalize()?;
                anyhow::ensure!(canonical==expected()?.canonicalize()?,"Reviewed read root differs from native configuration");
                Ok(Some(canonical))
            }
            let scope=(||->Result<(ReadScope,Option<PathBuf>)>{
                let research=reviewed("LITSHOP_NATIVE_WEBVIEW_RESEARCH_ROOT",litshop_research::study_project::default_project_base)?;
                let mut scope=ReadScope::open(&root,research.as_deref())?;
                let archive=reviewed("LITSHOP_NATIVE_WEBVIEW_CONFIG_ROOT",||{
                    let p=litshop_plugins::agent_profiles::default_registry_path()?;
                    Ok(p.parent().context("Native configuration unavailable")?.to_path_buf())
                })?;
                if let Some(path)=archive.as_ref(){
                    if research.is_some()&&path.join("research-lifecycle").is_dir(){scope=scope.with_reviewed_progress_archive_base(&path)?;}
                    // Dedicated host-only read projection; never the generic
                    // independent-chat owner, create/start or workspace base.
                    scope=scope.with_reviewed_native_webview_chat_root(&path)?;
                }
                Ok((scope,archive))
            })();
            let (scope,settings_root)=match scope{Ok(s)=>s,Err(_)=>{let _=opened.send(false);return}};
            let mut dispatcher=NativeWebviewReadDispatcher::new(scope,locale);
            // Retain only the actual startup-reviewed physical roots for
            // transient surface revocation. Reopened readers are fresh
            // scopes with no previous selected row or alias.
            let root_current=||current.load(Ordering::Acquire);
            let reviewed=match dispatcher.root_witness(&root_current){
                Ok(witness)=>Arc::new(witness),Err(_)=>{let _=opened.send(false);return}
            };
            // This worker belongs solely to an explicitly opted-in real
            // native host. Selection receipts remain internal until its
            // actual physical reader action lane is enabled.
            if dispatcher.enable_reader_selection_receipts(&root_current).is_err()||dispatcher.enable_task_selection_receipts(&root_current).is_err(){let _=opened.send(false);return}
            // Only after actual explicit CONFIG_ROOT was reviewed against the
            // existing native directory and pinned in the real root witness:
            // request the original shared owner guard from the real Workbench
            // UI. Library-only startup never initializes the secret manager.
            // No settings cap if the current owner declines/times out.
            let settings_guard=if settings_root.is_some()&&root_current(){
                waiting.store(true,Ordering::Release);
                let guard=if request_guard.try_send(reviewed.clone()).is_ok(){guard_answer.recv_timeout(Duration::from_secs(5)).ok().flatten()}else{None};
                waiting.store(false,Ordering::Release);
                guard
            }else{None};
            if !root_current(){let _=opened.send(false);return}
            if let (Some(path),Some(guard))=(&settings_root,&settings_guard){
                let _=dispatcher.enable_agent_settings_reads(path,guard.clone(),&root_current);
            }
            if opened.send(true).is_err(){return}
            while current.load(Ordering::Acquire){
                let job=match rx.recv_timeout(Duration::from_millis(100)){Ok(job)=>job,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(_)=>break};
                let (route,method)=wire_route(job.route());
                let body=if method==NativeWebviewMethod::Get{None}else{Some(job.body())};
                let live=||current.load(Ordering::Acquire)&&job.current();
                if dispatcher.retired(){
                    // Real child hide can revoke a read while it is running.
                    // Do not restart from a pathname or reuse the retired
                    // read scope. A fresh current physical job may reopen
                    // only the retained original reviewed root witness.
                    let reopened=reviewed.reopen(&live,locale);
                    match reopened{
                        Ok(mut fresh) if live()=>{
                            if fresh.enable_reader_selection_receipts(&live).is_err()||fresh.enable_task_selection_receipts(&live).is_err(){
                                if answers.try_send(NativeReadCompletion{job,reply:ReadReply::Stale,selection:None,task_selection:None}).is_err(){break}
                                continue
                            }
                            // Exact same retained original root witness was
                            // just reopened. Never rebind settings from a naked
                            // replacement path or a renderer-supplied root.
                            if let (Some(path),Some(guard))=(&settings_root,&settings_guard){
                                let _=fresh.enable_agent_settings_reads(path,guard.clone(),&live);
                            }
                            dispatcher=fresh;
                        },
                        _ if !live()=>{
                            if answers.try_send(NativeReadCompletion{job,reply:ReadReply::Stale,selection:None,task_selection:None}).is_err(){break}
                            continue
                        },
                        _=>{
                            let _=answers.try_send(NativeReadCompletion{job,reply:ReadReply::Unavailable,selection:None,task_selection:None});
                            break
                        },
                    }
                }
                let reply=match dispatcher.dispatch(&live,method,route,body){
                    Ok(value)=>serde_json::to_vec(&value).map(ReadReply::Json).unwrap_or(ReadReply::Unavailable),
                    Err(error)=>safe_reply(error),
                };
                let selection=if job.route()==ReadRoute::LibrarySelect&&matches!(&reply,ReadReply::Json(_)){
                    dispatcher.take_library_selection(&live)
                }else{None};
                let task_selection=if matches!(&reply,ReadReply::Json(_)){dispatcher.take_task_selection(&live)}else{None};
                if answers.try_send(NativeReadCompletion{job,reply,selection,task_selection}).is_err(){break}
            }
            dispatcher.retire();current.store(false,Ordering::Release);
        })?;
        Ok(Self{live,jobs:Some(tx),replies,ready,settings_guard_request,settings_guard_reply:Some(settings_guard_reply),settings_guard_waiting,join:Some(join),opened:false,active:false})
    }
    fn take_settings_guard_request(&mut self)->Option<Arc<NativeWebviewRootWitness>>{
        let witness=self.settings_guard_request.try_recv().ok()?;
        (self.settings_guard_waiting.swap(false,Ordering::AcqRel)&&self.live.load(Ordering::Acquire)).then_some(witness)
    }
    fn supply_settings_guard(&mut self,guard:Option<ResultGuard>){
        if let Some(reply)=self.settings_guard_reply.take(){let _=reply.try_send(guard);}
    }
    fn poll_ready(&mut self)->Result<bool>{
        if self.opened{return Ok(true)}
        match self.ready.try_recv(){Ok(true)=>{self.opened=true;Ok(true)},Err(mpsc::TryRecvError::Empty)=>Ok(false),_=>Err(anyhow!("Native read scope unavailable"))}
    }
    fn take_completion(&mut self)->Option<NativeReadCompletion>{
        let result=self.replies.try_recv().ok()?;self.active=false;Some(result)
    }
    fn send_next(&mut self,host:&mut NativeWebViewHost,control:&Control)->Result<()>{
        if !self.live.load(Ordering::Acquire){return Err(anyhow!("Native read scope retired"))}
        if self.active{return Ok(())} // one actual serial job through reply publication
        if let Some(job)=host.take_read(){
            control.reader.borrow_mut().read_taken(job.route());
            if job.route()!=ReadRoute::Capabilities{
                control.fence_task_route_for_read();control.task.borrow_mut().lose_read();
            }
            self.jobs.as_ref().ok_or_else(||anyhow!("Read worker stopped"))?.try_send(job).map_err(|_|anyhow!("Read worker unavailable"))?;
            self.active=true;
        }
        Ok(())
    }
    fn stop(&mut self){self.live.store(false,Ordering::Release);self.settings_guard_waiting.store(false,Ordering::Release);self.settings_guard_reply.take();self.jobs.take();}
    fn reaped(&mut self)->bool{
        if self.join.as_ref().is_some_and(|j|j.is_finished()){if let Some(j)=self.join.take(){let _=j.join();}}
        self.join.is_none()
    }
}
fn artifact_observation_due_at(next:&mut Option<Instant>,now:Instant)->bool{
    if next.is_some_and(|at|now<at){return false}
    *next=Some(now+Duration::from_millis(350));true
}
#[cfg(test)]
#[test]
fn artifact_idle_observation_is_throttled_without_delaying_explicit_jobs(){
    let base=Instant::now();let mut next=None;
    assert!(artifact_observation_due_at(&mut next,base));
    for ms in [40,80,120,200,320,349]{assert!(!artifact_observation_due_at(&mut next,base+Duration::from_millis(ms)));}
    assert!(artifact_observation_due_at(&mut next,base+Duration::from_millis(350)));
    assert!(!artifact_observation_due_at(&mut next,base+Duration::from_millis(699)));
    assert!(artifact_observation_due_at(&mut next,base+Duration::from_millis(700)));
}
struct ArtifactStageWork{join:JoinHandle<Option<Staged>>,live:Arc<AtomicBool>}
struct ArtifactUnpostedStage{publication:PendingArtifactPublication<Staged>,live:Arc<AtomicBool>}
struct ArtifactReadWork{job:ArtifactJob,join:JoinHandle<Option<ReadDone>>,live:Arc<AtomicBool>}
struct Runtime{
    epoch:Option<Arc<()>>,
    worker:Option<Worker>,
    host:Option<NativeWebViewHost>,
    context:Option<WebContext>,
    profile:Option<tempfile::TempDir>,
    geometry:Option<([f64;4],f64)>,
    boot:Option<Instant>,
    suspended:bool,
    notify_enabled:bool,
    notify_clear_pending:bool,
    notify_published:Option<Vec<u8>>,
    task_enabled:bool,
    task_clear_pending:bool,
    task_published:Option<Vec<u8>>,
    pending_task:Option<TaskJob>,
    artifact_published:bool,
    next_artifact_observation:Option<Instant>,
    artifact_stage:Option<ArtifactStageWork>,
    artifact_unposted:Option<ArtifactUnpostedStage>,
    artifact_read:Option<ArtifactReadWork>,
    failure:bool,
    reported:bool,
}
impl Runtime{
    fn new()->Self{Self{epoch:None,worker:None,host:None,context:None,profile:None,geometry:None,boot:None,suspended:false,notify_enabled:false,notify_clear_pending:false,notify_published:None,task_enabled:false,task_clear_pending:false,task_published:None,pending_task:None,artifact_published:false,next_artifact_observation:None,artifact_stage:None,artifact_unposted:None,artifact_read:None,failure:false,reported:false}}
    fn update_reader_enabled(&mut self,control:&Control){
        let enabled=!control.retiring.get()&&control.visible.get()&&self.host.as_mut().is_some_and(|host|{
            host.visible()&&host.enable_reader().unwrap_or(false)
        });
        control.reader.borrow_mut().set_enabled(enabled);
    }
    fn reader_projection_current(&self)->bool{
        self.host.as_ref().is_some_and(|host|host.reader_projection_current())
    }
    fn take_reader(&mut self)->Option<ReaderJob>{self.host.as_mut()?.take_reader()}
    fn admit_reader_intent(&mut self,job:&mut ReaderJob)->bool{
        self.host.as_mut().is_some_and(|host|host.admit_reader_intent(job).unwrap_or(false))
    }
    fn complete_reader(&mut self,job:ReaderJob,reply:ReaderReply){
        if let Some(host)=self.host.as_mut(){let _=host.complete_reader(job,reply);}
    }
    fn take_read_completion(&mut self)->Option<NativeReadCompletion>{self.worker.as_mut()?.take_completion()}
    fn complete_read(&mut self,job:ReadJob,reply:ReadReply,offer_id:Option<&str>)->bool{
        self.host.as_mut().is_some_and(|host|host.complete_read_with_task_offer(job,reply,offer_id))
    }
    fn publish_independent_created(&self)->bool{self.host.as_ref().is_some_and(|host|host.publish_independent_created().unwrap_or(false))}
    fn take_menu(&mut self)->Option<MenuJob>{
        let host=self.host.as_mut()?;
        if !host.visible()||!host.enable_menu().ok()?{return None;}
        host.take_menu()
    }
    fn admit_menu_intent(&mut self,job:&mut MenuJob)->bool{
        self.host.as_mut().is_some_and(|host|host.admit_menu_intent(job).unwrap_or(false))
    }
    fn complete_menu(&mut self,job:MenuJob,reply:MenuReply){
        if let Some(host)=self.host.as_mut(){let _=host.complete_menu(job,reply);}
    }
    fn enable_notify(&mut self)->bool{
        if self.notify_clear_pending{self.clear_notify();if self.notify_clear_pending{return false;}}
        let enabled=self.host.as_mut().is_some_and(|host|host.visible()&&host.enable_notify().unwrap_or(false));
        if !enabled{self.clear_notify();return false;}
        self.notify_enabled=true;true
    }
    fn take_notify(&mut self)->Option<NotifyJob>{
        if !self.notify_enabled{return None;}
        self.host.as_mut()?.take_notify()
    }
    fn admit_notify_intent(&mut self,job:&mut NotifyJob)->bool{
        self.host.as_mut().is_some_and(|host|host.admit_notify_intent(job).unwrap_or(false))
    }
    fn complete_notify(&mut self,job:NotifyJob,reply:NotifyReply){
        let published=match &reply{NotifyReply::Snapshot(bytes)=>Some(bytes.clone()),NotifyReply::Unavailable=>None};
        if self.host.as_mut().is_some_and(|host|host.complete_notify(job,reply).unwrap_or(false)){
            self.notify_published=published;
        }else{self.notify_published=None;}
    }
    fn publish_notify(&mut self,snapshot:&[u8]){
        let Some(host)=self.host.as_mut()else{return};
        // Scope is retained across concealment. New physical document or
        // invalidated displayed capability must get the exact current view
        // even if the native Notify itself did not change.
        if self.notify_published.as_deref()==Some(snapshot)&&host.notify_projection_current(){return;}
        if host.publish_notify_snapshot(snapshot).unwrap_or(false){self.notify_published=Some(snapshot.to_vec());}
    }
    fn clear_notify(&mut self){
        self.notify_clear_pending|=self.notify_enabled;
        self.notify_enabled=false;self.notify_published=None;
        // Revocation is idempotent transport presentation, never an inbox
        // clear. If a transient COM call fails, retry only this revocation
        // before enabling again, not any user mutation.
        if self.notify_clear_pending&&self.host.as_mut().is_none_or(|host|host.clear_notify().is_ok()){
            self.notify_clear_pending=false;
        }
    }
    fn take_settings_guard_request(&mut self)->Option<Arc<NativeWebviewRootWitness>>{self.worker.as_mut()?.take_settings_guard_request()}
    fn supply_settings_guard(&mut self,guard:Option<ResultGuard>){if let Some(worker)=self.worker.as_mut(){worker.supply_settings_guard(guard);}}
    fn update_task_enabled(&mut self,control:&Control){
        if self.task_clear_pending{self.clear_task();if self.task_clear_pending{return;}}
        let enabled=!control.retiring.get()&&control.visible.get()&&control.independent_create.borrow().is_none()&&self.host.as_mut().is_some_and(|host|host.visible()&&host.enable_task().unwrap_or(false));
        if !enabled{self.clear_task();return;}self.task_enabled=true;
    }
    fn offer_task_selection(&mut self,public:&[u8],serial:u64,offer_id:&str)->bool{
        self.task_enabled&&self.host.as_mut().is_some_and(|host|host.offer_task_selection(public,serial,offer_id).unwrap_or(false))
    }
    fn publish_task_selection_offer(&mut self,public:&[u8],serial:u64,offer_id:&str)->bool{
        self.host.as_mut().is_some_and(|host|host.publish_task_selection_offer(public,serial,offer_id).unwrap_or(false))
    }
    fn take_task(&mut self)->Option<TaskJob>{
        if !self.task_enabled{return None}self.host.as_mut()?.take_task()
    }
    fn admit_task_request(&mut self,job:&mut TaskJob)->bool{self.host.as_mut().is_some_and(|host|host.admit_task_request(job).unwrap_or(false))}
    fn complete_task(&mut self,job:TaskJob,reply:TaskReply){
        let published=match &reply{TaskReply::Snapshot(bytes)=>Some(bytes.clone()),_=>None};
        if self.host.as_mut().is_some_and(|host|host.complete_task(job,reply).unwrap_or(false)){self.task_published=published;}
        else{self.task_published=None;}
    }
    fn publish_task(&mut self,bytes:&[u8]){
        let Some(host)=self.host.as_mut()else{return};
        if self.task_published.as_deref()==Some(bytes)&&host.task_projection_current(){return;}
        if host.publish_task_snapshot(bytes).unwrap_or(false){self.task_published=Some(bytes.to_vec());}
    }
    fn withdraw_task(&mut self){
        if self.task_published.take().is_some(){if let Some(host)=self.host.as_mut(){let _=host.withdraw_task_snapshot();}}
    }
    fn clear_task(&mut self){
        self.task_clear_pending|=self.task_enabled;self.task_enabled=false;self.task_published=None;
        if self.task_clear_pending&&self.host.as_mut().is_none_or(|host|host.clear_task().is_ok()){self.task_clear_pending=false;}
    }
    fn artifact_observation_due(&mut self)->bool{artifact_observation_due_at(&mut self.next_artifact_observation,Instant::now())}
    fn artifact_definitive_nonrunning(&self)->bool{
        self.host.as_ref().is_some_and(|h|h.task_projection_current())&&self.task_published.as_ref()
            .and_then(|bytes|serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .is_some_and(|v|v["projection"]["kind"].as_str().is_some_and(|kind|kind!="running_task"))
    }
    fn running_artifact_selection(&self)->Option<NativeTaskSelection>{
        self.task_published.as_ref()?;self.host.as_ref()?.current_running_artifact_selection()
    }
    fn artifact_current(&self)->bool{self.host.as_ref().is_some_and(|h|h.artifact_projection_current())}
    fn publish_artifact(&mut self,bytes:&[u8])->ArtifactPublicationOutcome{
        let outcome=self.host.as_mut().map(|h|h.publish_artifact_snapshot(bytes).unwrap_or(ArtifactPublicationOutcome::Rejected))
            .unwrap_or(ArtifactPublicationOutcome::Rejected);
        if outcome!=ArtifactPublicationOutcome::BusyBeforePost{
            self.artifact_published=outcome==ArtifactPublicationOutcome::Published;
        }
        outcome
    }
    fn take_artifact(&mut self)->Option<ArtifactJob>{let host=self.host.as_mut()?;if !host.artifact_action_pending(){return None}host.take_artifact()}
    fn admit_artifact(&mut self,job:&mut ArtifactJob)->bool{self.host.as_mut().is_some_and(|h|h.admit_artifact(job).unwrap_or(false))}
    fn complete_artifact(&mut self,job:ArtifactJob,reply:ArtifactReply)->bool{
        self.host.as_mut().is_some_and(|h|h.complete_artifact(job,reply).unwrap_or(false))
    }
    fn cancel_artifact_worker(&mut self,control:&Control){
        if let Some(live)=control.artifact_work_live.borrow_mut().take(){live.store(false,Ordering::Release);}
        if let Some(work)=&self.artifact_stage{work.live.store(false,Ordering::Release);}
        if let Some(work)=self.artifact_unposted.take(){work.live.store(false,Ordering::Release);}
        if let Some(work)=&self.artifact_read{work.live.store(false,Ordering::Release);}
    }
    fn clear_artifact_display(&mut self){
        if let Some(host)=self.host.as_mut(){let _=host.clear_artifact();}
        self.artifact_published=false;
    }
    fn cancel_artifact(&mut self,control:&Control){self.cancel_artifact_worker(control);self.clear_artifact_display();}
    fn withdraw_artifact(&mut self,control:&Control,historical:bool){
        self.cancel_artifact_worker(control);
        if let Some(host)=self.host.as_mut(){if host.withdraw_artifact(historical).is_err(){let _=host.clear_artifact();control.artifact.borrow_mut().fail_display();}}
        self.artifact_published=false;
    }
    fn tick(&mut self,control:&Control,input:Option<&Input>,locale:NativeWebviewLocale)->Result<()>{
        if let (Some(expected),Some(input))=(&self.epoch,input){
            if !Arc::ptr_eq(expected,&input.epoch){control.retire();}
        }
        if control.retiring.get(){
            self.cancel_artifact(control);self.pending_task.take();self.clear_task();self.clear_notify();control.visible.set(false);
            if let Some(worker)=&mut self.worker{worker.stop();}
            if let Some(host)=&mut self.host{if host.close().is_err(){self.failure=true;}}
            self.host.take();self.context.take();
            if let Some(profile)=self.profile.take(){if profile.close().is_err(){self.failure=true;}}
            // Only reaping a finished I/O worker, never blocking the STA.
            if self.artifact_stage.as_ref().is_some_and(|w|w.join.is_finished()){let _=self.artifact_stage.take().unwrap().join.join();}
            if self.artifact_read.as_ref().is_some_and(|w|w.join.is_finished()){let _=self.artifact_read.take().unwrap().join.join();}
            if self.artifact_stage.is_none()&&self.artifact_read.is_none()&&self.worker.as_mut().is_none_or(|w|w.reaped()){
                self.worker.take();control.scope_live.borrow_mut().take();control.runtime_live.set(false);
            }
            return Ok(())
        }
        let Some(input)=input else{return Ok(())};
        if !input.allow{
            self.cancel_artifact(control);
            self.clear_task();self.clear_notify();
            control.reader.borrow_mut().retire();
            if let Some(host)=&mut self.host{
                if !self.suspended||control.suspend.replace(false){
                    // Explicitly retire browser presentation if deliverable;
                    // physical suspension below remains the actual fence.
                    control.fence_task_route();let _=host.clear_reader();
                    host.suspend().map_err(|_|anyhow!("Native child suspension failed"))?;self.suspended=true;
                }
            }
            control.visible.set(false);return Ok(())
        }
        if self.worker.is_none(){
            let Some(root)=input.root.clone() else{return Ok(())};
            let worker=Worker::start(root,locale)?;
            *control.scope_live.borrow_mut()=Some(worker.live.clone());
            self.worker=Some(worker);self.epoch=Some(input.epoch.clone());*control.bound_epoch.borrow_mut()=Some(input.epoch.clone());control.runtime_live.set(true);
        }
        let worker=self.worker.as_mut().expect("serial read worker");
        if !worker.poll_ready()?{return Ok(())}
        if self.host.is_none(){
            // Per-owner application-created private browser data, not a
            // research or library workspace. Keep the actual TempDir receipt
            // until real child and context teardown; failure is reported.
            let profile=tempfile::Builder::new().prefix("litshop-native-webview-").tempdir()?;
            let mut context=WebContext::new(Some(profile.path().to_path_buf()));
            // Actual foreground call outside GPUI App update. Native cookie
            // and close gate were captured on its exact owner.
            let host=unsafe{NativeWebViewHost::attach(&input.pinned,&control.binding,&mut context)}
                .map_err(|_|anyhow!("Native WebView attach failed"))?;
            self.host=Some(host);self.context=Some(context);self.profile=Some(profile);
            self.boot=Some(Instant::now());self.geometry=None;
        }
        let host=self.host.as_mut().expect("native child");
        let shape=(input.rect,input.scale);
        // A real immediate HWND conceal and modal close may both happen
        // between ticks. Do not resume that same physical document without
        // settling its old presentation queues (including settings.clear).
        let forced_suspend=control.suspend.replace(false);
        if forced_suspend&&!self.suspended{
            control.fence_task_route();control.reader.borrow_mut().retire();
            self.task_clear_pending|=self.task_enabled;self.notify_clear_pending|=self.notify_enabled;
            self.task_enabled=false;self.task_published=None;self.notify_enabled=false;self.notify_published=None;
            if self.task_clear_pending&&host.clear_task().is_ok(){self.task_clear_pending=false;}
            if self.notify_clear_pending&&host.clear_notify().is_ok(){self.notify_clear_pending=false;}
            let _=host.clear_reader();
            host.suspend().map_err(|_|anyhow!("Native child suspension failed"))?;
            self.suspended=true;
        }
        if self.geometry!=Some(shape)||self.suspended||forced_suspend||!host.admission_current(){
            (if host.ready(){host.resume(&input.pinned,&control.binding,input.rect,input.scale)}
            else{host.warm_hidden(&input.pinned,&control.binding,input.rect,input.scale)})
                .map_err(|_|anyhow!("Native WebView measured layout failed"))?;
            self.geometry=Some(shape);self.suspended=false;
        }
        if self.pending_task.is_none(){worker.send_next(host,control)?;}
        if host.ready(){
            if !host.visible(){host.resume(&input.pinned,&control.binding,input.rect,input.scale).map_err(|_|anyhow!("Native WebView presentation failed"))?;}
            control.visible.set(host.visible());self.boot=None;
        }else if self.boot.is_some_and(|at|at.elapsed()>Duration::from_secs(20)){
            return Err(anyhow!("Native WebView boot unavailable"))
        }
        Ok(())
    }
}

#[cfg(test)]
mod actual_menu_wiring_tests{
    use super::*;
    #[test]
    fn canonical_menu_wiring_excludes_wrong_native_selection_and_view_switches(){
        use DesktopMenuAction as A;
        assert_eq!(WIRED_MENU_ACTIONS.len(),14);
        assert!(WIRED_MENU_ACTIONS.contains(&A::AgentSettings)&&WIRED_MENU_ACTIONS.contains(&A::OpenEditableText));
        for forbidden in [A::ExportLiteraturePackage,A::BatchEdit,A::AdvancedSearch,A::Find,A::ShowLibrary,A::ShowResearch,A::ToggleInspector,A::ToggleColumns,A::ToggleReaderNavigation,A::ReopenLibrary]{
            assert!(!WIRED_MENU_ACTIONS.contains(&forbidden));
        }
    }
}
