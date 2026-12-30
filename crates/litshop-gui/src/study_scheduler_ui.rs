//! Owner-facing durable study TODO. No scheduling decision is made merely by
//! opening the board. The exact task revision and outbound prompt are reviewed
//! separately for each ready attempt; independent tasks can run concurrently.
use super::*;
use crate::owned_dialog::{self, DialogOwner, DialogSpec};
use gpui_component::Disableable;
use litshop_research::{
    study_project::{ReferenceStatus, StudyAgentBinding, StudyProject, StudySnapshot as ProjectSnapshot},
    study_scheduler::{StudyEvent, StudySnapshot, StudyStore, StudyTask, TaskAgentChoice, TaskSpec, TaskStatus, StudyTodo, StudyTodoEdit, TodoStatus},
};
#[path = "study_runner.rs"]
mod study_runner;
use study_runner::{StudyAttemptReview, StudyRunner};

#[derive(Clone)]
pub(super) enum ChecklistOperation { Add, Rename(StudyTodo), Status(StudyTodo,TodoStatus) }
struct ChecklistDialog {
    owner:DialogOwner<AgentWindow>, root:PathBuf, project:ProjectSnapshot, schedule:u64,
    task:StudyTask, operation:ChecklistOperation,
    text:Entity<InputState>, reason:Entity<InputState>, error:Option<String>,
}
impl Render for ChecklistDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let title=match &self.operation{
            ChecklistOperation::Add=>i18n::text("study.todo.add"),
            ChecklistOperation::Rename(_)=>i18n::text("study.todo.rename"),
            ChecklistOperation::Status(_,state)=>i18n::text(todo_status_action(*state)),
        };
        let needs_title=matches!(self.operation,ChecklistOperation::Add|ChecklistOperation::Rename(_));
        let needs_reason=!matches!(self.operation,ChecklistOperation::Add);
        div().size_full().flex().flex_col().min_h_0().gap_3().p_4()
            .child(heading(title))
            .child(muted(approval_visible(&self.task.title)))
            .children(match &self.operation { ChecklistOperation::Add=>None,ChecklistOperation::Rename(t)|ChecklistOperation::Status(t,_)=>Some(div().child(approval_visible(&t.title))) })
            .children(needs_title.then(||Input::new(&self.text)))
            .children(needs_reason.then(||Input::new(&self.reason)))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(approval_visible(e))))
            .child(div().flex_1())
            .child(div().flex().justify_end().gap_2()
                .child(ds::action("todo-dialog-cancel","close",i18n::action("agent.cancel"),true).on_click(cx.listener(|_,_,w,_|w.remove_window())))
                .child(ds::action("todo-dialog-apply","check",i18n::action("study.save"),true).on_click(cx.listener(|this,_,w,cx|{
                    let text=this.text.read(cx).value().to_string();
                    let reason=this.reason.read(cx).value().to_string();
                    let edit=match &this.operation{
                        ChecklistOperation::Add=>StudyTodoEdit::Add{title:text},
                        ChecklistOperation::Rename(t)=>StudyTodoEdit::Rename{id:t.id.clone(),expected:t.revision,title:text,reason},
                        ChecklistOperation::Status(t,status)=>StudyTodoEdit::Status{id:t.id.clone(),expected:t.revision,status:*status,reason},
                    };
                    let root=this.root.clone();let project=this.project.clone();let schedule=this.schedule;let task=this.task.clone();
                    let result=this.owner.update_entity(cx,move|owner,cx|{
                        let r=owner.scheduler_ui.apply_checklist(&root,&project,schedule,&task,edit);
                        cx.notify();r
                    }).and_then(|r|r);
                    match result{Ok(())=>w.remove_window(),Err(e)=>{this.error=Some(format!("{e:#}"));cx.notify();}}
                }))))
    }
}
pub(super) fn todo_status_action(status:TodoStatus)->&'static str{
    match status{TodoStatus::Pending=>"study.todo.reopen",TodoStatus::Running=>"study.todo.start",TodoStatus::Done=>"study.todo.done",TodoStatus::Invalidated=>"study.todo.invalidate"}
}
const PAGE: usize = 24;
const HISTORY_PAGE: usize = 24;

fn eligible_task_profile(profile:&AgentProfile,role:Option<&StudyAgentBinding>)->bool{
    role.map_or_else(||profile.allows_role(AgentRoleKind::Executor),
        |binding|!binding.retired&&binding.profile_id==profile.id&&binding.role.allows_profile(profile))
}
#[derive(Clone,Debug,PartialEq,Eq)]
struct SchedulerProfileChoice {
    assignment: TaskAgentChoice,
    label: String,
}
fn scheduler_profile_choices(registry: &AgentRegistry, bindings: &[StudyAgentBinding]) -> Vec<SchedulerProfileChoice> {
    let choice = |p: &AgentProfile, role: Option<&StudyAgentBinding>| {
        let label = role.map_or_else(|| p.name.clone(), |r| format!("{} · {} · {}",
            i18n::compact(super::study_agent_roles_ui::role_key(r.role)), r.name, p.name));
        SchedulerProfileChoice {
            assignment: TaskAgentChoice {
                profile_id: p.id.clone(), profile_revision: p.revision,
                binding: role.map(|r| (r.id.clone(), r.revision)),
            },
            label,
        }
    };
    if bindings.is_empty() {
        return registry.profiles.iter().filter(|p| eligible_task_profile(p, None))
            .map(|p| choice(p, None)).collect();
    }
    let mut pool:Vec<_>=bindings.iter().filter(|r|!r.retired).collect();
    pool.sort_by_key(|b|(match b.role.profile_role(){Some(AgentRoleKind::Coordinator)=>0,Some(AgentRoleKind::Executor)=>1,_=>2}, !b.preferred, b.name.to_lowercase()));
    pool.into_iter().filter_map(|r| registry.profiles.iter().find(|p| eligible_task_profile(p, Some(r)))
        .map(|p|{
            let mut c=choice(p, Some(r)); if r.preferred { c.label=format!("★ {}",c.label); } c
        })).collect()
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
    rows.retain(|r| ceiling.contains(r.name) && profile.allows_research(r.write, study_runner::scheduled_xml(profile), false)&&(!study_runner::scheduled_xml(profile)||study_runner::scheduled_xml_tool(r.name)));
    rows
}
fn role_tools(profile:&AgentProfile,role:Option<&StudyAgentBinding>)->Vec<SelectableTool>{
    let mut rows=selectable_tools(profile);
    if role.is_some_and(|r|!r.retired&&r.role==litshop_research::study_project::StudyAgentRole::Coordinator) &&
        !study_runner::scheduled_xml(profile)&&profile.tool_ceiling().contains(litshop_plugins::todo_wire::DELEGATE) && profile.allows_research(true,false,false) {
        rows.push(SelectableTool{name:litshop_plugins::todo_wire::DELEGATE,domain:GrantDomain::Project,write:true});
    }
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
    let tools = role_tools(&form.profile,form.role.as_ref());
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
        if study_runner::scheduled_xml(&form.profile){ResearchMode::XmlRead}else if write {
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

struct TaskComposer{revision:u64,input:Entity<InputState>,_subscription:gpui::Subscription}
#[path = "study_task_archive.rs"]
mod task_archive;
use task_archive::{ArchiveScope,TaskArchive,TailSignature};
struct PendingReview {
    task_id: String,
    revision: u64,
    profile: AgentProfile,
    role: Option<StudyAgentBinding>,
    profile_auth: bool,
    lifecycle:bool,
    rx: mpsc::Receiver<Result<(AgentLaunchReview, Option<project_review::SessionReview>)>>,
}

#[derive(Default)]
pub(super) struct SchedulerUi {
    root: Option<PathBuf>,
    project_name: String,
    project_id:Option<String>,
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
    role_bindings: Vec<StudyAgentBinding>,
    profile_auth: bool,
    lifecycle_control:bool,
    goal: Option<Entity<InputState>>,
    page: usize,
    history: Option<Vec<StudyEvent>>,
    history_after: u64,
    selected: Option<String>,
    todo_collapsed: bool,
    todo_clock:u64,
    composers:BTreeMap<String,TaskComposer>,
    archive:Option<TaskArchive>,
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
    fn poll_archive(&mut self)->bool{
        let Some(root)=self.root.clone()else{return self.archive.take().is_some();};
        let Some(project)=self.project_id.clone()else{return self.archive.take().is_some();};
        let Some(task)=self.selected_task().cloned()else{return self.archive.take().is_some();};
        let timeline=self.runner.as_ref().and_then(|r|r.dashboard().ok()).and_then(|d|d.timelines.get(&task.id).cloned());
        let run=timeline.as_ref().and_then(|t|t.last_run.clone());let started=timeline.as_ref().is_some_and(|t|t.started_ms.is_some());
        let scope=ArchiveScope{root,project,task:task.id.clone()};
        let replaced=self.archive.as_ref().is_none_or(|a|a.scope!=scope);
        if replaced{self.archive=Some(TaskArchive::new(scope));}
        let tail=self.runner.as_ref().and_then(|r|r.live_task_text(&task.id)).or(task.last_output);
        let signature=TailSignature{run,status:task.status,revision:task.revision,started};
        self.archive.as_mut().unwrap().poll(signature,tail)||replaced
    }
    pub(super) fn navigation_blocked(&self)->bool{
        self.form.is_some()||self.mutation.is_some()||self.pending.is_some()||self.review.is_some()||self.grant_form.is_some()
    }
    pub(super) fn can_edit_roles(&self) -> bool { !self.navigation_blocked() && self.active_count()==0 }
    pub(super) fn reload_project_roles(&mut self, root:&std::path::Path, project:&ProjectSnapshot) {
        if self.owns_project(root) && self.project_id.as_deref()==Some(project.id.as_str()) && self.can_edit_roles() {
            self.project_generation=project.generation;
            self.role_bindings=project.agent_bindings.clone();
            self.profile_auth=false;self.lifecycle_control=false;
        }
    }
    pub(super) fn owns_project(&self,root:&std::path::Path)->bool{self.root.as_deref()==Some(root)}
    pub(super) fn active_lifecycle_binding(&self,binding:&litshop_research::lifecycle_tools::LifecycleBinding)->bool{
        self.runner.as_ref().is_some_and(|r|r.active_lifecycle_binding(binding))
    }
    pub(super) fn statistics_for(&self,root:&std::path::Path)->BTreeMap<String,super::study_project_ui::TaskRunStatistics>{
        if self.root.as_deref()!=Some(root){return BTreeMap::new();}
        self.runner.as_ref().map(StudyRunner::task_statistics).unwrap_or_default()
    }
    pub(super) fn dashboard_for(&self,root:&std::path::Path)->Option<litshop_research::study_scheduler::StudyDashboard>{
        if self.root.as_deref()!=Some(root){return None;}
        self.runner.as_ref()?.dashboard().ok()
    }
    pub(super) fn tree_selection(&self,root:&std::path::Path)->Option<&str>{
        (self.root.as_deref()==Some(root)).then(||self.selected.as_deref()).flatten()
    }
    pub(super) fn select_tree_task(&mut self,root:&std::path::Path,id:&str)->bool{
        if self.root.as_deref()!=Some(root)||self.form.is_some()||self.mutation.is_some()||self.pending.is_some()||self.review.is_some()||self.grant_form.is_some(){return false;}
        if self.snapshot.as_ref().is_some_and(|s|s.tasks.iter().any(|t|t.id==id)){
            if self.selected.as_deref()!=Some(id){self.archive=None;self.profile_auth=false;self.lifecycle_control=false;}self.selected=Some(id.to_owned());self.history=None;true
        }else{false}
    }
    fn apply_checklist(&mut self,root:&std::path::Path,expected_project:&ProjectSnapshot,schedule:u64,task:&StudyTask,edit:StudyTodoEdit)->Result<()>{
        anyhow::ensure!(self.root.as_deref()==Some(root)&&self.project_generation==expected_project.generation,"Checklist review project changed");
        let project=self.assert_project()?;
        self.current_runner()?.apply_owner_todo(&project,expected_project,schedule,task,edit)?;
        self.refresh()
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
        let choice = self.selected_task().and_then(|t| t.assigned_agent.as_ref()).context(i18n::text("study.task.choose-agent"))?;
        if snapshot.agent_bindings.is_empty() {
            anyhow::ensure!(choice.binding.is_none(), i18n::text("study.stale"));
            return Ok(None);
        }
        let binding = snapshot.agent_bindings.iter().find(|b| !b.retired && choice.binding.as_ref() == Some(&(b.id.clone(), b.revision))
            && b.profile_id == choice.profile_id).context(i18n::text("study.agent.profile-stale"))?;
        Ok(Some(binding.clone()))
    }
    fn assigned_profile<'a>(&self, registry: &'a AgentRegistry, role: Option<&StudyAgentBinding>) -> Result<&'a AgentProfile> {
        let a = self.selected_task().and_then(|t| t.assigned_agent.as_ref()).context(i18n::text("study.task.choose-agent"))?;
        registry.profiles.iter().find(|p| p.id == a.profile_id && p.revision == a.profile_revision && eligible_task_profile(p, role))
            .context(i18n::text("study.agent.profile-stale"))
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
            changed|=r.active_count()>0;
            let second=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs()).unwrap_or_default();
            if second!=self.todo_clock{
                self.todo_clock=second;
                changed|=r.dashboard().is_ok_and(|d|d.todos.iter().any(|t|t.status==TodoStatus::Running));
            }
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
                        review=review.with_agent_role(project.clone(),role,registry_path)?;
                    }else{
                        review=review.with_saved_executor(project.clone(),registry_path)?;
                    }
                    if p.lifecycle{
                        let checklist=self.runner.as_ref().context("Study unavailable")?.dashboard()?.todos.into_iter()
                            .filter(|t|t.task_id==p.task_id&&t.status!=TodoStatus::Invalidated).collect::<Vec<_>>();
                        review=review.with_lifecycle(project,checklist)?;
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
        changed|=self.poll_archive();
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
            self.profile_auth=false; self.lifecycle_control=false;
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
        if self.project_navigation_blocked()||self.scheduler_ui.navigation_blocked(){return;}
        if self.scheduler_ui.owns_project(&root){self.expand_project_tree(&root);cx.notify();return;}
        if self.scheduler_ui.is_open(){
            if let Err(error)=self.scheduler_ui.close(){self.report(Err(error),cx);return;}
        }
        self.expand_project_tree(&root);
        self.scheduler_ui = SchedulerUi {
            root: Some(root),
            project_name: name,
            project_generation: generation,
            library: self.library_root.clone(),
            goal: Some(input_hint(window, cx, 3, "", i18n::text("study.task.goal"))),
            ..Default::default()
        };
        let result = (|| {
            let p = self.scheduler_ui.assert_project()?;
            let snapshot=p.snapshot()?;
            self.scheduler_ui.project_id=Some(snapshot.id.clone());
            self.scheduler_ui.role_bindings=snapshot.agent_bindings.clone();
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
    pub(super) fn ensure_task_composer(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(task)=self.scheduler_ui.selected_task().cloned()else{return;};
        if task.status!=TaskStatus::Pending{self.scheduler_ui.composers.remove(&task.id);return;}
        if self.scheduler_ui.composers.get(&task.id).is_none_or(|c|c.revision!=task.revision){
            let input=cx.new(|cx|InputState::new(window,cx).auto_grow(COMPOSER_MIN_ROWS,COMPOSER_MAX_ROWS).placeholder(i18n::text("agent.message")).default_value(task.prompt.clone()));
            let subscription=cx.observe(&input,|_,_,cx|cx.notify());
            self.scheduler_ui.composers.insert(task.id,TaskComposer{revision:task.revision,input,_subscription:subscription});
        }
    }
    fn submit_task_composer(&mut self,tools:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let state=&mut self.scheduler_ui;
        let task=state.selected_task().cloned().context("Select a task")?;
        let draft=state.composers.get(&task.id).filter(|d|d.revision==task.revision).context("Task draft changed")?;
        let prompt=draft.input.read(cx).value().to_string();
        anyhow::ensure!(!prompt.trim().is_empty(),"Task prompt is empty");
        if prompt!=task.prompt{
            anyhow::ensure!(state.idle_edit(),"Cannot edit the plan while another attempt is active");
            state.assert_project()?;
            state.current_runner()?.store_mut()?.edit_task(&task.id,task.revision,TaskSpec{title:task.title,prompt,dependencies:task.dependencies,parent_id:task.parent_id})?;
            state.refresh()?;
        }
        self.task_attempt_dialog(tools,window,cx)
    }
    pub(super) fn open_checklist_dialog(&mut self,task_id:&str,operation:ChecklistOperation,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!self.project_navigation_blocked()&&self.scheduler_ui.form.is_none()&&self.scheduler_ui.mutation.is_none(),"Checklist review unavailable");
        let project=self.scheduler_ui.assert_project()?;
        let expected=project.snapshot()?;
        let root=project.root().to_owned();
        let dashboard=self.scheduler_ui.runner.as_ref().context("Schedule unavailable")?.dashboard()?;
        let task=dashboard.schedule.tasks.iter().find(|t|t.id==task_id).cloned().context("Task changed")?;
        anyhow::ensure!(!matches!(task.status,TaskStatus::Invalidated|TaskStatus::Succeeded),"Completed task checklist is frozen; explicitly retry before editing");
        if let ChecklistOperation::Rename(item)|ChecklistOperation::Status(item,_)=&operation{
            anyhow::ensure!(dashboard.todos.contains(item)&&item.task_id==task.id&&item.status!=TodoStatus::Invalidated,"Checklist item changed");
        }
        let schedule=dashboard.schedule.revision;
        let initial=match &operation{ChecklistOperation::Rename(item)=>item.title.clone(),_=>String::new()};
        owned_dialog::open(window,cx,DialogSpec::new("TODO",480.,340.).min_size(400.,300.),move|owner,w,cx|ChecklistDialog{
            owner,root,project:expected,schedule,task,operation,
            text:cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("study.task.title")).default_value(initial)),
            reason:cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("study.task.reason"))),error:None,
        })?;
        Ok(())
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
        let profile = state.assigned_profile(&self.registry, role.as_ref())?.clone();
        anyhow::ensure!(
            !role_tools(&profile,role.as_ref()).is_empty(),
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
        let profile = state.assigned_profile(&self.registry, role.as_ref())?.clone();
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
        let lifecycle=state.lifecycle_control||study_runner::scheduled_xml(&profile);
        state.pending = Some(PendingReview {
            task_id: id,
            revision,
            profile,
            role,
            profile_auth: state.profile_auth,
            lifecycle,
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
        let lifecycle=review.lifecycle_definitions().is_some();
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
                if lifecycle{
                    let questions=&mut self.lifecycle_questions;
                    self.scheduler_ui.current_runner()?.approve_with_lifecycle(review,Some(lease),true,|binding|questions.lease(binding))
                }else{self.scheduler_ui.current_runner()?.approve_with_research(review,lease,true)}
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
        } else if lifecycle {
            let questions=&mut self.lifecycle_questions;
            self.scheduler_ui.current_runner()?.approve_with_lifecycle(review,None,true,|binding|questions.lease(binding))?;
        }else{
            self.scheduler_ui.current_runner()?.approve(review,true)?;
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
        let header = div()
            .h(px(42.)).flex_shrink_0().px_3().flex().items_center().gap_2().border_b_1().border_color(rgb(ds::LINE))
            .child(div().min_w_0().truncate().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(state.selected_task().map(|t|approval_visible(&t.title)).unwrap_or_else(||approval_visible(&state.project_name))))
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
        let idle = state.idle_edit();
        let profiles=scheduler_profile_choices(&self.registry,&state.role_bindings);
        let selected = state.selected_task();
        let assigned = selected.and_then(|t| t.assigned_agent.as_ref());
        let selection = selected.filter(|t| t.status == TaskStatus::Pending)
            .map(|t| (t.id.clone(), t.revision, state.root.clone(), state.project_generation));
        let chosen = profiles.iter().find(|p| Some(&p.assignment) == assigned).map(|p| approval_visible(&p.label))
            .unwrap_or_else(|| i18n::text(if assigned.is_some() { "study.agent.profile-stale" }
                else if profiles.is_empty() { "study.agent.no-eligible-profiles" } else { "study.task.choose-agent" }).into());
        let weak = cx.weak_entity();
        let cap = state.runner.as_ref().map_or(2, StudyRunner::max_active);
        let menu = Button::new("study-task-agent").small().label(chosen)
            .disabled(selection.is_none()).dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                if profiles.is_empty() {
                    menu = menu.item(PopupMenuItem::new(i18n::text("study.agent.no-eligible-profiles")).disabled(true));
                }
                for choice in profiles.clone() {
                    let w = weak.clone();
                    let scope = selection.clone();
                    menu = menu.item(PopupMenuItem::new(approval_visible(&choice.label)).on_click(move |_, _, cx| {
                        let _ = w.update(cx, |this, cx| {
                            let result = (|| -> Result<()> {
                                let (id, rev, root, generation) = scope.as_ref().context(i18n::text("study.stale"))?;
                                this.reload()?;
                                let state = &mut this.scheduler_ui;
                                anyhow::ensure!(!state.navigation_blocked() && &state.root == root && state.project_generation == *generation
                                    && state.selected_task().is_some_and(|t| &t.id == id && t.revision == *rev), i18n::text("study.stale"));
                                let current = state.assert_project()?.snapshot()?;
                                anyhow::ensure!(scheduler_profile_choices(&this.registry, &current.agent_bindings).contains(&choice), i18n::text("study.agent.ineligible"));
                                if state.selected_task().and_then(|t|t.assigned_agent.as_ref()) == Some(&choice.assignment) { return Ok(()); }
                                state.current_runner()?.assign_agent(id, *rev, choice.assignment.clone())?;
                                state.profile_auth = false;
                                state.lifecycle_control = false;
                                state.refresh()
                            })();
                            this.scheduler_ui.report(result);
                            cx.notify();
                        });
                    }));
                }
                menu
            });
        let settings_weak=cx.weak_entity();
        let lifecycle=state.lifecycle_control;let auth=state.profile_auth;
        let settings=Button::new("task-board-menu").ghost().small().child(ds::icon("more",ds::MUTED,17.)).tooltip(i18n::text("agent.more"))
            .dropdown_menu(move|menu,_,_|{
                let w=settings_weak.clone();
                let edit_roles=settings_weak.clone();
                let menu=menu.item(PopupMenuItem::new(i18n::text("study.agent.title")).disabled(!idle).on_click(move|_,window,cx|{
                    let _=edit_roles.update(cx,|this,cx|{let r=this.open_study_agents(window,cx);this.report(r,cx);});
                }));
                let mut m=menu.item(PopupMenuItem::new(i18n::text("study.task.history")).on_click(move|_,_,cx|{let _=w.update(cx,|this,cx|{let r=this.scheduler_ui.load_history(0);this.scheduler_ui.report(r);cx.notify();});}));
                for n in [1usize,2,4]{
                    let w=settings_weak.clone();
                    m=m.item(PopupMenuItem::new(format!("{}: {}{}",i18n::text("study.task.cap"),n,if cap==n{" ✓"}else{""})).disabled(!idle).on_click(move|_,_,cx|{let _=w.update(cx,|this,cx|{if this.scheduler_ui.idle_edit(){let r=this.scheduler_ui.current_runner().and_then(|r|r.set_max_active(n));this.scheduler_ui.report(r);cx.notify();}});}));
                }
                let w=settings_weak.clone();
                m=m.item(PopupMenuItem::new(format!("{}{}",i18n::text("study.task.lifecycle"),if lifecycle{" ✓"}else{""})).disabled(!idle).on_click(move|_,_,cx|{let _=w.update(cx,|this,cx|{if this.scheduler_ui.idle_edit(){this.scheduler_ui.lifecycle_control=!this.scheduler_ui.lifecycle_control;cx.notify();}});}));
                let w=settings_weak.clone();
                m.item(PopupMenuItem::new(format!("{}{}",i18n::text("study.task.auth"),if auth{" ✓"}else{""})).disabled(!idle).on_click(move|_,_,cx|{let _=w.update(cx,|this,cx|{if this.scheduler_ui.idle_edit(){this.scheduler_ui.profile_auth=!this.scheduler_ui.profile_auth;cx.notify();}});}))
            });
        div().flex_1().min_h_0().min_w_0().flex().flex_col()
            .child(div().px_3().py_1().flex().items_center().gap_2()
                .child(ds::chat_action("task-new","add",i18n::action("study.task.add"),idle).on_click(cx.listener(|this,_,window,cx|this.task_form(false,window,cx))))
                .child(div().flex_1()).children(selected.is_some().then_some(menu)).child(settings))
            .children(state.runner.as_ref().and_then(|r|r.dashboard().ok()).map(|d|super::study_project_ui::dashboard::render_task_todo(
                &d,state.selected.as_deref(),state.todo_collapsed,state.selected_task().is_some_and(|t|!matches!(t.status,TaskStatus::Succeeded|TaskStatus::Invalidated)),state.root.as_ref().zip(state.project_id.as_ref()).map(|(root,id)|project_review::ProjectBinding{root:root.clone(),id:id.clone(),generation:state.project_generation,name:state.project_name.clone()}),cx,|this,cx| {this.scheduler_ui.todo_collapsed=!this.scheduler_ui.todo_collapsed;cx.notify();}
            )))
            .child(state.selected_task().map(|t|self.render_task_detail(t,snap,cx))
                .unwrap_or_else(||div().flex_1().min_w_0().flex().items_center().justify_center().child(muted(i18n::text("study.task.choose")))))

    }
    fn render_task_archive_item(&self,index:usize,cx:&mut Context<Self>)->Div{
        let state=&self.scheduler_ui;
        let Some(t)=state.selected_task()else{return div();};
        let Some(archive)=state.archive.as_ref().filter(|a|a.scope.task==t.id&&state.project_id.as_ref()==Some(&a.scope.project)&&state.root.as_ref()==Some(&a.scope.root))else{return div();};
        let task_prompt=|text:String|div().w_full().flex().justify_end().child(div().max_w(px(700.)).bg(rgb(0xF0F1F3)).rounded_lg().px_3().py_2().text_sm().child(approval_visible(&text)));
        let assistant_text=|text:String|div().w_full().min_w_0().flex().items_start().gap_2()
            .child(ds::icon("agent",ds::MUTED,16.))
            .child(div().flex_1().min_w_0().text_sm().child(approval_visible(&text)));
        let row=if index==0{
            let retry_scope=archive.scope.clone();let older_scope=archive.scope.clone();let refresh_scope=archive.scope.clone();
            div().flex().items_center().justify_center().gap_2()
                .children(archive.refresh_required.then(||muted(i18n::text("agent.archive.changed"))))
                .children(archive.refresh_required.then(||ds::chat_action("task-archive-refresh","refresh",i18n::action("agent.refresh"),true).on_click(cx.listener(move|this,_,_,cx|{if let Some(a)=this.scheduler_ui.archive.as_mut().filter(|a|a.scope==refresh_scope){a.refresh();}cx.notify();}))))
                .children(archive.error.then(||muted(i18n::text("agent.archive.error"))))
                .children(archive.error.then(||ds::chat_action("task-archive-retry","refresh",i18n::action("agent.refresh"),true).on_click(cx.listener(move|this,_,_,cx|{if let Some(a)=this.scheduler_ui.archive.as_mut().filter(|a|a.scope==retry_scope){a.retry();}cx.notify();}))))
                .children((!archive.error&&archive.loading()).then(||muted(i18n::compact("agent.archive.loading"))))
                .children((!archive.error&&!archive.loading()&&!archive.refresh_required&&archive.older).then(||button("task-archive-older",i18n::action("agent.archive.older")).on_click(cx.listener(move|this,_,_,cx|{if let Some(a)=this.scheduler_ui.archive.as_mut().filter(|a|a.scope==older_scope){a.load_older();}cx.notify();}))))
        }else if let Some(record)=archive.records.get(index-1){
            let summary=record.summary.clone();let clicked_scope=archive.scope.clone();let status=transcript_history_ui::outcome_key(summary.outcome);
            let id=SharedString::from(format!("task-turn-receipt-{}-{}",summary.session_epoch,summary.turn));
            div().flex().flex_col().gap_2().child(task_prompt(record.prompt.clone()))
                .children((!record.response.is_empty()).then(||assistant_text(record.response.clone())))
                .child(div().flex().items_center().gap_2()
                    .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} {} · {}",i18n::compact("agent.archive.turn"),summary.turn,i18n::compact(status))))
                    .children(record.preview.then(||muted(i18n::compact("agent.archive.preview"))))
                    .children(record.truncated.then(||muted(i18n::text("agent.history-truncated"))))
                    .child(ds::chat_action(id,"history",i18n::action("agent.archive.turn-details"),true)
                        .on_click(cx.listener(move|this,_,window,cx|{
                            // The visible row may have been virtualized or the task
                            // switched. Never let a stale callback open another scope.
                            let current=this.scheduler_ui.archive.as_ref().is_some_and(|a|a.scope==clicked_scope&&a.scope.project==summary.scope.project_id.as_deref().unwrap_or("")&&a.scope.task==summary.scope.task_id.as_deref().unwrap_or("")
                                &&this.scheduler_ui.selected.as_deref()==Some(a.scope.task.as_str())&&a.records.iter().any(|r|r.summary==summary));
                            if current{let r=this.open_task_turn_receipt(summary.clone(),window,cx);this.scheduler_ui.report(r);cx.notify();}
                        }))))
        }else{
            let run=archive.run();
            let current_archive_complete=run.is_some_and(|run|archive.records.iter().rev().find(|r|r.summary.scope.task_attempt_id.as_deref()==Some(run)).is_some_and(|r|r.summary.outcome.is_some()));
            let live=state.runner.as_ref().and_then(|r|r.live_task_text(&t.id));
            let pending_archived=run.is_some_and(|run|archive.records.iter().any(|r|r.summary.scope.task_attempt_id.as_deref()==Some(run)));
            let refresh_scope=archive.scope.clone();let retry_scope=archive.scope.clone();
            div().flex().flex_col().gap_4()
                .children(archive.refresh_required.then(||div().flex().items_center().gap_1()
                    .child(muted(i18n::text("agent.archive.changed")))
                    .child(ds::chat_action("task-archive-tail-refresh","refresh",i18n::action("agent.refresh"),true).on_click(cx.listener(move|this,_,_,cx|{if let Some(a)=this.scheduler_ui.archive.as_mut().filter(|a|a.scope==refresh_scope){a.refresh();}cx.notify();})))))
                .children(archive.error.then(||div().flex().items_center().gap_1()
                    .child(muted(i18n::text("agent.archive.error")))
                    .child(ds::chat_action("task-archive-tail-retry","refresh",i18n::action("agent.refresh"),true).on_click(cx.listener(move|this,_,_,cx|{if let Some(a)=this.scheduler_ui.archive.as_mut().filter(|a|a.scope==retry_scope){a.retry();}cx.notify();})))))
                .children((!pending_archived&&run.is_some()&&archive.started()).then(||task_prompt(t.prompt.clone())))
                .children((!current_archive_complete).then(||live.clone()).flatten().map(assistant_text))
                .children((live.is_none()&&!current_archive_complete).then(||t.last_output.clone()).flatten().map(assistant_text))
                .children((!t.blocked_by.is_empty()).then(||muted(i18n::text("study.task.blocked"))))
        };
        div().w_full().flex().justify_center().px_3().child(div().max_w(px(CHAT_COLUMN_WIDTH)).w_full().min_w_0().pb_3().child(row))
    }
    fn render_task_detail(&self,t:&StudyTask,snap:&StudySnapshot,cx:&mut Context<Self>)->Div{
        let state=&self.scheduler_ui;let idle=state.idle_edit();
        let can_run=state.selected_ready()&&t.assigned_agent.as_ref().is_some_and(|a|scheduler_profile_choices(&self.registry,&state.role_bindings).iter().any(|p|&p.assignment==a))&&state.active_count()<state.runner.as_ref().map_or(0,StudyRunner::max_active);
        let task_id=t.id.clone();let token=t.active_run.clone();let task_status=t.status;
        let deps=t.dependencies.iter().filter_map(|id|snap.tasks.iter().find(|p|&p.id==id).map(|p|approval_visible(&p.title))).collect::<Vec<_>>();
        let weak=cx.weak_entity();
        let action_menu=Button::new("task-more").small().ghost().child(ds::icon("more",ds::MUTED,16.)).tooltip(i18n::text("agent.more"))
            .dropdown_menu(move|menu,_,_|{
                let mut m=menu;
                if task_status==TaskStatus::Pending{
                    let w=weak.clone();m=m.item(PopupMenuItem::new(i18n::text("study.edit")).disabled(!idle).on_click(move|_,window,cx|{let _=w.update(cx,|this,cx|this.task_form(true,window,cx));}));
                    let w=weak.clone();m=m.item(PopupMenuItem::new(i18n::text("study.task.cancel")).disabled(!idle).on_click(move|_,window,cx|{let _=w.update(cx,|this,cx|this.task_mutation(Mutation::Cancel,window,cx));}));
                }
                if matches!(task_status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted){
                    let w=weak.clone();m=m.item(PopupMenuItem::new(i18n::text("study.task.retry")).disabled(!idle).on_click(move|_,window,cx|{let _=w.update(cx,|this,cx|this.task_mutation(Mutation::Retry,window,cx));}));
                }
                if !task_status.is_active()&&task_status!=TaskStatus::Invalidated{
                    let w=weak.clone();m=m.item(PopupMenuItem::new(i18n::text("study.task.invalidate")).disabled(!idle).on_click(move|_,window,cx|{let _=w.update(cx,|this,cx|this.task_mutation(Mutation::Invalidate,window,cx));}));
                }
                m
            });
        div().flex_1().min_h_0().min_w_0().flex().flex_col()
            .child(div().flex().items_center().gap_2().px_3().py_1()
                .child(div().text_xs().text_color(rgb(if t.status==TaskStatus::Succeeded&&!t.result_usable{ds::MUTED}else{status_color(t.status)})).child(i18n::compact(if t.status==TaskStatus::Succeeded&&!t.result_usable{"study.task.stale"}else{status_key(t.status)})))
                .children((!deps.is_empty()).then(||div().flex_1().min_w_0().text_xs().truncate().text_color(rgb(ds::MUTED)).child(format!("{} · {}",i18n::text("study.task.dependencies"),deps.join(", ")))))
                .child(div().flex_1()).child(action_menu))
            .child(div().flex_1().min_h_0().min_w_0()
                .children(state.archive.as_ref().filter(|a|a.scope.task==t.id&&state.project_id.as_ref()==Some(&a.scope.project)&&state.root.as_ref()==Some(&a.scope.root)).map(|a|{
                    gpui::list(a.list.clone(),cx.processor(|this,index,_,cx|this.render_task_archive_item(index,cx).into_any_element())).size_full().min_h_0()
                })))
            .children(state.composers.get(&t.id).filter(|c|c.revision==t.revision).map(|c|{
                let draft=c.input.read(cx).value().to_string();
                let ready=can_run&&!draft.trim().is_empty()&&(idle||draft==t.prompt);
                div().w_full().flex_none().flex().flex_col().items_center().px_3().pb_3()
                    .child(div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).rounded_lg().border_1().border_color(rgb(ds::LINE)).bg(rgb(0xF5F5F6)).p_3().flex().flex_col()
                        .child(Input::new(&c.input).appearance(false).disabled(!idle).w_full())
                        .child(div().h(px(34.)).flex_shrink_0().flex().items_center().gap_1()
                            .child(session_controls::composer_action("task-grant-run","shield",i18n::action("study.task.grant-tools"),ready,true).on_click(cx.listener(move|this,_,window,cx|{
                                if ready{let r=this.submit_task_composer(true,window,cx);this.scheduler_ui.report(r);cx.notify();}
                            })))
                            .child(div().flex_1())
                            .child(session_controls::composer_action("task-run","send",i18n::action("study.task.run"),ready,true).on_click(cx.listener(move|this,_,window,cx|{
                                if ready{let r=this.submit_task_composer(false,window,cx);this.scheduler_ui.report(r);cx.notify();}
                            })))))
            }))
            .children(token.as_ref().map(|run|{
                let run=run.clone();
                div().w_full().flex_none().flex().flex_col().items_center().px_3().pb_3()
                    .child(div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).rounded_lg().border_1().border_color(rgb(ds::LINE)).bg(rgb(0xF5F5F6)).p_3().flex().flex_col()
                        .child(div().h(px(34.)).flex().items_center().justify_end()
                            .child(session_controls::composer_action("task-stop","stop",i18n::action("study.task.stop"),true,true).on_click(cx.listener(move|this,_,_,cx|{
                                let r=this.task_cancel_active(&task_id,&run);this.scheduler_ui.report(r);cx.notify();
                            })))))
            }))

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
                if !role_tools(&f.profile,f.role.as_ref()).iter().any(|r| {
                    r.domain == GrantDomain::Literature && f.selected_tools.contains(r.name)
                }) {
                    f.selected_refs.clear();
                }
            }
            Ok(())
        });
    }
    fn chooser(&self, form: &TaskGrantForm, cx: &mut Context<Self>) -> Div {
        let rows = role_tools(&form.profile,form.role.as_ref());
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
        "inspect_study_task_dependencies" => "agent.tool.dependencies",
        "list_study_task_checkpoints" => "agent.tool.checkpoints",
        "delegate_study_task" => "study.task.delegate",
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
        "read_pdf_region" => "agent.tool.pdf-region",
        "verify_evidence_note" => "agent.tool.evidence-verify",
        "read_evidence_receipt_quote" => "agent.tool.evidence-quote",
        "get_attachment_excerpt" => "agent.tool.attachment-text",
        "list_workspace" => "agent.tool.workspace-list",
        "read_workspace_file" => "agent.tool.workspace-read",
        "verify_workspace_artifact" => "agent.tool.workspace-verify",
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
        &profile.launch_args().and_then(|args| Ok(serde_json::to_string_pretty(&args)?)).unwrap_or_default(),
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
        if !study_runner::scheduled_xml(profile){add("study.task.system-instructions", &scope.system_prompt);}
        add(
            "study.task.tool-definitions",
            &serde_json::to_string_pretty(&scope.definitions).unwrap_or_default(),
        );
    }
    if let Ok(Some(prompt))=r.xml_system_prompt(){add("study.task.system-instructions",&prompt);}
    if let Some(definitions)=r.lifecycle_definitions(){
        add("study.task.lifecycle",&serde_json::to_string_pretty(definitions).unwrap_or_default());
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
        assert_eq!(legacy.len(),1);assert_eq!(legacy[0].assignment.profile_id,executor.id);
        let role=|kind,profile:&AgentProfile|StudyAgentBinding{id:AgentProfile::new_id(),revision:1,role:kind,name:"Role".into(),profile_id:profile.id.clone(),profile_name_hint:profile.name.clone(),retired:false,purpose:String::new(),preferred:false};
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
        assert!(board.selected_role(&p).is_err());
        let s=p.declare_agent(original.generation,litshop_research::study_project::StudyAgentRole::Executor,"Analysis","profile-one","Local ACP").unwrap();
        board.project_generation=s.generation;board.role_bindings=s.agent_bindings.clone();
        board.initialize("Goal").unwrap();
        let id=board.current_runner().unwrap().store_mut().unwrap().add_task(TaskSpec{title:"A".into(),prompt:"Evidence".into(),dependencies:vec![],parent_id:None}).unwrap();
        board.refresh().unwrap();
        assert!(board.select_tree_task(p.root(),&id));
        assert!(board.selected_role(&p).is_err());
        let b=s.agent_bindings[0].clone();
        let choice=TaskAgentChoice{profile_id:b.profile_id.clone(),profile_revision:1,binding:Some((b.id.clone(),b.revision))};
        let rev=board.selected_task().unwrap().revision;
        board.current_runner().unwrap().assign_agent(&id,rev,choice).unwrap();
        board.refresh().unwrap();
        assert_eq!(board.selected_role(&p).unwrap(),Some(b.clone()));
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
