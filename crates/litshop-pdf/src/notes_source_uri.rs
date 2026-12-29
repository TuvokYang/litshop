//! Stable local literature-reference URIs. Never dereference URLs here.
//! Markdown URIs retain bounded version/geometry/time/chapter/fragment
//! references; verbose quote/context and arbitrary-length multi-quad anchors
//! are preserved by the lossless typed envelope.
use super::*;
use crate::Rect;
const URI_LIMIT: usize = 4096;
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char)
        } else {
            out.push_str(&format!("%{b:02X}"))
        }
    }
    out
}
fn decode(s: &str) -> Result<String> {
    let bytes = s.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            ensure!(i + 2 < bytes.len(), "invalid URI escape");
            result.push(u8::from_str_radix(
                std::str::from_utf8(&bytes[i + 1..i + 3])?,
                16,
            )?);
            i += 3;
        } else {
            result.push(bytes[i]);
            i += 1;
        }
    }
    Ok(String::from_utf8(result)?)
}
fn encode_rect(r: Rect) -> String {
    format!("{},{},{},{}", r[0], r[1], r[2], r[3])
}
fn parse_rect(s: &str) -> Result<Rect> {
    let values = s
        .split(',')
        .map(str::parse::<f32>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let rect: Rect = values
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid URI rectangle"))?;
    crate::validate_rect(rect)?;
    Ok(rect)
}
pub(super) fn build_uri(s: &SourceLink) -> String {
    let mut url = format!("lit://unit/{}", s.unit_id);
    if let Some(v) = &s.attachment_id {
        url.push_str("/attachment/");
        url.push_str(v);
    }
    if let Some(v) = &s.annotation_id {
        url.push_str("/annotation/");
        url.push_str(v);
    }
    if let Some(v) = s.block_id {
        url.push_str(&format!("/block/{v}"));
    }
    let mut query = Vec::new();
    if let Some(page) = s.anchor.as_ref().map(|a| a.page).or(s.page) {
        query.push(format!("page={page}"));
    }
    if let Some(v) = s.attachment_version {
        query.push(format!("version={v}"));
    }
    if let Some(v)=s.unit_revision{query.push(format!("unit_revision={v}"));}
    if let Some(v)=&s.annotation_sha256{query.push(format!("annotation_sha256={v}"));}
    if let Some(v)=&s.source_sha256{query.push(format!("source_sha256={v}"));}
    if let Some(v) = &s.delta_id {
        query.push(format!("delta={v}"));
    }
    if let Some(v) = s.timestamp_ms {
        query.push(format!("time_ms={v}"));
    }
    if let Some(v) = s.end_timestamp_ms {
        query.push(format!("end_ms={v}"));
    }
    if let Some(v) = s.chapter {
        query.push(format!("chapter={v}"));
    }
    if let Some(v) = &s.fragment {
        query.push(format!("fragment={}", encode(v)));
    }
    if let Some(a) = &s.anchor {
        let geometry = format!(
            "rect={}&rects={}",
            encode_rect(a.rect),
            a.effective_rects()
                .iter()
                .map(|r| encode_rect(*r))
                .collect::<Vec<_>>()
                .join(";")
        );
        // Large anchors remain fully available in the typed lossless note.
        // Never silently truncate individual geometry: omit it as a group.
        if url.len() + 1 + query.iter().map(|q| q.len() + 1).sum::<usize>() + geometry.len()
            <= URI_LIMIT
        {
            query.push(geometry);
        }
    }
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query.join("&"));
    }
    url
}
impl SourceLink {
    pub fn new(unit_id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            unit_id: unit_id.into(),
            attachment_id: None,
            attachment_version: None,
            delta_id: None,
            page: None,
            timestamp_ms: None,
            end_timestamp_ms: None,
            chapter: None,
            fragment: None,
            annotation_id: None,
            unit_revision:None,annotation_sha256:None,source_sha256:None,
            block_id: None,
            anchor: None,
            label: label.into(),
        }
    }
    pub fn to_uri(&self) -> Result<String> {
        validate_source(self)?;
        let url = build_uri(self);
        ensure!(url.len() <= URI_LIMIT, "local source URI too long");
        Ok(url)
    }
    /// Parse only local structured source URIs. A page-only URI becomes an
    /// explicit page destination with no fabricated bounding box.
    pub fn from_uri(url: &str, label: impl Into<String>) -> Result<Self> {
        ensure!(url.len() <= URI_LIMIT, "local source URI too long");
        let rest = url
            .strip_prefix("lit://unit/")
            .context("not a local literature source URI")?;
        let (path, query) = rest
            .split_once('?')
            .map_or((rest, None), |(p, q)| (p, Some(q)));
        let mut parts = path.split('/');
        let mut link = Self::new(parts.next().context("missing source unit")?, label);
        while let Some(tag) = parts.next() {
            let v = parts.next().context("missing source URI path value")?;
            match tag {
                "attachment" if link.attachment_id.is_none() => link.attachment_id = Some(v.into()),
                "annotation" if link.annotation_id.is_none() => link.annotation_id = Some(v.into()),
                "block" if link.block_id.is_none() => link.block_id = Some(v.parse()?),
                _ => anyhow::bail!("unknown or duplicate source URI path tag"),
            }
        }
        let mut page = None;
        let mut rect = None;
        let mut rects = None;
        let mut seen = HashSet::new();
        if let Some(query) = query {
            for pair in query.split('&') {
                let (k, v) = pair.split_once('=').context("invalid source URI query")?;
                ensure!(seen.insert(k), "duplicate source URI query key");
                match k {
                    "page" => page = Some(v.parse::<u32>()?),
                    "rect" => rect = Some(parse_rect(v)?),
                    "rects" => {
                        rects = Some(v.split(';').map(parse_rect).collect::<Result<Vec<_>>>()?)
                    }
                    "version" => link.attachment_version = Some(v.parse()?),
                    "unit_revision" => link.unit_revision=Some(v.parse()?),
                    "annotation_sha256" => link.annotation_sha256=Some(v.to_owned()),
                    "source_sha256" => link.source_sha256=Some(v.to_owned()),
                    "delta" => link.delta_id = Some(v.into()),
                    "time_ms" => link.timestamp_ms = Some(v.parse()?),
                    "end_ms" => link.end_timestamp_ms = Some(v.parse()?),
                    "chapter" => link.chapter = Some(v.parse()?),
                    "fragment" => link.fragment = Some(decode(v)?),
                    _ => anyhow::bail!("unknown source URI query key"),
                }
            }
        }
        if let Some(page) = page {
            if let Some(rect) = rect {
                let a = PdfAnchor {
                    page,
                    rect,
                    rects: rects.unwrap_or_default(),
                    quote: None,
                    prefix: None,
                    suffix: None,
                };
                a.validate_geometry()?;
                link.anchor = Some(a);
            } else {
                ensure!(
                    rects.is_none(),
                    "constituent rectangles without bounding geometry"
                );
                link.page = Some(page);
            }
        } else {
            ensure!(rect.is_none() && rects.is_none(), "geometry without page");
        }
        validate_source(&link)?;
        Ok(link)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_versioned_geometry_time_chapter_roundtrip() {
        let mut s = SourceLink::new("unit", "evidence");
        s.attachment_id = Some("a".into());
        s.attachment_version = Some(2);
        s.delta_id = Some("edited".into());
        s.anchor = Some(
            PdfAnchor::from_rects(4, vec![[0.1, 0.1, 0.4, 0.2], [0.1, 0.3, 0.5, 0.4]], None)
                .unwrap(),
        );
        let uri = s.to_uri().unwrap();
        assert_eq!(s, SourceLink::from_uri(&uri, "evidence").unwrap());
        s.anchor = None;
        s.delta_id = None;
        s.timestamp_ms = Some(1250);
        s.end_timestamp_ms = Some(5400);
        assert_eq!(
            s,
            SourceLink::from_uri(&s.to_uri().unwrap(), "evidence").unwrap()
        );
        s.timestamp_ms = None;
        s.end_timestamp_ms = None;
        s.chapter = Some(3);
        s.fragment = Some("研究 # section".into());
        assert_eq!(
            s,
            SourceLink::from_uri(&s.to_uri().unwrap(), "evidence").unwrap()
        );
        assert!(
            SourceLink::from_uri("lit://unit/a/attachment/b?version=1&version=2", "x").is_err()
        );
        assert!(
            SourceLink::from_uri("lit://unit/a/attachment/b?page=1&rect=0,0,2,2", "x").is_err()
        );
    }
}
