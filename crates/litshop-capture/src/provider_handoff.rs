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
}
impl ManualProvider {
    pub const fn homepage(self) -> &'static str {
        match self {
            Self::Cnki => "https://www.cnki.net/",
            Self::Ieee => "https://ieeexplore.ieee.org/",
        }
    }
    pub const fn hostname(self) -> &'static str {
        match self {
            Self::Cnki => "www.cnki.net",
            Self::Ieee => "ieeexplore.ieee.org",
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

/// Immutable owner-reviewed collection destination. It cannot be constructed
/// by a browser request. The destination is bound to both the exact library
/// and its organization revision for the lifespan of the connector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureCollectionTarget {
    library_scope: String,
    collection_id: String,
    organization_revision: u64,
    path: String,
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
        })
    }
    /// Scope includes exact immutable destination; pending browser operations
    /// cannot silently cross libraries or collection selection generations.
    pub fn capture_scope(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"litshop-browser-collection-v1\0");
        hash.update(self.library_scope.as_bytes());
        hash.update(self.organization_revision.to_be_bytes());
        hash.update(self.collection_id.as_bytes());
        hash.update([0]);
        hash.update(self.path.as_bytes());
        hex::encode(hash.finalize())
    }
    /// Owner-reviewed logical collection label only, not a filesystem path.
    pub(crate) fn display_label(&self) -> &str { &self.path }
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
                && library.collection_path(&self.collection_id)? == self.path,
            "capture collection changed; no unit was created"
        );
        // The only collection authority is the native owner review, not CSL
        // metadata supplied by the browser or provider page.
        let key = litshop_core::collection_membership_key(&self.collection_id)?;
        metadata.collections.clear();
        metadata.collections.push(key);
        metadata
            .extra
            .retain(|key, _| !key.starts_with("lit.collection.path/"));
        metadata.extra.insert(
            format!("lit.collection.path/{}", self.collection_id),
            self.path.clone(),
        );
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
