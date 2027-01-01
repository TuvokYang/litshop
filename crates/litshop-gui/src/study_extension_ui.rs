//! Native, owned resource review. Opening a draft never edits active prompts.
use super::*;
use crate::owned_dialog::{self,DialogSpec};
use gpui_component::{Sizable,Disableable,button::Button,menu::{DropdownMenu,PopupMenuItem}};
use litshop_research::{study_extensions::{Catalog,Policy,Scope,discover},study_workspace::WorkspaceRights};
use uuid::Uuid;

struct Rows { catalog:Catalog, selected:Vec<bool> }
struct ExtensionDialog {
    binding:project_review::ProjectBinding,library:PathBuf,scopes:Vec<(Scope,String)>,which:usize,
    view:Option<Rows>,draft:Vec<bool>,item:Option<usize>,busy:bool,failed:bool,saving:std::rc::Rc<std::cell::Cell<bool>>,
}
fn load_rows(binding:&project_review::ProjectBinding,library:&Path,scope:Scope,
    edits: &[(Scope,String,String,bool,bool)])->Result<Rows>{
    let p=StudyProject::open(&binding.root,library)?;
    let snapshot=p.snapshot()?;
    anyhow::ensure!(snapshot.id==binding.id&&snapshot.generation==binding.generation,"study changed");
    let lease=p.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
    let catalog=discover(&lease)?;
    let mut policy=Policy::device()?;
    if !edits.is_empty(){policy.apply_for_project(&p,&snapshot,&catalog,edits)?;}
    let selected=catalog.entries.iter().map(|r|policy.selected(r,scope)).collect::<Result<Vec<_>>>()?;
    Ok(Rows{catalog,selected})
}
impl ExtensionDialog{
    fn close(&self,w:&mut Window,cx:&mut Context<Self>){
        let saving=self.saving.clone();
        if !saving.get(){w.defer(cx,move|w,cx|{if !saving.get()&&owned_dialog::prepare_child_close(w,cx){w.remove_window();}});}
    }
    fn load(&mut self,cx:&mut Context<Self>){
        self.busy=true;self.failed=false;self.view=None;self.item=None;self.draft.clear();
        let binding=self.binding.clone();let library=self.library.clone();let scope=self.scopes[self.which].0;
        let job=cx.background_executor().spawn(async move{load_rows(&binding,&library,scope,&[])});
        cx.spawn(async move|weak,cx|{
            let result=job.await;
            let _=weak.update(cx,|this,cx|{
                this.busy=false;
                match result{
                    Ok(view)=>{this.draft=view.selected.clone();this.item=view.catalog.entries.iter().position(|r|scope!=Scope::Global||r.source.is_none());this.view=Some(view);}
                    Err(_)=>this.failed=true,
                }
                cx.notify();
            });
        }).detach();
    }
    fn dirty(&self)->bool{self.view.as_ref().is_some_and(|r|r.selected!=self.draft)}
    fn apply(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy{return}
        if !self.dirty(){self.close(window,cx);return}
        let Some(view)=&self.view else{return};let scope=self.scopes[self.which].0;
        let edits=view.catalog.entries.iter().enumerate().filter_map(|(i,r)|{
            (self.draft[i]!=view.selected[i]).then(||(scope,r.id.clone(),r.digest.clone(),view.selected[i],self.draft[i]))
        }).collect::<Vec<_>>();
        self.saving.set(true);self.busy=true;self.failed=false;
        let binding=self.binding.clone();let library=self.library.clone();
        let job=cx.background_executor().spawn(async move{load_rows(&binding,&library,scope,&edits)});
        cx.spawn_in(window,async move|weak,cx|{
            let result=job.await;
            let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|{
                this.saving.set(false);this.busy=false;if result.is_ok(){this.close(window,cx)}else{this.failed=true;cx.notify()}
            });});
        }).detach();cx.notify();
    }
}
impl Render for ExtensionDialog {
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let scope=self.scopes[self.which].0;let scopes=self.scopes.clone();
        let weak=cx.weak_entity();
        let selector=Button::new("study-ext-scope").small().label(self.scopes[self.which].1.clone()).disabled(self.busy||self.dirty())
            .dropdown_menu(move|mut menu,_,_|{
                for (i,(_,title)) in scopes.iter().enumerate(){let w=weak.clone();menu=menu.item(PopupMenuItem::new(title.clone()).on_click(move|_,_,cx|{
                    let _=w.update(cx,|this,cx|{if !this.busy&&!this.dirty(){this.which=i;this.load(cx);cx.notify();}});
                }));}menu
            });
        let mut list=div().id("study-ext-list").w(px(200.)).min_h_0().overflow_y_scroll().flex().flex_col();
        let mut content=div().id("study-ext-content").flex_1().min_w_0().min_h_0().overflow_y_scroll().px_2().text_sm();
        if let Some(view)=&self.view{
            for (i,row) in view.catalog.entries.iter().enumerate(){
                if scope==Scope::Global&&row.source.is_some(){continue}
                let active=self.item==Some(i);
                list=list.child(div().id(("study-ext-row",i)).px_2().py_1().rounded_sm().cursor_pointer()
                    .when(active,|d|d.bg(rgb(ds::SELECTED))).hover(|s|s.bg(rgb(ds::LINE)))
                    .child(div().text_sm().child(row.title.clone()))
                    .on_click(cx.listener(move|this,_,_,cx|{if !this.busy{this.item=Some(i);cx.notify();}})));
            }
            if let Some((i,r))=self.item.and_then(|i|view.catalog.entries.get(i).map(|r|(i,r))){
                let on=self.draft[i];let busy=self.busy;
                content=content.child(div().flex().items_center().justify_between().gap_1()
                    .child(div().min_w_0().truncate().text_xs().child(r.source.clone().unwrap_or_else(||i18n::text("study.extensions.builtin").into())))
                    .child(Button::new("study-ext-enabled").small().label(i18n::compact(if on{"agent.settings.on"}else{"agent.settings.off"})).disabled(busy)
                        .on_click(cx.listener(move|this,_,_,cx|{if !this.busy{this.draft[i]=!this.draft[i];cx.notify();}}))))
                    .child(div().pt_2().child(r.content().to_owned()));
            }
        }
        div().size_full().p_3().gap_2().bg(rgb(ds::SURFACE)).flex().flex_col()
            .child(div().flex().items_center().gap_2().child(selector).when(self.failed,|d|d.child(muted(i18n::text("study.extensions.retry")))))
            .child(div().flex_1().min_h_0().w_full().flex().gap_2().child(list).child(content))
            .child(div().flex().justify_end().gap_2()
                .child(Button::new("study-ext-cancel").small().label(i18n::compact("study.cancel")).disabled(self.saving.get())
                    .on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .child(Button::new("study-ext-apply").small().label(i18n::compact("study.extensions.apply")).disabled(self.busy||self.view.is_none())
                    .on_click(cx.listener(|this,_,w,cx|this.apply(w,cx)))))
    }
}
impl AgentWindow{
    pub(super) fn open_study_extensions(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let project=self.project_ui.current.as_ref().context("select a study")?;
        let binding=project_review::ProjectBinding::from_snapshot(&project.root,&project.snapshot);
        let id=Uuid::parse_str(&binding.id)?;
        let mut scopes=vec![(Scope::Global,i18n::text("study.extensions.global").to_owned()),
            (Scope::Workspace(id),i18n::text("study.extensions.workspace").to_owned())];
        if let Some(d)=&project.dashboard{
            for task in &d.schedule.tasks{
                scopes.push((Scope::Task(id,Uuid::parse_str(&task.id)?),format!("{}: {}",i18n::text("study.extensions.task"),approval_visible(&task.title))));
            }
        }
        let library=self.library_root.clone();
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("study.extensions"),620.,400.),move|_,window,cx|{
            let saving=std::rc::Rc::new(std::cell::Cell::new(false));let veto=saving.clone();
            window.on_window_should_close(cx,move|w,cx|!veto.get()&&owned_dialog::prepare_child_close(w,cx));
            let mut dialog=ExtensionDialog{binding,library,scopes,which:1,view:None,draft:vec![],item:None,busy:false,failed:false,saving};
            dialog.load(cx);dialog
        }).map(|_|())
    }
}
