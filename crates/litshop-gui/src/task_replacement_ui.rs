//! Local `/newtask` command and owner-bound two-step replacement dialog.
//! Never sends the command to an Agent; no launch, provider, or tool grant.
use super::*;
use litshop_research::{study_runner::NativeTaskReplacementReview,study_scheduler::{TaskReplacementDraft,TaskReplacementReceipt,HandoffReference,ReplacementTaskView}};
use std::time::{Duration,Instant};

pub(super) fn replacement_command(text:&str)->bool{text.trim()=="/newtask"}
pub(in crate::agent_ui) fn reserved_replacement_command(text:&str)->bool{text.split_whitespace().next()==Some("/newtask")}
fn terminal(status:TaskStatus)->bool{matches!(status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted)}

pub(super) struct ReplacementView {
    selection:NativeSelectionStamp,head:u64,available:bool,rows:Vec<TaskReplacementReceipt>,titles:BTreeMap<String,String>,checked:Instant,
}
impl SchedulerUi {
    pub(super) fn replacement_available(&self,selection:&NativeSelectionStamp)->bool{
        self.native_owner.replacement.as_ref().is_some_and(|v|v.selection==*selection&&v.available&&self.snapshot.as_ref().is_some_and(|s|s.revision==v.head))
    }
    pub(super) fn refresh_replacement_view(&mut self)->bool{
        let Some(selection)=NativeSelectionStamp::current(self,false)else{return self.native_owner.replacement.take().is_some()};
        let Some(task)=self.selected_task().cloned()else{return self.native_owner.replacement.take().is_some()};
        let head=self.snapshot.as_ref().map_or(0,|s|s.revision);let now=Instant::now();
        if self.native_owner.replacement.as_ref().is_some_and(|v|v.selection==selection&&v.head==head&&now.saturating_duration_since(v.checked)<Duration::from_secs(2)){return false}
        let rows=self.runner.as_ref().and_then(|r|r.task_replacement_history(&task.id).ok()).unwrap_or_default();
        let available=terminal(task.status)&&task.active_run.is_none()&&self.input_action_available()
            &&!self.native_owner.manual.as_ref().is_some_and(|v|!v.worker_reaped)&&self.native_owner.pending_manual.is_none()
            &&self.assert_project().ok().zip(self.runner.as_ref()).is_some_and(|(p,r)|r.native_task_replacement_available(&p,&task.id,task.revision).unwrap_or(false));
        // Reuse alpha63's durable title projection. Never mistake stale
        // overview metadata for a new title; render reads only cached labels.
        let titles=rows.iter().flat_map(|r|[&r.old_task_id,&r.new_task_id]).filter_map(|id|self.runner.as_ref()?.permanent_task_descriptor_title(id).ok().flatten().map(|title|(id.clone(),title))).collect::<BTreeMap<_,_>>();
        let changed=self.native_owner.replacement.as_ref().is_none_or(|v|v.selection!=selection||v.head!=head||v.available!=available||v.rows!=rows||v.titles!=titles);
        self.native_owner.replacement=Some(ReplacementView{selection,head,available,rows,titles,checked:now});changed
    }
}
#[derive(Clone)]
struct RefChoice{reference:HandoffReference,label:String}
fn reference_rows(snapshot:&ProjectSnapshot)->Vec<RefChoice>{
    snapshot.references.iter().enumerate().filter_map(|(index,r)|{
        let v=r.current()?;let lit=&v.literature;
        let reference=HandoffReference{reference_id:r.id.clone(),reference_generation:v.generation,unit_id:lit.unit_id.clone(),unit_revision:lit.revision,status:v.status,doi:lit.doi.as_deref().and_then(litshop_core::identifier::normalize_doi),locator:None};
        let state=i18n::text(match v.status{ReferenceStatus::Attached=>"study.ref.attached",ReferenceStatus::Missing=>"study.ref.missing",ReferenceStatus::Detached=>"study.ref.detached"});
        let label=format!("{}. {} · {} r{}{}",index+1,approval_visible(&lit.title),state,lit.revision,reference.doi.as_ref().map(|d|format!(" · DOI {}",approval_visible(d))).unwrap_or_default());
        Some(RefChoice{reference,label})
    }).collect()
}
fn task_view_label(t:&ReplacementTaskView)->String{
    format!("{} · {} · r{}",approval_visible(t.permanent_title.as_deref().unwrap_or(&t.authored_title)),i18n::compact(status_key(t.status)),t.revision)
}
fn review_text(review:&NativeTaskReplacementReview,refs:&[RefChoice])->Result<String>{
    let p=review.preview();let mut lines=vec![
        format!("{}: {}",i18n::text("study.replacement.old"),task_view_label(&p.old)),
        format!("{}: {}",i18n::text("study.task.title"),approval_visible(&p.old.authored_title)),
        format!("{}: {}",i18n::text("study.replacement.new"),approval_visible(&p.new_title)),
        format!("{} · {} · {}",i18n::text(study_agent_roles_ui::role_key(p.role.role)),approval_visible(&p.role.name),approval_visible(review.profile_name())),
        format!("{} r{} · {} r{} · {} r{}",i18n::text("study.replacement.research-rev"),p.project_generation,i18n::text("study.replacement.schedule-rev"),p.schedule_revision,i18n::text("study.replacement.graph-rev"),p.graph_revision),
        format!("{}:\n{}",i18n::text("study.replacement.prompt"),approval_visible(&p.new_prompt)),
        format!("{}: {}",i18n::text("study.task.reason"),approval_visible(&p.reason)),
        format!("{}: {}",i18n::text("study.replacement.handoff"),approval_visible(&p.handoff.summary)),
        format!("{} ({})",i18n::text("study.task.dependencies"),p.dependencies.len()),
    ];
    lines.extend(p.dependencies.iter().map(task_view_label));
    if let Some(parent)=&p.parent{lines.push(format!("{}: {}",i18n::text("study.replacement.parent"),task_view_label(parent)));}
    lines.push(format!("{} ({})",i18n::text("study.replacement.retained-todos"),p.remaining_todos.len()));
    lines.extend(p.remaining_todos.iter().map(|t|format!("{} · {}",approval_visible(&t.title),i18n::compact(match t.status{TodoStatus::Pending=>"study.task.pending",TodoStatus::Running=>"study.task.running",TodoStatus::Done=>"study.todo.history.completed",TodoStatus::Invalidated=>"study.task.invalidated"}))));
    lines.push(format!("{} ({})",i18n::text("study.replacement.references"),p.handoff.references.len()));
    for r in &p.handoff.references{
        let row=refs.iter().find(|row|&row.reference==r).context("Reviewed replacement literature changed")?;lines.push(row.label.clone());
    }
    lines.push(i18n::text("study.replacement.no-artifacts").into());
    lines.push(i18n::text("study.replacement.limits").into());Ok(lines.join("\n\n"))
}
struct ReplacementDialog {
    owner:DialogOwner<AgentWindow>,selection:NativeSelectionStamp,title_old:String,
    title:Entity<InputState>,prompt:Entity<InputState>,reason:Entity<InputState>,summary:Entity<InputState>,
    refs:Vec<RefChoice>,selected:BTreeSet<usize>,read_limit:usize,search:Entity<InputState>,
    review:Option<NativeTaskReplacementReview>,details:String,settled:bool,error:Option<String>,
}
impl ReplacementDialog {
    fn ready(&self,cx:&App)->bool{
        let title=self.title.read(cx).value().to_string();let prompt=self.prompt.read(cx).value().to_string();let reason=self.reason.read(cx).value().to_string();let summary=self.summary.read(cx).value().to_string();
        !self.settled&&!title.trim().is_empty()&&title.chars().count()<=16&&!prompt.trim().is_empty()&&prompt.len()<=16*1024
            &&!reason.trim().is_empty()&&reason.len()<=1024&&!summary.trim().is_empty()&&summary.chars().count()<=128
    }
    fn close(&mut self,w:&mut Window,cx:&mut Context<Self>){
        self.review.take();let weak=cx.weak_entity();w.defer(cx,move|w,cx|{
            if owned_dialog::prepare_child_close(w,cx){w.remove_window();}
            else{let _=weak.update(cx,|d,cx|{d.error=Some(i18n::text("agent.settings.close-owner-unavailable").into());cx.notify();});}
        });
    }
    fn prepare(&mut self,cx:&mut Context<Self>){
        if self.review.is_some()||!self.ready(cx){return}
        let draft=TaskReplacementDraft{title:self.title.read(cx).value().to_string(),prompt:self.prompt.read(cx).value().to_string(),
            reason:self.reason.read(cx).value().to_string(),summary:self.summary.read(cx).value().to_string(),
            references:self.selected.iter().filter_map(|i|self.refs.get(*i).map(|r|r.reference.clone())).collect(),artifacts:vec![]};
        let selection=self.selection.clone();let refs=self.refs.clone();
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;anyhow::ensure!(s.input_action_available(),"Replacement review unavailable");
            let p=s.assert_project()?;
            let (id,revision)=selection.task.as_ref().context("Terminal task unavailable")?;
            let review=s.current_runner()?.review_native_task_replacement(&p,id,*revision,draft)?;
            anyhow::ensure!(review.preview().project_id==selection.project&&review.preview().project_generation==selection.generation&&review.preview().old.id==*id&&review.preview().old.revision==*revision,"Replacement preview changed");
            let details=review_text(&review,&refs)?;Ok::<_,anyhow::Error>((review,details))
        }).and_then(|r|r);
        match result{Ok((review,details))=>{self.review=Some(review);self.details=details;self.error=None;},Err(_)=>self.error=Some(i18n::text("study.replacement.review-failed").into())}cx.notify();
    }
    fn apply(&mut self,w:&mut Window,cx:&mut Context<Self>){
        let Some(review)=self.review.take()else{return};let selection=self.selection.clone();
        let result=self.owner.update_entity(cx,move|owner,cx|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;let p=s.assert_project()?;
            let receipt=s.current_runner()?.apply_native_task_replacement(&p,review,true)?;
            // Durable success is terminal. Any later refresh/navigation
            // issue is a local warning, NOT a failed operation to resend.
            s.report(Ok(()));let refreshed=s.refresh().is_ok();
            let selected=refreshed&&s.select_tree_task(&selection.root,&receipt.new_task_id);
            if !selected||s.error.is_some(){s.error=Some(i18n::text("study.replacement.committed-refresh").into());}
            cx.notify();Ok::<_,anyhow::Error>(receipt)
        }).and_then(|r|r);
        match result{Ok(_)=>{self.settled=true;self.close(w,cx);},Err(_)=>{self.settled=true;self.error=Some(i18n::text("study.replacement.apply-uncertain").into());cx.notify();}}
    }
}
impl Render for ReplacementDialog {
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let choosing=self.review.is_none()&&!self.settled;let ready=self.ready(cx);
        let query=self.search.read(cx).value().trim().to_lowercase();
        let matching=self.refs.iter().enumerate().filter(|(_,r)|query.is_empty()||r.label.to_lowercase().contains(&query)).collect::<Vec<_>>();
        let count=matching.len();
        div().size_full().min_h_0().flex().flex_col().gap_2().p_4()
            .child(div().text_sm().child(self.title_old.clone()))
            .child(muted(i18n::text("study.replacement.limits")))
            .child(div().id("replacement-owner-body").flex_1().min_h_0().min_w_0().overflow_y_scroll().flex().flex_col().gap_2()
                .children(choosing.then(||div().flex().flex_col().gap_2()
                    .child(muted(i18n::text("study.replacement.new"))).child(Input::new(&self.title))
                    .child(muted(i18n::text("study.replacement.prompt"))).child(Input::new(&self.prompt))
                    .child(muted(i18n::text("study.task.reason"))).child(Input::new(&self.reason))
                    .child(muted(i18n::text("study.replacement.handoff"))).child(Input::new(&self.summary))
                    .child(muted(format!("{} {}/16",i18n::text("study.replacement.references"),self.selected.len())))
                    .child(Input::new(&self.search))
                    .children(matching.into_iter().take(self.read_limit).map(|(i,row)|{
                        let selected=self.selected.contains(&i);let enabled=selected||self.selected.len()<16;
                        div().flex().items_center().gap_2().min_w_0()
                            .child(ds::neutral_checkbox(("replacement-reference",i),selected,enabled,i18n::text("study.replacement.references").into(),cx)
                                .when(enabled,|d|d.on_click(cx.listener(move|this,_,_,cx|{if this.review.is_none()&&!this.settled{if !this.selected.remove(&i)&&this.selected.len()<16{this.selected.insert(i);}cx.notify();}}))))
                            .child(div().flex_1().min_w_0().whitespace_normal().text_sm().child(row.label.clone()))
                    }))
                    .children((count>self.read_limit).then(||button("replacement-ref-more",i18n::action("study.native.group-read-more")).on_click(cx.listener(|this,_,_,cx|{this.read_limit=this.read_limit.saturating_add(40);cx.notify();}))))
                    .child(muted(i18n::text("study.replacement.no-artifacts")))))
                .children((!choosing).then(||div().whitespace_normal().text_sm().child(self.details.clone()))))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(e.clone())))
            .child(div().flex().justify_end().gap_2()
                .child(button("replacement-cancel",i18n::action("agent.cancel")).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .children((choosing&&ready).then(||button("replacement-review",i18n::action("study.replacement.review")).on_click(cx.listener(|this,_,_,cx|this.prepare(cx)))))
                .children((self.review.is_some()&&!self.settled).then(||button("replacement-apply",i18n::action("study.replacement.apply")).on_click(cx.listener(|this,_,w,cx|this.apply(w,cx))))))
    }
}
impl AgentWindow {
    pub(super) fn open_replacement_dialog(&mut self,selection:&NativeSelectionStamp,w:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let s=&mut self.scheduler_ui;selection.check(s)?;anyhow::ensure!(!selection.main&&s.input_action_available(),"Replacement selection unavailable");
        let p=s.assert_project()?;let snapshot=p.snapshot()?;let task=s.selected_task().cloned().context("Terminal task unavailable")?;
        anyhow::ensure!(s.runner.as_ref().context("Research schedule unavailable")?.native_task_replacement_available(&p,&task.id,task.revision)?,"{}",i18n::text("study.replacement.unavailable"));
        let refs=reference_rows(&snapshot);let selection=selection.clone();let title=s.runner.as_ref().and_then(|r|r.permanent_task_descriptor_title(&task.id).ok().flatten()).unwrap_or_else(||task.title.clone());
        let title_old=format!("{}: {} · {} · r{}",i18n::text("study.replacement.old"),approval_visible(&title),i18n::compact(status_key(task.status)),task.revision);
        owned_dialog::open(w,cx,DialogSpec::new(i18n::text("study.replacement.title"),670.,580.).min_size(500.,440.),move|owner,w:&mut Window,cx:&mut Context<ReplacementDialog>|{
            w.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
            let title=cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("study.replacement.new")));
            let prompt=cx.new(|cx|InputState::new(w,cx).auto_grow(3,6).placeholder(i18n::text("study.replacement.prompt")));
            let reason=cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("study.task.reason")));
            let summary=cx.new(|cx|InputState::new(w,cx).auto_grow(2,4).placeholder(i18n::text("study.replacement.handoff")));
            let search=cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("study.replacement.search")));
            for input in [&title,&prompt,&reason,&summary,&search]{cx.observe(input,|_,_,cx|cx.notify()).detach();}
            ReplacementDialog{owner,selection,title_old,title,prompt,reason,summary,refs,selected:BTreeSet::new(),read_limit:40,search,review:None,details:String::new(),settled:false,error:None}
        })?;Ok(())
    }
    /// Visible link to the immutable old task (or its new Pending successor).
    /// Exact IDs remain host-only click bindings; never render UUID labels.
    pub(in crate::agent_ui) fn render_replacement_links(&self,task:&StudyTask,snap:&StudySnapshot,cx:&mut Context<Self>)->Option<Div>{
        let s=&self.scheduler_ui;let selection=NativeSelectionStamp::current(s,false)?;
        let view=s.native_owner.replacement.as_ref().filter(|v|v.selection==selection&&v.head==snap.revision)?;
        if view.rows.is_empty(){return None}
        let rows=view.rows.iter().filter_map(|r|{
            let (target,caption)=if r.new_task_id==task.id{(&r.old_task_id,"study.replacement.previous")}else if r.old_task_id==task.id{(&r.new_task_id,"study.replacement.successor")}else{return None};
            let other=snap.tasks.iter().find(|t|&t.id==target)?;let mut label=format!("{}: {}",i18n::text(caption),approval_visible(view.titles.get(target).map(String::as_str).unwrap_or(&other.title)));
            if r.old_task_id==task.id{label.push_str(&format!(" · {} {}",i18n::text("study.replacement.saved-terminal"),i18n::compact(status_key(r.old_status))));}
            let id=target.clone();let selection=selection.clone();
            Some(div().id(SharedString::from(format!("replacement-history-{id}"))).flex().items_center().gap_1().text_xs().text_color(rgb(ds::MUTED)).cursor_pointer()
                .child(ds::icon("history",ds::MUTED,14.)).child(div().truncate().child(label))
                .on_click(cx.listener(move|this,_,_,cx|{if selection.check(&this.scheduler_ui).is_ok(){this.scheduler_ui.select_tree_task(&selection.root,&id);cx.notify();}})))
        }).collect::<Vec<_>>();Some(div().flex().flex_col().gap_1().children(rows))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn replacement_slash_is_exact_local_command(){assert!(replacement_command(" /newtask\n"));assert!(!replacement_command("/newtask arg"));assert!(reserved_replacement_command("/newtask arg"));assert!(!reserved_replacement_command("explain /newtask"));assert!(!reserved_replacement_command("/newtasks"));}
}
