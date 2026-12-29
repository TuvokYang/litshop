use super::rich_edit::*;
use super::*;
use gpui::{AnyElement, ClipboardItem, Focusable};
use litshop_pdf::notes::{BlockContent, Inline, NoteBlock, NoteDocument, SourceLink};
#[derive(Clone)]
pub struct NoteSourceView {
    unit_id: String,
    note_id: String,
    title: String,
    revision: u64,
    unit_revision: u64,
    block: NoteBlock,
}
impl NoteSourceView {
    pub fn from_verified_backlink(hit: &litshop_core::NoteBacklink, value: serde_json::Value) -> Result<Self> {
        let doc: NoteDocument = serde_json::from_value(value)?;
        doc.validate()?;
        anyhow::ensure!(doc.revision==hit.source_note_revision && doc.note_id.to_string()==hit.source_note_id,
            "反向引用的笔记身份已变化");
        let block=doc.blocks.into_iter().find(|b|b.id.to_string()==hit.source_block_id).context("来源块不存在")?;
        Ok(Self { unit_id:hit.source_unit_id.clone(), note_id:hit.source_note_id.clone(), title:doc.title,
            revision:doc.revision, unit_revision:hit.source_unit_revision,block })
    }
}
pub struct RichEditor {
    unit_id: String,
    id: String,
    existing: Option<String>,
    revision: u64,
    model: NoteDocument,
    history: DraftHistory,
    table_row: Entity<InputState>,
    table_col: Entity<InputState>,
    table_cell: Entity<InputState>,
    table_binding: Option<(String, usize, usize)>,
    code_language: Entity<InputState>,
    input: Entity<InputState>,
    visual_input: Entity<InputState>,
    link_input: Entity<InputState>,
    title_input: Entity<InputState>,
    selected_block: Option<usize>,
    block_offset: usize,
    advanced: bool,
    show_markdown: bool,
    resources: Vec<litshop_core::NoteResourceInput>,
    resource_temp: Option<Arc<tempfile::TempDir>>,
    image_previews: std::collections::BTreeMap<String, reader::PageImage>,
    _subscriptions: Vec<gpui::Subscription>,
}
impl RichEditor {
    pub fn is_advanced(&self) -> bool {
        self.advanced
    }
    pub fn accept_save(&mut self, doc: NoteDocument) {
        self.existing = Some(doc.note_id.to_string());
        self.revision = doc.revision;
        self.model = doc;
        self.history.reset_saved(&self.model);
        self.resources.clear();
        self.resource_temp = None;
    }
    pub fn accept_image(&mut self, note: &str, id: String, image: reader::PageImage) {
        if self.id != note {
            return;
        }
        if self.image_previews.len() >= 8 {
            self.image_previews.clear();
        }
        self.image_previews.insert(id, image);
    }

    pub fn plugin_tab(&self) -> Option<litshop_plugin_host::PluginUiTab> {
        let note_id = self.existing.clone()?;
        use sha2::{Digest, Sha256};
        let id = format!(
            "{:x}",
            Sha256::digest(format!("note:{}:{}", self.unit_id, note_id).as_bytes())
        );
        Some(litshop_plugin_host::PluginUiTab {
            id,
            unit_id: self.unit_id.clone(),
            target: litshop_plugin_host::PluginUiTarget::Note { note_id },
        })
    }
    fn doc(&self, cx: &Context<Workbench>) -> Result<NoteDocument> {
        if !self.advanced {
            return Ok(self.model.clone());
        }
        let doc: NoteDocument = serde_json::from_str(self.input.read(cx).value().as_ref())
            .context("检查结构化笔记 JSON 语法")?;
        anyhow::ensure!(
            doc.note_id.to_string() == self.existing.as_ref().unwrap_or(&self.id).as_str(),
            "不得修改笔记 ID"
        );
        anyhow::ensure!(doc.revision == self.revision, "不得修改基准修订");
        doc.validate()?;
        Ok(doc)
    }
    fn draft(&self, cx: &Context<Workbench>) -> Result<NoteDocument> {
        let mut doc = self.doc(cx)?;
        if !self.advanced {
            doc.title = self.title_input.read(cx).value().to_string();
            if let Some(i) = self.selected_block {
                if let Some(block) = doc.blocks.get_mut(i) {
                    let text = self.visual_input.read(cx).value().to_string();
                    // Tables have their own exact cell editor (no delimiter ambiguity).
                    if !matches!(
                        block.content,
                        BlockContent::Table { .. } | BlockContent::Divider
                    ) && block_text(&block.content) != text
                    {
                        edit_block_text_lossless(&mut block.content, &text)?;
                    }
                    if let BlockContent::Code { language, .. } = &mut block.content {
                        let value = self.code_language.read(cx).value().trim().to_owned();
                        *language = (!value.is_empty()).then_some(value);
                    }
                    if let BlockContent::Table { headers, rows } = &mut block.content {
                        if let Some((id, row, col)) = self
                            .table_binding
                            .as_ref()
                            .filter(|(id, _, _)| id == &block.id.to_string())
                        {
                            let _ = id;
                            let target = if *row == 0 {
                                headers.get_mut(*col)
                            } else {
                                rows.get_mut(row - 1).and_then(|r| r.get_mut(*col))
                            }
                            .context("已载入表格单元格不再存在，请重新读取")?;
                            *target = self.table_cell.read(cx).value().to_string();
                        }
                    }
                }
            }
        }
        doc.validate()?;
        Ok(doc)
    }
    fn put(
        &mut self,
        doc: &NoteDocument,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Result<()> {
        // Capture pending typed content separately from the structural command
        // (which operates on a local clone). On error neither the model,
        // selection, nor history has changed.
        let pending = self.draft(cx)?;
        let view = self.capture_view(window, cx);
        let json = if self.advanced {
            Some(serde_json::to_string_pretty(doc)?)
        } else {
            None
        };
        self.history.commit(&mut self.model, &pending, doc, view)?;
        if let Some(json) = json {
            self.input.update(cx, |i, cx| i.set_value(json, window, cx));
        }
        Ok(())
    }
    fn caret(input: &Entity<InputState>, cx: &Context<Workbench>) -> DraftCaret {
        let pos = input.read(cx).cursor_position();
        DraftCaret { line: pos.line, character: pos.character }
    }
    fn capture_view(&self, window: &Window, cx: &Context<Workbench>) -> DraftView {
        let block_id = self.selected_block
            .and_then(|i| self.model.blocks.get(i))
            .map(|b| b.id.to_string());
        let cell = self.table_binding.as_ref()
            .filter(|(id, _, _)| block_id.as_ref() == Some(id))
            .map(|(_, row, col)| DraftCell {
                row: *row, col: *col, caret: Self::caret(&self.table_cell, cx),
            });
        let focused = |input: &Entity<InputState>| input.read(cx).focus_handle(cx).is_focused(window);
        let focus = if self.advanced {
            DraftFocus::None
        } else if focused(&self.title_input) {
            DraftFocus::Title
        } else if cell.is_some() && focused(&self.table_cell) {
            DraftFocus::Cell
        } else if focused(&self.code_language) {
            DraftFocus::Code
        } else if focused(&self.visual_input) {
            DraftFocus::Visual
        } else if cell.is_some() {
            DraftFocus::Cell
        } else if self.selected_block.is_some() {
            DraftFocus::Visual
        } else {
            DraftFocus::None
        };
        DraftView {
            block_id, block_offset: self.block_offset,
            visual_caret: Self::caret(&self.visual_input, cx),
            title_caret: Self::caret(&self.title_input, cx),
            code_caret: Self::caret(&self.code_language, cx),
            cell, focus,
        }
    }
    fn refresh_editor_subscriptions(&mut self, cx: &mut Context<Workbench>) {
        // Rebinding to a different block/cell creates a fresh native input
        // entity, not set_value() (which retains GPUI's private text undo
        // stack across programmatic replacements). Native Ctrl+Z therefore
        // stays inside the current input epoch; structural buttons use this
        // typed history and never change a saved Core revision.
        self._subscriptions = [
            &self.title_input, &self.visual_input, &self.code_language, &self.table_cell
        ].into_iter().map(|input| {
            cx.subscribe(
                input,
                |this, _input, event: &gpui_component::input::InputEvent, cx| {
                    if matches!(event, gpui_component::input::InputEvent::Change)
                        && this.rich_note.as_ref().is_some_and(|e| e.model.blocks.len() <= 128)
                    {
                        cx.notify();
                    }
                },
            )
        }).collect();
    }
    fn new_title_input(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let title = self.model.title.clone();
        self.title_input = cx.new(|cx| InputState::new(window, cx).default_value(title));
    }
    fn rebind_cell(
        &mut self, binding: Option<(String, usize, usize)>, text: String,
        window: &mut Window, cx: &mut Context<Workbench>,
    ) {
        self.table_binding = binding;
        self.table_cell = cx.new(|cx| InputState::new(window, cx)
            .multi_line(true).rows(3)
            .placeholder(crate::i18n::text("ui.rich-ui.cell-content"))
            .default_value(text));
    }
    fn rebuild_bound_editors(
        &mut self,
        cell: Option<&DraftCell>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let selected = self.selected_block.and_then(|i| self.model.blocks.get(i));
        let text = selected.filter(|b| !matches!(b.content, BlockContent::Table {..} | BlockContent::Divider))
            .map(|b| block_text(&b.content)).unwrap_or_default();
        let language = selected.and_then(|b| match &b.content {
            BlockContent::Code { language, .. } => language.clone(),
            _ => None,
        }).unwrap_or_default();
        let bound = selected.and_then(|b| {
            let cell = cell?;
            let BlockContent::Table { headers, rows } = &b.content else { return None; };
            let text = if cell.row == 0 { headers.get(cell.col) } else {
                rows.get(cell.row - 1).and_then(|r| r.get(cell.col))
            }?;
            Some(((b.id.to_string(), cell.row, cell.col), text.clone()))
        });
        let row = bound.as_ref().map_or(1, |((_, r, _), _)| r + 1).to_string();
        let col = bound.as_ref().map_or(1, |((_, _, c), _)| c + 1).to_string();
        self.table_row = cx.new(|cx| InputState::new(window, cx).default_value(row));
        self.table_col = cx.new(|cx| InputState::new(window, cx).default_value(col));
        let (binding, cell_text) = bound.map_or((None, String::new()), |(b, t)| (Some(b), t));
        self.rebind_cell(binding, cell_text, window, cx);
        self.code_language = cx.new(|cx| InputState::new(window, cx)
            .placeholder(crate::i18n::text("ui.rich-ui.code-language-optional"))
            .default_value(language));
        self.visual_input = cx.new(|cx| InputState::new(window, cx)
            .multi_line(true).rows(6)
            .placeholder(crate::i18n::text("ui.rich-ui.edit-current-block-text"))
            .default_value(text));
        self.refresh_editor_subscriptions(cx);
    }
    fn visible_text_editor(&self) -> bool {
        self.selected_block.and_then(|i| self.model.blocks.get(i))
            .is_some_and(|b| !matches!(b.content, BlockContent::Table { .. } | BlockContent::Divider))
    }
    fn focus_restored_field(&self, focus: DraftFocus, window: &mut Window, cx: &mut Context<Workbench>) {
        let input = match focus {
            DraftFocus::Title => Some(&self.title_input),
            DraftFocus::Code if self.selected_block.and_then(|i| self.model.blocks.get(i))
                .is_some_and(|b| matches!(b.content, BlockContent::Code { .. })) => Some(&self.code_language),
            DraftFocus::Cell if self.table_binding.is_some() => Some(&self.table_cell),
            _ if self.visible_text_editor() => Some(&self.visual_input),
            _ if self.selected_block.and_then(|i| self.model.blocks.get(i))
                .is_some_and(|b| matches!(b.content, BlockContent::Table { .. })) => Some(&self.table_row),
            _ => Some(&self.title_input),
        };
        if let Some(input) = input {
            input.update(cx, |s, cx| s.focus(window, cx));
        }
    }
    fn set_caret(input: &Entity<InputState>, caret: DraftCaret, window: &mut Window, cx: &mut Context<Workbench>) {
        // Pinned GPUI-component exposes caret Position but no public setter
        // for a full oriented selection range. Restore the exact saved
        // cursor endpoint, not IME/marked ranges or private fields.
        input.update(cx, |s, cx| {
            s.set_cursor_position(gpui_component::input::Position::new(caret.line, caret.character), window, cx)
        });
    }
    fn restore_view(&mut self, view: DraftView, window: &mut Window, cx: &mut Context<Workbench>) {
        self.selected_block = view.block_id.as_ref().and_then(|id| self.model.blocks.iter()
            .position(|b| &b.id.to_string() == id));
        self.block_offset = view.block_offset.min(self.model.blocks.len().saturating_sub(1));
        self.new_title_input(window, cx);
        self.rebuild_bound_editors(view.cell.as_ref(), window, cx);
        Self::set_caret(&self.title_input, view.title_caret, window, cx);
        if self.visible_text_editor() {
            Self::set_caret(&self.visual_input, view.visual_caret, window, cx);
        }
        if self.selected_block.and_then(|i| self.model.blocks.get(i))
            .is_some_and(|b| matches!(b.content, BlockContent::Code { .. })) {
            Self::set_caret(&self.code_language, view.code_caret, window, cx);
        }
        if let Some(cell) = view.cell.as_ref().filter(|_| self.table_binding.is_some()) {
            Self::set_caret(&self.table_cell, cell.caret, window, cx);
        }
        self.focus_restored_field(view.focus, window, cx);
        let view = self.capture_view(window, cx);
        self.history.remember_view(view);
    }
    fn synchronize_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Workbench>,
        focus: bool,
    ) {
        self.rebuild_bound_editors(None, window, cx);
        if let Some(i) = self.selected_block {
            self.block_offset = i / 48 * 48;
        }
        if focus { self.focus_restored_field(DraftFocus::Visual, window, cx); }
        let view = self.capture_view(window, cx);
        self.history.remember_view(view);
    }
    fn select_after_insert(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.selected_block = Some(index);
        self.synchronize_selected(window, cx, true);
    }
    fn history_step(
        &mut self,
        redo: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Result<()> {
        anyhow::ensure!(!self.advanced, "请在可视编辑模式使用结构级撤销");
        let pending = self.draft(cx)?;
        let view = self.capture_view(window, cx);
        let restored = self.history.step(&mut self.model, &pending, view, redo)?;
        self.restore_view(restored, window, cx);
        Ok(())
    }

}

fn styled_inline(parts: &[Inline]) -> Div {
    let mut text = String::new();
    let mut highlights = vec![];
    for part in parts {
        let start = text.len();
        text.push_str(inline_text(part));
        let end = text.len();
        if start == end {
            continue;
        }
        let marks = part.marks();
        let link = inline_reference(part);
        let code = matches!(inline_base(part), Inline::Code { .. });
        if marks.is_empty() && !link && !code {
            continue;
        }
        let style = gpui::HighlightStyle {
            font_weight: marks.bold.then_some(gpui::FontWeight::BOLD),
            font_style: marks.italic.then_some(gpui::FontStyle::Italic),
            background_color: code.then(|| rgb(0xE9EDF1).into()),
            color: link.then(|| rgb(ACCENT).into()),
            underline: (link || marks.underline).then_some(gpui::UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            }),
            strikethrough: marks.strikethrough.then_some(gpui::StrikethroughStyle {
                thickness: px(1.),
                color: None,
            }),
            ..Default::default()
        };
        highlights.push((start..end, style));
    }
    div()
        .w_full()
        .min_w_0()
        .child(gpui::StyledText::new(text).with_highlights(highlights))
}
fn styled_block(block: &BlockContent) -> Div {
    match block {
        BlockContent::Paragraph { content } => styled_inline(content),
        BlockContent::Heading { level, content } => styled_inline(content)
            .text_size(px((24. - *level as f32 * 2.).max(14.)))
            .font_weight(gpui::FontWeight::BOLD),
        BlockContent::Quote { content, .. } => styled_inline(content)
            .pl_3()
            .border_l_2()
            .border_color(rgb(BORDER))
            .italic(),
        BlockContent::Bulleted { items } | BlockContent::Numbered { items } => div()
            .flex()
            .flex_col()
            .gap_1()
            .children(items.iter().enumerate().map(|(i, item)| {
                div()
                    .flex()
                    .gap_2()
                    .child(if matches!(block, BlockContent::Numbered { .. }) {
                        format!("{}.", i + 1)
                    } else {
                        "•".into()
                    })
                    .child(styled_inline(item))
            })),
        BlockContent::Task { done, content } => div()
            .flex()
            .gap_1()
            .child(if *done { "☑" } else { "☐" })
            .child(styled_inline(content)),
        BlockContent::Code { text, .. } => div()
            .bg(rgb(0xE9EDF1))
            .p_2()
            .font_family("monospace")
            .child(text.clone()),
        BlockContent::Formula { latex } => div()
            .bg(rgb(0xF2F6F8))
            .p_2()
            .font_family("monospace")
            .child(format!("LaTeX: {latex}")),
        BlockContent::Table { headers, rows } => div().flex().flex_col().gap_1().children(
            std::iter::once(headers)
                .chain(rows)
                .enumerate()
                .map(|(i, row)| {
                    div().flex().children(row.iter().map(|cell| {
                        let el = div()
                            .flex_1()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .p_1()
                            .child(cell.clone());
                        if i == 0 {
                            el.font_weight(gpui::FontWeight::BOLD)
                        } else {
                            el
                        }
                    }))
                }),
        ),
        BlockContent::Image { alt, .. } => div().child(muted(crate::i18n::format_text("dynamic.note.image-resource",&[("alt",format!("{alt}"))]))),
        BlockContent::Reference { source } => div()
            .text_color(rgb(ACCENT))
            .child(crate::i18n::format_text("dynamic.note.source",&[("label",format!("{}",source.label))])),
        BlockContent::Divider => div().border_b_1().border_color(rgb(BORDER)),
        BlockContent::ImportedMarkup { format, source } => div()
            .font_family("monospace")
            .child(format!("{format}: {source}")),
    }
}
fn block_label(block: &BlockContent) -> &'static str {
    match block {
        BlockContent::Paragraph { .. } => "段落",
        BlockContent::Heading { .. } => "标题",
        BlockContent::Quote { .. } => "引用",
        BlockContent::Bulleted { .. } => "项目列表",
        BlockContent::Numbered { .. } => "编号列表",
        BlockContent::Task { done, .. } => {
            if *done {
                "☑ 任务"
            } else {
                "☐ 任务"
            }
        }
        BlockContent::Code { .. } => "代码",
        BlockContent::Formula { .. } => "公式",
        BlockContent::Table { .. } => "表格",
        BlockContent::Image { .. } => "图片",
        BlockContent::Reference { .. } => "来源",
        BlockContent::Divider => "分隔线",
        BlockContent::ImportedMarkup { .. } => "原始标记",
    }
}
impl Workbench {
    pub fn open_rich_note(
        &mut self,
        existing: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.rich_note.is_none(), "请先保存或取消当前结构化笔记");
        let id = self.selected_id()?;
        let doc = if let Some(note) = &existing {
            serde_json::from_value(
                self.lib()?
                    .load_note_document(&id, note)?
                    .context("没有结构化笔记")?,
            )?
        } else {
            let mut doc = NoteDocument::new("研究笔记");
            doc.blocks.push(NoteBlock::paragraph(""));
            doc
        };
        let json = serde_json::to_string_pretty(&doc)?;
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(24)
                .default_value(json)
        });
        let visual_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(6)
                .placeholder(crate::i18n::text("ui.rich-ui.edit-current-block-text"))
        });
        let title_input = cx.new(|cx| InputState::new(window, cx).default_value(doc.title.clone()));
        let link_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.rich-ui.link-url-for-selected-text")));
        let history = DraftHistory::new(&doc, existing.is_some());
        self.rich_note = Some(RichEditor {
            unit_id: id,
            id: doc.note_id.to_string(),
            existing,
            revision: doc.revision,
            model: doc.clone(),
            history,
            table_row: cx.new(|cx| InputState::new(window, cx).default_value("1")),
            table_col: cx.new(|cx| InputState::new(window, cx).default_value("1")),
            table_binding: None,
            table_cell: cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(true)
                    .rows(3)
                    .placeholder(crate::i18n::text("ui.rich-ui.cell-content"))
            }),
            code_language: cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::text("ui.rich-ui.code-language-optional"))),
            input,
            visual_input,
            link_input,
            title_input,
            selected_block: (!doc.blocks.is_empty()).then_some(0),
            block_offset: 0,
            advanced: false,
            show_markdown: false,
            resources: vec![],
            resource_temp: None,
            image_previews: Default::default(),
            _subscriptions: vec![],
        });
        self.rich_visible = true;
        if let Some(editor) = self.rich_note.as_mut() {
            editor.synchronize_selected(window, cx, true);
        }
        Ok(())
    }
    pub fn open_plain_as_rich(
        &mut self,
        note_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let item = self.item.as_ref().context("未选择文献")?;
        let note = item
            .notes
            .iter()
            .find(|n| n.id == note_id && n.document.is_none())
            .context("纯文本笔记不存在")?;
        let text = note.text.clone();
        self.open_rich_note(None, window, cx)?;
        let editor = self.rich_note.as_mut().context("未打开新笔记")?;
        editor.model.title = "原笔记文本副本".into();
        editor.model.blocks = vec![NoteBlock::paragraph(text)];
        editor.history = DraftHistory::new(&editor.model, false);
        editor.new_title_input(window, cx);
        editor.selected_block = Some(0);
        editor.synchronize_selected(window, cx, true);
        Ok(())
    }
    pub fn switch_rich_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待当前后台写任务");
        let editor = self.rich_note.as_mut().context("未打开笔记")?;
        let doc = editor.draft(cx)?;
        if editor.advanced {
            editor.put(&doc, window, cx)?;
            editor.advanced = false;
            editor.new_title_input(window, cx);
            editor.selected_block = (!doc.blocks.is_empty()).then_some(0);
            editor.synchronize_selected(window, cx, true);
        } else {
            editor.put(&doc, window, cx)?;
            let json = serde_json::to_string_pretty(&doc)?;
            editor.input = cx.new(|cx| InputState::new(window, cx)
                .multi_line(true).rows(24).default_value(json));
            editor.input.update(cx, |s, cx| s.focus(window, cx));
            editor.advanced = true;
            editor.selected_block = None;
        }
        Ok(())
    }
    pub fn undo_rich_draft(
        &mut self,
        redo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待当前后台写任务");
        self.rich_note
            .as_mut()
            .context("没有笔记草稿")?
            .history_step(redo, window, cx)
    }
    pub fn save_rich_note(&mut self, close: bool, cx: &mut Context<Self>) -> Result<()> {
        let e = self.rich_note.as_ref().context("未打开笔记")?;
        let id = e.unit_id.clone();
        anyhow::ensure!(close || !e.advanced, "高级 JSON 模式请使用保存关闭");
        let mut doc = e.draft(cx)?;
        if !e.advanced {
            doc.title = e.title_input.read(cx).value().to_string();
        }
        let rev = e.revision;
        doc.revision = rev.checked_add(1).context("修订超限")?;
        let markdown = doc.to_markdown()?;
        let value = serde_json::to_value(&doc)?;
        let referenced: std::collections::BTreeSet<_> = doc
            .blocks
            .iter()
            .filter_map(|b| {
                if let BlockContent::Image { resource_id, .. } = &b.content {
                    Some(resource_id.as_str())
                } else {
                    None
                }
            })
            .collect();
        let resources = e
            .resources
            .iter()
            .filter(|r| referenced.contains(r.resource_id.as_str()))
            .map(|r| litshop_core::NoteResourceInput {
                resource_id: r.resource_id.clone(),
                path: r.path.clone(),
            })
            .collect::<Vec<_>>();
        let existing = e.existing.clone();
        let keep_temp = e.resource_temp.clone();
        self.start_job(
            crate::i18n::text("reader-label.note.commit-job"),
            false,
            move |lib, _| {
                let _resource_guard = keep_temp;
                if let Some(note_id) = existing {
                    lib.update_structured_note(&id, &note_id, rev, &value, &markdown, &resources)?;
                } else {
                    lib.add_structured_note(&id, &value, &markdown, &resources)?;
                }
                Ok(jobs::Outcome {
                    message: crate::i18n::text("reader-label.note.saved-result").into(),
                    close_rich_note: close,
                    rich_saved: (!close).then_some(doc),
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn pick_rich_path(&mut self,request:crate::file_picker::Request,window:&mut Window,cx:&mut Context<Self>,
        finish:impl FnOnce(&mut Self,PathBuf,&mut Window,&mut Context<Self>)->Result<()>+'static)->Result<()>{
        let e=self.rich_note.as_ref().context("未打开笔记")?;
        let identity=(e.unit_id.clone(),e.id.clone(),e.revision,e.advanced,e.selected_block,serde_json::to_vec(&e.draft(cx)?)?);
        self.pick_path(request,window,cx,move|this,path,window,cx|{
            let e=this.rich_note.as_ref().context("Note draft closed while choosing a file")?;
            let now=(e.unit_id.clone(),e.id.clone(),e.revision,e.advanced,e.selected_block,serde_json::to_vec(&e.draft(cx)?)?);
            anyhow::ensure!(this.rich_visible&&now==identity&&this.job.is_none(),"Note draft changed while choosing a file; retry");
            finish(this,path,window,cx)
        })
    }
    fn append_rich_image(&mut self,path:PathBuf,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.job.is_none(),"等待保存完成");
        let e=self.rich_note.as_mut().context("未打开笔记")?;
        anyhow::ensure!(!e.advanced,"请返回可视编辑模式");
        let mut doc=e.draft(cx)?;
        let insert_at=e.selected_block.map(|i|i+1).unwrap_or(doc.blocks.len()).min(doc.blocks.len());
        let meta = std::fs::symlink_metadata(&path)?;
        anyhow::ensure!(
            meta.is_file()
                && !meta.file_type().is_symlink()
                && meta.len() <= 16 * 1024 * 1024,
            "笔记图片需为普通文件，最大 16 MiB"
        );
        let temp = if let Some(dir) = e.resource_temp.as_ref() {
            dir.clone()
        } else {
            let dir = Arc::new(tempfile::tempdir()?);
            e.resource_temp = Some(dir.clone());
            dir
        };
        let mut block = NoteBlock::paragraph("");
        let resource_id = block.id.to_string();
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("bin");
        let frozen = temp.path().join(format!("{resource_id}.{ext}"));
        let size = std::fs::copy(&path, &frozen)?;
        anyhow::ensure!(size <= 16 * 1024 * 1024, "图片复制期间超出大小限制");

        block.content = BlockContent::Image {
            source: None,
            resource_id: resource_id.clone(),
            alt: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        };
        doc.blocks.insert(insert_at, block);
        e.put(&doc, window, cx)?;
        e.resources.push(litshop_core::NoteResourceInput {
            resource_id,
            path: frozen,
        });
        e.select_after_insert(insert_at, window, cx);
        Ok(())
    }
    fn append_rich_template(
        &mut self,
        kind: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if kind==9 {
            let request=crate::file_picker::Request::file().title(crate::i18n::text("dialog.rich-ui.choose-note-images-to-save-as-independent-resources")).filter("图片",&["png","jpg","jpeg","gif","webp"]);
            return self.pick_rich_path(request,window,cx,|this,path,window,cx|this.append_rich_image(path,window,cx));
        }
        anyhow::ensure!(self.job.is_none(), "等待保存完成");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        anyhow::ensure!(!e.advanced, "请返回可视编辑模式");
        let mut doc = e.draft(cx)?;
        let insert_at = e
            .selected_block
            .map(|i| i + 1)
            .unwrap_or(doc.blocks.len())
            .min(doc.blocks.len());
        let inline = || {
            vec![Inline::Text {
                text: String::new(),
            }]
        };
        let content = match kind {
            0 => BlockContent::Paragraph { content: inline() },
            1 => BlockContent::Heading {
                level: 2,
                content: inline(),
            },
            2 => BlockContent::Quote {
                content: inline(),
                source: None,
            },
            3 => BlockContent::Task {
                done: false,
                content: inline(),
            },
            4 => BlockContent::Code {
                language: None,
                text: String::new(),
            },
            5 => BlockContent::Formula {
                latex: String::new(),
            },
            6 => BlockContent::Table {
                headers: vec!["列".into()],
                rows: vec![vec!["内容".into()]],
            },
            7 => BlockContent::Bulleted {
                items: vec![inline()],
            },
            8 => BlockContent::Divider,
            10 | 12 | 13 => {
                let (source, quote) = if let Some(p) = self.publication.as_ref() {
                    let mut source =
                        SourceLink::new(p.unit_id.clone(), format!("{} / 章节 {}", p.name, p.page));
                    source.attachment_id = Some(p.attachment_id.clone());
                    source.attachment_version = Some(p.version);
                    source.chapter = Some(p.page);
                    source.fragment = p.current_fragment();
                    (source, String::new())
                } else if let Some(media) = self.media.as_ref() {
                    let l = media.location();
                    let ms = match l.cursor {
                        reader_tabs::Cursor::Media { time_ms } => time_ms,
                        _ => 0,
                    };
                    let mut source = SourceLink::new(
                        l.unit,
                        format!("{} · {:.2} 秒", l.title, ms as f64 / 1000.),
                    );
                    source.attachment_id = Some(l.attachment);
                    source.attachment_version = Some(l.version);
                    source.timestamp_ms = Some(ms);
                    (source, String::new())
                } else {
                    let reader = self
                        .reader
                        .as_ref()
                        .context("请先打开 PDF、HTML、EPUB 或媒体资料")?;
                    let mut source = SourceLink::new(
                        reader.source.unit_id.clone(),
                        format!("{} p.{}", reader.source.display_name, reader.page),
                    );
                    source.attachment_id = Some(reader.source.attachment_id.clone());
                    source.attachment_version = Some(reader.source.attachment_version);
                    source.delta_id = reader.source.delta_id.clone();
                    source.page = Some(reader.page);
                    source.anchor = reader.selection.map(|rect| litshop_pdf::PdfAnchor {
                        page: reader.page,
                        rect,
                        rects: reader.selection_rects.clone(),
                        quote: Some(reader.selected_text.clone()),
                        prefix: None,
                        suffix: None,
                    });
                    (source, reader.selected_text.clone())
                };
                if kind == 13 {
                    BlockContent::Paragraph {content:vec![Inline::Citation{source}]}
                } else if kind == 12 && !quote.is_empty() {
                    BlockContent::Quote {
                        content: vec![Inline::Text { text: quote }],
                        source: Some(source),
                    }
                } else {
                    BlockContent::Reference { source }
                }
            }
            11 => BlockContent::Numbered {
                items: vec![inline()],
            },
            _ => return Err(anyhow!("无效模板")),
        };
        doc.blocks.insert(insert_at, NoteBlock::new(content));
        e.put(&doc, window, cx)?;
        e.select_after_insert(insert_at, window, cx);
        Ok(())
    }
    fn select_rich_block(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待后台写任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        let doc = e.draft(cx)?;
        anyhow::ensure!(index < doc.blocks.len(), "块不存在");
        e.put(&doc, window, cx)?;
        e.selected_block = Some(index);
        e.synchronize_selected(window, cx, true);
        Ok(())
    }
    pub fn edit_rich_block(
        &mut self,
        op: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待后台写任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        anyhow::ensure!(!e.advanced, "请返回可视编辑");
        let Some(i) = e.selected_block else {
            return Err(anyhow!("请先选择块"));
        };
        let mut doc = e.draft(cx)?;
        anyhow::ensure!(i < doc.blocks.len(), "块不存在");
        let mut selected_after = Some(i);
        match op {
            0 => {}
            11 | 12 | 13 => {
                let level = op - 10;
                let content = match &doc.blocks[i].content {
                    BlockContent::Paragraph { content } | BlockContent::Heading { content, .. } => {
                        content.clone()
                    }
                    _ => return Err(anyhow!("请选择段落或标题")),
                };
                doc.blocks[i].content = BlockContent::Heading { level, content };
            }
            14 => {
                let content = match &doc.blocks[i].content {
                    BlockContent::Heading { content, .. } | BlockContent::Paragraph { content } => {
                        content.clone()
                    }
                    _ => return Err(anyhow!("请选择标题或段落")),
                };
                doc.blocks[i].content = BlockContent::Paragraph { content };
            }
            4 => {
                if i > 0 {
                    doc.blocks.swap(i, i - 1);
                    selected_after = Some(i - 1);
                }
            }
            5 => {
                if i + 1 < doc.blocks.len() {
                    doc.blocks.swap(i, i + 1);
                    selected_after = Some(i + 1);
                }
            }
            6 => {
                if MessageDialog::new()
                    .set_title(crate::i18n::text("dialog.rich-ui.delete-the-selected-draft-note-block"))
                    .set_buttons(MessageButtons::YesNo)
                    .show()
                    != MessageDialogResult::Yes
                {
                    return Ok(());
                }
                doc.blocks.remove(i);
                selected_after = None;
            }
            7 => {
                if let BlockContent::Task { done, .. } = &mut doc.blocks[i].content {
                    *done = !*done;
                } else {
                    return Err(anyhow!("请选择任务块"));
                }
            }
            1 | 2 | 3 | 8 | 9 | 15 | 16 => {
                let text = e.visual_input.read(cx).value().to_string();
                let selected = e
                    .visual_input
                    .update(cx, |s, cx| {
                        gpui::EntityInputHandler::selected_text_range(s, true, window, cx)
                    })
                    .map(|s| s.range)
                    .filter(|r| r.start < r.end)
                    .unwrap_or_else(|| 0..text.encode_utf16().count());
                let url = e.link_input.read(cx).value().trim().to_owned();
                if op == 8 {
                    anyhow::ensure!(!url.is_empty(), "在 URL 字段填写链接地址");
                }
                mark_selected_inline(&mut doc.blocks[i].content, selected, op, &url)?;
            }
            _ => return Err(anyhow!("未知编辑操作")),
        }
        doc.validate()?;
        e.put(&doc, window, cx)?;
        e.selected_block = selected_after;
        e.synchronize_selected(window, cx, true);
        Ok(())
    }
    fn table_cell_action(
        &mut self,
        op: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待当前写任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        let i = e.selected_block.context("请选择表格")?;
        let mut doc = e.draft(cx)?;
        let block = doc.blocks.get_mut(i).context("块不存在")?;
        let block_id = block.id.to_string();
        let BlockContent::Table { headers, rows } = &mut block.content else {
            return Err(anyhow!("请选择表格"));
        };
        let row = e
            .table_row
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .context("行号从 1 开始（第 1 行为表头）")?;
        let col = e
            .table_col
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .context("列号从 1 开始")?;
        let row_index = row.checked_sub(1).context("行号从 1 开始")?;
        let col_index = col.checked_sub(1).context("列号从 1 开始")?;
        match op {
            0 => {
                let cell = if row_index == 0 {
                    headers.get(col_index)
                } else {
                    rows.get(row_index - 1).and_then(|r| r.get(col_index))
                }
                .context("该单元格不存在")?
                .clone();
                e.put(&doc, window, cx)?;
                e.rebind_cell(Some((block_id, row_index, col_index)), cell, window, cx);
                e.refresh_editor_subscriptions(cx);
                e.table_cell.update(cx, |s, cx| s.focus(window, cx));
                let view = e.capture_view(window, cx);
                e.history.remember_view(view);
                return Ok(());
            }
            1 => {
                anyhow::ensure!(
                    e.table_binding
                        .as_ref()
                        .is_some_and(|(id, _, _)| id == &block_id),
                    "请先读取一个具体的单元格"
                ); /* draft() applied the bound cell exactly */
            }
            2 => rows.push(vec![String::new(); headers.len()]),
            3 => {
                headers.push("新列".into());
                for row in rows.iter_mut() {
                    row.push(String::new())
                }
            }
            4 => {
                anyhow::ensure!(
                    row_index > 0 && row_index <= rows.len(),
                    "表头不能删除或行号超出范围"
                );
                if MessageDialog::new()
                    .set_title(crate::i18n::text("dialog.rich-ui.delete-the-entire-draft-table-row"))
                    .set_buttons(MessageButtons::YesNo)
                    .show()
                    != MessageDialogResult::Yes
                {
                    return Ok(());
                }
                rows.remove(row_index - 1);
            }
            5 => {
                anyhow::ensure!(
                    headers.len() > 1 && col_index < headers.len(),
                    "必须保留至少一列"
                );
                if MessageDialog::new()
                    .set_title(crate::i18n::text("dialog.rich-ui.delete-the-entire-draft-table-column"))
                    .set_buttons(MessageButtons::YesNo)
                    .show()
                    != MessageDialogResult::Yes
                {
                    return Ok(());
                }
                headers.remove(col_index);
                for row in rows.iter_mut() {
                    row.remove(col_index);
                }
            }
            _ => return Err(anyhow!("未知表格操作")),
        }
        e.put(&doc, window, cx)?;
        if op >= 2 {
            e.rebind_cell(None, String::new(), window, cx);
            e.refresh_editor_subscriptions(cx);
            let view = e.capture_view(window, cx);
                e.history.remember_view(view);
        }
        Ok(())
    }
    fn save_code_language(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待后台写任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        let mut doc = e.draft(cx)?;
        let i = e.selected_block.context("请选择代码块")?;
        let BlockContent::Code { language, .. } = &mut doc.blocks[i].content else {
            return Err(anyhow!("请选择代码块"));
        };
        let value = e.code_language.read(cx).value().trim().to_owned();
        *language = (!value.is_empty()).then_some(value);
        e.put(&doc, window, cx)
    }
    fn list_item_action(
        &mut self,
        remove: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待后台任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        let mut doc = e.draft(cx)?;
        let i = e.selected_block.context("请选择列表")?;
        let items = match &mut doc.blocks[i].content {
            BlockContent::Bulleted { items } | BlockContent::Numbered { items } => items,
            _ => return Err(anyhow!("请选择列表")),
        };
        if remove {
            anyhow::ensure!(items.len() > 1, "列表至少保留一个条目");
            if MessageDialog::new()
                .set_title(crate::i18n::text("dialog.rich-ui.delete-the-last-draft-list-item"))
                .set_description(crate::i18n::text("dialog.rich-ui.formatting-and-source-information-remain-in-draft-history-previou"))
                .set_buttons(MessageButtons::YesNo)
                .show()
                != MessageDialogResult::Yes
            {
                return Ok(());
            }
            items.pop();
        } else {
            items.push(vec![Inline::Text {
                text: String::new(),
            }]);
        }
        e.put(&doc, window, cx)?;
        e.synchronize_selected(window, cx, true);
        Ok(())
    }
    pub fn split_rich_paragraph(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待后台任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        anyhow::ensure!(!e.advanced, "仅可视编辑可拆分段落");
        let mut doc = e.draft(cx)?;
        let i = e.selected_block.context("请选择段落")?;
        let caret = e
            .visual_input
            .update(cx, |s, cx| {
                gpui::EntityInputHandler::selected_text_range(s, true, window, cx)
            })
            .map(|s| s.range)
            .context("未找到编辑光标")?;
        anyhow::ensure!(
            caret.start == caret.end,
            "请将光标置于拆分位置（不要选中文字）"
        );
        let parts = match &mut doc.blocks[i].content {
            BlockContent::Paragraph { content } | BlockContent::Heading { content, .. } => content,
            _ => return Err(anyhow!("只可拆分标题或段落")),
        };
        let plain = parts.iter().map(inline_text).collect::<Vec<_>>().join("");
        let split = utf16_to_byte(&plain, caret.start).context("光标不在字符边界")?;
        let mut left = vec![];
        let mut right = vec![];
        let mut offset = 0;
        for part in parts.iter() {
            let text = inline_text(part);
            let end = offset + text.len();
            if end <= split {
                left.push(part.clone());
            } else if offset >= split {
                right.push(part.clone());
            } else {
                anyhow::ensure!(!inline_reference(part), "不能在链接或来源中间拆分");
                let cut = split - offset;
                left.push(piece(part, text[..cut].to_owned())?);
                right.push(piece(part, text[cut..].to_owned())?);
            }
            offset = end;
        }
        *parts = compact_inline(left);
        doc.blocks.insert(
            i + 1,
            NoteBlock::new(BlockContent::Paragraph {
                content: compact_inline(right),
            }),
        );
        e.put(&doc, window, cx)?;
        e.select_after_insert(i + 1, window, cx);
        Ok(())
    }
    fn merge_rich_paragraph(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待后台写任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        let mut doc = e.draft(cx)?;
        let i = e.selected_block.context("请选择要合并的段落")?;
        anyhow::ensure!(i > 0, "没有前一个段落");
        let before = i - 1;
        let parts = match (&doc.blocks[before].content, &doc.blocks[i].content) {
            (BlockContent::Paragraph { content: a }, BlockContent::Paragraph { content: b }) => {
                let mut v = a.clone();
                v.extend(b.clone());
                compact_inline(v)
            }
            _ => return Err(anyhow!("仅可合并两个相邻段落，以保留其他块类型")),
        };
        if MessageDialog::new()
            .set_title(crate::i18n::text("dialog.rich-ui.merge-into-the-preceding-paragraph"))
            .set_description(crate::i18n::text("dialog.rich-ui.the-preceding-paragraph-keeps-its-id-the-merged-paragraph-s-id-an"))
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        doc.blocks[before].content = BlockContent::Paragraph { content: parts };
        doc.blocks.remove(i);
        e.put(&doc, window, cx)?;
        e.select_after_insert(before, window, cx);
        Ok(())
    }
    fn detach_selected_reference(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "等待后台任务");
        let e = self.rich_note.as_mut().context("未打开笔记")?;
        let mut doc = e.draft(cx)?;
        let i = e.selected_block.context("请选择文本块")?;
        let selected = e
            .visual_input
            .update(cx, |s, cx| {
                gpui::EntityInputHandler::selected_text_range(s, true, window, cx)
            })
            .map(|s| s.range)
            .filter(|r| r.start < r.end)
            .context("选中完整链接或来源的标签")?;
        let parts = match &mut doc.blocks[i].content {
            BlockContent::Paragraph { content }
            | BlockContent::Heading { content, .. }
            | BlockContent::Quote { content, .. }
            | BlockContent::Task { content, .. } => content,
            _ => return Err(anyhow!("请选择支持内联链接的文字块")),
        };
        let plain = parts.iter().map(inline_text).collect::<Vec<_>>().join("");
        let start = utf16_to_byte(&plain, selected.start).context("选区边界无效")?;
        let end = utf16_to_byte(&plain, selected.end).context("选区边界无效")?;
        let mut offset = 0;
        let mut changed = 0;
        let mut updated = parts.clone();
        for part in &mut updated {
            let text = inline_text(part);
            let limit = offset + text.len();
            if start < limit && end > offset && inline_reference(part) {
                anyhow::ensure!(
                    start <= offset && end >= limit,
                    "必须完整选中链接或来源标签"
                );
                let text = text.to_owned();
                *part = Inline::Text { text }.set_marks(part.marks());
                changed += 1;
            }
            offset = limit;
        }
        anyhow::ensure!(changed > 0, "选区内没有完整链接/来源");
        if MessageDialog::new()
            .set_title(crate::i18n::text("dialog.rich-ui.remove-link-or-source-metadata-from-the-selection"))
            .set_description(crate::i18n::text("dialog.rich-ui.keep-the-visible-text-only-original-links-or-sources-remain-in-dr"))
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        *parts = compact_inline(updated);
        e.put(&doc, window, cx)?;
        e.synchronize_selected(window, cx, true);
        Ok(())
    }
    fn preview_note_image(&mut self, resource_id: String, cx: &mut Context<Self>) -> Result<()> {
        let e = self.rich_note.as_ref().context("没有笔记草稿")?;
        let note = e.id.clone();
        let old = e.existing.clone();
        let unit = e.unit_id.clone();
        let pending = e
            .resources
            .iter()
            .find(|r| r.resource_id == resource_id)
            .map(|r| r.path.clone());
        let guard = e.resource_temp.clone();
        self.start_job(
            crate::i18n::text("reader-label.note.image-job"),
            false,
            move |lib, _| {
                let _guard = guard;
                let path = if let Some(p) = pending {
                    p
                } else {
                    lib.note_resource_path(&unit, &old.context("尚无保存资源")?, &resource_id)?
                };
                let meta = std::fs::symlink_metadata(&path)?;
                anyhow::ensure!(
                    meta.is_file()
                        && !meta.file_type().is_symlink()
                        && meta.len() <= 16 * 1024 * 1024,
                    "图片资源超出安全限额"
                );
                let mut decoder = image::ImageReader::open(path)?.with_guessed_format()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(8192);
                limits.max_alloc = Some(48 * 1024 * 1024);
                decoder.limits(limits);
                let image = decoder.decode()?.thumbnail(720, 500).to_rgba8();
                let mut reply = reader::PageReply {
                    page: 1,
                    pages: 1,
                    width: image.width(),
                    height: image.height(),
                    rgba: image.into_raw(),
                    text: String::new(),
                };
                let preview = reader::PageImage::from_reply(&mut reply)?;
                Ok(jobs::Outcome {
                    note_image: Some((note, resource_id, preview)),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn export_rich_html(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let request=crate::file_picker::Request::save().title(crate::i18n::text("dialog.rich-ui.export-a-self-contained-static-html-note-no-remote-requests-or-sc")).filter("HTML",&["html"]).name("note.html");
        self.pick_rich_path(request,window,cx,|this,path,_,cx|this.export_rich_html_at(path,cx))
    }
    fn export_rich_html_at(&mut self,path:PathBuf,cx:&mut Context<Self>)->Result<()>{
        let e = self.rich_note.as_ref().context("未打开笔记")?;
        let doc = e.draft(cx)?;
        let old = e.existing.clone();
        let unit = e.unit_id.clone();
        let pending = e
            .resources
            .iter()
            .map(|r| (r.resource_id.clone(), r.path.clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let guard = e.resource_temp.clone();
        anyhow::ensure!(!path.exists(), "拒绝覆盖已有文件");
        let parent = path.parent().context("没有导出父目录")?.canonicalize()?;
        anyhow::ensure!(
            !parent.starts_with(self.root.join("units").canonicalize()?),
            "不得写入不可变文献目录"
        );
        self.start_job(
            crate::i18n::text("reader-label.note.html-job"),
            false,
            move |lib, _| {
                let _guard = guard;
                let html = doc.to_html_with_resources(|id| {
                    let path = if let Some(path) = pending.get(id) {
                        path.clone()
                    } else {
                        lib.note_resource_path(
                            &unit,
                            old.as_deref().context("缺少已保存笔记资源")?,
                            id,
                        )?
                    };
                    let meta = std::fs::symlink_metadata(&path)?;
                    anyhow::ensure!(
                        meta.is_file()
                            && !meta.file_type().is_symlink()
                            && meta.len() <= 16 * 1024 * 1024,
                        "图片资源超出安全限额"
                    );
                    use std::io::Read;
                    let mut bytes = vec![];
                    std::fs::File::open(path)?
                        .take(16 * 1024 * 1024 + 1)
                        .read_to_end(&mut bytes)?;
                    anyhow::ensure!(bytes.len() <= 16 * 1024 * 1024, "图片资源读入超出限额");
                    Ok(bytes)
                })?;
                use std::io::Write;
                let mut out = tempfile::NamedTempFile::new_in(&parent)?;
                out.write_all(html.as_bytes())?;
                out.as_file().sync_all()?;
                out.persist_noclobber(&path)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text("dynamic.note.html-exported",&[("path",crate::path_display::visible_path(&path))]),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn jump_note_source(&mut self, mut source: SourceLink, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "后台任务正在执行");
        let item = self.lib()?.load(&source.unit_id)?;
        if let Some(block_id) = source.block_id {
            if source.attachment_id.is_none() && source.annotation_id.is_none() {
                let unit = item.id.clone();
                self.start_job(
                    crate::i18n::text("reader-label.note.source-job"),
                    false,
                    move |lib, _| {
                        let m = lib.load(&unit)?;
                        let mut found = vec![];
                        for note in m.notes.iter().filter(|n| n.document.is_some()) {
                            let Some(value) = lib.load_note_document(&unit, &note.id)? else {
                                continue;
                            };
                            let doc: NoteDocument = serde_json::from_value(value)?;
                            if let Some(block) = doc.blocks.into_iter().find(|b| b.id == block_id) {
                                found.push(NoteSourceView {
                                    unit_id: unit.clone(),
                                    note_id: note.id.clone(),
                                    title: doc.title,
                                    revision: doc.revision,
                                    unit_revision: m.revision,
                                    block,
                                });
                            }
                        }
                        anyhow::ensure!(
                            found.len() == 1,
                            "当前修订未唯一找到来源块；请查看来源文献的笔记历史，不自动替换来源"
                        );
                        Ok(jobs::Outcome {
                            note_source: found.pop(),
                            skip_refresh: true,
                            message: crate::i18n::text("reader-label.note.located-result").into(),
                            ..Default::default()
                        })
                    },
                    cx,
                )?;
                return Ok(());
            }
        }
        if let (Some(revision),Some(annotation_id),Some(annotation_sha),Some(source_sha))=(source.unit_revision,source.annotation_id.as_ref(),source.annotation_sha256.as_ref(),source.source_sha256.as_ref()){
            let historical=self.lib()?.load_revision(&source.unit_id,revision)?;
            let annotation=self.lib()?.verify_historical_annotation_receipt(&source.unit_id,revision,annotation_id,annotation_sha)?;
            anyhow::ensure!(source.attachment_id.as_ref()==Some(&annotation.attachment_id)&&source.attachment_version==Some(annotation.attachment_version)
                &&source.page==annotation.page.and_then(|p|p.checked_add(1))
                &&source.delta_id.as_deref()==annotation.anchor.get("delta_id").and_then(|v|v.as_str()),"saved annotation locator differs");
            if let Some(anchor)=source.anchor.as_ref(){
                anyhow::ensure!(annotation.anchor.get("coordinate_space").and_then(|v|v.as_str())==Some("normalized-visible-top-left-v1")
                    &&reader::rect_from_anchor(&annotation.anchor)==Some(anchor.rect)
                    &&reader::rects_from_anchor(&annotation.anchor)==anchor.effective_rects()
                    &&anchor.quote.as_ref().is_none_or(|quote|quote==&annotation.text),"saved annotation geometry differs");
            }
            let historical_attachment=historical.attachments.iter().find(|a|Some(&a.id)==source.attachment_id.as_ref()&&Some(a.version)==source.attachment_version).context("historical attachment missing")?;
            let historical_sha=if let Some(delta)=source.delta_id.as_ref(){historical.deltas.iter().find(|d|&d.id==delta&&d.attachment_id==historical_attachment.id&&d.attachment_version==historical_attachment.version).map(|d|&d.sha256).context("historical PDF version missing")?}else{&historical_attachment.sha256};
            anyhow::ensure!(historical_sha==source_sha,"saved historical PDF identity differs");
            // A retained source link must never inherit changed current
            // annotation geometry. The existing PDF reader also requires its
            // exact current attachment/delta identity before opening.
            let current_sha=if let Some(delta)=source.delta_id.as_ref(){item.deltas.iter().find(|d|&d.id==delta&&d.attachment_id==historical_attachment.id&&d.attachment_version==historical_attachment.version).map(|d|&d.sha256)}
                else{item.attachments.iter().find(|a|a.id==historical_attachment.id&&a.version==historical_attachment.version).map(|a|&a.sha256)};
            anyhow::ensure!(current_sha==Some(source_sha),"saved PDF version unavailable; source receipt retained");
        }else         if let Some(annotation_id) = source.annotation_id.as_ref() {
            let annotation = item.annotations.iter().find(|a| &a.id == annotation_id);
            if let Some(a) = annotation {
                anyhow::ensure!(
                    source
                        .attachment_id
                        .as_ref()
                        .is_none_or(|id| id == &a.attachment_id),
                    "来源批注与附件身份不一致"
                );
                anyhow::ensure!(
                    source
                        .attachment_version
                        .is_none_or(|v| v == a.attachment_version),
                    "来源批注绑定的附件版本已变化"
                );
                source.attachment_id.get_or_insert(a.attachment_id.clone());
                source
                    .attachment_version
                    .get_or_insert(a.attachment_version);
                // A reference containing saved coordinates/version locators describes
                // that original source, even if its annotation has since been edited.
                // Only an annotation-ID-only reference inherits current locators.
                let has_saved_locator = source.page.is_some()
                    || source.anchor.is_some()
                    || source.timestamp_ms.is_some()
                    || source.delta_id.is_some()
                    || source.chapter.is_some()
                    || source.fragment.is_some();
                if !has_saved_locator {
                    source.page = a.page.map(|p| p.saturating_add(1));
                    source.timestamp_ms = a.timestamp_ms;
                    source.delta_id = a
                        .anchor
                        .get("delta_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
                    if a.anchor.get("coordinate_space").and_then(|v| v.as_str())
                        == Some("normalized-visible-top-left-v1")
                    {
                        if let (Some(page), Some(rect)) =
                            (source.page, reader::rect_from_anchor(&a.anchor))
                        {
                            source.anchor = Some(litshop_pdf::PdfAnchor {
                                page,
                                rect,
                                rects: reader::rects_from_anchor(&a.anchor),
                                quote: Some(a.text.clone()),
                                prefix: None,
                                suffix: None,
                            });
                        }
                    }
                }
            } else {
                anyhow::ensure!(
                    source.attachment_id.is_some() && source.attachment_version.is_some(),
                    "来源批注不在当前修订，且没有精确附件版本；请检查历史"
                );
                if MessageDialog::new()
                    .set_title(crate::i18n::text("dialog.rich-ui.the-source-annotation-is-absent-from-the-current-revision"))
                    .set_description(crate::i18n::text("dialog.rich-ui.you-can-still-open-the-exact-saved-attachment-version-and-coordin"))
                    .set_buttons(MessageButtons::YesNo)
                    .show()
                    != MessageDialogResult::Yes
                {
                    return Ok(());
                }
            }
        }
        if source.attachment_id.is_none() {
            self.rich_visible = false;
            if let Err(e) = self.select(item.id) {
                self.rich_visible = true;
                return Err(e);
            }
            return Ok(());
        }
        let id = source.attachment_id.clone().unwrap();
        let a = item
            .attachments
            .iter()
            .find(|a| a.id == id)
            .context("来源附件不存在")?;
        if let Some(version) = source.attachment_version {
            anyhow::ensure!(
                version == a.version,
                "来源绑定的附件版本不存在，不会自动跳转到不同原件"
            );
        } else if MessageDialog::new()
            .set_title(crate::i18n::text("dialog.rich-ui.the-legacy-source-has-no-attachment-version-identifier"))
            .set_description(crate::i18n::text("dialog.rich-ui.this-legacy-citation-can-only-locate-the-current-attachment-versi"))
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        let cursor = if a.media_type == "application/pdf"
            || a.file_name.to_ascii_lowercase().ends_with(".pdf")
        {
            let page = source
                .anchor
                .as_ref()
                .map(|a| a.page)
                .or(source.page)
                .unwrap_or(1);
            reader_tabs::Cursor::Pdf {
                delta: source.delta_id.clone(),
                page,
                zoom: 100,
                offset_milli:0,
            }
        } else if a.media_type == "application/epub+zip"
            || a.file_name.to_ascii_lowercase().ends_with(".epub")
            || a.media_type == "text/html"
            || a.file_name.to_ascii_lowercase().ends_with(".html")
            || a.file_name.to_ascii_lowercase().ends_with(".htm")
        {
            let epub = a.file_name.to_ascii_lowercase().ends_with(".epub")
                || a.media_type == "application/epub+zip";
            reader_tabs::Cursor::Publication {
                epub,
                chapter: source.chapter.unwrap_or(1),
                offset: 0,
                fragment: source.fragment.clone(),
            }
        } else if a.media_type.starts_with("audio/") || a.media_type.starts_with("video/") {
            reader_tabs::Cursor::Media {
                time_ms: source.timestamp_ms.unwrap_or(0),
            }
        } else {
            return Err(anyhow!("来源附件类型没有受支持的内置阅读器"));
        };
        let loc = reader_tabs::Location {
            unit: item.id.clone(),
            attachment: a.id.clone(),
            version: a.version,
            title: a.file_name.clone(),
            cursor,
        };
        self.rich_visible = false;
        if let Err(e) = self.navigate_location(loc, cx) {
            self.rich_visible = true;
            return Err(e);
        }
        if let Some(anchor) = source.anchor {
            self.jump_anchor = Some((item.id, id, anchor));
        }
        Ok(())
    }
    pub fn render_note_source(&self, cx: &mut Context<Self>) -> AnyElement {
        let source = self.note_source_view.as_ref().expect("note source preview");
        let unit = source.unit_id.clone();
        let text = block_text(&source.block.content);
        div().flex_1().min_w_0().h_full().p_4().flex().flex_col().gap_2()
          .child(heading(crate::i18n::text("ui.rich-ui.source-note-current-revision-read-only")))
          .child(muted(crate::i18n::format_text("dynamic.note.source-identity",&[("title",format!("{}",source.title)),("item_revision",format!("{}",source.unit_revision)),("note_revision",format!("{}",source.revision)),("note_id",format!("{}",source.note_id)),("block",format!("{}",source.block.id))])))
          .child(muted(crate::i18n::text("ui.rich-ui.source-citations-retain-stable-block-ids-this-displays-the-block-s-curre")))
          .child(card().child(styled_block(&source.block.content)))
          .child(div().flex().gap_1()
             .child(button("return-from-note-source",if self.note_backlink_view.is_some(){crate::i18n::action("return-from-note-source-back")}else{crate::i18n::action("return-from-note-source")}).on_click(cx.listener(|this,_,_,cx|{this.note_source_view=None;let res=if this.note_backlink_view.is_some(){Ok(())}else{this.resume_rich_draft(cx)};if let Err(e)=res{this.report(Err(e),"");}cx.notify();})))
             .child(button("copy-note-source-block",crate::i18n::action("copy-note-source-block")).on_click(cx.listener(move|_,_,_,cx|cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))))
             .child(button("open-note-source-unit",crate::i18n::action("open-note-source-unit")).on_click(cx.listener(move|this,_,_,cx|{this.note_source_view=None;let res=this.select(unit.clone());if let Err(e)=res{this.report(Err(e),"");}cx.notify();}))))
          .into_any_element()
    }
    pub fn resume_rich_draft(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.note_source_view = None;
        anyhow::ensure!(self.guard_switch(cx), "请先处理阅读器中未保存的其他草稿");
        let unit = self
            .rich_note
            .as_ref()
            .context("没有保留的笔记草稿")?
            .unit_id
            .clone();
        if self.selected.as_ref() != Some(&unit) {
            self.select(unit)?;
        }
        self.services.open = false;
        self.organization.management = false;
        self.rich_visible = true;
        Ok(())
    }
    fn import_markdown_draft(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let editor=self.rich_note.as_ref().context("未打开结构化笔记")?;
        anyhow::ensure!(editor.existing.is_none(),"仅可导入到新的笔记草稿；不要覆盖已有历史");
        let request=crate::file_picker::Request::file().title(crate::i18n::text("dialog.rich-ui.import-local-markdown-into-a-new-draft")).filter("Markdown",&["md","markdown"]);
        self.pick_rich_path(request,window,cx,|this,path,window,cx|this.import_markdown_draft_at(path,window,cx))
    }
    fn import_markdown_draft_at(&mut self,path:PathBuf,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let editor = self.rich_note.as_mut().context("未打开结构化笔记")?;
        anyhow::ensure!(
            editor.existing.is_none(),
            "仅可导入到新的笔记草稿；不要覆盖已有历史"
        );
        let meta = std::fs::metadata(&path)?;
        anyhow::ensure!(meta.len() <= 2 * 1024 * 1024, "请分段导入超大 Markdown");
        let raw = std::fs::read_to_string(path)?;
        let imported = if NoteDocument::has_lossless_envelope(&raw) {
            NoteDocument::from_markdown_lossless(&raw)?
        } else {
            NoteDocument::from_markdown("导入 Markdown", &raw)?
        };
        // Binary resources are not carried in Markdown. Require .lit for resource-bearing exchange.
        anyhow::ensure!(
            !imported
                .blocks
                .iter()
                .any(|b| matches!(b.content, BlockContent::Image { .. })),
            "包含图片资源标识；请用完整 .lit 交换包导入"
        );
        if MessageDialog::new()
            .set_title(crate::i18n::text("dialog.rich-ui.replace-the-current-new-draft-with-the-imported-markdown"))
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        let mut doc = editor.draft(cx)?;
        doc.title = imported.title;
        doc.blocks = imported.blocks;
        doc.validate()?;
        editor.put(&doc, window, cx)?;
        editor.block_offset = 0;
        editor.new_title_input(window, cx);
        editor.selected_block = (!doc.blocks.is_empty()).then_some(0);
        editor.synchronize_selected(window, cx, true);
        Ok(())
    }
    fn render_selected_editor(
        &self,
        e: &RichEditor,
        block: &BlockContent,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut panel=div().p_2().rounded_md().bg(rgb(0xffffff)).flex().flex_col().gap_1();
        match block {
            BlockContent::Table { headers, rows } => {
                panel=panel.child(muted(crate::i18n::format_text("dynamic.note.table-size",&[("columns",format!("{}",headers.len())),("rows",format!("{}",rows.len()))])))
                 .child(div().flex().gap_2().child(div().w(px(65.)).child(Input::new(&e.table_row))).child(muted(crate::i18n::text("ui.rich-ui.row"))).child(div().w(px(65.)).child(Input::new(&e.table_col))).child(muted(crate::i18n::text("ui.rich-ui.column"))))
                 .child(muted(e.table_binding.as_ref().map(|(_,row,col)|crate::i18n::format_text("dynamic.note.edit-cell",&[("row",format!("{}",row+1)),("column",format!("{}",col+1))])).unwrap_or_else(||crate::i18n::text("reader-label.note.cell-first").into())))
                    .child(Input::new(&e.table_cell).disabled(e.table_binding.is_none()))
                 .child(div().flex().flex_wrap().gap_1().children([crate::i18n::action("table-read"),crate::i18n::action("table-save"),crate::i18n::action("table-add-row"),crate::i18n::action("table-add-column"),crate::i18n::action("table-delete-row"),crate::i18n::action("table-delete-column")].into_iter().enumerate().map(|(i,label)|button(("table-cell-op",i),label).on_click(cx.listener(move|this,_,window,cx|{let res=this.table_cell_action(i as u8,window,cx);this.report(res,crate::i18n::text("status.draft-table-updated"));cx.notify();})))));
            }
            BlockContent::Divider => {
                panel = panel.child(muted(crate::i18n::text("ui.rich-ui.dividers-have-no-editable-text")));
            }
            _ => {
                panel = panel.child(Input::new(&e.visual_input));
                if matches!(
                    block,
                    BlockContent::Paragraph { .. }
                        | BlockContent::Heading { .. }
                        | BlockContent::Quote { .. }
                        | BlockContent::Task { .. }
                ) {
                    panel=panel.child(div().flex().items_center().gap_1().flex_wrap()
                        .children([(1,crate::i18n::action("mark-bold")),(2,crate::i18n::action("mark-italic")),(3,crate::i18n::action("mark-code")),(16,crate::i18n::action("mark-underline")),(15,crate::i18n::action("mark-strike")),(9,crate::i18n::action("mark-clear"))].into_iter().map(|(i,label)|button(("inline-mark",u32::from(i)),label).on_click(cx.listener(move|this,_,window,cx|{let r=this.edit_rich_block(i,window,cx);this.report(r,crate::i18n::text("status.draft-selection-formatting-updated"));cx.notify();}))))
                        .child(crate::design_system::action("rich-block-tools","more",crate::i18n::action("rich-block-tools"),true).on_click(cx.listener(|this,_,_,cx|{this.desktop.rich_block_tools=!this.desktop.rich_block_tools;cx.notify();}))))
                        .children(self.desktop.rich_block_tools.then(||div().flex().flex_col().gap_1()
                            .child(muted(crate::i18n::text("ui.rich-ui.links-and-sources-remain-independent-formatting-does-not-change-source-l")))
                            .child(div().flex().items_center().gap_1().child(div().flex_1().child(Input::new(&e.link_input)))
                                .child(crate::design_system::action(("inline-mark",8u32),"link",crate::i18n::action("inline-mark"),true).on_click(cx.listener(|this,_,window,cx|{let r=this.edit_rich_block(8,window,cx);this.report(r,crate::i18n::text("status.link-updated"));cx.notify();})))
                                .child(crate::design_system::action("detach-inline-source","close",crate::i18n::action("detach-inline-source"),false).on_click(cx.listener(|this,_,window,cx|{let r=this.detach_selected_reference(window,cx);this.report(r,crate::i18n::text("status.draft-source-updated"));cx.notify();}))))));
                }
                if matches!(
                    block,
                    BlockContent::Heading { .. } | BlockContent::Paragraph { .. }
                ) && self.desktop.rich_block_tools {
                    panel = panel
                        .child(
                            div().flex().flex_wrap().gap_1().children(
                                [
                                    (11, crate::i18n::action("paragraph-h1")),
                                    (12, crate::i18n::action("paragraph-h2")),
                                    (13, crate::i18n::action("paragraph-h3")),
                                    (14, crate::i18n::action("paragraph-normal")),
                                ]
                                .into_iter()
                                .map(|(i, label)| {
                                    button(("paragraph-type", u32::from(i)), label).on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            let res = this.edit_rich_block(i, window, cx);
                                            this.report(res, crate::i18n::text("status.paragraph-type-updated"));
                                            cx.notify();
                                        }),
                                    )
                                }),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(button("split-paragraph", crate::i18n::action("split-paragraph")).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        let res = this.split_rich_paragraph(window, cx);
                                        this.report(res, crate::i18n::text("status.paragraph-split"));
                                        cx.notify();
                                    }),
                                ))
                                .child(button("merge-paragraph", crate::i18n::action("merge-paragraph")).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        let res = this.merge_rich_paragraph(window, cx);
                                        this.report(res, crate::i18n::text("status.paragraphs-merged"));
                                        cx.notify();
                                    }),
                                )),
                        );
                }
                if matches!(block, BlockContent::Code { .. }) {
                    panel = panel.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(div().flex_1().child(Input::new(&e.code_language)))
                            .child(button("apply-code-language", crate::i18n::action("apply-code-language")).on_click(
                                cx.listener(|this, _, window, cx| {
                                    let res = this.save_code_language(window, cx);
                                    this.report(res, crate::i18n::text("status.code-language-updated"));
                                    cx.notify();
                                }),
                            )),
                    );
                }
                if matches!(
                    block,
                    BlockContent::Bulleted { .. } | BlockContent::Numbered { .. }
                ) {
                    panel = panel.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(button("append-list-item", crate::i18n::action("append-list-item")).on_click(
                                cx.listener(|this, _, window, cx| {
                                    let res = this.list_item_action(false, window, cx);
                                    this.report(res, crate::i18n::text("status.list-updated"));
                                    cx.notify();
                                }),
                            ))
                            .child(button("remove-list-item", crate::i18n::action("remove-list-item")).on_click(cx.listener(
                                |this, _, window, cx| {
                                    let res = this.list_item_action(true, window, cx);
                                    this.report(res, crate::i18n::text("status.list-updated"));
                                    cx.notify();
                                },
                            ))),
                    );
                }
                panel = panel.child(crate::design_system::action("apply-block-edit","check",crate::i18n::action("apply-block-edit"),true).justify_start().on_click(
                    cx.listener(|this, _, window, cx| {
                        let res = this.edit_rich_block(0, window, cx);
                        this.report(res, crate::i18n::text("status.draft-text-applied"));
                        cx.notify();
                    }),
                ));
            }
        }
        panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children([(4, crate::i18n::action("block-up")), (5, crate::i18n::action("block-down")), (6, crate::i18n::action("block-delete"))].into_iter().map(
                    |(i, label)| {
                        button(("block-structure", u32::from(i)), label).on_click(cx.listener(
                            move |this, _, window, cx| {
                                let res = this.edit_rich_block(i, window, cx);
                                this.report(res, crate::i18n::text("status.draft-structure-updated"));
                                cx.notify();
                            },
                        ))
                    },
                ))
                .children(matches!(block, BlockContent::Task { .. }).then(|| {
                    button("toggle-note-task", crate::i18n::action("toggle-note-task")).on_click(cx.listener(
                        |this, _, window, cx| {
                            let res = this.edit_rich_block(7, window, cx);
                            this.report(res, crate::i18n::text("status.draft-task-state-updated"));
                            cx.notify();
                        },
                    ))
                })),
        )
    }
    pub fn insert_unit_citation(&mut self, unit:&str, expected_title:&str, window:&mut Window, cx:&mut Context<Self>) -> Result<()> {
        let m=self.lib()?.load(unit)?;
        anyhow::ensure!(!m.deleted && m.title==expected_title,"来源文献已删除或标题变化，请重新检索确认");
        let source=SourceLink::new(m.id.clone(),format!("[{}]",m.title));
        self.insert_typed_citation(source,window,cx)
    }
    fn insert_typed_citation(&mut self,source:SourceLink,window:&mut Window,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!(self.job.is_none(),"后台任务正在执行");
        let e=self.rich_note.as_mut().context("没有可编辑草稿")?;
        anyhow::ensure!(!e.advanced,"请返回可视笔记编辑");
        let mut doc=e.draft(cx)?;
        let mut selected=e.selected_block;
        let citation=Inline::Citation{source};
        let mut citation=Some(citation);
        if let Some(i)=selected {
            if let Some(b)=doc.blocks.get_mut(i) {
                let content=match &mut b.content {
                    BlockContent::Paragraph{content}|BlockContent::Heading{content,..}|BlockContent::Quote{content,..}|BlockContent::Task{content,..}=>Some(content),
                    BlockContent::Bulleted{items}|BlockContent::Numbered{items}=>items.last_mut(),
                    _=>None,
                };
                if let Some(content)=content {
                    if !content.is_empty(){content.push(Inline::Text{text:" ".into()});}
                    content.push(citation.take().unwrap());
                }
            }
        }
        if let Some(citation)=citation {
            let i=selected.map_or(doc.blocks.len(),|i|(i+1).min(doc.blocks.len()));
            doc.blocks.insert(i,NoteBlock::new(BlockContent::Paragraph{content:vec![citation]}));
            selected=Some(i);
        }
        e.put(&doc,window,cx)?;
        if let Some(i)=selected {e.select_after_insert(i,window,cx);}
        Ok(())
    }
    fn share_rich_note(&mut self, kind: u8, window:&mut Window,cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(self.job.is_none(), "后台任务正在执行");
        match kind {
            0 | 1 => {
                let doc=self.rich_note.as_ref().context("没有草稿")?.draft(cx)?;
                let text=if kind==0 {doc.to_markdown()?} else {doc.to_markdown_lossless()?};
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                if kind==1 {
                    self.report(Ok(()),crate::i18n::text("status.rich-lossless-copy"));
                }
                Ok(())
            }
            2 => {
                let request=crate::file_picker::Request::save().filter("Markdown",&["md"]).name("note.md");
                self.pick_rich_path(request,window,cx,|this,path,_,cx|{
                    use std::io::Write;
                    let text=this.rich_note.as_ref().context("没有草稿")?.draft(cx)?.to_markdown()?;
                    let parent=path.parent().context("导出目录无效")?.canonicalize()?;
                    anyhow::ensure!(!parent.starts_with(this.root.join("units").canonicalize()?), "不得写入文献原始目录");
                    let mut f=tempfile::NamedTempFile::new_in(parent)?;
                    f.write_all(text.as_bytes())?;
                    f.as_file().sync_all()?;
                    f.persist_noclobber(path)?;
                    this.report(Ok(()),crate::i18n::text("status.markdown-saved-as-a-new-file-without-overwriting-an-existing-file"));
                    Ok(())
                })
            }
            3 => self.export_rich_html(window,cx),
            _ => anyhow::bail!("未知导出格式"),
        }
    }
    pub fn render_rich_note(&self, cx: &mut Context<Self>) -> AnyElement {
        let e = self.rich_note.as_ref().unwrap();
        if self.job.is_some() {
            return div()
                .flex_1()
                .min_w_0()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading(crate::i18n::text("ui.rich-ui.note-task-running-in-the-background")))
                .child(muted(
                    crate::i18n::text("ui.rich-ui.the-draft-is-retained-resume-editing-after-completion-to-avoid-mixing-ch"),
                ))
                .into_any_element();
        }
        let draft = e.draft(cx);
        let valid = draft.is_ok();
        // No JSON parsing in visual mode. Invalid pending edits still display the
        // last valid typed document and the editable text; they cannot save.
        let doc = draft.as_ref().unwrap_or(&e.model);
        let selected = e.selected_block;
        let count = doc.blocks.len();
        let start = e.block_offset.min(count.saturating_sub(1));
        let end = (start + 48).min(count);
        let commands = {
            use gpui_component::{button::{Button,ButtonVariants},menu::{DropdownMenu,PopupMenuItem},Sizable,Icon};
            let weak=cx.weak_entity();
            let identity=(e.unit_id.clone(),e.id.clone(),e.revision);
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children((valid && !e.advanced).then(|| {
                    button("rich-save-continue", crate::i18n::action("rich-save-continue")).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Err(e) = this.save_rich_note(false, cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        },
                    ))
                }))
                .children(valid.then(|| {
                    button("rich-save-close", crate::i18n::action("rich-save-close")).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Err(e) = this.save_rich_note(true, cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        },
                    ))
                }))
                .child(
                    button("rich-cancel", crate::i18n::action("rich-cancel")).on_click(cx.listener(
                        |this, _, _, cx| {
                            if MessageDialog::new()
                                .set_title(crate::i18n::text("dialog.rich-ui.discard-the-unsaved-draft"))
                                .set_description(crate::i18n::text("dialog.rich-ui.saved-note-revisions-and-resources-remain-unchanged"))
                                .set_buttons(MessageButtons::YesNo)
                                .show()
                                == MessageDialogResult::Yes
                            {
                                this.rich_note = None;
                                this.rich_visible = false;
                            }
                            cx.notify();
                        },
                    )),
                )
                .children(valid.then(|| {
                    Button::new("rich-share")
                        .label(crate::i18n::compact("rich-share")).tooltip(crate::i18n::text("rich-share")).ghost().small()
                        .dropdown_menu(move |menu,_,_| {
                            [("rich-copy",0),("rich-lossless-copy",1),("rich-export",2),("rich-html",3)]
                                .into_iter().fold(menu,|menu,(key,kind)| {
                                    let this=weak.clone();
                                    let identity=identity.clone();
                                    menu.item(PopupMenuItem::new(crate::i18n::text(key)).on_click(move|_,window,cx|{
                                        let _=this.update(cx,|this,cx|{
                                            let result=if this.rich_visible && this.rich_note.as_ref().is_some_and(|e| e.unit_id==identity.0 && e.id==identity.1 && e.revision==identity.2) {
                                                this.share_rich_note(kind,window,cx)
                                            } else { Err(anyhow::anyhow!(crate::i18n::text("status.rich-menu-stale"))) };
                                            if let Err(error)=result {this.report(Err(error),"");}
                                            cx.notify();
                                        });
                                    }))
                                })
                        })
                }))
                .child(
                    button(
                        "rich-preview-toggle",
                        if e.show_markdown {
                            crate::i18n::action("rich-preview-toggle-collapse")
                        } else {
                            crate::i18n::action("rich-preview-toggle")
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(e) = this.rich_note.as_mut() {
                            e.show_markdown = !e.show_markdown;
                        }
                        cx.notify();
                    })),
                )
        };
        let mut out = div()
            .id("rich-note-panel")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(if e.existing.is_some() {
                crate::i18n::text("reader-label.note.edit-heading")
            } else {
                crate::i18n::text("reader-label.note.draft-heading")
            }))
            .child(muted(crate::i18n::format_text("dynamic.note.save-hint",&[("state",format!("{}",if !valid || doc != &e.model || e.history.model_dirty(){crate::i18n::text("reader-label.note.unsaved")}else{crate::i18n::text("reader-label.note.saved")}))])))
            .children(e.history.truncated().then(|| muted(crate::i18n::text("reader-label.note.history-limited"))))
            .children(self.desktop.show_diagnostics.then(||muted(crate::i18n::format_text("dynamic.note.version-blocks",&[("revision",format!("{}",e.revision)),("count",format!("{}",count))]))))
            .children(draft.as_ref().err().map(|error| {
                div()
                    .p_2()
                    .bg(rgb(0xFFF0D9))
                    .child(crate::i18n::format_text("dynamic.note.draft-save-error",&[("error",format!("{error:#}"))]))
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children((!e.advanced).then(|| {
                        crate::design_system::action("rich-undo","undo",crate::i18n::action("rich-undo"),true).on_click(cx.listener(
                            |this, _, window, cx| {
                                let res = this.undo_rich_draft(false, window, cx);
                                this.report(res, crate::i18n::text("status.draft-step-undone"));
                                cx.notify();
                            },
                        ))
                    }))
                    .children((!e.advanced).then(|| {
                        crate::design_system::action("rich-redo","redo",crate::i18n::action("rich-redo"),true).on_click(cx.listener(
                            |this, _, window, cx| {
                                let res = this.undo_rich_draft(true, window, cx);
                                this.report(res, crate::i18n::text("status.draft-step-redone"));
                                cx.notify();
                            },
                        ))
                    }))
                    .child(
                        button(
                            "toggle-advanced",
                            if e.advanced {
                                crate::i18n::action("toggle-advanced-back")
                            } else {
                                crate::i18n::action("toggle-advanced")
                            },
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            let res = this.switch_rich_mode(window, cx);
                            if let Err(e) = res {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        })),
                    ),
            );
        if !e.advanced {
            if let Some(block)=selected.and_then(|i|doc.blocks.get(i)).filter(|_|e.existing.is_some()) {
                let target=litshop_core::NoteLinkTarget{unit_id:e.unit_id.clone(),attachment_id:None,attachment_version:None,annotation_id:None,block_id:Some(block.id.to_string())};
                out=out.child(crate::design_system::action("note-block-backlinks","backlink",crate::i18n::action("note-block-backlinks"),true).justify_start().on_click(cx.listener(move|this,_,_,cx|{
                    let r=this.open_note_backlinks(target.clone(),cx);this.report(r,crate::i18n::text("status.verifying"));cx.notify();
                })));
            }
            out=out.child(crate::design_system::action("open-note-citation-picker","quote",crate::i18n::action("open-note-citation-picker"),true).justify_start().on_click(cx.listener(|this,_,_,cx|{
                let r=this.open_citation_picker(cx);this.report(r,"");cx.notify();
            })));
        }
        if e.advanced {
            out=out.child(muted(crate::i18n::text("ui.rich-ui.advanced-structure-editing-must-preserve-note-id-base-revision-and-block")))
                .child(Input::new(&e.input));
        } else {
            out = out
                .child({
                    use gpui_component::{button::{Button,ButtonVariants},menu::{DropdownMenu,PopupMenuItem},Sizable,Icon};
                    let weak=cx.weak_entity();
                    div().flex().items_center().gap_1()
                        .children([(0,"document",crate::i18n::action("template-paragraph")),(1,"document",crate::i18n::action("template-heading")),(2,"quote",crate::i18n::action("template-quote")),(7,"list",crate::i18n::action("template-list"))].into_iter().map(|(i,icon,label)|
                            crate::design_system::action(("rich-template",i as usize),icon,label,true).on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.append_rich_template(i,window,cx){this.report(Err(e),"");}cx.notify();}))))
                        .child(Button::new("rich-insert-dropdown").label(crate::i18n::compact("text.more-insert-options"))
                            .tooltip(crate::i18n::text("text.more-insert-options")).ghost().small()
                            .dropdown_menu(move|menu,_,_|{
                                [(3,crate::i18n::text("text.task")),(4,crate::i18n::text("text.code")),(5,crate::i18n::text("text.formula")),(6,crate::i18n::text("text.table")),(8,crate::i18n::text("text.divider")),(9,crate::i18n::text("text.image-resource")),(10,crate::i18n::text("text.reader-source-link")),(11,crate::i18n::text("text.numbered-list")),(12,crate::i18n::text("text.pdf-source-excerpt")),(13,crate::i18n::text("text.reader-inline-citation"))].into_iter().fold(menu,|menu,(i,label)|{
                                    let this=weak.clone();menu.item(PopupMenuItem::new(label).on_click(move|_,window,cx|{let _=this.update(cx,|this,cx|{if let Err(e)=this.append_rich_template(i,window,cx){this.report(Err(e),"");}cx.notify();});}))
                                })
                            }))
                })
                .children(e.existing.is_none().then(|| {
                    crate::design_system::action("note-import-md","import",crate::i18n::action("note-import-md"),true).on_click(cx.listener(
                        |this, _, window, cx| {
                            let res = this.import_markdown_draft(window, cx);
                            this.report(res, crate::i18n::text("status.markdown-parsed-into-independent-draft-blocks"));
                            cx.notify();
                        },
                    ))
                }))
                .child(muted(crate::i18n::text("ui.rich-ui.note-title")))
                .child(Input::new(&e.title_input))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(muted(crate::i18n::format_text("dynamic.note.block-range",&[("start",format!("{}",start)),("end",format!("{}",end)),("total",format!("{}",count))])))
                        .children((start > 0).then(|| {
                            button("note-prev-page", crate::i18n::action("note-prev-page")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(e) = this.rich_note.as_mut() {
                                        e.block_offset = start.saturating_sub(48);
                                    }
                                    cx.notify();
                                },
                            ))
                        }))
                        .children((end < count).then(|| {
                            button("note-next-page", crate::i18n::action("note-next-page")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(e) = this.rich_note.as_mut() {
                                        e.block_offset = end;
                                    }
                                    cx.notify();
                                },
                            ))
                        })),
                )
                .children(
                    doc.blocks
                        .iter()
                        .enumerate()
                        .skip(start)
                        .take(48)
                        .map(|(i, b)| {
                            let mut sources = Vec::<SourceLink>::new();
                            let mut urls = std::collections::BTreeSet::<String>::new();
                            let mut scan = |content: &[Inline]| {
                                for item in content {
                                    if let Some(source) = item.source_ref() {
                                        if !sources.contains(source) {
                                            sources.push(source.clone());
                                        }
                                    }
                                    if let Some(url) = inline_link(item) {
                                        urls.insert(url.to_owned());
                                    }
                                }
                            };
                            match &b.content {
                                BlockContent::Reference { source } => sources.push(source.clone()),
                                BlockContent::Image {
                                    source: Some(source),
                                    ..
                                } => sources.push(source.clone()),
                                BlockContent::Quote { content, source } => {
                                    scan(content);
                                    if let Some(s) = source {
                                        if !sources.contains(s) {
                                            sources.push(s.clone());
                                        }
                                    }
                                }
                                BlockContent::Paragraph { content }
                                | BlockContent::Heading { content, .. }
                                | BlockContent::Task { content, .. } => scan(content),
                                BlockContent::Bulleted { items }
                                | BlockContent::Numbered { items } => {
                                    for item in items {
                                        scan(item);
                                    }
                                }
                                _ => {}
                            }
                            let mut row = div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(if selected == Some(i) {
                                    ACCENT
                                } else {
                                    BORDER
                                }))
                                .child(
                                    div().flex().items_center().gap_1().child(
                                        button(
                                            ("select-block", i),
                                            crate::i18n::data(format!(
                                                "{}{} · {}",
                                                if selected == Some(i) { "● " } else { "" },
                                                i + 1,
                                                block_label(&b.content)
                                            )),
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                if let Err(e) =
                                                    this.select_rich_block(i, window, cx)
                                                {
                                                    this.report(Err(e), "");
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                                )
                                .child(styled_block(&b.content).text_sm());
                            if let BlockContent::Image { resource_id, .. } = &b.content {
                                if let Some(image) = e.image_previews.get(resource_id) {
                                    let w = image.width.min(620) as f32;
                                    let h = w * image.height as f32 / image.width.max(1) as f32;
                                    row =
                                        row.child(gpui::img(image.image.clone()).w(px(w)).h(px(h)));
                                } else {
                                    let id = resource_id.clone();
                                    row = row.child(
                                        button(("note-image", i), crate::i18n::action("note-image"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Err(e) =
                                                    this.preview_note_image(id.clone(), cx)
                                                {
                                                    this.report(Err(e), "");
                                                }
                                                cx.notify();
                                            })),
                                    );
                                }
                            }
                            row = row
                                .children(sources.into_iter().enumerate().map(|(j, source)| {
                                    let jump = source.clone();
                                    let uri = source.clone();
                                    let label = source.label.chars().take(64).collect::<String>();
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            button(
                                                ("source-jump", i * 1000 + j),
                                                crate::i18n::data(format!("{} · {label}",crate::i18n::text("text-source"))),
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Err(e) =
                                                        this.jump_note_source(jump.clone(), cx)
                                                    {
                                                        this.report(Err(e), "");
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(
                                            button(
                                                ("source-copy-uri", i * 1000 + j),
                                                crate::i18n::action("source-copy-uri"),
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    match uri.to_uri() {
                                                        Ok(u) => cx.write_to_clipboard(
                                                            ClipboardItem::new_string(u),
                                                        ),
                                                        Err(e) => this.report(Err(e), ""),
                                                    }
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                }))
                                .children(urls.into_iter().enumerate().map(|(j, url)| {
                                    button(
                                        ("note-copy-link", i * 1000 + j),
                                        crate::i18n::action("note-copy-link"),
                                    )
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                url.clone(),
                                            ))
                                        },
                                    ))
                                }));
                            if selected == Some(i) {
                                row = row.child(self.render_selected_editor(e, &b.content, cx));
                            }
                            row
                        }),
                );
        }
        if e.show_markdown {
            let preview = draft
                .as_ref()
                .map_err(|error| format!("{error:#}"))
                .and_then(|d| d.to_markdown().map_err(|e| format!("{e:#}")))
                .unwrap_or_else(|e| crate::i18n::format_text("dynamic.note.draft-validation",&[("error",format!("{e}"))]));
            let preview = if preview.chars().count() > 12000 {
                crate::i18n::format_text("dynamic.note.preview-truncated",&[("text",format!("{}",preview.chars().take(12000).collect::<String>()))])
            } else {
                preview
            };
            out = out.child(card().child(heading(crate::i18n::text("ui.rich-ui.markdown-projection-preview"))).child(preview));
        }
        div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col()
            .child(commands.px_3().py_1().flex_shrink_0().border_b_1().border_color(rgb(BORDER)))
            .child(out.min_h_0())
            .into_any_element()
    }
}

impl Workbench {
    pub fn load_note_history(&mut self, note: String, cx: &mut Context<Self>) -> Result<()> {
        let unit = self.selected_id()?;
        self.start_job(
            crate::i18n::text("reader-label.note.history-job"),
            false,
            move |lib, _| {
                let entries = lib.note_history(&unit, &note)?;
                Ok(jobs::Outcome {
                    note_history: Some((note, entries)),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn preview_history_note(&mut self, revision: u64, cx: &mut Context<Self>) -> Result<()> {
        let unit = self.selected_id()?;
        let note = self.note_history_id.clone().context("尚未选择笔记")?;
        self.start_job(
            crate::i18n::text("reader-label.note.history-content-job"),
            false,
            move |lib, _| {
                let markdown =
                    if let Some(doc) = lib.load_note_document_at(&unit, &note, revision)? {
                        serde_json::from_value::<NoteDocument>(doc)?.to_markdown()?
                    } else {
                        lib.load_revision(&unit, revision)?
                            .notes
                            .into_iter()
                            .find(|n| n.id == note)
                            .context("此修订没有该笔记")?
                            .text
                    };
                Ok(jobs::Outcome {
                    note_history_preview: Some(markdown),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn restore_history_note(&mut self, revision: u64, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.rich_note.is_none() && self.note_input.read(cx).value().trim().is_empty(),
            "先保存或取消当前笔记草稿"
        );
        let note = self.note_history_id.clone().context("尚未选择笔记")?;
        self.review_note_restore(&note, revision, cx)
    }
    pub fn render_note_history(&self, cx: &mut Context<Self>) -> Div {
        card()
            .max_h(px(320.))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(heading(crate::i18n::text("ui.rich-ui.note-history")))
                    .child(button("hide-note-history", crate::i18n::action("hide-note-history")).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.note_history_id = None;
                            this.note_history.clear();
                            this.note_history_preview.clear();
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div()
                    .id("note-history-scroll")
                    .overflow_y_scroll()
                    .max_h(px(250.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(self.note_history.iter().enumerate().map(|(i, h)| {
                        let revision = h.unit_revision;
                        div()
                            .p_1()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(muted(crate::i18n::format_text("dynamic.note.item-note-revision",&[("item_revision",format!("{}",revision)),("note_revision",format!("{:?}",h.note_revision))])))
                            .child(h.preview.clone())
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(button(("preview-history", i), crate::i18n::action("preview-history")).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            if let Err(e) = this.preview_history_note(revision, cx)
                                            {
                                                this.report(Err(e), "");
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(button(("restore-history", i), crate::i18n::action("restore-history")).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            if let Err(e) = this.restore_history_note(revision, cx)
                                            {
                                                this.report(Err(e), "");
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                    }))
                    .children((!self.note_history_preview.is_empty()).then(|| {
                        card()
                            .child(heading(crate::i18n::text("ui.rich-ui.historical-content")))
                            .child(self.note_history_preview.clone())
                    })),
            )
    }
}
