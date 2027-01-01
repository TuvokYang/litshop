//! Durable owner-operated study projects. A project has its own protected control
//! directory and a separate workspace. This is a storage API, **not** permission
//! to expose project paths, mutate the library, or grant an Agent filesystem access.
//! Callers resolve/verify literature snapshots with the sole Core authority before
//! presenting them for owner approval; this store never queries the library.
use anyhow::{bail, ensure, Context, Result};
use litshop_core::UnitManifest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;
#[path="study_role_routing.rs"] mod role_routing;
pub use role_routing::StudyRoleRouting;

const STATE_FILE: &str = "study.json";
const LOCK_FILE: &str = ".study.lock";
const WORKSPACE_DIR: &str = "workspace";
#[path = "study_workspace_selection.rs"]
mod workspace_selection;
#[path="study_relocation.rs"] mod relocation;
pub use relocation::{StudyRelocation, StudyRelocationReceipt, StudyRelocationTicket, RelocationState};
const SCHEMA: u32 = 1;
pub const MAX_PROJECT_STATE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PROJECT_REFERENCES: usize = 4096;
pub const MAX_REFERENCE_VERSIONS: usize = 16384;
const MAX_DISCOVERY_ENTRIES: usize = 16384;
const LOCK_WAIT: Duration = Duration::from_millis(750);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiteratureSnapshot {
    pub unit_id: String,
    pub revision: u64,
    pub title: String,
    pub doi: Option<String>,
    pub url: Option<String>,
    pub creators: Vec<String>,
    pub date: Option<String>,
    pub publication: Option<String>,
    pub item_type: Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub result_seal_sha256: Option<String>,
}

impl LiteratureSnapshot {
    /// The manifest must already have been loaded by the caller's authorized
    /// Core read path. Constructing this DTO does not confer read or write authority.
    pub fn from_manifest(manifest: &UnitManifest) -> Result<Self> {
        ensure!(!manifest.deleted, "cannot link a deleted literature unit");
        let m = &manifest.metadata;
        let snapshot = Self {
            unit_id: manifest.id.clone(),
            revision: manifest.revision,
            title: manifest.title.clone(),
            doi: m.doi.clone(),
            url: m.url.clone(),
            creators: m.creators.clone(),
            date: m.date.clone(),
            publication: m.publication.clone(),
            item_type: m.item_type.clone(),
            result_seal_sha256: if m.item_type.as_deref()==Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE){
                crate::research_result::ResearchResultManifest::from_unit(manifest)?;
                Some(m.extra.get(litshop_core::RESEARCH_RESULT_DIGEST_KEY).context("result seal missing")?.clone())
            }else{None},
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    /// Older reference history did not retain a result seal. This comparison
    /// accepts that missing legacy field only; a recorded seal must match.
    pub fn matches_retained(&self,actual:&Self)->bool{
        if self.result_seal_sha256.is_some(){return self==actual;}
        let mut legacy=actual.clone();legacy.result_seal_sha256=None;self==&legacy
    }

    /// Strict bounded DTO validation. DOI/URL are data for later reviewed
    /// search or replacement, not instructions to fetch or launch anything.
    pub fn validate(&self) -> Result<()> {
        check_uuid(&self.unit_id)?;
        ensure!(self.revision > 0, "invalid literature revision");
        if let Some(seal)=&self.result_seal_sha256 {
            ensure!(self.item_type.as_deref()==Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE)&&seal.len()==64&&seal.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),"invalid retained result seal");
        }
        text(&self.title, 8192, false, false)?;
        if let Some(doi) = &self.doi {
            text(doi, 2048, false, false)?;
            // Existing imported DOIs can carry a resolver prefix. Validate
            // syntax without rewriting or dropping the original bibliographic value.
            let lower = doi.to_ascii_lowercase();
            let body = [
                "https://doi.org/",
                "http://doi.org/",
                "https://dx.doi.org/",
                "http://dx.doi.org/",
                "doi:",
            ]
            .iter()
            .find_map(|p| lower.strip_prefix(p))
            .unwrap_or(&lower);
            let (registrant, suffix) = body.split_once('/').context("invalid DOI")?;
            let digits = registrant
                .strip_prefix("10.")
                .context("invalid DOI registrant")?;
            ensure!(
                (4..=9).contains(&digits.len())
                    && digits.bytes().all(|b| b.is_ascii_digit())
                    && !suffix.is_empty()
                    && !suffix.chars().any(char::is_whitespace),
                "invalid DOI"
            );
        }
        if let Some(url) = &self.url {
            text(url, 8192, false, false)?;
            ensure!(
                !url.chars().any(char::is_whitespace) && !url.contains('\\'),
                "invalid literature URL"
            );
            let (scheme, rest) = url
                .split_once("://")
                .context("invalid literature URL scheme")?;
            ensure!(
                scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"),
                "unsupported literature URL scheme"
            );
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            ensure!(
                !authority.is_empty()
                    && !authority.contains('@')
                    && !url.chars().any(|c| matches!(c, '<' | '>' | '"' | '\'')),
                "invalid literature URL authority"
            );
            validate_authority(authority)?;
        }
        ensure!(self.creators.len() <= 256, "too many literature creators");
        for creator in &self.creators {
            text(creator, 1024, false, false)?;
        }
        optional_text(&self.date, 256)?;
        optional_text(&self.publication, 8192)?;
        optional_text(&self.item_type, 256)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceStatus {
    Attached,
    Missing,
    Detached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceEvent {
    Link,
    Refresh,
    Replace,
    MarkMissing,
    Detach,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceVersion {
    /// Project generation at which this event was atomically committed.
    pub generation: u64,
    pub status: ReferenceStatus,
    pub event: ReferenceEvent,
    pub literature: LiteratureSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyReference {
    pub id: String,
    pub history: Vec<ReferenceVersion>,
}

impl StudyReference {
    /// Validated store snapshots always have a current version. Returning Option
    /// also avoids panic for DTOs constructed by a caller.
    pub fn current(&self) -> Option<&ReferenceVersion> {
        self.history.last()
    }
}

/// A named study Agent declaration selects a device-local profile by stable
/// identifier. It does not grant tools, authorize execution, or store secrets.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum StudyAgentRole { Coordinator, Executor, Verifier, Writer, Reviewer, Custom, Researcher }
impl StudyAgentRole {
    pub const ALL:[Self;7]=[Self::Coordinator,Self::Executor,Self::Verifier,Self::Writer,Self::Reviewer,Self::Custom,Self::Researcher];
    pub const SELECTABLE:[Self;6]=[Self::Coordinator,Self::Executor,Self::Verifier,Self::Writer,Self::Reviewer,Self::Researcher];
    pub fn profile_role(self)->Option<litshop_plugins::agent_profiles::AgentRoleKind>{
        use litshop_plugins::agent_profiles::AgentRoleKind as Kind;
        Some(match self{
            Self::Coordinator=>Kind::Coordinator,Self::Executor=>Kind::Executor,
            Self::Verifier=>Kind::Verifier,Self::Writer=>Kind::Writer,Self::Reviewer=>Kind::Reviewer,Self::Researcher=>Kind::Researcher,
            Self::Custom=>return None,
        })
    }
    pub fn allows_profile(self,profile:&litshop_plugins::agent_profiles::AgentProfile)->bool{
        self.profile_role().is_some_and(|kind|profile.allows_role(kind))
    }
    /// Child routing only; every actual launch still requires its own reviewed
    /// profile and exact task binding. Coordinator remains the sole top-level
    /// actor; legacy Custom roles are not schedulable candidates.
    pub fn is_delegatable(self)->bool{
        self.profile_role().is_some()&&self!=Self::Coordinator
    }
    /// Additional restrictive role ceiling, not an authorization. The
    /// Researcher can plan from independently approved literature and files,
    /// but cannot directly perform a program/tool-plugin run or pass that
    /// responsibility to an opaque command or executable subagent.
    pub fn allows_scheduled_tool(self,name:&str)->bool{
        use litshop_plugins::agent_profiles::{self as profile,PermissionClass as P};
        if self!=Self::Researcher{return true;}
        if name==litshop_plugins::todo_wire::DELEGATE||name==litshop_plugins::execution_secret_wire::TOOL||litshop_plugins::ptc_wire::is_name(name){return false;}
        if litshop_plugins::lifecycle_wire::is_tool(name){return true;}
        match profile::permission_class(name){
            Some(P::ScopedRead|P::Edit|P::Delete)=>true,
            Some(P::External)=>profile::ACQUISITION_TOOLS.contains(&name)
                ||profile::PUBLIC_NETWORK_TOOLS.contains(&name)
                ||profile::BROWSER_TOOLS.contains(&name)
                ||name=="read_reviewed_mcp_resource",
            // Unknown, future program-run, PTC, generic executable MCP
            // calls and independent subagent launches fail closed.
            Some(P::Execute)|None=>false,
        }
    }
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyAgentBinding {
    pub id:String,
    pub revision:u64,
    pub role:StudyAgentRole,
    pub name:String,
    pub profile_id:String,
    /// Display fallback if the local profile is deleted or unavailable; never
    /// used as an identity lookup or automatic substitute.
    pub profile_name_hint:String,
    pub retired:bool,
    #[serde(default,skip_serializing_if="String::is_empty")]
    pub purpose:String,
    #[serde(default,skip_serializing_if="is_false")]
    pub preferred:bool,
}
fn is_false(b:&bool)->bool{!*b}
/// Host-only exact binding. Deliberately not serializable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleCandidate {
    pub binding_id:String, pub binding_revision:u64, pub profile_id:String, pub profile_revision:u64,
    pub role:StudyAgentRole, pub name:String, pub purpose:String, pub preferred:bool,
}
/// Model-facing role choices are deliberately separate from exact receipts.
#[derive(Clone, Debug)]
pub struct RoleCandidatePool {
    route_revision: u64,
    candidates: Vec<(String, RoleCandidate)>,
}
impl RoleCandidatePool {
    pub(crate) fn new(route_revision:u64,candidates:Vec<RoleCandidate>)->Self {
        Self {route_revision,candidates:candidates.into_iter().map(|c|(Uuid::new_v4().to_string(),c)).collect()}
    }
    pub(crate) fn revision(&self)->u64 {self.route_revision}
    pub(crate) fn resolve(&self,id:&str)->Option<&RoleCandidate>{
        self.candidates.iter().find(|(token,_)|token==id).map(|(_,c)|c)
    }
    /// Never emit arbitrary owner aliases or profile-derived names as capabilities.
    /// No stable infrastructure identifiers are exposed.
    pub(crate) fn model_view(&self)->Vec<serde_json::Value>{
        self.candidates.iter().enumerate().map(|(n,(id,c))|serde_json::json!({
            "candidate_id":id,"role":c.role,"alias":format!("{:?} {}",c.role,n+1),
            "purpose":match c.role {
                StudyAgentRole::Executor=>"Perform reproducible research tasks",
                StudyAgentRole::Verifier=>"Independently verify evidence and results",
                StudyAgentRole::Reviewer=>"Review assumptions, evidence and limitations",
                StudyAgentRole::Writer=>"Prepare evidence-based writing and reports",
                StudyAgentRole::Researcher=>"Organize literature, formulate hypotheses and design experiments for execution by appropriate agents",
                _=>"Research assistance",
            },"preferred":c.preferred
        })).collect()
    }
}
pub fn delegation_candidates(snapshot:&StudySnapshot,registry:&litshop_plugins::agent_profiles::AgentRegistry)->Vec<RoleCandidate> {
    candidates_from_bindings(snapshot.agent_bindings.iter(),registry)
}
fn candidates_from_bindings<'a>(bindings:impl Iterator<Item=&'a StudyAgentBinding>,registry:&litshop_plugins::agent_profiles::AgentRegistry)->Vec<RoleCandidate>{
    let mut members=bindings.filter(|b|!b.retired && b.role.is_delegatable())
        .filter_map(|b|registry.profiles.iter().find(|p|p.id==b.profile_id && b.role.allows_profile(p))
            .map(|p|RoleCandidate{binding_id:b.id.clone(),binding_revision:b.revision,profile_id:p.id.clone(),profile_revision:p.revision,
                role:b.role,name:b.name.clone(),purpose:b.purpose.clone(),preferred:b.preferred})).collect::<Vec<_>>();
    members.sort_by_key(|m|(StudyAgentRole::SELECTABLE.iter().position(|r|*r==m.role).unwrap_or(usize::MAX),!m.preferred,m.name.to_lowercase(),m.binding_id.clone()));
    members
}
impl StudyAgentBinding {
    fn validate(&self)->Result<()> {
        check_uuid(&self.id)?;
        ensure!(self.revision>0,"invalid study agent revision");
        text(&self.name,128,false,false)?;
        text(&self.purpose,1024,true,true)?;
        text(&self.profile_name_hint,256,false,false)?;
        ensure!(self.name.trim()==self.name&&!self.profile_id.is_empty()&&self.profile_id.len()<=64
            &&self.profile_id.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'||c==b'_'),"invalid study agent profile reference");
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudySnapshot {
    pub id: String,
    pub name: String,
    pub description: String,
    pub generation: u64,
    pub references: Vec<StudyReference>,
    /// Empty legacy states serialize identically, preserving their envelope
    /// checksum. Retired roles remain for historical identity.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub agent_bindings: Vec<StudyAgentBinding>,
    /// Absent in legacy project envelopes; no summary provider is implicit.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub summary_settings:Option<crate::task_summary::TaskSummarySettings>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: u32,
    sha256: String,
    data: StudySnapshot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Identity(u64, u64);

/// A host-side store with reviewed directory identities and no live Library handle.
#[derive(Clone)]
pub struct StudyProject {
    root: PathBuf,
    workspace: PathBuf,
    library: PathBuf,
    root_id: Identity,
    workspace_id: Identity,
    selection_file_id: Option<Identity>,
    library_id: Identity,
    lock_id: Identity,
}

fn text(value: &str, limit: usize, empty: bool, multiline: bool) -> Result<()> {
    ensure!(
        value.len() <= limit
            && (empty || !value.trim().is_empty())
            && !value
                .chars()
                .any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\r' | '\t'))),
        "invalid project text"
    );
    Ok(())
}
fn optional_text(value: &Option<String>, limit: usize) -> Result<()> {
    if let Some(value) = value {
        text(value, limit, false, false)?;
    }
    Ok(())
}
fn validate_authority(authority: &str) -> Result<()> {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').context("invalid IPv6 URL host")?;
        host.parse::<std::net::Ipv6Addr>()
            .context("invalid IPv6 URL host")?;
        let port = if tail.is_empty() {
            None
        } else {
            Some(tail.strip_prefix(':').context("invalid URL port")?)
        };
        (host, port)
    } else {
        let (host, port) = authority
            .rsplit_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        let host = host.strip_suffix('.').unwrap_or(host);
        ensure!(
            !host.is_empty()
                && host.split('.').all(|label| !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.chars().all(|c| c.is_alphanumeric() || c == '-')),
            "invalid URL host"
        );
        (host, port)
    };
    ensure!(!host.is_empty(), "empty URL host");
    if let Some(port) = port {
        ensure!(
            !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|p| p > 0),
            "invalid URL port"
        );
    }
    Ok(())
}

fn check_uuid(id: &str) -> Result<()> {
    ensure!(
        id.len() == 36 && Uuid::parse_str(id)?.hyphenated().to_string() == id,
        "invalid canonical UUID"
    );
    Ok(())
}
fn check_project_metadata(name: &str, description: &str) -> Result<()> {
    text(name, 256, false, false)?;
    text(description, 65536, true, true)?;
    Ok(())
}

fn check_transition(prev: Option<&ReferenceVersion>, next: &ReferenceVersion) -> Result<()> {
    use ReferenceEvent::*;
    use ReferenceStatus::*;
    match (prev, next.event) {
        (None, Link) => ensure!(next.status == Attached, "invalid reference creation"),
        (Some(p), Refresh) => {
            ensure!(
                p.status != Detached
                    && next.status == Attached
                    && p.literature.unit_id == next.literature.unit_id
                    && (next.literature.revision > p.literature.revision
                        || (p.status == Missing && p.literature == next.literature)),
                "stale or invalid reference refresh"
            );
        }
        (Some(p), Replace) => {
            ensure!(
                next.status == Attached && next.literature.unit_id != p.literature.unit_id,
                "invalid reference replacement"
            );
        }
        (Some(p), MarkMissing) => ensure!(
            p.status == Attached && next.status == Missing && p.literature == next.literature,
            "invalid missing transition"
        ),
        (Some(p), Detach) => ensure!(
            p.status != Detached && next.status == Detached && p.literature == next.literature,
            "invalid detach transition"
        ),
        _ => bail!("invalid reference history event"),
    }
    Ok(())
}

fn validate_state(state: &StudySnapshot) -> Result<()> {
    check_uuid(&state.id)?;
    check_project_metadata(&state.name, &state.description)?;
    ensure!(
        state.generation > 0 && state.references.len() <= MAX_PROJECT_REFERENCES,
        "invalid project generation or reference count"
    );
    if let Some(settings)=&state.summary_settings{settings.validate()?;}
    ensure!(state.agent_bindings.len()<=256&&state.agent_bindings.iter().filter(|b|!b.retired).count()<=64,"study agent limit exceeded");
    let mut agent_ids=BTreeSet::new();let mut active_names=BTreeSet::new();let mut defaults=BTreeSet::new();
    for binding in &state.agent_bindings{
        binding.validate()?;
        if binding.preferred && !binding.retired {
            ensure!(binding.role.profile_role().is_some() && defaults.insert(binding.role.profile_role().map(|r| r as u8)), "Duplicate role preference");
        }
        ensure!(agent_ids.insert(&binding.id),"duplicate study agent ID");
        ensure!(binding.retired||active_names.insert(binding.name.to_lowercase()),"duplicate active study agent name");
    }
    let mut ids = BTreeSet::new();
    let mut events = BTreeMap::new();
    let mut count = 0usize;
    let mut highest: BTreeMap<&str, &LiteratureSnapshot> = BTreeMap::new();
    for reference in &state.references {
        check_uuid(&reference.id)?;
        ensure!(ids.insert(&reference.id), "duplicate reference identifier");
        ensure!(!reference.history.is_empty(), "empty reference history");
        let mut previous: Option<&ReferenceVersion> = None;
        for version in &reference.history {
            count += 1;
            ensure!(
                count <= MAX_REFERENCE_VERSIONS,
                "reference history limit reached"
            );
            ensure!(
                version.generation > 1
                    && version.generation <= state.generation
                    && previous.is_none_or(|p| p.generation < version.generation),
                "invalid reference generation order"
            );
            version.literature.validate()?;
            check_transition(previous, version)?;
            ensure!(
                events
                    .insert(version.generation, (&reference.id, previous, version))
                    .is_none(),
                "duplicate event generation"
            );
            previous = Some(version);
        }
    }
    // Replay associations in commit order, rejecting historical duplicate active
    // units and stale snapshots even if a unit later becomes detached/replaced.
    let mut active: BTreeMap<&str, &String> = BTreeMap::new();
    for (_, (reference_id, previous, version)) in events {
        if let Some(previous) = previous {
            if previous.status != ReferenceStatus::Detached {
                ensure!(
                    active.remove(previous.literature.unit_id.as_str()) == Some(reference_id),
                    "inconsistent active reference history"
                );
            }
        }
        let unit = version.literature.unit_id.as_str();
        match highest.get(unit) {
            Some(old) if version.literature.revision < old.revision => {
                bail!("stale historical literature revision")
            }
            Some(old)
                if version.literature.revision == old.revision && version.literature != **old =>
            {
                bail!("different metadata at the same literature revision")
            }
            _ => {}
        }
        highest.insert(unit, &version.literature);
        if version.status != ReferenceStatus::Detached {
            ensure!(
                active.insert(unit, reference_id).is_none(),
                "duplicate active literature association"
            );
        }
    }
    Ok(())
}

fn digest(state: &StudySnapshot) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"litshop-study-state-v1\0");
    serde_json::to_writer(HashWriter(&mut hash), state)?;
    Ok(format!("{:x}", hash.finalize()))
}
struct HashWriter<'a>(&'a mut Sha256);
impl Write for HashWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.update(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn no_link(metadata: &Metadata) -> Result<()> {
    ensure!(
        !metadata.file_type().is_symlink(),
        "symlink in study storage"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "reparse point in study storage"
        );
    }
    Ok(())
}

fn check_absolute(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "study path must be absolute");
    for c in path.components() {
        ensure!(
            !matches!(c, Component::ParentDir),
            "parent traversal in study path"
        );
        #[cfg(windows)]
        if let Component::Prefix(prefix) = c {
            use std::path::Prefix;
            ensure!(
                matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
                "study storage requires a local drive"
            );
        }
    }
    Ok(())
}

/// Walk every existing ancestor. Do not canonicalize a symlink or junction into
/// an otherwise acceptable directory; it is rejected first.
fn directory_chain(path: &Path, allow_missing: bool) -> Result<Vec<Identity>> {
    check_absolute(path)?;
    let mut prefix = PathBuf::new();
    let mut ids = Vec::new();
    for c in path.components() {
        prefix.push(c.as_os_str());
        if matches!(c, Component::Prefix(_)) {
            continue;
        }
        match fs::symlink_metadata(&prefix) {
            Ok(metadata) => {
                no_link(&metadata)?;
                ensure!(metadata.is_dir(), "non-directory in study path");
                ids.push(path_identity(&prefix, true)?);
            }
            Err(err) if allow_missing && err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => return Err(err.into()),
        }
    }
    ensure!(!ids.is_empty(), "study path has no existing root");
    Ok(ids)
}

/// The same local no-link directory identity chain used by study storage.
/// Device-local owner settings may hold this immutable witness without
/// exposing internal project identity types or requiring a workspace lease.
pub(crate) fn existing_directory_identity_chain(path:&Path)->Result<Vec<(u64,u64)>>{
    Ok(directory_chain(path,false)?.into_iter().map(|i|(i.0,i.1)).collect())
}

#[cfg(unix)]
fn metadata_identity(metadata: &Metadata, dir: bool) -> Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    no_link(metadata)?;
    ensure!(
        if dir {
            metadata.is_dir()
        } else {
            metadata.is_file() && metadata.nlink() == 1
        },
        "unsafe study storage object"
    );
    Ok(Identity(metadata.dev(), metadata.ino()))
}
#[cfg(windows)]
fn file_identity(file: &File, dir: bool) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let metadata = file.metadata()?;
    no_link(&metadata)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    ensure!(
        unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } != 0,
        "unable to identify study storage object"
    );
    ensure!(
        info.dwFileAttributes & 0x400 == 0
            && if dir {
                metadata.is_dir()
            } else {
                metadata.is_file() && info.nNumberOfLinks == 1
            },
        "unsafe study storage object"
    );
    Ok(Identity(
        info.dwVolumeSerialNumber as u64,
        ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
    ))
}
#[cfg(unix)]
fn file_identity(file: &File, dir: bool) -> Result<Identity> {
    metadata_identity(&file.metadata()?, dir)
}
#[cfg(not(any(unix, windows)))]
fn file_identity(_: &File, _: bool) -> Result<Identity> {
    bail!("study storage identity is unsupported on this platform")
}

fn path_identity(path: &Path, dir: bool) -> Result<Identity> {
    let metadata = fs::symlink_metadata(path)?;
    no_link(&metadata)?;
    ensure!(
        if dir {
            metadata.is_dir()
        } else {
            metadata.is_file()
        },
        "unexpected study storage object type"
    );
    #[cfg(unix)]
    {
        metadata_identity(&metadata, dir)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT | if dir { FILE_FLAG_BACKUP_SEMANTICS } else { 0 },
            )
            .open(path)?;
        file_identity(&file, dir)
    }
    #[cfg(not(any(unix, windows)))]
    {
        bail!("study storage identity is unsupported on this platform")
    }
}

/// Require strict physical separation in both directions, including when the
/// prospective project path/base does not yet exist.
pub fn validate_disjoint(project: &Path, library: &Path) -> Result<()> {
    let lib_chain = directory_chain(library, false)?;
    let project_chain = directory_chain(project, true)?;
    let library_id = *lib_chain.last().context("missing library identity")?;
    ensure!(
        !project_chain.contains(&library_id),
        "study storage overlaps the literature library"
    );
    match fs::symlink_metadata(project) {
        Ok(_) => {
            let project_id = path_identity(project, true)?;
            ensure!(
                !lib_chain.contains(&project_id),
                "literature library overlaps the study storage"
            );
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

fn canonical_directory(path: &Path) -> Result<PathBuf> {
    let before = directory_chain(path, false)?;
    let canonical = path.canonicalize()?;
    let after = directory_chain(&canonical, false)?;
    ensure!(before.last() == after.last(), "study directory changed");
    Ok(canonical)
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

pub(crate) fn archive_create_base(path:&Path,library:&Path)->Result<PathBuf>{create_base(path,library)}

/// Ordinary chats do not instantiate a research project or scheduling
/// state. Reuse the same private directory construction and physical
/// separation checks for their independent storage.
pub(crate) fn create_independent_chat_workspace(base:&Path,id:&str,library:&Path)->Result<(PathBuf,String)>{
    check_uuid(id)?;
    let base=create_base(base,library)?;
    let root=base.join(id);
    validate_disjoint(&root,library)?;
    // Never adopt a pre-existing directory (including an interrupted create).
    private_dir(&root)?;
    sync_directory(&base)?;
    let workspace=root.join("workspace");
    private_dir(&workspace)?;
    private_dir(&workspace.join("tmp"))?;
    sync_directory(&workspace)?;
    sync_directory(&root)?;
    let identity=independent_chat_workspace_identity(&workspace,id)?;
    validate_disjoint(&workspace,library)?;
    Ok((workspace,identity))
}

/// Handle-backed identity, not a path-string comparison. Persist both the
/// conversation container and workspace identity so replacement does not
/// silently rebind a resumed conversation to different local files.
pub(crate) fn independent_chat_workspace_identity(workspace:&Path,id:&str)->Result<String>{
    check_uuid(id)?;
    let parent=workspace.parent().context("missing chat directory")?;
    ensure!(workspace.file_name().and_then(|s|s.to_str())==Some("workspace")
        &&parent.file_name().and_then(|s|s.to_str())==Some(id),"invalid independent chat workspace");
    directory_chain(workspace,false)?;
    let Identity(a,b)=path_identity(parent,true)?;
    let Identity(c,d)=path_identity(workspace,true)?;
    Ok(format!("{a:016x}:{b:016x}:{c:016x}:{d:016x}"))
}

fn create_base(path: &Path, library: &Path) -> Result<PathBuf> {
    validate_disjoint(path, library)?;
    let mut prefix = PathBuf::new();
    for c in path.components() {
        prefix.push(c.as_os_str());
        if matches!(c, Component::Prefix(_)) {
            continue;
        }
        match fs::symlink_metadata(&prefix) {
            Ok(metadata) => {
                no_link(&metadata)?;
                ensure!(metadata.is_dir(), "invalid study base");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                validate_disjoint(&prefix, library)?;
                match private_dir(&prefix) {
                    Ok(()) => {
                        if let Some(parent) = prefix.parent() {
                            sync_directory(parent)?;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
                directory_chain(&prefix, false)?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    validate_disjoint(path, library)?;
    canonical_directory(path)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()?;
    }
    // NTFS atomic publication below uses MOVEFILE_WRITE_THROUGH. Windows does
    // not expose a general directory fsync equivalent via ordinary File sync.
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn new_lock(path: &Path) -> Result<Identity> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    file.sync_all()?;
    let id = file_identity(&file, false)?;
    ensure!(path_identity(path, false)? == id, "study lock changed");
    Ok(id)
}

fn open_checked_file(path: &Path, write: bool) -> Result<(File, Identity)> {
    let before = path_identity(path, false)?;
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    // Prevent a concurrent final-component replacement with a link or FIFO
    // from causing an unexpected read/block. The caller's reviewed trusted
    // local directory is not an OS sandbox against malicious same-user code.
    #[cfg(all(target_os = "linux", any(target_arch = "x86", target_arch = "x86_64")))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0x800;
        const O_NOFOLLOW: i32 = 0x20000;
        options.custom_flags(O_NONBLOCK | O_NOFOLLOW);
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0x4;
        const O_NOFOLLOW: i32 = 0x100;
        options.custom_flags(O_NONBLOCK | O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    // Check the handle itself before any read or write. No create/truncate.
    let file = options.open(path)?;
    let id = file_identity(&file, false)?;
    ensure!(
        id == before && path_identity(path, false)? == id,
        "study file changed during open"
    );
    Ok((file, id))
}

fn take_lock(file: &File, shared: bool) -> Result<()> {
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match if shared { file.try_lock_shared() } else { file.try_lock() } {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15))
            }
            Err(fs::TryLockError::WouldBlock) => bail!("study project is busy"),
            Err(fs::TryLockError::Error(err)) => return Err(err.into()),
        }
    }
}

fn read_state_file(root: &Path) -> Result<(StudySnapshot, Identity)> {
    let path = root.join(STATE_FILE);
    let (file, identity) = open_checked_file(&path, false)?;
    ensure!(
        file.metadata()?.len() <= MAX_PROJECT_STATE_BYTES as u64,
        "study state exceeds size limit"
    );
    let mut bytes = Vec::new();
    file.take((MAX_PROJECT_STATE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_PROJECT_STATE_BYTES,
        "study state exceeds size limit"
    );
    let envelope: Envelope = serde_json::from_slice(&bytes).context("corrupted study state")?;
    ensure!(
        envelope.schema == SCHEMA && envelope.sha256 == digest(&envelope.data)?,
        "study state checksum or schema mismatch"
    );
    validate_state(&envelope.data)?;
    ensure!(
        root.file_name().and_then(|s| s.to_str()) == Some(&envelope.data.id),
        "study identifier differs from directory"
    );
    ensure!(
        path_identity(&path, false)? == identity,
        "study state replaced during read"
    );
    Ok((envelope.data, identity))
}

impl StudyProject {
    /// The base is an owner-selected local path. Creating a new project never
    /// reuses an existing directory, even if it contains an interrupted create.
    pub fn create(base: &Path, library: &Path, name: &str, description: &str) -> Result<Self> {
        Self::create_with_workspace(base, library, name, description, None)
    }

    pub fn create_with_workspace(
        base: &Path, library: &Path, name: &str, description: &str, workspace: Option<&Path>,
    ) -> Result<Self> {
        Self::create_configured(base, library, name, description, workspace, &[])
    }

    /// Persist the initial settings in the first committed generation. An explicit
    /// local directory is a host binding only; neither a selection nor a role
    /// preference grants filesystem access, starts a process or mutates a profile.
    pub fn create_configured(
        base: &Path, library: &Path, name: &str, description: &str, workspace: Option<&Path>,
        roles: &[(StudyAgentRole, litshop_plugins::agent_profiles::AgentProfile)],
    ) -> Result<Self> {
        let id = Uuid::new_v4().to_string();
        let state = StudySnapshot {
            id: id.clone(), name: name.to_owned(), description: description.to_owned(),
            generation: 1, references: Vec::new(),
            agent_bindings: workspace_selection::initial_bindings(roles)?, summary_settings: None,
        };
        validate_state(&state)?;
        let library = canonical_directory(library)?;
        if let Some(path) = workspace {
            workspace_selection::preflight(path, base, &library)?;
        }
        let base = create_base(base, &library)?;
        let root = base.join(&id);
        validate_disjoint(&root, &library)?;
        let selected = workspace.map(|p| workspace_selection::select(p, &base, &library)).transpose()?;
        private_dir(&root)?;
        sync_directory(&base)?;
        let lock_id = new_lock(&root.join(LOCK_FILE))?;
        match selected {
            Some(selected) => selected.record(&root, lock_id)?,
            None => {
                // A newly created private default workspace owns exactly
                // one fixed scratch location. No mutation of a selected
                // existing workspace occurs merely through root selection.
                let workspace=root.join(WORKSPACE_DIR);
                private_dir(&workspace)?;
                let identity=path_identity(&workspace,true)?;
                private_dir(&workspace.join("tmp"))?;
                ensure!(path_identity(&workspace,true)?==identity,"workspace changed during initialization");
                let _=path_identity(&workspace.join("tmp"),true)?;
                sync_directory(&workspace)?;
            },
        }
        sync_directory(&root)?;
        let project = Self::bind(&root, &library, lock_id)?;
        let _locked = project.lock()?;
        project.publish(&state, None)?;
        Ok(project)
    }

    /// Reopen the authoritative state after restart. Never promote a partial
    /// temporary file, silently recreate a missing state, or reset history.
    pub fn open(root: &Path, library: &Path) -> Result<Self> {
        // Reject alias/reparse ancestors in the original supplied paths.
        validate_disjoint(root, library)?;
        let root = canonical_directory(root)?;
        let library = canonical_directory(library)?;
        let lock_id = path_identity(&root.join(LOCK_FILE), false)?;
        let project = Self::bind(&root, &library, lock_id)?;
        project.snapshot()?;
        Ok(project)
    }

    fn bind(root: &Path, library: &Path, lock_id: Identity) -> Result<Self> {
        validate_disjoint(root, library)?;
        let root = canonical_directory(root)?;
        let id = root
            .file_name()
            .and_then(|s| s.to_str())
            .context("study directory has no project identifier")?;
        check_uuid(id)?;
        let (workspace, workspace_id, selection_file_id) = workspace_selection::resolve(&root, library, lock_id)?;
        Ok(Self {
            root_id: path_identity(&root, true)?,
            library_id: path_identity(library, true)?,
            root,
            workspace,
            library: library.to_owned(),
            workspace_id,
            selection_file_id,
            lock_id,
        })
    }

    /// Initialize only local locking and validate the already extracted state;
    /// the archive never carries the original device's workspace binding.
    pub(crate) fn archive_bind(root:&Path,library:&Path)->Result<Self>{
        let lock=new_lock(&root.join(LOCK_FILE))?;
        let project=Self::bind(root,library,lock)?;
        project.snapshot()?;
        Ok(project)
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Native-only binding used to restrict composite research grants.
    pub(crate) fn bound_library(&self) -> &Path {
        &self.library
    }
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Prepare the review for this exact owner-bound workspace only. The Agent
    /// must not supply its own root, project control directory, or library
    /// path. This grants no authority until a separate owner approval.
    pub fn review_workspace(&self) -> Result<crate::study_workspace::WorkspaceRootReview> {
        self.revalidate()?;
        let snapshot = self.snapshot()?;
        let id = Uuid::parse_str(&snapshot.id)?;
        let review =
            crate::study_workspace::WorkspaceRootReview::new(id, &self.workspace, &self.library)?;
        self.revalidate()?;
        Ok(review)
    }

    /// Explicitly recheck the host-side directory boundary before delegating any
    /// separate workspace grant. Returning a path alone is not a sandbox.
    pub fn revalidate(&self) -> Result<()> {
        validate_disjoint(&self.root, &self.library)?;
        if let Some(id) = self.selection_file_id {
            workspace_selection::boundaries(&self.workspace, self.root.parent().context("missing project base")?, &self.library)?;
            ensure!(path_identity(&self.root.join(WORKSPACE_DIR), false)? == id, "study workspace binding changed");
        }
        ensure!(
            path_identity(&self.root, true)? == self.root_id
                && path_identity(&self.library, true)? == self.library_id
                && path_identity(&self.workspace, true)? == self.workspace_id
                && path_identity(&self.root.join(LOCK_FILE), false)? == self.lock_id,
            "study project directory or lock changed"
        );
        Ok(())
    }

    /// Cooperating project-local manual actor/archive lease, independent of
    /// the scheduler lock. Always pin the actual regular lock file identity.
    pub(crate) fn lock_manual_activity(&self,exclusive:bool)->Result<File>{
        self.revalidate()?;
        let path=self.root.join("task-manual-activity.lock");
        match fs::symlink_metadata(&path){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
                // Both contenders can attempt atomic creation; only the
                // checked final file is eligible for the advisory lock.
                if let Err(e)=new_lock(&path){
                    ensure!(fs::symlink_metadata(&path).is_ok(),"Manual activity lock unavailable: {e}");
                }
            },
            Err(e)=>return Err(e.into()),Ok(_)=>{}
        }
        let (file,id)=open_checked_file(&path,true)?;
        if exclusive{file.try_lock().context("Manual Task actor active; close it before archiving")?;}
        else{file.try_lock_shared().context("Research archive is freezing manual sessions")?;}
        ensure!(path_identity(&path,false)?==id,"Manual activity lock changed");
        self.revalidate()?;Ok(file)
    }
    pub(crate) fn manual_activity_current(&self,file:&File)->bool{
        self.revalidate().is_ok()&&file_identity(file,false).is_ok_and(|id|path_identity(&self.root.join("task-manual-activity.lock"),false).is_ok_and(|current|current==id))
    }

    fn lock(&self) -> Result<File> {
        self.lock_mode(false)
    }

    fn read_lock(&self) -> Result<File> {
        self.lock_mode(true)
    }

    fn lock_mode(&self, shared: bool) -> Result<File> {
        self.revalidate()?;
        let (file, id) = open_checked_file(&self.root.join(LOCK_FILE), true)?;
        ensure!(id == self.lock_id, "study lock changed");
        take_lock(&file, shared)?;
        self.revalidate()?;
        Ok(file)
    }

    fn load_locked(&self) -> Result<(StudySnapshot, Identity)> {
        self.revalidate()?;
        let state = read_state_file(&self.root)?;
        self.revalidate()?;
        ensure!(
            path_identity(&self.root.join(STATE_FILE), false)? == state.1,
            "study state replaced during read"
        );
        Ok(state)
    }

    /// Owner-only metadata salvage when the literature library or workspace
    /// directory has moved or disappeared. This is deliberately a read-only
    /// DTO: no project handle, workspace path, library path, authority, or
    /// mutation is returned. It never promotes incomplete writes.
    pub fn recover_snapshot(root: &Path) -> Result<StudySnapshot> {
        let root = canonical_directory(root)?;
        let id = root
            .file_name()
            .and_then(|s| s.to_str())
            .context("study identifier missing")?;
        check_uuid(id)?;
        let root_id = path_identity(&root, true)?;
        let lock_path = root.join(LOCK_FILE);
        let (lock, lock_id) = open_checked_file(&lock_path, true)?;
        take_lock(&lock, true)?;
        let revalidate = || -> Result<()> {
            let chain = directory_chain(&root, false)?;
            ensure!(
                chain.last() == Some(&root_id) && path_identity(&lock_path, false)? == lock_id,
                "study recovery directory or lock changed"
            );
            Ok(())
        };
        revalidate()?;
        let (snapshot, file_id) = read_state_file(&root)?;
        revalidate()?;
        ensure!(
            path_identity(&root.join(STATE_FILE), false)? == file_id,
            "study state replaced during recovery"
        );
        Ok(snapshot)
    }

    fn publish(&self, state: &StudySnapshot, previous: Option<Identity>) -> Result<()> {
        self.publish_guarded(state,previous,&||Ok(()))
    }
    fn publish_guarded(&self,state:&StudySnapshot,previous:Option<Identity>,guard:&dyn Fn()->Result<()>)->Result<()>{
        guard()?;
        validate_state(state)?;
        self.revalidate()?;
        let envelope = Envelope {
            schema: SCHEMA,
            sha256: digest(state)?,
            data: state.clone(),
        };
        let bytes = serde_json::to_vec(&envelope)?;
        ensure!(
            bytes.len() <= MAX_PROJECT_STATE_BYTES,
            "study state exceeds size limit"
        );
        let mut temp = tempfile::Builder::new()
            .prefix(".study-pending-")
            .tempfile_in(&self.root)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        let temp_identity = file_identity(temp.as_file(), false)?;
        let temp_path = temp.into_temp_path();
        self.revalidate()?;
        ensure!(
            path_identity(&temp_path, false)? == temp_identity,
            "pending study state changed"
        );
        let path = self.root.join(STATE_FILE);
        match previous {
            Some(id) => ensure!(
                path_identity(&path, false)? == id,
                "study state changed before publication"
            ),
            None => match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
                Ok(_) => bail!("study state already exists"),
            },
        }
        guard()?;
        publish_atomic(&temp_path, &path, previous.is_some())?;
        // After rename the new state is authoritative. If a later durability
        // check fails, the caller must reload rather than retry blindly.
        sync_directory(&self.root)
            .context("study publication durability uncertain; reload state")?;
        self.revalidate()?;
        ensure!(
            path_identity(&path, false)? == temp_identity,
            "study publication identity changed"
        );
        Ok(())
    }

    /// Non-waiting exact snapshot for an irreversible external send fence.
    /// Never wait for another project transaction while a connector lock is
    /// held. A busy or unavailable project denies the request.
    pub(crate) fn try_snapshot(&self)->Result<StudySnapshot>{
        self.revalidate()?;
        let (file,id)=open_checked_file(&self.root.join(LOCK_FILE),true)?;
        ensure!(id==self.lock_id,"study lock changed");
        // The board and ACP worker may validate the same immutable
        // snapshot concurrently. Readers must coexist; exclusive mutation
        // or publication still denies the non-waiting guard.
        file.try_lock_shared().map_err(|_|anyhow::anyhow!("study project is busy or unavailable"))?;
        self.revalidate()?;
        Ok(self.load_locked()?.0)
    }

    /// Local run guard; fail closed immediately on busy storage, deleted or
    /// altered role, or any mismatch of the exact reviewed project generation.
    pub fn is_agent_binding_current(&self,project_id:&str,generation:u64,binding:&StudyAgentBinding)->bool{
        !binding.retired&&self.try_snapshot().is_ok_and(|s|s.id==project_id&&s.generation==generation&&(s.agent_bindings.iter().any(|b|b==binding&&!b.retired)||self.role_routing().is_ok_and(|r|r.find(&s,&binding.id)==Some(binding))))
    }

    /// Legacy project without named declarations may use an explicitly
    /// reviewed Executor profile. A concurrent declaration or project
    /// generation change must end that unbound authority, never fall back.
    pub fn is_unbound_executor_current(&self,project_id:&str,generation:u64)->bool{
        self.try_snapshot().is_ok_and(|s|s.id==project_id&&s.generation==generation&&s.agent_bindings.is_empty())
    }

    pub fn snapshot(&self) -> Result<StudySnapshot> {
        let _lock = self.read_lock()?;
        Ok(self.load_locked()?.0)
    }

    /// Keep the exact reviewed project generation current throughout a
    /// cooperating workspace or scheduler commit. The shared project lock
    /// fences project writers but allows independent immutable readers. The
    /// callback must only operate on the separate reviewed store, not mutate
    /// the project document. Never hold this lock while waiting for consent.
    pub(crate) fn with_reviewed_snapshot<T>(
        &self,
        expected: &StudySnapshot,
        f: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _lock = self.read_lock()?;
        ensure!(
            self.load_locked()?.0 == *expected,
            "reviewed workspace project changed; review again"
        );
        let result = f()?;
        ensure!(
            self.load_locked()?.0 == *expected,
            "workspace mutation may have completed; project changed"
        );
        Ok(result)
    }

    /// A live board must not block its event loop waiting for an unrelated
    /// project writer. Acquire the reviewed project lock only for the commit.
    pub(crate) fn try_with_reviewed_snapshot<T>(
        &self, expected: &StudySnapshot, f: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.revalidate()?;
        let (file,id)=open_checked_file(&self.root.join(LOCK_FILE),true)?;
        ensure!(id==self.lock_id,"study lock changed");
        file.try_lock_shared().map_err(|_|anyhow::anyhow!("study project is busy or unavailable"))?;
        self.revalidate()?;
        ensure!(self.load_locked()?.0==*expected,"reviewed checkpoint project changed; review again");
        let result=f()?;
        ensure!(self.load_locked()?.0==*expected,"checkpoint may have committed; inspect journal");
        Ok(result)
    }

    /// Native owner startup is selected by canonical project path AND the
    /// exact visible project incarnation. Opening a StudyStore may recover
    /// abandoned attempts; hold the same generation fence across that commit.
    /// The caller already owns the explicit local native startup review.
    pub fn open_reviewed_native_schedule(&self,expected:&StudySnapshot)->Result<crate::study_scheduler::StudyStore>{
        self.try_with_reviewed_snapshot(expected,||crate::study_scheduler::StudyStore::open(&self.root.join("schedule")))
    }

    fn mutate(
        &self,
        expected_generation: u64,
        f: impl FnOnce(&mut StudySnapshot, u64) -> Result<()>,
    ) -> Result<StudySnapshot> {
        let _lock = self.lock()?;
        let (mut state, previous) = self.load_locked()?;
        ensure!(
            state.generation == expected_generation,
            "stale project generation; reload before updating"
        );
        let next = state
            .generation
            .checked_add(1)
            .context("study generation overflow")?;
        f(&mut state, next)?;
        state.generation = next;
        self.publish(&state, Some(previous))?;
        Ok(state)
    }

    /// Persist only the explicitly selected summary profile and interval.
    /// A saved choice is not authorization to launch an unrestricted ACP agent.
    pub fn save_summary_settings(&self,expected_generation:u64,settings:Option<crate::task_summary::TaskSummarySettings>)->Result<StudySnapshot>{
        if let Some(settings)=&settings{settings.validate()?;}
        self.mutate(expected_generation,|state,_|{state.summary_settings=settings;Ok(())})
    }

    pub fn update_metadata(
        &self,
        expected_generation: u64,
        name: &str,
        description: &str,
    ) -> Result<StudySnapshot> {
        check_project_metadata(name, description)?;
        self.mutate(expected_generation, |state, _| {
            state.name = name.to_owned();
            state.description = description.to_owned();
            Ok(())
        })
    }

    /// Owner-only explicit declaration, with the exact project generation.
    /// The caller separately verifies the device-local catalog ID; a binding
    /// is not an executable or authority receipt.
    pub fn declare_agent(&self,expected_generation:u64,role:StudyAgentRole,name:&str,profile_id:&str,profile_name_hint:&str)->Result<StudySnapshot>{
        let binding=StudyAgentBinding{id:Uuid::new_v4().to_string(),revision:1,role,name:name.trim().to_owned(),profile_id:profile_id.to_owned(),profile_name_hint:profile_name_hint.to_owned(),retired:false,purpose:String::new(),preferred:false};
        binding.validate()?;
        self.mutate(expected_generation,move|state,_|{state.agent_bindings.push(binding);Ok(())})
    }
    pub fn edit_agent(&self,expected_generation:u64,binding_id:&str,role:StudyAgentRole,name:&str,profile_id:&str,profile_name_hint:&str)->Result<StudySnapshot>{
        self.mutate(expected_generation,|state,_|{
            let binding=state.agent_bindings.iter_mut().find(|b|b.id==binding_id&&!b.retired).context("study agent missing or retired")?;
            binding.role=role;binding.name=name.trim().to_owned();binding.profile_id=profile_id.to_owned();binding.profile_name_hint=profile_name_hint.to_owned();
            binding.revision=binding.revision.checked_add(1).context("study agent revision overflow")?;
            binding.validate()
        })
    }
    /// Local declarative pool membership. A role's default only orders choices
    /// and never authorizes a launch. Edits are one generation-fenced write.
    pub fn save_role_member(&self, expected:u64, id:Option<&str>, role:StudyAgentRole, name:&str,
        profile_id:&str, profile_name:&str, purpose:&str, preferred:bool)->Result<StudySnapshot> {
        ensure!(role.profile_role().is_some(),"Unsupported pool role");
        self.mutate(expected,|state,_|{
            let id=match id {
                Some(id)=>{ensure!(state.agent_bindings.iter().any(|b| b.id==id&&!b.retired), "Missing role member"); id.to_string()},
                None=>Uuid::new_v4().to_string(),
            };
            ensure!(!state.agent_bindings.iter().any(|b|!b.retired && b.id!=id && b.role.profile_role()==role.profile_role() && b.profile_id==profile_id),
                "Profile already belongs to this role pool");
            if preferred {
                for b in &mut state.agent_bindings {
                    if b.id!=id && !b.retired && b.preferred && b.role.profile_role()==role.profile_role() {
                        b.preferred=false; b.revision=b.revision.checked_add(1).context("Role revision overflow")?;
                    }
                }
            }
            let existing=state.agent_bindings.iter_mut().find(|b|b.id==id);
            let revision=existing.as_ref().map_or(Ok(1),|b|b.revision.checked_add(1).context("Role revision overflow"))?;
            let next=StudyAgentBinding{id,revision,role,name:name.trim().to_owned(),profile_id:profile_id.into(),
                profile_name_hint:profile_name.into(),retired:false,purpose:purpose.trim().into(),preferred};
            next.validate()?;
            if let Some(b)=existing { *b=next; } else { state.agent_bindings.push(next); }
            Ok(())
        })
    }
    pub fn retire_agent(&self,expected_generation:u64,binding_id:&str)->Result<StudySnapshot>{
        self.mutate(expected_generation,|state,_|{
            let binding=state.agent_bindings.iter_mut().find(|b|b.id==binding_id&&!b.retired).context("study agent missing or retired")?;
            binding.retired=true;binding.revision=binding.revision.checked_add(1).context("study agent revision overflow")?;Ok(())
        })
    }

    pub fn link(
        &self,
        expected_generation: u64,
        literature: LiteratureSnapshot,
    ) -> Result<StudySnapshot> {
        literature.validate()?;
        let state=self.mutate(expected_generation, |state, generation| {
            ensure!(
                state.references.len() < MAX_PROJECT_REFERENCES,
                "reference limit reached"
            );
            state.references.push(StudyReference {
                id: Uuid::new_v4().to_string(),
                history: vec![ReferenceVersion {
                    generation,
                    status: ReferenceStatus::Attached,
                    event: ReferenceEvent::Link,
                    literature,
                }],
            });
            Ok(())
        })?;crate::resident_associations::note_committed_association(self);Ok(state)
    }

    fn version(
        &self,
        expected_generation: u64,
        reference_id: &str,
        event: ReferenceEvent,
        status: ReferenceStatus,
        replacement: Option<LiteratureSnapshot>,
    ) -> Result<StudySnapshot> {
        check_uuid(reference_id)?;
        if let Some(lit) = &replacement {
            lit.validate()?;
        }
        let state=self.mutate(expected_generation, |state, generation| {
            let reference = state
                .references
                .iter_mut()
                .find(|r| r.id == reference_id)
                .context("unknown study reference")?;
            let previous = reference.current().context("reference history is empty")?;
            let literature = replacement.unwrap_or_else(|| previous.literature.clone());
            let version = ReferenceVersion {
                generation,
                status,
                event,
                literature,
            };
            check_transition(Some(previous), &version)?;
            reference.history.push(version);
            Ok(())
        })?;crate::resident_associations::note_committed_association(self);Ok(state)
    }

    /// Missing is an explicit observation from a caller, not inferred from a
    /// transient network error. Older bibliographic snapshots are never removed.
    pub fn mark_missing(&self, generation: u64, reference_id: &str) -> Result<StudySnapshot> {
        self.version(
            generation,
            reference_id,
            ReferenceEvent::MarkMissing,
            ReferenceStatus::Missing,
            None,
        )
    }
    pub fn detach(&self, generation: u64, reference_id: &str) -> Result<StudySnapshot> {
        self.version(
            generation,
            reference_id,
            ReferenceEvent::Detach,
            ReferenceStatus::Detached,
            None,
        )
    }
    /// Refresh an attached/missing association with the same exact unit UUID.
    /// A missing reference can also be explicitly reattached to the identical revision.
    pub fn refresh(
        &self,
        generation: u64,
        reference_id: &str,
        literature: LiteratureSnapshot,
    ) -> Result<StudySnapshot> {
        self.version(
            generation,
            reference_id,
            ReferenceEvent::Refresh,
            ReferenceStatus::Attached,
            Some(literature),
        )
    }
    /// Explicit owner-approved replacement only. A new literature UUID is
    /// recorded in the same reference lineage; all prior metadata remains.
    pub fn replace(
        &self,
        generation: u64,
        reference_id: &str,
        literature: LiteratureSnapshot,
    ) -> Result<StudySnapshot> {
        self.version(
            generation,
            reference_id,
            ReferenceEvent::Replace,
            ReferenceStatus::Attached,
            Some(literature),
        )
    }
}

/// A local exact plan, never deserialized from agent arguments. Prior
/// reference history remains immutable; only the new event is appended.
pub(crate) struct StudyReferenceEdit{
    before:StudySnapshot,
    after:StudySnapshot,
    pub(crate) reference_id:String,
    pub(crate) owner:serde_json::Value,
}
impl StudyProject{
    pub(crate) fn prepare_reference_edit(&self,expected:&StudySnapshot,replace:Option<&str>,literature:LiteratureSnapshot)->Result<StudyReferenceEdit>{
        use serde_json::json;
        literature.validate()?;
        ensure!(self.try_snapshot()?==*expected,"Reviewed project state changed");
        let generation=expected.generation.checked_add(1).context("study generation overflow")?;
        let mut after=expected.clone();
        let (reference_id,old,history_count,event)=if let Some(id)=replace{
            check_uuid(id)?;
            let reference=after.references.iter_mut().find(|r|r.id==id).context("unknown reviewed project reference")?;
            let previous=reference.current().context("reference history missing")?.clone();
            let event=ReferenceVersion{generation,status:ReferenceStatus::Attached,event:ReferenceEvent::Replace,literature};
            check_transition(Some(&previous),&event)?;
            let history_count=reference.history.len();
            reference.history.push(event.clone());
            (id.to_owned(),Some(previous),history_count,event)
        }else{
            ensure!(after.references.len()<MAX_PROJECT_REFERENCES,"reference limit reached");
            let id=Uuid::new_v4().to_string();
            let event=ReferenceVersion{generation,status:ReferenceStatus::Attached,event:ReferenceEvent::Link,literature};
            after.references.push(StudyReference{id:id.clone(),history:vec![event.clone()]});
            (id,None,0,event)
        };
        after.generation=generation;
        validate_state(&after)?;
        let owner=json!({"project_id":expected.id,"expected_project_generation":expected.generation,"project_name":expected.name,
            "reference_id":reference_id,"previous":old,"new":event,"previous_history_count":history_count,
            "history_preserved":true,"library_unchanged":true,"fresh_project_approval_required_after_commit":true});
        Ok(StudyReferenceEdit{before:expected.clone(),after,reference_id,owner})
    }
    /// Called after local owner approval, never while awaiting UI. The guard
    /// must not re-enter the project lock. It checks current exact selected
    /// literature and cancellation again at the publication fence. This is
    /// not a distributed transaction with the independent library: the
    /// retained snapshot always names the exact verified revision observed at
    /// that fence, even if the library later advances.
    pub(crate) fn apply_reference_edit(&self,edit:StudyReferenceEdit,guard:&dyn Fn()->Result<()>)->Result<StudySnapshot>{
        guard()?;
        let _lock=self.lock()?;
        let(current,previous)=self.load_locked()?;
        ensure!(current==edit.before,"Reviewed project changed before reference commit");
        self.publish_guarded(&edit.after,Some(previous),guard)?;
        drop(_lock);crate::resident_associations::note_committed_association(self);Ok(edit.after)
    }
}

/// Serialize only the validated research metadata envelope rather than opening
/// its mutable on-disk pathname again during a snapshot.
pub(crate) fn archive_metadata(state:&StudySnapshot)->Result<Vec<u8>>{
    validate_state(state)?;
    let bytes=serde_json::to_vec(&Envelope{schema:SCHEMA,sha256:digest(state)?,data:state.clone()})?;
    ensure!(bytes.len()<=MAX_PROJECT_STATE_BYTES,"study metadata exceeds bound");
    Ok(bytes)
}

#[cfg(unix)]
fn publish_atomic(temp: &Path, path: &Path, replace: bool) -> Result<()> {
    // All publishers hold the persistent project lock; a fresh project has
    // a unique directory allocated with create_dir. A single rename avoids
    // the two-name crash window of a hard-link/unlink publication.
    let _ = replace;
    fs::rename(temp, path)?;
    Ok(())
}
#[cfg(windows)]
fn publish_atomic(temp: &Path, path: &Path, replace: bool) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let input: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
    let output: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    ensure!(
        unsafe { MoveFileExW(input.as_ptr(), output.as_ptr(), flags) } != 0,
        "atomic study publication failed: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
}
#[cfg(not(any(unix, windows)))]
fn publish_atomic(_: &Path, _: &Path, _: bool) -> Result<()> {
    bail!("atomic study publication unsupported")
}

/// Candidate roots only. Uncommitted creates (no authoritative state) are
/// preserved but not listed. A corrupt committed state is listed so the caller
/// can surface an open error instead of hiding or silently resetting it.
pub fn list_project_paths(base: &Path, library: &Path) -> Result<Vec<PathBuf>> {
    validate_disjoint(base, library)?;
    match fs::symlink_metadata(base) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let base = canonical_directory(base)?;
    let mut projects = Vec::new();
    for (count, entry) in fs::read_dir(&base)?.enumerate() {
        ensure!(
            count < MAX_DISCOVERY_ENTRIES,
            "study directory discovery limit exceeded"
        );
        let entry = entry?;
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if check_uuid(&id).is_err() {
            continue;
        }
        let path = entry.path();
        // Don't follow lookalike symlinks or reparse points.
        if path_identity(&path, true).is_err() {
            continue;
        }
        validate_disjoint(&path, library)?;
        match fs::symlink_metadata(path.join(STATE_FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => projects.push(path),
        }
    }
    projects.sort();
    Ok(projects)
}

/// Platform default only; creates nothing. New projects never reside under
/// the default library, and custom library overlap is checked at use.
pub fn default_project_base() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(windows_documents()?.join("litshop-studies"))
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME is unavailable; choose an explicit study directory")?;
        ensure!(
            home.is_absolute(),
            "HOME is not absolute; choose an explicit study directory"
        );
        Ok(home.join("Documents").join("litshop-studies"))
    }
}

#[cfg(windows)]
fn windows_documents() -> Result<PathBuf> {
    use std::{
        ffi::{c_void, OsString},
        os::windows::ffi::OsStringExt,
        ptr,
    };
    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }
    const DOCUMENTS: Guid = Guid {
        data1: 0xfdd39ad0,
        data2: 0x238f,
        data3: 0x46af,
        data4: [0xad, 0xb4, 0x6c, 0x85, 0x48, 0x03, 0x69, 0xc7],
    };
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            id: *const Guid,
            flags: u32,
            token: *mut c_void,
            path: *mut *mut u16,
        ) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(p: *mut c_void);
        fn CoInitializeEx(p: *mut c_void, mode: u32) -> i32;
        fn CoUninitialize();
    }
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    struct Alloc(*mut u16);
    impl Drop for Alloc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(self.0.cast()) };
            }
        }
    }
    let hr = unsafe { CoInitializeEx(ptr::null_mut(), 0) };
    ensure!(
        hr >= 0 || hr as u32 == 0x80010106,
        "cannot initialize Windows known-folder API"
    );
    let _com = Com(hr >= 0);
    let mut raw = ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&DOCUMENTS, 0x4000, ptr::null_mut(), &mut raw) };
    let path = Alloc(raw);
    ensure!(
        hr >= 0 && !path.0.is_null(),
        "cannot resolve Windows Documents folder"
    );
    let len = (0..32768)
        .find(|&i| unsafe { *path.0.add(i) == 0 })
        .context("invalid Windows Documents path")?;
    let path = PathBuf::from(OsString::from_wide(unsafe {
        std::slice::from_raw_parts(path.0, len)
    }));
    check_absolute(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_core::{Library, Metadata as BibMetadata};
    use std::sync::{Arc, Barrier};

    fn setup() -> Result<(tempfile::TempDir, PathBuf, PathBuf)> {
        let temp = tempfile::tempdir()?;
        // Canonicalize the temp prefix first: some OS test environments use
        // symlinked /tmp. The actual project path is still checked strictly.
        let root = temp.path().canonicalize()?;
        let library = root.join("library");
        let base = root.join("studies");
        fs::create_dir(&library)?;
        Ok((temp, library, base))
    }

    #[test]
    fn concurrent_authority_readers_do_not_revoke_each_other() -> Result<()> {
        let (_dir,library,base)=setup()?;
        let project=StudyProject::create(&base,&library,"Study","Concurrent readers")?;
        let expected=project.snapshot()?;
        let (read_lock,id)=open_checked_file(&project.root.join(LOCK_FILE),true)?;
        assert_eq!(id,project.lock_id);
        read_lock.try_lock_shared()?;
        assert_eq!(project.try_snapshot()?,expected);
        assert_eq!(project.snapshot()?,expected);
        assert_eq!(StudyProject::recover_snapshot(project.root())?,expected);
        project.with_reviewed_snapshot(&expected, || {
            assert_eq!(project.try_snapshot()?,expected);
            let (writer,_)=open_checked_file(&project.root.join(LOCK_FILE),true)?;
            assert!(matches!(writer.try_lock(),Err(fs::TryLockError::WouldBlock)));
            Ok(())
        })?;
        drop(read_lock);
        let exclusive=project.lock()?;
        assert!(project.try_snapshot().is_err(),"writer must exclude guard");
        drop(exclusive);
        assert_eq!(project.try_snapshot()?,expected);
        Ok(())
    }
    #[test]
    fn project_role_defaults_survive_reopen_and_only_assign_future_tasks()->Result<()>{
        use crate::study_scheduler::{StudyStore,TaskSpec};
        use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry};
        let(td,lib,base)=setup()?;let project=StudyProject::create(&base,&lib,"Roles","")?;
        let snapshot=project.snapshot()?;assert!(snapshot.agent_bindings.is_empty());
        let path=td.path().join("registry.json");let mut registry=AgentRegistry::load(&path)?;
        let one=AgentProfile::new("First".into(),lib.join("peer"))?;
        let two=AgentProfile::new("Second".into(),lib.join("peer"))?;
        registry.insert(one.clone())?;registry.insert(two.clone())?;registry.save(&path)?;
        let root=project.root().join("schedule");fs::create_dir(&root)?;let mut store=StudyStore::create(&root,"Roles","Test")?;
        let spec=|n:&str|TaskSpec{prompt_config:None, title:n.into(),prompt:"Study".into(),parent_id:None,dependencies:vec![]};
        let legacy=store.add_task_for_role(&project,&snapshot,&registry,StudyAgentRole::Executor,spec("Legacy"))?;
        let changes=StudyAgentRole::SELECTABLE.map(|r|(r,Some(one.clone())));
        let r=project.save_role_routing(&snapshot,0,&changes,&path)?;
        let original=r.selected(&snapshot,StudyAgentRole::Executor).unwrap();
        let old=store.add_task_for_role(&project,&snapshot,&registry,StudyAgentRole::Executor,spec("Before"))?;
        let r2=project.save_role_routing(&snapshot,r.revision,&[(StudyAgentRole::Executor,Some(two.clone()))],&path)?;
        let new=store.add_task_for_role(&project,&snapshot,&registry,StudyAgentRole::Executor,spec("After"))?;
        assert!(project.is_agent_binding_current(&snapshot.id,snapshot.generation,original));
        drop(store);let store=StudyStore::open(&root)?;let tasks=store.snapshot()?.tasks;
        assert!(tasks.iter().find(|t|t.id==legacy).unwrap().assigned_agent.is_none());
        let previous=tasks.iter().find(|t|t.id==old).unwrap().assigned_agent.as_ref().unwrap();
        assert_eq!(previous.profile_id,one.id);assert_eq!(previous.binding.as_ref().unwrap().0,original.id);
        assert_eq!(tasks.iter().find(|t|t.id==new).unwrap().assigned_agent.as_ref().unwrap().profile_id,two.id);
        let fresh=StudyProject::open(project.root(),&lib)?;assert_eq!(fresh.snapshot()?,snapshot);
        let read=fresh.role_routing()?;assert_eq!(read.revision,r2.revision);
        assert!(StudyAgentRole::SELECTABLE.into_iter().all(|role|read.new_assignment(&snapshot,&registry,role).unwrap().is_some()));
        let mut unavailable=registry.clone();unavailable.profiles.retain(|p|p.id!=two.id);
        assert!(read.new_assignment(&snapshot,&unavailable,StudyAgentRole::Executor).is_err());
        assert!(!read.candidates(&snapshot,&unavailable).iter().any(|p|p.role==StudyAgentRole::Executor));
        assert!(project.save_role_routing(&snapshot,r.revision,&[],&path).is_err());
        let mut next_revision=r2.revision;
        let start=std::sync::Barrier::new(2);
        std::thread::scope(|scope|->Result<()>{
            let reader=scope.spawn(|| {start.wait();for _ in 0..120{
                assert!(project.is_agent_binding_current(&snapshot.id,snapshot.generation,original));
            }});
            start.wait();for n in 0..12{
                let p=if n%2==0{&one}else{&two};
                next_revision=project.save_role_routing(&snapshot,next_revision,&[(StudyAgentRole::Executor,Some(p.clone()))],&path)?.revision;
            }
            reader.join().unwrap();Ok(())
        })?;
        Ok(())
    }
    #[test]
    fn study_role_eligibility_is_exact_without_rewriting_history()->Result<()>{
        use litshop_plugins::agent_profiles::{AgentProfile,AgentRoles};
        let(_td,library,base)=setup()?;
        let project=StudyProject::create(&base,&library,"Study","Roles")?;
        let mut profile=AgentProfile::new("Local".into(),library.join("synthetic-agent"))?;
        let snapshot=project.declare_agent(1,StudyAgentRole::Verifier,"Legacy verifier",&profile.id,&profile.name)?;
        let legacy=snapshot.agent_bindings[0].clone();
        assert!(legacy.role.allows_profile(&profile));
        assert_eq!(StudyAgentRole::SELECTABLE,[StudyAgentRole::Coordinator,StudyAgentRole::Executor,StudyAgentRole::Verifier,StudyAgentRole::Writer,StudyAgentRole::Reviewer,StudyAgentRole::Researcher]);
        profile.roles=AgentRoles{coordinator:false,executor:false,verifier:false,writer:false,reviewer:true,translator:false,assistant:false,researcher:false};
        assert!(!StudyAgentRole::Verifier.allows_profile(&profile)&&StudyAgentRole::Reviewer.allows_profile(&profile));
        assert!(!StudyAgentRole::Writer.allows_profile(&profile));
        profile.roles.verifier=true;profile.roles.reviewer=false;
        assert!(StudyAgentRole::Verifier.allows_profile(&profile)&&!StudyAgentRole::Reviewer.allows_profile(&profile));
        profile.roles.writer=true;profile.roles.verifier=false;
        assert!(StudyAgentRole::Writer.allows_profile(&profile)&&!StudyAgentRole::Verifier.allows_profile(&profile));
        assert!(!StudyAgentRole::Coordinator.allows_profile(&profile)&&!StudyAgentRole::Executor.allows_profile(&profile));
        assert!(!StudyAgentRole::Custom.allows_profile(&profile));
        profile.enabled=false;
        assert!(!legacy.role.allows_profile(&profile));
        assert_eq!(project.snapshot()?,snapshot,"eligibility must never rewrite role history");
        Ok(())
    }
    #[test]
    fn researcher_tool_ceiling_preserves_literature_and_plan_authority_but_not_execution(){
        use StudyAgentRole::*;
        assert!(Researcher.is_delegatable()&&!Coordinator.is_delegatable()&&!Custom.is_delegatable());
        for name in ["search_library","get_study_reference","write_workspace_file","add_note","search_public_literature",
            "read_reviewed_mcp_resource","complete","phase_report","task_descriptor"]{
            assert!(Researcher.allows_scheduled_tool(name),"{name}");
        }
        for name in ["run_program","background_exec","exec_workspace","ptc_fixture","call_reviewed_mcp_tool",
            "run_subagent","delegate_study_task","request_execution_secret"]{
            assert!(!Researcher.allows_scheduled_tool(name),"{name}");
        }
        // Other roles' actual tool decisions still depend on the separate
        // reviewed profile, lease and program-execution support.
        assert!(Executor.allows_scheduled_tool("run_program"));
    }
    #[test]
    fn independent_verifier_writer_reviewer_pools_keep_uuid_revision_and_exact_eligibility()->Result<()>{
        use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry,AgentRoleKind};
        let(_td,library,base)=setup()?;let project=StudyProject::create(&base,&library,"Five roles","Evidence")?;
        let mut profile=AgentProfile::new("Local".into(),library.join("provider"))?;
        let mut current=project.snapshot()?;
        for role in [StudyAgentRole::Verifier,StudyAgentRole::Writer,StudyAgentRole::Reviewer]{
            current=project.save_role_member(current.generation,None,role,&format!("{role:?}"),&profile.id,&profile.name,"",true)?;
        }
        assert_eq!(current.agent_bindings.iter().filter(|r|r.preferred).count(),3);
        let uuid_set=current.agent_bindings.iter().map(|b|b.id.clone()).collect::<BTreeSet<_>>();assert_eq!(uuid_set.len(),3);
        let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;
        let candidates=delegation_candidates(&current,&registry);assert_eq!(candidates.len(),3);
        for c in candidates{
            let b=current.agent_bindings.iter().find(|b|b.id==c.binding_id).unwrap();
            assert_eq!(c.binding_revision,b.revision);assert_eq!(c.profile_id,profile.id);assert_eq!(c.profile_revision,profile.revision);assert_eq!(c.role,b.role);
        }
        profile.roles.verifier=false;profile.roles.reviewer=false;profile.revision+=1;
        registry.update(profile.clone(),profile.revision-1)?;
        let candidates=delegation_candidates(&current,&registry);
        assert_eq!(candidates.len(),1);assert_eq!(candidates[0].role,StudyAgentRole::Writer);
        assert!(profile.allows_role(AgentRoleKind::Writer)&&!profile.allows_role(AgentRoleKind::Reviewer)&&profile.tool_ceiling().is_empty());
        assert_eq!(project.snapshot()?,current,"eligibility does not rewrite role history");
        Ok(())
    }
    #[test]
    fn role_pool_retains_multiple_members_one_default_and_exact_candidates()->Result<()> {
        use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry};
        let(_td,lib,base)=setup()?;
        let project=StudyProject::create(&base,&lib,"Study","")?;
        let a=AgentProfile::new("Statistics".into(),lib.join("a"))?;
        let b=AgentProfile::new("Replication".into(),lib.join("b"))?;
        let mut registry=AgentRegistry::default();registry.profiles.extend([a.clone(),b.clone()]);
        let add=|s:u64,role,name:&str,p:&AgentProfile,details:&str,pref|project.save_role_member(s,None,role,name,&p.id,&p.name,details,pref);
        let first=add(1,StudyAgentRole::Reviewer,"Statistics reviewer",&a,"Inspect sampling assumptions",true)?;
        let second=add(first.generation,StudyAgentRole::Reviewer,"Reproduce",&b,"Try a second method",true)?;
        let third=add(second.generation,StudyAgentRole::Executor,"Data analysis",&a,"Measure throughput",true)?;
        assert!(add(second.generation,StudyAgentRole::Reviewer,"Again",&b,"",false).is_err());
        assert!(add(third.generation,StudyAgentRole::Reviewer,"Duplicate",&b,"",false).is_err());
        let current=StudyProject::open(project.root(),&lib)?.snapshot()?;
        let pool=delegation_candidates(&current,&registry);
        assert_eq!(pool.len(),3);
        assert_eq!(pool[0].role,StudyAgentRole::Executor);
        assert!(pool[0].preferred && pool[1].preferred && !pool[2].preferred);
        assert_eq!(pool[1].purpose,"Try a second method");
        assert!(current.agent_bindings[0].revision>first.agent_bindings[0].revision);
        registry.profiles[1].roles.reviewer=false;
        assert_eq!(delegation_candidates(&current,&registry).len(),2);
        Ok(())
    }
    #[test]
    fn explicit_named_agents_persist_stable_bindings_and_fail_stale_or_duplicate()->Result<()>{
        let(_td,library,base)=setup()?;
        let project=StudyProject::create(&base,&library,"Study","")?;
        let initial=project.snapshot()?;
        assert!(initial.agent_bindings.is_empty());
        assert!(serde_json::to_value(&initial)?.get("agent_bindings").is_none());
        let one=project.declare_agent(initial.generation,StudyAgentRole::Coordinator,"Lead","profile-a","Codex")?;
        let lead=one.agent_bindings[0].id.clone();
        let two=project.declare_agent(one.generation,StudyAgentRole::Executor,"Experiment","profile-b","Codex:2")?;
        let three=project.declare_agent(two.generation,StudyAgentRole::Verifier,"Check","profile-a","Codex")?;
        assert_eq!(three.agent_bindings.len(),3);
        assert!(project.declare_agent(three.generation,StudyAgentRole::Reviewer,"lead","profile-c","Other").is_err());
        assert!(project.edit_agent(one.generation,&lead,StudyAgentRole::Coordinator,"Renamed","profile-b","Codex:2").is_err());
        let edited=project.edit_agent(three.generation,&lead,StudyAgentRole::Coordinator,"Renamed","profile-b","Codex:2")?;
        assert_eq!(edited.agent_bindings[0].id,lead);
        assert_eq!(edited.agent_bindings[0].revision,2);
        let retired=project.retire_agent(edited.generation,&lead)?;
        assert!(retired.agent_bindings[0].retired);
        assert_eq!(retired.agent_bindings[0].profile_id,"profile-b");
        assert!(project.edit_agent(retired.generation,&lead,StudyAgentRole::Coordinator,"Fallback","profile-a","Codex").is_err());
        assert_eq!(StudyProject::open(project.root(),&library)?.snapshot()?,retired);
        assert!(retired.references.is_empty());
        Ok(())
    }
    fn literature(id: &str, revision: u64) -> LiteratureSnapshot {
        LiteratureSnapshot {
            unit_id: id.to_owned(),
            revision,
            title: "Reproducible evidence".into(),
            doi: Some("10.1000/example".into()),
            url: Some("https://example.org/article".into()),
            creators: vec!["Wu, A".into()],
            date: Some("2026-12-29".into()),
            publication: Some("Example".into()),
            item_type: Some("journalArticle".into()),
            result_seal_sha256: None,
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn managed_workspace_review_binds_exact_workspace_and_rejects_replacement() -> Result<()> {
        // Linux workspace review intentionally rejects /tmp's permissive
        // ancestors, so use the same private current-directory fixture as
        // the workspace-specific test suite.
        let temp = tempfile::tempdir_in(std::env::current_dir()?)?;
        let root = temp.path().canonicalize()?;
        let library = root.join("library");
        fs::create_dir(&library)?;
        let project = StudyProject::create(&root.join("studies"), &library, "Bound", "")?;
        let review = project.review_workspace()?;
        assert_eq!(review.path(), project.workspace());
        assert_eq!(review.literature_root(), library.as_path());
        assert_eq!(review.project_id().to_string(), project.snapshot()?.id);
        assert!(review
            .approve(false, crate::study_workspace::WorkspaceRights::ALL)
            .is_err());
        assert!(!project.workspace().join(".litshop-workspace").exists());
        fs::rename(project.workspace(), project.root().join("old-workspace"))?;
        std::os::unix::fs::symlink(project.root(), project.workspace())?;
        assert!(project.review_workspace().is_err());
        Ok(())
    }

    #[test]
    fn public_create_link_refresh_missing_detach_replace_and_restart() -> Result<()> {
        let (_temp, library, base) = setup()?;
        let project = StudyProject::create(&base, &library, "Study A", "Reproduction\nworkflow")?;
        assert!(project.workspace().is_dir());
        assert!(validate_disjoint(project.root(), &library).is_ok());
        assert_eq!(
            list_project_paths(&base, &library)?,
            vec![project.root().to_owned()]
        );
        let one = literature(&Uuid::new_v4().to_string(), 1);
        let original = one.clone();
        let linked = project.link(1, one.clone())?;
        assert_eq!(linked.generation, 2);
        let ref_id = linked.references[0].id.clone();
        assert_eq!(linked.references[0].current().unwrap().literature, original);
        assert!(project.link(2, one.clone()).is_err());
        assert!(project
            .link(1, literature(&Uuid::new_v4().to_string(), 1))
            .is_err());
        let mut revision2 = one.clone();
        revision2.revision = 2;
        revision2.title = "Updated title".into();
        assert_eq!(
            project.refresh(2, &ref_id, revision2.clone())?.generation,
            3
        );
        assert!(project.refresh(3, &ref_id, one.clone()).is_err());
        // Missing observation retains exact DOI, URL and title from previous revision.
        let missing = project.mark_missing(3, &ref_id)?;
        assert_eq!(
            missing.references[0].current().unwrap().status,
            ReferenceStatus::Missing
        );
        assert_eq!(
            missing.references[0].current().unwrap().literature,
            revision2
        );
        assert_eq!(
            project.refresh(4, &ref_id, revision2.clone())?.generation,
            5
        );
        let detached = project.detach(5, &ref_id)?;
        assert_eq!(
            detached.references[0].current().unwrap().status,
            ReferenceStatus::Detached
        );
        let second = literature(&Uuid::new_v4().to_string(), 1);
        let replaced = project.replace(6, &ref_id, second.clone())?;
        let root = project.root().to_owned();
        let before = fs::read(root.join(STATE_FILE))?;
        drop(project);

        // Simulate the uncommitted temporary file left by interrupted write.
        fs::write(root.join(".study-pending-interrupted"), b"{ truncated")?;
        let reopened = StudyProject::open(&root, &library)?;
        assert_eq!(reopened.snapshot()?, replaced);
        assert_eq!(fs::read(root.join(STATE_FILE))?, before);
        assert!(root.join(".study-pending-interrupted").exists());
        let history = &replaced.references[0].history;
        assert_eq!(history.len(), 6);
        assert_eq!(history[0].literature, original);
        assert_eq!(history[5].literature, second);
        assert_eq!(history[5].event, ReferenceEvent::Replace);
        assert_eq!(history[3].status, ReferenceStatus::Attached);
        assert!(
            reopened.link(7, one.clone()).is_err(),
            "older revision must not relink"
        );
        let mut contradictory = revision2.clone();
        contradictory.title = "Changed without revision".into();
        assert!(reopened.link(7, contradictory).is_err());
        assert_eq!(
            reopened
                .update_metadata(7, "Renamed", "New details")?
                .generation,
            8
        );
        assert_eq!(reopened.snapshot()?.references, replaced.references);
        Ok(())
    }

    #[test]
    fn real_library_manifest_missing_after_delete_remains_citable() -> Result<()> {
        let (_temp, library, base) = setup()?;
        let mut lib = Library::open(&library)?;
        let unit_id = lib.create_with_metadata(
            "Actual Core source",
            BibMetadata {
                doi: Some("10.1001/research".into()),
                url: Some("https://example.org/paper".into()),
                creators: vec!["Authored source".into()],
                ..Default::default()
            },
        )?;
        let project = StudyProject::create(&base, &library, "Study", "")?;
        let created = lib.load(&unit_id)?;
        let snap = LiteratureSnapshot::from_manifest(&created)?;
        let linked = project.link(1, snap.clone())?;
        let reference = linked.references[0].id.clone();
        lib.delete(&unit_id)?;
        let deleted = lib.load(&unit_id)?;
        assert!(deleted.deleted);
        assert!(LiteratureSnapshot::from_manifest(&deleted).is_err());
        // Core source is no longer in the active catalog; the project does
        // not read it implicitly and preserves the explicit owner observation.
        drop(lib);
        let missing = project.mark_missing(2, &reference)?;
        drop(project);
        let reopened = StudyProject::open(&base.join(&missing.id), &library)?;
        let state = reopened.snapshot()?;
        assert_eq!(state.references[0].current().unwrap().literature, snap);
        assert_eq!(
            state.references[0].current().unwrap().status,
            ReferenceStatus::Missing
        );
        Ok(())
    }

    #[test]
    fn read_only_recovery_survives_moved_library_and_missing_workspace() -> Result<()> {
        let (temp, library, base) = setup()?;
        let project = StudyProject::create(&base, &library, "Study", "")?;
        let expected = project.link(1, literature(&Uuid::new_v4().to_string(), 1))?;
        let root = project.root().to_owned();
        let bytes = fs::read(root.join(STATE_FILE))?;
        let moved = temp.path().canonicalize()?.join("moved-library");
        fs::rename(&library, &moved)?;
        assert!(project.snapshot().is_err());
        assert!(StudyProject::open(&root, &library).is_err());
        assert_eq!(StudyProject::recover_snapshot(&root)?, expected);
        // Reopen against an explicitly selected new library location; no
        // automatic relinking and no metadata changes.
        let rebound = StudyProject::open(&root, &moved)?;
        assert_eq!(rebound.snapshot()?, expected);
        fs::rename(rebound.workspace(), root.join("old-workspace"))?;
        assert!(rebound.snapshot().is_err());
        assert!(StudyProject::open(&root, &moved).is_err());
        assert_eq!(StudyProject::recover_snapshot(&root)?, expected);
        assert_eq!(fs::read(root.join(STATE_FILE))?, bytes);
        assert!(!root.join(WORKSPACE_DIR).exists());
        Ok(())
    }

    #[test]
    fn actual_concurrent_writers_one_generation_wins() -> Result<()> {
        let (_temp, library, base) = setup()?;
        let project = StudyProject::create(&base, &library, "Study", "")?;
        let second = StudyProject::open(project.root(), &library)?;
        let barrier = Arc::new(Barrier::new(2));
        let a = barrier.clone();
        let worker = std::thread::spawn(move || {
            a.wait();
            second.update_metadata(1, "Worker", "A")
        });
        barrier.wait();
        let main_result = project.update_metadata(1, "Main", "B");
        let other_result = worker.join().unwrap();
        assert_ne!(main_result.is_ok(), other_result.is_ok());
        assert_eq!(project.snapshot()?.generation, 2);

        // Real held exclusive OS lock makes public snapshot fail boundedly.
        let held = project.lock()?;
        let started = Instant::now();
        assert!(project.snapshot().unwrap_err().to_string().contains("busy"));
        assert!(started.elapsed() < Duration::from_secs(3));
        drop(held);
        assert_eq!(project.snapshot()?.generation, 2);
        Ok(())
    }

    // Executed by the test runner only as a dedicated subprocess when requested.
    // exit() deliberately skips destructors while the OS lock is held.
    #[test]
    fn abrupt_exit_helper() -> Result<()> {
        let Some(root) = std::env::var_os("LITSHOP_TEST_STUDY_CRASH_ROOT") else {
            return Ok(());
        };
        let library = std::env::var_os("LITSHOP_TEST_STUDY_CRASH_LIBRARY")
            .context("missing fixture library")?;
        let project = StudyProject::open(Path::new(&root), Path::new(&library))?;
        let _held = project.lock()?;
        let mut abandoned = tempfile::Builder::new()
            .prefix(".study-pending-crash-")
            .tempfile_in(project.root())?;
        abandoned.write_all(b"{ incomplete transaction")?;
        abandoned.as_file().sync_all()?;
        std::process::exit(73)
    }

    #[test]
    fn actual_process_interruption_releases_lock_and_keeps_committed_state() -> Result<()> {
        let (_temp, library, base) = setup()?;
        let project = StudyProject::create(&base, &library, "Study", "")?;
        let old = project.snapshot()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "study_project::tests::abrupt_exit_helper",
                "--nocapture",
            ])
            .env("LITSHOP_TEST_STUDY_CRASH_ROOT", project.root())
            .env("LITSHOP_TEST_STUDY_CRASH_LIBRARY", &library)
            .status()?;
        assert_eq!(status.code(), Some(73));
        assert_eq!(project.snapshot()?, old);
        assert!(
            fs::read_dir(project.root())?.any(|entry| entry.is_ok_and(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with(".study-pending-crash-")))
        );
        assert_eq!(project.update_metadata(1, "Recovered", "")?.generation, 2);
        Ok(())
    }

    #[test]
    fn corruption_does_not_reset_or_promote_pending_state() -> Result<()> {
        let (_temp, library, base) = setup()?;
        let project = StudyProject::create(&base, &library, "Study", "")?;
        let root = project.root().to_owned();
        let before = fs::read(root.join(STATE_FILE))?;
        fs::write(root.join(".study-pending-valid"), &before)?;
        let mut forged: serde_json::Value = serde_json::from_slice(&before)?;
        forged["data"]["name"] = serde_json::Value::String("tampered".into());
        let damaged = serde_json::to_vec(&forged)?;
        fs::write(root.join(STATE_FILE), &damaged)?;
        assert!(project.snapshot().is_err());
        assert!(project.update_metadata(1, "Reset", "").is_err());
        assert!(StudyProject::open(&root, &library).is_err());
        assert_eq!(fs::read(root.join(STATE_FILE))?, damaged);
        assert_eq!(list_project_paths(&base, &library)?, vec![root.clone()]);
        fs::remove_file(root.join(STATE_FILE))?;
        assert!(StudyProject::open(&root, &library).is_err());
        assert!(!root.join(STATE_FILE).exists());
        assert!(root.join(".study-pending-valid").exists());
        let incomplete = base.join(Uuid::new_v4().to_string());
        fs::create_dir(&incomplete)?;
        assert!(list_project_paths(&base, &library)?.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_relationship_overlap_bad_metadata_duplicate_and_invalid_revisions() -> Result<()> {
        let (_temp, library, base) = setup()?;
        assert!(StudyProject::create(&library.join("studies"), &library, "Bad", "").is_err());
        assert!(StudyProject::create(library.parent().unwrap(), &library, "Bad", "").is_err());
        assert!(!library.join("studies").exists());
        assert!(StudyProject::create(&base, &library, "", "").is_err());
        let project = StudyProject::create(&base, &library, "Study", "")?;
        let id = Uuid::new_v4().to_string();
        let mut invalid = literature(&id, 0);
        assert!(project.link(1, invalid.clone()).is_err());
        invalid.revision = 1;
        invalid.url = Some("file:///private/record".into());
        assert!(project.link(1, invalid.clone()).is_err());
        invalid.url = Some("https://:".into());
        assert!(project.link(1, invalid.clone()).is_err());
        invalid.url = Some("https://user:secret@example.org/paper".into());
        assert!(project.link(1, invalid.clone()).is_err());
        invalid.url = None;
        invalid.doi = Some("DOI:invalid".into());
        assert!(project.link(1, invalid).is_err());
        let a = project.link(1, literature(&id, 1))?;
        let a_id = a.references[0].id.clone();
        let second_lit = literature(&Uuid::new_v4().to_string(), 1);
        let b = project.link(2, second_lit.clone())?;
        assert!(project.replace(3, &a_id, second_lit).is_err());
        assert_eq!(project.snapshot()?, b);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_hardlink_and_directory_change() -> Result<()> {
        use std::os::unix::fs::symlink;
        let (temp, library, base) = setup()?;
        let alias = temp.path().join("alias");
        symlink(&library, &alias)?;
        assert!(StudyProject::create(&alias.join("study"), &library, "Bad", "").is_err());
        let project = StudyProject::create(&base, &library, "Study", "")?;
        let path = project.root().join(STATE_FILE);
        let outside = temp.path().join("outside.json");
        fs::rename(&path, &outside)?;
        symlink(&outside, &path)?;
        assert!(project.snapshot().is_err());
        assert!(project.update_metadata(1, "Bad", "").is_err());
        fs::remove_file(&path)?;
        fs::hard_link(&outside, &path)?;
        assert!(project.snapshot().is_err());
        fs::remove_file(&outside)?;
        assert!(project.snapshot().is_ok());
        fs::rename(project.workspace(), project.root().join("old-workspace"))?;
        fs::create_dir(project.workspace())?;
        assert!(project.revalidate().is_err());
        assert!(project.snapshot().is_err());
        Ok(())
    }
}
