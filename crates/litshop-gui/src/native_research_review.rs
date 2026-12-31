//! Direct in-process research write review. Nothing here starts a service or
//! issues a network credential. The Workbench remains the sole library writer.
use super::*;
use crate::owned_dialog::{self,DialogOwner,DialogSpec};

const TTL: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 4;
const MAX_DOCUMENT_BYTES:usize=2*1024*1024;
const MAX_DOCUMENT_ROWS:usize=32768;
const REVIEW_COLUMNS:usize=70;

pub(super) struct PendingWrite {
    request: litshop_research::NativeWriteRequest,
    reply: mpsc::SyncSender<Result<serde_json::Value>>,
    deadline: Instant,
    token: Arc<()>,
    live:Arc<AtomicBool>,
    document:Arc<ReviewDocument>,
}

impl PendingWrite {
    pub(super) fn deny(self, _reason: &str) {
        self.live.store(false,Ordering::Release);
        let _ = self.reply.try_send(Err(litshop_plugins::acp::native_research_denied()));
    }
}

// Every scalar/control survives presentation exactly; unlike a text preview
// this cannot conceal a bidi suffix or zero-width character.
pub(super) fn exact_json(value: &serde_json::Value) -> String {
    use std::fmt::Write;
    let serialized = serde_json::to_string_pretty(value).expect("JSON Value serializes");
    let mut out = String::with_capacity(serialized.len());
    for c in serialized.chars() {
        let explicit = c != '\n' && c != ' ' && (c.is_whitespace() || c.is_control() ||
            matches!(c as u32,0x00ad|0x034f|0x061c|0x115f..=0x1160|0x17b4..=0x17b5|0x180b..=0x180f|
                0x200b..=0x200f|0x202a..=0x202e|0x2060..=0x206f|0x3164|0xfe00..=0xfe0f|
                0xfeff|0xffa0|0x1bca0..=0x1bca3|0x1d173..=0x1d17a|0xe0000..=0xe007f|0xe0100..=0xe01ef));
        if explicit {
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(&mut out, "\\u{unit:04x}");
            }
        } else {
            out.push(c);
        }
    }
    debug_assert_eq!(serde_json::from_str::<serde_json::Value>(&out).ok().as_ref(), Some(value));
    out
}

pub(super) fn lines(text: &str, columns: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut row = String::new();
        let mut width = 0;
        for c in line.chars() {
            let next = if c.is_ascii() { 1 } else { 2 };
            if width + next > columns && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                width = 0;
            }
            row.push(c);
            width += next;
        }
        rows.push(row);
    }
    rows
}

fn review_fields(value:&serde_json::Value)->Vec<(String,Option<&'static str>,serde_json::Value)>{
    let known=[("action","research.write.operation"),("id","research.write.item"),("expected_revision","research.write.revision"),("old","research.write.before"),("new","research.write.after")];
    if let Some(obj)=value.as_object(){
        let mut rows=vec![];
        for (key,label) in known{if let Some(v)=obj.get(key){rows.push((key.to_owned(),Some(label),v.clone()));}}
        for (key,v) in obj {if !known.iter().any(|(k,_)|*k==key){rows.push((key.clone(),None,v.clone()));}}
        rows
    }else{vec![(String::new(),None,value.clone())]}
}
// Flatten exact proposal members into labelled fields, while preserving scalar
// types, empty arrays/objects and reversible escapes for ambiguous strings.
fn proposal_lines(value:&serde_json::Value,path:&str,out:&mut Vec<String>){
    match value {
        serde_json::Value::Object(m) if !m.is_empty()=>for(k,v)in m{
            let key=if k.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'_')&&!k.is_empty(){k.clone()}else{exact_json(&serde_json::Value::String(k.clone()))};
            proposal_lines(v,&if path.is_empty(){key}else{format!("{path} › {key}")},out);
        },
        serde_json::Value::Array(a) if !a.is_empty()=>for(i,v)in a.iter().enumerate(){proposal_lines(v,&format!("{path}[{}]",i+1),out);},
        scalar=>{
            let text=exact_json(scalar);
            out.extend(lines(&if path.is_empty(){text}else{format!("{path}: {text}")},REVIEW_COLUMNS));
        }
    }
}
#[derive(Clone,Copy)]
enum RowKind{Heading,Before,After,Data}
struct ReviewRow {kind:RowKind,text:String}
struct ReviewDocument { action:String,rows:Vec<ReviewRow> }
impl ReviewDocument {
    fn prepare(value:&serde_json::Value)->Result<Self>{
        let action=value["action"].as_str().context("native write review missing action")?.to_owned();
        let mut rows=Vec::new();let mut bytes=0usize;
        for (key,label,value) in review_fields(value){
            let heading=label.map(crate::i18n::text).map(str::to_owned)
                .unwrap_or_else(||exact_json(&serde_json::Value::String(key.clone())));
            let kind=match key.as_str(){"old"=>RowKind::Before,"new"=>RowKind::After,_=>RowKind::Heading};
            let mut details=vec![];proposal_lines(&value,"",&mut details);
            for (kind,text) in lines(&heading,REVIEW_COLUMNS).into_iter().map(|line|(kind,line))
                .chain(details.into_iter().map(|line|(RowKind::Data,line))){
                bytes=bytes.saturating_add(text.len());anyhow::ensure!(bytes<=MAX_DOCUMENT_BYTES&&rows.len()<MAX_DOCUMENT_ROWS,"native review exceeds complete display budget");
                rows.push(ReviewRow{kind,text});
            }
        }
        anyhow::ensure!(!rows.is_empty(),"native write review empty");
        Ok(Self{action,rows})
    }
}
#[derive(Clone)]
struct ReviewView{
    token:Arc<()>,deadline:Instant,live:Arc<AtomicBool>,document:Arc<ReviewDocument>,
}
impl ReviewView{
    fn current(&self)->bool{self.live.load(Ordering::Acquire)&&Instant::now()<self.deadline}
}
impl PendingWrite{
    fn view(&self)->ReviewView{ReviewView{token:self.token.clone(),deadline:self.deadline,live:self.live.clone(),document:self.document.clone()}}
    fn current(&self)->bool{self.live.load(Ordering::Acquire)&&Instant::now()<self.deadline&&self.request.is_current()}
}
struct ReviewCoverage(Vec<bool>);
impl ReviewCoverage{
    fn new(count:usize)->Self{Self(vec![false;count])}
    fn mark(&mut self,range:std::ops::Range<usize>){for i in range{if let Some(row)=self.0.get_mut(i){*row=true;}}}
    fn all(&self)->bool{!self.0.is_empty()&&self.0.iter().all(|row|*row)}
}
struct NativeWriteDialog{
    owner:DialogOwner<Workbench>,view:ReviewView,seen:ReviewCoverage,writer_ready:bool,decided:bool,error:Option<String>,
}
impl NativeWriteDialog{
    fn new(owner:DialogOwner<Workbench>,view:ReviewView,window:&mut Window,cx:&mut Context<Self>)->Self{
        let token=view.token.clone();
        let _=owner.on_closed(cx,move|this,_,cx|this.finish_research_dialog(&token,cx));
        let executor=cx.background_executor().clone();
        cx.spawn_in(window,async move|weak,cx|loop{
            executor.timer(Duration::from_millis(120)).await;
            let result=cx.update(|window,app|{
                weak.update(app,|this,cx|{
                    if !this.view.current(){window.remove_window();return false;}
                    let token=this.view.token.clone();
                    let (current,ready)=this.owner.update_entity(cx,|parent,_|(parent.research_writes.front().is_some_and(|p|Arc::ptr_eq(&p.token,&token)&&p.current()),parent.library.is_some()&&parent.job.is_none())).unwrap_or((false,false));
                    if !current{this.view.live.store(false,Ordering::Release);window.remove_window();return false;}
                    this.writer_ready=ready;
                    cx.notify();true
                })
            });
            if !matches!(result,Ok(Ok(true))){break;}
        }).detach();
        let seen=ReviewCoverage::new(view.document.rows.len());
        Self{owner,view,seen,writer_ready:false,decided:false,error:None}
    }
    fn all_seen(&self)->bool{self.seen.all()}
    fn decide(&mut self,approve:bool,window:&mut Window,cx:&mut Context<Self>){
        if approve&&(!self.view.current()||!self.all_seen()||!self.writer_ready){return;}
        let token=self.view.token.clone();
        let result=self.owner.update_entity(cx,|this,cx|{
            let result=this.decide_research_write(&token,approve,cx);
            cx.notify();result
        });
        match result{
            Ok(Ok(()))=>{self.decided=true;window.remove_window();}
            Ok(Err(error))=>{self.error=Some(format!("{error:#}"));cx.notify();}
            Err(_) =>{self.view.live.store(false,Ordering::Release);window.remove_window();}
        }
    }
}
impl Drop for NativeWriteDialog{
    fn drop(&mut self){if !self.decided{self.view.live.store(false,Ordering::Release);}}
}
impl Render for NativeWriteDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let available=self.view.current();
        let all_seen=self.all_seen();
        let writer_ready=self.writer_ready;
        let action=self.view.document.action.clone();
        div().size_full().min_h_0().flex().flex_col().gap_2().p_3().bg(rgb(design_system::SURFACE))
            .child(div().flex().items_center().gap_2().child(design_system::icon("shield",design_system::ACCENT,20.))
                .child(heading(crate::i18n::text("research.write.review"))).child(div().text_sm().truncate().child(action)))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(0xB42318)).child(e.clone())))
            .child(div().flex_1().min_h_0().w_full().border_1().border_color(rgb(BORDER)).rounded_md().p_2()
                .child(uniform_list("native-write-exact-rows",self.view.document.rows.len(),
                    cx.processor(|this:&mut Self,range:std::ops::Range<usize>,_,_|{
                        this.seen.mark(range.clone());
                        range.map(|index|{
                            let row=&this.view.document.rows[index];
                            let (bg,ink)=match row.kind{RowKind::Heading=>(0xF0F3F7,MUTED),RowKind::Before=>(0xF0F3F7,INK),RowKind::After=>(0xE4F1EA,0x176A42),RowKind::Data=>(0xFFFFFF,INK)};
                            div().w_full().h(px(20.)).bg(rgb(bg)).text_color(rgb(ink)).font_family("monospace").text_xs().child(row.text.clone())
                        }).collect::<Vec<_>>()
                    })).size_full().min_h_0()))
            .child(div().flex().items_center().gap_2().h(px(40.)).flex_shrink_0()
                .child(div().flex_1()
                    .children((available&&!all_seen).then(||muted(crate::i18n::text("workspace.review.remaining"))))
                    .children((available&&all_seen&&!writer_ready).then(||muted(crate::i18n::compact("research.write.wait")))))
                .child(div().w(px(96.)).child(design_system::action("native-write-deny","close",crate::i18n::action("agent.deny"),true)
                    .on_click(cx.listener(|this,_,window,cx|this.decide(false,window,cx)))))
                .child(div().w(px(112.)).child({
                    let button=design_system::action("native-write-confirm","check",crate::i18n::action("research.write.confirm"),true);
                    if available&&all_seen&&writer_ready{button.bg(rgb(design_system::SELECTED)).on_click(cx.listener(|this,_,window,cx|this.decide(true,window,cx)))}else{button.opacity(0.45)}
                })))
    }
}

impl Workbench {
    pub(super) fn native_research_host(&mut self) -> Option<litshop_research::ResearchHost> {
        if let Some(host) = &self.research_host {
            return Some(host.clone());
        }
        // The active local writer must have successfully opened the library.
        if self.library.is_none() || self.job.is_some() {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel::<PendingWrite>(MAX_PENDING);
        let host = match litshop_research::ResearchHost::new_with_native_writes(self.root.clone(), move |request| {
            let (reply, response) = mpsc::sync_channel(1);
            let live=Arc::new(AtomicBool::new(true));
            let document=Arc::new(ReviewDocument::prepare(request.review()).map_err(|_|litshop_plugins::acp::native_research_denied())?);
            tx.try_send(PendingWrite {
                request,
                reply,
                deadline: Instant::now() + TTL,
                token: Arc::new(()),live:live.clone(),document,
            }).map_err(|_| litshop_plugins::acp::native_research_denied())?;
            let result=response.recv_timeout(TTL).map_err(|_| anyhow!("native research review expired or closed"));
            live.store(false,Ordering::Release);
            result?
        }) {
            Ok(host) => host,
            Err(error) => {
                self.report(Err(error), "");
                return None;
            }
        };
        self.research_rx = Some(rx);
        self.research_host = Some(host.clone());
        Some(host)
    }

    pub(super) fn start_research_poll(&self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| loop {
            executor.timer(Duration::from_millis(150)).await;
            if weak.update(cx, |this, cx| {
                let mut changed = false;
                // A user may enter Research before asynchronous library open
                // completes. Attach the native host when the writer is ready.
                if this.embedded_agent.is_some() && this.research_host.is_none()
                    && this.library.is_some() && this.job.is_none()
                {
                    if let Some(host) = this.native_research_host() {
                        this.embedded_agent.as_ref().unwrap().update(cx, |agent, cx| {
                            agent.set_research_control(Some(host));
                            cx.notify();
                        });
                        changed = true;
                    }
                }
                if let Some(rx) = &this.research_rx {
                    while let Ok(pending) = rx.try_recv() {
                        if this.research_writes.len() >= MAX_PENDING {
                            pending.deny("native research review queue full");
                        } else if !pending.current() {
                            pending.deny("native research review expired");
                        } else {
                            this.research_writes.push_back(pending);
                            changed = true;
                        }
                    }
                }
                let old = this.research_writes.len();
                let mut retained = VecDeque::new();
                for pending in this.research_writes.drain(..) {
                    if !pending.current() {
                        pending.deny("native research review expired");
                    } else {
                        retained.push_back(pending);
                    }
                }
                this.research_writes = retained;
                changed |= old != this.research_writes.len();
                if changed { cx.notify(); }
            }).is_err() { break; }
        }).detach();
    }

    fn decide_research_write(&mut self, token: &Arc<()>, approve: bool, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.research_writes.front().is_some_and(|p| Arc::ptr_eq(token, &p.token)), "stale native research review");
        if approve {
            anyhow::ensure!(self.research_dialog.as_ref().is_some_and(|current|Arc::ptr_eq(current,token)),"native review dialog changed");
            self.profiles.require_current()?;
            anyhow::ensure!(self.library.is_some() && self.job.is_none(), "native library writer unavailable");
            anyhow::ensure!(self.guard_switch(cx), "save or cancel active drafts before approving");
        }
        let pending = self.research_writes.pop_front().expect("validated request");
        if !approve || !pending.current() {
            pending.deny("native research review denied or expired");
            return Ok(());
        }
        let PendingWrite { request, reply, deadline, live, .. } = pending;
        self.start_job(crate::i18n::text("research.write.job"), false, move |lib, _| {
            // Check the deadline again on the authoritative writer worker;
            // request.apply additionally revalidates lease/digest/revision.
            let result = if !live.load(Ordering::Acquire)||Instant::now() >= deadline || !request.is_current() {
                Err(litshop_plugins::acp::native_research_denied())
            } else {
                request.apply_guarded(lib,&||live.load(Ordering::Acquire)&&Instant::now()<deadline)
            };
            match result {
                Ok(value) => {
                    let _ = reply.try_send(Ok(value));
                    Ok(jobs::Outcome::message(crate::i18n::text("research.write.committed")))
                }
                Err(error) => {
                    let _ = reply.try_send(Err(if error.is::<litshop_plugins::acp::NativeResearchDenied>(){litshop_plugins::acp::native_research_denied()}else{anyhow!("{error:#}")}));
                    Err(error)
                }
            }
        }, cx)
    }

    fn finish_research_dialog(&mut self,token:&Arc<()>,cx:&mut Context<Self>){
        if self.research_dialog.as_ref().is_some_and(|t|Arc::ptr_eq(t,token)){self.research_dialog=None;}
        // Caption close is denial of this exact queued operation only.
        if self.research_writes.front().is_some_and(|p|Arc::ptr_eq(&p.token,token)){
            let _=self.decide_research_write(token,false,cx);
        }
        cx.notify();
    }
    fn open_research_dialog(&mut self,token:&Arc<()>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!self.pending_native_review(),crate::i18n::text("operation.review-first"));
        anyhow::ensure!(self.research_dialog.is_none()&&!owned_dialog::active(window,cx),"another review is open");
        let pending=self.research_writes.front().filter(|p|Arc::ptr_eq(&p.token,token)&&p.current()).context("native review expired")?;
        let view=pending.view();
        self.research_dialog=Some(token.clone());
        let result=owned_dialog::open(window,cx,DialogSpec::new(crate::i18n::text("research.write.review"),820.,620.).min_size(620.,420.),
            move|owner,window,cx|NativeWriteDialog::new(owner,view,window,cx));
        if let Err(error)=result{self.research_dialog=None;return Err(error);}
        cx.notify();Ok(())
    }
    pub(super) fn maybe_open_research_review(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.research_dialog.is_some()||owned_dialog::active(window,cx){return;}
        let Some(pending)=self.research_writes.front().filter(|p|p.current())else{return;};
        // Do not steal focus from another application/owner. The banner
        // still exposes an explicit Review action whenever the owner returns.
        if cx.active_window().is_none_or(|h|h.window_id()!=window.window_handle().window_id()){return;}
        let token=pending.token.clone();
        if self.research_dialog_attempted.as_ref().is_some_and(|t|Arc::ptr_eq(t,&token)){return;}
        self.research_dialog_attempted=Some(token.clone());
        cx.defer_in(window,move|this,window,cx|{
            if !this.pending_native_review()&&this.research_dialog.is_none()&&!owned_dialog::active(window,cx){
                if let Err(error)=this.open_research_dialog(&token,window,cx){this.report(Err(error),"");cx.notify();}
            }
        });
    }
    pub(super) fn render_research_review_banner(&self,cx:&mut Context<Self>)->Option<Div>{
        let pending=self.research_writes.front().filter(|p|p.current())?;
        let review=pending.token.clone();let deny=pending.token.clone();
        Some(div().w_full().flex_shrink_0().flex().items_center().gap_2().px_3().py_2().bg(rgb(0xFFF5E7)).border_b_1().border_color(rgb(BORDER))
            .child(design_system::icon("shield",design_system::INK,16.))
            .child(div().flex_1().min_w_0().truncate().text_sm().child(crate::i18n::text("research.write.review")))
            .child(design_system::action("native-write-review-open","folder",crate::i18n::action("workspace.review.open"),true)
                .on_click(cx.listener(move|this,_,window,cx|{let result=this.open_research_dialog(&review,window,cx);if let Err(error)=result{this.report(Err(error),"");}cx.notify();})))
            .child(design_system::action("native-write-review-deny","close",crate::i18n::action("agent.deny"),true)
                .on_click(cx.listener(move|this,_,_,cx|{let result=this.decide_research_write(&deny,false,cx);if let Err(error)=result{this.report(Err(error),"");}cx.notify();}))))
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_review_coverage_does_not_enable_skipped_rows(){
        let mut coverage=ReviewCoverage::new(8);
        assert!(!coverage.all());
        coverage.mark(0..2);coverage.mark(6..8);assert!(!coverage.all());
        coverage.mark(2..6);assert!(coverage.all());
        assert!(!ReviewCoverage::new(0).all());
    }
    #[test]
    fn owned_document_preserves_both_versions_and_future_fields(){
        let value=serde_json::json!({"action":"update_note_text","id":"item","old":{"text":"original 研究\u{202e}body"},"new":{"text":"replacement\ncomplete"},"future":{"none":null}});
        let doc=ReviewDocument::prepare(&value).unwrap();
        let text=doc.rows.iter().map(|r|r.text.as_str()).collect::<Vec<_>>().join("\n");
        assert!(text.contains("original 研究\\u202ebody")&&text.contains("replacement\\ncomplete")&&text.contains("future")&&text.contains("null"));
        assert!(doc.rows.iter().any(|r|matches!(r.kind,RowKind::Before)));
        assert!(doc.rows.iter().any(|r|matches!(r.kind,RowKind::After)));
    }
    #[test]
    fn structured_review_preserves_all_values_and_unknown_fields(){
        let value=serde_json::json!({"action":"add_note","id":"id","expected_revision":3,"old":{"a":"x"},"new":{"text":"n"},"future":{"x":null}});
        let rows=review_fields(&value);
        assert_eq!(rows.iter().map(|(k,_,_)|k.as_str()).collect::<Vec<_>>(),vec!["action","id","expected_revision","old","new","future"]);
        let recovered:serde_json::Map<String,serde_json::Value>=rows.into_iter().map(|(k,_,v)|(k,v)).collect();
        assert_eq!(serde_json::Value::Object(recovered),value);
    }
    #[test]
    fn exact_native_review_escapes_invisible_values_without_loss() {
        let value=serde_json::json!({"note":"a\u{202e}b\u{e0001}\t\n\\u202e","nested":{"\u{200b}":1}});
        let exact=exact_json(&value);
        assert_eq!(serde_json::from_str::<serde_json::Value>(&exact).unwrap(),value);
        assert!(!exact.contains('\u{202e}'));
        assert!(!exact.contains('\u{e0001}'));
        assert!(!exact.contains('\u{200b}'));
        assert_eq!(lines("long exact value",5).concat(),"long exact value");
    }
}
