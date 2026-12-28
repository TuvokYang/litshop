//! Static self-contained HTML publication of user-created research notes.
//! No active HTML input, remote image loads, CSS injection, scripts or
//! external renderer process. Formula source is never executed.
use super::*;
use anyhow::{anyhow, bail};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::{collections::BTreeMap, io::Cursor};

const MAX_HTML: usize = 64 * 1024 * 1024;
const MAX_IMAGE: usize = 16 * 1024 * 1024;
const MAX_PIXELS: u64 = 24_000_000;
const MAX_FORMULA_CHARS: usize = 1024;
const MATHML_NS: &str = "http://www.w3.org/1998/Math/MathML";
const STYLE:&str=concat!(
 "html{color-scheme:light dark}body{font:16px/1.6 system-ui,sans-serif;max-width:52rem;margin:2rem auto;padding:0 1.2rem;overflow-wrap:anywhere}",
 "h1,h2,h3,h4,h5,h6{line-height:1.25;margin-top:1.35em}h1{font-size:2rem}blockquote{margin:1em 0;padding:0 1em;border-inline-start:4px solid #8295ac}",
 "table{border-collapse:collapse;max-width:100%;margin:1em 0;display:block;overflow:auto}th,td{padding:.45rem .7rem;border:1px solid #97a1ad;text-align:start;vertical-align:top}th{font-weight:650}",
 "pre{white-space:pre-wrap;border:1px solid #97a1ad;border-radius:.3rem;padding:.7rem;overflow:auto}code{font-family:ui-monospace,monospace}",
 "figure{margin:1em 0}img{max-width:100%;height:auto}figcaption,.source{font-size:.9em;color:inherit;opacity:.85}",
 ".formula{text-align:center;overflow:auto;padding:.4em}.formula-source{white-space:pre-wrap;text-align:start}.task{list-style:none;padding-block:.2em}.task-mark{font-size:1.2em;margin-inline-end:.4em}",
 "@media print{body{font:11pt/1.5 system-ui,sans-serif;padding:0;margin:0;max-width:none;color:#111;background:white}a{color:#111}img,figure,blockquote,table,math{break-inside:avoid}}"
);
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\0' => out.push('\u{fffd}'),
            _ => out.push(c),
        }
    }
    out
}
fn escaped_lines(text: &str) -> String {
    escape(text)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "<br>")
}
fn bounded_push(out: &mut String, material: &str) -> Result<()> {
    ensure!(
        out.len()
            .checked_add(material.len())
            .is_some_and(|len| len <= MAX_HTML),
        "HTML note export exceeds size budget"
    );
    out.push_str(material);
    Ok(())
}

/// A rendered native MathML formula, or escaped TeX source rather than an
/// inaccurate approximation when the parser cannot preserve its meaning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "presentation", rename_all = "snake_case")]
pub enum FormulaPresentation {
    MathMl { markup: String },
    Source { latex: String, reason: String },
}
fn formula_preflight(latex: &str) -> Result<()> {
    ensure!(!latex.trim().is_empty(), "empty formula");
    ensure!(
        latex.chars().count() <= MAX_FORMULA_CHARS && latex.len() <= 8192,
        "formula exceeds parser budget"
    );
    ensure!(
        !latex
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
        "formula contains invalid control characters"
    );
    // This library's text reader can silently drop spaces/digits in those
    // macros, so retain the exact original source instead.
    let mut depth = 0usize;
    let mut commands = 0usize;
    let mut scripts = 0usize;
    let mut script_at_depth = [false; 33];
    let mut macro_at_depth = [false; 33];
    let mut last_nonspace = '\0';
    let mut chars = latex.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                commands += 1;
                ensure!(commands <= 128, "formula command budget exceeded");
                let mut command = String::new();
                if let Some(next) = chars.next() {
                    command.push(next);
                    if next.is_ascii_alphabetic() {
                        while chars.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                            command.push(chars.next().unwrap())
                        }
                    }
                }
                ensure!(
                    !matches!(
                        command.as_str(),
                        "text"
                            | "operatorname"
                            | "begin"
                            | "end"
                            | "middle"
                            | "slashed"
                            | "big"
                            | "Big"
                            | "bigg"
                            | "Bigg"
                    ),
                    "unsupported text/environment macro"
                );
                // Avoid this parser's known ambiguities for chained scripts
                // and scripts applied directly to a macro's final argument.
                if matches!(
                    command.as_str(),
                    "frac" | "sqrt" | "binom" | "overset" | "underset"
                ) {
                    macro_at_depth[depth] = true
                }
                if matches!(
                    command.as_str(),
                    "times" | "cdot" | "pm" | "le" | "ge" | "neq" | "to" | "rightarrow"
                ) {
                    script_at_depth[depth] = false;
                    macro_at_depth[depth] = false;
                }
                last_nonspace = '\\';
            }
            '{' => {
                depth += 1;
                ensure!(depth <= 32, "formula nesting budget exceeded");
                script_at_depth[depth] = false;
                macro_at_depth[depth] = false;
                last_nonspace = c;
            }
            '}' => {
                depth = depth.checked_sub(1).context("unbalanced formula braces")?;
                last_nonspace = c;
            }
            '^' | '_' => {
                scripts += 1;
                ensure!(scripts <= 128, "formula script budget exceeded");
                ensure!(
                    !script_at_depth[depth] && !(last_nonspace == '}' && macro_at_depth[depth]),
                    "ambiguous combined/macro scripts preserved as LaTeX source"
                );
                script_at_depth[depth] = true;
                last_nonspace = c;
            }
            '%' | '#' | '&' | '$' => bail!("unsupported TeX control syntax preserved as source"),
            '+' | '-' | '=' | '<' | '>' | ',' | ';' | '/' | '*' => {
                script_at_depth[depth] = false;
                macro_at_depth[depth] = false;
                last_nonspace = c;
            }
            _ => {
                if !c.is_whitespace() {
                    last_nonspace = c;
                }
            }
        }
    }
    ensure!(depth == 0, "unbalanced formula braces");
    Ok(())
}
fn serialize_math_node(n: roxmltree::Node<'_, '_>, out: &mut String, depth: u8) -> Result<()> {
    ensure!(depth < 64, "MathML depth exceeded");
    if n.is_text() {
        return bounded_push(out, &escape(n.text().unwrap_or("")));
    }
    ensure!(
        n.is_element() && n.tag_name().namespace() == Some(MATHML_NS),
        "untrusted MathML node"
    );
    let tag = n.tag_name().name();
    ensure!(
        matches!(
            tag,
            "math"
                | "mrow"
                | "mi"
                | "mn"
                | "mo"
                | "mtext"
                | "mspace"
                | "mfrac"
                | "msqrt"
                | "mroot"
                | "msub"
                | "msup"
                | "msubsup"
                | "mover"
                | "munder"
                | "munderover"
                | "mtable"
                | "mtr"
                | "mtd"
                | "mstyle"
                | "mfenced"
                | "menclose"
                | "mpadded"
                | "mphantom"
        ),
        "unsupported MathML element"
    );
    bounded_push(out, &format!("<{tag}"))?;
    if depth == 0 {
        ensure!(tag == "math", "invalid MathML root");
        bounded_push(out, &format!(" xmlns=\"{MATHML_NS}\""))?;
    }
    for a in n.attributes() {
        let k = a.name();
        let v = a.value();
        ensure!(
            a.namespace().is_none() && v.len() <= 256 && !v.chars().any(char::is_control),
            "unsafe MathML attribute"
        );
        ensure!(
            matches!(
                k,
                "display"
                    | "mathvariant"
                    | "stretchy"
                    | "fence"
                    | "separator"
                    | "form"
                    | "largeop"
                    | "movablelimits"
                    | "accent"
                    | "accentunder"
                    | "linethickness"
                    | "lspace"
                    | "rspace"
                    | "width"
                    | "height"
                    | "depth"
                    | "scriptlevel"
                    | "displaystyle"
                    | "columnalign"
                    | "rowalign"
                    | "columnspacing"
                    | "rowspacing"
                    | "frame"
                    | "framespacing"
                    | "rowlines"
                    | "columnlines"
                    | "side"
                    | "minlabelspacing"
                    | "mathsize"
                    | "bevelled"
                    | "notation"
                    | "maxsize"
                    | "minsize"
            ),
            "unsafe MathML attribute name"
        );
        bounded_push(out, &format!(" {k}=\"{}\"", escape(v)))?;
    }
    bounded_push(out, ">")?;
    for child in n.children() {
        serialize_math_node(child, out, depth + 1)?;
    }
    bounded_push(out, &format!("</{tag}>"))?;
    Ok(())
}
fn mathml(latex: &str) -> Result<String> {
    formula_preflight(latex)?;
    let rendered = std::panic::catch_unwind(|| {
        latex2mathml::latex_to_mathml(latex, latex2mathml::DisplayStyle::Block)
    })
    .map_err(|_| anyhow!("formula parser cannot render input"))?
    .map_err(|_| anyhow!("unsupported LaTeX formula"))?;
    ensure!(
        !rendered.contains("[PARSE ERROR:") && rendered.len() <= 1024 * 1024,
        "unsupported LaTeX token or oversized MathML"
    );
    // Upstream emits literal '<' for the less-than operator. Correct only
    // that exact operator token, then verify the complete XML tree. No raw
    // parser-produced markup is ever copied into HTML unvalidated.
    let rendered = rendered
        .replace("<mo><</mo>", "<mo>&lt;</mo>")
        .replace("<mo>&</mo>", "<mo>&amp;</mo>");
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 8192,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(&rendered, options)
        .context("invalid generated MathML")?;
    let mut result = String::new();
    serialize_math_node(doc.root_element(), &mut result, 0)?;
    Ok(result)
}
pub fn render_formula(latex: &str) -> FormulaPresentation {
    match mathml(latex) {
        Ok(markup) => FormulaPresentation::MathMl { markup },
        Err(error) => FormulaPresentation::Source {
            latex: latex.to_owned(),
            reason: error.to_string(),
        },
    }
}
fn safe_image(bytes: Vec<u8>) -> Result<(&'static str, Vec<u8>)> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE,
        "note image exceeds byte budget"
    );
    let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        // Do not silently flatten an animated APNG to a still image.
        let mut offset = 8usize;
        while offset + 12 <= bytes.len() {
            let n = u32::from_be_bytes(bytes[offset..offset + 4].try_into()?) as usize;
            let tag = &bytes[offset + 4..offset + 8];
            ensure!(
                tag != b"acTL",
                "animated PNG is not supported by static note export"
            );
            offset = offset
                .checked_add(12)
                .and_then(|x| x.checked_add(n))
                .context("invalid PNG chunk size")?;
            ensure!(offset <= bytes.len(), "truncated PNG");
            if tag == b"IEND" {
                break;
            }
        }
        ImageFormat::Png
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        ImageFormat::Jpeg
    } else {
        bail!("only PNG/JPEG note images may be embedded")
    };
    let limits = || {
        let mut l = Limits::default();
        l.max_image_width = Some(8192);
        l.max_image_height = Some(8192);
        l.max_alloc = Some(128 * 1024 * 1024);
        l
    };
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
    reader.limits(limits());
    let mut decoder = reader.into_decoder().context("invalid note image header")?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PIXELS,
        "note image pixel budget exceeded"
    );
    let orientation = decoder.orientation().context("invalid image orientation")?;
    let mut decoded =
        DynamicImage::from_decoder(decoder).context("corrupt or unsupported note image")?;
    ensure!(
        decoded.width() == w && decoded.height() == h,
        "note image dimensions changed during decode"
    );
    decoded.apply_orientation(orientation);
    // Canonical static PNG from decoded pixels. This strips metadata and
    // trailing payloads without changing the original owned resource.
    let mut encoded = Cursor::new(Vec::new());
    decoded
        .write_to(&mut encoded, ImageFormat::Png)
        .context("encode note image")?;
    let png = encoded.into_inner();
    ensure!(
        png.len() <= MAX_IMAGE,
        "converted note image exceeds byte budget"
    );
    Ok(("image/png", png))
}
fn source_link(source: &SourceLink) -> Result<String> {
    Ok(format!(
        "<a class=\"source\" href=\"{}\" rel=\"noreferrer noopener\">{}</a>",
        escape(&source.to_uri()?),
        escaped_lines(&source.label)
    ))
}
fn inline_piece_html(item: &Inline) -> Result<String> {
    Ok(match item {
        Inline::Text { text } => escaped_lines(text),
        Inline::Bold { text } => format!("<strong>{}</strong>", escaped_lines(text)),
        Inline::Italic { text } => format!("<em>{}</em>", escaped_lines(text)),
        Inline::Code { text } => format!("<code>{}</code>", escape(text)),
        Inline::Link { text, url } => format!(
            "<a href=\"{}\" rel=\"noreferrer noopener\">{}</a>",
            escape(url),
            escaped_lines(text)
        ),
        Inline::Citation { source } => source_link(source)?,
        Inline::Formatted { content, marks } => {
            let mut inner = inline_piece_html(content)?;
            if marks.bold {
                inner = format!("<strong>{inner}</strong>");
            }
            if marks.italic {
                inner = format!("<em>{inner}</em>");
            }
            if marks.strikethrough {
                inner = format!("<s>{inner}</s>");
            }
            if marks.underline {
                inner = format!("<u>{inner}</u>");
            }
            inner
        }
    })
}
fn inline_html(items: &[Inline]) -> Result<String> {
    let mut out = String::new();
    for item in items {
        bounded_push(&mut out, &inline_piece_html(item)?)?;
    }
    Ok(out)
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteHtmlExportReport {
    pub output: std::path::PathBuf,
    pub bytes: u64,
    pub sha256: String,
}
impl NoteDocument {
    /// Publish a separate new HTML file atomically. All resources are
    /// resolved and the full export built before touching the destination.
    /// Caller must keep this output outside immutable unit directories.
    pub fn export_html_to_new_file(
        &self,
        path: &std::path::Path,
        resolver: impl FnMut(&str) -> Result<Vec<u8>>,
    ) -> Result<NoteHtmlExportReport> {
        use sha2::{Digest, Sha256};
        use std::io::Write;
        ensure!(
            path.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm")),
            "HTML output must have .html or .htm extension"
        );
        ensure!(!path.exists(), "HTML export output already exists");
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."))
            .canonicalize()?;
        let target = parent.join(path.file_name().context("invalid HTML output filename")?);
        let html = self.to_html_with_resources(resolver)?;
        let bytes = html.as_bytes();
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        staged.write_all(bytes)?;
        staged.flush()?;
        staged.as_file().sync_all()?;
        let report = NoteHtmlExportReport {
            output: target.clone(),
            bytes: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        };
        staged.persist_noclobber(&target).map_err(|e| e.error)?;
        Ok(report)
    }
    /// Exact static HTML projection; text-only notes require no resolver.
    /// Notes with image blocks return an explicit error, not a broken HTML
    /// placeholder. Use to_html_with_resources for complete export.
    pub fn to_html(&self) -> Result<String> {
        self.to_html_with_resources(|id| Err(anyhow!("missing note image resource: {id}")))
    }
    /// Resolve only the typed resource IDs actually referenced by image
    /// blocks. The resolver must read authorized unit or draft resources.
    /// Each resource is decoded once and embedded as safe static raster.
    pub fn to_html_with_resources(
        &self,
        mut resolver: impl FnMut(&str) -> Result<Vec<u8>>,
    ) -> Result<String> {
        self.validate()?;
        let mut out=format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\"><title>{}</title><style>{STYLE}</style></head><body><main>",escape(&self.title));
        bounded_push(
            &mut out,
            &format!("<h1>{}</h1>", escaped_lines(&self.title)),
        )?;
        let mut images = BTreeMap::<String, String>::new();
        let mut image_budget = 0usize;
        for block in &self.blocks {
            bounded_push(&mut out, &format!("<section id=\"block-{}\">", block.id))?;
            match &block.content{
                BlockContent::Paragraph{content}=>bounded_push(&mut out,&format!("<p>{}</p>",inline_html(content)?))?,
                BlockContent::Heading{level,content}=>{
                    let level=(*level as usize+1).min(6);
                    bounded_push(&mut out,&format!("<h{level}>{}</h{level}>",inline_html(content)?))?;
                },
                BlockContent::Quote{content,source}=>{
                    bounded_push(&mut out,&format!("<blockquote><p>{}</p>",inline_html(content)?))?;
                    if let Some(s)=source{bounded_push(&mut out,&format!("<footer>{}</footer>",source_link(s)?))?;}
                    bounded_push(&mut out,"</blockquote>")?;
                },
                BlockContent::Bulleted{items}|BlockContent::Numbered{items}=>{
                    let tag=if matches!(&block.content,BlockContent::Bulleted{..}){"ul"}else{"ol"};
                    bounded_push(&mut out,&format!("<{tag}>"))?;
                    for item in items{bounded_push(&mut out,&format!("<li>{}</li>",inline_html(item)?))?;}
                    bounded_push(&mut out,&format!("</{tag}>"))?;
                },
                BlockContent::Task{done,content}=>bounded_push(&mut out,&format!("<div class=\"task\"><span class=\"task-mark\" aria-label=\"{}\">{}</span>{}</div>",if *done{"Completed"}else{"Incomplete"},if *done{"☑"}else{"☐"},inline_html(content)?))?,
                BlockContent::Code{language,text}=>bounded_push(&mut out,&format!("<pre><code data-language=\"{}\">{}</code></pre>",escape(language.as_deref().unwrap_or("")),escape(text)))?,
                BlockContent::Formula{latex}=>{
                    match render_formula(latex){
                        FormulaPresentation::MathMl{markup}=>bounded_push(&mut out,&format!("<figure class=\"formula\">{markup}<figcaption><code>{}</code></figcaption></figure>",escape(latex)))?,
                        FormulaPresentation::Source{latex,reason}=>bounded_push(&mut out,&format!("<figure class=\"formula\"><pre class=\"formula-source\">{}</pre><figcaption>LaTeX source: {}</figcaption></figure>",escape(&latex),escape(&reason)))?,
                    }
                },
                BlockContent::Table{headers,rows}=>{
                    bounded_push(&mut out,"<table><thead><tr>")?;
                    for h in headers{bounded_push(&mut out,&format!("<th scope=\"col\">{}</th>",escaped_lines(h)))?;}
                    bounded_push(&mut out,"</tr></thead><tbody>")?;
                    for row in rows{
                        bounded_push(&mut out,"<tr>")?;
                        for cell in row{bounded_push(&mut out,&format!("<td>{}</td>",escaped_lines(cell)))?;}
                        bounded_push(&mut out,"</tr>")?;
                    }
                    bounded_push(&mut out,"</tbody></table>")?;
                },
                BlockContent::Image{resource_id,alt,source}=>{
                    if !images.contains_key(resource_id){
                        let (mime,bytes)=safe_image(resolver(resource_id).with_context(||format!("cannot resolve note image {resource_id}"))?)?;
                        let encoded=STANDARD.encode(&bytes);
                        image_budget=image_budget.checked_add(encoded.len()).context("image budget overflow")?;
                        ensure!(image_budget<=MAX_HTML,"note image budget exceeded");
                        images.insert(resource_id.clone(),format!("data:{mime};base64,{encoded}"));
                    }
                    let data=&images[resource_id];
                    bounded_push(&mut out,"<figure><img src=\"")?;bounded_push(&mut out,data)?;
                    bounded_push(&mut out,&format!("\" alt=\"{}\"><figcaption>{}",escape(alt),escaped_lines(alt)))?;
                    if let Some(source)=source {bounded_push(&mut out,&format!("<br>{}",source_link(source)?))?;}
                    bounded_push(&mut out,"</figcaption></figure>")?;
                },
                BlockContent::Reference{source}=>bounded_push(&mut out,&format!("<p>{}</p>",source_link(source)?))?,
                BlockContent::Divider=>bounded_push(&mut out,"<hr>")?,
                BlockContent::ImportedMarkup{format,source}=>bounded_push(&mut out,&format!("<p>Imported {} markup (literal)</p><pre><code>{}</code></pre>",escape(format),escape(source)))?,
            }
            bounded_push(&mut out, "</section>")?;
        }
        bounded_push(&mut out, "</main></body></html>")?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, ImageBuffer, Rgb, RgbImage};
    fn png_fixture() -> Vec<u8> {
        let image =
            RgbImage::from_raw(2, 2, vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]).unwrap();
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(image)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }
    #[test]
    fn static_html_with_semantics_and_safe_math_and_images() {
        let mut source = SourceLink::new("source", "evidence");
        source.attachment_id = Some("pdf".into());
        source.attachment_version = Some(2);
        source.page = Some(4);
        let mut d = NoteDocument::new("Research <notes>");
        d.blocks = vec![
            NoteBlock::paragraph("<script>alert(1)</script>"),
            NoteBlock::new(BlockContent::Heading {
                level: 2,
                content: vec![Inline::Bold {
                    text: "Method".into(),
                }],
            }),
            NoteBlock::new(BlockContent::Quote {
                content: vec![Inline::Text {
                    text: "Original observation".into(),
                }],
                source: Some(source),
            }),
            NoteBlock::new(BlockContent::Table {
                headers: vec!["A".into(), "B".into()],
                rows: vec![vec!["1".into(), "2".into()]],
            }),
            NoteBlock::new(BlockContent::Formula {
                latex: r"\frac{1}{2}+x^2".into(),
            }),
            NoteBlock::new(BlockContent::Formula {
                latex: r"\text{hello world}".into(),
            }),
            NoteBlock::new(BlockContent::Image {
                resource_id: "img1".into(),
                source: None,
                alt: "sample <img>".into(),
            }),
            NoteBlock::new(BlockContent::Image {
                resource_id: "img1".into(),
                source: None,
                alt: "copy".into(),
            }),
            NoteBlock::new(BlockContent::Task {
                done: true,
                content: vec![Inline::Text {
                    text: "Reviewed".into(),
                }],
            }),
            NoteBlock::new(BlockContent::ImportedMarkup {
                format: "html".into(),
                source: "<iframe src='https://evil.invalid'></iframe>".into(),
            }),
        ];
        let pixels = png_fixture();
        let mut calls = 0;
        let html = d
            .to_html_with_resources(|id| {
                assert_eq!(id, "img1");
                calls += 1;
                Ok(pixels.clone())
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert!(
            html.contains("<thead>")
                && html.contains("<th scope=\"col\">A</th>")
                && html.contains("<mfrac>")
                && html.contains("<msup>"),
            "{html}"
        );
        assert!(html.contains("LaTeX source:") && html.contains(r"\text{hello world}"));
        assert!(html.contains("default-src 'none'") && html.contains("img-src data:"));
        assert_eq!(html.matches("data:image/png;base64,").count(), 2);
        assert!(html.contains("lit://unit/source/attachment/pdf?page=4&amp;version=2"));
        assert!(
            html.contains("&lt;script&gt;")
                && !html.contains("<script>")
                && !html.contains("<iframe")
        );
        assert!(d.to_html().is_err());
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("note.html");
        assert!(
            d.export_html_to_new_file(&path, |_| Err(anyhow!("missing")))
                .is_err()
                && !path.exists()
        );
        let report = d
            .export_html_to_new_file(&path, |_| Ok(pixels.clone()))
            .unwrap();
        let exported = std::fs::read(&path).unwrap();
        use sha2::{Digest, Sha256};
        assert_eq!(report.sha256, format!("{:x}", Sha256::digest(&exported)));
        assert_eq!(report.bytes, exported.len() as u64);
        assert!(d
            .export_html_to_new_file(&path, |_| Ok(pixels.clone()))
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), exported);

        assert!(d
            .to_html_with_resources(|_| Ok(b"<svg onload='alert(1)'/>".to_vec()))
            .is_err());
        assert!(matches!(
            render_formula("x_1^2"),
            FormulaPresentation::Source { .. }
        ));
        assert!(matches!(
            render_formula("x<2"),
            FormulaPresentation::MathMl { .. }
        ));
        assert!(matches!(
            render_formula(r"\href{https://unsafe.invalid}{x}"),
            FormulaPresentation::Source { .. }
        ));
    }
    #[test]
    fn decode_bounds_corruption_and_jpeg_orientation() {
        let mut png = png_fixture();
        png.truncate(32);
        assert!(safe_image(png).is_err());
        let mut image = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(3, 2);
        for (x, y, p) in image.enumerate_pixels_mut() {
            *p = Rgb([(x * 60) as u8, (y * 120) as u8, 42]);
        }
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode(image.as_raw(), 3, 2, ExtendedColorType::Rgb8)
            .unwrap();
        assert_eq!(&jpeg[..2], [0xff, 0xd8]);
        // Self-authored EXIF TIFF IFD0 orientation 6 = 90 degree clockwise.
        let mut exif = b"Exif\x00\x00II\x2a\x00\x08\x00\x00\x00".to_vec();
        exif.extend_from_slice(&[1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut oriented = jpeg[..2].to_vec();
        oriented.extend_from_slice(&[0xff, 0xe1]);
        oriented.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        oriented.extend_from_slice(&exif);
        oriented.extend_from_slice(&jpeg[2..]);
        let (mime, png) = safe_image(oriented).unwrap();
        assert_eq!(mime, "image/png");
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 3));
    }
}
