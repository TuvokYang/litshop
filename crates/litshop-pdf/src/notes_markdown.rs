//! CommonMark/GFM import and integrity-checked lossless note envelope.
//! The digest detects edits to the preview, not malicious replacement/signatures.
use super::*;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use sha2::{Digest, Sha256};

const LEGACY_ENVELOPE: &str = "\n<!-- lit-note-v1 ";
const ENVELOPE: &str = "\n<!-- lit-note-v2 ";
const ENVELOPE_MAX: usize = MAX_JSON * 3 + 256;

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        output.push(HEX[(b >> 4) as usize] as char);
        output.push(HEX[(b & 15) as usize] as char);
    }
    output
}
fn unhex(s: &str) -> Result<Vec<u8>> {
    ensure!(
        s.len() % 2 == 0 && s.len() <= MAX_JSON * 2 && s.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid note payload"
    );
    s.as_bytes()
        .chunks_exact(2)
        .map(|b| Ok(u8::from_str_radix(std::str::from_utf8(b)?, 16)?))
        .collect()
}
fn hash(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}
impl NoteDocument {
    /// An ordinary Markdown preview followed by a hidden, exact typed payload.
    /// The preview must be unchanged to recover stable IDs, resource IDs and
    /// geometry; manual edits must use ordinary Markdown import explicitly.
    pub fn to_markdown_lossless(&self) -> Result<String> {
        let preview = self.to_markdown()?;
        let json = self.to_json()?;
        Ok(format!(
            "{preview}{ENVELOPE}{} {} {} -->\n",
            hash(&preview),
            hex(&Sha256::digest(&json)),
            hex(&json)
        ))
    }
    pub fn from_markdown_lossless(markdown: &str) -> Result<Self> {
        ensure!(markdown.len() <= ENVELOPE_MAX, "oversized note envelope");
        let (preview, tail, legacy) = if let Some((preview, tail)) = markdown.rsplit_once(ENVELOPE)
        {
            (preview, tail, false)
        } else {
            let (preview, tail) = markdown
                .rsplit_once(LEGACY_ENVELOPE)
                .context("lossless note envelope missing")?;
            (preview, tail, true)
        };
        let body = tail
            .strip_suffix(" -->\n")
            .context("invalid note envelope ending")?;
        let (digest, payload) = body.split_once(' ').context("invalid note envelope")?;
        let (payload_digest, payload) = payload
            .split_once(' ')
            .context("invalid note payload digest")?;
        ensure!(
            digest == hash(preview),
            "Markdown preview edited; import ordinary Markdown explicitly"
        );
        let json = unhex(payload)?;
        ensure!(
            payload_digest == hex(&Sha256::digest(&json)),
            "note payload checksum mismatch"
        );
        let doc = Self::from_json(&json)?;
        ensure!(
            doc.to_markdown_projection(legacy)? == preview,
            "payload/projection mismatch"
        );
        Ok(doc)
    }
    /// Recognize both current and historical lossless envelopes.
    pub fn has_lossless_envelope(markdown: &str) -> bool {
        markdown.contains(ENVELOPE) || markdown.contains(LEGACY_ENVELOPE)
    }
    /// Structured CommonMark/GFM import. Constructs outside the typed schema
    /// (e.g. nested lists, arbitrary HTML, footnotes, mixed-format source tokens) are preserved as literal
    /// source markup, not flattened into incorrect editable structure.
    pub fn from_markdown(title: &str, markdown: &str) -> Result<Self> {
        ensure!(markdown.len() <= MAX_JSON, "oversized Markdown");
        ensure!(
            !Self::has_lossless_envelope(markdown),
            "lossless envelope present; use lossless import"
        );
        let opts = Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_MATH;
        let mut doc = Self::new(title);
        let mut stack = 0usize;
        let mut start = 0usize;
        let mut end = 0usize;
        let mut block = Vec::new();
        for (event, range) in Parser::new_ext(markdown, opts).into_offset_iter() {
            if stack == 0 && block.is_empty() {
                start = range.start;
                end = range.end;
            } else {
                start = start.min(range.start);
                end = end.max(range.end);
            }
            match &event {
                Event::Start(_) => stack += 1,
                Event::End(_) => stack = stack.checked_sub(1).context("unbalanced Markdown")?,
                _ => {}
            }
            block.push(event);
            if stack == 0 {
                ensure!(doc.blocks.len() < MAX_BLOCKS, "too many Markdown blocks");
                let contents = match block.first() {
                    Some(Event::Start(Tag::List(_))) => parse_list(&block),
                    _ => parse_block(&block).map(|b| vec![b]),
                }
                .unwrap_or_else(|| {
                    vec![BlockContent::ImportedMarkup {
                        format: "markdown".into(),
                        source: markdown[start..end].to_owned(),
                    }]
                });
                ensure!(
                    doc.blocks.len().saturating_add(contents.len()) <= MAX_BLOCKS,
                    "too many Markdown blocks"
                );
                doc.blocks.extend(contents.into_iter().map(NoteBlock::new));
                block.clear();
            }
        }
        ensure!(block.is_empty(), "unbalanced Markdown");
        // Parsing constructs a complete first persisted note, rather than
        // an empty draft at revision zero. Lossless envelope import still
        // preserves the precise original revision and ID unchanged.
        doc.revision = 1;
        doc.validate()?;
        Ok(doc)
    }
}

fn plain(events: &[Event<'_>]) -> Option<String> {
    let mut out = String::new();
    for ev in events {
        match ev {
            Event::Text(t) => out.push_str(t),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            _ => return None,
        }
    }
    Some(out)
}
fn source_link(url: &str, label: String) -> Option<SourceLink> {
    SourceLink::from_uri(url, label).ok()
}
#[derive(Clone, Copy)]
enum InlineStop {
    Tag(TagEnd),
    Literal(&'static str),
}
fn has_code(i: &Inline) -> bool {
    match i {
        Inline::Code { .. } => true,
        Inline::Formatted { content, .. } => matches!(content.as_ref(), Inline::Code { .. }),
        _ => false,
    }
}
fn parse_inline_segment(
    events: &[Event<'_>],
    i: &mut usize,
    stop: Option<InlineStop>,
    marks: InlineMarks,
    depth: u8,
    in_link: bool,
) -> Option<Vec<Inline>> {
    if depth > 32 {
        return None;
    }
    let mut result = Vec::new();
    while *i < events.len() {
        let e = &events[*i];
        let is_end = match stop {
            Some(InlineStop::Tag(tag)) => matches!(e,Event::End(t) if *t==tag),
            Some(InlineStop::Literal(close)) => {
                matches!(e,Event::InlineHtml(t) if t.as_ref()==close)
            }
            None => false,
        };
        if is_end {
            *i += 1;
            return Some(result);
        }
        *i += 1;
        match e {
            Event::Text(t) => result.push(
                Inline::Text {
                    text: t.to_string(),
                }
                .add_marks(marks),
            ),
            Event::SoftBreak | Event::HardBreak => {
                result.push(Inline::Text { text: "\n".into() }.add_marks(marks))
            }
            Event::Code(t) => result.push(
                Inline::Code {
                    text: t.to_string(),
                }
                .add_marks(marks),
            ),
            Event::Start(tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough)) => {
                let extra = match tag {
                    Tag::Strong => InlineMarks {
                        bold: true,
                        ..Default::default()
                    },
                    Tag::Emphasis => InlineMarks {
                        italic: true,
                        ..Default::default()
                    },
                    Tag::Strikethrough => InlineMarks {
                        strikethrough: true,
                        ..Default::default()
                    },
                    _ => return None,
                };
                result.extend(parse_inline_segment(
                    events,
                    i,
                    Some(InlineStop::Tag(tag.to_end())),
                    marks.union(extra),
                    depth + 1,
                    in_link,
                )?);
            }
            // Exact attribute-free tags emitted by our own Markdown
            // projection. Arbitrary HTML, attributes and unmatched
            // delimiters remain inert ImportedMarkup.
            Event::InlineHtml(t) => {
                if t.as_ref() == "<code>" {
                    let inner = parse_inline_segment(
                        events,
                        i,
                        Some(InlineStop::Literal("</code>")),
                        marks,
                        depth + 1,
                        in_link,
                    )?;
                    // Only exact text tokens with unchanged inherited marks
                    // belong to an inert code run. Do not evaluate markup or
                    // collapse nested links/formatting inside a code tag.
                    if inner.iter().any(|p| {
                        p.marks() != marks
                            || !matches!(
                                p.clone().set_marks(InlineMarks::default()),
                                Inline::Text { .. }
                            )
                    }) {
                        return None;
                    }
                    let text = inner.iter().map(Inline::plain_text).collect::<String>();
                    result.push(Inline::Code { text }.set_marks(marks));
                    if result.len() > MAX_BLOCKS {
                        return None;
                    }
                    continue;
                }
                let (extra, close) = match t.as_ref() {
                    "<strong>" => (
                        InlineMarks {
                            bold: true,
                            ..Default::default()
                        },
                        "</strong>",
                    ),
                    "<em>" => (
                        InlineMarks {
                            italic: true,
                            ..Default::default()
                        },
                        "</em>",
                    ),
                    "<s>" => (
                        InlineMarks {
                            strikethrough: true,
                            ..Default::default()
                        },
                        "</s>",
                    ),
                    "<u>" => (
                        InlineMarks {
                            underline: true,
                            ..Default::default()
                        },
                        "</u>",
                    ),
                    _ => return None,
                };
                result.extend(parse_inline_segment(
                    events,
                    i,
                    Some(InlineStop::Literal(close)),
                    marks.union(extra),
                    depth + 1,
                    in_link,
                )?);
            }
            Event::Start(
                tag @ Tag::Link {
                    dest_url, title, ..
                },
            ) if title.is_empty() && !in_link => {
                let inner = parse_inline_segment(
                    events,
                    i,
                    Some(InlineStop::Tag(tag.to_end())),
                    marks,
                    depth + 1,
                    true,
                )?;
                let label = inner.iter().map(Inline::plain_text).collect::<String>();
                if inner.iter().any(has_code) {
                    return None;
                } // code-styled link label not flattened
                if let Some(source) = source_link(dest_url, label.clone()) {
                    // One exact source token is indivisible. A uniformly
                    // styled label becomes a styled citation; mixed marks
                    // inside the token stay literal rather than splitting
                    // or duplicating its source identity.
                    let first = inner.first().map(Inline::marks).unwrap_or(marks);
                    if inner.iter().any(|p| p.marks() != first) {
                        return None;
                    }
                    result.push(Inline::Citation { source }.set_marks(first));
                } else if safe_link(dest_url) {
                    if inner.is_empty() {
                        result.push(
                            Inline::Link {
                                text: label,
                                url: dest_url.to_string(),
                            }
                            .set_marks(marks),
                        );
                    } else {
                        result.extend(inner.into_iter().map(|p| {
                            Inline::Link {
                                text: p.plain_text().to_owned(),
                                url: dest_url.to_string(),
                            }
                            .set_marks(p.marks())
                        }));
                    }
                } else {
                    return None;
                }
            }
            _ => return None,
        }
        if result.len() > MAX_BLOCKS {
            return None;
        }
    }
    if stop.is_some() {
        None
    } else {
        Some(result)
    }
}
fn inlines(events: &[Event<'_>]) -> Option<Vec<Inline>> {
    let mut i = 0;
    let result = parse_inline_segment(events, &mut i, None, InlineMarks::default(), 0, false)?;
    (i == events.len()).then_some(result)
}
fn inner<'a, 'b>(events: &'a [Event<'b>]) -> Option<&'a [Event<'b>]> {
    if events.len() < 2 {
        None
    } else {
        Some(&events[1..events.len() - 1])
    }
}
fn image(events: &[Event<'_>]) -> Option<BlockContent> {
    let (events, source) = match events.first()? {
        Event::Start(Tag::Link {
            dest_url, title, ..
        }) if matches!(events.last(), Some(Event::End(TagEnd::Link))) => {
            // Accept only the exact paired intrinsic locator generated by
            // our linked-image projection; arbitrary external linked images
            // remain literal. The URI and bounded source payload must agree.
            let source = image_source_from_title(dest_url, title).ok()?;
            (inner(events)?, Some(source))
        }
        _ => (events, None),
    };
    if let Event::Start(Tag::Image {
        dest_url, title, ..
    }) = events.first()?
    {
        if !title.is_empty() || !matches!(events.last(), Some(Event::End(TagEnd::Image))) {
            return None;
        }
        let id = dest_url.strip_prefix("lit-resource:")?;
        if !resource_id(id) {
            return None;
        }
        return Some(BlockContent::Image {
            resource_id: id.into(),
            alt: plain(inner(events)?)?,
            source,
        });
    }
    None
}
// A mixed unordered task/list is represented as adjacent typed list/task
// blocks. Ordered task lists or nested lists remain literal to retain numbering.
fn parse_list(events: &[Event<'_>]) -> Option<Vec<BlockContent>> {
    let Event::Start(Tag::List(start)) = events.first()? else {
        return None;
    };
    if start.is_some() && *start != Some(1) {
        return None;
    }
    let mut remaining = inner(events)?;
    let mut items = Vec::new();
    let mut out = Vec::new();
    while !remaining.is_empty() {
        if !matches!(remaining.first(), Some(Event::Start(Tag::Item))) {
            return None;
        }
        let n = remaining
            .iter()
            .position(|e| matches!(e, Event::End(TagEnd::Item)))?;
        let mut children = &remaining[1..n];
        if matches!(children.first(), Some(Event::Start(Tag::Paragraph)))
            && matches!(children.last(), Some(Event::End(TagEnd::Paragraph)))
        {
            children = inner(children)?;
        }
        if let Some(Event::TaskListMarker(done)) = children.first() {
            if start.is_some() {
                return None;
            }
            if !items.is_empty() {
                out.push(BlockContent::Bulleted {
                    items: std::mem::take(&mut items),
                });
            }
            out.push(BlockContent::Task {
                done: *done,
                content: inlines(&children[1..])?,
            });
        } else {
            items.push(inlines(children)?);
        }
        remaining = &remaining[n + 1..];
    }
    if !items.is_empty() {
        out.push(if start.is_some() {
            BlockContent::Numbered { items }
        } else {
            BlockContent::Bulleted { items }
        });
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}
fn parse_block(events: &[Event<'_>]) -> Option<BlockContent> {
    Some(match events.first()? {
        Event::Rule if events.len() == 1 => BlockContent::Divider,
        Event::DisplayMath(t) if events.len() == 1 => BlockContent::Formula {
            latex: t.to_string(),
        },
        Event::Start(Tag::Paragraph) => {
            let middle = inner(events)?;
            if let Some(image) = image(middle) {
                return Some(image);
            }
            if let [Event::DisplayMath(t)] = middle {
                return Some(BlockContent::Formula {
                    latex: t.to_string(),
                });
            }
            BlockContent::Paragraph {
                content: inlines(middle)?,
            }
        }
        Event::Start(Tag::Heading {
            level,
            id,
            classes,
            attrs,
        }) if id.is_none() && classes.is_empty() && attrs.is_empty() => BlockContent::Heading {
            level: *level as u8,
            content: inlines(inner(events)?)?,
        },
        Event::Start(Tag::BlockQuote(None)) => {
            let middle = inner(events)?;
            if !matches!(middle.first(), Some(Event::Start(Tag::Paragraph)))
                || !matches!(middle.last(), Some(Event::End(TagEnd::Paragraph)))
            {
                return None;
            }
            BlockContent::Quote {
                content: inlines(inner(middle)?)?,
                source: None,
            }
        }
        Event::Start(Tag::CodeBlock(kind)) => {
            let language = match kind {
                CodeBlockKind::Indented => None,
                CodeBlockKind::Fenced(s) if s.is_empty() => None,
                CodeBlockKind::Fenced(s)
                    if s.len() <= 64
                        && s.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+')
                        }) =>
                {
                    Some(s.to_string())
                }
                _ => return None,
            };
            BlockContent::Code {
                language,
                text: plain(inner(events)?)?,
            }
        }
        Event::Start(Tag::Table(_)) => {
            let mut remaining = inner(events)?;
            let mut rows = Vec::new();
            while !remaining.is_empty() {
                let end = match remaining.first()? {
                    Event::Start(Tag::TableHead) => TagEnd::TableHead,
                    Event::Start(Tag::TableRow) => TagEnd::TableRow,
                    _ => return None,
                };
                let n = remaining
                    .iter()
                    .position(|e| matches!(e,Event::End(t) if *t==end))?;
                let mut cells = &remaining[1..n];
                let mut row = Vec::new();
                while !cells.is_empty() {
                    if !matches!(cells.first(), Some(Event::Start(Tag::TableCell))) {
                        return None;
                    }
                    let k = cells
                        .iter()
                        .position(|e| matches!(e, Event::End(TagEnd::TableCell)))?;
                    row.push(plain(&cells[1..k])?);
                    cells = &cells[k + 1..];
                }
                rows.push(row);
                remaining = &remaining[n + 1..];
            }
            if rows.is_empty() {
                return None;
            }
            let headers = rows.remove(0);
            BlockContent::Table { headers, rows }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orthogonal_marks_nested_links_and_source_references_roundtrip() {
        let mut source = SourceLink::new("unit", "evidence");
        source.attachment_id = Some("attachment".into());
        source.attachment_version = Some(3);
        source.page = Some(2);
        let uri = source.to_uri().unwrap();
        let md=format!("**bold *both* tail** ~~strike~~ <u>under</u> **[external](https://example.invalid)** ***[evidence]({uri})***");
        let doc = NoteDocument::from_markdown("Study", &md).unwrap();
        let BlockContent::Paragraph { content } = &doc.blocks[0].content else {
            panic!("nested marks must remain editable: {:?}", doc.blocks[0]);
        };
        let by_text = |text: &str| {
            content
                .iter()
                .find(|i| i.plain_text() == text)
                .unwrap_or_else(|| panic!("missing {text}: {content:?}"))
        };
        assert_eq!(
            by_text("both").marks(),
            InlineMarks {
                bold: true,
                italic: true,
                ..Default::default()
            }
        );
        assert_eq!(
            by_text("strike").marks(),
            InlineMarks {
                strikethrough: true,
                ..Default::default()
            }
        );
        assert_eq!(
            by_text("under").marks(),
            InlineMarks {
                underline: true,
                ..Default::default()
            }
        );
        assert!(
            matches!(by_text("external"),Inline::Formatted{content,..} if matches!(content.as_ref(),Inline::Link{url,..} if url=="https://example.invalid"))
        );
        let citation = by_text("evidence");
        assert_eq!(citation.source_ref(), Some(&source));
        assert_eq!(
            citation.marks(),
            InlineMarks {
                bold: true,
                italic: true,
                ..Default::default()
            }
        );
        assert_eq!(doc.references(), vec![(doc.blocks[0].id, source.clone())]);
        let lossless = doc.to_markdown_lossless().unwrap();
        assert_eq!(
            NoteDocument::from_markdown_lossless(&lossless).unwrap(),
            doc
        );
        // Human-readable markdown projection also retains these marks; the
        // title becomes a heading on ordinary Markdown import, as before.
        let preview = doc.to_markdown().unwrap();
        let ordinary = NoteDocument::from_markdown("Study", &preview).unwrap();
        assert_eq!(ordinary.references().len(), 1);
        assert_eq!(ordinary.references()[0].1, source);
        let rich = ordinary
            .blocks
            .iter()
            .find_map(|b| match &b.content {
                BlockContent::Paragraph { content } => Some(content),
                _ => None,
            })
            .unwrap();
        assert_eq!(rich, content);
        let html = doc.to_html().unwrap();
        assert!(html.contains("<em><strong>both</strong></em>"));
        assert!(html.contains("<s>strike</s>") && html.contains("<u>under</u>"));
        assert!(html.contains("<em><strong><a class=\"source\""));
        // Mixed marks inside an indivisible source label cannot be
        // represented without duplicating its source identity: fail literal.
        let mixed = NoteDocument::from_markdown("", &format!("[**mixed** label]({uri})")).unwrap();
        assert!(matches!(
            mixed.blocks[0].content,
            BlockContent::ImportedMarkup { .. }
        ));
        let hostile = NoteDocument::from_markdown("", "<u onclick=\"bad()\">raw</u>").unwrap();
        assert!(matches!(
            hostile.blocks[0].content,
            BlockContent::ImportedMarkup { .. }
        ));
        assert!(!hostile.to_html().unwrap().contains("<u onclick=\""));
        let dangerous = "\n<script>alert('unsafe')</script>&amp; chars";
        let marks = InlineMarks {
            bold: true,
            italic: true,
            ..Default::default()
        };
        let literal = NoteDocument::new("Literal")
            .apply(
                0,
                &[NoteOperation::Insert {
                    after: None,
                    block: NoteBlock::new(BlockContent::Paragraph {
                        content: vec![
                            Inline::Text {
                                text: dangerous.into(),
                            }
                            .set_marks(marks),
                            Inline::Code {
                                text: "<script> & x".into(),
                            }
                            .set_marks(marks),
                        ],
                    }),
                }],
            )
            .unwrap();
        let preview = literal.to_markdown().unwrap();
        assert!(
            !preview.contains("<script>")
                && preview.contains("&lt;script&gt;")
                && preview.contains("&#10;")
        );
        assert_eq!(
            NoteDocument::from_markdown_lossless(&literal.to_markdown_lossless().unwrap()).unwrap(),
            literal
        );
        let ordinary = NoteDocument::from_markdown("Literal", &preview).unwrap();
        let rich = ordinary
            .blocks
            .iter()
            .find_map(|b| match &b.content {
                BlockContent::Paragraph { content } => Some(content),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            rich.iter().map(Inline::plain_text).collect::<String>(),
            format!("{dangerous}<script> & x")
        );
        assert!(rich
            .iter()
            .any(|r| has_code(r) && r.plain_text() == "<script> & x"));
    }
    #[test]
    fn formatted_inline_validation_and_legacy_projection() {
        let make = |inline| {
            NoteDocument::new("Legacy").apply(
                0,
                &[NoteOperation::Insert {
                    after: None,
                    block: NoteBlock::new(BlockContent::Paragraph {
                        content: vec![inline],
                    }),
                }],
            )
        };
        let old = make(Inline::Bold {
            text: "legacy".into(),
        })
        .unwrap();
        assert_eq!(old.to_markdown().unwrap(), "# Legacy\n\n**legacy**\n\n");
        let json = old.to_json().unwrap();
        assert_eq!(NoteDocument::from_json(&json).unwrap(), old);
        assert_eq!(
            NoteDocument::from_markdown_lossless(&old.to_markdown_lossless().unwrap()).unwrap(),
            old
        );
        let marks = InlineMarks {
            bold: true,
            italic: true,
            strikethrough: true,
            underline: true,
        };
        let wrapped = Inline::Text {
            text: "words".into(),
        }
        .add_marks(marks);
        assert_eq!(wrapped.marks(), marks);
        assert_eq!(
            wrapped.clone().set_marks(InlineMarks::default()),
            Inline::Text {
                text: "words".into()
            }
        );
        assert!(make(Inline::Formatted {
            content: Box::new(wrapped.clone()),
            marks
        })
        .is_err());
        assert!(make(Inline::Formatted {
            content: Box::new(Inline::Text { text: "x".into() }),
            marks: InlineMarks::default()
        })
        .is_err());
        assert!(make(
            Inline::Link {
                text: "bad".into(),
                url: "javascript:alert".into()
            }
            .add_marks(marks)
        )
        .is_err());
        let formatted = make(wrapped).unwrap();
        let mut value = serde_json::to_value(&formatted).unwrap();
        value["blocks"][0]["content"]["content"][0]["marks"]["unknown"] =
            serde_json::Value::Bool(true);
        assert!(NoteDocument::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    #[test]
    fn sourced_image_intrinsic_locator_preserved_and_legacy_unchanged() {
        let mut source = SourceLink::new("unit", "Region 源\n\"quoted\"");
        source.attachment_id = Some("attachment".into());
        source.attachment_version = Some(3);
        source.delta_id = Some("display".into());
        source.page = Some(4);
        source.anchor = Some(PdfAnchor {
            page: 4,
            rect: [0.1, 0.2, 0.5, 0.6],
            rects: vec![[0.1, 0.2, 0.5, 0.6]],
            quote: Some("Precise quote/context".into()),
            prefix: Some("before".into()),
            suffix: Some("after".into()),
        });
        let image = NoteBlock::new(BlockContent::Image {
            resource_id: "region".into(),
            alt: "Area evidence <safe>".into(),
            source: Some(source.clone()),
        });
        let other = NoteBlock::paragraph("Independent note text");
        let note = NoteDocument::new("Sourced area")
            .apply(
                0,
                &[
                    NoteOperation::Insert {
                        after: None,
                        block: image.clone(),
                    },
                    NoteOperation::Insert {
                        after: Some(image.id),
                        block: other.clone(),
                    },
                ],
            )
            .unwrap();
        assert_eq!(note.references(), vec![(image.id, source.clone())]);
        let moved = note
            .apply(
                1,
                &[NoteOperation::Move {
                    id: image.id,
                    after: Some(other.id),
                }],
            )
            .unwrap();
        assert_eq!(moved.blocks[1], image);
        assert_eq!(moved.references(), vec![(image.id, source.clone())]);
        let json = moved.to_json().unwrap();
        assert_eq!(NoteDocument::from_json(&json).unwrap(), moved);
        let md = moved.to_markdown().unwrap();
        assert!(
            md.contains("lit-image-source-v1:")
                && md.contains("lit://unit/unit/attachment/attachment")
        );
        let ordinary = NoteDocument::from_markdown("Ordinary", &md).unwrap();
        let parsed = ordinary
            .blocks
            .iter()
            .find_map(|b| match &b.content {
                BlockContent::Image { .. } => Some(&b.content),
                _ => None,
            })
            .unwrap();
        assert_eq!(parsed, &image.content);
        assert_eq!(ordinary.references()[0].1, source);
        assert_eq!(
            NoteDocument::from_markdown_lossless(&moved.to_markdown_lossless().unwrap()).unwrap(),
            moved
        );
        let bad =
            NoteDocument::from_markdown("", &md.replacen("version=3", "version=4", 1)).unwrap();
        assert!(bad.references().is_empty());
        assert!(bad
            .blocks
            .iter()
            .any(|b| matches!(b.content, BlockContent::ImportedMarkup { .. })));
        let old = NoteDocument::new("Legacy")
            .apply(
                0,
                &[NoteOperation::Insert {
                    after: None,
                    block: NoteBlock::new(BlockContent::Image {
                        resource_id: "old_image".into(),
                        alt: "Legacy alt".into(),
                        source: None,
                    }),
                }],
            )
            .unwrap();
        let old_json = old.to_json().unwrap();
        let old_value: serde_json::Value = serde_json::from_slice(&old_json).unwrap();
        assert!(old_value["blocks"][0]["content"].get("source").is_none());
        assert_eq!(
            old.to_markdown().unwrap(),
            "# Legacy\n\n![Legacy alt](lit-resource:old_image)\n\n"
        );
        assert_eq!(NoteDocument::from_json(&old_json).unwrap(), old);
        assert_eq!(
            NoteDocument::from_markdown_lossless(&old.to_markdown_lossless().unwrap()).unwrap(),
            old
        );
        assert!(NoteDocument::new("Invalid")
            .apply(
                0,
                &[NoteOperation::Insert {
                    after: None,
                    block: NoteBlock::new(BlockContent::Image {
                        resource_id: "region".into(),
                        alt: "missing version".into(),
                        source: Some(SourceLink::new("unit", "not exact"))
                    })
                }]
            )
            .is_err());
    }
    #[test]
    fn legacy_v1_projection_still_imports() {
        let mut source = SourceLink::new("unit", "old citation");
        source.attachment_id = Some("attachment".into());
        source.anchor = Some(PdfAnchor {
            page: 3,
            rect: [0.1, 0.2, 0.3, 0.4],
            rects: vec![],
            quote: Some("evidence".into()),
            prefix: None,
            suffix: None,
        });
        let doc = NoteDocument::new("old note")
            .apply(
                0,
                &[NoteOperation::Insert {
                    after: None,
                    block: NoteBlock::new(BlockContent::Reference { source }),
                }],
            )
            .unwrap();
        let preview = doc.to_markdown_projection(true).unwrap();
        let json = doc.to_json().unwrap();
        assert!(!preview.contains("rect="));
        let old = format!(
            "{preview}{LEGACY_ENVELOPE}{} {} {} -->\n",
            hash(&preview),
            hex(&Sha256::digest(&json)),
            hex(&json)
        );
        assert!(NoteDocument::has_lossless_envelope(&old));
        assert_eq!(NoteDocument::from_markdown_lossless(&old).unwrap(), doc);
        assert!(doc.to_markdown_lossless().unwrap().contains("lit-note-v2"));
    }
    #[test]
    fn parse_and_lossless_roundtrip() {
        let md="# H\n\nA **bold** *i* `code` [cite](lit://unit/abc/attachment/def)\n\n- one\n- two\n\n- [x] check\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![img](lit-resource:res1)\n\n<div>raw</div>\n";
        let d = NoteDocument::from_markdown("Study", md).unwrap();
        assert_eq!(d.revision, 1);
        assert!(d
            .blocks
            .iter()
            .any(|b| matches!(&b.content, BlockContent::Table { .. })));
        assert!(d
            .blocks
            .iter()
            .any(|b| matches!(&b.content, BlockContent::Image { .. })));
        assert!(d
            .blocks
            .iter()
            .any(|b| matches!(&b.content, BlockContent::ImportedMarkup { .. })));
        assert_eq!(d.references().len(), 1);
        assert!(d.blocks.iter().any(|b|matches!(&b.content,BlockContent::ImportedMarkup{source,..} if source.contains("<div>raw</div>"))));
        assert!(d
            .blocks
            .iter()
            .any(|b| matches!(&b.content, BlockContent::Task { done: true, .. })));
        assert!(d.blocks.iter().any(|b|matches!(&b.content,BlockContent::Paragraph{content} if content.iter().any(|i|matches!(i,Inline::Bold{text} if text=="bold")))));
        let e = d.to_markdown_lossless().unwrap();
        assert_eq!(NoteDocument::from_markdown_lossless(&e).unwrap(), d);
        assert!(NoteDocument::from_markdown_lossless(&e.replacen("Study", "Edited", 1)).is_err());
        let source = SourceLink {
            unit_id: "u".into(),
            attachment_id: Some("a".into()),
            attachment_version: Some(3),
            delta_id: Some("edit".into()),
            page: None,
            timestamp_ms: None,
            end_timestamp_ms: None,
            chapter: None,
            fragment: None,
            annotation_id: Some("n".into()),
            unit_revision:None,annotation_sha256:None,source_sha256:None,
            block_id: Some(Uuid::new_v4()),
            anchor: Some(PdfAnchor {
                page: 2,
                rect: [0.1, 0.2, 0.3, 0.4],
                rects: vec![],
                quote: Some("citation".into()),
                prefix: Some("before".into()),
                suffix: Some("after".into()),
            }),
            label: "Evidence".into(),
        };
        let prior_revision = d.revision;
        let d = d
            .apply(
                prior_revision,
                &[NoteOperation::Insert {
                    after: None,
                    block: NoteBlock::new(BlockContent::Reference { source }),
                }],
            )
            .unwrap();
        assert_eq!(
            NoteDocument::from_markdown_lossless(&d.to_markdown_lossless().unwrap()).unwrap(),
            d
        );
    }
}
