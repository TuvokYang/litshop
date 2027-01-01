//! Owner modal for immutable future-session PTC selection. All recipe bytes
//! are inspected through the confined research backend, not arbitrary paths.
use super::*;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use gpui_component::{Sizable,Disableable,button::Button,menu::{DropdownMenu,PopupMenuItem}};
use litshop_research::{study_project::StudyProject,study_ptc::PtcReview,study_ptc_pins as pins};

type Selection=std::collections::BTreeMap<String,String>;
struct PtcDialog {
    owner:DialogOwner<AgentWindow>,
    binding:project_review::ProjectBinding,
    library:PathBuf,
    profiles:Vec<AgentProfile>,
    profile:Option<String>,
    selected:Option<String>,
    rows:Vec<serde_json::Value>,
    current:Selection,
    enable:Option<bool>,
    busy:bool,
    saving:std::rc::Rc<std::cell::Cell<bool>>,
    error:Option<String>,
}
impl PtcDialog {
    fn close(&self,w:&mut Window,cx:&mut Context<Self>){
        let saving=self.saving.clone();
        if !saving.get(){w.defer(cx,move|w,cx|{if !saving.get()&&owned_dialog::prepare_child_close(w,cx){w.remove_window();}});}
    }
    fn refresh(&mut self,window:&mut Window,cx:&mut Context<Self>){
        self.busy=true;self.selected=None;self.enable=None;self.current.clear();self.rows.clear();self.error=None;
        let root=self.binding.root.clone();let expected=self.binding.clone();let library=self.library.clone();let profile=self.profile.clone();
        let task=cx.background_executor().spawn(async move{
            let p=StudyProject::open(&root,&library)?;
            anyhow::ensure!(project_review::ProjectBinding::from_snapshot(p.root(),&p.snapshot()?)==expected,"Study changed");
            let current=if let Some(id)=profile{pins::load(&pins::default_path()?,&p,&id)?}else{Selection::new()};
            Ok::<_,anyhow::Error>((current,PtcReview::discover(&p).map(|r|r.descriptors())))
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=task.await;
            let _=cx.update(|_,app|{let _=weak.update(app,|this,cx|{
                this.busy=false;
                match result{Ok((current,rows))=>{this.current=current;match rows{Ok(rows)=>this.rows=rows,Err(e)=>this.error=Some(e.to_string())}},Err(e)=>this.error=Some(e.to_string())}
                cx.notify();
            });});
        }).detach();cx.notify();
    }
    fn descriptor(&self,name:&str)->Option<&serde_json::Value>{
        self.rows.iter().find(|r|r["name"].as_str()==Some(name))
    }
    fn digest(&self,name:&str)->Option<&str>{self.descriptor(name)?.get("sha256")?.as_str()}
    fn apply(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||!self.owner.is_current(cx){return;}
        let Some(profile)=self.profile.clone() else{return};
        let Some(name)=self.selected.clone() else{return};
        let Some(enable)=self.enable else{return};
        let digest=if enable{let Some(h)=self.digest(&name) else{return};Some(h.to_owned())}else{if !self.current.contains_key(&name){return;}None};
        let expected=self.binding.clone();let library=self.library.clone();
        self.error=None;self.saving.set(true);self.busy=true;cx.notify();
        let task=cx.background_executor().spawn(async move{
            let registry=AgentRegistry::load(&litshop_plugins::agent_profiles::default_registry_path()?)?;
            anyhow::ensure!(registry.profiles.iter().any(|p|p.id==profile&&p.enabled),"Profile unavailable");
            let p=StudyProject::open(&expected.root,&library)?;
            anyhow::ensure!(project_review::ProjectBinding::from_snapshot(p.root(),&p.snapshot()?)==expected,"Study changed");
            pins::set(&pins::default_path()?,&p,&profile,&name,digest.as_deref())
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=task.await;
            let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|{
                this.saving.set(false);this.busy=false;match result{Ok(())=>this.close(window,cx),Err(e)=>{this.error=Some(e.to_string());cx.notify();}}
            });});
        }).detach();
    }
}
impl Render for PtcDialog{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let profile=self.profiles.iter().find(|p|Some(&p.id)==self.profile.as_ref()).map(|p|approval_visible(&p.name));
        let candidates=self.profiles.clone();let weak=cx.weak_entity();
        let picker=Button::new("ptc-profile").small().disabled(self.busy||candidates.is_empty())
            .label(profile.unwrap_or_else(||i18n::text("study.agent.choose-profile").into()))
            .dropdown_menu(move|menu,_,_|{let mut m=menu;for p in candidates.clone(){let weak=weak.clone();m=m.item(PopupMenuItem::new(approval_visible(&p.name)).on_click(move|_,window,cx|{
                let _=weak.update(cx,|this,cx|{if this.busy{return;}this.profile=Some(p.id.clone());this.refresh(window,cx);});
            }));}m});
        let names=self.rows.iter().filter_map(|r|r["name"].as_str().map(str::to_owned)).chain(self.current.keys().cloned()).collect::<BTreeSet<_>>();
        let list=div().id("ptc-list").flex().flex_col().gap_1().w(px(190.)).flex_shrink_0().overflow_y_scroll()
            .children(names.into_iter().enumerate().map(|(i,n)|{
                let active=self.selected.as_ref()==Some(&n);
                let status=if let Some(h)=self.current.get(&n){if self.digest(&n)==Some(h){i18n::compact("agent.settings.on")}else{i18n::compact("ptc.changed")}}else{i18n::compact("agent.settings.off")};
                div().id(("ptc-select",i)).p_2().rounded_md().cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER))).when(active,|d|d.bg(rgb(ds::SELECTED)))
                    .child(div().text_xs().font_family("monospace").child(n.clone())).child(div().text_xs().text_color(rgb(ds::MUTED)).child(status))
                    .on_click(cx.listener(move|this,_,_,cx|{if !this.busy {this.selected=Some(n.clone());this.enable=None;cx.notify();}}))
            }));
        let mut details=div().id("ptc-review").flex_1().min_w_0().overflow_y_scroll().flex().flex_col().gap_2().px_2().border_l_1().border_color(rgb(ds::LINE));
        if let Some(n)=self.selected.as_ref(){
            if let Some(row)=self.descriptor(n){
                details=details.child(div().text_sm().child(approval_visible(row["manifest"]["description"].as_str().unwrap_or(""))))
                    .child(div().text_xs().font_family("monospace").child(row["sha256"].as_str().unwrap_or("").to_owned()));
                let m=&row["manifest"];
                details=details.child(div().text_xs().font_family("monospace").child(format!("input: {}",m["inputs"])));
                for step in m["steps"].as_array().into_iter().flatten(){
                    details=details.child(div().flex().flex_col().gap_1().p_2().border_1().border_color(rgb(ds::LINE)).rounded_md()
                        .child(div().text_sm().font_family("monospace").child(format!("{} → {}",step["call"].as_str().unwrap_or(""),step["bind"].as_str().unwrap_or(""))))
                        .child(div().font_family("monospace").text_xs().child(format!("args: {}",step["args"])))
                        .when(!step["when"].is_null(),|d|d.child(div().font_family("monospace").text_xs().child(format!("when: {}",step["when"])))));
                }
                details=details.child(div().text_xs().font_family("monospace").child(format!("return: {}",m["result"])));
            }else{
                details=details.child(muted(i18n::text("ptc.unavailable")));
            }
            let can_enable=self.digest(n).is_some()&&!self.busy&&self.profile.is_some();
            let can_disable=self.current.contains_key(n)&&!self.busy;
            for (enable,available) in [(true,can_enable),(false,can_disable)]{
                let selected=self.enable==Some(enable);
                details=details.child(Button::new(if enable{"ptc-enable"}else{"ptc-disable"}).small().disabled(!available)
                    .label(format!("{}{}",if selected{"✓ "}else{""},i18n::compact(if enable{"ptc.enable"}else{"ptc.disable"})))
                    .on_click(cx.listener(move|this,_,_,cx|{if available&&!this.busy{this.enable=Some(enable);cx.notify();}})));
            }
        }
        let ready=!self.busy&&self.enable.is_some()&&self.profile.is_some()&&self.selected.is_some();
        div().size_full().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(div().flex().items_center().justify_between().child(picker)
                .child(ds::action("ptc-refresh","refresh",i18n::action("agent.refresh"),false).when(self.busy,|d|d.opacity(0.5)).on_click(cx.listener(|this,_,window,cx|{if !this.busy{this.refresh(window,cx);}}))))
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("ptc.future")))
            .child(div().flex_1().min_h_0().flex().gap_2().child(list).child(details))
            .children(self.error.as_ref().map(|e|div().text_xs().child(approval_visible(e))))
            .child(div().flex().justify_end().gap_2()
                .child(ds::action("ptc-cancel","close",i18n::action("study.cancel"),true).when(self.saving.get(),|d|d.opacity(0.45)).on_click(cx.listener(|this,_,window,cx|this.close(window,cx))))
                .child(ds::action("ptc-apply","check",i18n::action("ptc.apply"),true).when(!ready,|d|d.opacity(0.45))
                    .on_click(cx.listener(move|this,_,window,cx|{if ready{this.apply(window,cx);}}))))
    }
}
impl AgentWindow{
    pub(super) fn open_ptc_tools(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let binding=self.project_ui.current_binding().context(i18n::text("study.stale"))?;
        let library=self.library_root.clone();
        let profiles=AgentRegistry::load(&litshop_plugins::agent_profiles::default_registry_path()?)?.profiles.into_iter()
            .filter(|p|p.enabled&&p.research_access!=ResearchAccess::Off).collect::<Vec<_>>();
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("ptc.title"),640.,440.).min_size(480.,340.),
            move|owner,window,cx|{
                let profile=profiles.first().map(|p|p.id.clone());
                let saving=std::rc::Rc::new(std::cell::Cell::new(false));let veto=saving.clone();
                window.on_window_should_close(cx,move|w,cx|!veto.get()&&owned_dialog::prepare_child_close(w,cx));
                let mut dialog=PtcDialog{owner,binding,library,profiles,profile,selected:None,rows:vec![],current:Selection::new(),enable:None,busy:false,saving,error:None};
                dialog.refresh(window,cx);dialog
            })?;Ok(())
    }
}
