//! Owner-bound summary and fresh-context review. Only after applying the
//! verified summary may the owner inspect and apply a new frozen prompt.
//! Attachment/ChatCatalog timeline is unchanged; provider compaction, task
//! replacement, auto replay and grant expansion are never used.
use super::*;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use litshop_plugins::{
    acp_sessions::{CompactionContinuation,PreparedCompactionSetup},
    acp::{AcpConfigChoice,AcpSessionSetup,AcpNativeTools},
    context_compaction::{ManualCompactionPlan,SummaryProposal},
    turn_transcript::TurnTranscriptStore,
};
use gpui_component::Disableable;

impl AgentWindow {
    pub(super) fn can_open_context_compaction(&self)->bool{
        let Some(c)=self.conversations.get(&self.active)else{return false;};
        c.connected&&!c.busy&&!c.test_only&&c.turn.is_none()&&c.local_history.is_none()
            &&!c.independent&&c.owner_project.is_some()&&self.writable_chat(c)&&!self.dirty_chat_pending(&c.id)
            &&c.xml_worker.is_none()&&c.xml_pending.is_none()&&c.xml_result.is_none()&&!c.subagent_worker_active()
            &&c.research_mode!=ResearchMode::None&&c.research_lease.as_ref().is_some_and(|l|l.authorized())
            &&c.owner_project.as_ref()==self.project_ui.current_binding().as_ref()
            &&self.manager.queue_status(&c.id).is_none_or(|q|q.entries.is_empty())
            &&self.manager.compaction_choices(&c.id).is_ok()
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

/// No new authority is granted: the exact live lease remains held by the
/// source throughout preparation and is shared with a private, no-turn stage.
/// Extension metadata is freshly frozen only at this explicit boundary.
struct ContinuationInput{
    profile:AgentProfile,project:project_review::ProjectBinding,library:PathBuf,
    lease:Arc<litshop_research::ResearchSessionLease>,mode:ResearchMode,choices:Vec<AcpConfigChoice>,
    policy:litshop_plugins::approval_policy::WorkspaceAccessPolicy,receipt:String,local:String,
}
struct ContinuationReview{
    input:ContinuationInput,review:AgentLaunchReview,
    prompt:String,setup:Option<AcpSessionSetup>,prepared:Option<PreparedCompactionSetup>,
    lazy:Arc<litshop_research::lazy_transport::LazyTransport>,
}
impl ContinuationReview{
    fn prepare(input:ContinuationInput)->Result<Self>{
        let review=input.profile.review()?;
        let project=litshop_research::study_project::StudyProject::open(&input.project.root,&input.library)?;
        let snapshot=project.snapshot()?;
        anyhow::ensure!(project_review::ProjectBinding::from_snapshot(project.root(),&snapshot)==input.project&&input.lease.authorized(),i18n::text("agent.compact.changed"));
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        let extensions=litshop_research::study_extensions::Policy::for_launch(&registry,&project,uuid::Uuid::parse_str(&input.project.id)?,Some(uuid::Uuid::parse_str(&input.local)?))?;
        let mut custom=input.profile.prompt().unwrap_or_default();custom.push_str(extensions.text());
        let prompt=compose_research_prompt(input.mode,input.lease.tool_definitions(),Some(&custom))?;
        let lease=input.lease.clone();let mode=input.mode;
        let lazy=litshop_research::lazy_transport::LazyTransport::for_research_lease(uuid::Uuid::parse_str(&input.project.id)?,Some(uuid::Uuid::parse_str(&input.local)?),&lease,Some(extensions))?;
        let dispatch=lease.clone();
        let native=if mode.xml(){None}else{Some(lazy.native(AcpNativeTools::new_owned_guarded(lease.tool_definitions().to_vec(),move|n,a,g|dispatch.call_tool_owned_guarded(n,a,g))?)?)};
        let live=lease.clone();let lifecycle=lease.lifecycle().context("ordinary lifecycle unavailable")?.clone();
        let setup=AcpSessionSetup::new(native,Some(prompt.clone()))?.for_project(&input.project.id,input.project.generation)?
            .with_session_authority_guard(move||live.authorized()).with_lifecycle_renewal(move||lifecycle.renew_ordinary_attempt());
        let setup=if mode.xml(){setup.with_xml_loop(&lazy.xml_names(),true)?.with_xml_lazy(lazy.clone())?}else{setup};
        Ok(Self{input,review,prompt,setup:Some(setup),prepared:None,lazy})
    }
}
struct StagedContinuation{
    candidate:CompactionContinuation,review:ContinuationReview,
    lazy:Arc<litshop_research::lazy_transport::LazyTransport>,
}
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
    PreparingContinuation,
    Continuation(ContinuationReview),
    Staging(StagedContinuation),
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
        if matches!(self.phase,Phase::Summarizing{..}|Phase::Candidate(_)|Phase::PreparingContinuation|Phase::Continuation(_)|Phase::Staging(_)|Phase::Saved){return;}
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
        let guard=match self.owner.update_entity(cx,|owner,_|owner.manager.result_guard()){Ok(v)=>v,Err(e)=>{self.fail(e,cx);return;}};
        let plan=self.plan.clone();let cancel=Arc::new(AtomicBool::new(false));let stop=cancel.clone();
        self.phase=Phase::Summarizing{cancel};
        let work=cx.background_executor().spawn(async move{
            let store=TurnTranscriptStore::device_existing()?.context("No transcript archive")?;
            plan.run_cancellable_guarded(&store,&review,true,stop,guard)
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
            // Capture the exact currently bound profile and lease; do not
            // select the summarizer profile for the continuation.
            owner.reload()?;
            let id=owner.active.clone();let c=owner.conversations.get(&id).context("conversation changed")?;
            let status=owner.manager.status(&id).context("source actor missing")?;
            let profile=owner.registry.profiles.iter().find(|v|v.enabled&&v.id==status.binding.profile_id&&v.revision==status.binding.profile_revision).context(i18n::text("agent.compact.changed"))?.clone();
            let project=c.owner_project.clone().context(i18n::text("study.stale"))?;
            let lease=c.research_lease.as_ref().filter(|v|v.authorized()).context(i18n::text("research.revoked"))?.clone();
            let choices=owner.manager.compaction_choices(&id)?;
            let accepted=owner.manager.accept_context_compaction(p,&digest,true)?;
            let input=ContinuationInput{profile,project,library:owner.library_root.clone(),lease,mode:c.research_mode,choices,policy:c.workspace_policy,receipt:accepted.receipt().into(),local:id.clone()};
            owner.conversations.get_mut(&id).unwrap().accepted_compaction=Some(accepted);Ok(input)
        }).and_then(|r|r);
        let input=match result{Ok(input)=>input,Err(e)=>{self.fail(e,cx);return;}};
        self.phase=Phase::PreparingContinuation;self.error=None;
        self.generation=self.generation.wrapping_add(1);let generation=self.generation;
        let work=cx.background_executor().spawn(async move{ContinuationReview::prepare(input)});
        cx.spawn(async move|weak,cx|{
            let result=work.await;let _=weak.update(cx,|this,cx|{
                if this.generation!=generation||!matches!(this.phase,Phase::PreparingContinuation){return;}
                match result.and_then(|mut r|{
                    // Freeze actual restored schema text into the private
                    // destination before displaying the continuation review.
                    let prepared=this.owner.update_entity(cx,|owner,_|{
                        Self::continuation_current(owner,&r)?;
                        let accepted=owner.conversations[&r.input.local].accepted_compaction.as_ref().context("reviewed summary receipt missing")?;
                        let setup=r.setup.take().context("continuation setup missing")?;
                        owner.manager.prepare_compacted_continuation_setup(accepted,&r.input.receipt,&r.review,setup)
                    }).and_then(|r|r)?;
                    r.prompt=prepared.prompt().context("reviewed continuation prompt missing")?.to_owned();
                    r.prepared=Some(prepared);Ok(r)
                }){Ok(r)=>{this.phase=Phase::Continuation(r);cx.notify();},Err(e)=>this.fail(e,cx)}
            });
        }).detach();cx.notify();
    }
    fn continuation_current(owner:&AgentWindow,r:&ContinuationReview)->Result<()>{
        let input=&r.input;
        let c=owner.conversations.get(&input.local).context(i18n::text("agent.compact.changed"))?;
        anyhow::ensure!(owner.active==input.local&&owner.can_open_context_compaction()&&owner.project_ui.current_binding().as_ref()==Some(&input.project)
            &&c.owner_project.as_ref()==Some(&input.project)&&c.research_mode==input.mode&&c.workspace_policy==input.policy
            &&c.research_lease.as_ref().is_some_and(|l|Arc::ptr_eq(l,&input.lease)&&l.authorized())
            &&c.accepted_compaction.as_ref().is_some_and(|a|a.receipt()==input.receipt)
            &&owner.registry.profiles.iter().any(|p|p.enabled&&p==&input.profile),i18n::text("agent.compact.changed"));
        Ok(())
    }
    fn stage(&mut self,cx:&mut Context<Self>){
        if !matches!(self.phase,Phase::Continuation(_)){return;}
        if let Err(e)=self.verify_source(cx){self.fail(e,cx);return;}
        let Phase::Continuation(mut review)=std::mem::replace(&mut self.phase,Phase::Failed)else{unreachable!()};
        let result=self.owner.update_entity(cx,move|owner,_|{
            owner.reload()?;Self::continuation_current(owner,&review)?;
            let input=&review.input;
            let c=&owner.conversations[&input.local];
            let accepted=c.accepted_compaction.as_ref().context("reviewed summary receipt missing")?;
            let prepared=review.prepared.take().context("exact continuation preview missing")?;
            anyhow::ensure!(prepared.prompt()==Some(review.prompt.as_str()),"Continuation preview changed");
            let digest=prepared.digest().to_owned();
            let candidate=owner.manager.stage_prepared_compacted_continuation(accepted,&input.receipt,prepared,&digest,review.review.clone(),input.choices.clone(),true,|_|None)?;
            let lazy=review.lazy.clone();
            Ok(StagedContinuation{candidate,review,lazy})
        }).and_then(|r|r);
        match result{Ok(staged)=>{self.phase=Phase::Staging(staged);self.error=None;},Err(e)=>{self.fail(e,cx);return;}}
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(75)).await;
            if !matches!(weak.update(cx,|this,cx|this.poll_stage(cx)),Ok(true)){break;}
        }).detach();cx.notify();
    }
    fn poll_stage(&mut self,cx:&mut Context<Self>)->bool{
        let Phase::Staging(staged)=&self.phase else{return false;};
        let Some(status)=staged.candidate.status()else{self.fail(anyhow::anyhow!(i18n::text("agent.compact.changed")),cx);return false;};
        match status.phase{
            SessionPhase::Opening=>return true,
            SessionPhase::Ready=>{},
            _=>{self.fail(anyhow::anyhow!(i18n::text("agent.compact.connect-failed")),cx);return false;}
        }
        let Phase::Staging(staged)=std::mem::replace(&mut self.phase,Phase::Failed)else{unreachable!()};
        let result=self.owner.update_entity(cx,move|owner,cx|{
            owner.reload()?;Self::continuation_current(owner,&staged.review)?;
            let input=&staged.review.input;let scope=staged.candidate.status().context("continuation actor missing")?;
            let expected=owner.conversations[&input.local].accepted_compaction.as_ref().context("summary changed")?.plan().scope().clone();
            // The staged candidate clones this exact source owner's live
            // ResultGuard during stage_prepared_compacted_continuation.
            let env=litshop_research::environment_sources::HostEnvironment::bind_compaction(&staged.candidate,&input.project.root,&expected,Some(&input.lease),input.policy.inside.read,owner.manager.result_guard())?;
            owner.manager.commit_compacted_continuation(staged.candidate,&input.receipt,&scope.session_epoch,true)?;
            // All previous messages, attachment links and activity cards stay
            // in the existing conversation. Only transient actor state resets.
            let c=owner.conversations.get_mut(&input.local).expect("checked conversation");
            c.environment=Some(env.clone());c.lazy=Some(staged.lazy);c.accepted_compaction=None;c.compaction_first_send=true;
            c.turn=None;c.last_completed_normal_turn=None;c.xml_complete_candidate_turn=None;c.xml_seen.clear();c.runtime_revision=0;
            c.queue_config_attempted=false;c.archive_failure_seen=false;c.archive_notice_until=None;c.connected=true;c.busy=false;
            c.status=i18n::text("agent.ready").into();c.response.clear();
            owner.project_ui.observe_environment(&env);cx.notify();Ok(())
        }).and_then(|r|r);
        match result{Ok(())=>{self.phase=Phase::Saved;self.error=None;cx.notify();},Err(e)=>self.fail(e,cx)}
        false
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
            Phase::PreparingContinuation=>div().child(i18n::text("agent.compact.prepare-continuation")),
            Phase::Continuation(review)=>div().flex().flex_col().gap_3()
                .child(div().text_sm().child(i18n::text("agent.compact.review-continuation")))
                .child(div().text_sm().child(approval_visible(&review.input.profile.name)))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} · {}",
                    i18n::text(if review.input.mode.xml(){"agent.settings.xml"}else{"agent.settings.native"}),
                    approval_visible(&review.review.network_summary()))))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(review.input.choices.iter().map(|c|format!("{}: {}",c.config_id,c.value)).collect::<Vec<_>>().join("  ")))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("agent.compact.scope-unchanged")))
                .child(div().text_sm().whitespace_normal().child(approval_visible(&review.prompt))),
            Phase::Staging(_)=>div().child(i18n::text("agent.compact.connecting")),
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
                .children(matches!(self.phase,Phase::Continuation(_)).then(||button("compact-continue",i18n::action("agent.compact.continue-apply")).on_click(cx.listener(|this,_,_,cx|this.stage(cx)))))
                .children(matches!(self.phase,Phase::Failed).then(||button("compact-retry",i18n::action("agent.compact.retry")).on_click(cx.listener(|this,_,_,cx|this.review_profile(this.selected,cx))))))
    }
}
