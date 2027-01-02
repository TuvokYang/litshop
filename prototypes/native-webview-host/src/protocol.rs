//! Pure bounded route and viewport contract. No file, daemon, network or tool I/O.
pub const ENTRY: &str = "/browser.html";
pub const SCHEME: &str = "litshop";
pub const ORIGIN: &str = "https://litshop.localhost";
pub const MAX_BODY: usize = 2 * 1024;
pub const MAX_REPLY: usize = 1024 * 1024;
pub const MAX_PENDING: usize = 8;
#[path = "asset_catalog.rs"]
mod asset_catalog;
use asset_catalog::{role_media_icon,angular_chunk_name};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ReadRoute {
    Capabilities, AgentSettings, Library, LibraryPage, LibraryTree, LibraryTreePage, LibraryCollection, LibraryCollectionPage, SealedResults, SealedResultsPage, LibrarySelect,
    Research, ResearchPage, ResearchSelect, Task, TaskDetails, Evidence, Events,
    Coordinator, CoordinatorHistory, TaskHistory, Handoffs, HandoffDetail,
    Chats, ChatsPage, ChatHistory, ClearSelection,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum RequestKind<'a> { Asset(&'a str), AssetVersion, Read(ReadRoute) }

/// Authority and scheme have already been checked by the native transport.
/// Only exact names are accepted. Never turn a URL into a filesystem path.
/// The returned asset name still needs a compiled-table exact match.
pub fn classify<'a>(method: &str, path: &'a str, query: Option<&str>,
                    preview: bool, json: bool, body_bytes: usize) -> Option<RequestKind<'a>> {
    use ReadRoute::*;
    if body_bytes > MAX_BODY { return None; }
    if let Some(route) = path.strip_prefix("/api/preview/") {
        if query.is_some() || !preview { return None; }
        let get = method == "GET" && body_bytes == 0;
        let post = method == "POST" && json && body_bytes > 0;
        return match (route, get, post) {
            ("assets-version", true, _) => Some(RequestKind::AssetVersion),
            ("capabilities", true, _) => Some(RequestKind::Read(Capabilities)),
            ("agent/settings", true, _) => Some(RequestKind::Read(AgentSettings)),
            ("library", true, _) => Some(RequestKind::Read(Library)),
            ("library/tree", true, _) => Some(RequestKind::Read(LibraryTree)),
            ("library/tree/page", _, true) => Some(RequestKind::Read(LibraryTreePage)),
            ("library/collection", _, true) => Some(RequestKind::Read(LibraryCollection)),
            ("library/collection/page", _, true) => Some(RequestKind::Read(LibraryCollectionPage)),
            ("library/results", true, _) => Some(RequestKind::Read(SealedResults)),
            ("research", true, _) => Some(RequestKind::Read(Research)),
            ("chats", true, _) => Some(RequestKind::Read(Chats)),
            ("library/page", _, true) => Some(RequestKind::Read(LibraryPage)),
            ("research/page", _, true) => Some(RequestKind::Read(ResearchPage)),
            ("library/results/page", _, true) => Some(RequestKind::Read(SealedResultsPage)),
            ("library/select", _, true) => Some(RequestKind::Read(LibrarySelect)),
            ("research/select", _, true) => Some(RequestKind::Read(ResearchSelect)),
            ("research/task", _, true) => Some(RequestKind::Read(Task)),
            ("research/task-details", _, true) => Some(RequestKind::Read(TaskDetails)),
            ("research/evidence", _, true) => Some(RequestKind::Read(Evidence)),
            ("research/events", _, true) => Some(RequestKind::Read(Events)),
            ("research/coordinator", _, true) => Some(RequestKind::Read(Coordinator)),
            ("research/coordinator-history", _, true) => Some(RequestKind::Read(CoordinatorHistory)),
            ("research/task-history", _, true) => Some(RequestKind::Read(TaskHistory)),
            ("research/handoffs", _, true) => Some(RequestKind::Read(Handoffs)),
            ("research/handoff-detail", _, true) => Some(RequestKind::Read(HandoffDetail)),
            ("chats/page", _, true) => Some(RequestKind::Read(ChatsPage)),
            ("chats/read", _, true) => Some(RequestKind::Read(ChatHistory)),
            ("clear", _, true) => Some(RequestKind::Read(ClearSelection)),
            _ => None, // notably chats/create, arbitrary daemon RPC and writes
        };
    }
    if method != "GET" || body_bytes != 0 { return None; }
    let leaf = path.strip_prefix('/')?;
    // Actual Angular manifest only. No legacy renderer filenames, even
    // before the final exact compiled-table asset lookup.
    let admitted = if leaf.starts_with("media/") {
        role_media_icon(leaf).is_some()
    } else if let Some(icon)=leaf.strip_prefix("icons/") {
        icon.strip_suffix(".svg").is_some_and(|stem|!stem.is_empty()
            &&stem.bytes().all(|b| b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-'))
    } else {
        matches!(leaf,"browser.html"|"main.js"|"styles.css")||angular_chunk_name(leaf)
    };
    if !admitted { return None; }
    if let Some(q) = query {
        let hash = q.strip_prefix("v=")?;
        if leaf!="styles.css" || hash.len() != 64 ||
            !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return None;
        }
    }
    Some(RequestKind::Asset(leaf))
}

/// Physical *client* rectangle computed from measured GPUI logical endpoints.
/// Round endpoints, rather than rounding position and size independently.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PhysicalBounds { pub x: i32, pub y: i32, pub width: u32, pub height: u32 }
pub fn measure(rect: [f64; 4], scale: f64, client: [u32; 2]) -> Option<PhysicalBounds> {
    if !scale.is_finite() || !(0.25..=8.0).contains(&scale) ||
        !rect.iter().all(|x| x.is_finite()) ||
        client.iter().any(|x| *x == 0 || *x > i32::MAX as u32) { return None; }
    let edge = |x: f64, max: u32| (x * scale).round().clamp(0.0, max as f64) as i32;
    let x = edge(rect[0], client[0]); let y = edge(rect[1], client[1]);
    let r = edge(rect[2], client[0]); let b = edge(rect[3], client[1]);
    if r <= x || b <= y { return None; }
    Some(PhysicalBounds{x,y,width:(r-x) as u32,height:(b-y) as u32})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_library_tree_routes_are_closed_and_request_scoped(){
        assert_eq!(classify("GET","/api/preview/library/tree",None,true,false,0),Some(RequestKind::Read(ReadRoute::LibraryTree)));
        for (uri,route) in [("/api/preview/library/tree/page",ReadRoute::LibraryTreePage),("/api/preview/library/collection",ReadRoute::LibraryCollection),("/api/preview/library/collection/page",ReadRoute::LibraryCollectionPage)]{
            assert_eq!(classify("POST",uri,None,true,true,2),Some(RequestKind::Read(route)));
            assert_eq!(classify("GET",uri,None,true,false,0),None);
            assert_eq!(classify("POST",uri,Some("path=/outside"),true,true,2),None);
            assert_eq!(classify("POST",uri,None,false,true,2),None);
        }
    }

    #[test]
    fn exact_read_routes_no_generic_mutation() {
        assert_eq!(classify("POST","/api/preview/library/select",None,true,true,2),
                   Some(RequestKind::Read(ReadRoute::LibrarySelect)));
        for route in ["chats/create","tools/run","research/task/../task","%63apabilities"] {
            let p = format!("/api/preview/{route}");
            assert_eq!(classify("POST",&p,None,true,true,2),None);
        }
        assert_eq!(classify("GET","/api/preview/library",None,false,false,0),None);
        assert_eq!(classify("POST","/api/preview/library/select",None,true,false,2),None);
        assert_eq!(MAX_BODY,2048);
        assert!(classify("POST","/api/preview/library/select",None,true,true,MAX_BODY).is_some());
        assert_eq!(classify("POST","/api/preview/library/select",None,true,true,MAX_BODY+1),None);
        assert_eq!(classify("GET","/api/preview/library",Some("x=1"),true,false,0),None);
    }
    #[test]
    fn agent_settings_exact_read_only_route(){
        let p="/api/preview/agent/settings";
        assert_eq!(classify("GET",p,None,true,false,0),Some(RequestKind::Read(ReadRoute::AgentSettings)));
        assert_eq!(classify("POST",p,None,true,true,2),None);
        assert_eq!(classify("GET",p,None,true,false,1),None);
        assert_eq!(classify("GET",p,Some("root=private"),true,false,0),None);
        assert_eq!(classify("GET",p,None,false,false,0),None);
        for p in ["/api/preview/agent/settings/edit","/api/preview/agent/settings/save","/api/preview/agent/settings/"]{
            assert_eq!(classify("GET",p,None,true,false,0),None);
        }
    }
    #[test]
    fn ordinary_paging_only_exact_private_read_shape(){
        for (path,route) in [("/api/preview/library/page",ReadRoute::LibraryPage),("/api/preview/research/page",ReadRoute::ResearchPage)]{
            assert_eq!(classify("POST",path,None,true,true,40),Some(RequestKind::Read(route)));
            assert_eq!(classify("GET",path,None,true,false,0),None);
            assert_eq!(classify("POST",path,None,false,true,40),None);
            assert_eq!(classify("POST",path,None,true,false,40),None);
            assert_eq!(classify("POST",path,Some("x=1"),true,true,40),None);
            assert_eq!(classify("POST",path,None,true,true,0),None);
            assert_eq!(classify("POST",path,None,true,true,MAX_BODY+1),None);
        }
    }
    #[test]
    fn reject_path_aliases_and_queries() {
        for path in ["/../secret", "/icons/../browser.js", "/icons/%2e%2e", "/file:///C:/x", "//browser.html"] {
            assert_eq!(classify("GET",path,None,false,false,0),None);
        }
        assert_eq!(classify("GET","/styles.css",Some(&format!("v={}","a".repeat(64))),false,false,0),
                   Some(RequestKind::Asset("styles.css")));
        for path in ["/browser.css","/browser.js","/research-view.js","/quick-assistant-history-index.js","/legacy-test/quick-assistant-view.js","/chunk-lowerabc.js","/icons/a.js","/icons/a/b.svg"] {
            assert_eq!(classify("GET",path,None,false,false,0),None,"{path}");
        }
        for path in ["/browser.html","/main.js","/chunk-AB0D1234.js","/styles.css","/icons/agent-writer.svg"] {
            assert_eq!(classify("GET",path,None,false,false,0),Some(RequestKind::Asset(&path[1..])),"{path}");
        }
    }
    #[test]
    fn angular_media_paths_are_exact_role_aliases_only() {
        for &(name, _) in asset_catalog::ROLE_MEDIA {
            let path=format!("/{name}");
            assert_eq!(classify("GET",&path,None,false,false,0),Some(RequestKind::Asset(name)));
            for (method,query,body) in [("POST",None,0),("GET",Some("v=x"),0),("GET",None,1)] {
                assert_eq!(classify(method,&path,query,false,false,body),None);
            }
        }
        for path in ["/media/agent.svg","/media/agent-executor.js","/media/agent-planner.svg",
            "/media/AGENT-WRITER.svg","/media/agent-writer.svg/extra","/media/../icons/agent-writer.svg",
            "/media/%61gent-executor.svg","//media/agent-writer.svg","/media//agent-writer.svg",
            "/media/nested/agent-writer.svg","/media/agent-writer.svg%00","/media/agent-writer.svg\\"] {
            assert_eq!(classify("GET",path,None,false,false,0),None,"{path}");
        }
    }
    #[test]
    fn physical_bounds_one_scaling_and_clipping() {
        for scale in [1.0,1.25,1.5] {
            let client = [(1280.0*scale) as u32,(850.0*scale) as u32];
            let b = measure([297.,34.,1280.,826.],scale,client).unwrap();
            assert_eq!(b.x,(297.0*scale).round() as i32);
            assert_eq!(b.width+b.x as u32,client[0]);
        }
        assert_eq!(measure([-20.,0.,999.,80.],1.0,[100,80]).unwrap().width,100);
        assert!(measure([1.,1.,1.,8.],1.,[100,100]).is_none());
        assert!(measure([0.,0.,100.,100.],f64::NAN,[100,100]).is_none());
    }
}

// Native window lifetime state is separate from the read/scope epoch. A close
// intercepted while an actual platform call can reenter is a user close
// request, never a permission to destroy a borrowed owner or skip its veto.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum OwnerPhase { Idle, Creating, Attached, NativeCall, DroppingChild, Destroyed }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct OwnerLifecycle { phase:OwnerPhase, deferred_close:bool, replay_posted:bool, forwarding_close:bool }
impl Default for OwnerLifecycle {
    fn default()->Self {Self{phase:OwnerPhase::Idle,deferred_close:false,replay_posted:false,forwarding_close:false}}
}
impl OwnerLifecycle {
    pub(crate) fn start_creation(&mut self)->bool {
        if self.phase!=OwnerPhase::Idle || self.deferred_close||self.replay_posted||self.forwarding_close{return false}
        self.phase=OwnerPhase::Creating;true
    }
    pub(crate) fn creation_publishable(&self)->bool{self.phase==OwnerPhase::Creating&&!self.deferred_close&&!self.replay_posted&&!self.forwarding_close}
    pub(crate) fn finish_creation(&mut self,made_child:bool)->bool {
        if self.phase!=OwnerPhase::Creating{return false}
        let publish=made_child&&self.creation_publishable();
        self.phase=if publish{OwnerPhase::Attached}else{OwnerPhase::Idle};
        publish
    }
    pub(crate) fn enter_native_call(&mut self)->bool {
        if self.phase!=OwnerPhase::Attached || self.deferred_close||self.replay_posted||self.forwarding_close{return false}
        self.phase=OwnerPhase::NativeCall;true
    }
    pub(crate) fn enter_native_cleanup(&mut self)->bool {
        if self.phase!=OwnerPhase::Attached{return false}
        self.phase=OwnerPhase::NativeCall;true
    }
    pub(crate) fn leave_native_call(&mut self){
        if self.phase==OwnerPhase::NativeCall{self.phase=OwnerPhase::Attached;}
    }
    pub(crate) fn begin_drop_child(&mut self){
        if matches!(self.phase,OwnerPhase::Attached|OwnerPhase::Idle){self.phase=OwnerPhase::DroppingChild;}
    }
    pub(crate) fn finish_drop_child(&mut self){
        if self.phase==OwnerPhase::DroppingChild{self.phase=OwnerPhase::Idle;}
    }
    /// Native subclass only: defer a real close during the protected call.
    /// Return false to let the ordinary owning window close handler decide.
    pub(crate) fn intercept_close(&mut self)->bool {
        if matches!(self.phase,OwnerPhase::Creating|OwnerPhase::NativeCall|OwnerPhase::DroppingChild) || self.deferred_close || self.forwarding_close {
            self.deferred_close=true;self.replay_posted=false;true
        }else{false}
    }
    pub(crate) fn deferred_ready(&self)->bool{
        self.deferred_close&&!self.replay_posted&&!self.forwarding_close&&matches!(self.phase,OwnerPhase::Idle|OwnerPhase::Attached)
    }
    /// Clear only after native PostMessage succeeds on the exact original
    /// HWND. Failed post keeps the close request for explicit retry.
    pub(crate) fn confirm_close_post(&mut self){
        if self.deferred_ready(){self.deferred_close=false;self.replay_posted=true;}
    }
    pub(crate) fn replay_posted(&self)->bool{self.replay_posted}
    pub(crate) fn close_dispatch_pending(&self)->bool{self.replay_posted||self.forwarding_close}
    pub(crate) fn platform_busy(&self)->bool{matches!(self.phase,OwnerPhase::Creating|OwnerPhase::NativeCall|OwnerPhase::DroppingChild)}
    pub(crate) fn begin_forward_close(&mut self){self.replay_posted=false;self.forwarding_close=true;}
    pub(crate) fn finish_forward_close(&mut self){self.forwarding_close=false;}
    pub(crate) fn allow_reads(&self)->bool{
        matches!(self.phase,OwnerPhase::Attached|OwnerPhase::NativeCall)&&!self.deferred_close&&!self.replay_posted&&!self.forwarding_close
    }
    pub(crate) fn may_remove(&self)->bool{
        matches!(self.phase,OwnerPhase::Idle|OwnerPhase::Destroyed)&&!self.deferred_close&&!self.replay_posted&&!self.forwarding_close
    }
    pub(crate) fn destroy(&mut self){self.phase=OwnerPhase::Destroyed; self.deferred_close=false;self.replay_posted=false;self.forwarding_close=false;}
}
#[cfg(test)]
mod owner_lifecycle_tests {
    use super::*;
    #[test]
    fn close_during_creation_prevents_publish_and_replays_once(){
        let mut o=OwnerLifecycle::default();
        assert!(o.start_creation()); assert!(!o.start_creation()); assert!(!o.may_remove());
        assert!(o.intercept_close()); assert!(o.intercept_close());
        assert!(!o.finish_creation(true)); assert!(!o.allow_reads()); assert!(o.deferred_ready());
        // Failed post does not consume the intent or permit direct removal.
        assert!(o.deferred_ready()); assert!(!o.may_remove()); assert!(!o.start_creation());
        o.confirm_close_post(); assert!(!o.deferred_ready()); assert!(!o.may_remove());
        // Posted close enters ordinary owner veto; it must not auto-destroy.
        assert!(!o.intercept_close());o.begin_forward_close();assert!(!o.may_remove());o.finish_forward_close();
        assert!(o.may_remove());assert!(o.start_creation()); assert!(o.finish_creation(true));
    }
    #[test]
    fn native_update_and_child_drop_defer_but_never_grant_or_destroy(){
        let mut o=OwnerLifecycle::default(); assert!(o.start_creation()); assert!(o.finish_creation(true));
        assert!(o.enter_native_call()); assert!(o.intercept_close()); assert!(!o.allow_reads());
        o.leave_native_call(); assert!(o.deferred_ready()); assert!(!o.may_remove());
        o.confirm_close_post();assert!(!o.allow_reads()); assert!(!o.intercept_close());
        o.begin_forward_close();assert!(!o.allow_reads());o.finish_forward_close();assert!(o.allow_reads());
        o.begin_drop_child(); assert!(o.intercept_close()); assert!(!o.may_remove());
        o.finish_drop_child(); assert!(o.deferred_ready()); o.confirm_close_post(); assert!(!o.may_remove());
        o.begin_forward_close();o.finish_forward_close();assert!(o.may_remove());
    }
    #[test]
    fn native_destroy_permanently_invalidates_old_owner_and_pending_close(){
        let mut o=OwnerLifecycle::default(); assert!(o.start_creation()); assert!(o.intercept_close());
        o.destroy(); assert!(!o.finish_creation(true)); assert!(!o.deferred_ready());
        assert!(!o.start_creation()); assert!(!o.enter_native_call()); assert!(!o.allow_reads());
    }
    #[test]
    fn failed_creation_can_retry_only_same_live_clean_owner(){
        let mut o=OwnerLifecycle::default(); assert!(o.start_creation());
        assert!(!o.finish_creation(false)); assert!(o.may_remove());
        assert!(o.start_creation()); assert!(o.finish_creation(true));
        assert!(!o.start_creation()); assert!(!o.may_remove()); assert!(!o.intercept_close());
    }
}

mod native_menu;
pub use native_menu::{NativeMenuAction,NativeMenuCapability,NativeMenuIntent,NativeMenuOutcome,NativeMenuRequest,parse_native_menu_request,MAX_MENU_BODY};
pub(crate) use native_menu::MenuProjectionGate;

mod native_notify;
pub use native_notify::{NativeNotifyCommand,NativeNotifyIntent,NativeNotifyRequest,parse_native_notify_request,MAX_NOTIFY_BODY,MAX_NOTIFY_REPLY};
pub(crate) use native_notify::{NotifyReceipt,NotifyProjectionGate,decimal as notify_decimal};

mod native_reader;
pub use native_reader::{NativeReaderIntent,parse_native_reader_intent,MAX_READER_BODY};
pub(crate) use native_reader::{ReaderProjection,ReaderProjectionGate};

mod native_task;
pub use native_task::{NativeTaskSelection,NativeTaskOperation,NativeTaskRequest,parse_task_selection,parse_native_task_request,MAX_TASK_TEXT,MAX_TASK_WIRE};
pub(crate) use native_task::{TaskProjection,TaskProjectionGate,TaskDisplay,TaskDisplayContext,TaskDisplayCapabilities,TaskCapabilityDirectory,TaskCapabilityRow,TaskConfiguration,TaskConfigGroup,TaskConfigChoice,valid_task_offer_id};

mod native_settings;
pub use native_settings::{classify_settings_asset,parse_settings_request,valid_settings_binding,SettingsCommand,SettingsDefaultsResult,SettingsGlobalBuiltinResult,SettingsGlobalRulesResult,SettingsRequest,SettingsReview,MAX_SETTINGS_REQUEST,MAX_SETTINGS_SNAPSHOT,SETTINGS_ENTRY};
pub(crate) use native_settings::{owner_rule_revision as settings_owner_rule_revision,owner_rule_rows as settings_owner_rule_rows,SettingsGate,SettingsProjection,SettingsProfile,SettingsCapabilities,builtin_id as settings_builtin_id,role as settings_role};

mod native_artifact;
pub use native_artifact::{ArtifactIntent,ArtifactOperation,parse_artifact_intent,MAX_ARTIFACT_REQUEST,ArtifactPublicationOutcome,ArtifactPublicationAttempt,PendingArtifactPublication};
pub(crate) use native_artifact::{ArtifactProjection,ArtifactChoice,ArtifactGate};
pub(crate) use native_reader::canonical_uuid;

mod native_reader_assistant;
pub use native_reader_assistant::{classify_reader_assistant_asset,parse_reader_assistant_request,valid_reader_assistant_scope,ReaderAssistantRequest,READER_ASSISTANT_ENTRY,MAX_READER_ASSISTANT_REQUEST,MAX_READER_ASSISTANT_SNAPSHOT};

mod native_archived_task;
pub use native_archived_task::{ArchivedTaskCommand,ArchivedTaskRequest,parse_archived_task_request,classify_archived_task_asset,valid_archived_task_view,ARCHIVED_TASK_ENTRY,MAX_ARCHIVED_TASK_REQUEST,MAX_ARCHIVED_TASK_SNAPSHOT};

mod native_add_agent;
pub use native_add_agent::{classify_add_agent_asset,parse_add_agent_request,valid_add_agent_scope,AddAgentRequest,ADD_AGENT_ENTRY,MAX_ADD_AGENT_REQUEST,MAX_ADD_AGENT_SNAPSHOT};
