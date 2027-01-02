//! Closed native menu request boundary. No platform WebView/IPC registration
//! is enabled here. The real GPUI menu and a future owner adapter share one
//! typed dispatcher; each action enters its existing dialog/operation guard.
use super::*;
use serde::{Deserialize,Serialize};
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicBool,Ordering}}};
use uuid::Uuid;

// Original private native operation IDs are retained only as parity evidence
// in the catalog test; they are NEVER accepted as an external command.
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
#[repr(u8)]
pub(crate) enum DesktopMenuAction {
    NewLiterature=0,
    ImportLiteraturePackage=1,
    ImportZotero=3,
    ExportLiteraturePackage=2,
    OpenLibraryFolder=20,
    OpenEditableText=28,
    ReopenLibrary=27,
    Find=5,
    AdvancedSearch=6,
    BatchEdit=7,
    DuplicateFinder=25,
    ShowLibrary=9,
    ToggleInspector=10,
    ToggleColumns=11,
    ToggleReaderNavigation=12,
    LibraryConfiguration=4,
    SyncAndBackup=13,
    Plugins=15,
    Citations=17,
    LiteratureSearch=18,
    ShowResearch=22,
    AgentSettings=19,
    // Sidebar-only physical native action; never part of the desktop menu catalog.
    NewIndependentChat=29,
    Settings=8,
    About=21,
}

const MAX_JS_INTEGER:u64=9_007_199_254_740_991;

#[derive(Clone)]
pub(super) struct MenuScope {
    root:PathBuf,
    epoch:Arc<()>,
    window_id:u64,
    mode:WorkbenchMode,
    can_request:bool,
    can_reopen:bool,
}
impl MenuScope {
    pub(super) fn capture(owner:&Workbench,window:&Window,cx:&App)->Self{
        Self{
            root:owner.root.clone(),epoch:owner.library_open_epoch.clone(),
            window_id:window.window_handle().window_id().as_u64(),
            mode:owner.mode,
            can_request:window.is_window_active()
                &&owner.profiles.superseded_target().is_none()
                &&owner.desktop.operation.is_none()
                &&owner.research_writes.is_empty()
                &&!owner.pending_native_review()
                &&!crate::owned_dialog::active(window,cx),
            can_reopen:owner.library.is_none()&&owner.job.is_none(),
        }
    }
    fn same_owner(&self,other:&Self)->bool{
        self.root==other.root&&Arc::ptr_eq(&self.epoch,&other.epoch)&&self.window_id==other.window_id
    }
    fn same_view(&self,other:&Self)->bool{
        self.same_owner(other)&&self.mode==other.mode&&self.can_request==other.can_request&&self.can_reopen==other.can_reopen
    }
    fn actions(&self)->Vec<DesktopMenuAction>{
        if !self.can_request{return Vec::new();}
        super::native_menu_catalog(self.can_reopen).into_iter()
            .flat_map(|(_,entries)|entries.into_iter().filter_map(|(_,action)|action))
            .collect()
    }
}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct NativeMenuCapability {
    version:u8,
    binding:String,
    revision:u64,
    actions:Vec<DesktopMenuAction>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Deserialize)]
enum MenuIntentKind{#[serde(rename="workbench.menu.intent")] Menu}
#[derive(Debug,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct NativeMenuIntent {
    version:u8,
    #[serde(rename="type")]
    kind:MenuIntentKind,
    binding:String,
    revision:u64,
    request_id:u64,
    action:DesktopMenuAction,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum NativeMenuDispatchOutcome{Rejected,HandlerReturned,HandlerFailed}
struct Presented {
    scope:MenuScope,
    revision:u64,
    actions:Vec<DesktopMenuAction>,
}

/// Host-only lifetime. One instance belongs to one already-selected physical
/// Workbench/window/library epoch. A different owner/root must retire this
/// instance and create a new one explicitly, never rebind on renderer input.
/// The binding is a random opaque presentation identifier, no filesystem path.
pub(crate) struct NativeMenuOwner {
    owner:MenuScope,
    binding:String,
    revision:u64,
    last_request:u64,
    view:Option<Presented>,
    retired:bool,
    live:Arc<AtomicBool>,
}
impl NativeMenuOwner {
    pub(crate) fn new(workbench:&Workbench,window:&Window,cx:&App)->Self{
        Self::from_scope(MenuScope::capture(workbench,window,cx))
    }
    fn from_scope(owner:MenuScope)->Self{
        Self{
            owner,binding:format!("{}{}",Uuid::new_v4().simple(),Uuid::new_v4().simple()),
            revision:0,last_request:0,view:None,retired:false,live:Arc::new(AtomicBool::new(true)),
        }
    }
    fn checked_owner(&mut self,scope:&MenuScope)->bool{
        if self.retired||!self.owner.same_owner(scope){self.retire();return false;}
        true
    }
    pub(crate) fn retire(&mut self){
        self.retired=true;self.view=None;self.live.store(false,Ordering::Release);
    }
    /// Render-time projection of request availability only. No dialog opens,
    /// filesystem operation, scheduler launch, or provider request happens.
    pub(crate) fn present(&mut self,workbench:&Workbench,window:&Window,cx:&App)->Option<NativeMenuCapability>{
        self.present_scope(MenuScope::capture(workbench,window,cx))
    }
    /// Actual canonical WebView top menu exposes only wired actions whose
    /// true target does not depend on an unrelated native table selection.
    /// Each explicit menu-open read receives a fresh one-use view.
    pub(crate) fn present_wired(&mut self,workbench:&Workbench,window:&Window,cx:&App,wired:&[DesktopMenuAction],new_chat:bool)->Option<NativeMenuCapability>{
        self.present_wired_scope_with_chat(MenuScope::capture(workbench,window,cx),wired,new_chat)
    }
    #[cfg(test)]
    fn present_wired_scope(&mut self,scope:MenuScope,wired:&[DesktopMenuAction])->Option<NativeMenuCapability>{
        self.present_wired_scope_with_chat(scope,wired,false)
    }
    fn present_wired_scope_with_chat(&mut self,scope:MenuScope,wired:&[DesktopMenuAction],new_chat:bool)->Option<NativeMenuCapability>{
        if !self.checked_owner(&scope){return None;}
        if self.revision>=MAX_JS_INTEGER{self.retire();return None;}
        self.revision+=1;
        let mut actions=scope.actions().into_iter().filter(|a|wired.contains(a)).collect::<Vec<_>>();
        if new_chat&&scope.can_request{actions.push(DesktopMenuAction::NewIndependentChat);}
        self.view=Some(Presented{scope,revision:self.revision,actions:actions.clone()});
        Some(NativeMenuCapability{version:1,binding:self.binding.clone(),revision:self.revision,actions})
    }
    fn present_scope(&mut self,scope:MenuScope)->Option<NativeMenuCapability>{
        if !self.checked_owner(&scope){return None;}
        // Keep revision stable on an unchanged owner poll. Opening a new
        // presentation after a consumed request always mints a new revision.
        if self.view.as_ref().is_none_or(|view|!view.scope.same_view(&scope)){
            if self.revision>=MAX_JS_INTEGER{self.retire();return None;}
            self.revision+=1;
            self.view=Some(Presented{actions:scope.actions(),scope,revision:self.revision});
        }
        let view=self.view.as_ref()?;
        Some(NativeMenuCapability{version:1,binding:self.binding.clone(),revision:view.revision,actions:view.actions.clone()})
    }
    fn consume(&mut self,scope:MenuScope,request:NativeMenuIntent)->Option<DesktopMenuAction>{
        if !self.checked_owner(&scope){return None;}
        let view=self.view.as_ref()?;
        if !view.scope.same_view(&scope){
            // An observed view change invalidates the old presentation even
            // when a stale request would otherwise have a valid action.
            self.view=None;return None;
        }
        if request.version!=1||request.kind!=MenuIntentKind::Menu
            ||request.binding!=self.binding||request.revision!=view.revision
            ||request.request_id<=self.last_request||request.request_id>MAX_JS_INTEGER
            ||!view.actions.contains(&request.action){return None;}
        self.last_request=request.request_id;
        self.view=None; // consume BEFORE the real handler, including errors.
        Some(request.action)
    }
    /// Prepare while the actual physical surface permit is still current.
    /// The native transport then independently admits its one-use job.
    /// Intentional HWND conceal before a native modal fences that surface
    /// permit; it does NOT fabricate a second owner action.
    pub(crate) fn prepare_wired(&mut self,workbench:&Workbench,window:&Window,cx:&App,request:NativeMenuIntent,new_chat:bool)->Option<NativeMenuAdmission>{
        if request.action==DesktopMenuAction::NewIndependentChat&&!new_chat{return None}
        let scope=MenuScope::capture(workbench,window,cx);
        let action=self.consume(scope.clone(),request)?;
        Some(NativeMenuAdmission{scope,action,live:self.live.clone()})
    }
    /// Only the physical owner adapter may call this after validating its
    /// actual message origin and window binding. Returns the existing
    /// handler's result, NOT a durable commit/operation success receipt.
    /// Rejection has no operation effect, no owner prompt and no retry.
    pub(crate) fn request(&mut self,owner:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,intent:NativeMenuIntent)->NativeMenuDispatchOutcome{
        let scope=MenuScope::capture(owner,window,cx);
        let Some(action)=self.consume(scope,intent) else{return NativeMenuDispatchOutcome::Rejected;};
        let outcome=match owner.dispatch_desktop_menu_action(action,window,cx){
            Ok(())=>NativeMenuDispatchOutcome::HandlerReturned,
            Err(error)=>{owner.report(Err(error),"");NativeMenuDispatchOutcome::HandlerFailed},
        };
        cx.notify();outcome
    }
}
impl Drop for NativeMenuOwner{fn drop(&mut self){self.retire();}}
// One local handoff only, never serialized. Physical host must admit the
// exact same current WebView job before using this token; native owner still
// checks its actual Workbench/window/library/dialog state after conceal.
pub(crate) struct NativeMenuAdmission{scope:MenuScope,action:DesktopMenuAction,live:Arc<AtomicBool>}
impl NativeMenuAdmission{
    pub(crate) fn action(&self)->DesktopMenuAction{self.action}
    /// Consumed only by the actual private sidebar owner, never the generic desktop dispatcher.
    pub(crate) fn claim_independent(self,owner:&Workbench,window:&Window,cx:&App)->bool{
        self.action==DesktopMenuAction::NewIndependentChat&&self.live.load(Ordering::Acquire)
            &&self.scope.can_request&&self.scope.same_view(&MenuScope::capture(owner,window,cx))
    }
    pub(crate) fn dispatch(self,owner:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>)->NativeMenuDispatchOutcome{
        if self.action==DesktopMenuAction::NewIndependentChat||!self.live.load(Ordering::Acquire)||!self.scope.same_view(&MenuScope::capture(owner,window,cx))||!self.scope.can_request{
            return NativeMenuDispatchOutcome::Rejected;
        }
        let outcome=match owner.dispatch_desktop_menu_action(self.action,window,cx){
            Ok(())=>NativeMenuDispatchOutcome::HandlerReturned,
            Err(error)=>{owner.report(Err(error),"");NativeMenuDispatchOutcome::HandlerFailed},
        };
        cx.notify();outcome
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn scope(window_id:u64)->MenuScope{
        MenuScope{root:PathBuf::from("fixture-library"),epoch:Arc::new(()),window_id,mode:WorkbenchMode::Library,can_request:true,can_reopen:false}
    }
    fn request(view:&NativeMenuCapability,id:u64,action:DesktopMenuAction)->NativeMenuIntent{
        NativeMenuIntent{version:1,kind:MenuIntentKind::Menu,binding:view.binding.clone(),revision:view.revision,request_id:id,action}
    }
    #[test]
    fn menu_owner_exact_scope_and_one_use_request(){
        let actual=scope(7);let mut owner=NativeMenuOwner::from_scope(actual.clone());
        let first=owner.present_scope(actual.clone()).unwrap();
        assert_eq!(first.revision,1);
        assert_eq!(owner.present_scope(actual.clone()).unwrap().revision,1);
        assert!(!first.actions.contains(&DesktopMenuAction::ReopenLibrary));
        let mut wrong=request(&first,1,DesktopMenuAction::Find);wrong.binding="2".repeat(64);
        assert!(owner.consume(actual.clone(),wrong).is_none());
        assert!(owner.consume(actual.clone(),request(&first,1,DesktopMenuAction::ReopenLibrary)).is_none());
        assert_eq!(owner.consume(actual.clone(),request(&first,1,DesktopMenuAction::Find)),Some(DesktopMenuAction::Find));
        assert!(owner.consume(actual.clone(),request(&first,1,DesktopMenuAction::Find)).is_none());
        let second=owner.present_scope(actual.clone()).unwrap();
        assert_eq!(second.revision,2);assert!(owner.consume(actual.clone(),request(&first,2,DesktopMenuAction::Find)).is_none());
        assert!(owner.consume(actual.clone(),request(&second,1,DesktopMenuAction::Find)).is_none());
        assert!(owner.consume(actual.clone(),request(&second,MAX_JS_INTEGER+1,DesktopMenuAction::Find)).is_none());
        assert_eq!(owner.consume(actual.clone(),request(&second,2,DesktopMenuAction::About)),Some(DesktopMenuAction::About));
        let _=owner.present_scope(actual.clone());owner.retire();assert!(owner.present_scope(actual).is_none());
    }
    #[test]
    fn root_epoch_window_review_mode_and_reopen_changes_refuse_stale_view(){
        let actual=scope(7);
        for changed in [
            {let mut s=actual.clone();s.window_id=8;s},
            {let mut s=actual.clone();s.root=PathBuf::from("other");s},
            {let mut s=actual.clone();s.epoch=Arc::new(());s},
        ]{
            let mut owner=NativeMenuOwner::from_scope(actual.clone());let view=owner.present_scope(actual.clone()).unwrap();
            assert!(owner.consume(changed,request(&view,1,DesktopMenuAction::Find)).is_none());
            assert!(owner.present_scope(actual.clone()).is_none()); // retired permanently
        }
        for changed in [
            {let mut s=actual.clone();s.mode=WorkbenchMode::Chat;s},
            {let mut s=actual.clone();s.can_request=false;s},
            {let mut s=actual.clone();s.can_reopen=true;s},
        ]{
            let mut owner=NativeMenuOwner::from_scope(actual.clone());let view=owner.present_scope(actual.clone()).unwrap();
            assert!(owner.consume(changed.clone(),request(&view,1,DesktopMenuAction::About)).is_none());
            let fresh=owner.present_scope(changed.clone()).unwrap();
            assert_eq!(fresh.revision,2);
            assert_eq!(fresh.actions.contains(&DesktopMenuAction::ReopenLibrary),changed.can_request&&changed.can_reopen);
            if !changed.can_request{assert!(fresh.actions.is_empty());assert!(owner.consume(changed,request(&fresh,1,DesktopMenuAction::About)).is_none());}
        }
    }
    #[test]
    fn wired_menu_only_offers_explicit_subset_and_fresh_view(){
        let actual=scope(7);let mut owner=NativeMenuOwner::from_scope(actual.clone());
        let first=owner.present_wired_scope(actual.clone(),&[DesktopMenuAction::About,DesktopMenuAction::AgentSettings]).unwrap();
        assert_eq!(first.actions,[DesktopMenuAction::AgentSettings,DesktopMenuAction::About]);
        assert!(owner.consume(actual.clone(),request(&first,1,DesktopMenuAction::ExportLiteraturePackage)).is_none());
        let second=owner.present_wired_scope(actual.clone(),&[DesktopMenuAction::About]).unwrap();
        assert!(second.revision>first.revision);
        assert!(owner.consume(actual.clone(),request(&first,1,DesktopMenuAction::About)).is_none());
        assert_eq!(owner.consume(actual,request(&second,1,DesktopMenuAction::About)),Some(DesktopMenuAction::About));
    }
    #[test]
    fn sidebar_create_is_never_ordinary_menu_and_requires_explicit_wired_projection(){
        let actual=scope(7);let mut owner=NativeMenuOwner::from_scope(actual.clone());
        assert!(!owner.present_scope(actual.clone()).unwrap().actions.contains(&DesktopMenuAction::NewIndependentChat));
        let view=owner.present_wired_scope(actual.clone(),&[DesktopMenuAction::NewIndependentChat]).unwrap();
        assert!(!view.actions.contains(&DesktopMenuAction::NewIndependentChat));
        let view=owner.present_wired_scope_with_chat(actual.clone(),&[],true).unwrap();
        assert_eq!(view.actions,[DesktopMenuAction::NewIndependentChat]);
        assert_eq!(owner.consume(actual.clone(),request(&view,1,DesktopMenuAction::NewIndependentChat)),Some(DesktopMenuAction::NewIndependentChat));
        assert!(owner.consume(actual,request(&view,1,DesktopMenuAction::NewIndependentChat)).is_none());
    }
    #[test]
    fn exact_closed_wire_is_string_enum_not_numeric_or_generic_command(){
        let actual=scope(7);let mut owner=NativeMenuOwner::from_scope(actual.clone());let view=owner.present_scope(actual).unwrap();
        let cap=serde_json::to_value(&view).unwrap();
        assert_eq!(cap["version"],1);assert_eq!(cap["binding"],view.binding);assert_eq!(cap["revision"],1);
        assert!(cap["actions"].as_array().unwrap().contains(&serde_json::json!("open-library-folder")));
        let valid=serde_json::json!({"version":1,"type":"workbench.menu.intent","binding":view.binding,"revision":1,"requestId":1,"action":"find"});
        assert!(serde_json::from_value::<NativeMenuIntent>(valid.clone()).is_ok());
        for (key,value) in [
            ("action",serde_json::json!(5)),("action",serde_json::json!("exec")),
            ("approved",serde_json::json!(true)),("path",serde_json::json!("/private")),
            ("body",serde_json::json!({})),("requestId",serde_json::json!(1.5)),
            ("type",serde_json::json!("workbench.generic.intent")),
        ]{
            let mut invalid=valid.clone();invalid[key]=value;
            assert!(serde_json::from_value::<NativeMenuIntent>(invalid).is_err());
        }
    }
}
