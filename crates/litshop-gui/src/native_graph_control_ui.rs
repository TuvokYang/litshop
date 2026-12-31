//! Native owner review for registered prompt-graph metadata. This is neither
//! a workspace/launch grant nor a second scheduler or an automatic task edit.
use super::*;
use litshop_research::{
    prompt_framework::{PromptGraphEdit,PromptGraphInspection,PromptGraphRegistry,SignalKind},
    study_project::StudyAgentRole,
    study_scheduler::{
        GraphControlSelection,GraphControlScopeRecord,GraphPinRequest,GraphProposalApplyOutcome,
        GraphProposalRecord,GraphProposalState,ReviewedGraphControlScope,ReviewedGraphProposal,
        ReviewedTaskGraphPins,
    },
};

const PROPOSAL_LIMIT:usize=128;
#[derive(Clone,Copy,PartialEq,Eq)]
enum GraphPage{Scope,Proposals,Pins}
impl GraphPage{
    fn id(self)->&'static str{match self{Self::Scope=>"graph-scope-tab",Self::Proposals=>"graph-proposals-tab",Self::Pins=>"graph-pins-tab"}}
    fn key(self)->&'static str{match self{Self::Scope=>"study.graph.scope",Self::Proposals=>"study.graph.proposals",Self::Pins=>"study.graph.pins"}}
}
struct GraphProjection{
    scope:Option<GraphControlScopeRecord>,active:bool,coordinator:Option<StudyAgentBinding>,
    actor:Option<(String,String)>,roles:Vec<StudyAgentBinding>,tasks:Vec<StudyTask>,
    proposals:Vec<GraphProposalRecord>,proposals_unavailable:bool,latest:Option<u64>,journal:u64,routing:Option<u64>,
}
fn graph_projection(owner:&mut AgentWindow,selection:&NativeSelectionStamp)->Result<GraphProjection>{
    let s=&mut owner.scheduler_ui;selection.check(s)?;
    let p=s.assert_project()?;let snapshot=p.snapshot()?;
    let routes=p.role_routing().ok();let routing=routes.as_ref().map(|r|r.revision);
    // Prefer the actually recorded Coordinator's exact role binding; before
    // a launch use only the owner's explicitly selected Coordinator role.
    let progress=s.native_owner.progress.as_ref().filter(|m|m.project_id==snapshot.id);
    let actor=progress.and_then(|m|m.actor.as_ref()).filter(|a|a.project_generation==snapshot.generation);
    let coordinator=if s.native_owner.group_epoch().is_some(){
        actor.and_then(|a|a.agent.role.as_ref()).and_then(|r|routes.as_ref()?.find(&snapshot,&r.binding_id).filter(|b|b.role==StudyAgentRole::Coordinator&&b.revision==r.binding_revision)).cloned()
    }else{routes.as_ref().and_then(|r|r.selected(&snapshot,StudyAgentRole::Coordinator)).cloned()};
    let actor=actor.map(|a|(a.conversation_id.clone(),a.session_epoch.clone()));
    let roles=routes.as_ref().map(|r|r.bindings(&snapshot)).unwrap_or_default().into_iter().filter(|b|!b.retired&&b.role.is_delegatable()).collect();
    let runner=s.current_runner()?;let schedule=runner.snapshot()?;
    let scope=runner.graph_control_scope(&p,&snapshot)?;
    let active=runner.graph_control_scope_active(&p,&snapshot)?;
    let mut proposals=Vec::new();let mut after=0;let mut proposals_unavailable=false;
    // The scheduler journal has a hard bound of 128 records. Read bounded
    // verified pages, not arbitrary history or cosmetic placeholder cards.
    for _ in 0..=PROPOSAL_LIMIT/32{
        let rows=match runner.graph_proposals(&p,&snapshot,after,32){Ok(v)=>v,Err(_)=>{proposals.clear();proposals_unavailable=true;break}};
        if rows.is_empty(){break}
        let next=rows.last().unwrap().sequence;
        anyhow::ensure!(next>after&&proposals.len()+rows.len()<=PROPOSAL_LIMIT,"Invalid graph proposal cursor");
        let done=rows.len()<32;proposals.extend(rows);after=next;if done{break}
    }
    let latest=PromptGraphRegistry::latest_revision(&p,&snapshot).ok();
    Ok(GraphProjection{scope,active,coordinator,actor,roles,tasks:schedule.tasks,proposals,proposals_unavailable,latest,journal:schedule.revision,routing})
}
#[derive(Clone)]
struct ScopeDraft{
    children:BTreeSet<(String,u64)>,topology:bool,task_rules:bool,role_template:bool,max_pins:u8,
}
impl ScopeDraft{
    fn from_projection(p:&GraphProjection)->Self{
        let policy=p.scope.as_ref().and_then(|r|r.policy.as_ref());
        let children=policy.into_iter().flat_map(|p|&p.children).filter(|b|p.roles.iter().any(|r|r.id==b.binding_id&&r.revision==b.binding_revision&&r.role==b.role))
            .map(|b|(b.binding_id.clone(),b.binding_revision)).collect();
        Self{children,topology:policy.is_some_and(|p|p.topology),task_rules:policy.is_some_and(|p|p.task_rules),role_template:policy.is_some_and(|p|p.role_template),max_pins:policy.map_or(1,|p|p.max_pins)}
    }
    fn ready(&self,p:&GraphProjection)->bool{
        p.coordinator.is_some()&&(1..=32).contains(&self.children.len())&&(self.topology||self.task_rules||self.role_template)
            &&(1..=32).contains(&self.max_pins)
            &&self.children.iter().all(|(id,revision)|p.roles.iter().any(|b|&b.id==id&&b.revision==*revision))
    }
}
enum GraphDecision{
    Scope{review:ReviewedGraphControlScope,revoke:bool,detail:String},
    Proposal{review:ReviewedGraphProposal,record:GraphProposalRecord,detail:String},
    Dismiss{record:GraphProposalRecord,detail:String},
    Pins{review:ReviewedTaskGraphPins,detail:String},
}
impl GraphDecision{
    fn detail(&self)->&str{match self{Self::Scope{detail,..}|Self::Proposal{detail,..}|Self::Dismiss{detail,..}|Self::Pins{detail,..}=>detail}}
    fn action(&self)->&'static str{match self{Self::Scope{revoke:true,..}=>"study.graph.revoke",Self::Scope{..}=>"study.graph.authorize",Self::Dismiss{..}=>"study.graph.dismiss",Self::Proposal{..}|Self::Pins{..}=>"study.graph.apply"}}
}
struct GraphControlDialog{
    owner:DialogOwner<AgentWindow>,selection:NativeSelectionStamp,projection:GraphProjection,
    draft:ScopeDraft,page:GraphPage,decision:Option<GraphDecision>,
    version_input:Entity<InputState>,pin_graph:Option<PromptGraphInspection>,pin_tasks:BTreeSet<(String,u64)>,
    error:Option<String>,notice:Option<String>,projection_known:bool,
}
fn task_name(p:&GraphProjection,id:&str)->String{
    p.tasks.iter().find(|t|t.id==id).map(|t|approval_visible(&t.title))
        .unwrap_or_else(||i18n::text("study.graph.missing-task").into())
}
fn signal_key(kind:SignalKind)->&'static str{match kind{
    SignalKind::ExperimentPlan=>"study.graph.signal-plan",SignalKind::Result=>"study.graph.signal-result",
    SignalKind::Verification=>"study.graph.signal-verification",SignalKind::Note=>"study.graph.signal-note",
    SignalKind::VerificationFailed=>"study.graph.signal-failed",SignalKind::VerificationSupported=>"study.graph.signal-supported",
    SignalKind::VerificationInconclusive=>"study.graph.signal-inconclusive",
}}
fn proposal_detail(p:&GraphProjection,r:&GraphProposalRecord)->String{
    use PromptGraphEdit::*;
    let name=|id:&str|task_name(p,id);
    let mut lines=vec![format!("{} {} · {} {}",i18n::text("study.graph.base-version"),r.request.base_revision,i18n::text("study.graph.source-turn"),r.source_turn)];
    for edit in &r.request.edits{
        let line=match edit{
            IncludeTask{task_id}=>format!("{} · {}",i18n::text("study.graph.include"),name(task_id)),
            RemoveTask{task_id}=>format!("{} · {}",i18n::text("study.graph.remove"),name(task_id)),
            DeclareInput{task_id,slot_id,kind}=>format!("{} · {} / {} ({})",i18n::text("study.graph.declare-input"),name(task_id),approval_visible(slot_id),i18n::text(signal_key(*kind))),
            DeclareOutput{task_id,port_id,kind}=>format!("{} · {} / {} ({})",i18n::text("study.graph.declare-output"),name(task_id),approval_visible(port_id),i18n::text(signal_key(*kind))),
            RemoveInput{task_id,slot_id}=>format!("{} · {} / {}",i18n::text("study.graph.remove-input"),name(task_id),approval_visible(slot_id)),
            RemoveOutput{task_id,port_id}=>format!("{} · {} / {}",i18n::text("study.graph.remove-output"),name(task_id),approval_visible(port_id)),
            Link{source_task,output_port,target_task,input_slot}|Unlink{source_task,output_port,target_task,input_slot}=>
                format!("{} · {} / {} → {} / {}",i18n::text(if matches!(edit,Link{..}){"study.graph.link"}else{"study.graph.unlink"}),name(source_task),approval_visible(output_port),name(target_task),approval_visible(input_slot)),
            SetTaskRules{task_id,rules}=>format!("{} · {}\n{}",i18n::text("study.graph.task-rules"),name(task_id),rules.iter().map(|r|approval_visible(r)).collect::<Vec<_>>().join("\n")),
            SetRolePromptOverride{task_id,text}=>format!("{} · {}\n{}",i18n::text("study.graph.role-template"),name(task_id),text.as_ref().map(|t|approval_visible(t)).unwrap_or_else(||i18n::text("study.graph.remove-override").into())),
        };
        lines.push(line);
    }
    lines.push(format!("{} {}",i18n::text("study.graph.explicit-pins"),r.pin_requests.len()));
    lines.extend(r.pin_requests.iter().map(|pinned|format!("{} · {} {}",name(&pinned.task_id),i18n::text("study.graph.task-revision"),pinned.expected_task_revision)));
    lines.join("\n")
}
fn proposal_current(selection:&NativeSelectionStamp,p:&GraphProjection,r:&GraphProposalRecord)->bool{
    r.project_id==selection.project&&r.project_generation==selection.generation&&r.state==GraphProposalState::Pending
        &&p.actor.as_ref().is_some_and(|(id,epoch)|id==&r.coordinator_id&&epoch==&r.coordinator_epoch)
}
fn graph_pin_current(selection:&NativeSelectionStamp,g:&PromptGraphInspection)->bool{
    g.project_id==selection.project&&g.project_generation==selection.generation&&!g.requires_role_rebind
}
fn scope_state(p:&GraphProjection)->&'static str{
    if p.active{"study.graph.active"}else if p.scope.as_ref().is_some_and(|r|r.policy.is_some()){"study.graph.inactive-history"}else{"study.graph.not-authorized"}
}
fn role_name(b:&StudyAgentBinding)->String{format!("{} · {}",i18n::text(study_agent_roles_ui::role_key(b.role)),approval_visible(&b.name))}
impl GraphControlDialog{
    fn reload(&mut self,cx:&mut Context<Self>)->Result<()>{
        let selection=self.selection.clone();
        let p=match self.owner.update_entity(cx,move|owner,_|graph_projection(owner,&selection)).and_then(|r|r){Ok(p)=>p,Err(error)=>{self.projection_known=false;return Err(error)}};
        if self.projection.scope.as_ref().map(|r|r.revision)!=p.scope.as_ref().map(|r|r.revision){
            self.draft=ScopeDraft::from_projection(&p);
        }
        self.draft.children.retain(|(id,rev)|p.roles.iter().any(|r|&r.id==id&&r.revision==*rev));
        self.pin_tasks.retain(|(id,rev)|p.tasks.iter().any(|t|&t.id==id&&t.revision==*rev&&t.status==TaskStatus::Pending));
        self.projection=p;self.projection_known=true;Ok(())
    }
    fn poll_projection(&mut self,cx:&mut Context<Self>)->bool{
        if !self.owner.is_current(cx){return false}
        if self.decision.is_some(){return true}
        if !self.projection_known{if self.reload(cx).is_ok(){self.error=None;cx.notify();}return true}
        let selection=self.selection.clone();let old=(self.projection.journal,self.projection.routing,self.projection.active);
        let changed=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;let p=s.assert_project()?;let snapshot=p.snapshot()?;
            let routing=p.role_routing().ok().map(|r|r.revision);
            let runner=s.current_runner()?;
            let current=(runner.snapshot()?.revision,routing,runner.graph_control_scope_active(&p,&snapshot)?);
            Ok::<_,anyhow::Error>(current!=old)
        }).and_then(|r|r);
        match changed{
            Ok(true)=>{if self.reload(cx).is_err(){self.error=Some(i18n::text("study.graph.unavailable").into());}cx.notify();},
            Ok(false)=>{},
            Err(_)=>{self.projection_known=false;self.error=Some(i18n::text("study.graph.unavailable").into());cx.notify();return true;}
        }
        true
    }
    fn switch(&mut self,page:GraphPage,cx:&mut Context<Self>){
        if self.decision.is_some(){return}
        self.page=page;self.error=None;
        if self.reload(cx).is_err(){self.error=Some(i18n::text("study.graph.unavailable").into());}
        cx.notify();
    }
    fn close(&mut self,w:&mut Window,cx:&mut Context<Self>){
        // Match the native titlebar close path. Restore only the exact live
        // owner while both HWNDs exist, outside the button's event dispatch.
        let weak=cx.weak_entity();
        w.defer(cx,move|w,cx|{
            if owned_dialog::prepare_child_close(w,cx){w.remove_window();}
            else{let _=weak.update(cx,|this,cx|{
                this.error=Some(i18n::text("agent.settings.close-owner-unavailable").into());cx.notify();
            });}
        });
    }
    fn prepare_scope(&mut self,revoke:bool,cx:&mut Context<Self>){
        if !self.projection_known||self.decision.is_some()||(!revoke&&!self.draft.ready(&self.projection)){return}
        let selection=self.selection.clone();let expected=self.projection.scope.as_ref().map(|r|r.revision);
        let wanted=if revoke{None}else{Some(GraphControlSelection{
            coordinator_binding_id:self.projection.coordinator.as_ref().unwrap().id.clone(),
            child_binding_ids:self.draft.children.iter().map(|(id,_)|id.clone()).collect(),
            topology:self.draft.topology,task_rules:self.draft.task_rules,role_template:self.draft.role_template,max_pins:self.draft.max_pins})};
        let draft=self.draft.clone();let coordinator=self.projection.coordinator.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;let p=s.assert_project()?;let snapshot=p.snapshot()?;
            let review=s.current_runner()?.review_graph_control_scope(&p,&snapshot,expected,wanted)?;
            if let Some(policy)=review.policy(){
                anyhow::ensure!(coordinator.as_ref().is_some_and(|b|b.id==policy.coordinator.binding_id&&b.revision==policy.coordinator.binding_revision)
                    &&policy.children.iter().map(|b|(b.binding_id.clone(),b.binding_revision)).collect::<BTreeSet<_>>()==draft.children
                    &&policy.topology==draft.topology&&policy.task_rules==draft.task_rules&&policy.role_template==draft.role_template&&policy.max_pins==draft.max_pins,"Graph roles changed");
            }else{anyhow::ensure!(revoke,"Graph scope changed");}
            Ok::<_,anyhow::Error>(review)
        }).and_then(|r|r);
        match result{
            Ok(review)=>{
                let mut details=vec![i18n::text(if revoke{"study.graph.revoke-note"}else{"study.graph.scope-note"}).to_owned()];
                if let Some(policy)=review.policy(){
                    if let Some(coordinator)=self.projection.coordinator.as_ref(){details.push(role_name(coordinator));}
                    details.extend(self.projection.roles.iter().filter(|b|policy.children.iter().any(|r|r.binding_id==b.id&&r.binding_revision==b.revision)).map(role_name));
                    for (allowed,key) in [(policy.topology,"study.graph.topology"),(policy.task_rules,"study.graph.task-rules"),(policy.role_template,"study.graph.role-template")]{
                        if allowed{details.push(i18n::text(key).into());}
                    }
                    details.push(format!("{} {}",i18n::text("study.graph.max-pins"),policy.max_pins));
                }
                self.decision=Some(GraphDecision::Scope{review,revoke,detail:details.join("\n")});self.error=None;
            }
            Err(_)=>self.error=Some(i18n::text("study.graph.stale").into()),
        }
        cx.notify();
    }
    fn prepare_proposal(&mut self,record:GraphProposalRecord,dismiss:bool,cx:&mut Context<Self>){
        if !self.projection_known||self.decision.is_some()||!self.projection.proposals.iter().any(|r|r==&record)||record.state!=GraphProposalState::Pending{return}
        let detail=proposal_detail(&self.projection,&record);
        if dismiss{self.decision=Some(GraphDecision::Dismiss{record,detail});cx.notify();return}
        if !proposal_current(&self.selection,&self.projection,&record){self.error=Some(i18n::text("study.graph.old-proposal").into());cx.notify();return}
        let selection=self.selection.clone();let expected=record.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let current=graph_projection(owner,&selection)?;
            anyhow::ensure!(proposal_current(&selection,&current,&expected)&&current.proposals.contains(&expected),"Graph proposal changed");
            let s=&mut owner.scheduler_ui;let p=s.assert_project()?;let snapshot=p.snapshot()?;
            let review=s.current_runner()?.review_graph_proposal(&p,&snapshot,&expected.id,expected.revision)?;
            anyhow::ensure!(review.config().digest()==expected.draft_digest&&review.pins()==expected.pin_requests.as_slice(),"Graph proposal receipt changed");
            Ok::<_,anyhow::Error>(review)
        }).and_then(|r|r);
        match result{
            Ok(review)=>{
                let detail=format!("{}\n{} {} · {} {}\n{} {}",detail,i18n::text("study.graph.contracts"),review.config().contract_count(),i18n::text("study.graph.links"),review.config().links().len(),i18n::text("study.graph.digest"),review.config().digest());
                self.decision=Some(GraphDecision::Proposal{review,record,detail});self.error=None;
            }
            Err(_)=>self.error=Some(i18n::text("study.graph.stale").into()),
        }
        cx.notify();
    }
    fn inspect_version(&mut self,cx:&mut Context<Self>){
        let Ok(revision)=self.version_input.read(cx).value().trim().parse::<u64>()else{self.error=Some(i18n::text("study.graph.invalid-version").into());cx.notify();return;};
        if revision==0{self.error=Some(i18n::text("study.graph.invalid-version").into());cx.notify();return}
        if !self.projection_known||self.decision.is_some(){return}
        let selection=self.selection.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;let p=s.assert_project()?;let snapshot=p.snapshot()?;
            let graph=PromptGraphRegistry::inspect_revision(&p,&snapshot,revision,&s.result_guard)?;
            // Explicit historical revisions may be inspected read-only.
            // Only a current, locally rebound revision can be pinned.
            anyhow::ensure!(graph.project_generation<=snapshot.generation&&graph.project_id==snapshot.id&&graph.revision==revision,"Foreign graph revision");
            Ok::<_,anyhow::Error>(graph)
        }).and_then(|r|r);
        match result{Ok(graph)=>{self.pin_graph=Some(graph);self.pin_tasks.clear();self.error=None;},Err(_)=>{self.pin_graph=None;self.pin_tasks.clear();self.error=Some(i18n::text("study.graph.invalid-version").into());}}
        cx.notify();
    }
    fn prepare_pins(&mut self,cx:&mut Context<Self>){
        let Some(graph)=self.pin_graph.as_ref()else{return};
        if !graph_pin_current(&self.selection,graph){
            self.pin_tasks.clear();self.error=Some(i18n::text("study.graph.requires-role-rebind").into());cx.notify();return
        }
        if !self.projection_known||self.pin_tasks.is_empty()||self.pin_tasks.len()>32||self.decision.is_some()||self.version_input.read(cx).value().trim().parse::<u64>().ok()!=Some(graph.revision){self.error=Some(i18n::text("study.graph.invalid-version").into());cx.notify();return}
        let requests=self.pin_tasks.iter().map(|(id,rev)|GraphPinRequest{task_id:id.clone(),expected_task_revision:*rev}).collect::<Vec<_>>();
        let selection=self.selection.clone();let revision=graph.revision;let digest=graph.digest.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;let p=s.assert_project()?;let snapshot=p.snapshot()?;
            let review=s.current_runner()?.review_graph_pins(&p,&snapshot,revision,requests)?;
            anyhow::ensure!(review.revision()==revision&&review.items().iter().all(|(_,pin)|pin.graph.revision==revision&&pin.graph.graph_digest==digest),"Graph pin receipt changed");
            Ok::<_,anyhow::Error>(review)
        }).and_then(|r|r);
        match result{
            Ok(review)=>{
                let mut detail=vec![format!("{} {}",i18n::text("study.graph.version"),review.revision()),format!("{} {}",i18n::text("study.graph.digest"),graph.digest)];
                detail.extend(review.items().iter().map(|(r,_)|format!("{} · {} {}",task_name(&self.projection,&r.task_id),i18n::text("study.graph.task-revision"),r.expected_task_revision)));
                self.decision=Some(GraphDecision::Pins{review,detail:detail.join("\n")});self.error=None;
            }
            Err(_)=>self.error=Some(i18n::text("study.graph.stale").into()),
        }
        cx.notify();
    }
    fn confirm(&mut self,cx:&mut Context<Self>){
        let Some(decision)=self.decision.take()else{return};let selection=self.selection.clone();
        let result=self.owner.update_entity(cx,move|owner,cx|{
            // Recheck the exact displayed Coordinator and owner selection
            // before consuming any reviewed ticket. Never use a latest pin.
            if let GraphDecision::Proposal{record,..}=&decision{
                let actual=graph_projection(owner,&selection)?;
                anyhow::ensure!(proposal_current(&selection,&actual,record)&&actual.proposals.contains(record),"Graph proposal changed");
            }
            let s=&mut owner.scheduler_ui;selection.check(s)?;let p=s.assert_project()?;let snapshot=p.snapshot()?;
            let message=match decision{
                GraphDecision::Scope{review,revoke,..}=>{
                    let record=s.current_runner()?.apply_graph_control_scope(&p,review,true)?;
                    // The returned durable receipt is distinct from the
                    // subsequent live-state read. Never say the commit
                    // failed or reapply a known saved scope on read error.
                    let active=s.current_runner()?.graph_control_scope_active(&p,&snapshot);
                    let key=match (revoke,record.policy.is_none(),active){
                        (true,true,Ok(false))=>"study.graph.revoked",
                        (false,false,Ok(true))=>"study.graph.authorized",
                        (false,false,Ok(false))=>"study.graph.inactive-history",
                        _=>"study.graph.scope-saved-status-unknown",
                    };
                    format!("{} · {} {}",i18n::text(key),i18n::text("study.graph.scope-revision"),record.revision)
                }
                GraphDecision::Proposal{review,..}=>match s.current_runner()?.apply_graph_proposal(&p,review,true)?{
                    GraphProposalApplyOutcome::Applied{graph_revision,..}=>format!("{} · {} {}",i18n::text("study.graph.applied"),i18n::text("study.graph.version"),graph_revision),
                    GraphProposalApplyOutcome::Rejected=>i18n::text("study.graph.dismissed").to_owned(),
                    GraphProposalApplyOutcome::GraphCommittedAwaitingPins{graph_revision,journal_outcome_recorded,..}=>format!("{} · {} {}",i18n::text(if journal_outcome_recorded{"study.graph.awaiting-pins"}else{"study.graph.uncertain"}),i18n::text("study.graph.version"),graph_revision),
                },
                GraphDecision::Dismiss{record,..}=>{
                    s.current_runner()?.dismiss_graph_proposal(&p,&snapshot,&record.id,record.revision,true)?;i18n::text("study.graph.dismissed").to_owned()
                }
                GraphDecision::Pins{review,..}=>{
                    let receipts=s.current_runner()?.apply_graph_pins(&p,review,true)?;format!("{} {}",i18n::text("study.graph.pinned"),receipts.len())
                }
            };
            // The durable mutation may already have succeeded even if the
            // next refresh fails; never silently repeat the consumed review.
            if let Err(e)=s.refresh(){s.report(Err(e));}
            cx.notify();Ok::<_,anyhow::Error>(message)
        }).and_then(|r|r);
        match result{
            Ok(message)=>{self.notice=Some(message);self.error=None;self.pin_tasks.clear();
                if self.reload(cx).is_err(){self.error=Some(i18n::text("study.graph.refresh-failed").into());}},
            Err(_)=>{self.error=Some(i18n::text("study.graph.stale").into());let _=self.reload(cx);}
        }
        cx.notify();
    }
    fn scope_page(&self,cx:&mut Context<Self>)->Div{
        if !self.projection_known{return div().child(muted(i18n::text("study.graph.unavailable")))}
        let p=&self.projection;let revision=p.scope.as_ref().map(|r|r.revision);
        div().w_full().flex().flex_col().gap_2()
            .child(muted(i18n::text(scope_state(p))))
            .children(revision.map(|r|muted(format!("{} {}",i18n::text("study.graph.scope-revision"),r))))
            .child(muted(i18n::text("study.graph.scope-note")))
            .child(div().text_sm().child(p.coordinator.as_ref().map(role_name).unwrap_or_else(||i18n::text("study.native.choose-coordinator").into())))
            .children(p.roles.iter().enumerate().map(|(i,b)|{
                let key=(b.id.clone(),b.revision);let checked=self.draft.children.contains(&key);
                div().w_full().min_w_0().flex().items_center().gap_2().py_1()
                    .child(ds::neutral_checkbox(("graph-role",i),checked,true,role_name(b).into(),cx).on_click(cx.listener(move|this,_,_,cx|{
                        if this.decision.is_none(){if !this.draft.children.remove(&key)&&this.draft.children.len()<32{this.draft.children.insert(key.clone());}cx.notify();}
                    })))
                    .child(ds::icon(study_agent_roles_ui::role_icon_name(b.role),ds::MUTED,20.))
                    .child(div().flex_1().min_w_0().text_sm().child(role_name(b)))
            }))
            .children([(0u32,self.draft.topology,"study.graph.topology"),(1,self.draft.task_rules,"study.graph.task-rules"),(2,self.draft.role_template,"study.graph.role-template")].into_iter().map(|(i,checked,key)|{
                div().w_full().flex().items_center().gap_2().py_1().child(ds::neutral_checkbox(("graph-option",i),checked,true,i18n::text(key).into(),cx).on_click(cx.listener(move|this,_,_,cx|{
                    if this.decision.is_none(){match i{0=>this.draft.topology=!this.draft.topology,1=>this.draft.task_rules=!this.draft.task_rules,_=>this.draft.role_template=!this.draft.role_template}cx.notify();}
                }))).child(div().text_sm().child(i18n::text(key)))
            }))
            .child(div().flex().items_center().gap_2()
                .child(muted(i18n::text("study.graph.max-pins")))
                .child(button("graph-pin-limit-minus",i18n::data("−")).on_click(cx.listener(|this,_,_,cx|{this.draft.max_pins=this.draft.max_pins.saturating_sub(1).max(1);cx.notify();})))
                .child(div().text_sm().child(self.draft.max_pins.to_string()))
                .child(button("graph-pin-limit-plus",i18n::data("+")).on_click(cx.listener(|this,_,_,cx|{this.draft.max_pins=this.draft.max_pins.saturating_add(1).min(32);cx.notify();}))))
            .child(div().flex().justify_end().gap_2()
                .children(p.scope.as_ref().is_some_and(|r|r.policy.is_some()).then(||button("graph-revoke-review",i18n::action("study.graph.revoke")).on_click(cx.listener(|this,_,_,cx|this.prepare_scope(true,cx)))))
                .children(self.draft.ready(p).then(||button("graph-scope-review",i18n::action("study.graph.review")).on_click(cx.listener(|this,_,_,cx|this.prepare_scope(false,cx))))))
    }
    fn proposals_page(&self,cx:&mut Context<Self>)->Div{
        if !self.projection_known{return div().child(muted(i18n::text("study.graph.unavailable")))}
        let rows=self.projection.proposals.iter().filter(|r|r.state==GraphProposalState::Pending||matches!(&r.state,GraphProposalState::Applied{pins_complete:false,..})).collect::<Vec<_>>();
        div().w_full().min_w_0().flex().flex_col().gap_2()
            .children(self.projection.proposals_unavailable.then(||muted(i18n::text("study.graph.unavailable"))))
            .children((rows.is_empty()&&!self.projection.proposals_unavailable).then(||muted(i18n::text("study.graph.no-proposals"))))
            .children(rows.into_iter().map(|r|{
                let actual=proposal_current(&self.selection,&self.projection,r);let pending=r.state==GraphProposalState::Pending;
                let review_record=r.clone();let dismiss_record=r.clone();
                let mut row=div().w_full().min_w_0().flex().flex_col().gap_1().rounded_md().bg(rgb(ds::SURFACE)).p_2()
                    .child(div().text_sm().child(format!("{} {} · {} {}",i18n::text("study.graph.base-version"),r.request.base_revision,i18n::text("study.graph.changes"),r.request.edits.len())))
                    .child(div().text_xs().text_color(rgb(ds::MUTED)).truncate().child(proposal_detail(&self.projection,r).lines().nth(1).unwrap_or_default().chars().take(128).collect::<String>()))
                    .children((pending&&!actual).then(||muted(i18n::text("study.graph.old-proposal"))))
                    .children(match &r.state{GraphProposalState::Applied{graph_revision,pins_complete:false,..}=>Some(muted(format!("{} · {} {}",i18n::text("study.graph.awaiting-pins"),i18n::text("study.graph.version"),graph_revision))),_=>None});
                if pending{row=row.child(div().flex().justify_end().gap_2()
                    .child(button(("graph-proposal-dismiss",r.sequence as usize),i18n::action("study.graph.dismiss")).on_click(cx.listener(move|this,_,_,cx|this.prepare_proposal(dismiss_record.clone(),true,cx))))
                    .children(actual.then(||button(("graph-proposal-review",r.sequence as usize),i18n::action("study.graph.review")).on_click(cx.listener(move|this,_,_,cx|this.prepare_proposal(review_record.clone(),false,cx))))));}
                row
            }))
    }
    fn pins_page(&self,cx:&mut Context<Self>)->Div{
        if !self.projection_known{return div().child(muted(i18n::text("study.graph.unavailable")))}
        let mut page=div().w_full().min_w_0().flex().flex_col().gap_2()
            .child(muted(i18n::text("study.graph.pin-note")))
            .child(muted(format!("{} {}",i18n::text("study.graph.latest-version"),self.projection.latest.map(|r|r.to_string()).unwrap_or_else(||"—".into()))))
            .child(div().w_full().min_w_0().flex().items_center().gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&self.version_input).w_full()))
                .child(button("graph-inspect-version",i18n::action("study.graph.inspect")).flex_shrink_0().on_click(cx.listener(|this,_,_,cx|this.inspect_version(cx)))));
        if let Some(graph)=self.pin_graph.as_ref().filter(|g|self.version_input.read(cx).value().trim().parse::<u64>().ok()==Some(g.revision)){
            page=page.child(div().text_sm().child(format!("{} {}",i18n::text("study.graph.version"),graph.revision)));
            if !graph_pin_current(&self.selection,graph){
                // Preserve inspectable history but make no promise of
                // executable roles or pins on this device.
                return page.child(muted(i18n::text("study.graph.requires-role-rebind")))
                    .child(muted(format!("{} {} · {} {}",i18n::text("study.graph.contracts"),graph.tasks.len(),i18n::text("study.graph.links"),graph.links.len())))
                    .children(graph.tasks.iter().map(|t|div().w_full().min_w_0().flex().items_center().gap_2().py_1()
                        .child(ds::icon(study_agent_roles_ui::role_icon_name(t.role),ds::MUTED,20.))
                        .child(div().flex_1().min_w_0().text_sm().child(task_name(&self.projection,&t.task_id)))));
            }
            page=page.children(self.projection.tasks.iter().filter(|t|t.status==TaskStatus::Pending&&graph.tasks.iter().any(|g|g.task_id==t.id)).enumerate().map(|(i,t)|{
                    let key=(t.id.clone(),t.revision);let checked=self.pin_tasks.contains(&key);
                    div().w_full().min_w_0().flex().items_center().gap_2().py_1().child(ds::neutral_checkbox(("graph-pin-task",i),checked,true,approval_visible(&t.title).into(),cx).on_click(cx.listener(move|this,_,_,cx|{
                        if !this.pin_tasks.remove(&key)&&this.pin_tasks.len()<32{this.pin_tasks.insert(key.clone());}cx.notify();
                    }))).child(div().flex_1().min_w_0().text_sm().child(approval_visible(&t.title)))
                }))
                .children((!self.pin_tasks.is_empty()).then(||button("graph-pin-review",i18n::action("study.graph.review")).on_click(cx.listener(|this,_,_,cx|this.prepare_pins(cx)))));
        }
        page
    }
}
impl Render for GraphControlDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let body=if let Some(review)=&self.decision{
            div().flex().flex_col().gap_2().child(div().text_sm().whitespace_normal().child(full_text(review.detail())))
        }else{match self.page{GraphPage::Scope=>self.scope_page(cx),GraphPage::Proposals=>self.proposals_page(cx),GraphPage::Pins=>self.pins_page(cx)}};
        div().size_full().min_h_0().min_w_0().flex().flex_col().gap_2().p_4()
            .children(self.decision.is_none().then(||div().flex().items_center().gap_1().children([GraphPage::Scope,GraphPage::Proposals,GraphPage::Pins].into_iter().map(|page|{
                button(page.id(),i18n::action(page.key())).when(page==self.page,|d|d.bg(rgb(ds::SELECTED))).on_click(cx.listener(move|this,_,_,cx|this.switch(page,cx)))
            }))))
            .child(div().id("native-graph-control-content").flex_1().min_h_0().min_w_0().overflow_y_scroll().child(body))
            .children(self.notice.as_ref().map(|n|muted(n.clone())))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(e.clone())))
            .child(div().flex().items_center().justify_end().gap_2()
                .child(button("graph-close",i18n::action("agent.cancel")).on_click(cx.listener(|this,_,w,cx|{
                    if this.decision.take().is_some(){cx.notify();}else{this.close(w,cx);}
                })))
                .children(self.decision.as_ref().map(|r|button("graph-confirm",i18n::action(r.action())).on_click(cx.listener(|this,_,_,cx|this.confirm(cx))))))
    }
}
impl AgentWindow{
    fn open_graph_control(&mut self,selection:&NativeSelectionStamp,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        selection.check(&self.scheduler_ui)?;
        anyhow::ensure!(selection.main&&self.scheduler_ui.input_action_available(),"Research graph unavailable");
        let projection=graph_projection(self,selection)?;let draft=ScopeDraft::from_projection(&projection);let selection=selection.clone();
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("study.graph.title"),720.,540.).min_size(460.,360.),move|owner,window,cx|{
            // The native caption X / Alt-F4 posts WM_CLOSE, not footer
            // Cancel. Both paths must prepare the exact parent before close.
            window.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
            let version_input=cx.new(|cx|InputState::new(window,cx).placeholder(i18n::text("study.graph.version")));
            let page=if projection.proposals.iter().any(|r|r.state==GraphProposalState::Pending){GraphPage::Proposals}else{GraphPage::Scope};
            let executor=cx.background_executor().clone();
            cx.spawn(async move|weak,cx|loop{
                executor.timer(Duration::from_millis(750)).await;
                if !matches!(weak.update(cx,|dialog:&mut GraphControlDialog,cx|dialog.poll_projection(cx)),Ok(true)){break}
            }).detach();
            GraphControlDialog{owner,selection,projection,draft,page,decision:None,version_input,pin_graph:None,pin_tasks:BTreeSet::new(),error:None,notice:None,projection_known:true}
        })?;
        Ok(())
    }
    pub(super) fn graph_control_action(&self,cx:&mut Context<Self>)->Option<gpui::Stateful<Div>>{
        let selection=NativeSelectionStamp::current(&self.scheduler_ui,true)?;
        let enabled=self.scheduler_ui.input_action_available()&&self.scheduler_ui.runner.as_ref().is_some_and(|r|!r.faulted());
        Some(ds::chat_action("native-research-graph","link",i18n::action("study.graph.title"),enabled)
            .when(enabled,|d|d.on_click(cx.listener(move|this,_,w,cx|{let result=this.open_graph_control(&selection,w,cx);this.report(result,cx);}))))
    }
}

#[cfg(test)]
mod graph_control_tests{
    use super::*;
    use litshop_research::{prompt_framework::PromptGraphEditRequest,study_scheduler::{GraphControlBinding,GraphControlPolicy}};
    fn binding(id:&str,role:StudyAgentRole)->StudyAgentBinding{StudyAgentBinding{
        id:id.into(),revision:3,role,name:"Reviewed role".into(),profile_id:"hidden-profile".into(),
        profile_name_hint:"hidden-profile-name".into(),retired:false,purpose:String::new(),preferred:false,
    }}
    fn projection()->GraphProjection{
        GraphProjection{scope:None,active:false,coordinator:Some(binding("coord",StudyAgentRole::Coordinator)),
            actor:Some(("conversation".into(),"epoch-1".into())),roles:vec![binding("child",StudyAgentRole::Executor)],
            tasks:vec![],proposals:vec![],proposals_unavailable:false,latest:Some(1),journal:7,routing:Some(1)}
    }
    #[test]
    fn historical_or_unresolved_graphs_are_read_only_even_at_same_generation(){
        let sel=NativeSelectionStamp{root:PathBuf::from("fixture"),project:"project".into(),generation:2,main:true,task:None};
        let mut graph=PromptGraphInspection{revision:1,digest:"a".repeat(64),project_id:"project".into(),project_generation:2,tasks:vec![],links:vec![],requires_role_rebind:false};
        assert!(graph_pin_current(&sel,&graph));
        graph.requires_role_rebind=true;
        assert!(!graph_pin_current(&sel,&graph),"same-generation restored graph is read-only");
        graph.requires_role_rebind=false;graph.project_generation=1;
        assert!(!graph_pin_current(&sel,&graph),"old-generation graph is read-only");
        graph.project_generation=2;graph.project_id="foreign".into();
        assert!(!graph_pin_current(&sel,&graph));
    }
    #[test]
    fn scope_draft_stays_inert_without_explicit_roles_and_capabilities(){
        let mut p=projection();let mut d=ScopeDraft::from_projection(&p);
        assert!(!d.ready(&p));
        d.children.insert(("child".into(),3));assert!(!d.ready(&p));
        d.topology=true;assert!(d.ready(&p));d.children.clear();d.children.insert(("child".into(),2));assert!(!d.ready(&p));
        let coordinator=GraphControlBinding{binding_id:"coord".into(),binding_revision:3,role:StudyAgentRole::Coordinator};
        let children=vec![GraphControlBinding{binding_id:"child".into(),binding_revision:3,role:StudyAgentRole::Executor}];
        p.scope=Some(GraphControlScopeRecord{project_id:"project".into(),generation:1,revision:9,updated_ms:1,
            policy:Some(GraphControlPolicy{coordinator,children,topology:true,task_rules:false,role_template:false,max_pins:4})});
        assert_eq!(scope_state(&p),"study.graph.inactive-history");
        let restored=ScopeDraft::from_projection(&p);assert!(restored.ready(&p));
        assert_eq!(restored.max_pins,4);assert!(!p.active);
    }
    #[test]
    fn proposal_review_requires_exact_current_source_and_hides_structured_identity(){
        let p=projection();let sel=NativeSelectionStamp{root:PathBuf::from("fixture"),project:"project".into(),generation:2,main:true,task:None};
        let unknown="5911e905-f35a-413f-afcb-e266093007fb".to_string();
        let mut r=GraphProposalRecord{
            id:"record".into(),project_id:"project".into(),project_generation:2,coordinator_id:"conversation".into(),coordinator_epoch:"epoch-1".into(),source_turn:1,coordinator_binding_id:"coord".into(),coordinator_binding_revision:3,native_origin:None,xml_origin:None,
            request:PromptGraphEditRequest{base_revision:1,edits:vec![PromptGraphEdit::IncludeTask{task_id:unknown.clone()}],pin_task_ids:vec![unknown.clone()]},
            draft_digest:"a".repeat(64),pin_requests:vec![GraphPinRequest{task_id:unknown.clone(),expected_task_revision:4}],sequence:8,revision:8,created_ms:1,updated_ms:1,state:GraphProposalState::Pending,
        };
        assert!(proposal_current(&sel,&p,&r));
        let detail=proposal_detail(&p,&r);
        assert!(!detail.contains(&unknown));assert!(!detail.contains("hidden-profile"));
        r.coordinator_epoch="epoch-0".into();assert!(!proposal_current(&sel,&p,&r));
        r.coordinator_epoch="epoch-1".into();r.project_generation=1;assert!(!proposal_current(&sel,&p,&r));
        r.project_generation=2;r.state=GraphProposalState::Rejected;assert!(!proposal_current(&sel,&p,&r));
    }
}
