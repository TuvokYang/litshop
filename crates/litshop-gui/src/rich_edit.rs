//! Pure typed note editing operations shared with the native GPUI editor.
use anyhow::{Context, Result, anyhow};
use litshop_pdf::notes::{BlockContent, Inline, InlineMarks};
use litshop_pdf::notes::NoteDocument;
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, io::Write};

/// Draft-only history. Durable Core note revisions are not edited by this
/// model. Store canonical serialized snapshots, not potentially much larger
/// clones with unaccounted Vec capacity, and cap BOTH stacks together.
const DRAFT_HISTORY_LIMIT: usize = 24;
const DRAFT_HISTORY_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DraftCaret {
    pub line: u32,
    pub character: u32, // UTF-16 character in GPUI component's Position
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DraftFocus {
    #[default]
    Visual,
    Title,
    Code,
    Cell,
    None,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftCell {
    pub row: usize, // zero-based, 0 is the header
    pub col: usize,
    pub caret: DraftCaret,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DraftView {
    pub block_id: Option<String>,
    pub block_offset: usize,
    pub visual_caret: DraftCaret,
    pub title_caret: DraftCaret,
    pub code_caret: DraftCaret,
    pub cell: Option<DraftCell>,
    pub focus: DraftFocus,
}

struct EncodedDraft {
    digest: [u8; 32],
    bytes: Option<Box<[u8]>>,
}
/// Hash in one streaming pass, retaining at most the snapshot budget. Large
/// valid notes remain editable; the saved/dirty check needs only a digest.
fn encode_draft(doc: &NoteDocument, keep_snapshot: bool) -> Result<EncodedDraft> {
    struct Capture {
        hash: Sha256,
        bytes: Option<Vec<u8>>,
    }
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.hash.update(bytes);
            if let Some(out) = self.bytes.as_mut() {
                if out.len().saturating_add(bytes.len()) <= DRAFT_HISTORY_BUDGET {
                    out.extend_from_slice(bytes);
                } else {
                    self.bytes = None;
                }
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut capture = Capture {
        hash: Sha256::new(),
        bytes: keep_snapshot.then(Vec::new),
    };
    serde_json::to_writer(&mut capture, doc)?;
    Ok(EncodedDraft {
        digest: capture.hash.finalize().into(),
        bytes: capture.bytes.map(Vec::into_boxed_slice),
    })
}
#[derive(Debug)]
struct DraftSnapshot {
    bytes: Box<[u8]>,
    view: DraftView,
}
impl DraftSnapshot {
    fn new(doc: &NoteDocument, view: DraftView) -> Result<Option<Self>> {
        Ok(encode_draft(doc, true)?.bytes.map(|bytes| Self { bytes, view }))
    }
    fn decode(&self, identity: &NoteDocument) -> Result<NoteDocument> {
        let doc = NoteDocument::from_json(&self.bytes)?;
        require_same_draft(identity, &doc)?;
        Ok(doc)
    }
}
fn require_same_draft(old: &NoteDocument, next: &NoteDocument) -> Result<()> {
    anyhow::ensure!(
        old.note_id == next.note_id && old.revision == next.revision,
        "草稿身份或基准版本已变化"
    );
    Ok(())
}
#[derive(Debug, Default)]
pub(crate) struct DraftHistory {
    undo: VecDeque<DraftSnapshot>,
    redo: VecDeque<DraftSnapshot>,
    model_digest: Option<[u8; 32]>,
    saved_digest: Option<[u8; 32]>,
    model_view: DraftView,
    truncated: bool,
}
impl DraftHistory {
    pub(crate) fn new(doc: &NoteDocument, saved: bool) -> Self {
        let digest = encode_draft(doc, false).ok().map(|d| d.digest);
        Self {
            model_digest: digest,
            saved_digest: if saved { digest } else { None },
            ..Default::default()
        }
    }
    pub(crate) fn reset_saved(&mut self, doc: &NoteDocument) {
        let view = self.model_view.clone();
        *self = Self::new(doc, true);
        self.model_view = view;
    }
    pub(crate) fn remember_view(&mut self, view: DraftView) {
        self.model_view = view;
    }
    pub(crate) fn model_dirty(&self) -> bool {
        self.saved_digest.is_none() || self.saved_digest != self.model_digest
    }
    pub(crate) fn truncated(&self) -> bool { self.truncated }
    fn total_bytes(&self) -> usize {
        self.undo.iter().chain(self.redo.iter()).map(|s| s.bytes.len()).sum()
    }
    fn push_bounded(&mut self, snapshot: DraftSnapshot, redo: bool) {
        if redo { self.redo.push_back(snapshot) } else { self.undo.push_back(snapshot) }
        while self.undo.len() + self.redo.len() > DRAFT_HISTORY_LIMIT
            || self.total_bytes() > DRAFT_HISTORY_BUDGET
        {
            // Discard farthest states, preferring the opposite stack. The
            // just-pushed nearest state always fits by itself.
            let removed = if redo {
                self.undo.pop_front().or_else(|| self.redo.pop_front())
            } else {
                self.redo.pop_front().or_else(|| self.undo.pop_front())
            };
            if removed.is_none() { break; }
            self.truncated = true;
        }
    }
    fn push_undo_or_cut(&mut self, snapshot: Option<DraftSnapshot>) {
        if let Some(snapshot) = snapshot {
            self.push_bounded(snapshot, false);
        } else {
            // An over-budget intermediate state cannot be skipped as if it
            // never happened. Cut the inaccessible older history explicitly.
            self.undo.clear();
            self.truncated = true;
        }
    }

    /// An explicit operation can flush pending text and then change structure.
    /// Preserve TWO steps when both differ, so undo restores the user's exact
    /// pending text/marks before undoing the structural command. All fallible
    /// validation/encoding finishes before mutating any history or model.
    pub(crate) fn commit(
        &mut self,
        model: &mut NoteDocument,
        pending: &NoteDocument,
        next: &NoteDocument,
        pending_view: DraftView,
    ) -> Result<()> {
        require_same_draft(model, pending)?;
        require_same_draft(model, next)?;
        pending.validate()?;
        next.validate()?;
        let typed = pending != model;
        let structural = next != pending;
        if !typed && !structural {
            self.model_view = pending_view;
            return Ok(());
        }
        let first = if typed {
            DraftSnapshot::new(model, self.model_view.clone())?
        } else {
            None
        };
        let second = if structural {
            DraftSnapshot::new(pending, pending_view.clone())?
        } else {
            None
        };
        let next_digest = encode_draft(next, false)?.digest;
        self.redo.clear();
        if typed { self.push_undo_or_cut(first); }
        if structural { self.push_undo_or_cut(second); }
        *model = next.clone();
        self.model_digest = Some(next_digest);
        // Caller replaces the editors, then updates this to the new view.
        self.model_view = pending_view;
        Ok(())
    }

    /// Undo of uncommitted but valid text is one coalesced local typing step.
    /// A failed redo against divergent pending text NEVER overwrites the
    /// input or changes stacks; a successful divergent commit clears redo.
    /// Refuse a step if its inverse cannot be retained within the byte bound.
    pub(crate) fn step(
        &mut self,
        model: &mut NoteDocument,
        pending: &NoteDocument,
        view: DraftView,
        redo: bool,
    ) -> Result<DraftView> {
        require_same_draft(model, pending)?;
        pending.validate()?;
        if pending != model {
            anyhow::ensure!(!redo, "当前文字已变化；请先应用编辑，重做不可用");
            let inverse = DraftSnapshot::new(pending, view)?
                .context("草稿过大，无法保留重做；请先保存或缩小草稿")?;
            self.redo.clear();
            self.push_bounded(inverse, true);
            return Ok(self.model_view.clone());
        }
        let target = if redo { self.redo.back() } else { self.undo.back() }
            .with_context(|| if self.truncated {
                "已到草稿历史上限"
            } else {
                "没有更多草稿历史"
            })?;
        let restored = target.decode(model)?;
        let restored_view = target.view.clone();
        let digest = encode_draft(&restored, false)?.digest;
        let inverse = DraftSnapshot::new(model, view)?
            .context("草稿过大，无法保留逆向历史；请先保存或缩小草稿")?;
        if redo { self.redo.pop_back(); } else { self.undo.pop_back(); }
        self.push_bounded(inverse, !redo);
        *model = restored;
        self.model_digest = Some(digest);
        self.model_view = restored_view.clone();
        Ok(restored_view)
    }
}

pub(crate) fn block_text(block: &BlockContent) -> String {
    let inline = |parts: &Vec<Inline>| {
        parts
            .iter()
            .map(Inline::plain_text)
            .collect::<Vec<_>>()
            .join("")
    };
    match block {
        BlockContent::Paragraph { content }
        | BlockContent::Heading { content, .. }
        | BlockContent::Quote { content, .. }
        | BlockContent::Task { content, .. } => inline(content),
        BlockContent::Bulleted { items } | BlockContent::Numbered { items } => {
            items.iter().map(inline).collect::<Vec<_>>().join("\n")
        }
        BlockContent::Code { text, .. } => text.clone(),
        BlockContent::Formula { latex } => latex.clone(),
        BlockContent::Table { headers, rows } => std::iter::once(headers)
            .chain(rows)
            .map(|r| r.join(" | "))
            .collect::<Vec<_>>()
            .join("\n"),
        BlockContent::Image { alt, .. } => alt.clone(),
        BlockContent::Reference { source } => source.label.clone(),
        BlockContent::Divider => "────────".into(),
        BlockContent::ImportedMarkup { source, .. } => source.clone(),
    }
}
pub(crate) fn utf16_to_byte(text: &str, target: usize) -> Option<usize> {
    let mut pos = 0;
    for (index, ch) in text.char_indices() {
        if pos == target {
            return Some(index);
        }
        pos += ch.len_utf16();
        if pos > target {
            return None;
        }
    }
    (pos == target).then_some(text.len())
}
pub(crate) fn inline_text(part: &Inline) -> &str {
    part.plain_text()
}
pub(crate) fn inline_base(mut part: &Inline) -> &Inline {
    while let Inline::Formatted { content, .. } = part {
        part = content;
    }
    part
}
pub(crate) fn inline_link(part: &Inline) -> Option<&str> {
    match inline_base(part) {
        Inline::Link { url, .. } => Some(url),
        _ => None,
    }
}
pub(crate) fn inline_reference(part: &Inline) -> bool {
    part.source_ref().is_some() || inline_link(part).is_some()
}
pub(crate) fn piece(part: &Inline, text: String) -> Result<Inline> {
    let base = match inline_base(part) {
        Inline::Text { .. } | Inline::Bold { .. } | Inline::Italic { .. } => Inline::Text { text },
        Inline::Code { .. } => Inline::Code { text },
        Inline::Link { url, .. } => Inline::Link {
            text,
            url: url.clone(),
        },
        Inline::Citation { .. } => return Err(anyhow!("不能拆分来源引用")),
        Inline::Formatted { .. } => unreachable!("inline_base unwraps all formatted variants"),
    };
    Ok(base.set_marks(part.marks()))
}
fn common_change(old: &str, new: &str) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    let prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    (prefix..old.len() - suffix, prefix..new.len() - suffix)
}
fn same_mark(a: &Inline, b: &Inline) -> bool {
    if a.marks() != b.marks() {
        return false;
    }
    match (inline_base(a), inline_base(b)) {
        (
            Inline::Text { .. } | Inline::Bold { .. } | Inline::Italic { .. },
            Inline::Text { .. } | Inline::Bold { .. } | Inline::Italic { .. },
        )
        | (Inline::Code { .. }, Inline::Code { .. }) => true,
        (Inline::Link { url: a, .. }, Inline::Link { url: b, .. }) => a == b,
        _ => false,
    }
}
pub(crate) fn compact_inline(parts: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = vec![];
    for item in parts {
        if inline_text(&item).is_empty() && item.source_ref().is_none() {
            continue;
        }
        if let Some(last) = out.last_mut().filter(|last| same_mark(last, &item)) {
            let mut text = inline_text(last).to_owned();
            text.push_str(inline_text(&item));
            if let Ok(merged) = piece(last, text) {
                *last = merged;
                continue;
            }
        }
        out.push(item);
    }
    if out.is_empty() {
        out.push(Inline::Text {
            text: String::new(),
        });
    }
    out
}
pub(crate) fn edit_inline_lossless(parts: &mut Vec<Inline>, new: &str) -> Result<()> {
    let old = parts.iter().map(inline_text).collect::<Vec<_>>().join("");
    if old == new {
        return Ok(());
    }
    let (range, replacement) = common_change(&old, new);
    let inserted = &new[replacement];
    let mut offset = 0;
    let mut before = vec![];
    let mut after = vec![];
    // A link label may be edited strictly within its own run; citations are atomic.
    let mut inherit: Option<Inline> = None;
    let mut previous: Option<Inline> = None;
    for part in parts.iter() {
        let text = inline_text(part);
        let end = offset + text.len();
        if end <= range.start {
            before.push(part.clone());
            previous = Some(part.clone());
        } else if offset >= range.end {
            after.push(part.clone());
        } else {
            let lo = range.start.max(offset) - offset;
            let hi = range.end.min(end) - offset;
            match inline_base(part) {
                Inline::Citation { .. } => {
                    return Err(anyhow!(
                        "此次文字编辑跨越来源引用；请分别修改引用前后文字，或明确移除引用"
                    ));
                }
                Inline::Link { .. } => {
                    anyhow::ensure!(
                        range.start >= offset
                            && range.end <= end
                            && (lo > 0 || hi < text.len() || !inserted.is_empty()),
                        "链接是独立格式；请修改标签内文字或明确解除链接"
                    );
                }
                _ => {}
            }
            if inherit.is_none() {
                inherit = Some(part.clone());
            }
            if lo > 0 {
                before.push(piece(part, text[..lo].to_owned())?);
            }
            if hi < text.len() {
                after.push(piece(part, text[hi..].to_owned())?);
            }
        }
        offset = end;
    }
    if !inserted.is_empty() {
        let mark = inherit
            .as_ref()
            .or(previous.as_ref().filter(|r| !inline_reference(r)));
        before.push(if let Some(mark) = mark {
            piece(mark, inserted.to_owned())?
        } else {
            Inline::Text {
                text: inserted.to_owned(),
            }
        });
    }
    before.extend(after);
    let next = compact_inline(before);
    anyhow::ensure!(
        next.iter().map(inline_text).collect::<Vec<_>>().join("") == new,
        "文字变更未能无损映射，未修改原草稿"
    );
    *parts = next;
    Ok(())
}
pub(crate) fn edit_block_text_lossless(block: &mut BlockContent, text: &str) -> Result<()> {
    match block {
        BlockContent::Paragraph { content }
        | BlockContent::Heading { content, .. }
        | BlockContent::Quote { content, .. }
        | BlockContent::Task { content, .. } => edit_inline_lossless(content, text),
        BlockContent::Bulleted { items } | BlockContent::Numbered { items } => {
            let lines = text.split('\n').collect::<Vec<_>>();
            if lines.len() == items.len() {
                let mut next = items.clone();
                for (item, line) in next.iter_mut().zip(lines) {
                    edit_inline_lossless(item, line)?;
                }
                *items = next;
            } else {
                anyhow::ensure!(
                    items
                        .iter()
                        .flatten()
                        .all(|i| matches!(i, Inline::Text { .. })),
                    "格式化列表结构不能通过换行直接替换；请先显式编辑列表条目"
                );
                *items = lines
                    .into_iter()
                    .map(|line| {
                        vec![Inline::Text {
                            text: line.to_owned(),
                        }]
                    })
                    .collect();
            }
            Ok(())
        }
        BlockContent::Code { text: t, .. } => {
            *t = text.into();
            Ok(())
        }
        BlockContent::Formula { latex } => {
            *latex = text.into();
            Ok(())
        }
        BlockContent::Image { alt, .. } => {
            *alt = text.into();
            Ok(())
        }
        BlockContent::Reference { source } => {
            source.label = text.into();
            Ok(())
        }
        BlockContent::ImportedMarkup { source, .. } => {
            *source = text.into();
            Ok(())
        }
        BlockContent::Table { .. } | BlockContent::Divider => {
            Err(anyhow!("此块必须使用专用结构编辑工具"))
        }
    }
}
pub(crate) fn mark_selected_inline(
    block: &mut BlockContent,
    selected: std::ops::Range<usize>,
    mark: u8,
    url: &str,
) -> Result<()> {
    let parts = match block {
        BlockContent::Paragraph { content }
        | BlockContent::Heading { content, .. }
        | BlockContent::Quote { content, .. }
        | BlockContent::Task { content, .. } => content,
        _ => {
            return Err(anyhow!(
                "此块不支持内联选区标记；请选择段落、标题、引用或任务"
            ));
        }
    };
    let plain = parts.iter().map(inline_text).collect::<Vec<_>>().join("");
    let start = utf16_to_byte(&plain, selected.start).context("选区起点不在文字边界")?;
    let end = utf16_to_byte(&plain, selected.end).context("选区终点不在文字边界")?;
    anyhow::ensure!(start < end, "未选择文字");
    let is_active = |part: &Inline| match mark {
        1 => part.marks().bold,
        2 => part.marks().italic,
        15 => part.marks().strikethrough,
        16 => part.marks().underline,
        3 => matches!(inline_base(part), Inline::Code { .. }),
        _ => false,
    };
    let mut scan = 0;
    let mut all_active = true;
    for part in parts.iter() {
        let next = scan + inline_text(part).len();
        if next > start && scan < end {
            all_active &= is_active(part);
        }
        scan = next;
    }
    let mut offset = 0;
    let mut out = vec![];
    for part in parts.iter() {
        let text = inline_text(part);
        let limit = offset + text.len();
        if limit <= start || offset >= end {
            out.push(part.clone());
        } else {
            let lo = start.max(offset) - offset;
            let hi = end.min(limit) - offset;
            // A citation is a complete immutable source identity. Presentation
            // marks may toggle on the complete label, never part of its span.
            if part.source_ref().is_some() {
                anyhow::ensure!(
                    lo == 0 && hi == text.len(),
                    "必须完整选中来源引用才能改变其格式"
                );
                anyhow::ensure!(!matches!(mark, 3 | 8), "不能把来源引用改为代码或外部链接");
            }
            if inline_link(part).is_some() {
                anyhow::ensure!(
                    !matches!(mark, 3 | 8),
                    "请先明确移除原链接，再改为代码或添加链接"
                );
            }
            if lo > 0 {
                out.push(piece(part, text[..lo].to_owned())?);
            }
            let selected = if lo == 0 && hi == text.len() {
                part.clone()
            } else {
                piece(part, text[lo..hi].to_owned())?
            };
            let mut marks = selected.marks();
            let updated = match mark {
                1 => {
                    marks.bold = !all_active;
                    selected.set_marks(marks)
                }
                2 => {
                    marks.italic = !all_active;
                    selected.set_marks(marks)
                }
                15 => {
                    marks.strikethrough = !all_active;
                    selected.set_marks(marks)
                }
                16 => {
                    marks.underline = !all_active;
                    selected.set_marks(marks)
                }
                3 => {
                    let text = inline_text(&selected).to_owned();
                    let base = if all_active {
                        Inline::Text { text }
                    } else {
                        Inline::Code { text }
                    };
                    base.set_marks(marks)
                }
                8 => Inline::Link {
                    text: inline_text(&selected).to_owned(),
                    url: url.to_owned(),
                }
                .set_marks(marks),
                9 => {
                    if matches!(inline_base(&selected), Inline::Code { .. }) {
                        Inline::Text {
                            text: inline_text(&selected).to_owned(),
                        }
                    } else {
                        selected.set_marks(InlineMarks::default())
                    }
                }
                _ => return Err(anyhow!("未知内联格式")),
            };
            out.push(updated);
            if hi < text.len() {
                out.push(piece(part, text[hi..].to_owned())?);
            }
        }
        offset = limit;
    }
    *parts = compact_inline(out);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_pdf::notes::{NoteBlock, SourceLink};
    #[test]
    fn localized_replacement_preserves_mixed_marks_and_identity() {
        let mut b = NoteBlock::new(BlockContent::Paragraph {
            content: vec![
                Inline::Bold {
                    text: "甲😀乙".into(),
                },
                Inline::Italic {
                    text: "尾部".into(),
                },
            ],
        });
        let id = b.id;
        edit_block_text_lossless(&mut b.content, "甲😄乙尾部").unwrap();
        assert_eq!(b.id, id);
        assert!(
            matches!(b.content,BlockContent::Paragraph{content} if content==vec![Inline::Bold{text:"甲😄乙".into()},Inline::Italic{text:"尾部".into()}])
        );
    }
    #[test]
    fn editing_around_citation_retains_full_source_and_rejects_crossing() {
        let source = SourceLink::new("unit-test", "[引用]");
        let cite = Inline::Citation {
            source: source.clone(),
        };
        let mut parts = vec![
            Inline::Text {
                text: "before ".into(),
            },
            cite.clone(),
            Inline::Italic {
                text: " after".into(),
            },
        ];
        edit_inline_lossless(&mut parts, "new [引用] after").unwrap();
        assert_eq!(parts[1], cite);
        let unchanged = parts.clone();
        assert!(edit_inline_lossless(&mut parts, "new broken after").is_err());
        assert_eq!(parts, unchanged);
    }
    #[test]
    fn replacing_inside_link_keeps_url_and_runs_around_it() {
        let url = "https://example.org/".to_string();
        let mut parts = vec![
            Inline::Text { text: "[".into() },
            Inline::Link {
                text: "abc".into(),
                url: url.clone(),
            },
            Inline::Text { text: "]".into() },
        ];
        edit_inline_lossless(&mut parts, "[aBc]").unwrap();
        assert_eq!(
            parts[1],
            Inline::Link {
                text: "aBc".into(),
                url: url.clone()
            }
        );
        let before = parts.clone();
        assert!(edit_inline_lossless(&mut parts, "[]").is_err());
        assert_eq!(parts, before);
    }
    #[test]
    fn utf16_marks_keep_unicode_boundaries_and_unselected_format() {
        let mut block = BlockContent::Paragraph {
            content: vec![
                Inline::Text {
                    text: "甲😀乙".into(),
                },
                Inline::Italic { text: "末".into() },
            ],
        };
        mark_selected_inline(&mut block, 1..3, 1, "").unwrap();
        assert!(
            matches!(&block,BlockContent::Paragraph{content} if content==&vec![Inline::Text{text:"甲".into()},Inline::Bold{text:"😀".into()},Inline::Text{text:"乙".into()},Inline::Italic{text:"末".into()}])
        );
        let before = block.clone();
        assert!(mark_selected_inline(&mut block, 2..3, 1, "").is_err());
        assert_eq!(block, before);
    }
    #[test]
    fn list_localized_edit_keeps_formats_and_structural_deletion_is_explicit() {
        let mut block = BlockContent::Bulleted {
            items: vec![
                vec![Inline::Bold { text: "A".into() }],
                vec![Inline::Italic { text: "B".into() }],
            ],
        };
        edit_block_text_lossless(&mut block, "AA\nB").unwrap();
        assert!(
            matches!(&block,BlockContent::Bulleted{items} if items==&vec![vec![Inline::Bold{text:"AA".into()}],vec![Inline::Italic{text:"B".into()}]])
        );
        let before = block.clone();
        assert!(edit_block_text_lossless(&mut block, "AA").is_err());
        assert_eq!(block, before);
    }
    #[test]
    fn table_never_roundtrips_through_pipe_delimited_text() {
        let mut block = BlockContent::Table {
            headers: vec!["A | B".into()],
            rows: vec![vec!["x\ny".into()]],
        };
        let before = block.clone();
        assert!(edit_block_text_lossless(&mut block, "A|B\nx|y").is_err());
        assert_eq!(block, before);
    }
    #[test]
    fn combined_marks_toggle_without_losing_unselected_marks_or_unicode() {
        let mut block = BlockContent::Paragraph {
            content: vec![Inline::Bold {
                text: "甲😀乙".into(),
            }],
        };
        mark_selected_inline(&mut block, 1..3, 2, "").unwrap();
        let BlockContent::Paragraph { content } = &block else {
            panic!()
        };
        assert_eq!(content.len(), 3);
        assert_eq!(content[1].plain_text(), "😀");
        assert_eq!(
            content[1].marks(),
            InlineMarks {
                bold: true,
                italic: true,
                ..Default::default()
            }
        );
        mark_selected_inline(&mut block, 1..3, 1, "").unwrap();
        let BlockContent::Paragraph { content } = &block else {
            panic!()
        };
        assert_eq!(
            content[1],
            Inline::Italic {
                text: "😀".into()
            }
        );
        mark_selected_inline(&mut block, 1..3, 16, "").unwrap();
        let BlockContent::Paragraph { content } = &block else {
            panic!()
        };
        assert!(content[1].marks().italic && content[1].marks().underline);
    }
    #[test]
    fn styled_link_label_partial_format_and_text_edit_preserve_destination() {
        let url = "https://example.org/".to_string();
        let mut block = BlockContent::Paragraph {
            content: vec![
                Inline::Link {
                    text: "abcd".into(),
                    url: url.clone(),
                }
                .set_marks(InlineMarks {
                    bold: true,
                    ..Default::default()
                }),
            ],
        };
        mark_selected_inline(&mut block, 1..3, 15, "").unwrap();
        let BlockContent::Paragraph { content } = &mut block else {
            panic!()
        };
        assert_eq!(content.len(), 3);
        assert!(content.iter().all(|i| inline_link(i) == Some(url.as_str())));
        assert!(content[1].marks().strikethrough);
        edit_inline_lossless(content, "aBcd").unwrap();
        assert!(content.iter().all(|i| inline_link(i) == Some(url.as_str())));
        assert!(content[1].marks().bold && content[1].marks().strikethrough);
    }
    #[test]
    fn styled_citation_remains_indivisible_and_clear_formats_preserves_source() {
        let source = SourceLink::new("unit-test", "[引用]");
        let mut block = BlockContent::Paragraph {
            content: vec![Inline::Citation {
                source: source.clone(),
            }],
        };
        assert!(mark_selected_inline(&mut block, 1..2, 1, "").is_err());
        let full = 0..source.label.encode_utf16().count();
        mark_selected_inline(&mut block, full.clone(), 1, "").unwrap();
        let BlockContent::Paragraph { content } = &block else {
            panic!()
        };
        assert_eq!(content[0].source_ref(), Some(&source));
        assert!(content[0].marks().bold);
        let before = block.clone();
        assert!(edit_block_text_lossless(&mut block, "different").is_err());
        assert_eq!(block, before);
        mark_selected_inline(&mut block, full, 9, "").unwrap();
        let BlockContent::Paragraph { content } = &block else {
            panic!()
        };
        assert_eq!(content[0], Inline::Citation { source });
    }
}

#[cfg(test)]
mod draft_history_tests {
    use super::*;
    use litshop_pdf::notes::{NoteBlock, SourceLink};

    fn view(doc: &NoteDocument, block: usize, offset: usize, caret: u32) -> DraftView {
        DraftView {
            block_id: Some(doc.blocks[block].id.to_string()),
            block_offset: offset,
            visual_caret: DraftCaret { line: 0, character: caret },
            title_caret: DraftCaret { line: 0, character: 2 },
            ..Default::default()
        }
    }
    fn complex_note() -> NoteDocument {
        let mut citation = SourceLink::new("paper-uuid", "[可靠来源]");
        citation.attachment_id = Some("attachment-uuid".into());
        citation.attachment_version = Some(3);
        citation.page = Some(7);
        let mut note = NoteDocument::new("研究笔记");
        note.revision = 9;
        note.blocks = vec![
            NoteBlock::new(BlockContent::Paragraph { content: vec![
                Inline::Bold { text: "甲😀乙".into() },
                Inline::Text { text: " ".into() },
                Inline::Citation { source: citation.clone() }.set_marks(InlineMarks {
                    bold: true, underline: true, ..Default::default()
                }),
                Inline::Link { text: "link".into(), url: "https://example.org/source".into() }
            ] }),
            NoteBlock::new(BlockContent::Table {
                headers: vec!["A|B".into(), "C".into()],
                rows: vec![vec!["line\nvalue".into(), "😀".into()]],
            }),
            NoteBlock::new(BlockContent::Numbered { items: vec![
                vec![Inline::Italic { text: "one".into() }],
                vec![Inline::Code { text: "two".into() }],
            ] }),
            NoteBlock::new(BlockContent::Image {
                resource_id: "image-resource".into(), alt: "图示".into(), source: Some(citation),
            }),
        ];
        note.validate().unwrap();
        note
    }

    #[test]
    fn structural_steps_keep_pending_typing_and_exact_views_and_document() {
        let saved = complex_note();
        let mut model = saved.clone();
        let mut history = DraftHistory::new(&model, true);
        let original_view = view(&model, 0, 0, 1);
        history.remember_view(original_view.clone());

        let mut typed = model.clone();
        typed.title = "研究笔记 · 😀".into();
        let BlockContent::Paragraph { content } = &mut typed.blocks[0].content else { panic!() };
        edit_inline_lossless(content, "甲😀乙追加 [可靠来源]link").unwrap();
        let typed_view = view(&typed, 0, 0, 6);
        let mut formatted = typed.clone();
        mark_selected_inline(&mut formatted.blocks[0].content, 1..3, 2, "").unwrap();
        history.commit(&mut model, &typed, &formatted, typed_view.clone()).unwrap();
        assert_eq!(history.undo.len(), 2); // pending typing and format are distinct
        let format_view = view(&formatted, 0, 0, 3);
        history.remember_view(format_view.clone());

        let mut moved = formatted.clone();
        moved.blocks.swap(0, 1);
        history.commit(&mut model, &formatted, &moved, format_view.clone()).unwrap();
        let mut table_view = view(&moved, 0, 0, 0);
        table_view.cell = Some(DraftCell { row: 1, col: 1, caret: DraftCaret { line: 0, character: 2 } });
        table_view.focus = DraftFocus::Cell;
        history.remember_view(table_view.clone());

        let mut table = moved.clone();
        let BlockContent::Table { headers, rows } = &mut table.blocks[0].content else { panic!() };
        headers.push("新增列".into());
        rows[0].push("x|y\n😀".into());
        rows.push(vec![String::new(); 3]);
        history.commit(&mut model, &moved, &table, table_view.clone()).unwrap();
        let list_view = view(&table, 2, 0, 4);
        history.remember_view(list_view.clone());

        let mut list = table.clone();
        let BlockContent::Numbered { items } = &mut list.blocks[2].content else { panic!() };
        items.remove(1);
        list.blocks.insert(3, NoteBlock::paragraph("新增"));
        history.commit(&mut model, &table, &list, list_view.clone()).unwrap();
        let image_view = view(&list, 4, 0, 2);
        history.remember_view(image_view.clone());

        let mut deleted = list.clone();
        deleted.blocks.remove(4);
        history.commit(&mut model, &list, &deleted, image_view.clone()).unwrap();
        let no_selection = DraftView { focus: DraftFocus::Title, ..Default::default() };
        history.remember_view(no_selection.clone());

        let undo_expected = [
            (&list, &image_view), (&table, &list_view), (&moved, &table_view),
            (&formatted, &format_view), (&typed, &typed_view), (&saved, &original_view),
        ];
        let mut current_view = no_selection.clone();
        for (expected, expected_view) in undo_expected {
            let pending = model.clone();
            let restored = history.step(&mut model, &pending, current_view, false).unwrap();
            assert_eq!(&model, expected);
            assert_eq!(&restored, expected_view);
            assert_eq!(model.revision, 9);
            current_view = restored;
        }
        assert!(!history.model_dirty());
        let redo_expected = [
            (&typed, &typed_view), (&formatted, &format_view), (&moved, &table_view),
            (&table, &list_view), (&list, &image_view), (&deleted, &no_selection),
        ];
        for (expected, expected_view) in redo_expected {
            let pending = model.clone();
            let restored = history.step(&mut model, &pending, current_view, true).unwrap();
            assert_eq!(&model, expected);
            assert_eq!(&restored, expected_view);
            current_view = restored;
        }
        assert!(history.model_dirty());
        // Original durable identity and the original source document stay
        // untouched throughout the model-only steps.
        assert_eq!(saved.revision, 9);
        assert_eq!(saved.blocks.len(), 4);
        assert!(
            matches!(&saved.blocks[3].content, BlockContent::Image { resource_id, source: Some(s), .. }
                if resource_id == "image-resource" && s.attachment_version == Some(3))
        );
    }

    #[test]
    fn failed_edit_and_divergent_redo_are_transactional_and_saved_dirty_is_exact() {
        let saved = complex_note();
        let mut model = saved.clone();
        let mut history = DraftHistory::new(&model, true);
        let first_view = view(&model, 0, 0, 2);
        history.remember_view(first_view.clone());
        let mut changed = saved.clone();
        changed.title = "draft".into();
        history.commit(&mut model, &saved, &changed, first_view.clone()).unwrap();
        let changed_view = view(&model, 1, 0, 0);
        history.remember_view(changed_view.clone());
        let pending = model.clone();
        assert_eq!(history.step(&mut model, &pending, changed_view.clone(), false).unwrap(), first_view);
        assert_eq!(model, saved);
        assert!(!history.model_dirty());
        let counts = (history.undo.len(), history.redo.len(), history.total_bytes());
        let view_before = history.model_view.clone();
        let mut invalid = saved.clone();
        invalid.blocks.push(invalid.blocks[0].clone());
        assert!(history.commit(&mut model, &saved, &invalid, first_view.clone()).is_err());
        assert_eq!(model, saved);
        assert_eq!(history.model_view, view_before);
        assert_eq!(counts, (history.undo.len(), history.redo.len(), history.total_bytes()));

        let mut divergent = saved.clone();
        divergent.title = "new typing".into();
        assert!(history.step(&mut model, &divergent, first_view.clone(), true).is_err());
        assert_eq!(model, saved);
        assert_eq!(counts, (history.undo.len(), history.redo.len(), history.total_bytes()));
        // Explicit undo of valid pending typing restores the previous model,
        // and redo now restores that exact text, not the discarded branch.
        assert_eq!(history.step(&mut model, &divergent, first_view.clone(), false).unwrap(), first_view);
        assert_eq!(history.redo.len(), 1);
        let pending = model.clone();
        history.step(&mut model, &pending, first_view.clone(), true).unwrap();
        assert_eq!(model, divergent);
        assert!(history.model_dirty());

        let pending = model.clone();
        history.step(&mut model, &pending, first_view.clone(), false).unwrap();
        assert_eq!(model, saved);
        let mut new_commit = saved.clone();
        new_commit.title = "different branch".into();
        history.commit(&mut model, &saved, &new_commit, first_view.clone()).unwrap();
        assert!(history.redo.is_empty());
        assert!(history.model_dirty());
        // The Save event alone advances the durable baseline in the UI.
        model.revision += 1;
        history.reset_saved(&model);
        assert!(!history.model_dirty());
        assert!(history.undo.is_empty() && history.redo.is_empty());
        let stale = saved.clone();
        let pending = model.clone();
        assert!(history.commit(&mut model, &pending, &stale, first_view).is_err());
        assert_eq!(model.revision, 10);
    }

    #[test]
    fn history_shared_count_cap_preserves_dirty_after_oldest_eviction() {
        let saved = complex_note();
        let mut model = saved.clone();
        let mut history = DraftHistory::new(&model, true);
        let view = view(&model, 0, 0, 0);
        history.remember_view(view.clone());
        for i in 0..DRAFT_HISTORY_LIMIT + 6 {
            let pending = model.clone();
            let mut next = pending.clone();
            next.title = format!("draft {i}");
            history.commit(&mut model, &pending, &next, view.clone()).unwrap();
        }
        assert_eq!(history.undo.len(), DRAFT_HISTORY_LIMIT);
        assert!(history.truncated());
        while !history.undo.is_empty() {
            let pending = model.clone();
            history.step(&mut model, &pending, view.clone(), false).unwrap();
            assert!(history.undo.len() + history.redo.len() <= DRAFT_HISTORY_LIMIT);
            assert!(history.total_bytes() <= DRAFT_HISTORY_BUDGET);
        }
        assert_ne!(model, saved);
        assert!(history.model_dirty()); // history emptiness is NOT savedness
    }

    #[test]
    fn oversized_snapshot_refuses_lossy_undo_and_never_falsely_saved() {
        let mut saved = NoteDocument::new("large note");
        for _ in 0..5 {
            saved.blocks.push(NoteBlock::paragraph("x".repeat(4 * 1024 * 1024)));
        }
        saved.validate().unwrap();
        let mut model = saved.clone();
        let mut history = DraftHistory::new(&model, true);
        let view = view(&model, 0, 0, 0);
        history.remember_view(view.clone());
        let mut changed = saved.clone();
        changed.title = "oversized edit".into();
        // A legal document edit remains possible; the cutoff prevents
        // pretending the older snapshot can be recovered.
        history.commit(&mut model, &saved, &changed, view.clone()).unwrap();
        assert!(history.undo.is_empty());
        assert!(history.truncated());
        assert!(history.model_dirty());
        let mut pending = changed.clone();
        pending.title = "uncommitted oversized".into();
        assert!(history.step(&mut model, &pending, view, false).is_err());
        assert_eq!(model, changed);
        assert_eq!(history.total_bytes(), 0);
        assert!(history.model_dirty());
    }

    #[test]
    fn shared_byte_cap_keeps_only_complete_snapshot_transitions() {
        let mut saved = NoteDocument::new("medium note");
        saved.blocks.push(NoteBlock::paragraph("a".repeat(3 * 1024 * 1024)));
        saved.blocks.push(NoteBlock::paragraph("b".repeat(3 * 1024 * 1024)));
        let mut model = saved.clone();
        let mut history = DraftHistory::new(&model, true);
        let view = view(&model, 0, 0, 0);
        history.remember_view(view.clone());
        let mut versions = vec![saved];
        for i in 0..3 {
            let pending = model.clone();
            let mut next = pending.clone();
            next.title = format!("draft {i}");
            history.commit(&mut model, &pending, &next, view.clone()).unwrap();
            versions.push(next);
            assert!(history.total_bytes() <= DRAFT_HISTORY_BUDGET);
        }
        assert_eq!(history.undo.len(), 2);
        for index in [2, 1] {
            let pending = model.clone();
            history.step(&mut model, &pending, view.clone(), false).unwrap();
            assert_eq!(model, versions[index]);
            assert!(history.total_bytes() <= DRAFT_HISTORY_BUDGET);
        }
        assert!(history.undo.is_empty() && history.model_dirty());
        for index in [2, 3] {
            let pending = model.clone();
            history.step(&mut model, &pending, view.clone(), true).unwrap();
            assert_eq!(model, versions[index]);
            assert!(history.total_bytes() <= DRAFT_HISTORY_BUDGET);
        }
    }
}
