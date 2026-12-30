use super::*;
use litshop_core::{UnitMergeChoice, UnitMergePreview};
use std::collections::BTreeMap;
#[derive(Clone)]
pub struct ConflictReview {
    pub page_offset: usize,
    pub preview: UnitMergePreview,
    pub stage: PathBuf,
    pub remote_plan: String,
    pub choices: BTreeMap<String, UnitMergeChoice>,
}
impl Workbench {
    pub(crate) fn conflict_review_from_stage(
        preview: UnitMergePreview,
        stage: PathBuf,
        remote_plan: String,
    ) -> ConflictReview {
        ConflictReview {
            page_offset: 0,
            preview,
            stage,
            remote_plan,
            choices: BTreeMap::new(),
        }
    }
    fn set_conflict_choice(&mut self, id: String, choice: UnitMergeChoice, cx: &mut Context<Self>) {
        if let Some(review) = self.conflict.as_mut() {
            if review.preview.conflicts.iter().any(|c| c.id == id) {
                review.choices.insert(id, choice);
            }
        }
        cx.notify();
    }
    fn apply_conflict(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let review = self.conflict.clone().context("尚未预览分歧")?;
        anyhow::ensure!(
            review.choices.len() == review.preview.conflicts.len(),
            "每项冲突需要明确选择"
        );
        anyhow::ensure!(self.guard_switch(cx), "先保存或取消当前草稿");
        // Native review shows exact base/local/remote choices and requires
        // an explicit submit action; the core revalidates all source revisions.
        self.start_job(
            crate::i18n::text("sync.dialog.reviewing"),
            false,
            move |lib, _| {
                let result = lib.merge_unit(&review.preview, &review.stage, &review.choices)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("sync.dialog.merge-local",&[("revision",result.revision.to_string()),("archive",format!("{}",result.branch_archive_path))]),
                    clear_conflict: true,
                    selected: Some(review.preview.unit_id.clone()),
                    ..Default::default()
                })
            },
            cx,
        )?;
        self.begin_sync_modal_job(crate::sync_dialog_ui::SyncRun::Review,None);
        Ok(())
    }
    pub fn render_conflict(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.conflict.as_ref()?;
        let preview = &review.preview;
        const PAGE_SIZE: usize = 12;
        let start = review
            .page_offset
            .min(preview.conflicts.len().saturating_sub(1));
        let end = (start + PAGE_SIZE).min(preview.conflicts.len());
        Some(
            card()
                .child(heading(crate::i18n::text("ui.conflict-ui.merge-divergent-literature-records-choose-each-difference")))
                .child(muted(crate::i18n::format_text("sync.dialog.conflict-identities",&[("id",preview.unit_id.clone()),("local",preview.local_revision.to_string()),("remote",preview.remote_revision.to_string()),("base",preview.base_revision.to_string()),("plan",review.remote_plan.clone())])))
                .child(muted(crate::i18n::format_text("sync.dialog.conflict-count",&[("count",preview.conflicts.len().to_string()),("selected",review.choices.len().to_string())])))
                .child(div().flex().gap_2().items_center()
                    .child(button("open-conflict-candidate", crate::i18n::action("open-conflict-candidate")).on_click(cx.listener({ let stage=review.stage.clone(); move |_,_,_,cx| cx.open_with_system(&stage) })))
                    .child(button("copy-conflict-identities", crate::i18n::action("copy-conflict-identities")).on_click(cx.listener({ let details=crate::i18n::format_text("sync.dialog.conflict-copy",&[("local",preview.local_sha256.clone()),("remote",preview.remote_sha256.clone()),("base",preview.base_sha256.clone()),("plan",review.remote_plan.clone())]); move |_,_,_,cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(details.clone())) }))))
                .child(div().flex().flex_wrap().gap_1().items_center()
                    .child(muted(format!("{}–{} / {}",if end==0{0}else{start+1},end,preview.conflicts.len())))
                    .children((start>0).then(||button("conflict-prev-page",crate::i18n::action("conflict-prev-page")).on_click(cx.listener(move|this,_,_,cx|{if let Some(r)=this.conflict.as_mut(){r.page_offset=start.saturating_sub(PAGE_SIZE);}cx.notify();}))))
                    .children((end<preview.conflicts.len()).then(||button("conflict-next-page",crate::i18n::action("conflict-next-page")).on_click(cx.listener(move|this,_,_,cx|{if let Some(r)=this.conflict.as_mut(){r.page_offset=end;}cx.notify();}))))
                    .children((review.choices.len()<preview.conflicts.len()).then(||button("conflict-first-unresolved",crate::i18n::action("conflict-first-unresolved")).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.conflict.as_mut(){if let Some(i)=r.preview.conflicts.iter().position(|c|!r.choices.contains_key(&c.id)){r.page_offset=i/PAGE_SIZE*PAGE_SIZE;}}cx.notify();})))))
                .children(preview.conflicts.iter().enumerate().skip(start).take(PAGE_SIZE).map(|(i, c)| {
                    let choices = [
                        (UnitMergeChoice::Base, "采用共同基准", &c.base),
                        (UnitMergeChoice::Local, "采用本地", &c.local),
                        (UnitMergeChoice::Remote, "采用远端", &c.remote),
                    ];
                    div()
                        .p_2()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .rounded_md()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(heading(format!("{} · {}",c.path,crate::i18n::text(match c.kind{litshop_core::UnitConflictKind::ConcurrentEdit=>"sync.dialog.concurrent-edit",litshop_core::UnitConflictKind::DeletionVsEdit=>"sync.dialog.delete-edit",litshop_core::UnitConflictKind::ConcurrentAdd=>"sync.dialog.concurrent-add",litshop_core::UnitConflictKind::BlockOrder=>"sync.dialog.block-order",litshop_core::UnitConflictKind::Dependency=>"sync.dialog.dependency"}))))
                        .children(c.preview_truncated.then(|| {
                            muted(crate::i18n::text("ui.conflict-ui.preview-truncated-the-complete-original-branches-remain-in-the-candidate"))
                        }))
                        .children(choices.into_iter().enumerate().map(
                            |(j, (choice, label, value))| {
                                let id = c.id.clone();
                                let selected = review.choices.get(&id) == Some(&choice);
                                let display = serde_json::to_string_pretty(value)
                                    .unwrap_or_else(|_| crate::i18n::text("sync.dialog.preview-failed").into());
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .border_b_1()
                                    .border_color(rgb(BORDER))
                                    .child(
                                        button(
                                            ("conflict-choice", i * 3 + j),
                                            crate::i18n::selected(crate::i18n::choice_label(label), selected),
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.set_conflict_choice(id.clone(), choice, cx)
                                            }),
                                        ),
                                    )
                                    .child(div().id(("conflict-value", i*3+j)).max_h(px(132.)).overflow_y_scroll().text_sm().child(display))
                            },
                        ))
                }))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("cancel-conflict", crate::i18n::action("cancel-conflict")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.conflict = None;
                                cx.notify();
                            }),
                        ))
                        .children((review.choices.len() == preview.conflicts.len()).then(|| {
                            button("apply-conflict", crate::i18n::action("apply-conflict")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Err(e) = this.apply_conflict(cx) {
                                        this.report(Err(e), "");
                                    }
                                    cx.notify();
                                },
                            ))
                        })),
                ),
        )
    }
}
