//! Owner-visible local archive, separate from remote session restore. Never
//! loads archived prompts into the live composer or grants provider access.
use super::*;
use crate::owned_dialog::{self,DialogSpec};
use litshop_plugins::turn_transcript::{TranscriptSummary,TranscriptRecord,TurnTranscriptStore};
use litshop_plugins::turn_telemetry::{TurnTelemetryRecord,TurnTelemetryStore,TurnOutcome};
use litshop_plugins::agent_telemetry::{format_token_count,format_decimal};
const PAGE:usize=24;
enum Loaded{
    Page(Vec<TranscriptSummary>),
    Detail{summary:TranscriptSummary,rows:Vec<String>},
}
struct TranscriptHistory{
    pages:Vec<Option<TranscriptSummary>>,
    rows:Vec<TranscriptSummary>,
    next:Option<TranscriptSummary>,
    detail:Option<(TranscriptSummary,Vec<String>)>,
    loading:Option<mpsc::Receiver<Result<Loaded>>>,
    error:bool,
    single:Option<TranscriptSummary>,
}
pub(super) fn outcome_key(o:Option<TurnOutcome>)->&'static str{
    match o{Some(TurnOutcome::Completed)=>"agent.archive.completed",Some(TurnOutcome::Cancelled)=>"agent.cancelled",Some(TurnOutcome::CancelledBeforeDispatch)=>"agent.cancelled-before-dispatch",Some(TurnOutcome::Failed)=>"agent.failed",Some(TurnOutcome::Interrupted)=>"agent.archive.interrupted",None=>"agent.archive.uncertain"}
}
fn outcome(o:Option<TurnOutcome>)->&'static str{i18n::text(outcome_key(o))}
fn epoch_label(row:&TranscriptSummary)->String{
    // Full IDs retained in exact selection and popup detail; abbreviated
    // opaque epoch is only a visual label, never used to load a record.
    format!("{} · {} · {} {}",row.local_id,&row.session_epoch[..8],i18n::text("agent.archive.turn"),row.turn)
}
fn stamp(ms:u64)->String{
    // Stable ISO-UTC journal times even where the system local zone differs.
    let seconds=ms/1000;
    let days=(seconds/86_400) as i64 + 719_468;
    let era=days/146_097;let doe=days-era*146_097;
    let yoe=(doe-doe/1460+doe/36_524-doe/146_096)/365;
    let mut year=yoe+era*400;let doy=doe-(365*yoe+yoe/4-yoe/100);
    let mp=(5*doy+2)/153;let day=doy-(153*mp+2)/5+1;
    let month=mp+if mp<10{3}else{-9};year+=i64::from(month<=2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",(seconds/3600)%24,(seconds/60)%60,seconds%60)
}
fn safe_rows(out:&mut Vec<String>,value:&str){
    // All characters remain literal; no markdown links, executable actions,
    // or terminal/control sequences. Virtual rows bound layout allocation.
    let mut line=String::new();let mut width=0;
    for c in value.chars(){
        if c=='\n'{out.push(std::mem::take(&mut line));width=0;continue;}
        let c=if c.is_control()&&c!='\t'{'�'}else{c};
        let w=if c.is_ascii(){1}else{2};
        if width+w>62&&!line.is_empty(){out.push(std::mem::take(&mut line));width=0;}
        width+=w;line.push(c);
    }
    out.push(line);
}
fn number(v:Option<u64>)->String{v.map(format_token_count).unwrap_or_else(||i18n::text("agent.live.unreported").into())}
fn same_turn(selected:&TranscriptSummary,current:&TranscriptSummary)->bool{
    selected.local_id==current.local_id&&selected.session_epoch==current.session_epoch&&selected.turn==current.turn
        &&selected.scope==current.scope&&selected.started_at_unix_ms==current.started_at_unix_ms
        // An in-flight record can acquire its terminal once. An already
        // terminal selection must not be silently replaced by another receipt.
        &&(selected.outcome.is_none()||(selected.outcome==current.outcome&&selected.telemetry_id==current.telemetry_id))
}
fn receipt_identity_matches(summary:&TranscriptSummary,id:&str,epoch:Option<&str>,turn:u64,local_id:&str,outcome:TurnOutcome)->bool{
    summary.telemetry_id.as_deref()==Some(id)&&epoch==Some(summary.session_epoch.as_str())
        &&turn==summary.turn&&local_id==summary.local_id&&Some(outcome)==summary.outcome
}
fn details(r:TranscriptRecord,receipt:Option<TurnTelemetryRecord>)->Vec<String>{
    let mut out=Vec::new();safe_rows(&mut out,&format!("{} · {}",i18n::text("agent.archive.turn"),r.start.turn));
    safe_rows(&mut out,&r.start.session_epoch);
    if let Some(project)=&r.start.scope.project_id{safe_rows(&mut out,&format!("{}: {} · rev {}",i18n::text("agent.archive.project"),project,r.start.scope.project_revision.unwrap_or_default()));}
    if let Some(task)=&r.start.scope.task_id{safe_rows(&mut out,&format!("{}: {}",i18n::text("study.task.identifier"),task));}
    if let Some(run)=&r.start.scope.task_attempt_id{safe_rows(&mut out,&format!("{}: {}",i18n::text("agent.archive.attempt"),run));}
    safe_rows(&mut out,&format!("{}: {}",i18n::text("study.task.started-at"),stamp(r.start.started_at_unix_ms)));
    let ended=r.terminal.as_ref().map(|t|stamp(t.ended_at_unix_ms)).unwrap_or_else(||i18n::text("agent.live.unreported").into());
    safe_rows(&mut out,&format!("{}: {}",i18n::text("study.task.ended-at"),ended));
    safe_rows(&mut out,&format!("{}: {}",i18n::text("agent.archive.state"),outcome(r.terminal.as_ref().map(|t|t.outcome))));
    if let Some(t)=receipt{
        use litshop_plugins::turn_telemetry::TokenBasis;
        let basis=match t.statistics.token_basis{
            TokenBasis::ProviderTurn=>"agent.archive.basis.provider",
            TokenBasis::ObservedModelCalls=>"agent.archive.basis.observed",
            TokenBasis::LegacyResponseUnknownScope=>"agent.metrics.reported-response",
            TokenBasis::Unreported=>"agent.live.unreported",
        };
        safe_rows(&mut out,&format!("{}: {}",i18n::text("agent.archive.token-basis"),i18n::text(basis)));
        let model=|v:Option<&str>|v.unwrap_or(i18n::text("agent.live.unreported")).to_owned();
        safe_rows(&mut out,&format!("{}: {} → {}",i18n::text("agent.archive.model"),model(t.config_before.model.as_deref()),model(t.config_after.model.as_deref())));
        let context=|v:Option<&litshop_plugins::turn_telemetry::ContextReceipt>|v.map(|n|format!("{} / {}",format_token_count(n.used),format_token_count(n.size))).unwrap_or_else(||i18n::text("agent.live.unreported").into());
        safe_rows(&mut out,&format!("{}: {} → {}",i18n::compact("agent.live.context"),context(t.context_before.as_ref()),context(t.context_after.as_ref())));
        for (key,n) in [("agent.metrics.read",t.statistics.tokens.read),("agent.metrics.write",t.statistics.tokens.write),("agent.metrics.read-cache",t.statistics.tokens.read_cache),("agent.metrics.write-cache",t.statistics.tokens.write_cache),("agent.metrics.input-total",t.statistics.tokens.input_total)]{safe_rows(&mut out,&format!("{}: {}",i18n::text(key),number(n)));}
        safe_rows(&mut out,&format!("{}: {} ms · {}: {}",i18n::text("agent.archive.elapsed"),t.statistics.elapsed_ms,i18n::compact("agent.metrics.model-calls"),t.statistics.observed_model_calls));
        let decimal=|v:Option<f64>|v.map(format_decimal).unwrap_or_else(||i18n::text("agent.live.unreported").into());
        for (key,n) in [("agent.metrics.avg-tps",t.statistics.average_tps),("agent.metrics.max-tps",t.statistics.max_tps),("agent.metrics.rpm",t.statistics.rpm)]{
            safe_rows(&mut out,&format!("{}: {}",i18n::text(key),decimal(n)));
        }
        safe_rows(&mut out,&format!("{}: {}",i18n::text("agent.metrics.cache-hit"),t.statistics.cache_hit_percent.map(|n|format!("{}%",format_decimal(n))).unwrap_or_else(||i18n::text("agent.live.unreported").into())));
        safe_rows(&mut out,&format!("{}: {}",i18n::text("agent.metrics.rounds"),t.statistics.tools.rounds.map(|n|n.to_string()).unwrap_or_else(||i18n::text("agent.live.unreported").into())));
        safe_rows(&mut out,i18n::text("agent.archive.tool-count-order"));
        for (key,c) in [("agent.metrics.provider-tools",&t.statistics.tools.provider),("agent.metrics.native-tools",&t.statistics.tools.native)]{
            safe_rows(&mut out,&format!("{}: {} / {} / {} / {} / {}",i18n::compact(key),c.started,c.completed,c.failed,c.denied,c.unresolved));
        }
        if t.statistics.tools.truncated||t.model_calls_truncated{safe_rows(&mut out,i18n::text("agent.history-truncated"));}
        if let Some(cost)=t.cost_after{safe_rows(&mut out,&format!("{}: {} {}",i18n::text("agent.archive.cost"),format_decimal(cost.amount),cost.unit));}
    }else{out.push(i18n::text("agent.archive.receipt-unavailable").into());}
    out.push(String::new());out.push(format!("── {} ──",i18n::text("agent.archive.request")));safe_rows(&mut out,&r.start.user_text);
    out.push(String::new());out.push(format!("── {} ──",i18n::text("agent.archive.response")));
    if let Some(t)=r.terminal{safe_rows(&mut out,&t.assistant_text);if t.truncated{out.push(i18n::text("agent.history-truncated").into());}}
    else{out.push(i18n::text("agent.archive.uncertain").into());}
    out
}
impl TranscriptHistory{
    fn new(cx:&mut Context<Self>)->Self{
        let mut s=Self{pages:vec![None],rows:vec![],next:None,detail:None,loading:None,error:false,single:None};s.page(None,cx);s
    }
    fn for_turn(summary:TranscriptSummary,cx:&mut Context<Self>)->Self{
        let mut s=Self{pages:vec![],rows:vec![],next:None,detail:None,loading:None,error:false,single:Some(summary.clone())};
        s.select(summary,cx);s
    }
    fn load(&mut self,work:impl FnOnce()->Result<Loaded>+Send+'static,cx:&mut Context<Self>){
        if self.loading.is_some(){return;}
        let(tx,rx)=mpsc::sync_channel(1);
        if std::thread::Builder::new().name("turn-transcript-history".into()).spawn(move||{let _=tx.send(work());}).is_err(){self.error=true;cx.notify();return;}
        self.loading=Some(rx);self.error=false;cx.notify();
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(80)).await;
            let current=weak.update(cx,|this,cx|{
                let Some(rx)=&this.loading else{return false;};
                match rx.try_recv(){
                    Ok(Ok(Loaded::Page(mut rows)))=>{this.next=if rows.len()>PAGE{rows.truncate(PAGE);rows.last().cloned()}else{None};this.rows=rows;this.detail=None;this.loading=None;cx.notify();false},
                    Ok(Ok(Loaded::Detail{summary,rows}))=>{this.detail=Some((summary,rows));this.loading=None;cx.notify();false},
                    Ok(Err(_))|Err(mpsc::TryRecvError::Disconnected)=>{this.error=true;this.loading=None;cx.notify();false},
                    Err(mpsc::TryRecvError::Empty)=>true
                }
            });
            if !matches!(current,Ok(true)){break;}
        }).detach();
    }
    fn page(&mut self,cursor:Option<TranscriptSummary>,cx:&mut Context<Self>){
        self.load(move||Ok(Loaded::Page(match TurnTranscriptStore::device_existing()?{Some(store)=>store.list_ordinary_before(PAGE+1,cursor.as_ref())?,None=>vec![]})),cx)
    }
    fn select(&mut self,row:TranscriptSummary,cx:&mut Context<Self>){
        self.load(move||{
            let r=TurnTranscriptStore::default_device()?.read(&row.session_epoch,row.turn)?;
            let summary=r.summary();
            anyhow::ensure!(same_turn(&row,&summary),"archive identity changed");
            let receipt=summary.telemetry_id.as_deref().and_then(|id|TurnTelemetryStore::default_device().and_then(|s|s.read_exact(id,&summary.session_epoch,summary.turn)).ok())
                .filter(|v|receipt_identity_matches(&summary,&v.id,v.session_epoch.as_deref(),v.turn,&v.local_session_id,v.outcome));
            Ok(Loaded::Detail{summary,rows:details(r,receipt)})
        },cx)
    }
}
impl Render for TranscriptHistory{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let loading=self.loading.is_some();let detail=self.detail.is_some();let single=self.single.is_some();
        let content=if let Some((_,lines))=&self.detail{
            div().flex_1().min_h_0().child(gpui::uniform_list("archive-detail",lines.len(),cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,_|{
                range.map(|i|div().h(px(22.)).px_2().w_full().text_sm().child(this.detail.as_ref().and_then(|(_,rows)|rows.get(i)).cloned().unwrap_or_default())).collect::<Vec<_>>()
            })).size_full().min_h_0())
        }else{
            div().flex_1().min_h_0().child(div().id("archive-list").size_full().overflow_y_scroll().flex().flex_col().gap_1()
                .children((self.rows.is_empty()&&!loading&&!self.error&&!single).then(||muted(i18n::text("agent.archive.empty"))))
                .children(self.rows.iter().enumerate().map(|(i,row)|{
                    let chosen=row.clone();let mut label=format!("{} · {}",stamp(row.started_at_unix_ms),epoch_label(row));
                    if let Some(project)=&row.scope.project_id{label.push_str(&format!(" · {project}"));}
                    div().id(("archive-turn",i)).px_2().py_2().border_b_1().border_color(rgb(ds::LINE)).cursor_pointer().hover(|e|e.bg(rgb(ds::HOVER))).flex().items_center().justify_between()
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1().child(div().text_sm().truncate().child(row.request_preview.clone())).child(div().text_xs().text_color(rgb(ds::MUTED)).truncate().child(label))).child(div().text_xs().text_color(rgb(ds::MUTED)).child(outcome(row.outcome)))
                    .on_click(cx.listener(move|this,_,_,cx|{if !this.loading.is_some(){this.select(chosen.clone(),cx);}}))
                })))
        };
        div().size_full().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .children((!single).then(||heading(i18n::text("agent.archive.title"))))
            .children(loading.then(||muted(i18n::text("agent.archive.loading"))))
            .children(self.error.then(||muted(i18n::text("agent.archive.error"))))
            .child(content)
            .child(div().flex().items_center().gap_2()
                .children((!detail&&!loading&&!single).then(||button("archive-refresh",i18n::action("agent.refresh")).on_click(cx.listener(|this,_,_,cx|{this.pages=vec![None];this.page(None,cx);}))))
                .children((!single&&((!detail&&self.pages.len()>1)||detail)).then(||button("archive-back",i18n::action("agent.back")).on_click(cx.listener(|this,_,_,cx|{if this.loading.is_some(){return;}if this.detail.take().is_some(){cx.notify();}else if this.pages.len()>1{this.pages.pop();this.page(this.pages.last().cloned().flatten(),cx);}}))))
                .children((!detail&&!loading&&self.next.is_some()).then(||button("archive-next",i18n::action("agent.archive.next")).on_click(cx.listener(|this,_,_,cx|{if let Some(cursor)=this.next.clone(){this.pages.push(Some(cursor.clone()));this.page(Some(cursor),cx);}}))))
                .children((single&&self.error&&!loading).then(||button("archive-turn-retry",i18n::action("agent.refresh")).on_click(cx.listener(|this,_,_,cx|{if let Some(s)=this.single.clone(){this.select(s,cx);}}))))
                .child(div().flex_1())
                .child(button("archive-close",i18n::action("feedback.dismiss")).on_click(cx.listener(|_,_,window,_|window.remove_window()))))
    }
}
impl AgentWindow{
    pub(super) fn open_task_turn_receipt(&mut self,summary:TranscriptSummary,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(summary.scope.project_id.is_some()&&summary.scope.task_id.is_some()&&summary.scope.task_attempt_id.as_deref()==Some(summary.local_id.as_str()),"Task archive identity missing");
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("agent.archive.turn"),680.,550.).min_size(560.,380.),move|_,_,cx|TranscriptHistory::for_turn(summary,cx)).map(|_|())
    }
    pub(super) fn open_transcript_history(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("agent.archive.title"),780.,560.).min_size(620.,380.),move|_,_,cx|TranscriptHistory::new(cx)).map(|_|())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn summary()->TranscriptSummary{
        TranscriptSummary{local_id:"attempt".into(),session_epoch:"epoch".into(),turn:2,scope:litshop_plugins::turn_transcript::TranscriptScope{
            project_id:Some("project".into()),project_revision:Some(7),task_id:Some("task".into()),task_attempt_id:Some("attempt".into())},
            started_at_unix_ms:100,outcome:Some(TurnOutcome::Completed),telemetry_id:Some("receipt".into()),request_preview:"prompt".into()}
    }
    #[test]
    fn task_archive_receipt_requires_exact_turn_epoch_run_outcome_and_id(){
        let s=summary();
        assert!(receipt_identity_matches(&s,"receipt",Some("epoch"),2,"attempt",TurnOutcome::Completed));
        assert!(!receipt_identity_matches(&s,"other",Some("epoch"),2,"attempt",TurnOutcome::Completed));
        assert!(!receipt_identity_matches(&s,"receipt",Some("prior"),2,"attempt",TurnOutcome::Completed));
        assert!(!receipt_identity_matches(&s,"receipt",None,2,"attempt",TurnOutcome::Completed));
        assert!(!receipt_identity_matches(&s,"receipt",Some("epoch"),1,"attempt",TurnOutcome::Completed));
        assert!(!receipt_identity_matches(&s,"receipt",Some("epoch"),2,"other",TurnOutcome::Completed));
        assert!(!receipt_identity_matches(&s,"receipt",Some("epoch"),2,"attempt",TurnOutcome::Cancelled));
    }
    #[test]
    fn task_archive_only_allows_same_start_to_gain_terminal(){
        let s=summary();let mut pending=s.clone();pending.outcome=None;pending.telemetry_id=None;
        assert!(same_turn(&pending,&s));
        assert!(!same_turn(&s,&pending));
        let mut other=s.clone();other.scope.task_id=Some("other".into());assert!(!same_turn(&s,&other));
        let mut other=s.clone();other.telemetry_id=Some("other".into());assert!(!same_turn(&s,&other));
        let mut other=s.clone();other.turn=3;assert!(!same_turn(&s,&other));
        assert_eq!(outcome_key(None),"agent.archive.uncertain");
        assert_eq!(outcome_key(Some(TurnOutcome::Failed)),"agent.failed");
    }
}
