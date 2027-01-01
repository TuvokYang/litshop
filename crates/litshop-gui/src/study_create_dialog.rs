//! Owner-only creation. The dialog owns its draft; opening, browsing,
//! selecting profiles, cancelling, and closing it do not touch any store.
use super::*;
use crate::file_picker;
use crate::owned_dialog::{self, DialogOwner, DialogSpec};
use gpui_component::button::Button;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::{Disableable, Sizable};
use super::super::study_agent_roles_ui::{profile_picker_enabled,profile_picker_label,profile_picker_labels};

fn workspace_choice(raw: &str) -> Result<Option<PathBuf>> {
    if raw.is_empty() { return Ok(None); }
    let path = Path::new(raw);
    anyhow::ensure!(path.is_absolute(), i18n::text("study.create.bad-workspace"));
    Ok(Some(path.to_owned()))
}

struct CreateRequest {
    name: String,
    description: String,
    workspace: Option<PathBuf>,
    roles: Vec<(StudyAgentRole, AgentProfile)>,
}
impl CreateRequest {
    fn create(self, base: &Path, library: &Path) -> Result<OpenProject> {
        // Lock unique profile IDs once; one profile may fulfil several roles.
        // Never silently pick another profile if the saved record changed.
        let _leases = self.roles.iter().map(|(_, p)| p.id.as_str())
            .collect::<BTreeSet<_>>().into_iter()
            .map(litshop_plugins::agent_profiles::ProfileUseLease::shared)
            .collect::<Result<Vec<_>>>()?;
        if !self.roles.is_empty() {
            let registry = AgentRegistry::load(&litshop_plugins::agent_profiles::default_registry_path()?)?;
            for (role, selected) in &self.roles {
                anyhow::ensure!(role.allows_profile(selected) && registry.profiles.iter().any(|p|p == selected),
                    "{}", i18n::text("study.agent.profile-stale"));
            }
        }
        let project = StudyProject::create_configured(base, library, &self.name, &self.description,
            self.workspace.as_deref(), &self.roles)?;
        // New projects have no scheduler history; don't do any telemetry or
        // catalogue scans after publication.
        let created=opened_without_stats(&project)?;
        crate::reader_research_link::note_open(library,&created.root,&created.snapshot);
        Ok(created)
    }
}

struct CreateDialog {
    owner: DialogOwner<AgentWindow>,
    base: PathBuf,
    name: Entity<InputState>,
    description: Entity<InputState>,
    workspace: Entity<InputState>,
    picked: Option<(String, PathBuf)>,
    profiles: Vec<AgentProfile>,
    choices: [Option<AgentProfile>; StudyAgentRole::SELECTABLE.len()],
    error: Option<String>,
    saving: std::rc::Rc<Cell<bool>>,
}
pub(super) fn open(owner: &AgentWindow, window: &mut Window, cx: &mut Context<AgentWindow>) -> Result<()> {
    let base = default_project_base()?;
    let profiles = owner.registry.profiles.clone();
    let registry_error = owner.registry_error.clone();
    owned_dialog::open(window, cx, DialogSpec::new(i18n::text("study.create"), 536., 454.)
        .min_size(370., 314.).icon("research"), move |owner, window, cx| {
        let hint = i18n::format_text("study.create.default-workspace", &[("base", crate::path_display::visible_path(&base.join("…")))]);
        let name = cx.new(|cx| InputState::new(window, cx));
        let description = cx.new(|cx| InputState::new(window,cx).multi_line(true).rows(2));
        let workspace = cx.new(|cx| InputState::new(window,cx).placeholder(hint));
        let saving = std::rc::Rc::new(Cell::new(false));
        let veto = saving.clone();
        window.on_window_should_close(cx, move |window,cx| {
            if veto.get() {return false;}
            file_picker::cancel(window);
            owned_dialog::prepare_child_close(window,cx)
        });
        cx.subscribe(&name, |_,_,event,cx| {
            if matches!(event, gpui_component::input::InputEvent::Change) {cx.notify();}
        }).detach();
        name.update(cx,|s,cx| s.focus(window,cx));
        CreateDialog {owner, base, name, description, workspace, profiles,
            choices: Default::default(), picked: None, error: registry_error, saving}
    })?;
    Ok(())
}

impl CreateDialog {
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.saving.get() {
            window.defer(cx, |window,cx| {
                file_picker::cancel(window);
                if owned_dialog::prepare_child_close(window,cx) {window.remove_window();}
            });
        }
    }
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.get() || file_picker::active(window) {return;}
        let start = self.workspace.read(cx).value();
        let result = file_picker::request(file_picker::Request::folder().title(i18n::text("study.workspace")), window, cx,
            move |this, result, window, cx| {
                if this.saving.get() || !this.owner.is_current(cx) || this.workspace.read(cx).value()!=start {return;}
                match result {
                    Ok(Some(paths)) => if let Some(path)=paths.first() {
                        match path.to_str() {
                            Some(s)=>{
                                let display=crate::path_display::visible_text(s);
                                this.picked=Some((display.clone(),path.clone()));
                                this.workspace.update(cx,|state,cx|state.set_value(display,window,cx));
                                this.error=None;
                            }
                            None=>this.error=Some(i18n::text("study.create.workspace-text").into()),
                        }
                    },
                    Ok(None)=>{},
                    Err(e)=>this.error=Some(format!("{e:#}")),
                }
                cx.notify();
            });
        if let Err(e)=result {self.error=Some(format!("{e:#}"));cx.notify();}
    }
    fn request(&self, cx: &Context<Self>) -> Result<CreateRequest> {
        let name=self.name.read(cx).value().trim().to_string();
        anyhow::ensure!(!name.is_empty(),i18n::text("study.name-required"));
        let typed=self.workspace.read(cx).value();
        // Display normal Windows paths; keep the exact picked identity unless
        // the user actually edits the field. A prettified path is never a grant.
        let workspace=match self.picked.as_ref().filter(|(shown,_)|shown.as_str()==typed.as_ref()) {
            Some((_, path))=>Some(path.clone()), None=>workspace_choice(typed.as_ref())?,
        };
        Ok(CreateRequest { name, description:self.description.read(cx).value().to_string(),
            workspace, roles:StudyAgentRole::SELECTABLE.into_iter().zip(&self.choices)
                    .filter_map(|(r,p)|p.clone().map(|p|(r,p))).collect() })
    }
    fn submit(&mut self, window:&mut Window, cx:&mut Context<Self>) {
        if self.saving.get() || file_picker::active(window) {return;}
        let request=match self.request(cx) {Ok(r)=>r,Err(e)=>{self.error=Some(format!("{e:#}"));cx.notify();return;}};
        let base=self.base.clone();
        let library=match self.owner.update_entity(cx,|parent,_|{
            anyhow::ensure!(parent.conversation_navigation_enabled(),i18n::text("study.busy"));
            Ok::<_,anyhow::Error>(parent.library_root.clone())
        }).and_then(|r|r) {
            Ok(path)=>path,Err(e)=>{self.error=Some(format!("{e:#}"));cx.notify();return;}
        };
        self.saving.set(true);
        self.error=None;
        let job=cx.background_executor().spawn(async move {request.create(&base,&library)});
        cx.spawn_in(window,async move|weak,cx|{
            let result=job.await;
            let _=cx.update(|window,app| {
                let _=weak.update(app,|this,cx|{
                    this.saving.set(false);
                    match result {
                        Err(e)=>{this.error=Some(format!("{e:#}"));cx.notify();}
                        Ok(project)=>{
                            // Selection occurs only after the complete, atomic write.
                            let _=this.owner.update_entity(cx,move|parent,cx|{
                                parent.project_ui.open=true;
                                parent.project_ui.reference_page=0;
                                parent.project_ui.history_page=0;
                                parent.project_ui.expanded=None;
                                parent.project_ui.open_task_requested=None;
                                parent.project_ui.selected_tree_task=None;
                                parent.project_ui.graph_project=None;
                                parent.project_ui.group_references_open=false;
                                parent.project_ui.open_coordinator_requested=None;
                                parent.project_ui.error=None;
                                parent.project_ui.upsert(project);
                                cx.notify();
                            });
                            this.close(window,cx);
                        }
                    }
                });
            });
        }).detach();
        cx.notify();
    }
    fn role_row(&self, index:usize, role:StudyAgentRole, cx:&mut Context<Self>) -> Div {
        let candidates=self.profiles.iter().filter(|p|role.allows_profile(p)).cloned().collect::<Vec<_>>();
        let weak=cx.weak_entity(); let empty=i18n::text("study.create.no-assignment");
        let labels=profile_picker_labels(&self.profiles);
        let selected=self.choices[index].as_ref().map(|p|profile_picker_label(&labels,p));
        let no_choices=candidates.is_empty();
        let can_clear=selected.is_some();
        let picker=Button::new(("study-create-profile",index)).small().outline()
            .disabled(!profile_picker_enabled(self.saving.get(),!no_choices,can_clear))
            .label(selected.unwrap_or_else(||if no_choices{i18n::text("study.agent.no-eligible-profiles").into()}else{empty.into()}))
            .dropdown_menu(move |menu,_,_|{
                let clear=weak.clone();
                let mut menu=menu.item(PopupMenuItem::new(empty).on_click(move|_,_,cx|{
                    let _=clear.update(cx,|d,cx|{if !d.saving.get(){d.choices[index]=None;cx.notify();}});
                }));
                for p in &candidates {
                    let target=weak.clone();let p=p.clone();
                    menu=menu.item(PopupMenuItem::new(profile_picker_label(&labels,&p)).on_click(move|_,_,cx|{
                        let _=target.update(cx,|d,cx|{if !d.saving.get(){d.choices[index]=Some(p.clone());cx.notify();}});
                    }));
                }
                menu
            });
        div().w_full().min_w_0().flex().items_center().gap_2()
            .child(div().w(px(93.)).flex_shrink_0().flex().items_center().gap_2()
                .child(ds::icon(super::super::study_agent_roles_ui::role_icon_name(role),ds::MUTED,17.))
                .child(i18n::compact(super::super::study_agent_roles_ui::role_key(role))))
            .child(div().flex_1().min_w_0().overflow_hidden().child(picker))
    }
}
impl Render for CreateDialog {
    fn render(&mut self, window:&mut Window, cx:&mut Context<Self>)->impl IntoElement {
        let busy=self.saving.get(); let ready=!busy && !file_picker::active(window) && !self.name.read(cx).value().trim().is_empty();
        let field=|key:&str|div().w(px(93.)).flex_shrink_0().text_color(rgb(ds::MUTED)).child(i18n::text(key));
        let form=div().id("study-create-body").w_full().flex_1().min_h_0().overflow_y_scroll()
            .flex().flex_col().gap_2().p_3().text_sm()
            .child(div().w_full().flex().items_center().gap_2().child(field("study.name"))
                .child(div().flex_1().min_w_0().child(Input::new(&self.name).disabled(busy))))
            .child(div().w_full().flex().items_center().gap_2().child(field("study.description"))
                .child(div().flex_1().min_w_0().child(Input::new(&self.description).disabled(busy))))
            .child(div().w_full().flex().items_center().gap_2().child(field("study.workspace"))
                .child(div().flex_1().min_w_0().child(Input::new(&self.workspace).disabled(busy)))
                .child(ds::action("study-create-browse","folder-open",i18n::action("agent.browse"),false)
                    .on_click(cx.listener(|this,_,window,cx|this.browse(window,cx)))))
            .children(StudyAgentRole::SELECTABLE.into_iter().enumerate().map(|(i,r)|self.role_row(i,r,cx)))
            .children(self.error.as_ref().map(|e|div().w_full().text_xs().text_color(rgb(ds::DANGER)).child(approval_visible(e))));
        div().size_full().min_w_0().min_h_0().flex().flex_col().bg(rgb(ds::SURFACE))
            .child(form)
            .child(div().w_full().flex_shrink_0().flex().items_center().justify_end().gap_2().px_3().py_2()
                .child(Button::new("study-create-cancel").small().outline().disabled(busy)
                    .label(i18n::compact("study.cancel")).on_click(cx.listener(|this,_,window,cx|this.close(window,cx))))
                .child(Button::new("study-create-apply").small().outline().disabled(!ready)
                    .label(i18n::compact("study.create.apply")).on_click(cx.listener(|this,_,window,cx|this.submit(window,cx)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blank_means_managed_and_an_explicit_path_is_preserved() {
        assert_eq!(workspace_choice("").unwrap(),None);
        assert!(workspace_choice("relative/project").is_err());
        let td=tempfile::tempdir().unwrap();
        let chosen=td.path().join("A study with spaces");
        assert_eq!(workspace_choice(chosen.to_str().unwrap()).unwrap(),Some(chosen));
    }
    #[test]
    fn modal_submission_uses_exact_default_and_custom_workspace_without_a_model() -> Result<()> {
        let td=tempfile::tempdir()?;
        let base=td.path().join("studies");
        let library=td.path().join("library");
        std::fs::create_dir(&library)?;
        for path in [None,Some(td.path().join("owner-workspace"))] {
            let request=CreateRequest{name:"Literature review".into(),description:"Test".into(),workspace:path.clone(),roles:vec![]};
            let p=request.create(&base,&library)?;
            let reopened=StudyProject::open(&p.root,&library)?;
            assert_eq!(reopened.workspace(),path.unwrap_or_else(||p.root.join("workspace")).canonicalize()?);
            assert_eq!(reopened.snapshot()?.name,"Literature review");
            assert!(p.snapshot.agent_bindings.is_empty());
        }
        Ok(())
    }
}
