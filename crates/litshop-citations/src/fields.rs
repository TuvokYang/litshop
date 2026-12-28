//! Native bibliographic edits are distinct from imported source evidence.
//! A durable allowlisted marker records an explicitly managed field, even if
//! its current canonical value is absent (clear). Raw CSL/Zotero provenance is
//! never rewritten or used to resurrect a cleared value.
use super::{normalize_arxiv, normalize_isbn, normalize_pmid, publication_projection, unit_to_csl};
use anyhow::{anyhow, ensure, Result};
use litshop_core::{Metadata, UnitManifest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const OVERRIDES: &str = "lit_citation_field_overrides_v1";
const PREVIOUS: &str = "lit_citation_field_source_before_edit_v1";
const MAX_VALUE: usize = 4096;
const MAX_PREVIOUS: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BibliographicField {
    Volume,
    Issue,
    Page,
    Edition,
    Publisher,
    PublisherPlace,
    Isbn,
    Issn,
    Language,
    Pmid,
    Arxiv,
    ShortTitle,
    JournalAbbreviation,
    CitationKey,
}
impl BibliographicField {
    pub const ALL: [Self; 14] = [
        Self::Volume,
        Self::Issue,
        Self::Page,
        Self::Edition,
        Self::Publisher,
        Self::PublisherPlace,
        Self::Isbn,
        Self::Issn,
        Self::Language,
        Self::Pmid,
        Self::Arxiv,
        Self::ShortTitle,
        Self::JournalAbbreviation,
        Self::CitationKey,
    ];
    fn native_key(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Issue => "issue",
            Self::Page => "page",
            Self::Edition => "edition",
            Self::Publisher => "publisher",
            Self::PublisherPlace => "place",
            Self::Isbn => "ISBN",
            Self::Issn => "ISSN",
            Self::Language => "language",
            Self::Pmid => "PMID",
            Self::Arxiv => "arXiv",
            Self::ShortTitle => "shortTitle",
            Self::JournalAbbreviation => "journalAbbreviation",
            Self::CitationKey => "citationKey",
        }
    }
    fn csl_key(self) -> &'static str {
        match self {
            Self::PublisherPlace => "publisher-place",
            Self::ShortTitle => "title-short",
            Self::JournalAbbreviation => "container-title-short",
            Self::CitationKey => "citation-key",
            Self::Arxiv => "archive_location",
            _ => self.native_key(),
        }
    }
    fn canonical(self, value: &str) -> Result<Option<String>> {
        let v = value.trim();
        if v.is_empty() {
            return Ok(None);
        }
        ensure!(
            v.len() <= MAX_VALUE && !v.chars().any(char::is_control),
            "invalid bibliographic field length or character"
        );
        let validated = match self {
            Self::Isbn => {
                normalize_isbn(v).ok_or_else(|| anyhow!("invalid ISBN checksum or syntax"))?
            }
            Self::Pmid => normalize_pmid(v).ok_or_else(|| anyhow!("invalid PMID"))?,
            Self::Arxiv => normalize_arxiv(v).ok_or_else(|| anyhow!("invalid arXiv identifier"))?,
            Self::CitationKey => {
                ensure!(
                    v.len() <= 128
                        && v.bytes()
                            .all(|b| b.is_ascii_alphanumeric()
                                || matches!(b, b'_' | b'-' | b':' | b'.')),
                    "invalid citation key"
                );
                v.to_owned()
            }
            _ => v.to_owned(),
        };
        Ok(Some(validated))
    }
}
fn managed(md: &Metadata) -> Result<BTreeSet<BibliographicField>> {
    let Some(raw) = md.extra.get(OVERRIDES) else {
        return Ok(BTreeSet::new());
    };
    ensure!(
        raw.len() <= 4096,
        "malformed native bibliographic override marker"
    );
    Ok(serde_json::from_str(raw)?)
}
fn raw_source(md: &Metadata) -> Map<String, Value> {
    md.extra
        .get("csl_json")
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}
/// The effective portable value, not merely one storage key or a stale source
/// field. Native arXiv IDs remain visible if a distinct non-arXiv archive also
/// exists (CSL can only represent one archive/location pair).
pub fn bibliographic_field_value(m: &UnitManifest, field: BibliographicField) -> Option<String> {
    field_value(m, &unit_to_csl(m), field)
}
/// Compute every effective editor field from one CSL projection.
pub fn bibliographic_field_values(m: &UnitManifest) -> BTreeMap<BibliographicField, String> {
    let projection = unit_to_csl(m);
    BibliographicField::ALL
        .into_iter()
        .filter_map(|field| field_value(m, &projection, field).map(|value| (field, value)))
        .collect()
}
fn field_value(m: &UnitManifest, map: &Value, field: BibliographicField) -> Option<String> {
    if field == BibliographicField::Arxiv {
        return m
            .metadata
            .extra
            .get("arXiv")
            .and_then(|s| normalize_arxiv(s))
            .or_else(|| {
                if map
                    .get("archive")
                    .and_then(Value::as_str)
                    .is_some_and(|v| v.eq_ignore_ascii_case("arxiv"))
                {
                    return map
                        .get("archive_location")
                        .and_then(Value::as_str)
                        .and_then(normalize_arxiv);
                }
                None
            });
    }
    match map.get(field.csl_key())? {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PreviousValue {
    canonical: Option<String>,
    publication: Option<String>,
}
/// Entire edit set is validated before modifying anything. Omitted keys leave
/// fields unchanged; `None` or a blank value explicitly clears that field.
/// Publisher and native publication are the same authority when the latter is
/// projected as publisher, rather than as journal/container-title.
pub fn apply_bibliographic_field_overrides(
    md: &mut Metadata,
    changes: &BTreeMap<BibliographicField, Option<String>>,
) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let values: BTreeMap<_, _> = changes
        .iter()
        .map(|(field, value)| Ok((*field, field.canonical(value.as_deref().unwrap_or(""))?)))
        .collect::<Result<_>>()?;
    let mut fields = managed(md)?;
    let mut previous: BTreeMap<BibliographicField, PreviousValue> =
        if let Some(raw) = md.extra.get(PREVIOUS) {
            ensure!(
                raw.len() <= MAX_PREVIOUS,
                "malformed native bibliographic previous-value record"
            );
            serde_json::from_str(raw)?
        } else {
            BTreeMap::new()
        };
    let mut next = md.clone();
    let raw = raw_source(md);
    let (publication, _) = publication_projection(md, &raw);
    for (field, value) in values {
        if !fields.contains(&field) {
            // Some migrated Zotero fields exist only as native extra values.
            // Preserve the exact pre-edit authoritative strings once, even
            // when there is no raw CSL payload containing those values.
            previous.entry(field).or_insert_with(|| PreviousValue {
                canonical: md.extra.get(field.native_key()).cloned(),
                publication: (field == BibliographicField::Publisher && publication == "publisher")
                    .then(|| md.publication.clone())
                    .flatten(),
            });
        }
        fields.insert(field);
        if field == BibliographicField::Publisher && publication == "publisher" {
            next.publication = value.clone();
        }
        let key = field.native_key();
        if let Some(v) = &value {
            next.extra.insert(key.into(), v.clone());
        } else {
            next.extra.remove(key);
        }
        if field == BibliographicField::Isbn {
            // This is a derived canonical variants list, not raw evidence.
            next.extra.remove("isbn_variants");
            if let Some(v) = &value {
                next.extra
                    .insert("isbn_variants".into(), json!([v]).to_string());
            }
        }
        if field == BibliographicField::Arxiv {
            next.extra.remove("arxiv_base");
            if let Some(v) = &value {
                let base = v
                    .rsplit_once('v')
                    .filter(|(_, suffix)| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                    })
                    .map_or(v.as_str(), |(base, _)| base);
                next.extra.insert("arxiv_base".into(), base.into());
            }
        }
    }
    next.extra
        .insert(OVERRIDES.into(), serde_json::to_string(&fields)?);
    let prior = serde_json::to_string(&previous)?;
    ensure!(
        prior.len() <= MAX_PREVIOUS,
        "cannot preserve previous bibliographic source values within the size limit"
    );
    next.extra.insert(PREVIOUS.into(), prior);
    *md = next;
    Ok(())
}
/// Apply managed canonical values after *all* imported-source/alias projection.
/// A later native direct edit to the canonical extra is respected; no duplicate
/// override value is authoritative. An absent value in a managed field is a
/// durable explicit clear, not a hint to recover a stale source alias.
pub(super) fn project_overrides(md: &Metadata, publication: &str, map: &mut Map<String, Value>) {
    // A malformed marker is not authority to erase arbitrary bibliographic
    // content. The typed edit API will report the malformed marker explicitly.
    let Ok(fields) = managed(md) else { return };
    for field in fields {
        if field == BibliographicField::Arxiv {
            let arxiv_archive = map
                .get("archive")
                .and_then(Value::as_str)
                .is_some_and(|v| v.eq_ignore_ascii_case("arxiv"));
            if arxiv_archive {
                map.remove("archive");
                map.remove("archive_location");
            }
            if let Some(id) = md
                .extra
                .get(field.native_key())
                .and_then(|s| normalize_arxiv(s))
            {
                if !map.contains_key("archive") {
                    map.insert("archive".into(), json!("arXiv"));
                    map.insert("archive_location".into(), json!(id));
                }
            }
            continue;
        }
        let key = field.csl_key();
        map.remove(key);
        if field == BibliographicField::Page {
            map.remove("page-first");
        }
        let native = if field == BibliographicField::Publisher && publication == "publisher" {
            md.publication.as_ref()
        } else {
            md.extra.get(field.native_key())
        };
        if let Some(value) = native.and_then(|v| field.canonical(v).ok().flatten()) {
            map.insert(key.into(), json!(value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{export_bibliography, BibliographyFormat};
    use litshop_core::Library;
    #[test]
    fn effective_edit_clear_and_portable_exports_preserve_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(dir.path())?;
        let raw = json!({"type":"article-journal","title":"Independent citation fixture","container-title":"Journal of Exact Tests","publisher":"Source Publisher","publisher-place":"Source City","volume":"OldVolume","issue":"OldIssue","page":"OldPages","page-first":"OldFirst","edition":"OldEdition","title-short":"OldShort","container-title-short":"OldAbbrev","ISBN":"9780306406157","ISSN":"1234-5678","PMID":"1234","archive":"arXiv","archive_location":"2401.01234v1","language":"en","citation-key":"OldKey","unknown_private":"PrivateEvidence"});
        let mut md = Metadata {
            item_type: Some("journalArticle".into()),
            publication: Some("Journal of Exact Tests".into()),
            ..Default::default()
        };
        md.extra = BTreeMap::from([
            ("csl_json".into(), raw.to_string()),
            ("zotero_source".into(), "synthetic origin".into()),
            ("zotero_base_type".into(), "journalArticle".into()),
            (
                "zotero_native_publication_field".into(),
                "container-title".into(),
            ),
            (
                "zotero_base_fields".into(),
                json!({"pages":"legacyPageAlias"}).to_string(),
            ),
            ("legacyPageAlias".into(), "OldAlias".into()),
            ("page".into(), "OldPages".into()),
            ("volume".into(), "OldVolume".into()),
            ("ISBN".into(), "9780306406157".into()),
            ("PMID".into(), "1234".into()),
            ("arXiv".into(), "2401.01234v1".into()),
            ("citationKey".into(), "OldKey".into()),
            ("unknown_private".into(), "PrivateEvidence".into()),
        ]);
        let id = lib.create_with_metadata("Independent citation fixture", md.clone())?;
        let initial = bibliographic_field_values(&lib.load(&id)?);
        assert_eq!(initial[&BibliographicField::Volume], "OldVolume");
        assert_eq!(initial[&BibliographicField::Publisher], "Source Publisher");
        let invalidate = BTreeMap::from([
            (BibliographicField::Volume, Some("NewVolume".into())),
            (BibliographicField::Isbn, Some("123".into())),
        ]);
        let before = serde_json::to_value(&md)?;
        assert!(apply_bibliographic_field_overrides(&mut md, &invalidate).is_err());
        assert_eq!(serde_json::to_value(&md)?, before);
        apply_bibliographic_field_overrides(
            &mut md,
            &BTreeMap::from([
                (BibliographicField::Volume, Some("NewVolume".into())),
                (BibliographicField::Issue, None),
                (BibliographicField::Page, Some("123-456".into())),
                (BibliographicField::Edition, None),
                (BibliographicField::Publisher, Some("New Publisher".into())),
                (BibliographicField::PublisherPlace, None),
                (
                    BibliographicField::Isbn,
                    Some("ISBN-10: 0-306-40615-2".into()),
                ),
                (BibliographicField::Issn, None),
                (BibliographicField::Language, Some("fr".into())),
                (BibliographicField::Pmid, None),
                (BibliographicField::Arxiv, None),
                (BibliographicField::ShortTitle, None),
                (
                    BibliographicField::JournalAbbreviation,
                    Some("New Abbrev".into()),
                ),
                (BibliographicField::CitationKey, Some("NewKey".into())),
            ]),
        )?;
        assert_eq!(md.publication.as_deref(), Some("Journal of Exact Tests"));
        assert_eq!(md.extra["csl_json"], raw.to_string());
        assert_eq!(md.extra["legacyPageAlias"], "OldAlias");
        let prior: Value = serde_json::from_str(&md.extra[PREVIOUS])?;
        assert_eq!(prior["volume"]["canonical"], "OldVolume");
        assert_eq!(prior["page"]["canonical"], "OldPages");
        lib.set_metadata(&id, md.clone())?;
        lib.verify_unit(&id)?;
        let loaded = lib.load(&id)?;
        let current = bibliographic_field_values(&loaded);
        let csl = unit_to_csl(&loaded);
        assert_eq!(current[&BibliographicField::Volume], "NewVolume");
        assert_eq!(current[&BibliographicField::Page], "123-456");
        assert_eq!(current[&BibliographicField::Publisher], "New Publisher");
        assert_eq!(current[&BibliographicField::Isbn], "9780306406157");
        assert_eq!(
            current[&BibliographicField::JournalAbbreviation],
            "New Abbrev"
        );
        assert_eq!(current[&BibliographicField::CitationKey], "NewKey");
        for field in [
            BibliographicField::Issue,
            BibliographicField::Edition,
            BibliographicField::PublisherPlace,
            BibliographicField::Issn,
            BibliographicField::Pmid,
            BibliographicField::Arxiv,
            BibliographicField::ShortTitle,
        ] {
            assert!(!current.contains_key(&field), "{field:?}");
        }
        for key in [
            "issue",
            "edition",
            "publisher-place",
            "ISSN",
            "PMID",
            "archive",
            "archive_location",
            "title-short",
            "page-first",
        ] {
            assert!(csl.get(key).is_none(), "stale {key}");
        }
        assert_eq!(csl["container-title"], "Journal of Exact Tests");
        assert_eq!(csl["publisher"], "New Publisher");
        for format in [
            BibliographyFormat::CslJson,
            BibliographyFormat::BibTex,
            BibliographyFormat::Ris,
        ] {
            let text = export_bibliography(&lib, &[id.clone()], format)?;
            for old in [
                "OldVolume",
                "OldPages",
                "OldAlias",
                "OldEdition",
                "OldIssue",
                "OldFirst",
                "OldKey",
                "PrivateEvidence",
                OVERRIDES,
                PREVIOUS,
            ] {
                assert!(!text.contains(old), "leaked stale/source {old}");
            }
            assert!(
                text.contains("NewVolume")
                    && text.contains("New Publisher")
                    && text.contains("New Abbrev")
            );
        }
        apply_bibliographic_field_overrides(
            &mut md,
            &BTreeMap::from([
                (BibliographicField::Page, None),
                (BibliographicField::Volume, None),
                (BibliographicField::Arxiv, Some("arXiv:2401.01234v2".into())),
            ]),
        )?;
        assert_eq!(
            serde_json::from_str::<Value>(&md.extra[PREVIOUS])?["page"]["canonical"],
            "OldPages"
        );
        lib.set_metadata(&id, md.clone())?;
        let csl = unit_to_csl(&lib.load(&id)?);
        assert!(csl.get("page").is_none());
        assert!(csl.get("volume").is_none());
        assert_eq!(csl["archive_location"], "2401.01234v2");
        // Later direct native canonical extra edit overrides a prior clear.
        md.extra.insert("page".into(), "700-705".into());
        lib.set_metadata(&id, md)?;
        assert_eq!(unit_to_csl(&lib.load(&id)?)["page"], "700-705");
        Ok(())
    }
    #[test]
    fn book_publisher_single_authority_and_distinct_arxiv_archive() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(dir.path())?;
        let mut md = Metadata {
            item_type: Some("book".into()),
            publication: Some("Original Press".into()),
            ..Default::default()
        };
        md.extra.insert("csl_json".into(),json!({"type":"book","publisher":"Original Press","archive":"Library Archive","archive_location":"Shelf 4"}).to_string());
        apply_bibliographic_field_overrides(
            &mut md,
            &BTreeMap::from([
                (BibliographicField::Publisher, None),
                (BibliographicField::Arxiv, Some("2401.01234v2".into())),
            ]),
        )?;
        assert!(md.publication.is_none());
        let id = lib.create_with_metadata("Book fixture", md.clone())?;
        let unit = lib.load(&id)?;
        let out = unit_to_csl(&unit);
        assert!(out.get("publisher").is_none());
        assert_eq!(out["archive"], "Library Archive");
        assert_eq!(out["archive_location"], "Shelf 4");
        assert_eq!(
            bibliographic_field_value(&unit, BibliographicField::Arxiv).as_deref(),
            Some("2401.01234v2")
        );
        md.publication = Some("Later Native Press".into());
        lib.set_metadata(&id, md)?;
        assert_eq!(
            unit_to_csl(&lib.load(&id)?)["publisher"],
            "Later Native Press"
        );
        Ok(())
    }
}
