//! Strict projection from a stored independent annotation into a PDF export.
//! Do not synthesize a region or substitute another annotation kind.
use crate::{AnnotationKind, ExportAnnotation, PdfAnchor, Rect};
use anyhow::{anyhow, ensure, Context, Result};
use serde_json::Value;

/// The caller selects records belonging to the exact source unit, attachment
/// version and display version. The projection refuses unresolved geometry,
/// unknown types, malformed explicit color, and lossy multi-region coercion.
pub fn project_stored_annotation(
    kind: &str,
    page_zero_based: Option<u32>,
    timestamp_ms: Option<u64>,
    anchor: &Value,
    color: Option<&str>,
    text: &str,
    comment: &str,
) -> Result<ExportAnnotation> {
    let kind = match kind {
        "highlight" => AnnotationKind::Highlight,
        "underline" => AnnotationKind::Underline,
        "strikeout" => AnnotationKind::Strikeout,
        "square" => AnnotationKind::Square,
        "comment" | "text" => AnnotationKind::TextComment,
        _ => return Err(anyhow!("unsupported PDF annotation kind")),
    };
    ensure!(timestamp_ms.is_none(), "non-PDF annotation");
    ensure!(
        anchor.get("coordinate_space").and_then(Value::as_str)
            == Some("normalized-visible-top-left-v1"),
        "unverified PDF coordinate space"
    );
    let page = page_zero_based
        .and_then(|p| p.checked_add(1))
        .context("missing or invalid PDF page")?;
    let rect: Rect = serde_json::from_value(
        anchor.get("rect").context("missing PDF rectangle")?.clone(),
    )
    .context("invalid PDF rectangle")?;
    // A legacy absent/empty list means a single rectangle; a present malformed
    // list must never fall back to a bounding box that paints extra text.
    let rects: Vec<Rect> = match anchor.get("rects") {
        None => Vec::new(),
        Some(value) => {
            let values = value.as_array().context("invalid rectangle list")?;
            ensure!(values.len() <= 10_000, "too many rectangles");
            serde_json::from_value(value.clone()).context("invalid rectangle list")?
        }
    };
    ensure!(
        rects.len() <= 1
            || matches!(
                kind,
                AnnotationKind::Highlight | AnnotationKind::Underline | AnnotationKind::Strikeout
            ),
        "unsupported multiple rectangles for this annotation kind"
    );
    let anchor_geometry = PdfAnchor {
        page,
        rect,
        rects,
        quote: Some(text.to_owned()),
        prefix: None,
        suffix: None,
    };
    anchor_geometry.validate_geometry()?;
    let rgba = if let Some(value) = anchor.get("external_rgba") {
        let rgba: [u8; 4] =
            serde_json::from_value(value.clone()).context("invalid reviewed external color")?;
        ensure!(rgba[3] > 0, "invisible reviewed external annotation");
        rgba
    } else {
        let rgb = color.unwrap_or("#F6CB38");
        let digits = rgb.strip_prefix('#').unwrap_or(rgb);
        ensure!(
            digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "invalid annotation color"
        );
        let rgb = u32::from_str_radix(digits, 16)?;
        [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 150]
    };
    // Keep both fields in the typed annotation; the native exporter writes the
    // comment (or quote where no comment exists) into PDF /Contents.
    let contents = if comment.is_empty() { text } else { comment };
    ensure!(contents.len() <= 64 * 1024 && !contents.contains('\0'), "invalid annotation contents");
    Ok(ExportAnnotation {
        kind,
        anchor: anchor_geometry,
        color: rgba,
        comment: (!comment.is_empty()).then(|| comment.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn anchor() -> Value {
        json!({
            "coordinate_space":"normalized-visible-top-left-v1",
            "rect":[0.1,0.2,0.6,0.5],
            "rects":[[0.1,0.2,0.6,0.3],[0.1,0.4,0.6,0.5]],
        })
    }
    fn project(kind: &str, a: &Value) -> Result<ExportAnnotation> {
        project_stored_annotation(kind, Some(0), None, a, Some("#112233"), "quote", "comment")
    }
    #[test]
    fn keeps_exact_multiline_regions_and_color() {
        let mut a = anchor();
        a["external_rgba"] = json!([10, 20, 30, 75]);
        let p = project("underline", &a).unwrap();
        assert_eq!(p.kind, AnnotationKind::Underline);
        assert_eq!(p.anchor.page, 1);
        assert_eq!(p.anchor.effective_rects(), &[[0.1,0.2,0.6,0.3],[0.1,0.4,0.6,0.5]]);
        assert_eq!(p.color, [10,20,30,75]);
        assert_eq!(p.anchor.quote.as_deref(), Some("quote"));
        assert_eq!(p.comment.as_deref(), Some("comment"));
    }
    #[test]
    fn never_substitutes_unknown_kind_or_geometry() {
        let mut a = anchor();
        for kind in ["image", "ink", "unknown", "square", "comment"] {
            assert!(project(kind, &a).is_err(), "{kind}");
        }
        a["rects"] = json!([[0.1,0.2,0.6,0.3], [0.2,0.5,0.7,0.7]]);
        assert!(project("highlight", &a).is_err());
        a["rects"] = json!(["bad-region"]);
        assert!(project("highlight", &a).is_err());
        a["rects"] = json!(null);
        assert!(project("highlight", &a).is_err());
    }
    #[test]
    fn legacy_single_rectangle_requires_verified_coordinate_space() {
        let mut a = anchor();
        a.as_object_mut().unwrap().remove("rects");
        let p = project("comment", &a).unwrap();
        assert_eq!(p.kind, AnnotationKind::TextComment);
        assert_eq!(p.anchor.effective_rects(), &[[0.1,0.2,0.6,0.5]]);
        assert_eq!(p.color, [17,34,51,150]);
        a["rect"] = json!(null);
        assert!(project("comment", &a).is_err());
        a = anchor();
        a["coordinate_space"] = json!("unknown");
        assert!(project("highlight", &a).is_err());
    }
    #[test]
    fn refuses_invalid_pages_media_and_explicit_colors() {
        let mut a = anchor();
        for page in [None, Some(u32::MAX)] {
            assert!(project_stored_annotation("highlight", page, None, &a, None, "", "").is_err());
        }
        assert!(project_stored_annotation("highlight", Some(0), Some(1), &a, None, "", "").is_err());
        assert!(project_stored_annotation("highlight", Some(0), None, &a, Some("#123"), "", "").is_err());
        a["external_rgba"] = json!([1,2,3,0]);
        assert!(project("highlight", &a).is_err());
        a["external_rgba"] = json!([1,2,3,256]);
        assert!(project("highlight", &a).is_err());
    }
}
