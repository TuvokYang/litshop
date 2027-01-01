//! Shared owned Rules editor. Scope is fixed by the actual selected owner,
//! never a typed UUID/path. The initial read owns the one-use CAS witness.
use super::*;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use litshop_research::{owner_rule_policy::{OwnerRuleEditReview,OwnerRuleEditReceipt},study_runner::NativeOwnerRuleReview};

const MAX_RULES:usize=8;
const MAX_RULE_BYTES:usize=1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum RuleScope{Global,Research,Task}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct RuleTaskTarget{pub(super) id:String,pub(super) revision:u64,pub(super) title:String,pub(super) main:bool}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct RuleProjectTarget{pub(super) binding:project_review::ProjectBinding,pub(super) task:Option<RuleTaskTarget>}
impl RuleProjectTarget{
    pub(super) fn scope(&self)->RuleScope{if self.task.is_some(){RuleScope::Task}else{RuleScope::Research}}
}
#[derive(Clone,Debug,PartialEq,Eq)]
enum Target{Global,Project(RuleProjectTarget)}
impl Target{
    fn caption(&self)->String{match self{
        Self::Global=>i18n::text("agent.rules.global").into(),
        Self::Project(p)=>match &p.task{
            None=>format!("{} · {}",i18n::text("agent.rules.research"),approval_visible(&p.binding.name)),
            Some(t)=>format!("{} · {} · {}",i18n::text("agent.rules.task"),approval_visible(&p.binding.name),approval_visible(&t.title)),
        }
    }}
}
enum HeldReview{Global(OwnerRuleEditReview),Project(NativeOwnerRuleReview)}
impl HeldReview{
    fn prior(&self)->&[String]{match self{Self::Global(r)=>r.current_rules(),Self::Project(r)=>r.current_rules()}}
    fn proposal(&self)->&[String]{match self{Self::Global(r)=>r.proposed_rules(),Self::Project(r)=>r.proposed_rules()}}
    fn revision(&self)->u64{match self{Self::Global(r)=>r.expected_revision(),Self::Project(r)=>r.expected_revision()}}
}
fn valid_draft(rows:&[String])->bool{
    rows.len()<=MAX_RULES&&rows.iter().all(|v|!v.trim().is_empty()&&v.len()<=MAX_RULE_BYTES&&!v.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')))
}
fn visible_rows(rows:&[String])->Vec<String>{rows.iter().enumerate().map(|(i,row)|format!("{}. {}",i+1,approval_visible(row))).collect()}
fn new_input(text:String,w:&mut Window,cx:&mut Context<RulesDialog>)->Entity<InputState>{
    let input=cx.new(|cx|InputState::new(w,cx).auto_grow(2,5).placeholder(i18n::text("agent.rules.rule")));
    input.update(cx,|s,cx|s.set_value(text,w,cx));cx.observe(&input,|_,_,cx|cx.notify()).detach();input
}
struct RulesDialog{
    owner:DialogOwner<AgentWindow>,registry:PathBuf,target:Target,review:Option<HeldReview>,
    inputs:Vec<Entity<InputState>>,reviewing:bool,settled:bool,error:Option<&'static str>,
}
impl RulesDialog{
    fn close(&mut self,w:&mut Window,cx:&mut Context<Self>){
        self.review.take();let weak=cx.weak_entity();w.defer(cx,move|w,cx|{
            if owned_dialog::prepare_child_close(w,cx){w.remove_window();}else{let _=weak.update(cx,|d,cx|{d.error=Some(i18n::text("agent.settings.close-owner-unavailable"));cx.notify();});}
        });
    }
    fn draft(&self,cx:&App)->Vec<String>{self.inputs.iter().map(|e|e.read(cx).value().to_string()).collect()}
    fn review(&mut self,cx:&mut Context<Self>){
        if self.reviewing||self.settled{return}
        let rows=self.draft(cx);if !valid_draft(&rows){self.error=Some(i18n::text("agent.rules.invalid"));cx.notify();return}
        let Some(mut held)=self.review.take()else{return};let target=self.target.clone();let registry=self.registry.clone();
        let result=self.owner.update_entity(cx,|owner,cx|->Result<()>{
            owner.check_owner_rules_target(&target,&registry)?;
            match &mut held{
                HeldReview::Global(r)=>r.set_proposed_rules(rows,&execution_secret_ui::shared_result_guard(cx)),
                HeldReview::Project(r)=>owner.scheduler_ui.set_scoped_owner_rules_draft(&registry,r,rows),
            }
        }).and_then(|r|r);
        self.review=Some(held);
        match result{Ok(())=>{self.reviewing=true;self.error=None;},Err(_)=>self.error=Some(i18n::text("agent.rules.review-failed"))}cx.notify();
    }
    fn apply(&mut self,w:&mut Window,cx:&mut Context<Self>){
        if !self.reviewing||self.settled{return}
        let Some(held)=self.review.take()else{return};let target=self.target.clone();let registry=self.registry.clone();
        self.settled=true; // one-use even on failure; never resubmit a spent CAS
        let result=self.owner.update_entity(cx,move|owner,cx|->Result<OwnerRuleEditReceipt>{
            owner.check_owner_rules_target(&target,&registry)?;
            let receipt=match held{
                HeldReview::Global(r)=>r.approve_global(true,&execution_secret_ui::shared_result_guard(cx))?,
                HeldReview::Project(r)=>owner.scheduler_ui.apply_scoped_owner_rules(&registry,r)?,
            };
            // Save did NOT reassemble a prompt, restart an actor, reload a
            // profile or alter existing launch reviews. Any later UI notice
            // failure is not a failed database commit.
            owner.owner_rules_saved(receipt,cx);Ok(receipt)
        }).and_then(|r|r);
        match result{Ok(_)=>self.close(w,cx),Err(_)=>{self.error=Some(i18n::text("agent.rules.apply-uncertain"));cx.notify();}}
    }
}
impl Render for RulesDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let editing=!self.reviewing&&!self.settled;let can_review=editing&&valid_draft(&self.draft(cx));
        let before=self.review.as_ref().map(|r|visible_rows(r.prior())).unwrap_or_default();
        let after=self.review.as_ref().map(|r|visible_rows(r.proposal())).unwrap_or_default();
        let revision=self.review.as_ref().map(HeldReview::revision).unwrap_or(0);
        div().size_full().min_h_0().flex().flex_col().gap_2().p_4()
            .child(div().text_sm().child(self.target.caption()))
            .child(muted(format!("{} · {} {}",i18n::text("agent.rules.future-only"),i18n::text("agent.rules.revision"),revision)))
            .child(div().id("owner-rules-body").flex_1().min_h_0().min_w_0().overflow_y_scroll().flex().flex_col().gap_2()
                .children(editing.then(||div().flex().flex_col().gap_2()
                    .child(muted(i18n::text("agent.rules.bounds")))
                    .children(self.inputs.iter().enumerate().map(|(index,input)|{
                        let bytes=input.read(cx).value().len();let valid=bytes<=MAX_RULE_BYTES;
                        div().flex().flex_col().gap_1().child(div().flex().items_center().justify_between()
                            .child(muted(format!("{} · {}/{} B",index+1,bytes,MAX_RULE_BYTES)))
                            .child(button(("owner-rules-remove",index),i18n::action("agent.rules.remove")).on_click(cx.listener(move|this,_,_,cx|{
                                if !this.reviewing&&!this.settled&&index<this.inputs.len(){this.inputs.remove(index);cx.notify();}
                            }))))
                            .child(Input::new(input).w_full())
                            .children((!valid).then(||muted(i18n::text("agent.rules.invalid"))))
                    }))
                    .children((self.inputs.len()<MAX_RULES).then(||div().id("owner-rules-add").w_full().h(px(32.)).flex().items_center().justify_center().cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER)))
                        .child(ds::icon("plus",ds::MUTED,14.)).child(muted(i18n::text("agent.rules.add"))).on_click(cx.listener(|this,_,w,cx|{
                            if !this.reviewing&&!this.settled&&this.inputs.len()<MAX_RULES{this.inputs.push(new_input(String::new(),w,cx));cx.notify();}
                        }))))))
                .children((self.reviewing&&!self.settled).then(||div().flex().flex_col().gap_2()
                    .child(muted(i18n::text("agent.rules.before")))
                    .children(before.is_empty().then(||muted(i18n::text("agent.rules.empty"))))
                    .children(before.into_iter().map(|v|div().text_sm().whitespace_normal().child(v)))
                    .child(muted(i18n::text("agent.rules.after")))
                    .children(after.is_empty().then(||muted(i18n::text("agent.rules.clear"))))
                    .children(after.into_iter().map(|v|div().text_sm().whitespace_normal().child(v))))))
            .children(self.error.map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(e)))
            .child(div().flex().justify_end().gap_2()
                .child(button("owner-rules-cancel",i18n::action("agent.cancel")).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .children((editing&&can_review).then(||button("owner-rules-review",i18n::action("agent.rules.review")).on_click(cx.listener(|this,_,_,cx|this.review(cx)))))
                .children((self.reviewing&&!self.settled).then(||button("owner-rules-apply",i18n::action("agent.rules.apply")).on_click(cx.listener(|this,_,w,cx|this.apply(w,cx))))))
    }
}
impl AgentWindow{
    fn check_owner_rules_target(&self,target:&Target,registry:&Path)->Result<()>{
        anyhow::ensure!(litshop_plugins::agent_profiles::default_registry_path()?==registry,"Owner rules registry changed");
        match target{
            Target::Global=>anyhow::ensure!(self.config_open&&self.settings_category==SettingsCategory::Rules&&!self.closing.load(Ordering::Acquire),"Global Rules owner changed"),
            Target::Project(p)=>{
                let binding=self.project_ui.current_binding().context("Selected research unavailable")?;
                anyhow::ensure!(self.scheduler_ui.scope_owner_rules_target(&binding,p.scope())?==*p&&!self.closing.load(Ordering::Acquire),"Selected Rules scope changed");
            }
        }Ok(())
    }
    pub(super) fn open_owner_rules(&mut self,scope:RuleScope,w:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        let target=if scope==RuleScope::Global{Target::Global}else{
            let binding=self.project_ui.current_binding().context(i18n::text("agent.rules.unavailable"))?;
            Target::Project(self.scheduler_ui.scope_owner_rules_target(&binding,scope)?)
        };
        self.check_owner_rules_target(&target,&registry)?;
        let review=match &target{
            Target::Global=>OwnerRuleEditReview::prepare_global_interactive(&registry,vec![],&execution_secret_ui::shared_result_guard(cx)).map(HeldReview::Global),
            Target::Project(p)=>self.scheduler_ui.prepare_scoped_owner_rules(&registry,p).map(HeldReview::Project),
        }.map_err(|_|anyhow!(i18n::text("agent.rules.review-failed")))?;
        let current=review.prior().to_vec();
        owned_dialog::open(w,cx,DialogSpec::new(i18n::text("agent.rules.title"),660.,560.).min_size(490.,410.),move|owner,w:&mut Window,cx:&mut Context<RulesDialog>|{
            w.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
            let inputs=current.into_iter().map(|text|new_input(text,w,cx)).collect();
            RulesDialog{owner,registry,target,review:Some(review),inputs,reviewing:false,settled:false,error:None}
        })?;Ok(())
    }
    fn owner_rules_saved(&mut self,receipt:OwnerRuleEditReceipt,cx:&mut Context<Self>){
        let key=if receipt.changed{"agent.rules.saved"}else{"agent.rules.unchanged"};
        let message=i18n::format_text(key,&[("revision",receipt.revision.to_string())]);
        if self.config_open{self.settings_notice=Some(message.clone());}
        let owner=self.settings_owner.clone().or_else(||self.project_ui.rules_notice_owner());
        let source=if self.config_open{crate::notify::Source::Workbench}else{crate::notify::Source::Research};
        if let Some(owner)=owner{let _=owner.update(cx,|wb,wcx|{if wb.root==self.library_root&&wb.profiles.require_current().is_ok(){wb.notifications.record_from(source,&message,false,std::time::Instant::now());wcx.notify();}});}
        cx.notify();
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_multiline_rules_and_byte_limits(){
        let rows=vec!["保持边界\n第二行".into(),"  preserve spaces  ".into()];assert!(valid_draft(&rows));
        let shown=visible_rows(&rows);assert!(shown[0].contains("\\u{000A}"));assert!(shown[1].contains("\\u{0020}"));
        assert!(valid_draft(&[]));assert!(!valid_draft(&[" ".into()]));assert!(!valid_draft(&["中".repeat(342)]));assert!(!valid_draft(&vec!["x".into();9]));
    }
}
