//! Direct in-process research write review. Nothing here starts a service or
//! issues a network credential. The Workbench remains the sole library writer.
use super::*;

const TTL: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 4;

pub(super) struct PendingWrite {
    request: litshop_research::ResearchWriteRequest,
    reply: mpsc::SyncSender<Result<serde_json::Value>>,
    deadline: Instant,
    token: Arc<()>,
}

impl PendingWrite {
    pub(super) fn deny(self, _reason: &str) {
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
fn review_sections(value:&serde_json::Value,columns:usize)->Vec<Div>{
    review_fields(value).into_iter().map(|(key,label,value)|{
        let label=label.map(crate::i18n::text).map(str::to_owned).unwrap_or_else(||exact_json(&serde_json::Value::String(key)));
        let mut section=div().flex().flex_col().gap_1().py_2().border_b_1().border_color(rgb(BORDER))
            .child(div().text_xs().text_color(rgb(MUTED)).child(label));
        if let Some(obj)=value.as_object(){
            let mut body=div().flex().flex_col().gap_2().p_2().rounded_md().bg(rgb(0xffffff));
            for (k,v) in obj{body=body.child(div().text_xs().text_color(rgb(MUTED)).child(exact_json(&serde_json::Value::String(k.clone()))))
                .children(lines(&exact_json(v),columns).into_iter().map(|l|div().min_w_0().child(l)));}
            section=section.child(body);
        }else{section=section.children(lines(&exact_json(&value),columns).into_iter().map(|l|div().min_w_0().child(l)));}
        section
    }).collect()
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
        let host = match litshop_research::ResearchHost::new(self.root.clone(), move |request| {
            let (reply, response) = mpsc::sync_channel(1);
            tx.try_send(PendingWrite {
                request,
                reply,
                deadline: Instant::now() + TTL,
                token: Arc::new(()),
            }).map_err(|_| litshop_plugins::acp::native_research_denied())?;
            response.recv_timeout(TTL).map_err(|_| anyhow!("native research review expired or closed"))?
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
                        } else if pending.deadline <= Instant::now() || !pending.request.is_current() {
                            pending.deny("native research review expired");
                        } else {
                            this.research_writes.push_back(pending);
                            changed = true;
                        }
                    }
                }
                let now = Instant::now();
                let old = this.research_writes.len();
                let mut retained = VecDeque::new();
                for pending in this.research_writes.drain(..) {
                    if pending.deadline <= now || !pending.request.is_current() {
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
            anyhow::ensure!(self.library.is_some() && self.job.is_none(), "native library writer unavailable");
            anyhow::ensure!(self.guard_switch(cx), "save or cancel active drafts before approving");
        }
        let pending = self.research_writes.pop_front().expect("validated request");
        if !approve || Instant::now() >= pending.deadline || !pending.request.is_current() {
            pending.deny("native research review denied or expired");
            return Ok(());
        }
        let PendingWrite { request, reply, deadline, .. } = pending;
        self.start_job(crate::i18n::text("research.write.job"), false, move |lib, _| {
            // Check the deadline again on the authoritative writer worker;
            // request.apply additionally revalidates lease/digest/revision.
            let result = if Instant::now() >= deadline || !request.is_current() {
                Err(litshop_plugins::acp::native_research_denied())
            } else {
                request.apply(lib)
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

    pub(super) fn render_research_review(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let Some(pending) = self.research_writes.front() else { return div(); };
        let deny = pending.token.clone();
        let approve = pending.token.clone();
        let can_confirm = self.library.is_some() && self.job.is_none() && pending.deadline > Instant::now() && pending.request.is_current();
        // Account for the shell's rail and margins, and retain ALL fields.
        let width = f32::from(window.viewport_size().width) - 160.;
        let columns = ((width / 8.).floor() as usize).clamp(20, 84);
        let sections = review_sections(pending.request.review(), columns);
        div().size_full().flex().flex_col().items_center().p_4()
            .child(div().w_full().max_w(px(840.)).flex_1().min_h_0().flex().flex_col()
                .gap_3().border_1().border_color(rgb(BORDER)).rounded_lg().bg(rgb(0xffffff)).p_4()
                .child(heading(crate::i18n::text("research.write.review")))
                .child(div().text_sm().text_color(rgb(MUTED)).child(crate::i18n::text("research.write.warning")))
                .children(self.error.then(|| div().text_sm().text_color(rgb(0xa62b20)).child(self.status.clone())))
                .children((!can_confirm).then(|| div().text_sm().text_color(rgb(MUTED)).child(crate::i18n::text("research.write.wait"))))
                .child(div().id("native-research-exact-review").flex_1().min_h_0().w_full().overflow_y_scroll()
                    .flex().flex_col().p_3().border_1().border_color(rgb(BORDER)).rounded_md().bg(rgb(BG))
                    .text_sm().text_color(rgb(INK))
                    .children(sections))
                .child(div().flex().items_center().justify_end().gap_2()
                    .child(design_system::action("native-research-deny", "close", crate::i18n::action("agent.deny"), true)
                        .on_click(cx.listener(move |this,_,_,cx| {
                            if let Err(error)=this.decide_research_write(&deny,false,cx) {this.report(Err(error),"");}
                            cx.notify();
                        })))
                    .children(can_confirm.then(|| {
                        design_system::action("native-research-confirm", "check", crate::i18n::action("research.write.confirm"), true)
                            .bg(rgb(design_system::SELECTED))
                            .on_click(cx.listener(move |this,_,_,cx| {
                                if let Err(error)=this.decide_research_write(&approve,true,cx) {this.report(Err(error),"");}
                                cx.notify();
                            }))
                    }))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
