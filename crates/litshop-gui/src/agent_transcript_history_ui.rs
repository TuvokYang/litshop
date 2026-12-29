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
}
fn outcome(o:Option<TurnOutcome>)->&'static str{
    i18n::text(match o{Some(TurnOutcome::Completed)=>"agent.archive.completed",Some(TurnOutcome::Cancelled)=>"agent.cancelled",Some(TurnOutcome::Failed)=>"agent.failed",Some(TurnOutcome::Interrupted)=>"agent.archive.interrupted",None=>"agent.archive.uncertain"})
}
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
fn details(r:TranscriptRecord,receipt:Option<TurnTelemetryRecord>)->Vec<String>{
    let mut out=Vec::new();safe_rows(&mut out,&format!("{} · {}",i18n::text("agent.archive.turn"),r.start.turn));
    safe_rows(&mut out,&r.start.session_epoch);
    if let Some(project)=&r.start.scope.project_id{safe_rows(&mut out,&format!("{}: {} · rev {}",i18n::text("agent.archive.project"),project,r.start.scope.project_revision.unwrap_or_default()));}
    safe_rows(&mut out,&format!("{}: {}",i18n::text("agent.archive.recorded"),stamp(r.start.started_at_unix_ms)));
    safe_rows(&mut out,&format!("{}: {}",i18n::text("agent.archive.state"),outcome(r.terminal.as_ref().map(|t|t.outcome))));
    if let Some(t)=receipt{
        let model=|v:Option<&str>|v.unwrap_or(i18n::text("agent.live.unreported")).to_owned();
        safe_rows(&mut out,&format!("{}: {} → {}",i18n::text("agent.archive.model"),model(t.config_before.model.as_deref()),model(t.config_after.model.as_deref())));
        let context=|v:Option<&litshop_plugins::turn_telemetry::ContextReceipt>|v.map(|n|format!("{} / {}",format_token_count(n.used),format_token_count(n.size))).unwrap_or_else(||i18n::text("agent.live.unreported").into());
        safe_rows(&mut out,&format!("{}: {} → {}",i18n::compact("agent.live.context"),context(t.context_before.as_ref()),context(t.context_after.as_ref())));
        for (key,n) in [("agent.metrics.read",t.statistics.tokens.read),("agent.metrics.write",t.statistics.tokens.write),("agent.metrics.read-cache",t.statistics.tokens.read_cache),("agent.metrics.write-cache",t.statistics.tokens.write_cache),("agent.metrics.input-total",t.statistics.tokens.input_total)]{safe_rows(&mut out,&format!("{}: {}",i18n::compact(key),number(n)));}
        safe_rows(&mut out,&format!("{}: {} ms · {}: {}",i18n::text("agent.archive.elapsed"),t.statistics.elapsed_ms,i18n::compact("agent.metrics.model-calls"),t.statistics.observed_model_calls));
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
        let mut s=Self{pages:vec![None],rows:vec![],next:None,detail:None,loading:None,error:false};s.page(None,cx);s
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
            anyhow::ensure!(summary.local_id==row.local_id&&summary.scope==row.scope&&summary.started_at_unix_ms==row.started_at_unix_ms,"archive identity changed");
            let receipt=summary.telemetry_id.as_deref().and_then(|id|TurnTelemetryStore::default_device().and_then(|s|s.read_exact(id,&summary.session_epoch,summary.turn)).ok())
                .filter(|v|v.local_session_id==summary.local_id&&Some(v.outcome)==summary.outcome);
            Ok(Loaded::Detail{summary,rows:details(r,receipt)})
        },cx)
    }
}
impl Render for TranscriptHistory{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let loading=self.loading.is_some();let detail=self.detail.is_some();
        let content=if let Some((_,lines))=&self.detail{
            div().flex_1().min_h_0().child(gpui::uniform_list("archive-detail",lines.len(),cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,_|{
                range.map(|i|div().h(px(22.)).px_2().w_full().text_sm().child(this.detail.as_ref().and_then(|(_,rows)|rows.get(i)).cloned().unwrap_or_default())).collect::<Vec<_>>()
            })).size_full().min_h_0())
        }else{
            div().flex_1().min_h_0().child(div().id("archive-list").size_full().overflow_y_scroll().flex().flex_col().gap_1()
                .children((self.rows.is_empty()&&!loading&&!self.error).then(||muted(i18n::text("agent.archive.empty"))))
                .children(self.rows.iter().enumerate().map(|(i,row)|{
                    let chosen=row.clone();let mut label=format!("{} · {}",stamp(row.started_at_unix_ms),epoch_label(row));
                    if let Some(project)=&row.scope.project_id{label.push_str(&format!(" · {project}"));}
                    div().id(("archive-turn",i)).px_2().py_2().border_b_1().border_color(rgb(ds::LINE)).cursor_pointer().hover(|e|e.bg(rgb(ds::HOVER))).flex().items_center().justify_between()
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1().child(div().text_sm().truncate().child(row.request_preview.clone())).child(div().text_xs().text_color(rgb(ds::MUTED)).truncate().child(label))).child(div().text_xs().text_color(rgb(ds::MUTED)).child(outcome(row.outcome)))
                    .on_click(cx.listener(move|this,_,_,cx|{if !this.loading.is_some(){this.select(chosen.clone(),cx);}}))
                })))
        };
        div().size_full().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(heading(i18n::text("agent.archive.title")))
            .children(loading.then(||muted(i18n::text("agent.archive.loading"))))
            .children(self.error.then(||muted(i18n::text("agent.archive.error"))))
            .child(content)
            .child(div().flex().items_center().gap_2()
                .children((!detail&&!loading).then(||button("archive-refresh",i18n::action("agent.refresh")).on_click(cx.listener(|this,_,_,cx|{this.pages=vec![None];this.page(None,cx);}))))
                .children(((!detail&&self.pages.len()>1)||detail).then(||button("archive-back",i18n::action("agent.back")).on_click(cx.listener(|this,_,_,cx|{if this.loading.is_some(){return;}if this.detail.take().is_some(){cx.notify();}else if this.pages.len()>1{this.pages.pop();this.page(this.pages.last().cloned().flatten(),cx);}}))))
                .children((!detail&&!loading&&self.next.is_some()).then(||button("archive-next",i18n::action("agent.archive.next")).on_click(cx.listener(|this,_,_,cx|{if let Some(cursor)=this.next.clone(){this.pages.push(Some(cursor.clone()));this.page(Some(cursor),cx);}}))))
                .child(div().flex_1())
                .child(button("archive-close",i18n::action("feedback.dismiss")).on_click(cx.listener(|_,_,window,_|window.remove_window()))))
    }
}
impl AgentWindow{
    pub(super) fn open_transcript_history(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("agent.archive.title"),780.,560.).min_size(620.,380.),move|_,_,cx|TranscriptHistory::new(cx)).map(|_|())
    }
}
