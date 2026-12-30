//! Owner-reviewed external viewing. Copies are disposable, read-only and
//! never connected to ExternalEdits capture. Save As is an independent export.
use super::*;
use crate::{
    design_system as ds,
    owned_dialog::{self, DialogOwner, DialogSpec},
};
use sha2::{Digest, Sha256};
use std::io::Read;

fn ordinary_directory(path: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "unsafe viewer directory"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        anyhow::ensure!(
            meta.file_attributes() & 0x400 == 0,
            "viewer directory is a reparse point"
        );
    }
    Ok(())
}
pub(super) fn viewer_directory(root: &Path) -> Result<PathBuf> {
    let root = root.canonicalize()?;
    let mut dir = root.clone();
    for part in ["exports", "viewer-copies"] {
        dir.push(part);
        match std::fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        ordinary_directory(&dir)?;
        anyhow::ensure!(
            dir.canonicalize()? == dir,
            "viewer directory escaped its library"
        );
    }
    Ok(dir)
}
/// Validate after the picker and again in the worker. The canonical path
/// returned is the one actually used for the no-clobber backend publication.
pub(super) fn export_target(root: &Path, mut output: PathBuf, viewer: bool) -> Result<PathBuf> {
    anyhow::ensure!(
        output.is_absolute()
            && !output
                .components()
                .any(|p| matches!(p, std::path::Component::ParentDir)),
        "{}",
        crate::i18n::text("pdf.external.destination")
    );
    if !output
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
    {
        output.set_extension("pdf");
    }
    let root = root.canonicalize()?;
    let parent = output
        .parent()
        .context(crate::i18n::text("pdf.external.destination"))?
        .canonicalize()?;
    if viewer {
        anyhow::ensure!(
            parent == viewer_directory(&root)?,
            "{}",
            crate::i18n::text("pdf.external.destination")
        );
    } else {
        anyhow::ensure!(
            !parent.starts_with(&root),
            "{}",
            crate::i18n::text("pdf.external.outside")
        );
    }
    let target = parent.join(
        output
            .file_name()
            .context(crate::i18n::text("pdf.external.destination"))?,
    );
    match std::fs::symlink_metadata(&target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Ok(_) => Err(anyhow!(
            "{}",
            crate::i18n::text("pdf.external.no-overwrite")
        )),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn seal_viewer_export(report: &litshop_pdf::AnnotationExportReport) -> Result<()> {
    let metadata = std::fs::symlink_metadata(&report.output)?;
    anyhow::ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "unsafe viewer PDF"
    );
    let mut permissions = metadata.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&report.output, permissions)?;
    let mut input = std::fs::File::open(&report.output)?;
    let mut buffer = vec![0; 1024 * 1024];
    let mut hash = Sha256::new();
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    anyhow::ensure!(
        format!("{:x}", hash.finalize()) == report.output_sha256
            && std::fs::metadata(&report.output)?.permissions().readonly(),
        "viewer PDF changed or not read-only"
    );
    Ok(())
}
pub(super) fn collect_annotations(
    source: &reader::Source,
    item: &UnitManifest,
) -> (Vec<litshop_pdf::ExportAnnotation>, usize) {
    let mut annotations = Vec::new();
    let mut omitted = 0;
    for a in &item.annotations {
        if a.attachment_id != source.attachment_id
            || a.attachment_version != source.attachment_version
            || item.id != source.unit_id
        {
            continue;
        }
        if !reader::annotation_matches_source(source, &item.id, a) {
            if a.anchor
                .get("delta_id")
                .is_some_and(|v| !v.is_null() && !v.is_string())
            {
                omitted += 1;
            }
            continue;
        }
        match litshop_pdf::project_stored_annotation(
            &a.kind,
            a.page,
            a.timestamp_ms,
            &a.anchor,
            a.color.as_deref(),
            &a.text,
            &a.comment,
        ) {
            Ok(a) => annotations.push(a),
            Err(_) => omitted += 1,
        }
    }
    (annotations, omitted)
}
#[derive(Clone)]
struct Review {
    root: PathBuf,
    source: reader::Source,
    revision: u64,
    reader_serial: Option<u64>,
    annotations: Vec<litshop_pdf::ExportAnnotation>,
    omitted: usize,
}
struct ExternalPdfDialog {
    owner: DialogOwner<Workbench>,
    review: Review,
    error: Option<String>,
}
impl ExternalPdfDialog {
    fn approve(&mut self, marked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let review = self.review.clone();
        let result = self
            .owner
            .update_entity(cx, move |this, cx| {
                this.open_external_reviewed(review, marked, cx)
            })
            .and_then(|r| r);
        match result {
            Ok(()) => window.remove_window(),
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                cx.notify();
            }
        }
    }
}
impl Render for ExternalPdfDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let marked = self.review.reader_serial.is_some() && !self.review.annotations.is_empty();
        div()
            .size_full()
            .bg(rgb(ds::SURFACE))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon("pdf", ds::ACCENT, 24.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(display_untrusted(&self.review.source.display_name, 140)),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .child(crate::i18n::text("pdf.external.warning")),
            )
            .children(self.review.reader_serial.is_some().then(|| {
                div()
                    .text_xs()
                    .text_color(rgb(ds::MUTED))
                    .child(crate::i18n::format_text(
                        "pdf.external.annotation-count",
                        &[
                            ("included", self.review.annotations.len().to_string()),
                            ("omitted", self.review.omitted.to_string()),
                        ],
                    ))
            }))
            .children(self.error.as_ref().map(|s| {
                div()
                    .text_xs()
                    .text_color(rgb(ds::DANGER))
                    .child(display_untrusted(s, 300))
            }))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        ds::action(
                            "external-pdf-cancel",
                            "close",
                            crate::i18n::action("pdf.external.cancel"),
                            true,
                        )
                        .on_click(cx.listener(|_, _, window, _| window.remove_window())),
                    )
                    .child(div().flex_1())
                    .child(
                        ds::action(
                            "external-pdf-source",
                            "popout",
                            crate::i18n::action("pdf.external.source"),
                            true,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.approve(false, window, cx)),
                        ),
                    )
                    .children(marked.then(|| {
                        ds::action(
                            "external-pdf-marked",
                            "highlight",
                            crate::i18n::action("pdf.external.marked"),
                            true,
                        )
                        .bg(rgb(ds::SELECTED))
                        .on_click(cx.listener(|this, _, window, cx| this.approve(true, window, cx)))
                    })),
            )
    }
}
/// Save As remains usable even when the platform picker reports None for an
/// unavailable portal. The user always sees an editable exact path, and
/// Browse only populates that field (never publishes).
struct SaveAnnotatedDialog {
    owner: DialogOwner<Workbench>,
    review: Review,
    input: Entity<InputState>,
    suggested_name: String,
    error: Option<String>,
    browsing: bool,
}
impl SaveAnnotatedDialog {
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browsing {
            return;
        }
        let request = crate::file_picker::Request::save()
            .filter("PDF", &["pdf"])
            .name(self.suggested_name.clone());
        self.browsing = true;
        if let Err(e) =
            crate::file_picker::request(request, window, cx, |this, result, window, cx| {
                this.browsing = false;
                match result {
                    Ok(Some(mut paths)) if paths.len() == 1 => {
                        let path = paths.remove(0);
                        if let Some(path) = path.to_str() {
                            this.input
                                .update(cx, |s, cx| s.set_value(path.to_owned(), window, cx));
                            this.error = None;
                        } else {
                            this.error = Some(crate::i18n::text("pdf.external.destination").into());
                        }
                    }
                    Ok(_) => {}
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
        {
            self.browsing = false;
            self.error = Some(format!("{e:#}"));
        }
        cx.notify();
    }
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browsing {
            return;
        }
        let output = PathBuf::from(self.input.read(cx).value().to_string());
        let review = self.review.clone();
        let result = self
            .owner
            .update_entity(cx, move |this, cx| {
                this.save_annotated_reviewed(review, output, cx)
            })
            .and_then(|r| r);
        match result {
            Ok(()) => window.remove_window(),
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                cx.notify();
            }
        }
    }
}
impl Render for SaveAnnotatedDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(ds::SURFACE))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon("pdf", ds::ACCENT, 22.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(display_untrusted(&self.review.source.display_name, 140)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(ds::MUTED))
                    .child(crate::i18n::format_text(
                        "pdf.external.annotation-count",
                        &[
                            ("included", self.review.annotations.len().to_string()),
                            ("omitted", self.review.omitted.to_string()),
                        ],
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
                    .child(
                        ds::action(
                            "save-annotated-browse",
                            "folder",
                            crate::i18n::action("pdf.external.browse"),
                            false,
                        )
                        .when(self.browsing, |d| d.opacity(0.4))
                        .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .children(self.error.as_ref().map(|s| {
                div()
                    .text_xs()
                    .text_color(rgb(ds::DANGER))
                    .child(display_untrusted(s, 300))
            }))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        ds::action(
                            "save-annotated-cancel",
                            "close",
                            crate::i18n::action("pdf.external.cancel"),
                            true,
                        )
                        .on_click(cx.listener(|_, _, window, _| {
                            crate::file_picker::cancel(window);
                            window.remove_window();
                        })),
                    )
                    .child(div().flex_1())
                    .child(
                        ds::action(
                            "save-annotated-confirm",
                            "export",
                            crate::i18n::action("pdf.external.save"),
                            true,
                        )
                        .bg(rgb(ds::SELECTED))
                        .when(
                            self.browsing || self.input.read(cx).value().is_empty(),
                            |d| d.opacity(0.4),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

impl Workbench {
    pub(super) fn review_save_annotated(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.profiles.require_current()?;
        let r = self
            .reader
            .as_ref()
            .context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(
            !r.loading && !r.exporting && self.job.is_none(),
            "{}",
            crate::i18n::text("pdf.external.busy")
        );
        let item = self
            .item
            .as_ref()
            .filter(|m| m.id == r.source.unit_id)
            .context(crate::i18n::text(
                "reader-label.reader.export-source-changed",
            ))?;
        let (annotations, omitted) = collect_annotations(&r.source, item);
        anyhow::ensure!(
            !annotations.is_empty(),
            "{}",
            crate::i18n::format_text(
                "dynamic.reader.no-exportable-annotations",
                &[("omitted", omitted.to_string())]
            )
        );
        let review = Review {
            root: self.root.clone(),
            source: r.source.clone(),
            revision: item.revision,
            reader_serial: Some(r.open_serial),
            annotations,
            omitted,
        };
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or_default();
        let name = format!(
            "annotated-v{}-{timestamp}.pdf",
            review.source.attachment_version
        );
        let suggested = review
            .root
            .canonicalize()?
            .parent()
            .and_then(|p| p.join(&name).to_str().map(str::to_owned))
            .unwrap_or_default();
        owned_dialog::open(
            window,
            cx,
            DialogSpec::new(crate::i18n::text("pdf.external.save-as"), 660., 220.)
                .min_size(500., 190.),
            move |owner, window, cx| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(crate::i18n::text("pdf.external.destination"))
                        .default_value(suggested)
                });
                SaveAnnotatedDialog {
                    owner,
                    review,
                    input,
                    suggested_name: name,
                    error: None,
                    browsing: false,
                }
            },
        )?;
        Ok(())
    }
    fn save_annotated_reviewed(
        &mut self,
        review: Review,
        output: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.profiles.require_current()?;
        anyhow::ensure!(
            self.root == review.root
                && self.job.is_none()
                && self.reader.as_ref().is_some_and(|r| Some(r.open_serial)
                    == review.reader_serial
                    && r.source_matches(&review.source)
                    && !r.loading
                    && !r.exporting),
            "{}",
            crate::i18n::text("reader-label.reader.export-source-changed")
        );
        let current = self.lib()?.load(&review.source.unit_id)?;
        anyhow::ensure!(
            current.revision == review.revision
                && reader::current_annotation_source(&review.source, &current),
            "{}",
            crate::i18n::text("reader-label.reader.export-source-changed")
        );
        let (annotations, omitted) = collect_annotations(&review.source, &current);
        anyhow::ensure!(
            annotations == review.annotations && omitted == review.omitted,
            "{}",
            crate::i18n::text("reader-label.reader.export-source-changed")
        );
        self.begin_annotated_export(output, annotations, omitted, false, cx)
    }

    fn show_external_review(
        &mut self,
        review: Review,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.profiles.require_current()?;
        anyhow::ensure!(
            self.job.is_none(),
            "{}",
            crate::i18n::text("pdf.external.busy")
        );
        owned_dialog::open(
            window,
            cx,
            DialogSpec::new(crate::i18n::text("pdf.external.open"), 520., 196.)
                .min_size(445., 180.),
            move |owner, _, _| ExternalPdfDialog {
                owner,
                review,
                error: None,
            },
        )?;
        Ok(())
    }
    pub(super) fn review_external_attachment(
        &mut self,
        attachment_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let item = self
            .item
            .as_ref()
            .context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        let a = item
            .attachments
            .iter()
            .find(|a| a.id == attachment_id && a.media_type == "application/pdf")
            .context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        let source = reader::Source {
            unit_id: item.id.clone(),
            attachment_id: a.id.clone(),
            attachment_version: a.version,
            delta_id: None,
            path: PathBuf::new(),
            display_name: a.file_name.clone(),
            sha256: a.sha256.clone(),
            bytes: a.size,
        };
        self.show_external_review(
            Review {
                root: self.root.clone(),
                source,
                revision: item.revision,
                reader_serial: None,
                annotations: vec![],
                omitted: 0,
            },
            window,
            cx,
        )
    }
    pub(super) fn review_external_reader(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let r = self
            .reader
            .as_ref()
            .context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(
            !r.loading && !r.exporting,
            "{}",
            crate::i18n::text("pdf.external.busy")
        );
        let item = self
            .item
            .as_ref()
            .filter(|m| m.id == r.source.unit_id)
            .context(crate::i18n::text(
                "reader-label.reader.export-source-changed",
            ))?;
        let (annotations, omitted) = collect_annotations(&r.source, item);
        self.show_external_review(
            Review {
                root: self.root.clone(),
                source: r.source.clone(),
                revision: item.revision,
                reader_serial: Some(r.open_serial),
                annotations,
                omitted,
            },
            window,
            cx,
        )
    }
    fn open_external_reviewed(
        &mut self,
        review: Review,
        marked: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.profiles.require_current()?;
        anyhow::ensure!(
            self.root == review.root && self.job.is_none(),
            "{}",
            crate::i18n::text("reader-label.reader.export-source-changed")
        );
        let current = self.lib()?.load(&review.source.unit_id)?;
        anyhow::ensure!(
            current.revision == review.revision
                && reader::current_annotation_source(&review.source, &current),
            "{}",
            crate::i18n::text("reader-label.reader.export-source-changed")
        );
        if let Some(serial) = review.reader_serial {
            anyhow::ensure!(
                self.reader.as_ref().is_some_and(|r| r.open_serial == serial
                    && r.source_matches(&review.source)
                    && !r.loading
                    && !r.exporting),
                "{}",
                crate::i18n::text("reader-label.reader.export-source-changed")
            );
        }
        if marked {
            anyhow::ensure!(
                review.reader_serial.is_some() && !review.annotations.is_empty(),
                "{}",
                crate::i18n::text("reader-label.reader.export-source-changed")
            );
            let (annotations, omitted) = collect_annotations(&review.source, &current);
            anyhow::ensure!(
                annotations == review.annotations && omitted == review.omitted,
                "{}",
                crate::i18n::text("reader-label.reader.export-source-changed")
            );
            let dir = viewer_directory(&review.root)?;
            let reservation = tempfile::Builder::new()
                .prefix("annotated-")
                .suffix(".pdf")
                .tempfile_in(dir)?;
            let output = reservation.path().to_owned();
            reservation.close()?;
            return self.begin_annotated_export(output, annotations, omitted, true, cx);
        }
        let source = review.source;
        let root = review.root;
        let revision = review.revision;
        self.start_job(
            crate::i18n::text("pdf.external.preparing"),
            false,
            move |lib, _| {
                anyhow::ensure!(
                    lib.root() == root.canonicalize()?,
                    "PDF source library changed"
                );
                let current = lib.load(&source.unit_id)?;
                anyhow::ensure!(
                    current.revision == revision
                        && reader::current_annotation_source(&source, &current),
                    "reviewed PDF source changed"
                );
                let dir = viewer_directory(&root)?;
                let path = lib.open_readonly_pdf_version(
                    &source.unit_id,
                    &source.attachment_id,
                    source.attachment_version,
                    source.delta_id.as_deref(),
                    &source.sha256,
                    source.bytes,
                    &dir,
                )?;
                let mut result = jobs::Outcome::message(crate::i18n::text("pdf.external.warning"));
                result.open_path = Some(path);
                result.skip_refresh = true;
                Ok(result)
            },
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_clobber_save_as_outside_library_and_viewer_only_fixed_directory() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("library");
        std::fs::create_dir(&root)?;
        let units = root.join("units");
        std::fs::create_dir(&units)?;
        let external = root.join("ExternalEdits");
        std::fs::create_dir(&external)?;
        assert!(export_target(&root, units.join("bad.pdf"), false).is_err());
        assert!(export_target(&root, external.join("bad.pdf"), false).is_err());
        let out = temp.path().join("marked");
        let expected = temp.path().canonicalize()?.join("marked.pdf");
        assert_eq!(export_target(&root, out, false)?, expected);
        std::fs::write(&expected, b"keep")?;
        assert!(export_target(&root, expected.clone(), false).is_err());
        assert_eq!(std::fs::read(&expected)?, b"keep");
        let viewer = viewer_directory(&root)?;
        assert!(export_target(&root, viewer.join("unique.pdf"), true).is_ok());
        assert!(export_target(&root, temp.path().join("wrong.pdf"), true).is_err());
        #[cfg(unix)]
        {
            let alias = temp.path().join("alias");
            std::os::unix::fs::symlink(&units, &alias)?;
            assert!(export_target(&root, alias.join("bad.pdf"), false).is_err());
            let dangling = temp.path().join("dangling.pdf");
            std::os::unix::fs::symlink(temp.path().join("missing.pdf"), &dangling)?;
            assert!(export_target(&root, dangling, false).is_err());
        }
        Ok(())
    }
}
