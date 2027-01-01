//! Bounded derived HTML search text in the same native semantic block order
//! used by the reader. No browser, CSS execution, scripting or networking.
use super::*;

pub const HTML_INDEX_SCOPE: &str = "native_semantic_visible_no_stylesheet_execution";
const MAX_INDEX_SEGMENTS: u32 = 100_000;
const SEGMENT_BYTES: usize = 64 * 1024;
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct HtmlIndexCursor {
    /// Zero-based native semantic layout block, not a PDF page.
    pub block_index: u32,
    /// UTF-8 byte offset in this block's canonical semantic text.
    pub byte_offset: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HtmlIndexSegment {
    pub block_index: u32,
    pub fragment: Option<String>,
    pub heading_level: Option<u8>,
    pub start_byte: u32,
    pub end_byte: u32,
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HtmlIndexExtraction {
    pub segments: Vec<HtmlIndexSegment>,
    pub consumed_bytes: usize,
    /// Bytes supplied to the native HTML5 parser after bounded inline-media projection.
    pub consumed_markup_bytes: u64,
    /// Physical source bytes read, independently of compact markup size.
    #[serde(default)]
    pub consumed_raw_bytes: u64,
    pub total_blocks: u32,
    pub next_cursor: Option<HtmlIndexCursor>,
    pub complete: bool,
    pub status: DerivedParseStatus,
    pub warning: Option<String>,
    pub scope: String,
}
impl HtmlIndexExtraction {
    fn incomplete(
        start: Option<HtmlIndexCursor>,
        status: DerivedParseStatus,
        warning: impl Into<String>,
    ) -> Self {
        Self {
            segments: vec![],
            consumed_bytes: 0,
            consumed_markup_bytes: 0,
            consumed_raw_bytes: 0,
            total_blocks: 0,
            next_cursor: if status == DerivedParseStatus::BudgetExceeded {
                start.or(Some(HtmlIndexCursor {
                    block_index: 0,
                    byte_offset: 0,
                }))
            } else {
                None
            },
            complete: false,
            status,
            warning: Some(warning.into()),
            scope: HTML_INDEX_SCOPE.into(),
        }
    }
}
/// Canonical native semantic text for one exact layout block, used by
/// index offsets and native reader destination verification.
pub fn html_index_block_text(b: &LayoutBlock) -> String {
    match &b.kind {
        LayoutKind::Image { alt, .. } => alt.clone(),
        // Only the label present in the native layout, never a fabricated
        // media transcript or resource URL.
        LayoutKind::Media { label, .. } => label.clone(),
        LayoutKind::Divider => String::new(),
        _ => b.runs.iter().map(|r| r.text.as_str()).collect(),
    }
}
/// Bounded semantic projection from an authorized local HTML source. The
/// caller validates exact immutable source SHA/version before and after.
/// The full bounded DOM is parsed once; continuation uses native layout
/// block+UTF-8 offsets, with identical source identity. A source too large
/// for this parser is explicitly incomplete; no arbitrary markup prefix is
/// parsed as a healthy document.
pub fn extract_html_index(
    path: &Path,
    start: Option<HtmlIndexCursor>,
    max_bytes: usize,
    max_markup_bytes: u64,
    max_segments: u32,
) -> Result<HtmlIndexExtraction> {
    extract_html_index_impl(
        path,
        start,
        max_bytes,
        max_markup_bytes,
        max_segments,
        false,
    )
}

/// Core search projection keeps one complete canonical semantic block per
/// search record. A record must never split a phrase or AND across arbitrary
/// chunk boundaries. If a whole block exceeds the requested work budget,
/// stop before it and retain a block-only cursor; a caller may increase the
/// bounded budget. Individual native semantic blocks exceeding 16MiB are
/// explicitly unsupported rather than a falsely complete truncated index.
pub fn extract_html_index_whole_blocks(
    path: &Path,
    start: Option<HtmlIndexCursor>,
    max_bytes: usize,
    max_markup_bytes: u64,
    max_segments: u32,
) -> Result<HtmlIndexExtraction> {
    ensure!(
        start.is_none_or(|c| c.byte_offset == 0),
        "whole HTML block cursor must start at byte 0"
    );
    extract_html_index_impl(path, start, max_bytes, max_markup_bytes, max_segments, true)
}

fn extract_html_index_impl(
    path: &Path,
    start: Option<HtmlIndexCursor>,
    max_bytes: usize,
    max_markup_bytes: u64,
    max_segments: u32,
    whole: bool,
) -> Result<HtmlIndexExtraction> {
    ensure!(
        max_bytes <= MAX_BOOK_TEXT
            && max_segments <= MAX_INDEX_SEGMENTS
            && max_markup_bytes <= MAX_INDEX_MARKUP_BYTES,
        "HTML index extraction budget exceeds limit"
    );
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "HTML source is not a regular file");
    let size = meta.len();
    let mut stream = file.take(size.saturating_add(1));
    let projection = snapshot::project(&mut stream, size, max_markup_bytes)?;
    let raw_read = size.saturating_add(1) - stream.limit();
    let source = match projection {
        snapshot::Projection::Ready(source) => source,
        other => {
            let (status, reason) = match other {
                snapshot::Projection::Budget => (
                    DerivedParseStatus::BudgetExceeded,
                    "HTML source exceeds remaining aggregate markup work budget",
                ),
                snapshot::Projection::Unsupported(reason) => (DerivedParseStatus::Unsupported, reason),
                snapshot::Projection::Ready(_) => unreachable!(),
            };
            let mut result = HtmlIndexExtraction::incomplete(start, status, reason);
            result.consumed_raw_bytes = raw_read;
            return Ok(result);
        }
    };
    let compact_size = source.bytes.len() as u64;
    let base = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("HTML filename is not UTF-8")?;
    let layout = match zip_name(base)
        .and_then(|_| source.tree())
        .and_then(|doc| layout::layout_from_tree(doc, base))
    {
        Ok(layout) => layout,
        Err(e) => {
            let mut result = HtmlIndexExtraction::incomplete(
                start,
                DerivedParseStatus::Unsupported,
                format!("HTML semantic parser unavailable: {e}"),
            );
            result.consumed_raw_bytes = raw_read;
            result.consumed_markup_bytes = compact_size;
            return Ok(result);
        }
    };
    let total_blocks = u32::try_from(layout.blocks.len())?;
    let mut result = HtmlIndexExtraction {
        segments: vec![],
        consumed_bytes: 0,
        consumed_markup_bytes: compact_size,
        consumed_raw_bytes: raw_read,
        total_blocks,
        next_cursor: None,
        complete: false,
        status: DerivedParseStatus::BudgetExceeded,
        warning: None,
        scope: HTML_INDEX_SCOPE.into(),
    };
    let start = start.unwrap_or(HtmlIndexCursor {
        block_index: 0,
        byte_offset: 0,
    });
    ensure!(
        start.block_index <= total_blocks
            && (start.block_index < total_blocks || start.byte_offset == 0),
        "HTML index cursor outside source layout"
    );
    // One deterministic unique visible fragment per block. Prefer native
    // block anchor when it is verified unique, otherwise first exact alias.
    let mut fragments = std::collections::BTreeMap::<usize, String>::new();
    for (id, index) in &layout.fragment_targets {
        fragments.entry(*index).or_insert_with(|| id.clone());
    }
    for n in start.block_index..total_blocks {
        let block = &layout.blocks[n as usize];
        let text = html_index_block_text(block);
        let fragment = block
            .anchor
            .as_ref()
            .filter(|id| layout.fragment_targets.get(*id) == Some(&(n as usize)))
            .cloned()
            .or_else(|| fragments.get(&(n as usize)).cloned());
        let heading_level = if let LayoutKind::Heading { level } = &block.kind {
            Some(*level)
        } else {
            None
        };
        let mut at = if n == start.block_index {
            start.byte_offset as usize
        } else {
            0
        };
        ensure!(
            at <= text.len() && text.is_char_boundary(at),
            "HTML index cursor is not a valid UTF-8 boundary"
        );
        if text.trim().is_empty() {
            continue;
        }
        let overhead = 64usize.saturating_add(fragment.as_ref().map_or(0, String::len));
        if whole {
            if text.len() > MAX_MARKUP {
                result.status = DerivedParseStatus::Unsupported;
                result.warning =
                    Some("HTML semantic block exceeds 16MiB searchable whole-block limit".into());
                return Ok(result);
            }
            if result.segments.len() >= max_segments as usize
                || text.len().saturating_add(overhead)
                    > max_bytes.saturating_sub(result.consumed_bytes)
            {
                result.next_cursor = Some(HtmlIndexCursor {
                    block_index: n,
                    byte_offset: 0,
                });
                result.warning=Some("HTML whole-block semantic projection incomplete: next block exceeds remaining bounded text/record budget".into());
                return Ok(result);
            }
            result.consumed_bytes = result
                .consumed_bytes
                .checked_add(overhead + text.len())
                .context("HTML whole-block budget overflow")?;
            result.segments.push(HtmlIndexSegment {
                block_index: n,
                fragment,
                heading_level,
                start_byte: 0,
                end_byte: u32::try_from(text.len())?,
                text,
            });
            continue;
        }
        while at < text.len() {
            let remaining = max_bytes.saturating_sub(result.consumed_bytes);
            if result.segments.len() >= max_segments as usize || remaining <= overhead {
                result.next_cursor = Some(HtmlIndexCursor {
                    block_index: n,
                    byte_offset: at as u32,
                });
                result.warning = Some(
                    "HTML semantic projection incomplete: aggregate text/segment budget exhausted"
                        .into(),
                );
                return Ok(result);
            }
            let limit = remaining - overhead;
            let mut end = at.saturating_add(limit.min(SEGMENT_BYTES)).min(text.len());
            while end > at && !text.is_char_boundary(end) {
                end -= 1;
            }
            if end == at {
                result.next_cursor = Some(HtmlIndexCursor {
                    block_index: n,
                    byte_offset: at as u32,
                });
                result.warning=Some("HTML semantic projection incomplete: remaining budget cannot hold next UTF-8 scalar".into());
                return Ok(result);
            }
            // Prefer a whitespace split near the end without dropping it.
            // The cursor covers every exact byte; no text is silently lost.
            if end < text.len() && end - at > 256 {
                if let Some((off, c)) = text[at..end]
                    .char_indices()
                    .rev()
                    .find(|(off, c)| *off > (end - at) / 2 && c.is_whitespace())
                {
                    end = at + off + c.len_utf8();
                }
            }
            let part = text[at..end].to_owned();
            result.consumed_bytes = result
                .consumed_bytes
                .checked_add(overhead + part.len())
                .context("HTML index budget overflow")?;
            result.segments.push(HtmlIndexSegment {
                block_index: n,
                fragment: fragment.clone(),
                heading_level,
                start_byte: u32::try_from(at)?,
                end_byte: u32::try_from(end)?,
                text: part,
            });
            at = end;
        }
    }
    result.complete = true;
    result.status = DerivedParseStatus::Complete;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn html_native_semantic_blocks_and_exact_fragment_offsets() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("paper.html");
        let source = r#"<html><head><title>Not body heading</title><style>.remote{display:none}</style></head><body>
        <h2 id="methods">Methods α</h2><p id="result">Visible <b>result β</b> evidence.</p>
        <script>hiddenScriptToken()</script><style>hiddenStyleToken</style>
        <p hidden>hiddenAttrToken</p><p aria-hidden="TRUE">hiddenAriaToken</p>
        <div style="display: /* hidden */ NONE !important"><p>hiddenDisplayToken</p></div>
        <p style="visibility : hidden">hiddenVisibilityToken</p><p style="opacity:0.0">hiddenOpacityToken</p>
        <p style="content-visibility:hidden">hiddenContentToken</p>
        <p id="dup">First duplicates</p><p id="dup">Second duplicates</p>
        <table><tr><td id="cell">Cell evidence</td><td>Second cell</td></tr></table>
        <img src="https://example.invalid/test.png" alt="Visible image label">
        <video src="clip.mp4" title="Local video label"></video>
        <p id="long">长Unicode block data long continuation.</p></body></html>"#;
        std::fs::write(&path, source).unwrap();
        let layout = read_html_layout(&path).unwrap();
        let full = extract_html_index(&path, None, 1024 * 1024, 1024 * 1024, 1000).unwrap();
        assert!(full.complete && full.status == DerivedParseStatus::Complete);
        let text = full
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        for hidden in [
            "hiddenScriptToken",
            "hiddenStyleToken",
            "hiddenAttrToken",
            "hiddenAriaToken",
            "hiddenDisplayToken",
            "hiddenVisibilityToken",
            "hiddenOpacityToken",
            "hiddenContentToken",
            "example.invalid",
            "clip.mp4",
            "Not body heading",
        ] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
        for visible in [
            "Methods α",
            "Visible result β evidence.",
            "Cell evidence",
            "Visible image label",
            "Local video label",
            "长Unicode",
        ] {
            assert!(text.contains(visible), "{visible}: {text}");
        }
        for seg in &full.segments {
            let block = &layout.blocks[seg.block_index as usize];
            let exact = html_index_block_text(block);
            assert_eq!(
                &exact[seg.start_byte as usize..seg.end_byte as usize],
                seg.text
            );
            if let Some(fragment) = &seg.fragment {
                assert_eq!(
                    layout.fragment_targets.get(fragment),
                    Some(&(seg.block_index as usize))
                );
            }
        }
        let heading = full
            .segments
            .iter()
            .find(|s| s.fragment.as_deref() == Some("methods"))
            .unwrap();
        assert_eq!(heading.heading_level, Some(2));
        assert!(!full
            .segments
            .iter()
            .any(|s| s.fragment.as_deref() == Some("dup")));
        let budget = extract_html_index(&path, None, 96, 1024 * 1024, 1000).unwrap();
        assert!(
            !budget.complete
                && budget.next_cursor.is_some()
                && budget.status == DerivedParseStatus::BudgetExceeded
        );
        let mut seen = budget.segments;
        let mut cursor = budget.next_cursor;
        for _ in 0..100 {
            if cursor.is_none() {
                break;
            }
            let next = extract_html_index(&path, cursor, 96, 1024 * 1024, 1000).unwrap();
            assert!(!next.segments.is_empty() || next.complete);
            seen.extend(next.segments);
            cursor = next.next_cursor;
        }
        assert!(cursor.is_none());
        let mapped = |segments: &[HtmlIndexSegment]| {
            let mut out = std::collections::BTreeMap::<u32, String>::new();
            for seg in segments {
                let text = out.entry(seg.block_index).or_default();
                assert_eq!(text.len(), seg.start_byte as usize);
                text.push_str(&seg.text);
                assert_eq!(text.len(), seg.end_byte as usize);
            }
            out
        };
        assert_eq!(mapped(&seen), mapped(&full.segments));
        let no_markup = extract_html_index(&path, None, 1024, 4, 100).unwrap();
        assert!(
            !no_markup.complete
                && no_markup.segments.is_empty()
                && no_markup.consumed_markup_bytes == 0
        );
        assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());
    }
    #[test]
    fn html_depth_and_markup_limits_return_explicit_noncoverage() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("deep.html");
        std::fs::write(
            &path,
            format!(
                "<html><body>{}deep content{}</body></html>",
                "<span>".repeat(300),
                "</span>".repeat(300)
            ),
        )
        .unwrap();
        let result = extract_html_index(&path, None, 1024, 1024 * 1024, 10).unwrap();
        assert!(
            !result.complete
                && result.status == DerivedParseStatus::Unsupported
                && result.segments.is_empty()
                && result.consumed_markup_bytes > 0
        );
    }
}
