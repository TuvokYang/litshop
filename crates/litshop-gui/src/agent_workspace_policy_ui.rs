//! Per-conversation policy controls. Preference checkboxes do not create a
//! workspace lease, authorize external paths or opt in to network access.
use super::*;
use gpui_component::{checkbox::Checkbox,Disableable,Sizable};
use litshop_plugins::approval_policy::WorkspaceAccessFlags;

#[derive(Clone,Copy)]
enum Permission { Read, Write, Execute }
impl Permission {
    fn key(self)->&'static str {
        match self { Self::Read=>"agent.permission.read", Self::Write=>"agent.permission.write", Self::Execute=>"agent.permission.execute" }
    }
    fn get(self,flags:&WorkspaceAccessFlags)->bool{
        match self {Self::Read=>flags.read,Self::Write=>flags.write,Self::Execute=>flags.execute}
    }
    fn set(self,flags:&mut WorkspaceAccessFlags,value:bool){
        match self {Self::Read=>flags.read=value,Self::Write=>flags.write=value,Self::Execute=>flags.execute=value}
    }
}

impl AgentWindow {
    pub(super) fn render_workspace_policy(&self,c:&Conversation,editable:bool,cx:&mut Context<Self>)->Div{
        let id=c.id.clone();
        let policy=c.workspace_policy;
        let palette=session_controls::composer_palette(cx);
        let enabled=editable&&c.owner_project.is_some()&&!c.prompt_draft.busy;
        let open=self.workspace_policy_open.as_ref()==Some(&id);
        let weak=cx.weak_entity();let state_weak=weak.clone();let open_id=id.clone();
        let trigger=Button::new("agent-composer-authorization").ghost().small().h(px(26.))
            .child(div().flex().items_center().gap_1().text_xs().text_color(rgb(palette.muted))
                .child(ds::icon("shield",palette.muted,14.))
                .child(i18n::text("agent.permission.auto"))
                .child(ds::icon(if open{"chevron-down"}else{"chevron-up"},palette.muted,14.)));
        div().w_full().min_w_0().flex().items_center().gap_1().child(gpui_component::popover::Popover::new(SharedString::from(format!("agent-policy-{}",id)))
            .trigger(trigger).anchor(gpui::Corner::BottomLeft).appearance(true).overlay_closable(true)
            .open(open).on_open_change(move|next,_,cx|{let _=state_weak.update(cx,|this,cx|{
                if this.active==open_id{this.workspace_policy_open=next.then(||open_id.clone());cx.notify();}
            });})
            .content(move|_,window,pcx|{
                let width=(f32::from(window.viewport_size().width)-280.).clamp(240.,760.);
                weak.update(pcx,|_,owner_cx|Self::workspace_policy_panel(id.clone(),policy,enabled,width,owner_cx))
                    .unwrap_or_else(|_|div())
            }))
    }
    fn workspace_policy_panel(id:String,policy:litshop_plugins::approval_policy::WorkspaceAccessPolicy,enabled:bool,width:f32,cx:&mut Context<Self>)->Div{
        let palette=session_controls::composer_palette(cx);
        div().w(px(width)).min_w_0().flex().flex_col().gap_2().px_2().py_1().text_xs()
            .child(div().flex().items_center().gap_2()
                .child(div().w(px(96.)))
                .children([true,false].into_iter().map(|inside|{
                    let scope_tip:SharedString=i18n::text(if inside{"agent.permission.inside-tip"}else{"agent.permission.outside-tip"}).into();
                    div().id(SharedString::from(format!("agent-policy-scope-{inside}"))).flex_1().min_w_0().text_color(rgb(palette.muted))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(scope_tip.clone()).build(window,cx))
                        .child(i18n::text(if inside{"agent.permission.inside"}else{"agent.permission.outside"}))
                })))
            .children([Permission::Read,Permission::Write,Permission::Execute].into_iter().map(|permission|{
                div().flex().items_center().gap_2().child(div().w(px(96.)).child(i18n::text(permission.key())))
                   .children([true,false].into_iter().map(|inside|{
                       let flags=if inside{policy.inside}else{policy.outside};
                       let id=id.clone();
                       let tip=i18n::text(if !enabled{"agent.permission.locked"}else if !inside{"agent.permission.outside-tip"}
                           else if matches!(permission,Permission::Execute){"agent.permission.execute-tip"}else{"agent.permission.inside-tip"});
                       div().flex_1().min_w_0().child(Checkbox::new(SharedString::from(format!("agent-policy-{inside}-{}",permission.key()))).small()
                           .checked(permission.get(&flags)).disabled(!enabled)
                           .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip).build(window,cx))
                           .on_click(cx.listener(move|this,checked:&bool,_,cx|{
                               let result=(||->Result<()>{
                                   anyhow::ensure!(this.active==id,i18n::text("agent.review-expired"));
                                   this.require_active_project()?;
                                   let c=this.conversations.get_mut(&id).context(i18n::text("agent.review-expired"))?;
                                   anyhow::ensure!(!c.connected&&!c.busy&&c.messages.is_empty()&&c.local_history.is_none()&&!c.catalog_readonly,i18n::text("agent.permission.locked"));
                                   let flags=if inside{&mut c.workspace_policy.inside}else{&mut c.workspace_policy.outside};
                                   permission.set(flags,*checked);
                                   this.clear_review();Ok(())
                               })();
                               this.report(result,cx);
                           })))
                   }))
            }))
    }
}
