//! Device-wide built-in extension controls. The same owner-side Policy store
//! used by the existing project extension dialog is authoritative. Editing a
//! draft here neither loads a capability nor refreshes an active session.
use super::*;
use gpui_component::Disableable;
use litshop_research::study_extensions::{Catalog,Policy,Scope,global_catalog};

struct Rows{catalog:Catalog,selected:Vec<bool>}
fn load_rows(edits:&[(Scope,String,String,bool,bool)])->Result<Rows>{
    let catalog=global_catalog();
    let mut policy=Policy::device()?;
    if !edits.is_empty(){policy.apply(&catalog,edits)?;}
    let selected=catalog.entries.iter().map(|r|policy.selected(r,Scope::Global)).collect::<Result<Vec<_>>>()?;
    Ok(Rows{catalog,selected})
}
#[derive(Default)]
pub(super) struct GlobalExtensions{
    rows:Option<Rows>,draft:Vec<bool>,expanded:Option<usize>,busy:bool,failed:bool,saving:bool,
}
impl GlobalExtensions{
    pub(super) fn dirty(&self)->bool{self.rows.as_ref().is_some_and(|r|r.selected!=self.draft)}
    pub(super) fn busy(&self)->bool{self.busy}
    pub(super) fn saving(&self)->bool{self.saving}
    pub(super) fn clear(&mut self){*self=Self::default();}
}
impl AgentWindow{
    pub(super) fn load_global_extensions(&mut self,cx:&mut Context<Self>){
        self.run_global_extensions(vec![],false,cx);
    }
    fn run_global_extensions(&mut self,edits:Vec<(Scope,String,String,bool,bool)>,saving:bool,cx:&mut Context<Self>){
        if self.global_extensions.busy||self.settings_category.module().is_none(){return;}
        let category=self.settings_category;
        self.global_extensions.busy=true;self.global_extensions.saving=saving;self.global_extensions.failed=false;
        let job=cx.background_executor().spawn(async move{load_rows(&edits)});
        cx.spawn(async move|weak,cx|{
            let result=job.await;
            let _=weak.update(cx,|this,cx|{
                if this.settings_category!=category{return;}
                let state=&mut this.global_extensions;state.busy=false;state.saving=false;
                match result{
                    Ok(rows)=>{state.draft=rows.selected.clone();state.rows=Some(rows);state.failed=false;}
                    Err(_)=>state.failed=true,
                }
                cx.notify();
            });
        }).detach();cx.notify();
    }
    fn apply_global_extensions(&mut self,cx:&mut Context<Self>){
        if self.global_extensions.busy{return;}
        let Some(rows)=&self.global_extensions.rows else{return};
        let Some(module)=self.settings_category.module()else{return};
        let edits=rows.catalog.entries.iter().enumerate().filter_map(|(i,r)|{
            let old=rows.selected[i];let new=self.global_extensions.draft[i];
            (r.module==module&&old!=new).then(||(Scope::Global,r.id.clone(),r.digest.clone(),old,new))
        }).collect::<Vec<_>>();
        if !edits.is_empty(){self.run_global_extensions(edits,true,cx)}
    }
    pub(super) fn render_global_extensions(&self,cx:&mut Context<Self>)->Div{
        let state=&self.global_extensions;let module=self.settings_category.module();
        let mut rows=div().id("agent-global-extension-rows").flex_1().min_h_0().min_w_0().overflow_y_scroll().px_3().py_2().flex().flex_col().gap_2();
        if let Some(view)=&state.rows{
            for(i,r) in view.catalog.entries.iter().enumerate().filter(|(_,r)|Some(r.module)==module){
                let expanded=state.expanded==Some(i);let enabled=state.draft[i];
                rows=rows.child(div().flex().flex_col().min_w_0().flex_shrink_0().border_1().border_color(rgb(ds::LINE)).rounded_md()
                    .child(div().px_3().py_2().flex().items_center().gap_2()
                        .child(div().id(("agent-global-extension-name",i)).min_w_0().flex_1().flex().items_center().gap_2().cursor_pointer().tab_index(0)
                            .child(ds::icon(if expanded{"chevron-down"}else{"chevron-right"},ds::MUTED,14.))
                            .child(div().min_w_0().text_sm().child(r.title.clone()))
                            .on_click(cx.listener(move|this,_,_,cx|{let state=&mut this.global_extensions;state.expanded=if state.expanded==Some(i){None}else{Some(i)};cx.notify();})))
                        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::compact("study.extensions.builtin")))
                        .child(ds::neutral_checkbox(("agent-global-extension-switch",i),enabled,!state.busy,i18n::text("agent.settings.enabled").into(),cx)
                            .on_click(cx.listener(move|this,_,_,cx|{let state=&mut this.global_extensions;if !state.busy{if let Some(v)=state.draft.get_mut(i){*v=!*v;cx.notify();}}}))))
                    .children(expanded.then(||div().min_w_0().px_3().py_2().border_t_1().border_color(rgb(ds::LINE)).text_sm().child(r.content().to_owned()))));
            }
        }
        div().size_full().min_w_0().min_h_0().flex().flex_col()
            .child(div().flex().items_center().gap_2().px_3().py_2().child(div().flex_1().text_sm().child(i18n::text("study.extensions.global")))
                .children(state.busy.then(||muted(i18n::text("agent.catalog.scanning")))))
            .children(state.failed.then(||div().px_3().flex().items_center().gap_2().child(div().flex_1().text_sm().text_color(rgb(ds::DANGER)).child(i18n::text("study.extensions.retry")))
                .child(Button::new("agent-global-extension-reload").small().label(i18n::compact("agent.catalog.retry")).on_click(cx.listener(|this,_,_,cx|{if this.confirm_discard_settings(cx){this.load_global_extensions(cx);}})))) )
            .child(rows)
            .child(div().flex().flex_shrink_0().justify_end().gap_2().px_3().py_2().border_t_1().border_color(rgb(ds::LINE))
                .child(Button::new("agent-global-extension-cancel").small().ghost().label(i18n::compact("agent.cancel")).disabled(state.busy||!state.dirty())
                    .on_click(cx.listener(|this,_,_,cx|{let state=&mut this.global_extensions;if !state.busy{if let Some(rows)=&state.rows{state.draft=rows.selected.clone();state.failed=false;cx.notify();}}})))
                .child(Button::new("agent-global-extension-apply").small().label(i18n::compact("study.extensions.apply")).disabled(state.busy||!state.dirty())
                    .on_click(cx.listener(|this,_,_,cx|this.apply_global_extensions(cx)))))
    }
    pub(super) fn render_mcp_category(&self,cx:&mut Context<Self>)->Div{
        let connected=self.outbound_mcp_manager.connections().len();
        let mut body=div().id("agent-mcp-settings-body").flex_1().min_h_0().min_w_0().overflow_y_scroll().p_3().flex().flex_col().gap_3()
            .child(div().flex().items_center().gap_2().border_1().border_color(rgb(ds::LINE)).rounded_md().p_3()
                .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                    .child(div().text_sm().child(i18n::text("outmcp.connections")))
                    .child(muted(format!("{}",connected))))
                .child(ds::action("agent-settings-outbound-mcp","plug",i18n::action("outmcp.connections"),false).on_click(cx.listener(|this,_,window,cx|{
                    let r=crate::mcp_manager_ui::open_for(window,cx);this.report(r,cx);
                }))));
        // Use the actual Workbench controls and existing authorization state,
        // not a new service instance or a replicated list of grants.
        let owner_view=self.settings_owner.as_ref().and_then(|owner|owner.update(cx,|wb,wcx|{
            (wb.root==self.library_root).then(||wb.render_agent_mcp_settings(wcx))
        }).ok().flatten());
        let unavailable=owner_view.is_none();
        body=body.child(div().flex().flex_col().gap_2().min_w_0()
            .child(div().text_sm().child(i18n::text("text.mcp-authorization")))
            .children(owner_view)
            .children(unavailable.then(||muted(i18n::text("agent.settings.mcp-owner-unavailable")))));
        div().size_full().min_w_0().min_h_0().flex().flex_col().child(body)
    }
}
