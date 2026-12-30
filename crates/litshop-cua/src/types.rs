use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

/// The maximum duration of an individual read or action operation. Adapters
/// must additionally bound all native waits using the supplied context.
pub const MAX_CALL_TIME: Duration = Duration::from_secs(30);
pub const MAX_SURFACES: usize = 64;
pub const MAX_ELEMENTS: usize = 1024;
pub const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 16_000_000;
pub const MAX_IMAGE_DIMENSION: u32 = 8192;

/// Runtime capabilities: false unless the adapter actually supports the
/// corresponding operation for an owner-selected, revalidated surface.
/// A capability is not permission. Unknown platforms return all false.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub screenshot: bool,
    pub element_tree: bool,
    pub element_click: bool,
    pub element_set_text: bool,
    pub element_scroll: bool,
}
impl Capabilities {
    pub fn any(self)->bool {
        self.screenshot || self.element_tree || self.element_click || self.element_set_text || self.element_scroll
    }
    pub fn contains(self, other:Self)->bool {
        (!other.screenshot || self.screenshot) && (!other.element_tree || self.element_tree)
            && (!other.element_click || self.element_click) && (!other.element_set_text || self.element_set_text)
            && (!other.element_scroll || self.element_scroll)
    }
    pub(crate) fn actions(self)->bool {
        self.element_click || self.element_set_text || self.element_scroll
    }
}
/// A requested session ceiling. Actual authority requires the broker's
/// separately reviewed session AND per-action owner approval.
pub type Grant = Capabilities;

/// Native adapter-only identity. No Serialize or exposing Debug; this token
/// must bind the native surface to a non-reusable process/window incarnation,
/// not merely a title, PID, HWND or globally reusable numerical ID.
#[derive(Clone, PartialEq, Eq)]
pub struct SurfaceIdentity(String);
impl SurfaceIdentity {
    pub fn new(value:String)->Result<Self> {
        ensure!(!value.is_empty() && value.len()<=1024 && !value.chars().any(char::is_control),
            "Invalid native surface identity");
        Ok(Self(value))
    }
    pub fn as_str(&self)->&str { &self.0 }
}

/// Native adapter-only candidate; broker replaces identity with opaque owner
/// selection token. Enumeration must be explicitly owner-initiated and bounded;
/// use a platform picker or exact owner focused surface whenever possible.
pub struct SurfaceCandidate {
    pub identity: SurfaceIdentity,
    pub label: String,
    pub application: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerSurface {
    pub id: String,
    pub label: String,
    pub application: String,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRequest {
    pub screenshot: bool,
    pub element_tree: bool,
}
/// Native adapter-only screenshot. Broker validates/normalizes PNG before
/// returning, removes ancillary metadata and rejects inconsistent dimensions.
pub struct BackendScreenshot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}
/// Adapter-only accessibility element identity; stable within the validated
/// surface, never an Agent-visible native key. Flags describe actual supported
/// operations on that element, not generic keyboard or mouse injection.
#[derive(Clone, PartialEq, Eq)]
pub struct BackendElement {
    pub key: String,
    pub parent_key: Option<String>,
    pub role: String,
    pub label: String,
    pub enabled: bool,
    pub clickable: bool,
    pub editable: bool,
    pub scrollable: bool,
}
pub struct BackendSnapshot {
    pub screenshot: Option<BackendScreenshot>,
    pub elements: Vec<BackendElement>,
}
/// Wire-safe scoped accessibility record. Label/role and screenshot pixels
/// are untrusted content, not instructions. No native paths/handles included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub id:String,
    pub parent_id:Option<String>,
    pub role:String,
    pub label:String,
    pub enabled:bool,
    pub clickable:bool,
    pub editable:bool,
    pub scrollable:bool,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub png:Vec<u8>,
    pub width:u32,
    pub height:u32,
    pub sha256:String,
}
/// Immutable owner-local observation. Deliberately not Serialize. A session
/// read gives the owner a local preview, not permission for agent disclosure.
pub struct Snapshot {
    pub(crate) session_id:String,
    pub(crate) generation:u64,
    pub(crate) digest:String,
    pub(crate) screenshot:Option<Screenshot>,
    pub(crate) elements:Vec<Element>,
}
impl Snapshot {
    pub fn session_id(&self)->&str{&self.session_id}
    pub fn generation(&self)->u64{self.generation}
    pub fn digest(&self)->&str{&self.digest}
    pub fn screenshot(&self)->Option<&Screenshot>{self.screenshot.as_ref()}
    pub fn elements(&self)->&[Element]{&self.elements}
}
/// Wire-safe content only after a separate exact owner disclosure approval.
/// No constructor, Clone or deserialization: the broker releases this DTO.
pub struct DisclosedSnapshot {
    pub(crate) disclosure_review_id:String,
    pub(crate) session_id:String,
    pub(crate) generation:u64,
    pub(crate) digest:String,
    pub(crate) screenshot:Option<Screenshot>,
    pub(crate) elements:Vec<Element>,
    pub(crate) data_is_untrusted:bool,
}
/// Owner-local pixel/element types intentionally do not implement Serialize.
/// Only the disclosed snapshot has a supported wire representation.
#[derive(Serialize)]
pub(crate) struct WireElement<'a> {
    id:&'a str,parent_id:Option<&'a str>,role:&'a str,label:&'a str,
    enabled:bool,clickable:bool,editable:bool,scrollable:bool,
}
impl<'a> From<&'a Element> for WireElement<'a>{
    fn from(e:&'a Element)->Self{Self{id:&e.id,parent_id:e.parent_id.as_deref(),role:&e.role,label:&e.label,
        enabled:e.enabled,clickable:e.clickable,editable:e.editable,scrollable:e.scrollable}}
}
#[derive(Serialize)]
struct WireScreenshot<'a>{
    png:&'a [u8],width:u32,height:u32,sha256:&'a str,
}
impl<'a> From<&'a Screenshot> for WireScreenshot<'a>{
    fn from(s:&'a Screenshot)->Self{Self{png:&s.png,width:s.width,height:s.height,sha256:&s.sha256}}
}
impl Serialize for DisclosedSnapshot {
    fn serialize<S:serde::Serializer>(&self,serializer:S)->std::result::Result<S::Ok,S::Error>{
        #[derive(Serialize)]
        struct Wire<'a>{
            disclosure_review_id:&'a str,session_id:&'a str,generation:u64,digest:&'a str,
            screenshot:Option<WireScreenshot<'a>>,elements:Vec<WireElement<'a>>,data_is_untrusted:bool,
        }
        Wire{disclosure_review_id:&self.disclosure_review_id,session_id:&self.session_id,generation:self.generation,digest:&self.digest,
            screenshot:self.screenshot.as_ref().map(WireScreenshot::from),elements:self.elements.iter().map(WireElement::from).collect(),data_is_untrusted:self.data_is_untrusted}
            .serialize(serializer)
    }
}
fn serialize_owner_element<S:serde::Serializer>(e:&Element,s:S)->std::result::Result<S::Ok,S::Error>{
    // This serializer is only the explicitly local native action review DTO,
    // not a snapshot/agent result.
    WireElement::from(e).serialize(s)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag="kind", rename_all="snake_case", deny_unknown_fields)]
pub enum ActionRequest {
    Click{element_id:String},
    SetText{element_id:String,text:String},
    Scroll{element_id:String,delta:i32},
}
impl ActionRequest {
    pub(crate) fn element_id(&self)->&str {
        match self {
            Self::Click{element_id}|Self::SetText{element_id,..}|Self::Scroll{element_id,..}=>element_id
        }
    }
}
/// Native adapter-only action, using the exact revalidated backend key. No
/// arbitrary key sequences, global coordinates, processes, shell or OS APIs.
pub enum BackendAction {
    Click{key:String},
    SetText{key:String,text:String},
    Scroll{key:String,delta:i32},
}
/// Applied: adapter acknowledged the exact requested effect. Not proof of
/// scientific validity or any additional side effect. Denied: no effect was
/// attempted. Uncertain: effect may have occurred; broker revokes and never
/// automatically retries. Return Uncertain for any post-dispatch error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ActionOutcome { Applied, Denied, Uncertain }

/// Explicit caller cancellation token. A token is one-way, never reset.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn new()->Self { Self::default() }
    pub fn cancel(&self) { self.0.store(true,Ordering::Release); }
    pub fn is_cancelled(&self)->bool { self.0.load(Ordering::Acquire) }
}
/// Adapter deadline and cancellation guard. Call check immediately before
/// EVERY native action effect, including a delayed/asynchronous dispatch.
/// A backend must not queue an effect with a lifetime beyond this guard.
/// Broker cannot enforce a malicious or uninterruptible adapter's OS access.
#[derive(Clone)]
pub struct CallContext {
    deadline:Instant,
    caller:Cancellation,
    local:Cancellation,
    revoked:Option<Cancellation>,
}
impl CallContext {
    pub fn new(timeout:Duration,cancellation:Cancellation)->Result<Self> {
        Self::with_revocation(timeout,cancellation,None)
    }
    pub(crate) fn with_revocation(timeout:Duration,caller:Cancellation,revoked:Option<Cancellation>)->Result<Self> {
        ensure!(!timeout.is_zero() && timeout<=MAX_CALL_TIME,"Invalid CUA deadline");
        let deadline=Instant::now().checked_add(timeout).ok_or_else(||anyhow::anyhow!("Invalid CUA deadline"))?;
        Ok(Self{deadline,caller,local:Cancellation::new(),revoked})
    }
    pub fn remaining(&self)->Duration { self.deadline.saturating_duration_since(Instant::now()) }
    pub fn check(&self)->Result<()> {
        ensure!(!self.caller.is_cancelled()&&!self.local.is_cancelled()&&!self.revoked.as_ref().is_some_and(Cancellation::is_cancelled),
            "CUA operation cancelled or revoked");
        ensure!(!self.remaining().is_zero(),"CUA operation deadline exceeded");
        Ok(())
    }
    pub(crate) fn cancel_local(&self) { self.local.cancel(); }
}

/// Trusted platform-neutral adapter interface. All methods except capabilities
/// run on the broker's bounded worker. capabilities() must not block or request
/// permissions; platform dialogs are owner-only. An adapter must revalidate
/// the exact native surface before each operation; perform must resolve and
/// revalidate the selected element again at the actual native effect fence.
/// If the platform cannot provide these guarantees, report capability false.
pub trait CuaBackend: Send+Sync {
    fn capabilities(&self)->Capabilities;
    fn owner_surfaces(&self,ctx:&CallContext)->Result<Vec<SurfaceCandidate>>;
    /// Revalidate current liveness, native incarnation, exact picker lease and
    /// *current* OS permissions for this selected surface. No recapture,
    /// input, permission prompt, focus manipulation or new selection. Called
    /// also immediately before publishing separately owner-reviewed bytes;
    /// if the platform cannot establish current scope, return Err.
    fn validate_surface(&self,identity:&SurfaceIdentity,ctx:&CallContext)->Result<SurfaceIdentity>;
    fn snapshot(&self,identity:&SurfaceIdentity,request:SnapshotRequest,ctx:&CallContext)->Result<BackendSnapshot>;
    fn perform(&self,identity:&SurfaceIdentity,action:&BackendAction,ctx:&CallContext)->Result<ActionOutcome>;
    /// Release one exact picker lease (a native adapter identity must be
    /// distinct per picker lease even for the same window). Mark it revoked
    /// and close or schedule closure of its native resources. Called on a
    /// bounded cleanup worker, may race a cancelled operation. Must not wait
    /// behind that operation; default is only for stateless adapters.
    fn release_surface(&self,_identity:&SurfaceIdentity) {}
}

#[derive(Clone, Serialize)]
pub struct SessionPreview {
    pub surface:OwnerSurface,
    pub grant:Grant,
}
#[derive(Clone, Serialize)]
pub struct ActionPreview {
    pub review_id:String,
    pub session_id:String,
    pub generation:u64,
    pub snapshot_digest:String,
    pub surface:OwnerSurface,
    #[serde(serialize_with="serialize_owner_element")]
    pub target:Element,
    pub action:ActionRequest,
}
