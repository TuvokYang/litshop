//! A project board opens this owned editor without switching the active ACP
//! conversation or requiring a running actor to be stopped.
use super::*;
use litshop_research::study_project::{StudyProject,StudyRoleRouting};

struct RouteState{
    project:StudyProject,snapshot:StudySnapshot,routes:StudyRoleRouting,
    registry:AgentRegistry,path:PathBuf,
    // Only changed rows are written. Missing profiles are never replaced on open.
    changes:Vec<(StudyAgentRole,Option<AgentProfile>)>,
}
struct BoardRoles{
    owner:DialogOwner<AgentWindow>,state:Option<RouteState>,busy:bool,error:Option<String>,
    saving:std::rc::Rc<std::cell::Cell<bool>>,
}
impl BoardRoles{
    fn load(owner:DialogOwner<AgentWindow>,root:PathBuf,id:String,library:PathBuf,window:&mut Window,cx:&mut Context<Self>)->Self{
        let saving=std::rc::Rc::new(std::cell::Cell::new(false));let veto=saving.clone();
        window.on_window_should_close(cx,move|w,cx|!veto.get()&&owned_dialog::prepare_child_close(w,cx));
        let load=cx.background_executor().spawn(async move{
            let project=StudyProject::open(&root,&library)?;let snapshot=project.snapshot()?;
            anyhow::ensure!(snapshot.id==id,i18n::text("study.stale"));
            let routes=project.role_routing()?;
            let path=litshop_plugins::agent_profiles::default_registry_path()?;
            let registry=AgentRegistry::load(&path)?;
            Ok::<_,anyhow::Error>(RouteState{project,snapshot,routes,registry,path,changes:vec![]})
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=load.await;
            let _=cx.update(|_,app|{let _=weak.update(app,|this,cx|{
                this.busy=false;match result{Ok(s)=>this.state=Some(s),Err(e)=>this.error=Some(format!("{e:#}"))};cx.notify();
            });});
        }).detach();
        Self{owner,state:None,busy:true,error:None,saving}
    }
    fn close(&self,w:&mut Window,cx:&mut Context<Self>){
        let saving=self.saving.clone();
        if !saving.get(){w.defer(cx,move|w,cx|{if !saving.get()&&owned_dialog::prepare_child_close(w,cx){w.remove_window();}});}
    }
    fn choose(&mut self,role:StudyAgentRole,p:Option<AgentProfile>,cx:&mut Context<Self>){
        if self.busy{return}let Some(s)=self.state.as_mut() else{return};
        if p.as_ref().is_some_and(|p|!retained_profile(&s.registry,Some(role),p)){return}
        s.changes.retain(|(r,_)|*r!=role);s.changes.push((role,p));cx.notify();
    }
    fn apply(&mut self,w:&mut Window,cx:&mut Context<Self>){
        if self.busy||!self.owner.is_current(cx){return}
        let Some(s)=self.state.as_ref()else{return};
        if s.changes.is_empty(){self.close(w,cx);return}
        let (project,snapshot,rev,changes,path)=(s.project.clone(),s.snapshot.clone(),s.routes.revision,s.changes.clone(),s.path.clone());
        self.saving.set(true);self.busy=true;self.error=None;cx.notify();
        let write=cx.background_executor().spawn(async move{
            project.save_role_routing(&snapshot,rev,&changes,&path).map(|r| (project.root().to_owned(),r.bindings(&snapshot)))
        });
        cx.spawn_in(w,async move|weak,cx|{
            let result=write.await;let _=cx.update(|w,app|{let _=weak.update(app,|this,cx|{
                this.saving.set(false);this.busy=false;match result{
                    Ok((root,bindings))=>{let _=this.owner.update_entity(cx,|parent,cx|{parent.scheduler_ui.routing_changed(&root,bindings);cx.notify();});this.close(w,cx);},
                    Err(e)=>{this.error=Some(format!("{e:#}"));cx.notify();}
                }
            });});
        }).detach()
    }
}
impl Render for BoardRoles{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let busy=self.busy;
        let mut layout=div().size_full().p_3().min_h_0().flex().flex_col().gap_2().bg(rgb(ds::SURFACE));
        if let Some(s)=&self.state{
            let labels=profile_picker_labels(&s.registry.profiles);
            let mut rows=div().id("role-route-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1();
            for (index,role) in StudyAgentRole::SELECTABLE.into_iter().enumerate(){
                let original=s.routes.selected(&s.snapshot,role);
                let candidates=eligible_profiles(&s.registry,Some(role));
                let has_candidates=!candidates.is_empty();
                let draft=s.changes.iter().find(|(r,_)|*r==role);
                // A persisted stale route may resolve to no visible binding at all.
                // Keep the existing manual/unassign action usable even when
                // every saved profile is missing or ineligible.
                let label=if let Some((_,draft))=draft{draft.as_ref().map(|p|profile_picker_label(&labels,p))}
                    else{original.map(|b|match s.registry.profiles.iter().find(|p|p.id==b.profile_id){
                        Some(p) if role.allows_profile(p)=>profile_picker_label(&labels,p),
                        Some(p)=>format!("{} ({})",profile_picker_label(&labels,p),i18n::compact("agent.live.unavailable")),
                        None=>format!("{} ({})",approval_visible(&b.profile_name_hint),i18n::compact("agent.live.unavailable"))
                    })}.unwrap_or_else(||i18n::compact(if has_candidates{"study.agent.routing.manual"}else{"study.agent.no-eligible-profiles"}).to_owned());
                let weak=cx.weak_entity();let labels=labels.clone();
                let btn=Button::new(("board-role-pick",index)).label(label).small().disabled(!profile_picker_enabled(busy,has_candidates,true)).dropdown_menu(move|menu,_,_|{
                    let clear=weak.clone();let mut menu=menu.item(PopupMenuItem::new(i18n::compact("study.agent.routing.manual")).on_click(move|_,_,cx|{let _=clear.update(cx,|this,cx|this.choose(role,None,cx));}));
                    for p in candidates.clone(){let w=weak.clone();menu=menu.item(PopupMenuItem::new(profile_picker_label(&labels,&p)).on_click(move|_,_,cx|{
                        let _=w.update(cx,|this,cx|this.choose(role,Some(p.clone()),cx));
                    }));}menu
                });
                rows=rows.child(div().h(px(34.)).flex_shrink_0().flex().items_center().gap_2().child(ds::icon(role_icon_name(role),ds::MUTED,19.))
                    .child(div().text_sm().flex_1().child(i18n::text(role_key(role)))).child(btn));
            }
            layout=layout.child(rows);
        }else{layout=layout.child(div().flex_1().children(busy.then(||muted(i18n::text("study.busy")))));}
        layout.children(self.error.as_ref().map(|e|div().text_xs().text_color(rgb(ds::DANGER)).child(approval_visible(e))))
            .child(div().flex().justify_end().gap_2()
                .child(Button::new("board-roles-cancel").small().label(i18n::compact("study.cancel")).disabled(self.saving.get()).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .child(Button::new("board-roles-apply").small().label(i18n::compact("mcp.review.apply")).disabled(busy||self.state.is_none()).on_click(cx.listener(|this,_,w,cx|this.apply(w,cx)))))
    }
}
impl AgentWindow{
    pub(in crate::agent_ui) fn open_board_role_routing(&mut self,root:&std::path::Path,id:&str,w:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!self.project_navigation_blocked()&&!self.project_ui.busy(),i18n::text("study.busy"));
        let (root,id,library)=(root.to_owned(),id.to_owned(),self.library_root.clone());
        owned_dialog::open(w,cx,DialogSpec::new(i18n::text("study.agent.routing"),445.,308.).min_size(360.,268.).icon("settings"),
            move|owner,w,cx|BoardRoles::load(owner,root,id,library,w,cx))?;
        Ok(())
    }
}
