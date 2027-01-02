//! Physical Workbench task action seam. The actual local top-level native
//! owner supplies a reviewed read-scope selection and the physical job
//! admission. This is not a browser endpoint, another runtime, or a new
//! launch path. No default capability is enabled by linking this module.
use super::*;
use crate::agent_ui::{AgentWindow,webview_actions::{NativeWebviewOwnerActions,NativeWebviewOwnerSelection,
    NativeWebviewOwnerProjection,NativeWebviewOwnerIntent,NativeWebviewActionReceipt,NativeTaskArtifactKey}};
use std::{cell::Cell,rc::Rc,sync::{Weak as ArcWeak,Arc}};
use uuid::Uuid;

/// Passive read refresh may follow only the same actual selected actor;
/// changing any owning project/root/generation or actor ID is a new explicit
/// selection. Revision changes still require a fresh owner observation.
pub(super) fn same_actor_selection(a:&NativeWebviewOwnerSelection,b:&NativeWebviewOwnerSelection)->bool{
    use NativeWebviewOwnerSelection::*;
    match (a,b){
        (Coordinator{root:a,project_id:ap,generation:ag,conversation_id:ac,..},Coordinator{root:b,project_id:bp,generation:bg,conversation_id:bc,..})=>a==b&&ap==bp&&ag==bg&&ac==bc,
        (Task{root:a,project_id:ap,generation:ag,task_id:at,..},Task{root:b,project_id:bp,generation:bg,task_id:bt,..})=>a==b&&ap==bp&&ag==bg&&at==bt,
        (Independent{catalog:a,chat_id:ac,..},Independent{catalog:b,chat_id:bc,..})=>a==b&&ac==bc,
        _=>false,
    }
}
/// Presentation permission is not an actor/action route. An actual
/// canonical selection can fail without replacing the approved shell.
/// The caller independently verifies the same physical existing AgentWindow.
#[derive(Default)]
pub(super) struct TaskSelectionPresentation{canonical:bool,route:bool}
impl TaskSelectionPresentation{
    pub(super) fn begin(&mut self){self.canonical=true;self.route=true;}
    pub(super) fn fail(&mut self){self.route=false;}
    pub(super) fn retire(&mut self){*self=Self::default();}
    pub(super) fn canonical(&self,exact_owner:bool)->bool{self.canonical&&exact_owner}
    pub(super) fn may_refresh(&self,exact_owner:bool)->bool{self.route&&self.canonical(exact_owner)}
}

struct WorkbenchStamp{
    root:PathBuf,epoch:ArcWeak<()>,window_id:u64,
}
impl WorkbenchStamp{
    fn new(root:&Path,epoch:&Arc<()>,window_id:u64)->Self{
        Self{root:root.to_path_buf(),epoch:Arc::downgrade(epoch),window_id}
    }
    fn matches(&self,root:&Path,epoch:&Arc<()>,window_id:u64)->bool{
        self.root==root&&self.window_id==window_id&&self.epoch.upgrade().is_some_and(|v|Arc::ptr_eq(&v,epoch))
    }
}
struct Route{
    selected:NativeWebviewOwnerSelection,
    local:Cell<bool>,
    /// The physical owner proves the retained read scope/current route, not
    /// a renderer-supplied UUID or merely a filepath. Must be monotonic.
    physical:Rc<dyn Fn()->bool>,
}
impl Route{
    fn current(&self)->bool{
        if !self.local.get(){return false}
        if !(self.physical)(){self.local.set(false);return false}
        true
    }
    fn retire(&self){self.local.set(false);}
}
/// A native UI-thread observation. Only sanitized live display labels/numbers
/// accompany the exact action view; profile/path/actor epoch remain private.
pub(super) enum NativeTaskOwnerState{
    Unavailable,
    NativeReviewRequired,
    Ready(NativeWebviewOwnerProjection),
}
/// Move-only prepared local intent. The physical host must consume its own
/// actual top-frame job outside the GPUI borrow before creating Admitted.
/// This seam never invents a transport receipt or accepts a renderer flag.
pub(super) struct PreparedNativeTaskAction{
    route:Rc<Route>,intent:NativeWebviewOwnerIntent,
}
pub(super) struct AdmittedNativeTaskAction(PreparedNativeTaskAction);
impl PreparedNativeTaskAction{
    pub(super) fn admit(self,consume_physical_job:impl FnOnce()->bool)->Option<AdmittedNativeTaskAction>{
        if !self.route.current()||!consume_physical_job()||!self.route.current(){return None}
        Some(AdmittedNativeTaskAction(self))
    }
}

/// Kept once by the physical owner for the lifetime of a single actual
/// Workbench surface. It must not be rebuilt on ordinary navigation or
/// temporary modal conceal: action revisions are monotonic for this owner,
/// and the old physical jobs must be retired before a new surface starts.
/// The weak embedded entity cannot keep a detached Agent alive.
pub(super) struct NativeWebviewTaskOwner{
    owner:Uuid, stamp:WorkbenchStamp, agent:gpui::WeakEntity<AgentWindow>,
    current:Rc<dyn Fn()->bool>, gate:NativeWebviewOwnerActions,
    route:Option<Rc<Route>>, retired:bool,
}
impl NativeWebviewTaskOwner{
    /// Bind only an already-existing actual Workbench AgentWindow. A missing
    /// actor stays unavailable. Do not call show_workspace, create another
    /// conversation or start a process just to enable a WebView capability.
    pub(super) fn bind(wb:&Workbench,window:&Window,owner:Uuid,
        approved_library:&Path,approved_epoch:&Arc<()>,current:Rc<dyn Fn()->bool>)->Option<Self>{
        if owner.is_nil()||!current()||wb.root!=approved_library||!Arc::ptr_eq(&wb.library_open_epoch,approved_epoch)
            ||wb.library.as_ref().is_none_or(|lib|lib.root()!=approved_library)||wb.profiles.superseded_target().is_some(){return None}
        let agent=wb.embedded_agent.as_ref()?.downgrade();
        Some(Self{owner,stamp:WorkbenchStamp::new(approved_library,approved_epoch,window.window_handle().window_id().as_u64()),
            agent,current,gate:NativeWebviewOwnerActions::new(owner,window),route:None,retired:false})
    }
    fn actual_agent(&self,wb:&Workbench,window:&Window)->Option<Entity<AgentWindow>>{
        if self.retired||!self.stamp.matches(&wb.root,&wb.library_open_epoch,window.window_handle().window_id().as_u64())
            ||wb.library.as_ref().is_none_or(|lib|lib.root()!=wb.root.as_path())||wb.profiles.superseded_target().is_some(){return None}
        let agent=self.agent.upgrade()?;
        (wb.embedded_agent.as_ref()?.entity_id()==agent.entity_id()).then_some(agent)
    }
    /// The canonical shell may replace the duplicate native view only while
    /// this exact existing embedded owner and Workbench lifetime remain bound.
    pub(super) fn owner_present(&self,wb:&Workbench,window:&Window)->bool{
        (self.current)()&&self.actual_agent(wb,window).is_some()
    }
    fn native_attention(wb:&Workbench,agent:&AgentWindow)->bool{
        wb.pending_native_review()||!wb.research_writes.is_empty()||agent.webview_requires_native_attention()
    }
    /// Can be polled even if a modal conceals/suspends the WebView. It reports
    /// only actual pending owner attention so the registry can show the
    /// original review UI rather than hiding or auto-approving it.
    pub(super) fn attention_required(&self,wb:&Workbench,window:&Window,cx:&App)->bool{
        self.actual_agent(wb,window).is_some_and(|a|Self::native_attention(wb,a.read(cx)))
    }
    fn available(&self,wb:&Workbench,window:&Window,cx:&App)->Option<Entity<AgentWindow>>{
        if !(self.current)()||wb.job.is_some()||crate::owned_dialog::active(window,cx)||crate::file_picker::active(window){return None}
        let agent=self.actual_agent(wb,window)?;
        (!Self::native_attention(wb,agent.read(cx))).then_some(agent)
    }
    fn clear_route(&mut self){if let Some(old)=self.route.take(){old.retire();}}
    pub(super) fn retire(&mut self){self.clear_route();self.retired=true;self.gate.retire();}
    /// End a failed explicit selection's route and asynchronous ticket
    /// without retiring the actually existing native owner or a real review.
    pub(super) fn withdraw_selection(&mut self){self.clear_route();self.gate.withdraw_navigation();}
    /// Warm only the already-existing native catalog actor, through its
    /// existing worker. This is explicit host work, not painting or a read
    /// worker dispatch. A not-yet-open catalog is not action authority.
    pub(super) fn prime(&self,wb:&mut Workbench,window:&Window,cx:&mut Context<Workbench>)->bool{
        let Some(agent)=self.available(wb,window,cx)else{return false};
        agent.update(cx,|agent,cx|{agent.webview_prime_existing_catalog();cx.notify();});true
    }
    /// First-use task navigation waits for the actual original catalog worker;
    /// never call navigation speculatively before a current native row exists.
    pub(super) fn selection_ready(&self,wb:&Workbench,window:&Window,cx:&App,selected:&NativeWebviewOwnerSelection)->bool{
        self.available(wb,window,cx).is_some_and(|a|a.read(cx).native_webview_target_primed(selected))
    }
    /// Install a native-held exact selected row. Pass navigate=true only for
    /// the actual explicit user selection; ordinary read refresh may bind a
    /// new revision but cannot cause navigation or automatically launch.
    /// The old route becomes permanently invalid before any new observation.
    pub(super) fn select(&mut self,wb:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,
        selected:NativeWebviewOwnerSelection,physical_route:Rc<dyn Fn()->bool>,navigate:bool)->bool{
        let Some(agent)=self.available(wb,window,cx)else{return false};
        if !physical_route(){return false}
        // Repeated reads of the same still-current selection do not cancel
        // a pending actual native navigation or manufacture a fresh action.
        if !navigate&&self.route.as_ref().is_some_and(|r|r.selected==selected&&r.current()){return true}
        self.clear_route();self.gate.hide_observation();
        let owner=self.current.clone();
        let route=Rc::new(Route{selected,local:Cell::new(true),physical:Rc::new(move||owner()&&physical_route())});
        if !route.current(){return false}
        if navigate{
            let held=route.clone();let guard:Rc<dyn Fn()->bool>=Rc::new(move||held.current());
            let requested=agent.update(cx,|agent,cx|self.gate.navigate(self.owner,guard,&route.selected,agent,window,cx));
            if requested.is_err(){route.retire();return false}
        }
        self.route=Some(route);true
    }
    /// Drive the native selection/composer and publish rights only from the
    /// currently observed physical actor. Native review/secret/lifecycle
    /// attention remains an actual takeover, never a fake action result.
    pub(super) fn projection(&mut self,wb:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,chat_root:Option<Arc<dyn Fn()->bool+Send+Sync>>)->NativeTaskOwnerState{
        if self.attention_required(wb,window,cx){self.gate.hide_observation();return NativeTaskOwnerState::NativeReviewRequired}
        let Some(agent)=self.available(wb,window,cx)else{self.gate.hide_observation();return NativeTaskOwnerState::Unavailable};
        let Some(route)=self.route.as_ref().filter(|r|r.current()).cloned()else{self.gate.hide_observation();return NativeTaskOwnerState::Unavailable};
        agent.update(cx,|agent,cx|agent.webview_drive_existing_selection(&route.selected,window,cx));
        if self.attention_required(wb,window,cx){self.gate.hide_observation();return NativeTaskOwnerState::NativeReviewRequired}
        if self.available(wb,window,cx).is_none()||!route.current(){self.gate.hide_observation();return NativeTaskOwnerState::Unavailable}
        self.gate.issue(self.owner,&||route.current(),&||chat_root.as_ref().is_some_and(|root|root()),&route.selected,agent.read(cx),window,cx)
            .map(|v|NativeTaskOwnerState::Ready(v.live_with_connect_review())).unwrap_or(NativeTaskOwnerState::Unavailable)
    }
    pub(super) fn artifact_key(&self,wb:&Workbench,window:&Window,cx:&App)->Option<NativeTaskArtifactKey>{
        let agent=self.available(wb,window,cx)?;
        let route=self.route.as_ref().filter(|r|r.current())?;
        agent.read(cx).webview_artifact_key(&route.selected)
    }
    pub(super) fn prepare_artifact_scope(&self,wb:&Workbench,window:&Window,cx:&App,key:&NativeTaskArtifactKey,revision:u64)
        ->Option<litshop_research::study_runner::PreparedActiveTaskArtifactPreview>{
        let agent=self.available(wb,window,cx)?;
        let route=self.route.as_ref().filter(|r|r.current())?;
        agent.read(cx).webview_prepare_artifact_scope(&route.selected,key,revision)
    }
    /// Decode strict original bytes, not raw model text or an authority-bearing
    /// selection. No side effect. Only actual conversation Send/Stop/Close.
    pub(super) fn prepare(&self,wb:&Workbench,window:&Window,cx:&App,body:&[u8])->Option<PreparedNativeTaskAction>{
        self.available(wb,window,cx)?;
        let route=self.route.as_ref().filter(|r|r.current())?.clone();
        let intent=NativeWebviewOwnerIntent::decode(body).ok()?;
        intent.live_or_connect_review().then_some(PreparedNativeTaskAction{route,intent})
    }
    /// Only after physical native top-frame job admission. Match exact route
    /// object, Workbench, embedded entity, actor and action revision again.
    /// Domain send/stop/close remains the one existing native handler.
    pub(super) fn dispatch(&mut self,wb:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,
        action:AdmittedNativeTaskAction,chat_root:Option<Arc<dyn Fn()->bool+Send+Sync>>)->Option<NativeWebviewActionReceipt>{
        let PreparedNativeTaskAction{route,intent}=action.0;
        if !route.current()||!self.route.as_ref().is_some_and(|r|Rc::ptr_eq(r,&route)){return None}
        let agent=self.available(wb,window,cx)?;
        let lifetime=self.current.clone();
        let review_current:Rc<dyn Fn()->bool>=Rc::new(move||lifetime()&&chat_root.as_ref().is_some_and(|root|root()));
        agent.update(cx,|agent,cx|self.gate.dispatch(self.owner,&||route.current(),review_current,&route.selected,agent,intent,window,cx)).ok()
    }
}
impl Drop for NativeWebviewTaskOwner{fn drop(&mut self){self.retire();}}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn passive_refresh_preserves_only_same_actual_actor(){
        let a=NativeWebviewOwnerSelection::Task{root:"project".into(),project_id:"p".into(),generation:1,task_id:"t".into(),task_revision:1};
        let refreshed=NativeWebviewOwnerSelection::Task{root:"project".into(),project_id:"p".into(),generation:1,task_id:"t".into(),task_revision:2};
        let other=NativeWebviewOwnerSelection::Task{root:"project".into(),project_id:"p".into(),generation:2,task_id:"t".into(),task_revision:2};
        let sibling=NativeWebviewOwnerSelection::Task{root:"project".into(),project_id:"p".into(),generation:1,task_id:"u".into(),task_revision:2};
        assert!(same_actor_selection(&a,&refreshed));assert!(!same_actor_selection(&a,&other));assert!(!same_actor_selection(&a,&sibling));
        let chat=NativeWebviewOwnerSelection::Independent{catalog:"device".into(),chat_id:"chat".into(),catalog_revision:1};
        let new=NativeWebviewOwnerSelection::Independent{catalog:"other-device".into(),chat_id:"chat".into(),catalog_revision:1};
        assert!(!same_actor_selection(&chat,&new));assert!(!same_actor_selection(&chat,&a));
    }
    #[test]
    fn canonical_presentation_survives_failed_selection_without_route(){
        let mut p=TaskSelectionPresentation::default();
        assert!(!p.canonical(true)&&!p.may_refresh(true));
        p.begin();assert!(p.canonical(true)&&p.may_refresh(true));
        p.fail();assert!(p.canonical(true));assert!(!p.may_refresh(true));
        assert!(!p.canonical(false)&&!p.may_refresh(false),"lost exact owner is not canonical");
        p.begin();assert!(p.canonical(true)&&p.may_refresh(true),"fresh explicit selection can try");
        p.retire();assert!(!p.canonical(true)&&!p.may_refresh(true));
    }
    #[test]
    fn exact_workbench_stamp_rejects_same_path_reopen_and_other_window(){
        let root=Path::new("library");
        let epoch=Arc::new(());
        let stamp=WorkbenchStamp::new(root,&epoch,17);
        assert!(stamp.matches(root,&epoch,17));
        assert!(!stamp.matches(root,&Arc::new(()),17));
        assert!(!stamp.matches(root,&epoch,18));
        assert!(!stamp.matches(Path::new("other"),&epoch,17));
        drop(epoch);assert!(!stamp.matches(root,&Arc::new(()),17));
    }
    #[test]
    fn actual_transport_precondition_is_once_and_stale_route_cannot_revive(){
        let source=Rc::new(Cell::new(true));let observed=source.clone();
        let route=Rc::new(Route{selected:NativeWebviewOwnerSelection::Independent{catalog:"private".into(),chat_id:"opaque".into(),catalog_revision:1},
            local:Cell::new(true),physical:Rc::new(move||observed.get())});
        let make=||PreparedNativeTaskAction{route:route.clone(),intent:NativeWebviewOwnerIntent::decode(br#"{"version":1,"type":"nativeOwner.intent","revision":1,"operation":"stop"}"#).unwrap()};
        let dispatched=Cell::new(0);
        assert!(make().admit(||{dispatched.set(dispatched.get()+1);false}).is_none());
        assert_eq!(dispatched.get(),1);
        // A physically admitted job losing the route before UI admission
        // produces no actual effect token. It cannot revive later.
        assert!(make().admit(||{source.set(false);true}).is_none());
        source.set(true);assert!(!route.current());
        assert!(make().admit(||{dispatched.set(100);true}).is_none());assert_eq!(dispatched.get(),1);
    }
}
