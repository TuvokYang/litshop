//! Explicit, digest-bound, one-shot scoped CLI review for strict OS plugins.
//! The review is an operator authorization, not a capability token or a
//! transferable library credential. Legacy explicitly trusted execution is
//! not used by this path.
use anyhow::{ensure, Result};
use litshop_core::{Library, UnitManifest};
use litshop_plugin_host::{LibraryBridge, PluginRegistry, RunOptions, RunReport, RuntimePolicy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::PathBuf};

const VERSION: u32 = 1;
const MAX_UNITS: usize = 100;
const MAX_TITLE_BYTES: usize = 4096;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedUnit {
    id: String,
    title: String,
    revision: u64,
    canonical_manifest_sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    version: u32,
    library_root: PathBuf,
    plugin_id: String,
    plugin_version: String,
    plugin_name: String,
    installed_authority_sha256: String,
    strict_os_sandbox: bool,
    permissions: BTreeSet<String>,
    units: Vec<ReviewedUnit>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReviewEnvelope {
    review: Review,
    review_sha256: String,
}

fn digest(domain: &[u8], value: &impl Serialize) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(domain);
    hash.update(serde_json::to_vec(value)?);
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn manifest_digest(m: &UnitManifest) -> Result<String> {
    // A canonical typed DTO digest, not a claim to be the raw packed file hash.
    // Native load validates the underlying current authority separately.
    digest(b"lit-plugin-review-unit-manifest-v1\0", m)
}

fn review_digest(review: &Review) -> Result<String> {
    digest(b"lit-plugin-cli-review-v1\0", review)
}

fn requested_options(export: bool) -> RunOptions {
    let mut opts = RunOptions::default();
    if export {
        opts.permissions
            .insert(litshop_plugin_host::CITATION_EXPORT.into());
    }
    opts
}

fn ids_checked(units: impl Iterator<Item = String>) -> Result<Vec<String>> {
    let ids: Vec<String> = units.collect();
    ensure!(
        !ids.is_empty() && ids.len() <= MAX_UNITS,
        "Strict reviewed plugin scope requires 1–100 explicit native unit IDs"
    );
    ensure!(
        ids.iter()
            .all(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)),
        "Invalid reviewed native unit ID"
    );
    let distinct: BTreeSet<_> = ids.iter().collect();
    ensure!(distinct.len() == ids.len(), "Duplicate reviewed unit ID");
    Ok(ids)
}

pub(crate) fn prepare(
    lib: &Library,
    id: &str,
    version: &str,
    units: Vec<String>,
    export: bool,
) -> Result<ReviewEnvelope> {
    let ids = ids_checked(units.into_iter())?;
    let registry = PluginRegistry::open(lib.root().join("device/plugins"))?;
    let installed = registry.get(id, version)?;
    let opts = requested_options(export);
    ensure!(
        opts.permissions
            .is_subset(&installed.manifest.requested_permissions),
        "Execution permissions not declared in installed manifest"
    );
    let mut reviewed = Vec::with_capacity(ids.len());
    for id in ids {
        let m = lib.load(&id)?;
        ensure!(
            !m.deleted && m.id == id,
            "Reviewed unit is deleted or has changed identity"
        );
        ensure!(
            m.title.len() <= MAX_TITLE_BYTES,
            "Reviewed unit title exceeds budget"
        );
        reviewed.push(ReviewedUnit {
            id,
            title: m.title.clone(),
            revision: m.revision,
            canonical_manifest_sha256: manifest_digest(&m)?,
        });
    }
    let review = Review {
        version: VERSION,
        library_root: lib.root().to_path_buf(),
        plugin_id: installed.manifest.id.clone(),
        plugin_version: installed.manifest.version.clone(),
        plugin_name: installed.manifest.name.clone(),
        installed_authority_sha256: installed.authority_sha256(),
        strict_os_sandbox: true,
        permissions: opts.permissions,
        units: reviewed,
    };
    Ok(ReviewEnvelope {
        review_sha256: review_digest(&review)?,
        review,
    })
}

pub(crate) fn run(
    lib: &Library,
    envelope: ReviewEnvelope,
    approved_sha256: &str,
    node: PathBuf,
) -> Result<RunReport> {
    let r = envelope.review;
    ensure!(
        r.version == VERSION && r.strict_os_sandbox,
        "Unsupported or non-strict plugin review"
    );
    let digest = review_digest(&r)?;
    ensure!(
        approved_sha256 == digest && envelope.review_sha256 == digest,
        "Plugin review digest changed; prepare and review again"
    );
    ensure!(
        lib.root() == r.library_root,
        "Reviewed plugin library boundary changed"
    );
    let ids = ids_checked(r.units.iter().map(|u| u.id.clone()))?;
    let export = r.permissions.contains(litshop_plugin_host::CITATION_EXPORT);
    let mut opts = requested_options(export);
    opts.node = node;
    ensure!(
        opts.policy == RuntimePolicy::SandboxRequired && opts.permissions == r.permissions,
        "Reviewed permission set exceeds strict read-only CLI policy"
    );

    // The exclusive native Library writer lock is held throughout this
    // check and execution. Never widen the scope to discover aliases.
    for u in &r.units {
        let m = lib.load(&u.id)?;
        ensure!(
            !m.deleted
                && m.id == u.id
                && m.revision == u.revision
                && m.title == u.title
                && m.title.len() <= MAX_TITLE_BYTES
                && manifest_digest(&m)? == u.canonical_manifest_sha256,
            "Reviewed unit identity or revision changed; prepare and review again"
        );
    }
    let registry = PluginRegistry::open(lib.root().join("device/plugins"))?;
    // The host revalidates the exact installed authority and checks the
    // worker's copied bytes before launch. This path cannot use trusted
    // unsandboxed policy or grant write, arbitrary resource access, or
    // synthetic ambient UI context.
    let mut bridge = LibraryBridge::readonly_scoped(lib.root(), ids)?;
    registry.run_reviewed(
        &r.plugin_id,
        &r.plugin_version,
        &r.installed_authority_sha256,
        &mut bridge,
        &opts,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_digest_binds_root_ids_revisions_and_permissions() -> Result<()> {
        let mut review = Review {
            version: VERSION,
            library_root: "/synthetic-library".into(),
            plugin_id: "owned@example.invalid".into(),
            plugin_version: "1".into(),
            plugin_name: "Owned test".into(),
            installed_authority_sha256: "a".repeat(64),
            strict_os_sandbox: true,
            permissions: requested_options(false).permissions,
            units: vec![ReviewedUnit {
                id: "native-id".into(),
                title: "A".into(),
                revision: 1,
                canonical_manifest_sha256: "b".repeat(64),
            }],
        };
        let before = review_digest(&review)?;
        review.units[0].revision += 1;
        assert_ne!(before, review_digest(&review)?);
        review.units[0].revision -= 1;
        assert_eq!(before, review_digest(&review)?);
        review
            .permissions
            .insert(litshop_plugin_host::CITATION_EXPORT.into());
        assert_ne!(before, review_digest(&review)?);
        review.permissions = requested_options(false).permissions;
        review.library_root = "/other-library".into();
        assert_ne!(before, review_digest(&review)?);
        assert!(ids_checked(vec!["a".into(), "a".into()].into_iter()).is_err());
        assert!(ids_checked(Vec::<String>::new().into_iter()).is_err());
        assert!(ids_checked((0..101).map(|i| i.to_string())).is_err());
        Ok(())
    }
}
