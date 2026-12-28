//! Explicit, resumable local-only indexing of authenticated plain/semantic sources.
use super::*;
const STEP_BYTES: u64 = 4 * 1024 * 1024;
const STEPS_PER_SESSION: usize = 16;
const SEMANTIC_STEP_BYTES: u64 = 32 * 1024 * 1024;
const SEMANTIC_STEP_RECORDS: u32 = 10_000;
const SEMANTIC_STEPS_PER_SESSION: usize = 4;
#[derive(Default)]
pub(super) struct PlaintextIndexUi {
    queue: Option<Vec<litshop_core::PlaintextIndexCursor>>,
    semantic_queue: Option<Vec<litshop_core::SemanticIndexCursor>>,
    pdf_queue: Option<Vec<litshop_core::PdfIndexCursor>>,
    reset_review: bool,
    details_collapsed: bool,
}
impl PlaintextIndexUi {
    pub(super) fn invalidate(&mut self) {
        self.queue = None;
        self.semantic_queue = None;
        self.pdf_queue = None;
        self.reset_review = false;
        self.details_collapsed = false;
    }
    pub(super) fn set_pdf_queue(&mut self, queue: Vec<litshop_core::PdfIndexCursor>) {
        self.pdf_queue = Some(queue);
        self.reset_review = false;
    }
    pub(super) fn set_semantic_queue(&mut self, queue: Vec<litshop_core::SemanticIndexCursor>) {
        self.semantic_queue = Some(queue);
        self.reset_review = false;
    }
    pub(super) fn set_queue(&mut self, queue: Vec<litshop_core::PlaintextIndexCursor>) {
        self.queue = Some(queue);
        self.reset_review = false;
    }
}
impl Workbench {
    fn inspect_plaintext_queue(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.plaintext_index.reset_review = false;
        self.start_job(
            crate::i18n::text("reader-label.index.read-resume-job"),
            false,
            |lib, _| {
                let queue = lib.pending_plaintext_indexes()?;
                let semantic = lib.pending_semantic_indexes()?;
                let pdf = lib.pending_pdf_indexes()?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.index.pending-sources",&[("text",format!("{}",queue.len())),("semantic",format!("{}",semantic.len())),("pdf",format!("{}",pdf.len()))]),
                    plaintext_index_queue: Some(queue),
                    semantic_index_queue: Some(semantic),
                    pdf_index_queue: Some(pdf),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn continue_plaintext_queue(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let queue = self
            .plaintext_index
            .queue
            .as_ref()
            .context("先读取当前续传游标")?;
        let mut cursor = queue.first().cloned().context("没有可续传的纯文本来源")?;
        self.plaintext_index.reset_review = false;
        self.start_job(
            crate::i18n::text("reader-label.index.text-resume-job"),
            true,
            move |lib, control| {
                let mut committed = 0;
                for _ in 0..STEPS_PER_SESSION {
                    if control.cancelled() {
                        break;
                    }
                    control.report(crate::i18n::format_text("dynamic.index.plaintext-progress",&[("current",format!("{}",cursor.next_byte)),("total",format!("{}",cursor.source_bytes)),("committed",format!("{}",committed))]));
                    let p = lib.advance_plaintext_index(&cursor, STEP_BYTES)?;
                    committed += 1;
                    match p.next {
                        Some(next) => {
                            anyhow::ensure!(
                                next.next_byte > cursor.next_byte,
                                "续传游标未推进，已停止以避免空转"
                            );
                            cursor = next;
                        }
                        None => break,
                    }
                }
                let queue = lib.pending_plaintext_indexes()?;
                let message = if control.cancelled() {
                    crate::i18n::format_text("dynamic.index.plaintext-paused",&[("committed",format!("{}",committed)),("pending",format!("{}",queue.len()))])
                } else {
                    crate::i18n::format_text("dynamic.index.plaintext-result",&[("committed",format!("{}",committed)),("pending",format!("{}",queue.len()))])
                };
                Ok(jobs::Outcome {
                    message,
                    plaintext_index_queue: Some(queue),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn continue_semantic_queue(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let queue = self
            .plaintext_index
            .semantic_queue
            .as_ref()
            .context("先读取当前续传游标")?;
        let mut cursor = queue.first().cloned().context("没有可续传语义来源")?;
        self.plaintext_index.reset_review = false;
        self.start_job(
            crate::i18n::text("reader-label.index.semantic-resume-job"),
            true,
            move |lib, control| {
                let mut committed = 0;
                for _ in 0..SEMANTIC_STEPS_PER_SESSION {
                    if control.cancelled() {
                        break;
                    }
                    control.report(crate::i18n::format_text("dynamic.index.semantic-progress",&[("kind",format!("{:?}",cursor.kind)),("position",format!("{:?}",cursor.position)),("committed",format!("{}",committed))]));
                    let p = lib.advance_semantic_index(
                        &cursor,
                        SEMANTIC_STEP_BYTES,
                        SEMANTIC_STEP_RECORDS,
                    )?;
                    committed += 1;
                    match p.next {
                        Some(next) => {
                            anyhow::ensure!(
                                next.position > cursor.position,
                                "语义续传位置未推进，已停止以避免空转"
                            );
                            cursor = next;
                        }
                        None => break,
                    }
                }
                let semantic = lib.pending_semantic_indexes()?;
                let queue = lib.pending_plaintext_indexes()?;
                let message = if control.cancelled() {
                    crate::i18n::format_text("dynamic.index.semantic-paused",&[("committed",format!("{}",committed)),("pending",format!("{}",semantic.len()))])
                } else {
                    crate::i18n::format_text("dynamic.index.semantic-result",&[("committed",format!("{}",committed)),("pending",format!("{}",semantic.len()))])
                };
                Ok(jobs::Outcome {
                    message,
                    semantic_index_queue: Some(semantic),
                    plaintext_index_queue: Some(queue),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn reset_plaintext_derived(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.plaintext_index.reset_review, "请先审阅重置范围");
        self.plaintext_index.reset_review = false;
        self.start_job(
            crate::i18n::text("reader-label.index.rebuild-job"),
            false,
            |lib, _| {
                let refresh = lib.refresh_projection(true)?;
                let queue = lib.pending_plaintext_indexes()?;
                let semantic = lib.pending_semantic_indexes()?;
                let pdf = lib.pending_pdf_indexes()?;
                let safe = refresh.warnings.is_empty()
                    || lib.projection_has_only_verified_derived_source_warnings()?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.index.rebuild-result",&[("text",format!("{}",queue.len())),("semantic",format!("{}",semantic.len())),("pdf",format!("{}",pdf.len())),("warning",format!("{}",if safe {
                            crate::i18n::text("reader-label.index.originals-verified").to_owned()
                        } else {
                            crate::i18n::format_text("dynamic.index.source-warnings",&[("count",format!("{}",refresh.warnings.len()))])
                        }))]),
                    plaintext_index_queue: Some(queue),
                    semantic_index_queue: Some(semantic),
                    pdf_index_queue: Some(pdf),
                    index_changed:true,
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn render_plaintext_index(&self, cx: &mut Context<Self>) -> Option<Div> {
        let incomplete = self
            .index_status
            .as_ref()
            .is_some_and(|s| !s.source_coverage_complete);
        if !incomplete
            && self.plaintext_index.queue.is_none()
            && self.plaintext_index.semantic_queue.is_none()
            && self.plaintext_index.pdf_queue.is_none()
        {
            return None;
        }
        let busy = self.job.is_some();
        let ui = &self.plaintext_index;
        Some(div().bg(rgb(0xF5FAFE)).p_2().flex().flex_col().gap_1()
            .child(div().flex().flex_wrap().items_center().gap_2().child(muted(crate::i18n::text("ui.plaintext-index-ui.original-full-text-indexing-pdf-text-html-epub-and-subtitles-commit-atom")))
                .children((!busy).then(||button("inspect-plaintext-cursors",crate::i18n::action("inspect-plaintext-cursors")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.inspect_plaintext_queue(cx){this.report(Err(e),"");}cx.notify();}))))
                .children((!busy&&ui.queue.as_ref().is_some_and(|q|!q.is_empty())).then(||button("continue-plaintext-index",crate::i18n::action("continue-plaintext-index")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.continue_plaintext_queue(cx){this.report(Err(e),"");}cx.notify();}))))
                .children((!busy&&ui.semantic_queue.as_ref().is_some_and(|q|!q.is_empty())).then(||button("continue-semantic-index",crate::i18n::action("continue-semantic-index")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.continue_semantic_queue(cx){this.report(Err(e),"");}cx.notify();}))))
                .children((!busy&&ui.pdf_queue.as_ref().is_some_and(|q|!q.is_empty())).then(||button("continue-pdf-index",crate::i18n::action("continue-pdf-index")).on_click(cx.listener(|this,_,_,cx|{
                    let result=this.plaintext_index.pdf_queue.as_ref().and_then(|q|q.first()).cloned().context("没有 PDF 游标").and_then(|cursor|this.continue_pdf_cursor(cursor,cx));if let Err(e)=result{this.report(Err(e),"");}cx.notify();
                }))))
                .children((!busy&&(ui.queue.is_some()||ui.semantic_queue.is_some()||ui.pdf_queue.is_some())).then(||button("index-progress-collapse",if ui.details_collapsed{crate::i18n::action("index-progress-collapse-expand")}else{crate::i18n::action("index-progress-collapse")}).on_click(cx.listener(|this,_,_,cx|{this.plaintext_index.details_collapsed=!this.plaintext_index.details_collapsed;cx.notify();}))))
                .children((!busy&&!incomplete&&(ui.queue.is_some()||ui.semantic_queue.is_some()||ui.pdf_queue.is_some())).then(||button("index-progress-close",crate::i18n::action("index-progress-close")).on_click(cx.listener(|this,_,_,cx|{this.plaintext_index.invalidate();cx.notify();}))))
                .children((!busy&&(ui.queue.is_some()||ui.semantic_queue.is_some()||ui.pdf_queue.is_some())).then(||button("review-plaintext-reset",crate::i18n::action("review-plaintext-reset")).on_click(cx.listener(|this,_,_,cx|{this.plaintext_index.reset_review=!this.plaintext_index.reset_review;cx.notify();}))))
            )
            .children(ui.queue.as_ref().filter(|_|!ui.details_collapsed).map(|queue|div().flex().flex_col().gap_1().child(muted(crate::i18n::format_text("dynamic.index.text-cursors",&[("count",format!("{}",queue.len()))])))
                .children(queue.iter().take(3).map(|c|muted(crate::i18n::format_text("dynamic.index.byte-cursor",&[("id",format!("{}",c.unit_id)),("attachment",format!("{}",c.attachment_id)),("version",format!("{}",c.attachment_version)),("current",format!("{}",c.next_byte)),("total",format!("{}",c.source_bytes))]))))
                .children((queue.len()>3).then(||muted(crate::i18n::format_text("dynamic.index.more-text-cursors",&[("count",format!("{}",queue.len()-3))]))))
            ))
            .children(ui.semantic_queue.as_ref().filter(|_|!ui.details_collapsed).map(|queue|div().flex().flex_col().gap_1().child(muted(crate::i18n::format_text("dynamic.index.semantic-cursors",&[("count",format!("{}",queue.len()))])))
                .children(queue.iter().take(3).map(|c|muted(crate::i18n::format_text("dynamic.index.semantic-cursor",&[("id",format!("{}",c.unit_id)),("attachment",format!("{}",c.attachment_id)),("version",format!("{}",c.attachment_version)),("kind",format!("{:?}",c.kind)),("position",format!("{:?}",c.position))]))))
                .children((queue.len()>3).then(||muted(crate::i18n::format_text("dynamic.index.more-semantic-cursors",&[("count",format!("{}",queue.len()-3))]))))))
            .children(ui.pdf_queue.as_ref().filter(|_|!ui.details_collapsed).map(|queue|div().flex().flex_col().gap_1()
                .child(muted(crate::i18n::format_text("dynamic.index.pdf-cursors",&[("count",format!("{}",queue.len()))])))
                .children(queue.iter().take(3).map(|c|muted(crate::i18n::format_text("dynamic.index.pdf-cursor",&[("id",format!("{}",c.unit_id)),("attachment",format!("{}",c.attachment_id)),("version",format!("{}",c.attachment_version)),("page",format!("{}",c.next_page)),("total",format!("{}",c.page_count)),("strategy",format!("{}",match &c.options.ocr{Some(o)=>crate::i18n::format_text("dynamic.index.ocr-strategy",&[("languages",o.languages.join("+")),("dpi",format!("{}",o.dpi))]),None=>crate::i18n::text("reader-label.pdf.native-policy").into()}))]))))
                .children((queue.len()>3).then(||muted(crate::i18n::format_text("dynamic.index.more-pdf-cursors",&[("count",format!("{}",queue.len()-3))]))))))
            .children((ui.reset_review&&!busy).then(||div().bg(rgb(0xFFF6D9)).p_2().flex().flex_col().gap_1()
                .child(muted(crate::i18n::text("ui.plaintext-index-ui.reset-rebuilds-only-this-library-s-derived-search-indexes-previously-com")))
                .child(div().flex().gap_2().child(button("cancel-plaintext-reset",crate::i18n::action("cancel-plaintext-reset")).on_click(cx.listener(|this,_,_,cx|{this.plaintext_index.reset_review=false;cx.notify();})))
                    .child(button("confirm-plaintext-reset",crate::i18n::action("confirm-plaintext-reset")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.reset_plaintext_derived(cx){this.report(Err(e),"");}cx.notify();}))))
            ))
        )
    }
}
