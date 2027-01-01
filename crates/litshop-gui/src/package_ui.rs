//! Owned native literature-package dialogs. The child owns the reviewed path,
//! view state and progress; the Workbench alone owns the writer and job. No
//! native chooser or file validation blocks the UI event loop.
use super::*;
use crate::{
    design_system as ds, i18n,
    owned_dialog::{self, DialogOwner, DialogSpec},
};
use gpui::{Animation, AnimationExt as _, ScrollHandle, WeakEntity};

const PATH_DIALOG_HEIGHT: f32 = 234.;
const PROGRESS_DIALOG_HEIGHT: f32 = 500.;
const LOG_ROW_HEIGHT: f32 = 24.;

fn background_action() -> i18n::ActionText {
    let mut action = i18n::action("package.dialog.background");
    action.label = action.full.clone();
    action
}

// ScrollHandle offsets are negative toward the bottom. As the bounded ring
// drops old rows, move the viewport by exactly the removed row heights. A
// surviving event remains at the same pixel; if it was evicted, stop at the
// first remaining event rather than jumping to the tail.
fn preserve_log_offset(offset: gpui::Pixels, previous_first: u64, next_first: u64) -> gpui::Pixels {
    let removed = next_first
        .saturating_sub(previous_first)
        .min(jobs::IMPORT_LOG_CAPACITY as u64);
    (offset + px(removed as f32 * LOG_ROW_HEIGHT)).min(px(0.))
}

use litshop_import::{
    AnnotationProgressStatus, AttachmentProgressStatus, ImportProgress, UnitProgressStatus,
};
use sha2::{Digest, Sha256};

#[derive(Clone, PartialEq, Eq)]
pub enum PackageMode {
    Import,
    Zotero,
    Export { unit_id: String, title: String },
    RecoverDirectory,
}
impl PackageMode {
    fn title(&self) -> &'static str {
        match self {
            Self::Import => "package.dialog.import",
            Self::Zotero => "package.dialog.zotero",
            Self::Export { .. } => "package.dialog.export",
            Self::RecoverDirectory => "package.dialog.recover",
        }
    }
    fn action(&self) -> &'static str {
        match self {
            Self::Import | Self::Zotero => "package-commit-import",
            Self::Export { .. } => "package-commit-export",
            Self::RecoverDirectory => "package-commit-recover",
        }
    }
    fn path_hint(&self) -> &'static str {
        match self {
            Self::Import => "package.dialog.lit-path",
            Self::Zotero => "package.zotero-path",
            Self::Export { .. } => "package.dialog.export-path",
            Self::RecoverDirectory => "package.dialog.recover-path",
        }
    }
    fn icon(&self) -> &'static str {
        match self {
            Self::Import | Self::Zotero => "library-import",
            Self::Export { .. } => "export",
            Self::RecoverDirectory => "folder",
        }
    }
    fn is_import(&self) -> bool {
        matches!(self, Self::Import | Self::Zotero)
    }
    fn cancellable(&self) -> bool { self.is_import() }
    fn requires_lit(&self) -> bool {
        matches!(self, Self::Import | Self::Export { .. })
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Target {
    library: PathBuf,
    selected: Option<String>,
    revision: Option<u64>,
    workspace: WorkbenchMode,
    picker_epoch: u64,
}
impl Target {
    fn capture(owner: &Workbench) -> Self {
        Self {
            library: owner.root.clone(),
            selected: owner.selected.clone(),
            revision: owner.item.as_ref().map(|item| item.revision),
            workspace: owner.mode,
            picker_epoch: owner.picker_epoch,
        }
    }
}
struct Active {
    generation: u64,
    running: Option<Running>,
}
struct Running {
    control: jobs::Control,
    view: Option<WeakEntity<PackageDialog>>,
    mode: PackageMode,
    path: String,
}
pub struct PackagePanel {
    generation: u64,
    active: Option<Active>,
}
impl PackagePanel {
    pub fn new(_window: &mut Window, _cx: &mut Context<Workbench>) -> Self {
        Self {
            generation: 0,
            active: None,
        }
    }
    fn current(&self, generation: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| a.generation == generation)
    }
    // Closing a progress view releases only that incarnation of the UI.
    // The owner keeps the original worker/control until completion.
    fn view_closed(&mut self, generation: u64) {
        if !self.current(generation) { return; }
        if let Some(running) = self.active.as_mut().and_then(|a| a.running.as_mut()) {
            running.view = None;
        } else {
            self.active = None;
        }
    }
    fn background(&self) -> Option<&Running> {
        self.active.as_ref()?.running.as_ref()
            .filter(|r| r.mode.is_import() && r.view.is_none())
    }
    pub fn owns_job(&self, control: &jobs::Control) -> bool {
        self.active
            .as_ref()
            .and_then(|a| a.running.as_ref())
            .is_some_and(|r| Arc::ptr_eq(&r.control.flag(), &control.flag()))
    }
    pub fn progress(&self, control: &jobs::Control, cx: &mut Context<Workbench>) {
        if !self.owns_job(control) {
            return;
        }
        if let Some(view) = self.active.as_ref().and_then(|a| a.running.as_ref())
            .and_then(|r| r.view.as_ref()) {
            let _ = view.update(cx, |view, cx| view.update_progress(cx));
        }
    }
    pub fn finish(
        &mut self,
        control: &jobs::Control,
        result: Completion,
        cx: &mut Context<Workbench>,
    ) {
        if !self.owns_job(control) {
            return;
        }
        let Some(running) = self.active.as_mut().and_then(|a| a.running.take()) else {
            return;
        };
        let Some(view) = running.view else {
            // poll_job already published the real completion/partial/error to
            // the owner's feedback. Release the background slot, not the writer.
            self.active = None;
            return;
        };
        let _ = view.update(cx, |view, cx| {
            view.update_progress(cx);
            let mut result = result;
            // The importer only emits Finished after successful conversion
            // and index verification (which permits verified derivation warnings). A subsequent report-publication error must not
            // misrepresent the already committed work as failed conversion.
            if result.kind == TerminalKind::Failed
                && view.progress.as_ref().is_some_and(|p| {
                    p.events
                        .last()
                        .is_some_and(|entry| matches!(entry.event, ImportProgress::Finished { .. }))
                })
            {
                let deferred = view.progress.as_ref().is_some_and(|p| p.index_warning_count != 0);
                result.kind = if deferred { TerminalKind::IndexDeferred } else { TerminalKind::Completed };
                let warning = std::mem::replace(
                    &mut result.detail,
                    i18n::text(if deferred { "package.dialog.index-deferred" } else { "package.dialog.complete" }).into(),
                );
                result.refresh_warning = Some(match result.refresh_warning.take() {
                    Some(previous) => format!("{warning}\n{previous}"),
                    None => warning,
                });
            }
            view.terminal = Some(result);
            view.control = None;
            cx.notify();
        });
    }
    pub fn cancel_on_owner_drop(&self) {
        if let Some(running) = self
            .active
            .as_ref()
            .and_then(|a| a.running.as_ref())
            .filter(|r| r.mode.cancellable())
        {
            running.control.cancel();
        }
    }
}
/// Project a successful converter return independently of its optional
/// report publication. Only name the report path once its write is verified.
pub(super) fn zotero_committed_outcome(imported:usize,skipped:usize,index_warnings:usize,saved_report:Option<&Path>)->jobs::Outcome{
    let mut args=vec![("imported",imported.to_string()),("skipped",skipped.to_string())];
    if index_warnings!=0{args.push(("warnings",index_warnings.to_string()));}
    if let Some(path)=saved_report{args.push(("path",crate::path_display::visible_path(path)));}
    let key=match (index_warnings==0,saved_report.is_some()){
        (true,true)=>"package.dialog.zotero-finished",
        (false,true)=>"package.dialog.zotero-index-deferred",
        (true,false)=>"package.dialog.zotero-report-unverified",
        (false,false)=>"package.dialog.zotero-index-report-unverified",
    };
    let mut outcome=jobs::Outcome::message(i18n::format_text(key,&args));
    outcome.import_index_warning_count=index_warnings;
    outcome.import_report_unverified=saved_report.is_none();
    outcome
}
/// Route the same committed warning to the inbox even when the import
/// progress modal was closed in favor of background execution.
pub(super) fn notify_import_report_warning(outcome:&jobs::Outcome,notifications:&mut notify::Notify,now:Instant)->bool{
    if !outcome.import_report_unverified{return false}
    notifications.warn_from(notify::Source::Library,&outcome.message,now);
    true
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TerminalKind {
    Completed,
    IndexDeferred,
    Cancelled,
    Failed,
}
pub struct Completion {
    kind: TerminalKind,
    detail: String,
    pub refresh_warning: Option<String>,
}
impl Completion {
    pub fn from_result(result: &Result<jobs::Outcome>) -> Self {
        match result {
            Ok(outcome) => Self {
                kind: if outcome.import_index_warning_count != 0 { TerminalKind::IndexDeferred } else { TerminalKind::Completed },
                detail: outcome.message.clone(),
                refresh_warning: None,
            },
            Err(e) => Self {
                kind: if jobs::is_cancelled_error(e) {
                    TerminalKind::Cancelled
                } else {
                    TerminalKind::Failed
                },
                detail: if jobs::is_cancelled_error(e) {
                    i18n::text("package.dialog.partial-kept").into()
                } else {
                    format!("{e:#}")
                },
                refresh_warning: None,
            },
        }
    }
    pub fn interrupted() -> Self {
        Self {
            kind: TerminalKind::Failed,
            detail: i18n::text("package.dialog.worker-failed").into(),
            refresh_warning: None,
        }
    }
}
struct PackageDialog {
    owner: DialogOwner<Workbench>,
    generation: u64,
    target: Target,
    mode: PackageMode,
    path: Entity<InputState>,
    picked_path: Option<(String, PathBuf)>,
    accepted_path: Option<String>,
    control: Option<jobs::Control>,
    terminal: Option<Completion>,
    phase: String,
    progress: Option<jobs::ImportProgressView>,
    follow: bool,
    // Last frame that requested tail alignment, keyed by log revision,
    // viewport size, and completion state (which changes log height).
    tail_frame: Option<(u64, gpui::Size<gpui::Pixels>, bool)>,
    scroll: ScrollHandle,
    error: Option<String>,
}
impl PackageDialog {
    fn new(
        owner: DialogOwner<Workbench>,
        generation: u64,
        target: Target,
        mode: PackageMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Also clear exact parent state if the native window is closed
        // outside our buttons (the framework checks actual incarnation).
        let _ = owner.on_closed(cx, move |owner, _, cx| {
            owner.package_panel.view_closed(generation);
            cx.notify();
        });
        let close = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            close
                .update(cx, |view, cx| view.request_close(window, cx))
                .unwrap_or(true)
        });
        let path =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::text(mode.path_hint())));
        Self {
            owner,
            generation,
            target,
            mode,
            path,
            picked_path: None,
            accepted_path: None,
            control: None,
            terminal: None,
            phase: String::new(),
            progress: None,
            follow: true,
            tail_frame: None,
            scroll: ScrollHandle::new(),
            error: None,
        }
    }
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Export/recovery still finish in their visible non-cancellable
        // operation. Closing an import is never a cancellation request.
        if self.control.is_some() && !self.mode.is_import() { return false; }
        if !owned_dialog::prepare_child_close(window, cx) { return false; }
        crate::file_picker::cancel(window);
        let generation = self.generation;
        let _ = self.owner.update_entity(cx, |owner, cx| {
            owner.package_panel.view_closed(generation);
            cx.notify();
        });
        true
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(window, cx) {
            window.remove_window();
        }
    }
    fn browse(
        &mut self,
        zotero_db: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            self.control.is_none()
                && self.terminal.is_none()
                && !crate::file_picker::active(window),
            i18n::text("package.dialog.pending")
        );
        let original = self.path.read(cx).value().to_string();
        use crate::file_picker::Request;
        let request = match &self.mode {
            PackageMode::Import => Request::file().filter("Literature", &["lit"]),
            PackageMode::Zotero if zotero_db => Request::file()
                .title("Zotero")
                .filter("SQLite", &["sqlite"]),
            PackageMode::Zotero => Request::folder().title("Zotero"),
            PackageMode::Export { .. } => Request::save()
                .filter("Literature", &["lit"])
                .name("literature.lit"),
            PackageMode::RecoverDirectory => Request::folder(),
        };
        crate::file_picker::request(request, window, cx, move |this, result, window, cx| {
            let selected = (|| -> Result<()> {
                let Some(mut paths) = result? else {
                    return Ok(());
                };
                anyhow::ensure!(
                    this.owner.is_current(cx)
                        && this.control.is_none()
                        && this.terminal.is_none()
                        && this.path.read(cx).value().to_string() == original,
                    i18n::text("package.dialog.expired")
                );
                anyhow::ensure!(paths.len() == 1, i18n::text("package.dialog.one-path"));
                let path = paths.remove(0);
                let text = crate::path_display::visible_text(path
                    .to_str()
                    .context(i18n::text("package.dialog.path-encoding"))?);
                this.picked_path = Some((text.clone(), path));
                this.path
                    .update(cx, |input, cx| input.set_value(text, window, cx));
                Ok(())
            })();
            this.error = selected.err().map(|e| format!("{e:#}"));
            cx.notify();
        })
    }
    fn submit(&mut self, background: bool, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.control.is_none()
                && self.terminal.is_none()
                && !crate::file_picker::active(window),
            i18n::text("package.dialog.pending")
        );
        let exact = self.path.read(cx).value().to_string();
        let path = resolve_review_path(&self.mode, &exact, self.picked_path.as_ref())?;
        let generation = self.generation;
        let mode = self.mode.clone();
        let target = self.target.clone();
        let child = cx.weak_entity();
        let control = self.owner.update_entity(cx, move |owner, cx| {
            owner.commit_package_dialog(generation, target, mode, path, child, cx)
        })??;
        self.phase = control.text();
        self.accepted_path = Some(exact);
        self.control = Some(control);
        self.error = None;
        // Enlarge the compact chooser exactly once when work starts. Never
        // resize on subsequent events or while the progress viewport scrolls.
        if background {
            self.close(window, cx);
            return Ok(());
        }
        let viewport = window.viewport_size();
        if viewport.height < px(PROGRESS_DIALOG_HEIGHT) {
            window.resize(size(viewport.width, px(PROGRESS_DIALOG_HEIGHT)));
        }
        self.update_progress(cx);
        Ok(())
    }
    fn update_progress(&mut self, cx: &mut Context<Self>) {
        let Some(control) = &self.control else {
            return;
        };
        let phase = control.text();
        let progress = control.import_progress_since(self.progress.as_ref().map(|p|p.revision));
        let changed = phase != self.phase || progress.is_some();
        if changed {
            self.phase = phase;
            // An unchanged ring means no new scroll geometry. Preserve both
            // the user's current scroll and the latest displayed counters.
            if let Some(progress)=progress {
                if !self.follow {
                    if let (Some(previous), Some(next)) = (
                        self.progress.as_ref().and_then(|p|p.events.first()),
                        progress.events.first(),
                    ) {
                        let mut offset = self.scroll.offset();
                        offset.y = preserve_log_offset(offset.y, previous.sequence, next.sequence);
                        self.scroll.set_offset(offset);
                    }
                }
                self.progress=Some(progress);
            }
            cx.notify();
        }
    }
    fn report(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        self.error = result.err().map(|e| format!("{e:#}"));
        cx.notify();
    }
}
fn resolve_review_path(mode:&PackageMode, displayed:&str, picked:Option<&(String,PathBuf)>)->Result<PathBuf> {
    if let Some((_, exact))=picked.filter(|(label,_)|label==displayed) {
        // Validate the original authority, not the UI projection.
        return review_path(mode, exact.to_str().context(i18n::text("package.dialog.path-encoding"))?);
    }
    review_path(mode,displayed)
}
fn review_path(mode: &PackageMode, exact: &str) -> Result<PathBuf> {
    let path = PathBuf::from(exact);
    anyhow::ensure!(
        !exact.is_empty() && path.is_absolute(),
        i18n::text("package.dialog.absolute")
    );
    anyhow::ensure!(
        !mode.requires_lit()
            || path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("lit")),
        i18n::text("package.dialog.suffix")
    );
    Ok(path)
}
impl Workbench {
    pub fn open_package_panel(
        &mut self,
        mode: PackageMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if owned_dialog::active(window, cx) {
            owned_dialog::focus_active(window, cx);
            return Ok(());
        }
        let resume = self.package_panel.background().map(|r| (r.mode.clone(), r.path.clone(), r.control.clone()));
        let mode = if let Some((running_mode, _, _)) = &resume {
            anyhow::ensure!(mode.is_import(), i18n::text("package.dialog.pending"));
            running_mode.clone()
        } else {
            self.lib()?;
            if !matches!(mode, PackageMode::Export { .. }) && !self.guard_switch(cx) {
                return Ok(());
            }
            mode
        };
        let generation = self
            .package_panel
            .generation
            .checked_add(1)
            .context("package dialog generation exhausted")?;
        let target = Target::capture(self);
        let title = i18n::text(mode.title());
        let dialog_icon = mode.icon();
        let height = if resume.is_some() { PROGRESS_DIALOG_HEIGHT } else { PATH_DIALOG_HEIGHT };
        let mounted = std::cell::RefCell::new(None);
        let mut running = resume.map(|(mode, path, control)| Running { mode, path, control, view: None });
        let display = running.as_ref().map(|r| (r.path.clone(), r.control.clone()));
        let mounted = std::rc::Rc::new(mounted);
        let mount = mounted.clone();
        owned_dialog::open(
            window,
            cx,
            DialogSpec::new(title, 680., height).icon(dialog_icon).min_size(560., PATH_DIALOG_HEIGHT),
            move |owner, window, cx| {
                let mut dialog = PackageDialog::new(owner, generation, target, mode, window, cx);
                if let Some((path, control)) = display {
                    dialog.phase = control.text();
                    dialog.progress = control.import_progress_since(None);
                    dialog.control = Some(control);
                    dialog.accepted_path = Some(path);
                    *mount.borrow_mut() = Some(cx.weak_entity());
                }
                dialog
            },
        )?;
        if let Some(running) = &mut running { running.view = mounted.take(); }
        self.package_panel.generation = generation;
        self.package_panel.active = Some(Active { generation, running });
        cx.notify();
        Ok(())
    }
    pub(super) fn background_import_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let running = self.package_panel.background()?;
        let mode = running.mode.clone();
        let control = running.control.clone();
        let mut label = background_action();
        label.full = control.text().into();
        Some(button("package-background-resume", label).on_click(cx.listener(move |this, _, window, cx| {
            if this.package_panel.background().is_some_and(|r| Arc::ptr_eq(&r.control.flag(), &control.flag())) {
                if let Err(e) = this.open_package_panel(mode.clone(), window, cx) {
                    this.report(Err(e), "");
                }
                cx.notify();
            }
        })))
    }
    pub fn open_export_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let item = self
            .item
            .as_ref()
            .context(i18n::text("package.dialog.select-export"))?;
        self.open_package_panel(
            PackageMode::Export {
                unit_id: item.id.clone(),
                title: item.title.clone(),
            },
            window,
            cx,
        )
    }
    fn commit_package_dialog(
        &mut self,
        generation: u64,
        target: Target,
        mode: PackageMode,
        path: PathBuf,
        view: WeakEntity<PackageDialog>,
        cx: &mut Context<Self>,
    ) -> Result<jobs::Control> {
        anyhow::ensure!(
            self.package_panel.current(generation)
                && self
                    .package_panel
                    .active
                    .as_ref()
                    .is_some_and(|a| a.running.is_none())
                && Target::capture(self) == target,
            i18n::text("package.dialog.expired")
        );
        if !matches!(mode, PackageMode::Export { .. }) {
            anyhow::ensure!(self.guard_switch(cx), i18n::text("package.dialog.draft"));
        }
        let accepted_path = crate::path_display::visible_path(&path);
        match &mode {
            PackageMode::Import => self.import_package(path, cx)?,
            PackageMode::Zotero => self.import_zotero(path, cx)?,
            PackageMode::Export { unit_id, .. } => {
                anyhow::ensure!(
                    self.selected_id()? == *unit_id,
                    i18n::text("package.dialog.expired")
                );
                let revision = target
                    .revision
                    .context(i18n::text("package.dialog.expired"))?;
                self.export_package(path, revision, cx)?;
            }
            PackageMode::RecoverDirectory => self.recover_unit(path, cx)?,
        }
        let control = self
            .job
            .as_ref()
            .context("package worker did not start")?
            .control
            .clone();
        self.package_panel
            .active
            .as_mut()
            .expect("validated active package dialog")
            .running = Some(Running {
            control: control.clone(),
            view: Some(view),
            path: accepted_path,
            mode,
        });
        Ok(control)
    }
}

/// All event text comes from actual importer callbacks. "Verified" means
/// verified in staging; only UnitFinished updates the durable unit counters.
pub fn progress_line(event: &ImportProgress) -> String {
    use ImportProgress::*;
    match event {
        Snapshot => i18n::text("package.zotero-snapshot").into(),
        Grouped { total } => {
            i18n::format_text("package.event.grouped", &[("total", total.to_string())])
        }
        Units { done, total } => i18n::format_text(
            "package.event.units",
            &[("done", done.to_string()), ("total", total.to_string())],
        ),
        UnitStarted { key, title } => i18n::format_text(
            "package.event.unit-start",
            &[
                ("key", approval_visible(key)),
                ("title", approval_visible(title)),
            ],
        ),
        AttachmentStarted { key, name } => i18n::format_text(
            "package.event.attachment-start",
            &[("key", attachment_label(key, name.as_deref()))],
        ),
        AttachmentFinished { key, name, status } => {
            let key_name = match status {
                AttachmentProgressStatus::Verified => "package.event.attachment-staged",
                AttachmentProgressStatus::LinkOnly => "package.event.attachment-link",
                AttachmentProgressStatus::Unresolved => "package.event.attachment-unresolved",
            };
            i18n::format_text(key_name, &[("key", attachment_label(key, name.as_deref()))])
        }
        NoteFinished { key, structured } => i18n::format_text(
            if *structured {
                "package.event.note-structured"
            } else {
                "package.event.note"
            },
            &[("key", approval_visible(key))],
        ),
        AnnotationFinished { key, status } => {
            let label = match status {
                AnnotationProgressStatus::Converted => "package.event.annotation",
                AnnotationProgressStatus::UnresolvedGeometry => "package.event.annotation-geometry",
                AnnotationProgressStatus::MissingAttachment => "package.event.annotation-missing",
            };
            i18n::format_text(label, &[("key", approval_visible(key))])
        }
        UnitFinished {
            key,
            title,
            status,
            attachments,
            notes,
            annotations,
        } => {
            let item = if title.is_empty() {
                approval_visible(key)
            } else {
                format!("{} · {}", approval_visible(key), approval_visible(title))
            };
            match status {
                UnitProgressStatus::Imported => i18n::format_text(
                    "package.event.unit-committed",
                    &[
                        ("item", item),
                        ("attachments", attachments.to_string()),
                        ("notes", notes.to_string()),
                        ("annotations", annotations.to_string()),
                    ],
                ),
                UnitProgressStatus::AlreadyImported => {
                    i18n::format_text("package.event.unit-skipped", &[("item", item)])
                }
                UnitProgressStatus::UnattachedAnnotation => {
                    i18n::format_text("package.event.unit-orphan", &[("item", item)])
                }
            }
        }
        Relations => i18n::text("package.zotero-relations").into(),
        RelationsFinished {
            resolved,
            unresolved,
        } => i18n::format_text(
            "package.event.relations",
            &[
                ("resolved", resolved.to_string()),
                ("unresolved", unresolved.to_string()),
            ],
        ),
        Index => i18n::text("package.zotero-index").into(),
        Finished {
            imported,
            skipped,
            attachments,
            notes,
            annotations,
            unresolved,
            skipped_deleted,
            ..
        } => i18n::format_text(
            "package.event.finished",
            &[
                ("imported", imported.to_string()),
                ("skipped", skipped.to_string()),
                ("attachments", attachments.to_string()),
                ("notes", notes.to_string()),
                ("annotations", annotations.to_string()),
                ("unresolved", unresolved.to_string()),
                ("deleted", skipped_deleted.to_string()),
            ],
        ),
    }
}
fn attachment_label(key: &str, name: Option<&str>) -> String {
    match name.filter(|v| !v.is_empty()) {
        Some(name) => format!("{} · {}", approval_visible(key), approval_visible(name)),
        None => approval_visible(key),
    }
}
fn multiline_visible(text: &str) -> String {
    text.lines()
        .map(approval_visible)
        .collect::<Vec<_>>()
        .join("\n")
}
fn data_row(label: &str, value: &str, id: &'static str) -> Div {
    let value = approval_visible(value);
    let tip: SharedString = value.clone().into();
    div()
        .h(px(24.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .text_color(rgb(ds::MUTED))
                .flex_shrink_0()
                .truncate()
                .child(label.to_owned()),
        )
        .child(
            div()
                .id(id)
                .min_w_0()
                .flex_1()
                .truncate()
                .text_sm()
                .child(value)
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        )
}
fn counter(label: &str, count: usize) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(64.))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(rgb(0xE7E8EB))
        .p_2()
        .flex()
        .flex_col()
        .justify_center()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(rgb(ds::MUTED))
                .truncate()
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_lg()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .truncate()
                .child(count.to_string()),
        )
}
impl PackageDialog {
    fn render_path(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let picker = crate::file_picker::active(window);
        div()
            .id("package-path-body")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .justify_start()
            .gap_3()
            .px_4()
            .pt_4()
            .pb_3()
            // The native operation caption already names this action and
            // carries its icon. There is no duplicate interior title/banner.
            .children(match &self.mode {
                PackageMode::Export { title, .. } => Some(muted(approval_visible(title)).truncate()),
                _ => None,
            })
            .child(data_row(
                i18n::text("package.dialog.library"),
                &crate::path_display::visible_path(&self.target.library),
                "package-dialog-library",
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap_2()
                    .child(muted(i18n::text("package.dialog.source")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().flex_1().min_w_0().child(Input::new(&self.path)))
                            .child(
                                ds::dialog_field_icon(
                                    "package-path-browse",
                                    "folder-open",
                                    i18n::action("package-path-browse"),
                                )
                                .when(picker, |d| d.opacity(0.45))
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if crate::file_picker::active(window) {
                                            return;
                                        }
                                        let r = this.browse(false, window, cx);
                                        this.report(r, cx);
                                    },
                                )),
                            )
                            .children(matches!(self.mode, PackageMode::Zotero).then(|| {
                                ds::dialog_field_icon(
                                    "package-path-database",
                                    "document",
                                    i18n::action("package.dialog.database"),
                                )
                                .when(picker, |d| d.opacity(0.45))
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if crate::file_picker::active(window) {
                                            return;
                                        }
                                        let r = this.browse(true, window, cx);
                                        this.report(r, cx);
                                    },
                                ))
                            })),
                    )
                    .children(picker.then(|| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(muted(i18n::text("package.dialog.picker-open")))
                            .child(div().flex_1())
                            .child(
                                ds::action(
                                    "package-picker-cancel",
                                    "close",
                                    i18n::action("package.dialog.stop-picker"),
                                    true,
                                )
                                .on_click(cx.listener(
                                    |_, _, window, cx| {
                                        crate::file_picker::cancel(window);
                                        cx.notify();
                                    },
                                )),
                            )
                    })),
            )
            .children(self.error.as_ref().map(|e| {
                div()
                    .text_sm()
                    .text_color(rgb(ds::DANGER))
                    .child(multiline_visible(e))
            }))
    }
    fn render_progress(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let running = self.control.as_ref();
        let cancelling = running.is_some_and(jobs::Control::cancelled);
        let status = match self.terminal.as_ref().map(|t| t.kind) {
            Some(TerminalKind::Completed) => "package.dialog.complete",
            Some(TerminalKind::IndexDeferred) => "package.dialog.index-deferred",
            Some(TerminalKind::Cancelled) => "package.dialog.cancelled",
            Some(TerminalKind::Failed) => "package.dialog.failed",
            None if cancelling => "package.dialog.cancelling",
            None => "package.dialog.running",
        };
        let color = match self.terminal.as_ref().map(|t| t.kind) {
            Some(TerminalKind::Completed) => 0x217A52,
            Some(TerminalKind::Cancelled | TerminalKind::IndexDeferred) => ds::WARN,
            Some(TerminalKind::Failed) => ds::DANGER,
            None => ds::INK,
        };
        let icon = match self.terminal.as_ref().map(|t| t.kind) {
            Some(TerminalKind::Completed) => "check",
            Some(TerminalKind::Cancelled) => "stop",
            Some(TerminalKind::Failed | TerminalKind::IndexDeferred) => "warning",
            None if self.mode.is_import() => "library-import",
            None => self.mode.icon(),
        };
        let total = self.progress.as_ref().and_then(|p| p.total);
        let done = self.progress.as_ref().map_or(0, |p| p.done);
        let empty = jobs::ImportProgressView::default();
        let zotero_progress = matches!(self.mode, PackageMode::Zotero)
            .then(|| self.progress.as_ref().unwrap_or(&empty));
        let phase: SharedString = self.phase.clone().into();
        let phase_tip = phase.clone();
        // Request the tail only when drawing a frame that still has Follow
        // enabled. Queuing it in the job-update or click callback can leave a
        // pending bottom flag if the wheel pauses Follow before prepaint.
        let tail_frame = zotero_progress
            .filter(|_| self.follow)
            .map(|p| (p.revision, window.viewport_size(), self.terminal.is_some()));
        if tail_frame.is_some() && self.tail_frame != tail_frame {
            self.scroll.scroll_to_bottom();
        }
        self.tail_frame = tail_frame;
        // Give the measured text a definite width on its first layout pass.
        // GPUI can cache the nowrap text's min-content measurement before a
        // flex item's final width is known, leaving only "..." in a wide row.
        // This row uses 16px horizontal padding, a 24px icon and 8px gap.
        let phase_width = (window.viewport_size().width - px(64.)).max(px(0.));
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                div()
                    .h(px(48.))
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    // Determinate progress already moves the bar; do not
                    // continuously redraw the full scrolling log for a spinner.
                    .child(ds::state_icon(icon, color, 24.))
                    .child(
                        div()
                            .w(phase_width)
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .child(heading(i18n::text(status)).truncate())
                            .child(
                                div()
                                    .id("package-progress-phase")
                                    .w(phase_width)
                                    .min_w_0()
                                    .h(px(20.))
                                    .flex_shrink_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(rgb(ds::MUTED))
                                    .child(phase)
                                    .tooltip(move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(phase_tip.clone())
                                            .build(window, cx)
                                    }),
                            ),
                    ),
            )
            .children(self.accepted_path.as_deref().map(|p| {
                data_row(
                    i18n::text("package.dialog.source"),
                    p,
                    "package-dialog-source",
                )
            }))
            // Reserve identical geometry before and after the importer
            // discovers its denominator. No synthetic totals are displayed.
            .child(
                div()
                    .h(px(30.))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .h(px(20.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(muted(i18n::text("package.dialog.unit-progress")))
                            .children(total.map(|total| {
                                div()
                                    .text_sm()
                                    .truncate()
                                    .child(format!("{done} / {total}"))
                            })),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(rgb(0xE6E7E9))
                            .overflow_hidden()
                            .flex()
                            .children(total.map(|total| {
                                let fraction = if total == 0 {
                                    0.
                                } else {
                                    done.min(total) as f32 / total as f32
                                };
                                div()
                                    .h_full()
                                    .w(gpui::relative(fraction))
                                    .rounded_full()
                                    .bg(rgb(color))
                            }))
                            .children((total.is_none() && running.is_some()).then(|| {
                                div()
                                    .h_full()
                                    .w_full()
                                    .flex()
                                    .child(div().h_full().flex_shrink_0().with_animation(
                                        "package-indeterminate",
                                        Animation::new(Duration::from_millis(1320)).repeat(),
                                        |spacer, delta| spacer.w(gpui::relative(delta * 0.72)),
                                    ))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(0.28))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(rgb(ds::ACCENT)),
                                    )
                            }))
                            .children(
                                (total.is_none()
                                    && self
                                        .terminal
                                        .as_ref()
                                        .is_some_and(|t| matches!(t.kind, TerminalKind::Completed | TerminalKind::IndexDeferred)))
                                .then(|| div().w_full().h_full().rounded_full().bg(rgb(color))),
                            ),
                    ),
            )
            .children(zotero_progress.map(|p| {
                div()
                    .h(px(64.))
                    .flex_shrink_0()
                    .flex()
                    .gap_2()
                    .child(counter(
                        i18n::compact("package.dialog.imported"),
                        p.imported,
                    ))
                    .child(counter(i18n::compact("package.dialog.skipped"), p.skipped))
                    .child(counter(
                        i18n::compact("package.dialog.attachments"),
                        p.attachments,
                    ))
                    .child(counter(i18n::compact("package.dialog.notes"), p.notes))
                    .child(counter(
                        i18n::compact("package.dialog.annotations"),
                        p.annotations,
                    ))
            }))
            .children(zotero_progress.map(|p| {
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .h(px(28.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_xs()
                                    .truncate()
                                    .child(i18n::text("package.dialog.log")),
                            )
                            .children((p.dropped > 0).then(|| {
                                div()
                                    .text_xs()
                                    .text_color(rgb(ds::MUTED))
                                    .min_w_0()
                                    .truncate()
                                    .child(i18n::format_text(
                                        "package.dialog.log-omitted",
                                        &[("count", p.dropped.to_string())],
                                    ))
                            }))
                            .child(div().flex_1())
                            .child(
                                ds::action(
                                    "package-follow-log",
                                    "chevron-down",
                                    i18n::selected(
                                        i18n::action("package.dialog.follow"),
                                        self.follow,
                                    ),
                                    true,
                                )
                                .flex_shrink_0()
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.follow = !this.follow;
                                        this.tail_frame = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .id("package-progress-log")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll_wheel(cx.listener(
                                |this, event: &gpui::ScrollWheelEvent, _, cx| {
                                    // Scrolling upward is an explicit request to
                                    // inspect history. Do not fight the user's wheel.
                                    if this.follow
                                        && event.delta.pixel_delta(px(LOG_ROW_HEIGHT)).y > px(0.)
                                    {
                                        this.follow = false;
                                        this.tail_frame = None;
                                        cx.notify();
                                    }
                                },
                            ))
                            .bg(rgb(0xF8F9FA))
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(0xE5E7EB))
                            .px_2()
                            .py_1()
                            .flex()
                            .flex_col()
                            .children(p.events.iter().map(|entry| {
                                let text = progress_line(&entry.event);
                                let tip: SharedString = text.clone().into();
                                div()
                                    .id(SharedString::from(format!(
                                        "package-event-{}",
                                        entry.sequence
                                    )))
                                    .min_w_0()
                                    .h(px(LOG_ROW_HEIGHT))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(52.))
                                            .flex_shrink_0()
                                            .text_xs()
                                            .truncate()
                                            .text_color(rgb(ds::MUTED))
                                            .child(entry.sequence.to_string()),
                                    )
                                    .child(
                                        div().min_w_0().flex_1().truncate().text_xs().child(text),
                                    )
                                    .tooltip(move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    })
                            })),
                    )
            }))
            .children(self.terminal.as_ref().map(|t| {
                div()
                    .flex_shrink_0()
                    .min_w_0()
                    .h(px(64.))
                    .id("package-completion-message")
                    .overflow_y_scroll()
                    .text_sm()
                    .child(
                        div()
                            .text_color(rgb(if t.kind == TerminalKind::Failed {
                                ds::DANGER
                            } else {
                                ds::INK
                            }))
                            .child(multiline_visible(&t.detail)),
                    )
                    .children(t.refresh_warning.as_ref().map(|w| {
                        div()
                            .mt_1()
                            .text_color(rgb(ds::WARN))
                            .child(multiline_visible(w))
                    }))
            }))
    }
}
impl Render for PackageDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.accepted_path.is_none();
        let picking = crate::file_picker::active(window);
        let can_start = selected && !picking && self.control.is_none() && self.terminal.is_none();
        let running = self.control.is_some();
        let cancellable = running
            && self.mode.cancellable()
            && !self.control.as_ref().is_some_and(jobs::Control::cancelled);
        let body = if selected {
            self.render_path(window, cx).into_any_element()
        } else {
            self.render_progress(window, cx).into_any_element()
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(rgb(ds::SURFACE))
            .text_color(rgb(ds::INK))
            .child(body)
            .child(
                div()
                    .h(px(52.))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(rgb(0xE7E8EB))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .children(selected.then(|| {
                        ds::dialog_button("package-path-cancel", i18n::action("package-path-cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    }))
                    .children((selected && self.mode.is_import()).then(|| {
                        ds::dialog_button("package-start-background", background_action())
                            .when(!can_start, |d| d.opacity(0.45))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if crate::file_picker::active(window) { return; }
                                if let Err(error) = this.submit(true, window, cx) {
                                    this.report(Err(error), cx);
                                }
                            }))
                    }))
                    .children(selected.then(|| {
                        ds::dialog_button(
                            "package-path-commit",
                            i18n::selected(i18n::action(self.mode.action()), true),
                        )
                        .when(!can_start, |d| d.opacity(0.45))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if crate::file_picker::active(window) {
                                return;
                            }
                            let r = this.submit(false, window, cx);
                            this.report(r, cx);
                        }))
                    }))
                    .children((running && self.mode.is_import()).then(|| {
                        ds::dialog_button("package-background", background_action())
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    }))
                    .children((running && self.mode.cancellable()).then(|| {
                        ds::dialog_button("package-cancel-job", i18n::action("cancel-job"))
                            .when(!cancellable, |d| d.opacity(0.45))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(control) = &this.control {
                                    control.cancel();
                                    cx.notify();
                                }
                            }))
                    }))
                    .children(self.terminal.is_some().then(|| {
                        ds::dialog_button(
                            "package-dialog-acknowledge",
                            i18n::action("package.dialog.close"),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    })),
            )
    }
}

#[cfg(test)]
mod modal_tests {
    use super::*;
    #[test]
    fn closing_a_progress_view_preserves_the_exact_import_and_never_requests_cancel() {
        for mode in [PackageMode::Zotero, PackageMode::Import] {
            let ctrl = jobs::Control::new("Importing");
            let mut panel = PackagePanel {
                generation: 8,
                active: Some(Active {
                    generation: 8,
                    running: Some(Running { control: ctrl.clone(), view: None, mode: mode.clone(), path: "reviewed".into() }),
                }),
            };
            panel.view_closed(8);
            assert!(panel.owns_job(&ctrl));
            let job = panel.background().unwrap();
            assert!(job.mode == mode);
            assert_eq!(job.path, "reviewed");
            assert!(!ctrl.cancelled());
            // Even a delayed on_closed for the old window cannot clear a new chooser.
            panel.active = Some(Active { generation: 9, running: None });
            panel.view_closed(8);
            assert!(panel.current(9));
            panel.view_closed(9);
            assert!(panel.active.is_none());
        }
    }
    #[test]
    fn displayed_picker_label_does_not_replace_exact_authority(){
        let exact=if cfg!(windows){PathBuf::from(r"\\?\C:\owned\source.lit")}else{PathBuf::from("/owned/source.lit")};
        let label=crate::path_display::visible_path(&exact);
        let binding=(label.clone(),exact.clone());
        assert_eq!(resolve_review_path(&PackageMode::Import,&label,Some(&binding)).unwrap(),exact);
        let edited=if cfg!(windows){r"C:\owned\other.lit"}else{"/owned/other.lit"};
        assert_eq!(resolve_review_path(&PackageMode::Import,edited,Some(&binding)).unwrap(),PathBuf::from(edited));
    }
    #[test]
    fn paused_log_preserves_surviving_sequence_pixel_offset_when_ring_trims() {
        let row = px(LOG_ROW_HEIGHT);
        let old_offset = -row * 7. - px(5.);
        assert_eq!(
            preserve_log_offset(old_offset, 100, 103),
            -row * 4. - px(5.)
        );
        assert_eq!(preserve_log_offset(old_offset, 100, 100), old_offset);
        assert_eq!(preserve_log_offset(old_offset, 100, 109), px(0.));
        assert_eq!(preserve_log_offset(old_offset, 100, 10000), px(0.));
    }
    #[test]
    fn path_review_preserves_exact_path_and_rejects_wrong_suffix() {
        let base = if cfg!(windows) {
            "C:\\资料\\lab.lit"
        } else {
            "/资料/lab.lit"
        };
        assert_eq!(
            review_path(&PackageMode::Import, base).unwrap(),
            PathBuf::from(base)
        );
        assert!(review_path(&PackageMode::Import, "lab.lit").is_err());
        let wrong = if cfg!(windows) {
            "C:\\资料\\lab.zip"
        } else {
            "/资料/lab.zip"
        };
        assert!(
            review_path(
                &PackageMode::Export {
                    unit_id: "x".into(),
                    title: "x".into()
                },
                wrong
            )
            .is_err()
        );
        let zotero = if cfg!(windows) {
            "C:\\资料\\zotero.sqlite"
        } else {
            "/资料/zotero.sqlite"
        };
        assert_eq!(
            review_path(&PackageMode::Zotero, zotero).unwrap(),
            PathBuf::from(zotero)
        );
    }
    #[test]
    fn committed_zotero_import_reports_actual_counts_and_unverified_report_as_warning(){
        let now=Instant::now();
        for count in [0,3]{
            let outcome=zotero_committed_outcome(11,7,count,None);
            let mut expected=vec![("imported","11".into()),("skipped","7".into())];
            let key=if count==0{"package.dialog.zotero-report-unverified"}else{
                expected.push(("warnings","3".into()));"package.dialog.zotero-index-report-unverified"
            };
            assert_eq!(outcome.message,i18n::format_text(key,&expected));
            assert!(outcome.import_report_unverified);
            assert_eq!(outcome.import_index_warning_count,count);
            assert!(!outcome.message.contains("last-zotero-import-report.json"));
            let mut inbox=notify::Notify::default();
            assert!(notify_import_report_warning(&outcome,&mut inbox,now));
            let notification=inbox.history().next().unwrap();
            assert_eq!(notification.severity,notify::Severity::Warning);
            assert_eq!(notification.source,notify::Source::Library);
            assert_eq!(notification.message,outcome.message);
            let completion=Completion::from_result(&Ok(outcome));
            assert_eq!(completion.kind,if count==0{TerminalKind::Completed}else{TerminalKind::IndexDeferred});
        }
        let path=PathBuf::from("last-zotero-import-report.json");
        let verified=zotero_committed_outcome(11,7,0,Some(&path));
        assert!(!verified.import_report_unverified);
        assert!(verified.message.contains("last-zotero-import-report.json"));
        let mut inbox=notify::Notify::default();
        assert!(!notify_import_report_warning(&verified,&mut inbox,now));
        assert!(inbox.history().next().is_none());
    }
    #[test]
    fn cancellation_classification_does_not_treat_late_cancel_as_failure() {
        let control = jobs::Control::new("import");
        control.cancel();
        let cancelled: Result<jobs::Outcome> = Err(control.check().unwrap_err());
        assert_eq!(
            Completion::from_result(&cancelled).kind,
            TerminalKind::Cancelled
        );
        let mut partial = jobs::Outcome::message("committed with a verified warning");
        partial.import_index_warning_count = 1;
        assert_eq!(Completion::from_result(&Ok(partial)).kind, TerminalKind::IndexDeferred);
        let unrelated: Result<jobs::Outcome> = Err(anyhow!("unrelated failure"));
        assert_eq!(
            Completion::from_result(&unrelated).kind,
            TerminalKind::Failed
        );
        assert_eq!(
            Completion::from_result(&Ok(jobs::Outcome::message("committed"))).kind,
            TerminalKind::Completed
        );
    }
}
#[derive(Clone)]
pub struct RevisionPreview {
    unit: String,
    current: u64,
    current_digest: [u8; 32],
    revision: u64,
    revision_digest: [u8; 32],
    title: String,
    attachments: usize,
    notes: usize,
    annotations: usize,
}
impl Workbench {
    pub fn preview_revision_restore(
        &mut self,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let unit = self.selected_id()?;
        let current_manifest = self.lib()?.load(&unit)?;
        let current = current_manifest.revision;
        let previous = self.lib()?.load_revision(&unit, revision)?;
        anyhow::ensure!(revision != current, "该修订已经是当前版本");
        anyhow::ensure!(
            !current_manifest.deleted && !previous.deleted,
            "历史删除标记不可直接恢复；当前已删除文献请使用回收站活动历史恢复"
        );
        let current_digest = Sha256::digest(serde_json::to_vec(&current_manifest)?).into();
        let revision_digest = Sha256::digest(serde_json::to_vec(&previous)?).into();
        self.revision_preview = Some(RevisionPreview {
            unit,
            current,
            current_digest,
            revision,
            revision_digest,
            title: previous.title,
            attachments: previous.attachments.len(),
            notes: previous.notes.len(),
            annotations: previous.annotations.len(),
        });
        cx.notify();
        Ok(())
    }
    fn confirm_revision_restore(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let review = self.revision_preview.clone().context("尚未审阅历史修订")?;
        anyhow::ensure!(
            self.selected_id()? == review.unit && self.guard_switch(cx),
            "文献已切换或存在草稿，请重新审阅"
        );
        self.start_job(
            "校验并恢复已审阅历史修订",
            false,
            move |lib, _| {
                let current = lib.load(&review.unit)?;
                let target = lib.load_revision(&review.unit, review.revision)?;
                let current_digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&current)?).into();
                let target_digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&target)?).into();
                anyhow::ensure!(
                    !current.deleted
                        && !target.deleted
                        && current.revision == review.current
                        && current_digest == review.current_digest
                        && target_digest == review.revision_digest,
                    "现有修订或历史身份已变化；重新审阅"
                );
                lib.restore_revision(&review.unit, review.revision)?;
                Ok(jobs::Outcome::message(
                    "已生成新的恢复修订，现有全部历史与原始附件保留。",
                ))
            },
            cx,
        )?;
        self.revision_preview = None;
        Ok(())
    }
    pub fn render_revision_preview(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.revision_preview.as_ref()?;
        if self.selected.as_ref() != Some(&review.unit) {
            return None;
        }
        Some(
            card()
                .child(heading(crate::i18n::text(
                    "ui.package-ui.review-historical-restoration",
                )))
                .child(muted(crate::i18n::format_text(
                    "dynamic.package.restore-review",
                    &[
                        ("current", format!("{}", review.current)),
                        ("revision", format!("{}", review.revision)),
                        ("title", format!("{}", review.title)),
                        ("attachments", format!("{}", review.attachments)),
                        ("notes", format!("{}", review.notes)),
                        ("annotations", format!("{}", review.annotations)),
                    ],
                )))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(
                            button(
                                "confirm-history-restore",
                                crate::i18n::action("confirm-history-restore"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Err(e) = this.confirm_revision_restore(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            button(
                                "cancel-history-restore",
                                crate::i18n::action("cancel-history-restore"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.revision_preview = None;
                                cx.notify();
                            })),
                        ),
                ),
        )
    }
}
