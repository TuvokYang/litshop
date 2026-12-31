//! Native owner-bound summary review. A saved receipt is not an ACP context
//! replacement. Do not call provider slash commands, alter the transcript,
//! refresh prompts/tools, or switch a live actor from this dialog.
use super::*;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use litshop_plugins::{
    context_compaction::{ManualCompactionPlan,SummaryProposal},
    turn_transcript::TurnTranscriptStore,
};
use gpui_component::Disableable;

impl AgentWindow {
    pub(super) fn can_open_context_compaction(&self)->bool{
        let Some(c)=self.conversations.get(&self.active)else{return false;};
        c.connected&&!c.busy&&!c.test_only&&c.turn.is_none()&&c.local_history.is_none()
            &&c.owner_project.is_some()&&self.writable_chat(c)
            &&same_project(c.owner_project.as_ref(),self.project_ui.current_binding().as_ref())
            &&self.manager.ordinary_compaction_available(&c.id)
            &&self.registry.profiles.iter().any(summary_profile)
    }

    pub(super) fn open_context_compaction(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.can_open_context_compaction(),i18n::text("agent.compact.unavailable"));
        let c=&self.conversations[&self.active];
        let status=self.manager.status(&c.id).context(i18n::text("agent.compact.unavailable"))?;
        let plan=self.manager.prepare_context_compaction(&c.id,&status.session_epoch,1)?;
        let profiles=self.registry.profiles.iter().filter(|p|summary_profile(p)).cloned().collect::<Vec<_>>();
        let selected=profiles.iter().position(|p|p.id==status.binding.profile_id&&p.revision==status.binding.profile_revision).unwrap_or(0);
        let title=conversation_title(c);
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("agent.compact.title"),630.,510.).icon("document").min_size(470.,370.),
            move|owner,_,cx|CompactionDialog::new(owner,plan,title,profiles,selected,cx)).map(|_|())
    }
}

fn summary_profile(p:&AgentProfile)->bool{p.enabled&&p.cwd.is_none()}

struct CompactionDialog{
    owner:DialogOwner<AgentWindow>,
    plan:ManualCompactionPlan,
    title:String,
    profiles:Vec<AgentProfile>,
    selected:usize,
    phase:Phase,
    generation:u64,
    error:Option<String>,
}
enum Phase{
    Reviewing,
    Ready(AgentLaunchReview),
    Summarizing{cancel:Arc<AtomicBool>},
    Candidate(SummaryProposal),
    Saved,
    Failed,
}
impl Drop for CompactionDialog{
    fn drop(&mut self){
        if let Phase::Summarizing{cancel}=&self.phase{cancel.store(true,Ordering::Release);}
    }
}
impl CompactionDialog {
    fn new(owner:DialogOwner<AgentWindow>,plan:ManualCompactionPlan,title:String,profiles:Vec<AgentProfile>,selected:usize,cx:&mut Context<Self>)->Self{
        let mut this=Self{owner,plan,title,profiles,selected,phase:Phase::Reviewing,generation:0,error:None};
        this.review_profile(selected,cx);this
    }
    fn profile_name(&self)->String{approval_visible(&self.profiles[self.selected].name)}
    fn fail(&mut self,error:anyhow::Error,cx:&mut Context<Self>){
        self.error=Some(approval_visible(&format!("{error:#}")));self.phase=Phase::Failed;cx.notify();
    }
    fn review_profile(&mut self,selected:usize,cx:&mut Context<Self>){
        if matches!(self.phase,Phase::Summarizing{..}|Phase::Candidate(_)|Phase::Saved){return;}
        let Some(profile)=self.profiles.get(selected).cloned()else{return;};
        self.selected=selected;self.generation=self.generation.wrapping_add(1);
        let generation=self.generation;
        self.phase=Phase::Reviewing;self.error=None;
        let work=cx.background_executor().spawn(async move{profile.review()});
        cx.spawn(async move|weak,cx|{
            let result=work.await;
            let _=weak.update(cx,|this,cx|{
                if this.generation!=generation||!matches!(this.phase,Phase::Reviewing){return;}
                match result{Ok(review)=>{this.phase=Phase::Ready(review);cx.notify();},Err(e)=>this.fail(e,cx)}
            });
        }).detach();cx.notify();
    }
    fn verify_source(&self,cx:&mut App)->Result<()>{
        self.owner.update_entity(cx,|owner,_|{
            let (id,epoch)=self.plan.source_actor();
            anyhow::ensure!(owner.active==id&&owner.can_open_context_compaction(),i18n::text("agent.compact.unavailable"));
            let now=owner.manager.prepare_context_compaction(id,epoch,1)?;
            anyhow::ensure!(now.source_sha256()==self.plan.source_sha256()&&now.scope()==self.plan.scope()&&now.through_turn()==self.plan.through_turn(),i18n::text("agent.compact.changed"));
            let selected=&self.profiles[self.selected];
            anyhow::ensure!(owner.registry.profiles.iter().any(|p|p.id==selected.id&&p.revision==selected.revision&&summary_profile(p)),i18n::text("agent.compact.changed"));
            Ok(())
        })?
    }
    fn start(&mut self,cx:&mut Context<Self>){
        let Phase::Ready(review)=&self.phase else{return;};
        let review=review.clone();
        if let Err(e)=self.verify_source(cx){self.fail(e,cx);return;}
        self.generation=self.generation.wrapping_add(1);let generation=self.generation;
        let plan=self.plan.clone();let cancel=Arc::new(AtomicBool::new(false));let stop=cancel.clone();
        self.phase=Phase::Summarizing{cancel};
        let work=cx.background_executor().spawn(async move{
            let store=TurnTranscriptStore::device_existing()?.context("No transcript archive")?;
            plan.run_cancellable(&store,&review,true,stop)
        });
        cx.spawn(async move|weak,cx|{
            let result=work.await;
            let _=weak.update(cx,|this,cx|{
                if this.generation!=generation||!matches!(this.phase,Phase::Summarizing{..}){return;}
                match result{Ok(p)=>{this.phase=Phase::Candidate(p);cx.notify();},Err(e)=>this.fail(e,cx)}
            });
        }).detach();cx.notify();
    }
    fn apply(&mut self,cx:&mut Context<Self>){
        if !matches!(self.phase,Phase::Candidate(_)){return;}
        // Validate the original visible owner, profile and archive again. The
        // manager also checks original actor epoch, scope, config revision,
        // and exact turn cursor under its own admission lock.
        if let Err(e)=self.verify_source(cx){self.fail(e,cx);return;}
        let Phase::Candidate(p)=std::mem::replace(&mut self.phase,Phase::Failed)else{unreachable!()};
        let digest=p.digest();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let accepted=owner.manager.accept_context_compaction(p,&digest,true)?;
            owner.conversations.get_mut(&owner.active).context("conversation changed")?.accepted_compaction=Some(accepted);Ok(())
        }).and_then(|r|r);
        match result{Ok(())=>{self.phase=Phase::Saved;self.error=None;cx.notify();},Err(e)=>self.fail(e,cx)}
    }
}

fn launch_review(review:&AgentLaunchReview)->Div{
    let p=review.profile();
    let lines=[
        (i18n::text("agent.compact.executable"),approval_visible(&review.program().to_string_lossy())),
        (i18n::text("agent.compact.args"),approval_visible(&p.launch_args().unwrap_or_default().join("\n"))),
        (i18n::text("agent.compact.environment"),approval_visible(&p.environment_refs.join(", "))),
        (i18n::text("agent.compact.network"),approval_visible(&review.network_summary())),
        (i18n::text("agent.compact.budget"),p.context_budget.display()),
        (i18n::text("agent.compact.options"),p.config_choices.iter().map(|choice|format!("{} = {:?}",choice.id,choice.value)).collect::<Vec<_>>().join("\n")),
    ];
    div().flex().flex_col().gap_2().children(lines.into_iter().filter(|(_,value)|!value.is_empty()).map(|(key,value)|
        div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(ds::MUTED)).child(key)).child(div().text_sm().whitespace_normal().child(value))
    ))
}
impl Render for CompactionDialog{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let weak=cx.weak_entity();
        let profiles=self.profiles.iter().enumerate().map(|(i,p)|(i,approval_visible(&p.name))).collect::<Vec<_>>();
        let selected=self.selected;
        let editable=matches!(self.phase,Phase::Ready(_)|Phase::Reviewing|Phase::Failed);
        let chooser=Button::new("compact-profile").small().ghost().disabled(!editable)
            .label(self.profile_name()).dropdown_menu(move|menu,_,_|{
                let mut menu=menu;
                for (i,name) in &profiles{
                    let i=*i;let weak=weak.clone();
                    menu=menu.item(PopupMenuItem::new(name.clone()).checked(i==selected).on_click(move|_,_,cx|{
                        let _=weak.update(cx,|this,cx|this.review_profile(i,cx));
                    }));
                }menu
            });
        let scope=i18n::format_text("agent.compact.coverage",&[("covered",self.plan.covered_turns().to_string()),("retained",self.plan.retained_turns().to_string())]);
        let body=match &self.phase{
            Phase::Reviewing=>div().child(i18n::text("agent.compact.reviewing")),
            Phase::Ready(review)=>div().flex().flex_col().gap_3()
                .child(launch_review(review)).child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("agent.compact.warning"))),
            Phase::Summarizing{..}=>div().child(i18n::text("agent.compact.running")),
            Phase::Candidate(p)=>div().flex().flex_col().gap_3()
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::format_text("agent.compact.candidate",&[("passes",p.passes().len().to_string())])))
                .child(div().text_sm().whitespace_normal().child(p.text().to_owned())),
            Phase::Saved=>div().flex().flex_col().gap_2().child(i18n::text("agent.compact.saved"))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("agent.compact.handoff"))),
            Phase::Failed=>div().child(i18n::text("agent.compact.failed")),
        };
        let saved=matches!(self.phase,Phase::Saved);
        div().size_full().flex().flex_col().p_3().gap_3().bg(rgb(ds::SURFACE))
            .child(div().text_sm().child(self.title.clone()))
            .child(div().flex().items_center().gap_2().child(div().flex_1().text_xs().text_color(rgb(ds::MUTED)).child(scope)).child(chooser))
            .child(div().id("compact-review-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
            .children(self.error.as_ref().map(|e|div().text_xs().text_color(rgb(ds::DANGER)).whitespace_normal().child(e.clone())))
            .child(div().flex().items_center().justify_end().gap_2()
                .child(button("compact-cancel",i18n::action(if saved{"feedback.dismiss"}else{"agent.cancel"})).on_click(cx.listener(|_,_,window,_|window.remove_window())))
                .children(matches!(self.phase,Phase::Ready(_)).then(||button("compact-start",i18n::action("agent.compact.title")).on_click(cx.listener(|this,_,_,cx|this.start(cx)))))
                .children(matches!(self.phase,Phase::Candidate(_)).then(||button("compact-apply",i18n::action("agent.compact.apply")).on_click(cx.listener(|this,_,_,cx|this.apply(cx)))))
                .children(matches!(self.phase,Phase::Failed).then(||button("compact-retry",i18n::action("agent.compact.retry")).on_click(cx.listener(|this,_,_,cx|this.review_profile(this.selected,cx))))))
    }
}
