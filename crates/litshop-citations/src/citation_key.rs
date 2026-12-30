//! Exact portable citation-key selection. A source identifier is not a
//! citation key; never infer one from Zotero IDs or an unreviewed sidecar.
use crate::fields::{self, BibliographicField};
use litshop_core::Metadata;
use serde::de::{self, IgnoredAny, MapAccess, Visitor};
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, fmt};

pub const CITATION_KEY_STATUS_FIELD: &str = "lit-citation-key-status";
pub(super) const MAX_NATIVE_KEY: usize = 128;
// Retain the prior projected-export length budget; native editors/importers
// intentionally use the narrower 128-byte supported subset.
pub(super) const MAX_PROJECTED_KEY: usize = 256;
const MAX_CSL_SOURCE: usize = 16 * 1024 * 1024;
const MAX_LEGACY_EXTRA: usize = 1024 * 1024;

pub(super) fn portable_key(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
}
pub(super) fn valid_native_key(s: &str) -> bool {
    portable_key(s, MAX_NATIVE_KEY)
}

#[derive(Debug, PartialEq, Eq)]
enum Selection {
    Absent,
    Cleared,
    Exact(String),
    Invalid,
    Ambiguous,
}
#[derive(Default)]
struct Candidates {
    distinct: BTreeSet<String>,
    invalid: bool,
    ambiguous: bool,
}
impl Candidates {
    fn add(&mut self, key: Option<&str>) {
        if let Some(key) = key.filter(|s| valid_native_key(s)) {
            // Two distinct values already prove ambiguity; no unbounded
            // collection of imported strings is necessary.
            if self.distinct.len() < 2 {
                self.distinct.insert(key.to_owned());
            } else if !self.distinct.contains(key) {
                self.ambiguous = true;
            }
        } else {
            self.invalid = true;
        }
    }
    fn status(&mut self, status: Option<&str>) {
        match status {
            Some("ambiguous") | Some("conflicting source keys retained") => self.ambiguous = true,
            _ => self.invalid = true,
        }
    }
    fn resolve(self) -> Selection {
        if self.ambiguous || self.distinct.len() > 1 {
            Selection::Ambiguous
        } else if self.invalid {
            Selection::Invalid
        } else if let Some(key) = self.distinct.into_iter().next() {
            Selection::Exact(key)
        } else {
            Selection::Absent
        }
    }
}

// Read only recognized top-level fields. The regular JSON Value decoder
// collapses repeated properties: do not let it choose a document cite key.
struct RawKeys<'a>(&'a mut Candidates);
impl<'de> Visitor<'de> for RawKeys<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CSL source object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut seen = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if matches!(
                key.as_str(),
                "citation-key" | "citationKey" | CITATION_KEY_STATUS_FIELD
            ) {
                if !seen.insert(key.clone()) {
                    self.0.ambiguous = true;
                }
                let value: Value = map.next_value()?;
                if key == CITATION_KEY_STATUS_FIELD {
                    self.0.status(value.as_str());
                } else {
                    self.0.add(value.as_str());
                }
            } else {
                let _: IgnoredAny = map.next_value()?;
            }
        }
        Ok(())
    }
}
fn check_raw_csl(raw: &str, candidates: &mut Candidates) {
    if raw.len() > MAX_CSL_SOURCE {
        candidates.invalid = true;
        return;
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    if de::Deserializer::deserialize_map(&mut de, RawKeys(candidates)).is_err() || de.end().is_err()
    {
        // A corrupted or unsupported source record might contain a prior
        // key. Never manufacture a replacement on that uncertainty.
        candidates.invalid = true;
    }
}
fn select(md: &Metadata) -> Selection {
    // The editor's durable override is the only authority to resolve a
    // conflicting historical source or deliberately clear its current key.
    // A malformed override marker cannot grant that authority.
    if fields::is_managed(md, BibliographicField::CitationKey).unwrap_or(false) {
        return match md.extra.get("citationKey") {
            None => Selection::Cleared,
            Some(s) if valid_native_key(s) => Selection::Exact(s.clone()),
            Some(_) => Selection::Invalid,
        };
    }
    let mut candidates = Candidates::default();
    for name in ["citationKey", "citation-key", "source_citation_key"] {
        if let Some(key) = md.extra.get(name) {
            candidates.add(Some(key));
        }
    }
    for name in ["citation_key_validation", CITATION_KEY_STATUS_FIELD] {
        if let Some(status) = md.extra.get(name) {
            candidates.status(Some(status));
        }
    }
    if let Some(raw) = md.extra.get("csl_json") {
        check_raw_csl(raw, &mut candidates);
    }
    if let Some(raw) = md.extra.get("extra") {
        if raw.len() > MAX_LEGACY_EXTRA {
            candidates.invalid = true;
        } else {
            for line in raw.lines() {
                if let Some((name, value)) = line.split_once(':') {
                    if name.trim().eq_ignore_ascii_case("Citation Key")
                        || name.trim().eq_ignore_ascii_case("CitationKey")
                    {
                        // Extra's delimiter whitespace is structural, unlike
                        // a canonical field's literal value.
                        candidates.add(Some(value.trim()));
                    }
                }
            }
        }
    }
    candidates.resolve()
}

pub(super) fn project(md: &Metadata, map: &mut Map<String, Value>) {
    map.remove("citation-key");
    map.remove(CITATION_KEY_STATUS_FIELD);
    match select(md) {
        Selection::Exact(key) => {
            map.insert("citation-key".into(), json!(key));
        }
        Selection::Invalid => {
            map.insert(CITATION_KEY_STATUS_FIELD.into(), json!("invalid"));
        }
        Selection::Ambiguous => {
            map.insert(CITATION_KEY_STATUS_FIELD.into(), json!("ambiguous"));
        }
        Selection::Absent | Selection::Cleared => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        apply_bibliographic_field_overrides, export_bibliography, export_projected_bibliography,
        render, unit_to_csl, BibliographyFormat, CitationCluster, CitationItemRequest,
        CitationRequest, API_VERSION,
    };
    use anyhow::{anyhow, Result};
    use litshop_core::Library;
    use std::{collections::BTreeMap, fs};

    fn record(extra: impl IntoIterator<Item = (&'static str, String)>) -> Metadata {
        Metadata {
            creators: vec!["Jane Doe".into()],
            date: Some("2024".into()),
            publication: Some("Evidence journal".into()),
            item_type: Some("article-journal".into()),
            extra: extra.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            ..Default::default()
        }
    }
    fn native(
        lib: &mut Library,
        title: &str,
        extra: impl IntoIterator<Item = (&'static str, String)>,
    ) -> Result<String> {
        lib.create_with_metadata(title, record(extra))
    }
    fn cite_request(id: &str) -> CitationRequest {
        CitationRequest {
            api_version: API_VERSION,
            document_id: "native-existing-document".into(),
            document_revision: 1,
            style: "apa".into(),
            clusters: vec![CitationCluster {
                id: "c1".into(),
                items: vec![CitationItemRequest {
                    unit_id: id.into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn native_and_legacy_keys_resolve_existing_document_without_rewriting() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(dir.path().join("library"))?;
        let a = native(
            &mut lib,
            "Native article",
            [
                ("citationKey", "Doe2024:Native".into()),
                ("source_citation_key", "Doe2024:Native".into()),
                ("extra", "Citation Key: Doe2024:Native".into()),
            ],
        )?;
        let b=native(&mut lib,"Legacy article",[
            ("zotero_source","synthetic source".into()),
            ("extra","Other field: Unrelated\r\nCitationKey: Legacy-2024_Exact\r\nCitation Key: Legacy-2024_Exact\r\n".into()),
        ])?;
        let c = native(
            &mut lib,
            "CSL/BibTeX legacy article",
            [
                (
                    "csl_json",
                    json!({"citation-key":"Legacy.CSL","id":"not-the-cite-key"}).to_string(),
                ),
                ("citation-key", "Legacy.CSL".into()),
            ],
        )?;
        let keys = ["Doe2024:Native", "Legacy-2024_Exact", "Legacy.CSL"];
        let ids = vec![a, b, c];
        let snapshots = ids
            .iter()
            .map(|id| lib.load(id))
            .collect::<Result<Vec<_>>>()?;
        let document = dir.path().join("existing.tex");
        let original =
            b"Previous document references \\cite{Doe2024:Native,Legacy-2024_Exact,Legacy.CSL}.";
        fs::write(&document, original)?;
        let bib = export_bibliography(&lib, &ids, BibliographyFormat::BibTex)?;
        // Use the actual BibLaTeX parser already linked in the native citation
        // engine. Every existing document key must resolve exact spelling.
        let parsed = hayagriva::io::from_biblatex_str(&bib)
            .map_err(|e| anyhow!("native BibLaTeX parser rejected export: {e:?}"))?;
        assert_eq!(parsed.keys().count(), 3);
        let text = fs::read_to_string(&document)?;
        let cited = text
            .split_once("\\cite{")
            .unwrap()
            .1
            .split_once('}')
            .unwrap()
            .0
            .split(',')
            .collect::<Vec<_>>();
        assert_eq!(cited, keys);
        for (id, key) in ids.iter().zip(keys) {
            assert!(
                parsed.get(key).is_some(),
                "existing document key {key} must resolve"
            );
            assert_eq!(unit_to_csl(&lib.load(id)?)["citation-key"], key);
        }
        assert!(!bib.contains("@article{lit-") && !bib.contains("not-the-cite-key"));
        let csl: Value = serde_json::from_str(&export_bibliography(
            &lib,
            &ids,
            BibliographyFormat::CslJson,
        )?)?;
        assert_eq!(
            csl.as_array()
                .unwrap()
                .iter()
                .map(|v| v["citation-key"].as_str().unwrap())
                .collect::<Vec<_>>(),
            keys
        );
        let csv = export_bibliography(&lib, &ids, BibliographyFormat::Csv)?;
        for key in keys {
            assert!(csv.contains(key));
        }
        assert_eq!(fs::read(&document)?, original);
        for (id, prior) in ids.iter().zip(snapshots) {
            assert_eq!(lib.load(id)?, prior);
        }
        Ok(())
    }

    #[test]
    fn explicit_invalid_or_conflicting_keys_never_generate_replacement() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(dir.path())?;
        for (extra, status) in [
            (vec![("citationKey", "Unsafe,secret".into())], "invalid"),
            (
                vec![
                    ("source_citation_key", "Unsafe key".into()),
                    (
                        "citation_key_validation",
                        "invalid source key retained".into(),
                    ),
                ],
                "invalid",
            ),
            (
                vec![(
                    "citation_key_validation",
                    "conflicting source keys retained".into(),
                )],
                "ambiguous",
            ),
            (
                vec![
                    ("citationKey", "OneKey".into()),
                    ("extra", "CitationKey: OtherKey".into()),
                ],
                "ambiguous",
            ),
            (
                vec![("extra", "Citation Key: A\nCitationKey: B".into())],
                "ambiguous",
            ),
            (vec![("extra", "Citation Key: ".into())], "invalid"),
            (
                vec![(
                    "csl_json",
                    r#"{"citation-key":"A","citation-key":"B"}"#.into(),
                )],
                "ambiguous",
            ),
            (
                vec![("csl_json", r#"{"citation-key":45}"#.into())],
                "invalid",
            ),
            (
                vec![("csl_json", r#"{"citation-key":null}"#.into())],
                "invalid",
            ),
            (
                vec![("csl_json", r#"{"citation-key":"Truncated""#.into())],
                "invalid",
            ),
            (
                vec![(
                    "csl_json",
                    json!({"lit-citation-key-status":"ambiguous"}).to_string(),
                )],
                "ambiguous",
            ),
        ] {
            let id = native(&mut lib, "Evidence article", extra)?;
            let before = lib.load(&id)?;
            let csl = unit_to_csl(&before);
            assert_eq!(csl[CITATION_KEY_STATUS_FIELD], status);
            assert!(csl.get("citation-key").is_none());
            for format in [BibliographyFormat::BibTex, BibliographyFormat::Csv] {
                let e = export_bibliography(&lib, &[id.clone()], format)
                    .unwrap_err()
                    .to_string();
                assert!(
                    e.contains("citation key")
                        && e.contains("before export")
                        && e.contains("no key was generated"),
                    "{e}"
                );
                assert!(!e.contains("Unsafe") && !e.contains("Truncated"));
            }
            let csl_json = export_bibliography(&lib, &[id.clone()], BibliographyFormat::CslJson)?;
            assert!(
                csl_json.contains(CITATION_KEY_STATUS_FIELD)
                    && !csl_json.contains("Unsafe")
                    && !csl_json.contains("Truncated")
            );
            // Ordinary document styling still uses the native UUID, not an
            // invented BibTeX key or untrusted raw key.
            let rendered = render(&lib, &cite_request(&id))?;
            assert_eq!(rendered.clusters[0].text.plain, "(Doe, 2024)");
            assert_eq!(rendered.bibliography[0].unit_id, id);
            assert_eq!(lib.load(&id)?, before);
        }
        Ok(())
    }

    #[test]
    fn explicit_owner_edit_and_clear_resolve_historical_key_ambiguity() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(dir.path())?;
        let id = native(
            &mut lib,
            "Conflicting source record",
            [
                ("citationKey", "OldNative".into()),
                ("source_citation_key", "OldNative".into()),
                ("extra", "Citation Key: OtherPrior".into()),
                (
                    "citation_key_validation",
                    "conflicting source keys retained".into(),
                ),
                ("csl_json", json!({"citation-key":"OldCsl"}).to_string()),
            ],
        )?;
        assert_eq!(
            unit_to_csl(&lib.load(&id)?)[CITATION_KEY_STATUS_FIELD],
            "ambiguous"
        );
        let mut md = lib.load(&id)?.metadata;
        let prior_extra = md.extra["extra"].clone();
        let prior_csl = md.extra["csl_json"].clone();
        apply_bibliographic_field_overrides(
            &mut md,
            &BTreeMap::from([(
                BibliographicField::CitationKey,
                Some("OwnerResolved:Exact".into()),
            )]),
        )?;
        lib.set_metadata(&id, md.clone())?;
        let csl = unit_to_csl(&lib.load(&id)?);
        assert_eq!(csl["citation-key"], "OwnerResolved:Exact");
        assert!(csl.get(CITATION_KEY_STATUS_FIELD).is_none());
        assert!(
            export_bibliography(&lib, &[id.clone()], BibliographyFormat::BibTex)?
                .contains("{OwnerResolved:Exact,")
        );
        apply_bibliographic_field_overrides(
            &mut md,
            &BTreeMap::from([(BibliographicField::CitationKey, None)]),
        )?;
        lib.set_metadata(&id, md)?;
        let current = lib.load(&id)?;
        let csl = unit_to_csl(&current);
        assert!(csl.get("citation-key").is_none() && csl.get(CITATION_KEY_STATUS_FIELD).is_none());
        assert_eq!(current.metadata.extra["extra"], prior_extra);
        assert_eq!(current.metadata.extra["csl_json"], prior_csl);
        // A deliberately cleared key may create a new stable key; stale raw
        // keys are never resurrected.
        let bib = export_bibliography(&lib, &[id.clone()], BibliographyFormat::BibTex)?;
        assert!(
            bib.contains(&format!("{{lit-{id},"))
                && !bib.contains("OldNative")
                && !bib.contains("OtherPrior")
                && !bib.contains("OldCsl")
        );
        Ok(())
    }

    #[test]
    fn projected_explicit_key_validation_and_collision_guard() -> Result<()> {
        let render =
            |values: &[Value], format| export_projected_bibliography(values, format, 64 * 1024);
        for key in [
            Value::Null,
            json!(12),
            json!(""),
            json!("  "),
            json!("a,b"),
            json!("a b"),
        ] {
            for format in [BibliographyFormat::BibTex, BibliographyFormat::Csv] {
                assert!(render(
                    &[json!({"id":"native1","citation-key":key,"title":"Evidence"})],
                    format
                )
                .unwrap_err()
                .to_string()
                .contains("no key was generated"));
            }
        }
        let a = json!({"id":"unitA","citation-key":"CaseKey"});
        let b = json!({"id":"unitB","citation-key":"casekey"});
        let same = json!({"id":"unitB","citation-key":"CaseKey"});
        for format in [BibliographyFormat::BibTex, BibliographyFormat::Csv] {
            let e = render(&[a.clone(), b.clone()], format.clone())
                .unwrap_err()
                .to_string();
            assert!(
                e.contains("differ only by ASCII case")
                    && e.contains("unitA")
                    && e.contains("unitB")
            );
            assert!(render(&[a.clone(), same.clone()], format)
                .unwrap_err()
                .to_string()
                .contains("Duplicate bibliography citation key"));
        }
        let absent = json!({"id":"native-original","title":"Evidence"});
        let fallback = render(&[absent.clone()], BibliographyFormat::BibTex)?;
        assert!(fallback.contains("{lit-native-original,"));
        assert!(render(
            &[
                absent,
                json!({"id":"later","citation-key":"lit-native-original"})
            ],
            BibliographyFormat::BibTex
        )
        .unwrap_err()
        .to_string()
        .contains("Duplicate bibliography citation key"));
        assert!(render(
            &[json!({"id":"different/identity"})],
            BibliographyFormat::BibTex
        )
        .is_err());
        assert!(render(
            &[json!({"id":"reviewed","lit-citation-key-status":"ambiguous"})],
            BibliographyFormat::BibTex
        )
        .is_err());
        let hyphenated = json!({"id":"portable","citation-key":"-legacy","title":"Evidence"});
        assert!(render(&[hyphenated.clone()], BibliographyFormat::BibTex)?.contains("{-legacy,"));
        assert!(render(&[hyphenated], BibliographyFormat::Csv)
            .unwrap_err()
            .to_string()
            .contains("CSV spreadsheet protection would change"));

        Ok(())
    }
}
