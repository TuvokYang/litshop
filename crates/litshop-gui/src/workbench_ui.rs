use super::*;
use gpui::AnyElement;
use gpui_component::{button::{Button, ButtonVariants}, menu::{DropdownMenu, PopupMenuItem}, Sizable};
use litshop_citations::BibliographicField;
use litshop_core::{FacetKind, MetadataPatch, SearchHit, SearchKind, SearchQuery};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) struct SearchSourceView {
    pub name: String,
    pub locator: String,
    pub text: String,
}
fn anchor_u64(anchor: &serde_json::Value, name: &str) -> Result<u64> {
    anchor
        .get(name)
        .and_then(|v| v.as_u64())
        .with_context(|| crate::i18n::format_text("dynamic.index.locator-missing",&[("name",format!("{name}"))]))
}
fn anchor_string(anchor: &serde_json::Value, name: &str) -> Result<String> {
    anchor
        .get(name)
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .with_context(|| crate::i18n::format_text("dynamic.index.locator-missing",&[("name",format!("{name}"))]))
}
fn anchor_optional_string(anchor: &serde_json::Value, name: &str) -> Result<Option<String>> {
    match anchor.get(name) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => Ok(Some(
            v.as_str()
                .with_context(|| crate::i18n::format_text("dynamic.index.locator-invalid",&[("name",format!("{name}"))]))?
                .to_owned(),
        )),
    }
}
fn read_subtitle_search_source(
    path: &Path,
    anchor: &serde_json::Value,
    name: String,
    media_type: &str,
    version: u64,
) -> Result<SearchSourceView> {
    use litshop_pdf::publication::{CaptionFormat, MAX_CAPTION_SOURCE_BYTES, extract_caption_index};
    let suffix = name.to_ascii_lowercase();
    let format = if media_type.eq_ignore_ascii_case("text/vtt") || suffix.ends_with(".vtt") {
        CaptionFormat::WebVtt
    } else if media_type.eq_ignore_ascii_case("application/x-subrip") || suffix.ends_with(".srt") {
        CaptionFormat::Srt
    } else {
        return Err(anyhow!("索引来源不是受支持的独立 VTT/SRT 字幕附件"));
    };
    let cue = u32::try_from(anchor_u64(anchor, "cue")?)?;
    let id = anchor_optional_string(anchor, "cue_id")?;
    let from = anchor_u64(anchor, "start_ms")?;
    let to = anchor_u64(anchor, "end_ms")?;
    let extracted = extract_caption_index(
        path,
        format,
        Some(cue),
        1024 * 1024,
        MAX_CAPTION_SOURCE_BYTES,
        1,
    )?;
    let found = extracted
        .cues
        .into_iter()
        .next()
        .context("字幕定位原文无法验证；请重建索引")?;
    anyhow::ensure!(
        found.cue == cue && found.id == id && found.start_ms == from && found.end_ms == to,
        "字幕索引时间、序号或 ID 与原件不匹配"
    );
    Ok(SearchSourceView {
        name,
        locator: format!(
            "已核验独立字幕 v{version} · 第 {cue} 段 · {from}–{to} 毫秒；没有推断关联音视频或转录完整性。"
        ),
        text: found.text,
    })
}
/// Keep long resumed segments out of native text layout. The original segment
/// range is still checked; display an exact UTF-8 window around the actual hit.
pub(super) fn bounded_text_view(
    text: &str,
    match_offset: Option<usize>,
) -> Result<(usize, usize, String)> {
    const FULL_LIMIT: usize = 16 * 1024;
    if let Some(offset) = match_offset {
        anyhow::ensure!(
            offset <= text.len() && text.is_char_boundary(offset),
            "索引命中字节偏移与 UTF-8 原文不一致"
        );
    }
    if text.len() <= FULL_LIMIT {
        return Ok((0, text.len(), text.to_owned()));
    }
    let offset = match_offset.unwrap_or(0);
    let mut from = offset.saturating_sub(256);
    let mut to = offset.saturating_add(4096).min(text.len());
    while from > 0 && !text.is_char_boundary(from) {
        from -= 1;
    }
    while to < text.len() && !text.is_char_boundary(to) {
        to += 1;
    }
    Ok((from, to, text[from..to].to_owned()))
}
fn coverage_label(state: litshop_core::SourceCoverageState) -> &'static str {
    use litshop_core::SourceCoverageState::*;
    match state {
        Complete => "范围完整",
        Partial => "部分索引",
        Unsupported => "解析不支持",
        SourceCorrupt => "原件损坏/校验失败",
        ExtractionPending => "等待提取",
        MetadataOnly => "仅元数据",
    }
}
pub(super) fn split_list(text: &str) -> Vec<String> {
    text.split([';', '；', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn input_value(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_owned()
}
fn optional(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// Only typed citation fields are editable here. Opaque imported data and
/// internal receipts never appear in the public metadata projection or this editor.
pub(super) const BIB_FIELDS: [(BibliographicField, &str); 14] = [
    (BibliographicField::Volume, "卷"),
    (BibliographicField::Issue, "期"),
    (BibliographicField::Page, "页码"),
    (BibliographicField::Edition, "版次"),
    (BibliographicField::Publisher, "出版社"),
    (BibliographicField::PublisherPlace, "出版地"),
    (BibliographicField::Isbn, "ISBN"),
    (BibliographicField::Issn, "ISSN"),
    (BibliographicField::Language, "语言"),
    (BibliographicField::Pmid, "PMID"),
    (BibliographicField::Arxiv, "arXiv"),
    (BibliographicField::ShortTitle, "简称"),
    (BibliographicField::JournalAbbreviation, "期刊缩写"),
    (BibliographicField::CitationKey, "引用键"),
];
/// Stable editor field identity, independent of localized display names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum MetadataField {
    Primary(&'static str),
    Citation(BibliographicField),
}
const PRIMARY_FIELDS: [(&str, &str); 10] = [
    ("title", "标题"), ("creators", "作者"), ("date", "日期"),
    ("doi", "DOI"), ("publication", "出版物"), ("item_type", "类型"),
    ("url", "网址"), ("tags", "标签"), ("collections", "旧分类"),
    ("abstract", "摘要"),
];
impl MetadataField {
    fn all() -> Vec<(Self, &'static str)> {
        PRIMARY_FIELDS.into_iter().map(|(key, label)| (Self::Primary(key), label))
            .chain(BIB_FIELDS.into_iter().map(|(field, label)| (Self::Citation(field), label)))
            .collect()
    }
    fn populated(self, item: &UnitManifest, bibliographic: &BTreeMap<BibliographicField, String>) -> bool {
        let m = &item.metadata;
        let has = |v: Option<&str>| v.is_some_and(|s| !s.trim().is_empty());
        match self {
            Self::Primary("title") => true,
            Self::Primary("creators") => m.creators.iter().any(|s| !s.trim().is_empty()),
            Self::Primary("date") => has(m.date.as_deref()),
            Self::Primary("doi") => has(m.doi.as_deref()),
            Self::Primary("publication") => has(m.publication.as_deref()),
            Self::Primary("item_type") => has(m.item_type.as_deref()),
            Self::Primary("url") => has(m.url.as_deref()),
            Self::Primary("tags") => m.tags.iter().any(|s| !s.trim().is_empty()),
            Self::Primary("collections") => m.collections.iter().any(|c| !c.trim().is_empty() && litshop_core::collection_id_from_membership(c).is_none()),
            Self::Primary("abstract") => has(m.abstract_text.as_deref()),
            Self::Primary(_) => false,
            Self::Citation(f) => has(bibliographic.get(&f).map(String::as_str)),
        }
    }
}
struct BibInput {
    field: BibliographicField,
    value: Entity<InputState>,
    initial_display: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct MetadataDraft {
    patch: MetadataPatch,
    overrides: BTreeMap<BibliographicField, Option<String>>,
}
#[derive(Clone)]
pub(super) struct MetadataReview {
    change: litshop_core::MetadataChange,
    draft: MetadataDraft,
    display: Vec<String>,
}
pub struct MetadataEditor {
    unit_id: String,
    revision: u64,
    base_title: String,
    base_metadata: litshop_core::Metadata,
    initial_display: BTreeMap<&'static str, String>,
    title: Entity<InputState>,
    creators: Entity<InputState>,
    date: Entity<InputState>,
    doi: Entity<InputState>,
    publication: Entity<InputState>,
    item_type: Entity<InputState>,
    url: Entity<InputState>,
    tags: Entity<InputState>,
    collections: Entity<InputState>,
    stable_memberships: Vec<String>,
    abstract_text: Entity<InputState>,
    bibliographic: Vec<BibInput>,
    visible_fields: BTreeSet<MetadataField>,
    review: Option<MetadataReview>,
}
fn list_change(input: &Entity<InputState>, initial: &str, cx: &App) -> Option<Vec<String>> {
    let raw = input.read(cx).value();
    (raw.as_str() != initial).then(|| split_list(&raw))
}
fn scalar_change(input: &Entity<InputState>, initial: &str, cx: &App) -> Option<Option<String>> {
    let raw = input.read(cx).value();
    (raw.as_str() != initial).then(|| optional(raw.trim().to_owned()))
}
impl MetadataEditor {
    fn new(item: &UnitManifest, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let m = &item.metadata;
        let mut single =
            |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let legacy = m
            .collections
            .iter()
            .filter(|c| litshop_core::collection_id_from_membership(c).is_none())
            .cloned()
            .collect::<Vec<_>>();
        let title = single(item.title.clone());
        let creators = single(m.creators.join("; "));
        let date = single(m.date.clone().unwrap_or_default());
        let doi = single(m.doi.clone().unwrap_or_default());
        let publication = single(m.publication.clone().unwrap_or_default());
        let item_type = single(m.item_type.clone().unwrap_or_default());
        let url = single(m.url.clone().unwrap_or_default());
        let tags = single(m.tags.join("; "));
        let collections = single(legacy.join("; "));
        let values = litshop_citations::bibliographic_field_values(item);
        let mut bibliographic: Vec<BibInput> = BIB_FIELDS
            .into_iter()
            .map(|(field, _label)| {
                let original = values.get(&field).cloned();
                BibInput {
                    field,
                    value: single(original.unwrap_or_default()),
                    initial_display: String::new(),
                }
            })
            .collect();
        drop(single);
        let abstract_text = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(5)
                .default_value(m.abstract_text.clone().unwrap_or_default())
        });
        // Compare later edits to the actual widget text, not to a reconstructed
        // delimiter-joined/canonicalized value. Untouched imported strings stay exact.
        let initial_display = [
            ("title", &title),
            ("creators", &creators),
            ("date", &date),
            ("doi", &doi),
            ("publication", &publication),
            ("item_type", &item_type),
            ("url", &url),
            ("tags", &tags),
            ("collections", &collections),
            ("abstract", &abstract_text),
        ]
        .into_iter()
        .map(|(key, input)| (key, input.read(cx).value().to_string()))
        .collect();
        for entry in &mut bibliographic {
            entry.initial_display = entry.value.read(cx).value().to_string();
        }
        let visible_fields = MetadataField::all().into_iter()
            .filter_map(|(key, _)| key.populated(item, &values).then_some(key)).collect();
        Self {
            unit_id: item.id.clone(),
            revision: item.revision,
            base_title: item.title.clone(),
            base_metadata: m.clone(),
            initial_display,
            title,
            creators,
            date,
            doi,
            publication,
            item_type,
            url,
            tags,
            collections,
            stable_memberships: m
                .collections
                .iter()
                .filter(|c| litshop_core::collection_id_from_membership(c).is_some())
                .cloned()
                .collect(),
            abstract_text,
            bibliographic,
            visible_fields,
            review: None,
        }
    }
    fn field_input(&self, key: MetadataField) -> Option<&Entity<InputState>> {
        Some(match key {
            MetadataField::Primary("title") => &self.title,
            MetadataField::Primary("creators") => &self.creators,
            MetadataField::Primary("date") => &self.date,
            MetadataField::Primary("doi") => &self.doi,
            MetadataField::Primary("publication") => &self.publication,
            MetadataField::Primary("item_type") => &self.item_type,
            MetadataField::Primary("url") => &self.url,
            MetadataField::Primary("tags") => &self.tags,
            MetadataField::Primary("collections") => &self.collections,
            MetadataField::Primary("abstract") => &self.abstract_text,
            MetadataField::Primary(_) => return None,
            MetadataField::Citation(field) => &self.bibliographic.iter().find(|entry| entry.field == field)?.value,
        })
    }
    fn draft(&self, cx: &App) -> Result<MetadataDraft> {
        let collections = if let Some(edited) =
            list_change(&self.collections, &self.initial_display["collections"], cx)
        {
            anyhow::ensure!(
                edited
                    .iter()
                    .all(|c| litshop_core::collection_id_from_membership(c).is_none()),
                "稳定分类 ID 必须通过库级成员管理修改，不可在旧分类路径输入"
            );
            Some(
                self.stable_memberships
                    .iter()
                    .cloned()
                    .chain(edited)
                    .collect(),
            )
        } else {
            None
        };
        let title = self.title.read(cx).value();
        let patch = MetadataPatch {
            title: (title.as_str() != self.initial_display["title"])
                .then(|| title.trim().to_owned()),
            creators: list_change(&self.creators, &self.initial_display["creators"], cx),
            tags: list_change(&self.tags, &self.initial_display["tags"], cx),
            collections,
            date: scalar_change(&self.date, &self.initial_display["date"], cx),
            doi: scalar_change(&self.doi, &self.initial_display["doi"], cx),
            publication: scalar_change(&self.publication, &self.initial_display["publication"], cx),
            item_type: scalar_change(&self.item_type, &self.initial_display["item_type"], cx),
            url: scalar_change(&self.url, &self.initial_display["url"], cx),
            abstract_text: scalar_change(
                &self.abstract_text,
                &self.initial_display["abstract"],
                cx,
            ),
            ..Default::default()
        };
        let overrides = self
            .bibliographic
            .iter()
            .filter_map(|entry| {
                scalar_change(&entry.value, &entry.initial_display, cx)
                    .map(|value| (entry.field, value))
            })
            .collect();
        Ok(MetadataDraft { patch, overrides })
    }
}
fn display_value(v: Option<&str>) -> String {
    match v {
        None => crate::i18n::text("metadata-empty-value").into(),
        Some(v) => {
            let preview = v.chars().take(180).collect::<String>();
            if preview.len() < v.len() {
                format!("{preview}… ({})",crate::i18n::text("metadata-preview-truncated"))
            } else {
                preview
            }
        }
    }
}
fn summarize_metadata_change(
    current: &UnitManifest,
    change: &litshop_core::MetadataChange,
    draft: &MetadataDraft,
) -> Vec<String> {
    let mut after = current.clone();
    after.title = change.after_title.clone();
    after.metadata = change.after.clone();
    let mut lines = vec![];
    let mut add = |name: &str, before: Option<&str>, after: Option<&str>| {
        if before != after {
            lines.push(format!(
                "{}: {} → {}",
                if name=="分类" {crate::i18n::text("text.collections")}else{crate::i18n::metadata_label(name)},
                display_value(before),
                display_value(after)
            ));
        }
    };
    add("题名", Some(&current.title), Some(&after.title));
    for (name, b, a) in [
        (
            "作者",
            current.metadata.creators.join("; "),
            after.metadata.creators.join("; "),
        ),
        (
            "标签",
            current.metadata.tags.join("; "),
            after.metadata.tags.join("; "),
        ),
        (
            "分类",
            current.metadata.collections.join("; "),
            after.metadata.collections.join("; "),
        ),
    ] {
        add(name, Some(&b), Some(&a));
    }
    for (name, b, a) in [
        (
            "日期",
            current.metadata.date.as_deref(),
            after.metadata.date.as_deref(),
        ),
        (
            "DOI",
            current.metadata.doi.as_deref(),
            after.metadata.doi.as_deref(),
        ),
        (
            "出版物",
            current.metadata.publication.as_deref(),
            after.metadata.publication.as_deref(),
        ),
        (
            "类型",
            current.metadata.item_type.as_deref(),
            after.metadata.item_type.as_deref(),
        ),
        (
            "网址",
            current.metadata.url.as_deref(),
            after.metadata.url.as_deref(),
        ),
        (
            "摘要",
            current.metadata.abstract_text.as_deref(),
            after.metadata.abstract_text.as_deref(),
        ),
    ] {
        add(name, b, a);
    }
    if !draft.overrides.is_empty() {
        let before_fields = litshop_citations::bibliographic_field_values(current);
        let after_fields = litshop_citations::bibliographic_field_values(&after);
        for (field, label) in BIB_FIELDS {
            if draft.overrides.contains_key(&field) {
                add(
                    label,
                    before_fields.get(&field).map(String::as_str),
                    after_fields.get(&field).map(String::as_str),
                );
            }
        }
    }
    if lines.is_empty() && change.before != change.after {
        lines.push("明确书目字段覆盖记录改变（例如阻止导入源的旧值重新出现）。".into());
    }
    lines
}
impl Workbench {
    pub(super) fn open_metadata_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "后台任务正在执行");
        let item = self.item.as_ref().context("请选择活动文献")?;
        anyhow::ensure!(!item.deleted, "已删除文献只能通过回收站审阅恢复");
        self.metadata_editor = Some(MetadataEditor::new(item, window, cx));
        Ok(())
    }
    pub(super) fn metadata_editor_is_open_for(&self, id: &str) -> bool {
        self.metadata_editor.as_ref().is_some_and(|e| e.unit_id == id)
    }
    fn add_metadata_field(&mut self, key: MetadataField, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "后台任务正在执行");
        let id = self.item.as_ref().context("请选择活动文献")?.id.clone();
        if !self.metadata_editor_is_open_for(&id) { self.open_metadata_editor(window, cx)?; }
        let editor = self.metadata_editor.as_mut().context("没有打开元数据编辑器")?;
        anyhow::ensure!(editor.field_input(key).is_some(), "字段不可编辑");
        editor.visible_fields.insert(key);
        editor.review = None;
        Ok(())
    }
    pub(super) fn metadata_add_dropdown(&self, item: &UnitManifest, cx: &mut Context<Self>) -> gpui::AnyElement {
        let values = litshop_citations::bibliographic_field_values(item);
        let editor = self.metadata_editor.as_ref().filter(|e| e.unit_id == item.id);
        let fields = MetadataField::all().into_iter().filter(|(key, _)| {
            editor.map_or_else(|| !key.populated(item, &values), |e| !e.visible_fields.contains(key))
        }).collect::<Vec<_>>();
        if fields.is_empty() || item.deleted || self.job.is_some() { return div().into_any_element(); }
        let weak = cx.weak_entity();
        Button::new("meta-add-field").label(crate::i18n::compact("meta-add-field")).ghost().small().dropdown_menu(move |mut menu, _, _| {
            for (key, label) in fields.iter().copied() {
                let weak = weak.clone();
                menu = menu.item(PopupMenuItem::new(crate::i18n::metadata_label(label)).on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if let Err(e) = this.add_metadata_field(key, window, cx) { this.report(Err(e), ""); }
                        cx.notify();
                    });
                }));
            }
            menu
        }).into_any_element()
    }
    pub(super) fn accept_metadata_review(&mut self, review: MetadataReview) {
        if let Some(editor) = self.metadata_editor.as_mut().filter(|e| {
            e.unit_id == review.change.id && e.revision == review.change.expected_revision
        }) {
            editor.review = Some(review);
        }
    }
    fn preview_metadata_editor(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let editor = self
            .metadata_editor
            .as_mut()
            .context("没有打开元数据编辑器")?;
        let draft = editor.draft(cx)?;
        let id = editor.unit_id.clone();
        let base = editor.revision;
        let base_title = editor.base_title.clone();
        let base_metadata = editor.base_metadata.clone();
        editor.review = None;
        self.start_job(
            "生成确切元数据与书目字段改动预览（只读）",
            false,
            move |lib, _| {
                let current = lib.load(&id)?;
                anyhow::ensure!(
                    !current.deleted
                        && current.revision == base
                        && current.title == base_title
                        && current.metadata == base_metadata,
                    "文献修订或字段身份变化，请重新打开编辑器"
                );
                if draft.patch == MetadataPatch::default() && draft.overrides.is_empty() {
                    return Ok(jobs::Outcome {
                        message: "未修改任何字段，无需新修订。".into(),
                        skip_refresh: true,
                        ..Default::default()
                    });
                }
                let mut change = lib.preview_metadata_patch(&id, &draft.patch)?;
                litshop_citations::apply_bibliographic_field_overrides(
                    &mut change.after,
                    &draft.overrides,
                )?;
                let display = summarize_metadata_change(&current, &change, &draft);
                Ok(jobs::Outcome {
                    message: "已生成本机书目更改预览，尚未写入。".into(),
                    metadata_review: Some(MetadataReview {
                        change,
                        draft,
                        display,
                    }),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn save_metadata_editor(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let editor = self
            .metadata_editor
            .as_ref()
            .context("没有打开元数据编辑器")?;
        let review = editor.review.clone().context("先审阅元数据改动")?;
        anyhow::ensure!(
            editor.draft(cx)? == review.draft,
            "预览后草稿已变化，重新审阅"
        );
        anyhow::ensure!(
            self.selected_id()? == review.change.id,
            "活动文献已切换，请重新审阅"
        );
        self.start_job(
            "提交已审阅的版本化文献元数据",
            false,
            move |lib, _| {
                let changed = lib.apply_metadata_change(&review.change)?;
                Ok(jobs::Outcome {
                    message: if changed {
                        "已提交书目元数据新修订；导入原始字段、附件与历史保留。"
                    } else {
                        "字段未变化，无新修订。"
                    }
                    .into(),
                    close_metadata: true,
                    index_changed: changed,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn metadata_card(&self, item: &UnitManifest, cx: &mut Context<Self>) -> Div {
        if let Some(editor) = self
            .metadata_editor
            .as_ref()
            .filter(|ed| ed.unit_id == item.id)
        {
            let busy = self.job.is_some();
            let field = |label: &str, state: &Entity<InputState>| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(muted(crate::i18n::metadata_label(label)))
                    .child(Input::new(state).disabled(busy))
            };
            card()
                .child(div().flex().items_center().justify_between().child(heading(crate::i18n::compact("meta-edit"))).child(self.metadata_add_dropdown(item, cx)))
                .children(MetadataField::all().into_iter().filter_map(|(key, label)| {
                    if !editor.visible_fields.contains(&key) { return None; }
                    editor.field_input(key).map(|state| field(label, state))
                }))
                .children(editor.review.as_ref().map(|review|card().bg(rgb(0xFFF6D9))
                    .child(heading(crate::i18n::compact("meta-save")))
                    .child(muted(crate::i18n::text("metadata-review-revision").replace("{revision}",&review.change.expected_revision.to_string())))
                    .children(review.display.iter().cloned().map(muted))
                    .children(review.display.is_empty().then(||muted(crate::i18n::text("metadata-review-empty"))))
                    .child(div().flex().gap_2()
                        .child(button("meta-confirm-review",crate::i18n::action("meta-confirm-review")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.save_metadata_editor(cx){this.report(Err(e),"");}cx.notify();})))
                        .child(button("meta-cancel-review",crate::i18n::action("meta-cancel-review")).on_click(cx.listener(|this,_,_,cx|{if let Some(e)=this.metadata_editor.as_mut(){e.review=None;}cx.notify();}))))))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("meta-save", crate::i18n::action("meta-save")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Err(e) = this.preview_metadata_editor(cx) {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )))
                        .child(button("meta-cancel", crate::i18n::action("meta-cancel")).on_click(cx.listener(
                            |this, _, _, cx| {
                                if this.job.is_none() {
                                    this.metadata_editor = None;
                                }
                                cx.notify();
                            },
                        ))),
                )
        } else {
            card()
                .child(div().flex().items_center().justify_between().child(heading(crate::i18n::text("text.info"))).child(self.metadata_add_dropdown(item, cx)))
                .children((!item.metadata.creators.is_empty()).then(|| muted(format!("{}: {}", crate::i18n::text("field.creators"), item.metadata.creators.join("; ")))))
                .children(item.metadata.date.as_deref().filter(|s| !s.trim().is_empty()).map(|s| muted(format!("{}: {s}", crate::i18n::text("field.date")))))
                .children(item.metadata.doi.as_deref().filter(|s| !s.trim().is_empty()).map(|s| muted(format!("{}: {s}", crate::i18n::text("field.doi")))))
                .children(item.metadata.publication.as_deref().filter(|s| !s.trim().is_empty()).map(|s| muted(format!("{}: {s}", crate::i18n::text("field.publication")))))
                .children((!item.metadata.tags.is_empty()).then(|| muted(format!("{}: {}", crate::i18n::text("field.tags"), item.metadata.tags.join("; ")))))
                .children((!item.metadata.collections.is_empty()).then(|| muted(format!("{}: {}", crate::i18n::text("text.collections"), item.metadata.collections.iter().map(|c| self.collection_display(c, &item.metadata)).collect::<Vec<_>>().join(" / ")))))
                .children(item.metadata.abstract_text.as_deref().filter(|s| !s.trim().is_empty()).map(|s| muted(s.to_owned())))
                .child(
                    button("meta-edit", crate::i18n::action("meta-edit")).on_click(cx.listener(
                        |this, _, window, cx| {
                            let result = this.open_metadata_editor(window, cx);
                            if let Err(e) = result {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        },
                    )),
                )
        }
    }
    pub(super) fn current_search_query(&self, cx: &App) -> Result<SearchQuery> {
        let limit = self
            .query_limit
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .context("查询上限须为1–500的整数")?;
        anyhow::ensure!((1..=500).contains(&limit), "查询上限须为1–500");
        let saved = self.typed_query_baseline.as_ref();
        let facet = |input: &Entity<InputState>, stored: Option<&Vec<String>>| {
            let raw = input.read(cx).value();
            stored
                .filter(|v| raw.as_str() == v.join("; "))
                .cloned()
                .unwrap_or_else(|| split_list(&raw))
        };
        let raw = self.filter_input.read(cx).value();
        let text = if self.search_literal_phrase || saved.is_some_and(|q| raw.as_str() == q.text) {
            raw.to_string()
        } else {
            raw.trim().to_owned()
        };
        Ok(SearchQuery {
            text,
            tags: facet(&self.query_tags, saved.map(|s| &s.tags)),
            collections: facet(&self.query_collections, saved.map(|s| &s.collections)),
            creators: facet(&self.query_creators, saved.map(|s| &s.creators)),
            kinds: self.search_kinds.clone(),
            limit,
        })
    }
    pub(super) fn query_inputs_match(&self, q: &SearchQuery, cx: &App) -> bool {
        !self.search_literal_phrase
            && self.filter_input.read(cx).value().as_str() == q.text
            && self.query_tags.read(cx).value().as_str() == q.tags.join("; ")
            && self.query_collections.read(cx).value().as_str() == q.collections.join("; ")
            && self.query_creators.read(cx).value().as_str() == q.creators.join("; ")
            && self.search_kinds == q.kinds
            && self
                .query_limit
                .read(cx)
                .value()
                .trim()
                .parse::<usize>()
                .ok()
                == Some(q.limit)
    }
    pub(super) fn run_search(&mut self, cx: &mut Context<Self>) -> Result<()> {
        // Unchanged displayed saved query must still run its exact typed
        // facets/limit; only a changed draft becomes an ordinary search.
        if let Some(saved) = self
            .stable_org
            .active_saved
            .as_ref()
            .filter(|s| self.query_inputs_match(&s.query, cx))
            .cloned()
        {
            return self.run_exact_query(saved.query.clone(), false, Some(saved), cx);
        }
        let query = self.current_search_query(cx)?;
        self.run_exact_query(query, self.search_literal_phrase, None, cx)
    }
    pub(super) fn run_exact_query(
        &mut self,
        query: SearchQuery,
        phrase: bool,
        saved: Option<litshop_core::SavedSearchDefinition>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!((1..=500).contains(&query.limit), "本机查询上限须为1–500");
        self.tag_facets.bind_root(&self.root);
        // A search within the selected collection retains that exact UUID
        // only if its typed query still contains the corresponding key.
        // Saved searches have their own independent navigation scope.
        let old_collection=self.stable_org.active_collection.clone();
        let collection=old_collection.clone().filter(|id|saved.is_none()&&litshop_core::collection_membership_key(id).ok().is_some_and(|key|query.collections.contains(&key)));
        let same_scope=old_collection==collection&&self.stable_org.active_saved==saved;
        let sidebar_tags=if same_scope{self.tag_facets.tags()}else{vec![]};
        let effective=crate::tag_facets_ui::effective_query(query.clone(),&sidebar_tags)?;
        if !same_scope{self.tag_facets.clear();}
        self.stable_org.active_collection = collection.clone();
        self.typed_query_baseline = Some(query.clone());
        self.stable_org.active_saved = saved.clone();
        self.tag_facets.search_phrase=phrase;
        let plain_collection=collection.as_ref().and_then(|id|litshop_core::collection_membership_key(id).ok()).into_iter().collect::<Vec<_>>();
        if saved.is_none()&&!phrase&&query.text.is_empty()&&query.tags.is_empty()&&query.creators.is_empty()&&query.kinds.is_empty()&&query.collections==plain_collection{
            // Clearing a simple text search returns to native sorted pages:
            // selected sidebar tags remain exact, not a capped search result.
            self.search_generation=self.search_generation.wrapping_add(1);
            self.search_pending=false;self.search_hits=None;
            self.tag_facets.invalidate();self.refresh_rows()?;
            self.prune_inspector_by_facets(&effective,cx);
            Ok(())
        }else{self.execute_typed_query(effective,phrase,saved,cx)}
    }
    /// Sidebar filters call this with an effective typed query, while the
    /// saved definition and advanced draft remain unchanged.
    pub(super) fn execute_typed_query(&mut self,query:SearchQuery,phrase:bool,saved:Option<litshop_core::SavedSearchDefinition>,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!((1..=500).contains(&query.limit),"本机查询上限须为1–500");
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        if saved.is_none()
            && query.text.is_empty()
            && query.tags.is_empty()
            && query.collections.is_empty()
            && query.creators.is_empty()
            && query.kinds.is_empty()
        {
            self.search_hits = None;
            self.search_pending = false;
            self.refresh_rows()?;
            return Ok(());
        }
        anyhow::ensure!(
            self.library.is_some() || self.job.is_some(),
            "文献库没有打开"
        );
        if phrase {
            anyhow::ensure!(
                !query.text.is_empty() && query.text.len() <= 4096,
                "连续字面短语必须为 1–4096 个 UTF-8 字节（保留空格）"
            );
        }
        self.search_pending = true;
        self.search_hits = Some(vec![]);
        let root = self.root.clone();
        let reviewed_root=root.clone();
        let inspector_query=query.clone();
        let task = cx.background_executor().spawn(async move {
            let reader = litshop_core::LibraryReader::open(root)?;
            if let Some(expected) = saved.as_ref() {
                let org = reader.organization()?;
                anyhow::ensure!(
                    org.saved_searches
                        .iter()
                        .any(|actual| actual == expected && !actual.deleted),
                    "保存搜索定义已变化，请刷新后重新选择"
                );
                // The caller composes typed sidebar tags over the exact saved
                // definition; verify the stored definition before using that query.
                reader.search_advanced(&query)
            } else if phrase {
                reader.search_literal_phrase(&query)
            } else {
                reader.search_advanced(&query)
            }
        });
        cx.spawn(async move |weak, cx| {
            let outcome = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.search_generation != generation || this.root!=reviewed_root {
                    return;
                }
                this.search_pending = false;
                this.tag_facets.invalidate();
                match outcome {
                    Ok(hits) => {
                        // The result table and distinct scope count already
                        // acknowledge success. Do not cover the workbench
                        // with generic query-completed notifications.
                        this.report(Ok(()),"");
                        this.search_hits = Some(hits);
                        this.prune_inspector_by_facets(&inspector_query,cx);
                    }
                    Err(e) => {
                        this.report(Err(e), "");
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    pub(super) fn navigate_hit(&mut self, hit: &SearchHit, cx: &mut Context<Self>) {
        if hit.kind == SearchKind::PdfPage {
            let result = (|| -> Result<()> {
                anyhow::ensure!(self.selected_id()? == hit.item_id, "搜索结果不属于当前文献");
                let attachment_id = hit.attachment_id.clone().context("PDF 原件身份缺失")?;
                let page = hit.page.filter(|p| *p > 0).context("PDF 来源页缺失")?;
                let expected = if let Some(anchor) = hit.anchor.as_ref() {
                    anyhow::ensure!(
                        anchor_string(anchor, "kind")? == "pdf_page"
                            && anchor_u64(anchor, "page")? == u64::from(page),
                        "PDF 索引页标记不匹配"
                    );
                    (
                        anchor_u64(anchor, "attachment_version")?,
                        Some(anchor_string(anchor, "attachment_sha256")?),
                    )
                } else {
                    // Legacy index has version in exact source ID but no SHA.
                    let prefix = format!("{attachment_id}:v");
                    let suffix = format!(":p{page}");
                    let version = hit
                        .source_id
                        .strip_prefix(&prefix)
                        .and_then(|v| v.strip_suffix(&suffix))
                        .context("旧 PDF 索引来源无法核对版本，请重建索引")?
                        .parse::<u64>()?;
                    (version, None)
                };
                self.open_pdf_checked(attachment_id, None, page, Some(expected), cx)
            })();
            if let Err(e) = result {
                self.report(Err(e), "");
            }
            return;
        }
        if hit.kind == SearchKind::EpubChapter {
            let result = (|| -> Result<()> {
                anyhow::ensure!(self.selected_id()? == hit.item_id, "搜索结果不属于当前文献");
                let anchor = hit.anchor.as_ref().context("EPUB 搜索来源定位缺失")?;
                anyhow::ensure!(
                    anchor.get("kind").and_then(|v| v.as_str()) == Some("epub_chapter"),
                    "无效 EPUB 搜索定位"
                );
                let id = hit.attachment_id.clone().context("EPUB 附件身份缺失")?;
                let version = anchor
                    .get("attachment_version")
                    .and_then(|v| v.as_u64())
                    .context("EPUB 附件版本缺失")?;
                let sha = anchor
                    .get("attachment_sha256")
                    .and_then(|v| v.as_str())
                    .context("EPUB 原件校验值缺失")?
                    .to_owned();
                let chapter = anchor
                    .get("chapter")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v > 0)
                    .context("EPUB 章节编号缺失")?;
                let path = anchor
                    .get("path")
                    .and_then(|v| v.as_str())
                    .context("EPUB 章节路径缺失")?
                    .to_owned();
                let name = self
                    .item
                    .as_ref()
                    .and_then(|m| m.attachments.iter().find(|a| a.id == id))
                    .context("EPUB 附件不存在")?
                    .file_name
                    .clone();
                self.open_epub_search_chapter(id, name, chapter, version, sha, path, cx)
            })();
            if let Err(e) = result {
                self.report(Err(e), "");
            }
            return;
        }
        if matches!(
            hit.kind,
            SearchKind::HtmlSection | SearchKind::TextSegment | SearchKind::SubtitleCue
        ) {
            if let Err(e) = self.open_typed_source(hit, cx) {
                self.report(Err(e), "");
            }
            return;
        }
        if hit.kind == SearchKind::Annotation {
            let anchor = hit.anchor.as_ref();
            if let (Some(a), Some(page)) = (&hit.attachment_id, hit.page) {
                let native = anchor
                    .and_then(|a| a.get("source"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s == "pdf-reader" || s == "manual");
                if native
                    && self.item.as_ref().is_some_and(|i| {
                        i.attachments
                            .iter()
                            .any(|x| x.id == *a && x.media_type == "application/pdf")
                    })
                {
                    let delta = anchor
                        .and_then(|a| a.get("delta_id"))
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
                    if let Err(e) = self.open_pdf(a.clone(), delta, page.saturating_add(1), cx) {
                        self.report(Err(e), "");
                    }
                    return;
                }
            }
        }
        self.report(
            Ok(()),
            crate::i18n::format_text("dynamic.index.located-source",&[("kind",format!("{:?}",hit.kind)),("snippet",format!("{}",hit.snippet))]),
        );
    }
    fn open_typed_source(&mut self, hit: &SearchHit, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.selected_id()? == hit.item_id, "搜索结果不属于当前文献");
        let anchor = hit.anchor.clone().context("搜索来源定位缺失")?;
        let attachment_id = hit.attachment_id.clone().context("附件身份缺失")?;
        let version = anchor_u64(&anchor, "attachment_version")?;
        let sha256 = anchor_string(&anchor, "attachment_sha256")?;
        let kind = hit.kind;
        let item_id = hit.item_id.clone();
        let name = self
            .item
            .as_ref()
            .and_then(|m| m.attachments.iter().find(|a| a.id == attachment_id))
            .context("原件附件不存在")?
            .file_name
            .clone();
        if kind == SearchKind::HtmlSection {
            anyhow::ensure!(
                anchor_string(&anchor, "kind")? == "html_section",
                "无效 HTML 定位"
            );
            anyhow::ensure!(
                anchor_string(&anchor, "scope")? == litshop_pdf::publication::HTML_INDEX_SCOPE,
                "HTML 搜索来源的解析范围不匹配"
            );
            let block_index = usize::try_from(anchor_u64(&anchor, "block_index")?)?;
            let fragment = anchor_optional_string(&anchor, "fragment")?;
            let byte_range = (
                usize::try_from(anchor_u64(&anchor, "start_byte")?)?,
                usize::try_from(anchor_u64(&anchor, "end_byte")?)?,
            );
            let heading_level = match anchor.get("heading_level") {
                None | Some(serde_json::Value::Null) => None,
                Some(v) => Some(u8::try_from(v.as_u64().context("无效 HTML 标题级别")?)?),
            };
            return self.open_html_search_block(
                attachment_id,
                name,
                version,
                sha256,
                block_index,
                fragment,
                byte_range,
                heading_level,
                hit.start_offset,
                cx,
            );
        }
        let expected_kind = if kind == SearchKind::TextSegment {
            "text_segment"
        } else {
            "subtitle_cue"
        };
        anyhow::ensure!(
            anchor_string(&anchor, "kind")? == expected_kind,
            "无效来源定位类型"
        );
        let match_offset = hit.start_offset;
        self.start_job(
            "验证原件并读取精确搜索来源",
            false,
            move |lib, _| {
                let item = lib.load(&item_id)?;
                let attachment = item
                    .attachments
                    .iter()
                    .find(|a| a.id == attachment_id)
                    .context("附件不存在")?;
                anyhow::ensure!(
                    attachment.version == version && attachment.sha256 == sha256,
                    "搜索命中属于不同原件版本，请重建索引"
                );
                let path = lib.verified_attachment_path(&item_id, &attachment_id)?;
                let view = if kind == SearchKind::TextSegment {
                    use std::io::{Read, Seek, SeekFrom};
                    let start = anchor_u64(&anchor, "start_byte")?;
                    let end = anchor_u64(&anchor, "end_byte")?;
                    anyhow::ensure!(
                        start < end && end <= attachment.size && end - start <= 4 * 1024 * 1024 + 64 * 1024,
                        "索引字节区间错误或超过安全预览限制"
                    );
                    let mut file = std::fs::File::open(path)?;
                    file.seek(SeekFrom::Start(start))?;
                    let mut bytes = vec![0; usize::try_from(end - start)?];
                    file.read_exact(&mut bytes)?;
                    let text=String::from_utf8(bytes)?;
                    let (from,to,preview)=bounded_text_view(&text,match_offset)?;
                    let locator=if from==0&&to==text.len(){crate::i18n::format_text("dynamic.index.verified-bytes",&[("version",format!("{version}")),("start",format!("{start}")),("end",format!("{end}"))])}else{crate::i18n::format_text("dynamic.index.verified-window",&[("version",format!("{version}")),("start",format!("{start}")),("end",format!("{end}")),("from",format!("{}",start+from as u64)),("to",format!("{}",start+to as u64))])};
                    SearchSourceView {name,locator,text:preview}
                } else {
                    read_subtitle_search_source(
                        &path,
                        &anchor,
                        name,
                        &attachment.media_type,
                        version,
                    )?
                };
                Ok(jobs::Outcome {
                    search_source: Some(view),
                    message: "已核验附件原件和精确来源".into(),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn inspect_selected_coverage(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let id = self.selected_id()?;
        self.start_job("读取当前文献的原件级索引覆盖报告（只读）", false, move |lib,_| {
            let unit=lib.load(&id)?;
            let rows=lib.source_coverage(&id)?;
            let mut display=String::new();
            for row in &rows {
                let name=unit.attachments.iter().find(|a|a.id==row.attachment_id).map(|a|a.file_name.as_str()).unwrap_or("未知附件");
                display.push_str(&format!("{} | {:?} | {}\n版本 {} · {} 字节 · SHA-256 {}\n原件校验：{}；预期正文：{}；覆盖范围 {} / {}\n",name,row.kind,coverage_label(row.state),row.attachment_version,row.source_bytes,row.attachment_sha256,if row.verified_source{"已核验"}else{"未证明"},if row.expected_fulltext{"是"}else{"否"},row.ranges.len(),row.total_segments.map(|n|n.to_string()).unwrap_or_else(||"未知".into())));
                if let Some(detail)=&row.detail {display.push_str(&crate::i18n::format_text("dynamic.index.coverage-detail",&[("detail",format!("{detail}"))]));}
                if let Some(next)=&row.continuation {display.push_str(&crate::i18n::format_text("dynamic.index.coverage-continuation",&[("next",format!("{next}"))]));}
                for range in row.ranges.iter().take(24) { display.push_str(&format!("  {}\n",serde_json::to_string(range)?)); }
                if row.ranges.len()>24 {display.push_str(&crate::i18n::format_text("dynamic.index.coverage-more",&[("count",format!("{}",row.ranges.len()-24))]));}
                display.push('\n');
            }
            if rows.is_empty(){display.push_str("当前文献没有可报告的原始附件。\n");}
            Ok(jobs::Outcome{search_source:Some(SearchSourceView{name:crate::i18n::format_text("dynamic.index.coverage-title",&[("title",format!("{}",unit.title))]),locator:crate::i18n::text("dynamic-label.index-coverage-explanation").into(),text:display}),skip_refresh:true,message:crate::i18n::text("dynamic-label.index-coverage-loaded").into(),..Default::default()})
        },cx)
    }
    pub(super) fn render_search_source(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = self.search_source.as_ref().expect("verified search source");
        let text = view.text.clone();
        div()
            .id("typed-search-source")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(view.name.clone()))
            .child(muted(view.locator.clone()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("close-search-source", crate::i18n::action("close-search-source")).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.close_active_view();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("copy-search-source", crate::i18n::action("copy-search-source")).on_click(cx.listener(
                            move |_, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
                            },
                        )),
                    ),
            )
            .child(card().child(view.text.clone()))
            .into_any_element()
    }
    fn preview_batch(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先保存或取消其他草稿");
        if self.batch_selected.is_empty() {
            return Err(anyhow!("请先勾选文献"));
        }
        let patch = MetadataPatch {
            add_tags: split_list(&input_value(&self.batch_tags, cx)),
            add_collections: split_list(&input_value(&self.batch_collections, cx))
                .into_iter()
                .filter(|c| litshop_core::collection_id_from_membership(c).is_none())
                .collect(),
            ..Default::default()
        };
        if patch.add_tags.is_empty() && patch.add_collections.is_empty() {
            return Err(anyhow!("请输入要批量添加的标签或分类"));
        }
        let ids = self.batch_selected.iter().cloned().collect::<Vec<_>>();
        self.start_job(
            "生成批量元数据差异预览",
            false,
            move |lib, _| {
                let preview = lib.preview_metadata_batch(&ids, &patch)?;
                let mut out =
                    jobs::Outcome::message(crate::i18n::format_text("dynamic.metadata.review-count",&[("count",format!("{}",preview.len()))]));
                out.batch_bound_selection = Some(ids.iter().cloned().collect());
                out.batch_preview = Some(preview);
                Ok(out)
            },
            cx,
        )
    }
    fn apply_batch(&mut self, cx: &mut Context<Self>) -> Result<()> {
        if self.job.is_some() {
            return Err(anyhow!("已有后台任务"));
        }
        let changes = self.batch_preview.clone().context("请先生成预览")?;
        if let Some(bound) = self.batch_bound_selection.as_ref() {
            anyhow::ensure!(
                bound == &self.batch_selected,
                "勾选文献已变化，取消并重新审阅"
            );
        }
        self.start_job(
            "应用已确认的批量元数据修订",
            true,
            move |lib, control| {
                // Apply one checked revision at a time so progress and cancel happen at safe boundaries.
                let mut changed = 0;
                let mut unchanged = 0;
                let mut errors = Vec::new();
                for (i, change) in changes.iter().enumerate() {
                    if control.cancelled() {
                        break;
                    }
                    control.report(crate::i18n::format_text("dynamic.metadata.progress",&[("current",format!("{}",i + 1)),("total",format!("{}",changes.len()))]));
                    match lib.apply_metadata_change(change) {
                        Ok(true) => changed += 1,
                        Ok(false) => unchanged += 1,
                        Err(e) => errors.push(format!("{}：{e:#}", change.before_title)),
                    }
                }
                let mut out = jobs::Outcome::message(format!(
                    "已更新 {changed}，无变化 {unchanged}，失败 {}；{}{}",
                    errors.len(),
                    if control.cancelled() {
                        "已取消后续条目。"
                    } else {
                        "已完成。"
                    },
                    errors.join("；")
                ));
                out.clear_batch_preview = true;
                Ok(out)
            },
            cx,
        )
    }
    pub(super) fn search_controls(&self, cx: &mut Context<Self>) -> Div {
        let kinds = [
            (SearchKind::Metadata, "元数据"),
            (SearchKind::Note, "笔记"),
            (SearchKind::Annotation, "批注"),
            (SearchKind::Attachment, "附件"),
            (SearchKind::PdfPage, "PDF 正文"),
            (SearchKind::EpubChapter, "EPUB 章节正文"),
            (SearchKind::HtmlSection, "HTML 语义正文"),
            (SearchKind::TextSegment, "纯文本片段"),
            (SearchKind::SubtitleCue, "字幕时间段"),
        ];
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.filter_input)))
                    .child(
                        button(
                            "filter-apply",
                            if self.search_pending {
                                crate::i18n::action("filter-apply-searching")
                            } else {
                                crate::i18n::action("filter-apply")
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Err(e) = this.run_search(cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        })),
                    ),
            )
            .child(
                button(
                    "literal-phrase-mode",
                    if self.search_literal_phrase {
                        crate::i18n::action("literal-phrase-mode-phrase")
                    } else {
                        crate::i18n::action("literal-phrase-mode")
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    // Change the draft input mode only. Until the owner
                    // runs it, the existing query, collection and tags remain
                    // the exact displayed scope.
                    this.search_literal_phrase = !this.search_literal_phrase;
                    cx.notify();
                })),
            )
            .child(
                button(
                    "advanced-search-toggle",
                    if self.search_advanced_open {
                        crate::i18n::action("advanced-search-toggle-collapse")
                    } else {
                        crate::i18n::action("advanced-search-toggle")
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.search_advanced_open = !this.search_advanced_open;
                    cx.notify();
                })),
            )
            .children(self.search_advanced_open.then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Input::new(&self.query_tags))
                    .child(Input::new(&self.query_collections))
                    .child(Input::new(&self.query_creators))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(muted(crate::i18n::text("ui.workbench-ui.result-limit")))
                            .child(div().w(px(76.)).child(Input::new(&self.query_limit))),
                    )
                    .child(div().flex().flex_wrap().gap_1().children(
                        kinds.into_iter().enumerate().map(|(ix, (kind, label))| {
                            let active = self.search_kinds.contains(&kind);
                            button(
                                ("kind-toggle", ix),
                                crate::i18n::selected(crate::i18n::choice_label(label), active),
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if this.search_kinds.contains(&kind) {
                                        this.search_kinds.retain(|k| *k != kind);
                                    } else {
                                        this.search_kinds.push(kind);
                                    }
                                    cx.notify();
                                },
                            ))
                        }),
                    ))

            }))
            .child(button("clear-search", crate::i18n::action("clear-search")).on_click(cx.listener(
                |this, _, window, cx| {
                    for input in [
                        &this.filter_input,
                        &this.query_tags,
                        &this.query_collections,
                        &this.query_creators,
                    ] {
                        input.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                    this.query_limit
                        .update(cx, |s, cx| s.set_value("500", window, cx));
                    this.search_generation = this.search_generation.wrapping_add(1);
                    this.search_pending = false;
                    this.search_hits = None;
                    this.search_kinds.clear();
                    this.search_literal_phrase = false;
                    this.stable_org.active_collection = None;
                    this.stable_org.active_saved = None;
                    this.typed_query_baseline = None;
                    this.tag_facets.clear();
                    if let Err(e) = this.refresh_rows() {
                        this.report(Err(e), "");
                    }
                    cx.notify();
                },
            )))
    }
    pub(super) fn batch_controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                button(
                    "batch-toggle",
                    crate::i18n::detail("batch-toggle",self.batch_selected.len().to_string()),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.batch_panel_open = !this.batch_panel_open;
                    cx.notify();
                })),
            )
            .children(
                (self.batch_panel_open && !self.batch_selected.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(Input::new(&self.batch_tags))
                        .child(Input::new(&self.batch_collections))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .child(button("preview-batch", crate::i18n::action("preview-batch")).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Err(e) = this.preview_batch(cx) {
                                            this.report(Err(e), "");
                                        }
                                        cx.notify();
                                    }),
                                ))
                                .child(button("clear-batch", crate::i18n::action("clear-batch")).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.batch_selected.clear();
                                        this.batch_preview = None;
                                        cx.notify();
                                    },
                                ))),
                        )
                }),
            )
            .children(self.batch_preview.as_ref().map(|preview| {
                muted(format!(
                    "{} 条已审阅计划，中央区域可逐条检查；提交后各条重验修订。",
                    preview.len()
                ))
            }))
    }
    pub(super) fn render_batch_review(&self, cx: &mut Context<Self>) -> AnyElement {
        let n = self.batch_preview.as_ref().map_or(0, Vec::len);
        div().id("batch-review-workbench").flex_1().min_w_0().h_full().p_4().flex().flex_col().gap_3()
            .child(heading(crate::i18n::format_text("dynamic.metadata.review-heading",&[("count",format!("{n}"))])))
            .child(muted(crate::i18n::text("ui.workbench-ui.each-entry-binds-the-full-literature-uuid-and-original-revision-apply-on")))
            .child(div().flex().flex_wrap().gap_2()
                .child(button("apply-batch",crate::i18n::action("apply-batch")).on_click(cx.listener(|this,_,_,cx|{
                    if let Err(e)=this.apply_batch(cx){this.report(Err(e),"");}cx.notify();
                })))
                .child(button("cancel-batch-review",crate::i18n::action("cancel-batch-review")).on_click(cx.listener(|this,_,_,cx|{
                    if this.job.is_none(){this.batch_preview=None;this.batch_detail=None;}cx.notify();
                }))))
            .child(uniform_list("batch-full-review-list",n,cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
                range.filter_map(|i|{
                    let c=this.batch_preview.as_ref()?.get(i)?;
                    Some(div().h(px(76.)).border_b_1().border_color(rgb(BORDER)).flex().flex_col().gap_1().overflow_hidden()
                        .child(muted(crate::i18n::format_text("dynamic.metadata.revision-id",&[("title",format!("{}",display_untrusted(&c.before_title,180))),("revision",format!("{}",c.expected_revision)),("id",format!("{}",c.id))])))
                        .child(button(("batch-review-row",i),crate::i18n::action("batch-review-row")).on_click(cx.listener(move|this,_,_,cx|{this.batch_detail=Some(i);cx.notify();}))))
                }).collect::<Vec<_>>()
            })).h(px(250.)))
            .children(self.batch_detail.and_then(|i|self.batch_preview.as_ref()?.get(i)).map(|c|{
                div().id("batch-review-detail").min_h_0().flex_1().overflow_y_scroll().flex().flex_col().gap_1()
                    .child(heading(crate::i18n::text("ui.workbench-ui.complete-differences-for-selected-item")))
                    .child(muted(crate::i18n::format_text("dynamic.metadata.item-revision",&[("id",format!("{}",c.id)),("revision",format!("{}",c.expected_revision))])))
                    .child(card().child(muted(crate::i18n::text("ui.workbench-ui.original-tags"))).children(c.before.tags.iter().map(|t|div().child(t.clone()))))
                    .child(card().child(muted(crate::i18n::text("ui.workbench-ui.new-tags"))).children(c.after.tags.iter().map(|t|div().child(t.clone()))))
                    .child(card().child(muted(crate::i18n::text("ui.workbench-ui.original-collections"))).children(c.before.collections.iter().map(|t|div().child(t.clone()))))
                    .child(card().child(muted(crate::i18n::text("ui.workbench-ui.new-collections"))).children(c.after.collections.iter().map(|t|div().child(t.clone()))))
            })).into_any_element()
    }
    pub(super) fn refresh_facets(&mut self) -> Result<()> {
        self.tag_facets.bind_root(&self.root);
        self.tag_facets.invalidate();
        self.facets_collections = self.lib()?.list_facets(FacetKind::Collection)?;
        Ok(())
    }
}

#[cfg(test)]
mod typed_source_tests {
    use super::*;
    #[test]
    fn exact_caption_range_and_id_are_verified_not_guessed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("fixture.vtt");
        std::fs::write(
            &path,
            "WEBVTT\n\nfirst\n00:00:00.100 --> 00:00:01.000\nfirst visible\n\nsecond\n00:00:02.250 --> 00:00:04.500\nSecond <b>visible</b>\n",
        )?;
        let mut anchor =
            serde_json::json!({"cue":2,"cue_id":"second","start_ms":2250,"end_ms":4500});
        let view =
            read_subtitle_search_source(&path, &anchor, "fixture.vtt".into(), "text/vtt", 1)?;
        assert_eq!(view.text, "Second visible");
        assert!(view.locator.contains("2250–4500"));
        assert!(view.locator.contains("没有推断"));
        anchor["start_ms"] = serde_json::json!(2249);
        assert!(
            read_subtitle_search_source(&path, &anchor, "fixture.vtt".into(), "text/vtt", 1)
                .is_err()
        );
        anchor["start_ms"] = serde_json::json!(2250);
        anchor["cue_id"] = serde_json::json!("first");
        assert!(
            read_subtitle_search_source(&path, &anchor, "fixture.vtt".into(), "text/vtt", 1)
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn long_resumed_source_shows_bounded_exact_utf8_hit_window() -> Result<()> {
        let text = format!("{}尾部命中{}", "中".repeat(7000), "文".repeat(7000));
        let offset = text.find("尾部命中").unwrap();
        let (start, end, preview) = bounded_text_view(&text, Some(offset))?;
        assert!(start > 0 && end < text.len() && preview.len() < 4400);
        assert_eq!(preview, &text[start..end]);
        assert!(preview.contains("尾部命中"));
        assert!(bounded_text_view(&text, Some(1)).is_err());
        assert_eq!(bounded_text_view("abc字", Some(3))?, (0, 6, "abc字".into()));
        Ok(())
    }
    #[test]
    fn required_typed_locator_fields_do_not_default() {
        let a = serde_json::json!({"fragment":8,"version":"1"});
        assert!(anchor_optional_string(&a, "fragment").is_err());
        assert!(anchor_u64(&a, "version").is_err());
        assert!(anchor_string(&a, "sha256").is_err());
        assert_eq!(anchor_optional_string(&a, "missing").unwrap(), None);
    }
}
