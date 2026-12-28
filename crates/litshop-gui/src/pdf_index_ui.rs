//! UI bridge to the durable PDF page-receipt task. Only this worker opens the
//! index writer; the reader's bitmap thread never publishes search coverage.
use super::*;
use litshop_pdf::ocr::{OcrCancellation, OcrConfig, OcrEngine, OcrOptions};

// A single visible click performs at most these bounded commits; users can
// pause between batches or cancel Tesseract while it is running.
const NATIVE_BATCH_PAGES: u32 = 4;
const OCR_BATCH_PAGES: u32 = 1;
const BATCHES_PER_CLICK: usize = 8;

pub(super) struct CancelWatch {
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl CancelWatch {
    pub(super) fn start(control: jobs::Control, cancellation: OcrCancellation) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Acquire) {
                if control.cancelled() {
                    cancellation.cancel();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        Self {
            done,
            thread: Some(thread),
        }
    }
}
impl Drop for CancelWatch {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn build_pdf_engine() -> Result<litshop_pdf::PdfEngine> {
    let runtime = env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from);
    litshop_pdf::PdfEngine::bind(runtime.as_deref())
        .context("PDFium 无法初始化；请安装匹配本机运行库后重试，现有索引进度保留")
}

fn convert_ocr(o: &litshop_core::PdfIndexOcrOptions) -> OcrOptions {
    OcrOptions {
        languages: o.languages.clone(),
        dpi: o.dpi,
        force: o.force,
        page_segmentation_mode: o.page_segmentation_mode,
        min_native_text_chars: o.min_native_text_chars,
    }
}

fn run_pdf_batches(
    lib: &mut Library,
    pdf: &litshop_pdf::PdfEngine,
    mut cursor: litshop_core::PdfIndexCursor,
    executable: Option<PathBuf>,
    control: &jobs::Control,
) -> Result<jobs::Outcome> {
    let ocr_options = cursor.options.ocr.as_ref().map(convert_ocr);
    let engine = match ocr_options.as_ref() {
        Some(_) => Some(OcrEngine::new(OcrConfig::new(executable.context(
            "此任务需要原来记录的 OCR 策略；请在阅读器中重新明确授权可信本机 Tesseract，现有进度保留",
        )?))?),
        None => None,
    };
    let cancel = OcrCancellation::default();
    let _watch = CancelWatch::start(control.clone(), cancel.clone());
    let mut committed = 0;
    let mut processed = 0;
    let mut issue = None;
    for _ in 0..BATCHES_PER_CLICK {
        if control.cancelled() {
            break;
        }
        control.report(crate::i18n::format_text("dynamic.pdf.index-progress",&[("page",format!("{}",cursor.next_page)),("total",format!("{}",cursor.page_count)),("committed",format!("{}",committed)),("ranges",format!("{}",processed))]));
        let progress = match litshop_index_native::pdf::advance(
            lib,
            &cursor,
            pdf,
            engine.as_ref().zip(ocr_options.as_ref()),
            if engine.is_some() {
                OCR_BATCH_PAGES
            } else {
                NATIVE_BATCH_PAGES
            },
            Some(&cancel),
            |page, total| {
                control.check()?;
                control.report(crate::i18n::format_text("dynamic.pdf.read-progress",&[("page",format!("{page}")),("total",format!("{total}")),("committed",format!("{committed}"))]));
                Ok(())
            },
        ) {
            Ok(progress) => progress,
            Err(_) if control.cancelled() => break,
            Err(error) => {
                issue = Some(crate::i18n::format_text("dynamic.pdf.batch-failed",&[("error",format!("{error:#}"))]));
                break;
            }
        };
        committed += 1;
        processed = progress.coverage.ranges.len();
        match progress.next {
            Some(next) => {
                // After native traversal the next unresolved page may be
                // earlier than the last processed one. Identical page is an
                // unresolved retry, not evidence of successful completion.
                let stuck = next.next_page == cursor.next_page;
                cursor = next;
                if stuck {
                    issue = Some(crate::i18n::text("reader-label.pdf.unresolved").into());
                    break;
                }
            }
            None => break,
        }
    }
    let queue = lib.pending_pdf_indexes()?;
    let message = crate::i18n::format_text("dynamic.pdf.index-result",&[("state",format!("{}",if control.cancelled() {
            crate::i18n::text("reader-label.pdf.paused")
        } else {
            crate::i18n::text("reader-label.pdf.job-finished")
        })),("committed",format!("{committed}")),("processed",format!("{processed}")),("pending",format!("{}",queue.len())),("issue",format!("{}",issue.unwrap_or_default()))]);
    Ok(jobs::Outcome {
        message,
        pdf_index_queue: Some(queue),
        index_changed: true,
        skip_refresh: true,
        ..Default::default()
    })
}

impl Workbench {
    pub(super) fn start_reader_pdf_index(
        &mut self,
        use_ocr: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let reader = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(
            !reader.loading && reader.source.delta_id.is_none(),
            "请选择原始 PDF，等待阅读任务完成"
        );
        let source = reader.source.clone();
        let executable = self.ocr_exe.clone();
        let ocr = if use_ocr {
            anyhow::ensure!(executable.is_some(), "请先明确授权可信本机 Tesseract");
            let languages = self
                .ocr_languages
                .read(cx)
                .value()
                .split(|c: char| c == '+' || c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            anyhow::ensure!(!languages.is_empty(), "请输入 OCR 语言，例如 eng+chi_sim");
            Some(OcrOptions {
                languages,
                ..Default::default()
            })
        } else {
            None
        };
        self.start_job(
            crate::i18n::text("reader-label.pdf.index-job"),
            true,
            move |lib, control| {
                let unit = lib.load(&source.unit_id)?;
                let attachment = unit
                    .attachments
                    .iter()
                    .find(|a| {
                        a.id == source.attachment_id && a.version == source.attachment_version
                    })
                    .context("源附件已更换，请重新打开原件")?;
                if lib.source_coverage(&source.unit_id)?.iter().any(|c|c.attachment_id==source.attachment_id && c.attachment_version==source.attachment_version && c.attachment_sha256==attachment.sha256 && c.verified_source && c.state==litshop_core::SourceCoverageState::Complete) {
                    lib.verified_attachment_path(&source.unit_id,&source.attachment_id)?;
                    return Ok(jobs::Outcome{message:crate::i18n::text("reader-label.pdf.already-complete").into(),pdf_index_queue:Some(lib.pending_pdf_indexes()?),skip_refresh:true,..Default::default()});
                }
                if ocr.is_none() && lib.pending_pdf_indexes()?.iter().any(|c|c.unit_id==source.unit_id&&c.attachment_id==source.attachment_id&&c.options.ocr.is_some()) {
                    anyhow::bail!("此 PDF 已采用 OCR 策略。请选择继续 OCR 策略或全库队列，不会自动降级并丢弃 OCR 收据。");
                }
                let pdf = build_pdf_engine()?;
                let engine=match (&ocr,&executable) {
                    (Some(_),Some(path))=>Some(OcrEngine::new(OcrConfig::new(path.clone()))?),
                    (Some(_),None)=>anyhow::bail!("先在界面明确授权可信 OCR 程序"),
                    _=>None,
                };
                control.check()?;
                let Some(cursor)=litshop_index_native::pdf::prepare(lib,&source.unit_id,&source.attachment_id,&pdf,engine.as_ref().zip(ocr.as_ref()))? else {
                    return Ok(jobs::Outcome{message:crate::i18n::text("reader-label.pdf.policy-complete").into(),pdf_index_queue:Some(lib.pending_pdf_indexes()?),skip_refresh:true,..Default::default()});
                };
                run_pdf_batches(lib, &pdf, cursor, executable, &control)
            },
            cx,
        )
    }

    pub(super) fn continue_pdf_cursor(
        &mut self,
        cursor: litshop_core::PdfIndexCursor,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let executable = self.ocr_exe.clone();
        self.start_job(
            crate::i18n::text("reader-label.pdf.resume-job"),
            true,
            move |lib, control| {
                let pdf = build_pdf_engine()?;
                run_pdf_batches(lib, &pdf, cursor, executable, &control)
            },
            cx,
        )
    }

    pub(super) fn reset_reader_pdf_index(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let reader = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(
            reader.source.delta_id.is_none(),
            "仅可重置原始 PDF 的派生页索引"
        );
        let source = reader.source.clone();
        anyhow::ensure!(
            self.pdf_index_reset_review.as_ref()
                == Some(&(
                    source.unit_id.clone(),
                    source.attachment_id.clone(),
                    source.attachment_version
                )),
            "请先审阅当前原件的重置范围"
        );
        self.pdf_index_reset_review = None;
        self.start_job(crate::i18n::text("reader-label.pdf.reset-job"), false, move |lib, _| {
            lib.reset_pdf_index(&source.unit_id, &source.attachment_id, source.attachment_version)?;
            let queue = lib.pending_pdf_indexes()?;
            Ok(jobs::Outcome{message:crate::i18n::text("reader-label.pdf.reset-result").into(),pdf_index_queue:Some(queue),index_changed:true,skip_refresh:true,..Default::default()})
        },cx)
    }
}
