//! Owner-facing durable study TODO. No scheduling decision is made merely by
//! opening the board. The exact task revision and outbound prompt are reviewed
//! separately for each ready attempt; independent tasks can run concurrently.
use super::*;
use crate::owned_dialog::{self, DialogOwner, DialogSpec};
use litshop_research::{
    study_project::{ReferenceStatus, StudyAgentBinding, StudyProject, StudySnapshot as ProjectSnapshot},
    study_scheduler::{StudyEvent, StudySnapshot, StudyStore, StudyTask, TaskSpec, TaskStatus},
};
#[path = "study_runner.rs"]
mod study_runner;
use study_runner::{StudyAttemptReview, StudyRunner};

const PAGE: usize = 24;
const HISTORY_PAGE: usize = 24;

fn eligible_task_profile(profile:&AgentProfile,role:Option<&StudyAgentBinding>)->bool{
    role.map_or_else(||profile.allows_role(AgentRoleKind::Executor),
        |binding|!binding.retired&&binding.profile_id==profile.id&&binding.role.allows_profile(profile))
}
#[derive(Clone,Debug,PartialEq,Eq)]
struct SchedulerProfileChoice{
    role:Option<String>,profile_id:String,revision:u64,label:String,
}
fn scheduler_profile_choices(registry:&AgentRegistry,bindings:&[StudyAgentBinding])->Vec<SchedulerProfileChoice>{
    if bindings.is_empty(){
        return registry.profiles.iter().filter(|p|eligible_task_profile(p,None))
            .map(|p|SchedulerProfileChoice{role:None,profile_id:p.id.clone(),revision:p.revision,
                label:format!("{} · {}",p.name,p.id.chars().take(8).collect::<String>())}).collect();
    }
    bindings.iter().filter_map(|binding|{
        let p=registry.profiles.iter().find(|p|eligible_task_profile(p,Some(binding)))?;
        Some(SchedulerProfileChoice{role:Some(binding.id.clone()),profile_id:p.id.clone(),revision:p.revision,label:format!("{} · {}",binding.name,p.name)})
    }).collect()
}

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
#[derive(Clone)]
struct TaskGrantForm {
    task_id: String,
    task_revision: u64,
    profile: AgentProfile,
    role: Option<StudyAgentBinding>,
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
    rows.extend(litshop_research::study_todo_tools::study_todo_tool_registry().iter().filter(|d|!d.requires_write || d.name=="append_study_task_checkpoint").map(|d|SelectableTool{name:d.name,domain:GrantDomain::Project,write:d.requires_write}));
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
    role: Option<StudyAgentBinding>,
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
    role_bindings: Vec<StudyAgentBinding>,
    role_id: Option<String>,
    profile_auth: bool,
    goal: Option<Entity<InputState>>,
    page: usize,
    history: Option<Vec<StudyEvent>>,
    history_after: u64,
    selected: Option<String>,
    error: Option<String>,
}
impl SchedulerUi {
    fn clear_attempt_review(&mut self) {
        // Dropping the receiver cancels an unapproved preparation. It has
        // not issued a lease or opened an agent process.
        self.pending = None;
        self.grant_form = None;
        self.review = None;
        self.review_token = None;
        self.grant_review = None;
    }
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
    fn selected_role(&self, project:&StudyProject)->Result<Option<StudyAgentBinding>>{
        let snapshot=project.snapshot()?;
        anyhow::ensure!(snapshot.generation==self.project_generation&&snapshot.agent_bindings==self.role_bindings,i18n::text("study.stale"));
        if snapshot.agent_bindings.is_empty(){
            anyhow::ensure!(self.role_id.is_none(),i18n::text("study.stale"));
            return Ok(None);
        }
        let role=snapshot.agent_bindings.iter().find(|b|!b.retired&&Some(&b.id)==self.role_id.as_ref()&&Some(&b.profile_id)==self.profile_id.as_ref()).context(i18n::text("study.agent.choose-role"))?;
        Ok(Some(role.clone()))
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
                    let project=self.assert_project()?;
                    anyhow::ensure!(self.selected_role(&project)?==p.role,i18n::text("study.stale"));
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
                    let registry_path=litshop_plugins::agent_profiles::default_registry_path()?;
                    if let Some(role)=p.role{
                        review=review.with_agent_role(project,role,registry_path)?;
                    }else{
                        review=review.with_saved_executor(project,registry_path)?;
                    }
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
                        if let Some(todo)=grant.owner_todo(){scope["todo_scope"]=todo;}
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
            profile_id: None,
            goal: Some(input_hint(window, cx, 3, "", i18n::text("study.task.goal"))),
            ..Default::default()
        };
        let result = (|| {
            let p = self.scheduler_ui.assert_project()?;
            self.scheduler_ui.role_bindings=p.snapshot()?.agent_bindings.clone();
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
    fn task_attempt_dialog(
        &mut self,
        grants: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if grants {
            self.task_open_grants()?;
        } else {
            self.task_prepare_review()?;
        }
        let opened = owned_dialog::open(
            window,
            cx,
            DialogSpec::new(i18n::text("study.task.grant-tools"), 820., 620.).min_size(760., 480.),
            |owner, _, cx| TaskAttemptDialog::new(owner, cx),
        );
        if let Err(e) = opened {
            self.scheduler_ui.clear_attempt_review();
            return Err(e);
        }
        Ok(())
    }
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
        let role=state.selected_role(&project)?;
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
            .find(|p| Some(&p.id) == state.profile_id.as_ref()&&eligible_task_profile(p,role.as_ref()))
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
            role,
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
        let role=state.selected_role(&project)?;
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
            .find(|p| Some(&p.id) == state.profile_id.as_ref()&&eligible_task_profile(p,role.as_ref()))
            .context(i18n::text("study.task.choose-agent"))?
            .clone();
        let preparation = if let Some(form) = form {
            let snapshot = project.snapshot()?;
            anyhow::ensure!(
                form.task_id == id
                    && form.task_revision == revision
                    && form.profile == profile
                    && form.role == role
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
                public_search:None,
                public_context:None,
                mcp_selections:vec![],mcp_context:None,browser_share:None,browser_context:None,
            };
            Some((
                project_review::GrantPreparation {
                    binding,
                    project_snapshot: Some(snapshot),
                    library_root: state.library.clone(),
                    host: self.research_control.clone(),
                mcp_manager:None,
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
            role,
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
        let project=self.scheduler_ui.assert_project()?;
        anyhow::ensure!(self.scheduler_ui.selected_role(&project)?.as_ref()==review.agent_role(),i18n::text("study.stale"));
        anyhow::ensure!(
            self.registry
                .profiles
                .iter()
                .any(|p| p == review.launch().profile()),
            "Agent profile changed; review again"
        );
        if let Some(grant) = grant {
            let workspace = grant.owner_workspace()?.is_some();
            let todo = grant.has_todo();
            let id = review.task().id.clone();
            let label = format!("Research task-{}-r{}", id, review.task().revision);
            // Queue gate is unique for this exact attempt review. If issuing
            // a lease or dispatch fails, deny every late card for this label.
            let result = (|| {
                let reviewer = self.workspace_reviews.reviewer_for_session(&label);
                let todo_reviewer = todo.then(|| self.workspace_reviews.external_reviewer_for_session(&label,"research.todo.action"));
                let lease = grant.approve_with_todo_reviewer(self.research_control.as_ref(),Some(reviewer),None,None,None,todo_reviewer)?;
                self.scheduler_ui
                    .current_runner()?
                    .approve_with_research(review, lease, true)
            })();
            match result {
                Ok(run) => {
                    if workspace || todo {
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
        let body = if let Some(f) = &state.form {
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
        let profiles=scheduler_profile_choices(&self.registry,&state.role_bindings);
        let chosen=profiles.iter().find(|p|p.role==state.role_id&&Some(&p.profile_id)==state.profile_id.as_ref())
            .map(|p|approval_visible(&p.label))
            .unwrap_or_else(||i18n::text(if profiles.is_empty(){"study.agent.no-eligible-profiles"}else if state.role_bindings.is_empty(){"study.task.choose-agent"}else{"study.agent.choose-role"}).into());
        let weak = cx.weak_entity();
        let cap = state.runner.as_ref().map_or(2, StudyRunner::max_active);
        let menu = Button::new("study-task-agent")
            .small()
            .label(chosen)
            .dropdown_menu(move |menu, _, _| {
                let mut m=menu;
                if profiles.is_empty(){
                    m=m.item(PopupMenuItem::new(i18n::text("study.agent.no-eligible-profiles")).disabled(true));
                }
                for choice in profiles.clone(){
                    let w=weak.clone();
                    m=m.item(PopupMenuItem::new(approval_visible(&choice.label)).on_click(move|_,_,cx|{
                        let _=w.update(cx,|this,cx|{
                            if this.scheduler_ui.pending.is_some()||this.scheduler_ui.review.is_some()||this.scheduler_ui.grant_form.is_some(){return;}
                            let result=this.reload().and_then(|_|{
                                let current=scheduler_profile_choices(&this.registry,&this.scheduler_ui.role_bindings);
                                anyhow::ensure!(current.contains(&choice),i18n::text("study.agent.ineligible"));
                                Ok(())
                            });
                            if let Err(error)=result{
                                this.scheduler_ui.role_id=None;this.scheduler_ui.profile_id=None;
                                this.scheduler_ui.profile_auth=false;this.scheduler_ui.report(Err(error));cx.notify();return;
                            }
                            this.scheduler_ui.role_id=choice.role.clone();
                            this.scheduler_ui.profile_id=Some(choice.profile_id.clone());
                            this.scheduler_ui.profile_auth=false;
                            cx.notify();
                        });
                    }));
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
                            move |this, _, window, cx| {
                                if can_run {
                                    let r = this.task_attempt_dialog(false, window, cx);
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
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if can_run {
                                    let result = this.task_attempt_dialog(true, window, cx);
                                    this.scheduler_ui.report(result);
                                    cx.notify();
                                }
                            },
                        ))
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
                        let checkpoint=e.kind=="checkpoint";
                        let label=if checkpoint{i18n::text("study.task.checkpoint")}else{e.kind.as_str()};
                        let detail=if checkpoint{serde_json::json!({"time_unix_ms":e.time,"event":e.payload})}else{e.payload.clone()};
                        div()
                            .p_2()
                            .border_b_1()
                            .border_color(rgb(ds::LINE))
                            .child(muted(format!("#{} · {} · {}",e.seq,e.task_id.as_deref().unwrap_or(""),label)))
                            .children(checkpoint.then(||div().text_sm().child(full_text(e.payload["spec"]["narrative"].as_str().unwrap_or("")))))
                            .child(div().text_xs().child(full_text(&serde_json::to_string_pretty(&detail).unwrap_or_default())))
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

/// One owned operation window covers selection, preparation and final review.
/// The parent keeps the task board visible; all decisions run on the same
/// generation-bound owner model. Closing never approves an attempt.
struct TaskAttemptDialog {
    owner: DialogOwner<AgentWindow>,
    rows: Vec<(bool, String)>,
    token: Option<Arc<()>>,
}
impl TaskAttemptDialog {
    fn new(owner: DialogOwner<AgentWindow>, cx: &mut Context<Self>) -> Self {
        if let Some(model) = owner.weak_entity().upgrade() {
            cx.observe(&model, |_, _, cx| cx.notify()).detach();
        }
        let _ = owner.on_closed(cx, |this, _, cx| {
            this.scheduler_ui.clear_attempt_review();
            cx.notify();
        });
        Self {
            owner,
            rows: vec![],
            token: None,
        }
    }
    fn update_owner(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut AgentWindow) -> Result<()>) {
        let _ = self.owner.update_entity(cx, |this, cx| {
            let r = f(this);
            this.scheduler_ui.report(r);
            cx.notify();
        });
        cx.notify();
    }
    fn approve(&mut self, token: Arc<()>, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .token
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &token))
        {
            return;
        }
        self.update_owner(cx, move |this| this.task_approve_review(&token, true));
        window.remove_window();
    }
    fn toggle(&mut self, name: &'static str, cx: &mut Context<Self>) {
        self.update_owner(cx, move |this| {
            if let Some(f) = this.scheduler_ui.grant_form.as_mut() {
                if !f.selected_tools.remove(name) {
                    f.selected_tools.insert(name.into());
                }
                if !selectable_tools(&f.profile).iter().any(|r| {
                    r.domain == GrantDomain::Literature && f.selected_tools.contains(r.name)
                }) {
                    f.selected_refs.clear();
                }
            }
            Ok(())
        });
    }
    fn chooser(&self, form: &TaskGrantForm, cx: &mut Context<Self>) -> Div {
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
        let mut body = div()
            .id("task-grants-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(muted(format!(
                "{} · {}",
                approval_visible(&form.project.name),
                approval_visible(&form.profile.name)
            )));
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
            body = body.child(
                div()
                    .border_1()
                    .border_color(rgb(ds::LINE))
                    .rounded_md()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(label(key))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children(group.into_iter().map(|row| {
                                let name = row.name;
                                let selected = form.selected_tools.contains(name);
                                let key = tool_label(name);
                                ds::action(
                                    SharedString::from(format!("task-grant-{name}")),
                                    if selected { "check" } else { "add" },
                                    i18n::selected(i18n::action(key), selected),
                                    true,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle(name, cx)))
                            })),
                    ),
            );
        }
        if literature {
            body = body.child(
                div()
                    .border_1()
                    .border_color(rgb(ds::LINE))
                    .rounded_md()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(label("study.task.grant-refs"))
                            .child(muted(format!(
                                "{} / {}",
                                form.selected_refs.len(),
                                refs.len()
                            )))
                            .child(div().flex_1())
                            .child(
                                act(
                                    "task-grant-ref-all",
                                    "check",
                                    "study.task.grant-all",
                                    !refs.is_empty()
                                        && refs.len() <= litshop_research::MAX_RESEARCH_SCOPE_ITEMS,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.update_owner(cx, |owner| {
                                            if let Some(f) = owner.scheduler_ui.grant_form.as_mut()
                                            {
                                                let ids = attached_ref_ids(&f.snapshot);
                                                if ids.len()
                                                    <= litshop_research::MAX_RESEARCH_SCOPE_ITEMS
                                                {
                                                    f.selected_refs = ids;
                                                }
                                            }
                                            Ok(())
                                        })
                                    },
                                )),
                            )
                            .child(
                                act(
                                    "task-grant-ref-clear",
                                    "close",
                                    "study.task.grant-clear",
                                    true,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.update_owner(cx, |owner| {
                                            if let Some(f) = owner.scheduler_ui.grant_form.as_mut()
                                            {
                                                f.selected_refs.clear();
                                            }
                                            Ok(())
                                        })
                                    },
                                )),
                            ),
                    )
                    .children(refs.iter().enumerate().skip(page * PAGE).take(PAGE).map(
                        |(index, (id, title))| {
                            let id = id.clone();
                            let selected = form.selected_refs.contains(&id);
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    ds::action(
                                        ("task-grant-reference", index),
                                        if selected { "check" } else { "add" },
                                        i18n::selected(
                                            i18n::action("study.task.grant-ref-select"),
                                            selected,
                                        ),
                                        true,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let id = id.clone();
                                            this.update_owner(cx, move |owner| {
                                                if let Some(f) =
                                                    owner.scheduler_ui.grant_form.as_mut()
                                                {
                                                    if !f.selected_refs.remove(&id)
                                                    && f.selected_refs.len()
                                                        < litshop_research::MAX_RESEARCH_SCOPE_ITEMS
                                                {
                                                    f.selected_refs.insert(id);
                                                }
                                                }
                                                Ok(())
                                            });
                                        },
                                    )),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .text_sm()
                                        .truncate()
                                        .child(approval_visible(title)),
                                )
                        },
                    ))
                    .children((pages > 1).then(|| {
                        div()
                            .flex()
                            .justify_center()
                            .items_center()
                            .gap_1()
                            .child(
                                act(
                                    "task-grant-prev",
                                    "chevron-left",
                                    "study.previous",
                                    page > 0,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.update_owner(cx, |owner| {
                                            if let Some(f) = owner.scheduler_ui.grant_form.as_mut()
                                            {
                                                f.page = f.page.saturating_sub(1);
                                            }
                                            Ok(())
                                        })
                                    },
                                )),
                            )
                            .child(muted(format!("{}/{}", page + 1, pages)))
                            .child(
                                act(
                                    "task-grant-next",
                                    "chevron-right",
                                    "study.next",
                                    page + 1 < pages,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.update_owner(cx, move |owner| {
                                            if let Some(f) = owner.scheduler_ui.grant_form.as_mut()
                                            {
                                                f.page = (f.page + 1).min(pages - 1);
                                            }
                                            Ok(())
                                        })
                                    },
                                )),
                            )
                    })),
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(body)
            .child(muted(i18n::text("study.task.grant-mutation-hint")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        act("task-grants-deny", "close", "study.cancel", true)
                            .on_click(cx.listener(|_, _, window, _| window.remove_window())),
                    )
                    .child(div().flex_1())
                    .child(
                        act(
                            "task-grants-review",
                            "shield",
                            "study.task.grant-review",
                            ready,
                        )
                        .when(ready, |el| el.bg(rgb(ds::SELECTED)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_owner(cx, AgentWindow::task_prepare_grants)
                        })),
                    )
                    .child(div().flex_1()),
            )
    }
    fn review_body(&self, cx: &mut Context<Self>) -> Div {
        let token = self.token.clone().expect("exact rendered attempt token");
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .border_1()
                    .border_color(rgb(ds::LINE))
                    .rounded_md()
                    .p_2()
                    .child(
                        gpui::uniform_list(
                            "task-attempt-review-rows",
                            self.rows.len(),
                            cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, _| {
                                range
                                    .map(|i| {
                                        let (heading, text) = &this.rows[i];
                                        div()
                                            .w_full()
                                            .h(px(20.))
                                            .text_sm()
                                            .font_family("monospace")
                                            .when(*heading, |d| {
                                                d.text_color(rgb(ds::ACCENT))
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                            })
                                            .child(text.clone())
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .min_h_0(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        act("task-review-deny", "close", "study.cancel", true)
                            .on_click(cx.listener(|_, _, window, _| window.remove_window())),
                    )
                    .child(div().flex_1())
                    .child(
                        act(
                            "task-review-approve",
                            "check",
                            "study.task.confirm-run",
                            true,
                        )
                        .bg(rgb(ds::SELECTED))
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.approve(token.clone(), window, cx),
                        )),
                    ),
            )
    }
}
impl Render for TaskAttemptDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.owner.weak_entity().upgrade();
        let (pending, form, error, review) = if let Some(model) = model {
            let state = &model.read(cx).scheduler_ui;
            let review = state
                .review_token
                .as_ref()
                .zip(state.review.as_ref())
                .map(|(t, r)| {
                    let changed = self.token.as_ref().is_none_or(|old| !Arc::ptr_eq(old, t));
                    (t.clone(), changed.then(|| attempt_review_rows(r)))
                });
            (
                state.pending.is_some(),
                state.grant_form.clone(),
                state.error.clone(),
                review,
            )
        } else {
            (false, None, None, None)
        };
        if let Some((token, rows)) = review {
            self.token = Some(token);
            if let Some(rows) = rows {
                self.rows = rows;
            }
        } else {
            self.token = None;
            self.rows.clear();
        }
        let title = if self.token.is_some() {
            "study.task.launch-review"
        } else {
            "study.task.grant-choose"
        };
        let body = if let Some(form) = form {
            self.chooser(&form, cx)
        } else if self.token.is_some() {
            self.review_body(cx)
        } else if pending {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(muted(i18n::text("study.task.preparing"))),
                )
                .child(
                    div().flex().items_center().child(
                        act("task-attempt-cancel-prepare", "close", "study.cancel", true)
                            .on_click(cx.listener(|_, _, w, _| w.remove_window())),
                    ),
                )
        } else {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .justify_end()
                .items_start()
                .child(
                    act("task-attempt-close", "close", "study.cancel", true)
                        .on_click(cx.listener(|_, _, w, _| w.remove_window())),
                )
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .bg(rgb(ds::SURFACE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon("shield", ds::ACCENT, 20.))
                    .child(heading(i18n::text(title))),
            )
            .children(error.map(|e| {
                div()
                    .text_sm()
                    .text_color(rgb(ds::DANGER))
                    .child(full_text(&e))
            }))
            .child(body)
    }
}
fn tool_label(name: &str) -> &'static str {
    match name {
        "list_study_task_checkpoints" => "agent.tool.checkpoints",
        "append_study_task_checkpoint" => "agent.tool.checkpoint-add",
        "list_study_tasks" => "agent.tool.todo-list",
        "get_study_task" => "agent.tool.todo-task",
        "list_study_task_history" => "agent.tool.todo-history",
        "get_study_project" => "agent.tool.study-project",
        "list_study_references" => "agent.tool.study-list",
        "get_study_reference" => "agent.tool.study-reference",
        "search_library" => "agent.tool.search",
        "get_item" => "agent.tool.item",
        "list_item_children" => "agent.tool.children",
        "update_note_text" => "agent.tool.edit-note",
        "update_annotation_comment" => "agent.tool.edit-annotation",
        "get_citation_metadata" => "agent.tool.citation-metadata",
        "export_bibliography" => "agent.tool.bibliography",
        "get_verified_excerpt" => "agent.tool.excerpt",
        "get_attachment_info" => "agent.tool.attachment",
        "get_attachment_excerpt" => "agent.tool.attachment-text",
        "list_workspace" => "agent.tool.workspace-list",
        "read_workspace_file" => "agent.tool.workspace-read",
        "list_workspace_transactions" => "agent.tool.workspace-history",
        "create_workspace_directory" => "agent.tool.workspace-mkdir",
        "write_workspace_file" => "agent.tool.workspace-write",
        "delete_workspace_file" => "agent.tool.workspace-delete",
        "restore_workspace_file" => "agent.tool.workspace-restore",
        _ => "study.task.grant-tools",
    }
}
/// Visible exact content with conservative width fitting 760px minimum,
/// Unicode double-width handling and reversible escapings. No truncation.
fn attempt_review_rows(r: &StudyAttemptReview) -> Vec<(bool, String)> {
    let mut rows = Vec::new();
    let mut add = |key: &str, value: &str| {
        rows.push((true, i18n::text(key).to_string()));
        for (index, raw) in value.split('\n').enumerate() {
            let line = if index == 0 && matches!(key, "study.task.program" | "study.task.grant-summary" | "study.task.auxiliary") {
                super::agent_review_view::path_review_text(raw)
            } else {
                approval_visible(raw)
            };
            let mut out = String::new();
            let mut width = 0;
            for c in line.chars() {
                let w = if c.is_ascii() { 1 } else { 2 };
                if width + w > 64 && !out.is_empty() {
                    rows.push((false, std::mem::take(&mut out)));
                    width = 0;
                }
                out.push(c);
                width += w;
            }
            rows.push((false, out));
        }
        rows.push((false, String::new()));
    };
    let task = r.task();
    let launch = r.launch();
    let profile = launch.profile();
    add(
        "study.task.title",
        &format!("{}\n{} · r{}", task.title, task.id, task.revision),
    );
    add(
        "study.task.profile",
        &format!("{} · {} · r{}", profile.name, profile.id, profile.revision),
    );
    if let Some(role)=r.agent_role(){
        add("study.agent.role",&format!("{} · {}
{} · r{}
{}",role.name,i18n::text(super::study_agent_roles_ui::role_key(role.role)),role.id,role.revision,role.profile_id));
    }
    add(
        "study.task.scope",
        i18n::text(if r.research().is_some() {
            "study.task.granted-scope-value"
        } else {
            "study.task.scope-value"
        }),
    );
    if let Some(scope) = r.research() {
        add(
            "study.task.grant-summary",
            &format!(
                "{}\n{} · r{}",
                scope.project_root.display(),
                scope.project_id,
                scope.project_generation
            ),
        );
        add(
            "study.task.scope",
            &serde_json::to_string_pretty(&scope.owner_scope).unwrap_or_default(),
        );
        if let Some(v) = scope.owner_project.as_ref() {
            add(
                "study.task.project-disclosure",
                &serde_json::to_string_pretty(v).unwrap_or_default(),
            );
        }
    }
    add("study.task.program", &launch.program().to_string_lossy());
    add("study.task.hash", launch.sha256());
    add(
        "study.task.args",
        &serde_json::to_string_pretty(&profile.args).unwrap_or_default(),
    );
    for (path, sha) in launch.auxiliary_hashes() {
        add(
            "study.task.auxiliary",
            &format!("{}\n{}", path.display(), sha),
        );
    }
    add(
        "study.task.options",
        &serde_json::to_string_pretty(&profile.config_choices).unwrap_or_default(),
    );
    add("study.task.timeout", &profile.timeout_seconds.to_string());
    add("study.task.route", &launch.network_summary());
    add(
        "study.task.auth",
        &format!(
            "{}\n{}: {}\n{}: {}",
            i18n::text(if r.allows_profile_auth() {
                "study.task.auth-allowed"
            } else {
                "study.task.auth-denied"
            }),
            i18n::text("study.task.env"),
            serde_json::to_string(&profile.environment_refs).unwrap_or_default(),
            i18n::text("study.task.auth-home"),
            profile.persistent_auth_home
        ),
    );
    if let Some(scope) = r.research() {
        add("study.task.system-instructions", scope.system_prompt);
        add(
            "study.task.tool-definitions",
            &serde_json::to_string_pretty(&scope.definitions).unwrap_or_default(),
        );
    }
    add("study.task.outbound", r.prompt());
    add(
        "study.task.launch-review",
        i18n::text("study.task.review-hint"),
    );
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scheduler_picker_requires_matching_enabled_role_or_legacy_executor(){
        let dir=tempfile::tempdir().unwrap();
        let mut coordinator=AgentProfile::new("Coordinator".into(),dir.path().join("coord")).unwrap();
        coordinator.roles.executor=false;coordinator.roles.reviewer=false;
        let executor=AgentProfile::new("Executor".into(),dir.path().join("exec")).unwrap();
        let mut registry=AgentRegistry::default();registry.profiles.extend([coordinator.clone(),executor.clone()]);
        let legacy=scheduler_profile_choices(&registry,&[]);
        assert_eq!(legacy.len(),1);assert_eq!(legacy[0].profile_id,executor.id);
        let role=|kind,profile:&AgentProfile|StudyAgentBinding{id:AgentProfile::new_id(),revision:1,role:kind,name:"Role".into(),profile_id:profile.id.clone(),profile_name_hint:profile.name.clone(),retired:false};
        use litshop_research::study_project::StudyAgentRole;
        let good=role(StudyAgentRole::Coordinator,&coordinator);
        let bad=role(StudyAgentRole::Executor,&coordinator);
        let custom=role(StudyAgentRole::Custom,&executor);
        assert_eq!(scheduler_profile_choices(&registry,&[good.clone(),bad.clone(),custom]).len(),1);
        assert!(eligible_task_profile(&coordinator,Some(&good)));assert!(!eligible_task_profile(&coordinator,Some(&bad)));
        registry.profiles[0].enabled=false;
        assert!(scheduler_profile_choices(&registry,&[good,bad]).is_empty());
    }

    #[test]
    fn declared_roles_have_exact_selection_and_no_implicit_profile_fallback(){
        let td=tempfile::tempdir().unwrap();
        let library=td.path().join("library");
        let _lib=litshop_core::Library::open(&library).unwrap();
        let p=StudyProject::create(&td.path().join("projects"),&library,"Roles","Goal").unwrap();
        let original=p.snapshot().unwrap();
        let mut board=SchedulerUi{root:Some(p.root().to_owned()),library,project_generation:original.generation,..Default::default()};
        assert_eq!(board.selected_role(&p).unwrap(),None);
        assert!(board.profile_id.is_none());
        let s=p.declare_agent(original.generation,litshop_research::study_project::StudyAgentRole::Executor,"Analysis","profile-one","Local ACP").unwrap();
        assert!(board.selected_role(&p).is_err());
        board.project_generation=s.generation;board.role_bindings=s.agent_bindings.clone();
        assert!(board.selected_role(&p).is_err());
        let b=s.agent_bindings[0].clone();
        board.profile_id=Some(b.profile_id.clone());
        assert!(board.selected_role(&p).is_err());
        board.role_id=Some(b.id.clone());
        assert_eq!(board.selected_role(&p).unwrap(),Some(b.clone()));
        board.profile_id=Some("another-profile".into());
        assert!(board.selected_role(&p).is_err());
        board.profile_id=Some(b.profile_id.clone());
        let retired=p.retire_agent(s.generation,&b.id).unwrap();
        assert!(board.selected_role(&p).is_err());
        board.project_generation=retired.generation;board.role_bindings=retired.agent_bindings.clone();
        assert!(board.selected_role(&p).is_err());
    }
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
            role: None,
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
