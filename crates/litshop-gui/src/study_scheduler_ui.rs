//! Owner-facing durable study TODO. No scheduling decision is made merely by
//! opening the board. The exact task revision and outbound prompt are reviewed
//! separately for each ready attempt; independent tasks can run concurrently.
use super::*;
use gpui_component::Disableable;
use litshop_research::{
    study_project::{ReferenceStatus, StudyProject, StudySnapshot as ProjectSnapshot},
    study_scheduler::{StudyEvent, StudySnapshot, StudyStore, StudyTask, TaskSpec, TaskStatus},
};
#[path = "study_runner.rs"]
mod study_runner;
use study_runner::{StudyAttemptReview, StudyRunner};

const PAGE: usize = 24;
const HISTORY_PAGE: usize = 24;

struct TaskForm {
    target: Option<(String, u64)>,
    title: Entity<InputState>,
    prompt: Entity<InputState>,
    dependencies: BTreeSet<String>,
    parent: Option<String>,
    page: usize,
}
#[derive(Clone, Copy)]
enum Mutation {
    Invalidate,
    Retry,
    Cancel,
}
struct MutationReview {
    task: StudyTask,
    operation: Mutation,
    reason: Entity<InputState>,
}
/// A local, single-attempt draft. Opening the chooser grants nothing.
struct TaskGrantForm {
    task_id: String,
    task_revision: u64,
    profile: AgentProfile,
    project: project_review::ProjectBinding,
    snapshot: ProjectSnapshot,
    selected_tools: BTreeSet<String>,
    selected_refs: BTreeSet<String>,
    page: usize,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum GrantDomain {
    Project,
    Literature,
    Workspace,
}
struct SelectableTool {
    name: &'static str,
    domain: GrantDomain,
    write: bool,
}
fn selectable_tools(profile: &AgentProfile) -> Vec<SelectableTool> {
    let ceiling = profile.tool_ceiling();
    let mut rows: Vec<_> = litshop_research::study_tools::study_tool_registry()
        .iter()
        .map(|d| SelectableTool {
            name: d.name,
            domain: GrantDomain::Project,
            write: false,
        })
        .collect();
    rows.extend(
        litshop_research::tool_runtime::tool_registry()
            .iter()
            .filter(|d| {
                d.scope != litshop_research::tool_runtime::ToolScope::WholeLibrary
                    && !d.requires_write()
            })
            .map(|d| SelectableTool {
                name: d.name,
                domain: GrantDomain::Literature,
                write: d.requires_write(),
            }),
    );
    rows.extend(
        litshop_plugins::agent_profiles::WORKSPACE_READ_TOOLS
            .iter()
            .map(|name| SelectableTool {
                name,
                domain: GrantDomain::Workspace,
                write: false,
            }),
    );
    rows.extend(
        litshop_plugins::agent_profiles::WORKSPACE_WRITE_TOOLS
            .iter()
            .map(|name| SelectableTool {
                name,
                domain: GrantDomain::Workspace,
                write: true,
            }),
    );
    rows.retain(|r| ceiling.contains(r.name) && profile.allows_research(r.write, false, false));
    rows
}
fn attached_ref_ids(snapshot: &ProjectSnapshot) -> BTreeSet<String> {
    snapshot
        .references
        .iter()
        .filter_map(|r| r.current())
        .filter(|v| v.status == ReferenceStatus::Attached)
        .map(|v| v.literature.unit_id.clone())
        .collect()
}
fn grant_options(form: &TaskGrantForm) -> Result<(ResearchMode, ResearchScopeChoice, bool)> {
    let tools = selectable_tools(&form.profile);
    anyhow::ensure!(
        !form.selected_tools.is_empty(),
        i18n::text("study.task.grant-empty")
    );
    anyhow::ensure!(
        form.selected_tools
            .iter()
            .all(|n| tools.iter().any(|t| t.name == n)),
        "Selected tool exceeds the profile ceiling"
    );
    let selected = tools
        .iter()
        .filter(|t| form.selected_tools.contains(t.name))
        .collect::<Vec<_>>();
    let write = selected.iter().any(|t| t.write);
    let literature = selected.iter().any(|t| t.domain == GrantDomain::Literature);
    let workspace = selected.iter().any(|t| t.domain == GrantDomain::Workspace);
    if literature {
        anyhow::ensure!(
            !form.selected_refs.is_empty()
                && form.selected_refs.len() <= litshop_research::MAX_RESEARCH_SCOPE_ITEMS
                && form
                    .selected_refs
                    .is_subset(&attached_ref_ids(&form.snapshot)),
            i18n::text("study.task.refs-required")
        );
    }
    Ok((
        if write {
            ResearchMode::NativeWrite
        } else {
            ResearchMode::NativeRead
        },
        if literature {
            ResearchScopeChoice::Selected
        } else {
            ResearchScopeChoice::ProjectOnly
        },
        workspace,
    ))
}

struct PendingReview {
    task_id: String,
    revision: u64,
    profile: AgentProfile,
    profile_auth: bool,
    rx: mpsc::Receiver<Result<(AgentLaunchReview, Option<project_review::SessionReview>)>>,
}

#[derive(Default)]
pub(super) struct SchedulerUi {
    root: Option<PathBuf>,
    project_name: String,
    project_generation: u64,
    library: PathBuf,
    runner: Option<StudyRunner>,
    snapshot: Option<StudySnapshot>,
    form: Option<TaskForm>,
    mutation: Option<MutationReview>,
    pending: Option<PendingReview>,
    review: Option<StudyAttemptReview>,
    review_token: Option<Arc<()>>,
    grant_form: Option<TaskGrantForm>,
    grant_review: Option<project_review::SessionReview>,
    // Exact run token and immutable attempt label. Never deny another task's
    // approval card merely because one scheduler attempt stopped.
    workspace_sessions: BTreeMap<String, (String, String)>,
    finished_workspace_sessions: Vec<String>,
    profile_id: Option<String>,
    profile_auth: bool,
    goal: Option<Entity<InputState>>,
    page: usize,
    history: Option<Vec<StudyEvent>>,
    history_after: u64,
    selected: Option<String>,
    error: Option<String>,
}
impl SchedulerUi {
    pub(super) fn is_open(&self) -> bool {
        self.root.is_some()
    }
    fn active_count(&self) -> usize {
        self.runner.as_ref().map_or(0, StudyRunner::active_count)
    }
    fn current_runner(&mut self) -> Result<&mut StudyRunner> {
        self.runner
            .as_mut()
            .context("Study schedule not initialized")
    }
    fn idle_edit(&self) -> bool {
        self.active_count() == 0
            && self.pending.is_none()
            && self.review.is_none()
            && self.grant_form.is_none()
            && self.form.is_none()
            && self.mutation.is_none()
    }
    fn assert_project(&self) -> Result<StudyProject> {
        let p = StudyProject::open(
            self.root.as_ref().context("Project unavailable")?,
            &self.library,
        )?;
        p.revalidate()?;
        anyhow::ensure!(
            p.snapshot()?.generation == self.project_generation,
            "Project revision changed; close and reopen the task board"
        );
        Ok(p)
    }
    fn refresh(&mut self) -> Result<()> {
        self.snapshot = self
            .runner
            .as_ref()
            .map(StudyRunner::snapshot)
            .transpose()?;
        self.page = self.page.min(
            self.snapshot
                .as_ref()
                .map_or(0, |s| s.tasks.len().saturating_sub(1) / PAGE),
        );
        Ok(())
    }
    fn report(&mut self, result: Result<()>) {
        self.error = result.err().map(|e| format!("{e:#}"));
    }
    pub(super) fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(r) = &mut self.runner {
            match r.poll() {
                Ok(true) => {
                    let v = self.refresh();
                    if let Err(e) = v {
                        self.error = Some(format!("{e:#}"));
                    }
                    changed = true;
                }
                Ok(false) => {}
                Err(e) => {
                    let message = format!("{e:#}");
                    if self.error.as_ref() != Some(&message) {
                        self.error = Some(message);
                        changed = true;
                    }
                }
            }
        }
        if let Some(p) = &self.pending {
            let reply = match p.rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow!("Agent review worker disconnected")))
                }
            };
            if let Some(reply) = reply {
                let p = self.pending.take().expect("pending review checked");
                let result = (|| {
                    self.assert_project()?;
                    let (launch, grant) = reply?;
                    anyhow::ensure!(
                        launch.profile() == &p.profile,
                        "Profile changed during review"
                    );
                    let mut review = self
                        .runner
                        .as_ref()
                        .context("Study unavailable")?
                        .review_with_profile_auth(&p.task_id, launch, p.profile_auth)?;
                    anyhow::ensure!(
                        review.task().revision == p.revision,
                        "Task changed during review"
                    );
                    if let Some(grant) = grant {
                        let binding = grant
                            .binding
                            .as_ref()
                            .context("Attempt project binding missing")?;
                        anyhow::ensure!(
                            Some(&binding.root) == self.root.as_ref()
                                && binding.generation == self.project_generation,
                            "Attempt project changed"
                        );
                        let mut scope = grant.owner_scope(grant.mode)?;
                        scope["workspace_scope"] = grant
                            .workspace_scope_details()
                            .unwrap_or(serde_json::Value::Null);
                        review = review.with_research(
                            binding.root.clone(),
                            binding.id.clone(),
                            binding.generation,
                            grant.definitions(),
                            scope,
                            grant.owner_project()?,
                        )?;
                        self.grant_review = Some(grant);
                    }
                    self.review = Some(review);
                    self.review_token = Some(Arc::new(()));
                    Ok(())
                })();
                self.report(result);
                changed = true;
            }
        }
        if let Some(snapshot) = &self.snapshot {
            let closing = self
                .runner
                .as_ref()
                .map(StudyRunner::attempts_closing)
                .unwrap_or_default()
                .into_iter()
                .collect::<BTreeSet<_>>();
            let live: BTreeSet<&str> = snapshot
                .tasks
                .iter()
                .filter_map(|t| t.active_run.as_deref())
                .collect();
            let finished = self
                .workspace_sessions
                .keys()
                .filter(|run| !live.contains(run.as_str()) || closing.contains(*run))
                .cloned()
                .collect::<Vec<_>>();
            for run in finished {
                if let Some((_, label)) = self.workspace_sessions.remove(&run) {
                    self.finished_workspace_sessions.push(label);
                    changed = true;
                }
            }
        }
        changed
    }
    pub(super) fn drain_finished_workspace_sessions(&mut self) -> Vec<String> {
        std::mem::take(&mut self.finished_workspace_sessions)
    }
    pub(super) fn shutdown(&mut self) {
        // Adapter retains lock until child shutdown; no attempt is reported
        // cancelled merely because a window stopped rendering.
        if let Some(r) = self.runner.as_mut() {
            let _ = r.shutdown();
        }
    }
    fn close(&mut self) -> Result<()> {
        anyhow::ensure!(
            self.active_count() == 0 && self.pending.is_none(),
            i18n::text("study.task.close-busy")
        );
        anyhow::ensure!(
            self.workspace_sessions.is_empty(),
            i18n::text("study.task.close-busy")
        );
        let labels = std::mem::take(&mut self.finished_workspace_sessions);
        *self = Self::default();
        self.finished_workspace_sessions = labels;
        Ok(())
    }
    fn initialize(&mut self, goal: &str) -> Result<()> {
        anyhow::ensure!(self.runner.is_none(), "Schedule already exists");
        let p = self.assert_project()?;
        let plan_title = p.snapshot()?.name;
        // Mirror the store's checked admission before creating its directory;
        // a malformed owner draft must not leave an empty failed control path.
        anyhow::ensure!(
            goal.len() <= 16 * 1024 && !goal.contains('\0'),
            "Invalid study goal"
        );
        anyhow::ensure!(
            !plan_title.trim().is_empty() && plan_title.len() <= 512 && !plan_title.contains('\0'),
            "Invalid study title"
        );
        let control = p.root().join("schedule");
        // Never overwrite an existing, failed, or corrupt control directory.
        std::fs::create_dir(&control)?;
        self.runner = Some(StudyRunner::new(
            StudyStore::create(&control, &plan_title, goal)?,
            2,
        )?);
        self.goal = None;
        self.refresh()
    }
    fn load_history(&mut self, after: u64) -> Result<()> {
        let events = self
            .runner
            .as_ref()
            .context("Schedule unavailable")?
            .history(after, HISTORY_PAGE)?;
        self.history = Some(events);
        self.history_after = after;
        Ok(())
    }
    fn selected_task(&self) -> Option<&StudyTask> {
        self.snapshot
            .as_ref()?
            .tasks
            .iter()
            .find(|t| Some(&t.id) == self.selected.as_ref())
    }
    fn apply_form(&mut self, cx: &Context<AgentWindow>) -> Result<()> {
        self.assert_project()?;
        let f = self.form.as_ref().context("Task form unavailable")?;
        let spec = TaskSpec {
            title: f.title.read(cx).value().to_string(),
            prompt: f.prompt.read(cx).value().to_string(),
            dependencies: f.dependencies.iter().cloned().collect(),
            parent_id: f.parent.clone(),
        };
        let target = f.target.clone();
        let s = self.current_runner()?.store_mut()?;
        if let Some((id, revision)) = target {
            s.edit_task(&id, revision, spec)?;
            self.selected = Some(id);
        } else {
            self.selected = Some(s.add_task(spec)?);
        }
        self.form = None;
        self.refresh()
    }
    fn apply_mutation(&mut self, cx: &Context<AgentWindow>) -> Result<()> {
        self.assert_project()?;
        let m = self.mutation.as_ref().context("Review unavailable")?;
        let reason = m.reason.read(cx).value().to_string();
        let task = m.task.clone();
        let op = m.operation;
        let s = self.current_runner()?.store_mut()?;
        match op {
            Mutation::Invalidate => s.invalidate(&task.id, task.revision, &reason)?,
            Mutation::Retry => s.retry(&task.id, task.revision, &reason)?,
            Mutation::Cancel => s.cancel(&task.id, task.revision, &reason)?,
        };
        self.mutation = None;
        self.refresh()
    }
    fn selected_ready(&self) -> bool {
        self.selected_task()
            .is_some_and(|t| t.status == TaskStatus::Pending && t.blocked_by.is_empty())
    }
}

fn label(key: &str) -> Div {
    div()
        .text_xs()
        .text_color(rgb(ds::MUTED))
        .child(i18n::text(key))
}
fn act(id: impl Into<ElementId>, icon: &'static str, key: &str, enabled: bool) -> Stateful<Div> {
    ds::action(id, icon, i18n::action(key), true).when(!enabled, |d| d.opacity(0.4))
}
fn status_key(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Pending => "study.task.pending",
        TaskStatus::Claimed => "study.task.claimed",
        TaskStatus::Running => "study.task.running",
        TaskStatus::Succeeded => "study.task.succeeded",
        TaskStatus::Failed => "study.task.failed",
        TaskStatus::Cancelled => "study.task.cancelled",
        TaskStatus::Interrupted => "study.task.interrupted",
        TaskStatus::Invalidated => "study.task.invalidated",
    }
}
fn status_icon(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Pending => "clock",
        TaskStatus::Claimed | TaskStatus::Running => "agent",
        TaskStatus::Succeeded => "check",
        TaskStatus::Failed => "warning",
        TaskStatus::Cancelled | TaskStatus::Interrupted => "stop",
        TaskStatus::Invalidated => "close",
    }
}
fn status_color(s: TaskStatus) -> u32 {
    match s {
        TaskStatus::Succeeded => 0x18803E,
        TaskStatus::Failed => ds::DANGER,
        TaskStatus::Claimed | TaskStatus::Running => ds::ACCENT,
        _ => ds::MUTED,
    }
}
fn mutate_key(op: Mutation) -> &'static str {
    match op {
        Mutation::Invalidate => "study.task.invalidate",
        Mutation::Retry => "study.task.retry",
        Mutation::Cancel => "study.task.cancel",
    }
}
fn full_text(value: &str) -> String {
    value
        .split('\n')
        .flat_map(approval_chunks)
        .collect::<Vec<_>>()
        .join("\n")
}
fn text_block(key: &str, text: &str) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(label(key))
        .child(
            div()
                .text_sm()
                .p_2()
                .rounded_md()
                .bg(rgb(0xF4F5F7))
                .child(full_text(text)),
        )
}

impl AgentWindow {
    pub(super) fn open_scheduler_board(
        &mut self,
        root: PathBuf,
        name: String,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_navigation_blocked() || self.scheduler_ui.is_open() {
            return;
        }
        self.scheduler_ui = SchedulerUi {
            root: Some(root),
            project_name: name,
            project_generation: generation,
            library: self.library_root.clone(),
            profile_id: self.registry.default_id.clone(),
            goal: Some(input_hint(window, cx, 3, "", i18n::text("study.task.goal"))),
            ..Default::default()
        };
        let result = (|| {
            let p = self.scheduler_ui.assert_project()?;
            let control = p.root().join("schedule");
            match std::fs::symlink_metadata(&control) {
                Ok(_) => {
                    self.scheduler_ui.runner =
                        Some(StudyRunner::new(StudyStore::open(&control)?, 2)?)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            self.scheduler_ui.refresh()
        })();
        self.scheduler_ui.report(result);
        cx.notify();
    }
    fn task_form(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.scheduler_ui;
        if !state.idle_edit() {
            return;
        }
        let (target, title, prompt, dependencies, parent) = if edit {
            let Some(t) = state.selected_task() else {
                return;
            };
            if t.status != TaskStatus::Pending {
                return;
            }
            (
                Some((t.id.clone(), t.revision)),
                t.title.clone(),
                t.prompt.clone(),
                t.dependencies.iter().cloned().collect(),
                t.parent_id.clone(),
            )
        } else {
            (None, String::new(), String::new(), BTreeSet::new(), None)
        };
        state.form = Some(TaskForm {
            target,
            title: input_hint(window, cx, 1, &title, i18n::text("study.task.title")),
            prompt: input_hint(window, cx, 5, &prompt, i18n::text("study.task.prompt")),
            dependencies,
            parent,
            page: 0,
        });
        state.error = None;
        cx.notify();
    }
    fn task_mutation(&mut self, operation: Mutation, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.scheduler_ui;
        if !state.idle_edit() {
            return;
        }
        let Some(task) = state.selected_task().cloned() else {
            return;
        };
        state.mutation = Some(MutationReview {
            task,
            operation,
            reason: input_hint(window, cx, 2, "", i18n::text("study.task.reason")),
        });
        state.error = None;
        cx.notify();
    }
    /// Prepare an exact launch for a single task. The ordinary Run action
    /// deliberately has no tool authority. Only the separate chooser can
    /// submit a nonempty, task/profile/project-bound selection.
    fn task_prepare_review(&mut self) -> Result<()> {
        self.task_prepare_review_inner(None)
    }
    fn task_open_grants(&mut self) -> Result<()> {
        self.reload()?;
        let state = &mut self.scheduler_ui;
        anyhow::ensure!(
            state.pending.is_none()
                && state.review.is_none()
                && state.grant_form.is_none()
                && state.form.is_none()
                && state.mutation.is_none(),
            "Study review busy"
        );
        let project = state.assert_project()?;
        let snapshot = project.snapshot()?;
        let task = state.selected_task().context("Select a task")?;
        anyhow::ensure!(
            task.status == TaskStatus::Pending && task.blocked_by.is_empty(),
            "Task is not ready"
        );
        let profile = self
            .registry
            .profiles
            .iter()
            .find(|p| p.enabled && Some(&p.id) == state.profile_id.as_ref())
            .context(i18n::text("study.task.choose-agent"))?
            .clone();
        anyhow::ensure!(
            !selectable_tools(&profile).is_empty(),
            i18n::text("study.task.grant-unavailable")
        );
        state.grant_form = Some(TaskGrantForm {
            task_id: task.id.clone(),
            task_revision: task.revision,
            profile,
            project: project_review::ProjectBinding::from_snapshot(project.root(), &snapshot),
            snapshot,
            selected_tools: BTreeSet::new(),
            selected_refs: BTreeSet::new(),
            page: 0,
        });
        Ok(())
    }
    fn task_prepare_grants(&mut self) -> Result<()> {
        let form = self
            .scheduler_ui
            .grant_form
            .take()
            .context("Task grant chooser unavailable")?;
        // Preserve the owner draft after admission errors, but never silently
        // convert it into a plain or broader launch.
        let result = self.task_prepare_review_inner(Some(&form));
        if result.is_err() {
            self.scheduler_ui.grant_form = Some(form);
        }
        result
    }
    fn task_prepare_review_inner(&mut self, form: Option<&TaskGrantForm>) -> Result<()> {
        self.reload()?;
        let state = &mut self.scheduler_ui;
        anyhow::ensure!(
            state.pending.is_none()
                && state.review.is_none()
                && state.grant_review.is_none()
                && state.form.is_none()
                && state.mutation.is_none()
                && state.grant_form.is_none(),
            "Study review busy"
        );
        let project = state.assert_project()?;
        let task = state.selected_task().context("Select a task")?;
        anyhow::ensure!(
            task.status == TaskStatus::Pending && task.blocked_by.is_empty(),
            "Task is not ready"
        );
        let id = task.id.clone();
        let revision = task.revision;
        let profile = self
            .registry
            .profiles
            .iter()
            .find(|p| p.enabled && Some(&p.id) == state.profile_id.as_ref())
            .context(i18n::text("study.task.choose-agent"))?
            .clone();
        let preparation = if let Some(form) = form {
            let snapshot = project.snapshot()?;
            anyhow::ensure!(
                form.task_id == id
                    && form.task_revision == revision
                    && form.profile == profile
                    && snapshot == form.snapshot
                    && project_review::ProjectBinding::from_snapshot(project.root(), &snapshot)
                        == form.project,
                i18n::text("research.project.stale")
            );
            let (mode, scope, workspace) = grant_options(form)?;
            let binding = LaunchReviewBinding {
                local_id: format!("task-{}-r{}", id, revision),
                profile: profile.clone(),
                mode,
                scope,
                project: Some(form.project.clone()),
                context: ResearchContext {
                    selected_ids: if scope == ResearchScopeChoice::Selected {
                        form.selected_refs.clone()
                    } else {
                        BTreeSet::new()
                    },
                    collection_keys: BTreeSet::new(),
                },
                test: false,
                history: None,
                workspace,
            };
            Some((
                project_review::GrantPreparation {
                    binding,
                    project_snapshot: Some(snapshot),
                    library_root: state.library.clone(),
                    host: self.research_control.clone(),
                },
                form.selected_tools.clone(),
            ))
        } else {
            None
        };
        let worker = profile.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("study-attempt-review".into())
            .spawn(move || {
                let result = (|| {
                    let launch = worker.review()?;
                    let grant = preparation
                        .map(|(p, names)| p.prepare_exact(names))
                        .transpose()?;
                    Ok((launch, grant))
                })();
                let _ = tx.send(result);
            })?;
        state.pending = Some(PendingReview {
            task_id: id,
            revision,
            profile,
            profile_auth: state.profile_auth,
            rx,
        });
        Ok(())
    }
    fn task_approve_review(&mut self, token: &Arc<()>, approved: bool) -> Result<()> {
        anyhow::ensure!(
            self.scheduler_ui
                .review_token
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, token)),
            "Attempt review changed"
        );
        self.scheduler_ui.review_token = None;
        let review = self
            .scheduler_ui
            .review
            .take()
            .context("Attempt review unavailable")?;
        let grant = self.scheduler_ui.grant_review.take();
        if !approved {
            return Ok(());
        }
        self.reload()?;
        self.scheduler_ui.assert_project()?;
        anyhow::ensure!(
            self.registry
                .profiles
                .iter()
                .any(|p| p == review.launch().profile()),
            "Agent profile changed; review again"
        );
        if let Some(grant) = grant {
            let workspace = grant.owner_workspace()?.is_some();
            let id = review.task().id.clone();
            let label = format!("Research task-{}-r{}", id, review.task().revision);
            // Queue gate is unique for this exact attempt review. If issuing
            // a lease or dispatch fails, deny every late card for this label.
            let result = (|| {
                let reviewer = self.workspace_reviews.reviewer_for_session(&label);
                let lease =
                    grant.approve_with_workspace(self.research_control.as_ref(), reviewer)?;
                self.scheduler_ui
                    .current_runner()?
                    .approve_with_research(review, lease, true)
            })();
            match result {
                Ok(run) => {
                    if workspace {
                        self.scheduler_ui
                            .workspace_sessions
                            .insert(run, (id, label));
                    } else {
                        self.workspace_reviews.deny_session(&label);
                    }
                }
                Err(e) => {
                    self.workspace_reviews.deny_session(&label);
                    return Err(e);
                }
            }
        } else {
            self.scheduler_ui.current_runner()?.approve(review, true)?;
        }
        self.scheduler_ui.refresh()
    }
    fn task_cancel_active(&mut self, id: &str, token: &str) -> Result<()> {
        if let Some((owner, label)) = self.scheduler_ui.workspace_sessions.get(token) {
            anyhow::ensure!(owner == id, "Attempt owner mismatch");
            self.workspace_reviews.deny_session(label);
        }
        self.scheduler_ui.current_runner()?.cancel(id, token)?;
        self.scheduler_ui.refresh()
    }
    pub(super) fn render_scheduler_board(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.scheduler_ui;
        let can_close = state.active_count() == 0 && state.pending.is_none();
        let header = div()
            .h(px(44.))
            .flex_shrink_0()
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(ds::LINE))
            .child(
                act(
                    "task-board-back",
                    "chevron-left",
                    "study.task.back",
                    can_close,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let r = this.scheduler_ui.close();
                    this.scheduler_ui.report(r);
                    cx.notify();
                })),
            )
            .child(heading(i18n::text("study.task.board")))
            .child(muted(approval_visible(&state.project_name)))
            .child(div().flex_1())
            .children((state.active_count() > 0).then(|| {
                muted(i18n::format_text(
                    "study.task.active-count",
                    &[("count", state.active_count().to_string())],
                ))
            }));
        let body = if state.pending.is_some() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(muted(i18n::text("study.task.preparing")))
        } else if let Some(review) = &state.review {
            self.render_task_launch_review(review, cx)
        } else if let Some(form) = &state.grant_form {
            self.render_task_grants(form, cx)
        } else if let Some(f) = &state.form {
            self.render_task_form(f, cx)
        } else if let Some(m) = &state.mutation {
            self.render_task_mutation(m, cx)
        } else if let Some(history) = &state.history {
            self.render_task_history(history, cx)
        } else if let Some(snapshot) = &state.snapshot {
            self.render_task_list(snapshot, cx)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(heading(i18n::text("study.task.initialize")))
                .child(muted(i18n::text("study.task.init-hint")))
                .children(state.goal.as_ref().map(|goal| Input::new(goal)))
                .child(
                    act(
                        "task-board-init",
                        "add",
                        "study.task.initialize",
                        state.error.is_none(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let goal = this
                            .scheduler_ui
                            .goal
                            .as_ref()
                            .map(|g| g.read(cx).value().to_string())
                            .unwrap_or_default();
                        let r = this.scheduler_ui.initialize(&goal);
                        this.scheduler_ui.report(r);
                        cx.notify();
                    })),
                )
        };
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .children(state.error.as_ref().map(|error| {
                div()
                    .id("study-task-error")
                    .max_h(px(100.))
                    .overflow_y_scroll()
                    .p_2()
                    .text_sm()
                    .text_color(rgb(ds::DANGER))
                    .child(full_text(error))
            }))
    }
    fn render_task_list(&self, snap: &StudySnapshot, cx: &mut Context<Self>) -> Div {
        let state = &self.scheduler_ui;
        let page = state.page;
        let pages = snap.tasks.len().div_ceil(PAGE).max(1);
        let idle = state.idle_edit();
        let profiles = self
            .registry
            .profiles
            .iter()
            .filter(|p| p.enabled)
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect::<Vec<_>>();
        let chosen = profiles
            .iter()
            .find(|p| Some(&p.0) == state.profile_id.as_ref())
            .map(|p| approval_visible(&p.1))
            .unwrap_or_else(|| i18n::text("study.task.choose-agent").into());
        let weak = cx.weak_entity();
        let cap = state.runner.as_ref().map_or(2, StudyRunner::max_active);
        let menu = Button::new("study-task-agent")
            .small()
            .label(chosen)
            .dropdown_menu(move |menu, _, _| {
                let mut m = menu;
                for (id, name) in profiles.clone() {
                    let w = weak.clone();
                    m = m.item(PopupMenuItem::new(approval_visible(&name)).on_click(
                        move |_, _, cx| {
                            let _ = w.update(cx, |this, cx| {
                                this.scheduler_ui.profile_id = Some(id.clone());
                                this.scheduler_ui.profile_auth = false;
                                cx.notify();
                            });
                        },
                    ));
                }
                m
            });
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(act("task-new", "add", "study.task.add", idle).on_click(
                        cx.listener(|this, _, window, cx| this.task_form(false, window, cx)),
                    ))
                    .child(
                        act("task-history", "history", "study.task.history", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                let r = this.scheduler_ui.load_history(0);
                                this.scheduler_ui.report(r);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(div().flex_1())
                    .child(muted(i18n::text("study.task.cap")))
                    .children([1usize, 2, 4].into_iter().map(|n| {
                        ds::action(
                            ("task-cap", n),
                            "grid",
                            i18n::selected(i18n::data(n.to_string()), cap == n),
                            true,
                        )
                        .when(!idle, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.scheduler_ui.idle_edit() {
                                let r = this
                                    .scheduler_ui
                                    .current_runner()
                                    .and_then(|r| r.set_max_active(n));
                                this.scheduler_ui.report(r);
                                cx.notify();
                            }
                        }))
                    }))
                    .child(menu)
                    .child(
                        ds::action(
                            "task-profile-auth",
                            "shield",
                            i18n::selected(i18n::action("study.task.auth"), state.profile_auth),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scheduler_ui.profile_auth = !this.scheduler_ui.profile_auth;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(ds::MUTED))
                    .child(format!(
                        "{} · {} {}",
                        approval_visible(&snap.title),
                        i18n::text("study.task.revision"),
                        snap.revision
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .w(px(220.))
                            .flex_shrink_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .border_r_1()
                            .border_color(rgb(ds::LINE))
                            .child(
                                div()
                                    .id("task-list")
                                    .overflow_y_scroll()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .px_2()
                                    .children(
                                        snap.tasks
                                            .iter()
                                            .enumerate()
                                            .skip(page * PAGE)
                                            .take(PAGE)
                                            .map(|(i, t)| {
                                                let id = t.id.clone();
                                                let active = state.selected.as_ref() == Some(&id);
                                                div()
                                                    .id(("task-row", i))
                                                    .tab_index(0)
                                                    .px_2()
                                                    .py_2()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(rgb(0xEBECEE)))
                                                    .when(active, |s| s.bg(rgb(0xE6E7E9)))
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(ds::icon(
                                                        status_icon(t.status),
                                                        status_color(t.status),
                                                        15.,
                                                    ))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .flex()
                                                            .flex_col()
                                                            .gap_1()
                                                            .child(
                                                                div().truncate().text_sm().child(
                                                                    approval_visible(&t.title),
                                                                ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(rgb(status_color(
                                                                        t.status,
                                                                    )))
                                                                    .child(format!(
                                                                        "{} · r{}",
                                                                        i18n::compact(status_key(
                                                                            t.status
                                                                        )),
                                                                        t.revision
                                                                    )),
                                                            ),
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.scheduler_ui.selected =
                                                            Some(id.clone());
                                                        cx.notify();
                                                    }))
                                            }),
                                    ),
                            )
                            .children((pages > 1).then(|| {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap_2()
                                    .child(
                                        act(
                                            "task-page-prev",
                                            "chevron-left",
                                            "study.previous",
                                            page > 0,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.scheduler_ui.page =
                                                    this.scheduler_ui.page.saturating_sub(1);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(muted(format!("{}/{}", page + 1, pages)))
                                    .child(
                                        act(
                                            "task-page-next",
                                            "chevron-right",
                                            "study.next",
                                            page + 1 < pages,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.scheduler_ui.page =
                                                    (this.scheduler_ui.page + 1).min(pages - 1);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                            })),
                    )
                    .child(
                        state
                            .selected_task()
                            .map(|t| self.render_task_detail(t, snap, cx))
                            .unwrap_or_else(|| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(muted(i18n::text("study.task.choose")))
                            }),
                    ),
            )
    }
    fn render_task_detail(
        &self,
        t: &StudyTask,
        snap: &StudySnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.scheduler_ui;
        let idle = state.idle_edit();
        let task_id = t.id.clone();
        let token = t.active_run.clone();
        let revision = t.revision;
        let can_run = state.selected_ready()
            && state.active_count() < state.runner.as_ref().map_or(0, StudyRunner::max_active);
        let deps = t
            .dependencies
            .iter()
            .map(|id| {
                let d = snap.tasks.iter().find(|t| &t.id == id);
                format!(
                    "{} · {}{}",
                    d.map(|x| approval_visible(&x.title)).unwrap_or_default(),
                    id,
                    if t.blocked_by.contains(id) {
                        " ⚠"
                    } else {
                        ""
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .p_2()
                    .border_b_1()
                    .border_color(rgb(ds::LINE))
                    .children((t.status == TaskStatus::Pending).then(|| {
                        act("task-edit", "compose", "study.edit", idle).on_click(
                            cx.listener(|this, _, window, cx| this.task_form(true, window, cx)),
                        )
                    }))
                    .children((t.status == TaskStatus::Pending).then(|| {
                        act("task-run", "send", "study.task.run", can_run).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if can_run {
                                    let r = this.task_prepare_review();
                                    this.scheduler_ui.report(r);
                                    cx.notify();
                                }
                            },
                        ))
                    }))
                    .children((t.status == TaskStatus::Pending).then(|| {
                        act(
                            "task-grant-run",
                            "shield",
                            "study.task.grant-tools",
                            can_run,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if can_run {
                                let result = this.task_open_grants();
                                this.scheduler_ui.report(result);
                                cx.notify();
                            }
                        }))
                    }))
                    .children((t.status == TaskStatus::Pending).then(|| {
                        act("task-cancel", "close", "study.task.cancel", idle).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.task_mutation(Mutation::Cancel, window, cx)
                            }),
                        )
                    }))
                    .children(t.active_run.as_ref().map(|_| {
                        act("task-stop", "close", "study.task.stop", true).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(run) = token.as_ref() {
                                    let r = this.task_cancel_active(&task_id, run);
                                    this.scheduler_ui.report(r);
                                    cx.notify();
                                }
                            },
                        ))
                    }))
                    .children(
                        matches!(
                            t.status,
                            TaskStatus::Succeeded
                                | TaskStatus::Failed
                                | TaskStatus::Cancelled
                                | TaskStatus::Interrupted
                        )
                        .then(|| {
                            act("task-retry", "refresh", "study.task.retry", idle).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.task_mutation(Mutation::Retry, window, cx)
                                }),
                            )
                        }),
                    )
                    .children(
                        (!t.status.is_active() && t.status != TaskStatus::Invalidated).then(|| {
                            act("task-invalidate", "warning", "study.task.invalidate", idle)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.task_mutation(Mutation::Invalidate, window, cx)
                                }))
                        }),
                    ),
            )
            .child(
                div()
                    .id("task-detail-scroll")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(heading(approval_visible(&t.title)))
                    .child(muted(format!(
                        "{} · r{}",
                        i18n::text(status_key(t.status)),
                        revision
                    )))
                    .child(text_block("study.task.identifier", &t.id))
                    .child(text_block("study.task.prompt", &t.prompt))
                    .children(
                        t.parent_id
                            .as_ref()
                            .map(|p| text_block("study.task.parent", p)),
                    )
                    .children(
                        (!deps.is_empty()).then(|| text_block("study.task.dependencies", &deps)),
                    )
                    .children(
                        (!t.blocked_by.is_empty()).then(|| muted(i18n::text("study.task.blocked"))),
                    )
                    .children(
                        t.last_output
                            .as_ref()
                            .map(|o| text_block("study.task.output", o)),
                    ),
            )
    }
    fn render_task_grants(&self, form: &TaskGrantForm, cx: &mut Context<Self>) -> Div {
        let rows = selectable_tools(&form.profile);
        let literature = rows
            .iter()
            .any(|r| r.domain == GrantDomain::Literature && form.selected_tools.contains(r.name));
        let mut refs = BTreeMap::new();
        for v in form
            .snapshot
            .references
            .iter()
            .filter_map(|r| r.current())
            .filter(|v| v.status == ReferenceStatus::Attached)
        {
            refs.entry(v.literature.unit_id.clone())
                .or_insert_with(|| v.literature.title.clone());
        }
        let page = form.page;
        let pages = refs.len().div_ceil(PAGE).max(1);
        let ready = grant_options(form).is_ok();
        let mut groups = div().flex().flex_col().gap_2();
        for (domain, key) in [
            (GrantDomain::Project, "study.task.grant-project"),
            (GrantDomain::Literature, "study.task.grant-literature"),
            (GrantDomain::Workspace, "study.task.grant-workspace"),
        ] {
            let group = rows
                .iter()
                .filter(|r| r.domain == domain)
                .collect::<Vec<_>>();
            if group.is_empty() {
                continue;
            }
            groups = groups.child(heading(i18n::text(key))).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(group.into_iter().map(|row| {
                        let name = row.name;
                        let selected = form.selected_tools.contains(name);
                        let title = format!(
                            "{} · {}",
                            name,
                            i18n::compact(if row.write {
                                "study.task.grant-write"
                            } else {
                                "study.task.grant-read"
                            })
                        );
                        ds::action(
                            SharedString::from(format!("task-grant-{name}")),
                            if selected { "check" } else { "add" },
                            i18n::selected(i18n::data(title), selected),
                            true,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(draft) = this.scheduler_ui.grant_form.as_mut() {
                                if !draft.selected_tools.remove(name) {
                                    draft.selected_tools.insert(name.into());
                                }
                                if !selectable_tools(&draft.profile).iter().any(|r| {
                                    r.domain == GrantDomain::Literature
                                        && draft.selected_tools.contains(r.name)
                                }) {
                                    draft.selected_refs.clear();
                                }
                                cx.notify();
                            }
                        }))
                    })),
            );
        }
        div().flex_1().min_h_0().min_w_0().flex().flex_col()
            .child(div().id("task-grants-scroll").flex_1().min_h_0().overflow_y_scroll().p_3().flex().flex_col().gap_2()
                .child(heading(i18n::text("study.task.grant-choose")))
                .child(muted(format!("{} · r{} · {} · r{}",approval_visible(&form.profile.name),form.profile.revision,form.task_id,form.task_revision)))
                .child(muted(format!("{} · {} · r{}",approval_visible(&form.project.name),form.project.id,form.project.generation)))
                .child(muted(i18n::text("study.task.grant-hint")))
                .child(groups)
                .children(literature.then(||div().flex().flex_col().gap_2().border_t_1().border_color(rgb(ds::LINE)).pt_2()
                    .child(div().flex().items_center().gap_2().flex_wrap().child(heading(i18n::text("study.task.grant-refs"))).child(muted(format!("{} / {}",form.selected_refs.len(),refs.len())))
                        .child(act("task-grant-ref-all","check","study.task.grant-all",!refs.is_empty()&&refs.len()<=litshop_research::MAX_RESEARCH_SCOPE_ITEMS).on_click(cx.listener(|this,_,_,cx|{
                            if let Some(f)=this.scheduler_ui.grant_form.as_mut(){let ids=attached_ref_ids(&f.snapshot);if ids.len()<=litshop_research::MAX_RESEARCH_SCOPE_ITEMS{f.selected_refs=ids;cx.notify();}}
                        })))
                        .child(act("task-grant-ref-clear","close","study.task.grant-clear",true).on_click(cx.listener(|this,_,_,cx|{if let Some(f)=this.scheduler_ui.grant_form.as_mut(){f.selected_refs.clear();cx.notify();}}))))
                    .children(refs.iter().enumerate().skip(page*PAGE).take(PAGE).map(|(index,(id,title))|{
                        let id=id.clone();let selected=form.selected_refs.contains(&id);let id_label=id.clone();
                        div().min_w_0().flex().items_center().gap_2().child(ds::action(("task-grant-reference",index),if selected{"check"}else{"add"},i18n::selected(i18n::action("study.task.grant-ref-select"),selected),true).on_click(cx.listener(move|this,_,_,cx|{
                            if let Some(f)=this.scheduler_ui.grant_form.as_mut(){if !f.selected_refs.remove(&id)&&f.selected_refs.len()<litshop_research::MAX_RESEARCH_SCOPE_ITEMS{f.selected_refs.insert(id.clone());}cx.notify();}
                        }))).child(div().min_w_0().flex_1().text_sm().child(approval_visible(title))).child(div().text_xs().text_color(rgb(ds::MUTED)).child(id_label))
                    }))
                    .children((pages>1).then(||div().flex().justify_center().items_center().gap_1()
                        .child(act("task-grant-prev","chevron-left","study.previous",page>0).on_click(cx.listener(|this,_,_,cx|{if let Some(f)=this.scheduler_ui.grant_form.as_mut(){f.page=f.page.saturating_sub(1);cx.notify();}})))
                        .child(muted(format!("{}/{}",page+1,pages)))
                        .child(act("task-grant-next","chevron-right","study.next",page+1<pages).on_click(cx.listener(move|this,_,_,cx|{if let Some(f)=this.scheduler_ui.grant_form.as_mut(){f.page=(f.page+1).min(pages-1);cx.notify();}})))))))
                .child(muted(i18n::text("study.task.grant-mutation-hint"))))
            .child(div().h(px(48.)).p_2().flex().items_center().justify_end().gap_2().border_t_1().border_color(rgb(ds::LINE))
                .child(act("task-grants-deny","close","study.cancel",true).on_click(cx.listener(|this,_,_,cx|{this.scheduler_ui.grant_form=None;this.scheduler_ui.error=None;cx.notify();})))
                .child(act("task-grants-review","shield","study.task.grant-review",ready).on_click(cx.listener(|this,_,_,cx|{let r=this.task_prepare_grants();this.scheduler_ui.report(r);cx.notify();}))))
    }
    fn render_task_form(&self, f: &TaskForm, cx: &mut Context<Self>) -> Div {
        let state = &self.scheduler_ui;
        let tasks = state
            .snapshot
            .as_ref()
            .map(|s| s.tasks.as_slice())
            .unwrap_or_default();
        let page = f.page;
        let pages = tasks.len().div_ceil(PAGE).max(1);
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("task-form-scroll")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(heading(i18n::text(if f.target.is_some() {
                        "study.edit"
                    } else {
                        "study.task.add"
                    })))
                    .child(label("study.task.title"))
                    .child(Input::new(&f.title))
                    .child(label("study.task.prompt"))
                    .child(Input::new(&f.prompt))
                    .child(label("study.task.dependencies"))
                    .child(muted(i18n::format_text(
                        "study.task.dep-count",
                        &[("count", f.dependencies.len().to_string())],
                    )))
                    .child(label("study.task.parent"))
                    .child(muted(
                        f.parent
                            .clone()
                            .unwrap_or_else(|| i18n::text("study.task.none").into()),
                    ))
                    .children(
                        tasks
                            .iter()
                            .enumerate()
                            .skip(page * PAGE)
                            .take(PAGE)
                            .filter(|(_, t)| f.target.as_ref().is_none_or(|(id, _)| id != &t.id))
                            .map(|(i, t)| {
                                let dep = t.id.clone();
                                let parent = t.id.clone();
                                let selected = f.dependencies.contains(&dep);
                                let is_parent = f.parent.as_ref() == Some(&parent);
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_sm()
                                            .child(approval_visible(&t.title)),
                                    )
                                    .child(
                                        ds::action(
                                            ("task-dependency", i),
                                            if selected { "check" } else { "add" },
                                            i18n::selected(
                                                i18n::action("study.task.dependency"),
                                                selected,
                                            ),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(f) = this.scheduler_ui.form.as_mut() {
                                                    if !f.dependencies.remove(&dep) {
                                                        f.dependencies.insert(dep.clone());
                                                    }
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    )
                                    .child(
                                        ds::action(
                                            ("task-parent", i),
                                            "folder",
                                            i18n::selected(
                                                i18n::action("study.task.parent"),
                                                is_parent,
                                            ),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(f) = this.scheduler_ui.form.as_mut() {
                                                    f.parent = if f.parent.as_ref() == Some(&parent)
                                                    {
                                                        None
                                                    } else {
                                                        Some(parent.clone())
                                                    };
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    )
                            }),
                    )
                    .children((pages > 1).then(|| {
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(
                                act("task-form-prev", "chevron-left", "study.previous", page > 0)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(f) = this.scheduler_ui.form.as_mut() {
                                            f.page = f.page.saturating_sub(1);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(muted(format!("{}/{}", page + 1, pages)))
                            .child(
                                act(
                                    "task-form-next",
                                    "chevron-right",
                                    "study.next",
                                    page + 1 < pages,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(f) = this.scheduler_ui.form.as_mut() {
                                            f.page = (f.page + 1).min(pages - 1);
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                    })),
            )
            .child(
                div()
                    .h(px(46.))
                    .p_2()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(ds::LINE))
                    .child(
                        act("task-form-close", "close", "study.cancel", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.scheduler_ui.form = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(act("task-form-save", "check", "study.save", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            let r = this.scheduler_ui.apply_form(cx);
                            this.scheduler_ui.report(r);
                            cx.notify();
                        }),
                    )),
            )
    }
    fn render_task_mutation(&self, m: &MutationReview, cx: &mut Context<Self>) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading(i18n::text(mutate_key(m.operation))))
            .child(text_block("study.task.title", &m.task.title))
            .child(muted(format!("{} · r{}", m.task.id, m.task.revision)))
            .child(muted(i18n::text("study.task.retain-history")))
            .child(label("study.task.reason"))
            .child(Input::new(&m.reason))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        act("task-mutation-deny", "close", "study.cancel", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.scheduler_ui.mutation = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        act("task-mutation-approve", "check", "study.task.confirm", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                let r = this.scheduler_ui.apply_mutation(cx);
                                this.scheduler_ui.report(r);
                                cx.notify();
                            }),
                        ),
                    ),
            )
    }
    fn render_task_launch_review(&self, r: &StudyAttemptReview, cx: &mut Context<Self>) -> Div {
        let task = r.task();
        let token = self
            .scheduler_ui
            .review_token
            .as_ref()
            .expect("attempt review token")
            .clone();
        let deny_token = token.clone();
        let launch = r.launch();
        let profile = launch.profile();
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("task-launch-review-scroll")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(heading(i18n::text("study.task.launch-review")))
                    .child(text_block("study.task.title", &task.title))
                    .child(muted(format!("{} · r{}", task.id, task.revision)))
                    .child(text_block(
                        "study.task.profile",
                        &format!("{} · {} · r{}", profile.name, profile.id, profile.revision),
                    ))
                    .child(text_block(
                        "study.task.program",
                        &launch.program().to_string_lossy(),
                    ))
                    .child(text_block("study.task.hash", launch.sha256()))
                    .child(text_block(
                        "study.task.args",
                        &serde_json::to_string_pretty(&profile.args).unwrap_or_default(),
                    ))
                    .children(launch.auxiliary_hashes().iter().map(|(path, sha)| {
                        text_block(
                            "study.task.auxiliary",
                            &format!("{}\n{}", path.display(), sha),
                        )
                    }))
                    .child(text_block(
                        "study.task.options",
                        &serde_json::to_string_pretty(&profile.config_choices).unwrap_or_default(),
                    ))
                    .child(text_block(
                        "study.task.timeout",
                        &profile.timeout_seconds.to_string(),
                    ))
                    .child(text_block("study.task.route", &launch.network_summary()))
                    .child(text_block(
                        "study.task.auth",
                        &format!(
                            "{}\n{}: {}\n{}: {}",
                            if r.allows_profile_auth() {
                                i18n::text("study.task.auth-allowed")
                            } else {
                                i18n::text("study.task.auth-denied")
                            },
                            i18n::text("study.task.env"),
                            serde_json::to_string(&profile.environment_refs).unwrap_or_default(),
                            i18n::text("study.task.auth-home"),
                            profile.persistent_auth_home
                        ),
                    ))
                    .children(r.research().map(|scope| {
                        text_block(
                            "study.task.grant-summary",
                            &format!(
                                "{} · {} · r{}",
                                scope.project_root.display(),
                                scope.project_id,
                                scope.project_generation
                            ),
                        )
                    }))
                    .children(r.research().map(|scope| {
                        text_block(
                            "study.task.scope",
                            &serde_json::to_string_pretty(&scope.owner_scope).unwrap_or_default(),
                        )
                    }))
                    .children(
                        r.research()
                            .and_then(|scope| scope.owner_project.as_ref())
                            .map(|v| {
                                text_block(
                                    "study.task.project-disclosure",
                                    &serde_json::to_string_pretty(v).unwrap_or_default(),
                                )
                            }),
                    )
                    .children(r.research().map(|scope| {
                        text_block("study.task.system-instructions", scope.system_prompt)
                    }))
                    .children(r.research().map(|scope| {
                        text_block(
                            "study.task.tool-definitions",
                            &serde_json::to_string_pretty(&scope.definitions).unwrap_or_default(),
                        )
                    }))
                    .child(text_block(
                        "study.task.scope",
                        i18n::text(if r.research().is_some() {
                            "study.task.granted-scope-value"
                        } else {
                            "study.task.scope-value"
                        }),
                    ))
                    .child(text_block("study.task.outbound", r.prompt()))
                    .child(muted(i18n::text("study.task.review-hint"))),
            )
            .child(
                div()
                    .h(px(48.))
                    .p_2()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(ds::LINE))
                    .child(
                        act("task-review-deny", "close", "study.cancel", true).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let result = this.task_approve_review(&deny_token, false);
                                this.scheduler_ui.report(result);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        act(
                            "task-review-approve",
                            "check",
                            "study.task.confirm-run",
                            true,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let result = this.task_approve_review(&token, true);
                            this.scheduler_ui.report(result);
                            cx.notify();
                        })),
                    ),
            )
    }
    fn render_task_history(&self, events: &[StudyEvent], cx: &mut Context<Self>) -> Div {
        let after = self.scheduler_ui.history_after;
        let next = events.last().map(|e| e.seq);
        let has_next = events.len() == HISTORY_PAGE;
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(heading(i18n::text("study.task.history")))
                    .child(div().flex_1())
                    .child(
                        act("task-history-back", "chevron-left", "study.task.back", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.scheduler_ui.history = None;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("task-history-list")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(events.iter().map(|e| {
                        div()
                            .p_2()
                            .border_b_1()
                            .border_color(rgb(ds::LINE))
                            .child(muted(format!(
                                "#{} · {} · {}",
                                e.seq,
                                e.task_id.as_deref().unwrap_or(""),
                                e.kind
                            )))
                            .child(div().text_sm().child(full_text(
                                &serde_json::to_string_pretty(&e.payload).unwrap_or_default(),
                            )))
                    })),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        act(
                            "task-history-first",
                            "chevron-left",
                            "study.previous",
                            after > 0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let r = this.scheduler_ui.load_history(0);
                            this.scheduler_ui.report(r);
                            cx.notify();
                        })),
                    )
                    .child(
                        act("task-history-next", "chevron-right", "study.next", has_next).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if has_next {
                                    if let Some(next) = next {
                                        let r = this.scheduler_ui.load_history(next);
                                        this.scheduler_ui.report(r);
                                        cx.notify();
                                    }
                                }
                            }),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn task_board_durable_revision_readiness_and_history() {
        let td = tempfile::tempdir().unwrap();
        let library = td.path().join("library");
        let _lib = litshop_core::Library::open(&library).unwrap();
        let p =
            StudyProject::create(&td.path().join("projects"), &library, "Plan", "Goal").unwrap();
        let project = p.snapshot().unwrap();
        let mut board = SchedulerUi {
            root: Some(p.root().to_owned()),
            library,
            project_generation: project.generation,
            ..Default::default()
        };
        assert!(board.initialize(&"x".repeat(16 * 1024 + 1)).is_err());
        assert!(!p.root().join("schedule").exists());
        board.initialize("Goal").unwrap();
        let parent = board
            .current_runner()
            .unwrap()
            .store_mut()
            .unwrap()
            .add_task(TaskSpec {
                title: "Source".into(),
                prompt: "Find evidence".into(),
                dependencies: vec![],
                parent_id: None,
            })
            .unwrap();
        let child = board
            .current_runner()
            .unwrap()
            .store_mut()
            .unwrap()
            .add_task(TaskSpec {
                title: "Review".into(),
                prompt: "Summarize evidence".into(),
                dependencies: vec![parent.clone()],
                parent_id: Some(parent.clone()),
            })
            .unwrap();
        board.refresh().unwrap();
        board.selected = Some(parent.clone());
        assert!(board.selected_ready());
        let revision = board.selected_task().unwrap().revision;
        board.selected = Some(child.clone());
        assert!(!board.selected_ready());
        assert_eq!(board.selected_task().unwrap().blocked_by, [parent.clone()]);
        board
            .current_runner()
            .unwrap()
            .store_mut()
            .unwrap()
            .invalidate(&parent, revision, "Superseded by better evidence")
            .unwrap();
        board.refresh().unwrap();
        assert!(!board.selected_ready());
        assert_eq!(board.snapshot.as_ref().unwrap().tasks.len(), 2);
        board.load_history(0).unwrap();
        assert!(board.history.as_ref().unwrap().len() >= 4);
        let root = board.root.clone().unwrap();
        let snap = board.snapshot.clone().unwrap();
        board.close().unwrap();
        assert_eq!(
            StudyStore::open(&root.join("schedule"))
                .unwrap()
                .snapshot()
                .unwrap(),
            snap
        );
    }
    #[test]
    fn task_board_rejects_changed_project_generation() {
        let td = tempfile::tempdir().unwrap();
        let library = td.path().join("library");
        let _lib = litshop_core::Library::open(&library).unwrap();
        let p = StudyProject::create(&td.path().join("projects"), &library, "Study", "").unwrap();
        let initial = p.snapshot().unwrap();
        let board = SchedulerUi {
            root: Some(p.root().to_owned()),
            library,
            project_generation: initial.generation,
            ..Default::default()
        };
        assert!(board.assert_project().is_ok());
        p.update_metadata(initial.generation, "Changed", "")
            .unwrap();
        assert!(board.assert_project().is_err());
    }
    #[test]
    fn scheduled_grant_selection_is_empty_by_default_and_cannot_exceed_ceiling() -> Result<()> {
        use litshop_research::study_project::LiteratureSnapshot;
        let td = tempfile::tempdir()?;
        let library = td.path().join("library");
        let mut lib = litshop_core::Library::open(&library)?;
        let allowed = lib.create("Attached witness")?;
        let missing = lib.create("Missing witness")?;
        let foreign = lib.create("Unassociated witness")?;
        let project = StudyProject::create(&td.path().join("projects"), &library, "Study", "")?;
        let snapshot = project.snapshot()?;
        let snapshot = project.link(
            snapshot.generation,
            LiteratureSnapshot::from_manifest(&lib.load(&allowed)?)?,
        )?;
        let snapshot = project.link(
            snapshot.generation,
            LiteratureSnapshot::from_manifest(&lib.load(&missing)?)?,
        )?;
        let missing_ref = snapshot
            .references
            .iter()
            .find(|r| r.current().is_some_and(|v| v.literature.unit_id == missing))
            .unwrap()
            .id
            .clone();
        let snapshot = project.mark_missing(snapshot.generation, &missing_ref)?;
        let mut profile = AgentProfile::new("Synthetic".into(), td.path().join("agent.exe"))?;
        profile.research_access = ResearchAccess::ReadWrite;
        profile.research_tools = Some(
            [
                "get_study_project",
                "get_item",
                "add_note",
                "add_item",
                "list_workspace",
                "write_workspace_file",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        );
        let names = selectable_tools(&profile)
            .into_iter()
            .map(|r| r.name)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            names,
            BTreeSet::from([
                "get_study_project",
                "get_item",
                "list_workspace",
                "write_workspace_file"
            ])
        );
        let mut form = TaskGrantForm {
            task_id: "attempt".into(),
            task_revision: 1,
            profile,
            project: project_review::ProjectBinding::from_snapshot(project.root(), &snapshot),
            snapshot,
            selected_tools: BTreeSet::new(),
            selected_refs: BTreeSet::new(),
            page: 0,
        };
        assert!(grant_options(&form).is_err());
        form.selected_tools.insert("get_study_project".into());
        assert_eq!(
            grant_options(&form)?,
            (
                ResearchMode::NativeRead,
                ResearchScopeChoice::ProjectOnly,
                false
            )
        );
        form.selected_tools.insert("get_item".into());
        assert!(grant_options(&form).is_err());
        form.selected_refs = BTreeSet::from([missing]);
        assert!(grant_options(&form).is_err());
        form.selected_refs = BTreeSet::from([foreign]);
        assert!(grant_options(&form).is_err());
        form.selected_refs = BTreeSet::from([allowed]);
        assert_eq!(
            grant_options(&form)?,
            (
                ResearchMode::NativeRead,
                ResearchScopeChoice::Selected,
                false
            )
        );
        form.selected_tools.insert("write_workspace_file".into());
        assert_eq!(
            grant_options(&form)?,
            (
                ResearchMode::NativeWrite,
                ResearchScopeChoice::Selected,
                true
            )
        );
        form.selected_tools.insert("add_note".into());
        assert!(grant_options(&form).is_err());
        form.selected_tools.remove("add_note");
        form.profile.research_transport = ResearchTransport::Xml;
        assert!(grant_options(&form).is_err());
        Ok(())
    }
}
