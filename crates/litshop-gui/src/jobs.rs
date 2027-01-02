//! Bounded UI work: one authoritative library writer is moved into a worker for
//! long operations, never opened concurrently, and returned when the job ends.
use anyhow::{anyhow, Result};
use litshop_core::Library;
use litshop_import::{ImportProgress, UnitProgressStatus};
use std::collections::VecDeque;

/// At most this many concrete import events are retained. Their title and key
/// fields are byte-bounded and sanitized by the importer/display constructor.
pub const IMPORT_LOG_CAPACITY: usize = 256;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportProgressEntry {
    pub sequence: u64,
    pub event: ImportProgress,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportProgressView {
    /// Group outcomes processed, inclusive of previously migrated/skipped groups.
    pub done: usize,
    pub total: Option<usize>,
    /// Only durable destination-unit commits are included in these counters.
    pub imported: usize,
    pub skipped: usize,
    pub attachments: usize,
    pub notes: usize,
    pub annotations: usize,
    pub unresolved: usize,
    pub skipped_deleted: usize,
    pub index_warning_count: usize,
    pub unattached: usize,
    pub revision: u64,
    pub dropped: u64,
    pub events: Vec<ImportProgressEntry>,
}
#[derive(Default)]
struct ImportLog {
    view: ImportProgressView,
    events: VecDeque<ImportProgressEntry>,
}
impl ImportLog {
    fn push(&mut self, event: ImportProgress) {
        let event = event.bounded_for_display();
        match &event {
            ImportProgress::Grouped { total } => {
                if self.view.total.is_none() {
                    self.view.total = Some(*total);
                }
            }
            ImportProgress::Units { done, total } => {
                if self.view.total.is_none() {
                    self.view.total = Some(*total);
                }
                if self.view.total == Some(*total) {
                    self.view.done = self.view.done.max((*done).min(*total));
                }
            }
            ImportProgress::UnitFinished {
                status,
                attachments,
                notes,
                annotations,
                ..
            } => {
                // The importer emits exactly one outcome per visited group. A
                // late duplicate after the known denominator cannot increase
                // counts. Detail events never alter committed file/note counts.
                if self.view.total.is_some_and(|total| self.view.done < total) {
                    self.view.done += 1;
                    match status {
                        UnitProgressStatus::Imported => {
                            self.view.imported = self.view.imported.saturating_add(1);
                            self.view.attachments =
                                self.view.attachments.saturating_add(*attachments);
                            self.view.notes = self.view.notes.saturating_add(*notes);
                            self.view.annotations =
                                self.view.annotations.saturating_add(*annotations);
                        }
                        UnitProgressStatus::AlreadyImported => {
                            self.view.skipped = self.view.skipped.saturating_add(1)
                        }
                        UnitProgressStatus::UnattachedAnnotation => {
                            self.view.unattached = self.view.unattached.saturating_add(1)
                        }
                    }
                }
            }
            ImportProgress::Finished {
                imported,
                skipped,
                attachments,
                notes,
                annotations,
                unresolved,
                skipped_deleted,
                index_warning_count,
            } => {
                // Durably imported counts are independent of derived-index warnings.
                // No synthetic progress is generated during snapshot or indexing.
                self.view.imported = *imported;
                self.view.skipped = *skipped;
                self.view.attachments = *attachments;
                self.view.notes = *notes;
                self.view.annotations = *annotations;
                self.view.unresolved = *unresolved;
                self.view.skipped_deleted = *skipped_deleted;
                self.view.index_warning_count = *index_warning_count;
            }
            _ => {}
        }
        self.view.revision = self.view.revision.saturating_add(1);
        if self.events.len() == IMPORT_LOG_CAPACITY {
            self.events.pop_front();
            self.view.dropped = self.view.dropped.saturating_add(1);
        }
        self.events.push_back(ImportProgressEntry {
            sequence: self.view.revision,
            event,
        });
    }
    fn view(&self) -> ImportProgressView {
        let mut view = self.view.clone();
        view.events = self.events.iter().cloned().collect();
        view
    }
}

#[derive(Debug)]
pub struct JobCancelled;
impl std::fmt::Display for JobCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("任务已取消；已确认的本地修订仍保留。")
    }
}
impl std::error::Error for JobCancelled {}
pub fn is_cancelled_error(error: &anyhow::Error) -> bool {
    error.downcast_ref::<JobCancelled>().is_some()
}

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};

#[derive(Clone)]
pub struct Control {
    progress: Arc<Mutex<String>>,
    import: Arc<Mutex<Option<ImportLog>>>,
    cancel: Arc<AtomicBool>,
}
impl Control {
    pub fn new(initial: &str) -> Self {
        Self {
            progress: Arc::new(Mutex::new(initial.to_owned())),
            import: Arc::new(Mutex::new(None)),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn report(&self, text: impl Into<String>) {
        if let Ok(mut p) = self.progress.lock() {
            *p = text.into();
        }
    }
    /// Record typed import telemetry. Generic jobs remain on report/text and
    /// never allocate an import ring. No UI rendering happens on the worker.
    pub fn report_import(&self, event: ImportProgress) {
        if let Ok(mut state) = self.import.lock() {
            state.get_or_insert_with(ImportLog::default).push(event);
        }
    }
    #[cfg(test)]
    pub fn import_progress(&self) -> Option<ImportProgressView> {
        self.import_progress_since(None)
    }
    /// A stable ring revision means the entire bounded event list is unchanged.
    /// Avoid cloning filenames and rebuilding the scroll presentation merely
    /// because the periodic job poll woke during a large copy.
    pub fn import_progress_since(&self, known: Option<u64>) -> Option<ImportProgressView> {
        let ring=self.import.lock().ok()?;
        let log=ring.as_ref()?;
        if known==Some(log.view.revision) { None } else { Some(log.view()) }
    }
    pub fn text(&self) -> String {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub fn check(&self) -> Result<()> {
        if self.cancelled() {
            Err(anyhow!(JobCancelled))
        } else {
            Ok(())
        }
    }
    pub fn flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
}

#[derive(Default)]
pub struct Outcome {
    pub message: String,
    pub import_index_warning_count: usize,
    /// The converter returned committed results, but the supplementary
    /// report could not be durably published. This is not a failed import.
    pub import_report_unverified: bool,
    pub selected: Option<String>,
    pub startup_projection:Option<crate::startup_projection::StartupProjection>,
    pub trash_page: Option<crate::trash_ui::PageUpdate>,
    pub trash_target: Option<crate::trash_ui::TrashTarget>,
    pub trash_review: Option<crate::trash_ui::RestoreReview>,
    pub trash_deleted: Option<String>,
    pub external: Option<litshop_external::Session>,
    pub resume_external: Option<litshop_external::Session>,
    pub external_report: Option<(std::path::PathBuf, String)>,
    pub reader: Option<(crate::reader::Source, u32)>,
    pub reader_viewport: Option<crate::reader::ViewportReply>,
    pub publication: Option<crate::publication_ui::Publication>,
    pub encoding_reopen:Option<crate::reader_encoding::Reopen>,
    pub reader_comparison:Option<crate::reader_comparison_ui::ComparisonBatch>,
    pub comparison_publication_update:Option<crate::publication_ui::ComparisonPublicationUpdate>,
    pub search_source: Option<crate::workbench_ui::SearchSourceView>,
    pub media: Option<crate::media_ui::MediaSource>,
    pub note_history: Option<(String, Vec<litshop_core::NoteHistoryEntry>)>,
    pub note_history_preview: Option<String>,
    pub close_rich_note: bool,
    pub rich_saved: Option<litshop_pdf::notes::NoteDocument>,
    pub note_source: Option<crate::rich_ui::NoteSourceView>,
    pub note_backlinks: Option<crate::note_backlink_ui::BacklinkView>,
    pub note_image: Option<(String, String, crate::reader::PageImage)>,
    pub ocr_review: Option<crate::ocr_ui::Review>,
    pub close_ocr_editor: bool,
    pub clear_ocr_review: bool,
    pub plugins: Option<Vec<litshop_plugin_host::PluginManifest>>,
    pub plugin_review: Option<crate::plugin_ui::ReviewedPlugin>,
    pub clear_plugin_review: bool,
    pub plugin_run_review: Option<crate::plugin_ui::PluginRunReview>,
    pub clear_plugin_run_review: bool,
    pub plugin_menu_review: Option<crate::plugin_menu_ui::MenuConsent>,
    pub plugin_menu_catalog: Option<litshop_plugin_host::MenuCatalog>,
    pub plugin_provider_result: Option<crate::plugin_menu_ui::ProviderView>,
    pub recapture: Option<std::path::PathBuf>,
    pub search_hits: Option<Vec<litshop_core::SearchHit>>,
    pub service_output: Option<String>,
    pub remote_plan: Option<crate::services_ui::RemotePlan>,
    pub conflict: Option<crate::conflict_ui::ConflictReview>,
    pub annotation_review: Option<crate::annotation_merge_ui::AnnotationReview>,
    pub clear_annotation_review: bool,
    pub clear_annotation_note_selection:Option<u64>,
    pub reader_markup: Option<crate::reader_ui::MarkupCompletion>,
    pub reader_annotation_clear:Option<crate::reader_ui::AnnotationClearCompletion>,
    pub clear_record_review: bool,
    pub sync_preview: Option<litshop_sync::LibrarySyncPreview>,
    pub sync_result:Option<litshop_sync::LibrarySyncOutcome>,
    pub sync_status_unavailable:bool,
    pub sync_binding: Option<[u8; 32]>,
    pub merged_approval: Option<(String, litshop_sync::MergedPushApproval)>,
    pub independent_discovery: Option<crate::sync_recovery_ui::IndependentDiscoveryView>,
    pub gate_repair_review: Option<crate::sync_recovery_ui::GateRepairReview>,
    pub clear_gate_repair_review: bool,
    pub maintenance_review: Option<crate::maintenance_ui::MaintenanceReview>,
    pub plaintext_index_queue: Option<Vec<litshop_core::PlaintextIndexCursor>>,
    pub semantic_index_queue: Option<Vec<litshop_core::SemanticIndexCursor>>,
    pub pdf_index_queue: Option<Vec<litshop_core::PdfIndexCursor>>,
    pub index_changed: bool,
    pub independent_recovery: Option<crate::sync_recovery_ui::IndependentRecoveryView>,
    pub fulltext_recovery: Option<crate::sync_recovery_ui::FullTextRecovery>,
    pub organization_review: Option<litshop_core::OrganizationMergePreview>,
    pub organization_approval: Option<litshop_sync::MetadataMergeApproval>,
    pub sync_status: Option<litshop_sync::DeviceSyncStatus>,
    pub plaintext_connection: Option<crate::services_ui::PlainConnection>,
    pub clear_sync_preview: bool,
    pub clear_conflict: bool,
    pub stable_selected: Option<String>,
    pub stable_saved_selected: Option<String>,
    pub clear_stable_saved_edit: bool,
    pub clear_deleted_saved: bool,
    pub stable_member_plan: Option<crate::stable_organization::MemberPlan>,
    pub clear_stable_member_plan: bool,
    pub org_history: Option<Vec<(u64, usize, usize)>>,
    pub catalog: Option<crate::services_ui::CatalogView>,
    pub record_preview: Option<litshop_capture::Record>,
    pub clear_record_preview: bool,
    pub feed_preview: Option<Vec<litshop_capture::FeedEntry>>,
    pub batch_preview: Option<Vec<litshop_core::MetadataChange>>,
    pub batch_bound_selection: Option<std::collections::BTreeSet<String>>,
    pub clear_batch_preview: bool,
    pub close_metadata: bool,
    pub metadata_review: Option<crate::workbench_ui::MetadataReview>,
    pub skip_refresh: bool,
    pub open_path: Option<std::path::PathBuf>,
    pub library_transfer_review: Option<litshop_core::LibraryTransferReview>,
    pub library_transfer_applied: Option<litshop_core::LibraryTransferApplied>,
}
impl Outcome {
    pub fn message(s: impl Into<String>) -> Self {
        Self {
            message: s.into(),
            ..Default::default()
        }
    }
    pub fn select(s: impl Into<String>, id: String) -> Self {
        Self {
            message: s.into(),
            selected: Some(id),
            ..Default::default()
        }
    }
}
pub struct Done {
    pub library: Option<Library>,
    pub result: Result<Outcome>,
}
pub struct State {
    pub control: Control,
    pub receiver: mpsc::Receiver<(Done, Option<crate::coverage_notice::Snapshot>)>,
    pub cancellable: bool,
    /// Only the three immutable attachment-open entry points set this.
    pub reader_open: bool,
    pub reader_target:Option<(String,String,Option<String>)>,
    pub background_index: bool,
    pub last_progress: String,
}
impl State {
    pub fn start(
        library: Option<Library>,
        label: &str,
        cancellable: bool,
        reader_open: bool,
        f: impl FnOnce(Option<Library>, Control) -> Done + Send + 'static,
    ) -> Self {
        let control = Control::new(label);
        let worker = control.clone();
        let (tx, receiver) = mpsc::channel();
        // Ownership of the writer moves to the background thread.
        // If the worker panics, the writer is dropped and the lock released;
        // UI detects the disconnected completion channel and offers reopen.
        std::thread::spawn(move || {
            let result = f(library, worker);
            let snapshot = if reader_open{None}else{result.library.as_ref().map(crate::coverage_notice::Snapshot::read)};
            let _ = tx.send((result, snapshot));
        });
        Self {
            control,
            receiver,
            cancellable,
            reader_open,
            reader_target:None,
            background_index: false,
            last_progress: label.to_owned(),
        }
    }
}

#[cfg(test)]
mod import_progress_tests {
    use super::*;
    use litshop_import::{AttachmentProgressStatus, UnitProgressStatus};
    #[test]
    fn import_ring_bounded_utf8_and_preserves_committed_counts() {
        let control = Control::new("initial");
        assert!(control.import_progress().is_none());
        control.report("generic");
        assert_eq!(control.text(), "generic");
        control.report_import(ImportProgress::Snapshot);
        control.report_import(ImportProgress::Grouped { total: 2 });
        for _ in 0..(IMPORT_LOG_CAPACITY + 7) {
            control.report_import(ImportProgress::UnitStarted {
                key: "/private/path".into(),
                title: "研究".repeat(1000),
            });
            control.report_import(ImportProgress::AttachmentFinished {
                key: "PDF00001".into(),
                name: Some("source.pdf".into()),
                status: AttachmentProgressStatus::Verified,
            });
        }
        let view = control.import_progress().unwrap();
        assert!(control.import_progress_since(Some(view.revision)).is_none());
        assert_eq!(control.import_progress_since(None), Some(view.clone()));
        assert_eq!(view.events.len(), IMPORT_LOG_CAPACITY);
        assert!(view.dropped > 0);
        assert_eq!(view.done, 0);
        assert_eq!(view.imported, 0);
        assert_eq!(view.attachments, 0);
        assert!(view
            .events
            .windows(2)
            .all(|w| w[0].sequence + 1 == w[1].sequence));
        assert!(view.events.iter().any(|entry| matches!(&entry.event,ImportProgress::UnitStarted { key,title } if key=="[invalid key]" && title.len()<=256 && title.ends_with('…'))));
        let other = control.clone();
        other.report_import(ImportProgress::UnitFinished {
            key: "ARTICLE1".into(),
            title: "Study".into(),
            status: UnitProgressStatus::Imported,
            attachments: 2,
            notes: 1,
            annotations: 1,
        });
        other.report_import(ImportProgress::Units { done: 1, total: 2 });
        other.report_import(ImportProgress::UnitFinished {
            key: "ARTICLE2".into(),
            title: String::new(),
            status: UnitProgressStatus::AlreadyImported,
            attachments: 0,
            notes: 0,
            annotations: 0,
        });
        let view = control.import_progress().unwrap();
        assert_eq!(
            (
                view.done,
                view.total,
                view.imported,
                view.skipped,
                view.attachments,
                view.notes,
                view.annotations
            ),
            (2, Some(2), 1, 1, 2, 1, 1)
        );
        other.cancel();
        assert!(is_cancelled_error(&control.check().unwrap_err()));
        assert!(!is_cancelled_error(&anyhow!("I/O failure")));
        assert_eq!(control.import_progress().unwrap(), view);
    }
}
