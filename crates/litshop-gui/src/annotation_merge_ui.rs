use super::*;
use std::collections::BTreeMap;
#[derive(Clone)]
pub struct AnnotationReview {
    unit: String,
    attachment: String,
    delta: String,
    plan: litshop_pdf::AnnotationMergePlan,
    selected: BTreeSet<String>,
}
impl Workbench {
    pub fn preview_external_annotations(
        &mut self,
        delta: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let unit = self.selected_id()?;
        self.start_job(
            crate::i18n::text("reader-label.annotation.inspect-job"),
            false,
            move |lib, _| {
                let m = lib.load(&unit)?;
                let d = m
                    .deltas
                    .iter()
                    .find(|d| d.id == delta)
                    .context("缺少显示版本")?;
                let a = m
                    .attachments
                    .iter()
                    .find(|a| a.id == d.attachment_id && a.version == d.attachment_version)
                    .context("原件版本已变化")?;
                let original = lib.verified_attachment_path(&unit, &a.id)?;
                let edited = lib.verified_delta_path(&unit, &delta)?;
                let runtime = env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from);
                let engine = litshop_pdf::PdfEngine::bind(runtime.as_deref())?;
                let plan = engine.plan_annotation_merge(&original, &edited)?;
                anyhow::ensure!(
                    plan.original_sha256 == a.sha256 && plan.edited_sha256 == d.sha256,
                    "PDF 版本指纹不一致"
                );
                Ok(jobs::Outcome {
                    annotation_review: Some(AnnotationReview {
                        unit,
                        attachment: a.id.clone(),
                        delta,
                        plan,
                        selected: BTreeSet::new(),
                    }),
                    message: crate::i18n::text("reader-label.annotation.candidates-result")
                        .into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn import_external_annotations(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let review = self.annotation_review.clone().context("尚未审阅外部批注")?;
        anyhow::ensure!(!review.selected.is_empty(), "勾选需要导入的支持批注");
        // Native candidate review and checked selections are the explicit
        // decision surface. Recompute exact identities and geometry on submit.
        self.start_job(crate::i18n::text("reader-label.annotation.commit-job"),true,move|lib,control|{
            let original=lib.verified_attachment_path(&review.unit,&review.attachment)?;
            let edited=lib.verified_delta_path(&review.unit,&review.delta)?;
            let runtime=env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from);
            let engine=litshop_pdf::PdfEngine::bind(runtime.as_deref())?;
            let items=engine.confirm_annotation_merge(&original,&edited,&review.plan.original_sha256,&review.plan.edited_sha256,&review.selected.iter().cloned().collect::<Vec<_>>())?;
            // IDs/hashes are revalidated by the engine; retain both page ordinals and
            // exact authored RGBA with the independent original-page sidecar.
            let reviewed=review.plan.candidates.iter().map(|c|(c.id.as_str(),(c.embedded.page,c.original_page))).collect::<BTreeMap<_,_>>();
            let existing=lib.load(&review.unit)?.annotations.into_iter().filter_map(|a|a.anchor.get("external_candidate_id").and_then(|v|v.as_str()).map(str::to_owned)).collect::<BTreeSet<_>>();
            let mut added=0;let mut skipped=0;let mut failures=vec![];
            let total=items.len();
            for (i,(id,a)) in items.into_iter().enumerate(){
                if control.cancelled(){break;}
                control.report(crate::i18n::format_text("dynamic.annotation.merge-progress",&[("current",format!("{}",i+1)),("total",format!("{}",total))]));
                if existing.contains(&id){skipped+=1;continue}
                let kind=match a.kind{litshop_pdf::AnnotationKind::Highlight=>"highlight",litshop_pdf::AnnotationKind::Underline=>"underline",litshop_pdf::AnnotationKind::Strikeout=>"strikeout",litshop_pdf::AnnotationKind::Square=>"square",litshop_pdf::AnnotationKind::TextComment=>"text"};
                let color=format!("#{:02X}{:02X}{:02X}",a.color[0],a.color[1],a.color[2]);
                let text=a.anchor.quote.clone().unwrap_or_default();
                let (edited_page,mapped_page)=reviewed.get(id.as_str()).copied().context("确认后的候选缺少审阅页面映射")?;
                anyhow::ensure!(mapped_page==Some(a.anchor.page),"重验批注与审阅原件页不一致");
                let result=lib.add_annotation(&review.unit,AnnotationInput{attachment_id:review.attachment.clone(),kind:kind.into(),text:text.clone(),comment:a.comment.unwrap_or_default(),page:Some(a.anchor.page.saturating_sub(1)),timestamp_ms:None,anchor:serde_json::json!({"source":"pdf-reader","coordinate_space":"normalized-visible-top-left-v1","rect":a.anchor.rect,"rects":a.anchor.effective_rects(),"quote":text,"external_candidate_id":id,"external_original_sha256":review.plan.original_sha256,"external_edited_sha256":review.plan.edited_sha256,"external_display_delta_id":review.delta,"external_original_page":a.anchor.page,"external_edited_page":edited_page,"external_rgba":a.color}),color:Some(color)});
                match result{Ok(())=>added+=1,Err(e)=>failures.push(format!("{e:#}"))}
            }
            Ok(jobs::Outcome{clear_annotation_review:true,message:crate::i18n::format_text("dynamic.annotation.merge-result",&[("added",format!("{added}")),("skipped",format!("{skipped}")),("failed",format!("{}",failures.len())),("remaining",format!("{}",total-added-skipped-failures.len())),("errors",format!("{}",failures.join("；")))]),..Default::default()})
        },cx)
    }
    pub fn render_annotation_review(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.annotation_review.as_ref()?;
        if self.selected.as_ref() != Some(&review.unit) {
            return None;
        }
        Some(
            card()
                .child(heading(crate::i18n::text("ui.annotation-merge-ui.review-annotations-separated-from-external-pdf")))
                .child(muted(crate::i18n::format_text("dynamic.annotation.merge-review",&[("difference",format!("{:?}",review.plan.diff_class)),("added",format!("{}",review.plan.candidates.len())),("modified",format!("{}",review.plan.modified_for_review.len())),("removed",format!("{}",review.plan.removed_for_review.len()))])))
                .child(muted(crate::i18n::format_text("dynamic.annotation.page-mapping",&[("mapped",format!("{}",review.plan.page_correspondences.len())),("verified",format!("{}",review.plan.page_correspondences.iter().filter(|p|p.annotation_metadata_verified).count())),("original",format!("{}",review.plan.unmatched_original_pages.len())),("external",format!("{}",review.plan.unmatched_edited_pages.len()))])))
                .children((!review.plan.modified_for_review.is_empty()).then(|| {
                    div().child(muted(crate::i18n::text("ui.annotation-merge-ui.changes-to-existing-annotations-review-only-never-overwrite-automaticall")))
                        .child(uniform_list("external-modified-review",review.plan.modified_for_review.len(),
                            cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,_| {
                                range.filter_map(|i| {
                                    let change=this.annotation_review.as_ref()?.plan.modified_for_review.get(i)?;
                                    Some(div().h(px(68.)).border_b_1().border_color(rgb(BORDER)).flex().flex_col()
                                         .child(muted(crate::i18n::format_text("dynamic.annotation.page-remap",&[("original",format!("{}",change.original.page)),("external",format!("{}",change.edited.page)),("type",format!("{}",change.original.annotation_type))])))
                                         .child(div().text_sm().child(change.reason.chars().take(300).collect::<String>())))
                                }).collect::<Vec<_>>()
                            })).h(px(136.)))
                }))
                .children((!review.plan.removed_for_review.is_empty()).then(|| {
                    div().child(muted(crate::i18n::text("ui.annotation-merge-ui.existing-annotations-removed-externally-review-only-keep-local-records")))
                        .child(uniform_list("external-removed-review",review.plan.removed_for_review.len(),
                            cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,_| {
                                range.filter_map(|i| {
                                    let removed=this.annotation_review.as_ref()?.plan.removed_for_review.get(i)?;
                                    Some(div().h(px(48.)).border_b_1().border_color(rgb(BORDER)).flex().flex_col()
                                         .child(muted(crate::i18n::format_text("dynamic.annotation.original-page-type",&[("page",format!("{}",removed.page)),("type",format!("{}",removed.annotation_type))])))
                                         .child(div().text_sm().child(removed.contents.as_deref().unwrap_or("").chars().take(200).collect::<String>())))
                                }).collect::<Vec<_>>()
                            })).h(px(96.)))
                }))
                .child(
                    uniform_list(
                        "external-annotation-candidates",
                        review.plan.candidates.len(),
                        cx.processor(
                            |this: &mut Workbench, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .filter_map(|i| {
                                        this.annotation_review
                                            .as_ref()?
                                            .plan
                                            .candidates
                                            .get(i)
                                            .cloned()
                                            .map(|candidate| {
                                                let selected =
                                                    this.annotation_review.as_ref().is_some_and(
                                                        |r| r.selected.contains(&candidate.id),
                                                    );
                                                let id = candidate.id.clone();
                                                div()
                                                    .h(px(120.))
                                                    .border_b_1()
                                                    .border_color(rgb(BORDER))
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1()
                                                    .child(muted(crate::i18n::format_text("dynamic.annotation.external-page",&[("page",format!("{}",candidate.embedded.page)),("target",format!("{}",candidate.original_page.map(|p|crate::i18n::format_text("dynamic.annotation.original-page",&[("page",format!("{p}"))])).unwrap_or_else(||crate::i18n::text("reader-label.annotation.unmapped").into()))),("type",format!("{}",candidate.embedded.annotation_type)),("location",format!("{}",candidate.reason))])))
                                                    .child(div().text_sm().child(format!(
                                                            "{} {}",
                                                            candidate
                                                                .embedded
                                                                .selected_text
                                                                .unwrap_or_default()
                                                                .chars()
                                                                .take(400)
                                                                .collect::<String>(),
                                                            candidate
                                                                .embedded
                                                                .contents
                                                                .unwrap_or_default()
                                                                .chars()
                                                                .take(400)
                                                                .collect::<String>()
                                                        )))
                                                    .children(candidate.import.is_some().then(
                                                        || {
                                                            button(
                                                                ("select-external-annotation", i),
                                                                if selected {
                                                                    crate::i18n::action("select-external-annotation-selected")
                                                                } else {
                                                                    crate::i18n::action("select-external-annotation")
                                                                },
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if let Some(review) = this
                                                                        .annotation_review
                                                                        .as_mut()
                                                                    {
                                                                        if !review
                                                                            .selected
                                                                            .remove(&id)
                                                                        {
                                                                            review
                                                                                .selected
                                                                                .insert(id.clone());
                                                                        }
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            ))
                                                        },
                                                    ))
                                            })
                                    })
                                    .collect::<Vec<_>>()
                            },
                        ),
                    )
                    .h(px(260.)),
                )
                .child(muted(crate::i18n::text("ui.annotation-merge-ui.append-only-selected-supported-new-annotations-existing-annotations-orig")))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button("cancel-annotation-review", crate::i18n::action("cancel-annotation-review")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.annotation_review = None;
                                cx.notify();
                            }),
                        ))
                        .children((!review.selected.is_empty()).then(|| {
                            button(
                                "confirm-annotation-review",
                                crate::i18n::detail("confirm-annotation-review",review.selected.len().to_string()),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Err(e) = this.import_external_annotations(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            }))
                        })),
                ),
        )
    }
}
