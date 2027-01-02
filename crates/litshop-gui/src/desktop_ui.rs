//! Native desktop shell. UI owns only a disposable, revision-keyed display
//! cache; immutable manifests remain authoritative and all operations use
//! existing reviewed workflows. Table rows are virtualized.
use super::*;
use crate::{design_system as ds,operation_dialog::OperationKind};
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
};
use std::collections::BTreeMap;
#[path="library_section_layout.rs"]
pub(super) mod library_section_layout;
use library_section_layout as sections;
#[path="workbench_menu_owner.rs"]
pub(crate) mod menu_owner;
use menu_owner::DesktopMenuAction;

/// The visible pane is already measured by library_split. GPUI may measure
/// percentage-only children at min-content inside a nested scroll/flex
/// subtree; bind the actual cross-axis width for both layout and text shaping.
pub(super) fn measured_width<T:Styled>(element:T,width:f32)->T{
    let width=if width.is_finite(){width.max(0.)}else{0.};
    element.w(px(width)).min_w(px(width)).max_w(px(width))
}
pub(super) fn inner_width(width:f32,horizontal_inset:f32)->f32{
    (width-horizontal_inset).max(1.)
}
#[derive(Clone,Copy)]
pub(super) struct MeasuredInputRow{pub field:f32,pub control:f32,pub gap:f32}
pub(super) fn measured_input_row(width:f32,controls:usize)->MeasuredInputRow{
    let width=width.max(1.);
    if controls==0{return MeasuredInputRow{field:width,control:0.,gap:0.};}
    let n=controls as f32;
    let gap=4f32.min(((width-1.)/(n+1.)).max(0.));
    let reserve=(width*0.35).clamp(1.,48.);
    let control=((width-reserve-gap*n)/n).clamp(0.,ds::CONTROL_HEIGHT);
    let field=(width-(control+gap)*n).max(1.);
    MeasuredInputRow{field,control,gap}
}
#[cfg(test)]
mod measured_sidebar_width_tests{
    use super::*;
    #[test]
    fn input_controls_fit_measured_narrow_and_wide_sidebar(){
        for width in [1.,40.,80.,104.,128.,160.,200.,280.,480.]{
            for controls in 0..4{
                let row=measured_input_row(width,controls);
                assert!(row.field>=1.&&row.control>=0.&&row.control<=ds::CONTROL_HEIGHT&&row.gap<=4.);
                assert!((row.field+(row.control+row.gap)*controls as f32)<=width+0.001);
                if controls==0{assert_eq!(row.field,width);}
            }
        }
        assert_eq!(measured_input_row(272.,1).field,240.);
        assert_eq!(measured_input_row(151.,1).field,119.);
    }
}

struct SectionDrag{
    root:std::path::PathBuf,epoch:Arc<()>,compact:bool,open:[bool;3],
    layout:sections::Layout,edge:usize,initial_y:f32,top:f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Inspector {
    Info,
    Abstract,
    Attachments,
    Notes,
    Annotations,
    Tags,
    Related,
}
/// The confirmed right-hand rail shortcuts; both the library and reader
/// use the same order, icons and labels. The reader adds its existing activity
/// toggle, rather than replacing these seven destinations with two buttons.
pub(super) const INSPECTOR_RAIL_TOOLS:[(Inspector,&str,&str);7]=[
    (Inspector::Info,"info","text-information"),
    (Inspector::Abstract,"document","text.abstract"),
    (Inspector::Attachments,"attachment","text.attachments"),
    (Inspector::Notes,"note","text-notes"),
    (Inspector::Annotations,"highlight","text-annotations"),
    (Inspector::Tags,"bookmark","text.tags"),
    (Inspector::Related,"link","text-related"),
];
fn inspector_tool_visible(current:Inspector,visible:bool,history_active:bool,requested:Inspector)->bool{
    !visible||history_active||current!=requested
}
#[cfg(test)]
mod inspector_tool_tests{
    use super::*;
    #[test]
    fn same_active_tool_collapses_different_tool_replaces_and_hidden_reopens(){
        let tools=[Inspector::Info,Inspector::Abstract,Inspector::Attachments,Inspector::Notes,Inspector::Annotations,Inspector::Tags,Inspector::Related];
        for current in tools{
            for requested in tools{
                assert_eq!(inspector_tool_visible(current,true,false,requested),current!=requested);
                assert!(inspector_tool_visible(current,false,false,requested));
                assert!(inspector_tool_visible(current,true,true,requested));
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ServiceTab {
    General,
    Sync,
    Recovery,
    Security,
    Plugins,
    Citations,
    Capture,
    Agent,
    Translation,
}
impl ServiceTab {
    /// Sync and backup remain separate operational pages so recovery's
    /// exact owner-gate checks are unchanged. They share one settings group.
    pub(super) fn sync_backup(self) -> bool {
        matches!(self, Self::Sync | Self::Recovery)
    }
    pub(super) fn same_settings_section(self, other: Self) -> bool {
        self == other || (self.sync_backup() && other.sync_backup())
    }
}
pub(super) const SETTINGS_PAGES: &[(ServiceTab,&str)] = &[
    (ServiceTab::General,"settings-general"),
    (ServiceTab::Sync,"text.sync-and-backup"),
    (ServiceTab::Plugins,"text.plugins"),
    (ServiceTab::Citations,"text.citations"),
    (ServiceTab::Agent,"text.ai-assistant"),
    (ServiceTab::Translation,"reader.assistant.translate"),
];

/// Canonical typed menu catalog. Separators are presentation only.
fn native_menu_catalog(can_reopen:bool)->[(&'static str,Vec<(&'static str,Option<DesktopMenuAction>)>);5]{
    use DesktopMenuAction as A;
    let mut file=vec![("text.new-literature-item",Some(A::NewLiterature)),("text.import-literature-package",Some(A::ImportLiteraturePackage)),("text.import-from-zotero",Some(A::ImportZotero)),("text.export-literature-package",Some(A::ExportLiteraturePackage)),("",None),("open-library",Some(A::OpenLibraryFolder)),("",None),("reader.text.open",Some(A::OpenEditableText))];
    if can_reopen{file.push(("reopen-library",Some(A::ReopenLibrary)));}
    [
        ("text.file",file),
        ("text.edit",vec![("text.find",Some(A::Find)),("text.advanced-search",Some(A::AdvancedSearch)),("text.batch-edit",Some(A::BatchEdit)),("duplicate.finder",Some(A::DuplicateFinder))]),
        ("text.view",vec![("text.library",Some(A::ShowLibrary)),("",None),("text.toggle-inspector",Some(A::ToggleInspector)),("text.more-default-columns",Some(A::ToggleColumns)),("text.toggle-reader-navigation",Some(A::ToggleReaderNavigation))]),
        ("text.tools",vec![("text.library-configuration",Some(A::LibraryConfiguration)),("text.sync-and-backup",Some(A::SyncAndBackup)),("text.plugins",Some(A::Plugins)),("text.citations",Some(A::Citations)),("acquisition.open",Some(A::LiteratureSearch)),("",None),("workspace.research",Some(A::ShowResearch)),("agent.config",Some(A::AgentSettings)),("",None),("text.settings",Some(A::Settings))]),
        ("text.help",vec![("text.about-litshop",Some(A::About))]),
    ]
}
fn native_menu_sections(can_reopen:bool)->[(&'static str,Vec<(&'static str,Option<DesktopMenuAction>)>);5]{
    native_menu_catalog(can_reopen).map(|(label,entries)|(crate::i18n::text(label),entries.into_iter().map(|(key,action)|(if action.is_some(){crate::i18n::text(key)}else{""},action)).collect()))
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SortColumn {
    Title,
    Creator,
    Year,
    Publication,
    ItemType,
    Attachments,
}
#[derive(Clone, Default)]
struct CellData {
    creator: String,
    year: String,
    publication: String,
    attachment_count: usize,
    note_count: usize,
    kind: String,
}
impl CellData {
    fn from_desktop(m: &litshop_core::DesktopItemRow) -> Self {
        Self {
            creator: m.creators.iter().find(|s| !s.trim().is_empty()).cloned().unwrap_or_default(),
            year: m.year.map(|y| y.to_string()).unwrap_or_default(),
            publication: m.publication.clone().unwrap_or_default(),
            attachment_count: m.attachment_count,
            note_count: m.note_count,
            kind: m.item_type.clone().unwrap_or_default(),
        }
    }
    fn from_application(m:litshop_rpc::DesktopCellRow)->Result<(String,u64,Self)>{
        let identity=m.identity.context("Application desktop cell has no exact identity")?;
        Ok((identity.id,identity.revision,Self{
            creator:m.creator,year:m.year,publication:m.publication,attachment_count:m.attachments as usize,
            note_count:m.notes as usize,kind:m.item_type,
        }))
    }
    fn from(m: &UnitManifest) -> Self {
        Self {
            creator: m.metadata.creators.first().cloned().unwrap_or_default(),
            year: m
                .metadata
                .date
                .as_deref()
                .unwrap_or("")
                .chars()
                .take(4)
                .collect(),
            publication: m.metadata.publication.clone().unwrap_or_default(),
            attachment_count: m.attachments.len(),
            note_count: m.notes.len(),
            kind: m.metadata.item_type.clone().unwrap_or_default(),
        }
    }
}
// The row index disambiguates repeated full-text hits for the same unit.
// No manifest is retained here, only small immutable display identities.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct TreeKey {
    search: bool,
    row: usize,
    id: String,
    revision: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TreeKind { Attachment, Note }
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TreeChild {
    pub(super) kind: TreeKind,
    pub(super) id: String,
    pub(super) title: String,
    pub(super) icon: &'static str,
    pub(super) sha: String,
    pub(super) version: u64,
}
#[derive(Debug)]
struct TreeEntry {
    request: u64,
    children: Option<Vec<TreeChild>>, // None while loading
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum FlatRow {
    Parent(usize),
    Child(TreeKey, usize),
}
fn flatten_tree(order: impl IntoIterator<Item=(usize, Option<TreeKey>)>, entries: &BTreeMap<TreeKey, TreeEntry>) -> Vec<FlatRow> {
    let mut rows = Vec::new();
    for (ix,key) in order {
        rows.push(FlatRow::Parent(ix));
        if let Some(key) = key {
            if let Some(children) = entries.get(&key).and_then(|e|e.children.as_ref()) {
                rows.extend((0..children.len()).map(|i|FlatRow::Child(key.clone(),i)));
            }
        }
    }
    rows
}
pub(super) fn tree_children(m: &UnitManifest) -> Vec<TreeChild> {
    m.attachments.iter().map(|a| TreeChild {
        kind: TreeKind::Attachment, id: a.id.clone(), title: a.file_name.chars().take(500).collect(),
        icon: if crate::reader_view_memory::pdf_candidate(&a) { "pdf" }
            else if crate::html_attachment::is_html(&a.media_type, &a.file_name) || a.media_type == "application/epub+zip" { "document" }
            else { "attachment" },
        sha: a.sha256.clone(), version: a.version,
    }).chain(m.notes.iter().map(|n| TreeChild {
        kind: TreeKind::Note, id: n.id.clone(),
        title: n.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim_start_matches('#').trim().chars().take(90).collect(),
        icon: "note", sha: n.sha256.clone(), version: 0,
    })).collect()
}

/// Only the compact reading sidebar uses the neutral tree palette.
fn literature_row_colors(compact:bool,active:bool,alternate:bool)->(u32,u32,bool){
    if compact{
        (if active{ds::SELECTED}else{ds::SIDEBAR},if active{ds::SELECTED}else{ds::HOVER},false)
    }else{
        (if active{ds::ACCENT}else if alternate{0xF1F1F1}else{ds::SURFACE},
         if active{ds::ACCENT}else{ds::ACCENT_HOVER},active)
    }
}
#[cfg(test)]
mod literature_tree_tests {
    use super::*;
    #[test]
    fn compact_reader_tree_is_neutral_without_changing_central_table(){
        assert_eq!(literature_row_colors(true,true,false),(ds::SELECTED,ds::SELECTED,false));
        assert_eq!(literature_row_colors(true,false,true),(ds::SIDEBAR,ds::HOVER,false));
        assert_eq!(literature_row_colors(false,true,false),(ds::ACCENT,ds::ACCENT,true));
        assert_eq!(literature_row_colors(false,false,true),(0xF1F1F1,ds::ACCENT_HOVER,false));
    }

    #[test]
    fn literature_tree_real_unit_children_and_exact_flattening() -> Result<()> {
        let temp=tempfile::tempdir()?;
        let mut lib=Library::open(temp.path().join("library"))?;
        let id=lib.create("A")?;
        let empty=lib.create("B")?;
        for name in ["a.pdf","b.html","c.mp4"] {
            let path=temp.path().join(name);
            std::fs::write(&path,b"attachment fixture")?;
            lib.add_attachment(&id,&path)?;
        }
        lib.add_note(&id,"# Research note\nBody")?;
        let m=lib.load(&id)?;
        let children=tree_children(&m);
        assert_eq!(children.iter().map(|c|c.title.as_str()).collect::<Vec<_>>(),vec!["a.pdf","b.html","c.mp4","Research note"]);
        assert_eq!(children.iter().map(|c|c.kind).collect::<Vec<_>>(),vec![TreeKind::Attachment,TreeKind::Attachment,TreeKind::Attachment,TreeKind::Note]);
        assert_eq!(children[0].version,m.attachments[0].version);
        assert_eq!(children[0].sha,m.attachments[0].sha256);
        assert_eq!(children[3].id,m.notes[0].id);
        assert_eq!(children[3].sha,m.notes[0].sha256);
        assert!(tree_children(&lib.load(&empty)?).is_empty());
        let key=TreeKey{search:false,row:0,id:id.clone(),revision:m.revision};
        let order=[(1,None),(0,Some(key.clone()))];
        let mut entries=BTreeMap::new();
        assert_eq!(flatten_tree(order.clone(),&entries),vec![FlatRow::Parent(1),FlatRow::Parent(0)]);
        entries.insert(key.clone(),TreeEntry{request:1,children:None});
        assert_eq!(flatten_tree(order.clone(),&entries),vec![FlatRow::Parent(1),FlatRow::Parent(0)]);
        entries.get_mut(&key).unwrap().children=Some(children);
        let mut expected=vec![FlatRow::Parent(1),FlatRow::Parent(0)];
        expected.extend((0..4).map(|i|FlatRow::Child(key.clone(),i)));
        assert_eq!(flatten_tree(order.clone(),&entries),expected);
        let mut stale=key.clone();stale.revision+=1;
        assert_eq!(flatten_tree([(0,Some(stale))],&entries),vec![FlatRow::Parent(0)]);
        let mut hit=key.clone();hit.search=true;
        assert_eq!(flatten_tree([(0,Some(hit))],&entries),vec![FlatRow::Parent(0)]);
        entries.remove(&key);
        assert_eq!(flatten_tree(order,&entries),vec![FlatRow::Parent(1),FlatRow::Parent(0)]);
        Ok(())
    }
}

pub struct DesktopState {
    pub details: bool,
    pub(super) operation: Option<OperationKind>,
    pub(super) operation_serial: u64,
    pub(super) pending_operation: Option<OperationKind>,
    pub(super) close_operation_for_review: bool,
    pub(super) parent_search_inputs: Option<(Entity<InputState>,Entity<InputState>)>,
    pub new_open: bool,
    pub filter_open: bool,
    pub extra_columns: bool,
    pub show_diagnostics: bool,
    pub reader_sidebar: bool,
    pub inspector_visible: bool,
    pub(super) panel_widths: crate::library_split::Widths,
    pub(super) reader_library_width: f32,
    pub(super) split_drag: Option<crate::library_split_ui::SplitDrag>,
    library_sections:sections::SectionState,
    library_section_drag:Option<SectionDrag>,
    pub inspector: Inspector,
    pub quick_note: bool,
    pub(crate) evidence_receipt_open: Option<crate::evidence_receipt_model::ReceiptKey>,
    pub(crate) evidence_verification_epoch: u64,
    pub(crate) evidence_verification_pending: Option<crate::evidence_receipt_model::ReceiptKey>,
    pub(crate) evidence_verification: Option<(crate::evidence_receipt_model::ReceiptKey, Option<Vec<&'static str>>)>,
    pub rich_block_tools: bool,
    pub service_tab: ServiceTab,
    revisions: BTreeMap<String, u64>,
    cells: BTreeMap<String, (u64, Option<CellData>)>,
    epoch: u64,
    tree_entries: BTreeMap<TreeKey, TreeEntry>,
    tree_request: u64,
    pending: bool,
    read_bridge:Option<Arc<litshop_rpc::native_read::NativeDesktopReadBridge>>,
    read_failure_notified:bool,
    sort: SortColumn,
    desc: bool,
}
impl Default for DesktopState {
    fn default() -> Self {
        Self {
            details: false,
            operation: None,
            operation_serial: 0,
            pending_operation: None,
            close_operation_for_review: false,
            parent_search_inputs: None,
            new_open: false,
            filter_open: false,
            extra_columns: false,
            show_diagnostics: false,
            reader_sidebar: true,
            inspector_visible: true,
            panel_widths: crate::library_split::Widths {left:ds::LEFT_WIDTH, right:ds::INSPECTOR_WIDTH},
            reader_library_width: 280.,
            split_drag: None,
            library_sections:sections::SectionState::default(),
            library_section_drag:None,
            inspector: Inspector::Info,
            quick_note: false,
            evidence_receipt_open: None,
            evidence_verification_epoch: 0,
            evidence_verification_pending: None,
            evidence_verification: None,
            rich_block_tools: false,
            service_tab: ServiceTab::Sync,
            revisions: BTreeMap::new(),
            cells: BTreeMap::new(),
            epoch: 0,
            tree_entries: BTreeMap::new(),
            tree_request: 0,
            pending: false,
            read_bridge:None,read_failure_notified:false,
            sort: SortColumn::Title,
            desc: false,
        }
    }
}
impl DesktopState {
    pub fn native_sort(&self) -> litshop_core::DesktopSort {
        use litshop_core::{DesktopSort, DesktopSortDirection, DesktopSortField};
        DesktopSort {
            field: match self.sort {
                SortColumn::Title | SortColumn::Publication => DesktopSortField::Title,
                SortColumn::Creator => DesktopSortField::Creator,
                SortColumn::Year => DesktopSortField::Year,
                SortColumn::ItemType => DesktopSortField::ItemType,
                SortColumn::Attachments => DesktopSortField::AttachmentStatus,
            },
            direction: if self.desc { DesktopSortDirection::Descending } else { DesktopSortDirection::Ascending },
        }
    }
    pub fn normalize_native_sort(&mut self) {
        if self.sort == SortColumn::Publication {
            self.sort = SortColumn::Title;
            self.desc = false;
        }
    }
    pub(crate) fn invalidate_evidence_receipt(&mut self) {
        self.evidence_verification_epoch=self.evidence_verification_epoch.wrapping_add(1);
        self.evidence_verification=None;
        self.evidence_receipt_open=None;
        // Retain the running task marker until completion to bound disk reads.
    }
    pub fn replace_page(&mut self, items: &[litshop_core::DesktopItemRow]) {
        self.invalidate_evidence_receipt();
        self.epoch = self.epoch.wrapping_add(1);
        self.pending = false;
        self.revisions.clear();
        self.cells.clear();
        self.tree_entries.clear();
        self.extend_page(items);
    }
    pub fn extend_page(&mut self, items: &[litshop_core::DesktopItemRow]) {
        self.revisions.extend(items.iter().map(|i| (i.id.clone(), i.revision)));
        self.cells.extend(items.iter().map(|i| (i.id.clone(), (i.revision, Some(CellData::from_desktop(i))))));
    }
    fn cell(&self, id: &str, rev: u64) -> Option<&CellData> {
        self.cells
            .get(id)
            .filter(|(r, _)| *r == rev)
            .and_then(|(_, c)| c.as_ref())
    }
}

pub const NOTE_PAGE_SIZE: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoteFilter {
    #[default]
    All,
    Plain,
    Rich,
    Evidence,
}
impl NoteFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "note-filter-all",
            Self::Plain => "note-filter-plain",
            Self::Rich => "note-filter-rich",
            Self::Evidence => "note-filter-evidence",
        }
    }
    fn accepts(self, note: &litshop_core::Note) -> bool {
        match self {
            Self::All => true,
            Self::Plain => note.document.is_none(),
            Self::Rich => note.document.is_some(),
            Self::Evidence => note.evidence.is_some(),
        }
    }
}

impl Workbench {
    pub fn note_filter_menu(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let weak = cx.weak_entity();
        Button::new("note-filter-menu")
            .label(crate::i18n::compact(self.note_filter.label()))
            .tooltip(crate::i18n::text(self.note_filter.label()))
            .small().ghost()
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for mode in [NoteFilter::All, NoteFilter::Plain, NoteFilter::Rich, NoteFilter::Evidence] {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(crate::i18n::compact(mode.label())).on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.note_filter = mode;
                            this.note_list_limit = NOTE_PAGE_SIZE;
                            cx.notify();
                        });
                    }));
                }
                menu
            }).into_any_element()
    }
}

/// Full note text, rather than truncated preview; preserve manifest order.
pub fn filtered_note_page<'a>(notes: &'a [litshop_core::Note], query: &str, limit: usize, mode: NoteFilter, reverse: bool) -> (usize, Vec<&'a litshop_core::Note>) {
    let query = query.trim().to_lowercase();
    let mut count = 0;
    let mut page = Vec::new();
    for index in 0..notes.len() {
        let note = &notes[if reverse { notes.len() - 1 - index } else { index }];
        if note.reader_assistant.is_none() && mode.accepts(note) && (query.is_empty() || note.text.to_lowercase().contains(&query)) {
            count += 1;
            if page.len() < limit { page.push(note); }
        }
    }
    (count, page)
}

/// Reject stale rows even when the same note ID or revision is reused.
pub fn note_list_binding_matches(
    selected: Option<&str>, displayed: &UnitManifest, live: &UnitManifest,
    unit: &str, revision: u64, note_id: &str, digest: &str,
) -> bool {
    selected == Some(unit) && !displayed.deleted && displayed.id == unit
        && displayed.revision == revision && displayed == live
        && displayed.notes.iter().any(|note| note.id == note_id && note.sha256 == digest)
}

#[cfg(test)]
mod note_filter_tests {
    use super::*;

    fn note(id: usize, text: &str) -> litshop_core::Note {
        litshop_core::Note {
            id: id.to_string(), text: text.to_owned(), relative_path: String::new(),
            sha256: String::new(), size: text.len() as u64, document: None,
            resources: Vec::new(), evidence: None, reader_assistant:None,
        }
    }

    #[test]
    fn stale_note_rows_reject_other_unit_revision_hash_and_live_changes() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let mut lib = Library::open(temporary.path())?;
        let id = lib.create("Research")?;
        lib.add_note(&id, "first note")?;
        let shown = lib.load(&id)?;
        let n = &shown.notes[0];
        let check = |selected, live: &UnitManifest, revision, hash: &str| {
            note_list_binding_matches(selected, &shown, live, &id, revision, &n.id, hash)
        };
        assert!(check(Some(id.as_str()), &shown, shown.revision, &n.sha256));
        assert!(!check(Some("other"), &shown, shown.revision, &n.sha256));
        assert!(!check(Some(id.as_str()), &shown, shown.revision+1, &n.sha256));
        assert!(!check(Some(id.as_str()), &shown, shown.revision, "wrong digest"));
        lib.add_note(&id, "new live note")?;
        let live = lib.load(&id)?;
        assert!(!check(Some(id.as_str()), &live, shown.revision, &n.sha256));
        let mut changed = shown.clone();
        changed.notes[0].text = "same revision but different manifest".into();
        assert!(!check(Some(id.as_str()), &changed, shown.revision, &n.sha256));
        Ok(())
    }

    #[test]
    fn searches_entire_text_preserves_order_and_counts_all_pages() {
        let mut notes = vec![note(0, "unrelated")];
        for i in 1..=220 {
            notes.push(note(i, &(String::from("title\n") + &"other\n".repeat(10) + "实验 ÉVIDENCE")));
        }
        let (count, first) = filtered_note_page(&notes, "  évidence  ", NOTE_PAGE_SIZE, NoteFilter::All, false);
        assert_eq!(count, 220);
        assert_eq!(first.len(), 100);
        assert_eq!(first[0].id, "1");
        assert_eq!(first[99].id, "100");
        let (count, next) = filtered_note_page(&notes, "实验", 200, NoteFilter::All, false);
        assert_eq!(count, 220);
        assert_eq!(next[199].id, "200");
        assert_eq!(filtered_note_page(&notes, "missing", 100, NoteFilter::All, false).0, 0);
        assert_eq!(filtered_note_page(&notes, "  ", 100, NoteFilter::All, false).0, 221);
        assert_eq!(filtered_note_page(&notes, "实验", 0, NoteFilter::All, false).1.len(), 0);
        let (count, reverse) = filtered_note_page(&notes, "实验", 100, NoteFilter::Plain, true);
        assert_eq!(count, 220);
        assert_eq!(reverse.first().unwrap().id, "220");
        assert_eq!(reverse.last().unwrap().id, "121");
        assert_eq!(filtered_note_page(&notes, "实验", 100, NoteFilter::Rich, false).0, 0);
        assert_eq!(filtered_note_page(&notes, "实验", 100, NoteFilter::Evidence, false).0, 0);
        // Projection fixture deliberately exercises type dispatch independently
        // of receipt/document creation and validation in Core.
        notes[1].document = Some(litshop_core::StoredFile {
            relative_path: String::new(), sha256: String::new(), size: 0
        });
        notes[2].evidence = Some(litshop_core::EvidenceNoteReceipt {
            format_version: 2, reviewed_note_sha256: String::new(),
            uncertainty: "fixture".into(), sources: vec![]
        });
        let ids = |mode| filtered_note_page(&notes, "实验", 100, mode, false).1.into_iter().map(|n| n.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(NoteFilter::Rich), vec!["1"]);
        assert_eq!(ids(NoteFilter::Evidence), vec!["2"]);
        assert_eq!(filtered_note_page(&notes, "实验", 100, NoteFilter::Plain, false).0, 219);
    }
}

pub fn note_preview(markdown: &str) -> (String, String) {
    let mut lines = markdown.lines().filter(|line| !line.trim().is_empty());
    let title = lines
        .next()
        .unwrap_or("未命名笔记")
        .trim_start_matches('#')
        .trim()
        .chars()
        .take(90)
        .collect();
    let mut body = String::new();
    for line in lines.take(8) {
        let mut line = line.trim_start_matches(['#', '>', ' ']).to_string();
        // Only the human label belongs in a compact preview; the typed editor retains exact URI.
        while let Some(start) = line.find("](lit://") {
            let Some(relative_end) = line[start + 2..].find(')') else {
                line.truncate(start);
                break;
            };
            let end = start + 2 + relative_end;
            line.replace_range(start..=end, "");
            if let Some(l) = line[..start].rfind('[') {
                line.remove(l);
            }
        }
        if !body.is_empty() {
            body.push(' ')
        }
        body.push_str(&line);
    }
    (title, body.chars().take(190).collect())
}
fn localized_item_type(kind:&str)->String{
    crate::i18n::item_type_label(kind).map(str::to_owned).unwrap_or_else(||display_untrusted(kind,80))
}
fn cell_text(value: &str) -> String {
    if value.trim().is_empty() {
        "—".into()
    } else {
        display_untrusted(value, 300)
    }
}
// Use the measured pane width, not a fixed 94px label in a narrow pane.
// Keep wrapped text at its intrinsic height: flex-column shrinking previously
// compressed rows to 23px and allowed the next row to paint over the value.
fn metadata_label_width(pane_width:f32)->f32{
    (pane_width*0.28).clamp(44.,94.)
}
fn field(label: &'static str, value: impl Into<SharedString>, pane_width:f32) -> Div {
    let label_width=metadata_label_width(pane_width);
    div().w_full().min_w_0().flex().flex_shrink_0().items_start().gap_2().min_h(px(23.))
        .child(div().w(px(label_width)).flex_shrink_0().text_right().text_sm().text_color(rgb(ds::MUTED)).child(crate::i18n::metadata_label(label)))
        .child(div().flex_1().min_w_0().flex_shrink_0().text_sm().text_color(rgb(ds::INK)).child(value.into()))
}
fn small_badge(icon: &'static str, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(rgb(ds::MUTED))
        .child(ds::icon(icon, ds::MUTED, 13.))
        .child(text.into())
}

impl Workbench {
    /// Every inspector control uses the actual visible view, never a
    /// retained but hidden PDF. Only a genuine owner hide retires pending
    /// history work; the requested width/selection remain available to reopen.
    pub(super) fn set_inspector_visibility(&mut self,visible:bool){
        if visible&&self.reader_inspector_scope().is_some(){self.reader_inspector.ensure_section_open();}
        if !visible{self.reader_inspector.cancel_press();}
        if self.comparison_open(){
            self.desktop.inspector_visible=visible;return;
        }
        if self.pdf_reader_in_center(){
            let Some(r)=self.reader.as_mut()else{return;};
            if r.right_open!=visible{
                r.right_open=visible;r.fit_pending=r.auto_fit;
                self.reader_assistant.sidebar_visibility_changed(visible);
            }
            return;
        }
        if self.desktop.inspector_visible!=visible{
            self.desktop.inspector_visible=visible;
            self.reader_assistant.sidebar_visibility_changed(visible);
        }
    }
    pub(super) fn toggle_inspector_visibility(&mut self){
        let visible=if self.pdf_reader_in_center(){self.reader.as_ref().is_some_and(|r|r.right_open)}else{self.desktop.inspector_visible};
        self.set_inspector_visibility(!visible);
    }
    fn toggle_inspector_tool(&mut self,requested:Inspector){
        let history_active=!self.comparison_open()&&self.reader_assistant.history_visible&&self.reader_assistant_current_source().is_some();
        let next=inspector_tool_visible(self.desktop.inspector,self.library_pane_visibility().right,history_active,requested);
        self.desktop.inspector=requested;
        // An explicit ordinary-tool selection supersedes an outstanding
        // auto-open history witness. Comparison never mutates its retained reader.
        if !self.comparison_open()&&next{self.reader_assistant.hide_history();}
        self.set_inspector_visibility(next);
    }
    /// Native local picker projection only: bounded already-loaded rows and
    /// exact selected manifest; no full-library scan or provider query.
    pub(super) fn quick_literature_choices(&self,query:&str)->Vec<crate::quick_assistant_ui::QuickLiteratureChoice>{
        use crate::quick_assistant_ui::QuickLiteratureChoice;
        if self.library.is_none()||self.trash.open||self.profiles.superseded_target().is_some(){return vec![];}
        let needle=query.chars().take(128).collect::<String>().to_lowercase();
        let mut choices=Vec::new();let mut seen=BTreeSet::new();
        let mut push=|id:&str,revision:u64,title:&str|{
            if choices.len()<32&&revision>0&&!title.is_empty()&&title.to_lowercase().contains(&needle)&&seen.insert(id.to_owned()){
                choices.push(QuickLiteratureChoice{unit:id.to_owned(),revision,title:display_untrusted(title,220)});
            }
        };
        if let Some(item)=self.item.as_ref().filter(|m|!m.deleted&&self.selected.as_deref()==Some(m.id.as_str())){
            push(&item.id,item.revision,&item.title);
        }
        if let Some(hits)=self.search_hits.as_ref(){
            for hit in hits.iter().take(512){push(&hit.item_id,hit.revision,&hit.title);}
        }else{
            for (id,title) in self.rows.iter().take(512){if let Some(rev)=self.desktop.revisions.get(id){push(id,*rev,title);}}
        }
        choices
    }
    fn desktop_expected(&self) -> Vec<(String, u64)> {
        if let Some(hits) = &self.search_hits {
            let mut seen = BTreeSet::new();
            hits.iter()
                .filter(|h| seen.insert(h.item_id.clone()))
                .map(|h| (h.item_id.clone(), h.revision))
                .collect()
        } else {
            self.rows
                .iter()
                .filter_map(|(id, _)| Some((id.clone(), *self.desktop.revisions.get(id)?)))
                .collect()
        }
    }
    pub fn schedule_desktop_cells(&mut self, cx: &mut Context<Self>) {
        if self.desktop.pending || self.job.is_some() || self.library.is_none() {
            return;
        }
        let expected = self
            .desktop_expected()
            .into_iter()
            .filter(|(id, rev)| self.desktop.cells.get(id).is_none_or(|(r, _)| r != rev))
            .take(100)
            .collect::<Vec<_>>();
        if expected.is_empty() {
            return;
        }
        let root = self.root.clone();
        if self.desktop.read_bridge.as_ref().is_none_or(|port|port.root()!=root.as_path()){
            self.desktop.read_failure_notified=false;
            self.desktop.read_bridge=match litshop_rpc::native_read::NativeDesktopReadBridge::installed(root.clone()){
                Ok(bridge)=>Some(Arc::new(bridge)),
                Err(e)=>{
                    // No process or direct fallback on a launch error. Missing
                    // sibling/older protocol are handled explicitly by the
                    // background port; failure cannot silently widen scope.
                    for (id,rev) in expected{self.desktop.cells.insert(id,(rev,None));}
                    if !self.desktop.read_failure_notified{self.report(Err(e),"");self.desktop.read_failure_notified=true;}
                    cx.notify();return;
                }
            };
        }
        let bridge=self.desktop.read_bridge.as_ref().expect("read bridge installed").clone();
        let epoch = self.desktop.epoch;
        let input = expected.clone();
        let reviewed_root=root;
        self.desktop.pending = true;
        // Process startup, framed RPC, exact manifest projection and any
        // explicit legacy read path all run outside the GPUI render lane.
        let task = cx.background_executor().spawn(async move {
            let batch=bridge.read_cells(input)?;
            batch.rows.into_iter().map(CellData::from_application).collect::<Result<Vec<_>>>()
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.desktop.epoch != epoch || this.root!=reviewed_root {
                    return;
                }
                this.desktop.pending = false;
                match result {
                    Ok(rows) => {
                        for (id, rev, data) in rows {
                            this.desktop.cells.insert(id, (rev, Some(data)));
                        }
                    }
                    Err(e) => {
                        for (id, rev) in expected {
                            this.desktop.cells.insert(id, (rev, None));
                        }
                        // A concurrent stale revision already renders as
                        // unavailable. Report a transport/startup failure once
                        // rather than cluttering every virtual row.
                        if e.downcast_ref::<litshop_rpc::RpcError>().is_none()&&!this.desktop.read_failure_notified{
                            this.desktop.read_failure_notified=true;this.report(Err(e),"");
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn desktop_show_library(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "请先保存或关闭当前操作");
        let right=self.library_pane_visibility().right;
        self.trash.close();
        self.services.open = false;
        self.organization.management = false;
        self.close_active_view();
        self.close_note_backlinks();
        self.note_source_view = None;
        self.desktop.details = false;
        self.desktop.inspector_visible = right;
        self.desktop.inspector = Inspector::Info;
        Ok(())
    }
    pub(super) fn desktop_reset_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if self.queue_reference_all(window.window_handle(),cx)?{return Ok(());}
        // "全部" is explicit navigation to the complete library table, not a
        // hidden filter change behind a still-open reader or results panel.
        self.desktop_show_library(cx)?;
        for input in [
            &self.filter_input,
            &self.query_tags,
            &self.query_collections,
            &self.query_creators,
        ] {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.query_limit
            .update(cx, |s, cx| s.set_value("500", window, cx));
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_pending = false;
        self.search_hits = None;
        self.search_kinds.clear();
        self.search_literal_phrase = false;
        self.stable_org.active_collection = None;
        self.stable_org.active_unclassified=false;
        self.stable_org.active_saved = None;
        self.typed_query_baseline = None;
        self.tag_facets.clear();
        self.clear_library_reference_selection();
        self.refresh_rows()
    }

    pub(super) fn desktop_show_unclassified(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.desktop_show_library(cx)?;
        for input in [&self.filter_input,&self.query_tags,&self.query_collections,&self.query_creators]{
            input.update(cx,|s,cx|s.set_value("",window,cx));
        }
        self.query_limit.update(cx,|s,cx|s.set_value("500",window,cx));
        self.search_generation=self.search_generation.wrapping_add(1);
        self.search_pending=false;self.search_hits=None;self.search_kinds.clear();self.search_literal_phrase=false;
        self.stable_org.active_collection=None;self.stable_org.active_saved=None;
        self.stable_org.active_unclassified=true;self.typed_query_baseline=None;self.tag_facets.clear();
        self.clear_library_reference_selection();self.refresh_rows()
    }

    /// Single local typed handler for the original native desktop menu.
    /// Does not authorize edits, file selection, provider launch or operations
    /// by itself; the existing owner dialogs and data guards remain in charge.
    fn dispatch_desktop_menu_action(&mut self,action:DesktopMenuAction,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        use DesktopMenuAction as A;
        // Only explicit navigation/focus changes the main workspace.
        // Operation windows retain its content.
        if matches!(action,A::Find|A::ShowLibrary|A::ToggleInspector|A::ToggleColumns|A::ToggleReaderNavigation){
            self.show_workspace(crate::WorkbenchMode::Library,window,cx);
        }
        match action{
            A::NewLiterature=>self.open_operation(OperationKind::New,window,cx),
            A::ImportLiteraturePackage=>self.open_package_panel(package_ui::PackageMode::Import,window,cx),
            A::ExportLiteraturePackage=>self.open_export_panel(window,cx),
            A::ImportZotero=>self.open_package_panel(package_ui::PackageMode::Zotero,window,cx),
            A::LibraryConfiguration=>self.open_operation(OperationKind::Profiles,window,cx),
            A::Find=>{use gpui::Focusable as _;self.filter_input.read(cx).focus_handle(cx).focus(window);Ok(())},
            A::AdvancedSearch=>self.open_operation(OperationKind::Search,window,cx),
            A::BatchEdit=>self.open_operation(OperationKind::Batch,window,cx),
            A::Settings=>self.open_service_dialog(ServiceTab::General,window,cx),
            A::SyncAndBackup=>self.open_service_dialog(ServiceTab::Sync,window,cx),
            A::Plugins=>self.open_service_dialog(ServiceTab::Plugins,window,cx),
            A::Citations=>self.open_service_dialog(ServiceTab::Citations,window,cx),
            A::LiteratureSearch=>self.open_literature_search(window,cx),
            A::AgentSettings=>crate::agent_ui::open_agent_config_owned(self.root.clone(),window,cx),
            A::NewIndependentChat=>anyhow::bail!("Native sidebar owner required"),
            A::ShowLibrary=>self.desktop_show_library(cx),
            A::ToggleInspector=>{self.toggle_inspector_visibility();Ok(())},
            A::ToggleColumns=>{self.desktop.extra_columns=!self.desktop.extra_columns;Ok(())},
            A::ToggleReaderNavigation=>{self.toggle_reader_navigation(cx);Ok(())},
            A::ShowResearch=>{self.show_workspace(crate::WorkbenchMode::Chat,window,cx);Ok(())},
            A::OpenLibraryFolder=>{cx.open_with_system(&self.root);Ok(())},
            A::ReopenLibrary=>{if self.library.is_none()&&self.job.is_none(){self.begin_open(None,cx);}Ok(())},
            A::OpenEditableText=>self.pick_editable_text(window,cx),
            A::DuplicateFinder=>self.open_duplicate_finder(window,cx),
            A::About=>{MessageDialog::new().set_title("litshop").set_description("litshop").show();Ok(())},
        }
    }

    pub(super) fn desktop_app_menu(&self, cx: &mut Context<Self>) -> Div {
        // The shared workspace header owns height and separator; menus are
        // composited next to the brand slot above both Library and Chat.
        let mut bar=div().h_full().flex_shrink_0().min_w_0().flex().items_center().px_1();
        // Same native menu DOM, labels, input ownership and real handlers.
        for (i,(label,entries)) in native_menu_sections(self.library.is_none()&&self.job.is_none()).into_iter().enumerate(){
            let weak=cx.weak_entity();
            let root=self.root.clone();let epoch=self.library_open_epoch.clone();
            bar=bar.child(Button::new(("lit-app-menu",i)).label(label).ghost().small().dropdown_menu(move |menu,_,_|{
                let mut menu=menu;
                for (title,action) in entries.iter().copied(){
                    let Some(action)=action else{menu=menu.separator();continue;};
                    let weak=weak.clone();let root=root.clone();let epoch=epoch.clone();
                    menu=menu.item(PopupMenuItem::new(title).on_click(move|_,window,cx|{
                        let _=weak.update(cx,|this,cx|{
                            // A menu opened before a library owner change can
                            // never retarget this action to the new writer.
                            if this.root!=root||!Arc::ptr_eq(&this.library_open_epoch,&epoch)||this.profiles.superseded_target().is_some(){return;}
                            if let Err(e)=this.dispatch_desktop_menu_action(action,window,cx){this.report(Err(e),"");}
                            cx.notify();
                        });
                    }));
                }
                menu
            }));
        }
        bar
    }

    pub fn render_desktop_toolbar(&self, reading: bool, panes: crate::library_split::Widths, cx: &mut Context<Self>) -> Div {
        let pdf_center=self.pdf_reader_in_center();
        let new_weak = cx.weak_entity();
        let new_menu = Button::new("desktop-new-menu")
            .icon(Icon::empty().path("lit/icons/add.svg"))
            .tooltip(format!("{} · {} · {}",crate::i18n::text("text.new-literature-item"),crate::i18n::text("text.new-research-note"),crate::i18n::text("text.new-manage-collections")))
            .ghost()
            .small()
            .dropdown_menu(move |menu, _, _| {
                let a = new_weak.clone();
                let b = new_weak.clone();
                let c = new_weak.clone();
                menu.item(PopupMenuItem::new(crate::i18n::text("text.new-literature-item")).on_click(move |_, window, cx| {
                    let _ = a.update(cx, |this, cx| {
                        if let Err(e)=this.open_operation(OperationKind::New,window,cx){this.report(Err(e),"");}
                        cx.notify();
                    });
                }))
                .item(
                    PopupMenuItem::new(crate::i18n::text("text.new-research-note")).on_click(move |_, window, cx| {
                        let _ = b.update(cx, |this, cx| {
                            this.desktop.inspector = Inspector::Notes;
                            this.desktop.inspector_visible = true;
                            if let Err(e) = this.open_rich_note(None, window, cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::text("text.new-manage-collections")).on_click(move |_, window, cx| {
                        let _ = c.update(cx, |this, cx| {
                            if let Err(e)=this.open_operation(OperationKind::Organization,window,cx){this.report(Err(e),"");}
                            cx.notify();
                        });
                    }),
                )
            });
        let import_weak = cx.weak_entity();
        let import_menu = Button::new("desktop-import-menu")
            .icon(Icon::empty().path("lit/icons/import.svg"))
            .tooltip(format!("{} · {}",crate::i18n::text("text.import-lit-package"),crate::i18n::text("text.initialize-from-zotero")))
            .ghost()
            .small()
            .dropdown_menu(move |menu, _, _| {
                let a = import_weak.clone();
                let b = import_weak.clone();

                menu.item(
                    PopupMenuItem::new(crate::i18n::text("text.import-lit-package")).on_click(move |_, window, cx| {
                        let _ = a.update(cx, |this, cx| {
                            if let Err(e) =
                                this.open_package_panel(package_ui::PackageMode::Import, window, cx)
                            {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::text("text.initialize-from-zotero")).on_click(move |_, window, cx| {
                        let _ = b.update(cx, |this, cx| {
                            if let Err(e) = this.open_package_panel(package_ui::PackageMode::Zotero, window, cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        });
                    }),
                )
            });
        let export_weak = cx.weak_entity();
        let export_menu = Button::new("desktop-export-menu")
            .icon(Icon::empty().path("lit/icons/export.svg"))
            .tooltip(format!("{} · {}",crate::i18n::text("text.export-selected-lit-literature"),crate::i18n::text("text.citations-and-interchange")))
            .ghost()
            .small()
            .dropdown_menu(move |menu, _, _| {
                let a = export_weak.clone();
                let b = export_weak.clone();
                menu.item(
                    PopupMenuItem::new(crate::i18n::text("text.export-selected-lit-literature")).on_click(move |_, window, cx| {
                        let _ = a.update(cx, |this, cx| {
                            if let Err(e) = this.open_export_panel(window, cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::text("text.citations-and-interchange")).on_click(move |_, window, cx| {
                        let _ = b.update(cx, |this, cx| {
                            if let Err(e)=this.open_service_dialog(ServiceTab::Citations,window,cx){this.report(Err(e),"");}
                            cx.notify();
                        });
                    }),
                )
            });
        let weak = cx.weak_entity();
        let menu = Button::new("desktop-more-menu")
            .icon(Icon::empty().path("lit/icons/more.svg"))
            .tooltip(format!("{} · {} · {} · {} · {}",crate::i18n::text("text.library-configuration"),crate::i18n::text("open-library"),crate::i18n::text("text.full-text-index-and-diagnostics"),crate::i18n::text("text.batch-editing-and-classification"),crate::i18n::text("text.trash")))
            .ghost()
            .small()
            .dropdown_menu(move |menu, _, _| {
                let w1 = weak.clone();
                let w2 = weak.clone();
                let w4 = weak.clone();
                let w5 = weak.clone();
                let w6 = weak.clone();
                menu.item(PopupMenuItem::new(crate::i18n::text("text.library-configuration")).on_click(move |_, window, cx| {
                    let _ = w1.update(cx, |this, cx| {
                        if let Err(e)=this.open_operation(OperationKind::Profiles,window,cx){this.report(Err(e),"");}
                        cx.notify();
                    });
                }))
                .item(
                    PopupMenuItem::new(crate::i18n::text("open-library")).on_click(move |_, _, cx| {
                        let _ = w2.update(cx, |this, cx| {
                            cx.open_with_system(&this.root);
                        });
                    }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(crate::i18n::text("text.full-text-index-and-diagnostics")).on_click(move |_, window, cx| {
                        let _ = w4.update(cx, |this, cx| {
                            if let Err(e)=this.open_service_dialog(ServiceTab::Recovery,window,cx){this.report(Err(e),"");}
                            cx.notify();
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::text("text.batch-editing-and-classification")).on_click(move |_, window, cx| {
                        let _ = w5.update(cx, |this, cx| {
                            if let Err(e)=this.open_operation(OperationKind::Batch,window,cx){this.report(Err(e),"");}
                            cx.notify();
                        });
                    }),
                )
                .item(PopupMenuItem::new(crate::i18n::text("text.trash")).on_click(move |_, _, cx| {
                    let _ = w6.update(cx, |this, cx| {
                        if let Err(e) = this.open_trash(cx) {
                            this.report(Err(e), "");
                        }
                        cx.notify();
                    });
                }))
            });
        let bar = div().id("desktop-library-command-scroll").w_full().min_w_0().overflow_x_scroll().px_1()
            .h(px(ds::TOOLBAR_HEIGHT)).flex_shrink_0().bg(rgb(0xF7F7F7))
            .border_b_1().border_color(rgb(ds::LINE)).flex().items_center().gap_1()
            .child(new_menu)
            .child(import_menu)
            .children((!reading).then(||ds::action("literature-online-search","download",crate::i18n::action("acquisition.open"),false)
                .on_click(cx.listener(|this,_,window,cx|{
                    if let Err(error)=this.open_literature_search(window,cx){this.report(Err(error),"");}
                    cx.notify();
                }))))
            .child(export_menu)
            .child(ds::action("desktop-attach-bar","attachment",crate::i18n::action("desktop-attach-bar"),false).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.pick_paths(crate::file_picker::Request::files(),window,cx,|this,paths,_,cx|this.add_attachments(paths,cx)){this.report(Err(e),"");cx.notify();}})))
            .child(ds::action("desktop-note-bar","note",crate::i18n::action("desktop-note-bar"),false).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.open_rich_note(None,window,cx){this.report(Err(e),"");}cx.notify();})))
            .child(div().flex_1())
            .child(div().w(px(252.)).flex_shrink_0().child(Input::new(
                self.desktop.parent_search_inputs.as_ref().map(|(filter,_)|filter).unwrap_or(&self.filter_input)
            )))
            .child(
                ds::action("desktop-search", "search", crate::i18n::action("desktop-search"), false).on_click(cx.listener(
                    |this, _, _, cx| {
                        if !this.note_citation_picker {
                            if !this.guard_switch(cx) {
                                return;
                            }
                            this.close_active_view();
                        }
                        this.desktop.details = false;
                        if let Err(e) = this.run_search(cx) {
                            this.report(Err(e), "");
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                ds::action("desktop-filter", "filter", crate::i18n::action("desktop-filter"), false).on_click(cx.listener(
                    |this, _, window, cx| {
                        if let Err(e)=this.open_operation(OperationKind::Search,window,cx){this.report(Err(e),"");}
                        cx.notify();
                    },
                )),
            )
            // The active PDF has its own existing toolbar pair. Other
            // readers use these two generic controls, not a duplicate pair.
            .children((reading&&!pdf_center&&!self.editable_text.active()).then(|| {
                ds::action("desktop-reader-sidebar", "layout", crate::i18n::action("desktop-reader-sidebar"), false)
                    .bg(rgb(if panes.left>0.{ds::SELECTED}else{ds::APP_BG}))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_reader_navigation(cx)))
            }))
            .children((!pdf_center&&!self.editable_text.active()).then(||{
                ds::action("desktop-inspector", "info", crate::i18n::action("desktop-inspector"), false)
                    .bg(rgb(if panes.right>0.{ds::SELECTED}else{ds::APP_BG}))
                    .on_click(cx.listener(|this, _, _, cx| {this.toggle_inspector_visibility();cx.notify();}))
            }))
            .child(ds::action("desktop-services", "sync", crate::i18n::action("text.sync-and-backup"),false).on_click(cx.listener(|this,_,window,cx|{if let Err(e)=this.open_service_dialog(ServiceTab::Sync,window,cx){this.report(Err(e),"");}cx.notify();})))
            .child(menu);
        div().flex().flex_col().flex_shrink_0().child(bar)
    }

    /// Document tabs are part of the center viewport, never a fixed-width
    /// literature tab. Keep the existing animated tab contour and scroll.
    pub(super) fn render_document_tabs(&self,reading:bool,cx:&mut Context<Self>)->Option<Div>{
        let tabs=self.render_reader_tabs(cx);
        if !reading&&tabs.is_none(){return None;}
        Some(div().relative().h(px(36.)).flex_shrink_0().min_w_0().bg(rgb(ds::SIDEBAR)).flex().items_center().px_2().gap_1()
            .child(div().absolute().bottom_0().left_0().right_0().h(px(1.)).bg(rgb(ds::LINE)))
            .children((reading&&self.library_pane_visibility().left==crate::library_split::LeftPane::Hidden).then(||
                ds::action("reader-library-reopen","library",crate::i18n::action("reader.library.show"),false)
                    .on_click(cx.listener(|this,_,_,cx|this.toggle_library_pane(cx)))))
            .child(tabs.unwrap_or_else(||div().flex_1())))
    }

    /// The same live collection/facet tree and literature table are reused
    /// in a compact left reader column. PDF page navigation now belongs
    /// to its actual reader, independently of this literature column.
    pub(super) fn render_library_pane(&self,reading:bool,width:f32,cx:&mut Context<Self>)->Div{
        let root=div().w(px(width)).h_full().min_h_0().min_w_0().flex_shrink_0().overflow_hidden().flex().flex_col().bg(rgb(ds::SIDEBAR));
        root.child(self.render_library_sections(reading,width,cx))
    }

    pub fn desktop_new_panel(&self, cx: &mut Context<Self>) -> Div {
        div().size_full().min_h_0().min_w_0().flex().flex_col().bg(rgb(ds::SURFACE))
            .child(div().flex_1().min_h_0().flex().flex_col().gap_2().p_3()
                .child(muted(crate::i18n::text("field.title")))
                .child(Input::new(&self.title_input)))
            .child(div().w_full().flex_shrink_0().flex().items_center().justify_end()
                .gap_2().px_3().py_2().border_t_1().border_color(rgb(ds::LINE))
                .child(ds::dialog_button("desktop-new-close",crate::i18n::action("desktop-new-close"))
                    .on_click(cx.listener(|this,_,_,cx|{this.desktop.new_open=false;cx.notify();})))
                .child(ds::dialog_button("desktop-create",crate::i18n::action("desktop-create"))
                    .on_click(cx.listener(|this,_,window,cx|{
                        if !this.guard_switch(cx){return;}
                        let title=this.title_input.read(cx).value().to_string();
                        let r=this.create_item(&title);
                        if r.is_ok(){
                            this.title_input.update(cx,|s,cx|s.set_value("",window,cx));
                            this.desktop.new_open=false;this.desktop.details=false;
                        }
                        this.report(r,crate::i18n::text("status.literature-item-created"));cx.notify();
                    }))))
    }

    pub(super) fn desktop_batch_panel(&self,cx:&mut Context<Self>)->gpui::Stateful<Div> {
        // The parent is modal-disabled; selection must be usable here rather
        // than relying on clicks on checkboxes behind the dialog.
        let rows=if let Some(hits)=&self.search_hits{hits.iter().map(|h|(h.item_id.clone(),h.title.clone())).collect::<Vec<_>>()}else{self.rows.clone()};
        let count=rows.len();
        let selection=div().flex_1().min_h_0().min_w_0().border_1().border_color(rgb(ds::LINE))
            .child(gpui::uniform_list("operation-batch-list",count,cx.processor(move|this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
                range.filter_map(|i|rows.get(i).cloned().map(|(id,title)|{
                    let selected=this.batch_selected.contains(&id);
                    div().id(("operation-batch-row",i)).h(px(32.)).flex().items_center().gap_2().px_2()
                        .cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER)))
                        .child(ds::icon(if selected{"check"}else{"document"},if selected{ds::ACCENT}else{ds::MUTED},15.))
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(display_untrusted(&title,180)))
                        .on_click(cx.listener(move|this,_,_,cx|{if !this.batch_selected.insert(id.clone()){this.batch_selected.remove(&id);}this.batch_preview=None;cx.notify();}))
                })).collect::<Vec<_>>()
            })).size_full());
        div().id("operation-batch").flex_1().min_h_0().min_w_0().flex().flex_col().gap_2().p_3()
            .child(div().flex().gap_2()
                .child(ds::dialog_button("desktop-batch-loaded",crate::i18n::action("desktop-batch-loaded"))
                    .on_click(cx.listener(|this,_,_,cx|{
                        let ids=if let Some(h)=&this.search_hits{h.iter().map(|x|x.item_id.clone()).collect::<Vec<_>>()}else{this.rows.iter().map(|(id,_)|id.clone()).collect()};
                        this.batch_selected.extend(ids);this.batch_preview=None;cx.notify();
                    })))
                .child(ds::dialog_button("desktop-batch-clear",crate::i18n::action("desktop-batch-clear"))
                    .on_click(cx.listener(|this,_,_,cx|{this.batch_selected.clear();this.batch_preview=None;cx.notify();}))))
            .child(selection)
            .child(self.batch_controls(cx))
    }

    fn library_section_open(&self,compact:bool)->[bool;3]{
        self.desktop.library_sections.open(self.library_reference_root_open(),compact)
    }
    pub(super) fn toggle_library_section(&mut self,index:usize,cx:&mut Context<Self>){
        self.desktop.library_section_drag=None;
        match index{
            sections::TREE=>{self.toggle_library_reference_root(cx);return;},
            sections::TAGS=>self.desktop.library_sections.tags_open=!self.desktop.library_sections.tags_open,
            sections::ITEMS=>self.desktop.library_sections.items_open=!self.desktop.library_sections.items_open,
            _=>return,
        }
        cx.notify();
    }
    pub(super) fn cancel_library_section_drag(&mut self){self.desktop.library_section_drag=None;}
    fn library_section_interactive(&self,compact:bool)->bool{
        self.mode==WorkbenchMode::Library&&self.reader_in_center()==compact
            &&self.library_pane_visibility().left==crate::library_split::LeftPane::Collections
            &&self.desktop.split_drag.is_none()&&!self.notifications.open
            &&self.reader_cascade_menu.is_none()&&self.profiles.superseded_target().is_none()
    }
    fn library_section_motion(&mut self,y:f32,top:f32,height:f32,compact:bool)->bool{
        let Some(press)=self.desktop.library_section_drag.as_ref()else{return false};
        if press.root!=self.root||!Arc::ptr_eq(&press.epoch,&self.library_open_epoch)||press.compact!=compact
            ||press.open!=self.library_section_open(compact)||!self.library_section_interactive(compact)
            ||(press.top-top).abs()>1.||(press.layout.height-height).abs()>1.{
            self.cancel_library_section_drag();return false;
        }
        if let Some(weights)=press.layout.resized(press.edge,y-press.initial_y){
            self.desktop.library_sections.update(compact,weights);true
        }else{self.cancel_library_section_drag();false}
    }
    /// Exactly the same measured capture convention as the outer widths.
    /// The real laid-out stack, clip and current owner bind a physical press;
    /// no drag may originate under an open menu/dialog/assistant overlay.
    fn library_section_capture(&self,compact:bool,cx:&mut Context<Self>)->impl IntoElement{
        let weak=cx.weak_entity();let root=self.root.clone();let epoch=self.library_open_epoch.clone();
        let open=self.library_section_open(compact);let weights=self.desktop.library_sections.weights(compact);
        let pressed=self.desktop.library_section_drag.is_some();
        gpui::canvas(|_,_,_|(),move|bounds,(),window,_|{
            if pressed{window.set_window_cursor_style(gpui::CursorStyle::ResizeUpDown);}
            let rect=|b:gpui::Bounds<gpui::Pixels>|[f32::from(b.left()),f32::from(b.top()),f32::from(b.right()),f32::from(b.bottom())];
            let bounds=rect(bounds);let clip=rect(window.content_mask().bounds);
            let height=bounds[3]-bounds[1];let top=bounds[1];
            let layout=sections::Layout::new(compact,open,weights,height);
            let down=weak.clone();
            window.on_mouse_event(move|e:&gpui::MouseDownEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left{return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let edge=layout.hit(bounds,clip,point).filter(|_|layout.free>0.);
                if edge.is_none()&&!down.read_with(app,|this,_|this.desktop.library_section_drag.is_some()).unwrap_or(false){return;}
                let blocked=app.has_active_drag()||crate::owned_dialog::active(window,app)||!window.is_window_active();
                let _=down.update(app,|this,cx|{
                    let retired=this.desktop.library_section_drag.take().is_some();
                    let mut armed=false;
                    if let Some(edge)=edge{
                        if !blocked&&!this.quick_assistant_blocks_divider(point)&&this.library_section_interactive(compact)
                            &&this.root==root&&Arc::ptr_eq(&this.library_open_epoch,&epoch)
                            &&this.library_section_open(compact)==open&&this.desktop.library_sections.weights(compact)==weights{
                            this.desktop.library_section_drag=Some(SectionDrag{root:root.clone(),epoch:epoch.clone(),compact,open,layout,edge,initial_y:point[1],top});armed=true;
                        }
                    }
                    if armed{window.prevent_default();cx.stop_propagation();}
                    if armed||retired{cx.notify();}
                });
            });
            let motion=weak.clone();
            window.on_mouse_event(move|e:&gpui::MouseMoveEvent,phase,window,app|{
                if !phase.capture()||!motion.read_with(app,|this,_|this.desktop.library_section_drag.is_some()).unwrap_or(false){return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let blocked=app.has_active_drag()||crate::owned_dialog::active(window,app)||!window.is_window_active();
                let _=motion.update(app,|this,cx|{
                    if blocked||!e.dragging()||this.quick_assistant_blocks_divider(point){this.cancel_library_section_drag();}
                    else{this.library_section_motion(point[1],top,height,compact);}
                    cx.stop_propagation();cx.notify();
                });
            });
            window.on_mouse_event(move|e:&gpui::MouseUpEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left||!weak.read_with(app,|this,_|this.desktop.library_section_drag.is_some()).unwrap_or(false){return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let blocked=app.has_active_drag()||crate::owned_dialog::active(window,app)||!window.is_window_active();
                let _=weak.update(app,|this,cx|{
                    if !blocked&&!this.quick_assistant_blocks_divider(point){this.library_section_motion(point[1],top,height,compact);}
                    this.cancel_library_section_drag();cx.stop_propagation();cx.notify();
                });
            });
        }).absolute().top_0().left_0().size_full()
    }
    fn render_library_sections(&self,compact:bool,width:f32,cx:&mut Context<Self>)->gpui::Stateful<Div>{
        let open=self.library_section_open(compact);
        let layout=sections::Layout::new(compact,open,self.desktop.library_sections.weights(compact),0.);
        // Flex basis is the exact header plus minimum usable body; grow
        // weights divide only additional measured height. A very short window
        // scrolls this stack rather than overlapping headers or controls.
        let mut stack=measured_width(div().relative(),width).min_h(px(layout.minimum)).flex_1().flex_shrink_0()
            .flex().flex_col().child(self.library_section_capture(compact,cx));
        for i in 0..3{
            if !layout.present[i]{continue;}
            let content=match i{
                sections::TREE=>self.render_library_tree_section(compact,width,open[i],cx),
                sections::TAGS=>self.render_tag_facets(width,open[i],cx),
                sections::ITEMS=>div().min_w_0().h_full().flex().flex_col().overflow_hidden()
                     .child(div().h(px(sections::HEADER)).min_w_0().flex_shrink_0().flex().items_center().px_1()
                        .child(ds::section_title("library-section-items",crate::i18n::action("library.panel.items"),open[i],true)
                            .on_click(cx.listener(|this,_,_,cx|this.toggle_library_section(sections::ITEMS,cx)))))
                    .children(open[i].then(||div().flex_1().min_h_0().min_w_0().flex().overflow_hidden().child(self.render_desktop_table_mode(cx,true)))),
                _=>unreachable!(),
            };
            let mut panel=measured_width(div(),width).min_h(px(layout.basis(i))).flex_basis(px(layout.basis(i))).flex_shrink_0()
                .flex().flex_col().overflow_hidden().child(content);
            panel.style().flex_grow=Some(layout.grow(i));
            stack=stack.child(panel);
            if layout.handles[i].is_some(){
                let id=if i==sections::TREE{"library-section-divider-tree"}else{"library-section-divider-tags"};
                stack=stack.child(div().id(id).group(id)
                    .h(px(sections::HANDLE)).w_full().flex_shrink_0().flex().items_center().cursor(gpui::CursorStyle::ResizeUpDown)
                    .block_mouse_except_scroll()
                    .child(div().w_full().h(px(1.)).bg(rgb(ds::LINE)).group_hover(id,|s|s.bg(rgb(ds::MUTED)))));
            }
        }
        measured_width(div().id("library-section-scroll"),width).h_full().min_h_0().overflow_y_scroll().flex().flex_col().child(stack)
    }
    fn render_library_tree_section(&self,compact:bool,width:f32,open:bool,cx:&mut Context<Self>)->Div{
        let body_width=inner_width(width,8.);
        let search=measured_input_row(body_width,1);
        let root_scope=self.reference_collection_add_scope(None);
        let header_scope=root_scope.clone();let plus_scope=root_scope.clone();let header_owner=cx.weak_entity();
        let header=div().id("library-tree-root-context").h(px(sections::HEADER)).flex_shrink_0().min_w_0().flex().items_center().px_1()
            .child(ds::section_title("library-section-tree",crate::i18n::action("desktop-library"),open,false)
                .on_click(cx.listener(|this,_,_,cx|this.toggle_library_section(sections::TREE,cx))))
            .child(ds::action("desktop-collection-add-bar","add",crate::i18n::action("library.collection.add"),false)
                .on_click(cx.listener(move|this,_,window,cx|{
                    let r=plus_scope.clone().context(crate::i18n::text("library.collection.add-stale"))
                        .and_then(|scope|this.open_scoped_collection_add(scope,window,cx));
                    if let Err(e)=r{this.report(Err(e),"");}cx.notify();
                })))
            .children(compact.then(||ds::action("reader-library-fold","chevron-left",crate::i18n::action("reader.library.hide"),false)
                .on_click(cx.listener(|this,_,_,cx|{this.cancel_library_section_drag();this.toggle_library_pane(cx);}))))
            .context_menu(move|menu,_,_|{
                let weak=header_owner.clone();let scope=header_scope.clone();
                menu.item(PopupMenuItem::new(crate::i18n::text("library.collection.add")).on_click(move|_,window,cx|{
                    let _=weak.update(cx,|this,cx|{
                        let r=scope.clone().context(crate::i18n::text("library.collection.add-stale"))
                            .and_then(|scope|this.open_scoped_collection_add(scope,window,cx));
                        if let Err(e)=r{this.report(Err(e),"");}cx.notify();
                    });
                }))
            });
        let root_menu_owner=cx.weak_entity();
        measured_width(div(),width).flex_1().min_h_0().flex().flex_col().overflow_hidden().child(header)
            .children(open.then(||measured_width(div(),width).flex_1().min_h_0().flex().flex_col().px(px(4.)).overflow_hidden()
                .children(compact.then(||measured_width(div(),body_width).h(px(32.)).flex_shrink_0().flex().items_center().gap(px(search.gap))
                    .child(measured_width(div(),search.field).flex_shrink_0().child(measured_width(Input::new(&self.filter_input).appearance(true),search.field)))
                    .child(measured_width(ds::action("reader-library-search","search",crate::i18n::action("desktop-search"),false).px_0(),search.control).flex_shrink_0().overflow_hidden()
                        .on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.run_search(cx){this.report(Err(e),"");}cx.notify();})))))
                .child(
measured_width(div().id("desktop-collection-scroll"),body_width).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1()
                    // The root is the actual all-literature filter. Its
                    // collection descendants live INSIDE this tree, not
                    // in a separate "Collections" section.
                    .child(div().w_full().flex().flex_col().min_w_0().flex_shrink_0()
                        .child(ds::tree_row_shell(self.library_results.is_none()&&self.stable_org.active_collection.is_none()
                            &&!self.stable_org.active_unclassified&&self.stable_org.active_saved.is_none()&&self.search_hits.is_none()&&!self.trash.open&&!self.library_reference_leaf_selected()).id("library-root-all-context")
                            .child(ds::tree_row_body("desktop-all")
                                .child(div().w(px(ds::TREE_CARET_WIDTH)).flex_shrink_0())
                                .child(ds::icon("library",ds::MUTED,15.))
                                .child(div().flex_1().min_w_0().truncate().child(crate::i18n::compact("clear-search")))
                                .child(div().flex_shrink_0().text_xs().text_color(rgb(ds::MUTED)).child(self.rows_library_total.map(|n|n.to_string()).unwrap_or_default()))
                                .on_click(cx.listener(|this,_,window,cx|{
                                    if let Err(e)=this.desktop_reset_search(window,cx){this.report(Err(e),"");}cx.notify();
                                })))
                            .context_menu(move|menu,_,_|{
                                let weak=root_menu_owner.clone();let scope=root_scope.clone();
                                menu.item(PopupMenuItem::new(crate::i18n::text("library.collection.add")).on_click(move|_,window,cx|{
                                    let _=weak.update(cx,|this,cx|{
                                        let r=scope.clone().context(crate::i18n::text("library.collection.add-stale"))
                                            .and_then(|scope|this.open_scoped_collection_add(scope,window,cx));
                                        if let Err(e)=r{this.report(Err(e),"");}cx.notify();
                                    });
                                }))
                            }))
                        .when(self.library_reference_root_open(),|d|d.child(self.stable_collection_tree(width,cx))))
                    // The genuine published-research projection remains an
                    // independent top-level sibling, not a collection.
                    .child(ds::tree_row_shell(self.library_results.is_some())
                        .child(ds::tree_row_body("desktop-published-research-results")
                            .tooltip(|window,cx|gpui_component::tooltip::Tooltip::new(crate::i18n::action("result.title").full).build(window,cx))
                            .child(div().w(px(ds::TREE_CARET_WIDTH)).flex_shrink_0())
                            .child(ds::icon("research",ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().truncate().child(crate::i18n::text("result.title")))
                            .on_click(cx.listener(|this,_,window,cx|{
                                if let Err(e)=this.open_library_research_results(window,cx){this.report(Err(e),"");}cx.notify();
                            }))))
                    .child(div().w_full().min_w_0().flex_shrink_0().child(self.render_saved_search_sidebar(cx)))
                    .child(ds::action("desktop-trash","trash",crate::i18n::action("desktop-trash"),true).w_full().flex_shrink_0().justify_start().on_click(cx.listener(|this,_,_,cx|{let r=if this.trash.open{this.trash.close();Ok(())}else{this.open_trash(cx)};if let Err(e)=r{this.report(Err(e),"");}cx.notify();})))
                )))
    }

    fn desktop_row_order(&self) -> Vec<usize> {
        let n = self.search_hits.as_ref().map_or(self.rows.len(), Vec::len);
        let mut idx = (0..n).collect::<Vec<_>>();
        // Whole-library/active collection pages are already globally ordered
        // by the authoritative generation-bound desktop projection.
        if self.search_hits.is_none() { return idx; }
        let label = |i: usize| {
            let (id, title, rev) = if let Some(h) = &self.search_hits {
                let r = &h[i];
                (&r.item_id, &r.title, r.revision)
            } else {
                let (id, t) = &self.rows[i];
                (id, t, self.desktop.revisions.get(id).copied().unwrap_or(0))
            };
            let c = self.desktop.cell(id, rev);
            match self.desktop.sort {
                SortColumn::Title => title.to_lowercase(),
                SortColumn::Creator => c.map(|c| c.creator.to_lowercase()).unwrap_or_default(),
                SortColumn::Year => c.map(|c| c.year.clone()).unwrap_or_default(),
                SortColumn::Publication => {
                    c.map(|c| c.publication.to_lowercase()).unwrap_or_default()
                }
                SortColumn::ItemType => c.map(|c| c.kind.to_lowercase()).unwrap_or_default(),
                SortColumn::Attachments => format!("{:020}", c.map_or(0, |c| c.attachment_count)),
            }
        };
        idx.sort_by_cached_key(|i| label(*i));
        if self.desktop.desc {
            idx.reverse()
        };
        idx
    }

    fn desktop_sort_header(
        &self,
        c: SortColumn,
        label: &str,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sortable = c != SortColumn::Publication || self.search_hits.is_some();
        let active = self.desktop.sort == c && sortable;
        let full_label = crate::i18n::metadata_label(label);
        let mut el = div()
            .id(("desktop-sort", c as usize))
            .h(px(31.))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .when(sortable, |el| el.cursor_pointer().hover(|s| s.bg(rgb(ds::HOVER))))
            .text_xs()
            .text_color(rgb(ds::MUTED))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .children((c != SortColumn::Attachments).then(|| full_label))
            .children((c == SortColumn::Attachments).then(|| ds::icon("attachment",ds::MUTED,15.)))
            .tooltip(move |window,cx| gpui_component::tooltip::Tooltip::new(full_label).build(window,cx))
            .children(active.then(|| {
                ds::icon(
                    if self.desktop.desc {
                        "chevron-down"
                    } else {
                        "sort"
                    },
                    ds::ACCENT,
                    12.,
                )
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.search_hits.is_none() && c == SortColumn::Publication { return; }
                let old = (this.desktop.sort, this.desktop.desc);
                if this.desktop.sort == c {
                    this.desktop.desc = !this.desktop.desc;
                } else {
                    this.desktop.sort = c;
                    this.desktop.desc = false;
                }
                if this.search_hits.is_none() {
                    if let Err(e) = this.refresh_rows() {
                        this.desktop.sort = old.0;
                        this.desktop.desc = old.1;
                        this.report(Err(e), "");
                    }
                }
                cx.notify();
            }));
        el = if let Some(w) = width {
            el.w(px(w)).flex_shrink_0()
        } else {
            el.flex_1().min_w_0()
        };
        el
    }

    fn tree_key(&self, ix: usize) -> Option<TreeKey> {
        let (id, revision) = if let Some(hits) = &self.search_hits {
            let h = hits.get(ix)?;
            (h.item_id.clone(), h.revision)
        } else {
            let id = &self.rows.get(ix)?.0;
            (id.clone(), *self.desktop.revisions.get(id)?)
        };
        Some(TreeKey { search: self.search_hits.is_some(), row: ix, id, revision })
    }

    fn tree_toggle(&mut self, key: TreeKey, cx: &mut Context<Self>) {
        if self.desktop.tree_entries.remove(&key).is_some() {
            cx.notify();
            return;
        }
        if self.tree_key(key.row).as_ref() != Some(&key) || self.library.is_none() { return; }
        // Drop noncurrent bindings and bound the cache (and concurrent loads).
        let stale: Vec<_> = self.desktop.tree_entries.keys().filter(|k| self.tree_key(k.row).as_ref() != Some(k)).cloned().collect();
        for k in stale { self.desktop.tree_entries.remove(&k); }
        if self.desktop.tree_entries.len() >= 64 {
            if let Some(old) = self.desktop.tree_entries.iter().min_by_key(|(_, e)|e.request).map(|(k,_)|k.clone()) {
                self.desktop.tree_entries.remove(&old);
            }
        }
        self.desktop.tree_request = self.desktop.tree_request.wrapping_add(1);
        let request = self.desktop.tree_request;
        let epoch = self.desktop.epoch;
        self.desktop.tree_entries.insert(key.clone(), TreeEntry {request, children:None});
        let root = self.root.clone();
        let expected = key.clone();
        let task = cx.background_executor().spawn(async move {
            let reader = litshop_core::LibraryReader::open(root)?;
            let m = reader.load(&expected.id)?;
            anyhow::ensure!(!m.deleted && m.revision == expected.revision, "文献修订已变化");
            Ok::<_, anyhow::Error>(tree_children(&m))
        });
        cx.spawn(async move |weak,cx| {
            let result = task.await;
            let _ = weak.update(cx, |this,cx| {
                if this.desktop.epoch != epoch || this.tree_key(key.row).as_ref()!=Some(&key)
                    || this.desktop.tree_entries.get(&key).is_none_or(|entry|entry.request!=request) { return; }
                match result {
                    Ok(children) if !children.is_empty() => {
                        this.desktop.tree_entries.get_mut(&key).unwrap().children=Some(children);
                    }
                    Ok(_) => {this.desktop.tree_entries.remove(&key);}
                    Err(e) => {this.desktop.tree_entries.remove(&key);this.report(Err(e),"");}
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn render_tree_child(&self, key: &TreeKey, index: usize, compact:bool, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let child = self.desktop.tree_entries.get(key)?.children.as_ref()?.get(index)?.clone();
        let row_key = key.clone();
        let title = if child.title.is_empty() { crate::i18n::text("text-notes").to_owned() } else { display_untrusted(&child.title, 500) };
        let row_id = SharedString::from(format!("desktop-child-{}-{}-{}", key.row, key.id, child.id));
        let icon = child.icon;
        Some(div().id(row_id).w_full().h(px(ds::ROW_HEIGHT)).tab_index(0)
            .flex().items_center().pl(px(if compact{0.}else{46.})).pr_2().gap_2().rounded_sm().cursor_pointer()
            .bg(rgb(if compact{ds::SIDEBAR}else{ds::SURFACE})).hover(move|s|s.bg(rgb(if compact{ds::HOVER}else{ds::ACCENT_HOVER})))
            .focus(|s|s.bg(rgb(ds::SELECTED)))
            // Compact parent caret starts at 8px + 20px disclosure center.
            // Only actual attachment/note children returned by flatten_tree
            // have this guide; central table geometry is unchanged.
            .children(compact.then(||div().w(px(44.)).h_full().flex_shrink_0().pl(px(17.5))
                .child(div().w(px(1.)).h_full().bg(rgb(ds::LINE)).opacity(0.72))))
            .child(ds::icon(icon, ds::MUTED, 15.))
            .child(div().min_w_0().flex_1().truncate().text_sm().text_color(rgb(ds::INK)).child(title))
            .on_click(cx.listener(move|this,event:&gpui::ClickEvent,window,cx|{
                if this.tree_key(row_key.row).as_ref()!=Some(&row_key) {return;}
                if event.click_count()>1&&!matches!(event,gpui::ClickEvent::Keyboard(_)){return;}
                if !this.desktop.tree_entries.get(&row_key).and_then(|e|e.children.as_ref()).is_some_and(|children|children.contains(&child)){return;}
                let result=(||->Result<()>{
                    match child.kind{
                        TreeKind::Attachment=>this.open_table_attachment(row_key.id.clone(),row_key.revision,child.clone(),cx),
                        TreeKind::Note=>{
                            anyhow::ensure!(this.guard_switch(cx),"Finish current reader draft or job");
                            let m=this.lib()?.load(&row_key.id)?;
                            anyhow::ensure!(!m.deleted&&m.revision==row_key.revision,"Literature revision changed");
                            let n=m.notes.iter().find(|n|n.id==child.id&&n.sha256==child.sha).cloned().context("Literature note changed")?;
                            this.open_compact_note(m,n,window,cx)
                        }
                    }
                })();
                if let Err(e)=result {this.report(Err(e),"");}
                cx.notify();
            })).into_any_element())
    }

    pub fn render_desktop_table(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.render_desktop_table_mode(cx,false)
    }
    fn render_desktop_table_mode(&self,cx:&mut Context<Self>,compact:bool)->gpui::AnyElement{
        let order = flatten_tree(self.desktop_row_order().into_iter().map(|ix|(ix,self.tree_key(ix))),&self.desktop.tree_entries);
        let n = order.len();
        let set_name = self
            .stable_org
            .state
            .as_ref()
            .and_then(|o| {
                self.stable_org
                    .active_collection
                    .as_ref()
                    .and_then(|id| o.collections.iter().find(|c| &c.id == id))
            })
            .map(|c| c.name.clone())
            .unwrap_or_else(|| {
                if self.search_hits.is_some() {
                    crate::i18n::text("tag.filter.results").into()
                } else {
                    crate::i18n::text("tag.filter.library").into()
                }
            });
        let mut view = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(ds::SURFACE))
            .children((self.desktop.pending || !self.batch_selected.is_empty() || self.search_hits.is_some()).then(||div().h(px(26.)).px_2().flex().items_center().gap_2().text_xs()
                .child(set_name)
                .children(self.desktop.pending.then(||muted(crate::i18n::text("ui.desktop-ui.loading"))))
                .children((self.search_hits.is_some() && (self.desktop.sort!=SortColumn::Title || self.desktop.desc)).then(||muted(crate::i18n::text("ui.desktop-ui.current-result-order"))))
                .children((!self.batch_selected.is_empty()).then(||muted(crate::i18n::format_text("dynamic.library.selected",&[("count",format!("{}",self.batch_selected.len()))]))))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .flex_shrink_0()
                    .bg(rgb(ds::APP_BG))
                    .border_t_1()
                    .border_b_1()
                    .border_color(rgb(ds::LINE))
                    .child(self.desktop_sort_header(SortColumn::Title, "标题", None, cx))
                    .children((!compact).then(||self.desktop_sort_header(SortColumn::Creator, "作者", Some(170.), cx)))
                    .children((!compact&&self.desktop.extra_columns).then(||self.desktop_sort_header(SortColumn::Year, "年份", Some(62.), cx)))
                    .children((!compact&&self.desktop.extra_columns).then(||self.desktop_sort_header(SortColumn::Publication,"来源",Some(138.),cx)))
                    .children((!compact&&self.desktop.extra_columns).then(||self.desktop_sort_header(SortColumn::ItemType,"类型",Some(85.),cx)))
                    .child(self.desktop_sort_header(
                        SortColumn::Attachments,
                        "附件",
                        Some(if compact{40.}else{50.}),
                        cx,
                    )),
            );
        if n == 0 {
            view = view.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .items_center()
                    .gap_2()
                    .child(ds::icon("library", ds::MUTED, 46.))
                    .child(heading(if self.search_pending {
                        crate::i18n::text("tag.filter.searching")
                    } else {
                        crate::i18n::text("tag.filter.no-items")
                    }))
                    ,
            );
        } else {
            view = view.child(
                uniform_list(
                    "desktop-literature-table",
                    n,
                    cx.processor(
                        move |this: &mut Workbench, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|pos| {
                                    let ix = match order.get(pos)? {
                                        FlatRow::Parent(ix) => *ix,
                                        FlatRow::Child(key,index) => return this.render_tree_child(key,*index,compact,cx),
                                    };
                                    let (id, title, rev, hit) = if let Some(hits) =
                                        &this.search_hits
                                    {
                                        let h = hits.get(ix)?;
                                        (
                                            h.item_id.clone(),
                                            h.title.clone(),
                                            h.revision,
                                            Some(h.clone()),
                                        )
                                    } else {
                                        let (id, t) = this.rows.get(ix)?;
                                        (
                                            id.clone(),
                                            t.clone(),
                                            this.desktop.revisions.get(id).copied().unwrap_or(0),
                                            None,
                                        )
                                    };
                                    let data = this.desktop.cell(&id, rev).cloned().or_else(|| {
                                        this.item
                                            .as_ref()
                                            .filter(|m| m.id == id && m.revision == rev)
                                            .map(CellData::from)
                                    });
                                    let active = this.selected.as_ref() == Some(&id);
                                    let (row_fill,row_hover,inverse)=literature_row_colors(compact,active,pos%2!=0);
                                    let context_id = id.clone();
                                    let creator = data
                                        .as_ref()
                                        .map(|c| cell_text(&c.creator))
                                        .unwrap_or_else(|| "…".into());
                                    let year = data
                                        .as_ref()
                                        .map(|c| cell_text(&c.year))
                                        .unwrap_or_else(|| "…".into());
                                    let publication = data
                                        .as_ref()
                                        .map(|c| cell_text(&c.publication))
                                        .unwrap_or_else(|| "…".into());
                                    let count = data
                                        .as_ref()
                                        .map(|c| c.attachment_count.to_string())
                                        .unwrap_or_else(|| "…".into());
                                    // Metadata hits are already identified by the
                                    // literature title; never show raw metadata JSON.
                                    let details = hit.as_ref().filter(|h|h.kind!=litshop_core::SearchKind::Metadata).map(|h| {
                                        format!(
                                            "{} · {}",
                                            format!("{:?}", h.kind),
                                            display_untrusted(&h.snippet, 90)
                                        )
                                    });
                                    // A literature unit can contain PDF, HTML, video,
                                    // notes and annotations; not a single file/type icon.
                                    let icon = "lit-unit";
                                    let key = this.tree_key(ix);
                                    let row_binding=key.clone();
                                    let context_binding=key.clone();
                                    let expanded = key.as_ref().is_some_and(|k|this.desktop.tree_entries.contains_key(k));
                                    let has_children = key.is_some() && (data.as_ref().is_none_or(|c|c.attachment_count+c.note_count>0) || expanded);
                                    let chevron = if has_children {
                                        let key=key.unwrap();
                                        let tip=crate::i18n::action(if expanded {"literature-tree-collapse"} else {"literature-tree-expand"}).full;
                                        ds::tree_caret(("desktop-tree-toggle",ix),expanded,if inverse{0xffffff}else{ds::MUTED},tip)
                                            .on_click(cx.listener(move |this,_,_,cx| {cx.stop_propagation();this.tree_toggle(key.clone(),cx);})).into_any_element()
                                    } else {div().size(px(20.)).flex_shrink_0().into_any_element()};
                                    let title_cell = div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .pr_2()
                                        .overflow_hidden()
                                        .child(ds::icon(
                                            icon,
                                            if inverse { 0xFFFFFF } else if compact{ds::MUTED}else { ds::ACCENT },
                                            16.,
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_sm()
                                                        .text_color(rgb(if inverse {0xFFFFFF}else{ds::INK}))
                                                        .truncate()
                                                        .child(display_untrusted(&title, 500)),
                                                )
                                                .children(details.filter(|_|!compact).map(|x| {
                                                    div()
                                                        .min_w_0()
                                                        .max_w(px(180.))
                                                        .text_xs()
                                                        .text_color(rgb(if inverse{0xFFFFFF}else{ds::MUTED}))
                                                        .truncate()
                                                        .child(x)
                                                })),
                                        );
                                    let col = |value: String, w: f32| {
                                        div()
                                            .w(px(w))
                                            .flex_shrink_0()
                                            .px_2()
                                            .text_sm()
                                            .text_color(rgb(if inverse {0xFFFFFF}else{ds::INK}))
                                            .truncate()
                                            .child(value)
                                    };
                                    // The tree arrow and the row action must be sibling
                                    // hit targets. GPUI can generate ClickEvent separately
                                    // for nested elements from the same mouse press/release;
                                    // stopping one synthetic click does not cancel the other.
                                    // Keep one visual row and context menu on the outer shell,
                                    // but no row-wide click listener around the chevron.
                                    let row_body=div()
                                            .id(("desktop-row", ix))
                                            .flex_1().min_w_0().h_full().tab_index(0)
                                            .flex().items_center()
                                            .focus(move|s| {
                                                s.bg(rgb(if inverse {ds::ACCENT}else{ds::SELECTED}))
                                                    .border_color(rgb(if compact{ds::MUTED}else{ds::ACCENT}))
                                            })
                                            .child(title_cell)
                                            .children((!compact).then(||col(creator, 170.)))
                                            .children((!compact&&this.desktop.extra_columns).then(||col(year,62.)))
                                            .children((!compact&&this.desktop.extra_columns).then(||col(publication,138.)))
                                            .children((!compact&&this.desktop.extra_columns).then(||col(data.as_ref().map(|c| localized_item_type(&c.kind)).unwrap_or_else(|| "…".into()),85.)))
                                            .child(
                                                div()
                                                    .w(px(if compact{40.}else{50.}))
                                                    .flex_shrink_0()
                                                    .px_2()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_xs()
                                                    .text_color(rgb(ds::MUTED))
                                                    .text_color(rgb(if inverse {0xffffff}else{ds::MUTED}))
                                                    .children((count!="0").then(||ds::icon("attachment",if inverse{0xffffff}else{ds::MUTED},14.))),
                                            )
                                            .on_click(cx.listener(
                                                move |this, event: &gpui::ClickEvent, _, cx| {
                                                    if event.click_count()>1&&!matches!(event,gpui::ClickEvent::Keyboard(_)){return;}
                                                    let Some(key)=row_binding.as_ref()else{return;};
                                                    if this.tree_key(key.row).as_ref()!=Some(key){return;}
                                                    if let Err(e)=this.open_compact_parent(key,hit.as_ref(),cx){this.report(Err(e),"");}
                                                    cx.notify();
                                                },
                                            ));
                                    Some(div()
                                            .id(("desktop-row-shell", ix))
                                            .w_full().h(px(ds::ROW_HEIGHT))
                                            .flex().items_center()
                                            .rounded_sm().cursor_pointer()
                                            .bg(rgb(row_fill))
                                            .hover(move|s| s.bg(rgb(row_hover)))
                                            .child(div().flex_shrink_0().h_full().px_2().flex().items_center().child(chevron))
                                            .child(row_body)
                                            .context_menu({
                                                let weak=cx.weak_entity();
                                                move|menu,_,_|{
                                                    let w=weak.clone();
                                                    let binding=context_binding.clone();
                                                    let w2=weak.clone();let id2=context_id.clone();
                                                    let w3=weak.clone();let id3=context_id.clone();
                                                    menu.item(PopupMenuItem::new(crate::i18n::text("text.open-attachment")).on_click(move|_,_,cx|{let _=w.update(cx,|this,cx|{
                                                        if let Some(key)=binding.as_ref(){if let Err(e)=this.open_compact_parent(key,None,cx){this.report(Err(e),"");}}
                                                        cx.notify();
                                                    });}))
                                                    .item(PopupMenuItem::new(crate::i18n::text("text.edit-and-history")).on_click(move|_,_,cx|{let _=w2.update(cx,|this,cx|{
                                                        if this.selected.as_ref()!=Some(&id2){if !this.guard_switch(cx){return}if let Err(e)=this.select(id2.clone()){this.report(Err(e),"");return}}
                                                        if this.reader_in_center(){if !this.guard_switch(cx){return;}if let Err(e)=this.desktop_show_library(cx){this.report(Err(e),"");return;}}
                                                        this.desktop.details=true;this.desktop.inspector_visible=true;cx.notify();
                                                    });}))
                                                    .item(PopupMenuItem::new(crate::i18n::text("text.toggle-batch-selection")).on_click(move|_,_,cx|{let _=w3.update(cx,|this,cx|{if !this.batch_selected.insert(id3.clone()){this.batch_selected.remove(&id3);}this.batch_preview=None;cx.notify();});}))
                                                }
                                            }),
                                    ).map(|row|row.into_any_element())
                                })
                                .collect::<Vec<_>>()
                        },
                    ),
                )
                .w_full()
                .flex_1()
                .min_h_0(),
            );
        }
        view.children(
            (self.search_hits.is_none() && self.rows_next.is_some()).then(|| {
                div().flex().justify_center().p_2().child(
                    ds::action(
                        "desktop-load-more",
                        "chevron-down",
                        crate::i18n::action("desktop-load-more"),
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Err(e) = this.load_more_rows() {
                            this.report(Err(e), "");
                        }
                        cx.notify();
                    })),
                )
            }),
        )
        .into_any_element()
    }

    pub fn desktop_inspector_tabs(&self, _cx: &mut Context<Self>) -> Div {
        div().h(px(1.)).bg(rgb(ds::LINE))
    }
    pub fn desktop_inspector_rail(&self,cx:&mut Context<Self>)->Div {
        if self.reader_inspector_scope().is_some(){return self.reader_inspector_rail(cx);}
        div().w(px(crate::library_split::INSPECTOR_RAIL)).flex_shrink_0().h_full().bg(rgb(ds::SIDEBAR)).border_l_1().border_color(rgb(ds::LINE)).flex().flex_col().items_center().gap_1().py_1()
            .child(ds::action("inspector-visibility","layout",crate::i18n::action("inspector-visibility"),false).on_click(cx.listener(|this,_,_,cx|{this.toggle_inspector_visibility();cx.notify();})))
            .children(INSPECTOR_RAIL_TOOLS.into_iter().enumerate().map(|(i,(tab,icon,label))|{
                let label=crate::i18n::text(label);
                div().id(("desktop-inspector-rail",i)).tab_index(0).size(px(30.)).flex().items_center().justify_center().cursor_pointer().rounded_sm()
                    .bg(rgb(if self.desktop.inspector==tab&&self.library_pane_visibility().right
                        &&(self.comparison_open()||!self.reader_assistant.history_visible||self.reader_assistant_current_source().is_none()){ds::SELECTED}else{ds::SIDEBAR}))
                    .hover(|s|s.bg(rgb(ds::HOVER)))
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(label).build(window,cx))
                    .child(ds::icon(icon,ds::MUTED,18.))
                    .on_click(cx.listener(move|this,_,_,cx|{this.toggle_inspector_tool(tab);cx.notify();}))
            }))
    }

    /// Explicit opening from the compact library uses the same real reader
    /// path. Never change the current item on a browse/single click.
    fn open_compact_parent(&mut self,key:&TreeKey,hit:Option<&litshop_core::SearchHit>,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.tree_key(key.row).as_ref()==Some(key),"Literature row changed");
        if let Some(hit)=hit{
            anyhow::ensure!(self.guard_switch(cx),"Finish current reader draft or job");
            let m=self.lib()?.load(&key.id)?;
            anyhow::ensure!(!m.deleted&&m.revision==key.revision,"Literature revision changed");
            self.select_loaded(m)?;self.desktop.inspector_visible=true;
            self.navigate_hit(hit,cx);return Ok(());
        }
        self.open_table_unit(key.id.clone(),key.revision,cx)
    }
    pub(super) fn open_compact_attachment(&mut self,m:litshop_core::UnitManifest,a:litshop_core::Attachment,cx:&mut Context<Self>)->Result<()>{
        // An already registered comparison-compatible tab switches its
        // focused comparison pane through the existing verified loader.
        if self.comparison_open(){
            if let Some(location)=self.tabs.items.iter().find(|loc|loc.unit==m.id&&loc.attachment==a.id&&loc.version==a.version&&crate::reader_comparison::supports(loc)).cloned(){
                return self.replace_focused_comparison(location,cx);
            }
        }
        if self.visible_original_attachment(&m.id,&a){return Ok(());}
        self.select_loaded(m)?;
        self.desktop.inspector=Inspector::Attachments;
        // Preserve the independently collapsed inspector preference and
        // pin the selected PDF version through the existing verified loader.
        if crate::reader_view_memory::pdf_candidate(&a){
            self.desktop.inspector=Inspector::Annotations;
            self.open_pdf_checked(a.id,None,1,Some((a.version,Some(a.sha256))),cx)
        }else{self.desktop_open_attachment(a,cx)}
    }

    pub(super) fn open_compact_note(&mut self,m:litshop_core::UnitManifest,n:litshop_core::Note,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.select_loaded(m)?;self.desktop.inspector=Inspector::Notes;self.desktop.inspector_visible=true;
        if n.document.is_some(){self.open_rich_note(Some(n.id),window,cx)}else{
            self.desktop.details=false;self.start_plain_note_edit(&n.id,window,cx)
        }
    }

    fn visible_original_attachment(&self,unit:&str,a:&litshop_core::Attachment)->bool{
        if !self.reader_in_center()||!self.current_location().is_some_and(|loc|loc.unit==unit&&loc.attachment==a.id&&loc.version==a.version){return false;}
        self.reader.as_ref().is_some_and(|r|r.error.is_none()&&(r.loading||r.viewport_source.is_some())&&r.source.delta_id.is_none()&&r.source.sha256==a.sha256)
            ||self.publication.as_ref().is_some_and(|p|p.sha256==a.sha256)
            ||self.media.as_ref().and_then(|m|m.memory_location()).is_some_and(|(_,sha)|sha==a.sha256)
    }

    fn desktop_open_attachment(
        &mut self,
        a: litshop_core::Attachment,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.selected.as_deref().is_some_and(|u|self.visible_original_attachment(u,&a)){return Ok(());}
        if crate::html_attachment::is_html(&a.media_type, &a.file_name) || crate::publication_ui::is_markdown(&a.media_type,&a.file_name) {
            self.open_publication(a.id, a.file_name, false, cx)
        } else if crate::reader_view_memory::pdf_candidate(&a) {
            self.desktop.inspector = Inspector::Annotations;
            self.open_pdf_checked(a.id,None,1,Some((a.version,Some(a.sha256))),cx)
        } else if a.media_type == "application/epub+zip"
            || a.file_name.to_lowercase().ends_with(".epub")
        {
            self.open_publication(a.id, a.file_name, true, cx)
        } else if a.media_type.starts_with("audio/") || a.media_type.starts_with("video/") {
            self.open_media(a.id, a.file_name, cx)
        } else {
            self.open_attachment(a.id, cx)
        }
    }

    pub fn render_desktop_inspector(&self, width:f32, cx: &mut Context<Self>) -> Div {
        self.render_desktop_inspector_tab(self.desktop.inspector,width,cx)
    }
    pub(super) fn render_desktop_inspector_tab(&self, inspector:Inspector,width:f32,cx:&mut Context<Self>)->Div {
        let title_width=(width-25.).max(1.);let body_width=(width-1.).max(1.);
        let mut out=div().w(px(width)).min_w(px(width)).max_w(px(width)).flex_shrink_0().h_full().flex().flex_col().bg(rgb(ds::SIDEBAR)).border_l_1().border_color(rgb(ds::LINE));
        let Some(m)=&self.item else {
            return out.child(div().flex_1().flex().items_center().justify_center().text_sm().child(self.visible_unit_count_label()));
        };
        out=out.child(div().w(px(body_width)).min_w(px(body_width)).max_w(px(body_width)).flex_shrink_0().px_3().py_2().border_b_1().border_color(rgb(ds::LINE)).child(div().w(px(title_width)).min_w(px(title_width)).max_w(px(title_width)).flex_shrink_0().text_sm().child(display_untrusted(&m.title,220))));
        let mut body = div()
            .id("desktop-inspector-scroll")
            .w(px(body_width)).min_w(px(body_width)).max_w(px(body_width))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1().px_2().py_1();
        if inspector == Inspector::Annotations {
            body = body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(heading(crate::i18n::format_text("dynamic.library.annotations",&[("count",format!("{}",m.annotations.len()))])))
                        .child(
                            ds::action("desktop-annotation-details", "more", crate::i18n::action("desktop-annotation-details"), false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.desktop.details = true;
                                    this.close_active_view();
                                    cx.notify();
                                })),
                        ),
                )
                .children(m.annotations.iter().map(|a| {
                    let target = litshop_core::NoteLinkTarget {
                        unit_id: m.id.clone(),
                        attachment_id: None,
                        attachment_version: None,
                        annotation_id: Some(a.id.clone()),
                        block_id: None,
                    };
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(ds::APP_BG))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(small_badge(
                            "highlight",
                            a.page
                                .map(|p| crate::i18n::format_text("dynamic.reader.page",&[("page",format!("{}",p + 1))]))
                                .unwrap_or_else(|| "未定位".into()),
                        ))
                        .child(div().text_sm().child(display_untrusted(&a.text, 600)))
                        .child(muted(display_untrusted(&a.comment, 300)))
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(self.annotation_record_buttons(m, a, cx))
                                .child(
                                    ds::action(
                                        SharedString::from(format!(
                                            "desktop-backlink-ann-{}",
                                            a.id
                                        )),
                                        "backlink",
                                        crate::i18n::action("desktop-backlink-ann"),
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let r = this.open_note_backlinks(target.clone(), cx);
                                            this.report(r, crate::i18n::text("status.verifying"));
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                }));
        } else if inspector==Inspector::Attachments {
            body=body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(ds::section_label(crate::i18n::text("text.attachments")))
                        .child(
                            ds::action("desktop-add-attachment", "add", crate::i18n::action("desktop-add-attachment"), false)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let request=crate::file_picker::Request::files().title(crate::i18n::text("dialog.desktop-ui.add-attachments"));
                                    if let Err(e)=this.pick_paths(request,window,cx,|this,paths,_,cx|this.add_attachments(paths,cx)){this.report(Err(e),"");cx.notify();}
                                })),
                        ),
                )
                .children(m.attachments.iter().map(|a| {
                    let unit=m.id.clone();let revision=m.revision;
                    let child=TreeChild{kind:TreeKind::Attachment,id:a.id.clone(),title:a.file_name.clone(),icon:"attachment",sha:a.sha256.clone(),version:a.version};
                    let id=a.id.clone();
                    div().flex().items_center().gap_1().rounded_md().bg(rgb(ds::SURFACE))
                    .child(div()
                        .flex_1().min_w_0()
                        .id(SharedString::from(format!("desktop-attach-{}", a.id)))
                        .tab_index(0)
                        .p_2()
                        .rounded_md()
                        .bg(rgb(ds::SURFACE))
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(ds::ACCENT_HOVER)))
                        .child(ds::icon(
                            if crate::reader_view_memory::pdf_candidate(&a) {
                                "pdf"
                            } else {
                                "attachment"
                            },
                            ds::ACCENT,
                            19.,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_sm()
                                .child(display_untrusted(&a.file_name, 180))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(ds::MUTED))
                                        .child(format!("{:.1} KiB", a.size as f64 / 1024.)),
                                ),
                        )
                        .child(ds::icon("chevron-right", ds::MUTED, 14.))
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                            if event.click_count()>1&&!matches!(event,gpui::ClickEvent::Keyboard(_)){return;}
                            if let Err(e) = this.open_table_attachment(unit.clone(),revision,child.clone(),cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        })))
                    .children((crate::reader_view_memory::pdf_candidate(&a)).then(||ds::action(SharedString::from(format!("desktop-attach-external-{}",a.id)),"popout",crate::i18n::action("pdf.external.open"),false)
                        .on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.review_external_attachment(&id,window,cx){this.report(Err(e),"");}cx.notify();}))))
                }))
;
        } else if inspector==Inspector::Abstract {
            body=body.child(ds::section_label(crate::i18n::text("text.abstract")))
                .child(div().px_1().text_sm().child(display_untrusted(m.metadata.abstract_text.as_deref().unwrap_or(""),12000)))
                .child(ds::action("edit-abstract","info",crate::i18n::action("edit-abstract"),false).on_click(cx.listener(|this,_,_,cx|{this.desktop.details=true;this.close_active_view();cx.notify();})));
        } else if inspector==Inspector::Tags {
            body=body.child(ds::section_label(crate::i18n::text("text.tags")))
                .children(m.metadata.tags.iter().map(|t|div().px_1().py_1().text_sm().child(display_untrusted(t,80))))
                .child(ds::action("edit-tags","add",crate::i18n::action("edit-tags"),false).on_click(cx.listener(|this,_,_,cx|{this.desktop.details=true;this.close_active_view();cx.notify();})));
        } else if inspector==Inspector::Related {
            body=body.child(self.related_card(m,cx));
        } else if self.metadata_editor_is_open_for(&m.id) {
            // Inline field editor stays in the information pane; empty fields
            // become editable only after explicit selection from Add.
            body = body.child(self.metadata_card(m, cx));
        } else {
            let values = litshop_citations::bibliographic_field_values(m);
            let mut rows: Vec<(&'static str, String)> = Vec::new();
            if let Some(kind) = m.metadata.item_type.as_deref().filter(|s| !s.trim().is_empty()) {
                rows.push(("类型", localized_item_type(kind)));
            }
            rows.push(("标题", display_untrusted(&m.title, 600)));
            rows.extend(m.metadata.creators.iter().filter(|a| !a.trim().is_empty()).map(|a| ("作者", display_untrusted(a, 300))));
            for (label, value) in [
                ("出版物", m.metadata.publication.as_deref()),
                ("日期", m.metadata.date.as_deref()),
                ("DOI", m.metadata.doi.as_deref()),
                ("网址", m.metadata.url.as_deref()),
            ] {
                if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
                    rows.push((label, display_untrusted(value, 600)));
                }
            }
            rows.extend(crate::workbench_ui::BIB_FIELDS.into_iter().filter_map(|(key, label)| {
                values.get(&key).filter(|value| !value.trim().is_empty()).map(|value| (label, display_untrusted(value, 600)))
            }));
            body = body.child(div().flex().items_center().justify_between()
                .child(ds::section_label(crate::i18n::text("text.information")))
                .child(div().flex().items_center().gap_1()
                    .child(self.metadata_add_dropdown(m, cx))
                    .child(ds::action("desktop-details", "info", crate::i18n::action("desktop-details"), false).on_click(cx.listener(|this, _, window, cx| {
                        if let Err(e) = this.open_metadata_editor(window, cx) { this.report(Err(e), ""); }
                        cx.notify();
                    })))))
                .children(rows.into_iter().filter(|(_, value)| !value.trim().is_empty()).map(|(label, value)| field(label, value, body_width-16.)))
                .child(ds::divider())
                .child(div().flex().gap_1().child(ds::action("desktop-more-record","clock",crate::i18n::action("desktop-more-record"),false).on_click(cx.listener(|this,_,_,cx|{this.desktop.details=true;this.close_active_view();cx.notify();})))
                    .child(ds::action("desktop-backlinks","backlink",crate::i18n::action("desktop-backlinks"),false).on_click(cx.listener(|this,_,_,cx|{if let Some(unit)=this.selected.clone(){let r=this.open_note_backlinks(litshop_core::NoteLinkTarget{unit_id:unit,attachment_id:None,attachment_version:None,annotation_id:None,block_id:None},cx);this.report(r,"");}cx.notify();}))))
                .children(self.desktop.show_diagnostics.then(||field("文献 UUID",m.id.clone(),body_width-16.)));
        }
        out = out.child(body);
        out
    }
}


#[cfg(test)]
mod native_menu_workflow_tests{
    use super::*;
    #[test]
    fn metadata_labels_leave_room_for_wrapped_values(){
        for width in [120.,160.,184.,220.,320.,480.]{
            let label=metadata_label_width(width);
            assert!(label<=94.&&width-label-8.>=68.);
        }
    }
    #[test]
    fn file_tools_and_settings_have_one_intended_entry_for_each_workflow(){
        for reopen in [false,true]{
            let sections=native_menu_sections(reopen);
            let file=sections[0].1.iter().filter_map(|(_,action)|action.map(|a|a as u8)).collect::<Vec<_>>();
            let tools=sections[3].1.iter().filter_map(|(_,action)|action.map(|a|a as u8)).collect::<Vec<_>>();
            assert_eq!(file,if reopen{vec![0,1,3,2,20,28,27]}else{vec![0,1,3,2,20,28]});
            for op in [4,13,15,17,18,22,19,8]{assert_eq!(tools.iter().filter(|n|**n==op).count(),1);}
            assert!(!tools.contains(&14)&&!tools.contains(&23));
            assert!(!sections[2].1.iter().any(|(_,action)|action.is_some_and(|a|a as u8==26)));
            assert!(!sections.iter().any(|(_,entries)|entries.iter().any(|(_,action)|action.is_some_and(|a|a as u8==23))));
        }
        assert!(ServiceTab::Sync.same_settings_section(ServiceTab::Recovery));
        assert!(!ServiceTab::Sync.same_settings_section(ServiceTab::Capture));
        assert_eq!(SETTINGS_PAGES.iter().filter(|(page,_)|page.sync_backup()).count(),1);
        assert!(!SETTINGS_PAGES.iter().any(|(page,_)|*page==ServiceTab::Capture));
    }
}
