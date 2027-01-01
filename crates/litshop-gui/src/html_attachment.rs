//! Stored HTML always uses the offline publication reader, never the OS browser.
use std::path::Path;

use anyhow::{Result, ensure};
use litshop_pdf::publication::{PublicationLayout, read_html_layout};

pub(super) fn is_html(media_type: &str, file_name: &str) -> bool {
    let mime = media_type.split(';').next().unwrap_or_default().trim();
    mime.eq_ignore_ascii_case("text/html")
        || mime.eq_ignore_ascii_case("application/xhtml+xml")
        || Path::new(file_name).extension().and_then(|s| s.to_str()).is_some_and(|ext| {
            ["html", "htm", "xhtml", "xht"].iter().any(|expected| ext.eq_ignore_ascii_case(expected))
        })
}

pub(super) fn load(path: &Path) -> Result<PublicationLayout> {
    let layout = read_html_layout(path)?;
    ensure!(!layout.blocks.is_empty(), "此网页没有可显示的静态内容；阅读器不执行脚本");
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_pdf::publication::LayoutKind;

    #[test]
    fn recognized_snapshots_route_to_an_offline_layout() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let bytes = br#"<html><head><script>privateScript()</script></head><body>
          <h1 id="title">Original title</h1><p>Research body</p>
          <img src="https://example.invalid/x.png" alt="remote"/>
          <img src="figures/picture.png" alt="local"/></body></html>"#;
        for (name, mime) in [
            ("page.XHTML", "application/octet-stream"),
            ("page.XhT", ""),
            ("page.HtM", ""),
            ("page.html", "text/plain"),
            ("snapshot", "Text/HTML; charset=UTF-8"),
            ("no-extension", " application/xhtml+xml ; charset=utf-8 "),
        ] {
            assert!(is_html(mime, name));
            let path = dir.path().join(name);
            std::fs::write(&path, bytes)?;
            let layout = load(&path)?;
            assert!(matches!(layout.blocks[layout.fragment_targets["title"]].kind, LayoutKind::Heading { level: 1 }));
            let text: String = layout.blocks.iter().flat_map(|b| &b.runs).map(|r| r.text.as_str()).collect();
            assert!(text.contains("Original title") && text.contains("Research body") && text.contains("remote"));
            assert!(!text.contains("privateScript"));
            let resources: Vec<_> = layout.blocks.iter().filter_map(|b| match &b.kind {
                LayoutKind::Image { resource, .. } => Some(resource.as_str()),
                _ => None,
            }).collect();
            assert_eq!(resources, ["figures/picture.png"]);
            assert_eq!(std::fs::read(path)?, bytes);
        }
        assert!(!is_html("text/html-not", "unrelated.html.txt"));
        let path = dir.path().join("script-only.html");
        std::fs::write(&path, "<html><body><script>void 0</script></body></html>")?;
        assert!(load(&path).is_err());
        Ok(())
    }
}
