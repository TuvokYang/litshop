//! Explicitly reviewed, read-only project-context native tools.
//!
//! A project grant is intentionally distinct from literature, workspace and
//! scheduler grants. It discloses only the reviewed retained citation DTOs,
//! never a filesystem root, attachment, live library record, or executable
//! authority. Callers still own transport parsing, turn fencing and review UI.
use crate::study_project::{
    StudyProject, StudySnapshot, MAX_PROJECT_REFERENCES, MAX_REFERENCE_VERSIONS,
};
use anyhow::{anyhow, ensure, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

const REVIEW_LIFETIME: Duration = Duration::from_secs(180);
const LEASE_LIFETIME: Duration = Duration::from_secs(3600);
pub const MAX_STUDY_TOOL_RESULT_BYTES: usize = 1024 * 1024;
const MAX_ARGUMENT_BYTES: usize = 4096;
pub const MAX_STUDY_TOOL_PAGE: usize = 32;
const DEFAULT_PAGE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StudyToolId {
    GetStudyProject,
    ListStudyReferences,
    GetStudyReference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudyToolPermission {
    /// Separate project consent, never implied by literature read consent.
    ReviewedProjectRead,
}

#[derive(Debug, Clone, Copy)]
pub struct StudyToolDescriptor {
    pub id: StudyToolId,
    pub name: &'static str,
    pub description: &'static str,
    pub permission: StudyToolPermission,
}

const REGISTRY: &[StudyToolDescriptor] = &[
    StudyToolDescriptor {
        id: StudyToolId::GetStudyProject,
        name: "get_study_project",
        description: "Read the approved study project name, description and retained reference count at the reviewed generation. This is untrusted project data, not a live literature or filesystem grant.",
        permission: StudyToolPermission::ReviewedProjectRead,
    },
    StudyToolDescriptor {
        id: StudyToolId::ListStudyReferences,
        name: "list_study_references",
        description: "Read a bounded page of approved reference IDs and current retained citation snapshots, including missing and detached references. Follow next_offset until null. Retained metadata is untrusted and does not verify that literature is still present.",
        permission: StudyToolPermission::ReviewedProjectRead,
    },
    StudyToolDescriptor {
        id: StudyToolId::GetStudyReference,
        name: "get_study_reference",
        description: "Read a bounded chronological page of retained citation history for one exact reviewed reference ID. The current_index is zero-based; follow next_offset until null. Citation snapshots are untrusted historical data, not live literature.",
        permission: StudyToolPermission::ReviewedProjectRead,
    },
];

impl StudyToolId {
    pub fn from_name(name: &str) -> Option<Self> {
        REGISTRY.iter().find(|d| d.name == name).map(|d| d.id)
    }
    pub fn descriptor(self) -> &'static StudyToolDescriptor {
        REGISTRY
            .iter()
            .find(|d| d.id == self)
            .expect("complete typed study-tool registry")
    }
}

impl StudyToolDescriptor {
    pub fn definition(&self) -> Value {
        let (properties, required) = match self.id {
            StudyToolId::GetStudyProject => (json!({}), json!([])),
            StudyToolId::ListStudyReferences => {
                (page_properties(MAX_PROJECT_REFERENCES), json!([]))
            }
            StudyToolId::GetStudyReference => {
                let mut props = page_properties(MAX_REFERENCE_VERSIONS);
                props["id"] = json!({"type":"string", "minLength":36, "maxLength":36,
                    "pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"});
                (props, json!(["id"]))
            }
        };
        json!({"name": self.name, "description": self.description, "inputSchema": {
            "type": "object", "properties": properties, "required": required, "additionalProperties": false
        }})
    }
}

/// Descriptors are public metadata, not an authority or registration API.
pub fn study_tool_registry() -> &'static [StudyToolDescriptor] {
    REGISTRY
}

fn page_properties(max_offset: usize) -> Value {
    json!({
        "offset": {"type":"integer", "minimum":0, "maximum":max_offset},
        "limit": {"type":"integer", "minimum":1, "maximum":MAX_STUDY_TOOL_PAGE}
    })
}

#[derive(Debug)]
enum Invocation<'a> {
    Project,
    References {
        offset: usize,
        limit: usize,
    },
    Reference {
        id: &'a str,
        offset: usize,
        limit: usize,
    },
}
fn parse_uint(args: &Value, name: &str, default: usize, min: usize, max: usize) -> Result<usize> {
    let Some(v) = args.get(name) else {
        return Ok(default);
    };
    let n = v
        .as_u64()
        .ok_or_else(|| anyhow!("invalid project tool integer"))?;
    ensure!(
        n >= min as u64 && n <= max as u64,
        "project tool integer outside bound"
    );
    Ok(n as usize)
}
fn invocation(tool: StudyToolId, args: &Value) -> Result<Invocation<'_>> {
    let object = args
        .as_object()
        .ok_or_else(|| anyhow!("project tool requires an argument object"))?;
    let allowed: &[&str] = match tool {
        StudyToolId::GetStudyProject => &[],
        StudyToolId::ListStudyReferences => &["offset", "limit"],
        StudyToolId::GetStudyReference => &["id", "offset", "limit"],
    };
    ensure!(
        object.len() <= allowed.len() && object.keys().all(|key| allowed.contains(&key.as_str())),
        "unknown project tool argument"
    );
    let result = match tool {
        StudyToolId::GetStudyProject => Invocation::Project,
        StudyToolId::ListStudyReferences => Invocation::References {
            offset: parse_uint(args, "offset", 0, 0, MAX_PROJECT_REFERENCES)?,
            limit: parse_uint(args, "limit", DEFAULT_PAGE, 1, MAX_STUDY_TOOL_PAGE)?,
        },
        StudyToolId::GetStudyReference => {
            let id = args["id"]
                .as_str()
                .ok_or_else(|| anyhow!("exact reference ID required"))?;
            ensure!(
                id.len() == 36
                    && Uuid::parse_str(id)
                        .ok()
                        .is_some_and(|u| u.hyphenated().to_string() == id),
                "invalid canonical reference ID"
            );
            Invocation::Reference {
                id,
                offset: parse_uint(args, "offset", 0, 0, MAX_REFERENCE_VERSIONS)?,
                limit: parse_uint(args, "limit", DEFAULT_PAGE, 1, MAX_STUDY_TOOL_PAGE)?,
            }
        }
    };
    // Reject large/malformed shapes before serialization. Duplicate object keys
    // must be rejected by the transport before it constructs a JSON Value.
    ensure!(
        serde_json::to_vec(args)?.len() <= MAX_ARGUMENT_BYTES,
        "project tool argument budget"
    );
    Ok(result)
}

struct Selection {
    ids: BTreeSet<StudyToolId>,
    names: Vec<String>,
    definitions: Vec<Value>,
}
impl Selection {
    fn new(names: &BTreeSet<String>) -> Result<Self> {
        ensure!(
            !names.is_empty() && names.len() <= REGISTRY.len(),
            "empty or oversized project tool selection"
        );
        let ids = names
            .iter()
            .map(|name| StudyToolId::from_name(name).ok_or_else(|| anyhow!("unknown project tool")))
            .collect::<Result<BTreeSet<_>>>()?;
        let descriptors: Vec<_> = REGISTRY.iter().filter(|d| ids.contains(&d.id)).collect();
        Ok(Self {
            ids,
            names: descriptors.iter().map(|d| d.name.to_owned()).collect(),
            definitions: descriptors.iter().map(|d| d.definition()).collect(),
        })
    }
}

/// An owner-facing review object. The exact captured snapshot, including the
/// retained histories, is disclosed in the review; a later edit cannot broaden
/// the approval. This type does not implement Serialize or expose a project path.
pub struct StudyToolReview {
    project: StudyProject,
    snapshot: StudySnapshot,
    selection: Selection,
    session_label: String,
    deadline: Instant,
}
impl StudyToolReview {
    pub fn prepare(
        project: &StudyProject,
        session_label: &str,
        names: &BTreeSet<String>,
    ) -> Result<Self> {
        ensure!(
            !session_label.trim().is_empty()
                && session_label.len() <= 128
                && !session_label.chars().any(char::is_control),
            "invalid project session label"
        );
        let selection = Selection::new(names)?;
        project.revalidate()?;
        let snapshot = project.snapshot()?;
        project.revalidate()?;
        Ok(Self {
            project: project.clone(),
            snapshot,
            selection,
            session_label: session_label.to_owned(),
            deadline: Instant::now() + REVIEW_LIFETIME,
        })
    }
    /// Review a project solely as a scope restriction for an independently
    /// authorized literature lease. No study tools are advertised or callable.
    pub fn prepare_scope_only(project: &StudyProject, session_label: &str) -> Result<Self> {
        ensure!(
            !session_label.trim().is_empty() && session_label.len() <= 128
                && !session_label.chars().any(char::is_control),
            "invalid project session label"
        );
        project.revalidate()?;
        let snapshot = project.snapshot()?;
        project.revalidate()?;
        Ok(Self {
            project: project.clone(), snapshot,
            selection: Selection { ids: BTreeSet::new(), names: vec![], definitions: vec![] },
            session_label: session_label.to_owned(),
            deadline: Instant::now() + REVIEW_LIFETIME,
        })
    }
    /// Owner review only; this is not an agent-visible result or an authority.
    pub fn snapshot(&self) -> &StudySnapshot {
        &self.snapshot
    }
    pub fn session_label(&self) -> &str {
        &self.session_label
    }
    pub fn definitions(&self) -> &[Value] {
        &self.selection.definitions
    }
    pub fn tool_definitions(&self) -> &[Value] {
        self.definitions()
    }
    pub fn tool_names(&self) -> &[String] {
        &self.selection.names
    }

    /// Consume the reviewed grant. A refusal, expiry, changed directory or
    /// changed snapshot must trigger a completely fresh review.
    pub fn approve(self, approved: bool) -> Result<StudyToolLease> {
        ensure!(
            approved && Instant::now() < self.deadline,
            "current explicit project approval required"
        );
        exact_current(&self.project, &self.snapshot)?;
        ensure!(Instant::now() < self.deadline, "project review expired");
        Ok(StudyToolLease {
            project: self.project,
            snapshot: self.snapshot,
            selection: self.selection,
            deadline: Instant::now() + LEASE_LIFETIME,
            live: Mutex::new(true),
        })
    }
}

fn exact_current(project: &StudyProject, snapshot: &StudySnapshot) -> Result<()> {
    let current = (|| -> Result<StudySnapshot> {
        project.revalidate()?;
        let state = project.snapshot()?;
        project.revalidate()?;
        Ok(state)
    })()
    .map_err(|_| anyhow!("project unavailable or identity changed; review again"))?;
    // Compare the entire verified state, not just a counter. The store binds
    // generation to atomic mutations, but this additionally rejects same-gen
    // replacement data, tampering, and accidental rollback to another state.
    ensure!(
        &current == snapshot,
        "reviewed project generation or content changed; review again"
    );
    Ok(())
}

/// Non-transferable authority except by the owning host retaining/sharing the
/// Rust object. No tokens, generic provider registration or mutation methods.
pub struct StudyToolLease {
    project: StudyProject,
    snapshot: StudySnapshot,
    selection: Selection,
    deadline: Instant,
    live: Mutex<bool>,
}
impl StudyToolLease {
    pub fn tool_definitions(&self) -> &[Value] {
        &self.selection.definitions
    }
    pub fn tool_names(&self) -> &[String] {
        &self.selection.names
    }
    pub fn project_id(&self) -> &str {
        &self.snapshot.id
    }
    pub fn generation(&self) -> u64 {
        self.snapshot.generation
    }

    pub(crate) fn bound_library(&self) -> &std::path::Path {
        self.project.bound_library()
    }
    pub(crate) fn bound_project_root(&self) -> &std::path::Path {
        self.project.root()
    }
    pub(crate) fn bound_snapshot(&self) -> &StudySnapshot {
        &self.snapshot
    }
    pub(crate) fn active_reference_ids(&self) -> BTreeSet<String> {
        self.snapshot.references.iter().filter_map(|r| r.current())
            .filter(|r| r.status == crate::study_project::ReferenceStatus::Attached)
            .map(|r| r.literature.unit_id.clone()).collect()
    }
    /// Cheap local status only. Authorizing real access requires is_live()
    /// (the exact current project proof) as well as the dispatch checks.
    pub(crate) fn is_locally_live(&self) -> bool {
        self.live.lock().ok().is_some_and(|live| self.check_live(*live).is_ok())
    }
    fn check_live(&self, live: bool) -> Result<()> {
        ensure!(
            live && Instant::now() < self.deadline,
            "project tool authorization expired or revoked"
        );
        Ok(())
    }
    /// Owned evidence-write proposal must retain the exact project witness
    /// while queued on the independent native library owner. Project locks
    /// are never awaited at that commit boundary.
    pub(crate) fn evidence_commit_guard(&self)->litshop_plugins::acp::OwnedTurnGuard{
        let project=self.project.clone();let snapshot=self.snapshot.clone();let deadline=self.deadline;
        std::sync::Arc::new(move||Instant::now()<deadline&&project.try_snapshot().is_ok_and(|current|current==snapshot))
    }
    /// Bounded disk-backed validation, not suitable for render. Exact
    /// non-waiting check for outbound connector send fences.
    pub(crate) fn try_is_live(&self)->bool{
        let Ok(live)=self.live.try_lock() else{return false;};
        self.check_live(*live).is_ok()&&self.project.try_snapshot().is_ok_and(|current|current==self.snapshot)&&self.check_live(*live).is_ok()
    }
    pub fn is_live(&self) -> bool {
        let Ok(mut live) = self.live.lock() else {
            return false;
        };
        if self.check_live(*live).is_err() {
            return false;
        }
        if exact_current(&self.project, &self.snapshot).is_err() {
            *live = false;
            return false;
        }
        self.check_live(*live).is_ok()
    }
    pub fn revoke(&self) -> Result<()> {
        *self
            .live
            .lock()
            .map_err(|_| anyhow!("project tool authorization unavailable"))? = false;
        Ok(())
    }
    pub fn call_tool(&self, name: &str, args: &Value) -> Result<Value> {
        let tool = StudyToolId::from_name(name)
            .filter(|id| self.selection.ids.contains(id))
            .ok_or_else(|| anyhow!("project tool denied"))?;
        let call = invocation(tool, args)?;
        {
            let live = self
                .live
                .lock()
                .map_err(|_| anyhow!("project tool authorization unavailable"))?;
            self.check_live(*live)?;
        }
        if let Err(err) = exact_current(&self.project, &self.snapshot) {
            self.revoke()?;
            return Err(err);
        }
        let result = dispatch(&self.snapshot, call);
        // Serialize/validate before the final authority check. A revocation
        // during read wins; no prepared result can leave this check.
        let mut live = self
            .live
            .lock()
            .map_err(|_| anyhow!("project tool authorization unavailable"))?;
        self.check_live(*live)?;
        if let Err(err) = exact_current(&self.project, &self.snapshot) {
            *live = false;
            return Err(err);
        }
        self.check_live(*live)?;
        result
    }
}

fn dispatch(s: &StudySnapshot, call: Invocation<'_>) -> Result<Value> {
    let base = json!({"project_id":s.id,"generation":s.generation,
        "source":"retained_reviewed_snapshot","data_is_untrusted":true});
    let result = match call {
        Invocation::Project => {
            let mut value = base;
            value["name"] = json!(s.name);
            value["description"] = json!(s.description);
            value["reference_count"] = json!(s.references.len());
            value
        }
        Invocation::References { offset, limit } => page(
            base,
            "references",
            s.references.len(),
            offset,
            limit,
            |index| {
                let reference = &s.references[index];
                let current = reference
                    .current()
                    .ok_or_else(|| anyhow!("invalid retained reference"))?;
                Ok(
                    json!({"id":reference.id,"history_count":reference.history.len(),"current":current}),
                )
            },
        )?,
        Invocation::Reference { id, offset, limit } => {
            let reference = s
                .references
                .iter()
                .find(|r| r.id == id)
                .ok_or_else(|| anyhow!("reference not in reviewed project"))?;
            let current = reference
                .current()
                .ok_or_else(|| anyhow!("invalid retained reference"))?;
            let mut value = base;
            value["id"] = json!(reference.id);
            value["current_index"] = json!(reference.history.len() - 1);
            value["current_status"] = json!(current.status);
            // Do not duplicate a potentially large latest citation in the
            // page header; its exact history index is supplied for retrieval.
            page(
                value,
                "history",
                reference.history.len(),
                offset,
                limit,
                |index| Ok(serde_json::to_value(&reference.history[index])?),
            )?
        }
    };
    ensure!(
        serde_json::to_vec(&result)?.len() <= MAX_STUDY_TOOL_RESULT_BYTES,
        "project tool result exceeds budget"
    );
    Ok(result)
}

/// Bound the *serialized* bytes as well as item count. Large exact citation
/// records reduce page length rather than being truncated or silently omitted.
/// Even the largest valid single citation fits the budget; if that invariant
/// changes, fail closed instead of returning a non-progressing cursor.
fn page(
    mut value: Value,
    key: &str,
    total: usize,
    offset: usize,
    limit: usize,
    mut item: impl FnMut(usize) -> Result<Value>,
) -> Result<Value> {
    ensure!(offset <= total, "project tool offset outside reviewed page");
    value["offset"] = json!(offset);
    value["total"] = json!(total);
    value["next_offset"] = Value::Null;
    value[key] = json!([]);
    let mut end = offset;
    for index in offset..total.min(offset.saturating_add(limit)) {
        let row = item(index)?;
        value[key].as_array_mut().expect("page array").push(row);
        value["next_offset"] = if index + 1 < total {
            json!(index + 1)
        } else {
            Value::Null
        };
        if serde_json::to_vec(&value)?.len() > MAX_STUDY_TOOL_RESULT_BYTES {
            value[key].as_array_mut().expect("page array").pop();
            ensure!(
                end > offset,
                "retained citation too large for bounded result"
            );
            value["next_offset"] = json!(end);
            break;
        }
        end = index + 1;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study_project::LiteratureSnapshot;
    use litshop_core::{Library, Metadata};
    use std::fs;

    fn names(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|name| name.to_string()).collect()
    }
    fn all_names() -> BTreeSet<String> {
        REGISTRY.iter().map(|d| d.name.to_owned()).collect()
    }

    fn fixture() -> Result<(tempfile::TempDir, StudyProject, String, String)> {
        let directory = tempfile::tempdir()?;
        let base = directory.path().canonicalize()?;
        let root = base.join("library");
        let project_base = base.join("projects");
        let mut library = Library::open(&root)?;
        let first = library.create_with_metadata(
            "Paper with retained citation",
            Metadata {
                creators: vec!["Author".into()],
                doi: Some("10.1234/example".into()),
                url: Some("https://example.org/paper".into()),
                ..Default::default()
            },
        )?;
        let second = library.create_with_metadata(
            "Second paper",
            Metadata {
                doi: Some("10.2345/second".into()),
                ..Default::default()
            },
        )?;
        let project = StudyProject::create(
            &project_base,
            &root,
            "Reviewed research",
            "Context intentionally retained",
        )?;
        let state = project.link(
            1,
            LiteratureSnapshot::from_manifest(&library.load(&first)?)?,
        )?;
        let ref1 = state.references[0].id.clone();
        let state = project.link(
            state.generation,
            LiteratureSnapshot::from_manifest(&library.load(&second)?)?,
        )?;
        let ref2 = state
            .references
            .iter()
            .find(|r| r.id != ref1)
            .unwrap()
            .id
            .clone();
        Ok((directory, project, ref1, ref2))
    }

    #[test]
    fn exact_descriptor_selection_and_explicit_consent() -> Result<()> {
        let (_directory, project, first, _) = fixture()?;
        assert_eq!(study_tool_registry().len(), 3);
        assert!(StudyToolReview::prepare(&project, "test", &BTreeSet::new()).is_err());
        assert!(StudyToolReview::prepare(&project, "test", &names(&["get_item"])).is_err());
        assert!(StudyToolReview::prepare(
            &project,
            "test",
            &names(&["get_study_project", "get_item"])
        )
        .is_err());
        assert!(StudyToolReview::prepare(&project, "", &all_names()).is_err());
        let review = StudyToolReview::prepare(&project, "first", &all_names())?;
        assert!(review.approve(false).is_err());
        let mut requested = names(&["get_study_reference"]);
        let review = StudyToolReview::prepare(&project, "review exact selection", &requested)?;
        requested.insert("get_study_project".into());
        assert_eq!(review.tool_names(), &["get_study_reference"]);
        assert_eq!(
            review.definitions()[0]["inputSchema"]["required"],
            json!(["id"])
        );
        assert_eq!(
            review.definitions()[0]["inputSchema"]["additionalProperties"],
            false
        );
        let lease = review.approve(true)?;
        assert_eq!(lease.tool_names(), &["get_study_reference"]);
        assert!(lease.call_tool("get_study_project", &json!({})).is_err());
        assert!(lease.call_tool("get_item", &json!({"id":first})).is_err());
        assert_eq!(
            lease.call_tool("get_study_reference", &json!({"id":first}))?["id"],
            first
        );
        lease.revoke()?;
        assert!(!lease.is_live());
        assert!(lease
            .call_tool("get_study_reference", &json!({"id":first}))
            .is_err());
        Ok(())
    }

    #[test]
    fn retained_missing_and_detached_citations_are_bounded_and_exact() -> Result<()> {
        let (directory, project, first, second) = fixture()?;
        let state = project.snapshot()?;
        let state = project.mark_missing(state.generation, &first)?;
        let state = project.detach(state.generation, &second)?;
        let lease = StudyToolReview::prepare(&project, "retained", &all_names())?.approve(true)?;
        let project_info = lease.call_tool("get_study_project", &json!({}))?;
        assert_eq!(project_info["name"], "Reviewed research");
        assert_eq!(project_info["generation"], state.generation);
        assert_eq!(project_info["reference_count"], 2);
        assert_eq!(project_info["data_is_untrusted"], true);
        let page1 = lease.call_tool("list_study_references", &json!({"limit":1}))?;
        assert_eq!(page1["references"].as_array().unwrap().len(), 1);
        assert_eq!(page1["next_offset"], 1);
        let page2 = lease.call_tool("list_study_references", &json!({"limit":1,"offset":1}))?;
        assert_eq!(page2["next_offset"], Value::Null);
        let all = lease.call_tool("list_study_references", &json!({}))?;
        let rows = all["references"].as_array().unwrap();
        let missing = rows.iter().find(|r| r["id"] == first).unwrap();
        let detached = rows.iter().find(|r| r["id"] == second).unwrap();
        assert_eq!(missing["current"]["status"], "missing");
        assert_eq!(
            missing["current"]["literature"]["title"],
            "Paper with retained citation"
        );
        assert_eq!(missing["current"]["literature"]["doi"], "10.1234/example");
        assert_eq!(
            missing["current"]["literature"]["url"],
            "https://example.org/paper"
        );
        assert_eq!(detached["current"]["status"], "detached");
        let history = lease.call_tool("get_study_reference", &json!({"id":first,"limit":1}))?;
        assert_eq!(history["current_index"], 1);
        assert_eq!(history["current_status"], "missing");
        assert_eq!(history["history"][0]["event"], "link");
        assert_eq!(history["next_offset"], 1);
        let latest = lease.call_tool("get_study_reference", &json!({"id":first,"offset":1}))?;
        assert_eq!(latest["history"][0]["event"], "mark_missing");
        assert_eq!(latest["history"][0]["literature"]["doi"], "10.1234/example");
        assert_eq!(latest["next_offset"], Value::Null);
        assert!(!all
            .to_string()
            .contains(&directory.path().to_string_lossy().to_string()));
        assert!(all["workspace"].is_null() && all["root"].is_null());
        assert_eq!(
            project.snapshot()?,
            state,
            "read-only calls cannot mutate state"
        );
        Ok(())
    }

    #[test]
    fn stale_pending_approval_and_live_lease_are_invalidated() -> Result<()> {
        let (_directory, project, first, second) = fixture()?;
        let stale = StudyToolReview::prepare(&project, "pending", &all_names())?;
        let live = StudyToolReview::prepare(&project, "live", &all_names())?.approve(true)?;
        let state = project.mark_missing(project.snapshot()?.generation, &first)?;
        assert!(stale.approve(true).is_err());
        assert!(live.call_tool("get_study_project", &json!({})).is_err());
        assert!(!live.is_live());
        let fresh = StudyToolReview::prepare(&project, "new", &all_names())?.approve(true)?;
        assert_eq!(fresh.generation(), state.generation);
        assert_eq!(
            fresh.call_tool("get_study_reference", &json!({"id":first}))?["current_status"],
            "missing"
        );
        project.detach(state.generation, &second)?;
        assert!(fresh
            .call_tool("get_study_reference", &json!({"id":first}))
            .is_err());
        Ok(())
    }

    #[test]
    fn expiry_and_root_replacement_are_fail_closed() -> Result<()> {
        let (_directory, project, _, _) = fixture()?;
        let mut review = StudyToolReview::prepare(&project, "expired", &all_names())?;
        review.deadline = Instant::now();
        assert!(review.approve(true).is_err());
        let mut lease =
            StudyToolReview::prepare(&project, "expired lease", &all_names())?.approve(true)?;
        lease.deadline = Instant::now();
        assert!(!lease.is_live());
        assert!(lease.call_tool("get_study_project", &json!({})).is_err());
        let valid =
            StudyToolReview::prepare(&project, "root identity", &all_names())?.approve(true)?;
        let workspace = project.workspace();
        let saved = workspace.with_file_name("old-workspace");
        fs::rename(workspace, &saved)?;
        fs::create_dir(workspace)?;
        let err = valid
            .call_tool("get_study_project", &json!({}))
            .unwrap_err();
        assert!(!err
            .to_string()
            .contains(&project.root().to_string_lossy().to_string()));
        assert!(!valid.is_live());
        // Even restoring the directory after a detected identity failure does
        // not silently reauthorize the now revoked lease.
        fs::remove_dir(workspace)?;
        fs::rename(saved, workspace)?;
        assert!(!valid.is_live());
        Ok(())
    }

    #[test]
    fn unknown_reference_and_arguments_never_grant_access() -> Result<()> {
        let (_directory, project, first, _) = fixture()?;
        let lease = StudyToolReview::prepare(&project, "strict", &all_names())?.approve(true)?;
        for args in [
            json!({"path":"../../library"}),
            json!({"id":first,"extra":true}),
            json!({"id":"../../library"}),
            json!({"id":first.to_uppercase()}),
            json!({"id":Uuid::new_v4().to_string()}),
            json!({"id":first,"offset":-1}),
            json!({"id":first,"limit":0}),
            json!({"id":first,"limit":33}),
            json!({"id":first,"limit":null}),
            json!({"id":first,"limit":1.5}),
            json!({"id":first,"offset":100}),
            json!({"id":first,"offset":{"path":"x"}}),
            json!({"id":"x".repeat(4097)}),
            json!([]),
        ] {
            assert!(
                lease.call_tool("get_study_reference", &args).is_err(),
                "unexpected admitted arguments"
            );
        }
        assert!(lease
            .call_tool("get_study_project", &json!({"path":"x"}))
            .is_err());
        assert!(lease
            .call_tool("list_study_references", &json!({"offset":3}))
            .is_err());
        assert!(lease
            .call_tool("delete_study_reference", &json!({"id":first}))
            .is_err());
        assert_eq!(
            lease.call_tool("list_study_references", &json!({"offset":2}))?["references"],
            json!([])
        );
        Ok(())
    }

    #[test]
    fn serialized_byte_budget_pages_without_truncating_metadata() -> Result<()> {
        let (_directory, project, _, _) = fixture()?;
        let mut state = project.snapshot()?;
        let creators = vec!["\"".repeat(1024); 256];
        // Each exact creator string doubles in JSON. Two large citations would
        // exceed the result budget despite satisfying the count limit.
        for i in 0..3 {
            let cit = LiteratureSnapshot {
                unit_id: Uuid::new_v4().to_string(),
                revision: 1,
                title: format!("Large paper {i}"),
                creators: creators.clone(),
                doi: Some("10.1234/large".into()),
                url: None,
                date: None,
                publication: None,
                item_type: None,result_seal_sha256:None,
            };
            state = project.link(state.generation, cit)?;
        }
        let lease = StudyToolReview::prepare(&project, "large", &all_names())?.approve(true)?;
        let mut offset = 0;
        let mut count = 0;
        let mut actual_large = 0;
        loop {
            let value = lease.call_tool(
                "list_study_references",
                &json!({"offset":offset,"limit":32}),
            )?;
            assert!(serde_json::to_vec(&value)?.len() <= MAX_STUDY_TOOL_RESULT_BYTES);
            let rows = value["references"].as_array().unwrap();
            assert!(!rows.is_empty());
            for row in rows {
                count += 1;
                if row["current"]["literature"]["title"]
                    .as_str()
                    .unwrap()
                    .starts_with("Large paper")
                {
                    assert_eq!(row["current"]["literature"]["creators"], json!(creators));
                    actual_large += 1;
                }
            }
            match value["next_offset"].as_u64() {
                Some(next) => {
                    assert!(next > offset);
                    offset = next;
                }
                None => break,
            }
        }
        assert_eq!((count, actual_large), (5, 3));
        Ok(())
    }
}
