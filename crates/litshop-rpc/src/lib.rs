//! Bounded application Protobuf RPC, separate from ACP JSON-RPC and Dline.
//! v1 local application daemon and reverse Host PDF capability query.
//! Explicit startup metadata writer; default read-only. No listener, Agent
//! execution or unrestricted Host actions.
pub mod client;
pub mod native_read;
pub mod native_webview_library;
mod native_library_inspector;
pub mod native_webview_research;
pub mod native_webview_chat;
pub mod native_webview_read;
mod framing;
mod agent_settings_owner;
pub mod native_agent_settings_view;
mod inbound_mcp_owner;
mod synthetic_agent_runtime;
mod synthetic_acp_peer;
#[doc(hidden)] pub use synthetic_agent_runtime::serve_synthetic_agent_fixture;
#[doc(hidden)] pub use synthetic_acp_peer::{run_synthetic_acp_peer,run_synthetic_acp_auth_peer};
mod mutation;
mod progress;
mod evidence_wire;
mod result_wire;
mod research_archive_owner;
mod independent_chat_owner;
mod quick_assistant_history;
mod independent_agent_runtime;
mod independent_turn_projection;
pub mod independent_agent_owner_runtime;
mod native_independent_agent;
mod native_research_owner;
mod native_graph_control;
mod native_resident_verification;
mod native_resident_original;
mod native_task_replacement;
mod owner_rules_read;
#[doc(hidden)] pub use independent_agent_runtime::serve_independent_agent_fixture;
mod roots;
mod server;
pub use framing::{read_frame, write_frame};
pub use server::{serve, ReadScope};
pub mod proto {
    include!(concat!(env!("OUT_DIR"), "/litshop.application.v1.rs"));
}
pub use proto::*;
pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 512 * 1024;
pub const MAX_PAGE: u32 = 64;
pub const MAX_DESKTOP_CELL_BATCH: u32 = 100;
pub const MAX_SAFE_ID: u64 = 9_007_199_254_740_991;
impl RpcError {
    pub(crate) fn new(code: i32, message: &str) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RPC {}: {}", self.code, self.message)
    }
}
impl std::error::Error for RpcError {}
/// Active host (GPUI or VS Code). Capability probe is non-mutating and must
/// return promptly; do not launch external commands during initialization.
pub trait HostBridge: Send + 'static {
    fn capabilities(&self) -> HostCapabilities;
    fn preview_capability(&mut self, kind: DocumentKind) -> PreviewAvailability;
    /// Called only on the exact owner-selected role change, after daemon
    /// startup and request binding. Native host must show an explicit review.
    fn review_agent_settings_role(&mut self, _review: &ReviewAgentSettingsRole) -> bool { false }
    /// Native only: display the exact launch review, or bind an existing direct
    /// owner send/stop/close gesture to this exact review. Never default approve
    /// or delegate to a WebView, model, HTTP client or raw capability flag.
    fn review_native_independent_action(&mut self,_review:&ReviewNativeIndependentAgentAction)->bool{false}
    /// Deliberate provider-advertised agent auth choice. Return a displayed
    /// ephemeral choice ID, never credentials. Default deny.
    fn review_native_independent_auth(&mut self,_review:&ReviewNativeIndependentAgentAuth)->Option<String>{None}
    /// Explicit exact native Research owner gesture; default deny.
    fn review_native_research_action(&mut self,_review:&ReviewNativeResearchAction)->bool{false}
    /// Separate exact native graph owner consent; not a provider/task grant.
    fn review_native_graph_action(&mut self,_review:&ReviewNativeGraphAction)->bool{false}
    /// Explicit owner consent for resident launch, source disclosure and claim; default deny.
    fn review_native_resident_action(&mut self,_review:&ReviewNativeResidentAction)->bool{false}
    /// Native owner-only archive/new-task review. Default deny.
    fn review_native_task_replacement(&mut self,_review:&ReviewNativeTaskReplacement)->bool{false}
}
pub struct NoHost;
impl HostBridge for NoHost {
    fn capabilities(&self) -> HostCapabilities {
        HostCapabilities::default()
    }
    fn preview_capability(&mut self, _: DocumentKind) -> PreviewAvailability {
        PreviewAvailability::Unsupported
    }
}
/// Workspace capability boundary, deliberately not enabled in v1.
pub trait WorkspaceBridge {
    fn binding(&self) -> Option<WorkspaceBinding>;
}
