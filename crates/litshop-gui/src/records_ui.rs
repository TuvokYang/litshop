//! Reviewed independent note/annotation mutations. Exact record and unit
//! revision are rechecked by the sole writer; original sources never edited.
use super::*;
use gpui::AnyElement;
use litshop_core::{Annotation, Note};

#[derive(Clone)]
enum Record {
    Annotation(Annotation),
    Note(Note),
}
#[derive(Clone)]
enum Change {
    EditAnnotation { text: String, comment: String },
    EditNote { text: String },
    RestoreNote { historical_revision: u64 },
    Remove,
}
#[derive(Clone)]
pub struct RecordPlan {
    unit: String,
    revision: u64,
    record: Record,
    change: Change,
}
pub struct RecordUi {
    editor: Option<(String, u64, Record)>,
    text: Entity<InputState>,
    comment: Entity<InputState>,
    history_id: Entity<InputState>,
    review: Option<RecordPlan>,
}
impl RecordUi {
    pub fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        Self {
            editor: None,
            text: cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(true)
                    .rows(4)
                    .placeholder(crate::i18n::text("ui.main.independent-annotation-text"))
            }),
            comment: cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(true)
                    .rows(4)
                    .placeholder(crate::i18n::text("ui.records-ui.annotation-comment"))
            }),
            history_id: cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.records-ui.full-historical-note-uuid"))),
            review: None,
        }
    }
    pub fn active(&self) -> bool {
        self.editor.is_some() || self.review.is_some()
    }
    pub fn clear(&mut self) {
        self.editor = None;
        self.review = None;
    }
}
fn snippet(text: &str) -> String {
    let shown = text.chars().take(300).collect::<String>();
    if shown.len() < text.len() {
        crate::i18n::format_text("dynamic.record.preview-truncated",&[("text",format!("{shown}"))])
    } else if shown.is_empty() {
        "（空）".into()
    } else {
        shown
    }
}

fn annotation_row_matches(selected: Option<&str>, displayed: &UnitManifest, live: &UnitManifest, unit: &str, revision: u64, record: &Annotation) -> bool {
    selected == Some(unit) && !displayed.deleted && displayed.id == unit
        && displayed.revision == revision && displayed == live
        && displayed.annotations.iter().any(|a| a == record)
}

impl Workbench {
    fn start_annotation_edit(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.records.active() && self.guard_switch(cx),
            "先处理未完成的草稿或审阅"
        );
        let unit = self.selected_id()?;
        let m = self.item.as_ref().context("文献未打开")?;
        let a = m
            .annotations
            .iter()
            .find(|a| a.id == id)
            .context("批注已变化")?
            .clone();
        self.records
            .text
            .update(cx, |s, cx| s.set_value(a.text.clone(), window, cx));
        self.records
            .comment
            .update(cx, |s, cx| s.set_value(a.comment.clone(), window, cx));
        self.records.editor = Some((unit, m.revision, Record::Annotation(a)));
        Ok(())
    }
    pub fn start_plain_note_edit(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.records.active() && self.guard_switch(cx),
            "先处理未完成的草稿或审阅"
        );
        let unit = self.selected_id()?;
        let m = self.item.as_ref().context("文献未打开")?;
        let n = m
            .notes
            .iter()
            .find(|n| n.id == id && n.document.is_none())
            .context("笔记已变化或不是纯文本")?
            .clone();
        self.records
            .text
            .update(cx, |s, cx| s.set_value(n.text.clone(), window, cx));
        self.records.editor = Some((unit, m.revision, Record::Note(n)));
        Ok(())
    }
    fn review_record_edit(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let (unit, revision, record) = self.records.editor.clone().context("尚未编辑独立记录")?;
        anyhow::ensure!(
            self.selected_id()? == unit
                && self.item.as_ref().is_some_and(|m| m.revision == revision),
            "文献修订已变化，取消并重新编辑"
        );
        let text = self.records.text.read(cx).value().to_string();
        let change = match &record {
            Record::Annotation(a) => {
                let comment = self.records.comment.read(cx).value().to_string();
                anyhow::ensure!(
                    !text.trim().is_empty() || !comment.trim().is_empty() || !a.anchor.is_null(),
                    "批注不可完全为空"
                );
                anyhow::ensure!(text != a.text || comment != a.comment, "没有改动");
                Change::EditAnnotation { text, comment }
            }
            Record::Note(n) => {
                anyhow::ensure!(!text.trim().is_empty(), "笔记不可全空，移除请显式审阅");
                anyhow::ensure!(text != n.text, "没有改动");
                Change::EditNote { text }
            }
        };
        self.records.review = Some(RecordPlan {
            unit,
            revision,
            record,
            change,
        });
        Ok(())
    }
    fn review_record_remove(&mut self, id: &str, note: bool, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            !self.records.active() && self.guard_switch(cx),
            "先处理未完成的草稿或审阅"
        );
        let unit = self.selected_id()?;
        let m = self.item.as_ref().context("文献未打开")?;
        let record = if note {
            Record::Note(
                m.notes
                    .iter()
                    .find(|n| n.id == id)
                    .context("笔记已变化")?
                    .clone(),
            )
        } else {
            Record::Annotation(
                m.annotations
                    .iter()
                    .find(|a| a.id == id)
                    .context("批注已变化")?
                    .clone(),
            )
        };
        self.records.review = Some(RecordPlan {
            unit,
            revision: m.revision,
            record,
            change: Change::Remove,
        });
        Ok(())
    }
    pub fn review_note_restore(
        &mut self,
        note_id: &str,
        historical_revision: u64,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.records.active() && self.guard_switch(cx),
            "先处理未完成的草稿或审阅"
        );
        let unit = self.selected_id()?;
        let revision = self.item.as_ref().context("文献未打开")?.revision;
        let historical = self.lib()?.load_revision(&unit, historical_revision)?;
        let note = historical
            .notes
            .into_iter()
            .find(|n| n.id == note_id)
            .context("指定历史修订没有此笔记")?;
        self.records.review = Some(RecordPlan {
            unit,
            revision,
            record: Record::Note(note),
            change: Change::RestoreNote {
                historical_revision,
            },
        });
        Ok(())
    }
    fn confirm_record_review(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let plan = self.records.review.clone().context("先审阅改动")?;
        anyhow::ensure!(self.selected_id()? == plan.unit, "文献选择已变化");
        if let Change::EditAnnotation { text, comment } = &plan.change {
            anyhow::ensure!(
                self.records.text.read(cx).value().as_str() == text
                    && self.records.comment.read(cx).value().as_str() == comment,
                "草稿审阅后变化，请重新审阅"
            );
        }
        if let Change::EditNote { text } = &plan.change {
            anyhow::ensure!(
                self.records.text.read(cx).value().as_str() == text,
                "草稿审阅后变化，请重新审阅"
            );
        }
        self.start_job(crate::i18n::text("reader-label.record.commit-job"),false,move |lib,_|{
            let m=lib.load(&plan.unit)?;
            anyhow::ensure!(!m.deleted && m.revision==plan.revision,"文献修订已变化，请重新审阅");
            match (&plan.record,&plan.change) {
                (Record::Annotation(old), change)=>{
                    anyhow::ensure!(m.annotations.iter().any(|a|a==old),"批注内容或身份已变化");
                    match change {
                        Change::EditAnnotation{text,comment}=>{
                            anyhow::ensure!(m.attachments.iter().any(|a|a.id==old.attachment_id&&a.version==old.attachment_version),"批注原始附件版本已变化");
                            lib.update_annotation(&plan.unit,&old.id,AnnotationInput{
                                attachment_id:old.attachment_id.clone(),kind:old.kind.clone(),
                                text:text.clone(),comment:comment.clone(),page:old.page,timestamp_ms:old.timestamp_ms,
                                anchor:old.anchor.clone(),color:old.color.clone(),
                            })?;
                            Ok(jobs::Outcome{clear_record_review:true,message:crate::i18n::text("reader-label.record.annotation-updated").into(),..Default::default()})
                        }
                        Change::EditNote{..}|Change::RestoreNote{..}=>Err(anyhow!("不支持的批注改动")),
                        Change::Remove=>{
                            lib.remove_annotation(&plan.unit,&old.id)?;
                            Ok(jobs::Outcome{clear_record_review:true,message:crate::i18n::text("reader-label.record.annotation-removed").into(),..Default::default()})
                        }
                    }
                }
                (Record::Note(old),Change::EditNote{text})=>{
                    anyhow::ensure!(old.document.is_none()&&m.notes.iter().any(|n|n==old),"纯文本笔记内容或身份已变化");
                    lib.update_note(&plan.unit,&old.id,text)?;
                    Ok(jobs::Outcome{clear_record_review:true,message:crate::i18n::text("reader-label.record.note-updated").into(),..Default::default()})
                }
                (Record::Note(old),Change::RestoreNote{historical_revision})=>{
                    let history=lib.load_revision(&plan.unit,*historical_revision)?;
                    anyhow::ensure!(history.notes.iter().any(|n|n==old),"历史笔记身份或内容变化");
                    lib.restore_note_revision(&plan.unit,&old.id,*historical_revision,plan.revision)?;
                    Ok(jobs::Outcome{clear_record_review:true,note_history:Some((old.id.clone(),lib.note_history(&plan.unit,&old.id)?)),message:crate::i18n::text("reader-label.record.note-restored").into(),..Default::default()})
                }
                (Record::Note(old),Change::Remove)=>{
                    anyhow::ensure!(m.notes.iter().any(|n|n==old),"笔记内容或身份已变化");
                    lib.remove_note(&plan.unit,&old.id)?;
                    Ok(jobs::Outcome{clear_record_review:true,note_history:Some((old.id.clone(),lib.note_history(&plan.unit,&old.id)?)),message:crate::i18n::text("reader-label.record.note-removed").into(),..Default::default()})
                }
                _=>Err(anyhow!("不支持的记录改动")),
            }
        },cx)
    }
    fn verify_annotation_row(&self, unit: &str, revision: u64, record: &Annotation) -> Result<()> {
        let displayed = self.item.as_ref().context(crate::i18n::text("annotation-row-stale"))?;
        let live = self.lib()?.load(unit)?;
        anyhow::ensure!(
            annotation_row_matches(self.selected.as_deref(), displayed, &live, unit, revision, record),
            "{}", crate::i18n::text("annotation-row-stale")
        );
        Ok(())
    }
    pub fn annotation_record_buttons(&self, item: &UnitManifest, record: &Annotation, cx: &mut Context<Self>) -> Div {
        let id = record.id.clone();
        let remove = id.clone();
        let unit = item.id.clone();
        let remove_unit = unit.clone();
        let revision = item.revision;
        let edit_record = record.clone();
        let remove_record = record.clone();
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                button(
                    SharedString::from(format!("edit-annotation-{id}")),
                    crate::i18n::action("edit-annotation"),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Err(e) = this.verify_annotation_row(&unit, revision, &edit_record).and_then(|_| this.start_annotation_edit(&id, window, cx)) {
                        this.report(Err(e), "");
                    }
                    cx.notify();
                })),
            )
            .child(
                button(
                    SharedString::from(format!("remove-annotation-{remove}")),
                    crate::i18n::action("remove-annotation"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = this.verify_annotation_row(&remove_unit, revision, &remove_record).and_then(|_| this.review_record_remove(&remove, false, cx)) {
                        this.report(Err(e), "");
                    }
                    cx.notify();
                })),
            )
    }
    pub fn note_remove_button(&self, unit: String, revision: u64, id: String, digest: String, cx: &mut Context<Self>) -> AnyElement {
        crate::design_system::action(SharedString::from(format!("remove-note-{id}")),"trash",crate::i18n::action("remove-note"),false)
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Err(e) = this.verify_note_list_edit(&unit, revision, &id, &digest).and_then(|_| this.review_record_remove(&id, true, cx)) {
                this.report(Err(e), "");
            }
            cx.notify();
        }))
        .into_any_element()
    }
    pub fn historical_note_lookup(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(&self.records.history_id).disabled(self.job.is_some()))
            .child(
                button("history-note-id", crate::i18n::action("history-note-id")).on_click(cx.listener(
                    |this, _, _, cx| {
                        let id = this.records.history_id.read(cx).value().trim().to_owned();
                        let result = (|| {
                            anyhow::ensure!(
                                id.len() == 36
                                    && id.bytes().enumerate().all(|(i, b)| {
                                        if [8, 13, 18, 23].contains(&i) {
                                            b == b'-'
                                        } else {
                                            b.is_ascii_hexdigit()
                                        }
                                    }),
                                "请输入完整笔记 UUID"
                            );
                            this.load_note_history(id, cx)
                        })();
                        if let Err(e) = result {
                            this.report(Err(e), "");
                        }
                        cx.notify();
                    },
                )),
            )
    }
    pub fn render_record_workbench(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("independent-record-review")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading(crate::i18n::text("ui.records-ui.independent-notes-and-annotations")))
            .children(self.render_record_editor(cx))
            .children(self.render_record_review(cx))
            .into_any_element()
    }
    pub fn render_record_editor(&self, cx: &mut Context<Self>) -> Option<Div> {
        let busy = self.job.is_some();
        let (unit, rev, a) = self.records.editor.as_ref()?;
        if self.selected.as_ref() != Some(unit) {
            return None;
        }
        let is_annotation = matches!(a, Record::Annotation(_));
        let title = if is_annotation {
            "编辑独立批注"
        } else {
            "编辑独立纯文本笔记"
        };
        let detail = match a {
            Record::Annotation(a) => crate::i18n::format_text("dynamic.record.annotation-edit",&[("id",format!("{}",a.id)),("revision",format!("{rev}")),("version",format!("{}",a.attachment_version))]),
            Record::Note(n) => crate::i18n::format_text("dynamic.record.note-edit",&[("id",format!("{}",n.id)),("revision",format!("{rev}"))]),
        };
        Some(
            card()
                .child(heading(title))
                .child(muted(detail))
                .child(muted(crate::i18n::text("ui.records-ui.text")))
                .child(Input::new(&self.records.text).disabled(busy))
                .children(is_annotation.then(|| {
                    div()
                        .child(muted(crate::i18n::text("ui.records-ui.description")))
                        .child(Input::new(&self.records.comment).disabled(busy))
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            button("review-record-edit", crate::i18n::action("review-record-edit")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Err(e) = this.review_record_edit(cx) {
                                        this.report(Err(e), "");
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            button("discard-record-edit", crate::i18n::action("discard-record-edit")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if this.job.is_none() {
                                        this.records.clear();
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                ),
        )
    }
    pub fn render_record_review(&self, cx: &mut Context<Self>) -> Option<Div> {
        let plan = self.records.review.as_ref()?;
        if self.selected.as_ref() != Some(&plan.unit) {
            return None;
        }
        let mut out = card()
            .bg(rgb(0xFFF6D9))
            .child(heading(crate::i18n::text("ui.records-ui.review-independent-record-changes")))
            .child(muted(crate::i18n::format_text("dynamic.record.commit-review",&[("revision",format!("{}",plan.revision))])));
        match (&plan.record, &plan.change) {
            (Record::Annotation(a), Change::EditAnnotation { text, comment }) => {
                out = out
                    .child(muted(crate::i18n::format_text("dynamic.record.old-text",&[("text",format!("{}",snippet(&a.text)))])))
                    .child(muted(crate::i18n::format_text("dynamic.record.new-text",&[("text",format!("{}",snippet(text)))])))
                    .child(muted(crate::i18n::format_text("dynamic.record.old-comment",&[("comment",format!("{}",snippet(&a.comment)))])))
                    .child(muted(crate::i18n::format_text("dynamic.record.new-comment",&[("comment",format!("{}",snippet(comment)))])));
            }
            (Record::Annotation(a), Change::Remove) => {
                out = out
                    .child(muted(crate::i18n::format_text("dynamic.record.annotation-remove",&[("id",format!("{}",a.id))])))
                    .child(snippet(&a.text));
            }
            (Record::Note(n), Change::EditNote { text }) => {
                out = out
                    .child(muted(crate::i18n::format_text("dynamic.record.old-note",&[("note",format!("{}",snippet(&n.text)))])))
                    .child(muted(crate::i18n::format_text("dynamic.record.new-note",&[("note",format!("{}",snippet(text)))])));
            }
            (
                Record::Note(n),
                Change::RestoreNote {
                    historical_revision,
                },
            ) => {
                out=out.child(muted(crate::i18n::format_text("dynamic.record.note-restore",&[("revision",format!("{historical_revision}")),("id",format!("{}",n.id))]))).child(snippet(&n.text));
            }
            (Record::Note(n), Change::Remove) => {
                out = out
                    .child(muted(crate::i18n::format_text("dynamic.record.note-remove",&[("id",format!("{}",n.id))])))
                    .child(snippet(&n.text));
            }
            _ => {}
        }
        Some(
            out.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        button("record-confirm", crate::i18n::action("record-confirm")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.confirm_record_review(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("record-review-cancel", crate::i18n::action("record-review-cancel")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if this.job.is_none() {
                                    this.records.review = None;
                                }
                                cx.notify();
                            },
                        )),
                    ),
            ),
        )
    }
}

#[cfg(test)]
mod annotation_row_tests {
    use super::*;
    #[test]
    fn same_revision_annotation_substitution_refused() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let mut lib = Library::open(temporary.path())?;
        let id = lib.create("Research")?;
        let mut shown = lib.load(&id)?;
        let record = Annotation {
            id: "annotation".into(), attachment_id: "attachment".into(), attachment_version: 1,
            kind: "highlight".into(), text: "old".into(), comment: String::new(),
            page: Some(0), timestamp_ms: None, anchor: serde_json::Value::Null, color: None,
            relative_path: String::new(), sha256: String::new(), size: 0,
        };
        shown.annotations.push(record.clone());
        assert!(annotation_row_matches(Some(&id), &shown, &shown, &id, shown.revision, &record));
        let mut changed = shown.clone();
        changed.annotations[0].comment = "new".into();
        assert!(!annotation_row_matches(Some(&id), &shown, &changed, &id, shown.revision, &record));
        assert!(!annotation_row_matches(Some(&id), &changed, &changed, &id, shown.revision, &record));
        assert!(!annotation_row_matches(Some("other"), &shown, &shown, &id, shown.revision, &record));
        Ok(())
    }
}
