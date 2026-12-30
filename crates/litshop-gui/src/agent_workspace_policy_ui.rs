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
        let enabled=editable&&c.owner_project.is_some()&&!c.prompt_draft.busy;
        div().w_full().min_w_0().flex().items_center().flex_wrap().gap_3().px_2().py_1().rounded_md()
            .bg(rgb(0xF7F7F8)).text_xs()
            .child(div().text_color(rgb(ds::MUTED)).child(i18n::text("agent.permission.auto")))
            .children([true,false].into_iter().map(|inside|{
                let flags=if inside{policy.inside}else{policy.outside};
                let label=if inside{"agent.permission.inside"}else{"agent.permission.outside"};
                let scope_tip:SharedString=i18n::text(if inside{"agent.permission.inside-tip"}else{"agent.permission.outside-tip"}).into();
                div().flex().items_center().gap_2().flex_shrink_0()
                   .child(div().id(SharedString::from(format!("agent-policy-scope-{inside}"))).text_color(rgb(ds::MUTED))
                       .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(scope_tip.clone()).build(window,cx))
                       .child(i18n::text(label)))
                   .children([Permission::Read,Permission::Write,Permission::Execute].into_iter().map(|permission|{
                       let id=id.clone();
                       let tip=i18n::text(if !enabled{"agent.permission.locked"}else if !inside{"agent.permission.outside-tip"}
                           else if matches!(permission,Permission::Execute){"agent.permission.execute-tip"}else{"agent.permission.inside-tip"});
                       Checkbox::new(SharedString::from(format!("agent-policy-{inside}-{}",permission.key()))).small()
                           .label(i18n::compact(permission.key())).checked(permission.get(&flags)).disabled(!enabled)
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
                           }))
                   }))
            }))
    }
}
