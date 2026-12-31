//! Independently owner-selected candidate literature and exact project
//! reference mutations. Never inherits whole-library or attached-only
//! literature authority. A successful association change exhausts this
//! project-generation lease; continuing requires a new owner review.
use crate::study_project::{LiteratureSnapshot, ReferenceEvent, StudyProject, StudySnapshot};
use anyhow::{ensure, Context, Result};
use litshop_core::{LibraryReader, UnitManifest};
use crate::research_result_tools as results;
use litshop_plugins::reference_wire::{self, ReferenceCommitReceipt, ReferenceInvocation};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_CANDIDATES: usize = 16;
const MAX_REVIEW: usize = 112 * 1024;
const REVIEW_TTL: Duration = Duration::from_secs(180);
const CALL_TTL: Duration = Duration::from_secs(90);
const LEASE_TTL: Duration = Duration::from_secs(3600);

/// Only the newly added result operations use this narrower classification.
/// Never call this after reference publication or receipt generation.
fn result_preflight<T>(name:&str,result:Result<T>)->Result<T>{
    if matches!(name,"search_research_results"|"read_research_result"|"link_research_result"){
        result.map_err(|_|litshop_plugins::acp::native_research_denied())
    }else{result}
}

#[derive(Clone, Copy, Debug)]
pub struct ReferenceToolDescriptor {
    pub name: &'static str,
    pub requires_write: bool,
    pub description: &'static str,
}
const REGISTRY:&[ReferenceToolDescriptor]=&[
    ReferenceToolDescriptor{name:"search_research_results",requires_write:false,description:"Search selected sealed research results by title. Returns exact result unit, revision and seal identifiers; no workspace traversal."},
    ReferenceToolDescriptor{name:"read_research_result",requires_write:false,description:"Read a selected sealed result's manifest file list, retained references, completed tasks, TODOs, or a bounded exact attachment byte range."},
    ReferenceToolDescriptor{name:"link_research_result",requires_write:true,description:"Link one exact sealed research result to this research as retained evidence. No files are copied."},
    ReferenceToolDescriptor{name:"list_study_reference_candidates",requires_write:false,description:"List citation metadata only for independently owner-selected existing literature units at their reviewed revisions. No whole-library search, file paths, attachments or network. DOI/URL/title are untrusted reference data."},
    ReferenceToolDescriptor{name:"link_study_reference",requires_write:true,description:"Propose linking one exact previously selected candidate literature unit to the bound project at current project and candidate revisions. Separate owner confirmation, history retained, no library writes; success ends this project-generation grant and requires new approval."},
    ReferenceToolDescriptor{name:"replace_study_reference",requires_write:true,description:"Propose replacing one exact bound project reference lineage with a different independently selected literature unit at exact current revisions. Full prior DOI/URL/title/metadata history is preserved. Separate owner confirmation, no library deletion/network/automatic import; success ends this project-generation grant."},
];
pub fn study_reference_tool_registry() -> &'static [ReferenceToolDescriptor] {
    REGISTRY
}
impl ReferenceToolDescriptor {
    pub fn definition(&self) -> Value {
        let id = json!({"type":"string","minLength":36,"maxLength":36,"pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"});
        let revision = json!({"type":"integer","minimum":1});
        let (props, required) = match self.name {
            "search_research_results" => (json!({"query":{"type":"string","maxLength":512},"offset":{"type":"integer","minimum":0,"maximum":16},"limit":{"type":"integer","minimum":1,"maximum":16}}),vec!["query","offset","limit"]),
            "read_research_result" => (json!({"unit_id":id,"expected_literature_revision":revision,"seal_sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"},"section":{"enum":["manifest","references","tasks","todos","file"]},"attachment_id":{"anyOf":[id,{"type":"null"}]},"offset":{"type":"integer","minimum":0,"maximum":536870912},"limit":{"type":"integer","minimum":1,"maximum":32768}}),vec!["unit_id","expected_literature_revision","seal_sha256","section","attachment_id","offset","limit"]),
            "link_research_result" => (json!({"expected_project_generation":revision,"unit_id":id,"expected_literature_revision":revision,"seal_sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"}}),vec!["expected_project_generation","unit_id","expected_literature_revision","seal_sha256"]),
            "list_study_reference_candidates" => (
                json!({"offset":{"type":"integer","minimum":0,"maximum":16},"limit":{"type":"integer","minimum":1,"maximum":16}}),
                vec!["offset", "limit"],
            ),
            "link_study_reference" => (
                json!({"expected_project_generation":revision,"unit_id":id,"expected_literature_revision":revision}),
                vec![
                    "expected_project_generation",
                    "unit_id",
                    "expected_literature_revision",
                ],
            ),
            _ => (
                json!({"expected_project_generation":revision,"reference_id":id,"unit_id":id,"expected_literature_revision":revision}),
                vec![
                    "expected_project_generation",
                    "reference_id",
                    "unit_id",
                    "expected_literature_revision",
                ],
            ),
        };
        json!({"name":self.name,"description":self.description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}})
    }
}
#[derive(Clone)]
struct Candidate {
    literature: LiteratureSnapshot,
    digest: [u8; 32],
}
fn manifest_digest(m: &UnitManifest) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(m)?).into())
}
impl Candidate {
    fn from_manifest(m: &UnitManifest) -> Result<Self> {
        Ok(Self {
            literature: LiteratureSnapshot::from_manifest(m)?,
            digest: manifest_digest(m)?,
        })
    }
    fn current(&self, reader: &LibraryReader) -> Result<UnitManifest> {
        let m = reader
            .load_many_exact(
                &[(self.literature.unit_id.clone(), self.literature.revision)],
                None,
                None,
            )?
            .pop()
            .context("reviewed candidate missing")?;
        ensure!(
            manifest_digest(&m)? == self.digest
                && LiteratureSnapshot::from_manifest(&m)? == self.literature,
            "reviewed candidate revision or metadata changed"
        );
        Ok(m)
    }
}
fn project_current(project: &StudyProject, snapshot: &StudySnapshot) -> bool {
    project.revalidate().is_ok()
        && project
            .try_snapshot()
            .is_ok_and(|current| &current == snapshot)
        && project.revalidate().is_ok()
}
pub struct StudyReferenceReview {
    project: StudyProject,
    snapshot: StudySnapshot,
    candidates: BTreeMap<String, Candidate>,
    label: String,
    names: Vec<String>,
    definitions: Vec<Value>,
    owner: Value,
    deadline: Instant,
}
pub struct StudyReferenceCallReview {
    label: String,
    payload: Value,
    deadline: Instant,
}
impl StudyReferenceCallReview {
    pub fn session_label(&self) -> &str {
        &self.label
    }
    pub fn payload(&self) -> &Value {
        &self.payload
    }
    pub fn deadline(&self) -> Instant {
        self.deadline
    }
}
/// Local-only receipt notice, never automatically forwarded to another scope
/// or used as authority. Project history independently retains the event.
#[derive(Clone, Debug)]
pub struct StudyReferenceCommitNotice {
    pub session_label: String,
    pub project_id: String,
    pub operation: String,
    pub receipt: ReferenceCommitReceipt,
}
type Owner = dyn Fn(StudyReferenceCallReview) -> Result<bool> + Send + Sync;
type Observer = dyn Fn(StudyReferenceCommitNotice) + Send + Sync;
impl StudyReferenceReview {
    pub fn prepare(
        project: &StudyProject,
        label: &str,
        selected_ids: &BTreeSet<String>,
        names: &BTreeSet<String>,
    ) -> Result<Self> {
        ensure!(
            !label.trim().is_empty() && label.len() <= 128 && !label.chars().any(char::is_control),
            "invalid reference session label"
        );
        ensure!(
            !names.is_empty() && names.iter().all(|n| reference_wire::is_reference_tool(n)),
            "invalid reference selection"
        );
        ensure!(
            (1..=MAX_CANDIDATES).contains(&selected_ids.len()),
            "Select 1–16 exact literature candidates before review"
        );
        let snapshot = project.snapshot()?;
        let reader = LibraryReader::open(project.bound_library())?;
        // Only already owner-selected identities are read, never a whole
        // library search or project-scope widening.
        let expected = selected_ids
            .iter()
            .map(|id| {
                ensure!(
                    uuid::Uuid::parse_str(id).is_ok_and(|u| !u.is_nil() && u.to_string() == *id),
                    "invalid candidate UUID"
                );
                let m = reader.load(id)?;
                ensure!(!m.deleted && m.id == *id, "candidate unavailable");
                Ok((id.clone(), m.revision))
            })
            .collect::<Result<Vec<_>>>()?;
        let manifests = reader.load_many_exact(&expected, None, None)?;
        ensure!(
            manifests.len() == expected.len(),
            "candidate selection changed"
        );
        let mut candidates = BTreeMap::new();
        for (m, (id, rev)) in manifests.iter().zip(expected) {
            ensure!(
                m.id == id && m.revision == rev && selected_ids.contains(&id),
                "candidate identity changed"
            );
            candidates.insert(id, Candidate::from_manifest(m)?);
        }
        ensure!(
            project_current(project, &snapshot),
            "reviewed reference project changed"
        );
        let definitions = REGISTRY
            .iter()
            .filter(|d| names.contains(d.name))
            .map(ReferenceToolDescriptor::definition)
            .collect::<Vec<_>>();
        let names = definitions
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        let owner = json!({"project_id":snapshot.id,"project_name":snapshot.name,"generation":snapshot.generation,
            "candidate_scope":"explicit_selected_existing_units_only","candidates":candidates.values().map(|c|&c.literature).collect::<Vec<_>>(),
            "tools":names,"per_mutation_confirmation":true,"history_preserved":true,"library_unchanged":true,
            "successful_mutation_ends_project_grant":true});
        ensure!(
            serde_json::to_vec(&owner)?.len() <= MAX_REVIEW,
            "exact candidate review exceeds display budget"
        );
        Ok(Self {
            project: project.clone(),
            snapshot,
            candidates,
            label: label.into(),
            names,
            definitions,
            owner,
            deadline: Instant::now() + REVIEW_TTL,
        })
    }
    pub fn owner_scope(&self) -> &Value {
        &self.owner
    }
    pub fn tool_names(&self) -> &[String] {
        &self.names
    }
    pub fn tool_definitions(&self) -> &[Value] {
        &self.definitions
    }
    pub fn project_snapshot(&self) -> &StudySnapshot {
        &self.snapshot
    }
    pub fn approve(
        self,
        approved: bool,
        owner: impl Fn(StudyReferenceCallReview) -> Result<bool> + Send + Sync + 'static,
        observer: impl Fn(StudyReferenceCommitNotice) + Send + Sync + 'static,
    ) -> Result<StudyReferenceLease> {
        ensure!(
            approved
                && Instant::now() < self.deadline
                && project_current(&self.project, &self.snapshot),
            "reference scope review unavailable"
        );
        let reader = LibraryReader::open(self.project.bound_library())?;
        for candidate in self.candidates.values() {
            candidate.current(&reader)?;
        }
        ensure!(
            Instant::now() < self.deadline && project_current(&self.project, &self.snapshot),
            "reference scope changed during approval"
        );
        Ok(StudyReferenceLease {
            project: self.project,
            snapshot: self.snapshot,
            candidates: self.candidates,
            label: self.label,
            names: self.names,
            definitions: self.definitions,
            owner: Box::new(owner),
            observer: Box::new(observer),
            deadline: Instant::now() + LEASE_TTL,
            revoked: AtomicBool::new(false),
        })
    }
}
pub struct StudyReferenceLease {
    project: StudyProject,
    snapshot: StudySnapshot,
    candidates: BTreeMap<String, Candidate>,
    label: String,
    names: Vec<String>,
    definitions: Vec<Value>,
    owner: Box<Owner>,
    observer: Box<Observer>,
    deadline: Instant,
    revoked: AtomicBool,
}
impl StudyReferenceLease {
    pub fn tool_names(&self) -> &[String] {
        &self.names
    }
    pub fn tool_definitions(&self) -> &[Value] {
        &self.definitions
    }
    pub(crate) fn bound_project_root(&self) -> &Path {
        self.project.root()
    }
    pub(crate) fn bound_library(&self) -> &Path {
        self.project.bound_library()
    }
    pub(crate) fn bound_snapshot(&self) -> &StudySnapshot {
        &self.snapshot
    }
    pub fn is_live(&self) -> bool {
        !self.revoked.load(Ordering::Acquire) && Instant::now() < self.deadline
    }
    pub fn authorized(&self) -> bool {
        self.is_live() && project_current(&self.project, &self.snapshot) && self.is_live()
    }
    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
    pub fn call_tool(&self, name: &str, args: &Value) -> Result<Value> {
        self.call_with_guards(name, args, &|| true, &|| true)
    }
    pub(crate) fn call_with_guards(
        &self,
        name: &str,
        args: &Value,
        turn: &dyn Fn() -> bool,
        session: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let invocation=result_preflight(name,(||->Result<_>{
            ensure!(
                self.names.iter().any(|n| n == name) && turn() && session() && self.authorized(),
                "reference scope unavailable"
            );
            reference_wire::parse(name,args)
        })())?;
        match invocation {
            ReferenceInvocation::SearchResults{query,offset,limit}=>result_preflight(name,(||->Result<Value>{
                let reader=LibraryReader::open(self.project.bound_library())?;
                let mut items=Vec::new();
                for c in self.candidates.values().filter(|c|c.literature.result_seal_sha256.is_some()){
                    ensure!(turn()&&session()&&self.authorized(),"result search revoked");
                    let m=c.current(&reader)?;
                    let manifest=results::checked_manifest(&m,c.literature.result_seal_sha256.as_deref().unwrap())?;
                    if c.literature.title.to_lowercase().contains(&query.to_lowercase()){
                        items.push(results::summary(&manifest,c.literature.result_seal_sha256.as_deref().unwrap()));
                    }
                }
                ensure!(offset<=items.len(),"result page offset invalid");
                let total=items.len();
                let page=items.into_iter().skip(offset).take(limit).collect::<Vec<_>>();
                let end=offset+page.len();
                ensure!(turn()&&session()&&self.authorized(),"result search revoked");
                results::bounded(json!({"items":page,"total":total,"next_offset":(end<total).then_some(end),"data_is_untrusted":true}))
            })()),
            ReferenceInvocation::ReadResult{unit_id,revision,seal,section,attachment_id,offset,limit}=>result_preflight(name,(||->Result<Value>{
                let c=self.candidates.get(&unit_id).context("result outside reviewed selection")?;
                ensure!(c.literature.revision==revision&&c.literature.result_seal_sha256.as_deref()==Some(seal.as_str()),"result identity changed");
                let reader=LibraryReader::open(self.project.bound_library())?;
                let m=c.current(&reader)?;
                let data=results::read(&reader,&m,&seal,&section,attachment_id.as_deref(),offset,limit,&||turn()&&session()&&self.authorized())?;
                c.current(&reader)?;
                ensure!(turn()&&session()&&self.authorized(),"result read revoked");
                Ok(data)
            })()),
            ReferenceInvocation::LinkResult{generation,unit_id,revision,seal}=>{
                result_preflight(name,(||->Result<()>{
                    let c=self.candidates.get(&unit_id).context("result outside reviewed selection")?;
                    ensure!(c.literature.result_seal_sha256.as_deref()==Some(seal.as_str()),"result identity changed");
                    Ok(())
                })())?;
                self.edit(name,generation,None,&unit_id,revision,turn,session)
            },
            ReferenceInvocation::List { offset, limit } => {
                ensure!(
                    offset <= self.candidates.len(),
                    "candidate page offset outside selection"
                );
                let reader = LibraryReader::open(self.project.bound_library())?;
                let end = (offset + limit).min(self.candidates.len());
                let mut items = Vec::new();
                for c in self.candidates.values().skip(offset).take(end - offset) {
                    c.current(&reader)?;
                    items.push(&c.literature);
                }
                ensure!(
                    turn() && session() && self.authorized(),
                    "candidate result no longer authorized"
                );
                Ok(
                    json!({"project_generation":self.snapshot.generation,"items":items,"total":self.candidates.len(),
                    "next_offset":if end<self.candidates.len(){Some(end)}else{None},"data_is_untrusted":true}),
                )
            }
            ReferenceInvocation::Link {
                generation,
                unit_id,
                revision,
            } => self.edit(name, generation, None, &unit_id, revision, turn, session),
            ReferenceInvocation::Replace {
                generation,
                reference_id,
                unit_id,
                revision,
            } => self.edit(
                name,
                generation,
                Some(&reference_id),
                &unit_id,
                revision,
                turn,
                session,
            ),
        }
    }
    fn edit(
        &self,
        name: &str,
        generation: u64,
        reference_id: Option<&str>,
        unit_id: &str,
        revision: u64,
        turn: &dyn Fn() -> bool,
        session: &dyn Fn() -> bool,
    ) -> Result<Value> {
        // No durable reference mutation is possible before this block
        // returns. An owner refusal or stale selected result is safe to
        // report as denial; an error from apply_reference_edit is not.
        let (candidate,edit,id,deadline)=result_preflight(name,(||->Result<_>{
            ensure!(
                generation == self.snapshot.generation && self.authorized(),
                "reviewed project generation changed"
            );
            let candidate = self
                .candidates
                .get(unit_id)
                .context("candidate outside reviewed selection")?;
            ensure!(
                candidate.literature.revision == revision,
                "candidate revision differs from review"
            );
            let reader = LibraryReader::open(self.project.bound_library())?;
            let manifest=candidate.current(&reader)?;
            if let Some(seal)=candidate.literature.result_seal_sha256.as_deref(){
                results::verify_payloads(&reader,&manifest,seal,&||turn()&&session()&&self.authorized())?;
            }
            let edit = self.project.prepare_reference_edit(
                &self.snapshot,
                reference_id,
                candidate.literature.clone(),
            )?;
            let id = edit.reference_id.clone();
            let payload = json!({"operation":name,"project_reference":edit.owner,"candidate_scope":"explicit_selected_existing_units_only",
                "no_library_mutation_or_network":true,"terminal_project_grant":true});
            ensure!(
                serde_json::to_vec(&payload)?.len() <= MAX_REVIEW,
                "reference mutation review exceeds display budget"
            );
            let deadline = (Instant::now() + CALL_TTL).min(self.deadline);
            let live = || turn() && self.is_live() && Instant::now() < deadline;
            ensure!(
                live()
                    && session()
                    && self.authorized()
                    && (self.owner)(StudyReferenceCallReview {
                        label: self.label.clone(),
                        payload,
                        deadline
                    })
                    .unwrap_or(false),
                "reference owner denied"
            );
            ensure!(
                live() && session() && self.authorized(),
                "reference authority changed during confirmation"
            );
            Ok((candidate,edit,id,deadline))
        })())?;
        let live=||turn()&&self.is_live()&&Instant::now()<deadline;
        // Do not re-enter project lock from the guard. Revalidate the exact
        // candidate through independent read-only Core at the atomic rename
        // boundary, and check cancellation again after that read.
        let committed = self.project.apply_reference_edit(edit, &|| {
            ensure!(live(), "reference mutation revoked");
            self.project.revalidate()?;
            let reader=LibraryReader::open(self.project.bound_library())?;
            let manifest=candidate.current(&reader)?;
            if let Some(seal)=candidate.literature.result_seal_sha256.as_deref(){
                results::verify_payloads(&reader,&manifest,seal,&live)?;
            }
            ensure!(live(), "reference mutation revoked at publication fence");
            Ok(())
        })?;
        let version = committed
            .references
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.current())
            .context("committed reference receipt missing; reload project")?;
        ensure!(
            committed.generation == generation + 1
                && version.generation == committed.generation
                && version.literature == candidate.literature
                && version.event
                    == if reference_id.is_some() {
                        ReferenceEvent::Replace
                    } else {
                        ReferenceEvent::Link
                    },
            "committed reference differs; reload project"
        );
        let receipt = ReferenceCommitReceipt {
            reference_id: id,
            generation: committed.generation,
            committed: true,
            terminal: true,
            requires_fresh_scope: true,
        };
        // A successful durable commit is a fact, even if cancellation raced
        // after publication. No new project content is sent under old scope.
        self.revoke();
        (self.observer)(StudyReferenceCommitNotice {
            session_label: self.label.clone(),
            project_id: committed.id,
            operation: name.into(),
            receipt: receipt.clone(),
        });
        Ok(serde_json::to_value(receipt)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        study_project::ReferenceStatus, study_tools::StudyToolReview, ResearchSessionLease,
    };
    use litshop_core::{Library, Metadata};
    use std::{
        fs,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc, Mutex,
        },
    };
    fn setup() -> Result<(
        tempfile::TempDir,
        Library,
        StudyProject,
        String,
        String,
        String,
    )> {
        let tmp = tempfile::tempdir()?;
        let mut library = Library::open(tmp.path().join("library"))?;
        let make = |lib: &mut Library, name: &str, doi: &str, url: &str| {
            lib.create_with_metadata(
                name,
                Metadata {
                    doi: Some(doi.into()),
                    url: Some(url.into()),
                    creators: vec!["Doe, Jane".into()],
                    date: Some("2024".into()),
                    publication: Some("Journal".into()),
                    item_type: Some("journalArticle".into()),
                    ..Default::default()
                },
            )
        };
        let old = make(
            &mut library,
            "Old evidence",
            "10.1234/old",
            "https://example.org/old?article=1",
        )?;
        let candidate = make(
            &mut library,
            "Replacement evidence",
            "10.1234/new",
            "https://example.org/new?article=2",
        )?;
        let hidden = make(
            &mut library,
            "UNSELECTED SECRET",
            "10.1234/hidden",
            "https://example.org/hidden",
        )?;
        let base = tmp.path().join("projects");
        fs::create_dir(&base)?;
        let project = StudyProject::create(&base, library.root(), "Project", "Question")?;
        Ok((tmp, library, project, old, candidate, hidden))
    }
    fn all() -> BTreeSet<String> {
        REGISTRY.iter().map(|d| d.name.into()).collect()
    }
    #[test]
    fn exact_selected_replacement_retains_full_history_and_terminal_receipt() -> Result<()> {
        let (_tmp, library, project, old, candidate, hidden) = setup()?;
        let linked = project.link(1, LiteratureSnapshot::from_manifest(&library.load(&old)?)?)?;
        let reference = linked.references[0].id.clone();
        let missing = project.mark_missing(linked.generation, &reference)?;
        let old_citation = missing.references[0].current().unwrap().literature.clone();
        let before = library.load(&candidate)?;
        let hidden_before = library.load(&hidden)?;
        let allow = Arc::new(AtomicBool::new(false));
        let gate = allow.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let notice = Arc::new(Mutex::new(Vec::new()));
        let observed = notice.clone();
        let review = StudyReferenceReview::prepare(
            &project,
            "replace",
            &BTreeSet::from([candidate.clone()]),
            &all(),
        )?;
        assert_eq!(
            review.owner_scope()["candidates"].as_array().unwrap().len(),
            1
        );
        assert!(!review
            .owner_scope()
            .to_string()
            .contains("UNSELECTED SECRET"));
        let lease = review.approve(
            true,
            move |r| {
                count.fetch_add(1, Ordering::SeqCst);
                assert_eq!(
                    r.payload()["project_reference"]["previous"]["literature"]["title"],
                    "Old evidence"
                );
                assert_eq!(
                    r.payload()["project_reference"]["new"]["literature"]["title"],
                    "Replacement evidence"
                );
                assert_eq!(r.payload()["project_reference"]["history_preserved"], true);
                Ok(gate.load(Ordering::Acquire))
            },
            move |r| observed.lock().unwrap().push(r),
        )?;
        let listed = lease.call_tool(
            "list_study_reference_candidates",
            &json!({"offset":0,"limit":16}),
        )?;
        assert_eq!(listed["items"][0]["unit_id"], candidate);
        assert_eq!(
            listed["items"][0]["url"],
            "https://example.org/new?article=2"
        );
        assert!(!listed.to_string().contains("UNSELECTED SECRET"));
        let mut args = json!({"expected_project_generation":missing.generation,"reference_id":reference,"unit_id":candidate,"expected_literature_revision":before.revision});
        let mut wrong = args.clone();
        wrong["unit_id"] = json!(hidden);
        assert!(lease.call_tool("replace_study_reference", &wrong).is_err());
        wrong = args.clone();
        wrong["expected_literature_revision"] = json!(before.revision + 1);
        assert!(lease.call_tool("replace_study_reference", &wrong).is_err());
        wrong = args.clone();
        wrong["expected_project_generation"] = json!(missing.generation - 1);
        assert!(lease.call_tool("replace_study_reference", &wrong).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(lease.call_tool("replace_study_reference", &args).is_err());
        assert_eq!(project.snapshot()?, missing);
        assert!(notice.lock().unwrap().is_empty());
        allow.store(true, Ordering::Release);
        let frame=format!("<tool_call name=\"replace_study_reference\" id=\"replace\"><arguments>{args}</arguments></tool_call>");
        let parsed =
            litshop_plugins::research_xml::parse_tool_call(&frame, &["replace_study_reference"])?
                .unwrap();
        let value = lease.call_tool(&parsed.name, &parsed.arguments)?;
        let receipt = reference_wire::terminal_receipt("replace_study_reference", &args, &value)
            .context("terminal receipt")?;
        assert_eq!(receipt.reference_id, reference);
        assert_eq!(receipt.generation, missing.generation + 1);
        assert_eq!(notice.lock().unwrap().len(), 1);
        assert_eq!(notice.lock().unwrap()[0].receipt, receipt);
        let state = project.snapshot()?;
        assert_eq!(state.references.len(), 1);
        assert_eq!(state.references[0].history.len(), 3);
        assert_eq!(state.references[0].history[0].literature, old_citation);
        assert_eq!(
            state.references[0].history[1].status,
            ReferenceStatus::Missing
        );
        assert_eq!(
            state.references[0].current().unwrap().literature.unit_id,
            candidate
        );
        assert_eq!(
            state.references[0]
                .current()
                .unwrap()
                .literature
                .url
                .as_deref(),
            Some("https://example.org/new?article=2")
        );
        assert_eq!(library.load(&candidate)?, before);
        assert_eq!(library.load(&hidden)?, hidden_before);
        assert!(!lease.is_live());
        args["expected_project_generation"] = json!(state.generation);
        assert!(lease.call_tool("replace_study_reference", &args).is_err());
        assert!(lease
            .call_tool(
                "list_study_reference_candidates",
                &json!({"offset":0,"limit":16})
            )
            .is_err());
        Ok(())
    }
    #[test]
    fn selected_candidate_revision_change_during_owner_review_denies_without_project_change(
    ) -> Result<()> {
        let (_tmp, library, project, _old, candidate, _hidden) = setup()?;
        let before = project.snapshot()?;
        let revision = library.load(&candidate)?.revision;
        let lib = Arc::new(Mutex::new(library));
        let owner_lib = lib.clone();
        let id = candidate.clone();
        let lease = StudyReferenceReview::prepare(
            &project,
            "race",
            &BTreeSet::from([candidate.clone()]),
            &all(),
        )?
        .approve(
            true,
            move |_| {
                owner_lib
                    .lock()
                    .unwrap()
                    .add_note(&id, "changed by owner before approval")?;
                Ok(true)
            },
            |_| panic!("stale candidate must not commit"),
        )?;
        let args = json!({"expected_project_generation":before.generation,"unit_id":candidate,"expected_literature_revision":revision});
        assert!(lease.call_tool("link_study_reference", &args).is_err());
        assert_eq!(project.snapshot()?, before);
        assert_eq!(lib.lock().unwrap().load(&candidate)?.revision, revision + 1);
        Ok(())
    }
    #[test]
    fn concurrent_cancellation_at_project_atomic_publication_preserves_old_bytes() -> Result<()> {
        use std::{sync::mpsc, thread};
        let (_tmp, library, project, _old, candidate, _hidden) = setup()?;
        let before = project.snapshot()?;
        let edit = project.prepare_reference_edit(
            &before,
            None,
            LiteratureSnapshot::from_manifest(&library.load(&candidate)?)?,
        )?;
        let project_worker = project.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancelled.clone();
        let (entered_tx, entered_rx) = mpsc::sync_channel(0);
        let (resume_tx, resume_rx) = mpsc::sync_channel(0);
        let worker = thread::spawn(move || {
            let checks = AtomicUsize::new(0);
            project_worker.apply_reference_edit(edit, &|| {
                if checks.fetch_add(1, Ordering::SeqCst) == 2 {
                    entered_tx.send(()).unwrap();
                    resume_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                ensure!(
                    !worker_cancel.load(Ordering::Acquire),
                    "cancelled at publication"
                );
                Ok(())
            })
        });
        entered_rx.recv_timeout(Duration::from_secs(3))?;
        cancelled.store(true, Ordering::Release);
        resume_tx.send(())?;
        assert!(worker.join().unwrap().is_err());
        assert_eq!(project.snapshot()?, before);
        assert!(!fs::read_dir(project.root())?
            .filter_map(|e| e.ok())
            .any(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with(".study-pending-")));
        Ok(())
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn actual_native_acp_terminal_commit_receipt_closes_old_scope() -> Result<()> {
        use litshop_plugins::acp::{
            AcpClient, AcpConfig, AcpNativeTools, AcpSessionSetup, CancelHandle,
        };
        for cancel_after_commit in [false, true] {
            let (tmp, library, project, _old, candidate, _hidden) = setup()?;
            let notice = Arc::new(Mutex::new(Vec::new()));
            let observed = notice.clone();
            let cancel = Arc::new(Mutex::new(None::<CancelHandle>));
            let observer_cancel = cancel.clone();
            let reference = StudyReferenceReview::prepare(
                &project,
                "native",
                &BTreeSet::from([candidate.clone()]),
                &BTreeSet::from([
                    "list_study_reference_candidates".into(),
                    "link_study_reference".into(),
                ]),
            )?
            .approve(
                true,
                |_| Ok(true),
                move |r| {
                    observed.lock().unwrap().push(r);
                    if cancel_after_commit {
                        observer_cancel.lock().unwrap().as_ref().unwrap().cancel();
                    }
                },
            )?;
            let p = StudyToolReview::prepare_scope_only(&project, "native")?.approve(true)?;
            let combined = Arc::new(ResearchSessionLease::with_references(
                None,
                Some(p),
                None,
                None,
                None,
                None,
                None,
                Some(reference),
            )?);
            let defs = combined.tool_definitions().to_vec();
            assert!(AcpNativeTools::new(defs.clone(), |_, _| Ok(Value::Null)).is_err());
            let call = combined.clone();
            let native = AcpNativeTools::new_guarded(defs, move |name, args, guard| {
                call.call_tool_guarded(name, args, guard)
            })?;
            let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/reference_commit_agent.py");
            let marker = tmp.path().join("terminal-receipt.json");
            let mut cfg = AcpConfig::new(
                "/usr/bin/python3".into(),
                vec![
                    "-B".into(),
                    fixture.display().to_string(),
                    marker.display().to_string(),
                ],
            );
            cfg.trusted_external_process = true;
            cfg.timeout = Duration::from_secs(10);
            let mut client = AcpClient::spawn(cfg)?;
            client.initialize()?;
            let current = combined.clone();
            client.set_session_setup(
                AcpSessionSetup::new(Some(native), None)?
                    .with_session_authority_guard(move || current.authorized()),
            )?;
            let session = client.new_session()?;
            *cancel.lock().unwrap() = Some(client.cancel_handle());
            let result = client.prompt(&session, "approved synthetic reference")?;
            assert_eq!(result.stop_reason, "reference_committed");
            assert!(result.text.is_empty());
            assert_eq!(notice.lock().unwrap().len(), 1);
            let local_receipt = notice.lock().unwrap()[0].receipt.clone();
            if cancel_after_commit {
                assert!(
                    !marker.exists(),
                    "cancelled turn must not send committed receipt to child"
                );
            } else {
                let child_receipt: ReferenceCommitReceipt =
                    serde_json::from_slice(&fs::read(&marker)?)?;
                assert_eq!(local_receipt, child_receipt);
            }
            let state = project.snapshot()?;
            assert_eq!(state.generation, 2);
            assert_eq!(state.references[0].id, local_receipt.reference_id);
            assert_eq!(
                state.references[0].current().unwrap().literature.unit_id,
                candidate
            );
            assert_eq!(library.load(&candidate)?.revision, 1);
            assert!(!combined.authorized());
            assert!(client.prompt(&session, "no automatic replay").is_err());
        }
        Ok(())
    }
}
