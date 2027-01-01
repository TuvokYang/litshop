//! Large offline HTML snapshots: bound source I/O separately from HTML5 parser memory.
//! No network, raw HTML prefix fallback, or write to the source file.
use super::*;
use std::io::Cursor;

/// Raw on-disk size ceiling; the parser still has a separate 16 MiB input budget.
pub const MAX_HTML_SOURCE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const INLINE_PREFIX: &[u8] = b";base64,";
const MARKER: &str = "litshopinertpayloadmarker";
const KEEP: usize = 8192;
pub(super) const SEMANTIC_MARKUP_LIMIT:&str="HTML semantic markup exceeds 16 MiB after bounded inline-media projection";

pub(super) struct Snapshot {
    pub bytes: Vec<u8>,
    replacements: usize,
}
pub(super) enum Projection {
    Ready(Snapshot),
    Budget,
    Unsupported(&'static str),
}

impl Snapshot {
    pub fn tree(&self) -> Result<Html> {
        let doc = parse_bounded_html_tree(&self.bytes)?;
        if self.replacements > 0 {
            let mut verified = 0usize;
            for node in doc.tree.nodes() {
                match node.value() {
                    scraper::Node::Element(el) => {
                        for (name, value) in el.attrs() {
                            let n = value.matches(MARKER).count();
                            if n != 0 {
                                // Native media layout never resolves data URLs. A retained
                                // 8 KiB prefix independently keeps these over its URI cap.
                                ensure!(name == "src" && matches!(el.name(), "img" | "audio" | "video" | "source")
                                    && value.get(..5).is_some_and(|v| v.eq_ignore_ascii_case("data:")),
                                    "large embedded payload belongs to a semantic attribute");
                                verified += n;
                            }
                        }
                    }
                    scraper::Node::Text(text) => {
                        let n = text.matches(MARKER).count();
                        if n != 0 {
                            let parent = node.parent();
                            // Only a direct stylesheet/script in head/body is proven inert
                            // for every native projection (metadata, MathML and tables too).
                            ensure!(parent.and_then(|p| p.value().as_element()).is_some_and(|el| matches!(el.name(), "script" | "style"))
                                && parent.and_then(|p| p.parent()).and_then(|p| p.value().as_element()).is_some_and(|el| matches!(el.name(), "head" | "body")),
                                "large embedded payload contributes to document text");
                            verified += n;
                        }
                    }
                    scraper::Node::Comment(comment) => verified += comment.matches(MARKER).count(),
                    _ => {}
                }
            }
            ensure!(verified == self.replacements, "embedded payload context could not be verified");
        }
        Ok(doc)
    }
}

fn base64_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')
}

pub(super) fn project(reader: impl Read, size: u64, available: u64) -> Result<Projection> {
    if size > MAX_HTML_SOURCE_BYTES {
        return Ok(Projection::Unsupported("HTML source exceeds 10240 MiB limit"));
    }
    if available == 0 && size > 0 {
        return Ok(Projection::Budget);
    }
    let budget = (MAX_MARKUP as u64).min(available) as usize;
    let exhausted = || {
        if available < MAX_MARKUP as u64 {
            Projection::Budget
        } else {
            Projection::Unsupported(
                SEMANTIC_MARKUP_LIMIT,
            )
        }
    };
    // Read the entire small source without transforming a byte.
    if size <= MAX_MARKUP as u64 {
        if size > available {
            return Ok(Projection::Budget);
        }
        let mut bytes = Vec::with_capacity(size as usize);
        reader.take(size + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "HTML source changed during bounded read");
        return Ok(Projection::Ready(Snapshot { bytes, replacements: 0 }));
    }

    // Consume the entire raw source in fixed-size chunks. Collapse *only*
    // ASCII base64 runs, certify their DOM placement afterwards. Never drop
    // delimiters/tags, never interpret CSS/JS, never skip unvalidated UTF-8.
    let mut reader = reader.take(size + 1);
    let mut bytes = Vec::with_capacity(budget.min(64 * 1024));
    let mut received = 0u64;
    let mut run = None::<usize>;
    let mut replacements = 0usize;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        received += n as u64;
        ensure!(received <= size, "HTML source changed during bounded read");
        let mut input = &chunk[..n];
        while !input.is_empty() {
            if let Some(len) = run {
                let length = input.iter().position(|&b| !base64_char(b)).unwrap_or(input.len());
                let keep = length.min(KEEP.saturating_sub(len));
                if bytes.len() + keep > budget {
                    return Ok(exhausted());
                }
                bytes.extend_from_slice(&input[..keep]);
                if len <= KEEP && len + length > KEEP {
                    if bytes.len() + MARKER.len() > budget {
                        return Ok(exhausted());
                    }
                    bytes.extend_from_slice(MARKER.as_bytes());
                    replacements += 1;
                }
                run = (length == input.len()).then_some((len + length).min(KEEP + 1));
                input = &input[length..];
            } else {
                let length = input.iter().position(|&b| b == b',').map_or(input.len(), |i| i + 1);
                if bytes.len() + length > budget {
                    return Ok(exhausted());
                }
                bytes.extend_from_slice(&input[..length]);
                input = &input[length..];
                if bytes.len() >= INLINE_PREFIX.len()
                    && bytes[bytes.len() - INLINE_PREFIX.len()..].eq_ignore_ascii_case(INLINE_PREFIX)
                {
                    run = Some(0);
                }
            }
        }
    }
    ensure!(received == size, "HTML source changed during bounded read");
    // ASCII-only elision preserves UTF-8 validation across chunk boundaries.
    // Do not apply byte-oriented projection to ambiguous legacy encodings.
    if std::str::from_utf8(&bytes).is_err() {
        return Ok(Projection::Unsupported("large HTML snapshot requires UTF-8"));
    }
    Ok(Projection::Ready(Snapshot { bytes, replacements }))
}

fn into_tree(projected: Projection) -> Result<Html> {
    match projected {
        Projection::Ready(snapshot) => snapshot.tree(),
        Projection::Budget => anyhow::bail!("HTML snapshot exceeds remaining markup budget"),
        Projection::Unsupported(message) => anyhow::bail!(message),
    }
}

pub(super) fn tree_from_bytes(bytes: &[u8]) -> Result<Html> {
    if bytes.len() <= MAX_MARKUP {
        return parse_bounded_html_tree(bytes);
    }
    into_tree(project(Cursor::new(bytes), bytes.len() as u64, MAX_MARKUP as u64)?)
}
pub(super) fn tree_from_file(path: &Path) -> Result<Html> {
    ensure!(std::fs::metadata(path)?.is_file(), "HTML is not a regular file");
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "HTML is not a regular file");
    into_tree(project(file, meta.len(), MAX_MARKUP as u64)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};
    use sha2::{Digest, Sha256};

    fn embedded_fixture(path: &Path, length: u64) -> Vec<u8> {
        let prefix = b"<!doctype html><html><head><meta charset=utf-8><title>Snapshot</title><style>body{background:url(data:image/png;base64,AAAA)}</style></head><body><h1 id='start'>First</h1><p hidden>hidden text</p><p id='image'><img alt='Native image label' src='data:image/png;base64,";
        let suffix = b"'></p><p aria-hidden='TRUE'>secret text</p><p id='end'>Tail evidence</p></body></html>";
        let mut f = File::create(path).unwrap();
        f.write_all(prefix).unwrap();
        io::copy(&mut io::repeat(b'A').take(length), &mut f).unwrap();
        f.write_all(suffix).unwrap();
        let mut small = prefix.to_vec();
        small.extend_from_slice(b"AAAA");
        small.extend_from_slice(suffix);
        small
    }

    #[test]
    fn oversized_snapshot_preserves_reader_blocks_tail_and_anchors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.html");
        let reference = embedded_fixture(&path, 17 << 20);
        let checksum = || {
            let mut h = Sha256::new();
            io::copy(&mut File::open(&path).unwrap(), &mut h).unwrap();
            h.finalize()
        };
        let before = checksum();
        let layout = read_html_layout(&path).unwrap();
        assert_eq!(layout, parse_html_layout(&reference, "capture.html").unwrap());
        assert_eq!(read_html(&path).unwrap(), parse_html(&reference).unwrap());
        let found = extract_html_index_whole_blocks(&path, None, 64000, MAX_INDEX_MARKUP_BYTES, 100).unwrap();
        assert!(found.complete, "{:?}", found.warning);
        assert!(found.consumed_markup_bytes < 16000);
        assert!(found.segments.iter().any(|s| s.fragment.as_deref() == Some("end") && s.text == "Tail evidence"));
        for seg in &found.segments {
            assert_eq!(html_index_block_text(&layout.blocks[seg.block_index as usize]), seg.text);
            assert!(!seg.text.contains("hidden") && !seg.text.contains("secret"));
            if let Some(anchor) = &seg.fragment {
                assert_eq!(layout.resolve_fragment(anchor), Some(seg.block_index as usize));
            }
        }
        let budget = extract_html_index_whole_blocks(&path, None, 1000, 1024, 10).unwrap();
        assert_eq!(budget.status, DerivedParseStatus::BudgetExceeded);
        assert!(budget.segments.is_empty() && !budget.complete);
        assert_eq!(before, checksum());
    }

    #[test]
    fn raw_snapshot_larger_than_unit_markup_budget_indexes_without_raw_allocation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.html");
        embedded_fixture(&path, 129 << 20);
        let full = extract_html_index_whole_blocks(&path, None, 1000, MAX_INDEX_MARKUP_BYTES, 10).unwrap();
        assert_eq!(full.consumed_raw_bytes, std::fs::metadata(&path).unwrap().len());
        assert!(full.complete && full.consumed_markup_bytes < 16000, "{:?}", full.warning);
        assert_eq!(full.segments.last().unwrap().text, "Tail evidence");
    }

    #[test]
    fn inert_css_and_chunk_split_prefix_do_not_hide_following_body() {
        let prefix = b"<html><head><style>.a{background:url(data:image/png;base64,";
        let suffix = b")}</style></head><body><h2 id='tail'>Visible after CSS</h2></body></html>";
        let mut file = tempfile::tempfile().unwrap();
        // Split the base64 marker across the first two chunks.
        let padding = (64 * 1024 - prefix.len() + 3) as u64;
        io::copy(&mut io::repeat(b' ').take(padding), &mut file).unwrap();
        file.write_all(prefix).unwrap();
        io::copy(&mut io::repeat(b'A').take(17 << 20), &mut file).unwrap();
        file.write_all(suffix).unwrap();
        let size = file.metadata().unwrap().len();
        file.rewind().unwrap();
        let projection = project(file, size, MAX_INDEX_MARKUP_BYTES).unwrap();
        let doc = into_tree(projection).unwrap();
        let layout = layout::layout_from_tree(doc, "capture.html").unwrap();
        assert_eq!(layout.blocks.len(), 1);
        assert_eq!(layout.resolve_fragment("tail"), Some(0));
        assert_eq!(html_index_block_text(&layout.blocks[0]), "Visible after CSS");
    }

    #[test]
    fn visible_payload_is_not_elided_and_over_limit_file_is_refused_before_io() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("visible.html");
        let mut file = File::create(&path).unwrap();
        file.write_all(b"<p>A visible data:image/png;base64,").unwrap();
        io::copy(&mut io::repeat(b'A').take(17 << 20), &mut file).unwrap();
        file.write_all(b"</p><p>end</p>").unwrap();
        let found = extract_html_index(&path, None, 1000, MAX_INDEX_MARKUP_BYTES, 10).unwrap();
        assert!(!found.complete && found.status == DerivedParseStatus::Unsupported && found.segments.is_empty());
        assert!(read_html_layout(&path).is_err());
        struct NeverRead;
        impl Read for NeverRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { panic!("raw file limit should precede I/O") }
        }
        assert!(matches!(project(NeverRead, MAX_HTML_SOURCE_BYTES + 1, MAX_INDEX_MARKUP_BYTES).unwrap(), Projection::Unsupported(_)));
    }
}
