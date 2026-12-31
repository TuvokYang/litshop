//! Compact owner review for the existing Coordinator's persistent Verifier.
//! Opening this dialog or selecting a source never dispatches a provider.
use super::*;
use litshop_research::{
    study_runner::{NativeResidentChoice,NativeResidentReferenceChoice,NativeResidentOwnerView,NativeResidentOwnerPhase,NativeResidentLaunchReview,NativeResidentRenewalReview,NativeResidentDoiProvider,NativeHistoricalClaimSettlementReview},
    reviewed_doi_source::DoiSourceReview,
    claim_assessment::{ClaimReview,ClaimSource,ClaimUnavailable},
    study_scheduler::ClaimSettlementItem,
};
// Actual actor type belongs to Core's durable validation lane.
use litshop_core::literature_validation::ResearchValidationActor as ClaimActor;
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};

fn phase_key(p:NativeResidentOwnerPhase)->&'static str{match p{
    NativeResidentOwnerPhase::Opening=>"study.resident.opening",NativeResidentOwnerPhase::Idle=>"study.resident.idle",NativeResidentOwnerPhase::NeedsSourceReview=>"study.resident.source-needed",
    NativeResidentOwnerPhase::Working=>"study.resident.working",NativeResidentOwnerPhase::Stopping=>"study.resident.stopping",NativeResidentOwnerPhase::StartupFailed=>"study.resident.start-failed",
    NativeResidentOwnerPhase::Blocked=>"study.resident.blocked",NativeResidentOwnerPhase::Stopped=>"study.resident.stopped",
}}
fn active(view:Option<&NativeResidentOwnerView>)->bool{view.is_some_and(|v|!matches!(v.phase,NativeResidentOwnerPhase::Stopped|NativeResidentOwnerPhase::StartupFailed))}
#[derive(Clone,PartialEq,Eq)]
struct ResidentProjectStamp{root:PathBuf,id:String,generation:u64}
impl ResidentProjectStamp{
    fn current(s:&SchedulerUi)->Option<Self>{Some(Self{root:s.root.clone()?,id:s.project_id.clone()?,generation:s.project_generation})}
    fn check(&self,s:&SchedulerUi)->Result<()>{anyhow::ensure!(Self::current(s).as_ref()==Some(self)&&s.input_action_available(),"Research owner view changed");Ok(())}
}
fn describe_refs(refs:&[NativeResidentReferenceChoice])->String{
    refs.iter().enumerate().map(|(i,r)|format!("{}. {} · {} {}",i+1,approval_visible(&r.title),i18n::text("study.resident.revision"),r.revision)).collect::<Vec<_>>().join("\n")
}
fn safe_review(s:&SchedulerUi,text:&str)->String{
    s.result_guard.project_prompt(text).map(|v|approval_visible(&v)).unwrap_or_else(|_|i18n::text("study.resident.withheld").into())
}
fn settlement_reason_key(reason:ClaimUnavailable)->Option<&'static str>{match reason{
    ClaimUnavailable::SourceUnavailable=>Some("study.resident.settlement-unsubmitted"),
    ClaimUnavailable::DispatchUncertain=>Some("study.resident.settlement-uncertain"),
    _=>None,
}}
/// Only the original journal sequence and the actual proposed disposition
/// identify each reviewed row on screen. Owner-visible task title is already
/// projected by the runner; no claim body, UUID, attempt or epoch is rendered.
fn settlement_details(title:&str,items:&[ClaimSettlementItem])->Result<String>{
    anyhow::ensure!(!items.is_empty()&&items.len()<=1024&&items[0].updated_sequence>0&&items.windows(2).all(|r|r[0].updated_sequence<r[1].updated_sequence),"Invalid historical claim settlement preview");
    let mut lines=vec![title.to_owned(),i18n::format_text("study.resident.settlement-count",&[("count",items.len().to_string())]),i18n::text("study.resident.settlement-scope").into(),String::new()];
    for row in items{
        let key=settlement_reason_key(row.reason).context("Unsupported historical settlement disposition")?;
        lines.push(format!("{} · {}",i18n::format_text("study.resident.settlement-record",&[("sequence",row.updated_sequence.to_string())]),i18n::text(key)));
    }
    Ok(lines.join("\n"))
}
enum ResidentReview{Launch(NativeResidentLaunchReview),Renew(NativeResidentRenewalReview),Doi(DoiSourceReview),Local(NativeResidentOwnerView),Stop(NativeResidentOwnerView),Settlement(NativeHistoricalClaimSettlementReview)}
struct ResidentDialog{
    owner:DialogOwner<AgentWindow>,stamp:ResidentProjectStamp,choices:Vec<NativeResidentChoice>,refs:Vec<NativeResidentReferenceChoice>,
    selected:Option<usize>,checked:BTreeSet<String>,allow_auth:bool,view:Option<NativeResidentOwnerView>,refs_page:usize,filter:Entity<InputState>,
    review:Option<ResidentReview>,details:String,error:bool,settled:bool,
    settlement_available:bool,settlement_error:bool,settlement_receipt:Option<usize>,lifetime:Arc<AtomicBool>,
}
impl Drop for ResidentDialog{fn drop(&mut self){self.lifetime.store(false,Ordering::Release);}}
impl ResidentDialog{
    fn close(&mut self,w:&mut Window,cx:&mut Context<Self>){
        let weak=cx.weak_entity();w.defer(cx,move|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}else{let _=weak.update(cx,|this,cx|{this.error=true;cx.notify();});}});
    }
    fn refresh(&mut self,cx:&mut Context<Self>){
        if self.review.is_some()||self.settled{return}
        let stamp=self.stamp.clone();
        let selected=self.selected.and_then(|i|self.choices.get(i)).map(|c|(c.task_id.clone(),c.task_revision));
        let prior=self.refs.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;stamp.check(s)?;let project=s.assert_project()?;let runner=s.current_runner()?;
            Ok::<_,anyhow::Error>((runner.native_resident_owner_view(&project)?,runner.native_resident_choices(&project)?,runner.native_resident_references(&project)?,runner.native_historical_claim_settlement_available(&project).unwrap_or(false)))
        }).and_then(|r|r);
        match result{Ok((view,choices,refs,settlement_available))=>{
            let changed=self.view!=view||self.choices!=choices||self.refs!=refs||self.settlement_available!=settlement_available||self.error;
            if changed{
                self.view=view;self.choices=choices;self.refs=refs;self.settlement_available=settlement_available;
                self.selected=selected.and_then(|(id,rev)|self.choices.iter().position(|c|c.task_id==id&&c.task_revision==rev));
                self.checked.retain(|id|prior.iter().find(|r|&r.reference_id==id).is_some_and(|old|self.refs.iter().any(|r|r.reference_id==old.reference_id&&r.unit_id==old.unit_id&&r.revision==old.revision)));
                self.error=false;cx.notify();
            }
        },Err(_)=>{let changed=self.settlement_available||!self.error;self.settlement_available=false;self.error=true;if changed{cx.notify();}}}
    }
    fn review_launch(&mut self,renew:bool,cx:&mut Context<Self>){
        if self.review.is_some()||self.settled{return}
        let Some(choice)=self.selected.and_then(|i|self.choices.get(i)).cloned()else{return;};if renew&&!choice.can_renew||!renew&&choice.renewal_required{return}
        let stamp=self.stamp.clone();let refs=if choice.reservation_rebind{vec![]}else{self.refs.iter().filter(|r|self.checked.contains(&r.reference_id)).map(|r|r.reference_id.clone()).collect::<Vec<_>>()};let auth=self.allow_auth;
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;stamp.check(s)?;let project=s.assert_project()?;
            if renew{
                let r=s.current_runner()?.prepare_native_resident_renewal(&project,refs)?;
                anyhow::ensure!(r.task().task_id==choice.task_id&&r.task().task_revision==choice.task_revision&&r.is_reservation_rebind()==choice.reservation_rebind,"Renewal changed");
                let detail=format!("{}\n{}\n\n{}",approval_visible(&r.task().title),i18n::text(if r.is_reservation_rebind(){"study.resident.rebind-scope"}else{"study.resident.renew-scope"}),describe_refs(r.references()));
                Ok::<_,anyhow::Error>((ResidentReview::Renew(r),detail))
            }else{
                let r=s.current_runner()?.prepare_native_resident_launch(&project,&choice.task_id,choice.task_revision,refs,auth)?;
                let argv=r.launch().profile().args.iter().map(|arg|safe_review(s,arg)).collect::<Vec<_>>().join("\n");
                let detail=format!("{}\n\n{}\n{}: {}\n{}\n\n{}\n\n{}\n{}",
                    approval_visible(&r.task().title),launch_summary(r.launch()),i18n::text("study.native.group-argv"),safe_review(s,&argv),
                    i18n::text("study.resident.launch-scope"),safe_review(s,r.prompt()),i18n::text("study.resident.references"),describe_refs(r.references()));
                Ok((ResidentReview::Launch(r),detail))
            }
        }).and_then(|r|r);
        match result{Ok((review,details))=>{self.review=Some(review);self.details=details;self.error=false;},Err(_)=>self.error=true}cx.notify();
    }
    fn review_source(&mut self,provider:Option<NativeResidentDoiProvider>,cx:&mut Context<Self>){
        if self.review.is_some()||self.settled{return}
        let Some(expected)=self.view.clone().filter(|v|v.phase==NativeResidentOwnerPhase::NeedsSourceReview)else{return};
        if provider.is_none(){
            self.review=Some(ResidentReview::Local(expected));self.details=i18n::text("study.resident.local-only-scope").into();self.error=false;cx.notify();return
        }
        let provider=provider.unwrap();let stamp=self.stamp.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;stamp.check(s)?;let project=s.assert_project()?;let runner=s.current_runner()?;
            let actual=runner.native_resident_owner_view(&project)?.context("Resident unavailable")?;
            anyhow::ensure!(actual.actor==expected.actor&&actual.association_revision==expected.association_revision&&actual.phase==NativeResidentOwnerPhase::NeedsSourceReview,"Resident source review changed");
            let r=runner.prepare_native_resident_doi_review(provider)?;
            let dois=r.reviewed_dois().map(approval_visible).collect::<Vec<_>>().join("\n");
            let name=match r.provider(){NativeResidentDoiProvider::Crossref=>"Crossref",NativeResidentDoiProvider::Datacite=>"DataCite",_=>"DOI"};
            let detail=format!("{}\n{}: {}\n{}\n\n{}",name,i18n::text("study.task.route"),approval_visible(&r.route_summary()),i18n::text("study.resident.doi-disclosure"),dois);
            Ok::<_,anyhow::Error>((ResidentReview::Doi(r),detail))
        }).and_then(|r|r);
        match result{Ok((review,details))=>{self.review=Some(review);self.details=details;self.error=false;},Err(_)=>self.error=true}cx.notify();
    }
    fn review_settlement(&mut self,cx:&mut Context<Self>){
        if self.review.is_some()||self.settled||!self.settlement_available{return}
        let stamp=self.stamp.clone();let life=self.lifetime.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;stamp.check(s)?;let project=s.assert_project()?;
            let review=s.current_runner()?.prepare_native_historical_claim_settlement(&project,&||life.load(Ordering::Acquire))?;
            let title=if review.task_title().trim().is_empty(){i18n::text("study.resident.title").to_owned()}else{safe_review(s,review.task_title())};
            let details=settlement_details(&title,review.items())?;
            Ok::<_,anyhow::Error>((review,details))
        }).and_then(|r|r);
        match result{Ok((review,details))=>{self.review=Some(ResidentReview::Settlement(review));self.details=details;self.error=false;self.settlement_error=false;},Err(_)=>{self.settlement_available=false;self.settlement_error=true;}}
        cx.notify();
    }
    fn apply(&mut self,w:&mut Window,cx:&mut Context<Self>){
        let Some(review)=self.review.take()else{return};let stamp=self.stamp.clone();let life=self.lifetime.clone();
        let is_settlement=matches!(&review,ResidentReview::Settlement(_));
        let result=self.owner.update_entity(cx,move|owner,cx|{
            let s=&mut owner.scheduler_ui;stamp.check(s)?;let project=s.assert_project()?;let runner=s.current_runner()?;
            let settled=match review{
                ResidentReview::Launch(r)=>{runner.start_native_resident_launch(r,true)?;None}
                ResidentReview::Renew(r)=>{runner.approve_native_resident_renewal(r,true)?;None}
                ResidentReview::Doi(r)=>{runner.approve_native_resident_doi_review(r,true)?;None}
                ResidentReview::Local(expected)=>{
                    let actual=runner.native_resident_owner_view(&project)?.context("Resident unavailable")?;
                    anyhow::ensure!(actual.actor==expected.actor&&actual.association_revision==expected.association_revision&&actual.phase==NativeResidentOwnerPhase::NeedsSourceReview,"Source choice changed");
                    runner.enable_native_resident_local_only(true)?;None
                },
                ResidentReview::Stop(expected)=>{runner.stop_native_resident_exact(&project,&expected,true)?;None},
                ResidentReview::Settlement(r)=>Some(runner.approve_native_historical_claim_settlement(&project,r,true,&||life.load(Ordering::Acquire))?),
            };
            let view=runner.native_resident_owner_view(&project);
            match view{Ok(v)=>s.native_owner.resident_view=v,Err(_)=>{s.native_owner.resident_view=None;s.error=Some(i18n::text("study.resident.projection-unavailable").into());}}
            // A durable settlement receipt is never converted into a failed
            // operation just because the subsequent read projection fails.
            if settled.is_some()&&s.refresh().is_err(){s.error=Some(i18n::text("study.resident.projection-unavailable").into());}
            cx.notify();Ok::<_,anyhow::Error>(settled)
        }).and_then(|r|r);
        match result{
            Ok(Some(count))=>{self.settled=true;self.settlement_available=false;self.settlement_error=false;self.error=false;self.settlement_receipt=Some(count);cx.notify();},
            Ok(None)=>{self.settled=true;self.close(w,cx)},
            Err(_)=>{if is_settlement{self.settlement_error=true;self.settlement_available=false;}else{self.error=true;}cx.notify();}
        }
    }
}
impl Render for ResidentDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let choosing=self.review.is_none()&&!active(self.view.as_ref())&&!self.settled;
        let live=self.review.is_none()&&active(self.view.as_ref())&&!self.settled;
        let query=self.filter.read(cx).value().trim().to_lowercase();
        let filtered=self.refs.iter().enumerate().filter(|(_,r)|query.is_empty()||r.title.to_lowercase().contains(&query)).collect::<Vec<_>>();
        let pages=filtered.len().div_ceil(40).max(1);self.refs_page=self.refs_page.min(pages-1);let page=self.refs_page;
        let current=self.selected.and_then(|i|self.choices.get(i));
        let launch=choosing&&current.is_some_and(|c|!c.renewal_required);
        let renew=choosing&&current.is_some_and(|c|c.can_renew);let rebind=current.is_some_and(|c|c.reservation_rebind);
        let settle=choosing&&self.settlement_available;
        let settling=matches!(self.review.as_ref(),Some(ResidentReview::Settlement(_)));
        let status=self.view.as_ref().map(|v|format!("{}  ·  {}",approval_visible(&v.title),i18n::text(phase_key(v.phase))));
        let source=live&&self.view.as_ref().is_some_and(|v|v.phase==NativeResidentOwnerPhase::NeedsSourceReview);
        let stop=live&&self.view.as_ref().is_some_and(|v|v.attempt_id.is_some()&&v.phase!=NativeResidentOwnerPhase::Stopping);
        div().size_full().min_h_0().flex().flex_col().gap_2().p_4()
            .child(heading(i18n::text("study.resident.title")))
            .children(status.map(|s|div().text_sm().child(s)))
            .children((!settling&&self.settlement_receipt.is_none()).then(||muted(i18n::text("study.resident.scope"))))
            .child(div().id("resident-review-content").flex_1().min_h_0().min_w_0().overflow_y_scroll().flex().flex_col().gap_2()
                .children(self.review.as_ref().map(|_|div().text_sm().whitespace_normal().child(self.details.clone())))
                .children(self.settlement_receipt.map(|count|div().text_sm().whitespace_normal().child(i18n::format_text("study.resident.settlement-done",&[("count",count.to_string())]))))
                .children(choosing.then(||div().flex().flex_col().gap_2()
                    .children((self.choices.is_empty()&&!settle).then(||muted(i18n::text("study.resident.no-candidate"))))
                    .children(self.choices.iter().enumerate().map(|(i,c)|{
                        let chosen=self.selected==Some(i);let id=c.task_id.clone();let revision=c.task_revision;
                        div().id(("resident-task",i)).w_full().min_w_0().flex().gap_2().items_center().rounded_md().px_2().py_1().hover(|d|d.bg(rgb(ds::HOVER))).when(chosen,|d|d.bg(rgb(ds::HOVER))).cursor_pointer()
                            .child(ds::neutral_checkbox(("resident-task-radio",i),chosen,true,i18n::text("study.resident.title").into(),cx))
                            .child(div().min_w_0().flex_1().flex().flex_col().child(approval_visible(&c.title)).child(muted(approval_visible(&c.profile_name))))
                            .on_click(cx.listener(move|this,_,_,cx|{if this.review.is_none(){this.selected=this.choices.iter().position(|c|c.task_id==id&&c.task_revision==revision);cx.notify();}}))
                    }))
                    .children(rebind.then(||muted(i18n::text("study.resident.rebind-scope"))))
                    .when(!rebind&&current.is_some(),|d|d.child(div().flex().items_center().gap_2().child(ds::neutral_checkbox("resident-auth",self.allow_auth,true,i18n::text("study.resident.profile-auth").into(),cx).on_click(cx.listener(|this,_,_,cx|{this.allow_auth=!this.allow_auth;cx.notify();}))).child(muted(i18n::text("study.resident.profile-auth"))))
                    .when(!rebind&&current.is_some(),|d|d.child(div().flex().items_center().justify_between().child(i18n::text("study.resident.references")).child(muted(format!("{}/256",self.checked.len()))))
                    .child(Input::new(&self.filter).appearance(true).w_full())
                    .children(filtered.iter().skip(page*40).take(40).map(|(i,r)|{
                        let selected=self.checked.contains(&r.reference_id);let id=r.reference_id.clone();let unit=r.unit_id.clone();let revision=r.revision;let i=*i;
                        div().id(("resident-ref",i)).w_full().min_w_0().flex().gap_2().items_center().rounded_md().py_1().px_2().hover(|d|d.bg(rgb(ds::HOVER)))
                            .child(ds::neutral_checkbox(("resident-ref-check",i),selected,selected||self.checked.len()<256,i18n::text("study.resident.references").into(),cx))
                            .child(div().flex_1().text_sm().child(format!("{}. {} · {} {}",i+1,approval_visible(&r.title),i18n::text("study.resident.revision"),revision)))
                            .on_click(cx.listener(move|this,_,_,cx|{if this.review.is_none()&&this.refs.iter().any(|r|r.reference_id==id&&r.unit_id==unit&&r.revision==revision){if !this.checked.remove(&id)&&this.checked.len()<256{this.checked.insert(id.clone());}cx.notify();}}))
                    }))
                    .child(div().flex().justify_end().items_center().gap_2()
                        .child(ds::chat_action("resident-refs-prev","chevron-left",i18n::action("study.resident.previous"),page>0).when(page>0,|d|d.on_click(cx.listener(|this,_,_,cx|{this.refs_page=this.refs_page.saturating_sub(1);cx.notify();}))))
                        .child(muted(format!("{}/{}",page+1,pages)))
                        .child(ds::chat_action("resident-refs-next","chevron-right",i18n::action("study.resident.next"),page+1<pages).when(page+1<pages,|d|d.on_click(cx.listener(|this,_,_,cx|{this.refs_page+=1;cx.notify();})))))))))
                .children(live.then(||div().flex().flex_col().gap_2()
                    .children(self.view.as_ref().map(|v|muted(if v.local_only{i18n::text("study.resident.local-only")}else if v.provider.is_some(){i18n::text("study.resident.official-reviewed")}else{i18n::text("study.resident.no-source")})))
                    .children(source.then(||div().flex().gap_2().flex_wrap()
                        .child(button("resident-crossref",i18n::action("study.resident.crossref")).on_click(cx.listener(|this,_,_,cx|this.review_source(Some(NativeResidentDoiProvider::Crossref),cx))))
                        .child(button("resident-datacite",i18n::action("study.resident.datacite")).on_click(cx.listener(|this,_,_,cx|this.review_source(Some(NativeResidentDoiProvider::Datacite),cx))))
                        .child(button("resident-local-only",i18n::action("study.resident.local-only")).on_click(cx.listener(|this,_,_,cx|this.review_source(None,cx))))))
                    .children(self.view.as_ref().map(|v|div().text_sm().whitespace_normal().child(describe_refs(&v.references)))))))
            .children(self.error.then(||div().text_sm().text_color(rgb(ds::DANGER)).child(i18n::text("study.resident.review-failed"))))
            .children(self.settlement_error.then(||div().text_sm().text_color(rgb(ds::DANGER)).child(i18n::text("study.resident.settlement-failed"))))
            .child(div().flex().gap_2().justify_end()
                .child(button("resident-dialog-cancel",i18n::action(if self.settled{"study.agent.close"}else{"agent.cancel"})).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .children(settle.then(||button("resident-settlement-review",i18n::action("study.resident.settlement-review")).on_click(cx.listener(|this,_,_,cx|this.review_settlement(cx)))))
                .children(launch.then(||button("resident-launch-review",i18n::action("study.resident.launch-review")).on_click(cx.listener(|this,_,_,cx|this.review_launch(false,cx)))))
                .children(renew.then(||button("resident-renew-review",i18n::action(if rebind{"study.resident.rebind"}else{"study.resident.renew"})).on_click(cx.listener(|this,_,_,cx|this.review_launch(true,cx)))))
                .children(stop.then(||button("resident-stop-review",i18n::action("study.resident.stop")).on_click(cx.listener(|this,_,_,cx|{if let Some(v)=this.view.clone(){this.review=Some(ResidentReview::Stop(v));this.details=i18n::text("study.resident.stop-scope").into();cx.notify();}}))))
                .children((self.review.is_some()&&!self.settled).then(||button("resident-apply",i18n::action(if settling{"study.resident.settlement-confirm"}else{"study.resident.apply"})).on_click(cx.listener(|this,_,w,cx|this.apply(w,cx))))))
    }
}
impl AgentWindow{
    pub(super) fn resident_verification_action(&self,cx:&mut Context<Self>)->Option<gpui::Stateful<Div>>{
        let s=&self.scheduler_ui;let stamp=ResidentProjectStamp::current(s)?;
        let enabled=s.input_action_available()&&(s.native_owner.group_epoch().is_some()||s.native_owner.resident_view.is_some()||s.native_owner.progress.as_ref().is_some_and(|p|p.resident_verifier.is_some()));
        Some(ds::chat_action("study-resident-verification","agent-verifier",i18n::action("study.resident.title"),enabled)
            .when(enabled,|d|d.on_click(cx.listener(move|this,_,w,cx|{let r=this.open_resident_verification(&stamp,w,cx);this.report(r,cx)}))))
    }
    fn open_resident_verification(&mut self,stamp:&ResidentProjectStamp,w:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let s=&mut self.scheduler_ui;stamp.check(s)?;let project=s.assert_project()?;let runner=s.current_runner()?;
        let view=runner.native_resident_owner_view(&project)?;let choices=runner.native_resident_choices(&project)?;let refs=runner.native_resident_references(&project)?;
        let settlement_available=runner.native_historical_claim_settlement_available(&project).unwrap_or(false);
        let selected=(choices.len()==1).then_some(0);
        let checked=if refs.len()<=256{refs.iter().map(|r|r.reference_id.clone()).collect()}else{BTreeSet::new()};
        s.native_owner.resident_view=view.clone();let stamp=stamp.clone();
        owned_dialog::open(w,cx,DialogSpec::new(i18n::text("study.resident.title"),560.,480.).min_size(440.,340.).icon("agent-verifier"),
            move|owner,w,cx|{
                w.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
                let filter=cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("study.resident.search")));
                cx.observe(&filter,|this:&mut ResidentDialog,_,cx|{this.refs_page=0;cx.notify();}).detach();
                let executor=cx.background_executor().clone();cx.spawn(async move|weak,cx|loop{
                    executor.timer(Duration::from_millis(750)).await;
                    if !matches!(weak.update(cx,|this,cx|{if this.settled{return false}if this.review.is_none(){this.refresh(cx);}true}),Ok(true)){break}
                }).detach();
                ResidentDialog{owner,stamp,choices,refs,selected,checked,allow_auth:false,view,refs_page:0,filter,review:None,details:String::new(),error:false,settled:false,settlement_available,settlement_error:false,settlement_receipt:None,lifetime:Arc::new(AtomicBool::new(true))}
            })?;
        Ok(())
    }
}

struct ClaimDialog{
    owner:DialogOwner<AgentWindow>,stamp:ResidentProjectStamp,actor:ClaimActor,source:ClaimSource,quote:String,
    refs:Vec<NativeResidentReferenceChoice>,selected:Option<usize>,input:Entity<InputState>,target:String,locator:String,origin:gpui::WeakEntity<crate::Workbench>,
    review:Option<ClaimReview>,error:bool,settled:bool,
}
impl ClaimDialog{
    fn close(&mut self,w:&mut Window,cx:&mut Context<Self>){
        let weak=cx.weak_entity();w.defer(cx,move|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}else{let _=weak.update(cx,|this,cx|{this.error=true;cx.notify();});}});
    }
    fn prepare(&mut self,cx:&mut Context<Self>){
        if self.review.is_some()||self.settled{return}
        let Some(reference)=self.selected.and_then(|i|self.refs.get(i)).map(|r|r.reference_id.clone())else{return};
        let claim=self.input.read(cx).value().to_string();
        if claim.trim().is_empty()||claim.len()>4096{self.error=true;cx.notify();return}
        let (stamp,actor,source,quote)=(self.stamp.clone(),self.actor.clone(),self.source.clone(),self.quote.clone());
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;stamp.check(s)?;let p=s.assert_project()?;let runner=s.current_runner()?;
            anyhow::ensure!(runner.native_resident_owner_view(&p)?.and_then(|v|v.actor).as_ref()==Some(&actor),"Resident claim actor changed");
            let review=runner.prepare_native_claim_review(&reference,source,&quote,claim,None)?;
            anyhow::ensure!(review.request().approval_actor==actor,"Claim actor review changed");
            Ok::<_,anyhow::Error>(review)
        }).and_then(|r|r);
        match result{Ok(r)=>{self.review=Some(r);self.error=false},Err(_)=>self.error=true}cx.notify();
    }
    fn apply(&mut self,w:&mut Window,cx:&mut Context<Self>){
        let Some(review)=self.review.take()else{return};let (stamp,actor)=(self.stamp.clone(),self.actor.clone());
        let result=self.owner.update_entity(cx,move|owner,cx|{
            let s=&mut owner.scheduler_ui;stamp.check(s)?;let p=s.assert_project()?;let runner=s.current_runner()?;
            anyhow::ensure!(runner.native_resident_owner_view(&p)?.and_then(|v|v.actor).as_ref()==Some(&actor),"Resident claim approval actor changed");
            runner.enqueue_native_claim_review(review,true)?;
            let view=runner.native_resident_owner_view(&p);match view{Ok(v)=>s.native_owner.resident_view=v,Err(_)=>{s.native_owner.resident_view=None;s.error=Some(i18n::text("study.resident.projection-unavailable").into());}}cx.notify();Ok::<_,anyhow::Error>(())
        }).and_then(|r|r);
        match result{Ok(())=>{self.settled=true;let _=self.origin.update(cx,|origin,cx|{origin.notifications.record_from(crate::notify::Source::Research,i18n::text("study.resident.claim-enqueued"),false,std::time::Instant::now());cx.notify();});self.close(w,cx);},Err(_)=>{self.error=true;cx.notify();}}
    }
}
impl Render for ClaimDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let choosing=self.review.is_none()&&!self.settled;
        let ready=choosing&&self.selected.is_some()&&!self.input.read(cx).value().trim().is_empty();
        div().size_full().min_h_0().flex().flex_col().gap_2().p_4()
            .child(heading(i18n::text("study.resident.claim-title")))
            .child(muted(self.target.clone()))
            .child(muted(i18n::text("study.resident.claim-scope")))
            .child(div().id("resident-claim-review-scroll").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_2()
                .children(choosing.then(||div().flex().flex_col().gap_1()
                    .children(self.refs.iter().enumerate().map(|(i,r)|{
                        let selected=self.selected==Some(i);
                        div().id(("claim-source-ref",i)).flex().items_center().gap_2().rounded_md().p_1().hover(|d|d.bg(rgb(ds::HOVER)))
                            .child(ds::neutral_checkbox(("claim-source-check",i),selected,true,i18n::text("study.resident.references").into(),cx))
                            .child(div().min_w_0().flex_1().text_sm().child(format!("{}. {} · {} {}",i+1,approval_visible(&r.title),i18n::text("study.resident.revision"),r.revision)))
                            .on_click(cx.listener(move|this,_,_,cx|{if this.review.is_none(){this.selected=Some(i);cx.notify();}}))
                    }))
                    .child(Input::new(&self.input).appearance(true).w_full())))
                .children(self.review.as_ref().map(|r|div().flex().flex_col().gap_1().child(muted(self.selected.and_then(|i|self.refs.get(i)).map(|v|format!("{} · {} {}",approval_visible(&v.title),i18n::text("study.resident.revision"),v.revision)).unwrap_or_default())).child(muted(i18n::text("study.resident.claim-text")))
                    .child(div().text_sm().whitespace_normal().child(approval_visible(&r.request().claim)))))
                .child(muted(i18n::text("study.resident.selected-original"))).child(muted(self.locator.clone()))
                .child(div().rounded_md().p_2().bg(rgb(ds::SURFACE)).text_sm().whitespace_normal().child(approval_visible(&self.quote))))
            .children(self.error.then(||div().text_sm().text_color(rgb(ds::DANGER)).child(i18n::text("study.resident.review-failed"))))
            .child(div().flex().gap_2().justify_end()
                .child(button("resident-claim-cancel",i18n::action("agent.cancel")).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .children(ready.then(||button("resident-claim-review",i18n::action("study.resident.claim-review")).on_click(cx.listener(|this,_,_,cx|this.prepare(cx)))))
                .children((self.review.is_some()&&!self.settled).then(||button("resident-claim-apply",i18n::action("study.resident.apply")).on_click(cx.listener(|this,_,w,cx|this.apply(w,cx))))))
    }
}
impl AgentWindow{
    /// Cheap in-memory palette availability. No library read or provider
    /// lookup in the document render path. Actual click rechecks everything.
    pub(crate) fn resident_claim_selection_available(&self,unit_id:&str,revision:Option<u64>)->bool{
        self.scheduler_ui.native_owner.resident_view.as_ref().is_some_and(|v|v.actor.is_some()&&v.references.iter().any(|r|r.unit_id==unit_id&&revision.is_none_or(|rev|r.revision==rev))&&matches!(v.phase,NativeResidentOwnerPhase::Idle|NativeResidentOwnerPhase::Working|NativeResidentOwnerPhase::NeedsSourceReview))
    }
    pub(crate) fn open_resident_claim_from_selection(&mut self,source:ClaimSource,quote:String,origin:gpui::WeakEntity<crate::Workbench>,w:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let s=&mut self.scheduler_ui;let stamp=ResidentProjectStamp::current(s).context("Select the research with an active resident Verifier")?;stamp.check(s)?;
        let p=s.assert_project()?;let research=approval_visible(&s.project_name);let runner=s.current_runner()?;
        let view=runner.native_resident_owner_view(&p)?.context("No active resident Verifier")?;
        let target=format!("{} / {}",research,approval_visible(&view.title));let actor=view.actor.context("Resident verifier not active")?;
        let (unit,rev)=match &source{ClaimSource::PdfRegion{selection}=>(selection.id.as_str(),selection.expected_revision),ClaimSource::Plaintext{selection}=>(selection.unit_id.as_str(),selection.revision)};
        let refs=view.references.into_iter().filter(|r|r.unit_id==unit&&r.revision==rev&&r.manifest_sha256.is_some()).collect::<Vec<_>>();
        anyhow::ensure!(!refs.is_empty()&&!quote.trim().is_empty()&&quote.len()<=16*1024,"Original selection outside the reviewed research references");
        let locator=match &source{ClaimSource::PdfRegion{selection}=>format!("PDF · {} {} · [{:.2}%, {:.2}%, {:.2}%, {:.2}%]",i18n::text("study.resident.page"),selection.page,selection.rect_ppm[0] as f64/10000.,selection.rect_ppm[1] as f64/10000.,selection.rect_ppm[2] as f64/10000.,selection.rect_ppm[3] as f64/10000.),ClaimSource::Plaintext{..}=>i18n::text("study.resident.selected-original").into()};
        let selected=(refs.len()==1).then_some(0);
        owned_dialog::open(w,cx,DialogSpec::new(i18n::text("study.resident.claim-title"),540.,460.).icon("agent-verifier").min_size(420.,340.),
            move|owner,w,cx|{
                w.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
                let input=cx.new(|cx|InputState::new(w,cx).auto_grow(3,6).placeholder(i18n::text("study.resident.claim-placeholder")));
                cx.observe(&input,|_,_,cx|cx.notify()).detach();
                ClaimDialog{owner,stamp,actor,source,quote,refs,selected,input,target,locator,origin,review:None,error:false,settled:false}
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod historical_settlement_presentation_tests{
    use super::*;
    fn row(sequence:u64,reason:ClaimUnavailable)->ClaimSettlementItem{
        ClaimSettlementItem{claim_id:format!("private-claim-{sequence}"),updated_sequence:sequence,reason,
            actor:ClaimActor{project_id:"private-project".into(),project_generation:1,task_id:"private-task".into(),attempt_id:"private-attempt".into(),session_epoch:"private-session".into(),coordinator_epoch:"private-coordinator".into()}}
    }
    #[test]
    fn exact_review_rows_show_only_sequence_title_and_proposed_unassessed_reason(){
        let a=row(37,ClaimUnavailable::SourceUnavailable);let b=row(59,ClaimUnavailable::DispatchUncertain);
        let text=settlement_details("Verified historical task",&[a.clone(),b.clone()]).unwrap();
        assert!(text.contains("Verified historical task")&&text.contains("37")&&text.contains("59"));
        assert!(text.contains(i18n::text("study.resident.settlement-unsubmitted"))&&text.contains(i18n::text("study.resident.settlement-uncertain")));
        assert!(!text.contains("private-"));
        assert!(settlement_details("Task",&[]).is_err());
        assert!(settlement_details("Task",&[b.clone(),a.clone()]).is_err());
        assert!(settlement_details("Task",&[a.clone(),a]).is_err());
        assert!(settlement_details("Task",&[row(37,ClaimUnavailable::InvalidReply)]).is_err());
    }
}
