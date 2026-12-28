//! Bounded UI work: one authoritative library writer is moved into a worker for
//! long operations, never opened concurrently, and returned when the job ends.
use anyhow::{Result, anyhow};
use litshop_core::Library;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

#[derive(Clone)]
pub struct Control {
    progress: Arc<Mutex<String>>,
    cancel: Arc<AtomicBool>,
}
impl Control {
    pub fn new(initial: &str) -> Self {
        Self {
            progress: Arc::new(Mutex::new(initial.to_owned())),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn report(&self, text: impl Into<String>) {
        if let Ok(mut p) = self.progress.lock() {
            *p = text.into();
        }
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
            Err(anyhow!("任务已取消；已确认的本地修订仍保留。"))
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
    pub selected: Option<String>,
    pub trash_page: Option<crate::trash_ui::PageUpdate>,
    pub trash_target: Option<crate::trash_ui::TrashTarget>,
    pub trash_review: Option<crate::trash_ui::RestoreReview>,
    pub trash_deleted: Option<String>,
    pub external: Option<litshop_external::Session>,
    pub resume_external: Option<litshop_external::Session>,
    pub external_report: Option<(std::path::PathBuf, String)>,
    pub reader: Option<(crate::reader::Source, u32)>,
    pub publication: Option<crate::publication_ui::Publication>,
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
    pub clear_record_review: bool,
    pub sync_preview: Option<litshop_sync::LibrarySyncPreview>,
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
    pub receiver: mpsc::Receiver<Done>,
    pub cancellable: bool,
    pub last_progress: String,
}
impl State {
    pub fn start(
        library: Option<Library>,
        label: &str,
        cancellable: bool,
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
            let _ = tx.send(result);
        });
        Self {
            control,
            receiver,
            cancellable,
            last_progress: label.to_owned(),
        }
    }
}
