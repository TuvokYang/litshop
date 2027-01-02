//! Owner-only research project management. Rendering touches only immutable
//! snapshots and input entities. A single background worker performs each
//! explicit read or generation-checked mutation; none of this grants an ACP
//! session access to the study, the literature library, or the workspace.
use super::*;
use gpui_component::Disableable;
use std::{path::Path,rc::Rc};
use super::webview_actions::NativeWebviewOwnerSelection;
use litshop_research::study_scheduler::{StudyDashboard, read_study_dashboard};
use litshop_plugins::turn_telemetry::{TurnStatistics,TurnTelemetryRecord,TurnTelemetryStore};
use litshop_plugins::turn_transcript::{TranscriptRecord,TurnTranscriptStore};
use litshop_research::study_scheduler::TaskStatus;
#[path="study_archive_dialog.rs"]
mod archive_dialog;
#[path="study_create_dialog.rs"]
mod create_dialog;
#[path="study_dashboard_ui.rs"]
pub(super) mod dashboard;
#[path="study_todo_history_ui.rs"]
mod todo_history_ui;
#[path="study_extension_ui.rs"]
mod extension_ui;
#[path="study_workspace_sync_ui.rs"]
mod workspace_sync_ui;
#[path="study_work_cache.rs"]
pub(super) mod work_cache;
use work_cache::{WorkCache,WorkLookup,WorkOwner,WorkRequest};

// The store is independent of the literature index; use the current
// authoritative manifests only for explicit, selected owner actions.
use litshop_research::study_project::{
    LiteratureSnapshot, ReferenceEvent, ReferenceStatus, StudyProject, StudyReference,
    StudySnapshot, StudyAgentRole, default_project_base, list_project_paths,
};

const REFERENCES_PAGE: usize = 48;
const HISTORY_PAGE: usize = 20;
const PROJECTS_PAGE: usize = 80;
const SELECTED_LIMIT: usize = 128;

pub(super) use litshop_research::study_runner::TaskRunStatistics;
#[derive(Clone)]
struct ProjectRow {
    generation: u64,
    root: PathBuf,
    name: String,
    id: String,
    dashboard: Option<StudyDashboard>,
    statistics:BTreeMap<String,TaskRunStatistics>,
}
/// Payload is bound to a durable chat UUID, not just a short window-local id.
#[derive(Clone)]
pub(super) struct ChatDrag {
    local_id: String,
    uuid: String,
    source: Option<project_review::ProjectBinding>,
    title: String,
}
impl ChatDrag {
    pub(super) fn new(c: &Conversation) -> Self {
        Self { local_id: c.id.clone(), uuid: c.stable_id().to_owned(), source: c.sidebar_project().cloned(),
            title: conversation_title(c) }
    }
    fn still_matches(&self, c: &Conversation) -> bool {
        c.id == self.local_id && c.stable_id() == self.uuid && c.sidebar_project() == self.source.as_ref()
    }
}
impl Render for ChatDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(27.)).max_w(px(220.)).px_2().flex().items_center().rounded_md()
            .bg(rgb(ds::SURFACE)).border_1().border_color(rgb(ds::LINE)).text_sm().truncate().child(self.title.clone())
    }
}
#[derive(Clone)]
struct OpenProject {
    root: PathBuf,
    workspace: PathBuf,
    snapshot: StudySnapshot,
    dashboard: Option<StudyDashboard>,
    statistics:BTreeMap<String,TaskRunStatistics>,
}

enum ProjectReply {
    List {
        rows: Vec<ProjectRow>,
        unavailable: usize,
        active: Option<OpenProject>,
    },
    Selected(OpenProject),
    Written {
        project: OpenProject,
        notice: Option<String>,
    },
}
struct Pending {
    generation: u64,
    close_form: bool,
    rx: mpsc::Receiver<Result<ProjectReply>>,
}
enum FormTarget {
    Edit { root: PathBuf, generation: u64 },
}
struct ProjectForm {
    target: FormTarget,
    name: Entity<InputState>,
    description: Entity<InputState>,
}
/// Stable owner navigation intent, not an execution or tool permission.
#[derive(Clone,Debug,PartialEq,Eq)]
struct TreeTaskTarget{
    root:PathBuf,
    project_id:String,
    task_id:String,
    from_graph:bool,
}
impl TreeTaskTarget{
    fn graph_matches(&self,current:Option<&Path>)->bool{
        !self.from_graph||current==Some(self.root.as_path())
    }
    fn matches_project(&self,root:&Path,id:&str)->bool{
        self.root==root&&self.project_id==id
    }
    fn exists_in(&self,data:Option<&StudyDashboard>)->bool{
        data.is_some_and(|d|d.schedule.tasks.iter().any(|task|task.id==self.task_id))
    }
}
/// UI-thread only. Never pass the physical route predicate to the read worker.
struct NativeProjectSelection{
    root:PathBuf, target:NativeWebviewOwnerSelection, current:Rc<dyn Fn()->bool>,
}
impl NativeProjectSelection{
    fn matches(&self,p:&OpenProject)->bool{
        (self.current)()&&p.root==self.root&&project_target_matches(&self.target,&p.snapshot,p.dashboard.as_ref())
    }
}
fn project_target_matches(target:&NativeWebviewOwnerSelection,snapshot:&StudySnapshot,dashboard:Option<&StudyDashboard>)->bool{
    use NativeWebviewOwnerSelection as S;
    match target{
        S::Coordinator{project_id,generation,conversation_id,main_revision,..}=>snapshot.id==*project_id&&snapshot.generation==*generation&&conversation_id.is_some()==main_revision.is_some(),
        S::Task{project_id,generation,task_id,task_revision,..}=>snapshot.id==*project_id&&snapshot.generation==*generation&&dashboard.is_some_and(|d|d.schedule.tasks.iter().any(|t|t.id==*task_id&&t.revision==*task_revision)),
        S::Independent{..}=>false,
    }
}
fn checked_webview_project(root:&Path,library:&Path,target:&NativeWebviewOwnerSelection)->Result<OpenProject>{
    let store=StudyProject::open(root,library)?;
    let project=opened_without_stats(&store)?;
    let expected_root=match target{NativeWebviewOwnerSelection::Coordinator{root,..}|NativeWebviewOwnerSelection::Task{root,..}=>root,NativeWebviewOwnerSelection::Independent{..}=>anyhow::bail!(i18n::text("study.stale"))};
    anyhow::ensure!(project.root==root&&expected_root==root&&project_target_matches(target,&project.snapshot,project.dashboard.as_ref()),i18n::text("study.stale"));
    if let NativeWebviewOwnerSelection::Coordinator{conversation_id,main_revision,..}=target{
        let actual=match std::fs::symlink_metadata(root.join("schedule")){
            Ok(_)=>litshop_research::study_scheduler::read_main_coordinator(&store,&project.snapshot)?.main.map(|m|(m.conversation_id,m.revision)),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,
            Err(e)=>return Err(e.into()),
        };
        anyhow::ensure!(actual.as_ref().map(|(id,_)|id)==conversation_id.as_ref()&&actual.as_ref().map(|(_,r)|*r)==*main_revision,i18n::text("study.stale"));
    }
    Ok(project)
}
#[derive(Default)]
pub(super) struct ProjectUi {
    archive_owner: Option<gpui::WeakEntity<crate::Workbench>>,
    open: bool,
    loaded: bool,
    rows: Vec<ProjectRow>,
    unavailable: usize,
    current: Option<OpenProject>,
    form: Option<ProjectForm>,
    pending: Option<Pending>,
    generation: u64,
    error: Option<String>,
    reference_page: usize,
    project_page: usize,
    history_page: usize,
    reference_sync:crate::reference_sync_ui::ReferenceUi,
    expanded: Option<String>,
    expanded_projects: BTreeSet<PathBuf>,
    folded_task_branches: BTreeMap<PathBuf,TaskFoldScope>,
    graph_project: Option<PathBuf>,
    group_references_open:bool,
    selected_tree_task: Option<String>,
    open_task_requested:Option<TreeTaskTarget>,
    open_coordinator_requested:Option<(PathBuf,String,u64)>,
    native_webview_pending:Option<NativeProjectSelection>,
    todo_collapsed: bool,
    work_current:WorkCache,
    work_graph:WorkCache,
    work_tick_at:Option<std::time::Instant>,
}
pub(super) enum AgentRoleOp{
    Declare{role:StudyAgentRole,name:String,profile:AgentProfile,purpose:String,preferred:bool},
    Edit{id:String,role:StudyAgentRole,name:String,profile:AgentProfile,purpose:String,preferred:bool},
    Retire{id:String},
}
// Presentation-only folds never alter the scheduler's task graph or grant.
#[derive(Default)]
struct TaskFoldScope { project_id:String, generation:u64, tasks:BTreeSet<String> }
impl TaskFoldScope {
    fn matches(&self,id:&str,generation:u64)->bool{self.project_id==id&&self.generation==generation}
    fn toggle(&mut self,id:&str,generation:u64,task:&str){
        if !self.matches(id,generation){*self=Self{project_id:id.to_owned(),generation,tasks:BTreeSet::new()};}
        if !self.tasks.remove(task){self.tasks.insert(task.to_owned());}
    }
}
/// Follow persisted direct parents, not dependencies or role inference.
/// Mark hidden descendants as visited so a folded branch cannot reappear
/// as an orphan. Iterative traversal also bounds stack usage on deep history.
fn task_tree_rows<'a>(parents:impl IntoIterator<Item=(&'a str,Option<&'a str>)>,folded:Option<&BTreeSet<String>>)->Vec<(usize,usize,bool)>{
    let rows:Vec<_>=parents.into_iter().collect();
    let by_id:BTreeMap<_,_>=rows.iter().enumerate().map(|(i,(id,_))|(*id,i)).collect();
    let mut children=vec![Vec::new();rows.len()];
    let mut roots=Vec::new();
    for (i,(_,parent)) in rows.iter().enumerate(){
        if let Some(p)=parent.and_then(|id|by_id.get(id).copied()).filter(|p|*p!=i){children[p].push(i);}
        else{roots.push(i);}
    }
    let mut seen=vec![false;rows.len()];let mut out=Vec::new();
    for start in roots.into_iter().chain(0..rows.len()){
        let mut stack=vec![(start,0usize,true)];
        while let Some((i,depth,visible))=stack.pop(){
            if seen[i]{continue}seen[i]=true;
            let has_children=!children[i].is_empty();
            if visible{out.push((i,depth.min(6),has_children));}
            let show=visible&&!folded.is_some_and(|f|f.contains(rows[i].0));
            stack.extend(children[i].iter().rev().map(|&child|(child,depth.saturating_add(1),show)));
        }
    }
    out
}
impl ProjectUi {
    fn group_board_project(&self,scheduler_conversation_selected:bool)->Option<&OpenProject>{
        if !self.open||self.busy()||self.form.is_some()||self.group_references_open||self.selected_tree_task.is_some()||scheduler_conversation_selected{return None;}
        let current=self.current.as_ref()?;
        if self.graph_project.as_ref().is_some_and(|root|root!=&current.root){return None;}
        Some(current)
    }
    pub(super) fn clear_local_task_selection(&mut self){self.native_webview_pending=None;self.selected_tree_task=None;self.open_task_requested=None;self.open_coordinator_requested=None;}
    pub(super) fn confirm_local_task_selection(&mut self,task:&str){self.native_webview_pending=None;self.selected_tree_task=Some(task.to_owned());self.open_task_requested=None;self.open_coordinator_requested=None;}
    pub(super) fn current_effective_work(&self,library:&Path,binding:&project_review::ProjectBinding,lookup:&WorkLookup)->Option<&litshop_research::effective_work::EffectiveWorkSummary>{
        let p=self.current.as_ref()?;
        if self.busy()||!self.open||self.form.is_some()||p.root!=binding.root||p.snapshot.id!=binding.id||p.snapshot.generation!=binding.generation{return None}
        self.work_current.get(&WorkOwner::new(&binding.root,library,&binding.id,binding.generation),lookup)
    }
    fn graph_work_cache(&self,root:&Path,id:&str,generation:u64)->&WorkCache{
        if self.open&&!self.busy()&&self.form.is_none()&&self.current.as_ref().is_some_and(|p|p.root==root&&p.snapshot.id==id&&p.snapshot.generation==generation){&self.work_current}else{&self.work_graph}
    }
    pub(super) fn entry(research:bool)->Self{Self{open:research,..Self::default()}}
    pub(super) fn chat_open_view_identity(&self)->(bool,Option<String>,Option<String>,Option<PathBuf>){
        (self.open,self.selected_tree_task.clone(),self.open_task_requested.as_ref().map(|t|t.task_id.clone()),self.graph_project.clone())
    }
    pub(super) fn select_chat_parent(&mut self,library:&Path,owner:&project_review::ProjectBinding)->Result<()>{
        anyhow::ensure!(self.contains_sidebar_project(owner),i18n::text("study.not-found"));
        self.select(library.to_path_buf(),owner.root.clone())
    }
    /// Identity matching for presentation only. Generation changes do not
    /// move an old conversation to another project or renew its grants.
    pub(super) fn contains_sidebar_project(&self,binding:&project_review::ProjectBinding)->bool{
        self.sidebar_project_index(binding).is_some()
    }
    fn sidebar_project_index(&self,binding:&project_review::ProjectBinding)->Option<usize>{
        self.rows.iter().position(|r|r.root==binding.root&&r.id==binding.id)
    }
    fn toggle_sidebar_project(&mut self,root:&Path)->bool{
        if self.expanded_projects.remove(root){false}else{self.expanded_projects.insert(root.to_owned());true}
    }
    pub(super) fn reveal_sidebar_project(&mut self,binding:&project_review::ProjectBinding){
        if let Some(index)=self.sidebar_project_index(binding){
            self.expanded_projects.insert(binding.root.clone());
            self.project_page=index/PROJECTS_PAGE;
        }
    }
    fn header_has_project(&self) -> bool { self.current.is_some() }
    pub(super) fn is_open(&self) -> bool {
        self.open
    }
    /// An owner selection, never an agent grant. A busy project mutation or
    /// selection must not be reused as the current reviewed context.
    pub(super) fn rules_notice_owner(&self)->Option<gpui::WeakEntity<crate::Workbench>>{self.archive_owner.clone()}
    pub(super) fn current_binding(&self) -> Option<project_review::ProjectBinding> {
        let (root,snapshot)=self.current_for_grant()?;
        Some(project_review::ProjectBinding::from_snapshot(root,snapshot))
    }
    pub(super) fn current_workspace_path(&self) -> Option<&Path> {
        self.current_for_grant()?;
        Some(self.current.as_ref()?.workspace.as_path())
    }
    pub(super) fn observe_environment(&self,env:&litshop_research::environment_sources::HostEnvironment){
        if !env.wants_peers()||self.busy()||self.form.is_some(){return;}
        if let Some(p)=&self.current{if let Some(d)=&p.dashboard{
            env.observe_schedule(&p.root,&p.snapshot.id,p.snapshot.generation,&d.schedule);
        }}
    }
    pub(super) fn current_for_grant(&self) -> Option<(&Path,&StudySnapshot)> {
        if self.busy() || self.form.is_some() { return None; }
        let current=self.current.as_ref()?;
        Some((&current.root,&current.snapshot))
    }
    pub(super) fn role_state(&self)->Option<(PathBuf,StudySnapshot,bool,Option<String>)>{
        self.current.as_ref().map(|p|(p.root.clone(),p.snapshot.clone(),self.busy(),self.error.clone()))
    }
    pub(super) fn mutate_agent(&mut self,library:PathBuf,root:PathBuf,expected:u64,operation:AgentRoleOp)->Result<()>{
        anyhow::ensure!(self.form.is_none()&&self.current.as_ref().is_some_and(|p|p.root==root&&p.snapshot.generation==expected),i18n::text("study.stale"));
        self.launch(false,move||{
            let store=StudyProject::open(&root,&library)?;
            let valid_profile=|role:StudyAgentRole,profile:&AgentProfile|->Result<litshop_plugins::agent_profiles::ProfileUseLease>{
                let lease=litshop_plugins::agent_profiles::ProfileUseLease::shared(&profile.id)?;
                let registry=AgentRegistry::load(&litshop_plugins::agent_profiles::default_registry_path()?)?;
                anyhow::ensure!(registry.profiles.iter().any(|p|p==profile&&role.allows_profile(p)),"{}",
                    i18n::text("study.agent.profile-stale"));Ok(lease)
            };
            let result=match operation{
                AgentRoleOp::Declare{role,name,profile,purpose,preferred}=>valid_profile(role,&profile).and_then(|_lease|store.save_role_member(expected,None,role,&name,&profile.id,&profile.name,&purpose,preferred)),
                AgentRoleOp::Edit{id,role,name,profile,purpose,preferred}=>valid_profile(role,&profile).and_then(|_lease|store.save_role_member(expected,Some(&id),role,&name,&profile.id,&profile.name,&purpose,preferred)),
                AgentRoleOp::Retire{id}=>store.retire_agent(expected,&id),
            };
            mutation_reply(&store,result)
        })
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn poll_reference_sync(&mut self,library:&Path)->bool {
        let owner=if self.open&&!self.busy()&&self.form.is_none(){
            self.current.as_ref().filter(|p|!p.snapshot.references.is_empty()).map(|p|{
                let ids=p.snapshot.references.iter().skip(self.reference_page*REFERENCES_PAGE)
                    .take(REFERENCES_PAGE).map(|r|r.id.clone()).collect();
                crate::reference_sync_ui::Owner::new(&p.root,library,&p.snapshot.id,p.snapshot.generation,ids)
            })
        }else{None};
        self.reference_sync.poll(owner)
    }
    fn upsert(&mut self, project: OpenProject) {
        let row = ProjectRow {
            root: project.root.clone(),
            name: project.snapshot.name.clone(),
            id: project.snapshot.id.to_string(),
            generation:project.snapshot.generation,
            dashboard: project.dashboard.clone(),
            statistics:project.statistics.clone(),
        };
        if let Some(existing) = self.rows.iter_mut().find(|r| r.root == row.root) {
            *existing = row;
        } else {
            self.rows.push(row);
        }
        self.rows.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        if let Some(index) = self.rows.iter().position(|row| row.root == project.root) {
            self.project_page = index / PROJECTS_PAGE;
        }
        self.current = Some(project);
    }
    fn launch(
        &mut self,
        close_form: bool,
        work: impl FnOnce() -> Result<ProjectReply> + Send + 'static,
    ) -> Result<()> {
        anyhow::ensure!(!self.busy(), i18n::text("study.busy"));
        if self.native_webview_pending.take().is_some(){self.open_task_requested=None;self.open_coordinator_requested=None;}
        self.reference_sync.invalidate();
        self.generation = self
            .generation
            .checked_add(1)
            .context("study UI job counter exhausted")?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("study-project-owner".into())
            .spawn(move || {
                let _ = tx.send(work());
            })?;
        self.pending = Some(Pending {
            generation: self.generation,
            close_form,
            rx,
        });
        self.error = None;
        Ok(())
    }
    fn report(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.error = Some(format!("{error:#}"));
        }
    }
    pub(super) fn poll(&mut self) -> bool {
        let Some(pending) = self.pending.as_ref() else {
            return false;
        };
        let result = match pending.rx.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow!(i18n::text("study.worker-failed")))
            }
        };
        let pending = self.pending.take().expect("pending worker");
        if pending.generation != self.generation {
            return true;
        }
        // A stale physical owner may not install the completed background
        // selection. The old native view stays intact; ordinary reads/writes
        // retain their existing behavior.
        if let Some(ticket)=self.native_webview_pending.as_ref(){
            if !matches!(&result,Ok(ProjectReply::Selected(p)) if ticket.matches(p)){
                self.native_webview_pending=None;
                self.error=Some(i18n::text("study.stale").to_owned());return true;
            }
            let root=ticket.root.clone();
            self.open=true;self.graph_project=None;self.group_references_open=false;
            self.selected_tree_task=None;self.open_task_requested=None;self.open_coordinator_requested=None;
            self.expanded_projects.insert(root.clone());
            match &ticket.target{
                NativeWebviewOwnerSelection::Coordinator{project_id,generation,..}=>self.open_coordinator_requested=Some((root,project_id.clone(),*generation)),
                NativeWebviewOwnerSelection::Task{project_id,task_id,..}=>self.open_task_requested=Some(TreeTaskTarget{root,project_id:project_id.clone(),task_id:task_id.clone(),from_graph:false}),
                NativeWebviewOwnerSelection::Independent{..}=>unreachable!("research selection only"),
            }
        }
        match result {
            Ok(ProjectReply::List {
                rows,
                unavailable,
                active,
            }) => {
                self.rows = rows;
                self.unavailable = unavailable;
                self.loaded = true;
                self.current = active;
                self.reference_page = 0;
                self.history_page = 0;
                self.expanded = None;
            }
            Ok(ProjectReply::Selected(project)) => {
                self.upsert(project);
                self.reference_page = 0;
                self.history_page = 0;
                self.expanded = None;
            }
            Ok(ProjectReply::Written { project, notice }) => {
                let changed_project = self.current.as_ref().is_none_or(|p| p.root != project.root);
                self.upsert(project);
                if changed_project {
                    self.reference_page = 0;
                    self.history_page = 0;
                    self.expanded = None;
                }
                if pending.close_form && notice.is_none() {
                    self.form = None;
                }
                // A multi-link may commit a prefix before another window
                // changes the generation. Show the actual committed snapshot
                // and explicit error, not a success for the whole batch.
                self.error = notice;
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
        self.clamp_page();
        true
    }
    fn clamp_page(&mut self) {
        let count = self
            .current
            .as_ref()
            .map_or(0, |p| p.snapshot.references.len());
        self.reference_page = self
            .reference_page
            .min(count.saturating_sub(1) / REFERENCES_PAGE);
        self.project_page = self
            .project_page
            .min(self.rows.len().saturating_sub(1) / PROJECTS_PAGE);
    }
    pub(super) fn refresh(&mut self, library: PathBuf) -> Result<()> {
        let active = self.current.as_ref().map(|p| p.root.clone());
        self.launch(false, move || catalog(&library, active.as_deref()))
    }
    fn select(&mut self, library: PathBuf, root: PathBuf) -> Result<()> {
        anyhow::ensure!(self.form.is_none(), i18n::text("study.finish-form"));
        anyhow::ensure!(
            self.rows.iter().any(|r| r.root == root),
            i18n::text("study.not-found")
        );
        self.launch(false, move || {
            let store = StudyProject::open(&root, &library)?;
            let selected=opened(&store)?;
            crate::reader_research_link::note_open(&library,&root,&selected.snapshot);
            Ok(ProjectReply::Selected(selected))
        })
    }
    fn submit(&mut self, library: PathBuf, cx: &Context<AgentWindow>) -> Result<()> {
        let form = self
            .form
            .as_ref()
            .context(i18n::text("study.finish-form"))?;
        let name = form.name.read(cx).value().trim().to_owned();
        let description = form.description.read(cx).value().to_string();
        anyhow::ensure!(!name.is_empty(), i18n::text("study.name-required"));
        match &form.target {
            FormTarget::Edit { root, generation } => {
                let root = root.clone();
                let expected = *generation;
                self.launch(true, move || {
                    let store = StudyProject::open(&root, &library)?;
                    let result = store.update_metadata(expected, &name, &description);
                    mutation_reply(&store, result)
                })
            }
        }
    }
    fn mutate(
        &mut self,
        library: PathBuf,
        root: PathBuf,
        expected: u64,
        operation: ReferenceOp,
    ) -> Result<()> {
        anyhow::ensure!(self.form.is_none(), i18n::text("study.finish-form"));
        anyhow::ensure!(
            self.current
                .as_ref()
                .is_some_and(|p| p.root == root && p.snapshot.generation == expected),
            i18n::text("study.stale")
        );
        self.launch(false, move || {
            let store = StudyProject::open(&root, &library)?;
            let result = apply_reference(&store, &library, expected, operation);
            mutation_reply(&store, result)
        })
    }
}

fn transcript_matches(project:&str,task:&str,run:&str,r:&TurnTelemetryRecord,t:&TranscriptRecord)->bool{
    r.local_session_id==run&&r.session_epoch.as_deref()==Some(t.start.session_epoch.as_str())&&r.turn==t.start.turn
        &&t.start.local_id==run&&t.start.scope.project_id.as_deref()==Some(project)&&t.start.scope.task_id.as_deref()==Some(task)
        &&t.start.scope.task_attempt_id.as_deref()==Some(run)
        &&t.terminal.as_ref().is_some_and(|end|end.telemetry_id.as_deref()==Some(r.id.as_str())&&end.outcome==r.outcome)
}
fn matching_statistics(project:&str,data:&StudyDashboard,records:&BTreeMap<String,TurnTelemetryRecord>)->BTreeMap<String,TaskRunStatistics>{
    // Called only in project background workers: exact persisted transcript
    // linkage, not just a matching task name or most recent profile receipt.
    let Ok(Some(store))=TurnTranscriptStore::device_existing()else{return BTreeMap::new();};
    data.timelines.iter().filter_map(|(id,t)|{
        let run=t.last_run.as_ref()?;let agent=t.last_agent.as_ref()?;let r=records.get(run)?;
        if r.local_session_id!=*run||r.profile_id!=agent.profile_id||r.profile_revision!=agent.profile_revision||r.executable_sha256!=agent.executable_sha256{return None}
        let transcript=store.read(r.session_epoch.as_deref()?,r.turn).ok()?;
        transcript_matches(project,id,run,r,&transcript).then(||(id.clone(),TaskRunStatistics{run:run.clone(),epoch:transcript.start.session_epoch.clone(),turn:r.turn,terminal:true,live_elapsed_ms:None,statistics:r.statistics.clone()}))
    }).collect()
}
fn graph_statistics(data:&StudyDashboard,cached:&BTreeMap<String,TaskRunStatistics>,live:&BTreeMap<String,TaskRunStatistics>)->BTreeMap<String,TaskRunStatistics>{
    data.schedule.tasks.iter().filter_map(|task|{
        if matches!(task.status,TaskStatus::Pending|TaskStatus::Claimed){return None}
        let run=data.timelines.get(&task.id)?.last_run.as_ref()?;
        if task.status.is_active()&&task.active_run.as_ref()!=Some(run){return None}
        let exact=|value:&TaskRunStatistics|&value.run==run&&value.turn>0&&!value.epoch.is_empty()&&(task.status.is_active()||value.terminal);
        let value=live.get(&task.id).filter(|v|exact(v))
            .or_else(||(!task.status.is_active()).then(||cached.get(&task.id).filter(|v|exact(v))).flatten())?;
        let mut value=value.clone();if !task.status.is_active(){value.live_elapsed_ms=None;}
        Some((task.id.clone(),value))
    }).collect()
}
fn read_statistics(data:impl Iterator<Item=String>)->BTreeMap<String,TurnTelemetryRecord>{
    let runs=data.take(4096).collect::<BTreeSet<_>>();
    if runs.is_empty(){return BTreeMap::new()}
    TurnTelemetryStore::default_device().and_then(|store|store.latest_for_sessions(&runs)).unwrap_or_default()
}
fn opened_without_stats(store:&StudyProject)->Result<OpenProject>{
    Ok(OpenProject {
        root: store.root().to_path_buf(),
        workspace: store.workspace().to_path_buf(),
        snapshot: store.snapshot()?,
        dashboard: read_study_dashboard(&store.root().join("schedule")).ok(),
        statistics:BTreeMap::new(),
    })
}
fn opened(store: &StudyProject) -> Result<OpenProject> {
    let mut result=opened_without_stats(store)?;
    if let Some(data)=result.dashboard.as_ref(){
        let records=read_statistics(data.timelines.values().filter_map(|t|t.last_run.clone()));
        result.statistics=matching_statistics(&result.snapshot.id,data,&records);
    }
    Ok(result)
}
fn catalog(library: &Path, active: Option<&Path>) -> Result<ProjectReply> {
    let base = default_project_base()?;
    let paths = list_project_paths(&base, library)?;
    let mut rows = Vec::new();
    let mut unavailable = 0;
    let mut selected = None;
    for root in paths {
        match StudyProject::open(&root, library).and_then(|p| opened_without_stats(&p)) {
            Ok(project) => {
                rows.push(ProjectRow {
                    root: project.root.clone(),
                    name: project.snapshot.name.clone(),
                    id: project.snapshot.id.to_string(),
            generation:project.snapshot.generation,
                    dashboard: project.dashboard.clone(),
                    statistics:BTreeMap::new(),
                });
                if active.is_some_and(|p| p == project.root) {
                    selected = Some(project);
                }
            }
            Err(_) => unavailable += 1,
        }
    }
    let records=read_statistics(rows.iter().filter_map(|r|r.dashboard.as_ref()).flat_map(|d|d.timelines.values().filter_map(|t|t.last_run.clone())));
    for row in &mut rows{
        if let Some(data)=&row.dashboard{row.statistics=matching_statistics(&row.id,data,&records);}
    }
    if let Some(active)=selected.as_mut(){
        if let Some(row)=rows.iter().find(|r|r.root==active.root){active.statistics=row.statistics.clone();}
    }
    rows.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    Ok(ProjectReply::List {
        rows,
        unavailable,
        active: selected,
    })
}
fn mutation_reply(store: &StudyProject, result: Result<StudySnapshot>) -> Result<ProjectReply> {
    match result {
        Ok(snapshot) => {
            let dashboard=read_study_dashboard(&store.root().join("schedule")).ok();
            let statistics=dashboard.as_ref().map(|d|matching_statistics(&snapshot.id,d,&read_statistics(d.timelines.values().filter_map(|t|t.last_run.clone())))).unwrap_or_default();
            Ok(ProjectReply::Written { project:OpenProject{root:store.root().to_path_buf(),workspace:store.workspace().to_path_buf(),snapshot,dashboard,statistics}, notice:None })
        },
        Err(error) => {
            // A concurrent window or a stopped prefix may have advanced the
            // generation. Reload truthful state; never automatically submit a
            // mutation using the newer generation.
            Ok(ProjectReply::Written {
                project: opened(store)?,
                notice: Some(format!("{error:#}")),
            })
        }
    }
}
#[derive(Clone)]
enum ReferenceOp {
    Link(BTreeSet<String>),
    Missing(String),
    Detach(String),
    Refresh { reference: String, item: String },
    Replace { reference: String, item: String },
}
fn selected_manifests(
    library: &Path,
    ids: &BTreeSet<String>,
) -> Result<Vec<litshop_core::UnitManifest>> {
    anyhow::ensure!(
        !ids.is_empty() && ids.len() <= SELECTED_LIMIT,
        i18n::text("study.selection-limit")
    );
    let reader = litshop_core::LibraryReader::open(library)?;
    // Owner-selected IDs only. First load determines the current revision;
    // the scoped exact-current API revalidates the revision/manifest witness.
    // Neither cached index titles nor unverified caller data become citations.
    let expected = ids
        .iter()
        .map(|id| {
            let m = reader.load(id)?;
            anyhow::ensure!(
                m.id == *id && !m.deleted,
                i18n::text("study.source-unavailable")
            );
            Ok((id.clone(), m.revision))
        })
        .collect::<Result<Vec<_>>>()?;
    let verified = reader.load_many_exact(&expected, None, None)?;
    anyhow::ensure!(
        verified.len() == expected.len()
            && verified
                .iter()
                .zip(&expected)
                .all(|(m, (id, rev))| &m.id == id && m.revision == *rev && !m.deleted),
        i18n::text("study.source-unavailable")
    );
    Ok(verified)
}
fn selected_single(library: &Path, item: String) -> Result<LiteratureSnapshot> {
    let mut result = selected_manifests(library, &BTreeSet::from([item]))?;
    LiteratureSnapshot::from_manifest(
        &result
            .pop()
            .context("verified current literature missing")?,
    )
}
fn apply_reference(
    store: &StudyProject,
    library: &Path,
    expected: u64,
    op: ReferenceOp,
) -> Result<StudySnapshot> {
    let current = store.snapshot()?;
    anyhow::ensure!(current.generation == expected, i18n::text("study.stale"));
    match op {
        ReferenceOp::Link(ids) => {
            // Resolve *all* selected citation data before committing any
            // reference. Subsequent writes still check each committed
            // generation; no automatic replay if a competing writer wins.
            let citations = selected_manifests(library, &ids)?
                .iter()
                .map(LiteratureSnapshot::from_manifest)
                .collect::<Result<Vec<_>>>()?;
            let existing = current
                .references
                .iter()
                .filter_map(StudyReference::current)
                .filter(|v| v.status != ReferenceStatus::Detached)
                .map(|v| v.literature.unit_id.as_str())
                .collect::<BTreeSet<_>>();
            let citations = citations
                .into_iter()
                .filter(|lit| !existing.contains(lit.unit_id.as_str()))
                .collect::<Vec<_>>();
            anyhow::ensure!(
                current.references.len().saturating_add(citations.len())
                    <= litshop_research::study_project::MAX_PROJECT_REFERENCES,
                i18n::text("study.reference-limit")
            );
            // Check historical contradictions before first write in a batch.
            // The store rechecks the generation and entire state per commit.
            for citation in &citations {
                for previous in current
                    .references
                    .iter()
                    .flat_map(|r| r.history.iter())
                    .map(|v| &v.literature)
                    .filter(|v| v.unit_id == citation.unit_id)
                {
                    anyhow::ensure!(
                        citation.revision >= previous.revision
                            && (citation.revision != previous.revision || citation == previous),
                        i18n::text("study.source-unavailable")
                    );
                }
            }
            let mut committed = current;
            for citation in citations {
                committed = store.link(committed.generation, citation)?;
            }
            Ok(committed)
        }
        ReferenceOp::Missing(reference) => store.mark_missing(expected, &reference),
        ReferenceOp::Detach(reference) => store.detach(expected, &reference),
        ReferenceOp::Refresh { reference, item } => {
            let prior = current
                .references
                .iter()
                .find(|r| r.id == reference)
                .and_then(StudyReference::current)
                .context(i18n::text("study.not-found"))?;
            anyhow::ensure!(
                prior.status != ReferenceStatus::Detached && prior.literature.unit_id == item,
                i18n::text("study.stale")
            );
            // Explicit owner refresh checks an authoritative deletion or
            // physical absence, but never classifies an I/O or integrity
            // failure as a missing source.
            let reader = litshop_core::LibraryReader::open(library)?;
            let present = match reader.load(&item) {
                Ok(m) => {
                    anyhow::ensure!(m.id == item, i18n::text("study.source-unavailable"));
                    !m.deleted
                }
                Err(error) => {
                    match std::fs::symlink_metadata(reader.root().join("units").join(&item)) {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                        _ => return Err(error),
                    }
                }
            };
            if !present {
                return if prior.status == ReferenceStatus::Missing {
                    Ok(current)
                } else {
                    store.mark_missing(expected, &reference)
                };
            }
            let citation = selected_single(library, item)?;
            if prior.status == ReferenceStatus::Attached && citation == prior.literature {
                Ok(current)
            } else {
                store.refresh(expected, &reference, citation)
            }
        }
        ReferenceOp::Replace { reference, item } => {
            store.replace(expected, &reference, selected_single(library, item)?)
        }
    }
}

// Keep native navigation geometry stable as the project catalog switches
// from an empty view to a selection or refreshes its authority snapshot.
pub(super) const RESEARCH_HEADER_HEIGHT:f32 = 28.;
pub(super) fn research_sidebar_heading() -> Div {
    div().h(px(RESEARCH_HEADER_HEIGHT)).flex_none().min_w_0().flex().items_center().gap_1()
}
fn research_header_action() -> Div {
    div().size(px(RESEARCH_HEADER_HEIGHT)).flex_none().flex().items_center().justify_center()
}

fn compact(
    enabled: bool,
    id: impl Into<ElementId>,
    icon: &'static str,
    key: &str,
) -> Stateful<Div> {
    ds::chat_action(id, icon, i18n::action(key), enabled)
}
// A disclosure chevron belongs to the research row, not the generic
// chat toolbar button. Match the library's compact independent hit target,
// but paint no independent background, border, rounding or hover treatment.
// Actual focus has only a thin neutral underline (no floating bright tile).
fn research_tree_chevron(id:impl Into<ElementId>,expanded:bool)->Stateful<Div>{
    div().id(id).tab_index(0).cursor_pointer()
        .w(px(ds::TREE_CARET_WIDTH)).h(px(ds::TREE_ROW_HEIGHT)).flex_shrink_0().flex().items_center().justify_center()
        // Same pointer-focus suppression used by GPUI component Button;
        // its actual on_click still handles mouse and keyboard activation.
        .on_mouse_down(gpui::MouseButton::Left,|_,window,_|window.prevent_default())
        .focus(|s|s.border_b_1().border_color(rgb(ds::MUTED)))
         .child(ds::icon(if expanded{"chevron-down"}else{"chevron-right"},ds::MUTED,14.))
}
fn label_action(
    enabled: bool,
    id: impl Into<ElementId>,
    icon: &'static str,
    key: &str,
) -> Stateful<Div> {
    ds::action(id, icon, i18n::action(key), true).when(!enabled, |el| el.opacity(0.42))
}
fn field_title(key: &str) -> Div {
    div()
        .text_xs()
        .text_color(rgb(ds::MUTED))
        .child(i18n::text(key))
}

impl AgentWindow {
    pub(crate) fn bind_research_archive_owner(&mut self,owner:gpui::WeakEntity<crate::Workbench>){self.project_ui.archive_owner=Some(owner);}
    /// Reviews and pending ACP callbacks always remain visible. Project
    /// switching never clears a pending consent or changes an existing lease.
    pub(super) fn project_navigation_blocked(&self) -> bool {
        let blocked = !self.auth_pending.is_empty()
            || self.review.is_some()
            || self.active_launch_review()
            || (self.config_open && self.catalog.has_dialog())
            || self.conversations.get(&self.active).is_some_and(|c| {
                c.xml_pending.is_some() || c.xml_result.is_some() || c.xml_worker.is_some()
            });
        #[cfg(target_os = "linux")]
        let blocked = blocked || self.managed_root_form.is_some() || self.verification.is_some();
        blocked
    }
    pub(super) fn ensure_project_catalog(&mut self) {
        if !self.project_ui.loaded && !self.project_ui.busy() && self.project_ui.error.is_none() {
            let result = self.project_ui.refresh(self.library_root.clone());
            self.project_ui.report(result);
        }
    }
    pub(super) fn conversation_navigation_enabled(&self) -> bool {
        !self.project_navigation_blocked() && !self.scheduler_ui.navigation_blocked()
            && !self.project_ui.busy() && self.project_ui.form.is_none()
    }
    pub(super) fn leave_project_view(&mut self) {
        self.chat_filing.cancel_open();
        self.project_ui.open = false;
        self.project_ui.native_webview_pending=None;
        self.project_ui.graph_project=None;
        self.project_ui.selected_tree_task=None;
        self.project_ui.open_task_requested=None;self.project_ui.open_coordinator_requested=None;
    }
    fn project_form(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_navigation_blocked()
            || self.project_ui.busy()
            || self.project_ui.form.is_some()
        {
            return;
        }
        self.chat_filing.cancel_open();
        if !edit {
            let result = create_dialog::open(self, window, cx);
            self.report(result, cx);
            return;
        }
        let Some(p) = self.project_ui.current.as_ref() else { return };
        let target = FormTarget::Edit {root:p.root.clone(), generation:p.snapshot.generation};
        let name = p.snapshot.name.clone();
        let description = p.snapshot.description.clone();
        self.project_ui.open = true;
        self.project_ui.form = Some(ProjectForm {
            target,
            name: input_hint(window, cx, 1, &name, i18n::text("study.name")),
            description: input_hint(window, cx, 5, &description, i18n::text("study.description")),
        });
        self.project_ui.error = None;
        cx.notify();
    }
    fn project_action(
        &mut self,
        root: PathBuf,
        generation: u64,
        operation: ReferenceOp,
        cx: &mut Context<Self>,
    ) {
        if !self.project_ui.open || self.project_navigation_blocked() {
            return;
        }
        let result = self
            .project_ui
            .mutate(self.library_root.clone(), root, generation, operation);
        self.project_ui.report(result);
        cx.notify();
    }
    fn render_project_form(&self, form: &ProjectForm, cx: &mut Context<Self>) -> Div {
        let busy = self.project_ui.busy();
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p_5()
            .child(
                div()
                    .w_full()
                    .max_w(px(540.))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(heading(i18n::text("study.edit")))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(field_title("study.name"))
                            .child(Input::new(&form.name).disabled(busy)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(field_title("study.description"))
                            .child(Input::new(&form.description).disabled(busy)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                label_action(!busy, "study-form-cancel", "close", "study.cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.project_ui.busy() {
                                            this.project_ui.form = None;
                                            this.project_ui.error = None;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                label_action(!busy, "study-form-save", "check", "study.save")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.project_ui.busy()
                                            || this.project_navigation_blocked()
                                        {
                                            return;
                                        }
                                        let result =
                                            this.project_ui.submit(this.library_root.clone(), cx);
                                        this.project_ui.report(result);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }
    fn project_dashboard(&self, row: &ProjectRow)->Option<StudyDashboard> {
        self.scheduler_ui.dashboard_for(&row.root).or_else(||row.dashboard.clone())
    }
    pub(super) fn poll_effective_work(&mut self)->bool{
        let now=std::time::Instant::now();
        if self.project_ui.work_tick_at.is_some_and(|at|now.saturating_duration_since(at)<std::time::Duration::from_secs(1)){return false}
        self.project_ui.work_tick_at=Some(now);
        // Reuse the live scheduler's bounded in-memory dashboard when it
        // owns this exact project. Closed views reuse their cached snapshot.
        let current=(!self.project_ui.busy()&&self.project_ui.form.is_none()&&self.project_ui.open).then(||self.project_ui.current.as_ref()).flatten();
        let current_request=current.and_then(|p|{
            let owner=WorkOwner::new(&p.root,&self.library_root,&p.snapshot.id,p.snapshot.generation);
            if let Some(live)=self.scheduler_ui.dashboard_for(&p.root){Some(WorkRequest::from_dashboard(owner,&live))}
            else{p.dashboard.as_ref().map(|d|WorkRequest::from_dashboard(owner,d))}
        });
        let graph_request=self.project_ui.graph_project.as_ref().and_then(|root|{
            if current.is_some_and(|p|&p.root==root){return None}
            let row=self.project_ui.rows.iter().find(|r|&r.root==root)?;
            let owner=WorkOwner::new(root,&self.library_root,&row.id,row.generation);
            if let Some(live)=self.scheduler_ui.dashboard_for(root){Some(WorkRequest::from_dashboard(owner,&live))}
            else{row.dashboard.as_ref().map(|d|WorkRequest::from_dashboard(owner,d))}
        });
        // Two visible views at most, each has one bounded worker and its own
        // selection epoch. Both results are read-only owner DTOs.
        let a=self.project_ui.work_current.poll(current_request,now);
        let b=self.project_ui.work_graph.poll(graph_request,now);
        a||b
    }
    fn current_group_board(&self)->Option<&OpenProject>{
        let current=self.project_ui.current.as_ref()?;
        self.project_ui.group_board_project(self.scheduler_ui.owns_project(&current.root)&&!self.scheduler_ui.group_overview())
    }
    fn select_group_board(&mut self,root:PathBuf,cx:&mut Context<Self>){
        if !self.conversation_navigation_enabled(){return;}
        self.chat_filing.cancel_open();
        let result=self.project_ui.select(self.library_root.clone(),root.clone());
        if result.is_ok(){
            self.project_ui.open=true;
            self.project_ui.graph_project=Some(root.clone());
            self.project_ui.group_references_open=false;
            self.project_ui.selected_tree_task=None;
            self.project_ui.open_task_requested=None;
            self.project_ui.open_coordinator_requested=None;
            self.scheduler_ui.select_group_overview(&root);
        }
        self.project_ui.report(result);cx.notify();
    }
    fn render_research_graph_body(&self,cx:&mut Context<Self>)->Option<Div>{
        let project=self.current_group_board()?;
        let root=&project.root;
        let row=self.project_ui.rows.iter().find(|r| &r.root==root&&r.id==project.snapshot.id&&r.generation==project.snapshot.generation)?;
        let data=self.project_dashboard(row);
        let live=self.scheduler_ui.statistics_for(&row.root);
        let stats=data.as_ref().map(|d|graph_statistics(d,&row.statistics,&live)).unwrap_or_default();
        let selected=(self.project_ui.open&&self.project_ui.current.as_ref().is_some_and(|p|p.root==row.root&&p.snapshot.id==row.id))
            .then(||self.scheduler_ui.tree_selection(root).or(self.project_ui.selected_tree_task.as_deref())).flatten();
        let bindings=self.project_ui.current.as_ref().filter(|p|p.root==row.root&&p.snapshot.id==row.id)
            .map(|p|p.snapshot.agent_bindings.as_slice()).unwrap_or_default();
        let owner=WorkOwner::new(root,&self.library_root,&row.id,row.generation);
        let work=self.project_ui.graph_work_cache(root,&row.id,row.generation);
        let publish=data.as_ref().filter(|d|self.embedded&&self.project_ui.archive_owner.is_some()&&dashboard::publication_ready(d))
            .map(|d|crate::research_results_ui::PublicationTarget{root:row.root.clone(),id:row.id.clone(),generation:row.generation,schedule_revision:d.schedule.revision});
        Some(dashboard::render_graph_body(data.as_ref(),&stats,root,&row.id,bindings,work,&owner,selected,self.conversation_navigation_enabled(),publish,cx))
    }
    pub(super) fn publish_board_result(&mut self,target:&crate::research_results_ui::PublicationTarget,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.embedded&&self.conversation_navigation_enabled()&&self.current_group_board().is_some_and(|p|p.root==target.root&&p.snapshot.id==target.id&&p.snapshot.generation==target.generation),i18n::text("study.stale"));
        let row=self.project_ui.rows.iter().find(|r|r.root==target.root&&r.id==target.id&&r.generation==target.generation)
            .ok_or_else(||anyhow!(i18n::text("study.stale")))?;
        let dashboard=self.project_dashboard(row).ok_or_else(||anyhow!(i18n::text("study.stale")))?;
        // UI readiness only; ArchiveProject rechecks exact durable generation,
        // task/TODO success, result evidence and immutable archive stage.
        anyhow::ensure!(dashboard.schedule.revision==target.schedule_revision&&dashboard::publication_ready(&dashboard),i18n::text("study.stale"));
        anyhow::ensure!(!self.conversations.values().any(|c|c.sidebar_project().is_some_and(|p|p.id==target.id&&p.root==target.root)&&(c.busy||c.connected)),i18n::text("study.archive.stop-active"));
        let writer=self.project_ui.archive_owner.clone().ok_or_else(||anyhow!(i18n::text("study.archive.unavailable")))?;
        self.scheduler_ui.release_idle_for_archive(&target.root)?;
        let library=self.library_root.clone();let target=target.clone();
        writer.update(cx,move|wb,cx|{
            anyhow::ensure!(wb.root==library,i18n::text("study.stale"));
            wb.open_research_results_for_project(target,window,cx)
        })?
    }
    /// Both the existing left tree and the graph use the same navigation.
    /// Re-check the exact target; this never grants Agent access, dispatches
    /// a task, or overrides the existing project-switch revocation policy.
    fn select_tree_target(&mut self,target:TreeTaskTarget)->Result<()>{
        if !self.conversation_navigation_enabled(){return Ok(());}
        self.project_ui.native_webview_pending=None;
        self.chat_filing.cancel_open();
        anyhow::ensure!(target.graph_matches(self.current_group_board().map(|p|p.root.as_path())),i18n::text("study.stale"));
        let (index,row)=self.project_ui.rows.iter().enumerate().find(|(_,row)|target.matches_project(&row.root,&row.id)).context(i18n::text("study.not-found"))?;
        let data=self.project_dashboard(row);
        anyhow::ensure!(target.exists_in(data.as_ref()),i18n::text("study.stale"));
        self.project_ui.expanded_projects.insert(target.root.clone());
        self.project_ui.project_page=index/PROJECTS_PAGE;
        if self.project_ui.current.as_ref().is_some_and(|p|target.matches_project(&p.root,&p.snapshot.id))
            && self.scheduler_ui.select_tree_task(&target.root,&target.task_id){
            self.project_ui.open=true;
            self.project_ui.selected_tree_task=Some(target.task_id);
            self.project_ui.graph_project=None;
            self.project_ui.open_task_requested=None;self.project_ui.open_coordinator_requested=None;
            return Ok(());
        }
        self.project_ui.select(self.library_root.clone(),target.root.clone())?;
        self.project_ui.open=true;
        self.project_ui.selected_tree_task=None;
        self.project_ui.graph_project=target.from_graph.then(||target.root.clone());
        self.project_ui.open_task_requested=Some(target);self.project_ui.open_coordinator_requested=None;
        Ok(())
    }
    pub(super) fn expand_project_tree(&mut self,root:&Path){
        self.project_ui.expanded_projects.insert(root.to_path_buf());
    }
    pub(super) fn refresh_project_tree(&mut self){
        if !self.project_ui.busy(){
            let r=self.project_ui.refresh(self.library_root.clone());self.project_ui.report(r);
        }
    }
    /// A single creation entry belongs to the tree header, not to each kind
    /// of child. A reload is useful after external changes, but needs no row.
    pub(super) fn render_research_create_menu(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let owner = cx.weak_entity();
        let selected = self.project_ui.current_binding();
        let archive_available=self.project_ui.archive_owner.is_some();
        let history_pending=selected.as_ref().is_some_and(|b|litshop_research::research_archive::history_retry_pending_at(&b.root));
        // current_binding() intentionally disappears during project I/O: it
        // is an authority check, not the identity of the visible toolbar.
        // Keep the selected-project control mounted, disabled, while loading.
        // The full workbench always offers archive import, even with no study.
        if !archive_available && !self.project_ui.header_has_project() {
            return research_header_action().child(compact(enabled,"study-new","folder-add","study.create").size(px(RESEARCH_HEADER_HEIGHT)).on_click(cx.listener(|this,_,window,cx| {
                if this.conversation_navigation_enabled() { this.project_form(false,window,cx); }
            })));
        }
        let enabled=enabled && (!self.project_ui.header_has_project() || selected.is_some());
        research_header_action().child(Button::new("research-create-menu").ghost().small()
            .w(px(RESEARCH_HEADER_HEIGHT)).h(px(RESEARCH_HEADER_HEIGHT)).disabled(!enabled)
            .child(ds::icon("add", ds::MUTED, 17.))
            .tooltip(i18n::compact("study.agent.add"))
            .dropdown_menu(move |menu, _, _| {
                let chat = owner.clone();
                let selected = selected.clone();
                let can_chat=selected.is_some();
                let history=selected.clone();
                let menu = menu.item(PopupMenuItem::new(i18n::text("agent.new-chat")).disabled(!enabled||!can_chat).on_click(move |_, window, cx| {
                    let _ = chat.update(cx, |this, cx| {
                        if selected.is_some() && this.conversation_navigation_enabled() && this.project_ui.current_binding()==selected {
                            let result = this.new_conversation(window, cx);
                            if result.is_ok() { this.leave_project_view(); }
                            this.report(result, cx);
                        }
                    });
                }));
                let project = owner.clone();
                let import=owner.clone(); let export=owner.clone();
                let reload = owner.clone();let recover=owner.clone();
                let menu=menu.item(PopupMenuItem::new(i18n::text("study.create")).disabled(!enabled).on_click(move |_, window, cx| {
                    let _ = project.update(cx, |this, cx| {
                        if this.conversation_navigation_enabled() { this.project_form(false, window, cx); }
                    });
                })).item(PopupMenuItem::new(i18n::text("study.archive.import")).disabled(!enabled||!archive_available).on_click(move|_,window,cx|{
                    let _=import.update(cx,|this,cx|{let r=archive_dialog::open(this,false,window,cx);this.report(r,cx);});
                })).item(PopupMenuItem::new(i18n::text("study.archive.export")).disabled(!enabled||!archive_available||!can_chat).on_click(move|_,window,cx|{
                    let _=export.update(cx,|this,cx|{let r=archive_dialog::open(this,true,window,cx);this.report(r,cx);});
                }));
                let menu=if history_pending{
                    menu.item(PopupMenuItem::new(i18n::text("study.archive.history-retry")).disabled(!enabled||!archive_available).on_click(move|_,window,cx|{
                        let _=recover.update(cx,|this,cx|{
                            if let Some(binding)=history.as_ref(){
                                let result=archive_dialog::retry(this,binding,window,cx);
                                this.report(result,cx);
                            }
                        });
                    }))
                }else{menu};
                menu.item(PopupMenuItem::new(i18n::text("study.reload")).disabled(!enabled).on_click(move |_, _, cx| {
                    let _ = reload.update(cx, |this, cx| {
                        if this.conversation_navigation_enabled() { this.refresh_project_tree(); cx.notify(); }
                    });
                }))
            }))
    }
    fn validate_drop(&self, drag:&ChatDrag, target:&project_review::ProjectBinding) -> Result<()> {
        anyhow::ensure!(self.conversation_navigation_enabled() && self.conversations.get(&drag.local_id).is_some_and(|c|drag.still_matches(c)),
            i18n::text("study.stale"));
        anyhow::ensure!(self.project_ui.rows.iter().any(|p|p.id==target.id && p.root==target.root && p.generation==target.generation), i18n::text("study.stale"));
        Ok(())
    }
    fn review_conversation_drop(&mut self, drag:ChatDrag, target:project_review::ProjectBinding, window:&mut Window, cx:&mut Context<Self>) {
        if drag.source.as_ref().is_some_and(|p|p.id==target.id && p.root==target.root) { return; }
        if let Err(e)=self.validate_drop(&drag,&target){self.report(Err(e),cx);return;}
        let detail=i18n::format_text("study.chat.move-detail",&[("chat",approval_visible(&drag.title)),("project",approval_visible(&target.name))]);
        let reply=window.prompt(gpui::PromptLevel::Info,i18n::text("study.chat.move"),Some(&detail),
            &[gpui::PromptButton::ok(i18n::compact("study.chat.move")),gpui::PromptButton::cancel(i18n::compact("study.cancel"))],cx);
        cx.spawn(async move|weak,cx|{
            if reply.await.ok()!=Some(0){return;}
            let _=weak.update(cx,|this,cx|{
                let result=this.validate_drop(&drag,&target).and_then(|_|this.move_chat_to_project(&drag.local_id,target.clone()));
                if result.is_ok(){this.project_ui.reveal_sidebar_project(&target);}
                this.report(result,cx);
            });
        }).detach();
    }
    pub(super) fn render_project_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.project_ui;
        let pages = state.rows.len().div_ceil(PROJECTS_PAGE).max(1);
        let page = state.project_page.min(pages - 1);
        div()
            .w_full()
            .flex_shrink_0()
            .min_h_0()
            .flex()
            .flex_col()
            .children((!state.rows.is_empty()).then(||
                div()
                    .id("study-project-list")
                    .flex_shrink_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(
                        state
                            .rows
                            .iter()
                            .enumerate()
                            .skip(page * PROJECTS_PAGE)
                            .take(PROJECTS_PAGE)
                            .map(|(index, row)| {
                                let root=row.root.clone();
                                let root_select=root.clone();
                                let root_toggle=root.clone();
                                let root_graph=root.clone();
                                let drop_target=project_review::ProjectBinding{root:root.clone(),id:row.id.clone(),generation:row.generation,name:row.name.clone()};
                                let active=state.open && state.current.as_ref().is_some_and(|p|p.root==row.root);
                                let expanded=state.expanded_projects.contains(&root);
                                let folded_conversation=!expanded&&!state.open&&self.conversations.get(&self.active).and_then(|c|c.sidebar_project()).is_some_and(|b|b.root==row.root&&b.id==row.id);
                                let graph=self.current_group_board().is_some_and(|p|p.root==root);
                                let data=self.project_dashboard(row);
                                let title=approval_visible(&row.name);
                                let tip:SharedString=title.clone().into();
                                div().flex_shrink_0().flex().flex_col()
                                    .child(ds::tree_row_shell(active||folded_conversation)
                                        .child(research_tree_chevron(("study-tree-toggle",index),expanded)
                                            .on_click(cx.listener(move|this,_,_,cx|{
                                                this.project_ui.toggle_sidebar_project(&root_toggle);
                                                cx.notify();
                                            })))
                                         .child(ds::tree_row_body(("study-project-row",index))
                                            .drag_over::<ChatDrag>(|s,_,_,_|s.bg(rgb(ds::SELECTED)))
                                            .on_drop(cx.listener(move|this,drag:&ChatDrag,window,cx|{
                                                this.review_conversation_drop(drag.clone(),drop_target.clone(),window,cx);
                                            }))
                                            .px_0()
                                            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                                            .child(ds::icon("research",ds::MUTED,16.))
                                            .child(research_sidebar_title().flex_1().min_w_0().truncate().text_sm().child(title))
                                            .children(data.as_ref().map(|d|{let (done,total)=d.progress();muted(format!("{done}/{total}"))}))
                                            .on_click(cx.listener(move|this,_,_,cx|{
                                                this.select_group_board(root_select.clone(),cx);
                                            })))
                                        .child(compact(true,("study-tree-graph",index),"grid","study.task.board")
                                            .size(px(ds::TREE_ROW_HEIGHT)).border_color(rgb(ds::SIDEBAR))
                                            .when(graph,|el|el.bg(rgb(ds::SELECTED)))
                                            .on_click(cx.listener(move|this,_,_,cx|{
                                                this.select_group_board(root_graph.clone(),cx);
                                            }))))
                                    .children(expanded.then(|| {
                                        let tasks=data.as_ref().map(|d|d.schedule.tasks.as_slice()).unwrap_or_default();
                                        let folded=state.folded_task_branches.get(&root).filter(|f|f.matches(&row.id,row.generation)).map(|f|&f.tasks);
                                        let task_rows=task_tree_rows(tasks.iter().map(|t|(t.id.as_str(),t.parent_id.as_deref())),folded);
                                        let sidebar_width=if self.floating{142.}else{228.};
                                        let coordinator_root=root.clone();let coordinator_id=row.id.clone();let coordinator_gen=row.generation;
                                        let coordinator_title=self.scheduler_ui.coordinator_tree_title(&root).unwrap_or_else(||i18n::text("study.agent.coordinator").into());
                                        div().flex().flex_col()
                                            .child(ds::tree_row_shell(active&&self.scheduler_ui.coordinator_tree_selected(&root))
                                                .child(crate::stable_organization::tree_guides(1,sidebar_width))
                                                .child(ds::tree_row_body(("study-tree-coordinator",index))
                                                .child(div().w(px(ds::TREE_CARET_WIDTH)).flex_shrink_0())
                                                .child(ds::icon("agent-coordinator",ds::MUTED,16.))
                                                .child(research_sidebar_title().flex_1().min_w_0().truncate().text_sm().child(coordinator_title))
                                                .on_click(cx.listener(move|this,_,_,cx|{
                                                    if !this.conversation_navigation_enabled(){return}
                                                    let result=this.project_ui.select(this.library_root.clone(),coordinator_root.clone());
                                                    if result.is_ok(){this.project_ui.open=true;this.project_ui.graph_project=None;this.project_ui.selected_tree_task=None;this.project_ui.open_task_requested=None;this.project_ui.open_coordinator_requested=Some((coordinator_root.clone(),coordinator_id.clone(),coordinator_gen));}
                                                    this.project_ui.report(result);cx.notify();
                                                }))))
                                            .children(task_rows.into_iter().map(|(task_index,depth,has_children)|{
                                            let t=&tasks[task_index];
                                            let task_id=t.id.clone();
                                            let target=TreeTaskTarget{root:root.clone(),project_id:row.id.clone(),task_id:task_id.clone(),from_graph:false};
                                            let chosen=active&&(state.selected_tree_task.as_ref()==Some(&task_id)||self.scheduler_ui.tree_selection(&root)==Some(task_id.as_str()));
                                            let (done,total)=data.as_ref().map(|d|d.todo_progress(Some(&task_id))).unwrap_or_default();
                                            let title=approval_visible(data.as_ref().map(|d|d.display_task_title(t)).unwrap_or(t.title.as_str()));
                                            let tip:SharedString=format!("{} · {}",title,i18n::compact(dashboard::task_status_key(t))).into();
                                            let open=!folded.is_some_and(|f|f.contains(&task_id));
                                            let caret=if has_children{
                                                let fold_root=root.clone();let fold_project=row.id.clone();let fold_generation=row.generation;let fold_task=task_id.clone();
                                                research_tree_chevron(SharedString::from(format!("study-task-fold-{task_id}")),open)
                                                    .on_click(cx.listener(move|this,_,_,cx|{
                                                        let current=this.project_ui.rows.iter().find(|r|r.root==fold_root&&r.id==fold_project&&r.generation==fold_generation)
                                                            .and_then(|r|this.project_dashboard(r))
                                                            .is_some_and(|d|d.schedule.tasks.iter().any(|t|t.id==fold_task)&&d.schedule.tasks.iter().any(|t|t.parent_id.as_deref()==Some(fold_task.as_str())));
                                                        if current{this.project_ui.folded_task_branches.entry(fold_root.clone()).or_default().toggle(&fold_project,fold_generation,&fold_task);cx.notify();}
                                                    })).into_any_element()
                                            }else{div().w(px(ds::TREE_CARET_WIDTH)).h_full().flex_shrink_0().into_any_element()};
                                            ds::tree_row_shell(chosen)
                                                .child(crate::stable_organization::tree_guides(depth+1,sidebar_width))
                                                .child(caret)
                                                .child(ds::tree_row_body(SharedString::from(format!("study-tree-task-{}",task_id)))
                                                .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                                                .child(ds::state_icon("check",dashboard::task_color(t),13.))
                                                .children(super::study_agent_roles_ui::task_role_icon(t,data.as_ref(),
                                                    state.current.as_ref().filter(|p|p.root==row.root&&p.snapshot.id==row.id)
                                                        .map(|p|p.snapshot.agent_bindings.as_slice()).unwrap_or_default())
                                                    .map(|glyph|ds::icon(glyph,ds::MUTED,16.)))
                                                .child(research_sidebar_title().flex_1().min_w_0().truncate().text_sm().child(title))
                                                .child(muted(format!("{done}/{total}")))
                                                .on_click(cx.listener(move|this,_,_,cx|{
                                                    let r=this.select_tree_target(target.clone());
                                                    this.project_ui.report(r);cx.notify();
                                                })))
                                        })).child(self.render_conversation_rows(Some((&root,&row.id)),cx)).child(self.render_stored_chat_rows(&root,&row.id,cx))
                                    }))
                            }),
                    ),
            ))
            .children((pages > 1).then(|| {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        compact(
                            page > 0,
                            "study-prev-projects",
                            "chevron-left",
                            "study.previous",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.project_ui.project_page =
                                this.project_ui.project_page.saturating_sub(1);
                            cx.notify();
                        })),
                    )
                    .child(muted(format!("{} / {}", page + 1, pages)))
                    .child(
                        compact(
                            page + 1 < pages,
                            "study-next-projects",
                            "chevron-right",
                            "study.next",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.project_ui.project_page =
                                this.project_ui.project_page.saturating_add(1);
                            this.project_ui.clamp_page();
                            cx.notify();
                        })),
                    )
            }))
            .children((state.unavailable > 0).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .child(ds::icon("warning", ds::WARN, 15.))
                    .child(muted(i18n::format_text(
                        "study.unavailable-count",
                        &[("count", state.unavailable.to_string())],
                    )))
            }))
            .children(state.busy().then(|| muted(i18n::text("study.busy"))))
            .children((!state.open).then(|| state.error.as_ref()).flatten().map(|error| {
                div().text_xs().text_color(rgb(ds::DANGER)).child(approval_visible(error))
            }))
    }
    /// Read-only first-use readiness. Actual exact project/navigation work
    /// remains in native_webview_select_agent_target and its checked worker.
    pub(crate) fn native_webview_target_primed(&self,target:&NativeWebviewOwnerSelection)->bool{
        if !self.embedded||self.config_open||!self.conversation_navigation_enabled(){return false}
        let (root,id,generation)=match target{
            NativeWebviewOwnerSelection::Coordinator{root,project_id,generation,..}|NativeWebviewOwnerSelection::Task{root,project_id,generation,..}=>(root,project_id,*generation),
            NativeWebviewOwnerSelection::Independent{..}=>return true,
        };
        if !self.project_ui.loaded||self.project_ui.busy(){return false}
        let mut rows=self.project_ui.rows.iter().filter(|row|&row.id==id);
        rows.next().is_some_and(|row|row.root==*root&&row.generation==generation)&&rows.next().is_none()
    }
    /// Reuse the native project selection worker and existing Coordinator/task
    /// navigation. Resolve roots from the actual current catalog, never from
    /// model/WebView-supplied path strings; no additional session/grant.
    pub(crate) fn native_webview_select_agent_target(&mut self,target:&NativeWebviewOwnerSelection,current:Rc<dyn Fn()->bool>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.embedded&&self.conversation_navigation_enabled()&&!self.config_open&&current(),i18n::text("study.busy"));
        let (expected_root,id,generation)=match target{
            NativeWebviewOwnerSelection::Coordinator{root,project_id,generation,..}|NativeWebviewOwnerSelection::Task{root,project_id,generation,..}=>(root,project_id,*generation),
            NativeWebviewOwnerSelection::Independent{catalog,chat_id,catalog_revision}=>return self.open_independent_chat_exact(catalog,chat_id,*catalog_revision,current,window,cx),
        };
        let mut rows=self.project_ui.rows.iter().filter(|r|&r.id==id);
        let row=rows.next().context(i18n::text("study.not-found"))?;
        anyhow::ensure!(rows.next().is_none()&&row.root==*expected_root&&row.generation==generation,i18n::text("study.stale"));
        let root=row.root.clone();let library=self.library_root.clone();let worker_root=root.clone();let worker_target=target.clone();
        self.chat_filing.cancel_open();
        self.project_ui.launch(false,move||{
            Ok(ProjectReply::Selected(checked_webview_project(&worker_root,&library,&worker_target)?))
        })?;
        self.project_ui.native_webview_pending=Some(NativeProjectSelection{root,target:target.clone(),current});
        cx.notify();Ok(())
    }
    /// Non-rendered native owner bridge may finish only the exact navigation
    /// ticket it originated, never a different pending native sidebar click.
    pub(crate) fn drive_exact_webview_project_selection(&mut self,target:&NativeWebviewOwnerSelection,window:&mut Window,cx:&mut Context<Self>){
        if self.project_ui.native_webview_pending.as_ref().is_some_and(|p|&p.target==target&&(p.current)()){
            self.open_selected_task_if_requested(window,cx);
        }
    }
    pub(super) fn open_selected_task_if_requested(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.project_ui.busy()||!self.conversation_navigation_enabled(){return;}
        let native=self.project_ui.native_webview_pending.take();
        if let Some(ticket)=native.as_ref(){
            // Re-read current metadata at the actual native selection boundary,
            // not merely the prior async snapshot. Never retarget revision.
            let valid=self.project_ui.current.as_ref().is_some_and(|p|ticket.matches(p))
                &&checked_webview_project(&ticket.root,&self.library_root,&ticket.target).is_ok()&&(ticket.current)();
            if !valid{self.project_ui.open_task_requested=None;self.project_ui.open_coordinator_requested=None;self.project_ui.report(Err(anyhow!(i18n::text("study.stale"))));return}
        }
        if let Some((root,id,generation))=self.project_ui.open_coordinator_requested.take(){
            if let Some(project)=self.project_ui.current.as_ref().filter(|p|p.root==root&&p.snapshot.id==id&&p.snapshot.generation==generation){
                let name=project.snapshot.name.clone();self.select_native_coordinator(root,name,generation,window,cx);
            }
            return;
        }
        let Some(target)=self.project_ui.open_task_requested.take()else{return;};
        let Some(project)=self.project_ui.current.as_ref()else{return;};
        // The background project read must still identify the same root and
        // project UUID; a task ID from another project cannot be substituted.
        if !target.graph_matches(self.project_ui.graph_project.as_deref())||!target.matches_project(&project.root,&project.snapshot.id)||!target.exists_in(project.dashboard.as_ref()){return;}
        let root=project.root.clone();let name=project.snapshot.name.clone();let generation=project.snapshot.generation;
        self.project_ui.selected_tree_task=Some(target.task_id.clone());
        self.project_ui.graph_project=None;
        self.open_scheduler_board(root.clone(),name,generation,window,cx);
        if let Some(ticket)=native.as_ref(){
            let valid=(ticket.current)()&&self.project_ui.current.as_ref().is_some_and(|p|
                project_target_matches(&ticket.target,&p.snapshot,self.scheduler_ui.dashboard_for(&root).as_ref()));
            if !valid{self.project_ui.selected_tree_task=None;self.project_ui.report(Err(anyhow!(i18n::text("study.stale"))));return}
        }
        self.scheduler_ui.select_tree_task(&root,&target.task_id);
    }

    pub(super) fn render_study_projects(&self, window:&Window, cx: &mut Context<Self>) -> Div {
        if self.project_ui.graph_project.as_ref().is_some_and(|root|self.project_ui.current.as_ref().is_none_or(|p|&p.root!=root)){
            return div().size_full().flex().items_center().justify_center().child(muted(
                self.project_ui.error.as_deref().unwrap_or_else(||i18n::text("study.busy")).to_owned()));
        }
        if self.project_ui.form.is_none() && !self.scheduler_ui.group_overview() && self.project_ui.current.as_ref().is_some_and(|p|self.scheduler_ui.owns_project(&p.root)){return self.render_scheduler_board(window,cx);}
        let state = &self.project_ui;
        let detail = if let Some(form) = &state.form {
            self.render_project_form(form, cx)
        } else if let Some(project) = &state.current {
            if let Some(task)=state.selected_tree_task.as_ref().and_then(|id| project.dashboard.as_ref().and_then(|d|d.schedule.tasks.iter().find(|t|&t.id==id))) {
                let root=project.root.clone();let name=project.snapshot.name.clone();let generation=project.snapshot.generation;
                let task_id=task.id.clone();
                let binding=project_review::ProjectBinding::from_snapshot(&project.root,&project.snapshot);
                let work=WorkLookup::task(project.dashboard.as_ref().unwrap(),task).and_then(|lookup|state.current_effective_work(&self.library_root,&binding,&lookup));
                div().flex_1().min_w_0().min_h_0().flex().flex_col().items_center().px_3()
                    .child(div().relative().w_full().max_w(px(CHAT_COLUMN_WIDTH)).flex_1().min_w_0().min_h_0().flex().flex_col().gap_2()
                    .child(self.study_column.observe(cx))
                    .child(dashboard::render_task_todo(self.study_column.clone(),project.dashboard.as_ref().unwrap(),Some(&task_id),state.todo_collapsed,false,Some(project_review::ProjectBinding::from_snapshot(&project.root,&project.snapshot)),cx,|this,cx|{this.project_ui.todo_collapsed=!this.project_ui.todo_collapsed;cx.notify();}))
                    .child(div().w_full().min_w_0().flex().items_center().gap_2()
                        .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(approval_visible(project.dashboard.as_ref().unwrap().display_task_title(task))))
                        .child(dashboard::render_task_prompt_header(task,project.dashboard.as_ref().unwrap(),self.scheduler_ui.statistics_for(&project.root).get(&task.id),work,self.study_column.clone())))
                    // This read-only view has no composer/transcript paging:
                    // show the retained instruction once, with neutral origin.
                    .child(div().id("study-read-only-task-transcript").w_full().flex_1().min_h_0().min_w_0().overflow_y_scroll().flex().flex_col().gap_4()
                        .child(message_row::text(window,message_row::Origin::TaskInstruction,&task.prompt))
                        .children(task.last_output.as_ref().map(|output|message_row::text(window,message_row::Origin::ApiResponse,output))))
                    .child(label_action(true,"study-tree-task-open","check","study.task.board").on_click(cx.listener(move|this,_,window,cx|{
                        this.open_scheduler_board(root.clone(),name.clone(),generation,window,cx);
                        this.scheduler_ui.select_tree_task(&root,&task_id);cx.notify();
                    }))))
            }else{div().flex_1().min_w_0().min_h_0().flex().flex_col()
                .children((!state.group_references_open).then(||self.scheduler_ui.dashboard_for(&project.root).or_else(||project.dashboard.clone())).flatten().as_ref().map(|data|div().w_full().px_3().flex().justify_center()
                    .child(div().relative().w_full().max_w(px(CHAT_COLUMN_WIDTH)).min_w_0()
                        .child(self.study_column.observe(cx))
                        .child(dashboard::render_task_todo(self.study_column.clone(),data,None,state.todo_collapsed,false,Some(project_review::ProjectBinding::from_snapshot(&project.root,&project.snapshot)),cx,|this,cx|{this.project_ui.todo_collapsed=!this.project_ui.todo_collapsed;cx.notify();})))))
                .child(self.render_project_detail(project,cx))}
        } else {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap_2()
                .child(ds::icon("research", ds::MUTED, 32.))
                .child(heading(i18n::text(if state.rows.is_empty() {
                    "study.empty"
                } else {
                    "study.choose"
                })))
                .children((state.rows.is_empty() && !state.busy()).then(|| {
                    label_action(true, "study-empty-create", "add", "study.create").on_click(
                        cx.listener(|this, _, window, cx| this.project_form(false, window, cx)),
                    )
                }))
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .bg(rgb(ds::SURFACE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(detail)
                    .children(state.error.as_ref().map(|error| {
                        div()
                            .id("study-error")
                            .max_h(px(100.))
                            .overflow_y_scroll()
                            .px_3()
                            .py_2()
                            .text_sm()
                            .text_color(rgb(ds::DANGER))
                            .child(approval_visible(error))
                    })),
            )
    }
}

fn status_key(status: ReferenceStatus) -> &'static str {
    match status {
        ReferenceStatus::Attached => "study.ref.attached",
        ReferenceStatus::Missing => "study.ref.missing",
        ReferenceStatus::Detached => "study.ref.detached",
    }
}
fn status_color(status: ReferenceStatus) -> u32 {
    match status {
        ReferenceStatus::Attached => 0x247A55,
        ReferenceStatus::Missing => ds::WARN,
        ReferenceStatus::Detached => ds::MUTED,
    }
}
fn event_key(event: ReferenceEvent) -> &'static str {
    match event {
        ReferenceEvent::Link => "study.event.link",
        ReferenceEvent::Refresh => "study.event.refresh",
        ReferenceEvent::Replace => "study.event.replace",
        ReferenceEvent::MarkMissing => "study.event.missing",
        ReferenceEvent::Detach => "study.event.detach",
    }
}
fn citation_line(scope: &str, label: &str, value: &str) -> Div {
    let visible = approval_visible(value);
    let tip: SharedString = visible.clone().into();
    div()
        .flex()
        .items_start()
        .gap_2()
        .min_w_0()
        .text_xs()
        .text_color(rgb(ds::MUTED))
        .child(div().flex_shrink_0().min_w(px(42.)).child(label.to_owned()))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(visible)
                .id(SharedString::from(format!(
                    "study-citation-{scope}-{label}"
                )))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        )
}
fn citation_fields(scope: &str, citation: &LiteratureSnapshot) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .children(
            citation
                .doi
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|doi| citation_line(scope, "DOI", doi)),
        )
        .children(
            citation
                .url
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|url| citation_line(scope, "URL", url)),
        )
        .children((!citation.creators.is_empty()).then(|| {
            citation_line(
                scope,
                i18n::text("field.creators"),
                &citation.creators.join("; "),
            )
        }))
        .children(
            citation
                .date
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|value| citation_line(scope, i18n::text("field.date"), value)),
        )
        .children(
            citation
                .publication
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|value| citation_line(scope, i18n::text("field.publication"), value)),
        )
        .children(
            citation
                .item_type
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|value| citation_line(scope, i18n::text("field.item_type"), value)),
        )
}
impl AgentWindow {
    fn render_project_detail(&self, project: &OpenProject, cx: &mut Context<Self>) -> Div {
        let state = &self.project_ui;
        let snapshot = &project.snapshot;
        let enabled = !state.busy() && state.form.is_none();
        let selected = self.research_context.selected_ids.clone();
        let selected_count = selected.len();
        let can_link = enabled && (1..=SELECTED_LIMIT).contains(&selected_count);
        let root = project.root.clone();
        let generation = snapshot.generation;
        let total = snapshot.references.len();
        let show_refs=state.group_references_open;
        let pages = total.div_ceil(REFERENCES_PAGE).max(1);
        let page = state.reference_page.min(pages - 1);
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .pt_4()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(0xEEEEEF))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .size(px(42.))
                                    .rounded_lg()
                                    .bg(rgb(0xE9F0FC))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ds::icon("research", ds::ACCENT, 24.)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_lg()
                                            .truncate()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(approval_visible(&snapshot.name)),
                                    )
                                    .children((!snapshot.description.trim().is_empty()).then(
                                        || {
                                            muted(
                                                snapshot
                                                    .description
                                                    .lines()
                                                    .map(approval_visible)
                                                    .collect::<Vec<_>>()
                                                    .join("\n"),
                                            )
                                        },
                                    )),
                            )
                            .child({
                                let owner=cx.weak_entity();
                                let sync_root=project.root.clone();
                                Button::new("study-extension-menu").ghost().small().w(px(34.)).h(px(34.)).disabled(!enabled)
                                    .child(ds::icon("list",ds::MUTED,17.)).tooltip(i18n::compact("study.extensions"))
                                    .dropdown_menu(move|menu,_,_|{
                                        let ext=owner.clone();let ptc=owner.clone();
                                        menu.item(PopupMenuItem::new(i18n::text("study.extensions")).on_click(move|_,w,cx|{
                                            let _=ext.update(cx,|this,cx|{let r=this.open_study_extensions(w,cx);this.report(r,cx);});
                                        })).item(PopupMenuItem::new(i18n::text("ptc.title")).on_click(move|_,w,cx|{
                                            let _=ptc.update(cx,|this,cx|{let r=this.open_ptc_tools(w,cx);this.report(r,cx);});
                                        })).item({
                                            let sync=owner.clone();let root=sync_root.clone();
                                            PopupMenuItem::new(i18n::text("workspace.sync.title")).on_click(move|_,w,cx|{
                                                let _=sync.update(cx,|this,cx|{
                                                    if this.project_ui.current_binding().is_some_and(|b|b.root==root&&b.generation==generation){
                                                        let r=this.open_workspace_sync(w,cx);this.report(r,cx);
                                                    }
                                                });
                                            })
                                        })
                                    })
                            })
                            .children(show_refs.then(||{let root=project.root.clone();let id=snapshot.id.clone();
                                label_action(enabled,"study-agent-roles","settings","study.agent.routing").on_click(cx.listener(move|this,_,window,cx|{
                                    if enabled {let r=this.open_board_role_routing(&root,&id,window,cx);this.report(r,cx);}
                                }))
                            }))
                            .child({
                                let root=project.root.clone();let id=snapshot.id.clone();
                                label_action(enabled,"study-task-board",if show_refs{"grid"}else{"link"},if show_refs{"study.task.board"}else{"study.references"})
                                    .on_click(cx.listener(move|this,_,_,cx|{
                                        if this.conversation_navigation_enabled()&&this.project_ui.current_binding().is_some_and(|b|b.root==root&&b.id==id&&b.generation==generation){
                                            this.project_ui.group_references_open=!show_refs;cx.notify();
                                        }
                                    }))
                            })
                            .child(
                                compact(enabled, "study-edit", "compose", "study.edit").on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.project_form(true, window, cx)
                                    }),
                                ),
                            ),
                    )
            )
            .children(show_refs.then(||div().flex_1().min_w_0().min_h_0().flex().flex_col()
                .child(
                div()
                    .h(px(44.))
                    .px_3()
                    .flex_shrink_0()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_sm()
                            .child(i18n::text("study.references")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ds::MUTED))
                            .child(total.to_string()),
                    )
                    .child(div().flex_1())
                    .children((selected_count > 0).then(|| {
                        div()
                            .text_xs()
                            .text_color(rgb(ds::MUTED))
                            .child(i18n::format_text(
                                "study.selection-count",
                                &[("count", selected_count.to_string())],
                            ))
                    }))
                    .child(
                        label_action(
                            can_link,
                            "study-link-selected",
                            "link",
                            "study.link-selected",
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Selection is captured in the rendered button; if
                            // the library changed before dispatch, do not attach
                            // a different selection than the owner saw.
                            if !can_link || this.research_context.selected_ids != selected {
                                return;
                            }
                            this.project_action(
                                root.clone(),
                                generation,
                                ReferenceOp::Link(selected.clone()),
                                cx,
                            );
                        })),
                    ),
            )
            .child(
                div()
                    .id("study-reference-list")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children((total == 0).then(|| {
                        div()
                            .flex_1()
                            .min_h(px(100.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(muted(i18n::text("study.no-references")))
                    }))
                    .children(
                        snapshot
                            .references
                            .iter()
                            .enumerate()
                            .skip(page * REFERENCES_PAGE)
                            .take(REFERENCES_PAGE)
                            .map(|(i, reference)| self.render_reference(project, reference, i, cx)),
                    ),
            )
            .children((pages > 1).then(|| {
                div()
                    .h(px(40.))
                    .px_3()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(ds::LINE))
                    .child(
                        compact(
                            page > 0,
                            "study-prev-page",
                            "chevron-left",
                            "study.previous",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.project_ui.reference_page =
                                this.project_ui.reference_page.saturating_sub(1);
                            this.project_ui.expanded = None;
                            cx.notify();
                        })),
                    )
                    .child(muted(format!("{} / {}", page + 1, pages)))
                    .child(
                        compact(
                            page + 1 < pages,
                            "study-next-page",
                            "chevron-right",
                            "study.next",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.project_ui.reference_page =
                                this.project_ui.reference_page.saturating_add(1);
                            this.project_ui.clamp_page();
                            this.project_ui.expanded = None;
                            cx.notify();
                        })),
                    )
            }))))
            .children((!show_refs).then(||self.render_research_graph_body(cx)).flatten())
    }
    fn render_reference(
        &self,
        project: &OpenProject,
        reference: &StudyReference,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(current) = reference.current() else {
            return div();
        };
        let citation = &current.literature;
        let status = current.status;
        let id = reference.id.clone();
        let expanded = self.project_ui.expanded.as_ref() == Some(&id);
        let enabled = !self.project_ui.busy() && self.project_ui.form.is_none();
        let generation = project.snapshot.generation;
        let root = project.root.clone();
        let source_unit = citation.unit_id.clone();
        let single = (self.research_context.selected_ids.len() == 1)
            .then(|| self.research_context.selected_ids.iter().next().cloned())
            .flatten()
            .filter(|item| item != &source_unit);
        let history_pages = reference.history.len().div_ceil(HISTORY_PAGE).max(1);
        let history_page = self.project_ui.history_page.min(history_pages - 1);
        let actions_enabled = enabled && (status != ReferenceStatus::Detached || single.is_some());
        let weak = cx.weak_entity();
        let menu_root = root.clone();
        let menu_id = id.clone();
        let observation=self.project_ui.reference_sync.row(&project.root,&self.library_root,&project.snapshot.id,generation,&reference.id)
            .filter(|row|row.original_unit_id==citation.unit_id&&row.original_revision==citation.revision);
        let badge=crate::reference_sync_ui::Badge::for_ref(status,observation);
        let status_label=i18n::compact(badge.key());
        let status_tip:SharedString=i18n::text(badge.key()).into();
        let classification=observation.and_then(|_|self.project_ui.reference_sync.path(
            &project.root,&self.library_root,&project.snapshot.id,generation,&reference.id));
        let tip: SharedString = approval_visible(&citation.title).into();
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(0xE6E7E9))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .min_w_0()
                    .child(ds::icon("lit-unit", ds::MUTED, 20.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .id(("study-reference-title", index))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_sm()
                                    .child(approval_visible(&citation.title))
                                    .tooltip(move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    }),
                            )
                            .child(citation_fields(
                                &format!("current-{}", reference.id),
                                citation,
                            ))
                            .children(classification.map(|value|citation_line(
                                &format!("current-{}",reference.id),i18n::text("field.collections"),value))),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .text_xs()
                            .border_1()
                            .border_color(rgb(badge.color()))
                            .text_color(rgb(badge.color()))
                            .id(("study-reference-state",index))
                            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(status_tip.clone()).build(window,cx))
                            .child(status_label),
                    )
                    .child(
                        compact(
                            true,
                            ("study-reference-history", index),
                            "history",
                            "study.history",
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.project_ui.expanded =
                                if this.project_ui.expanded.as_ref() == Some(&id) {
                                    None
                                } else {
                                    Some(id.clone())
                                };
                            this.project_ui.history_page = 0;
                            cx.notify();
                        })),
                    )
                    .child(
                        Button::new(("study-reference-actions", index))
                            .ghost()
                            .small()
                            .disabled(!actions_enabled)
                            .child(ds::icon("more", ds::MUTED, 19.))
                            .tooltip(i18n::text("study.actions"))
                            .dropdown_menu(move |mut menu, _, _| {
                                if status != ReferenceStatus::Detached {
                                    let w = weak.clone();
                                    let r = menu_root.clone();
                                    let id = menu_id.clone();
                                    let item = source_unit.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(i18n::compact(
                                                "study.refresh-reference",
                                            ))
                                            .on_click(move |_, _, cx| {
                                                let _ = w.update(cx, |this, cx| {
                                                    this.project_action(
                                                        r.clone(),
                                                        generation,
                                                        ReferenceOp::Refresh {
                                                            reference: id.clone(),
                                                            item: item.clone(),
                                                        },
                                                        cx,
                                                    )
                                                });
                                            }),
                                        );
                                }
                                if status == ReferenceStatus::Attached {
                                    let w = weak.clone();
                                    let r = menu_root.clone();
                                    let id = menu_id.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(i18n::compact("study.mark-missing"))
                                            .on_click(move |_, _, cx| {
                                                let _ = w.update(cx, |this, cx| {
                                                    this.project_action(
                                                        r.clone(),
                                                        generation,
                                                        ReferenceOp::Missing(id.clone()),
                                                        cx,
                                                    )
                                                });
                                            }),
                                    );
                                }
                                if status != ReferenceStatus::Detached {
                                    let w = weak.clone();
                                    let r = menu_root.clone();
                                    let id = menu_id.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(i18n::compact("study.detach-reference"))
                                            .on_click(move |_, _, cx| {
                                                let _ = w.update(cx, |this, cx| {
                                                    this.project_action(
                                                        r.clone(),
                                                        generation,
                                                        ReferenceOp::Detach(id.clone()),
                                                        cx,
                                                    )
                                                });
                                            }),
                                    );
                                }
                                if let Some(item) = single.clone() {
                                    // An explicit selected item is mandatory for
                                    // replacement; confirm the same selection again
                                    // after the menu has been opened.
                                    let w = weak.clone();
                                    let r = menu_root.clone();
                                    let id = menu_id.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::new(i18n::compact(
                                                "study.replace-reference",
                                            ))
                                            .on_click(move |_, _, cx| {
                                                let _ = w.update(cx, |this, cx| {
                                                    if this.research_context.selected_ids
                                                        != BTreeSet::from([item.clone()])
                                                    {
                                                        return;
                                                    }
                                                    this.project_action(
                                                        r.clone(),
                                                        generation,
                                                        ReferenceOp::Replace {
                                                            reference: id.clone(),
                                                            item: item.clone(),
                                                        },
                                                        cx,
                                                    )
                                                });
                                            }),
                                        );
                                }
                                menu
                            }),
                    ),
            )
            .children(expanded.then(|| {
                div()
                    .border_t_1()
                    .border_color(rgb(ds::LINE))
                    .pt_2()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(i18n::text("study.history")),
                    )
                    .child(
                        div()
                            .id(("study-reference-history-list", index))
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .children(
                                reference
                                    .history
                                    .iter()
                                    .rev()
                                    .skip(history_page * HISTORY_PAGE)
                                    .take(HISTORY_PAGE)
                                    .map(|version| {
                                        let c = &version.literature;
                                        let scope = format!(
                                            "history-{}-{}",
                                            reference.id, version.generation
                                        );
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .p_2()
                                            .rounded_md()
                                            .bg(rgb(0xF7F7F8))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(status_color(
                                                                version.status,
                                                            )))
                                                            .child(i18n::compact(event_key(
                                                                version.event,
                                                            ))),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(ds::MUTED))
                                                            .child(format!(
                                                                "#{}",
                                                                version.generation
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .truncate()
                                                            .text_sm()
                                                            .child(approval_visible(&c.title)),
                                                    ),
                                            )
                                            .child(citation_fields(&scope, c))
                                            .child(citation_line(
                                                &scope,
                                                i18n::text("study.unit"),
                                                &c.unit_id,
                                            ))
                                            .child(citation_line(
                                                &scope,
                                                i18n::text("study.revision"),
                                                &c.revision.to_string(),
                                            ))
                                    }),
                            ),
                    )
                    .children((history_pages > 1).then(|| {
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .child(
                                compact(
                                    history_page > 0,
                                    ("study-history-previous", index),
                                    "chevron-left",
                                    "study.previous",
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.project_ui.history_page =
                                            this.project_ui.history_page.saturating_sub(1);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(muted(format!("{} / {}", history_page + 1, history_pages)))
                            .child(
                                compact(
                                    history_page + 1 < history_pages,
                                    ("study-history-next", index),
                                    "chevron-right",
                                    "study.next",
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.project_ui.history_page = this
                                            .project_ui
                                            .history_page
                                            .saturating_add(1)
                                            .min(history_pages - 1);
                                        cx.notify();
                                    },
                                )),
                            )
                    }))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn research_tree_chevron_has_transparent_base_and_toggles_only_its_group(){
        // The native disclosure target uses the compact library geometry
        // and its two actual expansion states without a separate painted tile.
        for expanded in [false,true]{
            let mut arrow=research_tree_chevron(("research-test-arrow",0usize),expanded);
            let style=arrow.style();
            assert_eq!(style.size.width,Some(px(ds::TREE_CARET_WIDTH).into()));assert_eq!(style.size.height,Some(px(ds::TREE_ROW_HEIGHT).into()));
            assert!(style.background.is_none());assert!(style.border_color.is_none());
            assert!(style.border_widths.top.is_none()&&style.border_widths.bottom.is_none()&&style.border_widths.left.is_none()&&style.border_widths.right.is_none());
        }
        let mut ui=ProjectUi::entry(true);let a=Path::new("fixture/a");let b=Path::new("fixture/b");
        assert!(ui.toggle_sidebar_project(a));assert!(ui.toggle_sidebar_project(b));assert!(!ui.toggle_sidebar_project(a));
        assert!(!ui.expanded_projects.contains(a)&&ui.expanded_projects.contains(b));
    }
    #[test]
    fn task_tree_follows_real_parents_and_folds_only_exact_scope(){
        let rows=[("child",Some("root")),("root",None),("grandchild",Some("child")),("other",None),("missing",Some("unknown"))];
        assert_eq!(task_tree_rows(rows,None),vec![(1,0,true),(0,1,true),(2,2,false),(3,0,false),(4,0,false)]);
        let mut folds=TaskFoldScope::default();folds.toggle("project",7,"child");
        assert!(folds.matches("project",7));assert!(!folds.matches("project",8));assert!(!folds.matches("other",7));
        assert_eq!(task_tree_rows(rows,Some(&folds.tasks)),vec![(1,0,true),(0,1,true),(3,0,false),(4,0,false)]);
        folds.toggle("project",8,"root");
        assert!(!folds.tasks.contains("child"));
        assert_eq!(task_tree_rows(rows,Some(&folds.tasks)),vec![(1,0,true),(3,0,false),(4,0,false)]);
        assert_eq!(task_tree_rows([("a",Some("b")),("b",Some("a")),("self",Some("self"))],None).len(),3);
    }
    #[test]
    fn central_board_uses_only_current_project_not_reference_or_conversation_route(){
        let td=tempfile::tempdir().unwrap();
        let library=td.path().join("lib");
        let _library=litshop_core::Library::open(&library).unwrap();
        let store=StudyProject::create(&td.path().join("studies"),&library,"Board","").unwrap();
        let mut ui=ProjectUi::entry(true);ui.upsert(opened(&store).unwrap());ui.open=true;
        let root=store.root().to_path_buf();
        assert_eq!(ui.group_board_project(false).map(|p|p.root.as_path()),Some(root.as_path()));
        assert!(ui.group_board_project(true).is_none());
        ui.group_references_open=true;assert!(ui.group_board_project(false).is_none());ui.group_references_open=false;
        ui.selected_tree_task=Some("task".into());assert!(ui.group_board_project(false).is_none());ui.selected_tree_task=None;
        ui.graph_project=Some(root.join("different"));assert!(ui.group_board_project(false).is_none());
        ui.graph_project=Some(root.clone());assert!(ui.group_board_project(false).is_some());
        let (_tx,rx)=mpsc::channel();ui.pending=Some(Pending{generation:0,close_form:false,rx});
        assert!(ui.group_board_project(false).is_none());
        ui.pending=None;ui.open=false;assert!(ui.group_board_project(false).is_none());
    }
    #[test]
    fn research_header_keeps_its_size_and_selection_while_worker_is_pending() {
        let mut heading=research_sidebar_heading();
        let mut action=research_header_action();
        let height=Some(px(RESEARCH_HEADER_HEIGHT).into());
        assert_eq!(heading.style().size.height,height);
        assert_eq!(action.style().size.height,height);
        assert_eq!(action.style().size.width,height);
        assert_eq!(heading.style().flex_shrink,Some(0.));
        assert_eq!(action.style().flex_shrink,Some(0.));
        let td=tempfile::tempdir().unwrap();
        let library=td.path().join("lib");
        let _library=litshop_core::Library::open(&library).unwrap();
        let store=StudyProject::create(&td.path().join("studies"),&library,"Header","").unwrap();
        let mut ui=ProjectUi::entry(true);
        assert!(!ui.header_has_project());
        ui.upsert(opened(&store).unwrap());
        let binding=ui.current_binding().unwrap();
        assert!(ui.header_has_project());
        let (_tx,rx)=mpsc::channel();
        ui.pending=Some(Pending{generation:0,close_form:false,rx});
        assert!(ui.header_has_project());
        assert!(ui.current_binding().is_none());
        ui.pending=None;
        assert_eq!(ui.current_binding().as_ref(),Some(&binding));
    }

    fn sample_metrics(value:u64)->TurnStatistics{
        use litshop_plugins::turn_telemetry::{TokenBasis,ToolObservation};
        TurnStatistics{tokens:litshop_plugins::agent_telemetry::CanonicalTokens{write:Some(value),..Default::default()},
            token_basis:TokenBasis::ObservedModelCalls,observed_model_calls:1,tools:ToolObservation::default(),elapsed_ms:1000,
            average_tps:Some(value as f64),max_tps:None,rpm:None,cache_hit_percent:None}
    }
    #[test]
    fn graph_navigation_intent_never_retargets_another_project_or_missing_task(){
        use litshop_research::study_scheduler::{StudySnapshot,StudyTask};
        let target=TreeTaskTarget{root:"a".into(),project_id:"project-a".into(),task_id:"task-a".into(),from_graph:true};
        let other=Path::new("b");
        assert!(target.graph_matches(Some(Path::new("a"))));
        assert!(!target.graph_matches(Some(other)));
        assert!(!target.graph_matches(None));
        assert!(target.matches_project(Path::new("a"),"project-a"));
        assert!(!target.matches_project(Path::new("a"),"project-b"));
        assert!(!target.matches_project(other,"project-a"));
        let mut data=StudyDashboard{task_summaries:Default::default(),permanent_task_titles:Default::default(),schedule:StudySnapshot{title:"study".into(),goal:String::new(),revision:1,tasks:vec![
            StudyTask{prompt_config:None, id:"task-a".into(),title:"Evidence".into(),prompt:String::new(),dependencies:vec![],parent_id:None,status:TaskStatus::Pending,
                revision:1,last_output:None,active_run:None,blocked_by:vec![],result_usable:false,assigned_agent:None}
        ]},timelines:Default::default(),todos:vec![]};
        assert!(target.exists_in(Some(&data)));
        assert!(!target.exists_in(None));
        data.schedule.tasks.clear();assert!(!target.exists_in(Some(&data)));
        let tree=TreeTaskTarget{from_graph:false,..target};
        assert!(tree.graph_matches(None));assert!(tree.graph_matches(Some(other)));
    }
    #[test]
    fn native_webview_selection_rechecks_actual_project_task_and_retired_route()->Result<()>{
        use litshop_research::study_scheduler::{StudyStore,TaskSpec};
        let temp=tempfile::tempdir()?;
        let library=temp.path().join("library");let _lib=litshop_core::Library::open(&library)?;
        let store=StudyProject::create(&temp.path().join("projects"),&library,"Native selection","")?;
        let snap=store.snapshot()?;let root=store.root().to_path_buf();
        let main=NativeWebviewOwnerSelection::Coordinator{root:root.clone(),project_id:snap.id.clone(),generation:snap.generation,conversation_id:None,main_revision:None};
        assert!(checked_webview_project(&root,&library,&main).is_ok());
        assert!(!root.join("schedule").exists(),"read selection must not initialize scheduler");
        let control=root.join("schedule");std::fs::create_dir(&control)?;
        let mut scheduler=StudyStore::create(&control,"Selected project","")?;
        let spec=|prompt:&str|TaskSpec{title:"Task".into(),prompt:prompt.into(),dependencies:vec![],parent_id:None,prompt_config:None};
        let task=scheduler.add_task(spec("Initial"))?;
        let revision=scheduler.snapshot()?.tasks[0].revision;
        let target=NativeWebviewOwnerSelection::Task{root:root.clone(),project_id:snap.id.clone(),generation:snap.generation,task_id:task.clone(),task_revision:revision};
        let opened=checked_webview_project(&root,&library,&target)?;
        let alive=Rc::new(std::cell::Cell::new(true));let flag=alive.clone();
        let ticket=NativeProjectSelection{root:root.clone(),target:target.clone(),current:Rc::new(move||flag.get())};
        assert!(ticket.matches(&opened));alive.set(false);assert!(!ticket.matches(&opened));
        scheduler.edit_task(&task,revision,spec("Changed"))?;
        assert!(checked_webview_project(&root,&library,&target).is_err());
        let other=StudyProject::create(&temp.path().join("projects"),&library,"Other","")?;
        assert!(checked_webview_project(other.root(),&library,&main).is_err());
        store.update_metadata(snap.generation,"Changed generation","")?;
        assert!(checked_webview_project(&root,&library,&main).is_err());
        Ok(())
    }
    #[test]
    fn sidebar_parent_requires_exact_uuid_and_root_not_mutable_name_or_generation(){
        let mut state=ProjectUi::default();
        let mk=|i:usize|ProjectRow{generation:1,root:PathBuf::from(format!("project-{i}")),name:format!("Study {i}"),id:format!("uuid-{i}"),dashboard:None,statistics:BTreeMap::new()};
        state.rows=(0..=PROJECTS_PAGE).map(mk).collect();
        let r=state.rows.last().unwrap();
        let original=project_review::ProjectBinding{root:r.root.clone(),id:r.id.clone(),generation:1,name:"Old title".into()};
        let wrong_root=project_review::ProjectBinding{root:"wrong".into(),..original.clone()};
        let wrong_id=project_review::ProjectBinding{id:"wrong".into(),..original.clone()};
        assert!(!state.contains_sidebar_project(&wrong_root));
        assert!(!state.contains_sidebar_project(&wrong_id));
        assert!(state.contains_sidebar_project(&original));
        state.reveal_sidebar_project(&original);
        assert_eq!(state.project_page,1);
        assert!(state.expanded_projects.contains(&original.root));
        assert!(state.current.is_none());
        state.rows.pop();
        assert!(!state.contains_sidebar_project(&original));
        state.reveal_sidebar_project(&original);
        assert!(state.current.is_none());
    }
    #[test]
    fn graph_metrics_never_reuse_previous_run_during_retry_or_active_unreported(){
        use litshop_research::study_scheduler::{StudySnapshot,StudyTask,TaskTimeline};
        let mut data=StudyDashboard{task_summaries:Default::default(),permanent_task_titles:Default::default(),schedule:StudySnapshot{title:"study".into(),goal:String::new(),revision:1,tasks:vec![
            StudyTask{prompt_config:None, id:"task".into(),title:"task".into(),prompt:String::new(),dependencies:vec![],parent_id:None,status:TaskStatus::Succeeded,
                revision:1,last_output:None,active_run:None,blocked_by:vec![],result_usable:true,assigned_agent:None}
        ]},timelines:BTreeMap::from([("task".into(),TaskTimeline{last_run:Some("old".into()),..Default::default()})]),todos:vec![]};
        let old=TaskRunStatistics{run:"old".into(),epoch:"old-epoch".into(),turn:1,terminal:true,live_elapsed_ms:None,statistics:sample_metrics(10)};
        let cached=BTreeMap::from([("task".into(),old.clone())]);let empty=BTreeMap::new();
        assert_eq!(graph_statistics(&data,&cached,&empty)["task"].statistics.tokens.write,Some(10));
        data.schedule.tasks[0].status=TaskStatus::Pending;data.schedule.tasks[0].result_usable=false;
        assert!(graph_statistics(&data,&cached,&cached).is_empty());
        data.schedule.tasks[0].status=TaskStatus::Claimed;data.schedule.tasks[0].active_run=Some("new".into());
        data.timelines.get_mut("task").unwrap().last_run=Some("new".into());
        assert!(graph_statistics(&data,&cached,&cached).is_empty());
        data.schedule.tasks[0].status=TaskStatus::Running;
        assert!(graph_statistics(&data,&cached,&empty).is_empty());assert!(graph_statistics(&data,&cached,&cached).is_empty());
        let fresh=TaskRunStatistics{run:"new".into(),epoch:"new-epoch".into(),turn:1,terminal:true,live_elapsed_ms:None,statistics:sample_metrics(40)};
        let live=BTreeMap::from([("task".into(),fresh.clone())]);
        assert_eq!(graph_statistics(&data,&cached,&live)["task"].statistics.tokens.write,Some(40));
        let mut refreshing=fresh.clone();refreshing.terminal=false;refreshing.live_elapsed_ms=Some(6000);
        let observed=BTreeMap::from([("task".into(),refreshing)]);
        let shown=graph_statistics(&data,&cached,&observed);
        assert_eq!(shown["task"].live_elapsed_ms,Some(6000));assert_eq!(shown["task"].statistics.elapsed_ms,1000);
        assert_eq!(shown["task"].statistics.average_tps,Some(40.));

        // Even a matching persisted terminal receipt cannot stand in for a
        // running turn that has no actual live observation.
        assert!(graph_statistics(&data,&live,&empty).is_empty());
        data.schedule.tasks[0].status=TaskStatus::Succeeded;data.schedule.tasks[0].active_run=None;data.schedule.tasks[0].result_usable=true;
        assert!(graph_statistics(&data,&cached,&observed).is_empty());
        assert!(graph_statistics(&data,&cached,&empty).is_empty());
        assert_eq!(graph_statistics(&data,&live,&empty)["task"].statistics.tokens.write,Some(40));
    }
    #[test]
    fn graph_persisted_metrics_require_exact_transcript_epoch_turn_run_and_receipt(){
        use litshop_plugins::turn_telemetry::{TurnConfigSnapshot,TurnOutcome};
        use litshop_plugins::turn_transcript::{TranscriptScope,TranscriptStart,TranscriptTerminal};
        let r=TurnTelemetryRecord{environment:None,id:"receipt".into(),local_session_id:"run".into(),session_epoch:Some("epoch".into()),profile_id:"profile".into(),
            profile_revision:1,executable_sha256:"hash".into(),turn:2,started_at_unix_ms:1,ended_at_unix_ms:2,outcome:TurnOutcome::Completed,
            config_before:TurnConfigSnapshot::default(),config_after:TurnConfigSnapshot::default(),context_before:None,context_after:None,cumulative_before:None,
            cumulative_after:None,cost_before:None,cost_after:None,quota_before:None,quota_after:None,quota_after_observed:false,reported_turn:None,
            model_calls:vec![],model_calls_truncated:false,statistics:sample_metrics(12),native_tool_timing:None};
        let t=TranscriptRecord{start:TranscriptStart{local_id:"run".into(),session_epoch:"epoch".into(),turn:2,
            scope:TranscriptScope{project_id:Some("project".into()),project_revision:Some(1),task_id:Some("task".into()),task_attempt_id:Some("run".into())},
            started_at_unix_ms:1,user_text:"prompt".into()},
            terminal:Some(TranscriptTerminal{start_sha256:"hash".into(),outcome:TurnOutcome::Completed,ended_at_unix_ms:2,assistant_text:"response".into(),truncated:false,telemetry_id:Some("receipt".into())})};
        assert!(transcript_matches("project","task","run",&r,&t));
        assert!(!transcript_matches("other","task","run",&r,&t));assert!(!transcript_matches("project","other","run",&r,&t));assert!(!transcript_matches("project","task","other",&r,&t));
        let mut wrong=t.clone();wrong.start.session_epoch="previous".into();assert!(!transcript_matches("project","task","run",&r,&wrong));
        let mut wrong=t.clone();wrong.start.turn=1;assert!(!transcript_matches("project","task","run",&r,&wrong));
        let mut wrong=t.clone();wrong.terminal.as_mut().unwrap().telemetry_id=Some("other".into());assert!(!transcript_matches("project","task","run",&r,&wrong));
        let mut wrong=t.clone();wrong.terminal.as_mut().unwrap().outcome=TurnOutcome::Failed;assert!(!transcript_matches("project","task","run",&r,&wrong));
        let mut wrong=t.clone();wrong.terminal=None;assert!(!transcript_matches("project","task","run",&r,&wrong));
    }
    #[test]
    fn owner_selected_reference_lifecycle_and_stale_generation() {
        let td = tempfile::tempdir().unwrap();
        let library_path = td.path().join("library");
        let projects = td.path().join("projects");
        let mut lib = litshop_core::Library::open(&library_path).unwrap();
        let metadata = litshop_core::Metadata {
            doi: Some("10.1234/alpha".into()),
            url: Some("https://example.org/paper".into()),
            creators: vec!["A. Author".into()],
            ..Default::default()
        };
        let first = lib
            .create_with_metadata("Original evidence", metadata.clone())
            .unwrap();
        let replacement = lib
            .create_with_metadata(
                "Replacement evidence",
                litshop_core::Metadata {
                    doi: Some("10.1234/beta".into()),
                    url: Some("https://example.org/replacement".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let store =
            StudyProject::create(&projects, &library_path, "Study A", "Independent research")
                .unwrap();
        let initial = store.snapshot().unwrap();
        let linked = apply_reference(
            &store,
            &library_path,
            initial.generation,
            ReferenceOp::Link(BTreeSet::from([first.clone()])),
        )
        .unwrap();
        let reference = linked.references[0].id.clone();
        let linked_citation = linked.references[0].current().unwrap().literature.clone();
        assert_eq!(linked_citation.doi, metadata.doi);
        assert_eq!(linked_citation.url, metadata.url);
        assert_eq!(linked_citation.title, "Original evidence");
        assert_eq!(lib.load(&first).unwrap().revision, linked_citation.revision);
        assert!(
            apply_reference(
                &store,
                &library_path,
                initial.generation,
                ReferenceOp::Detach(reference.clone())
            )
            .is_err()
        );
        let repeat = apply_reference(
            &store,
            &library_path,
            linked.generation,
            ReferenceOp::Link(BTreeSet::from([first.clone()])),
        )
        .unwrap();
        assert_eq!(repeat, linked);
        let refreshed = apply_reference(
            &store,
            &library_path,
            linked.generation,
            ReferenceOp::Refresh {
                reference: reference.clone(),
                item: first.clone(),
            },
        )
        .unwrap();
        assert_eq!(refreshed, linked);
        lib.delete(&first).unwrap();
        let missing = apply_reference(
            &store,
            &library_path,
            linked.generation,
            ReferenceOp::Refresh {
                reference: reference.clone(),
                item: first,
            },
        )
        .unwrap();
        let current = missing.references[0].current().unwrap();
        assert_eq!(current.status, ReferenceStatus::Missing);
        assert_eq!(current.literature, linked_citation);
        let replaced = apply_reference(
            &store,
            &library_path,
            missing.generation,
            ReferenceOp::Replace {
                reference: reference.clone(),
                item: replacement.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            replaced.references[0].current().unwrap().literature.unit_id,
            replacement
        );
        let detached = apply_reference(
            &store,
            &library_path,
            replaced.generation,
            ReferenceOp::Detach(reference),
        )
        .unwrap();
        let reopened = StudyProject::open(store.root(), &library_path)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(reopened, detached);
        assert_eq!(reopened.references[0].history.len(), 4);
        assert_eq!(
            reopened.references[0].history[0].literature,
            linked_citation
        );
        assert_eq!(
            reopened.references[0].current().unwrap().status,
            ReferenceStatus::Detached
        );
        assert!(!store.workspace().starts_with(&library_path));
    }

    #[test]
    fn background_error_never_replays_against_new_generation() {
        let td = tempfile::tempdir().unwrap();
        let library_path = td.path().join("library");
        let _lib = litshop_core::Library::open(&library_path).unwrap();
        let store =
            StudyProject::create(&td.path().join("projects"), &library_path, "Original", "")
                .unwrap();
        let before = store.snapshot().unwrap();
        let current = store
            .update_metadata(before.generation, "Other window", "")
            .unwrap();
        let stale = store
            .update_metadata(before.generation, "Do not publish", "")
            .unwrap_err();
        let response = mutation_reply(&store, Err(stale)).unwrap();
        match response {
            ProjectReply::Written { project, notice } => {
                assert_eq!(project.snapshot, current);
                assert!(notice.is_some());
            }
            _ => panic!("stale mutation must expose committed state"),
        }
        assert_eq!(store.snapshot().unwrap().name, "Other window");
    }
}
