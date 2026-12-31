//! Portable virtual collection definitions. A research reference never relies on
//! collection membership: changing classification is not a citation change.
use anyhow::{ensure, Context, Result};
use litshop_core::{canonical_organization_snapshot, collection_id_from_membership, CollectionDefinition, Library, OrganizationSnapshot};
use std::collections::{BTreeMap, BTreeSet};

const MAX_COLLECTIONS: usize = 4096;

/// Include only active native collections used by selected units and their
/// ancestors. A .lit retains its own membership IDs and historical hints.
pub fn capture(library: &Library, ids: &BTreeSet<String>) -> Result<Vec<CollectionDefinition>> {
    let org = library.organization()?;
    let by_id = org.collections.iter().map(|c| (c.id.as_str(), c)).collect::<BTreeMap<_, _>>();
    let mut selected = BTreeMap::new();
    for id in ids {
        let unit = library.load(id)?;
        for membership in &unit.metadata.collections {
            let Some(mut next) = collection_id_from_membership(membership) else { continue };
            loop {
                let Some(node) = by_id.get(next) else { break };
                if node.deleted { break; }
                if selected.contains_key(&node.id) { break; }
                ensure!(selected.len() < MAX_COLLECTIONS, "too many archive collections");
                selected.insert(node.id.clone(), (*node).clone());
                let Some(parent) = node.parent_id.as_deref() else { break };
                next = parent;
            }
        }
    }
    let defs = selected.into_values().collect::<Vec<_>>();
    validate(&defs)?;
    Ok(defs)
}

pub fn validate(defs: &[CollectionDefinition]) -> Result<()> {
    ensure!(defs.len() <= MAX_COLLECTIONS, "archive collection limit exceeded");
    ensure!(defs.iter().all(|d| !d.deleted), "deleted collection in archive");
    let mut snapshot = OrganizationSnapshot::default();
    snapshot.collections = defs.to_vec();
    canonical_organization_snapshot(&snapshot)?;
    Ok(())
}

/// An exact destination-organization compare-and-set. Existing local collection
/// UUIDs, paths, deleted flags and saved searches are never edited. A same-name
/// different-ID collision remains an explicit classification warning: mapping a
/// document's membership to it would change the imported .lit history.
pub struct CollectionRestorePlan {
    expected: OrganizationSnapshot,
    target: OrganizationSnapshot,
    warnings: Vec<String>,
}
impl CollectionRestorePlan {
    pub fn warnings(&self) -> &[String] { &self.warnings }
    pub fn commit(self, library: &mut Library) -> Result<()> {
        library.apply_organization_snapshot(&self.expected, &self.target)
    }
}
pub fn prepare(library: &Library, defs: &[CollectionDefinition]) -> Result<CollectionRestorePlan> {
    validate(defs)?;
    let expected = library.organization()?.snapshot();
    let mut target = expected.clone();
    let mut active = expected.collections.iter().filter(|c| !c.deleted)
        .map(|c| c.id.clone()).collect::<BTreeSet<_>>();
    let existing = expected.collections.iter().map(|c| c.id.clone())
        .chain(expected.saved_searches.iter().map(|s| s.id.clone())).collect::<BTreeSet<_>>();
    let mut siblings = expected.collections.iter().filter(|c| !c.deleted)
        .map(|c| (c.parent_id.clone(), c.name.to_lowercase())).collect::<BTreeSet<_>>();
    let mut pending = defs.iter().filter(|d| !active.contains(&d.id)).cloned().collect::<Vec<_>>();
    let mut warnings = Vec::new();
    while !pending.is_empty() {
        let before = pending.len();
        let mut later = Vec::new();
        for node in pending {
            if existing.contains(&node.id) {
                warnings.push(format!("Collection unavailable: {}", node.name));
                continue
            }
            if node.parent_id.as_ref().is_some_and(|p| !active.contains(p)) {
                later.push(node);
                continue
            }
            let sibling = (node.parent_id.clone(), node.name.to_lowercase());
            if siblings.contains(&sibling) {
                warnings.push(format!("Collection name conflict: {}", node.name));
                continue
            }
            active.insert(node.id.clone());
            siblings.insert(sibling);
            target.collections.push(node);
        }
        if before == later.len() {
            warnings.extend(later.into_iter().map(|n| format!("Collection parent unavailable: {}",n.name)));
            break;
        }
        pending = later;
    }
    canonical_organization_snapshot(&target).context("invalid destination collection plan")?;
    Ok(CollectionRestorePlan { expected, target, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_core::{collection_membership_key, Metadata};

    #[test]
    fn creates_missing_ancestors_and_preserves_existing_local_moves() -> Result<()> {
        let fixture=tempfile::tempdir_in(std::env::current_dir()?)?;
        let mut source=Library::open(&fixture.path().join("source"))?;
        let parent=source.create_collection(source.organization()?.revision,"Research",None)?;
        let child=source.create_collection(source.organization()?.revision,"Papers",Some(&parent))?;
        let id=source.create_with_metadata("Article", Metadata{collections:vec![collection_membership_key(&child)?],..Default::default()})?;
        let defs=capture(&source,&BTreeSet::from([id]))?;
        assert_eq!(defs.len(),2);
        let mut dest=Library::open(&fixture.path().join("dest"))?;
        let plan=prepare(&dest,&defs)?;
        assert!(plan.warnings().is_empty());
        plan.commit(&mut dest)?;
        assert_eq!(dest.collection_path(&child)?,"Research/Papers");
        dest.rename_collection(dest.organization()?.revision,&parent,"Current")?;
        prepare(&dest,&defs)?.commit(&mut dest)?;
        assert_eq!(dest.collection_path(&child)?,"Current/Papers");
        let mut conflict=Library::open(&fixture.path().join("conflict"))?;
        let local=conflict.create_collection(conflict.organization()?.revision,"Research",None)?;
        let plan=prepare(&conflict,&defs)?;
        assert!(!plan.warnings().is_empty());
        plan.commit(&mut conflict)?;
        assert_eq!(conflict.collection_path(&local)?,"Research");
        assert!(conflict.collection_path(&child).is_err());
        Ok(())
    }
}
