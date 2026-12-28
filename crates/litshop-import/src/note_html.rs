//! Inert conversion of common Zotero note HTML to the native typed editor.
//! The exact source HTML is retained separately by the importer. This module
//! never opens URLs, runs scripts, parses remote CSS, or loads images.
use anyhow::{bail, Result};
use litshop_pdf::notes::{BlockContent, Inline, InlineMarks, NoteBlock, NoteDocument};
use scraper::{ElementRef, Html, Node, Selector};
use std::collections::BTreeSet;

const MAX_SOURCE: usize = 1024 * 1024;
const MAX_DEPTH: usize = 96;
const MAX_BLOCKS: usize = 10_000;

#[derive(Clone, Copy, Default)]
struct Style {
    marks: InlineMarks,
    code: bool,
}
impl Style {
    fn text(self, text: String) -> Inline {
        if self.code {
            Inline::Code { text }.add_marks(self.marks)
        } else {
            Inline::Text { text }.add_marks(self.marks)
        }
    }
    fn from_run(run: &Inline) -> Self {
        Self {
            marks: run.marks(),
            code: matches!(
                run.clone().set_marks(InlineMarks::default()),
                Inline::Code { .. }
            ),
        }
    }
}
pub(crate) struct ConvertedNote {
    pub document: NoteDocument,
    pub warnings: Vec<String>,
    pub used_images: BTreeSet<String>,
    pub links: Vec<ProjectedLink>,
}
/// Position in the exact, newly generated native note document. Raw source
/// URI is transient; callers store only the scoped target representation.
pub(crate) struct ProjectedLink {
    pub block_id: String,
    pub list_item: Option<usize>,
    pub run: usize,
    pub image_resource_id: Option<String>,
    pub label: String,
    pub uri: String,
}
struct PendingLink {
    uri: String,
    style: Style,
}
const PENDING_PREFIX: &str = "lit-migration-pending:";
pub(crate) fn convert(
    title: &str,
    source: &str,
    approved_images: &BTreeSet<String>,
) -> Result<ConvertedNote> {
    if source.len() > MAX_SOURCE {
        bail!("source HTML exceeds 1 MiB conversion budget");
    }
    let html = Html::parse_fragment(source);
    let mut state = Converter {
        approved_images: approved_images.clone(),
        ..Default::default()
    };
    state.container(html.root_element(), 0, Style::default())?;
    if state.blocks.is_empty() {
        state.blocks.push(NoteBlock::paragraph(""));
    }
    let mut document = NoteDocument::new(title);
    document.revision = 1;
    document.blocks = state.blocks;
    let mut links = detach_pending_links(&mut document, &state.pending_links)?;
    links.extend(state.image_links);
    document.validate()?;
    Ok(ConvertedNote {
        document,
        warnings: state.warnings.into_iter().collect(),
        used_images: state.used_images,
        links,
    })
}

#[derive(Default)]
struct Converter {
    blocks: Vec<NoteBlock>,
    warnings: BTreeSet<String>,
    approved_images: BTreeSet<String>,
    used_images: BTreeSet<String>,
    pending_links: Vec<PendingLink>,
    image_links: Vec<ProjectedLink>,
}
impl Converter {
    fn check(depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            bail!("source HTML nesting exceeds conversion budget")
        }
        Ok(())
    }
    fn add(&mut self, content: BlockContent) -> Result<()> {
        if self.blocks.len() >= MAX_BLOCKS {
            bail!("too many source note blocks")
        }
        self.blocks.push(NoteBlock::new(content));
        Ok(())
    }
    fn warn(&mut self, message: &str) {
        self.warnings.insert(message.into());
    }
    fn container(&mut self, el: ElementRef, depth: usize, style: Style) -> Result<()> {
        Self::check(depth)?;
        let mut pending = Vec::new();
        for child in el.children() {
            match child.value() {
                Node::Text(text) => pending.push(style.text(text.text.to_string())),
                Node::Element(_) => {
                    let c = ElementRef::wrap(child).unwrap();
                    let name = c.value().name();
                    if let Some((image, href)) = self.standalone_image(c) {
                        self.flush(&mut pending)?;
                        self.image_block(image, href)?;
                    } else if matches!(
                        name,
                        "html"
                            | "body"
                            | "div"
                            | "section"
                            | "article"
                            | "main"
                            | "p"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "blockquote"
                            | "ul"
                            | "ol"
                            | "table"
                            | "pre"
                            | "hr"
                    ) {
                        self.flush(&mut pending)?;
                        self.block(c, depth + 1, style)?;
                    } else {
                        self.inline_element(c, style, depth + 1, &mut pending)?;
                    }
                }
                _ => {}
            }
        }
        self.flush(&mut pending)
    }
    fn flush(&mut self, pending: &mut Vec<Inline>) -> Result<()> {
        if pending.iter().any(|v| match v {
            Inline::Text { text } => !text.trim().is_empty(),
            _ => true,
        }) {
            self.add(BlockContent::Paragraph {
                content: std::mem::take(pending),
            })?;
        }
        pending.clear();
        Ok(())
    }
    /// A small independent CSS property projection. No style sheet, CSS URL,
    /// class selector, layout or external resource is interpreted.
    fn style(&mut self, el: ElementRef, mut inherited: Style) -> Style {
        if el.value().attr("class").is_some() {
            self.warn("class/CSS layout not reproduced; exact markup retained");
        }
        if let Some(raw) = el.value().attr("style") {
            for declaration in raw.split(';').take(128) {
                let Some((name, value)) = declaration.split_once(':') else {
                    continue;
                };
                let name = name.trim().to_ascii_lowercase();
                let value = value
                    .trim()
                    .trim_end_matches("!important")
                    .trim()
                    .to_ascii_lowercase();
                match (name.as_str(), value.as_str()) {
                    ("font-weight", "bold" | "bolder" | "600" | "700" | "800" | "900") => {
                        inherited.marks.bold = true
                    }
                    ("font-weight", "normal" | "400") => inherited.marks.bold = false,
                    ("font-style", "italic" | "oblique") => inherited.marks.italic = true,
                    ("font-style", "normal") => inherited.marks.italic = false,
                    ("text-decoration" | "text-decoration-line", v) => {
                        let words = v.split_whitespace().collect::<Vec<_>>();
                        if words
                            .iter()
                            .all(|x| matches!(*x, "underline" | "line-through"))
                            && !words.is_empty()
                        {
                            inherited.marks.underline |= words.contains(&"underline");
                            inherited.marks.strikethrough |= words.contains(&"line-through");
                        } else {
                            self.warn("unsupported CSS decoration retained in exact source markup");
                        }
                    }
                    _ => self
                        .warn("unsupported CSS/class formatting retained in exact source markup"),
                }
            }
        }
        inherited
    }
    fn block(&mut self, el: ElementRef, depth: usize, inherited: Style) -> Result<()> {
        Self::check(depth)?;
        let style = self.style(el, inherited);
        let name = el.value().name();
        match name {
            "html" | "body" | "div" | "section" | "article" | "main" => {
                self.container(el, depth + 1, style)
            }
            "p" => {
                // Zotero usually stores an embedded image as a standalone
                // paragraph. Avoid misrepresenting complex inline layouts.
                let children = el.child_elements().collect::<Vec<_>>();
                let only_image = children.len() == 1
                    && self.standalone_image(children[0]).is_some()
                    && el.children().all(|n| match n.value() {
                        Node::Text(t) => t.text.trim().is_empty(),
                        Node::Element(_) => true,
                        _ => true,
                    });
                if only_image {
                    if let Some((image, href)) = self.standalone_image(children[0]) {
                        return self.image_block(image, href);
                    }
                }
                let content = self.inlines(el, style, depth + 1)?;
                self.add(BlockContent::Paragraph { content })
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let content = self.inlines(el, style, depth + 1)?;
                self.add(BlockContent::Heading {
                    level: name.as_bytes()[1] - b'0',
                    content,
                })
            }
            "blockquote" => {
                let content = self.inlines(el, style, depth + 1)?;
                self.add(BlockContent::Quote {
                    content,
                    source: None,
                })
            }
            "ul" | "ol" => {
                let mut items = vec![];
                for li in el.child_elements() {
                    if li.value().name() == "li" {
                        let item_style = self.style(li, style);
                        items.push(self.inlines(li, item_style, depth + 1)?);
                    } else {
                        self.warn("nonstandard list structure flattened; exact markup retained");
                        let item_style = self.style(li, style);
                        items.push(self.inlines(li, item_style, depth + 1)?);
                    }
                }
                if name == "ul" {
                    self.add(BlockContent::Bulleted { items })
                } else {
                    self.add(BlockContent::Numbered { items })
                }
            }
            "pre" => {
                let text = self
                    .inlines(el, style, depth + 1)?
                    .into_iter()
                    .map(inline_text)
                    .collect::<String>();
                self.add(BlockContent::Code {
                    language: None,
                    text,
                })
            }
            "hr" => self.add(BlockContent::Divider),
            "table" => {
                let selector = Selector::parse("tr").unwrap();
                let mut rows = Vec::new();
                let mut first_header = false;
                let mut complex = false;
                for row in el.select(&selector) {
                    let mut cells = Vec::new();
                    let mut all_th = true;
                    for cell in row.child_elements() {
                        if !matches!(cell.value().name(), "th" | "td") {
                            continue;
                        }
                        all_th &= cell.value().name() == "th";
                        complex |= cell.value().attr("rowspan").is_some()
                            || cell.value().attr("colspan").is_some();
                        cells.push(
                            self.inlines(cell, style, depth + 1)?
                                .into_iter()
                                .map(inline_text)
                                .collect::<String>(),
                        );
                    }
                    if !cells.is_empty() {
                        if rows.is_empty() {
                            first_header = all_th;
                        }
                        rows.push(cells);
                    }
                }
                if !complex
                    && rows.first().is_some_and(|r| !r.is_empty())
                    && rows.iter().all(|r| r.len() == rows[0].len())
                {
                    if !first_header {
                        self.warn("table's first row represented as header; exact markup retained");
                    }
                    let headers = rows.remove(0);
                    self.add(BlockContent::Table { headers, rows })
                } else {
                    self.warn("complex table flattened; exact markup retained");
                    let content = self.inlines(el, style, depth + 1)?;
                    self.add(BlockContent::Paragraph { content })
                }
            }
            _ => {
                let content = self.inlines(el, style, depth + 1)?;
                self.add(BlockContent::Paragraph { content })
            }
        }
    }
    fn local_image_key(&self, el: ElementRef) -> Option<String> {
        if el.value().name() != "img" {
            return None;
        }
        let key = el.value().attr("data-attachment-key")?;
        self.approved_images.contains(key).then(|| key.to_owned())
    }
    /// Only an explicitly approved standalone local image. A surrounding
    /// anchor with no other content may supply an exact old item URI; never
    /// infer provenance from image bytes or unsupported data attributes.
    fn standalone_image<'a>(
        &self,
        el: ElementRef<'a>,
    ) -> Option<(ElementRef<'a>, Option<&'a str>)> {
        if self.local_image_key(el).is_some() {
            return Some((el, None));
        }
        if el.value().name() != "a" {
            return None;
        }
        let mut children = el.child_elements();
        let image = children.next()?;
        if children.next().is_some()
            || self.local_image_key(image).is_none()
            || el
                .children()
                .any(|n| matches!(n.value(),Node::Text(t) if !t.text.trim().is_empty()))
        {
            return None;
        }
        Some((image, el.value().attr("href")))
    }
    fn image_block(&mut self, el: ElementRef, href: Option<&str>) -> Result<()> {
        let resource_id = self
            .local_image_key(el)
            .ok_or_else(|| anyhow::anyhow!("unapproved note image"))?;
        self.used_images.insert(resource_id.clone());
        let alt = el
            .value()
            .attr("alt")
            .filter(|x| !x.trim().is_empty())
            .unwrap_or("Imported Zotero image")
            .to_owned();
        self.add(BlockContent::Image {
            resource_id: resource_id.clone(),
            alt: alt.clone(),
            source: None,
        })?;
        if let Some(uri) = href.filter(|u| looks_zotero_item(u)) {
            if self.image_links.len() >= MAX_BLOCKS {
                bail!("too many linked note images");
            }
            self.image_links.push(ProjectedLink {
                block_id: self.blocks.last().unwrap().id.to_string(),
                list_item: None,
                run: 0,
                image_resource_id: Some(resource_id),
                label: alt,
                uri: uri.to_owned(),
            });
        } else if href.is_some() {
            self.warn("image anchor retained in exact markup; no external link activated");
        }
        Ok(())
    }
    fn inlines(&mut self, el: ElementRef, style: Style, depth: usize) -> Result<Vec<Inline>> {
        let mut out = vec![];
        self.inline_children(el, style, depth, &mut out)?;
        Ok(out)
    }
    fn inline_children(
        &mut self,
        el: ElementRef,
        style: Style,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        Self::check(depth)?;
        for child in el.children() {
            match child.value() {
                Node::Text(text) => out.push(style.text(text.text.to_string())),
                Node::Element(_) => {
                    self.inline_element(ElementRef::wrap(child).unwrap(), style, depth + 1, out)?
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn pending_link(
        &mut self,
        label: String,
        uri: &str,
        style: Style,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        if self.pending_links.len() >= MAX_BLOCKS {
            bail!("too many migration note references");
        }
        let index = self.pending_links.len();
        self.pending_links.push(PendingLink {
            uri: uri.to_owned(),
            style,
        });
        // This internal invalid URI exists only during conversion. The complete
        // document is traversed and the token is destroyed before validation or
        // persistence, so unresolved links never become active.
        out.push(Inline::Link {
            text: label,
            url: format!("{PENDING_PREFIX}{index}"),
        });
        Ok(())
    }
    fn inline_element(
        &mut self,
        el: ElementRef,
        style: Style,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        Self::check(depth)?;
        let style = self.style(el, style);
        let name = el.value().name();
        match name {
            "script" | "style" | "iframe" | "object" | "embed" | "head" | "template" | "svg"
            | "math" => {
                self.warn("non-rendered active/unsupported markup retained only as inert source");
            }
            "img" => {
                self.warn("embedded/image markup retained without remote loading; image attachment imported separately when present");
                let alt = el
                    .value()
                    .attr("alt")
                    .filter(|v| !v.is_empty())
                    .unwrap_or("image");
                out.push(style.text(format!("[{alt}]")));
            }
            "br" => out.push(style.text("\n".into())),
            "a" => {
                let runs = self.inlines(el, style, depth + 1)?;
                let href = el.value().attr("href").unwrap_or("");
                if looks_zotero_item(href) {
                    for run in runs {
                        let run_style = Style::from_run(&run);
                        if run_style.code {
                            self.warn("code font inside native reference is not represented");
                        }
                        self.pending_link(run.plain_text().to_owned(), href, run_style, out)?;
                    }
                } else if safe_web_link(href) {
                    for run in runs {
                        if Style::from_run(&run).code {
                            self.warn("code font inside native link is not represented");
                        }
                        out.push(
                            Inline::Link {
                                text: run.plain_text().to_owned(),
                                url: href.to_owned(),
                            }
                            .add_marks(run.marks()),
                        );
                    }
                } else {
                    self.warn("non-web or unsafe link not activated; exact markup retained");
                    out.extend(runs);
                }
            }
            "b" | "strong" | "i" | "em" | "code" | "kbd" | "samp" | "u" | "s" | "strike"
            | "del" => {
                let mut new_style = style;
                match name {
                    "b" | "strong" => new_style.marks.bold = true,
                    "i" | "em" => new_style.marks.italic = true,
                    "u" => new_style.marks.underline = true,
                    "s" | "strike" | "del" => new_style.marks.strikethrough = true,
                    _ => new_style.code = true,
                }
                self.inline_children(el, new_style, depth + 1, out)?;
            }
            "span" => {
                let citation_uris = citation_uris(el);
                if let [uri] = citation_uris.as_slice() {
                    for run in self.inlines(el, style, depth + 1)? {
                        let run_style = Style::from_run(&run);
                        self.pending_link(run.plain_text().to_owned(), uri, run_style, out)?;
                    }
                } else {
                    if citation_uris.len() > 1 {
                        self.warn(
                            "multi-item citation preserved as inert text and source references",
                        );
                    }
                    self.inline_children(el, style, depth + 1, out)?;
                }
            }
            _ => {
                self.warn("unsupported or nested markup flattened; exact markup retained");
                self.inline_children(el, style, depth + 1, out)?;
            }
        }
        if out.len() > 20_000 {
            bail!("too many source inline runs");
        }
        Ok(())
    }
}
fn detach_pending_links(
    document: &mut NoteDocument,
    pending: &[PendingLink],
) -> Result<Vec<ProjectedLink>> {
    let mut result = vec![];
    for block in &mut document.blocks {
        let block_id = block.id.to_string();
        let mut runs = |items: &mut Vec<Inline>, list_item: Option<usize>| -> Result<()> {
            for (run, item) in items.iter_mut().enumerate() {
                if let Inline::Link { text, url } = item {
                    if let Some(index) = url.strip_prefix(PENDING_PREFIX) {
                        let index = index
                            .parse::<usize>()
                            .map_err(|_| anyhow::anyhow!("invalid internal note link"))?;
                        let source = pending
                            .get(index)
                            .ok_or_else(|| anyhow::anyhow!("missing internal note link"))?;
                        let label = text.clone();
                        result.push(ProjectedLink {
                            block_id: block_id.clone(),
                            list_item,
                            run,
                            image_resource_id: None,
                            label: label.clone(),
                            uri: source.uri.clone(),
                        });
                        *item = source.style.text(label);
                    }
                }
            }
            Ok(())
        };
        match &mut block.content {
            BlockContent::Paragraph { content }
            | BlockContent::Heading { content, .. }
            | BlockContent::Quote { content, .. }
            | BlockContent::Task { content, .. } => runs(content, None)?,
            BlockContent::Bulleted { items } | BlockContent::Numbered { items } => {
                for (index, item) in items.iter_mut().enumerate() {
                    runs(item, Some(index))?;
                }
            }
            _ => {}
        }
    }
    Ok(result)
}
pub(crate) fn looks_zotero_item(uri: &str) -> bool {
    uri.starts_with("zotero://")
        || [
            "http://zotero.org/users/",
            "https://zotero.org/users/",
            "http://zotero.org/groups/",
            "https://zotero.org/groups/",
            "http://api.zotero.org/users/",
            "https://api.zotero.org/users/",
            "http://api.zotero.org/groups/",
            "https://api.zotero.org/groups/",
        ]
        .iter()
        .any(|prefix| uri.starts_with(prefix))
}
/// Zotero's data-citation attribute is commonly JSON percent-encoded. Decode
/// only an explicitly supplied bounded attribute; never interpret external content.
pub(crate) fn citation_uris(el: ElementRef) -> Vec<String> {
    let Some(value) = el.value().attr("data-citation") else {
        return vec![];
    };
    if value.len() > 64 * 1024 {
        return vec![];
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value)
        .ok()
        .or_else(|| {
            let bytes = value.as_bytes();
            let mut decoded = Vec::with_capacity(bytes.len());
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' {
                    let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                    decoded.push(u8::from_str_radix(hex, 16).ok()?);
                    i += 3;
                } else {
                    decoded.push(bytes[i]);
                    i += 1;
                }
            }
            serde_json::from_slice::<serde_json::Value>(&decoded).ok()
        });
    let Some(parsed) = parsed else {
        return vec![];
    };
    let mut urls = vec![];
    for item in parsed["citationItems"].as_array().into_iter().flatten() {
        for uri in item["uris"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .filter(|u| looks_zotero_item(u))
        {
            if !urls.iter().any(|old| old == uri) {
                urls.push(uri.to_owned());
            }
        }
    }
    urls
}
fn inline_text(inline: Inline) -> String {
    inline.plain_text().to_owned()
}
fn safe_web_link(href: &str) -> bool {
    let tail = href
        .strip_prefix("https://")
        .or_else(|| href.strip_prefix("http://"));
    tail.is_some_and(|t| {
        let authority = t.split(['/', '?', '#']).next().unwrap_or("");
        !authority.is_empty()
            && !authority.contains('@')
            && href.len() <= 4096
            && !href.chars().any(|c| {
                c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')' | '\\')
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_semantic_marks_and_link_marks_are_not_flattened() -> Result<()> {
        let source = r#"<p><strong><em><u><s>combined</s></u></em></strong> <span style="font-weight:700;text-decoration:underline line-through">css</span> <a href="zotero://select/library/items/AAA00001"><b><i>native</i></b></a> <a href="https://example.invalid"><u>external</u></a> <code><b>code</b></code></p>"#;
        let converted = convert("Fixture", source, &BTreeSet::new())?;
        let BlockContent::Paragraph { content } = &converted.document.blocks[0].content else {
            panic!("paragraph missing")
        };
        let combined = content
            .iter()
            .find(|run| run.plain_text() == "combined")
            .unwrap()
            .marks();
        assert!(combined.bold && combined.italic && combined.underline && combined.strikethrough);
        let css = content
            .iter()
            .find(|run| run.plain_text() == "css")
            .unwrap()
            .marks();
        assert!(css.bold && css.underline && css.strikethrough);
        let native = content
            .iter()
            .find(|run| run.plain_text() == "native")
            .unwrap();
        assert!(native.marks().bold && native.marks().italic);
        assert_eq!(converted.links.len(), 1);
        assert_eq!(converted.links[0].label, "native");
        let external = content
            .iter()
            .find(|run| run.plain_text() == "external")
            .unwrap();
        assert!(external.marks().underline);
        assert!(matches!(
            external.clone().set_marks(InlineMarks::default()),
            Inline::Link { .. }
        ));
        let code = content
            .iter()
            .find(|run| run.plain_text() == "code")
            .unwrap();
        assert!(code.marks().bold);
        assert!(matches!(
            code.clone().set_marks(InlineMarks::default()),
            Inline::Code { .. }
        ));
        assert!(!converted.document.to_markdown()?.contains(PENDING_PREFIX));
        Ok(())
    }
    #[test]
    fn retained_exact_inline_positions_for_internal_links() -> Result<()> {
        let source = r#"<p>prefix <a href="zotero://select/library/items/AAA00001">one</a> text <span data-citation='{"citationItems":[{"uris":["http://zotero.org/users/7/items/BBB00001"]}]}'>two</span></p><ul><li><a href="zotero://open-pdf/library/items/PDF00001?page=2">page</a></li></ul>"#;
        let converted = convert("Fixture", source, &BTreeSet::new())?;
        assert_eq!(converted.links.len(), 3);
        assert_eq!(converted.links[0].label, "one");
        assert_eq!(converted.links[1].label, "two");
        assert_eq!(converted.links[2].list_item, Some(0));
        let markdown = converted.document.to_markdown()?;
        assert!(!markdown.contains(PENDING_PREFIX));
        assert!(!markdown.contains("zotero://"));
        assert!(markdown.contains("prefix one text two"));
        Ok(())
    }
    #[test]
    fn inert_semantics_and_original_preservation_contract() -> Result<()> {
        let source = r#"<div data-schema-version="9"><h2>Methods</h2><p>A <b>bold</b> and <i>italic</i> <a href="https://example.invalid/safe">link</a><a href="javascript:alert(9)">unsafe</a><img src="https://example.invalid/tracker" alt="figure"><script>alert('hidden')</script></p><ol><li>first</li><li>second</li></ol><blockquote>Quote</blockquote><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table></div>"#;
        let converted = convert("Fixture", source, &BTreeSet::new())?;
        let md = converted.document.to_markdown()?;
        assert!(md.contains("## Methods"));
        assert!(md.contains("**bold**"));
        assert!(md.contains("*italic*"));
        assert!(md.contains("https://example.invalid/safe"));
        assert!(md.contains("1. first"));
        assert!(md.contains("> Quote"));
        assert!(md.contains("| A | B |"));
        assert!(!md.contains("javascript:"));
        assert!(!md.contains("https://example.invalid/tracker"));
        assert!(!md.contains("alert('hidden')"));
        assert!(!converted.warnings.is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod linked_image_tests {
    use super::*;
    #[test]
    fn standalone_image_explicit_link_only() -> Result<()> {
        let html = r#"<p><a href="zotero://open-pdf/library/items/PDF00001?page=1&amp;annotation=ANN00001"><img data-attachment-key="IMG00001" alt="Figure"></a></p><p><a href="https://example.invalid"><img data-attachment-key="IMG00001" alt="External"></a></p>"#;
        let converted = convert("Fixture", html, &BTreeSet::from(["IMG00001".to_owned()]))?;
        assert_eq!(converted.used_images.len(), 1);
        assert_eq!(converted.document.blocks.len(), 2);
        assert_eq!(converted.links.len(), 1);
        let link = &converted.links[0];
        assert_eq!(link.image_resource_id.as_deref(), Some("IMG00001"));
        assert_eq!(link.label, "Figure");
        assert!(link.uri.ends_with("page=1&annotation=ANN00001"));
        for block in &converted.document.blocks {
            assert!(matches!(
                &block.content,
                BlockContent::Image { source: None, .. }
            ));
        }
        Ok(())
    }
}
