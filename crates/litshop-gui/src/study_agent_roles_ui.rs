//! Local owner declarations, separate from provider discovery, launch review
//! and native grants. An explicit saved profile identity is required.
use super::*;
use crate::owned_dialog::{self, DialogOwner, DialogSpec};
use gpui_component::{
    Sizable,Disableable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use litshop_research::study_project::{StudyAgentBinding, StudyAgentRole, StudySnapshot};
use study_project_ui::AgentRoleOp;

pub(super) fn role_key(role: StudyAgentRole) -> &'static str {
    match role {
        StudyAgentRole::Coordinator => "study.agent.coordinator",
        StudyAgentRole::Executor => "study.agent.executor",
        StudyAgentRole::Verifier => "study.agent.verifier",
        StudyAgentRole::Writer => "study.agent.writer",
        StudyAgentRole::Reviewer => "study.agent.reviewer",
        StudyAgentRole::Researcher => "study.agent.researcher",
        StudyAgentRole::Custom => "study.agent.custom",
    }
}
/// Shared neutral, outlined pictograms: presentation only. A glyph never
/// grants a role or changes whether a selected profile can dispatch work.
pub(super) fn profile_role_icon_name(role:litshop_plugins::agent_profiles::AgentRoleKind)->&'static str {
    use litshop_plugins::agent_profiles::AgentRoleKind::*;
    match role {Coordinator=>"agent-coordinator",Executor=>"agent-executor",Verifier=>"agent-verifier",Writer=>"agent-writer",Reviewer=>"agent-reviewer",Translator=>"agent-translator",Assistant=>"agent-assistant",Researcher=>"agent-researcher"}
}
pub(super) fn role_icon_name(role:StudyAgentRole)->&'static str{
    role.profile_role().map(profile_role_icon_name).unwrap_or("agent")
}
/// Prefer the actual current attempt receipt. For a task not yet launched,
/// show only its exact saved nonretired role binding, not a guessed label.
pub(super) fn task_role_icon(
    task:&litshop_research::study_scheduler::StudyTask,
    dashboard:Option<&litshop_research::study_scheduler::StudyDashboard>,
    bindings:&[StudyAgentBinding],
)->Option<&'static str>{
    if let Some(role)=dashboard.and_then(|d|d.timelines.get(&task.id)).and_then(|t|t.last_agent.as_ref())
        .and_then(|a|a.role.as_ref()).map(|r|r.role){
        return Some(role_icon_name(role))
    }
    let assignment=task.assigned_agent.as_ref()?;
    let (id,revision)=assignment.binding.as_ref()?;
    let binding=bindings.iter().find(|b|!b.retired&&&b.id==id&&b.revision==*revision&&b.profile_id==assignment.profile_id)?;
    Some(role_icon_name(binding.role))
}
fn eligible_profiles(registry:&AgentRegistry,role:Option<StudyAgentRole>)->Vec<AgentProfile>{
    registry.profiles.iter().filter(|p|role.is_some_and(|r|r.allows_profile(p))).cloned().collect()
}
fn retained_profile(registry:&AgentRegistry,role:Option<StudyAgentRole>,selected:&AgentProfile)->bool{
    role.is_some_and(|r|r.allows_profile(selected))
        &&registry.profiles.iter().any(|p|p==selected)
}
/// A list-scoped display label, never an authority selector. Manual names
/// can collide (including after sanitization); if they do, prefix each visible
/// name with its stable saved-list ordinal. Distinct prefixes remain unique
/// even for a user-authored name that already resembles an ordinal label.
pub(in crate::agent_ui) fn profile_picker_labels(profiles:&[AgentProfile])->std::collections::BTreeMap<String,String>{
    let names=profiles.iter().map(|p|approval_visible(&p.name)).collect::<Vec<_>>();
    let ambiguous=names.iter().map(|n|n.to_lowercase()).collect::<std::collections::BTreeSet<_>>().len()!=names.len();
    profiles.iter().zip(names).enumerate().map(|(i,(p,name))|
        (p.id.clone(),if ambiguous{format!("{} · {name}",i+1)}else{name})).collect()
}
pub(in crate::agent_ui) fn profile_picker_label(labels:&std::collections::BTreeMap<String,String>,profile:&AgentProfile)->String{
    labels.get(&profile.id).cloned().unwrap_or_else(||approval_visible(&profile.name))
}
pub(in crate::agent_ui) fn profile_picker_enabled(busy:bool,has_candidates:bool,can_clear:bool)->bool{
    !busy&&(has_candidates||can_clear)
}
/// Preserve the existing role alias convention, but disambiguate newly
/// generated aliases without copying a private profile-ID prefix into the
/// persistent/member-facing name. Existing aliases are never rewritten.
fn default_member_name<'a>(profile_name:&str,role_label:&str,existing:impl IntoIterator<Item=&'a str>)->String{
    let mut base=format!("{profile_name} · {role_label}");
    if base.len()>112{let mut end=112;while !base.is_char_boundary(end){end-=1;}base.truncate(end);}
    let names=existing.into_iter().map(str::to_lowercase).collect::<std::collections::BTreeSet<_>>();
    if !names.contains(&base.to_lowercase()){return base;}
    for ordinal in 2..{
        let name=format!("{base} · {ordinal}");
        if !names.contains(&name.to_lowercase()){return name;}
    }
    unreachable!("bounded member aliases")
}
#[derive(Clone)]
struct Draft {
    id: Option<String>,
    name: Entity<InputState>,
    role: Option<StudyAgentRole>,
    purpose:Entity<InputState>,
    preferred:bool,
    profile: Option<AgentProfile>,
}
// A single background reader per dialog. App-local commits trigger immediate
// refresh; periodic bounded reads also cover separate Litshop processes. The
// existing checked mutation still revalidates against the registry on disk.
const REGISTRY_POLL:Duration=Duration::from_secs(4);
struct ProfileRefresh {
    epoch:u64,
    requested:bool,
    ready:bool,
    next:Instant,
    job:Option<(u64,mpsc::Receiver<Result<AgentRegistry>>)>,
    failed:bool,
}
impl ProfileRefresh {
    fn new()->Self{Self{epoch:0,requested:true,ready:false,next:Instant::now(),job:None,failed:false}}
    fn invalidate(&mut self){self.epoch=self.epoch.wrapping_add(1);self.requested=true;self.ready=false;}
    fn accepts(&self,epoch:u64)->bool{self.epoch==epoch}
    fn due(&self,now:Instant)->bool{self.job.is_none()&&(self.requested||now>=self.next)}
}
struct StudyAgentsDialog {
    owner: DialogOwner<AgentWindow>,
    root: PathBuf,
    snapshot: StudySnapshot,
    registry: AgentRegistry,
    refresh: ProfileRefresh,
    draft: Option<Draft>,
    draft_subscription: Option<gpui::Subscription>,
    retire: Option<String>,
    pending: bool,
    error: Option<String>,
}
impl StudyAgentsDialog {
    fn close(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let weak=cx.weak_entity();
        window.defer(cx,move|w,cx|{
            if owned_dialog::prepare_child_close(w,cx){w.remove_window();}
            else{let _=weak.update(cx,|this,cx|{this.error=Some(i18n::text("agent.settings.close-owner-unavailable").into());cx.notify();});}
        });
    }
    fn new(
        owner: DialogOwner<AgentWindow>,
        root: PathBuf,
        snapshot: StudySnapshot,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_global::<ProfileRegistryChanged>(|this,cx|{
            // Invalidate in-flight old generations, but do not replace a
            // draft name/purpose/role or retarget the selected profile.
            this.refresh.invalidate();
            cx.notify();
        }).detach();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(100)).await;
                if weak.update(cx, |this, cx| this.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            owner,
            root,
            snapshot,
            registry:AgentRegistry::default(),
            refresh:ProfileRefresh::new(),
            draft: None,
            draft_subscription: None,
            retire: None,
            pending: false,
            error:None,
        }
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        self.poll_profiles(cx);
        if !self.pending {
            return;
        }
        let Some(owner) = self.owner.weak_entity().upgrade() else {
            return;
        };
        let Some((root, snapshot, busy, error)) = owner.read(cx).project_ui.role_state() else {
            return;
        };
        if root != self.root {
            self.pending = false;
            self.error = Some(i18n::text("study.stale").into());
            cx.notify();
            return;
        }
        if busy {
            return;
        }
        self.pending = false;
        if error.is_none() {
            let _=self.owner.update_entity(cx, |this,cx|{
                this.scheduler_ui.reload_project_roles(&root,&snapshot);cx.notify();
            });
        }
        self.snapshot = snapshot;
        self.error = error;
        if self.error.is_none() {
            self.draft = None;
            self.draft_subscription = None;
            self.retire = None;
        }
        cx.notify();
    }
    fn poll_profiles(&mut self,cx:&mut Context<Self>){
        let result=self.refresh.job.as_ref().and_then(|(epoch,rx)|match rx.try_recv(){
            Ok(result)=>Some((*epoch,result)),
            Err(mpsc::TryRecvError::Empty)=>None,
            Err(mpsc::TryRecvError::Disconnected)=>Some((*epoch,Err(anyhow!("Profile registry reader unavailable")))),
        });
        if let Some((epoch,result))=result{
            self.refresh.job=None;
            if self.refresh.accepts(epoch){
                let was_ready=self.refresh.ready;let was_failed=self.refresh.failed;
                match result{
                    Ok(registry)=>{
                        // Compare exact revisions/content. Do not notify the
                        // window on unchanged background polls.
                        let changed=self.registry.profiles!=registry.profiles||self.registry.default_id!=registry.default_id;
                        self.registry=registry;self.refresh.ready=true;self.refresh.failed=false;
                        if changed||!was_ready||was_failed{cx.notify();}
                    }
                    Err(_)=>{
                        self.registry=AgentRegistry::default();self.refresh.ready=false;self.refresh.failed=true;
                        if was_ready||!was_failed{cx.notify();}
                    }
                }
                self.refresh.next=Instant::now()+REGISTRY_POLL;
            }
        }
        if self.refresh.due(Instant::now()){
            self.refresh.requested=false;
            let epoch=self.refresh.epoch;
            let(tx,rx)=mpsc::sync_channel(1);
            self.refresh.job=Some((epoch,rx));
            cx.background_executor().spawn(async move{
                let result=litshop_plugins::agent_profiles::default_registry_path().and_then(|path|AgentRegistry::load(&path));
                let _=tx.send(result);
            }).detach();
        }
    }
    fn edit(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let old = id.as_ref().and_then(|id| {
            self.snapshot
                .agent_bindings
                .iter()
                .find(|b| &b.id == id && !b.retired)
        });
        let name = old.map(|b| b.name.clone()).unwrap_or_default();
        let role = old.map(|b| b.role);
        let preferred=old.is_some_and(|b|b.preferred);
        let purpose=cx.new(|cx|InputState::new(window,cx).multi_line(true).rows(2).placeholder(i18n::text("study.agent.purpose"))
            .default_value(old.map(|b|b.purpose.clone()).unwrap_or_default()));
        let profile = old
            .and_then(|b| {
                self.registry
                    .profiles
                    .iter()
                    .find(|p| p.id == b.profile_id && b.role.allows_profile(p))
            })
            .cloned();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(i18n::text("study.agent.name"))
                .default_value(name)
        });
        self.draft_subscription = Some(cx.subscribe(&name, |_, _, event, cx| {
            if matches!(event, gpui_component::input::InputEvent::Change) {
                cx.notify();
            }
        }));
        self.draft = Some(Draft {
            id,
            name,
            purpose,preferred,
            role,
            profile,
        });
        self.retire = None;
        self.error = None;
        cx.notify();
    }
    fn submit(&mut self, operation: AgentRoleOp, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let root = self.root.clone();
        let generation = self.snapshot.generation;
        let result = self
            .owner
            .update_entity(cx, move |this, cx| {
                let r = this.project_ui.mutate_agent(
                    this.library_root.clone(),
                    root,
                    generation,
                    operation,
                );
                cx.notify();
                r
            })
            .and_then(|r| r);
        match result {
            Ok(()) => {
                self.pending = true;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
        cx.notify();
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.draft else {
            return;
        };
        let name = d.name.read(cx).value().trim().to_owned();
        let (Some(role), Some(profile)) = (d.role, d.profile.clone()) else {
            return;
        };
        // A saved profile is sufficient. A user-supplied role alias is
        // optional; default to its actual name plus role, never an empty entry.
        let name=if name.is_empty() {
            default_member_name(&profile.name,i18n::compact(role_key(role)),self.snapshot.agent_bindings.iter()
                .filter(|b|!b.retired&&Some(&b.id)!=d.id.as_ref()).map(|b|b.name.as_str()))
        }else{name};
        if !self.refresh.ready||!retained_profile(&self.registry,Some(role),&profile){
            self.error=Some(i18n::text("study.agent.ineligible").into());cx.notify();return;
        }
        let operation = if let Some(id) = d.id.clone() {
            AgentRoleOp::Edit {
                id,
                role,
                name,
                purpose:d.purpose.read(cx).value().to_string(),preferred:d.preferred,
                profile,
            }
        } else {
            AgentRoleOp::Declare {
                role,
                name,
                purpose:d.purpose.read(cx).value().to_string(),preferred:d.preferred,
                profile,
            }
        };
        self.submit(operation, cx);
    }
    // The three operational roles are always discoverable. Selecting a saved
    // profile declares only the missing role; no process, access or run.
    fn pool_header(&self, role:StudyAgentRole, cx:&mut Context<Self>) -> Div {
        let can_add= self.refresh.ready && !self.pending && self.draft.is_none() && self.retire.is_none();
        div().w_full().h(px(30.)).px_1().flex().items_center().gap_2()
            .child(ds::icon(role_icon_name(role),ds::MUTED,22.))
            .child(div().flex_1().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(i18n::text(role_key(role))))
            .child(ds::chat_action(SharedString::from(format!("pool-add-{}",role_key(role))),"add",i18n::action("study.agent.add"),can_add)
                .on_click(cx.listener(move|this,_,window,cx|{
                    if can_add {this.edit(None,window,cx); if let Some(d)=this.draft.as_mut(){d.role=Some(role);}cx.notify();}
                })))
    }
    fn render_draft(&self, d: &Draft, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        let draft_id=d.name.entity_id();
        let expected_role=d.role;
        let role_menu = Button::new("study-role-kind")
            .small()
            .label(
                d.role
                    .map(role_key)
                    .map(i18n::compact)
                    .unwrap_or(i18n::compact("study.agent.role")),
            )
            .dropdown_menu(move |menu, _, _| {
                let mut m = menu;
                for role in StudyAgentRole::SELECTABLE {
                    let w = weak.clone();
                    m = m.item(PopupMenuItem::new(i18n::text(role_key(role))).on_click(
                        move |_, _, cx| {
                            let _ = w.update(cx, |this, cx| {
                                if !this.pending {
                                    if let Some(d) = this.draft.as_mut().filter(|d|d.name.entity_id()==draft_id){
                                        d.role = Some(role);
                                        if d.profile.as_ref().is_some_and(|p|!retained_profile(&this.registry,Some(role),p)){d.profile=None;}
                                    }
                                    cx.notify();
                                }
                            });
                        },
                    ));
                }
                m
            });
        let weak = cx.weak_entity();
        let candidates=if self.refresh.ready{eligible_profiles(&self.registry,d.role)}else{vec![]};
        let have_candidates=!candidates.is_empty();
        let labels=profile_picker_labels(&self.registry.profiles);
        let profile_menu = Button::new("study-role-profile")
            .small()
            .disabled(!have_candidates||self.pending)
            .label(
                d.profile.as_ref().filter(|p|self.refresh.ready&&retained_profile(&self.registry,d.role,p))
                    .map(|p|profile_picker_label(&labels,p))
                    .unwrap_or_else(||i18n::compact(if d.profile.is_some(){"study.agent.profile-stale"}else if expected_role.is_some()&&!have_candidates{"study.agent.no-eligible-profiles"}else{"study.agent.choose-profile"}).into()),
            )
            .dropdown_menu(move |menu, _, _| {
                let mut m=menu;
                for profile in candidates.clone(){
                    let w=weak.clone();
                    m=m.item(PopupMenuItem::new(profile_picker_label(&labels,&profile)).on_click(move|_,_,cx|{
                        let _=w.update(cx,|this,cx|{
                            if this.pending||!this.refresh.ready{return;}
                            if let Some(d)=this.draft.as_mut().filter(|d|d.name.entity_id()==draft_id&&d.role==expected_role){
                                if retained_profile(&this.registry,d.role,&profile){d.profile=Some(profile.clone());}
                            }
                            cx.notify();
                        });
                    }));
                }
                m
            });
        let ready = self.refresh.ready && !self.pending
            && d.profile.as_ref().is_some_and(|p|retained_profile(&self.registry,d.role,p));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(ds::LINE))
            .bg(rgb(ds::SURFACE))
            .child(Input::new(&d.name))
            .child(Input::new(&d.purpose))
            .child(Button::new("study-role-preferred").small().ghost()
                .label(format!("{}{}", if d.preferred{"✓ "}else{""}, i18n::compact("study.agent.preferred")))
                .on_click(cx.listener(move|this,_,_,cx|{
                    if !this.pending { if let Some(d)=this.draft.as_mut().filter(|d|d.name.entity_id()==draft_id){d.preferred=!d.preferred;} cx.notify(); }
                })))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(role_menu)
                    .child(profile_menu),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_1()
                    .child(
                        ds::action(
                            "study-role-cancel",
                            "close",
                            i18n::action("study.cancel"),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.pending {
                                this.draft = None;
                                this.draft_subscription = None;
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        ds::action(
                            "study-role-save",
                            "check",
                            i18n::action("study.agent.save"),
                            true,
                        )
                        .bg(rgb(ds::SELECTED))
                        .when(!ready, |d| d.opacity(0.45))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if ready {
                                this.save(cx);
                            }
                        })),
                    ),
            )
    }
}
impl Render for StudyAgentsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Retiring an existing membership does not depend on the registry.
        // Keep that action available even if the catalog reader fails.
        let editable = !self.pending && self.draft.is_none() && self.retire.is_none();
        let labels=profile_picker_labels(&self.registry.profiles);
        div()
            .size_full()
            .bg(rgb(ds::SURFACE))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon("agent", ds::ACCENT, 22.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(approval_visible(&self.snapshot.name)),
                    )
            )
            .children(
                self.registry
                    .profiles
                    .iter()
                    .all(|p| !p.enabled)
                    .then(|| muted(i18n::text(if self.refresh.failed{"agent.catalog.scan-failed"}else if !self.refresh.ready{"study.busy"}else{"study.agent.no-profiles"}))),
            )
            .children(self.draft.as_ref().map(|d| self.render_draft(d, cx)))
            .children(
                self.retire
                    .as_ref()
                    .and_then(|id| self.snapshot.agent_bindings.iter().find(|b| &b.id == id))
                    .map(|binding| {
                        let id = binding.id.clone();
                        div()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(ds::LINE))
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_sm().child(i18n::format_text(
                                "study.agent.retire-review",
                                &[("name", approval_visible(&binding.name))],
                            )))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_1()
                                    .child(
                                        ds::action(
                                            "study-role-retire-back",
                                            "close",
                                            i18n::action("study.cancel"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                if !this.pending {
                                                    this.retire = None;
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    )
                                    .child(
                                        ds::action(
                                            "study-role-retire-confirm",
                                            "trash",
                                            i18n::action("study.agent.retire"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.submit(
                                                    AgentRoleOp::Retire { id: id.clone() },
                                                    cx,
                                                )
                                            }),
                                        ),
                                    ),
                            )
                    }),
            )
            .child(
                div()
                    .id("study-role-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(StudyAgentRole::SELECTABLE.into_iter().map(|role| {
                        let header=self.pool_header(role,cx);
                        div().flex().flex_col().gap_1().child(header).children(
                        self.snapshot.agent_bindings.iter().enumerate()
                            .filter(|(_,b)|!b.retired && b.role.profile_role()==role.profile_role())
                            .map(|(i, b)| {
                                let profile =
                                    self.registry.profiles.iter().find(|p| p.id == b.profile_id);
                                let id = b.id.clone();
                                let retire = id.clone();
                                let key = if b.retired {
                                    "study.agent.retired"
                                } else {
                                    match profile {
                                        Some(p) if b.role.allows_profile(p) => "study.agent.linked",
                                        Some(p) if p.enabled => "study.agent.ineligible",
                                        Some(_) => "study.agent.disabled",
                                        None => "study.agent.missing",
                                    }
                                };
                                let name = profile
                                    .map(|p| profile_picker_label(&labels,p))
                                    .unwrap_or_else(|| approval_visible(&b.profile_name_hint));
                                div()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(ds::LINE))
                                    .p_2()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(ds::icon(
                                        role_icon_name(b.role),
                                        ds::MUTED,
                                        22.,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .child(if b.preferred {format!("★ {}",approval_visible(&b.name))} else {approval_visible(&b.name)}),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(rgb(ds::MUTED))
                                                    .child(format!(
                                                        "{} · {}",
                                                        i18n::compact(role_key(b.role)),
                                                        name
                                                    )),
                                            ),
                                    )
                                    .children((!b.purpose.is_empty()).then(||div().flex_1().min_w_0().truncate().text_xs().child(approval_visible(&b.purpose))))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(
                                                if !b.retired && profile.is_none_or(|p| !b.role.allows_profile(p))
                                                {
                                                    ds::DANGER
                                                } else {
                                                    ds::MUTED
                                                },
                                            ))
                                            .child(i18n::compact(key)),
                                    )
                                    .children((editable && !b.retired).then(|| {
                                        ds::action(
                                            ("study-role-edit", i),
                                            "compose",
                                            i18n::action("study.edit"),
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.edit(Some(id.clone()), window, cx)
                                            }),
                                        )
                                    }))
                                    .children((editable && !b.retired).then(|| {
                                        ds::action(
                                            ("study-role-retire", i),
                                            "trash",
                                            i18n::action("study.agent.retire"),
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.retire = Some(retire.clone());
                                                cx.notify();
                                            }),
                                        )
                                    }))
                            }))
                    })) ,
            )
            .children(self.error.as_ref().map(|s| {
                div()
                    .text_xs()
                    .text_color(rgb(ds::DANGER))
                    .child(approval_visible(s))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .children(self.pending.then(|| muted(i18n::text("study.busy"))))
                    .child(
                        ds::action(
                            "study-role-close",
                            "close",
                            i18n::action("study.agent.close"),
                            true,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.close(window,cx))),
                    ),
            )
    }
}
impl AgentWindow {
    pub(super) fn open_study_agents(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.project_navigation_blocked() && self.scheduler_ui.can_edit_roles(),
            i18n::text("study.busy")
        );
        let (root, snapshot) = self
            .project_ui
            .current_for_grant()
            .context(i18n::text("study.stale"))?;
        let root = root.to_owned();
        let snapshot = snapshot.clone();
        owned_dialog::open(
            window,
            cx,
            DialogSpec::new(i18n::text("study.agent.title"), 590., 440.).min_size(480., 340.),
            move |owner, window, cx| {
                // WM_CLOSE (X/Alt-F4) must restore the same native owner
                // before its modal HWND is removed, just like the footer.
                window.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
                StudyAgentsDialog::new(owner, root, snapshot, cx)
            },
        )?;
        Ok(())
    }
}


#[cfg(test)]
mod eligibility_tests{
    use super::*;
    #[test]
    fn all_six_role_glyphs_are_distinct_embedded_and_neutral(){
        let glyphs=StudyAgentRole::SELECTABLE.map(role_icon_name);
        assert_eq!(glyphs,["agent-coordinator","agent-executor","agent-verifier","agent-writer","agent-reviewer","agent-researcher"]);
        let mut figures=std::collections::BTreeSet::new();
        for name in glyphs {
            let bytes=gpui::AssetSource::load(&ds::DesignAssets,&format!("lit/icons/{name}.svg")).unwrap().unwrap();
            let svg=std::str::from_utf8(&bytes).unwrap();
            assert!(svg.contains("viewBox=\"0 0 24 24\"")&&svg.contains("stroke=\"currentColor\""));
            assert!(!svg.contains("cx=\"17.2\" cy=\"17.2\" r=\"5.4\""),"role glyph must not use the retired corner badge");
            assert!(figures.insert(svg.to_owned()),"role glyphs must be distinct");
        }
    }
    #[test]
    fn registry_refresh_discards_older_worker_and_retries_automatic_poll(){
        let mut refresh=ProfileRefresh::new();
        assert!(refresh.due(Instant::now()));
        let initial=refresh.epoch;
        let(_tx,rx)=mpsc::sync_channel(1);
        refresh.job=Some((initial,rx));
        refresh.invalidate();
        assert!(!refresh.accepts(initial));
        assert!(!refresh.ready);
        assert!(!refresh.due(Instant::now()),"at most one reader");
        refresh.job=None;
        assert!(refresh.due(Instant::now()),"new generation starts automatically");
        assert!(refresh.accepts(refresh.epoch));
        refresh.requested=false;
        refresh.next=Instant::now()+REGISTRY_POLL;
        assert!(!refresh.due(Instant::now()));
        assert!(refresh.due(refresh.next));
    }
    #[test]
    fn duplicate_picker_labels_are_human_readable_and_exact_selection_stays_private(){
        let dir=tempfile::tempdir().unwrap();
        let first=AgentProfile::new("同名模型".into(),dir.path().join("first")).unwrap();
        let mut second=AgentProfile::new("同名模型".into(),dir.path().join("second")).unwrap();
        let third=AgentProfile::new("1 · 同名模型".into(),dir.path().join("third")).unwrap();
        second.roles.verifier=false;
        let mut registry=AgentRegistry::default();registry.profiles.extend([first.clone(),second.clone(),third.clone()]);
        let labels=profile_picker_labels(&registry.profiles);
        assert_eq!(profile_picker_label(&labels,&first),"1 · 同名模型");
        assert_eq!(profile_picker_label(&labels,&second),"2 · 同名模型");
        assert_eq!(profile_picker_label(&labels,&third),"3 · 1 · 同名模型");
        assert_eq!(labels.values().collect::<std::collections::BTreeSet<_>>().len(),3);
        assert!(labels.values().all(|label|!registry.profiles.iter().any(|p|label.contains(p.id.as_str())||label.contains(&p.id[..8]))));
        assert!(retained_profile(&registry,Some(StudyAgentRole::Executor),&second));
        assert!(!retained_profile(&registry,Some(StudyAgentRole::Verifier),&second));
        assert_eq!(eligible_profiles(&registry,Some(StudyAgentRole::Verifier)),vec![first.clone(),third]);
        let unique=profile_picker_labels(&[first.clone()]);assert_eq!(profile_picker_label(&unique,&first),"同名模型");
        // An unavailable old assignment may be cleared even when no new
        // profile can be selected. No candidate and no assignment is inert.
        assert!(!profile_picker_enabled(false,false,false));
        assert!(profile_picker_enabled(false,false,true));
        assert!(profile_picker_enabled(false,true,false));
        assert!(!profile_picker_enabled(true,true,true));
        // Existing aliases and case differences are respected, with a bounded,
        // human-readable suffix and no generated profile identifier.
        assert_eq!(default_member_name("Same","执行",["same · 执行","Same · 执行 · 2"]),"Same · 执行 · 3");
        let long="研究".repeat(100);
        let base=default_member_name(&long,"执行",[]);let next=default_member_name(&long,"执行",[base.as_str()]);
        assert!(base.len()<=112&&next.len()<=128&&next.ends_with(" · 2"));
    }
    #[test]
    fn role_picker_uses_only_exact_enabled_matching_profiles(){
        let dir=tempfile::tempdir().unwrap();
        let mut coordinator=AgentProfile::new("Coordinator only".into(),dir.path().join("coordinator")).unwrap();
        coordinator.roles.executor=false;coordinator.roles.verifier=false;coordinator.roles.writer=false;coordinator.roles.reviewer=false;
        let mut executor=AgentProfile::new("Executor only".into(),dir.path().join("executor")).unwrap();
        executor.roles.coordinator=false;executor.roles.verifier=false;executor.roles.writer=false;executor.roles.reviewer=false;
        let mut disabled=AgentProfile::new("Disabled".into(),dir.path().join("disabled")).unwrap();
        disabled.enabled=false;
        let reviewer=AgentProfile::new("All roles".into(),dir.path().join("reviewer")).unwrap();
        let mut verifier=AgentProfile::new("Only verifier".into(),dir.path().join("verifier")).unwrap();
        for role in AgentRoles::RESEARCH{verifier.roles.set(role,role==AgentRoleKind::Verifier);}
        let mut writer=AgentProfile::new("Only writer".into(),dir.path().join("writer")).unwrap();
        for role in AgentRoles::RESEARCH{writer.roles.set(role,role==AgentRoleKind::Writer);}
        let mut registry=AgentRegistry::default();registry.profiles.extend([coordinator.clone(),executor.clone(),disabled.clone(),reviewer.clone(),verifier.clone(),writer.clone()]);
        assert!(eligible_profiles(&registry,None).is_empty());
        assert_eq!(eligible_profiles(&registry,Some(StudyAgentRole::Coordinator)),vec![coordinator.clone(),reviewer.clone()]);
        assert_eq!(eligible_profiles(&registry,Some(StudyAgentRole::Executor)),vec![executor.clone(),reviewer.clone()]);
        assert_eq!(eligible_profiles(&registry,Some(StudyAgentRole::Reviewer)),vec![reviewer.clone()]);
        assert_eq!(eligible_profiles(&registry,Some(StudyAgentRole::Verifier)),vec![reviewer.clone(),verifier]);
        assert_eq!(eligible_profiles(&registry,Some(StudyAgentRole::Writer)),vec![reviewer.clone(),writer]);
        assert!(eligible_profiles(&registry,Some(StudyAgentRole::Custom)).is_empty());
        assert!(!retained_profile(&registry,Some(StudyAgentRole::Executor),&coordinator));
        assert!(retained_profile(&registry,Some(StudyAgentRole::Coordinator),&coordinator));
        registry.profiles[0].roles.coordinator=false;registry.profiles[0].revision+=1;
        assert!(!retained_profile(&registry,Some(StudyAgentRole::Coordinator),&coordinator));
    }
}

#[path="study_board_role_dialog.rs"] mod board_role_dialog;
