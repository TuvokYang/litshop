//! Typed and revisioned research-note model. No HTML is executed.
use crate::PdfAnchor;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

pub const NOTE_FORMAT_VERSION: u32 = 1;
const MAX_BLOCKS: usize = 20_000;
const MAX_TEXT: usize = 4 * 1024 * 1024;
const MAX_JSON: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceLink {
    pub unit_id: String,
    pub attachment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_timestamp_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragment: Option<String>,
    pub annotation_id: Option<String>,
    /// Immutable selected annotation receipt. All three fields are present
    /// together for newly reviewed PDF annotation notes; legacy links remain unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    pub block_id: Option<Uuid>,
    pub anchor: Option<PdfAnchor>,
    pub label: String,
}
/// Orthogonal presentation marks. Unknown mark keys are rejected rather
/// than silently losing formatting from an unsupported newer client.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct InlineMarks {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub underline: bool,
}
impl InlineMarks {
    pub fn is_empty(self) -> bool {
        !(self.bold || self.italic || self.strikethrough || self.underline)
    }
    pub fn union(self, other: Self) -> Self {
        Self {
            bold: self.bold || other.bold,
            italic: self.italic || other.italic,
            strikethrough: self.strikethrough || other.strikethrough,
            underline: self.underline || other.underline,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Inline {
    Text {
        text: String,
    },
    Bold {
        text: String,
    },
    Italic {
        text: String,
    },
    Code {
        text: String,
    },
    Link {
        text: String,
        url: String,
    },
    Citation {
        source: SourceLink,
    },
    /// One orthogonal mark set around exactly one Text, Code, Link, or
    /// Citation. Arbitrary nested wrappers are not admitted. Older note
    /// JSON has no changes to its existing variants or projections.
    Formatted {
        content: Box<Inline>,
        marks: InlineMarks,
    },
}
impl Inline {
    pub fn marks(&self) -> InlineMarks {
        match self {
            Self::Bold { .. } => InlineMarks {
                bold: true,
                ..Default::default()
            },
            Self::Italic { .. } => InlineMarks {
                italic: true,
                ..Default::default()
            },
            Self::Formatted { marks, .. } => *marks,
            _ => InlineMarks::default(),
        }
    }
    /// Display text without losing the identity of its underlying source.
    pub fn plain_text(&self) -> &str {
        let mut item = self;
        while let Self::Formatted { content, .. } = item {
            item = content;
        }
        match item {
            Self::Text { text }
            | Self::Bold { text }
            | Self::Italic { text }
            | Self::Code { text }
            | Self::Link { text, .. } => text,
            Self::Citation { source } => &source.label,
            Self::Formatted { .. } => unreachable!(),
        }
    }
    pub fn source_ref(&self) -> Option<&SourceLink> {
        let mut item = self;
        while let Self::Formatted { content, .. } = item {
            item = content;
        }
        if let Self::Citation { source } = item {
            Some(source)
        } else {
            None
        }
    }
    /// Replace presentation marks while retaining the underlying text,
    /// code, link destination or complete citation identity. Simple bold
    /// and italic text use the legacy variants for interoperability.
    pub fn set_marks(self, marks: InlineMarks) -> Self {
        let base = match self {
            Self::Bold { text } | Self::Italic { text } => Self::Text { text },
            Self::Formatted { content, .. } => *content,
            base => base,
        };
        if marks.is_empty() {
            return base;
        }
        if let Self::Text { text } = &base {
            if marks
                == (InlineMarks {
                    bold: true,
                    ..Default::default()
                })
            {
                return Self::Bold { text: text.clone() };
            }
            if marks
                == (InlineMarks {
                    italic: true,
                    ..Default::default()
                })
            {
                return Self::Italic { text: text.clone() };
            }
        }
        Self::Formatted {
            content: Box::new(base),
            marks,
        }
    }
    pub fn add_marks(self, marks: InlineMarks) -> Self {
        let combined = self.marks().union(marks);
        self.set_marks(combined)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockContent {
    Paragraph {
        content: Vec<Inline>,
    },
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Quote {
        content: Vec<Inline>,
        source: Option<SourceLink>,
    },
    Bulleted {
        items: Vec<Vec<Inline>>,
    },
    Numbered {
        items: Vec<Vec<Inline>>,
    },
    Task {
        done: bool,
        content: Vec<Inline>,
    },
    Code {
        language: Option<String>,
        text: String,
    },
    Formula {
        latex: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Image {
        resource_id: String,
        alt: String,
        /// Exact source attachment/version (and optional region, chapter
        /// or timestamp). Kept with the image when moving/editing blocks.
        /// Legacy images have no source and serialize identically.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<SourceLink>,
    },
    Reference {
        source: SourceLink,
    },
    Divider,
    /// Imported unsupported markup is retained literally, never evaluated.
    ImportedMarkup {
        format: String,
        source: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoteBlock {
    pub id: Uuid,
    pub content: BlockContent,
}
impl NoteBlock {
    pub fn new(content: BlockContent) -> Self {
        Self {
            id: Uuid::new_v4(),
            content,
        }
    }
    pub fn paragraph(text: impl Into<String>) -> Self {
        Self::new(BlockContent::Paragraph {
            content: vec![Inline::Text { text: text.into() }],
        })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoteDocument {
    pub format_version: u32,
    pub note_id: Uuid,
    pub revision: u64,
    pub title: String,
    pub blocks: Vec<NoteBlock>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum NoteOperation {
    Insert {
        after: Option<Uuid>,
        block: NoteBlock,
    },
    Replace {
        id: Uuid,
        content: BlockContent,
    },
    Delete {
        id: Uuid,
    },
    Move {
        id: Uuid,
        after: Option<Uuid>,
    },
    SetTitle {
        title: String,
    },
}
impl NoteDocument {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            format_version: NOTE_FORMAT_VERSION,
            note_id: Uuid::new_v4(),
            revision: 0,
            title: title.into(),
            blocks: vec![],
        }
    }
    /// Optimistic transaction; invalid changes do not mutate the old document.
    pub fn apply(&self, expected_revision: u64, ops: &[NoteOperation]) -> Result<Self> {
        ensure!(expected_revision == self.revision, "note revision conflict");
        ensure!(
            !ops.is_empty() && ops.len() <= MAX_BLOCKS,
            "empty or oversized edit"
        );
        self.validate()?;
        let mut next = self.clone();
        for op in ops {
            match op {
                NoteOperation::Insert { after, block } => {
                    ensure!(
                        !next.blocks.iter().any(|b| b.id == block.id),
                        "duplicate block id"
                    );
                    let index = insertion(&next.blocks, *after)?;
                    next.blocks.insert(index, block.clone());
                }
                NoteOperation::Replace { id, content } => {
                    let i = index(&next.blocks, *id)?;
                    next.blocks[i].content = content.clone();
                }
                NoteOperation::Delete { id } => {
                    let i = index(&next.blocks, *id)?;
                    next.blocks.remove(i);
                }
                NoteOperation::Move { id, after } => {
                    ensure!(Some(*id) != *after, "cannot move block after itself");
                    let i = index(&next.blocks, *id)?;
                    let b = next.blocks.remove(i);
                    let i = insertion(&next.blocks, *after)?;
                    next.blocks.insert(i, b);
                }
                NoteOperation::SetTitle { title } => next.title = title.clone(),
            }
            ensure!(next.blocks.len() <= MAX_BLOCKS, "too many blocks");
        }
        next.revision = next
            .revision
            .checked_add(1)
            .context("note revision overflow")?;
        next.validate()?;
        Ok(next)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.format_version == NOTE_FORMAT_VERSION && !self.note_id.is_nil(),
            "invalid note format or id"
        );
        check_text(&self.title)?;
        ensure!(self.blocks.len() <= MAX_BLOCKS, "too many note blocks");
        let mut ids = HashSet::new();
        for b in &self.blocks {
            ensure!(
                !b.id.is_nil() && ids.insert(b.id),
                "duplicate/invalid block"
            );
            validate_block(&b.content)?;
        }
        struct Count(usize);
        impl std::io::Write for Count {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0 = self.0.saturating_add(b.len());
                if self.0 > MAX_JSON {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "oversized note",
                    ))
                } else {
                    Ok(b.len())
                }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        serde_json::to_writer(Count(0), self)?;
        Ok(())
    }
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_JSON, "oversized note");
        let d: Self = serde_json::from_slice(bytes)?;
        d.validate()?;
        Ok(d)
    }
    pub fn to_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        Ok(serde_json::to_vec(self)?)
    }
    /// Stable source references are available for a backlink index.
    pub fn references(&self) -> Vec<(Uuid, SourceLink)> {
        let mut out = Vec::new();
        for b in &self.blocks {
            let mut add = |s: &SourceLink| out.push((b.id, s.clone()));
            fn visit(v: &[Inline], mut add: impl FnMut(&SourceLink)) {
                for i in v {
                    if let Some(source) = i.source_ref() {
                        add(source);
                    }
                }
            }
            match &b.content {
                BlockContent::Paragraph { content }
                | BlockContent::Heading { content, .. }
                | BlockContent::Task { content, .. } => visit(content, &mut add),
                BlockContent::Quote { content, source } => {
                    visit(content, &mut add);
                    if let Some(s) = source {
                        add(s);
                    }
                }
                BlockContent::Bulleted { items } | BlockContent::Numbered { items } => {
                    for i in items {
                        visit(i, &mut add);
                    }
                }
                BlockContent::Reference { source } => add(source),
                BlockContent::Image {
                    source: Some(source),
                    ..
                } => add(source),
                _ => {}
            }
        }
        out
    }
    /// Markdown projection; typed JSON remains authoritative, since Markdown
    /// cannot encode every source coordinate and stable block identity.
    pub fn to_markdown(&self) -> Result<String> {
        self.to_markdown_projection(false)
    }
    fn to_markdown_projection(&self, legacy: bool) -> Result<String> {
        self.validate()?;
        let mut out = String::new();
        if !self.title.is_empty() {
            out.push_str(&format!("# {}\n\n", esc(&self.title)));
        }
        for b in &self.blocks {
            let text = match &b.content {
                BlockContent::Paragraph { content } => inline_md(content, legacy),
                BlockContent::Heading { level, content } => {
                    format!(
                        "{} {}",
                        "#".repeat(*level as usize),
                        inline_md(content, legacy)
                    )
                }
                BlockContent::Quote { content, source } => {
                    let mut s = inline_md(content, legacy)
                        .lines()
                        .map(|l| format!("> {l}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(sourcelink) = source {
                        s.push_str(&format!("\n> {}", source_md(sourcelink, legacy)));
                    }
                    s
                }
                BlockContent::Bulleted { items } => items
                    .iter()
                    .map(|i| format!("- {}", inline_md(i, legacy)))
                    .collect::<Vec<_>>()
                    .join("\n"),
                BlockContent::Numbered { items } => items
                    .iter()
                    .enumerate()
                    .map(|(n, i)| format!("{}. {}", n + 1, inline_md(i, legacy)))
                    .collect::<Vec<_>>()
                    .join("\n"),
                BlockContent::Task { done, content } => format!(
                    "- [{}] {}",
                    if *done { "x" } else { " " },
                    inline_md(content, legacy)
                ),
                BlockContent::Code { language, text } => {
                    fenced(language.as_deref().unwrap_or(""), text)
                }
                BlockContent::Formula { latex } => {
                    format!("$$\n{}\n$$", latex.replace("$$", "\\$\\$"))
                }
                BlockContent::Table { headers, rows } => {
                    let row = |v: &Vec<String>| {
                        format!(
                            "| {} |",
                            v.iter()
                                .map(|s| esc(s).replace('|', "\\|").replace('\n', " "))
                                .collect::<Vec<_>>()
                                .join(" | ")
                        )
                    };
                    let mut s = row(headers);
                    s.push('\n');
                    s.push_str(&row(&vec!["---".into(); headers.len()]));
                    for r in rows {
                        s.push('\n');
                        s.push_str(&row(r));
                    }
                    s
                }
                BlockContent::Image {
                    resource_id,
                    alt,
                    source,
                } => {
                    if let Some(source) = source {
                        // Linked image is an ordinary Markdown visual, but
                        // the exact bounded source payload in its title
                        // makes intrinsic provenance round-trip, including
                        // labels, revision, delta, and quote/geometry.
                        format!(
                            "[![{}](lit-resource:{})]({} \"{}\")",
                            rich_md_text(alt),
                            resource_id,
                            rich_md_url(&source.to_uri()?),
                            image_source_title(source)?
                        )
                    } else {
                        format!("![{}](lit-resource:{})", esc(alt), resource_id)
                    }
                }
                BlockContent::Reference { source } => source_md(source, legacy),
                BlockContent::Divider => "---".into(),
                BlockContent::ImportedMarkup { source, .. } => fenced("text", source),
            };
            out.push_str(&text);
            out.push_str("\n\n");
        }
        ensure!(out.len() <= MAX_JSON, "oversized Markdown projection");
        Ok(out)
    }
}
fn index(b: &[NoteBlock], id: Uuid) -> Result<usize> {
    b.iter()
        .position(|b| b.id == id)
        .context("note block missing")
}
fn insertion(b: &[NoteBlock], after: Option<Uuid>) -> Result<usize> {
    match after {
        None => Ok(0),
        Some(id) => Ok(index(b, id)? + 1),
    }
}
fn check_text(s: &str) -> Result<()> {
    ensure!(s.len() <= MAX_TEXT, "note content too large");
    Ok(())
}
fn resource_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn validate_source(s: &SourceLink) -> Result<()> {
    ensure!(resource_id(&s.unit_id), "invalid source unit id");
    for id in [&s.attachment_id, &s.annotation_id, &s.delta_id]
        .into_iter()
        .flatten()
    {
        ensure!(resource_id(id), "invalid source id");
    }
    let has_receipt=s.unit_revision.is_some()||s.annotation_sha256.is_some()||s.source_sha256.is_some();
    if has_receipt{
        let valid_digest=|value:&Option<String>|value.as_ref().is_some_and(|v|v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)));
        ensure!(s.unit_revision.is_some_and(|r|r>0)&&valid_digest(&s.annotation_sha256)&&valid_digest(&s.source_sha256)
            &&s.annotation_id.is_some()&&s.attachment_id.is_some()&&s.attachment_version.is_some(),"incomplete annotation source receipt");
    }
    if let Some(v) = s.attachment_version {
        ensure!(
            v > 0 && s.attachment_id.is_some(),
            "invalid source attachment version"
        );
    }
    ensure!(
        s.delta_id.is_none() || s.attachment_id.is_some(),
        "source delta requires attachment"
    );
    ensure!(
        s.timestamp_ms.is_none() || s.attachment_id.is_some(),
        "timestamp requires attachment"
    );
    if let Some(end) = s.end_timestamp_ms {
        ensure!(
            s.timestamp_ms.is_some_and(|start| end >= start),
            "invalid media range"
        );
    }
    ensure!(
        s.chapter.is_none_or(|chapter| chapter > 0)
            && ((s.chapter.is_none() && s.fragment.is_none()) || s.attachment_id.is_some()),
        "invalid publication location"
    );
    if let Some(fragment) = &s.fragment {
        ensure!(
            !fragment.is_empty()
                && fragment.len() <= 512
                && !fragment.chars().any(char::is_control),
            "invalid publication fragment"
        );
    }
    if let Some(page) = s.page {
        ensure!(
            page > 0 && s.attachment_id.is_some(),
            "invalid page-only source"
        );
        ensure!(
            s.anchor.as_ref().is_none_or(|a| a.page == page),
            "source page conflicts with PDF anchor"
        );
    }
    ensure!(
        s.page.is_none()
            || (s.timestamp_ms.is_none() && s.chapter.is_none() && s.fragment.is_none()),
        "incompatible PDF page/media/publication locations"
    );
    ensure!(
        s.anchor.is_none()
            || (s.timestamp_ms.is_none() && s.chapter.is_none() && s.fragment.is_none()),
        "incompatible PDF/media/publication locations"
    );
    ensure!(
        s.timestamp_ms.is_none() || (s.chapter.is_none() && s.fragment.is_none()),
        "incompatible media/publication locations"
    );
    if let Some(a) = &s.anchor {
        ensure!(a.page > 0, "invalid page anchor");
        a.validate_geometry()?;
        for t in [&a.quote, &a.prefix, &a.suffix].into_iter().flatten() {
            check_text(t)?;
        }
    }
    check_text(&s.label)
}
fn validate_inline(i: &Inline) -> Result<()> {
    match i {
        Inline::Text { text }
        | Inline::Bold { text }
        | Inline::Italic { text }
        | Inline::Code { text } => check_text(text)?,
        Inline::Link { text, url } => {
            check_text(text)?;
            ensure!(safe_link(url), "unsafe link URI");
        }
        Inline::Citation { source } => validate_source(source)?,
        Inline::Formatted { content, marks } => {
            ensure!(
                !marks.is_empty(),
                "formatted inline must have at least one mark"
            );
            ensure!(
                matches!(
                    content.as_ref(),
                    Inline::Text { .. }
                        | Inline::Code { .. }
                        | Inline::Link { .. }
                        | Inline::Citation { .. }
                ),
                "formatted inline must wrap one unformatted text/code/link/citation"
            );
            validate_inline(content)?;
        }
    }
    Ok(())
}
fn validate_inlines(v: &[Inline]) -> Result<()> {
    ensure!(v.len() <= MAX_BLOCKS, "too many inlines");
    for i in v {
        validate_inline(i)?;
    }
    Ok(())
}
// Sourced images are bound to an exact attachment version, not a
// mutable unit title or guessed page. Bound the complete source payload
// to keep linked-image Markdown title projection/decoding finite.
const IMAGE_SOURCE_TITLE_PREFIX: &str = "lit-image-source-v1:";
const MAX_IMAGE_SOURCE_JSON: usize = 64 * 1024;
fn validate_image_source(source: &SourceLink) -> Result<()> {
    validate_source(source)?;
    ensure!(
        source.attachment_id.is_some() && source.attachment_version.is_some(),
        "sourced image requires an exact attachment version"
    );
    source.to_uri()?;
    ensure!(
        serde_json::to_vec(source)?.len() <= MAX_IMAGE_SOURCE_JSON,
        "image source locator exceeds metadata budget"
    );
    Ok(())
}
fn image_source_title(source: &SourceLink) -> Result<String> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    validate_image_source(source)?;
    Ok(format!(
        "{IMAGE_SOURCE_TITLE_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(source)?)
    ))
}
fn image_source_from_title(uri: &str, title: &str) -> Result<SourceLink> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let payload = title
        .strip_prefix(IMAGE_SOURCE_TITLE_PREFIX)
        .context("missing intrinsic image source title")?;
    ensure!(
        payload.len() <= MAX_IMAGE_SOURCE_JSON.div_ceil(3) * 4,
        "image source title exceeds limit"
    );
    let bytes = URL_SAFE_NO_PAD.decode(payload)?;
    ensure!(
        bytes.len() <= MAX_IMAGE_SOURCE_JSON,
        "image source payload exceeds limit"
    );
    let source: SourceLink = serde_json::from_slice(&bytes)?;
    ensure!(
        serde_json::to_vec(&source)? == bytes,
        "noncanonical or unsupported image source payload"
    );
    validate_image_source(&source)?;
    ensure!(
        source.to_uri()? == uri,
        "linked image source URI/payload mismatch"
    );
    Ok(source)
}
fn safe_link(s: &str) -> bool {
    s.len() <= 4096
        && !s.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')' | '\\')
        })
        && (s.starts_with("https://") || s.starts_with("http://") || s.starts_with("lit://unit/"))
}
fn validate_block(b: &BlockContent) -> Result<()> {
    match b {
        BlockContent::Paragraph { content } | BlockContent::Task { content, .. } => {
            validate_inlines(content)?
        }
        BlockContent::Heading { level, content } => {
            ensure!((1..=6).contains(level), "invalid heading");
            validate_inlines(content)?;
        }
        BlockContent::Quote { content, source } => {
            validate_inlines(content)?;
            if let Some(s) = source {
                validate_source(s)?;
            }
        }
        BlockContent::Bulleted { items } | BlockContent::Numbered { items } => {
            ensure!(items.len() <= MAX_BLOCKS, "oversized list");
            for i in items {
                validate_inlines(i)?;
            }
        }
        BlockContent::Code { language, text } => {
            check_text(text)?;
            if let Some(s) = language {
                ensure!(
                    s.len() <= 64
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+')),
                    "invalid language"
                );
            }
        }
        BlockContent::Formula { latex } => check_text(latex)?,
        BlockContent::Table { headers, rows } => {
            ensure!(
                !headers.is_empty() && headers.len() <= 128 && rows.len() <= MAX_BLOCKS,
                "invalid table size"
            );
            for h in headers {
                check_text(h)?;
            }
            for r in rows {
                ensure!(r.len() == headers.len(), "table width mismatch");
                for c in r {
                    check_text(c)?;
                }
            }
        }
        BlockContent::Image {
            resource_id: id,
            alt,
            source,
        } => {
            ensure!(resource_id(id), "invalid image resource id");
            check_text(alt)?;
            if let Some(source) = source {
                validate_image_source(source)?;
            }
        }
        BlockContent::Reference { source } => validate_source(source)?,
        BlockContent::Divider => {}
        BlockContent::ImportedMarkup { format, source } => {
            ensure!(format.len() <= 64, "invalid markup format");
            check_text(source)?;
        }
    }
    Ok(())
}
fn esc(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c as u32 == 96
            || matches!(
                c,
                '\\' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '!' | '~'
            )
        {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
/// Rich Markdown may intentionally contain a small set of HTML formatting
/// tags. Encode literal HTML syntax and line breaks inside those runs so
/// even a third-party Markdown renderer cannot turn user text into active
/// tags by treating a leading newline as an HTML block.
fn rich_md_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            '\\' | '*' | '_' | '[' | ']' | '#' | '!' | '~' | '\x60' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}
fn rich_md_url(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn inline_md(v: &[Inline], legacy: bool) -> String {
    // Preserve the exact historical projection of every old note. When
    // a sequence contains orthogonal marks, use only our small allowlist
    // of inert formatting tags instead of ambiguous adjacent Markdown
    // delimiters (especially where differently styled runs include spaces).
    let formatted = v.iter().any(|i| matches!(i, Inline::Formatted { .. }));
    v.iter()
        .map(|i| inline_piece_md(i, legacy, formatted))
        .collect::<Vec<_>>()
        .join("")
}
fn inline_piece_md(i: &Inline, legacy: bool, formatted: bool) -> String {
    match i {
        Inline::Text { text } if formatted => rich_md_text(text),
        Inline::Text { text } => esc(text),
        Inline::Bold { text } if formatted => format!("<strong>{}</strong>", rich_md_text(text)),
        Inline::Italic { text } if formatted => format!("<em>{}</em>", rich_md_text(text)),
        Inline::Bold { text } => format!("**{}**", esc(text)),
        Inline::Italic { text } => format!("*{}*", esc(text)),
        Inline::Code { text } if formatted => format!("<code>{}</code>", rich_md_text(text)),
        Inline::Code { text } => {
            let ticks = char::from(96u8).to_string().repeat(
                text.split(|c| c as u32 != 96)
                    .map(str::len)
                    .max()
                    .unwrap_or(0)
                    + 1,
            );
            format!("{ticks} {text} {ticks}")
        }
        Inline::Link { text, url } if formatted => {
            format!("[{}]({})", rich_md_text(text), rich_md_url(url))
        }
        Inline::Link { text, url } => format!("[{}]({})", esc(text), url),
        Inline::Citation { source } if formatted => source_md_projection(source, legacy, true),
        Inline::Citation { source } => source_md(source, legacy),
        Inline::Formatted { content, marks } => {
            let mut text = inline_piece_md(content, legacy, true);
            for (active, tag) in [
                (marks.bold, "strong"),
                (marks.italic, "em"),
                (marks.strikethrough, "s"),
                (marks.underline, "u"),
            ] {
                if active {
                    text = format!("<{tag}>{text}</{tag}>");
                }
            }
            text
        }
    }
}
fn source_md(s: &SourceLink, legacy: bool) -> String {
    source_md_projection(s, legacy, false)
}
fn source_md_projection(s: &SourceLink, legacy: bool, formatted: bool) -> String {
    let url = if legacy {
        let mut url = format!("lit://unit/{}", s.unit_id);
        if let Some(a) = &s.attachment_id {
            url.push_str(&format!("/attachment/{a}"));
        }
        if let Some(a) = &s.annotation_id {
            url.push_str(&format!("/annotation/{a}"));
        }
        if let Some(b) = s.block_id {
            url.push_str(&format!("/block/{b}"));
        }
        if let Some(a) = &s.anchor {
            url.push_str(&format!("?page={}", a.page));
        }
        url
    } else {
        source_uri::build_uri(s)
    };
    if formatted {
        format!("[{}]({})", rich_md_text(&s.label), rich_md_url(&url))
    } else {
        format!("[{}]({url})", esc(&s.label))
    }
}
#[path = "notes_source_uri.rs"]
mod source_uri;
fn fenced(language: &str, text: &str) -> String {
    let n = text
        .split(|c| c as u32 != 96)
        .map(str::len)
        .max()
        .unwrap_or(0)
        .max(2)
        + 1;
    let fence = char::from(96u8).to_string().repeat(n);
    format!("{fence}{language}\n{text}\n{fence}")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_identity_and_revision() {
        let d = NoteDocument::new("研究笔记");
        let a = NoteBlock::paragraph("first");
        let b = NoteBlock::paragraph("second");
        let d = d
            .apply(
                0,
                &[
                    NoteOperation::Insert {
                        after: None,
                        block: a.clone(),
                    },
                    NoteOperation::Insert {
                        after: Some(a.id),
                        block: b.clone(),
                    },
                ],
            )
            .unwrap();
        assert!(d.apply(0, &[NoteOperation::Delete { id: a.id }]).is_err());
        let next = d
            .apply(
                1,
                &[NoteOperation::Move {
                    id: b.id,
                    after: None,
                }],
            )
            .unwrap();
        assert_eq!(next.blocks[0].id, b.id);
        assert_eq!(d.blocks[0].id, a.id);
        assert_eq!(
            NoteDocument::from_json(&next.to_json().unwrap()).unwrap(),
            next
        );
    }
    #[test]
    fn source_projection_and_unsafe_links() {
        let source = SourceLink {
            unit_id: "u1".into(),
            attachment_id: Some("a1".into()),
            attachment_version: Some(1),
            delta_id: None,
            page: None,
            timestamp_ms: None,
            end_timestamp_ms: None,
            chapter: None,
            fragment: None,
            annotation_id: None,
            unit_revision:None,annotation_sha256:None,source_sha256:None,
            block_id: None,
            anchor: Some(PdfAnchor {
                page: 2,
                rect: [0.1, 0.2, 0.3, 0.4],
                rects: vec![],
                quote: Some("evidence".into()),
                prefix: None,
                suffix: None,
            }),
            label: "Evidence".into(),
        };
        let d = NoteDocument::new("note");
        let block = NoteBlock::new(BlockContent::Reference {
            source: source.clone(),
        });
        let d = d
            .apply(
                0,
                &[NoteOperation::Insert {
                    after: None,
                    block: block.clone(),
                }],
            )
            .unwrap();
        assert_eq!(d.references(), vec![(block.id, source)]);
        assert!(d
            .to_markdown()
            .unwrap()
            .contains("lit://unit/u1/attachment/a1?page=2"));
        let bad = NoteBlock::new(BlockContent::Paragraph {
            content: vec![Inline::Link {
                text: "x".into(),
                url: "javascript:alert(1)".into(),
            }],
        });
        assert!(d
            .apply(
                1,
                &[NoteOperation::Insert {
                    after: None,
                    block: bad
                }]
            )
            .is_err());
    }
}

#[path = "notes_markdown.rs"]
mod markdown;

#[path = "notes_html.rs"]
mod html;
pub use html::{render_formula, FormulaPresentation, NoteHtmlExportReport};
