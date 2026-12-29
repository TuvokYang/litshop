use super::*;
impl Workbench {
    pub fn choose_ocr(&mut self, window:&mut Window,cx: &mut Context<Self>) -> Result<()> {
        let original=self.ocr_exe.clone();
        let request=crate::file_picker::Request::file().title(crate::i18n::text("dialog.ocr-ui.choose-a-trusted-local-tesseract-ocr-executable"));
        self.pick_path(request,window,cx,move|this,path,_,cx|{
            anyhow::ensure!(this.ocr_exe==original,"OCR executable selection changed; retry");
            if MessageDialog::new().set_title(crate::i18n::text("dialog.ocr-ui.authorize-the-local-ocr-executable")).set_description(crate::i18n::format_text("dynamic.ocr.executable-review",&[("path",crate::path_display::visible_path(&path))])).set_buttons(MessageButtons::YesNo).show()!=MessageDialogResult::Yes{return Ok(())}
            this.trust_ocr_program(path)?;
            cx.notify();
            Ok(())
        })
    }
    pub(super) fn trust_ocr_program(&mut self, path: PathBuf) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "请等待当前后台任务");
        anyhow::ensure!(
            path.is_absolute() && path.is_file(),
            "请选择本机绝对路径的可执行文件"
        );
        self.ocr_exe = Some(path.canonicalize()?);
        Ok(())
    }
}

#[derive(Clone)]
pub struct Review {
    pub unit_id: String,
    pub attachment_id: String,
    pub version: u64,
    pub sha256: String,
    page: litshop_core::PageText,
}
impl Workbench {
    pub fn review_ocr_page(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(!self.ocr_editing, "先保存或取消当前修正文本");
        let r = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(r.source.delta_id.is_none(), "仅支持原始附件的页文本修正");
        let source = r.source.clone();
        let page = r.page;
        self.start_job(
            crate::i18n::text("reader-label.ocr.read-job"),
            false,
            move |lib, _| {
                let item = lib.load(&source.unit_id)?;
                let a = item
                    .attachments
                    .iter()
                    .find(|a| {
                        a.id == source.attachment_id && a.version == source.attachment_version
                    })
                    .context("附件版本已变化")?;
                let cache = lib
                    .page_text(
                        &source.unit_id,
                        &source.attachment_id,
                        source.attachment_version,
                    )?
                    .into_iter()
                    .find(|p| p.page == page)
                    .context("本页尚无文本索引；先执行 OCR 或建立全文索引")?;
                let review = Review {
                    unit_id: source.unit_id,
                    attachment_id: source.attachment_id,
                    version: source.attachment_version,
                    sha256: a.sha256.clone(),
                    page: cache,
                };
                Ok(jobs::Outcome {
                    ocr_review: Some(review),
                    skip_refresh: true,
                    message: crate::i18n::text("reader-label.ocr.text-read").into(),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn save_ocr_correction(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let review = self.ocr_review.clone().context("尚未读取页面文本")?;
        anyhow::ensure!(self.ocr_editing, "请先进入文本修正编辑模式");
        let corrected = self.ocr_edit_input.read(cx).value().to_string();
        self.start_job(
            crate::i18n::text("reader-label.ocr.save-job"),
            false,
            move |lib, _| {
                let item = lib.load(&review.unit_id)?;
                let a = item
                    .attachments
                    .iter()
                    .find(|a| a.id == review.attachment_id && a.version == review.version)
                    .context("源附件版本已变化")?;
                anyhow::ensure!(a.sha256 == review.sha256, "源附件身份已变化");
                let current = lib
                    .page_text(&review.unit_id, &review.attachment_id, review.version)?
                    .into_iter()
                    .find(|p| p.page == review.page.page)
                    .context("页文本已变化")?;
                anyhow::ensure!(
                    current.text == review.page.text && current.extractor == review.page.extractor,
                    "页文本已有新修订，请重新加载"
                );
                let correction = if litshop_pdf::ocr::is_corrected_extractor(&current.extractor) {
                    let c = litshop_pdf::ocr::OcrCorrection::from_page_text(
                        review.attachment_id.clone(),
                        review.version,
                        current.page,
                        current.text,
                        &current.extractor,
                    )?;
                    c.verify_source(
                        &review.attachment_id,
                        review.version,
                        &review.sha256,
                        current.page,
                    )?;
                    c.replace(c.revision, corrected)?
                } else {
                    litshop_pdf::ocr::OcrCorrection::new(
                        review.attachment_id.clone(),
                        review.version,
                        review.sha256.clone(),
                        current.page,
                        &current.text,
                        corrected,
                    )?
                };
                let page = litshop_core::PageText {
                    attachment_id: review.attachment_id.clone(),
                    attachment_version: review.version,
                    page: current.page,
                    text: correction.corrected_text.clone(),
                    extractor: correction.extractor()?,
                };
                lib.store_page_text(&review.unit_id, &page)?;
                Ok(jobs::Outcome {
                    ocr_review: Some(Review { page, ..review }),
                    close_ocr_editor: true,
                    skip_refresh: false,
                    message: crate::i18n::text("reader-label.ocr.corrected-result").into(),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn reset_ocr_correction(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(!self.ocr_editing, "先保存或取消当前修正草稿");
        let review = self.ocr_review.clone().context("尚未读取页文本")?;
        let correction = litshop_pdf::ocr::OcrCorrection::from_page_text(
            review.attachment_id.clone(),
            review.version,
            review.page.page,
            review.page.text.clone(),
            &review.page.extractor,
        )?;
        correction.verify_source(
            &review.attachment_id,
            review.version,
            &review.sha256,
            review.page.page,
        )?;
        if MessageDialog::new().set_title(crate::i18n::text("dialog.ocr-ui.reset-the-manual-ocr-correction-for-this-page")).set_description(crate::i18n::format_text("dynamic.ocr.reset-review",&[("revision",format!("{}",correction.revision))])).set_buttons(MessageButtons::YesNo).show()!=MessageDialogResult::Yes{return Ok(())}
        self.start_job(
            crate::i18n::text("reader-label.ocr.reset-job"),
            false,
            move |lib, _| {
                let current = lib
                    .page_text(&review.unit_id, &review.attachment_id, review.version)?
                    .into_iter()
                    .find(|p| p.page == review.page.page)
                    .context("当前页文本已变化")?;
                anyhow::ensure!(
                    current.extractor == review.page.extractor && current.text == review.page.text,
                    "纠正版本已经变化，重新审阅后再重置"
                );
                lib.reset_ocr_correction(
                    &review.unit_id,
                    &review.attachment_id,
                    review.version,
                    review.page.page,
                    correction.revision,
                )?;
                Ok(jobs::Outcome {
                    clear_ocr_review: true,
                    close_ocr_editor: true,
                    message: crate::i18n::text("reader-label.ocr.reset-result")
                        .into(),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn render_ocr_review(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.ocr_review.as_ref()?;
        let r = self.reader.as_ref()?;
        if review.attachment_id != r.source.attachment_id
            || review.unit_id != r.source.unit_id
            || review.version != r.source.attachment_version
            || review.page.page != r.page
        {
            return None;
        }
        let corrected = litshop_pdf::ocr::is_corrected_extractor(&review.page.extractor);
        let text = review.page.text.clone();
        let mut out = card()
            .child(heading(crate::i18n::format_text("dynamic.ocr.page-status",&[("page",format!("{}",review.page.page)),("status",format!("{}",if corrected {
                    "人工修正"
                } else {
                    "机器抽取"
                }))])))
            .child(muted(
                crate::i18n::text("ui.ocr-ui.manual-correction-updates-only-independent-page-text-and-index-the-pdf-o"),
            ));
        if self.ocr_editing {
            out =
                out.child(Input::new(&self.ocr_edit_input)).child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button("save-ocr-correction", crate::i18n::action("save-ocr-correction")).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Err(e) = this.save_ocr_correction(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            }),
                        ))
                        .child(
                            button("discard-ocr-correction", crate::i18n::action("discard-ocr-correction")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if MessageDialog::new()
                                        .set_title(crate::i18n::text("dialog.ocr-ui.discard-the-current-unsaved-ocr-correction"))
                                        .set_buttons(MessageButtons::YesNo)
                                        .show()
                                        == MessageDialogResult::Yes
                                    {
                                        this.ocr_editing = false;
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                );
        } else {
            out = out
                .child(
                    div()
                        .id("ocr-reviewed-preview")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .child(review.page.text.clone()),
                )
                .child(button("ocr-edit", crate::i18n::action("ocr-edit")).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ocr_edit_input
                            .update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                        this.ocr_editing = true;
                        cx.notify();
                    },
                )));
        }
        if corrected && !self.ocr_editing {
            out = out.child(
                button("reset-ocr-correction", crate::i18n::action("reset-ocr-correction")).on_click(
                    cx.listener(|this, _, _, cx| {
                        if let Err(e) = this.reset_ocr_correction(cx) {
                            this.report(Err(e), "");
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        Some(out)
    }
}
