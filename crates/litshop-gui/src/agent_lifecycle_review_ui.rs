//! Literal owner question review; no permission or tool authority comes from an answer.
use super::*;
use gpui_component::Disableable;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};
use litshop_plugins::lifecycle_wire::{self,OwnerAnswer};
use litshop_research::lifecycle_tools::{LifecycleBinding,LifecycleLease,QuestionReview,LifecycleEvent,LifecycleSnapshot};
use litshop_research::lifecycle_archive::{LifecycleArchive,RetainedQuestion,RetainedAttempt};

struct Pending{review:QuestionReview,live:Arc<AtomicBool>,reply:mpsc::SyncSender<Option<OwnerAnswer>>,delegated:bool}
pub(super) struct LifecycleQuestions{tx:mpsc::SyncSender<Pending>,rx:mpsc::Receiver<Pending>,pending:VecDeque<Pending>,gates:BTreeMap<String,Arc<AtomicBool>>,bindings:BTreeMap<String,LifecycleBinding>,delegated_alive:Arc<AtomicBool>,retained:Vec<RetainedQuestion>,attempts:Vec<RetainedAttempt>,scan:Option<mpsc::Receiver<Result<(Vec<RetainedQuestion>,Vec<RetainedAttempt>)>>>,next_scan:Instant,recovery:Option<mpsc::Receiver<Result<LifecycleSnapshot>>>,notice:Option<&'static str>,notice_until:Option<Instant>}
impl Default for LifecycleQuestions{fn default()->Self{let(tx,rx)=mpsc::sync_channel(4);Self{tx,rx,pending:VecDeque::new(),gates:BTreeMap::new(),bindings:BTreeMap::new(),delegated_alive:Arc::new(AtomicBool::new(true)),retained:vec![],attempts:vec![],scan:None,next_scan:Instant::now(),recovery:None,notice:None,notice_until:None}}}
fn current(p:&Pending)->bool{p.live.load(Ordering::Acquire)&&Instant::now()<p.review.deadline}
impl LifecycleQuestions{
    pub(super) fn lease(&mut self,binding:LifecycleBinding)->Result<LifecycleLease>{self.lease_with_descriptor(binding,None)}
    pub(super) fn lease_with_descriptor(&mut self,binding:LifecycleBinding,title:Option<Option<String>>)->Result<LifecycleLease>{
        anyhow::ensure!(title.is_none()||binding.task.is_some(),"Descriptor requires exact scheduled task");
        let key=binding.conversation.clone();self.cancel(&key);let gate=Arc::new(AtomicBool::new(true));self.gates.insert(key.clone(),gate.clone());self.bindings.insert(key.clone(),binding.clone());let tx=self.tx.clone();
        let mut names=lifecycle_wire::TOOLS.iter().map(|n|n.to_string()).collect::<BTreeSet<_>>();
        if title.is_some(){names.insert(lifecycle_wire::TASK_DESCRIPTOR.into());}
        let reviewer=move|review:QuestionReview,grant:&dyn Fn()->bool|{
            anyhow::ensure!(review.binding.conversation==key&&gate.load(Ordering::Acquire)&&grant(),"question no longer current");
            let (reply,rx)=mpsc::sync_channel(1);let live=Arc::new(AtomicBool::new(true));let deadline=review.deadline;
            tx.try_send(Pending{review,live:live.clone(),reply,delegated:false}).map_err(|_|anyhow::anyhow!("question review queue unavailable"))?;
            while gate.load(Ordering::Acquire)&&grant()&&Instant::now()<deadline{
                match rx.recv_timeout(Duration::from_millis(50)){
                    Ok(answer)=>{live.store(false,Ordering::Release);anyhow::ensure!(gate.load(Ordering::Acquire)&&grant()&&Instant::now()<deadline,"question interrupted");return Ok(answer);},
                    Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                }
            }
            live.store(false,Ordering::Release);anyhow::bail!("question interrupted")
        };
        if let Some(title)=title{LifecycleLease::new_task_descriptor(binding,&names,title,reviewer)}else if binding.task.is_some(){LifecycleLease::new(binding,&names,reviewer)}else{LifecycleLease::new_durable(binding,&names,LifecycleArchive::device_default()?,reviewer)}
    }
    /// Created only while approving an exact native group scope. The actual
    /// child lifecycle lease remains the sole grant; a group review is not
    /// permission to answer any future question. Revoking *future launches*
    /// must not cancel the independent already-launched child's question.
    pub(super) fn delegated_handler(&self,project:String)->litshop_research::delegated_run_policy::DelegatedQuestionHandler{
        let tx=self.tx.clone();let alive=self.delegated_alive.clone();
        Arc::new(move|review:QuestionReview,grant:&dyn Fn()->bool|{
            let binding=&review.binding;
            anyhow::ensure!(binding.project.as_deref()==Some(project.as_str())&&binding.task.is_some()
                &&binding.conversation==binding.attempt&&alive.load(Ordering::Acquire)&&grant()
                &&Instant::now()<review.deadline,"Delegated question no longer current");
            let deadline=review.deadline;let (reply,rx)=mpsc::sync_channel(1);let live=Arc::new(AtomicBool::new(true));
            tx.try_send(Pending{review,live:live.clone(),reply,delegated:true}).map_err(|_|anyhow::anyhow!("question review queue unavailable"))?;
            let result=loop{
                if !alive.load(Ordering::Acquire)||!grant()||Instant::now()>=deadline{break Err(anyhow::anyhow!("question interrupted"));}
                match rx.recv_timeout(Duration::from_millis(50)){
                    Ok(answer)=>break if alive.load(Ordering::Acquire)&&grant()&&Instant::now()<deadline{Ok(answer)}else{Err(anyhow::anyhow!("question interrupted"))},
                    Err(mpsc::RecvTimeoutError::Timeout)=>{},
                    Err(mpsc::RecvTimeoutError::Disconnected)=>break Err(anyhow::anyhow!("question interrupted")),
                }
            };
            live.store(false,Ordering::Release);result
        })
    }
    pub(super) fn cancel(&mut self,id:&str){if let Some(g)=self.gates.remove(id){g.store(false,Ordering::Release);}self.bindings.remove(id);self.pending.retain(|p|p.review.binding.conversation!=id);self.next_scan=Instant::now()+Duration::from_millis(500);}
    pub(super) fn prune_tasks(&mut self,active:impl Fn(&LifecycleBinding)->bool){let stale=self.bindings.iter().filter(|(_,b)|b.task.is_some()&&!active(b)).map(|(id,_)|id.clone()).collect::<Vec<_>>();for id in stale{self.cancel(&id);}}
    pub(super) fn poll(&mut self)->bool{let mut changed=false;if self.notice_until.is_some_and(|t|Instant::now()>=t){self.notice=None;self.notice_until=None;changed=true;}
        if let Some(rx)=&self.recovery{match rx.try_recv(){Ok(Ok(snapshot))=>{self.retained.retain(|q|q.binding!=snapshot.binding);self.recovery=None;self.notice=Some("lifecycle.recovery.saved");self.notice_until=Some(Instant::now()+Duration::from_secs(5));self.scan=None;self.next_scan=Instant::now();changed=true;},Ok(Err(_))|Err(mpsc::TryRecvError::Disconnected)=>{self.recovery=None;self.notice=Some("lifecycle.recovery.failed");self.notice_until=Some(Instant::now()+Duration::from_secs(8));self.scan=None;self.next_scan=Instant::now();changed=true;},Err(mpsc::TryRecvError::Empty)=>{}}}
        if let Some(rx)=&self.scan{match rx.try_recv(){Ok(Ok((questions,attempts)))=>{changed|=self.retained!=questions||self.attempts!=attempts;self.retained=questions;self.attempts=attempts;self.scan=None;},Ok(Err(_))|Err(mpsc::TryRecvError::Disconnected)=>{self.scan=None;self.notice=Some("lifecycle.recovery.failed");self.notice_until=Some(Instant::now()+Duration::from_secs(8));changed=true;},Err(mpsc::TryRecvError::Empty)=>{}}}
        if self.scan.is_none()&&Instant::now()>=self.next_scan{let(tx,rx)=mpsc::sync_channel(1);if std::thread::Builder::new().name("lifecycle-archive-view".into()).spawn(move||{let result=(||{if let Some(a)=LifecycleArchive::device_existing()?{Ok((a.pending_questions()?,a.retained_attempts()?))}else{Ok((vec![],vec![]))}})();let _=tx.send(result);}).is_ok(){self.scan=Some(rx);}self.next_scan=Instant::now()+Duration::from_secs(45);}
changed|self.drain_pending()}
    fn drain_pending(&mut self)->bool{let mut changed=false;while let Ok(p)=self.rx.try_recv(){if current(&p)&&(if p.delegated{self.delegated_alive.load(Ordering::Acquire)}else{self.gates.get(&p.review.binding.conversation).is_some_and(|g|g.load(Ordering::Acquire))})&&self.pending.len()<4{self.pending.push_back(p);}changed=true;}let old=self.pending.len();self.pending.retain(current);changed||old!=self.pending.len()}
    fn recover(&mut self,expected:RetainedQuestion,answer:Option<OwnerAnswer>,live:Option<LifecycleLease>)->Result<()>{
        anyhow::ensure!(self.recovery.is_none(),"local question recovery in progress");if let Some(a)=&answer{a.validate(&expected.request)?;}
        if live.is_none(){anyhow::ensure!(self.retained.contains(&expected),"retained question changed");}
        let(tx,rx)=mpsc::sync_channel(1);std::thread::Builder::new().name("lifecycle-owner-recovery".into()).spawn(move||{let result=if let Some(l)=live{(||{anyhow::ensure!(l.current_binding()?==expected.binding,"question binding changed");l.resolve_interrupted_question(&expected.review_id,answer)?;l.snapshot()})()}else{(||LifecycleArchive::device_default()?.resolve(&expected,answer))()};let _=tx.send(result);})?;self.recovery=Some(rx);Ok(())
    }
    fn decide(&mut self,review:&QuestionReview,answer:Option<OwnerAnswer>)->Result<()>{let index=self.pending.iter().position(|p|p.review.review_id==review.review_id&&p.review.binding==review.binding&&current(p)).context("question expired")?;
        if let Some(answer)=&answer{answer.validate(&review.request)?;}let p=self.pending.remove(index).unwrap();p.reply.try_send(answer).map_err(|_|anyhow::anyhow!("question interrupted"))?;Ok(())}
}
impl Drop for LifecycleQuestions{fn drop(&mut self){self.delegated_alive.store(false,Ordering::Release);for g in self.gates.values(){g.store(false,Ordering::Release);}}}
fn literal(text:&str)->String{super::semantic_tool::prose(text)}
struct QuestionDialog{recovery:Option<RetainedQuestion>,owner:DialogOwner<AgentWindow>,review:QuestionReview,live:Arc<AtomicBool>,answer:Entity<InputState>,notice:Option<String>,selected:Option<String>}
impl QuestionDialog{
    fn new(owner:DialogOwner<AgentWindow>,review:QuestionReview,live:Arc<AtomicBool>,recovery:Option<RetainedQuestion>,window:&mut Window,cx:&mut Context<Self>)->Self{
        if recovery.is_none(){let close=review.clone();let _=owner.on_closed(cx,move|this,_,cx|{let _=this.decide_lifecycle_question(&close,None);cx.notify();});}
        let answer=cx.new(|cx|InputState::new(window,cx).multi_line(true).rows(2).placeholder(i18n::text("lifecycle.question.other")));
        cx.observe(&answer,|_,_,cx|cx.notify()).detach();
        let executor=cx.background_executor().clone();cx.spawn(async move|weak,cx|loop{executor.timer(Duration::from_millis(150)).await;let still=weak.update(cx,|this,cx|{cx.notify();this.current()});if !matches!(still,Ok(true)){break;}}).detach();
        Self{recovery,owner,review,live,answer,notice:None,selected:None}
    }
    fn current(&self)->bool{self.live.load(Ordering::Acquire)&&Instant::now()<self.review.deadline}
    fn decide(&mut self,answer:Option<OwnerAnswer>,window:&mut Window,cx:&mut Context<Self>){
        if !self.current(){window.remove_window();return;}let review=self.review.clone();let recovery=self.recovery.clone();match self.owner.update_entity(cx,move|owner,cx|{let result=if let Some(expected)=recovery{owner.resolve_lifecycle_question(expected,answer)}else{owner.decide_lifecycle_question(&review,answer)};cx.notify();result}){Ok(Ok(()))=>window.remove_window(),_=>{self.notice=Some(i18n::text("workspace.review.expired").into());cx.notify();}};
    }
}
impl Render for QuestionDialog{fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
    let live=self.current();let text=self.answer.read(cx).value().to_string();let selected=self.selected.clone();let response=if !text.trim().is_empty(){Some(OwnerAnswer::Text{text})}else{selected.map(|id|OwnerAnswer::Option{id})};let enabled=live&&response.as_ref().is_some_and(|a|a.validate(&self.review.request).is_ok());
    div().size_full().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
      .child(heading(i18n::text(if self.recovery.is_some(){"lifecycle.recovery.title"}else{"lifecycle.question"})))
      .children(self.recovery.is_some().then(||muted(i18n::text("lifecycle.recovery.local"))))
      .children(self.review.binding.task.is_some().then(||muted(i18n::text("study.native.child-question"))))
      .children(self.review.binding.task.is_none().then(||div().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} {} · {}",i18n::text("agent.chat"),self.review.binding.conversation,self.review.binding.attempt))))
      .child(div().id("lifecycle-question-options").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_2()
        .child(div().text_sm().child(literal(&self.review.request.question)))
        .children(self.review.request.options.iter().enumerate().map(|(i,o)|{let id=o.id.clone();let chosen=self.selected.as_deref()==Some(id.as_str());let item=div().id(("lifecycle-choice",i)).tab_index(0).border_1().border_color(rgb(if chosen{ds::ACCENT}else{ds::LINE})).rounded_md().px_2().py_2().child(literal(&o.label));if live{item.cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER))).on_click(cx.listener(move|this,_,window,cx|{this.selected=Some(id.clone());this.answer.update(cx,|a,cx|a.set_value("",window,cx));cx.notify();}))}else{item.opacity(0.5)}})))
      .child(Input::new(&self.answer).disabled(!live))
      .children(self.notice.as_ref().map(|s|muted(s.clone())))
      .children((!live).then(||muted(i18n::text("workspace.review.expired"))))
      .child(div().flex().justify_end().gap_2().child(button("lifecycle-deny",i18n::action("agent.deny")).on_click(cx.listener(|this,_,window,cx|this.decide(None,window,cx))))
        .child(if enabled{button("lifecycle-answer",i18n::action(if self.recovery.is_some(){"lifecycle.recovery.record"}else{"lifecycle.answer"})).on_click(cx.listener(move|this,_,window,cx|{let text=this.answer.read(cx).value().to_string();let answer=if !text.trim().is_empty(){Some(OwnerAnswer::Text{text})}else{this.selected.clone().map(|id|OwnerAnswer::Option{id})};this.decide(answer,window,cx);}))}else{button("lifecycle-answer",i18n::action(if self.recovery.is_some(){"lifecycle.recovery.record"}else{"lifecycle.answer"})).opacity(0.45)}))
}}
impl AgentWindow{
    pub(super) fn lifecycle_question_current(&self,binding:&LifecycleBinding)->bool{
        if binding.task.is_some(){return self.scheduler_ui.active_lifecycle_binding(binding);}
        self.active==binding.conversation&&self.conversations.get(&binding.conversation).and_then(|c|c.research_lease.as_ref()).and_then(|l|l.lifecycle()).is_some_and(|l|l.is_live()&&l.current_binding().is_ok_and(|b|b==*binding))
    }
    fn decide_lifecycle_question(&mut self,review:&QuestionReview,answer:Option<OwnerAnswer>)->Result<()>{
        anyhow::ensure!(self.lifecycle_question_current(&review.binding),"question scope changed");self.lifecycle_questions.decide(review,answer)
    }
    pub(crate) fn webview_lifecycle_attention(&self)->bool{
        self.lifecycle_questions.pending.iter().any(|p|self.lifecycle_question_current(&p.review.binding)&&current(p))
    }
    pub(super) fn render_lifecycle_question(&self,cx:&mut Context<Self>)->Option<Div>{let p=self.lifecycle_questions.pending.iter().find(|p|self.lifecycle_question_current(&p.review.binding)&&current(p))?;let review=p.review.clone();let live=p.live.clone();let deny=review.clone();Some(div().flex().items_center().gap_2().px_3().py_2().border_b_1().border_color(rgb(ds::LINE))
        .child(div().flex_1().min_w_0().text_sm().truncate().child(literal(&review.request.question)))
        .child(button("lifecycle-open",i18n::action("lifecycle.question")).on_click(cx.listener(move|this,_,window,cx|{let result=(||{anyhow::ensure!(this.lifecycle_question_current(&review.binding)&&live.load(Ordering::Acquire)&&Instant::now()<review.deadline,"question scope changed");owned_dialog::open(window,cx,DialogSpec::new(i18n::text("lifecycle.question"),620.,480.).min_size(420.,320.),{let review=review.clone();let live=live.clone();move|owner,window,cx|QuestionDialog::new(owner,review,live,None,window,cx)}).map(|_|())})();this.report(result,cx);})))
        .child(button("lifecycle-refuse",i18n::action("agent.deny")).on_click(cx.listener(move|this,_,_,cx|{let result=this.decide_lifecycle_question(&deny,None);this.report(result,cx);}))))}
    fn interrupted_live(&self)->Option<(RetainedQuestion,LifecycleLease)>{let l=self.conversations.get(&self.active)?.research_lease.as_ref()?.lifecycle()?.clone();let s=l.snapshot().ok()?;if s.binding.task.is_some(){return None;}let id=s.pending_question?;if !matches!(s.events.last(),Some(LifecycleEvent::QuestionInterrupted{review_id}) if review_id==&id){return None;}let request=s.events.iter().find_map(|e|match e{LifecycleEvent::Question{review_id,request} if review_id==&id=>Some(request.clone()),_=>None})?;Some((RetainedQuestion{binding:s.binding,review_id:id,request},l))}
    fn resolve_lifecycle_question(&mut self,expected:RetainedQuestion,answer:Option<OwnerAnswer>)->Result<()>{let live=self.interrupted_live().and_then(|(q,l)|(q==expected).then_some(l));self.lifecycle_questions.recover(expected,answer,live)}
    pub(super) fn render_lifecycle_recovery(&self,cx:&mut Context<Self>)->Option<Div>{
        let expected=self.interrupted_live().map(|(q,_)|q).or_else(||self.lifecycle_questions.retained.first().cloned());
        let notice=self.lifecycle_questions.notice;
        if expected.is_none()&&notice.is_none(){return None;}
        Some(div().flex().items_center().gap_2().px_3().py_1().border_b_1().border_color(rgb(ds::LINE))
            .child(div().flex_1().min_w_0().text_xs().truncate().child(if let Some(q)=&expected{format!("{} · {}",i18n::text("lifecycle.recovery.title"),literal(&q.request.question))}else{notice.map(i18n::text).unwrap_or(i18n::text("lifecycle.history")).to_owned()}))
            .children(expected.filter(|_|self.lifecycle_questions.recovery.is_none()).map(|expected|button("lifecycle-recovered-question",i18n::action("lifecycle.recovery.record")).on_click(cx.listener(move|this,_,window,cx|{let expected=expected.clone();let still=this.interrupted_live().is_some_and(|(q,_)|q==expected)||this.lifecycle_questions.retained.contains(&expected);let result=(||{anyhow::ensure!(still,"retained question changed");let review=QuestionReview{binding:expected.binding.clone(),review_id:expected.review_id.clone(),request:expected.request.clone(),deadline:Instant::now()+Duration::from_secs(180)};owned_dialog::open(window,cx,DialogSpec::new(i18n::text("lifecycle.recovery.title"),620.,480.).min_size(420.,320.),move|owner,window,cx|QuestionDialog::new(owner,review,Arc::new(AtomicBool::new(true)),Some(expected),window,cx)).map(|_|())})();this.report(result,cx);}))))
            )
    }
    pub(super) fn open_lifecycle_history(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{let rows=self.lifecycle_questions.attempts.clone();owned_dialog::open(window,cx,DialogSpec::new(i18n::text("lifecycle.history"),720.,540.).min_size(460.,320.),move|_,_,_|HistoryDialog{rows,selected:None,loading:None,notice:None}).map(|_|())}

}

pub(super) struct LifecycleLaunch{pub secret_requests:bool,pub extensions:Option<litshop_research::study_extensions::FrozenExtensions>,pub binding:LifecycleBinding,pub mode:ResearchMode,pub prompt:String,pub custom_prompt:Option<String>,pub filing:project_review::ProjectBinding,pub filing_review:litshop_research::study_tools::StudyToolReview}
pub(super) fn definitions_with_secret(secret:bool)->Vec<serde_json::Value>{
    let mut definitions=lifecycle_wire::TOOLS.iter().filter_map(|n|lifecycle_wire::definition(n)).collect::<Vec<_>>();
    if secret{definitions.push(litshop_plugins::execution_secret_wire::definition());}
    definitions.sort_by(|a,b|a["name"].as_str().cmp(&b["name"].as_str()));definitions
}


fn receipt_rows(snapshot:LifecycleSnapshot)->Vec<String>{
    // History presents the same human-readable content as a live report.
    // These rows are never fed back into the agent or used for authorization.
    let mut sections=vec![format!("{} · {}",i18n::compact("agent.chat"),literal(&snapshot.binding.conversation))];
    if let Some(project)=&snapshot.binding.project{sections.push(format!("{} · {}",i18n::compact("agent.tool.study-project"),literal(project)));}
    if let Some(task)=&snapshot.binding.task{sections.push(format!("{} · {}",i18n::compact("agent.tool.todo-task"),literal(task)));}
    sections.push(literal(&snapshot.binding.attempt));
    let mut questions=std::collections::BTreeMap::new();
    for event in snapshot.events{
        use LifecycleEvent::*;
        let call=match event{
            Completion{report}=>Some(("complete",serde_json::to_value(report))),
            Descriptor{value}=>Some((litshop_plugins::lifecycle_wire::TASK_DESCRIPTOR,serde_json::to_value(value))),
            Phase{report}=>Some(("phase_report",serde_json::to_value(report))),
            Question{review_id,request}=>{
                questions.insert(review_id,request.options.clone());
                Some(("ask_question",serde_json::to_value(request)))
            }
            Answer{review_id,answer}=>{
                let body=match answer{
                    OwnerAnswer::Text{text}=>text,
                    OwnerAnswer::Option{id}=>questions.get(&review_id).and_then(|opts|opts.iter().find(|o|o.id==id)).map(|o|o.label.clone()).unwrap_or(id),
                };
                sections.push(format!("{} · {}",i18n::compact("lifecycle.answer"),literal(&body)));None
            }
            QuestionDenied{..}=>{sections.push(i18n::text("research.card.denied").into());None}
            QuestionInterrupted{..}=>{sections.push(i18n::text("agent.cancelled").into());None}
        };
        if let Some(report)=call.and_then(|(n,v)|v.ok().and_then(|v|super::semantic_tool::report(n,&v))){
            sections.push(i18n::compact(report.title).into());sections.push(report.body);sections.extend(report.lines);
        }
    }
    sections.into_iter().flat_map(|s|crate::native_research_review::lines(&s,74)).collect()
}
struct HistoryDialog{rows:Vec<RetainedAttempt>,selected:Option<Vec<String>>,loading:Option<mpsc::Receiver<Result<Vec<String>>>>,notice:Option<&'static str>}
impl HistoryDialog{
    fn read_receipt(&mut self,binding:LifecycleBinding,cx:&mut Context<Self>){if self.loading.is_some(){return;}let(tx,rx)=mpsc::sync_channel(1);if std::thread::Builder::new().name("lifecycle-receipt-read".into()).spawn(move||{let _=tx.send(LifecycleArchive::device_default().and_then(|a|a.inspect(&binding)).map(receipt_rows));}).is_err(){self.notice=Some("lifecycle.recovery.failed");cx.notify();return;}self.loading=Some(rx);self.notice=None;let executor=cx.background_executor().clone();cx.spawn(async move|weak,cx|loop{executor.timer(Duration::from_millis(80)).await;let result=weak.update(cx,|this,cx|{let Some(rx)=&this.loading else{return false;};match rx.try_recv(){Ok(Ok(s))=>{this.selected=Some(s);this.loading=None;cx.notify();false},Ok(Err(_))|Err(mpsc::TryRecvError::Disconnected)=>{this.notice=Some("lifecycle.recovery.failed");this.loading=None;cx.notify();false},Err(mpsc::TryRecvError::Empty)=>true}});if !matches!(result,Ok(true)){break;}}).detach();}
}
impl Render for HistoryDialog{fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
    let content=if let Some(rows)=&self.selected{div().flex_1().min_h_0().child(gpui::uniform_list("lifecycle-receipt",rows.len(),cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,_|range.map(|i|div().h(px(20.)).w_full().font_family("monospace").text_xs().child(this.selected.as_ref().and_then(|rows|rows.get(i)).cloned().unwrap_or_default())).collect::<Vec<_>>())).size_full().min_h_0())}else{div().flex_1().min_h_0().child(div().id("lifecycle-history-list").h_full().overflow_y_scroll().flex().flex_col().gap_1().children(self.rows.iter().enumerate().map(|(i,r)|{let binding=r.binding.clone();let label=format!("{} · {} · {}",&binding.attempt[..8],r.event_count,i18n::text(match r.outcome{Some(lifecycle_wire::CompletionOutcome::Completed)=>"lifecycle.outcome.completed",Some(lifecycle_wire::CompletionOutcome::Failed)=>"lifecycle.outcome.failed",Some(lifecycle_wire::CompletionOutcome::Blocked)=>"lifecycle.outcome.blocked",None=>if r.question_pending{"lifecycle.recovery.title"}else{"lifecycle.history"}}));div().id(("lifecycle-history-row",i)).px_2().py_2().border_b_1().border_color(rgb(ds::LINE)).cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER))).child(label).on_click(cx.listener(move|this,_,_,cx|this.read_receipt(binding.clone(),cx)))})))};
    div().size_full().flex().flex_col().p_3().gap_2().child(heading(i18n::text("lifecycle.history"))).child(muted(i18n::text("lifecycle.recovery.local"))).children(self.notice.map(|k|muted(i18n::text(k)))).child(content).child(div().flex().justify_end().gap_2().children(self.selected.is_some().then(||button("lifecycle-history-back",i18n::action("agent.back")).on_click(cx.listener(|this,_,_,cx|{this.selected=None;cx.notify();})))).child(button("lifecycle-history-close",i18n::action("agent.cancel")).on_click(cx.listener(|_,_,window,_|window.remove_window()))))
}}


#[cfg(test)]
mod delegated_question_tests{
    use super::*;
    fn review(project:&str,task:Option<&str>,attempt:&str)->QuestionReview{
        QuestionReview{binding:LifecycleBinding{project:Some(project.into()),task:task.map(str::to_owned),conversation:attempt.into(),attempt:attempt.into()},
            review_id:format!("review-{attempt}"),request:lifecycle_wire::QuestionRequest{question:"Which approach?".into(),options:vec![
                lifecycle_wire::QuestionOption{id:"a".into(),label:"A".into()},
                lifecycle_wire::QuestionOption{id:"b".into(),label:"B".into()}]},deadline:Instant::now()+Duration::from_secs(3)}
    }
    fn wait_pending(queue:&mut LifecycleQuestions){
        let deadline=Instant::now()+Duration::from_secs(2);
        while queue.pending.is_empty()&&Instant::now()<deadline{queue.drain_pending();std::thread::sleep(Duration::from_millis(10));}
        assert_eq!(queue.pending.len(),1);
    }
    #[test]
    fn delegated_question_requires_exact_project_task_and_explicit_owner_answer(){
        let mut queue=LifecycleQuestions::default();
        let handler=queue.delegated_handler("project-a".into());
        assert!(handler(review("project-b",Some("task"),"foreign"),&||true).is_err());
        assert!(handler(review("project-a",None,"ordinary"),&||true).is_err());
        assert!(handler(review("project-a",Some("task"),"denied"),&||false).is_err());
        let question=review("project-a",Some("task"),"run");
        let submitted=question.clone();
        let worker=std::thread::spawn(move||handler(submitted,&||true));
        wait_pending(&mut queue);
        assert!(queue.pending.front().unwrap().delegated);
        assert_eq!(queue.pending.front().unwrap().review.binding,question.binding);
        let mut unrelated=question.clone();unrelated.binding.attempt="other".into();
        assert!(queue.decide(&unrelated,Some(OwnerAnswer::Option{id:"a".into()})).is_err());
        assert!(queue.decide(&question,Some(OwnerAnswer::Option{id:"invalid".into()})).is_err());
        let answer=OwnerAnswer::Option{id:"b".into()};
        queue.decide(&question,Some(answer.clone())).unwrap();
        assert_eq!(worker.join().unwrap().unwrap(),Some(answer));
        assert!(queue.pending.is_empty());
    }
    #[test]
    fn revoked_delegated_question_cannot_accept_late_owner_answer(){
        let mut queue=LifecycleQuestions::default();let handler=queue.delegated_handler("project-a".into());
        let grant=Arc::new(AtomicBool::new(true));let worker_grant=grant.clone();
        let question=review("project-a",Some("task"),"run");let submitted=question.clone();
        let worker=std::thread::spawn(move||handler(submitted,&||worker_grant.load(Ordering::Acquire)));
        wait_pending(&mut queue);grant.store(false,Ordering::Release);
        assert!(worker.join().unwrap().is_err());
        queue.drain_pending();assert!(queue.pending.is_empty());
        assert!(queue.decide(&question,Some(OwnerAnswer::Option{id:"a".into()})).is_err());
    }
}
