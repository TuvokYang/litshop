//! Owner-owned research result dialog. The Workbench retains sole library
//! writer authority; all archive staging, commits and verification are jobs.
use super::*;
use crate::owned_dialog::{self, DialogOwner, DialogSpec};
use gpui_component::{
    Disableable, Sizable,
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
};
use litshop_research::{
    research_result::{ArchiveContents, MAX_RESULT_FILE_BYTES, ResultFileRole},
    research_result_controller::{
        ArchiveLifetime, ArchiveProject, ArchiveReview, ArchiveSelection,
    },
    research_result_tools::ResultProposal,
    research_result_service::{
        self as service, ArchiveCommitOutcome, ArchiveConfirmation, ResultPage, ResultRestorePlan,
        ResultSelection,
    },
    study_project::{ReferenceStatus, default_project_base, list_project_paths},
    study_workspace::{EntryKind, WorkspaceList},
};

const RESULT_PAGE: usize = 48;
const REFERENCE_PAGE: usize = 24;
const PUBLISHED_PREVIEW_BYTES:u64=2*1024*1024;
fn label(key: &str) -> &'static str {
    i18n::text(key)
}
fn role_key(role: ResultFileRole) -> &'static str {
    match role {
        ResultFileRole::FinalReport => "result.role.report",
        ResultFileRole::Source => "result.role.source",
        ResultFileRole::Script => "result.role.script",
        ResultFileRole::DependencyManifest => "result.role.dependencies",
        ResultFileRole::Input => "result.role.input",
        ResultFileRole::Output => "result.role.output",
        ResultFileRole::Evidence => "result.role.evidence",
    }
}
const ROLES: [ResultFileRole; 7] = [
    ResultFileRole::FinalReport,
    ResultFileRole::Source,
    ResultFileRole::Script,
    ResultFileRole::DependencyManifest,
    ResultFileRole::Input,
    ResultFileRole::Output,
    ResultFileRole::Evidence,
];
fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .collect()
}
/// Preserve diagnostic/report line boundaries while retaining the same
/// untrusted-control sanitization as single-line labels.
fn safe_multiline(s: &str) -> String {
    s.split('\n')
        .map(|line| safe(line.strip_suffix('\r').unwrap_or(line)))
        .collect::<Vec<_>>()
        .join("\n")
}
fn small(id: impl Into<ElementId>, key: &str, enabled: bool) -> Button {
    Button::new(id)
        .small()
        .label(i18n::compact(key))
        .disabled(!enabled)
}
fn field(name: &str, value: impl Into<SharedString>) -> Div {
    let value: SharedString = value.into();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().text_color(rgb(MUTED)).child(label(name)))
        .child(div().text_sm().child(value))
}
#[derive(Clone)]
struct ProjectChoice {
    root: PathBuf,
    id: String,
    generation: u64,
    schedule_revision: u64,
    title: String,
    tasks: usize,
    todos: usize,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Projects,
    Proposals,
    Files,
    Review,
    Results,
    Detail,
}
enum Reply {
    Projects(Vec<ProjectChoice>, usize),
    Opened(ArchiveProject, WorkspaceList),
    ProposalChoices(ArchiveProject,Vec<ResultProposal>),
    Folder(Option<String>, WorkspaceList),
    Review(ArchiveReview),
    Preview(ArchiveReview, String, Result<Vec<u8>>),
    Committed(ArchiveCommitOutcome),
    Results(usize, ResultPage),
    Detail(ResultSelection),
    PublishedPreview{unit_id:String,revision:u64,review_sha256:String,path:String,bytes:Vec<u8>},
    Plan(ResultRestorePlan),
}
struct Pending {
    writer: bool,
    rx: mpsc::Receiver<std::result::Result<Reply, String>>,
}
/// The exact same published result list/detail is used for the virtual
/// library folder and the owner archive workflow. The embedded view cannot
/// discover unpublished studies, launch archive writes, or dismiss a window.
enum ResultOwner {
    Modal(DialogOwner<Workbench>),
    Embedded{parent:gpui::WeakEntity<Workbench>,binding:Arc<()>,library:PathBuf},
}
impl ResultOwner {
    fn embedded(&self)->bool{matches!(self,Self::Embedded{..})}
    fn weak_entity(&self)->gpui::WeakEntity<Workbench>{
        match self{Self::Modal(owner)=>owner.weak_entity(),Self::Embedded{parent,..}=>parent.clone()}
    }
    fn is_current(&self,cx:&App)->bool{
        match self{
            Self::Modal(owner)=>owner.is_current(cx),
            Self::Embedded{parent,binding,library}=>parent.upgrade().is_some_and(|entity|{
                let parent=entity.read(cx);
                parent.library_results.as_ref().is_some_and(|r|Arc::ptr_eq(&r.binding,binding))
                    &&parent.library.as_ref().is_some_and(|l|l.root()==library)
            })
        }
    }
    fn update_entity<R>(&self,cx:&mut App,update:impl FnOnce(&mut Workbench,&mut Context<Workbench>)->R)->Result<R>{
        match self{
            Self::Modal(owner)=>owner.update_entity(cx,update),
            Self::Embedded{parent,binding,library}=>parent.update(cx,|parent,cx|{
                anyhow::ensure!(parent.library_results.as_ref().is_some_and(|r|Arc::ptr_eq(&r.binding,binding))
                    &&parent.library.as_ref().is_some_and(|l|l.root()==library),"Result library view no longer current");
                Ok(update(parent,cx))
            })?
        }
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct PublicationTarget{
    pub(crate) root:PathBuf,
    pub(crate) id:String,
    pub(crate) generation:u64,
    pub(crate) schedule_revision:u64,
}
pub(super) struct EmbeddedResults {
    pub(super) view:Entity<Dialog>,
    binding:Arc<()>,
}

pub(super) struct Dialog {
    owner: ResultOwner,
    library: PathBuf,
    publication_target:Option<PublicationTarget>,
    lifetime: ArchiveLifetime,
    publishing: Arc<AtomicBool>,
    pending: Option<Pending>,
    screen: Screen,
    error: Option<String>,
    projects: Vec<ProjectChoice>,
    unavailable: usize,
    project: Option<ArchiveProject>,
    proposals: Vec<ResultProposal>,
    review_proposal:Option<String>,
    attempted_proposals:std::collections::BTreeSet<String>,
    dir: Option<String>,
    files: Option<WorkspaceList>,
    selection: ArchiveSelection,
    review: Option<ArchiveReview>,
    preview: Option<(String, String)>,
    reference_page: usize,
    results: Option<ResultPage>,
    result_offset: usize,
    detail: Option<ResultSelection>,
    plan: Option<ResultRestorePlan>,
}
impl Dialog {
    fn new(
        owner: ResultOwner,
        library: PathBuf,
        publication_target:Option<PublicationTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let publishing = Arc::new(AtomicBool::new(false));
        let embedded=owner.embedded();
        if !embedded{
            let active = publishing.clone();
            // Never dismiss a possible publication after the durable rename.
            window.on_window_should_close(cx, move |_, _| !active.load(Ordering::Acquire));
        }
        let timer = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                timer.timer(Duration::from_millis(90)).await;
                if weak.update(cx, |this, cx| this.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut this = Self {
            owner,
            library,
            publication_target,
            lifetime: Default::default(),
            publishing,
            pending: None,
            screen: if embedded{Screen::Results}else{Screen::Projects},
            error: None,
            projects: vec![],
            unavailable: 0,
            project: None,
            proposals:vec![],
            review_proposal:None,
            attempted_proposals:Default::default(),
            dir: None,
            files: None,
            selection: Default::default(),
            review: None,
            preview: None,
            reference_page: 0,
            results: None,
            result_offset: 0,
            detail: None,
            plan: None,
        };
        if embedded {
            // Workbench is still constructing/installing this entity. Delay
            // the exact owner-bound read job until the parent lease ends.
            let timer=cx.background_executor().clone();
            cx.spawn(async move|weak,cx|{
                timer.timer(Duration::from_millis(16)).await;
                let _=weak.update(cx,|this,cx|this.list_results(0,cx));
            }).detach();
        }else{this.discover(cx);}
        this
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn fail(&mut self, e: impl std::fmt::Display, cx: &mut Context<Self>) {
        self.error = Some(format!("{e}"));
        cx.notify()
    }
    fn background(
        &mut self,
        name: &str,
        work: impl FnOnce() -> Result<Reply> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = tx.send(work().map_err(|e| format!("{e:#}")));
            }) {
            Ok(_) => {
                self.pending = Some(Pending { writer: false, rx });
                self.error = None;
                cx.notify();
            }
            Err(e) => self.fail(e, cx),
        }
    }
    fn writer(
        &mut self,
        key: &str,
        work: impl FnOnce(&mut Library, jobs::Control) -> Result<(Reply, jobs::Outcome)>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.busy() {
            return false;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let library = self.library.clone();
        let job = label(key);
        let launched = self.owner.update_entity(cx, move |parent, cx| {
            anyhow::ensure!(
                parent.library.as_ref().is_some_and(|l| l.root() == library),
                "Archive library changed or writer unavailable"
            );
            parent.start_job(
                job,
                true,
                move |lib, control| match work(lib, control) {
                    Ok((reply, outcome)) => {
                        let _ = tx.send(Ok(reply));
                        Ok(outcome)
                    }
                    Err(e) => {
                        let _ = tx.send(Err(format!("{e:#}")));
                        Err(e)
                    }
                },
                cx,
            )
        });
        match launched {
            Ok(Ok(())) => {
                self.pending = Some(Pending { writer: true, rx });
                self.error = None;
                cx.notify();
                true
            }
            Ok(Err(e)) | Err(e) => {
                self.fail(e, cx);
                false
            }
        }
    }
    fn discard_review(&mut self) {
        self.preview = None;
        if let Some(old) = self.review.take() {
            // Staging cleanup can perform disk I/O.
            let _ = std::thread::Builder::new()
                .name("discard-result-stage".into())
                .spawn(move || drop(old));
        }
    }
    fn discover(&mut self, cx: &mut Context<Self>) {
        if self.owner.embedded()||self.busy() {
            return;
        }
        self.discard_review();
        self.screen = Screen::Projects;
        self.project = None;
        self.proposals.clear();
        self.review_proposal=None;
        self.files = None;
        self.selection = Default::default();
        self.projects.clear();
        self.unavailable = 0;
        self.detail = None;
        self.plan = None;
        let root = self.library.clone();
        let guard = self.lifetime.guard();
        let target=self.publication_target.clone();
        self.background(
            "result-discovery",
            move || {
                if let Some(target)=target{
                    let p=ArchiveProject::inspect(&root,&target.root,&guard)?;
                    anyhow::ensure!(p.project_root==target.root&&p.snapshot.id==target.id&&p.snapshot.generation==target.generation&&p.dashboard.schedule.revision==target.schedule_revision,
                        "Research changed; reopen the current publish action");
                    return Self::publication_entry(p,&guard);
                }
                let base = default_project_base()?;
                let mut rows = Vec::new();
                let mut unavailable = 0;
                for path in list_project_paths(&base, &root)? {
                    anyhow::ensure!(guard.current(), "Archive dialog closed");
                    match ArchiveProject::inspect(&root, &path, &guard) {
                        Ok(p) => rows.push(ProjectChoice {
                            root: p.project_root,
                            id: p.snapshot.id,
                            generation: p.snapshot.generation,
                            schedule_revision: p.dashboard.schedule.revision,
                            title: p.snapshot.name,
                            tasks: p.dashboard.task_progress().1,
                            todos: p.dashboard.todo_progress(None).1,
                        }),
                        Err(_) => unavailable += 1,
                    }
                }
                rows.sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
                Ok(Reply::Projects(rows, unavailable))
            },
            cx,
        );
    }
    fn open_project(&mut self, row: ProjectChoice, cx: &mut Context<Self>) {
        if self.busy()
            || self.screen != Screen::Projects
            || !self.projects.iter().any(|p| {
                p.id == row.id
                    && p.generation == row.generation
                    && p.schedule_revision == row.schedule_revision
                    && p.root == row.root
            })
        {
            return;
        }
        let root = self.library.clone();
        let guard = self.lifetime.guard();
        self.background(
            "result-project",
            move || {
                let p = ArchiveProject::inspect(&root, &row.root, &guard)?;
                anyhow::ensure!(
                    p.snapshot.id == row.id
                        && p.snapshot.generation == row.generation
                        && p.dashboard.schedule.revision == row.schedule_revision,
                    "Research changed; refresh"
                );
                Self::publication_entry(p,&guard)
            },
            cx,
        );
    }
    fn publication_entry(p:ArchiveProject,guard:&litshop_research::research_result_controller::ArchiveGuard)->Result<Reply>{
        // Discovery is a read-only journal projection. Stage creation is a
        // different, explicit owner gesture and revalidates all evidence.
        let proposals=p.completed_proposals(guard)?;
        if !proposals.is_empty(){return Ok(Reply::ProposalChoices(p,proposals));}
        let files=p.list(None,None,true,guard)?;
        Ok(Reply::Opened(p,files))
    }
    fn manual_files(&mut self,cx:&mut Context<Self>){
        if self.owner.embedded()||self.busy()||self.screen!=Screen::Proposals{return;}
        let Some(p)=self.project.clone()else{return;};
        let guard=self.lifetime.guard();
        self.background("result-manual-files",move||{
            Ok(Reply::Folder(None,p.list(None,None,true,&guard)?))
        },cx);
    }
    fn prepare_proposal(&mut self,proposal:ResultProposal,cx:&mut Context<Self>){
        if self.owner.embedded()||self.busy()||self.screen!=Screen::Proposals||
            self.attempted_proposals.contains(&proposal.id)||!self.proposals.contains(&proposal){return;}
        let Some(project)=self.project.clone()else{return;};
        let guard=self.lifetime.guard();
        let id=proposal.id.clone();
        if self.writer("result.preparing",move|lib,control|{
            // Pass the entire displayed immutable proposal, not solely an ID.
            // The controller verifies the closed coordinator, exact journal,
            // source identities, and every selected file SHA before returning
            // the ordinary opaque ArchiveReview.
            let stage=project.prepare_proposal(lib,&proposal,true,&guard,&||!control.cancelled())?;
            Ok((Reply::Review(stage),jobs::Outcome::message(label("result.review"))))
        },cx){self.review_proposal=Some(id);}
    }
    fn review_back(&self)->Screen{
        if self.review_proposal.is_some(){Screen::Proposals}else{Screen::Files}
    }
    fn folder(&mut self, dir: Option<String>, after: Option<String>, cx: &mut Context<Self>) {
        if self.screen != Screen::Files || self.busy() {
            return;
        }
        let Some(p) = self.project.clone() else {
            return;
        };
        let guard = self.lifetime.guard();
        self.background(
            "result-folder",
            move || {
                let files = p.list(dir.as_deref(), after.as_deref(), true, &guard)?;
                Ok(Reply::Folder(dir, files))
            },
            cx,
        );
    }
    fn choose(&mut self, path: String, role: ResultFileRole, cx: &mut Context<Self>) {
        if self.screen != Screen::Files || self.busy() {
            return;
        }
        let Some(page) = &self.files else { return };
        match self.selection.select(page, &path, role) {
            Ok(()) => {
                self.error = None;
                cx.notify()
            }
            Err(e) => self.fail(e, cx),
        }
    }
    fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.owner.embedded()||self.busy() || self.screen != Screen::Files {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        self.review_proposal=None;
        let request = match self.selection.request(&project.snapshot.name) {
            Ok(r) => r,
            Err(e) => {
                self.fail(e, cx);
                return;
            }
        };
        let guard = self.lifetime.guard();
        self.writer(
            "result.preparing",
            move |lib, control| {
                let stage =
                    project.prepare(lib, request, true, &guard, &|| !control.cancelled())?;
                Ok((
                    Reply::Review(stage),
                    jobs::Outcome::message(label("result.review")),
                ))
            },
            cx,
        );
    }
    fn preview_file(&mut self, path: String, cx: &mut Context<Self>) {
        if self.screen != Screen::Review || self.busy() {
            return;
        }
        let Some(stage) = self.review.take() else {
            return;
        };
        self.preview = None;
        self.background(
            "result-preview",
            move || {
                let bytes = stage.preview_file(&path, true, &|| true);
                Ok(Reply::Preview(stage, path, bytes))
            },
            cx,
        );
        if !self.busy() {
            self.screen = self.review_back();
        }
    }
    fn confirm(&mut self, expected: ArchiveConfirmation, cx: &mut Context<Self>) {
        if self.owner.embedded()||self.busy() || self.screen != Screen::Review {
            return;
        }
        let Some(stage) = self.review.take() else {
            return;
        };
        if stage.view().preview.unit_id != expected.candidate_unit_id
            || stage.view().review_sha256 != expected.review_sha256
        {
            self.screen=self.review_back();
            self.fail("Archive review changed", cx);
            return;
        }
        // Once confirmation is attempted, do not automatically resubmit the
        // same journal proposal in this dialog even if outcome is uncertain.
        if let Some(id)=self.review_proposal.as_ref(){self.attempted_proposals.insert(id.clone());}
        self.publishing.store(true, Ordering::Release);
        if !self.writer(
            "result.publishing",
            move |lib, control| {
                let receipt = stage.confirm(lib, expected, &|| !control.cancelled())?;
                let outcome = match &receipt {
                    ArchiveCommitOutcome::Published { selection } => jobs::Outcome::select(
                        label("result.published"),
                        selection.selected_unit_id.clone(),
                    ),
                    ArchiveCommitOutcome::Denied { .. } => {
                        jobs::Outcome::message(label("result.cancelled"))
                    }
                    ArchiveCommitOutcome::NeedsInspection {
                        candidate_unit_id, ..
                    } => jobs::Outcome::message(format!(
                        "{}: {}",
                        label("result.inspection"),
                        candidate_unit_id
                    )),
                };
                Ok((Reply::Committed(receipt), outcome))
            },
            cx,
        ) {
            self.publishing.store(false, Ordering::Release);
            self.screen = self.review_back();
        }
    }
    fn list_results(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.discard_review();
        self.screen = Screen::Results;
        self.detail = None;
        self.plan = None;
        self.results = None;
        let guard = self.lifetime.guard();
        self.writer(
            "result.loading",
            move |lib, control| {
                let page = service::list_results(lib, None, offset, RESULT_PAGE, &|| {
                    guard.current() && !control.cancelled()
                })?;
                Ok((
                    Reply::Results(offset, page),
                    jobs::Outcome {skip_refresh:true,..Default::default()},
                ))
            },
            cx,
        );
    }
    fn select_result(&mut self, id: String, revision: u64, cx: &mut Context<Self>) {
        if self.busy()
            || self.screen != Screen::Results
            || !self.results.as_ref().is_some_and(|p| {
                p.items
                    .iter()
                    .any(|r| r.unit_id == id && r.revision == revision)
            })
        {
            return;
        }
        let guard = self.lifetime.guard();
        let embedded=self.owner.embedded();
        self.writer(
            "result.verifying",
            move |lib, control| {
                let selection = service::select_result(lib, &id, true, &|| {
                    guard.current() && !control.cancelled()
                })?;
                anyhow::ensure!(
                    selection.summary.revision == revision,
                    "Archive changed; refresh"
                );
                let outcome = if embedded{jobs::Outcome {skip_refresh:true,..Default::default()}}else{jobs::Outcome::select(label("result.verified"), id.clone())};
                Ok((Reply::Detail(selection), outcome))
            },
            cx,
        );
    }
    fn restore_plan(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.screen != Screen::Detail {
            return;
        }
        let Some(d) = self.detail.as_ref() else {
            return;
        };
        let id = d.selected_unit_id.clone();
        let rev = d.summary.revision;
        let digest = d.summary.review_sha256.clone();
        let guard = self.lifetime.guard();
        self.writer(
            "result.verifying",
            move |lib, control| {
                let plan = service::plan_restore(lib, &id, true, &|| {
                    guard.current() && !control.cancelled()
                })?;
                anyhow::ensure!(
                    plan.result_revision == rev && plan.review_sha256 == digest,
                    "Archive changed; refresh"
                );
                Ok((
                    Reply::Plan(plan),
                    jobs::Outcome {skip_refresh:true,..Default::default()},
                ))
            },
            cx,
        );
    }
    fn preview_published_file(&mut self,path:String,cx:&mut Context<Self>){
        if self.busy()||self.screen!=Screen::Detail{return;}
        let Some(d)=self.detail.as_ref()else{return;};
        let Some(file)=d.manifest.contents.files.iter().find(|f|f.path==path)else{return;};
        if file.size>PUBLISHED_PREVIEW_BYTES {return;}
        let id=d.selected_unit_id.clone();let revision=d.summary.revision;let digest=d.summary.review_sha256.clone();
        let guard=self.lifetime.guard();self.preview=None;
        self.writer("result.verifying",move|lib,control|{
            let current=||guard.current()&&!control.cancelled();
            let selected=service::select_result(lib,&id,true,&current)?;
            anyhow::ensure!(selected.summary.revision==revision&&selected.summary.review_sha256==digest,"Result changed; refresh");
            let file=selected.manifest.contents.files.iter().find(|f|f.path==path).context("Archive file changed")?;
            anyhow::ensure!(file.size<=PUBLISHED_PREVIEW_BYTES&&current(),"Preview too large or cancelled");
            let bytes=litshop_research::research_result::read_archived_file(lib,&id,&path,true)?;
            anyhow::ensure!(current()&&lib.load(&id)?.revision==revision,"Result changed during preview");
            Ok((Reply::PublishedPreview{unit_id:id,revision,review_sha256:digest,path,bytes},jobs::Outcome{skip_refresh:true,..Default::default()}))
        },cx);
    }
    fn open_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.screen != Screen::Detail {
            return;
        }
        let Some(detail) = &self.detail else { return };
        let id = detail.selected_unit_id.clone();
        let rev = detail.summary.revision;
        if self.owner.embedded(){
            let outcome=self.owner.update_entity(cx,move|parent,cx|->Result<()>{
                let item=parent.lib()?.load(&id)?;
                anyhow::ensure!(item.revision==rev&&!item.deleted,"Archive selection changed; refresh");
                parent.select_loaded(item)?;
                parent.desktop.details=true;cx.notify();Ok(())
            });
            match outcome{Ok(Ok(()))=>{},Ok(Err(e))|Err(e)=>self.fail(e,cx)}
            return;
        }
        let ResultOwner::Modal(owner)=&self.owner else{return;};
        let result=owner.update(cx,move|parent,window,cx|->Result<()>{
            anyhow::ensure!(parent.selected.as_deref()==Some(&id)&&parent.item.as_ref().is_some_and(|i|i.id==id&&i.revision==rev),"Archive selection changed; refresh");
            parent.show_workspace(WorkbenchMode::Library,window,cx);
            cx.notify();Ok(())
        });
        match result{Ok(Ok(()))=>window.remove_window(),Ok(Err(e))|Err(e)=>self.fail(e,cx)}
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = &self.pending else { return };
        // The private result channel may arrive before the sole writer has
        // been returned and Workbench refreshed the authoritative projection.
        if pending.writer
            && self
                .owner
                .weak_entity()
                .upgrade()
                .is_some_and(|o| o.read(cx).job.is_some())
        {
            return;
        }
        let received = match pending.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Archive worker closed".into()),
        };
        self.pending = None;
        self.publishing.store(false, Ordering::Release);
        if !self.owner.is_current(cx) {
            return;
        }
        self.error = None;
        match received {
            Ok(Reply::Projects(rows, n)) => {
                self.projects = rows;
                self.unavailable = n;
                self.screen = Screen::Projects;
            }
            Ok(Reply::Opened(p, page)) => {
                self.project = Some(p);
                self.files = Some(page);
                self.selection = Default::default();
                self.dir = None;
                self.screen = Screen::Files;
            }
            Ok(Reply::ProposalChoices(p,proposals))=>{
                self.project=Some(p);self.proposals=proposals;self.review_proposal=None;
                self.selection=Default::default();self.files=None;self.dir=None;self.screen=Screen::Proposals;
            }
            Ok(Reply::Folder(dir, page)) => {
                self.dir = dir;
                self.files = Some(page);
                if self.screen==Screen::Proposals{self.screen=Screen::Files;}
            }
            Ok(Reply::Review(stage)) => {
                self.reference_page = 0;
                self.preview = None;
                self.review = Some(stage);
                self.screen = Screen::Review;
            }
            Ok(Reply::Preview(stage, path, bytes)) => {
                self.review = Some(stage);
                match bytes {
                    Ok(bytes) => {
                        self.preview = Some((
                            path,
                            match std::str::from_utf8(&bytes) {
                                Ok(text) => {
                                    let mut end = text.len().min(8192);
                                    while !text.is_char_boundary(end) {
                                        end -= 1;
                                    }
                                    format!(
                                        "{}{}",
                                        safe_multiline(&text[..end]),
                                        if end < text.len() { "\n…" } else { "" }
                                    )
                                }
                                Err(_) => format!("{} · {} B", label("result.binary"), bytes.len()),
                            },
                        ));
                    }
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
            }
            Ok(Reply::Committed(ArchiveCommitOutcome::Published { selection })) => {
                self.detail = Some(selection);
                self.reference_page = 0;
                self.plan = None;
                self.screen = Screen::Detail;
            }
            Ok(Reply::Committed(ArchiveCommitOutcome::Denied { .. })) => {
                self.screen = self.review_back();
                self.error = Some(label("result.cancelled").into());
            }
            Ok(Reply::Committed(ArchiveCommitOutcome::NeedsInspection {
                candidate_unit_id,
                expected_review_sha256,
            })) => {
                self.screen = Screen::Projects;
                self.projects.clear();
                self.project = None;
                self.files = None;
                self.error = Some(format!(
                    "{}\n{}\n{}",
                    label("result.inspection"),
                    candidate_unit_id,
                    expected_review_sha256
                ));
            }
            Ok(Reply::Results(offset, page)) => {
                self.results = Some(page);
                self.result_offset = offset;
                self.screen = Screen::Results;
            }
            Ok(Reply::Detail(d)) => {
                self.detail = Some(d);
                self.preview=None;
                self.plan = None;
                self.reference_page = 0;
                self.screen = Screen::Detail;
            }
            Ok(Reply::PublishedPreview{unit_id,revision,review_sha256,path,bytes})=>{
                if self.screen==Screen::Detail&&self.detail.as_ref().is_some_and(|d|d.selected_unit_id==unit_id&&d.summary.revision==revision&&d.summary.review_sha256==review_sha256){
                    let text=match std::str::from_utf8(&bytes){
                        Ok(text)=>{let mut end=text.len().min(8192);while !text.is_char_boundary(end){end-=1;}format!("{}{}",safe_multiline(&text[..end]),if end<text.len(){"
…"}else{""})},
                        Err(_)=>format!("{} · {} B",label("result.binary"),bytes.len()),
                    };
                    self.preview=Some((path,text));
                }
            }
            Ok(Reply::Plan(p)) => self.plan = Some(p),
            Err(err) => {
                self.error = Some(err);
                if self.screen == Screen::Review && self.review.is_none() {
                    self.screen = self.review_back();
                }
            }
        }
        cx.notify();
    }
    fn projects_view(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label("result.completed"))
                    .child(
                        small("result-refresh-projects", "result.refresh", !busy)
                            .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
                    ),
            )
            .children(
                self.projects
                    .is_empty()
                    .then(|| muted(label("result.no-projects"))),
            )
            .children(self.projects.iter().enumerate().map(|(n, row)| {
                let item = row.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .py_2()
                    .child(design_system::icon("research", INK, 18.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(safe(&row.title))
                            .child(muted(format!(
                                "{} {} · TODO {} · {}",
                                label("result.tasks"),
                                row.tasks,
                                row.todos,
                                row.id
                            ))),
                    )
                    .child(
                        small(("result-project", n), "result.select", !busy).on_click(
                            cx.listener(move |this, _, _, cx| this.open_project(item.clone(), cx)),
                        ),
                    )
            }))
            .children((self.unavailable > 0).then(|| {
                muted(format!(
                    "{} {}",
                    label("result.ineligible"),
                    self.unavailable
                ))
            }))
    }
    fn proposals_view(&self,cx:&mut Context<Self>)->Div{
        let Some(project)=self.project.as_ref()else{return div();};
        let busy=self.busy();
        div().flex().flex_col().gap_2()
            .child(heading(safe(&project.snapshot.name)))
            .child(div().flex().items_center().justify_between()
                .child(format!("{} · {}",label("result.proposals"),self.proposals.len()))
                .child(small("result-manual-files","result.manual-files",!busy).on_click(cx.listener(|this,_,_,cx|this.manual_files(cx)))))
            .children(self.proposals.iter().enumerate().map(|(i,p)|{
                let item=p.clone();
                let attempted=self.attempted_proposals.contains(&p.id);
                div().flex().items_center().gap_2().py_2().border_b_1().border_color(rgb(BORDER))
                    .child(design_system::icon("document",INK,16.))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                        .child(safe(&p.request.title))
                        .child(muted(format!("{} {}",label("result.selected"),p.request.selected.len())))
                        .children(attempted.then(||muted(label("result.proposal-check-existing")))))
                    .child(small(("result-proposal-review",i),"result.review",!busy&&!attempted)
                        .on_click(cx.listener(move|this,_,_,cx|this.prepare_proposal(item.clone(),cx))))
            }))
    }
    fn files_view(&self, cx: &mut Context<Self>) -> Div {
        let Some(project) = &self.project else {
            return div();
        };
        let Some(page) = &self.files else {
            return div();
        };
        let busy = self.busy();
        let parent = self
            .dir
            .as_ref()
            .and_then(|s| s.rsplit_once('/').map(|(p, _)| p.to_owned()));
        let next = page.entries.last().map(|e| e.path.clone());
        let next_dir = self.dir.clone();
        let can_review = self
            .selection
            .files()
            .iter()
            .any(|f| f.role == ResultFileRole::FinalReport);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().items_center().justify_between()
                .child(heading(safe(&project.snapshot.name)))
                .children((!self.proposals.is_empty()).then(||small("result-back-proposals","result.proposals",!busy)
                    .on_click(cx.listener(|this,_,_,cx|if !this.busy(){this.screen=Screen::Proposals;cx.notify();})))))
            .child(field(
                "result.workspace",
                crate::path_display::visible_path(&project.workspace_path),
            ))
            .child(muted(format!(
                "{} · {}",
                project.snapshot.id,
                self.dir.as_deref().unwrap_or("/")
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        small(
                            "result-parent-folder",
                            "result.parent",
                            !busy && self.dir.is_some(),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.folder(parent.clone(), None, cx)
                            }),
                        ),
                    )
                    .child(
                        small("result-first-page", "result.first", !busy).on_click(cx.listener(
                            |this, _, _, cx| {
                                let dir = this.dir.clone();
                                this.folder(dir, None, cx)
                            },
                        )),
                    )
                    .child(
                        small(
                            "result-more-files",
                            "result.next",
                            !busy && page.truncated && next.is_some(),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.folder(next_dir.clone(), next.clone(), cx)
                        })),
                    ),
            )
            .children(page.entries.iter().enumerate().map(|(n, entry)| {
                let path = entry.path.clone();
                let selected = self
                    .selection
                    .files()
                    .iter()
                    .find(|f| f.path == entry.path)
                    .map(|f| f.role);
                let row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(design_system::icon(
                        if entry.kind == EntryKind::Directory {
                            "folder"
                        } else {
                            "document"
                        },
                        INK,
                        16.,
                    ))
                    .child(div().min_w_0().flex_1().text_sm().child(safe(&entry.path)));
                if entry.kind == EntryKind::Directory {
                    row.child(small(("result-dir", n), "result.open", !busy).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.folder(Some(path.clone()), None, cx)
                        }),
                    ))
                } else {
                    let size = entry.size.unwrap_or(0);
                    let weak = cx.weak_entity();
                    row.child(muted(format!("{} B", size))).child(
                        Button::new(("result-role", n))
                            .small()
                            .label(
                                selected
                                    .map(role_key)
                                    .map(label)
                                    .unwrap_or(label("result.select")),
                            )
                            .disabled(busy || size == 0 || size > MAX_RESULT_FILE_BYTES as u64)
                            .dropdown_menu(move |menu, _, _| {
                                let mut menu = menu;
                                for role in ROLES {
                                    let weak = weak.clone();
                                    let path = path.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(label(role_key(role))).on_click(
                                            move |_, _, cx| {
                                                let _ = weak.update(cx, |this, cx| {
                                                    this.choose(path.clone(), role, cx)
                                                });
                                            },
                                        ),
                                    );
                                }
                                menu
                            }),
                    )
                }
            }))
            .children((page.skipped_unsafe > 0).then(|| {
                muted(format!(
                    "{} {}",
                    label("result.unsafe"),
                    page.skipped_unsafe
                ))
            }))
            .child(heading(format!(
                "{} · {}",
                label("result.selected"),
                self.selection.files().len()
            )))
            .children(self.selection.files().iter().enumerate().map(|(n, f)| {
                let path = f.path.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_sm().child(format!(
                        "{} · {}",
                        label(role_key(f.role)),
                        safe(&f.path)
                    )))
                    .child(
                        small(("result-remove", n), "result.remove", !busy).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if !this.busy() {
                                    this.selection.remove(&path);
                                    cx.notify()
                                }
                            },
                        )),
                    )
            }))
            .child(
                div().flex().justify_end().child(
                    small("result-prepare", "result.review", !busy && can_review)
                        .on_click(cx.listener(|this, _, _, cx| this.prepare(cx))),
                ),
            )
    }
    fn contents(&self, c: &ArchiveContents, preview: bool, cx: &mut Context<Self>) -> Div {
        // Display every retained reference version, not just the latest
        // DOI. Bound the native layout irrespective of historical depth.
        let count = c.references.iter().map(|r| r.history.len()).sum::<usize>();
        let page = self
            .reference_page
            .min(count.div_ceil(REFERENCE_PAGE).saturating_sub(1));
        let start = page * REFERENCE_PAGE;
        let busy = self.busy();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(field(
                "result.project",
                format!("{} · v{}", c.project_id, c.project_generation),
            ))
            .child(field("result.workspace-id", c.workspace_id.clone()))
            .child(muted(format!(
                "{} {} · TODO {} · v{}",
                label("result.tasks"),
                c.tasks.len(),
                c.todos.len(),
                c.schedule_revision
            )))
            .children(c.resident_service.as_ref().map(|r|{
                use litshop_research::study_scheduler::TaskStatus;
                let status=match r.status{
                    TaskStatus::Pending=>"study.task.pending",
                    TaskStatus::Cancelled=>"study.task.cancelled",
                    TaskStatus::Interrupted=>"study.task.interrupted",
                    TaskStatus::Failed=>"study.task.failed",
                    _=>"result.resident-service",
                };
                let title=c.tasks.iter().find(|t|t.id==r.task_id).map(|t|safe(&t.title)).unwrap_or_default();
                div().flex().flex_col().gap_1()
                    .child(muted(label("result.resident-service")))
                    .child(div().text_sm().child(format!("{} · {}",title,label(status))))
            }))
            .child(heading(format!(
                "{} · {} · {} {}",
                label("result.references"),
                c.references.len(),
                label("result.history"),
                count
            )))
            .children(
                c.references
                    .iter()
                    .flat_map(|r| r.history.iter().map(move |v| (r, v)))
                    .skip(start)
                    .take(REFERENCE_PAGE)
                    .map(|(r, v)| {
                        let lit = &v.literature;
                        let status = match v.status {
                            ReferenceStatus::Attached => "result.ref.attached",
                            ReferenceStatus::Missing => "result.ref.missing",
                            ReferenceStatus::Detached => "result.ref.detached",
                        };
                        div()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .py_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_sm().child(safe(&lit.title)))
                            .child(muted(format!(
                                "{} · {} · v{} · {} · v{}",
                                label(status),
                                lit.unit_id,
                                lit.revision,
                                r.id,
                                v.generation
                            )))
                            .children(lit.doi.as_ref().map(|d| muted(format!("DOI: {}", safe(d)))))
                            .children(lit.url.as_ref().map(|u| muted(safe(u))))
                    }),
            )
            .children((count > REFERENCE_PAGE).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        small("result-prev-ref", "result.previous", !busy && page > 0).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.reference_page = this.reference_page.saturating_sub(1);
                                cx.notify()
                            }),
                        ),
                    )
                    .child(muted(format!(
                        "{}/{}",
                        page + 1,
                        count.div_ceil(REFERENCE_PAGE)
                    )))
                    .child(
                        small(
                            "result-next-ref",
                            "result.next",
                            !busy && start + REFERENCE_PAGE < count,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reference_page += 1;
                            cx.notify()
                        })),
                    )
            }))
            .child(heading(format!(
                "{} · {}",
                label("result.selected"),
                c.files.len()
            )))
            .children(c.files.iter().enumerate().map(|(n, f)| {
                let path = f.path.clone();
                div()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .py_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().text_sm().child(format!(
                                "{} · {}",
                                label(role_key(f.role)),
                                safe(&f.path)
                            )))
                            .children(preview.then(|| {
                                let path=path.clone();
                                small(("result-preview-file", n), "result.preview", !busy).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.preview_file(path.clone(), cx)
                                    }),
                                )
                            }))
                            .children((!preview&&self.screen==Screen::Detail&&f.size<=PUBLISHED_PREVIEW_BYTES).then(||{
                                small(("result-preview-published-file",n),"result.preview",!busy).on_click(cx.listener(move|this,_,_,cx|this.preview_published_file(path.clone(),cx)))
                            })),
                    )
                    .child(muted(format!("{} B · SHA-256 {}", f.size, f.sha256)))
            }))
    }
    fn review_view(&self, cx: &mut Context<Self>) -> Div {
        let Some(stage) = &self.review else {
            return div().child(muted(label("result.loading")));
        };
        let view = stage.view();
        let confirmation = ArchiveConfirmation {
            candidate_unit_id: view.preview.unit_id.clone(),
            review_sha256: view.review_sha256.clone(),
            approved: true,
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(safe(&view.preview.contents.title)))
            .child(field("result.candidate", view.preview.unit_id.clone()))
            .child(field("result.hash", view.review_sha256.clone()))
            .children(self.project.as_ref().map(|p| {
                field(
                    "result.workspace",
                    crate::path_display::visible_path(&p.workspace_path),
                )
            }))
            .child(self.contents(&view.preview.contents, true, cx))
            .children(self.preview.as_ref().map(|(path, text)| {
                div()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .p_2()
                    .text_sm()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(safe(path)),
                    )
                    .child(text.clone())
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        small("result-review-cancel", "result.cancel", !self.busy()).on_click(
                            cx.listener(|this, _, _, cx| {
                                if !this.busy() {
                                    this.discard_review();
                                    this.screen = this.review_back();
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        small("result-confirm", "result.confirm", !self.busy()).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.confirm(confirmation.clone(), cx)
                            }),
                        ),
                    ),
            )
    }
    fn results_view(&self, cx: &mut Context<Self>) -> Div {
        let Some(results) = &self.results else {
            return div().child(
                small("result-reload", "result.refresh", !self.busy())
                    .on_click(cx.listener(|this, _, _, cx| this.list_results(0, cx))),
            );
        };
        let busy = self.busy();
        let next = results.next_offset;
        let prev = self.result_offset.saturating_sub(RESULT_PAGE);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(format!("{} · {}", label("result.title"), results.total))
                    .child(
                        small("result-refresh", "result.refresh", !busy)
                            .on_click(cx.listener(|this, _, _, cx| this.list_results(0, cx))),
                    ),
            )
            .children(
                results
                    .items
                    .is_empty()
                    .then(|| muted(label("result.empty"))),
            )
            .children(results.items.iter().enumerate().map(|(n, r)| {
                let id = r.unit_id.clone();
                let revision = r.revision;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(design_system::icon("research", INK, 18.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(safe(&r.title))
                            .child(muted(format!(
                                "{} · {} B · {} {}",
                                safe(&r.report_path),
                                r.total_bytes,
                                label("result.files"),
                                r.file_count
                            ))),
                    )
                    .child(
                        small(("result-record", n), "result.open", !busy).on_click(cx.listener(
                            move |this, _, _, cx| this.select_result(id.clone(), revision, cx),
                        )),
                    )
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        small(
                            "result-prev-page",
                            "result.previous",
                            !busy && self.result_offset > 0,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.list_results(prev, cx))),
                    )
                    .child(
                        small("result-next-page", "result.next", !busy && next.is_some()).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Some(next) = next {
                                    this.list_results(next, cx)
                                }
                            }),
                        ),
                    ),
            )
    }
    fn detail_view(&self, cx: &mut Context<Self>) -> Div {
        let Some(detail) = &self.detail else {
            return div();
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(safe(&detail.summary.title)))
            .child(muted(label("result.verified")))
            .children((!self.owner.embedded()).then(||field("result.hash",detail.summary.review_sha256.clone())))
            .child(self.contents(&detail.manifest.contents, false, cx))
            .children(self.preview.as_ref().map(|(path,text)|div().border_1().border_color(rgb(BORDER)).p_2().flex().flex_col().gap_1().child(muted(safe(path))).child(div().text_sm().child(text.clone()))))
            .children(self.plan.as_ref().map(|p| {
                let mut body = div()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading(label("result.plan")))
                    .child(muted(label("result.plan-only")))
                    .child(muted(format!(
                        "{} · {} {}",
                        p.original_workspace_id,
                        label("result.files"),
                        p.exact_archived_files.len()
                    )));
                if let Some(remote) = &p.preferred_remote_snapshot {
                    body = body.child(field(
                        "result.remote-unverified",
                        format!(
                            "{} · SHA-256 {}",
                            remote.revision_id, remote.manifest_sha256
                        ),
                    ));
                }
                body
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .children(self.owner.embedded().then(||small("result-back-list","result.back-list",!self.busy()).on_click(cx.listener(|this,_,_,cx|this.list_results(this.result_offset,cx)))))
                    .child(
                        small("result-plan", "result.plan", !self.busy())
                            .on_click(cx.listener(|this, _, _, cx| this.restore_plan(cx))),
                    )
                    .child(
                        small("result-open-library", "result.library", !self.busy()).on_click(
                            cx.listener(|this, _, window, cx| this.open_library(window, cx)),
                        ),
                    ),
            )
    }
}
impl Drop for Dialog {
    fn drop(&mut self) {
        self.lifetime.cancel();
        self.discard_review();
    }
}
impl Render for Dialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let can_close = !self.publishing.load(Ordering::Acquire);
        let embedded=self.owner.embedded();
        let main = match self.screen {
            Screen::Projects if !embedded => self.projects_view(cx),
            Screen::Proposals if !embedded => self.proposals_view(cx),
            Screen::Files if !embedded => self.files_view(cx),
            Screen::Review if !embedded => self.review_view(cx),
            Screen::Projects|Screen::Proposals|Screen::Files|Screen::Review=>div(),
            Screen::Results => self.results_view(cx),
            Screen::Detail => self.detail_view(cx),
        };
        div()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .children((!embedded&&self.publication_target.is_none()).then(||div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        small("result-tab-archive", "result.archive", !busy)
                            .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
                    )
                    .child(
                        small("result-tab-library", "result.title", !busy)
                            .on_click(cx.listener(|this, _, _, cx| this.list_results(0, cx))),
                    ),
            ))
            .children(busy.then(|| {
                muted(label(if can_close {
                    "result.loading"
                } else {
                    "result.publishing"
                }))
            }))
            .child(
                div()
                    .id("research-results-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(main),
            )
            .children(self.error.as_ref().map(|e| {
                div()
                    .text_sm()
                    .text_color(rgb(0xB42318))
                    .child(safe_multiline(e))
            }))
            .children((!embedded).then(||div().w_full().flex_shrink_0().flex().justify_end().pt_2().border_t_1().border_color(rgb(BORDER)).child(
                small("result-close", "result.close", can_close).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if !this.publishing.load(Ordering::Acquire) {
                            this.lifetime.cancel();
                            this.discard_review();
                            window.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()});
                        }
                    },
                )),
            )))
    }
}
impl Workbench {
    pub(super) fn open_library_research_results(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        anyhow::ensure!(self.guard_switch(cx),"Finish current operation before changing library selection");
        let library=self.library.as_ref().context("Library writer unavailable")?.root().to_owned();
        if self.library_results.is_some(){return Ok(());}
        self.trash.close();self.close_active_view();self.close_note_backlinks();
        self.services.open=false;self.organization.management=false;self.note_source_view=None;
        self.desktop.details=false;self.selected=None;self.item=None;
        self.stable_org.active_collection=None;self.stable_org.active_saved=None;self.search_hits=None;
        self.search_generation=self.search_generation.wrapping_add(1);self.search_pending=false;
        self.tag_facets.clear();self.typed_query_baseline=None;
        let binding=Arc::new(());let owner=ResultOwner::Embedded{parent:cx.weak_entity(),binding:binding.clone(),library:library.clone()};
        let view=cx.new(|cx|Dialog::new(owner,library,None,window,cx));
        self.library_results=Some(EmbeddedResults{view,binding});
        cx.notify();Ok(())
    }
    pub(crate) fn open_research_results_for_project(&mut self,target:PublicationTarget,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        anyhow::ensure!(self.job.is_none(),"Library writer is busy");
        let library=self.library.as_ref().context("Library writer unavailable")?.root().to_owned();
        owned_dialog::open(window,cx,
            DialogSpec::new(label("result.publish-action"),760.,690.).min_size(560.,460.),
            move|owner,window,cx|Dialog::new(ResultOwner::Modal(owner),library,Some(target),window,cx))?;
        Ok(())
    }
    pub(super) fn open_research_results(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.profiles.require_current()?;
        anyhow::ensure!(self.job.is_none(), "Library writer is busy");
        let library = self
            .library
            .as_ref()
            .context("Library writer unavailable")?
            .root()
            .to_owned();
        owned_dialog::open(
            window,
            cx,
            DialogSpec::new(label("result.title"), 760., 690.).min_size(560., 460.),
            move |owner, window, cx| Dialog::new(ResultOwner::Modal(owner), library, None, window, cx),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::*;
    #[test]
    fn diagnostics_keep_line_boundaries_without_control_spoofing() {
        assert_eq!(safe_multiline("候选\nabc\r\ndef"), "候选\nabc\ndef");
        assert_eq!(safe_multiline("abc\u{202e}\n\u{0}def"), "abc�\n�def");
        assert_eq!(safe("abc\ndef"), "abc�def");
    }
}
