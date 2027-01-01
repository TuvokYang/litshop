//! Owner-initiated handoff to the authenticated publisher's ordinary browser
//! workflow. No API key, credentials, browser automation, or guessed search
//! endpoint. Query text and browser destination are deliberately separate.

use anyhow::{ensure, Result};
use url::Url;

/// Providers with a verified public, HTTPS entry point, but no unattended
/// search/download integration provided here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualProvider {
    Cnki,
    Ieee,
    GoogleScholar,
    WebOfScience,
}
impl ManualProvider {
    pub const fn homepage(self) -> &'static str {
        match self {
            Self::Cnki => "https://www.cnki.net/",
            Self::Ieee => "https://ieeexplore.ieee.org/",
            Self::GoogleScholar => "https://scholar.google.com/",
            Self::WebOfScience => "https://www.webofscience.com/",
        }
    }
    pub const fn hostname(self) -> &'static str {
        match self {
            Self::Cnki => "www.cnki.net",
            Self::Ieee => "ieeexplore.ieee.org",
            Self::GoogleScholar => "scholar.google.com",
            Self::WebOfScience => "www.webofscience.com",
        }
    }
}

/// A reviewed, immutable manual search plan. Construction is local-only.
/// The user explicitly copies the query and opens the provider homepage.
/// Never turn untrusted query text into a URL or an OS command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderHandoff {
    provider: ManualProvider,
    query: String,
    url: Url,
}
impl ProviderHandoff {
    pub fn prepare(provider: ManualProvider, query: &str) -> Result<Self> {
        ensure!(query.len() <= 4096, "search query exceeds 4096 bytes");
        ensure!(
            !query.chars().any(|ch| ch.is_control()
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')),
            "search query contains controls"
        );
        let query = query.trim();
        ensure!(!query.is_empty(), "search query is empty");
        let url = Url::parse(provider.homepage())?;
        ensure!(
            url.scheme() == "https"
                && url.host_str() == Some(provider.hostname())
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none(),
            "invalid official provider route"
        );
        Ok(Self {
            provider,
            query: query.into(),
            url,
        })
    }
    pub fn url(&self) -> &str {
        self.url.as_str()
    }
    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn provider(&self) -> ManualProvider {
        self.provider
    }
}

/// Explicit handoff from an opaque IEEE Crossref member result. The only
/// browser destination is the already validated public DOI resolver URL;
/// normal browser redirects/sign-in/verification belong to the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IeeeResultHandoff {
    doi: String,
    article_number: Option<String>,
    url: Url,
}
impl IeeeResultHandoff {
    pub fn prepare(hit: &crate::literature_search::LiteratureHit) -> Result<Self> {
        use crate::literature_search::{LiteratureIdentity, SearchProvider};
        use litshop_core::identifier::normalize_doi;
        ensure!(
            matches!(hit.provider(), SearchProvider::CrossrefIeee | SearchProvider::IeeeXplore)
                && hit.provenance().provider == hit.provider()
                && hit.provenance().endpoint == hit.provider().endpoint(),
            "selected result is not from a verified IEEE discovery provider"
        );
        let LiteratureIdentity::Doi(doi) = hit.identity() else {
            anyhow::bail!("IEEE Crossref result has no exact DOI")
        };
        let metadata = &hit.record().metadata;
        let article_number = if hit.provider() == SearchProvider::IeeeXplore {
            Some(metadata.extra.get("ieee_article_number").and_then(|v|crate::literature_search::ieee_number(v)).ok_or_else(||anyhow::anyhow!("Selected IEEE article number unavailable"))?)
        } else {
            ensure!(metadata.extra.get("crossref_member").map(String::as_str) == Some("263"), "selected IEEE member provenance missing");
            None
        };
        ensure!(
            normalize_doi(doi).as_deref() == Some(doi.as_str())
                && metadata.doi.as_deref().and_then(normalize_doi).as_ref() == Some(doi),
            "selected IEEE result DOI is ambiguous"
        );
        let url = Url::parse(
            metadata
                .url
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("selected IEEE result DOI URL missing"))?,
        )?;
        ensure!(
            url.scheme() == "https"
                && url.host_str() == Some("doi.org")
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && normalize_doi(url.as_str()).as_ref() == Some(doi),
            "invalid selected IEEE result DOI resolver URL"
        );
        let url=if let Some(id)=article_number.as_deref(){Url::parse(&format!("https://ieeexplore.ieee.org/document/{id}"))?}else{url};
        Ok(Self { doi: doi.clone(), article_number, url })
    }
    pub fn doi(&self) -> &str {
        &self.doi
    }
    pub fn url(&self) -> &str {
        self.url.as_str()
    }
}

/// Immutable owner-reviewed collection destination. It cannot be constructed
/// by a browser request. The destination is bound to both the exact library
/// and its organization revision for the lifespan of the connector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureCollectionTarget {
    library_scope: String,
    collection_id: String,
    organization_revision: u64,
    path: String,
    expected_ieee: Option<IeeeResultHandoff>,
}
impl CaptureCollectionTarget {
    pub fn review(
        library: &litshop_core::Library,
        organization_revision: u64,
        id: &str,
    ) -> Result<Self> {
        litshop_core::collection_membership_key(id)?;
        ensure!(
            library.organization()?.revision == organization_revision,
            "collection selection is stale; select it again"
        );
        Ok(Self {
            library_scope: crate::capture_scope_for_root(library.root())?,
            collection_id: id.into(),
            organization_revision,
            path: library.collection_path(id)?,
            expected_ieee: None,
        })
    }
    /// An explicit result-bound capture may target a reviewed collection or
    /// the owner's explicit unclassified Library choice. No arbitrary DOI
    /// string can mint this authority: it must come from an opaque search hit.
    pub fn review_ieee_result(
        library: &litshop_core::Library,
        organization_revision: u64,
        id: Option<&str>,
        hit: &crate::literature_search::LiteratureHit,
    ) -> Result<Self> {
        let expected = IeeeResultHandoff::prepare(hit)?;
        let mut target = if let Some(id) = id {
            Self::review(library, organization_revision, id)?
        } else {
            ensure!(
                library.organization()?.revision == organization_revision,
                "collection selection is stale; select it again"
            );
            Self {
                library_scope: crate::capture_scope_for_root(library.root())?,
                collection_id: String::new(),
                organization_revision,
                path: String::new(),
                expected_ieee: None,
            }
        };
        target.expected_ieee = Some(expected);
        Ok(target)
    }
    /// Reject unrelated captures before decoding/staging the supplied PDF.
    /// The exact DOI is a bibliographic assertion, not authenticated publisher
    /// ownership. Existing provider review still independently validates PDF
    /// bytes, provenance shape and duplicate identity at the sole writer.
    pub(crate) fn verify_expected_article(&self, request: &crate::CaptureRequest) -> Result<()> {
        let Some(expected) = self.expected_ieee.as_ref() else {
            return Ok(());
        };
        use litshop_core::identifier::normalize_doi;
        let raw = request
            .url
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("reviewed IEEE article URL required"))?;
        ensure!(
            crate::provider_identity(raw).is_some_and(|id| id.starts_with("ieee:") && expected.article_number.as_ref().is_none_or(|n| id == format!("ieee:{n}")))
                && request
                    .metadata
                    .get("DOI")
                    .and_then(serde_json::Value::as_str)
                    .and_then(normalize_doi)
                    .as_deref()
                    == Some(expected.doi()),
            "browser article does not match the reviewed IEEE DOI; no unit created"
        );
        Ok(())
    }
    pub(crate) fn expected_doi(&self) -> Option<&str> {
        self.expected_ieee.as_ref().map(IeeeResultHandoff::doi)
    }
    /// Scope includes exact immutable destination; pending browser operations
    /// cannot silently cross libraries or collection selection generations.
    pub fn capture_scope(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        if self.expected_ieee.is_some() {
            hash.update(b"litshop-browser-ieee-result-v1\0");
        } else {
            hash.update(b"litshop-browser-collection-v1\0");
        }
        hash.update(self.library_scope.as_bytes());
        hash.update(self.organization_revision.to_be_bytes());
        hash.update(self.collection_id.as_bytes());
        hash.update([0]);
        hash.update(self.path.as_bytes());
        if let Some(expected) = &self.expected_ieee {
            hash.update([0]);
            hash.update(expected.doi().as_bytes());
            if let Some(id)=expected.article_number.as_deref(){hash.update([0]);hash.update(id.as_bytes());}
        }
        hex::encode(hash.finalize())
    }
    /// Owner-reviewed logical collection label only, not a filesystem path.
    pub(crate) fn display_label(&self) -> Option<&str> {
        (!self.collection_id.is_empty()).then_some(self.path.as_str())
    }
    pub(crate) fn verify_root(&self, root: &std::path::Path) -> Result<()> {
        ensure!(
            crate::capture_scope_for_root(root)? == self.library_scope,
            "capture collection belongs to another library"
        );
        Ok(())
    }
    pub(crate) fn assign_initial_metadata(
        &self,
        library: &litshop_core::Library,
        metadata: &mut litshop_core::Metadata,
    ) -> Result<()> {
        self.verify_root(library.root())?;
        ensure!(
            library.organization()?.revision == self.organization_revision
                && (self.collection_id.is_empty()
                    || library.collection_path(&self.collection_id)? == self.path),
            "capture collection changed; no unit was created"
        );
        // The only collection authority is the native owner review, not CSL
        // metadata supplied by the browser or provider page.
        metadata.collections.clear();
        metadata
            .extra
            .retain(|key, _| !key.starts_with("lit.collection.path/"));
        if !self.collection_id.is_empty() {
            metadata
                .collections
                .push(litshop_core::collection_membership_key(
                    &self.collection_id,
                )?);
            metadata.extra.insert(
                format!("lit.collection.path/{}", self.collection_id),
                self.path.clone(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_tls_homepages_even_with_url_or_command_like_query() {
        for provider in [ManualProvider::Cnki, ManualProvider::Ieee] {
            for query in [
                "人工智能 文献",
                "HTTPS://attacker.invalid/?x=1&pass=abc",
                "<script>alert(1)</script> & '$(cat)' ; %0d%0a",
                "a@b.invalid",
            ] {
                let plan = ProviderHandoff::prepare(provider, query).unwrap();
                assert_eq!(plan.url(), provider.homepage());
                assert_eq!(plan.provider(), provider);
                assert_eq!(plan.query(), query);
                let url = Url::parse(plan.url()).unwrap();
                assert_eq!(url.host_str(), Some(provider.hostname()));
                assert!(url.query().is_none() && url.fragment().is_none());
            }
        }
    }

    #[test]
    fn rejects_empty_controls_and_large_queries() {
        for query in [
            "",
            "  ",
            "foo\r\nbar",
            "foo\0bar",
            "foo\u{202e}bar",
            "foo\u{2066}bar",
            &"文".repeat(1366),
        ] {
            assert!(ProviderHandoff::prepare(ManualProvider::Cnki, query).is_err());
        }
        let plan = ProviderHandoff::prepare(ManualProvider::Ieee, "  signal processing  ").unwrap();
        assert_eq!(plan.query(), "signal processing");
    }
}
