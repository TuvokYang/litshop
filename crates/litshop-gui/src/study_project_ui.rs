//! Owner-only research project management. Rendering touches only immutable
//! snapshots and input entities. A single background worker performs each
//! explicit read or generation-checked mutation; none of this grants an ACP
//! session access to the study, the literature library, or the workspace.
use super::*;
use gpui_component::Disableable;
use std::path::Path;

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

#[derive(Clone)]
struct ProjectRow {
    root: PathBuf,
    name: String,
    id: String,
}
#[derive(Clone)]
struct OpenProject {
    root: PathBuf,
    workspace: PathBuf,
    snapshot: StudySnapshot,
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
    New,
    Edit { root: PathBuf, generation: u64 },
}
struct ProjectForm {
    target: FormTarget,
    name: Entity<InputState>,
    description: Entity<InputState>,
}
#[derive(Default)]
pub(super) struct ProjectUi {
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
    expanded: Option<String>,
}
pub(super) enum AgentRoleOp{
    Declare{role:StudyAgentRole,name:String,profile:AgentProfile},
    Edit{id:String,role:StudyAgentRole,name:String,profile:AgentProfile},
    Retire{id:String},
}
impl ProjectUi {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }
    /// An owner selection, never an agent grant. A busy project mutation or
    /// selection must not be reused as the current reviewed context.
    pub(super) fn current_binding(&self) -> Option<project_review::ProjectBinding> {
        let (root,snapshot)=self.current_for_grant()?;
        Some(project_review::ProjectBinding::from_snapshot(root,snapshot))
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
            let valid_profile=|role:StudyAgentRole,profile:&AgentProfile|->Result<()>{
                let registry=AgentRegistry::load(&litshop_plugins::agent_profiles::default_registry_path()?)?;
                anyhow::ensure!(registry.profiles.iter().any(|p|p==profile&&role.allows_profile(p)),"{}",
                    i18n::text("study.agent.profile-stale"));Ok(())
            };
            let result=match operation{
                AgentRoleOp::Declare{role,name,profile}=>valid_profile(role,&profile).and_then(|_|store.declare_agent(expected,role,&name,&profile.id,&profile.name)),
                AgentRoleOp::Edit{id,role,name,profile}=>valid_profile(role,&profile).and_then(|_|store.edit_agent(expected,&id,role,&name,&profile.id,&profile.name)),
                AgentRoleOp::Retire{id}=>store.retire_agent(expected,&id),
            };
            mutation_reply(&store,result)
        })
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn upsert(&mut self, project: OpenProject) {
        let row = ProjectRow {
            root: project.root.clone(),
            name: project.snapshot.name.clone(),
            id: project.snapshot.id.to_string(),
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
            Ok(ProjectReply::Selected(opened(&store)?))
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
            FormTarget::New => self.launch(true, move || {
                let base = default_project_base()?;
                let store = StudyProject::create(&base, &library, &name, &description)?;
                Ok(ProjectReply::Written {
                    project: opened(&store)?,
                    notice: None,
                })
            }),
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

fn opened(store: &StudyProject) -> Result<OpenProject> {
    Ok(OpenProject {
        root: store.root().to_path_buf(),
        workspace: store.workspace().to_path_buf(),
        snapshot: store.snapshot()?,
    })
}
fn catalog(library: &Path, active: Option<&Path>) -> Result<ProjectReply> {
    let base = default_project_base()?;
    let paths = list_project_paths(&base, library)?;
    let mut rows = Vec::new();
    let mut unavailable = 0;
    let mut selected = None;
    for root in paths {
        match StudyProject::open(&root, library).and_then(|p| opened(&p)) {
            Ok(project) => {
                rows.push(ProjectRow {
                    root: project.root.clone(),
                    name: project.snapshot.name.clone(),
                    id: project.snapshot.id.to_string(),
                });
                if active.is_some_and(|p| p == project.root) {
                    selected = Some(project);
                }
            }
            Err(_) => unavailable += 1,
        }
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
        Ok(snapshot) => Ok(ProjectReply::Written {
            project: OpenProject {
                root: store.root().to_path_buf(),
                workspace: store.workspace().to_path_buf(),
                snapshot,
            },
            notice: None,
        }),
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

fn compact(
    enabled: bool,
    id: impl Into<ElementId>,
    icon: &'static str,
    key: &str,
) -> Stateful<Div> {
    ds::chat_action(id, icon, i18n::action(key), enabled)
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
    fn show_projects(&mut self, cx: &mut Context<Self>) {
        if self.project_navigation_blocked() {
            return;
        }
        self.project_ui.open = true;
        if !self.project_ui.loaded && !self.project_ui.busy() {
            let result = self.project_ui.refresh(self.library_root.clone());
            self.project_ui.report(result);
        }
        cx.notify();
    }
    pub(super) fn render_project_navigation(&self, cx: &mut Context<Self>) -> Div {
        div()
            .h(px(34.))
            .flex_shrink_0()
            .px_3()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(rgb(0xEEEEEF))
            .bg(rgb(0xFAFAFB))
            .child(
                ds::action(
                    "study-nav-projects",
                    "folder",
                    i18n::selected(i18n::action("study.projects"), self.project_ui.open),
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| this.show_projects(cx))),
            )
            .child(
                ds::action(
                    "study-nav-conversations",
                    "chat",
                    i18n::selected(i18n::action("study.conversations"), !self.project_ui.open),
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.project_navigation_blocked() && !this.scheduler_ui.is_open() {
                        this.project_ui.open = false;
                        cx.notify();
                    }
                })),
            )
            .child(div().flex_1().min_w_0())
            .children(
                self.project_ui
                    .busy()
                    .then(|| muted(i18n::text("study.busy"))),
            )
    }
    fn project_form(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_navigation_blocked()
            || self.project_ui.busy()
            || self.project_ui.form.is_some()
        {
            return;
        }
        let (target, name, description) = if edit {
            let Some(p) = self.project_ui.current.as_ref() else {
                return;
            };
            (
                FormTarget::Edit {
                    root: p.root.clone(),
                    generation: p.snapshot.generation,
                },
                p.snapshot.name.clone(),
                p.snapshot.description.clone(),
            )
        } else {
            (FormTarget::New, String::new(), String::new())
        };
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
                    .child(heading(i18n::text(match &form.target {
                        FormTarget::New => "study.create",
                        FormTarget::Edit { .. } => "study.edit",
                    })))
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
    pub(super) fn render_study_projects(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        if self.scheduler_ui.is_open(){return self.render_scheduler_board(cx);}
        let state = &self.project_ui;
        let enabled = !state.busy() && state.form.is_none();
        let pages = state.rows.len().div_ceil(PROJECTS_PAGE).max(1);
        let page = state.project_page.min(pages - 1);
        let side = div()
            .w(px(if narrow { 160. } else { 220. }))
            .h_full()
            .flex_shrink_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(0xF7F7F8))
            .border_r_1()
            .border_color(rgb(0xEAEAEA))
            .p_2()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .px_1()
                            .child(i18n::text("study.projects")),
                    )
                    .child(
                        compact(enabled, "study-new", "folder-add", "study.create").on_click(
                            cx.listener(|this, _, window, cx| this.project_form(false, window, cx)),
                        ),
                    )
                    .child(
                        compact(enabled, "study-reload", "refresh", "study.reload").on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.project_ui.busy()
                                    || this.project_ui.form.is_some()
                                    || this.project_navigation_blocked()
                                {
                                    return;
                                }
                                let result = this.project_ui.refresh(this.library_root.clone());
                                this.project_ui.report(result);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("study-project-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(
                        state
                            .rows
                            .iter()
                            .enumerate()
                            .skip(page * PROJECTS_PAGE)
                            .take(PROJECTS_PAGE)
                            .map(|(index, row)| {
                                let root = row.root.clone();
                                let active =
                                    state.current.as_ref().is_some_and(|p| p.root == row.root);
                                let title = approval_visible(&row.name);
                                let tip: SharedString = format!("{}\n{}", title, row.id).into();
                                div()
                                    .id(("study-project-row", index))
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px_2()
                                    .py_2()
                                    .rounded_md()
                                    .when(active, |d| d.bg(rgb(0xE6E7E9)))
                                    .when(enabled, |d| {
                                        d.tab_index(0)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(0xEBECEE)))
                                    })
                                    .tooltip(move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    })
                                    .child(ds::icon(
                                        "folder",
                                        if active { ds::ACCENT } else { ds::MUTED },
                                        17.,
                                    ))
                                    .child(
                                        div().min_w_0().flex_1().truncate().text_sm().child(title),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.project_ui.busy()
                                            || this.project_ui.form.is_some()
                                            || this.project_navigation_blocked()
                                        {
                                            return;
                                        }
                                        let result = this
                                            .project_ui
                                            .select(this.library_root.clone(), root.clone());
                                        this.project_ui.report(result);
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
            }));
        let detail = if let Some(form) = &state.form {
            self.render_project_form(form, cx)
        } else if let Some(project) = &state.current {
            self.render_project_detail(project, cx)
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
            .child(side)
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
        let workspace = super::agent_review_view::path_review_text(&project.workspace.to_string_lossy());
        let workspace_tip: SharedString = workspace.clone().into();
        let total = snapshot.references.len();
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
                            .child(label_action(enabled,"study-agent-roles","agent","study.agent.title").on_click(cx.listener(move|this,_,window,cx|{
                                if enabled {let r=this.open_study_agents(window,cx);this.report(r,cx);}
                            })))
                            .child({let root=project.root.clone();let name=snapshot.name.clone();
                                label_action(enabled,"study-task-board","check","study.task.board").on_click(cx.listener(move |this,_,window,cx| {
                                    if enabled {this.open_scheduler_board(root.clone(),name.clone(),generation,window,cx);}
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(ds::icon("folder", ds::MUTED, 15.))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(ds::MUTED))
                                    .flex_shrink_0()
                                    .child(i18n::text("study.workspace")),
                            )
                            .child(
                                div()
                                    .id("study-workspace-path")
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(ds::MUTED))
                                    .child(workspace)
                                    .tooltip(move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(workspace_tip.clone())
                                            .build(window, cx)
                                    }),
                            )
                            .child(
                                compact(true, "study-copy-workspace", "copy", "study.copy")
                                    .on_click(cx.listener({
                                        let workspace =
                                            crate::path_display::visible_path(&project.workspace);
                                        move |_, _, _, cx| {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                workspace.clone(),
                                            ))
                                        }
                                    })),
                            ),
                    ),
            )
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
            }))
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
        let status_label = i18n::compact(status_key(status));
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
                            )),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .text_xs()
                            .border_1()
                            .border_color(rgb(status_color(status)))
                            .text_color(rgb(status_color(status)))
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
