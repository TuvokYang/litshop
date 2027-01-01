//! HTML and EPUB metadata/text readers. Parsed text only: no browser,
//! stylesheet/script execution, fetching links, or extraction to disk.
//! EPUB encrypted content is refused rather than decrypted.
use anyhow::{anyhow, ensure, Context, Result};
use encoding_rs::{Encoding, UTF_8};
use roxmltree::{Document, ParsingOptions};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use zip::ZipArchive;

mod snapshot;
pub use snapshot::MAX_HTML_SOURCE_BYTES;
mod source_text_status;
pub use source_text_status::{SourceEncoding,SourceLineEnding,SourceTextScan,SourceTextStatus,SOURCE_TEXT_RANGE_BYTES};

const MAX_MARKUP: usize = 16 * 1024 * 1024;
const MAX_EPUB_ENTRIES: usize = 30_000;
const MAX_EPUB_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_EPUB_CENTRAL_BYTES: u64 = 32 * 1024 * 1024;
/// Automatic native indexing uncompressed chapter markup budget. The core
/// can aggregate a smaller remaining limit across all EPUBs within a unit.
pub const MAX_INDEX_MARKUP_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SPINE_ITEMS: usize = 5000;
const MAX_BOOK_TEXT: usize = 128 * 1024 * 1024;
const MAX_XML_NODES: u32 = 200_000;

/// Typed derived-parser result, distinct from authoritative source I/O or
/// checksum errors (returned as Err to the caller). A complete result is
/// complete only within the documented native semantic parser scope.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DerivedParseStatus {
    Complete,
    BudgetExceeded,
    Unsupported,
    Malformed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicationMetadata {
    pub title: Option<String>,
    pub creators: Vec<String>,
    pub description: Option<String>,
    pub language: Option<String>,
    pub identifiers: Vec<String>,
    pub publisher: Option<String>,
    pub date: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HtmlPublication {
    pub metadata: PublicationMetadata,
    pub text: String,
    pub headings: Vec<Heading>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubChapterInfo {
    pub chapter: u32,
    pub path: String,
    pub media_type: String,
    pub linear: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubChapter {
    pub chapter: u32,
    pub path: String,
    pub title: Option<String>,
    pub text: String,
    pub headings: Vec<Heading>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubPublication {
    pub metadata: PublicationMetadata,
    pub chapters: Vec<EpubChapter>,
}

/// A complete indexed spine chapter. Its ordinal is *not* a PDF page;
/// retain the path so the native publication reader can verify navigation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubIndexChapter {
    pub chapter: u32,
    pub path: String,
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubIndexExtraction {
    pub chapters: Vec<EpubIndexChapter>,
    /// Text + path + bounded per-record overhead, to account against an
    /// aggregate unit budget. Complete chapter records only.
    pub consumed_bytes: usize,
    pub consumed_markup_bytes: u64,
    pub chapter_count: u32,
    /// First unprojected 1-based spine chapter on budget exhaustion. None
    /// means either EOF or a non-resumable parse failure (see complete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_chapter: Option<u32>,
    pub complete: bool,
    pub warning: Option<String>,
}

fn clean_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn nonempty(s: String) -> Option<String> {
    if s.trim().is_empty() {
        None
    } else {
        Some(s)
    }
}
fn selector(s: &str) -> Result<Selector> {
    Selector::parse(s).map_err(|e| anyhow!("internal HTML selector {s}: {e:?}"))
}
// The native reader is a semantic, offline renderer, not a CSS engine.
// Conservatively suppress explicit simple inline hiding declarations even
// when another declaration might override them. No arbitrary stylesheet,
// CSS class, selector, script or remote resource is evaluated.
fn inline_hidden(raw: &str) -> bool {
    let mut style = String::new();
    let mut rest = raw;
    loop {
        if let Some((before, after)) = rest.split_once("/*") {
            style.push_str(before);
            let Some((_, tail)) = after.split_once("*/") else {
                break;
            };
            rest = tail;
        } else {
            style.push_str(rest);
            break;
        }
    }
    for declaration in style.split(';') {
        let Some((prop, value)) = declaration.split_once(':') else {
            continue;
        };
        let prop = prop.trim();
        let value = value.split('!').next().unwrap_or(value).trim();
        if (prop.eq_ignore_ascii_case("display") && value.eq_ignore_ascii_case("none"))
            || (prop.eq_ignore_ascii_case("visibility")
                && (value.eq_ignore_ascii_case("hidden") || value.eq_ignore_ascii_case("collapse")))
            || (prop.eq_ignore_ascii_case("content-visibility")
                && value.eq_ignore_ascii_case("hidden"))
            || (prop.eq_ignore_ascii_case("opacity")
                && value
                    .trim_end_matches('%')
                    .parse::<f64>()
                    .is_ok_and(|n| n == 0.0))
        {
            return true;
        }
    }
    false
}
fn excluded(e: &scraper::node::Element) -> bool {
    matches!(
        e.name(),
        "head"
            | "script"
            | "style"
            | "template"
            | "noscript"
            | "iframe"
            | "object"
            | "embed"
            | "form"
            | "svg"
            | "canvas"
            | "annotation"
            | "annotation-xml"
    ) || e.attr("hidden").is_some()
        || e.attr("aria-hidden")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        || e.attr("style").is_some_and(inline_hidden)
}
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "body"
            | "p"
            | "div"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "aside"
            | "main"
            | "li"
            | "blockquote"
            | "pre"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "td"
            | "th"
            | "dd"
            | "dt"
    )
}
fn text_view(root: ElementRef<'_>) -> String {
    use ego_tree::iter::Edge;
    let mut output = String::new();
    let mut excluded_depth = 0usize;
    // Linear traversal, not repeatedly walking ancestors per text node.
    for edge in root.traverse() {
        match edge {
            Edge::Open(node) => {
                if let Some(element) = node.value().as_element() {
                    if excluded(element) {
                        excluded_depth += 1;
                    }
                    if excluded_depth == 0 && (is_block(element.name()) || element.name() == "br") {
                        output.push('\n');
                    }
                } else if excluded_depth == 0 {
                    if let Some(text) = node.value().as_text() {
                        output.push_str(text);
                    }
                }
            }
            Edge::Close(node) => {
                if let Some(element) = node.value().as_element() {
                    if excluded_depth == 0 && is_block(element.name()) {
                        output.push('\n');
                    }
                    if excluded(element) {
                        excluded_depth = excluded_depth.saturating_sub(1);
                    }
                }
            }
        }
    }
    output
        .lines()
        .map(clean_text)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
fn charset_label(bytes: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    let offset = head.find("charset")?;
    let after = head[offset + 7..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let label = after
        .trim_start_matches(['"', '\''])
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '>' | ';'))
        .next()?;
    if label.is_empty() {
        None
    } else {
        Some(label.to_string())
    }
}
fn decode_markup(bytes: &[u8]) -> Result<String> {
    ensure!(
        bytes.len() <= MAX_MARKUP,
        "markup exceeds reader size budget"
    );
    if let Some((enc, n)) = Encoding::for_bom(bytes) {
        let (text, _, errors) = enc.decode(&bytes[n..]);
        ensure!(!errors, "invalid encoded document");
        return Ok(text.into_owned());
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok(s.to_owned());
    }
    let label =
        charset_label(bytes).context("non-UTF-8 HTML lacks supported charset declaration")?;
    let encoding = Encoding::for_label(label.as_bytes()).context("unsupported HTML charset")?;
    ensure!(encoding != UTF_8, "invalid UTF-8 document");
    let (text, _, errors) = encoding.decode(bytes);
    ensure!(!errors, "invalid encoded document");
    Ok(text.into_owned())
}
fn parse_bounded_html_tree(bytes: &[u8]) -> Result<Html> {
    use ego_tree::iter::Edge;
    let content = decode_markup(bytes)?;
    let doc = Html::parse_document(&content);
    let mut visits = 0usize;
    let mut depth = 0usize;
    for edge in doc.root_element().traverse() {
        visits += 1;
        ensure!(
            visits <= MAX_XML_NODES as usize * 4,
            "HTML tree exceeds node budget"
        );
        match edge {
            Edge::Open(_) => {
                depth += 1;
                ensure!(depth <= 256, "HTML nesting exceeds budget");
            }
            Edge::Close(_) => depth = depth.saturating_sub(1),
        }
    }
    Ok(doc)
}
fn metadata_from_html(doc: &Html) -> Result<PublicationMetadata> {
    let mut metadata = PublicationMetadata::default();
    if let Some(title) = doc.select(&selector("title")?).next() {
        metadata.title = nonempty(clean_text(&title.text().collect::<String>()));
    }
    metadata.language = doc.root_element().attr("lang").map(str::to_owned);
    for meta in doc.select(&selector("meta[name], meta[property]")?) {
        let key = meta
            .attr("name")
            .or_else(|| meta.attr("property"))
            .unwrap_or("")
            .to_ascii_lowercase();
        let Some(value) = meta.attr("content").map(clean_text).and_then(nonempty) else {
            continue;
        };
        ensure!(
            value.len() <= 64 * 1024,
            "HTML metadata value exceeds limit"
        );
        match key.as_str() {
            "citation_title" => metadata.title = Some(value),
            "og:title" | "dc.title" => {
                if metadata.title.is_none() {
                    metadata.title = Some(value);
                }
            }
            "author" | "citation_author" | "dc.creator" => {
                if !metadata.creators.contains(&value) {
                    ensure!(
                        metadata.creators.len() < 4096,
                        "HTML creator metadata count exceeds limit"
                    );
                    metadata.creators.push(value);
                }
            }
            "description" | "og:description" | "dc.description" => {
                if metadata.description.is_none() {
                    metadata.description = Some(value);
                }
            }
            "citation_doi" | "dc.identifier" | "citation_isbn" => {
                if !metadata.identifiers.contains(&value) {
                    ensure!(
                        metadata.identifiers.len() < 4096,
                        "HTML identifier metadata count exceeds limit"
                    );
                    metadata.identifiers.push(value);
                }
            }
            "dc.publisher" | "citation_publisher" => metadata.publisher = Some(value),
            "citation_publication_date" | "dc.date" => metadata.date = Some(value),
            "dc.language" => {
                if metadata.language.is_none() {
                    metadata.language = Some(value);
                }
            }
            _ => {}
        }
    }
    ensure!(
        metadata.creators.len() <= 4096 && metadata.identifiers.len() <= 4096,
        "HTML metadata count exceeds limit"
    );
    Ok(metadata)
}
pub fn parse_html(bytes: &[u8]) -> Result<HtmlPublication> {
    html_from_tree(snapshot::tree_from_bytes(bytes)?)
}
fn html_from_tree(doc: Html) -> Result<HtmlPublication> {
    let mut metadata = metadata_from_html(&doc)?;
    let body = doc
        .select(&selector("body")?)
        .next()
        .unwrap_or_else(|| doc.root_element());
    let text = text_view(body);
    ensure!(text.len() <= MAX_MARKUP, "HTML visible text exceeds limit");
    let mut headings = Vec::new();
    for h in body.select(&selector("h1,h2,h3,h4,h5,h6")?) {
        if h.ancestors()
            .any(|a| a.value().as_element().is_some_and(excluded))
        {
            continue;
        }
        let level = h.value().name().as_bytes()[1] - b'0';
        let text = clean_text(&text_view(h));
        if !text.is_empty() {
            headings.push(Heading { level, text });
        }
    }
    if metadata.title.is_none() {
        metadata.title = headings.first().map(|h| h.text.clone());
    }
    Ok(HtmlPublication {
        metadata,
        text,
        headings,
    })
}
pub fn read_html(path: &Path) -> Result<HtmlPublication> {
    html_from_tree(snapshot::tree_from_file(path)?)
}

fn xml(s: &str) -> Result<Document<'_>> {
    // XML DTD/external entity resolution intentionally disabled.
    let opts = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_XML_NODES,
        ..Default::default()
    };
    Ok(Document::parse_with_options(s, opts)?)
}
fn zip_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 8192
            && !name.starts_with('/')
            && !name.contains('\\')
            && !name.contains(':')
            && !name.chars().any(|c| c.is_control()),
        "unsafe EPUB entry name"
    );
    for component in name.trim_end_matches('/').split('/') {
        ensure!(
            !component.is_empty() && component != "." && component != "..",
            "unsafe EPUB entry path component"
        );
    }
    Ok(())
}
fn decode_percent(segment: &str) -> Result<String> {
    let s = segment.as_bytes();
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%' {
            ensure!(i + 2 < s.len(), "invalid EPUB URL escape");
            let value = u8::from_str_radix(std::str::from_utf8(&s[i + 1..i + 3])?, 16)
                .context("invalid EPUB URL escape")?;
            ensure!(
                value != b'/' && value != b'\\' && value != 0,
                "encoded path separators are not supported"
            );
            out.push(value);
            i += 3;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    Ok(String::from_utf8(out)?)
}
fn resolve_href(base: &str, href: &str) -> Result<String> {
    let href = href.split('#').next().unwrap_or("");
    ensure!(
        !href.is_empty()
            && !href.starts_with('/')
            && !href.contains('?')
            && !href.contains(':')
            && !href.contains('\\'),
        "external/unsafe EPUB resource URI"
    );
    let mut parts: Vec<String> = base
        .rsplit_once('/')
        .map(|(parent, _)| parent.split('/').map(str::to_owned).collect())
        .unwrap_or_default();
    for segment in href.split('/') {
        let segment = decode_percent(segment)?;
        match segment.as_str() {
            "" | "." => {}
            ".." => {
                ensure!(parts.pop().is_some(), "EPUB href escapes archive");
            }
            _ => {
                ensure!(
                    !segment.contains('/')
                        && !segment.contains('\\')
                        && !segment.contains(':')
                        && !segment.chars().any(|c| c.is_control()),
                    "unsafe EPUB href"
                );
                parts.push(segment);
            }
        }
    }
    let result = parts.join("/");
    zip_name(&result)?;
    Ok(result)
}
// Check central-directory metadata before ZipArchive allocates its entry
// inventory. Support ordinary and ZIP64 single-disk EPUB containers with
// bounded entry count, central-directory size and physical source length.
// This is a resource preflight; the actual ZIP library still validates all
// entry structures, compression and CRC as resources are read.
fn preflight_zip(file: &mut File) -> Result<()> {
    let len = file.metadata()?.len();
    ensure!(
        len >= 22 && len <= MAX_EPUB_FILE_BYTES,
        "EPUB file size exceeds reader budget"
    );
    let tail_size = len.min(65_557) as usize;
    file.seek(SeekFrom::End(-(tail_size as i64)))?;
    let mut tail = vec![0u8; tail_size];
    file.read_exact(&mut tail)?;
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap());
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u64_at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let mut ends = (0..=tail.len() - 22).rev().filter(|&i| {
        &tail[i..i + 4] == b"PK\x05\x06" && i + 22 + u16_at(&tail, i + 20) as usize == tail.len()
    });
    let i = ends
        .next()
        .context("EPUB ZIP EOCD missing or has trailing data")?;
    ensure!(ends.next().is_none(), "EPUB ZIP EOCD is ambiguous");
    let pos = len - tail_size as u64 + i as u64;
    let eocd = &tail[i..i + 22];
    let disk = u16_at(eocd, 4);
    let cd_disk = u16_at(eocd, 6);
    let per_disk = u16_at(eocd, 8);
    let count = u16_at(eocd, 10);
    let size = u32_at(eocd, 12);
    let offset = u32_at(eocd, 16);
    let sentinel = [disk, cd_disk, per_disk, count].contains(&u16::MAX)
        || size == u32::MAX
        || offset == u32::MAX;
    let mut locator = [0u8; 20];
    let has_locator = if pos >= 20 {
        file.seek(SeekFrom::Start(pos - 20))?;
        file.read_exact(&mut locator)?;
        &locator[..4] == b"PK\x06\x07"
    } else {
        false
    };
    let (count, size, offset, end) = if has_locator {
        ensure!(
            u32_at(&locator, 4) == 0 && u32_at(&locator, 16) == 1,
            "multi-disk ZIP64 EPUB unsupported"
        );
        let zpos = u64_at(&locator, 8);
        ensure!(
            zpos.checked_add(56).is_some_and(|x| x <= pos - 20),
            "invalid ZIP64 EOCD offset"
        );
        file.seek(SeekFrom::Start(zpos))?;
        let mut z = [0u8; 56];
        file.read_exact(&mut z)?;
        ensure!(&z[..4] == b"PK\x06\x06", "invalid ZIP64 EOCD signature");
        let length = u64_at(&z, 4);
        ensure!(
            (44..=1024 * 1024).contains(&length)
                && zpos.checked_add(12).and_then(|p| p.checked_add(length)) == Some(pos - 20),
            "invalid ZIP64 EOCD length"
        );
        let z_disk = u32_at(&z, 16);
        let z_cd_disk = u32_at(&z, 20);
        let z_per_disk = u64_at(&z, 24);
        let z_count = u64_at(&z, 32);
        let z_size = u64_at(&z, 40);
        let z_offset = u64_at(&z, 48);
        ensure!(
            z_disk == 0 && z_cd_disk == 0 && z_per_disk == z_count,
            "multi-disk ZIP64 EPUB unsupported"
        );
        ensure!(
            (disk == 0 || disk == u16::MAX)
                && (cd_disk == 0 || cd_disk == u16::MAX)
                && (per_disk == u16::MAX || per_disk as u64 == z_per_disk)
                && (count == u16::MAX || count as u64 == z_count)
                && (size == u32::MAX || size as u64 == z_size)
                && (offset == u32::MAX || offset as u64 == z_offset),
            "inconsistent ZIP64 EOCD fields"
        );
        (z_count, z_size, z_offset, zpos)
    } else {
        ensure!(!sentinel, "ZIP64 EPUB missing locator");
        ensure!(
            disk == 0 && cd_disk == 0 && per_disk == count,
            "multi-disk EPUB unsupported"
        );
        (count as u64, size as u64, offset as u64, pos)
    };
    ensure!(
        count > 0 && count <= MAX_EPUB_ENTRIES as u64,
        "EPUB entry count exceeds limit"
    );
    ensure!(
        size >= count * 46 && size <= MAX_EPUB_CENTRAL_BYTES,
        "EPUB central directory exceeds limit or is inconsistent"
    );
    ensure!(
        offset.checked_add(size).is_some_and(|x| x <= end),
        "EPUB central directory outside archive"
    );
    file.seek(SeekFrom::Start(0))?;
    Ok(())
}
fn read_zip(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    zip_name(name)?;
    let mut f = archive
        .by_name(name)
        .with_context(|| format!("EPUB resource not found: {name}"))?;
    ensure!(
        !f.is_dir() && !f.encrypted(),
        "encrypted/invalid EPUB resource"
    );
    ensure!(
        f.size() <= MAX_MARKUP as u64,
        "EPUB resource exceeds reader budget"
    );
    ensure!(
        f.size() <= 1024 * 1024 || f.size() / f.compressed_size().max(1) <= 1000,
        "EPUB compression ratio exceeds limit"
    );
    let mut out = Vec::with_capacity(f.size() as usize);
    f.by_ref()
        .take(MAX_MARKUP as u64 + 1)
        .read_to_end(&mut out)?;
    ensure!(
        out.len() <= MAX_MARKUP && out.len() as u64 == f.size(),
        "truncated/oversized EPUB resource"
    );
    Ok(out)
}
fn local_text(doc: &Document<'_>, name: &str) -> Vec<String> {
    doc.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == name)
        .filter_map(|n| n.text().map(clean_text).and_then(nonempty))
        .collect()
}
pub struct EpubReader {
    archive: ZipArchive<File>,
    metadata: PublicationMetadata,
    spine: Vec<EpubChapterInfo>,
    resource_types: HashMap<String, String>,
    nav_documents: Vec<String>,
    ncx_document: Option<String>,
}
impl EpubReader {
    pub fn open(path: &Path) -> Result<Self> {
        ensure!(
            std::fs::metadata(path)?.is_file(),
            "EPUB is not a regular file"
        );
        let mut file = File::open(path)?;
        preflight_zip(&mut file)?;
        let mut archive = ZipArchive::new(file)?;
        ensure!(
            archive.len() <= MAX_EPUB_ENTRIES,
            "EPUB entry count exceeds limit"
        );
        let mut seen = HashSet::new();
        for i in 0..archive.len() {
            let f = archive.by_index(i)?;
            zip_name(f.name())?;
            ensure!(
                seen.insert(f.name().trim_end_matches('/').to_lowercase()),
                "duplicate EPUB resource path"
            );
            ensure!(!f.encrypted(), "encrypted EPUB not supported");
            if let Some(mode) = f.unix_mode() {
                let kind = mode & 0o170000;
                ensure!(
                    kind == 0 || kind == 0o100000 || (f.is_dir() && kind == 0o040000),
                    "unsupported EPUB entry type"
                );
            }
        }
        // A conservative gate: even font-only obfuscation can be reported as
        // encryption.xml; the reader does not bypass protection.
        ensure!(
            !seen.contains("meta-inf/encryption.xml") && !seen.contains("meta-inf/rights.xml"),
            "encrypted or rights-managed EPUB is not supported"
        );
        ensure!(
            read_zip(&mut archive, "mimetype")? == b"application/epub+zip",
            "not an EPUB container"
        );
        let container = decode_markup(&read_zip(&mut archive, "META-INF/container.xml")?)?;
        let c = xml(&container)?;
        let root = c
            .descendants()
            .find(|n| {
                n.is_element()
                    && n.tag_name().name() == "rootfile"
                    && n.attribute("full-path").is_some()
            })
            .context("EPUB container has no package rootfile")?;
        let opf_path = resolve_href("", root.attribute("full-path").unwrap())?;
        let package = decode_markup(&read_zip(&mut archive, &opf_path)?)?;
        let opf = xml(&package)?;
        ensure!(
            opf.root_element().tag_name().name() == "package",
            "invalid EPUB package document"
        );
        let meta = PublicationMetadata {
            title: local_text(&opf, "title").into_iter().next(),
            creators: local_text(&opf, "creator"),
            description: local_text(&opf, "description").into_iter().next(),
            language: local_text(&opf, "language").into_iter().next(),
            identifiers: local_text(&opf, "identifier"),
            publisher: local_text(&opf, "publisher").into_iter().next(),
            date: local_text(&opf, "date").into_iter().next(),
        };
        let manifest = opf
            .root_element()
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "manifest")
            .context("EPUB package missing manifest")?;
        let mut entries = HashMap::<String, (String, String)>::new();
        let mut nav_documents = Vec::new();
        for item in manifest
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "item")
        {
            let id = item
                .attribute("id")
                .context("EPUB manifest item missing id")?;
            let href = item
                .attribute("href")
                .context("EPUB manifest item missing href")?;
            let media = item.attribute("media-type").unwrap_or("").to_owned();
            // Remote resources are ignored, never fetched; if referenced in
            // spine they cause an explicit unsupported chapter error.
            let resolved = if href.starts_with("https://") || href.starts_with("http://") {
                String::new()
            } else {
                resolve_href(&opf_path, href)?
            };
            if item
                .attribute("properties")
                .is_some_and(|p| p.split_whitespace().any(|v| v == "nav"))
                && !resolved.is_empty()
                && media == "application/xhtml+xml"
            {
                ensure!(
                    nav_documents.len() < 16,
                    "too many EPUB navigation documents"
                );
                nav_documents.push(resolved.clone());
            }
            ensure!(
                entries.insert(id.into(), (resolved, media)).is_none(),
                "duplicate EPUB manifest id"
            );
        }
        let spine_node = opf
            .root_element()
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "spine")
            .context("EPUB spine missing")?;
        let ncx_document = spine_node
            .attribute("toc")
            .and_then(|id| entries.get(id))
            .filter(|(p, media)| !p.is_empty() && media == "application/x-dtbncx+xml")
            .map(|(p, _)| p.clone());
        let mut spine = Vec::new();
        for itemref in spine_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
        {
            let id = itemref
                .attribute("idref")
                .context("EPUB spine reference missing id")?;
            let (path, media_type) = entries
                .get(id)
                .context("EPUB spine references missing manifest item")?;
            ensure!(!path.is_empty(), "network EPUB chapters are unsupported");
            ensure!(
                matches!(media_type.as_str(), "application/xhtml+xml" | "text/html"),
                "unsupported EPUB spine document type: {media_type}"
            );
            ensure!(spine.len() < MAX_SPINE_ITEMS, "too many EPUB spine items");
            spine.push(EpubChapterInfo {
                chapter: spine.len() as u32 + 1,
                path: path.clone(),
                media_type: media_type.clone(),
                linear: itemref.attribute("linear") != Some("no"),
            });
        }
        ensure!(!spine.is_empty(), "EPUB has no readable spine documents");
        Ok(Self {
            archive,
            metadata: meta,
            spine,
            resource_types: entries
                .into_values()
                .filter(|(p, _)| !p.is_empty())
                .collect(),
            nav_documents,
            ncx_document,
        })
    }
    pub fn metadata(&self) -> &PublicationMetadata {
        &self.metadata
    }
    pub fn chapter_count(&self) -> u32 {
        self.spine.len() as u32
    }
    pub fn spine(&self) -> &[EpubChapterInfo] {
        &self.spine
    }
    pub fn read_chapter(&mut self, chapter: u32) -> Result<EpubChapter> {
        ensure!(
            chapter > 0 && chapter <= self.chapter_count(),
            "EPUB chapter out of range (1-based)"
        );
        let info = &self.spine[(chapter - 1) as usize];
        let html = parse_html(&read_zip(&mut self.archive, &info.path)?)?;
        Ok(EpubChapter {
            chapter,
            path: info.path.clone(),
            title: html.metadata.title,
            text: html.text,
            headings: html.headings,
        })
    }
    /// Derive searchable visible semantic text directly from the EPUB's
    /// declared spine. Bounded by chapter count and cumulative byte budget;
    /// stop before an incomplete/oversized chapter, never silently truncate
    /// chapter text or report a complete index after parse failure. Caller
    /// verifies the exact source attachment identity and aggregates budgets.
    pub fn extract_index_chapters(
        &mut self,
        max_bytes: usize,
        max_chapters: u32,
    ) -> Result<EpubIndexExtraction> {
        self.extract_index_chapters_with_markup_budget(
            max_bytes,
            max_chapters,
            MAX_INDEX_MARKUP_BYTES,
        )
    }
    /// Further bound cumulative uncompressed chapter markup independently
    /// of retained visible text; even a near-empty compressed chapter consumes
    /// this work budget. Caller may pass a unit-wide remaining limit.
    pub fn extract_index_chapters_with_markup_budget(
        &mut self,
        max_bytes: usize,
        max_chapters: u32,
        max_markup_bytes: u64,
    ) -> Result<EpubIndexExtraction> {
        self.extract_index_chapters_from(1, max_bytes, max_chapters, max_markup_bytes)
    }

    /// Resume at an exact 1-based spine ordinal. Caller must verify the
    /// same immutable EPUB identity and retain the contiguous earlier
    /// chapter records. Complete here means EOF from start_chapter, not
    /// necessarily that earlier chapters have been projected.
    pub fn extract_index_chapters_from(
        &mut self,
        start_chapter: u32,
        max_bytes: usize,
        max_chapters: u32,
        max_markup_bytes: u64,
    ) -> Result<EpubIndexExtraction> {
        ensure!(
            max_bytes <= MAX_BOOK_TEXT
                && max_chapters as usize <= MAX_SPINE_ITEMS
                && max_markup_bytes <= MAX_INDEX_MARKUP_BYTES,
            "EPUB extraction budget exceeds safety limit"
        );
        let chapter_count = self.chapter_count();
        ensure!(
            start_chapter > 0 && start_chapter <= chapter_count + 1,
            "EPUB continuation chapter outside spine"
        );
        let mut extraction = EpubIndexExtraction {
            chapters: Vec::new(),
            consumed_bytes: 0,
            consumed_markup_bytes: 0,
            chapter_count,
            next_chapter: None,
            complete: false,
            warning: None,
        };
        for n in start_chapter..=chapter_count {
            if n - start_chapter >= max_chapters {
                extraction.next_chapter = Some(n);
                extraction.warning=Some(format!("EPUB chapter projection incomplete: chapter limit {max_chapters} of {chapter_count}"));
                return Ok(extraction);
            }
            if extraction.consumed_bytes >= max_bytes {
                extraction.next_chapter = Some(n);
                extraction.warning=Some(format!("EPUB chapter projection incomplete: aggregate byte budget exhausted before chapter {n}"));
                return Ok(extraction);
            }
            let path = &self.spine[(n - 1) as usize].path;
            let markup_size = match self.archive.by_name(path) {
                Ok(file) => file.size(),
                Err(err) => {
                    extraction.warning =
                        Some(format!("EPUB chapter {n} resource unavailable: {err}"));
                    return Ok(extraction);
                }
            };
            let total_markup = extraction
                .consumed_markup_bytes
                .checked_add(markup_size)
                .context("EPUB markup budget overflow")?;
            if total_markup > max_markup_bytes {
                extraction.next_chapter = Some(n);
                extraction.warning=Some(format!("EPUB chapter projection incomplete: chapter {n} exceeds remaining uncompressed markup work budget"));
                return Ok(extraction);
            }
            // Count attempted parse work even if a later malformed resource
            // or output-size violation prevents publishing this chapter.
            extraction.consumed_markup_bytes = total_markup;
            let chapter = match self.read_chapter(n) {
                Ok(chapter) => chapter,
                Err(err) => {
                    extraction.warning =
                        Some(format!("EPUB chapter {n} could not be projected: {err}"));
                    return Ok(extraction);
                }
            };
            let cost = chapter
                .text
                .len()
                .checked_add(chapter.path.len())
                .and_then(|n| n.checked_add(64))
                .context("EPUB chapter index cost overflow")?;
            let total = extraction
                .consumed_bytes
                .checked_add(cost)
                .context("EPUB chapter index budget overflow")?;
            if total > max_bytes {
                extraction.next_chapter = Some(n);
                extraction.warning=Some(format!("EPUB chapter projection incomplete: chapter {n} exceeds remaining aggregate byte budget"));
                return Ok(extraction);
            }
            extraction.chapters.push(EpubIndexChapter {
                chapter: n,
                path: chapter.path,
                text: chapter.text,
            });
            extraction.consumed_bytes = total;
        }
        extraction.complete = true;
        Ok(extraction)
    }
    pub fn read_all(self) -> Result<EpubPublication> {
        self.read_all_with_progress(|_, _| Ok(()))
    }
    /// Callback runs before the first chapter and after each fully parsed
    /// chapter. It may return an error to cancel between chapters. No partial
    /// publication is returned or persisted. Budget includes repeated
    /// metadata/heading/path strings as well as visible text.
    pub fn read_all_with_progress(
        mut self,
        mut progress: impl FnMut(u32, u32) -> Result<()>,
    ) -> Result<EpubPublication> {
        let count = self.chapter_count();
        progress(0, count)?;
        let mut chapters = Vec::with_capacity(count as usize);
        let mut total = 0usize;
        for n in 1..=count {
            let chapter = self.read_chapter(n)?;
            let mut bytes = chapter
                .text
                .len()
                .saturating_add(chapter.path.len())
                .saturating_add(chapter.title.as_ref().map_or(0, String::len));
            for heading in &chapter.headings {
                bytes = bytes
                    .saturating_add(heading.text.len())
                    .saturating_add(std::mem::size_of::<Heading>());
            }
            total = total.checked_add(bytes).context("EPUB text overflow")?;
            ensure!(total <= MAX_BOOK_TEXT, "EPUB text exceeds document budget");
            chapters.push(chapter);
            progress(n, count)?;
        }
        Ok(EpubPublication {
            metadata: self.metadata,
            chapters,
        })
    }
}
pub fn read_epub(path: &Path) -> Result<EpubPublication> {
    EpubReader::open(path)?.read_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};
    #[test]
    fn html_safe_text() {
        let html=br#"<html lang="zh"><head><title>A research</title><meta name="citation_author" content="Researcher"><meta name="citation_doi" content="10.0000/x"></head><body><h1>Heading</h1><p>Visible <b>text</b></p><script>alert('hidden')</script><div hidden>Hide me</div><iframe src="https://test.invalid">hidden frame</iframe></body></html>"#;
        let view = parse_html(html).unwrap();
        assert_eq!(view.metadata.title.as_deref(), Some("A research"));
        assert_eq!(view.metadata.creators, vec!["Researcher"]);
        assert!(
            view.text.contains("Visible text")
                && !view.text.contains("alert")
                && !view.text.contains("Hide me")
        );
        assert_eq!(view.headings[0].text, "Heading");
    }
    fn make_epub(path: &Path, href: &str, encrypted: bool, skip_second: bool) {
        let file = File::create(path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        let package = format!(
            r#"<package xmlns="http://www.idpf.org/2007/opf" xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata><dc:title>Book</dc:title><dc:creator>Author</dc:creator></metadata><manifest><item id="c2" href="chapter2.xhtml" media-type="application/xhtml+xml"/><item id="c1" href="{href}" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#
        );
        for (name, value) in [
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            ),
            ("OPS/book.opf", &package),
            (
                "OPS/chapter1.xhtml",
                "<html><body><h1>First</h1><p>One</p></body></html>",
            ),
            (
                "OPS/chapter2.xhtml",
                "<html><body><h1>Second</h1><p>Two</p></body></html>",
            ),
        ] {
            if skip_second && name == "OPS/chapter2.xhtml" {
                continue;
            }
            zip.start_file(name, opts).unwrap();
            zip.write_all(value.as_bytes()).unwrap();
        }
        if encrypted {
            zip.start_file("META-INF/encryption.xml", opts).unwrap();
            zip.write_all(b"<encryption/>").unwrap();
        }
        zip.finish().unwrap();
    }
    #[test]
    fn bounded_zip_preflight_and_valid_small_zip64_epub() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("normal.epub");
        make_epub(&path, "chapter1.xhtml", false, false);
        let bytes = std::fs::read(&path).unwrap();
        let pos = bytes.windows(4).rposition(|s| s == b"PK\x05\x06").unwrap();
        let eocd = &bytes[pos..];
        let count = u16::from_le_bytes(eocd[10..12].try_into().unwrap()) as u64;
        let size = u32::from_le_bytes(eocd[12..16].try_into().unwrap()) as u64;
        let offset = u32::from_le_bytes(eocd[16..20].try_into().unwrap()) as u64;
        let mut attacked = bytes.clone();
        // A forged large EOCD count must fail before ZipArchive inventory allocation.
        attacked[pos + 8..pos + 10].copy_from_slice(&30_001u16.to_le_bytes());
        attacked[pos + 10..pos + 12].copy_from_slice(&30_001u16.to_le_bytes());
        let bad = t.path().join("count.epub");
        std::fs::write(&bad, attacked).unwrap();
        assert!(EpubReader::open(&bad).is_err());
        let mut z64 = bytes[..pos].to_vec();
        z64.extend_from_slice(b"PK\x06\x06");
        z64.extend_from_slice(&44u64.to_le_bytes());
        z64.extend_from_slice(&45u16.to_le_bytes());
        z64.extend_from_slice(&45u16.to_le_bytes());
        z64.extend_from_slice(&0u32.to_le_bytes());
        z64.extend_from_slice(&0u32.to_le_bytes());
        z64.extend_from_slice(&count.to_le_bytes());
        z64.extend_from_slice(&count.to_le_bytes());
        z64.extend_from_slice(&size.to_le_bytes());
        z64.extend_from_slice(&offset.to_le_bytes());
        z64.extend_from_slice(b"PK\x06\x07");
        z64.extend_from_slice(&0u32.to_le_bytes());
        z64.extend_from_slice(&(pos as u64).to_le_bytes());
        z64.extend_from_slice(&1u32.to_le_bytes());
        let mut end = eocd.to_vec();
        end[8..12].fill(0xff);
        end[12..20].fill(0xff);
        z64.extend_from_slice(&end);
        let zip64_path = t.path().join("valid-zip64.epub");
        std::fs::write(&zip64_path, &z64).unwrap();
        let read = EpubReader::open(&zip64_path)
            .unwrap()
            .extract_index_chapters(64 * 1024, 100)
            .unwrap();
        assert!(read.complete && read.chapters.len() == 2);
        assert_eq!(std::fs::read(&zip64_path).unwrap(), z64);
    }
    #[test]
    fn epub_ordered_spine_and_rejects_traversal() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("book.epub");
        make_epub(&path, "chapter1.xhtml", false, false);
        let reader = read_epub(&path).unwrap();
        assert_eq!(reader.metadata.title.as_deref(), Some("Book"));
        assert_eq!(reader.chapters.len(), 2);
        assert!(
            reader.chapters[0].text.contains("First") && reader.chapters[1].text.contains("Second")
        );
        let mut index = EpubReader::open(&path).unwrap();
        let complete = index.extract_index_chapters(64 * 1024, 100).unwrap();
        assert!(complete.complete && complete.warning.is_none());
        assert_eq!(complete.chapters.len(), 2);
        assert_eq!(complete.chapters[0].chapter, 1);
        assert_eq!(complete.chapters[0].path, "OPS/chapter1.xhtml");
        assert!(complete.chapters[0].text.contains("First"));
        let first_only = index.extract_index_chapters(64 * 1024, 1).unwrap();
        assert!(!first_only.complete && first_only.warning.is_some());
        assert_eq!(first_only.chapters.len(), 1);
        let exact_budget = index
            .extract_index_chapters(first_only.consumed_bytes, 100)
            .unwrap();
        assert!(!exact_budget.complete && exact_budget.warning.is_some());
        assert_eq!(exact_budget.chapters, first_only.chapters);
        assert!(index
            .extract_index_chapters(0, 100)
            .unwrap()
            .chapters
            .is_empty());
        let markup_limited = index
            .extract_index_chapters_with_markup_budget(
                64 * 1024,
                100,
                first_only.consumed_markup_bytes,
            )
            .unwrap();
        assert!(!markup_limited.complete && markup_limited.warning.is_some());
        assert_eq!(markup_limited.chapters, first_only.chapters);
        assert_eq!(
            markup_limited.consumed_markup_bytes,
            first_only.consumed_markup_bytes
        );
        let missing = t.path().join("missing-chapter.epub");
        make_epub(&missing, "chapter1.xhtml", false, true);
        let partial = EpubReader::open(&missing)
            .unwrap()
            .extract_index_chapters(64 * 1024, 100)
            .unwrap();
        assert!(!partial.complete && partial.warning.as_deref().unwrap().contains("chapter 2"));
        assert_eq!(partial.chapters, first_only.chapters);
        let mut progress = Vec::new();
        let cancelled = EpubReader::open(&path)
            .unwrap()
            .read_all_with_progress(|n, total| {
                progress.push((n, total));
                ensure!(n < 1, "cancel requested");
                Ok(())
            });
        assert!(cancelled.is_err());
        assert_eq!(progress, vec![(0, 2), (1, 2)]);
        assert_eq!(read_epub(&path).unwrap(), reader);
        let bad = t.path().join("bad.epub");
        make_epub(&bad, "../../escape.xhtml", false, false);
        assert!(read_epub(&bad).is_err());
        let bad = t.path().join("encrypted.epub");
        make_epub(&bad, "chapter1.xhtml", true, false);
        assert!(read_epub(&bad).is_err());
    }
}

#[path = "publication_layout.rs"]
mod layout;
pub use layout::*;

#[path = "publication_navigation.rs"]
mod navigation;
pub use navigation::*;

mod html_index;
pub use html_index::*;

mod markdown_layout;
pub use markdown_layout::*;

mod html_semantic_stream;
pub use html_semantic_stream::*;

mod caption_index;
pub use caption_index::*;

// Explicit owner-selected decoding (not an inferred source encoding).
pub mod text_encoding;
