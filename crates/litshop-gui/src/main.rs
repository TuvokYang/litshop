#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

//! Native GPUI workbench. All library mutations go through lit-core;
//! the UI is not a second data store.
mod annotation_merge_ui;
mod agent_ui;
mod native_webview_task_owner;
mod quick_assistant_ui;
mod quick_assistant_bridge_ui;
mod native_quick_assistant_bridge;
mod prompt_attachment_preview;
mod backup_ui;
mod conflict_ui;
mod external_monitor;
mod file_picker;
mod path_display;
mod evidence_receipt_model;
mod evidence_receipt_ui;
mod jobs;
mod mcp_write_ui;
mod mcp_manager_ui;
mod native_research_review;
mod research_activity;
mod research_results_ui;
mod reference_sync_ui;
mod media_ui;
mod native_sync_ui;
mod coverage_notice;
mod notify;
mod notify_bridge;
mod notify_ui;
mod ocr_ui;
mod organization;
mod package_ui;
mod pdf_index_ui;
mod plaintext_index_ui;
mod plugin_ui;
mod plugin_menu_ui;
mod profiles_ui;
mod html_attachment;
mod publication_ui;
mod reader_assistant_selection;
mod native_reader_translation_bridge;
mod reader_assistant_ui;
mod reader;
mod native_reader_host;
mod reader_tabs;
mod reader_view_memory;
mod reference_navigation;
mod reader_cascade_menu;
mod submenu_aim;
mod reader_encoding;
mod reader_text_edit_ui;
mod reader_comparison;
mod reader_comparison_ui;
mod reader_research_link;
mod reader_ui;
mod pdf_view_history;
mod reader_annotation_note;
mod pdf_external_ui;
mod records_ui;
mod rich_edit;
mod rich_ui;
mod note_backlink_ui;
mod services_ui;
mod browser_connector_ui;
mod literature_search_ui;
mod stable_organization;
mod startup_projection;
mod recovery_history_ui;
mod import_recovery_ui;
mod sync_dialog_ui;
mod sync_preview_text;
mod sync_preview_rows;
mod sync_recovery_ui;
mod maintenance_ui;
mod trash_ui;
mod workbench_ui;
mod desktop_ui;
mod library_split;
mod library_split_ui;
mod reader_inspector_ui;
mod duplicate_merge_ui;
mod tag_facets_ui;
mod operation_dialog;
mod design_system;
mod native_palette;
mod native_theme;
use native_theme::rgb;
mod window_chrome;
#[cfg(windows)]
mod windows_identity;
mod owned_dialog;
#[cfg(all(windows,feature="native-webview-host"))]
mod native_webview_owner;
mod i18n;

use anyhow::{Context as _, Result, anyhow};
use gpui::{
    App, Application, Bounds, Context, Div, ElementId, Entity, SharedString, Stateful,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
    uniform_list,
};
use gpui_component::{
    input::{Input, InputState},
};
use litshop_core::{AnnotationInput, Library, UnitManifest};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::{
    collections::{BTreeSet, VecDeque},
    env,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const BG: u32 = design_system::APP_BG;
const BORDER: u32 = design_system::LINE;
const INK: u32 = design_system::INK;
const MUTED: u32 = design_system::MUTED;
const ACCENT: u32 = design_system::ACCENT;

fn default_library_root() -> Result<PathBuf> {
    if let Some(path) = env::var_os("LIT_LIBRARY") {
        return Ok(PathBuf::from(path));
    }
    litshop_core::default_library_root()
}

/// Text-only named dialog action. Use the design-system icon action for toolbars.
fn button(id: impl Into<ElementId>, text: i18n::ActionText) -> Stateful<Div> {
    let tip=text.full;
    div()
        .id(id)
        .tab_index(0)
        .focus(|s| s.border_color(rgb(0x777777)).bg(rgb(0xE6E6E6)))
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(if text.selected{0xE5E5E5}else{0xFFFFFF}))
        .border_1()
        .border_color(rgb(BORDER))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0xEFEFEF)))
        .text_color(rgb(INK))
        .text_sm()
        .tooltip(move |window,cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(text.label)
}

fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(18.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(INK))
        .child(text.into())
}

fn muted(text: impl Into<SharedString>) -> Div {
    div().text_sm().text_color(rgb(MUTED)).child(text.into())
}

fn card() -> Div {
    div()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(0xffffff))
        .flex()
        .flex_col()
        .gap_2()
}

struct PendingApproval {
    request: litshop_mcp::ApprovalRequest,
    reply: mpsc::SyncSender<bool>,
    expires_at: Instant,
}
struct PendingMutation {
    request: litshop_mcp::MutationRequest,
    reply: mpsc::SyncSender<Result<litshop_mcp::MutationResult>>,
    expires_at: Instant,
    show_exact: bool,
}
enum McpEvent {
    Ready(litshop_mcp::McpControl),
    ScopePreparation(Vec<litshop_mcp::ScopePreparationSummary>),
    Approval(PendingApproval),
    Mutation(PendingMutation),
    Stopped(Result<()>),
}
fn display_untrusted(value: &str, max: usize) -> String {
    // Never let a caller hide or spoof approval labels using controls or huge strings.
    let mut cleaned: String = value
        .chars()
        .map(|c| if c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}') { '�' } else { c })
        .take(max)
        .collect();
    if value.chars().count() > max {
        cleaned.push('…');
    }
    cleaned
}

// Approval displays are complete, not the abbreviated management-list
// labels. Render invisible controls as explicit reversible escapes and use
// visual line breaks only; never replace or truncate an authority suffix.
fn approval_visible(value:&str)->String{
    let mut out=String::new();
    let chars=value.chars().count();
    for (i,c) in value.chars().enumerate(){
        if c=='\\'{out.push_str("\\\\");}
        else if (c==' '&&(i==0||i+1==chars))||(c.is_whitespace()&&c!=' ')||c.is_control()||matches!(c,'\u{00ad}'|'\u{034f}'|'\u{061c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'|'\u{e0000}'..='\u{e007f}'){
            use std::fmt::Write as _;
            let _=write!(&mut out,"\\u{{{:04X}}}",c as u32);
        }else{out.push(c);}
    }
    out
}
fn approval_chunks(value:&str)->Vec<String>{
    let visible=approval_visible(value);
    let mut lines=Vec::new();let mut line=String::new();let mut width=0;
    for c in visible.chars(){
        let w=if c.is_ascii(){1}else{2};
        if width+w>44&&!line.is_empty(){lines.push(std::mem::take(&mut line));width=0;}
        line.push(c);width+=w;
    }
    if !line.is_empty()||lines.is_empty(){lines.push(line);}
    lines
}
fn approval_review_fields(r:&litshop_mcp::ApprovalRequest)->Result<Vec<(String,String)>>{
    // These match admission bounds; oversized descriptive native paths or
    // malformed details fail closed rather than approving an obscured value.
    anyhow::ensure!(r.client_name.len()<=200&&r.client_id.len()<=128&&r.redirect_uri.len()<=2048&&r.resource.len()<=2048&&r.scope.len()<=48*1024&&r.collections.len()<=32&&r.collection_details.len()==r.collections.len()&&r.write_scopes.len()<=8&&r.write_scopes.iter().all(|s|s.len()<=128),"{}",crate::i18n::text("oauth.over-limit"));
    let root=r.library_root.to_str().context(crate::i18n::text("oauth.invalid-library"))?;
    anyhow::ensure!(root.len()<=32*1024,"{}",crate::i18n::text("oauth.invalid-library"));
    let t = crate::i18n::text;
    let mut fields=vec![
        (t("oauth.client-name").into(),r.client_name.clone()),
        (t("oauth.client-id").into(),r.client_id.clone()),
        (t("oauth.callback").into(),r.redirect_uri.clone()),
        (t("oauth.resource").into(),r.resource.clone()),
        (t("oauth.library").into(),root.to_owned()),
        (t("oauth.lifetime").into(),r.grant_expires_in.to_string()),
        (t("oauth.refresh").into(),t(if r.refresh_allowed{"oauth.refresh-allowed"}else{"oauth.refresh-denied"}).into()),
        (t("oauth.scope").into(),t(if r.collections.is_empty(){"oauth.whole-library"}else{"oauth.selected-collections"}).into()),
    ];
    if !r.collections.is_empty(){
        fields.push((t("oauth.collection-count").into(),r.collections.len().to_string()));
        fields.push((t("oauth.approved-items").into(),r.approved_items.to_string()));
    }
    for (i,(key,detail)) in r.collections.iter().zip(&r.collection_details).enumerate(){
        anyhow::ensure!(key==&detail.membership_key&&key.len()<=1024&&detail.status.len()<=128&&detail.native_id.as_ref().is_none_or(|s|s.len()<=128)&&detail.display_path.as_ref().is_none_or(|s|s.len()<=64*1024), "{}",t("oauth.invalid-collection"));
        let label=|k|format!("{} {} · {}",t("oauth.collection"),i+1,t(k));
        fields.push((label("oauth.collection-status"),detail.status.clone()));
        if let Some(path)=&detail.display_path{fields.push((label("oauth.collection-path"),path.clone()));}
        fields.push((label("oauth.collection-key"),key.clone()));
        if let Some(id)=&detail.native_id{fields.push((label("oauth.collection-id"),id.clone()));}
    }
    fields.push((t("oauth.original-attachments").into(),t(if r.attachment_read_allowed{"oauth.original-attachments-allowed"}else{"oauth.original-attachments-denied"}).into()));
    fields.push((t("oauth.requested-writes").into(),if r.write_scopes.is_empty(){t("oauth.read-only").into()}else{r.write_scopes.join(" · ")}));
    if r.write_scopes.iter().any(|scope|scope==litshop_mcp::WRITE_EVIDENCE_NOTES){
        fields.push((t("mcp.review.evidence-note").into(),t("mcp.mutation.evidence-note").into()));
    }
    fields.push((t("oauth.raw-scope").into(),r.scope.clone()));
    let bytes:usize=fields.iter().map(|(k,v)|k.len()+approval_visible(v).len()).sum();
    anyhow::ensure!(bytes<=160*1024,"{}",crate::i18n::text("oauth.over-limit"));
    Ok(fields)
}
fn display_mcp_collection_scope(detail: &litshop_mcp::CollectionScopeDetail) -> String {
    let path = detail
        .display_path
        .as_deref()
        .unwrap_or(&detail.membership_key);
    let status = match detail.status.as_str() {
        "active" => "当前活动分类",
        "deleted" => "已移除（不可授予）",
        "missing" | "missing_or_deleted" => "缺失或已移除定义（不可授予）",
        "unavailable" => "定义暂不可用（不可授予）",
        "invalid_key" => "无效分类键（不可授予）",
        "legacy_literal" => "旧式路径（按精确键）",
        other => other,
    };
    format!(
        "{} · {} · 键 {}",
        display_untrusted(path, 160),
        display_untrusted(status, 50),
        display_untrusted(&detail.membership_key, 160)
    )
}

/// The two permanent navigation destinations; changing mode does not switch
/// literature, discard drafts, or construct a new conversation session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WorkbenchMode {
    #[default]
    Library,
    Chat,
}
impl WorkbenchMode {
    fn reviewed(self, pending_native_review: bool) -> Self {
        if pending_native_review { Self::Library } else { self }
    }
}
struct Workbench {
    library: Option<Library>,
    // Changes on a new writer open, not when the same writer is moved into
    // a background job. Owner dialogs pin this nonserializable identity.
    library_open_epoch:Arc<()>,
    // Independent revocable liveness for a native settings owned worker.
    // Preserve the existing Arc<()> token and its scope semantics.
    native_settings_epoch_live:Arc<AtomicBool>,
    #[cfg(all(windows,feature="native-webview-host"))]
    native_webview_owner:native_webview_owner::NativeWebviewOwner,
    root: PathBuf,
    profiles: profiles_ui::Profiles,
    rows: Vec<(String, String)>,
    desktop: desktop_ui::DesktopState,
    mode: WorkbenchMode,
    // One chat workspace per library window; switching away detaches only
    // rendering, not the entity, active session, transcript, or drafts.
    embedded_agent: Option<Entity<agent_ui::AgentWindow>>,
    embedded_agent_notice: Option<String>,
    quick_assistant:quick_assistant_ui::QuickAssistantUi,
    research_host: Option<litshop_research::ResearchHost>,
    research_rx: Option<mpsc::Receiver<native_research_review::PendingWrite>>,
    research_writes: VecDeque<native_research_review::PendingWrite>,
    research_dialog: Option<Arc<()>>,
    research_dialog_attempted: Option<Arc<()>>,
    rows_next: Option<litshop_core::DesktopCursor>,
    rows_total: u64,
    rows_library_total: Option<u64>,
    selected: Option<String>,
    item: Option<UnitManifest>,
    title_input: Entity<InputState>,
    filter_input: Entity<InputState>,
    note_input: Entity<InputState>,
    note_search_input: Entity<InputState>,
    _note_search_subscription: gpui::Subscription,
    note_list_limit: usize,
    note_filter: desktop_ui::NoteFilter,
    note_reverse: bool,
    annotation_input: Entity<InputState>,
    anchor_input: Entity<InputState>,
    revision_input: Entity<InputState>,
    package_panel: package_ui::PackagePanel,
    picker_epoch: u64,
    trash: trash_ui::TrashUi,
    revision_preview: Option<package_ui::RevisionPreview>,
    annotation_target: Option<String>,
    records: records_ui::RecordUi,
    editing_note: Option<String>,
    job: Option<jobs::State>,
    index_status: Option<litshop_core::IndexStatus>,
    coverage_notifications: coverage_notice::Observer,
    index_autocomplete: bool,
    plaintext_index: plaintext_index_ui::PlaintextIndexUi,
    reader: Option<reader::Reader>,
    reader_assistant: reader_assistant_ui::ReaderAssistantUi,
    reader_inspector: reader_inspector_ui::ReaderInspectorState,
    library_results:Option<research_results_ui::EmbeddedResults>,
    tabs: reader_tabs::Tabs,
    reader_view_memory:reader_view_memory::ViewMemory,
    reference_navigation:reference_navigation::NavigationQueue,
    reader_cascade_menu:Option<gpui::Entity<reader_cascade_menu::CascadeMenu>>,
    editable_text:reader_text_edit_ui::EditableTextTab,
    comparison: reader_comparison::ComparisonViews,
    publication: Option<publication_ui::Publication>,
    publication_viewport: publication_ui::PublicationViewport,
    search_source: Option<workbench_ui::SearchSourceView>,
    media: Option<media_ui::Media>,
    media_serial: u64,
    note_history: Vec<litshop_core::NoteHistoryEntry>,
    note_history_id: Option<String>,
    note_history_preview: String,
    rich_note: Option<rich_ui::RichEditor>,
    note_source_view: Option<rich_ui::NoteSourceView>,
    note_backlink_view: Option<note_backlink_ui::BacklinkView>,
    note_citation_picker: bool,
    note_citation_offset: usize,
    rich_visible: bool,
    plugins: Vec<litshop_plugin_host::PluginManifest>,
    plugin_review: Option<plugin_ui::ReviewedPlugin>,
    plugin_run_review: Option<plugin_ui::PluginRunReview>,
    plugin_menu_review: Option<plugin_menu_ui::MenuConsent>,
    plugin_menu_catalog: Option<litshop_plugin_host::MenuCatalog>,
    plugin_provider_result: Option<plugin_menu_ui::ProviderView>,
    reader_worker: Option<reader::Worker>,
    reader_serial: u64,
    jump_anchor: Option<(String, String, litshop_pdf::PdfAnchor)>,
    reader_page_input: Entity<InputState>,
    _reader_page_subscription: gpui::Subscription,
    reset_reader_page_input: bool,
    reader_search_input: Entity<InputState>,
    reader_annotation_search_input: Entity<InputState>,
    _reader_annotation_search_subscription: gpui::Subscription,
    reader_comment_input: Entity<InputState>,
    reader_rect_input: Entity<InputState>,
    _reader_rect_subscription: gpui::Subscription,
    ocr_languages: Entity<InputState>,
    ocr_exe: Option<PathBuf>,
    ocr_program: Entity<InputState>,
    pdf_index_reset_review: Option<(String, String, u64)>,
    ocr_review: Option<ocr_ui::Review>,
    ocr_edit_input: Entity<InputState>,
    ocr_editing: bool,
    external_sessions: Vec<litshop_external::Session>,
    external_sessions_loaded: bool,
    external_active: BTreeSet<PathBuf>,
    external_reports: std::collections::BTreeMap<PathBuf, String>,
    external_session_issue: Option<String>,
    external_monitor: external_monitor::Monitor,
    pending_capture: BTreeSet<PathBuf>,
    search_hits: Option<Vec<litshop_core::SearchHit>>,
    search_generation: u64,
    search_pending: bool,
    search_advanced_open: bool,
    search_literal_phrase: bool,
    typed_query_baseline: Option<litshop_core::SearchQuery>,
    batch_panel_open: bool,
    search_kinds: Vec<litshop_core::SearchKind>,
    tag_facets: tag_facets_ui::TagFacets,
    _tag_lookup_subscription: gpui::Subscription,
    facets_collections: Vec<litshop_core::FacetValue>,
    batch_preview: Option<Vec<litshop_core::MetadataChange>>,
    batch_detail: Option<usize>,
    batch_bound_selection: Option<BTreeSet<String>>,

    query_tags: Entity<InputState>,
    query_collections: Entity<InputState>,
    query_creators: Entity<InputState>,
    query_limit: Entity<InputState>,
    batch_selected: BTreeSet<String>,
    batch_tags: Entity<InputState>,
    batch_collections: Entity<InputState>,
    metadata_editor: Option<workbench_ui::MetadataEditor>,
    organization: organization::Organization,
    stable_org: stable_organization::StableOrg,
    conflict: Option<conflict_ui::ConflictReview>,
    annotation_review: Option<annotation_merge_ui::AnnotationReview>,
    services: services_ui::Services,
    browser_connector: browser_connector_ui::BrowserConnectorUi,

    status: String,
    error: bool,
    notifications: notify::Notify,
    mcp_rx: Option<mpsc::Receiver<McpEvent>>,
    mcp_shutdown: Option<Arc<AtomicBool>>,
    mcp_control: Option<litshop_mcp::McpControl>,
    mcp_grants: Vec<litshop_mcp::AuthorizationSummary>,
    mcp_preparations: Vec<litshop_mcp::ScopePreparationSummary>,
    mcp_clients: Vec<litshop_mcp::RegisteredClientSummary>,
    mcp_remove_review: Option<String>,
    approvals: VecDeque<PendingApproval>,
    mutations: VecDeque<PendingMutation>,
    mcp_write_enabled: bool,
    mcp_port_input: Entity<InputState>,
    mcp_active_port: Option<u16>,
}

impl Workbench {
    fn new(
        root: PathBuf,
        startup: Option<PathBuf>,
        prepared_library: Option<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ocr_edit_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(15)
                .placeholder(crate::i18n::text("ui.main.edit-recognized-page-text"))
        });
        let ocr_program =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.absolute-local-tesseract-path")));
        let ocr_languages = cx.new(|cx| InputState::new(window, cx).default_value("eng"));
        let mcp_port_input = cx.new(|cx| InputState::new(window, cx).default_value("38445"));
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.enter-literature-title")));
        let filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.search-literature-notes-and-annotations")));
        let note_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(5)
                .placeholder(crate::i18n::text("ui.main.write-a-new-note"))
        });
        let note_search_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("note-list-search")));
        let note_search_subscription = cx.subscribe(&note_search_input, |this, _, event, cx| {
            if matches!(event, gpui_component::input::InputEvent::Change) {
                this.note_list_limit = desktop_ui::NOTE_PAGE_SIZE;
                cx.notify();
            }
        });
        let annotation_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(3)
                .placeholder(crate::i18n::text("ui.main.independent-annotation-text"))
        });
        let anchor_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.pdf-page-or-media-time-seconds")));
        let revision_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.historical-revision-number")));
        let reader_page_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.page-number")));
        let reader_page_subscription=cx.subscribe(&reader_page_input,|this,_entity,event,cx|{
            if matches!(event,gpui_component::input::InputEvent::PressEnter{..}){
                let res=this.submit_reader_page(cx);
                if let Err(error)=res{this.report(Err(error),"");}
                this.reset_reader_page_input=true;cx.notify();
            }
        });
        let reader_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.find-in-pdf")));
        let reader_annotation_search_input = cx.new(|cx| InputState::new(window,cx).placeholder(crate::i18n::text("reader.annotation-search")));
        let reader_annotation_search_subscription = cx.subscribe(&reader_annotation_search_input,|this,_entity,event,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change){if let Some(r)=this.reader.as_mut(){r.sidebar_ann_limit=100;}cx.notify();}
        });
        let reader_comment_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.selection-annotation-or-page-comment")));
        let reader_rect_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.left-top-right-bottom-e-g-5-5-70-25")));
        let reader_rect_subscription =
            cx.subscribe(&reader_rect_input, |this, _entity, event, cx| {
                if matches!(event, gpui_component::input::InputEvent::PressEnter { .. }) {
                    let res = this.apply_reader_rect(cx);
                    this.report(res, crate::i18n::text("status.exact-full-page-percentage-region-selected"));
                    cx.notify();
                }
            });
        let query_limit = cx.new(|cx| InputState::new(window, cx).default_value("500"));
        let query_tags = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.tags-semicolon-separated")));
        let tag_lookup=cx.new(|cx|InputState::new(window,cx).placeholder(crate::i18n::text("tag.filter.lookup")));
        let tag_lookup_subscription=cx.subscribe(&tag_lookup,|_this,_entity,event,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change){cx.notify();}
        });
        let tag_facets=tag_facets_ui::TagFacets::new(root.clone(),tag_lookup);
        let query_collections =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.collections-semicolon-separated")));
        let query_creators =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.creators-semicolon-separated")));
        let batch_tags = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.add-tags-to-selected-items")));
        let batch_collections =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.main.add-collections-to-selected-items")));
        let services = services_ui::Services::new(window, cx);
        let browser_connector=browser_connector_ui::BrowserConnectorUi::new(window,cx);
        let organization = organization::Organization::new(&root, window, cx);
        let stable_org = stable_organization::StableOrg::new(window, cx);
        let mut state = Self {
            library: None,
            library_open_epoch:Arc::new(()),
            native_settings_epoch_live:Arc::new(AtomicBool::new(true)),
            #[cfg(all(windows,feature="native-webview-host"))]
            native_webview_owner:Default::default(),
            root,
            profiles: profiles_ui::Profiles::new(window,cx),
            rows: Vec::new(),
            desktop: desktop_ui::DesktopState::default(),
            mode: WorkbenchMode::Library,
            embedded_agent: None,
            embedded_agent_notice: None,
            quick_assistant:quick_assistant_ui::QuickAssistantUi::default(),
            research_host: None,
            research_rx: None,
            research_writes: VecDeque::new(),
            research_dialog:None,
            research_dialog_attempted:None,
            rows_next: None,
            rows_total: 0,
            rows_library_total: None,
            selected: None,
            item: None,
            title_input,
            filter_input,
            note_input,
            note_search_input,
            _note_search_subscription: note_search_subscription,
            note_list_limit: desktop_ui::NOTE_PAGE_SIZE,
            note_filter: desktop_ui::NoteFilter::All,
            note_reverse: false,
            annotation_input,
            anchor_input,
            revision_input,
            package_panel: package_ui::PackagePanel::new(window, cx),
            picker_epoch: 0,
            trash: trash_ui::TrashUi::new(window, cx),
            revision_preview: None,
            annotation_target: None,
            records: records_ui::RecordUi::new(window, cx),
            editing_note: None,
            job: None,
            index_status: None,
            coverage_notifications: Default::default(),
            plaintext_index: Default::default(),
            index_autocomplete: true,
            reader: None,
            reader_assistant: Default::default(),
            reader_inspector: Default::default(),
            library_results:None,
            tabs: reader_tabs::Tabs::default(),
            reader_view_memory:Default::default(),
            reference_navigation:Default::default(),
            reader_cascade_menu:None,
            editable_text:reader_text_edit_ui::EditableTextTab::default(),
            comparison: reader_comparison::ComparisonViews::default(),
            publication: None,
            publication_viewport: publication_ui::PublicationViewport::default(),
            search_source: None,
            media: None,
            media_serial: 0,
            note_history: vec![],
            note_history_id: None,
            note_history_preview: String::new(),
            rich_note: None,
            note_source_view: None,
            note_backlink_view: None,
            note_citation_picker: false,
            note_citation_offset: 0,
            rich_visible: false,
            plugins: vec![],
            plugin_review: None,
            plugin_run_review: None,
            plugin_menu_review: None,
            plugin_menu_catalog: None,
            plugin_provider_result: None,
            reader_worker: None,
            reader_serial: 0,
            jump_anchor: None,
            reader_page_input,
            _reader_page_subscription:reader_page_subscription,
            reset_reader_page_input:true,
            reader_search_input,
            reader_annotation_search_input,
            _reader_annotation_search_subscription:reader_annotation_search_subscription,
            reader_comment_input,
            reader_rect_input,
            _reader_rect_subscription: reader_rect_subscription,
            ocr_languages,
            ocr_exe: None,
            ocr_program,
            pdf_index_reset_review: None,
            ocr_review: None,
            ocr_edit_input,
            ocr_editing: false,
            external_sessions: vec![],
            external_sessions_loaded: false,
            external_active: BTreeSet::new(),
            external_reports: Default::default(),
            external_session_issue: None,
            external_monitor: external_monitor::Monitor::start(),
            pending_capture: BTreeSet::new(),
            search_hits: None,
            search_generation: 0,
            search_pending: false,
            search_advanced_open: false,
            search_literal_phrase: false,
            typed_query_baseline: None,
            batch_panel_open: false,
            search_kinds: vec![],
            tag_facets,
            _tag_lookup_subscription:tag_lookup_subscription,
            facets_collections: vec![],
            batch_preview: None,
            batch_detail: None,
            batch_bound_selection: None,
            query_tags,
            query_collections,
            query_creators,
            query_limit,
            batch_selected: BTreeSet::new(),
            batch_tags,
            batch_collections,
            metadata_editor: None,
            organization,
            stable_org,
            conflict: None,
            annotation_review: None,
            services,
            browser_connector,

            status: String::new(),
            error: false,
            notifications: Default::default(),
            mcp_rx: None,
            mcp_shutdown: None,
            mcp_control: None,
            mcp_grants: vec![],
            mcp_preparations: vec![],
            mcp_clients: vec![],
            mcp_remove_review: None,
            approvals: VecDeque::new(),
            mutations: VecDeque::new(),
            mcp_write_enabled: false,
            mcp_port_input,
            mcp_active_port: None,
        };
        state.begin_open_with(startup, prepared_library, cx);
        state.start_external_poll(cx);
        state.start_research_poll(cx);
        #[cfg(all(windows,feature="native-webview-host"))]
        state.start_native_webview_owner(window,cx);
        state
    }

    fn begin_open(&mut self, startup: Option<PathBuf>, cx: &mut Context<Self>) {
        self.begin_open_with(startup,None,cx);
    }
    fn begin_open_with(&mut self, startup: Option<PathBuf>, prepared:Option<Library>, cx: &mut Context<Self>) {
        if let Err(error) = self.profiles.require_current() {
            self.report(Err(error), "");
            return;
        }
        if self.job.is_some() || self.library.is_some() {
            return;
        }
        #[cfg(all(windows,feature="native-webview-host"))]
        if let Err(error)=self.native_webview_owner.prepare_relocation(){self.report(Err(error),"");return;}
        // Revoke the actual Quick owner before publishing a new library epoch.
        // Do not wait for a later paint to retire queued material disclosure.
        self.quick_assistant.release_owner(cx);
        self.native_settings_epoch_live.store(false,Ordering::Release);
        self.library_open_epoch=Arc::new(());
        self.native_settings_epoch_live=Arc::new(AtomicBool::new(true));
        self.reference_navigation.clear();
        self.rows_library_total=None;
        self.clear_operation_feedback();
        let root = self.root.clone();
        let epoch=self.library_open_epoch.clone();
        self.desktop.normalize_native_sort();
        let sort=self.desktop.native_sort();
        self.job = Some(jobs::State::start(
            prepared,
            crate::i18n::text("status.open-library"),
            false,
            false,
            move |prepared, control| {
                let transferred=prepared.is_some();
                let library = prepared.map(Ok).unwrap_or_else(||Library::open_metadata_ready(&root));
                match library {
                    Ok(mut library) => {
                        let result = (|| {
                            let mut outcome =
                                jobs::Outcome::message(crate::i18n::text(if transferred{"library.transfer.handoff"}else{"status.library-opened"}));
                            if let Some(path) = startup {
                                control.report(crate::i18n::text("status.importing-lit"));
                                let id = library.import_lit(&path)?;
                                outcome = jobs::Outcome::select(crate::i18n::text("status.imported-lit"), id);
                            }
                            if !library.warnings().is_empty() {
                                outcome.message = crate::i18n::text("status.open-warnings").replace("{count}", &library.warnings().len().to_string());
                            }
                            outcome.startup_projection=Some(startup_projection::StartupProjection::build(
                                &library,root.clone(),epoch,sort,outcome.selected.as_deref())?);
                            outcome.selected=None;
                            outcome.skip_refresh=true;
                            Ok(outcome)
                        })();
                        jobs::Done {
                            library: Some(library),
                            result,
                        }
                    }
                    Err(error) => jobs::Done {
                        library: None,
                        result: Err(error),
                    },
                }
            },
        ));
        self.schedule_job_poll(cx);
    }
    fn start_job(
        &mut self,
        label: &str,
        cancellable: bool,
        f: impl FnOnce(&mut Library, jobs::Control) -> Result<jobs::Outcome> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.start_job_kind(label,cancellable,false,f,cx)
    }
    fn start_job_kind(
        &mut self,label:&str,cancellable:bool,reader_open:bool,
        f:impl FnOnce(&mut Library,jobs::Control)->Result<jobs::Outcome>+Send+'static,
        cx:&mut Context<Self>,
    )->Result<()>{
        self.profiles.require_current()?;
        if self.job.is_some() {
            return Err(anyhow!("文献库已有后台写任务，请等待完成"));
        }
        let Some(lib) = self.library.take() else {
            return Err(anyhow!("尚未打开文献库"));
        };
        self.job = Some(jobs::State::start(
            Some(lib),
            label,
            cancellable,
            reader_open,
            move |library, control| {
                let mut library = library.expect("writer provided by UI");
                let result = f(&mut library, control);
                jobs::Done {
                    library: Some(library),
                    result,
                }
            },
        ));
        self.clear_operation_feedback();
        self.schedule_job_poll(cx);
        Ok(())
    }
    /// A verified reader open borrows the writer immutably. Completion never
    /// refreshes the library projection; only this role can be superseded by
    /// another literature navigation without dropping a write result.
    fn start_reader_open_job(
        &mut self,label:&str,cancellable:bool,target:(String,String,Option<String>),
        f:impl FnOnce(&Library,jobs::Control)->Result<jobs::Outcome>+Send+'static,
        cx:&mut Context<Self>,
    )->Result<()>{
        self.start_job_kind(label,cancellable,true,move|lib,control|{
            let mut result=f(lib,control)?;
            result.skip_refresh=true;
            Ok(result)
        },cx)?;
        if let Some(job)=self.job.as_mut(){job.reader_target=Some(target);}
        Ok(())
    }
    fn schedule_job_poll(&mut self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(100)).await;
                let keep = weak.update(cx, |this, cx| this.poll_job(cx));
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
    fn poll_job(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.job.as_mut() else {
            return false;
        };
        match job.receiver.try_recv() {
            Ok((done, index_snapshot)) => {
                let index_job = job.background_index;
                let reader_open=job.reader_open;
                let package_control = job.control.clone();
                self.finish_sync_modal_job(&package_control, &done.result);
                let mut package_completion = self.package_panel.owns_job(&package_control)
                    .then(||package_ui::Completion::from_result(&done.result));
                self.job = None;
                self.profiles.finish_transfer_job();
                self.library = done.library;
                if !reader_open || index_snapshot.is_some(){self.index_status = index_snapshot.and_then(|snapshot| {
                    if let Some(issue) = self.coverage_notifications.observe(snapshot.root, snapshot.observation) {
                        let message = issue.message();
                        if issue.is_error() {
                            self.notifications.record_from(notify::Source::Index, &message, true, Instant::now());
                        } else {
                            self.notifications.warn_from(notify::Source::Index, &message, Instant::now());
                        }
                    }
                    snapshot.status
                });}
                // The worker has returned the same library. If a later
                // exact reference was requested during this read-only open,
                // discard the superseded render outcome before it touches UI.
                // Mutating jobs cannot enter this path.
                if index_job {
                    // Index completion is derived-only. Preserve its real status/error
                    // before admitting a pending foreground navigation.
                    if let Err(error)=&done.result{
                        self.index_autocomplete=false;
                        self.notifications.record_from(notify::Source::Index,&format!("{error:#}"),true,Instant::now());
                    }
                }
                if (reader_open||index_job)&&self.take_queued_reference(cx){
                    cx.notify();
                    // A new open, if started, already owns its own poll.
                    return false;
                }
                match done.result {
                    Ok(mut outcome) => {
                        if outcome.skip_refresh && outcome.index_changed {
                            crate::reference_sync_ui::library_changed(&self.root);
                        }
                        if let Some(id) = outcome.selected.take() {
                            self.trash.close();
                            self.close_active_view();
                            self.selected = Some(id);
                            self.reader = None;
                            self.publication = None;
                            self.media = None;
                            self.note_history.clear();
                            self.note_history_id = None;
                            self.metadata_editor = None;
                            self.records.clear();
                        }
                        if let Some(id) = outcome.trash_deleted.take() {
                            self.close_active_view();
                            self.trash.close();
                            self.trash.open = true;
                            self.stable_org.active_saved = None;
                            self.selected = None;
                            self.item = None;
                            self.editing_note = None;
                            self.annotation_target = None;
                            self.note_history.clear();
                            self.note_history_id = None;
                            self.revision_preview = None;
                            self.metadata_editor = None;
                            self.records.clear();
                            self.batch_selected.remove(&id);
                            self.batch_preview = None;
                            self.pause_deleted_unit_sessions(&id);
                        }
                        let opening=outcome.startup_projection.is_some();
                        let refresh = if let Some(projection)=outcome.startup_projection.take(){
                            self.apply_startup_projection(projection)
                        }else if outcome.skip_refresh {
                            Ok(())
                        } else {
                            self.plaintext_index.invalidate();
                            self.pdf_index_reset_review = None;
                            self.refresh()
                        };
                        if opening&&refresh.is_ok(){
                            // Restore the optional recent-study menu independently
                            // of initial list publication; root identity is captured.
                            let root=self.root.clone();
                            cx.background_executor().spawn(async move{let _=reader_research_link::restore(&root);}).detach();
                        }
                        let import_report_warning=package_ui::notify_import_report_warning(&outcome,&mut self.notifications,Instant::now());
                        if import_report_warning {
                            self.status=outcome.message.clone();self.error=false;
                        }
                        if let Err(e) = refresh {
                            if let Some(completion)=package_completion.as_mut(){completion.refresh_warning=Some(format!("{e:#}"));}
                            self.report(Err(e), "");
                        } else if !import_report_warning && !outcome.message.is_empty() {
                            self.report(Ok(()), outcome.message.clone());
                        }
                        if let Some(page) = outcome.trash_page.take() {
                            self.trash.apply_page(page);
                        }
                        if let Some(target) = outcome.trash_target.take() {
                            self.trash.apply_target(target);
                        }
                        if let Some(review) = outcome.trash_review.take() {
                            self.trash.apply_review(review);
                        }
                        if let Some((id, entries)) = outcome.note_history.take() {
                            self.note_history_id = Some(id);
                            self.note_history = entries;
                            self.note_history_preview.clear();
                        }
                        if let Some(preview) = outcome.note_history_preview.take() {
                            self.note_history_preview = preview;
                        }
                        if let Some(source) = outcome.search_source.take() {
                            self.close_active_view();
                            self.services.open = false;
                            self.rich_visible = false;
                            self.search_source = Some(source);
                        }
                        if let Some(m) = outcome.media.take() {
                            self.search_source = None;
                            if let Err(e) = self.launch_media(m, cx) {
                                let failed_saved=self.tabs.pending_memory.is_some().then(||self.tabs.pending_location.as_ref().map(|l|l.unit.clone())).flatten();
                                self.tabs.abort();
                                let retried=if self.media.is_none()&&!package_control.cancelled()&&!jobs::is_cancelled_error(&e){
                                    self.retry_failed_literature_open(failed_saved.as_deref(),cx).unwrap_or(false)
                                }else{false};
                                if !retried{self.cancel_literature_default();self.report(Err(e), "");}
                            }
                        }
                        if let Some(batch)=outcome.reader_comparison.take(){self.finish_comparison_batch(batch,package_control.cancelled(),cx);}
                        if let Some(update)=outcome.comparison_publication_update.take(){self.finish_comparison_publication_update(update,cx);}
                        if let Some(result)=outcome.encoding_reopen.take(){self.finish_encoding_reopen(result,package_control.cancelled(),cx);}
                        if let Some(p) = outcome.publication.take() {
                            self.search_source = None;
                            self.media = None;
                            self.reader = None;
                            // Like a newly installed PDF viewer, a newly
                            // opened publication invalidates prior history
                            // completions even if its source ID is unchanged.
                            self.reader_assistant.clear();
                            self.publication = Some(p);
                            self.finish_reader_open();
                        }
                        if let Some(review) = outcome.plugin_review.take() {
                            self.plugin_review = Some(review);
                        }
                        if let Some(review)=outcome.plugin_run_review.take(){self.plugin_run_review=Some(review);self.queue_operation_review(operation_dialog::OperationKind::Services);}
                        if outcome.clear_plugin_run_review {self.plugin_run_review=None;}
                        if let Some(review)=outcome.plugin_menu_review.take(){self.plugin_menu_review=Some(review);self.queue_operation_review(operation_dialog::OperationKind::Services);}
                        if let Some(catalog)=outcome.plugin_menu_catalog.take(){self.plugin_menu_catalog=Some(catalog);}
                        if let Some(values)=outcome.plugin_provider_result.take(){self.plugin_provider_result=Some(values);}
                        if outcome.clear_plugin_review {
                            self.plugin_review = None;
                        }
                        if let Some(list) = outcome.plugins.take() {
                            self.plugins = list;
                        }
                        if let Some(view) = outcome.note_backlinks.take() {self.note_source_view=None;self.note_citation_picker=false;self.note_backlink_view=Some(view);}
                        if let Some(source) = outcome.note_source.take() {
                            self.note_source_view = Some(source);
                            self.rich_visible = false;
                        }
                        if let Some(doc) = outcome.rich_saved.take() {
                            if let Some(editor) = self.rich_note.as_mut() {
                                editor.accept_save(doc);
                            }
                        }
                        if let Some((note, id, image)) = outcome.note_image.take() {
                            if let Some(editor) = self.rich_note.as_mut() {
                                editor.accept_image(&note, id, image);
                            }
                        }
                        if outcome.close_rich_note {
                            self.rich_note = None;
                            self.rich_visible = false;
                        }
                        if let Some((source, page)) = outcome.reader.take() {
                            self.search_source = None;
                            self.media = None;
                            self.publication = None;
                            let anchor = self.jump_anchor.take().filter(|(u, a, v)| {
                                u == &source.unit_id && a == &source.attachment_id && v.page == page
                            });
                            if let Err(e) = self.launch_reader(source, page, outcome.reader_viewport.take(), cx) {
                                self.tabs.abort();self.cancel_literature_default();self.report(Err(e), "");
                            } else if let (Some((_, _, anchor)), Some(r)) =
                                (anchor, self.reader.as_mut())
                            {
                                r.selection = Some(anchor.rect);
                                r.selection_rects = anchor.effective_rects().to_vec();
                                r.selected_text = anchor.quote.unwrap_or_default();
                            }
                        }
                        if let Some((path, text)) = outcome.external_report.take() {
                            self.external_reports.insert(path, text);
                        }
                        if let Some(session) = outcome.resume_external.take() {
                            if self
                                .external_sessions
                                .iter()
                                .any(|s| s.session_dir == session.session_dir)
                            {
                                self.external_monitor.add(&session);
                                self.external_active.insert(session.session_dir.clone());
                            }
                        }
                        if let Some(session) = outcome.external.take() {
                            self.register_external_session(session, cx);
                        }
                        if let Some(path) = outcome.open_path.take() {
                            cx.open_with_system(&path);
                        }
                        if let Some(review)=outcome.library_transfer_review.take(){ self.receive_library_transfer_review(review); }
                        if let Some(applied)=outcome.library_transfer_applied.take(){ self.receive_library_transfer_result(applied,cx); }
                        if let Some(path) = outcome.recapture.take() {
                            self.pending_capture.insert(path);
                        }
                        if let Some(hits) = outcome.search_hits.take() {
                            self.search_hits = Some(hits);
                        }
                        if let Some(output) = outcome.service_output.take() {
                            self.services.output = output;
                            self.services.output_open = false;
                        }
                        if let Some(record) = outcome.record_preview.take() {
                            self.services.record_preview = Some(record);
                        }
                        if outcome.clear_record_preview {
                            self.services.record_preview = None;
                        }
                        if let Some(entries) = outcome.feed_preview.take() {
                            self.services.feed_preview = entries;
                        }
                        if let Some(preview) = outcome.batch_preview.take() {
                            self.batch_preview = Some(preview);
                            self.queue_operation_review(operation_dialog::OperationKind::Batch);
                            self.batch_detail = Some(0);
                            self.batch_bound_selection=outcome.batch_bound_selection.take();
                        }
                        if outcome.clear_batch_preview {
                            self.batch_preview = None;
                            self.batch_detail = None;
                            self.batch_bound_selection=None;
                        }
                        if let Some(review) = outcome.metadata_review.take() {
                            self.accept_metadata_review(review);
                        }
                        if outcome.close_metadata {
                            self.metadata_editor = None;
                        }
                        if let Some(review) = outcome.ocr_review.take() {
                            self.ocr_review = Some(review);
                        }
                        if outcome.clear_ocr_review {
                            self.ocr_review = None;
                        }
                        if outcome.close_ocr_editor {
                            self.ocr_editing = false;
                        }
                        if let Some(preview) = outcome.sync_preview.take() {
                            self.services.sync_review_open = true;
                            self.services.sync_preview = Some(preview);
                            self.services.sync_binding = outcome.sync_binding.take();
                            self.services.pending_abandon = None;
                            self.services.merged_approvals.clear();
                            self.services.metadata_choice = None;
                            self.services.organization_review = None;
                            self.services.organization_approval = None;
                            self.services.organization_review_offset = 0;
                            self.request_sync_dialog(cx);
                        }
                        if outcome.clear_sync_preview {
                            self.services.last_local_merge = None;
                            self.services.sync_preview = None;
                            self.services.sync_binding = None;
                            self.services.pending_abandon = None;
                            self.services.merged_approvals.clear();
                            self.services.metadata_choice = None;
                            self.services.organization_review = None;
                            self.services.organization_approval = None;
                            self.services.organization_review_offset = 0;
                        }
                        if let Some((preview_id, approval)) = outcome.merged_approval.take() {
                            if self
                                .services
                                .sync_preview
                                .as_ref()
                                .is_some_and(|p| p.preview_id == preview_id)
                            {
                                self.services
                                    .merged_approvals
                                    .insert(approval.unit_id.clone(), approval);
                            }
                        }
                        if let Some(review) = outcome.organization_review.take() {
                            self.services.organization_review = Some(review);
                            self.services.organization_approval = None;
                            self.services.metadata_choice = None;
                        }
                        if let Some(approval) = outcome.organization_approval.take() {
                            self.services.organization_approval = Some(approval);
                            self.services.metadata_choice = None;
                        }
                        if let Some(connection)=outcome.plaintext_connection.take(){ self.apply_plain_connection(connection); }
                        if let Some(status) = outcome.sync_status.take() {
                            self.services.sync_status = Some(status);
                        }
                        if let Some(review) = outcome.annotation_review.take() {
                            self.annotation_review = Some(review);
                        }
                        if outcome.clear_record_review { self.records.clear(); }
                        if let Some(completion)=outcome.reader_markup.take(){self.finish_reader_markup(completion,cx);}
                        if let Some(completion)=outcome.reader_annotation_clear.take(){self.finish_reader_annotation_clear(completion,cx);}
                        if let Some(serial)=outcome.clear_annotation_note_selection {if let Some(r)=self.reader.as_mut().filter(|r|r.open_serial==serial){r.sidebar_ann_selected.clear();}}
                        if outcome.clear_annotation_review {
                            self.annotation_review = None;
                        }
                        if let Some(review) = outcome.conflict.take() {
                            self.services.sync_review_open = true;
                            self.conflict = Some(review);
                            self.request_sync_dialog(cx);
                        }
                        if outcome.clear_conflict {
                            self.request_sync_dialog(cx);
                            self.services.last_local_merge = Some(outcome.message.clone());
                            self.services.sync_review_open = true;
                            self.conflict = None;
                            self.services.sync_preview = None;
                            self.services.sync_binding = None;
                            self.services.pending_abandon = None;
                            self.services.merged_approvals.clear();
                            self.services.metadata_choice = None;
                            self.services.organization_review = None;
                            self.services.organization_approval = None;
                            self.services.organization_review_offset = 0;
                        }
                        if let Some(id) = outcome.stable_selected.take() {
                            self.stable_org.select_after_commit(id);
                        }
                        if let Some(id) = outcome.stable_saved_selected.take() {
                            self.stable_org.set_selected_saved(id);
                        }
                        if outcome.clear_stable_saved_edit {
                            self.stable_org
                                .clear_saved_edit(outcome.clear_deleted_saved);
                        }
                        if let Some(plan) = outcome.stable_member_plan.take() {
                            self.stable_org.plan = Some(plan);
                        }
                        if outcome.clear_stable_member_plan {
                            self.stable_org.plan = None;
                        }
                        if let Some(hist) = outcome.org_history.take() {
                            self.stable_org.history = hist;
                        }
                        if let Some(view) = outcome.catalog.take() {
                            self.services.catalog = Some(view);
                        }
                        if outcome.index_changed {
                            // Ignore any in-flight query against an older projection.
                            // A sidebar filter must not silently broaden a retired
                            // ordinary query into a whole-library tag scope.
                            if self.stable_org.active_saved.is_none()&&(self.search_hits.is_some()||self.search_pending){
                                self.tag_facets.clear();
                                self.typed_query_baseline=None;
                            }
                            self.search_generation = self.search_generation.wrapping_add(1);
                            self.search_pending = false;
                            self.search_hits = None;
                        }
                        if let Some(queue) = outcome.pdf_index_queue.take() {
                            self.plaintext_index.set_pdf_queue(queue);
                        }
                        if let Some(queue) = outcome.semantic_index_queue.take() {
                            self.plaintext_index.set_semantic_queue(queue);
                        }
                        if let Some(queue) = outcome.plaintext_index_queue.take() {
                            self.plaintext_index.set_queue(queue);
                        }
                        if let Some(review) = outcome.maintenance_review.take() {
                            self.services.maintenance_review = Some(review);
                        }
                        if outcome.clear_gate_repair_review {
                            self.services.gate_repair_review = None;
                        }
                        if let Some(review) = outcome.gate_repair_review.take() {
                            self.services.gate_repair_review = Some(review);
                        }
                        if let Some(view) = outcome.independent_discovery.take() {
                            self.services.independent_discovery = Some(view);
                            self.services.independent_recovery = None;
                        }
                        if let Some(view) = outcome.independent_recovery.take() {
                            self.services.independent_recovery = Some(view);
                        }
                        if let Some(report) = outcome.fulltext_recovery.take() {
                            self.services.fulltext_recovery = Some(report);
                        }
                        if let Some(plan) = outcome.remote_plan.take() {
                            self.services.remote_plan = Some(plan);
                        }
                        if (!outcome.skip_refresh || outcome.index_changed)
                            && self.stable_org.active_saved.is_some()
                            && !self.trash.open
                        {
                            if let Err(e) = self.rerun_active_saved(cx) {
                                self.report(Err(e), "");
                            }
                        }
                        if !self.external_sessions_loaded {
                            self.external_sessions_loaded = true;
                            self.restore_external_sessions();
                        }
                    }
                    Err(error) => {
                        let failed_saved=self.tabs.pending_memory.is_some().then(||self.tabs.pending_location.as_ref().map(|l|l.unit.clone())).flatten();
                        self.trash.invalidate_review();
                        self.tabs.abort();
                        if self.comparison.any_loading(){self.comparison.clear();}
                        self.plaintext_index.invalidate();
                        if index_job {
                            self.index_autocomplete = false;
                        }
                        if !reader_open&&!index_job&&self.library.is_some() {
                            let _ = self.refresh();
                        }
                        let cancelled=package_control.cancelled()||jobs::is_cancelled_error(&error);
                        let retried=if cancelled{
                            self.cancel_literature_default();false
                        }else{
                            match self.retry_failed_literature_open(failed_saved.as_deref(),cx){
                                Ok(value)=>value,Err(e)=>{self.cancel_literature_default();self.report(Err(e),"");false}
                            }
                        };
                        if retried{
                            self.notifications.warn_from(notify::Source::Library,"默认阅读附件未能打开，正在尝试当前文献的下一可读附件。",Instant::now());
                        }else if package_completion.is_some()&&cancelled{
                            // Owner-requested cancellation is a normal partial
                            // completion, not an unrelated red I/O failure.
                            self.report(Ok(()),crate::i18n::text("package.dialog.cancelled"));
                        }else{
                            self.report(Err(error), "");
                        }
                    }
                }
                if let Some(completion)=package_completion{
                    self.package_panel.finish(&package_control,completion,cx);
                }
                cx.notify();
                // All new jobs, including reader retries, schedule their own
                // poll. The completed job never polls another owner.
                false
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.package_panel.progress(&job.control,cx);
                let current = job.control.text();
                if current != job.last_progress {
                    job.last_progress = current;
                    cx.notify();
                }
                true
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let package_control=job.control.clone();
                self.sync_modal_worker_disconnected(&package_control);
                self.package_panel.finish(&package_control,package_ui::Completion::interrupted(),cx);
                self.job = None;
                self.reference_navigation.clear();
                self.tabs.abort();self.cancel_literature_default();
                self.profiles.finish_transfer_job();
                if let Some(r)=self.reader.as_mut().filter(|r|r.markup_pending){
                    r.markup_pending=false;
                    r.markup_reopen_required=true;
                }
                self.report(
                    Err(anyhow!(
                        "后台工作任务意外退出；数据文件保留。请重新打开库以恢复索引。"
                    )),
                    "",
                );
                cx.notify();
                false
            }
        }
    }
    fn start_external_poll(&self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| loop {
            executor.timer(Duration::from_secs(3)).await;
            if weak
                .update(cx, |this, cx| {
                    if this.notifications.expire(Instant::now()) {
                        if this.desktop.operation.is_none() { this.clear_operation_feedback(); }
                        cx.notify();
                    }
                    this.pending_capture.extend(this.external_monitor.changed());
                    if this.job.is_none() && this.library.is_some() {
                        if let Some(path) = this.pending_capture.pop_first() {
                            if this.external_active.contains(&path) {
                                let retry = path.clone();
                                let result = this.start_job(
                                    "验证授权 Save As 文件…",
                                    false,
                                    move |lib, _| {
                                        let report = litshop_external::capture_saved(lib, &path)?;
                                        let mut summary = format!(
                                            "Save As 扫描：{} 新版本、{} 等待稳定、{} 错误",
                                            report.captured.len(),
                                            report.pending.len(),
                                            report.errors.len()
                                        );
                                        if let Some(warning) = report.display_warning.as_ref() {
                                            summary.push_str(&crate::i18n::format_text("dynamic.external.readonly-warning",&[("warning",format!("{warning}"))]));
                                        }
                                        let mut details = summary.clone();
                                        for issue in report
                                            .errors
                                            .iter()
                                            .chain(report.pending.iter())
                                            .take(60)
                                        {
                                            details.push_str(&format!(
                                                "\n{}: {}",
                                                issue.file_name, issue.reason
                                            ));
                                        }
                                        let mut outcome = jobs::Outcome::message(summary);
                                        outcome.external_report = Some((path.clone(), details));
                                        if !report.pending.is_empty() {
                                            outcome.recapture = Some(path);
                                        }
                                        Ok(outcome)
                                    },
                                    cx,
                                );
                                if result.is_err() {
                                    this.pending_capture.insert(retry);
                                }
                                cx.notify();
                            }
                        } else if this.index_autocomplete
                            && this.rows_library_total.is_some()
                            && !this.reader.as_ref().is_some_and(|r|r.loading)
                            && this.index_status.as_ref().is_some_and(|s| s.pending > 0)
                        {
                            let result = this.start_job(
                                "后台补全索引（小批次）",
                                true,
                                move |lib, control| {
                                    control.check()?;
                                    let status = lib.complete_index_step(1)?;
                                    Ok(jobs::Outcome {
                                        message: if status.pending==0&&!status.complete {crate::i18n::text("dynamic-label.index-warning").into()}else{crate::i18n::format_text("dynamic.index.progress",&[("pending",format!("{}",status.pending)),("total",format!("{}",status.units))])},
                                        skip_refresh: true,
                                        ..Default::default()
                                    })
                                },
                                cx,
                            );
                            if result.is_err() {
                                this.index_autocomplete = false;
                            }else if let Some(job)=this.job.as_mut(){job.background_index=true;}
                        }
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
    }
    fn register_external_session(
        &mut self,
        session: litshop_external::Session,
        cx: &mut Context<Self>,
    ) {
        let mut next = self.external_sessions.clone();
        next.push(session.clone());
        if let Err(e) = self.persist_external_sessions(&next) {
            self.external_session_issue = Some(format!(
                "未能持久授权监测：{e:#}；副本及另存目录仍保留，不自动监测或启动阅读器"
            ));
            self.report(Err(e), "");
            cx.notify();
            return;
        }
        self.external_sessions = next;
        self.external_monitor.add(&session);
        self.external_active.insert(session.session_dir.clone());
        self.external_reports.insert(
            session.session_dir.clone(),
            "已建立授权会话；原件只读。请点击验证并打开只读副本，修改须另存到授权目录。".into(),
        );
        self.report(
            Ok(()),
            format!(
                "已创建只读副本。另存目录：{}；请在会话中验证并打开副本。",
                crate::path_display::visible_path(&session.save_as_dir)
            ),
        );
        cx.notify();
    }
    fn persist_external_sessions(&self, sessions: &[litshop_external::Session]) -> Result<()> {
        use std::io::Write;
        let dir = self.root.join("device");
        std::fs::create_dir_all(&dir)?;
        let parent = dir.canonicalize()?;
        let root = self.root.canonicalize()?;
        anyhow::ensure!(
            parent.starts_with(&root) && !parent.starts_with(root.join("units")),
            "外部会话配置目录无效"
        );
        let file = parent.join("external-sessions.json");
        let mut temp = tempfile::NamedTempFile::new_in(&parent)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), sessions)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(file).context("持久保存外部会话授权")?;
        Ok(())
    }
    fn restore_external_sessions(&mut self) {
        // Restart is a paused, inspectable state. Never resume from an
        // unverified persisted path, or automatically launch a viewer.
        let file = self.root.join("device").join("external-sessions.json");
        let result = (|| -> Result<Vec<litshop_external::Session>> {
            if !file.exists() {
                return Ok(vec![]);
            }
            anyhow::ensure!(
                std::fs::metadata(&file)?.len() <= 2 * 1024 * 1024,
                "外部会话授权文件超出限额"
            );
            let sessions: Vec<litshop_external::Session> =
                serde_json::from_slice(&std::fs::read(&file)?)?;
            anyhow::ensure!(sessions.len() <= 128, "授权会话数超出限额");
            if sessions.is_empty() {
                return Ok(sessions);
            }
            let expected = self.root.join("ExternalEdits").canonicalize()?;
            let mut valid = Vec::new();
            for session in sessions {
                let dir = session.session_dir.canonicalize();
                let save = session.save_as_dir.canonicalize();
                if dir.as_ref().ok().and_then(|p| p.parent()) == Some(expected.as_path())
                    && save.as_ref().ok().and_then(|p| p.parent())
                        == dir.as_ref().ok().map(|p| p.as_path())
                {
                    valid.push(session);
                } else {
                    self.external_session_issue = Some(
                        "某些保存的外部会话路径不存在或不匹配；原文件保留，未恢复监测。".into(),
                    );
                }
            }
            Ok(valid)
        })();
        match result {
            Ok(sessions) => {
                for s in &sessions {
                    self.external_reports.insert(
                        s.session_dir.clone(),
                        "已恢复会话记录（暂停）；请检查副本和原件，再明确恢复监测。".into(),
                    );
                }
                self.external_sessions = sessions;
            }
            Err(e) => {
                self.external_session_issue = Some(format!(
                    "外部授权记录不能读取：{e:#}；未恢复外部监测，记录保留。"
                ))
            }
        }
    }
    fn verify_external_session(
        &mut self,
        path: PathBuf,
        action: u8,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            self.external_sessions.iter().any(|s| s.session_dir == path),
            "外部会话未注册"
        );
        self.start_job(
            "验证外部会话原件和只读显示副本",
            false,
            move |lib, _| {
                let status = litshop_external::inspect_session(lib, &path)?;
                let display = match status.display_status {
                    litshop_external::DisplayStatus::VerifiedReadOnly => "副本只读且内容一致",
                    litshop_external::DisplayStatus::VerifiedWritable => "副本内容一致但非只读",
                    litshop_external::DisplayStatus::Missing => "副本缺失",
                    litshop_external::DisplayStatus::Changed => "副本已修改；请手动另存到授权目录",
                    litshop_external::DisplayStatus::Unsafe => "副本路径不安全",
                };
                let mut message = format!(
                    "{}；原始资料身份 {}",
                    display,
                    if status.source_matches {
                        "校验通过"
                    } else {
                        "已变化"
                    }
                );
                if let Some(w) = status.warning.as_ref() {
                    message.push_str(&format!("；{w}"));
                }
                let mut outcome = jobs::Outcome {
                    external_report: Some((path, message.clone())),
                    message: message.clone(),
                    skip_refresh: true,
                    ..Default::default()
                };
                if action == 1 && status.source_matches {
                    outcome.resume_external = Some(status.session.clone());
                    outcome.message = crate::i18n::format_text("dynamic.external.monitor-resumed",&[("message",format!("{message}"))]);
                } else if action == 1 {
                    outcome.message = crate::i18n::format_text("dynamic.external.monitor-not-resumed",&[("message",format!("{message}"))]);
                }
                if action == 2
                    && status.source_matches
                    && status.display_status == litshop_external::DisplayStatus::VerifiedReadOnly
                {
                    outcome.open_path = Some(status.session.display_path);
                    outcome.message = crate::i18n::format_text("dynamic.external.readonly-open",&[("message",format!("{message}"))]);
                } else if action == 2 {
                    outcome.message =
                        crate::i18n::format_text("dynamic.external.copy-refused",&[("message",format!("{message}"))]);
                }
                Ok(outcome)
            },
            cx,
        )
    }
    fn stop_external_session(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.external_monitor.remove(path);
        self.pending_capture.remove(path);
        self.external_active.remove(path);
        let next = self
            .external_sessions
            .iter()
            .filter(|s| s.session_dir != path)
            .cloned()
            .collect::<Vec<_>>();
        match self.persist_external_sessions(&next) {
            Ok(()) => {
                self.external_sessions = next;
                self.external_reports.remove(path);
                self.report(Ok(()), crate::i18n::text("status.monitoring-authorization-revoked-originals-saved-copies-and-versions-preserved"));
            }
            Err(e) => {
                self.external_session_issue = Some(format!(
                    "本次监测已停止；撤销记录持久化失败：{e:#}。下次启动保持暂停，不自动监测。"
                ));
                self.report(Err(e), "");
            }
        }
        cx.notify();
    }
    fn external_session_card(&self, cx: &mut Context<Self>) -> Div {
        card().child(heading(crate::i18n::text("ui.main.authorized-external-save-as-sessions")))
            .child(muted(crate::i18n::text("ui.main.monitor-only-explicitly-authorized-save-as-directories-monitoring-resume")))
            .children(self.external_session_issue.as_ref().map(|s|muted(s.clone())))
            .children(self.external_sessions.iter().filter(|s|Some(&s.unit_id)==self.selected.as_ref()).map(|session|{
                let path=session.session_dir.clone();let inspect=path.clone();let resume=path.clone();let open=path.clone();let destination=session.save_as_dir.clone();
                let active=self.external_active.contains(&path);
                let session_id=session.session_id.clone();
                div().flex().flex_col().gap_1()
                    .child(muted(format!("{} · {}",if active{"正在监测授权目录"}else{"暂停（待明确恢复）"},crate::path_display::visible_path(&session.save_as_dir))))
                    .children(self.external_reports.get(&path).map(|s|muted(s.clone())))
                    .child(div().flex().flex_wrap().gap_1()
                        .child(button(SharedString::from(format!("inspect-save-{session_id}")),crate::i18n::action("inspect-save")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.verify_external_session(inspect.clone(),0,cx){this.report(Err(e),"");}cx.notify();})))
                        .child(button(SharedString::from(format!("open-readonly-{session_id}")),crate::i18n::action("open-readonly")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.verify_external_session(open.clone(),2,cx){this.report(Err(e),"");}cx.notify();})))
                        .children((!active).then(||button(SharedString::from(format!("resume-save-{session_id}")),crate::i18n::action("resume-save")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.verify_external_session(resume.clone(),1,cx){this.report(Err(e),"");}cx.notify();}))))
                        .child(button(SharedString::from(format!("open-save-{session_id}")),crate::i18n::action("open-save")).on_click(cx.listener(move|_,_,_,cx|cx.open_with_system(&destination))))
                        .child(button(SharedString::from(format!("stop-watch-{session_id}")),crate::i18n::action("stop-watch")).on_click(cx.listener(move|this,_,_,cx|this.stop_external_session(&path,cx)))))
            }))
    }
    fn mcp_management_card(&self, cx: &mut Context<Self>) -> Div {
        services_ui::pref_group(crate::i18n::text("text.authorizations"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(muted(crate::i18n::text("ui.main.port")))
                    .child(
                        div().w(px(110.)).child(
                            Input::new(&self.mcp_port_input).disabled(self.mcp_rx.is_some()),
                        ),
                    )
                    .children(
                        self.mcp_active_port
                            .map(|p| muted(crate::i18n::format_text("dynamic.mcp.current-port",&[("port",format!("{p}"))]))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        services_ui::pref_button("refresh-mcp-grants", crate::i18n::action("refresh-mcp-grants")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(control) = &this.mcp_control {
                                    this.mcp_grants = control.authorizations();
                                    this.mcp_clients = control.registered_clients();
                                    this.mcp_remove_review=None;
                                } else {
                                    this.report(Err(anyhow!("请先启动 MCP 服务")), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        services_ui::pref_button("mcp-revoke-all", crate::i18n::action("mcp-revoke-all")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if MessageDialog::new()
                                    .set_title(crate::i18n::text("dialog.main.revoke-mcp-authorization"))
                                    .set_description(crate::i18n::text("dialog.main.revoke-all-clients-access-and-ongoing-refresh-permissions"))
                                    .set_buttons(MessageButtons::YesNo)
                                    .show()
                                    == MessageDialogResult::Yes
                                {
                                    let result = this
                                        .mcp_control
                                        .as_ref()
                                        .context("MCP 尚未运行")
                                        .and_then(|control| control.revoke_all());
                                    if let Some(control) = &this.mcp_control {
                                        this.mcp_grants = control.authorizations();
                                        this.mcp_clients = control.registered_clients();
                                    }
                                    this.report(result, crate::i18n::text("status.all-mcp-authorizations-revoked"));
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(services_ui::pref_button("mcp-audit", crate::i18n::action("mcp-audit")).on_click(cx.listener(
                        |this, _, _, cx| {
                            let result = this
                                .mcp_control
                                .as_ref()
                                .context("MCP 尚未运行")
                                .and_then(|control| control.audit(100))
                                .and_then(|entries| Ok(serde_json::to_string_pretty(&entries)?));
                            match result {
                                Ok(output) => {
                                    this.services.mcp_audit_output = Some(output);
                                }
                                Err(e) => this.report(Err(e), ""),
                            }
                            cx.notify();
                        },
                    ))),
            )
            .child(heading(crate::i18n::format_text("dynamic.mcp.registrations",&[("count",format!("{}",self.mcp_clients.len()))])))

            .children(self.mcp_clients.iter().enumerate().map(|(ix,c)|{
                let id=c.client_id.clone();let confirm_id=id.clone();
                div().border_b_1().border_color(rgb(BORDER)).p_1().flex().flex_col().gap_1()
                .child(muted(crate::i18n::format_text("dynamic.mcp.client-summary",&[("name",format!("{}",display_untrusted(&c.client_name,100))),("id",format!("{}",display_untrusted(&c.client_id,120))),("grants",format!("{}",c.active_authorizations)),("refresh",format!("{}",c.refresh_allowed))])))
                .children(c.redirect_uris.iter().take(8).map(|uri|muted(display_untrusted(uri,250))))
                .child(services_ui::pref_button(("mcp-review-remove",ix),crate::i18n::action("mcp-review-remove")).on_click(cx.listener(move|this,_,_,cx|{this.mcp_remove_review=Some(id.clone());cx.notify();})))
                .children((self.mcp_remove_review.as_deref()==Some(c.client_id.as_str())).then(||div().bg(rgb(0xFFF6D9)).p_1().flex().flex_col().gap_1()
                    .child(muted(crate::i18n::text("ui.main.confirm-removing-this-registration-and-every-credential-existing-client-")))
                    .child(div().flex().gap_2().child(services_ui::pref_button(("mcp-remove-cancel",ix),crate::i18n::action("mcp-remove-cancel")).on_click(cx.listener(|this,_,_,cx|{this.mcp_remove_review=None;cx.notify();})))
                        .child(services_ui::pref_button(("mcp-confirm-remove",ix),crate::i18n::action("mcp-confirm-remove")).on_click(cx.listener(move|this,_,_,cx|{let result=this.remove_reviewed_mcp_client(&confirm_id);this.report(result,crate::i18n::text("status.client-registration-and-all-credentials-removed"));cx.notify();}))))))
            }))
            .children(self.mcp_grants.iter().enumerate().map(|(ix, grant)| {
                let family = grant.family_id.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .p_1()
                    .child(muted(format!(
                        "{} · {} · {} · 到期时间戳 {}",
                        display_untrusted(&grant.client_name, 100),
                        grant.scope,
                        if grant.revoked { "已撤销" } else { "有效" },
                        grant.expires
                    )))
                    .child(muted(format!(
                        "分类范围：{}",
                        if grant.collections.is_empty() {
                            "整库".into()
                        } else {
                            grant.collections.join(" / ")
                        }
                    )))
                    .children(
                        grant
                            .collection_details
                            .iter()
                            .map(|detail| muted(display_mcp_collection_scope(detail))),
                    )
                    .children((!grant.revoked).then(|| {
                        services_ui::pref_button(("revoke-mcp", ix), crate::i18n::action("revoke-mcp")).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let result = this
                                    .mcp_control
                                    .as_ref()
                                    .context("MCP 尚未运行")
                                    .and_then(|control| control.revoke_family(&family));
                                if let Some(control) = &this.mcp_control {
                                    this.mcp_grants = control.authorizations();
                                    this.mcp_clients = control.registered_clients();
                                }
                                this.report(result, crate::i18n::text("status.client-authorization-revoked"));
                                cx.notify();
                            },
                        ))
                    }))
            }))
    }
    fn remove_reviewed_mcp_client(&mut self, id: &str) -> Result<()> {
        anyhow::ensure!(
            self.mcp_remove_review.as_deref() == Some(id),
            "客户端移除尚未明确审阅"
        );
        self.mcp_remove_review = None;
        let control = self.mcp_control.as_ref().context("MCP 尚未运行")?;
        control.remove_client(id)?;
        self.mcp_grants = control.authorizations();
        self.mcp_clients = control.registered_clients();
        self.approvals.retain(|pending| {
            if pending.request.client_id == id {
                let _ = pending.reply.try_send(false);
                false
            } else {
                true
            }
        });
        self.mutations.retain(|pending| {
            if pending.request.client_id == id {
                let _ = pending
                    .reply
                    .try_send(Err(anyhow!("client registration removed")));
                false
            } else {
                true
            }
        });
        Ok(())
    }
    fn start_mcp(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.lib()?;
        if self.mcp_rx.is_some() {
            return Err(anyhow!("MCP 服务已经启动"));
        }
        let port = self
            .mcp_port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .context("请输入 1024–65535 MCP 回环端口")?;
        anyhow::ensure!(port >= 1024, "MCP 端口须为 1024–65535");
        let (sender, receiver) = mpsc::channel::<McpEvent>();
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_shutdown = shutdown.clone();
        let root = self.root.clone();
        let request_sender = sender.clone();
        let write_enabled = self.mcp_write_enabled;
        std::thread::Builder::new()
            .name("lit-mcp-server".into())
            .spawn(move || {
                let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                let approve = move |request: litshop_mcp::ApprovalRequest| {
                    let ttl = Duration::from_secs(request.expires_in.min(180));
                    let (reply, answer) = mpsc::sync_channel(1);
                    let pending = PendingApproval {
                        request,
                        reply,
                        expires_at: Instant::now() + ttl,
                    };
                    if request_sender.send(McpEvent::Approval(pending)).is_err() {
                        return false;
                    }
                    answer.recv_timeout(ttl).unwrap_or(false)
                };
                let ready_sender = sender.clone();
                let progress_stop = worker_shutdown.clone();
                let final_stop = worker_shutdown.clone();
                let ready = move |control:litshop_mcp::McpControl| {
                    let reader = control.clone();
                    if ready_sender.send(McpEvent::Ready(control)).is_err(){return}
                    // Auth mutex and library identity check stay off native UI thread.
                    // No scope counts are sent to browser clients.
                    let _=std::thread::Builder::new().name("lit-mcp-scope-progress".into()).spawn(move||{
                        // Deduplicate unchanged snapshots while polling quickly enough
                        // to show preparation on a large native scope. No request token.
                        let mut last=Vec::new();
                        while !progress_stop.load(Ordering::Acquire) {
                            let rows=reader.scope_preparations();
                            let fingerprint=rows.iter().map(|r|(r.preparation_id.clone(),r.verified_candidates,r.total_candidates,r.expires_in)).collect::<Vec<_>>();
                            if fingerprint!=last {
                                if ready_sender.send(McpEvent::ScopePreparation(rows)).is_err(){break}
                                last=fingerprint;
                            }
                            std::thread::sleep(Duration::from_millis(250));
                        }
                    });
                };
                let result = if write_enabled {
                    let mutation_sender = sender.clone();
                    litshop_mcp::serve_controlled_with_mutations(
                        &root,
                        address,
                        worker_shutdown,
                        approve,
                        move |request| {
                            let ttl = Duration::from_secs(request.expires_in.min(120));
                            let (reply, answer) = mpsc::sync_channel(1);
                            mutation_sender
                                .send(McpEvent::Mutation(PendingMutation {
                                    request,
                                    reply,
                                    expires_at: Instant::now() + ttl,
                                    show_exact: false,
                                }))
                                .map_err(|_| anyhow!("native approval UI closed"))?;
                            answer
                                .recv_timeout(ttl)
                                .map_err(|_| anyhow!("native confirmation expired"))?
                        },
                        ready,
                    )
                } else {
                    litshop_mcp::serve_controlled(&root, address, worker_shutdown, approve, ready)
                };
                final_stop.store(true,Ordering::Release);
                let _ = sender.send(McpEvent::Stopped(result));
            })?;
        self.mcp_rx = Some(receiver);
        self.mcp_active_port = Some(port);
        self.mcp_shutdown = Some(shutdown);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(200)).await;
                let keep = weak.update(cx, |this, cx| {
                    if this.poll_mcp() {
                        cx.notify();
                    }
                    this.mcp_rx.is_some()
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }
    fn poll_mcp(&mut self) -> bool {
        let mut changed = false;
        let mut stopped = None;
        let mut ready_notice = None;
        if let Some(rx) = &self.mcp_rx {
            loop {
                match rx.try_recv() {
                    Ok(McpEvent::Ready(control)) => {
                        self.mcp_grants = control.authorizations();
                        self.mcp_clients = control.registered_clients();
                        self.mcp_control = Some(control);
                        ready_notice = Some(format!(
                            "本机 MCP 服务已监听 127.0.0.1:{}；客户端必须明确授权。",
                            self.mcp_active_port.unwrap_or(38445)
                        ));
                        changed = true;
                    }
                    Ok(McpEvent::ScopePreparation(rows)) => {
                        self.mcp_preparations=rows;changed=true;
                    }
                    Ok(McpEvent::Approval(request)) => {
                        changed = true;
                        if self
                            .mcp_shutdown
                            .as_ref()
                            .is_some_and(|s| s.load(Ordering::Acquire))
                            || Instant::now() >= request.expires_at
                        {
                            let _ = request.reply.try_send(false);
                        } else {
                            self.approvals.push_back(request);
                        }
                    }
                    Ok(McpEvent::Mutation(request)) => {
                        changed = true;
                        if self
                            .mcp_shutdown
                            .as_ref()
                            .is_none_or(|s| s.load(Ordering::Acquire))
                            || Instant::now() >= request.expires_at
                            || self.mutations.len() >= 4
                        {
                            let _ = request
                                .reply
                                .try_send(Err(anyhow!("native approval unavailable")));
                        } else {
                            self.mutations.push_back(request);
                        }
                    }
                    Ok(McpEvent::Stopped(result)) => {
                        stopped = Some(result);
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        stopped = Some(Err(anyhow!("MCP 服务意外断开")));
                        break;
                    }
                }
            }
        }
        if let Some(message) = ready_notice { self.report(Ok(()), message); }
        if let Some(result) = stopped {
            self.mcp_rx = None;
            self.mcp_active_port = None;
            self.mcp_shutdown = None;
            self.mcp_control = None;
            self.mcp_grants.clear();
            self.mcp_preparations.clear();
            self.mcp_clients.clear();
            self.mcp_remove_review = None;
            for request in self.approvals.drain(..) {
                let _ = request.reply.try_send(false);
            }
            for pending in self.mutations.drain(..) {
                let _ = pending.reply.try_send(Err(anyhow!("MCP service stopped")));
            }
            self.report(result, crate::i18n::text("status.mcp-service-stopped"));
            changed = true;
        }
        let now = Instant::now();
        let old_len = self.approvals.len();
        self.approvals.retain(|request| {
            if now >= request.expires_at {
                let _ = request.reply.try_send(false);
                false
            } else {
                true
            }
        });
        let old_mutations = self.mutations.len();
        self.mutations.retain(|p| {
            if now >= p.expires_at {
                let _ = p.reply.try_send(Err(anyhow!("native approval expired")));
                false
            } else {
                true
            }
        });
        changed || self.approvals.len() != old_len || self.mutations.len() != old_mutations
    }
    fn stop_mcp(&mut self) {
        if let Some(stop) = &self.mcp_shutdown {
            stop.store(true, Ordering::Release);
        }
        for request in self.approvals.drain(..) {
            let _ = request.reply.try_send(false);
        }
        for pending in self.mutations.drain(..) {
            let _ = pending.reply.try_send(Err(anyhow!("MCP service stopped")));
        }
        self.report(Ok(()), crate::i18n::text("status.stopping-mcp-service"));
    }
    fn decide_mcp(&mut self, id: &str, allow: bool) {
        // Exact request ID binding protects against a stale approval card.
        if self
            .approvals
            .front()
            .is_none_or(|p| p.request.request_id != id)
        {
            return;
        }
        let pending = self.approvals.pop_front().expect("checked front");
        let can_approve = Instant::now() < pending.expires_at
            && self
                .mcp_shutdown
                .as_ref()
                .is_some_and(|s| !s.load(Ordering::Acquire));
        let approved = allow && can_approve && approval_review_fields(&pending.request).is_ok();
        let sent = pending.reply.try_send(approved).is_ok();
        self.report(
            Ok(()),
            if approved && sent {
                crate::i18n::text("oauth.approved")
            } else if !can_approve || !sent {
                crate::i18n::text("oauth.expired")
            } else {
                crate::i18n::text("oauth.denied")
            },
        );
    }
    fn lib(&self) -> Result<&Library> {
        self.profiles.require_current()?;
        self.library
            .as_ref()
            .ok_or_else(|| anyhow!("本地文献库尚未打开或后台写任务正在执行"))
    }
    fn lib_mut(&mut self) -> Result<&mut Library> {
        self.profiles.require_current()?;
        self.library
            .as_mut()
            .ok_or_else(|| anyhow!("本地文献库尚未打开或后台写任务正在执行"))
    }
    fn selected_id(&self) -> Result<String> {
        let id = self.selected.clone().context("请先选择一个活动文献单元")?;
        anyhow::ensure!(
            self.item.as_ref().is_none_or(|m| m.id != id || !m.deleted),
            "当前文献是删除标记；请在回收站审阅恢复"
        );
        Ok(id)
    }
    fn pause_deleted_unit_sessions(&mut self, id: &str) {
        let paths = self
            .external_sessions
            .iter()
            .filter(|s| s.unit_id == id)
            .map(|s| s.session_dir.clone())
            .collect::<Vec<_>>();
        for path in paths {
            self.external_monitor.remove(&path);
            self.pending_capture.remove(&path);
            self.external_active.remove(&path);
        }
    }
    fn clear_operation_feedback(&mut self) {
        self.status.clear();
        self.error = false;
    }
    fn report(&mut self, result: Result<()>, success: impl Into<String>) {
        let (message, error) = match result {
            Ok(()) => (success.into(), false),
            Err(err) => (format!("{err:#}"), true),
        };
        let source=if self.mode==WorkbenchMode::Library { notify::Source::Library } else { notify::Source::Research };
        self.notifications.record_from(source, &message, error, Instant::now());
        self.status = message;
        self.error = error;
    }
    const INITIAL_PAGE: usize = 200;
    pub fn refresh_rows(&mut self) -> Result<()> {
        self.tag_facets.bind_root(&self.root);
        let collection = self.stable_org.active_collection.clone();
        let tags=if self.search_hits.is_none()&&!self.search_pending{self.tag_facets.tags()}else{vec![]};
        self.desktop.normalize_native_sort();
        let sort = self.desktop.native_sort();
        let unclassified=self.stable_org.active_unclassified&&tags.is_empty()&&self.search_hits.is_none()&&!self.search_pending;
        let first=if unclassified{self.lib()?.desktop_unclassified_page(sort,None,Self::INITIAL_PAGE)?}
            else{self.lib()?.desktop_page_tagged(sort,collection.as_deref(),&tags,None,Self::INITIAL_PAGE)?};
        let library_total=self.lib()?.summary_count()?;
        self.rows_total = if unclassified{self.lib()?.desktop_unclassified_count()?}else if !tags.is_empty(){self.lib()?.desktop_tagged_count(collection.as_deref(),&tags)?}else if let Some(id) = collection.as_ref() {
            let key = litshop_core::collection_membership_key(id)?;
            self.facets_collections
                .iter()
                .find(|f| f.value == key)
                .map_or(0, |f| f.count)
        } else {
            library_total
        };
        self.rows_next = first.next;
        self.desktop.replace_page(&first.items);
        self.rows = first.items.into_iter().map(|i| (i.id, i.title)).collect();
        self.rows_library_total=Some(library_total);
        Ok(())
    }
    fn refresh(&mut self) -> Result<()> {
        // This host entry point follows committed writes and job completions,
        // not frame rendering. A generation check in the research observer
        // discards unchanged pulses; don't mask a durable commit on UI error.
        crate::reference_sync_ui::library_changed(&self.root);
        self.refresh_facets()?;
        self.refresh_stable_org()?;
        if self
            .stable_org
            .active_collection
            .as_ref()
            .is_some_and(|id| {
                self.stable_org
                    .state
                    .as_ref()
                    .is_none_or(|o| !o.collections.iter().any(|c| &c.id == id && !c.deleted))
            })
        {
            self.stable_org.active_collection = None;
            self.tag_facets.clear();
        }
        self.refresh_rows()?;
        // Selected/batch IDs may exist beyond the materialized first page. Do not
        // discard them based on the bounded page cache.
        let selected = self
            .selected
            .clone()
            .and_then(|id| self.lib().ok()?.load(&id).ok());
        if let Some(item) = selected {
            if item.deleted {
                self.close_active_view();
                self.rich_visible = false;
                self.batch_selected.remove(&item.id);
                self.batch_preview = None;
                self.trash.invalidate_review();
                self.pause_deleted_unit_sessions(&item.id);
            }
            self.item = Some(item);
        } else {
            self.selected = self.rows.first().map(|(id, _)| id.clone());
            self.item = match self.selected.as_ref() {
                Some(id) => Some(self.lib()?.load(id)?),
                None => None,
            };
        }
        Ok(())
    }
    fn load_more_rows(&mut self) -> Result<()> {
        let Some(cursor) = self.rows_next.clone() else {
            return Ok(());
        };
        let tags=self.tag_facets.tags();
        let sort=self.desktop.native_sort();
        let page=if self.stable_org.active_unclassified&&tags.is_empty(){
            self.lib()?.desktop_unclassified_page(sort,Some(&cursor),Self::INITIAL_PAGE)?
        }else{self.lib()?.desktop_page_tagged(sort,self.stable_org.active_collection.as_deref(),&tags,Some(&cursor),Self::INITIAL_PAGE)?};
        self.desktop.extend_page(&page.items);
        self.rows
            .extend(page.items.into_iter().map(|i| (i.id, i.title)));
        self.rows_next = page.next;
        Ok(())
    }
    fn verify_note_list_edit(&self, unit: &str, revision: u64, note_id: &str, digest: &str) -> Result<()> {
        let displayed = self.item.as_ref().context(crate::i18n::text("note-list-stale"))?;
        let live = self.lib()?.load(unit)?;
        anyhow::ensure!(
            desktop_ui::note_list_binding_matches(self.selected.as_deref(), displayed, &live, unit, revision, note_id, digest),
            "{}", crate::i18n::text("note-list-stale")
        );
        Ok(())
    }
    fn select(&mut self, id: String) -> Result<()> {
        let item = self.lib()?.load(&id)?;
        self.select_loaded(item)
    }
    fn select_loaded(&mut self, item: UnitManifest) -> Result<()> {
        self.picker_epoch=self.picker_epoch.wrapping_add(1);
        anyhow::ensure!(!item.deleted, "此文献为删除标记，请在回收站审阅恢复");
        let id=item.id.clone();
        if self.selected.as_deref() != Some(id.as_str()) && self.desktop.operation.is_none() { self.clear_operation_feedback(); }
        self.trash.close();
        self.desktop.invalidate_evidence_receipt();
        self.desktop.details = false;
        self.note_source_view = None;
        self.note_backlink_view = None;
        self.note_citation_picker = false;
        self.close_active_view();
        self.selected = Some(id);
        self.note_list_limit = desktop_ui::NOTE_PAGE_SIZE;
        self.organization.management = false;
        self.ocr_review = None;
        self.ocr_editing = false;
        self.annotation_target = None;
        self.records.clear();
        self.editing_note = None;
        self.item = Some(item);
        self.reader = None;
        self.publication = None;
        self.media = None;
        self.note_history.clear();
        self.note_history_id = None;
        self.metadata_editor = None;
        Ok(())
    }
    fn create_item(&mut self, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(anyhow!("标题不得为空"));
        }
        let id = self.lib_mut()?.create(title)?;
        self.trash.close();
        self.selected = Some(id);
        self.refresh()
    }
    fn import_package(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<()> {
        self.start_job(
            crate::i18n::text("package.dialog.import-working"),
            true,
            move |lib, control| {
                let id = lib.import_lit_with_cancel(&path, || control.check())?;
                Ok(jobs::Outcome::select(crate::i18n::text("status.imported-lit"), id))
            },
            cx,
        )
    }
    fn add_note(&mut self, text: &str) -> Result<()> {
        if text.trim().is_empty() {
            return Err(anyhow!("笔记不能为空"));
        }
        let id = self.selected_id()?;
        if let Some(note_id) = self.editing_note.clone() {
            self.lib_mut()?.update_note(&id, &note_id, text)?;
        } else {
            self.lib_mut()?.add_note(&id, text)?;
        }
        self.editing_note = None;
        self.refresh()
    }
    fn add_attachments(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) -> Result<()> {
        let id = self.selected_id()?;
        self.start_job(
            "保存原始附件",
            true,
            move |lib, control| {
                let count = files.len();
                let mut done = 0;
                for (i, file) in files.iter().enumerate() {
                    if control.cancelled() {
                        break;
                    }
                    control.report(format!(
                        "正在保存附件 {} / {}：{}",
                        i + 1,
                        count,
                        file.file_name().and_then(|n| n.to_str()).unwrap_or("file")
                    ));
                    lib.add_attachment(&id, file)
                        .with_context(|| crate::i18n::format_text("dynamic.library.add-failed",&[("path",crate::path_display::visible_path(&file))]))?;
                    done += 1;
                }
                Ok(jobs::Outcome::message(format!(
                    "已保存 {done}/{count} 个独立附件{}",
                    if control.cancelled() {
                        "；已取消剩余文件"
                    } else {
                        ""
                    }
                )))
            },
            cx,
        )
    }
    fn guard_switch(&mut self, cx: &mut Context<Self>) -> bool {
        if self.job.is_some() {
            self.report(Err(anyhow!("后台写任务正在执行，请等待完成")), "");
            cx.notify();
            return false;
        }
        if !self.note_input.read(cx).value().trim().is_empty()
            || !self.annotation_input.read(cx).value().trim().is_empty()
            || !self.reader_comment_input.read(cx).value().trim().is_empty()
            || self.metadata_editor.is_some()
            || self.records.active()
            || self.plugin_run_review.is_some()
            || self.plugin_menu_review.is_some()
            || (self.rich_note.is_some() && self.rich_visible)
            || self.ocr_editing
        {
            self.report(
                Err(anyhow!("请先保存或清空当前笔记/批注草稿，再切换文献")),
                "",
            );
            cx.notify();
            return false;
        }
        self.annotation_target = None;
        self.editing_note = None;
        true
    }
    fn recover_unit(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<()> {
        self.start_job(
            crate::i18n::text("package.dialog.recover-working"),
            false,
            move |lib, _| {
                let id = lib.recover_unit(&path)?;
                Ok(jobs::Outcome::select(crate::i18n::text("package.dialog.recovered"), id))
            },
            cx,
        )
    }
    fn add_snapshot(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<()> {
        let id = self.selected_id()?;
        self.start_job(
            "保存 HTML 快照及全部授权目录资源",
            false,
            move |lib, _| {
                lib.add_snapshot(&id, &path)?;
                Ok(jobs::Outcome::message("HTML 网页快照与资源已保存。"))
            },
            cx,
        )
    }
    fn add_annotation(&mut self, text: &str, anchor: &str) -> Result<()> {
        if text.trim().is_empty() {
            return Err(anyhow!("批注不能为空"));
        }
        let id = self.selected_id()?;
        let attachment_id = self
            .annotation_target
            .clone()
            .ok_or_else(|| anyhow!("请先选择附件"))?;
        let attachment = self
            .item
            .as_ref()
            .and_then(|m| m.attachments.iter().find(|a| a.id == attachment_id))
            .ok_or_else(|| anyhow!("当前文献没有此附件"))?;
        let media = attachment.media_type.clone();
        let anchor = anchor.trim();
        let (page, timestamp_ms) = if anchor.is_empty() {
            (None, None)
        } else if media == "application/pdf" {
            let p: u32 = anchor.parse().context("PDF 页码应为正整数（从 1 开始）")?;
            (
                Some(p.checked_sub(1).ok_or_else(|| anyhow!("页码从 1 开始"))?),
                None,
            )
        } else if media.starts_with("video/") || media.starts_with("audio/") {
            let seconds: u64 = anchor.parse().context("视频/音频时间应为整数秒")?;
            (
                None,
                Some(
                    seconds
                        .checked_mul(1000)
                        .ok_or_else(|| anyhow!("时间超过范围"))?,
                ),
            )
        } else {
            return Err(anyhow!(
                "此附件暂不支持页面/时间锚点；可将锚点留空并记录描述性批注"
            ));
        };
        self.lib_mut()?.add_annotation(
            &id,
            AnnotationInput {
                attachment_id,
                kind: "comment".into(),
                text: text.to_owned(),
                comment: String::new(),
                page,
                timestamp_ms,
                anchor: serde_json::json!({"source":"manual"}),
                color: None,
            },
        )?;
        self.refresh()
    }
    fn register_delta(
        &mut self,
        attachment_id: String,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let id = self.selected_id()?;
        self.start_job(
            "登记外部另存显示版本",
            false,
            move |lib, _| {
                lib.add_delta(&id, &attachment_id, &path)?;
                Ok(jobs::Outcome::message("已登记独立修改版本，原件不变。"))
            },
            cx,
        )
    }
    fn export_package(&mut self, output: PathBuf, revision:u64, cx: &mut Context<Self>) -> Result<()> {
        let id = self.selected_id()?;
        self.start_job(
            crate::i18n::text("package.dialog.export-working"),
            false,
            move |lib, _| {
                let current=lib.load(&id)?;
                anyhow::ensure!(!current.deleted&&current.revision==revision,crate::i18n::text("package.dialog.expired"));
                lib.export_lit(&id, &output)?;
                let mut result =
                    jobs::Outcome::message(crate::i18n::format_text("dynamic.package.exported",&[("path",crate::path_display::visible_path(&output))]));
                result.skip_refresh = true;
                Ok(result)
            },
            cx,
        )
    }
    fn import_zotero(&mut self, source: PathBuf, cx: &mut Context<Self>) -> Result<()> {
        self.start_job(
            crate::i18n::text("package.zotero-snapshot"),
            true,
            move |lib, control| {
                let report = litshop_import::import_zotero_with_progress_and_cancel(lib, &source, &litshop_import::ImportOptions::default(), |phase| {
                    let boundary=phase.is_cancel_boundary();
                    control.report(package_ui::progress_line(&phase));
                    control.report_import(phase);
                    if boundary {control.check()?;}
                    Ok(())
                }, || control.check())?;
                control.report(crate::i18n::text("package.dialog.report-saving"));
                let dest = lib.root().join("last-zotero-import-report.json");
                let saved=(||->Result<()>{
                    use std::io::Write as _;
                    let mut temp=tempfile::Builder::new().prefix(".zotero-report-").tempfile_in(lib.root())?;
                    serde_json::to_writer_pretty(&mut temp,&report)?;
                    temp.write_all(b"\n")?;
                    temp.as_file().sync_all()?;
                    temp.persist(&dest).map_err(|e|e.error)?;
                    #[cfg(unix)] std::fs::File::open(lib.root())?.sync_all()?;
                    Ok(())
                })();
                // Conversion and verified reconciliation already committed.
                // Report-write failure must not become an import failure, or
                // advertise a report path that was not durably published.
                Ok(package_ui::zotero_committed_outcome(report.imported_units,report.skipped_units,
                    report.index_warnings.len(),saved.is_ok().then_some(dest.as_path())))
            },
            cx,
        )
    }
    fn open_attachment(&mut self, attachment_id: String, cx: &mut Context<Self>) -> Result<()> {
        let id = self.selected_id()?;
        self.start_job(
            "校验附件并准备独立只读副本",
            false,
            move |lib, _| {
                let dir = lib.root().join("exports").join("viewer-copies");
                let path = lib.open_readonly_attachment(&id, &attachment_id, &dir)?;
                let mut result =
                    jobs::Outcome::message(crate::i18n::format_text("dynamic.external.readonly-copy",&[("path",crate::path_display::visible_path(&path))]));
                result.open_path = Some(path);
                result.skip_refresh = true;
                Ok(result)
            },
            cx,
        )
    }
    fn safe_external_type(name: &str) -> bool {
        Path::new(name)
            .extension()
            .and_then(|p| p.to_str())
            .is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "pdf"
                        | "txt"
                        | "md"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "gif"
                        | "webp"
                        | "mp4"
                        | "mkv"
                        | "mov"
                        | "webm"
                        | "mp3"
                        | "wav"
                        | "flac"
                        | "ogg"
                )
            })
    }
}

impl Drop for Workbench {
    fn drop(&mut self) {
        self.native_settings_epoch_live.store(false,Ordering::Release);
        #[cfg(all(windows,feature="native-webview-host"))]
        self.native_webview_owner.retire_owner();
        self.remember_literature_view();
        self.package_panel.cancel_on_owner_drop();
        self.browser_connector.stop();
        for pending in self.research_writes.drain(..) {
            pending.deny("native application closed");
        }
        self.research_rx.take();
        if let Some(stop) = &self.mcp_shutdown {
            stop.store(true, Ordering::Release);
        }
        for pending in self.approvals.drain(..) {
            let _ = pending.reply.try_send(false);
        }
        for pending in self.mutations.drain(..) {
            let _ = pending
                .reply
                .try_send(Err(anyhow!("native application closed")));
        }
    }
}

impl Workbench {
    fn pending_native_review(&self) -> bool {
        !self.approvals.is_empty() || !self.mutations.is_empty() || !self.mcp_preparations.is_empty()
    }

    fn research_context(&self)->agent_ui::ResearchContext {
        // An explicit batch selection wins over a single current item.
        // Use stable collection identity, not an ad hoc typed query.
        let selected_ids=if self.batch_selected.is_empty(){self.selected.iter().cloned().collect()}else{self.batch_selected.clone()};
        let collection_keys=self.stable_org.active_collection.as_ref()
            .and_then(|id|litshop_core::collection_membership_key(id).ok()).into_iter().collect();
        agent_ui::ResearchContext{selected_ids,collection_keys}
    }

    fn show_workspace(&mut self, mode: WorkbenchMode, window: &mut Window, cx: &mut Context<Self>) {
        // Native review must never become invisible while an external caller
        // waits for explicit approval (or preparation cancellation).
        let mode = mode.reviewed(self.pending_native_review());
        if mode == WorkbenchMode::Chat && self.profiles.superseded_target().is_none() {
            let context=self.research_context();
            if let Some(agent)=&self.embedded_agent {
                agent.update(cx,|agent,cx|{agent.set_research_context(context);cx.notify();});
            }else{
                let library_root = self.root.clone();
                let host = self.native_research_host();
                let archive_owner=cx.weak_entity();
                let agent = cx.new(|cx| {
                    let mut agent = agent_ui::AgentWindow::embedded(library_root, window, cx);
                    agent.set_research_control(host);
                    agent.bind_research_archive_owner(archive_owner);
                    agent.set_research_context(context);
                    agent
                });
                // Only new or changed embedded Agent errors become notifications.
                // Repainting an unmodified error (e.g. provider polling) must not
                // fill the inbox with the same message.
                cx.observe(&agent, |this, agent, cx| {
                    let error=agent.read(cx).notification_error().map(str::to_owned);
                    if this.embedded_agent_notice!=error {
                        this.embedded_agent_notice=error.clone();
                        if let Some(error)=error {
                            this.notifications.record_from(notify::Source::Research,&error,true,Instant::now());
                            cx.notify();
                        }
                    }
                }).detach();
                self.embedded_agent = Some(agent);
            }
        }
        if self.mode!=mode {
            self.clear_operation_feedback();
            self.picker_epoch=self.picker_epoch.wrapping_add(1);
            crate::file_picker::cancel(window);
        }
        self.mode = mode;
        // Not a literature selection: do not invoke guard_switch (which also
        // clears annotation_target/editing_note). All drafts stay in place.
        cx.notify();
    }

    fn workspace_shell(&self, body: impl IntoElement, window:&Window,cx: &mut Context<Self>) -> Div {
        let nav = div()
            .w(px(library_split::NAV_RAIL))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt_2()
            .bg(rgb(design_system::SIDEBAR))
            .border_r_1()
            .border_color(rgb(design_system::LINE))
            .child(design_system::nav_action(
                "workspace-library",
                "library",
                crate::i18n::selected(crate::i18n::action("text.library"), self.mode == WorkbenchMode::Library),
            ).on_click(cx.listener(|this, _, window, cx| {
                this.show_workspace(WorkbenchMode::Library, window, cx);
            })))
            .child(design_system::nav_action(
                "workspace-chat",
                "research",
                crate::i18n::selected(crate::i18n::action("workspace.research"), self.mode == WorkbenchMode::Chat),
            ).on_click(cx.listener(|this, _, window, cx| {
                this.show_workspace(WorkbenchMode::Chat, window, cx);
            })));
        // Windows draws its own caption within this continuous header;
        // Linux/macOS retain their native OS title bars. The navigation rail
        // sits entirely below the dedicated brand/menu/caption row.
        let header = div()
            .h(crate::window_chrome::header_height())
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(crate::native_theme::workbench_header())
            .border_b_1()
            .border_color(rgb(design_system::LINE))
            .child(div().w(px(64.)).h_full().flex_shrink_0()
                .flex().items_center().justify_center()
                .child(design_system::icon("app-mark", design_system::ACCENT, 24.)))
            .children(self.profiles.superseded_target().is_none().then(|| self.desktop_app_menu(cx)))
            .children((self.profiles.superseded_target().is_none()&&self.mode==WorkbenchMode::Library&&crate::file_picker::manual_available(window)).then(||button("manual-native-file-picker",crate::file_picker::manual_action()).on_click(cx.listener(|_,_,window,cx|{
                crate::file_picker::use_manual(window);cx.notify();
            }))))
            .children((self.mode==WorkbenchMode::Library&&crate::file_picker::active(window)).then(||button("cancel-native-file-picker",crate::i18n::ActionText{
                label:crate::i18n::compact("package-path-cancel").into(),
                full:crate::file_picker::cancel_label().into(),
                selected:false,
            }).on_click(cx.listener(|this,_,window,cx|{
                crate::file_picker::cancel(window);
                this.report(Ok(()),crate::file_picker::cancelled_label());
                cx.notify();
            }))))
            // Opt-in WebView uses the actual platform titlebar outside the
            // client area; native takeover retains its content/menu, not a
            // second set of system caption buttons.
            .child(if cfg!(all(windows,feature="native-webview-host")){div().flex_1()}else{crate::window_chrome::drag_space(window)})
            .child(if cfg!(all(windows,feature="native-webview-host")){div()}else{crate::window_chrome::controls(window,true,true)});
        let quick_presentation=self.quick_assistant_presentation(cx);
        let shell = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .child(header)
            .children(self.render_research_review_banner(cx))
            .children({
                #[cfg(all(windows,feature="native-webview-host"))]
                {self.native_transfer_wait_banner(cx)}
                #[cfg(not(all(windows,feature="native-webview-host")))]
                {None::<Div>}
            })
            .child(div().flex().flex_1().min_w_0().min_h_0()
                .child(nav)
                .child(div().relative().flex_1().min_w_0().min_h_0().h_full()
                    .children((quick_presentation.visible()&&!self.notifications.open&&self.profiles.superseded_target().is_none())
                        .then(||self.quick_assistant.capture(&self.root,&self.library_open_epoch,cx)))
                    .child(body)
                    .children(self.notification_history(cx))
                    .children((quick_presentation.visible()&&!self.notifications.open&&self.profiles.superseded_target().is_none())
                        .then(||self.quick_assistant.overlay(&self.root,&self.library_open_epoch,quick_presentation,window,cx)))))
            .child(self.notification_footer(cx))
            .children(self.reader_cascade_menu_view(cx));
        crate::owned_dialog::guard_content(shell,window,cx)
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.retire_reader_cascade_menu(window,cx);
        if self.profiles.superseded_target().is_some(){self.quick_assistant.release_owner(cx);}
        else{self.quick_assistant.reconcile(&self.root,&self.library_open_epoch,cx);}
        let quick_presentation=self.quick_assistant_presentation(cx);
        self.quick_assistant.reflect_presentation(quick_presentation);
        if self.notifications.open||!window.is_window_active()||crate::owned_dialog::active(window,cx){self.quick_assistant.cancel_drag();}
        agent_ui::register_settings_workbench(window,&self.root,cx);
        if let Some(path) = self.profiles.superseded_target() {
            let message = crate::i18n::format_text(
                "library.transfer.superseded", &[("path", crate::path_display::visible_path(path))]);
            let body = div().size_full().flex().flex_col()
                .child(div().p_3().text_sm().text_color(rgb(0xB42318)).child(message))
                .children((self.mode == WorkbenchMode::Chat).then(|| self.embedded_agent.clone()).flatten());
            return self.workspace_shell(body, window, cx);
        }
        // The normal library renderer owns native MCP review cards. Surface
        // them even when a request arrives while the conversation is active;
        // keep the existing conversation entity available for returning later.
        if self.pending_native_review(){self.yield_operation_for_native_review(cx);}
        else if !self.research_writes.is_empty(){self.maybe_open_research_review(window,cx);}
        else{self.research_dialog_attempted=None;self.maybe_open_operation_review(window,cx);}
        let reviewed_mode=self.mode.reviewed(self.pending_native_review()&&self.research_dialog.is_none());
        if self.mode!=reviewed_mode {
            self.picker_epoch=self.picker_epoch.wrapping_add(1);
            crate::file_picker::cancel(window);
        }
        self.mode=reviewed_mode;
        #[cfg(all(windows,feature="native-webview-host"))]
        self.rebind_native_webview_after_library_open(window,cx);
        #[cfg(all(windows,feature="native-webview-host"))]
        if self.native_webview_owner.visible(){
            // Actual approved WebView owns this whole client viewport. Do
            // not paint a duplicate native application shell under its HWND.
            // The foreground owner makes native content visible only after
            // the actual private WebView child has been physically hidden.
            return div().size_full().bg(rgb(BG));
        }
        if self.mode == WorkbenchMode::Chat {
            if let Some(agent) = &self.embedded_agent {
                return self.workspace_shell(agent.clone(), window,cx);
            }
            self.mode = WorkbenchMode::Library;
        }
        // Do not present an empty library as an authoritative zero while its
        // initial metadata and first page are still being loaded.
        if self.rows_library_total.is_none(){
            let body=div().size_full().bg(rgb(design_system::APP_BG)).flex().items_center().justify_center()
                .child(div().text_sm().text_color(rgb(design_system::MUTED)).child(self.library_initial_status()));
            return self.workspace_shell(body,window,cx);
        }
        if !self.comparison_open() && !self.rich_visible && !self.records.active() && !self.note_citation_picker && !self.trash.open { self.reader_fit_initial(window,cx); }
        self.schedule_desktop_cells(cx);
        self.schedule_tag_facets(cx);
        let busy = self.job.is_some();
        let (panes, split_total, rail_width) = self.library_split_metrics(window);
        let pane_visibility=self.library_pane_visibility();
        let reading=self.reader_in_center();
        let show_left=pane_visibility.left!=library_split::LeftPane::Hidden;
        if pane_visibility.left!=library_split::LeftPane::Collections||self.notifications.open||!window.is_window_active()||crate::owned_dialog::active(window,cx){self.cancel_library_section_drag();}
        let left=show_left.then(||self.render_library_pane(reading,panes.left,cx));
        let inspector_open=pane_visibility.right;
        self.reconcile_reader_inspector(cx);

        let tombstone_selected = self.item.as_ref().is_some_and(|m| m.deleted);
        let middle = if self.editable_text.active(){
            self.render_editable_text(cx)
        }else if let Some(results)=self.library_results.as_ref(){
            results.view.clone().into_any_element()
        }else if self.trash.open {
            self.render_trash(cx)
        } else if tombstone_selected {
            div().id("tombstone-selected").flex_1().h_full().p_4().flex().flex_col().gap_3()
                .child(heading(crate::i18n::text("ui.main.this-item-is-in-trash")))
                .child(muted(crate::i18n::text("ui.main.restore-from-trash-to-edit")))
                .child(button("selected-tombstone-trash",crate::i18n::action("selected-tombstone-trash")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.open_trash(cx){this.report(Err(e),"");}cx.notify();})))
                .into_any_element()
        } else if self.records.active() {
            self.render_record_workbench(cx)
        } else if self.note_source_view.is_some() {
            self.render_note_source(cx)
        } else if self.note_backlink_view.is_some() {
            self.render_note_backlinks(cx)
        } else if self.note_citation_picker && self.rich_note.is_some() {
            self.render_citation_picker(cx)
        } else if self.rich_note.is_some() && self.rich_visible {
            self.render_rich_note(cx)
        } else if self.search_source.is_some() {
            self.render_search_source(cx)
        } else if self.comparison_open(){
            let center=(split_total-panes.left-panes.right).max(0.);
            if self.desktop.split_drag.is_none(){self.fit_reader_comparison(center,cx);}
            self.render_reader_comparison(center,cx)
        } else if self.media.is_some() {
            self.render_media(cx)
        } else if self.publication.is_some() {
            self.render_publication(cx)
        } else if self.reader.is_some() {
            self.render_reader((split_total-panes.left-panes.right).max(0.),cx)
        } else if self.job.as_ref().is_some_and(|j|j.reader_open){
            // Keep the reader slot (and narrow literature column) while
            // loading. Never flash the selected unit's management page or
            // release the slot back to the document list between opens.
            div().id("reader-open-loading").flex_1().min_w_0().h_full().flex()
                .items_center().justify_center()
                .text_sm().text_color(rgb(design_system::MUTED))
                .child(crate::i18n::text("reader-label.reader.rendering")).into_any_element()
        } else if !self.desktop.details {
            self.render_desktop_table(cx)
        } else if let Some(item) = self.item.as_ref() {
            let count = item.attachments.len();
            let unit_id = item.id.clone();
            div().id("details").flex_1().min_w_0().h_full().overflow_y_scroll().p_4()
                .flex().flex_col().gap_3()
                .child(div().flex().items_center().gap_2().child(button("detail-back",crate::i18n::action("detail-back")).on_click(cx.listener(|this,_,_,cx|{if this.guard_switch(cx){this.desktop.details=false;}cx.notify();}))).child(div().flex_1().child(heading(item.title.clone()))))
                .children(self.desktop.show_diagnostics.then(||muted(crate::i18n::format_text("dynamic.library.unit-id",&[("id",format!("{unit_id}"))]))))
                .child(self.metadata_card(item,cx))
                .child(self.related_card(item,cx))
                .child(muted(crate::i18n::format_text("dynamic.library.detail-summary",&[("revision",format!("{}",item.revision)),("attachments",format!("{}",count)),("annotations",format!("{}",item.annotations.len()))])))
                .child(card().child(heading(crate::i18n::text("ui.main.history-and-recovery")))
                    
                    .child(div().flex().gap_2()
                        .child(div().flex_1().child(Input::new(&self.revision_input)))
                        .child(button("restore-revision", crate::i18n::action("restore-revision")).on_click(cx.listener(|this, _, _, cx| {
                            if !this.guard_switch(cx) { return; }
                            let raw = this.revision_input.read(cx).value().to_string();
                            let result = raw.trim().parse::<u64>().context("请输入修订号").and_then(|r| this.preview_revision_restore(r,cx));
                            if let Err(e)=result{this.report(Err(e),"");}
                            cx.notify();
                        })))))
                .children(self.render_revision_preview(cx))
                .child(button("review-delete-unit",crate::i18n::action("review-delete-unit")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.review_delete_unit(cx){this.report(Err(e),"");}cx.notify();})))
                .children(self.render_delete_review(cx))
                .child(div().flex().gap_2().flex_wrap()
                    .child(button("add-files", crate::i18n::action("add-files")).on_click(cx.listener(|this, _, window, cx| {
                        let request=file_picker::Request::files().title(crate::i18n::text("dialog.main.choose-attachments-to-save-with-this-literature-item"));
                        if let Err(e)=this.pick_paths(request,window,cx,|this,paths,_,cx|this.add_attachments(paths,cx)){this.report(Err(e),"");cx.notify();}
                    })))
                    .child(button("snapshot", crate::i18n::action("snapshot")).on_click(cx.listener(|this, _, window, cx| {
                        let request=file_picker::Request::folder().title(crate::i18n::text("dialog.main.choose-a-snapshot-directory-for-one-web-page-all-files-in-it-will"));
                        if let Err(e)=this.pick_path(request,window,cx,|this,path,_,cx|this.add_snapshot(path,cx)){this.report(Err(e),"");cx.notify();}
                    })))
                    .child(button("verify-unit", crate::i18n::action("verify-unit")).on_click(cx.listener(|this, _, _, cx| {
                        let result=this.selected_id().and_then(|id|this.start_job("校验文献全部历史与附件完整性",false,move|lib,_|{
                            lib.verify_unit(&id)?;
                            let mut out=jobs::Outcome::message("完整性校验通过");out.skip_refresh=true;Ok(out)
                        },cx));
                        if let Err(e)=result{this.report(Err(e),"");}
                        cx.notify();
                    })))
                    .child(button("source-coverage", crate::i18n::action("source-coverage")).on_click(cx.listener(|this, _, _, cx| {
                        if !this.guard_switch(cx){return;}
                        if let Err(e)=this.inspect_selected_coverage(cx){this.report(Err(e),"");}cx.notify();
                    })))
                    .child(button("export-lit", crate::i18n::action("export-lit")).on_click(cx.listener(|this, _, window, cx| {
                        if let Err(e)=this.open_export_panel(window,cx){this.report(Err(e),"");}cx.notify();
                    }))))
                .child(card()
                    .child(heading(crate::i18n::text("ui.main.original-materials")))
                    .children(item.attachments.iter().map(|a| {
                        let id = a.id.clone();
                        let annotate_id = id.clone();
                        let delta_id = id.clone();
                        let reader_id=id.clone();
                        let external_id=id.clone();
                        let name = a.file_name.clone();
                        let html = html_attachment::is_html(&a.media_type, &name);
                        let markdown = publication_ui::is_markdown(&a.media_type,&name);
                        let clickable = !html && !markdown && Self::safe_external_type(&name) && a.media_type != "application/pdf";
                        let mut row = div().flex().items_center().flex_wrap().gap_2().p_2()
                            .border_b_1().border_color(rgb(BORDER))
                            .child(div().flex_1().min_w_0().flex().flex_col()
                                .child(name)
                                .child(muted(crate::i18n::format_text("dynamic.library.size-type",&[("bytes",format!("{}",a.size)),("type",format!("{}",a.media_type))]))));
                        if !html && a.media_type=="application/pdf"{
                            row=row.child(button(SharedString::from(format!("native-read-{reader_id}")),crate::i18n::action("native-read")).on_click(cx.listener(move|this,_,_,cx|{
                                let res=this.open_pdf(reader_id.clone(),None,1,cx);if let Err(e)=res{this.report(Err(e),"");}cx.notify();
                            })))
                            .child(crate::design_system::action(SharedString::from(format!("external-pdf-{external_id}")),"popout",crate::i18n::action("pdf.external.open"),false).on_click(cx.listener(move|this,_,window,cx|{
                                let res=this.review_external_attachment(&external_id,window,cx);if let Err(e)=res{this.report(Err(e),"");}cx.notify();
                            })));
                        }
                        let epub = !html && (a.media_type=="application/epub+zip" || a.file_name.to_lowercase().ends_with(".epub"));
                        if epub || html || markdown{
                            let id=id.clone();let name=a.file_name.clone();
                            row=row.child(button(SharedString::from(format!("read-pub-{id}")),crate::i18n::action("read-pub")).on_click(cx.listener(move|this,_,_,cx|{
                                if let Err(e)=this.open_publication(id.clone(),name.clone(),epub,cx){this.report(Err(e),"");}cx.notify();
                            })));
                        }
                        if !html && (a.media_type.starts_with("video/") || a.media_type.starts_with("audio/") || [".mp4",".mkv",".webm",".mov",".mp3",".m4a",".flac",".wav",".ogg"].iter().any(|ext|a.file_name.to_lowercase().ends_with(ext))){
                            let id=id.clone();let name=a.file_name.clone();
                            row=row.child(button(SharedString::from(format!("media-{id}")),crate::i18n::action("media")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.open_media(id.clone(),name.clone(),cx){this.report(Err(e),"");}cx.notify();})));
                        }
                        if clickable {
                            row = row.child(button(SharedString::from(format!("view-{id}")), crate::i18n::action("view"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(e)=this.open_attachment(id.clone(),cx){this.report(Err(e),"");}
                                    cx.notify();
                                })));
                        }
                        row = row.child(button(SharedString::from(format!("annotate-{annotate_id}")), crate::i18n::action("annotate"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.annotation_input.read(cx).value().trim().is_empty() &&
                                    this.annotation_target.as_ref() != Some(&annotate_id) {
                                    this.report(Err(anyhow!("请先保存或清空批注草稿")), "");
                                } else {
                                    this.annotation_target = Some(annotate_id.clone());
                                }
                                cx.notify();
                            })));
                        if a.media_type == "application/pdf" {
                            row = row.child(button(SharedString::from(format!("modified-{delta_id}")), crate::i18n::action("modified"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let request=file_picker::Request::file().title(crate::i18n::text("dialog.main.choose-the-new-file-saved-by-the-external-pdf-reader")).filter("PDF",&["pdf"]);
                                    let delta_id=delta_id.clone();
                                    if let Err(e)=this.pick_path(request,window,cx,move|this,path,_,cx|this.register_delta(delta_id,path,cx)){this.report(Err(e),"");cx.notify();}
                                })));
                        }
                        row
                    })))
                .children(self.annotation_target.as_ref().map(|target| {
                    let label = item.attachments.iter().find(|a| &a.id == target)
                        .map(|a| a.file_name.as_str()).unwrap_or("附件");
                    card().child(heading(crate::i18n::text("ui.main.new-independent-annotation")))
                        .child(muted(crate::i18n::format_text("dynamic.library.attachment-location",&[("label",format!("{label}"))])))
                        .child(Input::new(&self.anchor_input))
                        .child(Input::new(&self.annotation_input))
                        .child(div().flex().gap_2()
                            .child(button("save-annotation", crate::i18n::action("save-annotation")).on_click(cx.listener(|this, _, window, cx| {
                                let text = this.annotation_input.read(cx).value().to_string();
                                let anchor = this.anchor_input.read(cx).value().to_string();
                                let result = this.add_annotation(&text, &anchor);
                                if result.is_ok() {
                                    this.annotation_input.update(cx, |s,cx| s.set_value("", window, cx));
                                    this.anchor_input.update(cx, |s,cx| s.set_value("", window, cx));
                                }
                                this.report(result, crate::i18n::text("status.annotation-saved-independently-original-unchanged"));
                                cx.notify();
                            })))
                            .child(button("clear-annotation", crate::i18n::action("clear-annotation")).on_click(cx.listener(|this, _, window, cx| {
                                this.annotation_input.update(cx, |s,cx| s.set_value("", window, cx));
                                this.anchor_input.update(cx, |s,cx| s.set_value("", window, cx));
                                this.annotation_target = None;
                                cx.notify();
                            }))))
                }))
                .child(card().child(heading(crate::i18n::text("ui.main.independent-annotations")))
                    .children(item.annotations.iter().map(|a| {
                        let backlink_target=litshop_core::NoteLinkTarget{unit_id:item.id.clone(),attachment_id:None,attachment_version:None,annotation_id:Some(a.id.clone()),block_id:None};
                        let backlink_id=a.id.clone();
                        let name = item.attachments.iter().find(|f| f.id == a.attachment_id).map(|f| f.file_name.as_str()).unwrap_or("未知附件");
                        let anchor = if let Some(p) = a.page { crate::i18n::format_text("dynamic.reader.page",&[("page",format!("{}",p.saturating_add(1)))]) }
                          else if let Some(t) = a.timestamp_ms { crate::i18n::format_text("dynamic.common.seconds",&[("seconds",format!("{}",t / 1000))]) } else { crate::i18n::text("dynamic-label.not-located").into() };
                        div().flex().flex_col().gap_1().p_2().border_b_1().border_color(rgb(BORDER))
                            .child(muted(format!("{name} · {anchor}")))
                            .child(a.text.clone())
                            .child(muted(a.comment.clone()))
                            .child(self.annotation_record_buttons(item,a,cx))
                            .child(button(SharedString::from(format!("annotation-backlinks-{backlink_id}")),crate::i18n::action("annotation-backlinks")).on_click(cx.listener(move|this,_,_,cx|{let r=this.open_note_backlinks(backlink_target.clone(),cx);this.report(r,crate::i18n::text("status.verifying"));cx.notify();})))
                    })))
                .child(card().child(heading(crate::i18n::text("ui.main.externally-modified-versions")))
                    .children(item.deltas.iter().map(|d|{
                        let (id,a)=(d.id.clone(),d.attachment_id.clone());let review_id=id.clone();
                        div().flex().flex_wrap().items_center().gap_2().child(div().flex_1().child(muted(crate::i18n::format_text("dynamic.library.file-size",&[("name",format!("{}",d.file_name)),("bytes",format!("{}",d.size))]))))
                            .children(Path::new(&d.file_name).extension().and_then(|x|x.to_str()).is_some_and(|x|x.eq_ignore_ascii_case("pdf")).then(||button(SharedString::from(format!("delta-review-{review_id}")),crate::i18n::action("delta-review")).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.preview_external_annotations(review_id.clone(),cx){this.report(Err(e),"");}cx.notify();}))))
                            .children(Path::new(&d.file_name).extension().and_then(|x|x.to_str()).is_some_and(|x|x.eq_ignore_ascii_case("pdf")).then(||button(SharedString::from(format!("delta-open-{id}")),crate::i18n::action("delta-open")).on_click(cx.listener(move|this,_,_,cx|{
                                if let Err(e)=this.open_pdf(a.clone(),Some(id.clone()),1,cx){this.report(Err(e),"");}cx.notify();
                            }))))
                    })))
                .children(self.render_annotation_review(cx))
                .children((self.external_session_issue.is_some()||self.external_sessions.iter().any(|s|Some(&s.unit_id)==self.selected.as_ref())).then(||self.external_session_card(cx)))
                .into_any_element()
        } else {
            div()
                .id("details-empty")
                .flex_1()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap_2()
                .child(heading(crate::i18n::text("ui.main.start-your-research")))
                .child(muted(
                    crate::i18n::text("ui.main.create-an-item-import-a-complete-lit-unit-or-initialize-by-converting-a-"),
                ))
                .into_any_element()
        };

        // One real note list renderer, reused in the reading split and the ordinary library.
        let render_notes = |cx:&mut Context<Self>| {
            let active = self.item.as_ref().filter(|item| !item.deleted && self.selected.as_deref() == Some(item.id.as_str()));
            let query = self.note_search_input.read(cx).value().to_string();
            let (matched, note_rows) = active.map(|item| {
                let (matched, notes) = desktop_ui::filtered_note_page(&item.notes, &query, self.note_list_limit, self.note_filter, self.note_reverse);
                (matched, notes.into_iter().map(|note| (item, note)).collect::<Vec<_>>())
            }).unwrap_or_default();
            let more = note_rows.len() < matched;
            let total = active.map_or(0, |item| item.notes.iter().filter(|n|n.reader_assistant.is_none()).count());
            div()
                .w(px(design_system::INSPECTOR_WIDTH))
                .flex_shrink_0()
                .h_full()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_l_1()
                .border_color(rgb(BORDER))
                .bg(rgb(0xffffff))
                .children(self.reader_inspector_scope().is_none().then(||self.desktop_inspector_tabs(cx)))
                .child(div().flex().items_center().justify_between()
                    .child(heading(crate::i18n::text("ui.main.research-notes")))
                    .child(div().flex().gap_1()
                        .child(design_system::action("rich-new","add",crate::i18n::action("rich-new"),false).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.open_rich_note(None,window,cx){this.report(Err(e),"");}cx.notify();})))
                        .child(design_system::action("quick-note-toggle","note",crate::i18n::action("quick-note-toggle"),false).on_click(cx.listener(|this,_,_,cx|{this.desktop.quick_note=!this.desktop.quick_note;cx.notify();})))
                        .children(self.selected.as_ref().map(|unit|{let target=litshop_core::NoteLinkTarget{unit_id:unit.clone(),attachment_id:None,attachment_version:None,annotation_id:None,block_id:None};
                            design_system::action("item-note-backlinks","backlink",crate::i18n::action("item-note-backlinks"),false).on_click(cx.listener(move|this,_,_,cx|{let r=this.open_note_backlinks(target.clone(),cx);this.report(r,crate::i18n::text("status.verifying"));cx.notify();}))
                        }))))
                .children(self.note_history_id.as_ref().map(|_| self.render_note_history(cx)))
                .children((self.desktop.quick_note||self.editing_note.is_some()).then(||div().flex().flex_col().gap_1()
                    .child(Input::new(&self.note_input).disabled(self.selected.is_none()||busy))
                    .child(div().flex().gap_1()
                        .child(design_system::action("save-note","check",if self.editing_note.is_some(){crate::i18n::action("save-note-save")}else{crate::i18n::action("save-note")},true).on_click(cx.listener(|this,_,window,cx|{
                            let text=this.note_input.read(cx).value().to_string();let r=this.add_note(&text);
                            if r.is_ok(){this.note_input.update(cx,|s,cx|s.set_value("",window,cx));this.desktop.quick_note=false;}
                            this.report(r,crate::i18n::text("status.note-saved"));cx.notify();
                        })))
                        .child(design_system::action("clear-note","close",crate::i18n::action("clear-note"),false).on_click(cx.listener(|this,_,window,cx|{this.note_input.update(cx,|s,cx|s.set_value("",window,cx));this.editing_note=None;this.desktop.quick_note=false;cx.notify();}))))))
                .children(self.desktop.show_diagnostics.then(||self.historical_note_lookup(cx)))
                .children(active.map(|_| div().flex().gap_1().items_center()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.note_search_input)))
                    .children((!query.is_empty()).then(|| design_system::action("note-list-clear","close",crate::i18n::action("note-list-clear"),false)
                        .on_click(cx.listener(|this,_,window,cx|{
                            this.note_search_input.update(cx,|s,cx|s.set_value("",window,cx));
                            this.note_list_limit = desktop_ui::NOTE_PAGE_SIZE;
                            cx.notify();
                        }))))
                    .child(muted(format!("{matched}/{total}")))))
                .children(active.filter(|item| !item.notes.is_empty()).map(|_| div().flex().gap_1().items_center()
                    .child(self.note_filter_menu(cx))
                    .child(design_system::action("note-order", "sort", crate::i18n::action(if self.note_reverse { "note-order-reverse" } else { "note-order-forward" }), false)
                        .on_click(cx.listener(|this,_,_,cx|{
                            this.note_reverse = !this.note_reverse;
                            this.note_list_limit = desktop_ui::NOTE_PAGE_SIZE;
                            cx.notify();
                        })))))
                .children((active.is_some() && matched == 0 && (!query.trim().is_empty() || self.note_filter != desktop_ui::NoteFilter::All)).then(||
                    muted(crate::i18n::text("note-list-empty"))))
                .child(
                    div()
                        .id("note-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(
                            note_rows.into_iter().map(|(item,note)| {
                                    let edit_unit = item.id.clone();
                                    let edit_revision = item.revision;
                                    let edit_sha = note.sha256.clone();
                                    let note_id = note.id.clone();
                                    let rich = note.document.is_some();
                                    let plain_copy = note.id.clone();
                                    let history_id = note.id.clone();
                                    let remove_id = note.id.clone();
                                    let history_unit = item.id.clone();
                                    let history_digest = note.sha256.clone();
                                    let copy_unit = item.id.clone();
                                    let copy_digest = note.sha256.clone();
                                    card()
                                        .mb_2()
                                        .children(self.desktop.show_diagnostics.then(||muted(crate::i18n::format_text("dynamic.library.note-id",&[("id",format!("{}",note.id))]))))
                                        .child({let(title,body)=desktop_ui::note_preview(&note.text);div().flex().flex_col().gap_1().child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_sm().child(title)).child(div().text_xs().text_color(rgb(MUTED)).child(body))})
                                        .children(self.render_evidence_receipt(item,note,cx))
                                        .child(div().flex().items_center().justify_end().gap_1().child(
                                            design_system::action(SharedString::from(format!("note-history-{history_id}")),"clock",crate::i18n::action("note-history"),false)
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Err(e) = this.verify_note_list_edit(&history_unit, edit_revision, &history_id, &history_digest)
                                                        .and_then(|_| this.load_note_history(history_id.clone(), cx))
                                                    {
                                                        this.report(Err(e), "");
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(self.note_remove_button(item.id.clone(), item.revision, remove_id, note.sha256.clone(),cx))
                                        .children((!rich).then(|| {
                                            button(
                                                SharedString::from(format!(
                                                    "plain-copy-rich-{plain_copy}"
                                                )),
                                                crate::i18n::action("plain-copy-rich"),
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    if !this.guard_switch(cx) { return; }
                                                    if let Err(e) = this.verify_note_list_edit(&copy_unit, edit_revision, &plain_copy, &copy_digest)
                                                        .and_then(|_| this.open_plain_as_rich(plain_copy.clone(), window, cx)) {
                                                        this.report(Err(e), "");
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                        }))
                                        .child(
                                            design_system::action(SharedString::from(format!("edit-note-{note_id}")),"note",crate::i18n::action("edit-note"),true)
                                            .on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    if !this.guard_switch(cx) { return; }
                                                    if let Err(e) = this.verify_note_list_edit(&edit_unit, edit_revision, &note_id, &edit_sha) {
                                                        this.report(Err(e), "");
                                                        cx.notify();
                                                        return;
                                                    }
                                                    if rich {
                                                        if let Err(e) = this.open_rich_note(
                                                            Some(note_id.clone()),
                                                            window,
                                                            cx,
                                                        ) {
                                                            this.report(Err(e), "");
                                                        }
                                                        cx.notify();
                                                        return;
                                                    }
                                                    if let Err(e) = this.start_plain_note_edit(&note_id, window, cx) {
                                                        this.report(Err(e), "");
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        ))
                                }),
                        )
                        .children(more.then(|| button("note-list-more",crate::i18n::action("note-list-more"))
                            .on_click(cx.listener(|this,_,_,cx|{
                                this.note_list_limit = this.note_list_limit.saturating_add(desktop_ui::NOTE_PAGE_SIZE);
                                cx.notify();
                            })))),
                )
        };
        let right = if self.trash.open || tombstone_selected {
            div()
                .w(px(320.))
                .flex_shrink_0()
                .h_full()
                .p_3()
                .bg(rgb(0xffffff))
                .border_l_1()
                .border_color(rgb(BORDER))
                .child(heading(crate::i18n::text("ui.main.read-only-revision-history")))
                .child(muted(
                    crate::i18n::text("ui.main.restore-to-edit"),
                ))
        } else if self.reader_inspector_scope().is_some() {
            self.render_split_reader_inspector(panes.right,render_notes,cx)
        } else if !self.comparison_open() && self.reader_assistant.history_visible && self.reader_assistant_current_source().is_some() {
            self.render_reader_assistant_history(panes.right,cx)
        } else if self.desktop.inspector != desktop_ui::Inspector::Notes {
            self.render_desktop_inspector(panes.right,cx)
        } else {
            render_notes(cx)
        };

        let scope_preparation=(!self.mcp_preparations.is_empty()).then(||{
            card().m_3().child(heading(crate::i18n::text("oauth.preparing")))
                .child(muted(crate::i18n::text("oauth.preparing-hint")))
                .children(self.mcp_preparations.iter().take(4).enumerate().map(|(i,r)|{
                    let id=r.preparation_id.clone();
                    // Keep cancellation target fixed while progress numbers change.
                    div().flex().items_center().gap_2()
                        .child(button(("cancel-mcp-prepare",i),crate::i18n::action("cancel-mcp-prepare")).on_click(cx.listener(move|this,_,_,cx|{
                            let result=this.mcp_control.as_ref().context("MCP 服务已关闭").and_then(|c|c.cancel_scope_preparation(&id));
                            if result.is_ok(){this.mcp_preparations.retain(|r|r.preparation_id!=id);}
                            this.report(result,crate::i18n::text("status.scope-preparation-denied-no-access-granted-other-registrations-and-grants-unchanged"));cx.notify();
                        })))
                        .child(div().flex_1().min_w_0().child(muted(format!("{} · {} {} / {} · {} {}s",display_untrusted(&r.client_name,96),crate::i18n::text("oauth.verified"),r.verified_candidates,r.total_candidates.map(|n|n.to_string()).unwrap_or_else(||crate::i18n::text("oauth.count-pending").into()),crate::i18n::text("oauth.remaining"),r.expires_in))))
                }))
        });
        let approval = self.approvals.front().map(|pending| {
            let request = &pending.request;
            let id_deny = request.request_id.clone();
            let id_allow = request.request_id.clone();
            let reviewed=approval_review_fields(request);
            let can_review=reviewed.is_ok();
            div()
                .m_3()
                .p_3()
                .rounded_lg()
                .bg(rgb(0xFFF6D9))
                .border_1()
                .border_color(rgb(0xDFB658))
                .flex()
                .flex_col()
                .gap_2()
                .child(heading(crate::i18n::text("oauth.heading")))
                .child(muted(crate::i18n::text("oauth.review-hint")))
                .child({
                    let pane=div().id("mcp-complete-review").max_h(px(240.)).overflow_y_scroll()
                        .flex().flex_col().gap_2().min_w_0();
                    match reviewed{
                        Ok(fields)=>pane.children(fields.into_iter().map(|(label,value)|{
                            div().flex().flex_col().min_w_0()
                                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(label))
                                .children(approval_chunks(&value).into_iter().map(|line|muted(line)))
                        })),
                        Err(e)=>pane.child(muted(format!("{}: {e}",crate::i18n::text("oauth.review-denied")))),
                    }
                })
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("mcp-deny", crate::i18n::action("mcp-deny")).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.decide_mcp(&id_deny, false);
                                cx.notify();
                            },
                        )))
                        .children(can_review.then(||button("mcp-approve", crate::i18n::action("mcp-approve")).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.decide_mcp(&id_allow, true);
                                cx.notify();
                            },
                        )))),
                )
        });
        let library_view = div()
            .id("workbench-keyboard-root")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let k = &event.keystroke;
                let command = k.modifiers.control || k.modifiers.platform;
                let reader_active = this.reader.is_some()
                    && !this.rich_visible
                    && this.note_source_view.is_none()
                    && this.note_backlink_view.is_none()
                    && !this.note_citation_picker
                    && this.publication.is_none()
                    && this.media.is_none();
                let result = if reader_active && command && k.modifiers.shift && k.key == "r" {
                    this.focus_reader_rect(window, cx)
                } else if reader_active
                    && command
                    && (k.modifiers.shift || k.modifiers.alt)
                    && matches!(k.key.as_str(), "left" | "right" | "up" | "down")
                {
                    let (dx, dy) = match k.key.as_str() {
                        "left" => (-0.01, 0.),
                        "right" => (0.01, 0.),
                        "up" => (0., -0.01),
                        _ => (0., 0.01),
                    };
                    this.adjust_reader_rect(dx, dy, k.modifiers.alt, window, cx)
                } else if this.rich_visible && this.note_backlink_view.is_none() && !this.note_citation_picker && command && k.key == "s" {
                    let advanced = this.rich_note.as_ref().is_some_and(|e| e.is_advanced());
                    this.save_rich_note(advanced, cx)
                } else if this.rich_visible && this.note_backlink_view.is_none() && !this.note_citation_picker && command && k.key == "enter" {
                    this.split_rich_paragraph(window, cx)
                } else if this.rich_visible && this.note_backlink_view.is_none() && !this.note_citation_picker && command && k.modifiers.alt && k.key == "z" {
                    this.undo_rich_draft(k.modifiers.shift, window, cx)
                } else if this.rich_visible && this.note_backlink_view.is_none() && !this.note_citation_picker && command && matches!(k.key.as_str(), "b" | "i" | "u")
                {
                    this.edit_rich_block(
                        match k.key.as_str() {
                            "b" => 1,
                            "i" => 2,
                            _ => 16,
                        },
                        window,
                        cx,
                    )
                } else if this.rich_visible && this.note_backlink_view.is_none() && !this.note_citation_picker && command && k.modifiers.shift && k.key == "x" {
                    this.edit_rich_block(15, window, cx)
                } else if command && k.key == "f" && this.job.is_none() {
                    use gpui::Focusable as _;
                    this.trash.close();
                    if this.desktop.operation.is_some(){return;}
                    this.desktop.details=false;
                    this.filter_input.read(cx).focus_handle(cx).focus(window);
                    Ok(())
                } else if command && k.key == "tab" && !this.trash.open {
                    this.cycle_reader_tab(k.modifiers.shift, cx)
                } else if k.modifiers.alt && k.key == "left" && !this.trash.open {
                    this.tab_history(true, cx)
                } else if k.modifiers.alt && k.key == "right" && !this.trash.open {
                    this.tab_history(false, cx)
                } else {
                    return;
                };
                if let Err(e) = result {
                    this.report(Err(e), "");
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .children((self.rich_note.is_some() && !self.rich_visible && !self.trash.open && !tombstone_selected).then(|| {
                button("restore-rich-draft", crate::i18n::action("restore-rich-draft")).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Err(e) = this.resume_rich_draft(cx) {
                            this.report(Err(e), "");
                        }
                        cx.notify();
                    },
                ))
            }))
            .children(scope_preparation)
            .children(approval)
            .children(self.render_mutation_approval(window,cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .min_w_0()
                    .child(self.library_split_capture(panes,split_total,rail_width,cx))
                    .children(left)
                    .child(div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col().overflow_hidden()
                        .children((!reading).then(||self.render_desktop_toolbar(false,panes,cx)))
                        .children(self.render_document_tabs(reading,cx))
                        .child(div().flex_1().min_h_0().min_w_0().flex().overflow_hidden().child(middle)))
                    .children(inspector_open.then_some(right.w(px(panes.right)).h_full().min_h_0().flex_shrink_0().overflow_hidden()))
                    .children(pane_visibility.rail.then(||self.desktop_inspector_rail(cx)))
                    .children(show_left.then(||self.library_split_handle(library_split::Edge::Left,panes,split_total,rail_width,cx)))
                    .children(inspector_open.then(||self.library_split_handle(library_split::Edge::Right,panes,split_total,rail_width,cx))),
            );
        self.workspace_shell(library_view, window,cx)
    }
}

fn main() -> ExitCode {
    #[cfg(windows)]
    if let Err(hr) = windows_identity::establish() {
        gpui::write_windows_startup_diagnostic("app-identity", &anyhow!("HRESULT 0x{:08X}", hr as u32));
    }
    if let Some(code)=file_picker::maybe_run_helper(){return code;}
    let argument = i18n::startup(env::args_os().skip(1));
    let (root_result, startup) = match argument {
        Some(path)
            if path.extension().and_then(|p| p.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("lit")) =>
        {
            (default_library_root(), Some(path))
        }
        Some(path) => (Ok(path), None),
        None => (default_library_root(), None),
    };
    if let Err(error)=&root_result {
        eprintln!("{error:#}");
        #[cfg(windows)]
        gpui::write_windows_startup_diagnostic("library-path", error);
    }
    let startup_failed = Arc::new(AtomicBool::new(false));
    let failed = startup_failed.clone();
    Application::new().with_assets(design_system::DesignAssets).run(move |cx: &mut App| {
        gpui_component::init(cx);
        native_theme::init(cx);
        gpui_component::set_locale(i18n::locale().component_tag());
        let result = match root_result {
            Ok(root) => profiles_ui::open_library_window(root, startup, cx),
            Err(error) => profiles_ui::open_library_recovery_window(
                crate::i18n::format_text("dynamic.library.default-path-error", &[("error", format!("{error:#}"))]), startup, cx),
        };
        if let Err(e) = result {
            eprintln!("Failed to open litshop: {e:#}");
            failed.store(true, Ordering::Relaxed);
            #[cfg(windows)]
            gpui::write_windows_startup_diagnostic("library-window", &e);
            MessageDialog::new()
                .set_title("Failed to launch")
                .set_level(MessageLevel::Error)
                .set_description(format!("{e:#}"))
                .show();
            cx.quit();
            return;
        }
        cx.activate(true);
    });
    if startup_failed.load(Ordering::Relaxed) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_navigation_defaults_to_library_and_native_review_is_visible() {
        assert_eq!(WorkbenchMode::default(), WorkbenchMode::Library);
        assert_eq!(WorkbenchMode::Chat.reviewed(false), WorkbenchMode::Chat);
        assert_eq!(WorkbenchMode::Library.reviewed(false), WorkbenchMode::Library);
        assert_eq!(WorkbenchMode::Chat.reviewed(true), WorkbenchMode::Library);
        assert_eq!(WorkbenchMode::Library.reviewed(true), WorkbenchMode::Library);
    }

    #[test]
    fn external_viewer_allows_only_media_extensions() {
        assert!(Workbench::safe_external_type("paper.PDF"));
        assert!(Workbench::safe_external_type("lecture.mp4"));
        for path in [
            "paper.pdf.exe",
            "launch.lnk",
            "payload.cmd",
            "page.html",
            "installation.msi",
            "script.js",
            "unrecognized",
        ] {
            assert!(
                !Workbench::safe_external_type(path),
                "{path} must not be launched"
            );
        }
    }

    #[test]
    fn exact_oauth_review_chunks_long_suffix_and_rejects_obscured_authority(){
        let key=format!("{}suffix-key", "k".repeat(800));
        let callback=format!("http://127.0.0.1:35881/{}exact-tail","x".repeat(1800));
        let mut r=litshop_mcp::ApprovalRequest{
            request_id:"request".into(),client_id:"client".into(),
            client_name:format!("{}name-tail","n".repeat(150)),
            redirect_uri:callback.clone(),scope:format!("collection:read:{}scope-tail","a".repeat(1200)),
            resource:"http://127.0.0.1:38445/mcp".into(),library_root:PathBuf::from("owned-library"),
            expires_in:180,collections:vec![key.clone()],collection_details:vec![litshop_mcp::CollectionScopeDetail{
                membership_key:key.clone(),native_id:None,display_path:Some(key.clone()),status:"legacy_literal".into()
            }],refresh_allowed:false,grant_expires_in:3600,approved_items:2,write_scopes:vec![],attachment_read_allowed:false,
        };
        let fields=approval_review_fields(&r).unwrap();
        for needle in [&callback,&r.client_name,&r.scope,&key]{
            assert!(fields.iter().any(|(_,v)|v==needle&&approval_chunks(v).concat()==*needle));
        }
        let other=callback.replace("exact-tail","other-tail");
        assert_ne!(approval_chunks(&callback),approval_chunks(&other));
        assert_eq!(approval_visible("first\n\u{202e}tail"),"first\\u{000A}\\u{202E}tail");
        assert_eq!(approval_visible("\\u{202E}"),"\\\\u{202E}");
        r.collection_details[0].membership_key="different-key".into();
        assert!(approval_review_fields(&r).is_err());
        r.collection_details[0].membership_key=key;
        r.redirect_uri="x".repeat(2049);
        assert!(approval_review_fields(&r).is_err());
    }

    #[test]
    fn untrusted_client_names_are_bounded_and_controls_replaced() {
        assert_eq!(display_untrusted("first\nsecond", 100), "first�second");
        assert_eq!(display_untrusted("正常\u{202e}name", 3), "正常�…");
        assert_eq!(display_untrusted("abcd", 2), "ab…");
    }
}
