//! Read-only annotation dictionary metadata. PDFium-render's high-level
//! stroke_color() fallback incorrectly casts annotation handles to page-object
//! handles for AP-backed external annotations; never call it for input PDFs.
//! A bounded strict independent parser supplies only declared metadata. Native
//! PDFium still supplies actual page geometry, text and render evidence.
use super::*;
use lopdf::content::Content;
use lopdf::{Dictionary, Document, LoadOptions, Object};
use std::collections::BTreeMap;

const MAX_METADATA_FILE: u64 = 64 * 1024 * 1024;
const MAX_OBJECT_STREAM: usize = 16 * 1024 * 1024;
const MAX_AP_BYTES: usize = 1024 * 1024;
const MAX_OBJECTS: usize = 250_000;
const MAX_AP_OPERATIONS: usize = 8192;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationAppearance {
    StandardDefault,
    /// Bounded simple vector-only normal appearance. Metadata can reconstruct
    /// a standard markup; exact custom paint is NOT promised.
    SimpleVector {
        sha256: String,
    },
    Unsupported {
        reason: String,
    },
    Unverified,
}
impl Default for AnnotationAppearance {
    fn default() -> Self {
        Self::Unverified
    }
}
impl AnnotationAppearance {
    pub(crate) fn supported(&self) -> bool {
        matches!(self, Self::StandardDefault | Self::SimpleVector { .. })
    }
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RawAnnotation {
    pub subtype: String,
    pub rect: Option<[f64; 4]>,
    pub name: Option<String>,
    pub creator: Option<String>,
    pub contents: Option<String>,
    pub color: Option<[u8; 4]>,
    pub appearance: AnnotationAppearance,
    pub visible: bool,
    pub metadata_reason: Option<String>,
}
#[derive(Debug)]
pub(crate) struct RawAnnotationDocument {
    pub pages: BTreeMap<u32, Vec<RawAnnotation>>,
}
fn object<'a>(doc: &'a Document, value: &'a Object) -> Result<&'a Object> {
    Ok(doc.dereference(value)?.1)
}
fn value<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    dict.get(key).ok().and_then(|o| object(doc, o).ok())
}
fn optional<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Result<Option<&'a Object>> {
    match dict.get(key) {
        Ok(v) => Ok(Some(object(doc, v)?)),
        Err(_) => Ok(None),
    }
}
fn number(o: &Object) -> Option<f64> {
    o.as_float_f64().ok().filter(|n| n.is_finite())
}
fn name(o: &Object) -> Option<&[u8]> {
    o.as_name().ok()
}
fn text(doc: &Document, dict: &Dictionary, key: &[u8]) -> Result<Option<String>> {
    let Some(o) = optional(doc, dict, key)? else {
        return Ok(None);
    };
    let Object::String(bytes, _) = o else {
        anyhow::bail!("invalid annotation text-string type")
    };
    ensure!(
        bytes.len() <= 128 * 1024,
        "annotation dictionary string exceeds limit"
    );
    let s = lopdf::decode_text_string(o)?;
    ensure!(s.len() <= 64 * 1024, "annotation text exceeds limit");
    Ok((!s.is_empty()).then_some(s))
}
fn rect(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<[f64; 4]> {
    let arr = value(doc, dict, key)?.as_array().ok()?;
    if arr.len() != 4 {
        return None;
    }
    let a = arr.iter().map(number).collect::<Option<Vec<_>>>()?;
    if a.iter().any(|n| n.abs() > 1e7) {
        return None;
    }
    let r = [
        a[0].min(a[2]),
        a[1].min(a[3]),
        a[0].max(a[2]),
        a[1].max(a[3]),
    ];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}
fn explicit_color(doc: &Document, d: &Dictionary) -> Option<[u8; 4]> {
    let c = value(doc, d, b"C")?.as_array().ok()?;
    let v = c.iter().map(number).collect::<Option<Vec<_>>>()?;
    if v.iter().any(|n| !(0.0..=1.0).contains(n)) {
        return None;
    }
    let [r, g, b] = match v.as_slice() {
        [gray] => [*gray, *gray, *gray],
        [r, g, b] => [*r, *g, *b],
        _ => return None,
    };
    let alpha = match optional(doc, d, b"CA").ok()? {
        Some(v) => number(v)?,
        None => 1.0,
    };
    if !(0.0..=1.0).contains(&alpha) {
        return None;
    }
    Some([r, g, b, alpha].map(|n| (n * 255.0).round() as u8))
}
fn safe_resources(
    doc: &Document,
    dict: &Dictionary,
) -> Result<std::collections::BTreeSet<Vec<u8>>> {
    let mut known = std::collections::BTreeSet::new();
    let Some(resources) = optional(doc, dict, b"Resources")? else {
        return Ok(known);
    };
    let resources = resources.as_dict()?;
    for (key, entry) in resources.iter() {
        match key.as_slice() {
            b"ProcSet" => {} // inert PDF procedure set declarations
            b"ExtGState" => {
                let states = object(doc, entry)?.as_dict()?;
                ensure!(states.len() <= 32, "too many appearance graphics states");
                for (state_name, state) in states.iter() {
                    ensure!(
                        state_name.len() <= 128,
                        "appearance state name exceeds limit"
                    );
                    known.insert(state_name.clone());
                    let state = object(doc, state)?.as_dict()?;
                    for (k, v) in state.iter() {
                        let v = object(doc, v)?;
                        match k.as_slice() {
                            b"Type" => ensure!(
                                name(v) == Some(b"ExtGState"),
                                "unknown graphics-state type"
                            ),
                            b"BM" => ensure!(
                                matches!(name(v), Some(b"Normal" | b"Multiply")),
                                "unsupported appearance blend mode"
                            ),
                            b"CA" | b"ca" => ensure!(
                                number(v).is_some_and(|n| (0.0..=1.0).contains(&n)),
                                "invalid appearance opacity"
                            ),
                            b"AIS" => ensure!(
                                matches!(v, Object::Boolean(false)),
                                "unsupported alpha state"
                            ),
                            b"SMask" => {
                                ensure!(name(v) == Some(b"None"), "unsupported appearance mask")
                            }
                            _ => anyhow::bail!("unsupported appearance graphics state"),
                        }
                    }
                }
            }
            _ => anyhow::bail!("appearance uses non-vector or unknown resource"),
        }
    }
    Ok(known)
}
fn safe_operand(obj: &Object, depth: u8) -> bool {
    if depth > 3 {
        return false;
    }
    match obj {
        Object::Integer(_) | Object::Real(_) => number(obj).is_some_and(|n| n.abs() <= 1e7),
        Object::Name(n) => n.len() <= 128,
        Object::Array(v) => v.len() <= 32 && v.iter().all(|o| safe_operand(o, depth + 1)),
        _ => false,
    }
}
fn appearance(
    doc: &Document,
    d: &Dictionary,
    subtype: &str,
    declared: Option<[u8; 4]>,
) -> AnnotationAppearance {
    let Some(ap) = d.get(b"AP").ok() else {
        return AnnotationAppearance::StandardDefault;
    };
    let result = (|| -> Result<String> {
        let ap = object(doc, ap)?.as_dict()?;
        ensure!(ap.len() == 1, "alternate appearance states are unsupported");
        let stream = value(doc, ap, b"N")
            .context("missing normal appearance")?
            .as_stream()?;
        ensure!(
            value(doc, &stream.dict, b"Subtype").and_then(name) == Some(b"Form"),
            "normal appearance is not a vector Form"
        );
        ensure!(
            rect(doc, &stream.dict, b"BBox").is_some(),
            "invalid appearance bounds"
        );
        if let Some(matrix) = optional(doc, &stream.dict, b"Matrix")? {
            let arr = matrix.as_array()?;
            ensure!(
                arr.len() == 6
                    && arr
                        .iter()
                        .all(|v| number(v).is_some_and(|n| n.abs() <= 1e7)),
                "invalid appearance transform"
            );
        }
        // A transparency group, optional content, image/form XObjects, external
        // resources or active appearance actions are not interpreted as markup.
        for (k, _) in stream.dict.iter() {
            ensure!(
                matches!(
                    k.as_slice(),
                    b"Type"
                        | b"Subtype"
                        | b"BBox"
                        | b"Matrix"
                        | b"Resources"
                        | b"Length"
                        | b"Filter"
                        | b"DecodeParms"
                        | b"FormType"
                ),
                "unsupported appearance stream metadata"
            );
        }
        let states = safe_resources(doc, &stream.dict)?;
        let bytes = stream.decompressed_content_with_limit(MAX_AP_BYTES)?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_AP_BYTES,
            "empty or oversized appearance"
        );
        let body = Content::decode_strict(&bytes)?;
        ensure!(
            !body.operations.is_empty() && body.operations.len() <= MAX_AP_OPERATIONS,
            "appearance operation budget exceeded"
        );
        let mut paint = false;
        let mut depth = 0usize;
        let mut matched_color = false;
        let check_color = matches!(subtype, "Highlight" | "Underline" | "Strikeout");
        for op in body.operations {
            let k = op.operator.as_str();
            ensure!(
                matches!(
                    k,
                    "q" | "Q"
                        | "cm"
                        | "gs"
                        | "w"
                        | "J"
                        | "j"
                        | "M"
                        | "d"
                        | "ri"
                        | "i"
                        | "m"
                        | "l"
                        | "c"
                        | "v"
                        | "y"
                        | "h"
                        | "re"
                        | "S"
                        | "s"
                        | "f"
                        | "F"
                        | "f*"
                        | "B"
                        | "B*"
                        | "b"
                        | "b*"
                        | "n"
                        | "W"
                        | "W*"
                        | "RG"
                        | "rg"
                        | "G"
                        | "g"
                        | "K"
                        | "k"
                ),
                "non-vector or unknown appearance operator"
            );
            ensure!(
                op.operands.len() <= 16 && op.operands.iter().all(|v| safe_operand(v, 0)),
                "unsupported appearance operands"
            );
            if k == "gs" {
                let [Object::Name(state)] = op.operands.as_slice() else {
                    anyhow::bail!("invalid appearance graphics-state reference")
                };
                ensure!(
                    states.contains(state),
                    "undeclared appearance graphics-state reference"
                );
            }
            if check_color && matches!(k, "rg" | "RG" | "g" | "G" | "k" | "K") {
                let rgb = op
                    .operands
                    .iter()
                    .map(number)
                    .collect::<Option<Vec<_>>>()
                    .context("non-numeric appearance color")?;
                let rgb = match rgb.as_slice() {
                    [gray] => [*gray, *gray, *gray],
                    [r, g, b] => [*r, *g, *b],
                    _ => anyhow::bail!("unsupported appearance color space"),
                };
                let expected = declared.context("missing declared markup color")?;
                ensure!(
                    rgb.iter()
                        .zip(expected)
                        .all(|(a, b)| (*a - b as f64 / 255.).abs() <= 0.015),
                    "appearance color differs from declared markup color"
                );
                matched_color = true;
            }
            if k == "q" {
                depth += 1;
                ensure!(depth <= 32, "appearance graphics-state depth exceeded");
            }
            if k == "Q" {
                depth = depth
                    .checked_sub(1)
                    .context("unbalanced appearance graphics state")?;
            }
            if matches!(k, "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*") {
                paint = true;
            }
        }
        ensure!(
            depth == 0 && paint,
            "appearance lacks balanced visible vector paint"
        );
        ensure!(
            !check_color || matched_color,
            "appearance has no explicit matching markup color"
        );
        Ok(format!("{:x}", Sha256::digest(&bytes)))
    })();
    match result {
        Ok(sha256) => AnnotationAppearance::SimpleVector { sha256 },
        Err(e) => AnnotationAppearance::Unsupported {
            reason: e.to_string(),
        },
    }
}
fn read_one(doc: &Document, d: &Dictionary) -> Result<RawAnnotation> {
    let subtype = value(doc, d, b"Subtype")
        .and_then(name)
        .and_then(|n| std::str::from_utf8(n).ok())
        .unwrap_or("Unknown")
        .to_owned();
    ensure!(subtype.len() <= 128, "annotation subtype too long");
    let flags = match optional(doc, d, b"F")? {
        Some(v) => v.as_i64().unwrap_or(-1),
        None => 0,
    };
    // Invisible, Hidden and NoView. Never transform hidden external content
    // into a visible independent mark merely by importing it.
    let color = explicit_color(doc, d);
    let visible = flags >= 0 && (flags & (1 | 2 | 32)) == 0 && !color.is_some_and(|c| c[3] == 0);
    let metadata_reason = if !visible {
        Some("annotation is hidden/invisible".into())
    } else if [b"A".as_slice(), b"AA", b"IRT", b"RC", b"OC"]
        .iter()
        .any(|key| d.get(key).is_ok())
    {
        Some("active actions, threaded/rich/optional annotation content not reconstructed".into())
    } else if subtype == "Square"
        && value(doc, d, b"IC")
            .and_then(|o| o.as_array().ok())
            .is_some_and(|v| !v.is_empty())
    {
        Some("filled square appearance is not represented by independent outline annotation".into())
    } else {
        None
    };
    let appearance = appearance(doc, d, &subtype, color);
    Ok(RawAnnotation {
        subtype,
        rect: rect(doc, d, b"Rect"),
        name: text(doc, d, b"NM")?,
        creator: text(doc, d, b"T")?,
        contents: text(doc, d, b"Contents")?,
        color,
        appearance,
        visible,
        metadata_reason,
    })
}
pub(crate) fn read(path: &Path) -> Result<RawAnnotationDocument> {
    let stamp = FileStamp::read(path)?;
    ensure!(
        stamp.size <= MAX_METADATA_FILE,
        "PDF annotation metadata exceeds 64 MiB parser budget"
    );
    let mut bytes = Vec::new();
    File::open(&stamp.path)?
        .take(MAX_METADATA_FILE + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_METADATA_FILE,
        "PDF metadata exceeds parser budget"
    );
    let options = LoadOptions {
        strict: true,
        max_decompressed_size: Some(MAX_OBJECT_STREAM),
        ..Default::default()
    };
    let doc = Document::load_mem_with_options(&bytes, options)
        .context("strict annotation dictionary parse failed")?;
    ensure!(
        !doc.is_encrypted() && doc.encryption_state.is_none(),
        "encrypted annotation metadata not inspected"
    );
    ensure!(
        doc.xref_recovery.is_none() && doc.objects.len() <= MAX_OBJECTS,
        "unverified or oversized PDF object inventory"
    );
    let pages = doc.get_pages();
    ensure!(
        pages.len() <= MAX_DIFF_PAGES as usize,
        "PDF annotation page budget exceeded"
    );
    let mut all = BTreeMap::new();
    let mut count = 0usize;
    for (page, id) in pages {
        let dictionaries = doc.get_page_annotations(id)?;
        count = count
            .checked_add(dictionaries.len())
            .context("annotation count overflow")?;
        ensure!(
            count <= MAX_EMBEDDED_ANNOTATIONS,
            "annotation metadata count budget exceeded"
        );
        let entries = dictionaries
            .into_iter()
            .map(|d| read_one(&doc, d))
            .collect::<Result<Vec<_>>>()?;
        all.insert(page, entries);
    }
    ensure!(
        FileStamp::read(&stamp.path)? == stamp,
        "PDF changed during annotation metadata inspection"
    );
    Ok(RawAnnotationDocument { pages: all })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_appearance_references_and_invisible_alpha_fail_closed() {
        let doc = Document::new();
        let mut dict = Dictionary::new();
        dict.set("Subtype", Object::Name(b"Highlight".to_vec()));
        dict.set(
            "Rect",
            vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(10),
                Object::Integer(10),
            ],
        );
        dict.set(
            "C",
            vec![Object::Integer(1), Object::Integer(1), Object::Integer(0)],
        );
        dict.set("CA", Object::Reference((999, 0)));
        assert!(explicit_color(&doc, &dict).is_none());
        dict.set("AP", Object::Reference((998, 0)));
        assert!(matches!(
            appearance(&doc, &dict, "Highlight", None),
            AnnotationAppearance::Unsupported { .. }
        ));
        dict.remove(b"AP");
        dict.set("CA", Object::Integer(0));
        let meta = read_one(&doc, &dict).unwrap();
        assert!(!meta.visible && meta.metadata_reason.is_some());
        let mut stream = Dictionary::new();
        stream.set("Resources", Object::Reference((997, 0)));
        assert!(safe_resources(&doc, &stream).is_err());
    }
}
