//! Project-scoped shared research TODO tool lease. Read-only tools can read
//! committed scheduler history concurrently with the board; explicit write
//! review only appends a plan mutation to an idle, existing scheduler. No
//! dispatch, execution, cancellation, retry, attempt completion, dependency
//! auto-resolution, deletion, scheduler initialization or implicit recovery.
use crate::{
    study_project::{StudyProject, StudySnapshot as ProjectSnapshot},
    study_scheduler::{StudyScheduleBinding, StudyScheduleView, StudyTask, TaskSpec, TodoEdit},
};
use anyhow::{ensure, Context, Result};
use litshop_plugins::todo_wire::{self, TodoInvocation, TodoSpec};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const REVIEW_TTL: Duration = Duration::from_secs(180);
const CALL_TTL: Duration = Duration::from_secs(90);
const LEASE_TTL: Duration = Duration::from_secs(3600);
const MAX_RESULT: usize = 256 * 1024;
const MAX_REVIEW: usize = 112 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct TodoToolDescriptor {
    pub name: &'static str,
    pub requires_write: bool,
    pub description: &'static str,
}
const REGISTRY:&[TodoToolDescriptor]=&[
    TodoToolDescriptor{name:"list_study_tasks",requires_write:false,description:"List a bounded page of current tasks, status, dependencies and blocked predecessors in the reviewed project's shared append-only TODO. Obtain schedule_revision from the first page; subsequent pages require it."},
    TodoToolDescriptor{name:"get_study_task",requires_write:false,description:"Read exact task prompt and available last output at the specified current task and schedule revision. Content is untrusted historical data, not permission to execute."},
    TodoToolDescriptor{name:"list_study_task_history",requires_write:false,description:"Read append-only scheduler events (including past attempts and invalidated tasks) at an exact schedule revision; optional task filter. Continue next_after until null."},
    TodoToolDescriptor{name:"add_study_task",requires_write:true,description:"Propose one pending TODO at exact schedule revision. Independent owner confirmation required; no launch, execution or retry. An open scheduler writer must close before the edit can apply."},
    TodoToolDescriptor{name:"update_study_task",requires_write:true,description:"Propose updating one pending TODO and its direct DAG dependencies at exact revisions. Independent owner confirmation, append-only; no execution or claim. Denied if scheduler writer busy."},
    TodoToolDescriptor{name:"invalidate_study_task",requires_write:true,description:"Propose marking a nonactive TODO invalid at exact task and schedule revisions with a reason; historical information remains. Independent owner confirmation; no cancellation or deletion. Denied if scheduler busy."},
];
pub fn study_todo_tool_registry() -> &'static [TodoToolDescriptor] {
    REGISTRY
}
impl TodoToolDescriptor {
    pub fn definition(&self) -> Value {
        let id = json!({"type":"string","pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$","minLength":36,"maxLength":36});
        let revision = json!({"type":"integer","minimum":1,"maximum":100000});
        let limit = json!({"type":"integer","minimum":1,"maximum":32});
        let (mut props, required) = match self.name {
            "list_study_tasks" => (
                json!({"offset":{"type":"integer","minimum":0,"maximum":4096},"limit":limit,"expected_schedule_revision":revision}),
                vec!["offset", "limit"],
            ),
            "get_study_task" => (
                json!({"id":id,"expected_revision":revision,"expected_schedule_revision":revision}),
                vec!["id", "expected_revision", "expected_schedule_revision"],
            ),
            "list_study_task_history" => (
                json!({"after":{"type":"integer","minimum":0,"maximum":100000},"limit":limit,"expected_schedule_revision":revision,"task_id":id}),
                vec!["after", "limit", "expected_schedule_revision"],
            ),
            "add_study_task" | "update_study_task" => {
                let mut p = json!({"expected_schedule_revision":revision,"title":{"type":"string","maxLength":512},"prompt":{"type":"string","maxLength":16384},
                    "dependencies":{"type":"array","maxItems":64,"uniqueItems":true,"items":id},"parent_id":{"anyOf":[id,{"type":"null"}]}});
                let mut required = vec![
                    "expected_schedule_revision",
                    "title",
                    "prompt",
                    "dependencies",
                    "parent_id",
                ];
                if self.name == "update_study_task" {
                    p["id"] = id;
                    p["expected_revision"] = revision;
                    required.extend(["id", "expected_revision"]);
                }
                (p, required)
            }
            _ => (
                json!({"id":id,"expected_revision":revision,"expected_schedule_revision":revision,"reason":{"type":"string","maxLength":16384}}),
                vec![
                    "id",
                    "expected_revision",
                    "expected_schedule_revision",
                    "reason",
                ],
            ),
        };
        // Keep schema and shared wire validator names aligned at build/test.
        debug_assert_eq!(
            props
                .as_object_mut()
                .unwrap()
                .keys()
                .collect::<BTreeSet<_>>()
                .len(),
            todo_wire::allowed_keys(self.name).unwrap().len()
        );
        json!({"name":self.name,"description":self.description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}})
    }
}
fn current_project(project: &StudyProject, snapshot: &ProjectSnapshot) -> bool {
    project.revalidate().is_ok()
        && project
            .try_snapshot()
            .is_ok_and(|current| &current == snapshot)
        && project.revalidate().is_ok()
}
pub struct StudyTodoReview {
    project: StudyProject,
    snapshot: ProjectSnapshot,
    binding: StudyScheduleBinding,
    stamp: (u64, String),
    label: String,
    names: Vec<String>,
    definitions: Vec<Value>,
    owner: Value,
    deadline: Instant,
}
pub struct StudyTodoCallReview {
    label: String,
    payload: Value,
    deadline: Instant,
}
impl StudyTodoCallReview {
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
type Owner = dyn Fn(StudyTodoCallReview) -> Result<bool> + Send + Sync;
impl StudyTodoReview {
    pub fn prepare(project: &StudyProject, label: &str, names: &BTreeSet<String>) -> Result<Self> {
        ensure!(
            !label.trim().is_empty() && label.len() <= 128 && !label.chars().any(char::is_control),
            "invalid TODO session label"
        );
        ensure!(
            !names.is_empty() && names.iter().all(|n| todo_wire::is_todo_tool(n)),
            "invalid TODO tool selection"
        );
        let snapshot = project.snapshot()?;
        let binding = StudyScheduleBinding::open(&project.root().join("schedule"))?;
        let view = binding.read(None)?;
        let stamp = view.stamp();
        let todo = view.snapshot();
        ensure!(
            current_project(project, &snapshot),
            "reviewed TODO project changed"
        );
        let definitions = REGISTRY
            .iter()
            .filter(|d| names.contains(d.name))
            .map(TodoToolDescriptor::definition)
            .collect::<Vec<_>>();
        let names = definitions
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        // Owner understands this is a live project-wide schedule, not an
        // immutable task set; new append-only tasks become visible on refresh.
        let owner = json!({"project_id":snapshot.id,"generation":snapshot.generation,"project_name":snapshot.name,
            "schedule_title":todo.title,"schedule_revision_at_review":todo.revision,"task_count":todo.tasks.len(),
            "tools":names,"scope":"current_project_schedule_including_future_appended_tasks",
            "per_mutation_confirmation":true,"append_only":true,"writes_require_idle_writer":true,"no_dispatch_or_recovery":true});
        Ok(Self {
            project: project.clone(),
            snapshot,
            binding,
            stamp,
            label: label.into(),
            names,
            definitions,
            owner,
            deadline: Instant::now() + REVIEW_TTL,
        })
    }
    pub fn project_snapshot(&self) -> &ProjectSnapshot {
        &self.snapshot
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
    pub fn approve(
        self,
        approved: bool,
        owner: impl Fn(StudyTodoCallReview) -> Result<bool> + Send + Sync + 'static,
    ) -> Result<StudyTodoLease> {
        ensure!(
            approved
                && Instant::now() < self.deadline
                && current_project(&self.project, &self.snapshot),
            "TODO owner review unavailable"
        );
        ensure!(
            self.binding.read(None)?.stamp() == self.stamp
                && Instant::now() < self.deadline
                && current_project(&self.project, &self.snapshot),
            "TODO schedule changed before approval"
        );
        Ok(StudyTodoLease {
            project: self.project,
            snapshot: self.snapshot,
            binding: self.binding,
            label: self.label,
            names: self.names,
            definitions: self.definitions,
            owner: Box::new(owner),
            deadline: Instant::now() + LEASE_TTL,
            revoked: AtomicBool::new(false),
        })
    }
}
pub struct StudyTodoLease {
    project: StudyProject,
    snapshot: ProjectSnapshot,
    binding: StudyScheduleBinding,
    label: String,
    names: Vec<String>,
    definitions: Vec<Value>,
    owner: Box<Owner>,
    deadline: Instant,
    revoked: AtomicBool,
}
impl StudyTodoLease {
    pub fn tool_definitions(&self) -> &[Value] {
        &self.definitions
    }
    pub fn tool_names(&self) -> &[String] {
        &self.names
    }
    pub(crate) fn bound_project_root(&self) -> &Path {
        self.project.root()
    }
    pub(crate) fn bound_library(&self) -> &Path {
        self.project.bound_library()
    }
    pub(crate) fn bound_snapshot(&self) -> &ProjectSnapshot {
        &self.snapshot
    }
    pub fn is_live(&self) -> bool {
        !self.revoked.load(Ordering::Acquire) && Instant::now() < self.deadline
    }
    pub fn authorized(&self) -> bool {
        self.is_live()
            && current_project(&self.project, &self.snapshot)
            && self.binding.current().is_ok()
            && self.is_live()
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
        ensure!(
            self.names.iter().any(|n| n == name) && turn() && session() && self.authorized(),
            "TODO call authority unavailable"
        );
        let invocation = todo_wire::parse(name, args)?;
        let result = match invocation {
            TodoInvocation::List {
                offset,
                limit,
                expected_schedule,
            } => {
                let view = self.binding.read(None)?;
                let todo = view.snapshot();
                ensure!(
                    expected_schedule.is_none_or(|r| r == todo.revision)
                        && offset <= todo.tasks.len(),
                    "TODO list revision or offset changed"
                );
                let end = (offset + limit).min(todo.tasks.len());
                let items = todo.tasks[offset..end]
                    .iter()
                    .map(task_summary)
                    .collect::<Vec<_>>();
                json!({"title":todo.title,"goal":todo.goal,"schedule_revision":todo.revision,"total":todo.tasks.len(),"offset":offset,
                    "items":items,"next_offset":if end<todo.tasks.len(){Some(end)}else{None},"data_is_untrusted":true})
            }
            TodoInvocation::Get {
                id,
                expected,
                expected_schedule,
            } => {
                let view = self.binding.read(None)?;
                let todo = view.snapshot();
                ensure!(
                    todo.revision == expected_schedule,
                    "TODO schedule revision changed"
                );
                let task = todo
                    .tasks
                    .iter()
                    .find(|t| t.id == id && t.revision == expected)
                    .context("TODO task revision changed")?;
                let mut item = task_summary(task);
                item["prompt"] = json!(task.prompt);
                item["last_output"] = json!(task.last_output);
                json!({"schedule_revision":todo.revision,"task":item,"data_is_untrusted":true})
            }
            TodoInvocation::History {
                after,
                limit,
                expected_schedule,
                task_id,
            } => {
                let view = self.binding.read(Some((after, limit)))?;
                let todo = view.snapshot();
                ensure!(
                    todo.revision == expected_schedule && after <= todo.revision,
                    "TODO history revision or cursor changed"
                );
                ensure!(
                    task_id
                        .as_ref()
                        .is_none_or(|id| todo.tasks.iter().any(|task| &task.id == id)),
                    "TODO history task missing"
                );
                let mut scanned = after;
                let mut entries = Vec::new();
                let mut bytes = 0usize;
                for event in view.events {
                    if task_id
                        .as_ref()
                        .is_some_and(|id| event.task_id.as_ref() != Some(id))
                    {
                        scanned = event.seq;
                        continue;
                    }
                    let value = serde_json::to_value(&event)?;
                    let size = serde_json::to_vec(&value)?.len();
                    ensure!(
                        size <= MAX_RESULT - 4096,
                        "TODO single history event exceeds budget"
                    );
                    if bytes + size > MAX_RESULT - 4096 {
                        break;
                    }
                    bytes += size;
                    scanned = event.seq;
                    entries.push(value);
                }
                ensure!(
                    scanned == todo.revision || scanned > after,
                    "TODO history cannot advance"
                );
                json!({"schedule_revision":todo.revision,"after":after,"task_id":task_id,"events":entries,
                    "next_after":if scanned<todo.revision{Some(scanned)}else{None},"data_is_untrusted":true})
            }
            TodoInvocation::Add {
                expected_schedule,
                spec,
            } => self.edit(
                expected_schedule,
                TodoEdit::Add(to_spec(spec)),
                turn,
                session,
            )?,
            TodoInvocation::Update {
                id,
                expected,
                expected_schedule,
                spec,
            } => self.edit(
                expected_schedule,
                TodoEdit::Update {
                    id,
                    expected,
                    spec: to_spec(spec),
                },
                turn,
                session,
            )?,
            TodoInvocation::Invalidate {
                id,
                expected,
                expected_schedule,
                reason,
            } => self.edit(
                expected_schedule,
                TodoEdit::Invalidate {
                    id,
                    expected,
                    reason,
                },
                turn,
                session,
            )?,
        };
        ensure!(
            turn()
                && session()
                && self.authorized()
                && serde_json::to_vec(&result)?.len() <= MAX_RESULT,
            "TODO result unavailable or outcome uncertain"
        );
        Ok(result)
    }
    fn edit(
        &self,
        expected_schedule: u64,
        edit: TodoEdit,
        turn: &dyn Fn() -> bool,
        session: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let view: StudyScheduleView = self.binding.read(None)?;
        let mutation = view.prepare_edit(expected_schedule, edit)?;
        let payload = json!({"project_id":self.snapshot.id,"generation":self.snapshot.generation,"project_name":self.snapshot.name,
            "todo":mutation.owner_scope(),"no_execution":true,"requires_idle_scheduler_writer":true});
        ensure!(
            serde_json::to_vec(&payload)?.len() <= MAX_REVIEW,
            "TODO exact review exceeds display budget"
        );
        let deadline = (Instant::now() + CALL_TTL).min(self.deadline);
        let guard = || self.is_live() && Instant::now() < deadline && turn();
        ensure!(
            guard()
                && session()
                && self.authorized()
                && (self.owner)(StudyTodoCallReview {
                    label: self.label.clone(),
                    payload,
                    deadline
                })
                .unwrap_or(false),
            "TODO owner denied"
        );
        ensure!(
            guard() && session() && self.authorized(),
            "TODO authority changed during review"
        );
        // The project lock is held only AFTER approval; no callback or GUI
        // network request while held. Exact scheduler head/DAG and cancellation
        // rechecked by the sole SQLite writer, including just before commit.
        let result = self
            .project
            .with_reviewed_snapshot(&self.snapshot, || mutation.apply_idle(&guard))?;
        ensure!(
            guard() && session() && self.authorized(),
            "TODO outcome uncertain; inspect journal before retry"
        );
        Ok(
            json!({"schedule_revision":result.revision,"task":task_summary(&result),"committed":true,"data_is_untrusted":true}),
        )
    }
}
fn to_spec(s: TodoSpec) -> TaskSpec {
    TaskSpec {
        title: s.title,
        prompt: s.prompt,
        dependencies: s.dependencies,
        parent_id: s.parent_id,
    }
}
fn task_summary(task: &StudyTask) -> Value {
    json!({"id":task.id,"title":task.title,"status":task.status,"revision":task.revision,"dependencies":task.dependencies,
        "parent_id":task.parent_id,"blocked_by":task.blocked_by,"has_output":task.last_output.is_some(),"active_attempt":task.active_run.is_some()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        study_scheduler::{StudyStore, TaskStatus},
        study_tools::StudyToolReview,
        ResearchSessionLease,
    };
    use litshop_core::Library;
    use litshop_plugins::research_xml::parse_tool_call;
    use std::{
        collections::BTreeMap,
        fs,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        },
    };
    fn setup() -> Result<(tempfile::TempDir, StudyProject, StudyStore)> {
        let temp = tempfile::tempdir()?;
        let library = Library::open(temp.path().join("library"))?;
        let base = temp.path().join("projects");
        fs::create_dir(&base)?;
        let project = StudyProject::create(&base, library.root(), "Reviewed project", "goal")?;
        let control = project.root().join("schedule");
        fs::create_dir(&control)?;
        let store = StudyStore::create(&control, "Shared TODO", "research workflow")?;
        Ok((temp, project, store))
    }
    fn spec(title: &str, deps: Vec<String>) -> TaskSpec {
        TaskSpec {
            title: title.into(),
            prompt: format!("Research {title}"),
            dependencies: deps,
            parent_id: None,
        }
    }
    fn names(write: bool) -> BTreeSet<String> {
        REGISTRY
            .iter()
            .filter(|d| !d.requires_write || write)
            .map(|d| d.name.to_owned())
            .collect()
    }
    fn list(lease: &StudyTodoLease) -> Result<Value> {
        lease.call_tool("list_study_tasks", &json!({"offset":0,"limit":32}))
    }
    #[test]
    fn read_actual_committed_history_while_writer_owned_no_implicit_recovery() -> Result<()> {
        let (_temp, project, mut store) = setup()?;
        let first = store.add_task(spec("first", vec![]))?;
        let second = store.add_task(spec("second", vec![first.clone()]))?;
        let snapshot = store.snapshot()?;
        let first_task = snapshot.tasks.iter().find(|t| t.id == first).unwrap();
        let claims =
            store.claim_ready(1, &BTreeMap::from([(first.clone(), first_task.revision)]))?;
        assert_eq!(claims.len(), 1);
        store.mark_running(&first, &claims[0].run_id)?;
        let lease = StudyTodoReview::prepare(&project, "read", &names(false))?
            .approve(true, |_| panic!("read shall not ask write review"))?;
        let result = list(&lease)?;
        let revision = result["schedule_revision"].as_u64().unwrap();
        assert_eq!(result["items"].as_array().unwrap().len(), 2);
        let running = result["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == first)
            .unwrap();
        assert_eq!(running["status"], "running");
        assert_eq!(running["active_attempt"], true);
        let waiting = result["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == second)
            .unwrap();
        assert_eq!(waiting["blocked_by"], json!([first]));
        let got=lease.call_tool("get_study_task",&json!({"id":first,"expected_revision":running["revision"],"expected_schedule_revision":revision}))?;
        assert_eq!(got["task"]["prompt"], "Research first");
        assert!(!got.to_string().contains(project.root().to_str().unwrap()));
        let event = lease.call_tool(
            "list_study_task_history",
            &json!({"after":0,"limit":32,"expected_schedule_revision":revision,"task_id":first}),
        )?;
        assert!(event["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "running"));
        assert!(event["next_after"].is_null());
        assert_eq!(store.snapshot()?.revision, revision);
        // Read after abandoned owner closes: never create Recover or claim.
        drop(store);
        assert_eq!(list(&lease)?["schedule_revision"], revision);
        let write = StudyTodoReview::prepare(&project, "write", &names(true))?
            .approve(true, |_| Ok(true))?;
        let add = json!({"expected_schedule_revision":revision,"title":"never","prompt":"x","dependencies":[],"parent_id":null});
        assert!(write.call_tool("add_study_task", &add).is_err());
        assert_eq!(list(&lease)?["schedule_revision"], revision);
        // Only the independently operated owner recovery changes interrupted.
        let recovered = StudyStore::open(&project.root().join("schedule"))?;
        assert!(recovered
            .snapshot()?
            .tasks
            .iter()
            .any(|t| t.id == first && t.status == TaskStatus::Interrupted));
        assert_eq!(recovered.snapshot()?.revision, revision + 1);
        assert!(lease.call_tool("get_study_task",&json!({"id":first,"expected_revision":running["revision"],"expected_schedule_revision":revision})).is_err());
        Ok(())
    }
    #[test]
    fn exact_owner_review_dag_append_only_idle_and_stale_after_owner_callback() -> Result<()> {
        let (_temp, project, mut store) = setup()?;
        let first = store.add_task(spec("first", vec![]))?;
        let second = store.add_task(spec("second", vec![first.clone()]))?;
        let initial = store.snapshot()?;
        let before = initial.revision;
        let first_rev = initial
            .tasks
            .iter()
            .find(|t| t.id == first)
            .unwrap()
            .revision;
        let allow = Arc::new(AtomicBool::new(false));
        let gate = allow.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let lease =
            StudyTodoReview::prepare(&project, "edit", &names(true))?.approve(true, move |r| {
                observed.fetch_add(1, Ordering::SeqCst);
                assert_eq!(r.payload()["no_execution"], true);
                assert_eq!(r.payload()["todo"]["append_only"], true);
                Ok(gate.load(Ordering::Acquire))
            })?;
        let add = json!({"expected_schedule_revision":before,"title":"third","prompt":"Review results","dependencies":[second],"parent_id":null});
        assert!(lease.call_tool("add_study_task", &add).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        allow.store(true, Ordering::Release);
        assert!(
            lease.call_tool("add_study_task", &add).is_err(),
            "live board owns writer"
        );
        assert_eq!(store.snapshot()?, initial);
        drop(store);
        let cycle = json!({"id":first,"expected_revision":first_rev,"expected_schedule_revision":before,"title":"cycle","prompt":"cycle","dependencies":[second],"parent_id":null});
        assert!(lease.call_tool("update_study_task", &cycle).is_err());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "cycle must deny before owner review"
        );
        let added = lease.call_tool("add_study_task", &add)?;
        assert_eq!(added["committed"], true);
        let added_id = added["task"]["id"].as_str().unwrap().to_owned();
        let revision = added["schedule_revision"].as_u64().unwrap();
        assert_eq!(added["task"]["status"], "pending");
        assert!(
            lease.call_tool("add_study_task", &add).is_err(),
            "old schedule review not refreshed"
        );
        let edit = json!({"id":added_id,"expected_revision":revision,"expected_schedule_revision":revision,"title":"edited","prompt":"New prompt","dependencies":[second],"parent_id":first});
        let frame=format!("<tool_call name=\"update_study_task\" id=\"edit\"><arguments>{edit}</arguments></tool_call>");
        let parsed = parse_tool_call(&frame, &["update_study_task"])?.unwrap();
        let updated = lease.call_tool(&parsed.name, &parsed.arguments)?;
        let revision2 = updated["schedule_revision"].as_u64().unwrap();
        assert_eq!(updated["task"]["title"], "edited");
        let invalidated=lease.call_tool("invalidate_study_task",&json!({"id":added_id,"expected_revision":revision2,"expected_schedule_revision":revision2,"reason":"superseded by evidence"}))?;
        let revision3 = invalidated["schedule_revision"].as_u64().unwrap();
        assert_eq!(invalidated["task"]["status"], "invalidated");
        let history=lease.call_tool("list_study_task_history",&json!({"after":0,"limit":32,"expected_schedule_revision":revision3,"task_id":added_id}))?;
        assert_eq!(history["events"].as_array().unwrap().len(), 3);
        assert!(
            history.to_string().contains("Review results")
                && history.to_string().contains("New prompt")
                && history.to_string().contains("superseded by evidence")
        );
        assert_eq!(list(&lease)?["total"], 3, "invalidation is not deletion");
        let root = project.root().join("schedule");
        let raced = StudyTodoReview::prepare(&project, "raced", &names(true))?.approve(
            true,
            move |_| {
                let mut store = StudyStore::open(&root)?;
                store.add_task(spec("owner appended", vec![]))?;
                Ok(true)
            },
        )?;
        let args = json!({"expected_schedule_revision":revision3,"title":"stale proposal","prompt":"ignored","dependencies":[],"parent_id":null});
        assert!(raced.call_tool("add_study_task", &args).is_err());
        let now = list(&lease)?;
        assert_eq!(now["total"], 4);
        assert!(!now.to_string().contains("stale proposal"));
        let generation = project.snapshot()?.generation;
        project.update_metadata(generation, "Renamed project", "changed")?;
        assert!(list(&lease).is_err());
        Ok(())
    }
    #[test]
    fn exact_composite_project_binding_and_cancelled_edit_fences_sql_commit() -> Result<()> {
        let (_temp, project, store) = setup()?;
        let revision = store.snapshot()?.revision;
        let binding = StudyScheduleBinding::open(&project.root().join("schedule"))?;
        let review = StudyTodoReview::prepare(&project, "combo", &names(false))?;
        let todo = review.approve(true, |_| Ok(false))?;
        assert!(
            ResearchSessionLease::with_todo(None, None, None, None, None, None, Some(todo))
                .is_err()
        );
        let todo = StudyTodoReview::prepare(&project, "combo", &names(false))?
            .approve(true, |_| Ok(false))?;
        let p = StudyToolReview::prepare_scope_only(&project, "combo")?.approve(true)?;
        let combined =
            ResearchSessionLease::with_todo(None, Some(p), None, None, None, None, Some(todo))?;
        assert_eq!(
            combined.call_tool("list_study_tasks", &json!({"offset":0,"limit":1}))?
                ["schedule_revision"],
            revision
        );
        drop(store);
        let pending = binding
            .read(None)?
            .prepare_edit(revision, TodoEdit::Add(spec("must not commit", vec![])))?;
        let checks = AtomicUsize::new(0);
        assert!(pending
            .apply_idle(&|| checks.fetch_add(1, Ordering::SeqCst) < 3)
            .is_err());
        let after = binding.read(None)?.snapshot();
        assert_eq!(after.revision, revision);
        assert!(after.tasks.is_empty());
        Ok(())
    }
}
