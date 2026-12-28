//! Offline EPUB navigation. Only manifest-declared NAV or spine NCX objects
//! are read. Destinations are exact spine ordinals and verified native
//! fragments; ambiguous or external targets remain explicit unresolved rows.
use super::*;

const MAX_NAV_ENTRIES: usize = 10_000;
const MAX_NAV_DEPTH: u16 = 32;
const MAX_FRAGMENT_BYTES: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubLinkTarget {
    /// 1-based chapter/spine ordinal, including non-linear spine resources.
    pub chapter: u32,
    /// Decoded literal element ID. A target is verified only after loading
    /// its chapter and resolving this exact visible fragment.
    pub fragment: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubResolvedTarget {
    pub target: EpubLinkTarget,
    /// Zero-based visible block ordinal; None means chapter start.
    pub block_index: Option<usize>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EpubNavigationSource {
    Epub3Nav,
    Epub2Ncx,
    SpineFallback,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubTocEntry {
    pub depth: u16,
    pub label: String,
    pub target: Option<EpubLinkTarget>,
    pub unresolved_reason: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EpubNavigation {
    pub source: EpubNavigationSource,
    pub entries: Vec<EpubTocEntry>,
    pub warnings: Vec<String>,
}

fn fragment_decode(raw: &str) -> Result<Option<String>> {
    if raw.is_empty() {
        return Ok(None);
    }
    ensure!(
        raw.len() <= MAX_FRAGMENT_BYTES * 3,
        "EPUB fragment exceeds limit"
    );
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            ensure!(i + 2 < bytes.len(), "invalid fragment escape");
            out.push(u8::from_str_radix(
                std::str::from_utf8(&bytes[i + 1..i + 3])?,
                16,
            )?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let result = String::from_utf8(out)?;
    ensure!(
        !result.is_empty()
            && result.len() <= MAX_FRAGMENT_BYTES
            && !result.chars().any(char::is_control),
        "invalid fragment ID"
    );
    Ok(Some(result))
}
fn target_by_path(
    spine: &[EpubChapterInfo],
    path: &str,
    fragment: Option<String>,
) -> Result<EpubLinkTarget> {
    let mut matches = spine.iter().filter(|c| c.path == path);
    let chapter = matches
        .next()
        .context("target is not a readable EPUB spine chapter")?
        .chapter;
    ensure!(
        matches.next().is_none(),
        "target path is ambiguous (repeated spine resource)"
    );
    Ok(EpubLinkTarget { chapter, fragment })
}
fn relative_target(spine: &[EpubChapterInfo], base: &str, href: &str) -> Result<EpubLinkTarget> {
    ensure!(
        href.len() <= 8192 && !href.chars().any(char::is_control),
        "invalid navigation href"
    );
    let (part, fragment) = href
        .split_once('#')
        .map_or((href, None), |(p, f)| (p, Some(f)));
    let fragment = fragment.map(fragment_decode).transpose()?.flatten();
    let path = if part.is_empty() {
        base.to_owned()
    } else {
        resolve_href(base, part)?
    };
    target_by_path(spine, &path, fragment)
}
fn label(node: roxmltree::Node<'_, '_>) -> Result<String> {
    let mut text = String::new();
    for n in node.descendants().filter(|n| n.is_text()) {
        if let Some(t) = n.text() {
            ensure!(
                text.len().saturating_add(t.len()) <= 16384,
                "navigation label exceeds limit"
            );
            text.push_str(t);
            text.push(' ');
        }
    }
    let text = clean_text(&text);
    ensure!(!text.is_empty(), "empty navigation label");
    Ok(text)
}
fn named(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}
fn push(
    entries: &mut Vec<EpubTocEntry>,
    depth: u16,
    label: String,
    target: Result<EpubLinkTarget>,
) -> Result<()> {
    ensure!(
        entries.len() < MAX_NAV_ENTRIES && depth <= MAX_NAV_DEPTH,
        "EPUB navigation entry/depth budget exceeded"
    );
    let (target, unresolved_reason) = match target {
        Ok(t) => (Some(t), None),
        Err(e) => (None, Some(e.to_string())),
    };
    entries.push(EpubTocEntry {
        depth,
        label,
        target,
        unresolved_reason,
    });
    Ok(())
}
fn walk_nav(
    list: roxmltree::Node<'_, '_>,
    depth: u16,
    spine: &[EpubChapterInfo],
    base: &str,
    entries: &mut Vec<EpubTocEntry>,
) -> Result<()> {
    ensure!(
        depth <= MAX_NAV_DEPTH,
        "EPUB navigation nesting exceeds limit"
    );
    for item in list.children().filter(|n| named(*n, "li")) {
        if let Some(l) = item
            .children()
            .find(|n| named(*n, "a") || named(*n, "span"))
        {
            let label = label(l)?;
            let target = l
                .attribute("href")
                .context("navigation grouping has no destination")
                .and_then(|h| relative_target(spine, base, h));
            push(entries, depth, label, target)?;
        }
        for children in item
            .children()
            .filter(|n| named(*n, "ol") || named(*n, "ul"))
        {
            walk_nav(children, depth + 1, spine, base, entries)?;
        }
    }
    Ok(())
}
// Common declarative EPUB doctypes are inertly discarded before strict XML
// parse. Never permit a custom DTD, entity declaration, internal subset, or
// network resolution. The known EPUB2 external identifier is not fetched.
fn navigation_xml(source: &str) -> Result<Document<'_>> {
    let mut body = source.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if body.starts_with("<?xml") {
        let (_, rest) = body
            .split_once("?>")
            .context("unterminated XML declaration")?;
        body = rest.trim_start();
    }
    for known in [
        "<!DOCTYPE html>",
        r#"<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN" "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd">"#,
    ] {
        if let Some(rest) = body.strip_prefix(known) {
            body = rest.trim_start();
            break;
        }
    }
    xml(body)
}
fn parse_nav(bytes: &[u8], spine: &[EpubChapterInfo], base: &str) -> Result<Vec<EpubTocEntry>> {
    let source = decode_markup(bytes)?;
    let doc = navigation_xml(&source)?;
    let mut nodes = doc.descendants().filter(|n| {
        named(*n, "nav")
            && n.attributes().any(|a| {
                (a.name() == "type"
                    && a.namespace() == Some("http://www.idpf.org/2007/ops")
                    && a.value().split_whitespace().any(|v| v == "toc"))
                    || (a.name() == "role" && a.value().split_whitespace().any(|v| v == "doc-toc"))
            })
    });
    let root = nodes.next().context("EPUB3 nav does not contain a TOC")?;
    ensure!(
        nodes.next().is_none(),
        "ambiguous multiple EPUB3 TOC navigation elements"
    );
    let mut result = vec![];
    for list in root
        .children()
        .filter(|n| named(*n, "ol") || named(*n, "ul"))
    {
        walk_nav(list, 0, spine, base, &mut result)?;
    }
    ensure!(!result.is_empty(), "empty EPUB3 table of contents");
    Ok(result)
}
fn walk_ncx(
    parent: roxmltree::Node<'_, '_>,
    depth: u16,
    spine: &[EpubChapterInfo],
    base: &str,
    out: &mut Vec<EpubTocEntry>,
) -> Result<()> {
    ensure!(depth <= MAX_NAV_DEPTH, "EPUB NCX nesting exceeds limit");
    for item in parent.children().filter(|n| named(*n, "navPoint")) {
        let text = item
            .children()
            .find(|n| named(*n, "navLabel"))
            .and_then(|n| n.children().find(|n| named(*n, "text")))
            .context("NCX navPoint missing label")?;
        let destination = item
            .children()
            .find(|n| named(*n, "content"))
            .and_then(|n| n.attribute("src"))
            .context("NCX navPoint missing destination")
            .and_then(|h| relative_target(spine, base, h));
        push(out, depth, label(text)?, destination)?;
        walk_ncx(item, depth + 1, spine, base, out)?;
    }
    Ok(())
}
fn parse_ncx(bytes: &[u8], spine: &[EpubChapterInfo], base: &str) -> Result<Vec<EpubTocEntry>> {
    let source = decode_markup(bytes)?;
    let doc = navigation_xml(&source)?;
    let root = doc.root_element();
    ensure!(named(root, "ncx"), "invalid NCX root");
    let mut maps = root.children().filter(|n| named(*n, "navMap"));
    let map = maps.next().context("NCX missing navMap")?;
    ensure!(
        maps.next().is_none(),
        "ambiguous multiple NCX navMap elements"
    );
    let mut out = vec![];
    walk_ncx(map, 0, spine, base, &mut out)?;
    ensure!(!out.is_empty(), "empty NCX table of contents");
    Ok(out)
}
impl EpubReader {
    /// Read chapter outline from the single explicit EPUB3 NAV, then EPUB2
    /// spine NCX, then an honest spine-order fallback. Invalid optional
    /// navigation never makes otherwise readable chapters unavailable.
    pub fn navigation(&mut self) -> Result<EpubNavigation> {
        let mut warnings = vec![];
        if self.nav_documents.len() == 1 {
            let base = self.nav_documents[0].clone();
            match read_zip(&mut self.archive, &base).and_then(|b| parse_nav(&b, &self.spine, &base))
            {
                Ok(entries) => {
                    return Ok(EpubNavigation {
                        source: EpubNavigationSource::Epub3Nav,
                        entries,
                        warnings,
                    })
                }
                Err(e) => warnings.push(format!("EPUB3 navigation unavailable: {e}")),
            }
        } else if self.nav_documents.len() > 1 {
            warnings.push("Multiple EPUB3 NAV documents; no arbitrary selection made.".into());
        }
        if let Some(base) = self.ncx_document.clone() {
            match read_zip(&mut self.archive, &base).and_then(|b| parse_ncx(&b, &self.spine, &base))
            {
                Ok(entries) => {
                    return Ok(EpubNavigation {
                        source: EpubNavigationSource::Epub2Ncx,
                        entries,
                        warnings,
                    })
                }
                Err(e) => warnings.push(format!("EPUB2 navigation unavailable: {e}")),
            }
        }
        Ok(EpubNavigation {
            source: EpubNavigationSource::SpineFallback,
            warnings,
            entries: self
                .spine
                .iter()
                .map(|c| EpubTocEntry {
                    depth: 0,
                    label: c.path.clone(),
                    target: Some(EpubLinkTarget {
                        chapter: c.chapter,
                        fragment: None,
                    }),
                    unresolved_reason: None,
                })
                .collect(),
        })
    }
    /// Resolve the inert normalized archive-relative URI from a LayoutRun.
    /// It is intentionally not a filesystem path, URL, or raw untrusted href.
    pub fn resolve_layout_link(&self, current_chapter: u32, link: &str) -> Result<EpubLinkTarget> {
        ensure!(
            current_chapter > 0 && current_chapter <= self.chapter_count(),
            "invalid current EPUB chapter"
        );
        ensure!(
            !link.is_empty() && link.len() <= 8192 && !link.chars().any(char::is_control),
            "invalid EPUB layout link"
        );
        if let Some(f) = link.strip_prefix('#') {
            return Ok(EpubLinkTarget {
                chapter: current_chapter,
                fragment: fragment_decode(f)?,
            });
        }
        let (path, fragment) = link
            .split_once('#')
            .map_or((link, None), |(p, f)| (p, Some(f)));
        zip_name(path)?;
        ensure!(
            !path.contains('?'),
            "query-bearing chapter links unsupported"
        );
        target_by_path(
            &self.spine,
            path,
            fragment.map(fragment_decode).transpose()?.flatten(),
        )
    }
    /// Load destination and verify fragment in one parse. No fallback to a
    /// different chapter or arbitrary duplicate ID.
    pub fn read_target_layout(
        &mut self,
        target: &EpubLinkTarget,
    ) -> Result<(PublicationLayout, EpubResolvedTarget)> {
        let layout = self.read_chapter_layout(target.chapter)?;
        let block_index = target
            .fragment
            .as_ref()
            .map(|fragment| {
                ensure!(
                    fragment.len() <= MAX_FRAGMENT_BYTES
                        && !fragment.is_empty()
                        && !fragment.chars().any(char::is_control),
                    "invalid EPUB fragment ID"
                );
                layout
                    .fragment_targets
                    .get(fragment)
                    .copied()
                    .filter(|i| *i < layout.blocks.len())
                    .context("EPUB fragment is missing, hidden, or ambiguous")
            })
            .transpose()?;
        Ok((
            layout,
            EpubResolvedTarget {
                target: target.clone(),
                block_index,
            },
        ))
    }
    pub fn resolve_target(&mut self, target: &EpubLinkTarget) -> Result<EpubResolvedTarget> {
        self.read_target_layout(target)
            .map(|(_, resolved)| resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};
    fn book(path: &Path, mode: u8) {
        let mut z = ZipWriter::new(File::create(path).unwrap());
        let opts = SimpleFileOptions::default();
        let nav = if mode == 1 || mode == 3 {
            r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#
        } else {
            ""
        };
        let ncx = if mode == 2 || mode == 3 {
            r#"<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#
        } else {
            ""
        };
        let toc = if mode == 2 || mode == 3 {
            r#"toc="ncx""#
        } else {
            ""
        };
        let package = format!(
            r#"<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Native book</dc:title></metadata><manifest>
            <item id="one" href="text/one.xhtml" media-type="application/xhtml+xml"/>
            <item id="two" href="text/two.xhtml" media-type="application/xhtml+xml"/>{nav}{ncx}
            </manifest><spine {toc}><itemref idref="one"/><itemref idref="two"/></spine></package>"#
        );
        let good_nav = r#"<?xml version="1.0"?><!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <nav epub:type="toc"><ol>
            <li><a href="text/one.xhtml#start">First</a><ol>
                <li><a href="text/two.xhtml#%E6%B8%AC%E5%AE%9A">Measurement</a></li>
                <li><a href="https://example.invalid/private">External</a></li>
                <li><a href="text/two.xhtml#duplicate">Ambiguous fragment</a></li>
            </ol></li><li><span>Grouping</span><ol><li><a href="text/two.xhtml">Second</a></li></ol></li>
            </ol></nav><nav epub:type="landmarks"><ol><li><a href="text/one.xhtml">Not TOC</a></li></ol></nav>
            </body></html>"#;
        let bad_nav = r#"<!DOCTYPE html [<!ENTITY injected SYSTEM "file:///private">]><html xmlns="http://www.w3.org/1999/xhtml"><body>&injected;</body></html>"#;
        let ncx_doc = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN" "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd">
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap><navPoint id="p1">
<navLabel><text>Legacy first</text></navLabel><content src="text/one.xhtml#start"/>
<navPoint id="p2"><navLabel><text>Legacy measurement</text></navLabel><content src="text/two.xhtml#%E6%B8%AC%E5%AE%9A"/></navPoint>
</navPoint></navMap></ncx>"#;
        for (name, value) in [
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/book.opf"/></rootfiles></container>"#,
            ),
            ("OPS/book.opf", &package),
            (
                "OPS/text/one.xhtml",
                r##"<html><body><h1 id="start">Start</h1><p><a href="two.xhtml#%E6%B8%AC%E5%AE%9A">Measurement</a><a href="#start">Back</a><a href="https://example.invalid">Remote</a></p></body></html>"##,
            ),
            (
                "OPS/text/two.xhtml",
                r#"<html><body><p id="測定">Target</p><p id="duplicate">One</p><p id="duplicate">Two</p><p hidden id="hidden">Hidden</p></body></html>"#,
            ),
            ("OPS/nav.xhtml", if mode == 3 { bad_nav } else { good_nav }),
            ("OPS/toc.ncx", ncx_doc),
        ] {
            z.start_file(name, opts).unwrap();
            z.write_all(value.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    #[test]
    fn actual_epub_navigation_destinations_and_fallbacks() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("book.epub");
        book(&path, 1);
        let before = std::fs::read(&path).unwrap();
        let mut r = EpubReader::open(&path).unwrap();
        let nav = r.navigation().unwrap();
        assert_eq!(nav.source, EpubNavigationSource::Epub3Nav);
        assert_eq!(nav.entries.len(), 6);
        assert_eq!(nav.entries[1].depth, 1);
        assert_eq!(
            nav.entries[1].target.as_ref().unwrap().fragment.as_deref(),
            Some("測定")
        );
        assert!(nav.entries[2].target.is_none());
        assert!(nav.entries[4].target.is_none());
        assert_eq!(
            r.resolve_target(nav.entries[1].target.as_ref().unwrap())
                .unwrap()
                .block_index,
            Some(0)
        );
        assert!(r
            .resolve_target(nav.entries[3].target.as_ref().unwrap())
            .is_err());
        let first = r.read_chapter_layout(1).unwrap();
        let uri = first
            .blocks
            .iter()
            .flat_map(|b| &b.runs)
            .find(|r| r.text.contains("Measurement"))
            .unwrap()
            .link
            .as_deref()
            .unwrap();
        let target = r.resolve_layout_link(1, uri).unwrap();
        assert_eq!(
            target,
            EpubLinkTarget {
                chapter: 2,
                fragment: Some("測定".into())
            }
        );
        assert_eq!(r.resolve_target(&target).unwrap().block_index, Some(0));
        assert_eq!(r.resolve_layout_link(1, "#start").unwrap().chapter, 1);
        assert!(r.resolve_layout_link(1, "https://example.invalid").is_err());
        assert!(r.resolve_layout_link(1, "OPS/text/two.xhtml#%00").is_err());
        assert!(r.resolve_layout_link(1, "../two.xhtml").is_err());
        assert!(r
            .resolve_target(&EpubLinkTarget {
                chapter: 2,
                fragment: Some("hidden".into())
            })
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        drop(r);
        for mode in [0, 2, 3] {
            book(&path, mode);
            let mut r = EpubReader::open(&path).unwrap();
            let nav = r.navigation().unwrap();
            if mode == 0 {
                assert_eq!(nav.source, EpubNavigationSource::SpineFallback);
            } else {
                assert_eq!(nav.source, EpubNavigationSource::Epub2Ncx);
                assert_eq!(nav.entries[1].depth, 1);
                assert_eq!(
                    r.resolve_target(nav.entries[1].target.as_ref().unwrap())
                        .unwrap()
                        .block_index,
                    Some(0)
                );
                assert_eq!(!nav.warnings.is_empty(), mode == 3);
            }
        }
    }
}
