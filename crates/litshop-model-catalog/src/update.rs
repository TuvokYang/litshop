//! Explicit catalog update admission. This module never contacts a network,
//! opens a profile store, or runs SQL. A downloaded document is *untrusted*
//! until the host supplies a digest obtained through an independent trusted
//! channel (e.g. an owner-reviewed release pin or a future signature verifier).
//! A checksum advertised by the same download is not authentication.

use crate::{Catalog, CatalogDocument, CatalogMeta, Model, Offer, Price, Provider, MAX_CATALOG_BYTES};
use anyhow::{ensure, Context, Result};
use serde::{de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor}, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, fmt, io::Read};

/// Wire format revision, distinct from the catalog schema and catalog version.
pub const UPDATE_FORMAT_VERSION: u32 = 1;
/// Envelope overhead is bounded independently from the complete document.
pub const MAX_UPDATE_BYTES: usize = MAX_CATALOG_BYTES + 1024;

/// Versioned typed update. The expected previous version is mandatory even
/// for bootstrap (explicit null). A patch requires an existing catalog.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogUpdate {
    pub format_version: u32,
    #[serde(deserialize_with = "required_previous_version")]
    pub expected_previous_version: Option<u64>,
    pub content: CatalogUpdateContent,
}

/// Both variants produce a complete target document before admission. There
/// are no raw SQL patches, executable migrations, or profile changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CatalogUpdateContent {
    Snapshot { document: CatalogDocument },
    Patch { patch: CatalogPatch },
}

/// Stable offer identity is provider + provider-specific API model id, never
/// display name. Model, provider and price identities are their explicit IDs.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferKey {
    pub provider_id: String,
    pub api_model_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum RowChange<K, V> {
    Upsert { row: V },
    Delete { key: K },
}

/// Each row identity can occur at most once in its table's operation list.
/// All four lists must be explicit; an empty list leaves that table unchanged.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogPatch {
    pub meta: CatalogMeta,
    /// Canonical digest of the exact previous catalog, independently of row order.
    pub expected_base_sha256: String,
    pub models: Vec<RowChange<String, Model>>,
    pub providers: Vec<RowChange<String, Provider>>,
    pub offers: Vec<RowChange<OfferKey, Offer>>,
    pub prices: Vec<RowChange<String, Price>>,
}

impl CatalogPatch {
    fn into_document(self, mut document: CatalogDocument) -> Result<CatalogDocument> {
        ensure!(
            self.models.len() <= 20_000 && self.providers.len() <= 2_000
                && self.offers.len() <= 40_000 && self.prices.len() <= 200_000,
            "catalog patch exceeds operation limit"
        );
        apply_row_changes(&mut document.models, self.models, |row| row.id.clone())?;
        apply_row_changes(&mut document.providers, self.providers, |row| row.id.clone())?;
        apply_row_changes(&mut document.offers, self.offers, |row| OfferKey {
            provider_id: row.provider_id.clone(),
            api_model_id: row.api_model_id.clone(),
        })?;
        apply_row_changes(&mut document.prices, self.prices, |row| row.id.clone())?;
        document.meta = self.meta;
        Ok(document)
    }
}

fn apply_row_changes<K: Clone + Ord, V>(
    rows: &mut Vec<V>,
    changes: Vec<RowChange<K, V>>,
    key_of: impl Fn(&V) -> K,
) -> Result<()> {
    let mut by_key = BTreeMap::new();
    for row in rows.drain(..) {
        ensure!(by_key.insert(key_of(&row), row).is_none(), "catalog base contains duplicate row");
    }
    let mut seen = BTreeSet::new();
    for change in changes {
        match change {
            RowChange::Upsert { row } => {
                let key = key_of(&row);
                ensure!(seen.insert(key.clone()), "duplicate or contradictory catalog patch operation");
                by_key.insert(key, row);
            }
            RowChange::Delete { key } => {
                ensure!(seen.insert(key.clone()), "duplicate or contradictory catalog patch operation");
                ensure!(by_key.remove(&key).is_some(), "catalog patch deletes unknown identity");
            }
        }
    }
    *rows = by_key.into_values().collect();
    Ok(())
}

/// Deterministic digest of a complete validated catalog for delta generation.
/// The v1 format is a domain-separated JSON serialization of the typed meta
/// and four ID-sorted row arrays. This binds deltas to the exact prior document,
/// not merely an integer version shared by potentially different sources.
pub fn catalog_base_sha256(document: &CatalogDocument) -> Result<String> {
    document.validate()?;
    #[derive(Serialize)]
    struct CanonicalDocument<'a> {
        meta: &'a CatalogMeta,
        models: Vec<Model>,
        providers: Vec<&'a Provider>,
        offers: Vec<Offer>,
        prices: Vec<&'a Price>,
    }
    struct DigestWriter(Sha256);
    impl std::io::Write for DigestWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut sorted = CanonicalDocument {
        meta: &document.meta,
        models: document.models.clone(),
        providers: document.providers.iter().collect(),
        offers: document.offers.clone(),
        prices: document.prices.iter().collect(),
    };
    // GPUI enables serde_json's preserve_order feature. Canonicalize flexible
    // maps explicitly so independent builds derive the same base digest.
    for model in &mut sorted.models {
        model.capabilities.sort_all_objects();
        model.parameters.sort_all_objects();
    }
    for offer in &mut sorted.offers {
        offer.capabilities.sort_all_objects();
        offer.parameters.sort_all_objects();
    }
    sorted.models.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    sorted.providers.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    sorted.offers.sort_unstable_by(|a, b| (&a.provider_id, &a.api_model_id).cmp(&(&b.provider_id, &b.api_model_id)));
    sorted.prices.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    let mut writer = DigestWriter(Sha256::new());
    writer.0.update(b"litshop/catalog-patch-base/v1\0");
    serde_json::to_writer(&mut writer, &sorted).context("hash catalog base")?;
    Ok(writer.0.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// A pin explicitly supplied by the trusted host. Constructing this value
/// parses a digest; it does not verify a signature, trust a URL, or constitute
/// owner confirmation. The caller must establish the pin's provenance
/// independently of the bytes it is about to check.
#[derive(Clone, Eq, PartialEq)]
pub struct ReviewedCatalogDigest([u8; 32]);

impl ReviewedCatalogDigest {
    /// Accept only canonical lowercase SHA-256 hex (exactly 64 characters).
    pub fn from_reviewed_sha256(hex: &str) -> Result<Self> {
        ensure!(
            hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "invalid catalog update digest"
        );
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            let digit = |c: u8| if c.is_ascii_digit() { c - b'0' } else { c - b'a' + 10 };
            *byte = (digit(hex.as_bytes()[i * 2]) << 4) | digit(hex.as_bytes()[i * 2 + 1]);
        }
        Ok(Self(bytes))
    }

    fn matches(&self, bytes: &[u8]) -> bool {
        let actual: [u8; 32] = Sha256::digest(bytes).into();
        actual == self.0
    }

    fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// The untrusted byte stream alone is never sufficient to commit an update.
/// This immutable type is constructed only after exact digest, envelope and
/// complete typed document checks pass. Nothing has been written yet.
pub struct PreparedCatalogUpdate {
    expected_previous_version: Option<u64>,
    expected_base_sha256: Option<String>,
    document: CatalogDocument,
    digest: ReviewedCatalogDigest,
}

/// Receipt contains only catalog metadata and non-sensitive row counts.
/// A successful receipt is returned only after the catalog transaction commits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogUpdateReceipt {
    pub previous_version: Option<u64>,
    pub meta: CatalogMeta,
    pub artifact_sha256: String,
    pub models: usize,
    pub providers: usize,
    pub offers: usize,
    pub prices: usize,
}

impl PreparedCatalogUpdate {
    /// Explicit local/offline admission entry point. A future authenticated
    /// transport may hand its *bounded* response reader to this method with
    /// a pin established by a separate signature/approval path. This function
    /// does not obtain the pin, initiate an HTTP request, choose an endpoint,
    /// or automatically apply an update.
    pub fn from_reviewed_reader<R: Read>(
        reader: R,
        pin: ReviewedCatalogDigest,
        catalog: &Catalog,
    ) -> Result<Self> {
        let mut bytes = Vec::new();
        reader
            .take((MAX_UPDATE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .context("read catalog update artifact")?;
        ensure!(bytes.len() <= MAX_UPDATE_BYTES, "catalog update exceeds size limit");
        ensure!(pin.matches(&bytes), "catalog update digest mismatch");
        // Typed struct fields reject duplicates, but nested descriptive JSON
        // objects would otherwise silently accept last-key-wins semantics.
        reject_duplicate_json_keys(&bytes)?;
        let update: CatalogUpdate = serde_json::from_slice(&bytes)
            .context("invalid catalog update format")?;
        ensure!(update.format_version == UPDATE_FORMAT_VERSION, "unsupported catalog update format");
        let expected = update.expected_previous_version;
        let (document, expected_base_sha256) = match update.content {
            CatalogUpdateContent::Snapshot { document } => {
                let actual = catalog.meta()?.map(|meta| meta.catalog_version);
                ensure!(actual == expected, "catalog update base version differs");
                (document, None)
            }
            CatalogUpdateContent::Patch { patch } => {
                ensure!(expected.is_some(), "catalog patch requires an existing base");
                let base = catalog.snapshot()?.context("catalog patch requires an existing base")?;
                ensure!(Some(base.meta.catalog_version) == expected, "catalog patch base version differs");
                let digest = catalog_base_sha256(&base)?;
                ensure!(patch.expected_base_sha256 == digest, "catalog patch base digest differs");
                (patch.into_document(base)?, Some(digest))
            }
        };
        if let Some(previous) = expected {
            ensure!(
                document.meta.catalog_version > previous,
                "catalog update version must increase"
            );
        }
        document.validate().context("invalid catalog update document")?;
        Ok(Self { expected_previous_version: expected, expected_base_sha256, document, digest: pin })
    }

    /// Exact candidate available for an owner preview. It is immutable and
    /// still has no effect on the current catalog until apply is called.
    pub fn document(&self) -> &CatalogDocument {
        &self.document
    }

    pub fn expected_previous_version(&self) -> Option<u64> {
        self.expected_previous_version
    }

    pub fn artifact_sha256(&self) -> String { self.digest.hex() }

    /// Compare-and-replace through the sole catalog writer. The expected
    /// version *must* be revalidated inside the transaction (not merely on
    /// preparation). A second prepared update with the same previous version,
    /// a downgrade, or a concurrent writer must fail without partially changing
    /// any table. This does not mutate provider credentials or agent settings.
    /// Call only after explicit owner approval of this exact artifact.
    pub fn apply(self, catalog: &mut Catalog) -> Result<CatalogUpdateReceipt> {
        // Recheck exact patch base after owner preview. The sole writer then
        // checks the version again under its transaction, so another valid
        // writer cannot substitute rows between this proof and commit.
        if let Some(expected_base_sha256) = &self.expected_base_sha256 {
            let base = catalog.snapshot()?.context("catalog patch base disappeared")?;
            ensure!(Some(base.meta.catalog_version) == self.expected_previous_version, "catalog patch base version differs");
            ensure!(catalog_base_sha256(&base)? == *expected_base_sha256, "catalog patch base digest differs");
        }
        let receipt = CatalogUpdateReceipt {
            previous_version: self.expected_previous_version,
            meta: self.document.meta.clone(),
            artifact_sha256: self.digest.hex(),
            models: self.document.models.len(),
            providers: self.document.providers.len(),
            offers: self.document.offers.len(),
            prices: self.document.prices.len(),
        };
        catalog.apply_snapshot(self.expected_previous_version, &self.document)?;
        Ok(receipt)
    }
}

// The custom deserializer (without a default) makes the field required;
// Option itself still admits explicit JSON null for a fresh catalog.
fn required_previous_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<u64>, D::Error> {
    Option::deserialize(deserializer)
}


// Validate the original JSON token stream before typed deserialization. This
// keeps nested Value maps from silently dropping duplicates, without building
// a second JSON DOM or following any reference URLs.
fn reject_duplicate_json_keys(bytes: &[u8]) -> Result<()> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    UniqueJson { depth: 0 }.deserialize(&mut deserializer)
        .context("invalid or ambiguous catalog update JSON")?;
    deserializer.end().context("trailing catalog update data")?;
    Ok(())
}

struct UniqueJson { depth: usize }

impl<'de> DeserializeSeed<'de> for UniqueJson {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> std::result::Result<(), D::Error> {
        if self.depth > 64 {
            return Err(de::Error::custom("catalog update JSON exceeds nesting limit"));
        }
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for UniqueJson {
    type Value = ();
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("bounded, duplicate-free JSON")
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> { Ok(()) }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> { Ok(()) }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> { Ok(()) }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> { Ok(()) }
    fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<(), E> { Ok(()) }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> { Ok(()) }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        let mut count = 0usize;
        while let Some(()) = seq.next_element_seed(UniqueJson { depth: self.depth + 1 })? {
            count += 1;
            if count > 200_000 {
                return Err(de::Error::custom("catalog update JSON exceeds array limit"));
            }
        }
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let mut seen = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key) {
                return Err(de::Error::custom("duplicate JSON object key"));
            }
            if seen.len() > 4096 {
                return Err(de::Error::custom("catalog update JSON exceeds object limit"));
            }
            map.next_value_seed(UniqueJson { depth: self.depth + 1 })?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
