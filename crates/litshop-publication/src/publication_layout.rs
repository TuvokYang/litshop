//! Native semantic layout, without active content/CSS/network/webview.
use super::*;
use ego_tree::iter::Edge;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicationLayout {
    pub metadata: PublicationMetadata,
    pub blocks: Vec<LayoutBlock>,
    /// Exact visible fragment IDs mapped to a native block's zero-based
    /// ordinal. Duplicate IDs and non-rendered destinations are excluded.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fragment_targets: std::collections::BTreeMap<String, usize>,
}
impl PublicationLayout {
    /// Resolve a literal fragment within this exact chapter/document.
    /// No network, guessing, case folding or first-match duplicate selection.
    pub fn resolve_fragment(&self, fragment: &str) -> Option<usize> {
        let fragment = fragment.strip_prefix('#').unwrap_or(fragment);
        self.fragment_targets
            .get(fragment)
            .copied()
            .filter(|i| *i < self.blocks.len())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LayoutBlock {
    pub kind: LayoutKind,
    pub anchor: Option<String>,
    pub runs: Vec<LayoutRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub table_cells: Vec<LayoutCell>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LayoutCell {
    pub text: String,
    pub header: bool,
    pub col_span: u16,
    pub row_span: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayoutKind {
    Paragraph,
    Heading {
        level: u8,
    },
    Quote,
    Code,
    ListItem {
        ordered: bool,
    },
    TableRow,
    Image {
        resource: String,
        alt: String,
    },
    Formula {
        expression: String,
        notation: String,
    },
    Media {
        resource: String,
        media_type: String,
        label: String,
    },
    Divider,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LayoutRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<String>,
}
#[derive(Debug, Clone)]
pub struct PublicationImage {
    pub media_type: String,
    pub bytes: Vec<u8>,
}
fn local_uri(base: &str, href: &str) -> Option<String> {
    if href.len() > 8192 || href.chars().any(char::is_control) {
        return None;
    }
    if href.starts_with('#') {
        return Some(href.into());
    }
    let (path, fragment) = href
        .split_once('#')
        .map_or((href, None), |(p, f)| (p, Some(f)));
    let mut result = resolve_href(base, path).ok()?;
    if let Some(f) = fragment {
        result.push('#');
        result.push_str(f);
    }
    Some(result)
}
fn anchor(e: &scraper::node::Element) -> Option<String> {
    e.attr("id")
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .map(str::to_owned)
}
fn kind(name: &str, ordered: bool) -> Option<LayoutKind> {
    Some(match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => LayoutKind::Heading {
            level: name.as_bytes()[1] - b'0',
        },
        "blockquote" => LayoutKind::Quote,
        "pre" => LayoutKind::Code,
        "li" => LayoutKind::ListItem { ordered },
        "tr" => LayoutKind::TableRow,
        "p" | "div" | "section" | "article" | "main" | "dd" | "dt" => LayoutKind::Paragraph,
        _ => return None,
    })
}
fn new_block(kind: LayoutKind, anchor: Option<String>) -> LayoutBlock {
    LayoutBlock {
        kind,
        anchor,
        runs: vec![],
        table_cells: vec![],
    }
}
fn flush(out: &mut Vec<LayoutBlock>, current: &mut LayoutBlock) -> Result<()> {
    if current.runs.iter().any(|r| !r.text.trim().is_empty())
        || !current.table_cells.is_empty()
        || matches!(
            current.kind,
            LayoutKind::Image { .. }
                | LayoutKind::Formula { .. }
                | LayoutKind::Media { .. }
                | LayoutKind::Divider
        )
    {
        ensure!(out.len() < 100_000, "layout block count exceeds limit");
        out.push(std::mem::replace(
            current,
            new_block(LayoutKind::Paragraph, None),
        ));
    } else {
        current.runs.clear();
    }
    Ok(())
}
fn append(current: &mut LayoutBlock, mut run: LayoutRun) {
    if run.text.is_empty() {
        return;
    }
    if let Some(last) = current.runs.last_mut() {
        if !run.code && last.text.ends_with(' ') && run.text.starts_with(' ') {
            run.text.remove(0);
        }
        if last.bold == run.bold
            && last.italic == run.italic
            && last.code == run.code
            && last.link == run.link
        {
            last.text.push_str(&run.text);
            return;
        }
    } else if !run.code {
        run.text = run.text.trim_start_matches(' ').into();
    }
    current.runs.push(run);
}
fn span(e: ElementRef<'_>, name: &str) -> u16 {
    e.attr(name)
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|n| *n > 0 && *n <= 1000)
        .unwrap_or(1)
}
fn table_row(el: ElementRef<'_>) -> Result<LayoutBlock> {
    let mut block = new_block(LayoutKind::TableRow, anchor(el.value()));
    for cell in el
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|c| matches!(c.value().name(), "td" | "th") && !excluded(c.value()))
    {
        ensure!(
            block.table_cells.len() < 1000,
            "table row cell budget exceeded"
        );
        let text = text_view(cell);
        ensure!(text.len() <= 1024 * 1024, "table cell text exceeds limit");
        let header = cell.value().name() == "th";
        if !block.table_cells.is_empty() {
            append(
                &mut block,
                LayoutRun {
                    text: "  |  ".into(),
                    bold: false,
                    italic: false,
                    code: false,
                    link: None,
                },
            );
        }
        append(
            &mut block,
            LayoutRun {
                text: text.clone(),
                bold: header,
                italic: false,
                code: false,
                link: None,
            },
        );
        block.table_cells.push(LayoutCell {
            text,
            header,
            col_span: span(cell, "colspan"),
            row_span: span(cell, "rowspan"),
        });
    }
    Ok(block)
}
fn math_text(el: ElementRef<'_>, depth: u8, budget: &mut usize) -> Result<String> {
    ensure!(
        depth <= 32 && *budget > 0,
        "MathML depth/node budget exceeded"
    );
    *budget -= 1;
    let name = el.value().name();
    if excluded(el.value()) || matches!(name, "annotation" | "annotation-xml") {
        return Ok(String::new());
    }
    if matches!(name, "mi" | "mn" | "mo" | "mtext" | "ms") {
        return Ok(clean_text(&text_view(el)));
    }
    let mut children = vec![];
    for c in el.children().filter_map(ElementRef::wrap) {
        children.push(math_text(c, depth + 1, budget)?);
    }
    let get = |i: usize| children.get(i).map(String::as_str).unwrap_or("");
    let expression = match name {
        "mfrac" if children.len() == 2 => format!("({})/({})", get(0), get(1)),
        "msup" if children.len() == 2 => format!("{}^({})", get(0), get(1)),
        "msub" if children.len() == 2 => format!("{}_({})", get(0), get(1)),
        "msubsup" if children.len() == 3 => format!("{}_({})^({})", get(0), get(1), get(2)),
        "msqrt" => format!("sqrt({})", children.join(" ")),
        "mroot" if children.len() == 2 => format!("root[{}]({})", get(1), get(0)),
        "munder" if children.len() == 2 => format!("{} under({})", get(0), get(1)),
        "mover" if children.len() == 2 => format!("{} over({})", get(0), get(1)),
        "munderover" if children.len() == 3 => {
            format!("{} under({}) over({})", get(0), get(1), get(2))
        }
        _ => children
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    };
    ensure!(
        expression.len() <= 64 * 1024,
        "MathML expression exceeds limit"
    );
    Ok(expression)
}
fn formula(el: ElementRef<'_>) -> Result<LayoutBlock> {
    let mut expression = None;
    for a in el.select(&selector("annotation")?).take(100) {
        if a.descendants()
            .skip(1)
            .any(|n| n.value().as_element().is_some_and(excluded))
        {
            continue;
        }
        if a.attr("hidden").is_some()
            || a.attr("aria-hidden")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
            || a.attr("style").is_some_and(inline_hidden)
        {
            continue;
        }
        if a.attr("encoding").is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "application/x-tex" | "text/latex"
            )
        }) {
            let t = a.text().collect::<String>();
            ensure!(t.len() <= 64 * 1024, "formula source too large");
            expression = Some(t);
            break;
        }
    }
    let (expression, notation) = match expression {
        Some(t) => (t, "tex-source"),
        None => (math_text(el, 0, &mut 20_000)?, "mathml-linear"),
    };
    let mut block = new_block(
        LayoutKind::Formula {
            expression: expression.clone(),
            notation: notation.into(),
        },
        anchor(el.value()),
    );
    block.runs.push(LayoutRun {
        text: expression,
        bold: false,
        italic: false,
        code: true,
        link: None,
    });
    Ok(block)
}
fn media_type(path: &str) -> Option<&'static str> {
    let extension = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "m4a" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "ogv" => "video/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        _ => return None,
    })
}
fn media_block(el: ElementRef<'_>, base: &str) -> Result<Option<LayoutBlock>> {
    let source = |resource: &str| {
        local_uri(base, resource)
            .filter(|p| !p.contains('#'))
            .and_then(|p| media_type(&p).map(|m| (p, m)))
    };
    let candidate = el.attr("src").and_then(source).or_else(|| {
        el.children()
            .filter_map(ElementRef::wrap)
            .filter(|c| c.value().name() == "source" && !excluded(c.value()))
            .find_map(|c| c.attr("src").and_then(source))
    });
    let Some((resource, media_type)) = candidate else {
        return Ok(None);
    };
    let label = el
        .attr("aria-label")
        .or_else(|| el.attr("title"))
        .map(str::to_owned)
        .unwrap_or_else(|| text_view(el));
    ensure!(label.len() <= 64 * 1024, "media label exceeds limit");
    Ok(Some(new_block(
        LayoutKind::Media {
            resource,
            media_type: media_type.into(),
            label,
        },
        anchor(el.value()),
    )))
}
/// Base is the document path inside an authorized folder/archive, not a URL.
pub fn parse_html_layout(bytes: &[u8], base: &str) -> Result<PublicationLayout> {
    zip_name(base)?;
    layout_from_tree(snapshot::tree_from_bytes(bytes)?, base)
}

pub(super) fn layout_from_tree(doc: Html, base: &str) -> Result<PublicationLayout> {
    let mut metadata = metadata_from_html(&doc)?;
    let mut blocks = vec![];
    let mut current = new_block(LayoutKind::Paragraph, None);
    let mut targets = std::collections::BTreeMap::<String, Option<usize>>::new();
    let mut remember = |e: &scraper::node::Element, index: usize| -> Result<()> {
        if let Some(id) = anchor(e).or_else(|| {
            (e.name() == "a")
                .then(|| e.attr("name"))
                .flatten()
                .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
                .map(str::to_owned)
        }) {
            targets
                .entry(id)
                .and_modify(|old| *old = None)
                .or_insert(Some(index));
            ensure!(
                targets.len() <= 100_000,
                "HTML fragment target budget exceeded"
            );
        }
        Ok(())
    };
    let mut visits = 0usize;
    let mut hidden = 0usize;
    let mut skip_depth = 0usize;
    let mut bold = 0usize;
    let mut italic = 0usize;
    let mut code = 0usize;
    let mut kinds = Vec::<LayoutKind>::new();
    let mut links = Vec::<Option<String>>::new();
    let mut ordered = vec![];
    for edge in doc.root_element().traverse() {
        visits += 1;
        ensure!(
            visits <= MAX_XML_NODES as usize * 4,
            "HTML layout node budget exceeded"
        );
        if skip_depth > 0 {
            match edge {
                Edge::Open(_) => skip_depth += 1,
                Edge::Close(_) => skip_depth -= 1,
            }
            continue;
        }
        match edge {
            Edge::Open(node) => {
                if let Some(e) = node.value().as_element() {
                    if excluded(e) {
                        hidden += 1;
                    }
                    if hidden > 0 {
                        continue;
                    }
                    let name = e.name();
                    if matches!(name, "tr" | "math" | "audio" | "video") {
                        if let Some(el) = ElementRef::wrap(node) {
                            let special = match name {
                                "tr" => Some(table_row(el)?),
                                "math" => Some(formula(el)?),
                                _ => media_block(el, base)?,
                            };
                            if let Some(block) = special {
                                flush(&mut blocks, &mut current)?;
                                // Special native rows/formulas/media collapse
                                // descendants into one block. Include visible
                                // descendant IDs in that single destination.
                                let mut suppressed = 0usize;
                                for descendant in el.traverse() {
                                    match descendant {
                                        Edge::Open(node) => {
                                            if let Some(e) = node.value().as_element() {
                                                if excluded(e) {
                                                    suppressed += 1;
                                                }
                                                if suppressed == 0 {
                                                    remember(e, blocks.len())?;
                                                }
                                            }
                                        }
                                        Edge::Close(node) => {
                                            if node.value().as_element().is_some_and(excluded) {
                                                suppressed = suppressed.saturating_sub(1);
                                            }
                                        }
                                    }
                                }
                                current = block;
                                flush(&mut blocks, &mut current)?;
                                current = new_block(
                                    kinds.last().cloned().unwrap_or(LayoutKind::Paragraph),
                                    None,
                                );
                                skip_depth = 1;
                                continue;
                            }
                        }
                    }
                    match name {
                        "strong" | "b" | "th" => bold += 1,
                        "em" | "i" => italic += 1,
                        "code" | "pre" => code += 1,
                        "ul" => ordered.push(false),
                        "ol" => ordered.push(true),
                        "a" => links.push(e.attr("href").and_then(|v| local_uri(base, v))),
                        _ => {}
                    }
                    if let Some(mut k) = kind(name, ordered.last().copied().unwrap_or(false)) {
                        if k == LayoutKind::Paragraph {
                            if let Some(
                                parent @ (LayoutKind::Quote | LayoutKind::ListItem { .. }),
                            ) = kinds.last()
                            {
                                k = parent.clone();
                            }
                        }
                        flush(&mut blocks, &mut current)?;
                        current = new_block(k.clone(), anchor(e));
                        remember(e, blocks.len())?;
                        kinds.push(k);
                    } else if name == "img" {
                        let alt = e.attr("alt").unwrap_or("").to_owned();
                        if let Some(resource) = e
                            .attr("src")
                            .and_then(|v| local_uri(base, v))
                            .filter(|p| !p.contains('#'))
                        {
                            flush(&mut blocks, &mut current)?;
                            remember(e, blocks.len())?;
                            current = new_block(LayoutKind::Image { resource, alt }, anchor(e));
                            flush(&mut blocks, &mut current)?;
                            current = new_block(
                                kinds.last().cloned().unwrap_or(LayoutKind::Paragraph),
                                None,
                            );
                        } else {
                            remember(e, blocks.len())?;
                            append(
                                &mut current,
                                LayoutRun {
                                    text: alt,
                                    bold: false,
                                    italic: false,
                                    code: false,
                                    link: None,
                                },
                            );
                        }
                    } else if name == "hr" {
                        flush(&mut blocks, &mut current)?;
                        remember(e, blocks.len())?;
                        current = new_block(LayoutKind::Divider, anchor(e));
                        flush(&mut blocks, &mut current)?;
                        current =
                            new_block(kinds.last().cloned().unwrap_or(LayoutKind::Paragraph), None);
                    } else if name == "br"
                        || matches!(name, "td" | "th") && !current.runs.is_empty()
                    {
                        remember(e, blocks.len())?;
                        append(
                            &mut current,
                            LayoutRun {
                                text: if name == "br" { "\n" } else { "  |  " }.into(),
                                bold: false,
                                italic: false,
                                code: false,
                                link: None,
                            },
                        );
                    } else {
                        remember(e, blocks.len())?;
                    }
                } else if hidden == 0 {
                    if let Some(t) = node.value().as_text() {
                        let text = if code > 0 {
                            t.to_string()
                        } else {
                            let mut s = clean_text(t);
                            if t.starts_with(char::is_whitespace) {
                                s.insert(0, ' ');
                            }
                            if t.ends_with(char::is_whitespace) && !s.ends_with(' ') {
                                s.push(' ');
                            }
                            s
                        };
                        append(
                            &mut current,
                            LayoutRun {
                                text,
                                bold: bold > 0,
                                italic: italic > 0,
                                code: code > 0,
                                link: links.last().cloned().flatten(),
                            },
                        );
                    }
                }
            }
            Edge::Close(node) => {
                if let Some(e) = node.value().as_element() {
                    if hidden > 0 {
                        if excluded(e) {
                            hidden -= 1;
                        }
                        continue;
                    }
                    let name = e.name();
                    if kind(name, false).is_some() {
                        flush(&mut blocks, &mut current)?;
                        kinds.pop();
                        current =
                            new_block(kinds.last().cloned().unwrap_or(LayoutKind::Paragraph), None);
                    }
                    match name {
                        "strong" | "b" | "th" => bold = bold.saturating_sub(1),
                        "em" | "i" => italic = italic.saturating_sub(1),
                        "code" | "pre" => code = code.saturating_sub(1),
                        "ul" | "ol" => {
                            ordered.pop();
                        }
                        "a" => {
                            links.pop();
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    flush(&mut blocks, &mut current)?;
    let fragment_targets = targets
        .into_iter()
        .filter_map(|(id, index)| index.filter(|i| *i < blocks.len()).map(|i| (id, i)))
        .collect();
    if metadata.title.is_none() {
        metadata.title = blocks.iter().find_map(|b| {
            matches!(b.kind, LayoutKind::Heading { .. })
                .then(|| {
                    nonempty(clean_text(
                        &b.runs.iter().map(|r| r.text.as_str()).collect::<String>(),
                    ))
                })
                .flatten()
        });
    }
    Ok(PublicationLayout {
        metadata,
        blocks,
        fragment_targets,
    })
}
pub fn read_html_layout(path: &Path) -> Result<PublicationLayout> {
    let base = path.file_name().and_then(|s| s.to_str()).context("HTML filename is not UTF-8")?;
    zip_name(base)?;
    layout_from_tree(snapshot::tree_from_file(path)?, base)
}
/// Actual attachment reader outcome. The native layout remains the default
/// (including bounded large inline-media projections). Only its precise
/// semantic-markup ceiling selects the strict verified streaming fallback.
pub enum HtmlReaderLayout{Native(PublicationLayout),Stream(VerifiedHtmlPages)}
struct DigestReader<'a>{file:&'a mut File,digest:sha2::Sha256,bytes:u64,current:&'a dyn Fn()->bool,text_status:SourceTextScan}
impl Read for DigestReader<'_>{
    fn read(&mut self,out:&mut [u8])->std::io::Result<usize>{
        use sha2::Digest;
        if !(self.current)(){return Err(std::io::Error::other("HTML reader cancelled"));}
        let n=self.file.read(out)?;self.digest.update(&out[..n]);self.text_status.update(&out[..n]);self.bytes+=n as u64;Ok(n)
    }
}
pub fn read_html_for_reader(path:&Path,expected_bytes:u64,expected_sha:&str,current:&dyn Fn()->bool)->Result<HtmlReaderLayout>{
    Ok(read_html_for_reader_with_text_status(path,expected_bytes,expected_sha,current)?.0)
}
/// Metadata comes from the same authoritative digest pass, never a second
/// file scan or the parser's normalized/decoded rendering text.
pub fn read_html_for_reader_with_text_status(path:&Path,expected_bytes:u64,expected_sha:&str,current:&dyn Fn()->bool)->Result<(HtmlReaderLayout,SourceTextStatus)>{
    use sha2::{Digest,Sha256};
    ensure!(current(),"HTML reader cancelled");
    ensure!(expected_sha.len()==64&&expected_sha.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),"Invalid HTML attachment SHA256");
    let base=path.file_name().and_then(|s|s.to_str()).context("HTML filename is not UTF-8")?;zip_name(base)?;
    let (mut file,stamp)=html_semantic_stream::open_source(path,expected_bytes)?;
    let mut input=DigestReader{file:&mut file,digest:Sha256::new(),bytes:0,current,text_status:SourceTextScan::default()};
    let projected=snapshot::project(&mut input,expected_bytes,MAX_MARKUP as u64)?;
    let count=input.bytes;let sha=format!("{:x}",input.digest.finalize());let text_status=input.text_status.finish();
    ensure!(current(),"HTML reader cancelled");
    match projected{
        snapshot::Projection::Ready(projected)=>{
            ensure!(count==expected_bytes&&sha==expected_sha,"HTML attachment checksum mismatch");
            stamp.check(&file.metadata()?)?;
            let layout=layout_from_tree(projected.tree()?,base)?;
            stamp.check(&file.metadata()?)?;stamp.check(&std::fs::symlink_metadata(path)?)?;
            ensure!(!layout.blocks.is_empty()&&current(),"No visible static HTML content or reader cancelled");
            ensure!(text_status.bytes()==expected_bytes,"HTML text metadata byte coverage mismatch");
            Ok((HtmlReaderLayout::Native(layout),text_status))
        }
        snapshot::Projection::Unsupported(reason) if reason==snapshot::SEMANTIC_MARKUP_LIMIT=>{
            // No other parse, I/O, cancellation or identity error becomes a
            // "partial success". This path rechecks the entire original SHA.
            drop(file);let pages=VerifiedHtmlPages::build(path,expected_bytes,expected_sha,current)?;
            let text_status=pages.source_text_status().clone();Ok((HtmlReaderLayout::Stream(pages),text_status))
        }
        snapshot::Projection::Unsupported(reason)=>anyhow::bail!(reason),
        snapshot::Projection::Budget=>anyhow::bail!("HTML native projection budget exceeded"),
    }
}
fn raster_image(bytes: Vec<u8>) -> Result<PublicationImage> {
    let (media, w, h) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ensure!(
            bytes.len() >= 24 && &bytes[12..16] == b"IHDR",
            "invalid PNG"
        );
        (
            "image/png",
            u32::from_be_bytes(bytes[16..20].try_into()?),
            u32::from_be_bytes(bytes[20..24].try_into()?),
        )
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        let mut pos = 2;
        let mut dims = None;
        while pos + 4 <= bytes.len() {
            ensure!(bytes[pos] == 0xff, "invalid JPEG marker");
            pos += 1;
            while pos < bytes.len() && bytes[pos] == 0xff {
                pos += 1
            }
            if pos >= bytes.len() {
                break;
            }
            let marker = bytes[pos];
            pos += 1;
            if marker == 0xda || marker == 0xd9 {
                break;
            }
            if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
                continue;
            }
            ensure!(pos + 2 <= bytes.len(), "invalid JPEG");
            let n = u16::from_be_bytes(bytes[pos..pos + 2].try_into()?) as usize;
            ensure!(n >= 2 && pos + n <= bytes.len(), "invalid JPEG segment");
            if matches!(
                marker,
                0xc0 | 0xc1
                    | 0xc2
                    | 0xc3
                    | 0xc5
                    | 0xc6
                    | 0xc7
                    | 0xc9
                    | 0xca
                    | 0xcb
                    | 0xcd
                    | 0xce
                    | 0xcf
            ) {
                ensure!(n >= 7, "invalid JPEG dimensions");
                dims = Some((
                    u16::from_be_bytes(bytes[pos + 5..pos + 7].try_into()?) as u32,
                    u16::from_be_bytes(bytes[pos + 3..pos + 5].try_into()?) as u32,
                ));
                break;
            }
            pos += n;
        }
        let (w, h) = dims.context("JPEG has no frame dimensions")?;
        ("image/jpeg", w, h)
    } else {
        anyhow::bail!("only PNG and JPEG raster resources supported")
    };
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 24_000_000,
        "image pixel budget exceeded"
    );
    Ok(PublicationImage {
        media_type: media.into(),
        bytes,
    })
}
/// Explicit caller-approved resource root; no automatic arbitrary path reads.
pub fn read_html_image(
    document: &Path,
    approved_root: &Path,
    resource: &str,
) -> Result<PublicationImage> {
    zip_name(resource)?;
    let root = approved_root.canonicalize()?;
    let document = document.canonicalize()?;
    ensure!(
        document.starts_with(&root),
        "HTML outside authorized resource root"
    );
    let path = document
        .parent()
        .context("HTML has no parent")?
        .join(resource)
        .canonicalize()?;
    ensure!(
        path.starts_with(root) && std::fs::metadata(&path)?.is_file(),
        "HTML resource outside authorized root"
    );
    let mut bytes = vec![];
    File::open(path)?
        .take(MAX_MARKUP as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_MARKUP, "image resource exceeds budget");
    raster_image(bytes)
}
impl EpubReader {
    pub fn read_chapter_layout(&mut self, chapter: u32) -> Result<PublicationLayout> {
        ensure!(
            chapter > 0 && chapter <= self.chapter_count(),
            "EPUB chapter out of range"
        );
        let path = self.spine[(chapter - 1) as usize].path.clone();
        parse_html_layout(&read_zip(&mut self.archive, &path)?, &path)
    }
    pub fn read_image(&mut self, resource: &str) -> Result<PublicationImage> {
        let media = self
            .resource_types
            .get(resource)
            .context("resource not in EPUB package manifest")?;
        ensure!(
            matches!(media.as_str(), "image/png" | "image/jpeg"),
            "unsupported EPUB resource MIME"
        );
        let image = raster_image(read_zip(&mut self.archive, resource)?)?;
        ensure!(&image.media_type == media, "EPUB resource MIME mismatch");
        Ok(image)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_visible_nested_fragments_without_ambiguous_duplicates() {
        let layout = parse_html_layout(
            br#"<html><body>
            <p id="intro">Before section</p>
            <section id="methods"><h2 id="title">Methods</h2>
            <p><span id="result">Evidence</span> and <a name="legacy">legacy</a>.</p>
            <table><tr><td id="cell">Cell</td></tr></table>
            <p id="duplicate">First</p><p id="duplicate">Second</p>
            <p hidden id="hidden">Invisible</p><script id="script">bad()</script>
            </section><span id="trailing"></span></body></html>"#,
            "chapter.xhtml",
        )
        .unwrap();
        let title = layout.resolve_fragment("title").unwrap();
        assert_eq!(layout.resolve_fragment("#methods"), Some(title));
        assert!(layout.resolve_fragment("intro").unwrap() < title);
        let result = layout.resolve_fragment("result").unwrap();
        assert_eq!(layout.resolve_fragment("legacy"), Some(result));
        assert!(result > title);
        let cell = layout.resolve_fragment("cell").unwrap();
        assert!(cell > result && layout.blocks[cell].kind == LayoutKind::TableRow);
        for missing in ["duplicate", "hidden", "script", "trailing", "METHODS"] {
            assert_eq!(layout.resolve_fragment(missing), None, "{missing}");
        }
    }
    #[test]
    fn typed_layout_and_inert_links() {
        let h=br#"<html><body><h2 id="sec">Heading</h2><p>A <b>bold</b> <i>italic</i> <a href="chapter.html#sec">go</a> <a href="https://example.com/">remote</a></p><script>bad</script><img src="../img/a.png" alt="diagram"><img src="https://example.com/a.png" alt="remoteimage"><blockquote>Quote</blockquote><ol><li>Item</li></ol></body></html>"#;
        let o = parse_html_layout(h, "text/chapter.html").unwrap();
        assert!(o
            .blocks
            .iter()
            .any(|b| b.kind == LayoutKind::Heading { level: 2 }
                && b.anchor.as_deref() == Some("sec")));
        assert!(o.blocks.iter().any(|b| b.kind
            == LayoutKind::Image {
                resource: "img/a.png".into(),
                alt: "diagram".into()
            }));
        let r = o
            .blocks
            .iter()
            .flat_map(|b| b.runs.iter())
            .collect::<Vec<_>>();
        assert!(r.iter().any(|r| r.bold && r.text.contains("bold")));
        assert!(r.iter().any(|r| r.italic && r.text.contains("italic")));
        assert!(r
            .iter()
            .any(|r| r.link.as_deref() == Some("text/chapter.html#sec")));
        assert!(
            r.iter()
                .all(|r| !r.text.contains("bad")
                    && !r.link.as_deref().unwrap_or("").contains("https"))
        );
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use std::io::Write;
    fn tiny_png() -> Vec<u8> {
        let mut out = vec![];
        {
            let mut enc = png::Encoder::new(&mut out, 2, 2);
            enc.set_color(png::ColorType::Rgb);
            let mut writer = enc.write_header().unwrap();
            writer
                .write_image_data(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255])
                .unwrap();
        }
        out
    }
    #[test]
    fn html_image_scope_and_epub_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("approved");
        std::fs::create_dir(&root).unwrap();
        let page = root.join("page.html");
        let png = tiny_png();
        std::fs::write(&page, b"<img src='diagram.png'>").unwrap();
        std::fs::write(root.join("diagram.png"), &png).unwrap();
        assert_eq!(
            read_html_image(&page, &root, "diagram.png").unwrap().bytes,
            png
        );
        assert!(read_html_image(&page, &root, "../outside.png").is_err());
        assert!(read_html_image(&page, &root, "https://invalid/a.png").is_err());
        std::fs::write(root.join("bad.svg"), b"<svg></svg>").unwrap();
        assert!(read_html_image(&page, &root, "bad.svg").is_err());
        #[cfg(unix)]
        {
            std::fs::write(temp.path().join("outside.png"), &png).unwrap();
            std::os::unix::fs::symlink(temp.path().join("outside.png"), root.join("link.png"))
                .unwrap();
            assert!(read_html_image(&page, &root, "link.png").is_err());
        }
        // Self-authored tiny container-header fixture for extraction/scope
        // integrity only; actual video decode is tested by native libmpv.
        let media = b"\x00\x00\x00\x18ftypisom\x00\x00\x00\x00isommp42";
        std::fs::write(root.join("clip.mp4"), media).unwrap();
        assert_eq!(
            resolve_html_media(&page, &root, "clip.mp4").unwrap(),
            root.join("clip.mp4").canonicalize().unwrap()
        );
        assert!(resolve_html_media(&page, &root, "../clip.mp4").is_err());
        let book = temp.path().join("book.epub");
        let mut zip = zip::ZipWriter::new(File::create(&book).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (name,bytes) in [
            ("mimetype",b"application/epub+zip".as_slice()),
            ("META-INF/container.xml",br#"<container><rootfiles><rootfile full-path="OPS/book.opf"/></rootfiles></container>"#),
            ("OPS/book.opf",br#"<package><metadata><title>Study</title></metadata><manifest><item id="c" href="chapter.xhtml" media-type="application/xhtml+xml"/><item id="i" href="diagram.png" media-type="image/png"/><item id="m" href="clip.mp4" media-type="video/mp4"/></manifest><spine><itemref idref="c"/></spine></package>"#),
            ("OPS/chapter.xhtml",br#"<html><body><h1>Chapter</h1><img src="diagram.png"/><video src="clip.mp4"/></body></html>"#),
            ("OPS/diagram.png",&png),("OPS/unlisted.png",&png),("OPS/clip.mp4",media.as_slice()),("OPS/unlisted.mp4",media.as_slice())
        ]{zip.start_file(name,opts).unwrap();zip.write_all(bytes).unwrap();}
        zip.finish().unwrap();
        let mut reader = EpubReader::open(&book).unwrap();
        let layout = reader.read_chapter_layout(1).unwrap();
        assert!(layout.blocks.iter().any(
            |b| matches!(&b.kind,LayoutKind::Image{resource,..} if resource=="OPS/diagram.png")
        ));
        assert_eq!(reader.read_image("OPS/diagram.png").unwrap().bytes, png);
        assert!(reader.read_image("OPS/unlisted.png").is_err());
        let output = temp.path().join("extracted.mp4");
        let report = reader.extract_media("OPS/clip.mp4", &output).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), media);
        use sha2::{Digest, Sha256};
        assert_eq!(report.sha256, format!("{:x}", Sha256::digest(media)));
        assert!(reader.extract_media("OPS/clip.mp4", &output).is_err());
        assert!(reader
            .extract_media("OPS/unlisted.mp4", &temp.path().join("bad.mp4"))
            .is_err());
        assert!(reader
            .extract_media("OPS/clip.mp4", &temp.path().join("wrong.mp3"))
            .is_err());
    }
}

/// Resolve explicitly selected offline media within a caller-approved HTML
/// snapshot root. No network URL, symlink escape or autoplay. The native
/// media engine additionally checks file signature/container before loading.
pub fn resolve_html_media(
    document: &Path,
    approved_root: &Path,
    resource: &str,
) -> Result<std::path::PathBuf> {
    zip_name(resource)?;
    ensure!(
        media_type(resource).is_some(),
        "unsupported local media resource"
    );
    let root = approved_root.canonicalize()?;
    let document = document.canonicalize()?;
    ensure!(
        document.starts_with(&root),
        "HTML outside authorized resource root"
    );
    let path = document
        .parent()
        .context("HTML has no parent")?
        .join(resource)
        .canonicalize()?;
    ensure!(
        path.starts_with(root) && std::fs::metadata(&path)?.is_file(),
        "HTML media outside authorized root"
    );
    ensure!(
        std::fs::metadata(&path)?.len() <= 256 * 1024 * 1024,
        "publication media exceeds playback size limit"
    );
    Ok(path)
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicationMediaReport {
    pub output: std::path::PathBuf,
    pub media_type: String,
    pub size: u64,
    pub sha256: String,
}
impl EpubReader {
    /// Copy only a manifest-declared local media member to an explicitly
    /// selected new file, streaming with a hard byte/ratio cap. No extraction
    /// of arbitrary archive paths and no automatic playback.
    pub fn extract_media(
        &mut self,
        resource: &str,
        output: &Path,
    ) -> Result<PublicationMediaReport> {
        use sha2::{Digest, Sha256};
        use std::io::Write;
        const MAX_MEDIA: u64 = 256 * 1024 * 1024;
        zip_name(resource)?;
        let inferred = media_type(resource).context("unsupported embedded media extension")?;
        let declared = self
            .resource_types
            .get(resource)
            .context("media not in EPUB package manifest")?;
        ensure!(
            declared == inferred
                || (inferred == "video/mp4" && declared == "audio/mp4")
                || (inferred == "audio/wav" && declared == "audio/x-wav"),
            "EPUB media type mismatch"
        );
        ensure!(!output.exists(), "media output must be new file");
        let output_type = output
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(media_type)
            .context("output needs supported media extension")?;
        ensure!(output_type == inferred, "media output extension mismatch");
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let target = parent.join(output.file_name().context("invalid media output path")?);
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let mut member = self.archive.by_name(resource)?;
        ensure!(
            !member.is_dir() && !member.encrypted() && member.size() <= MAX_MEDIA,
            "invalid or oversized embedded media"
        );
        ensure!(
            member.size() <= 1024 * 1024 || member.size() / member.compressed_size().max(1) <= 1000,
            "embedded media compression ratio exceeds limit"
        );
        let expected = member.size();
        let mut digest = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut size = 0u64;
        loop {
            let n = member.read(&mut buf)?;
            if n == 0 {
                break;
            }
            size = size
                .checked_add(n as u64)
                .context("media length overflow")?;
            ensure!(
                size <= MAX_MEDIA && size <= expected,
                "media length exceeds budget"
            );
            digest.update(&buf[..n]);
            temp.write_all(&buf[..n])?;
        }
        ensure!(size == expected, "media entry truncated");
        temp.flush()?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&target).map_err(|e| e.error)?;
        Ok(PublicationMediaReport {
            output: target,
            media_type: declared.clone(),
            size,
            sha256: format!("{:x}", digest.finalize()),
        })
    }
}
#[cfg(test)]
mod table_math_media_tests {
    use super::*;
    #[test]
    fn native_table_formula_media_layout() {
        let html=br#"<html><body><table><tr><th colspan="2">Header</th><td rowspan="3"><b>Data</b></td></tr></table><math><mfrac><mi>x</mi><msup><mi>y</mi><mn>2</mn></msup></mfrac></math><video src="clip.mp4" autoplay></video><audio><source src="https://evil.invalid/a.mp3"><source src="local.ogg"></audio><video src="https://evil.invalid/v.mp4">remote</video></body></html>"#;
        let layout = parse_html_layout(html, "chapters/one.xhtml").unwrap();
        let row = layout
            .blocks
            .iter()
            .find(|b| b.kind == LayoutKind::TableRow)
            .unwrap();
        assert_eq!(row.table_cells.len(), 2);
        assert_eq!(
            row.table_cells[0],
            LayoutCell {
                text: "Header".into(),
                header: true,
                col_span: 2,
                row_span: 1
            }
        );
        assert_eq!(row.table_cells[1].row_span, 3);
        assert_eq!(row.table_cells[1].text, "Data");
        assert!(layout.blocks.iter().any(|b|matches!(&b.kind,LayoutKind::Formula{expression,notation} if expression=="(x)/(y^(2))"&&notation=="mathml-linear")));
        assert!(layout.blocks.iter().any(
            |b| matches!(&b.kind,LayoutKind::Media{resource,..} if resource=="chapters/clip.mp4")
        ));
        assert!(layout.blocks.iter().any(
            |b| matches!(&b.kind,LayoutKind::Media{resource,..} if resource=="chapters/local.ogg")
        ));
        assert!(!layout.blocks.iter().any(
            |b| matches!(&b.kind,LayoutKind::Media{resource,..} if resource.contains("evil"))
        ));
    }
}
