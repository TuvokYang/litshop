//! Semantic organization reconciliation. The inputs are verified content
//! snapshots, not local revision counters. An unavailable ancestor must not
//! turn absence or a different definition into an inferred deletion.
use super::*;
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationMergeChoice {
    Local,
    Remote,
    Base,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationConflictKind {
    MissingBase,
    ConcurrentCreate,
    DeleteVsEdit,
    DefinitionType,
    Field,
    Structure,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OrganizationConflict {
    pub id: String,
    pub path: String,
    pub kind: OrganizationConflictKind,
    pub base: Option<Value>,
    pub local: Option<Value>,
    pub remote: Option<Value>,
    pub message: String,
    pub selected: Option<OrganizationMergeChoice>,
    /// An explicitly selected structural whole-definition replacement takes
    /// precedence over an earlier field-level decision for this definition.
    pub superseded_by: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OrganizationMergePreview {
    pub plan_id: String,
    pub base_sha256: Option<String>,
    pub local_sha256: String,
    pub remote_sha256: String,
    pub conflicts: Vec<OrganizationConflict>,
    pub choices: BTreeMap<String, OrganizationMergeChoice>,
    /// Present only when every required choice was made and the whole graph
    /// and saved-search collection validate. Never publish a partial candidate.
    pub candidate: Option<OrganizationSnapshot>,
    pub validation_error: Option<String>,
}
impl OrganizationMergePreview {
    pub fn unresolved(&self) -> Vec<&OrganizationConflict> {
        self.conflicts
            .iter()
            .filter(|c| c.selected.is_none() && c.superseded_by.is_none())
            .collect()
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "definition_kind",
    content = "definition",
    rename_all = "snake_case"
)]
enum Definition {
    Collection(CollectionDefinition),
    SavedSearch(SavedSearchDefinition),
}
impl Definition {
    fn id(&self) -> &str {
        match self {
            Self::Collection(c) => &c.id,
            Self::SavedSearch(s) => &s.id,
        }
    }
    fn deleted(&self) -> bool {
        match self {
            Self::Collection(c) => c.deleted,
            Self::SavedSearch(s) => s.deleted,
        }
    }
    fn same_kind(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Collection(_), Self::Collection(_))
                | (Self::SavedSearch(_), Self::SavedSearch(_))
        )
    }
}
type Definitions = BTreeMap<String, Definition>;
fn definitions(s: &OrganizationSnapshot) -> Definitions {
    s.collections
        .iter()
        .cloned()
        .map(Definition::Collection)
        .chain(
            s.saved_searches
                .iter()
                .cloned()
                .map(Definition::SavedSearch),
        )
        .map(|d| (d.id().into(), d))
        .collect()
}
fn snapshot(defs: &Definitions) -> OrganizationSnapshot {
    let mut result = OrganizationSnapshot::default();
    for d in defs.values() {
        match d {
            Definition::Collection(c) => result.collections.push(c.clone()),
            Definition::SavedSearch(s) => result.saved_searches.push(s.clone()),
        }
    }
    result
}
fn definition_path(id: &str) -> String {
    format!("definitions/{id}")
}
fn json<T: Serialize>(value: Option<&T>) -> Result<Option<Value>> {
    value
        .map(serde_json::to_value)
        .transpose()
        .map_err(Into::into)
}
struct Merge<'a> {
    has_base: bool,
    choices: &'a BTreeMap<String, OrganizationMergeChoice>,
    conflicts: BTreeMap<String, OrganizationConflict>,
    encountered: BTreeSet<String>,
}
impl Merge<'_> {
    fn choose<T: Clone + Serialize>(
        &mut self,
        path: &str,
        kind: OrganizationConflictKind,
        base: Option<&T>,
        local: Option<&T>,
        remote: Option<&T>,
        message: String,
    ) -> Result<Option<T>> {
        let chosen = self.choices.get(path).copied();
        self.encountered.insert(path.into());
        ensure!(
            chosen != Some(OrganizationMergeChoice::Base) || self.has_base,
            "cannot choose an unavailable organization ancestor for {path}"
        );
        let selected = chosen.unwrap_or(OrganizationMergeChoice::Local);
        self.conflicts.insert(
            path.into(),
            OrganizationConflict {
                id: path.into(),
                path: path.into(),
                kind,
                base: json(base)?,
                local: json(local)?,
                remote: json(remote)?,
                message,
                selected: chosen,
                superseded_by: None,
            },
        );
        Ok(match selected {
            OrganizationMergeChoice::Local => local.cloned(),
            OrganizationMergeChoice::Remote => remote.cloned(),
            OrganizationMergeChoice::Base => base.cloned(),
        })
    }
    fn field<T: Clone + Serialize + PartialEq>(
        &mut self,
        id: &str,
        field: &str,
        base: &T,
        local: &T,
        remote: &T,
    ) -> Result<T> {
        if local == remote || remote == base {
            return Ok(local.clone());
        }
        if local == base {
            return Ok(remote.clone());
        }
        self.choose(
            &format!("{}/{}", definition_path(id), field),
            OrganizationConflictKind::Field,
            Some(base),
            Some(local),
            Some(remote),
            format!("Both devices changed {field} differently; choose one value."),
        )?
        .ok_or_else(|| anyhow!("organization scalar choice unexpectedly absent"))
    }
    fn definition(
        &mut self,
        id: &str,
        base: Option<&Definition>,
        local: Option<&Definition>,
        remote: Option<&Definition>,
    ) -> Result<Option<Definition>> {
        if local == remote {
            return Ok(local.cloned());
        }
        let path = definition_path(id);
        if !self.has_base {
            return self.choose(&path,OrganizationConflictKind::MissingBase,base,local,remote,
                "No verified common ancestor; choose the whole definition explicitly (absence is a choice, not an inferred deletion).".into());
        }
        // Native deletion is a tombstone. A missing previously defined ID may
        // represent historical restore/replacement, not a normal deletion. Never
        // infer that removal solely from a branch lacking the record.
        if base.is_some() && (local.is_none() || remote.is_none()) {
            return self.choose(&path,OrganizationConflictKind::DeleteVsEdit,base,local,remote,
                "A previously defined ID is absent on one device; confirm the intended whole-definition state.".into());
        }
        if let Some(b) = base {
            if local.is_some_and(|d| !b.same_kind(d)) || remote.is_some_and(|d| !b.same_kind(d)) {
                return self.choose(&path,OrganizationConflictKind::DefinitionType,base,local,remote,
                    "The same stable ID represents incompatible definition kinds; choose one whole definition.".into());
            }
        }
        if remote == base {
            return Ok(local.cloned());
        }
        if local == base {
            return Ok(remote.cloned());
        }
        let (Some(b), Some(l), Some(r)) = (base, local, remote) else {
            return self.choose(
                &path,
                OrganizationConflictKind::ConcurrentCreate,
                base,
                local,
                remote,
                "Both devices created different definitions at the same stable ID.".into(),
            );
        };
        if !b.same_kind(l) || !b.same_kind(r) {
            return self.choose(&path,OrganizationConflictKind::DefinitionType,base,local,remote,
                "The same stable ID represents incompatible definition kinds; choose one whole definition.".into());
        }
        // Both branches changed. Do not mix a deletion/restoration with edits
        // from the other branch. Explicit choice protects stale text/parent/query.
        if l.deleted() != b.deleted() || r.deleted() != b.deleted() {
            return self.choose(
                &path,
                OrganizationConflictKind::DeleteVsEdit,
                base,
                local,
                remote,
                "Deletion or restoration overlaps another change; choose one whole definition."
                    .into(),
            );
        }
        Ok(Some(match (b, l, r) {
            (Definition::Collection(b), Definition::Collection(l), Definition::Collection(r)) => {
                Definition::Collection(CollectionDefinition {
                    id: id.into(),
                    name: self.field(id, "name", &b.name, &l.name, &r.name)?,
                    parent_id: self.field(
                        id,
                        "parent_id",
                        &b.parent_id,
                        &l.parent_id,
                        &r.parent_id,
                    )?,
                    deleted: b.deleted,
                })
            }
            (
                Definition::SavedSearch(b),
                Definition::SavedSearch(l),
                Definition::SavedSearch(r),
            ) => {
                // Query is a single semantic expression; competing query edits
                // are not silently combined into a potentially different result set.
                let query = self.field(
                    id,
                    "query",
                    &serde_json::to_value(&b.query)?,
                    &serde_json::to_value(&l.query)?,
                    &serde_json::to_value(&r.query)?,
                )?;
                Definition::SavedSearch(SavedSearchDefinition {
                    id: id.into(),
                    name: self.field(id, "name", &b.name, &l.name, &r.name)?,
                    query: serde_json::from_value(query)?,
                    deleted: b.deleted,
                })
            }
            _ => unreachable!("definition kinds checked"),
        }))
    }
}

/// Return all implicated IDs for every structural issue. A single selected
/// whole-definition override may resolve multiple issues; issue discovery is
/// repeated after choices because a new combination can introduce another one.
fn structural_issues(defs: &Definitions) -> BTreeMap<String, BTreeSet<String>> {
    let mut issues = BTreeMap::<String, BTreeSet<String>>::new();
    let mut add = |id: &str, message: String| {
        let set = issues.entry(id.into()).or_default();
        if set.len() < 8 {
            set.insert(message);
        }
    };
    let collections = defs
        .values()
        .filter_map(|d| match d {
            Definition::Collection(c) => Some((c.id.as_str(), c)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let mut siblings = BTreeMap::<(Option<&str>, String), Vec<&str>>::new();
    let mut search_names = BTreeMap::<String, Vec<&str>>::new();
    for c in collections.values() {
        if !c.deleted {
            siblings
                .entry((c.parent_id.as_deref(), c.name.to_lowercase()))
                .or_default()
                .push(&c.id);
        }
        if let Some(parent_id) = c.parent_id.as_deref() {
            if collections
                .get(parent_id)
                .is_none_or(|p| !c.deleted && p.deleted)
            {
                let message = format!(
                    "Collection {} requires an existing, active parent when active: {}",
                    c.id, parent_id
                );
                add(&c.id, message.clone());
                add(parent_id, message);
            }
        }
    }
    for d in defs.values() {
        if let Definition::SavedSearch(s) = d {
            if !s.deleted {
                search_names
                    .entry(s.name.to_lowercase())
                    .or_default()
                    .push(&s.id);
            }
        }
    }
    for ((_, name), ids) in siblings {
        if ids.len() > 1 {
            let message = format!(
                "Merged siblings have the same case-insensitive name {name:?}: {}",
                format!(
                    "{} ({} IDs)",
                    ids.iter().take(8).copied().collect::<Vec<_>>().join(", "),
                    ids.len()
                )
            );
            for id in ids {
                add(id, message.clone());
            }
        }
    }
    for (name, ids) in search_names {
        if ids.len() > 1 {
            let message = format!(
                "Merged saved searches have the same case-insensitive name {name:?}: {}",
                format!(
                    "{} ({} IDs)",
                    ids.iter().take(8).copied().collect::<Vec<_>>().join(", "),
                    ids.len()
                )
            );
            for id in ids {
                add(id, message.clone());
            }
        }
    }
    // Iterative walk with cached depth. No recursion even for corrupted graphs.
    let mut depths = BTreeMap::<&str, usize>::new();
    let mut failed = BTreeSet::<&str>::new();
    for id in collections.keys().copied() {
        if depths.contains_key(id) || failed.contains(id) {
            continue;
        }
        let mut chain: Vec<&str> = Vec::new();
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        let mut current = Some(id);
        let mut depth = 0;
        let mut valid = true;
        while let Some(node) = current {
            if let Some(known) = depths.get(node) {
                depth = *known;
                break;
            }
            if failed.contains(node) || !collections.contains_key(node) {
                valid = false;
                break;
            }
            if let Some(start) = seen.get(node).copied() {
                let cycle = &chain[start..];
                let message = format!(
                    "Merged parent choices form a cycle: {}",
                    format!(
                        "{} ({} IDs)",
                        cycle.iter().take(8).copied().collect::<Vec<_>>().join(", "),
                        cycle.len()
                    )
                );
                for cycle_id in cycle {
                    add(cycle_id, message.clone());
                }
                valid = false;
                break;
            }
            seen.insert(node, chain.len());
            chain.push(node);
            current = collections[node].parent_id.as_deref();
        }
        if !valid {
            failed.extend(chain);
            continue;
        }
        for node in chain.into_iter().rev() {
            depth += 1;
            if depth > 128 {
                // The excessive-depth node and its ancestry can require
                // competing move decisions; expose the whole implicated chain.
                let message = format!("Merged collection nesting exceeds 128 levels at {node}");
                add(node, message.clone());
                let mut parent = collections[node].parent_id.as_deref();
                for _ in 0..128 {
                    let Some(p) = parent else {
                        break;
                    };
                    add(p, message.clone());
                    parent = collections.get(p).and_then(|c| c.parent_id.as_deref());
                }
            }
            depths.insert(node, depth);
        }
    }
    if defs.len() > 50_000 {
        let message="Merged organization exceeds the 50,000-definition limit; explicitly choose a side for affected definitions.".to_owned();
        // Any definition can be chosen absent only if absent on a verified side.
        for id in defs.keys() {
            add(id, message.clone());
        }
    }
    issues
}

/// Pure preview with no choices. Every differing record without a verified
/// common ancestor is an explicit conflict, including unilateral creation.
pub fn preview_organization_merge(
    base: Option<&OrganizationSnapshot>,
    local: &OrganizationSnapshot,
    remote: &OrganizationSnapshot,
) -> Result<OrganizationMergePreview> {
    preview_organization_merge_with_choices(base, local, remote, &BTreeMap::new())
}
pub fn preview_organization_merge_with_choices(
    base: Option<&OrganizationSnapshot>,
    local: &OrganizationSnapshot,
    remote: &OrganizationSnapshot,
    choices: &BTreeMap<String, OrganizationMergeChoice>,
) -> Result<OrganizationMergePreview> {
    let base = base.map(canonical_organization_snapshot).transpose()?;
    let local = canonical_organization_snapshot(local)?;
    let remote = canonical_organization_snapshot(remote)?;
    let base_sha256 = base.as_ref().map(organization_content_digest).transpose()?;
    let local_sha256 = organization_content_digest(&local)?;
    let remote_sha256 = organization_content_digest(&remote)?;
    let plan_id = hex::encode(Sha256::digest(serde_json::to_vec(&(
        1u32,
        &base_sha256,
        &local_sha256,
        &remote_sha256,
    ))?));
    let b = base.as_ref().map(definitions).unwrap_or_default();
    let l = definitions(&local);
    let r = definitions(&remote);
    let ids = b
        .keys()
        .chain(l.keys())
        .chain(r.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut merge = Merge {
        has_base: base.is_some(),
        choices,
        conflicts: BTreeMap::new(),
        encountered: BTreeSet::new(),
    };
    let mut result = Definitions::new();
    for id in &ids {
        if let Some(def) = merge.definition(id, b.get(id), l.get(id), r.get(id))? {
            result.insert(id.clone(), def);
        }
    }
    // Structural choices are accepted only for IDs implicated by a real issue
    // in this exact replay. Applying a chosen whole definition may expose a
    // secondary issue, so iterate with a monotonic set of processed overrides.
    let mut applied = BTreeSet::new();
    let mut structural = BTreeMap::<String, BTreeSet<String>>::new();
    loop {
        let issues = structural_issues(&result);
        if issues.is_empty() {
            break;
        }
        let mut changed = false;
        for (id, messages) in issues {
            ensure!(
                ids.contains(&id),
                "merged definition references a parent absent from all verified inputs"
            );
            structural.entry(id.clone()).or_default().extend(messages);
            let path = format!("{}/structure", definition_path(&id));
            if choices.contains_key(&path) && applied.insert(id.clone()) {
                let message = structural[&id]
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ");
                let picked = merge.choose(
                    &path,
                    OrganizationConflictKind::Structure,
                    b.get(&id),
                    l.get(&id),
                    r.get(&id),
                    message,
                )?;
                match picked {
                    Some(def) => {
                        result.insert(id.clone(), def);
                    }
                    None => {
                        result.remove(&id);
                    }
                }
                // Choosing the whole definition explicitly overrides its scalar
                // conflicts; the discarded value is still represented in proof.
                let prefix = format!("{}/", definition_path(&id));
                for conflict in merge.conflicts.values_mut() {
                    if conflict.id != path
                        && (conflict.id == definition_path(&id) || conflict.id.starts_with(&prefix))
                    {
                        conflict.superseded_by = Some(path.clone());
                    }
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let remaining_issues = structural_issues(&result);
    for (id, messages) in structural {
        let path = format!("{}/structure", definition_path(&id));
        if !applied.contains(&id) && !remaining_issues.contains_key(&id) {
            // A selected override on another implicated definition already
            // fixed the problem; it would be wrong to require a redundant choice.
            continue;
        }
        if !applied.contains(&id) {
            // Register choice options; unresolved structural conflicts do not
            // substitute a default whole definition into the working candidate.
            merge.choose(
                &path,
                OrganizationConflictKind::Structure,
                b.get(&id),
                l.get(&id),
                r.get(&id),
                messages.into_iter().collect::<Vec<_>>().join("; "),
            )?;
        } else if let Some(c) = merge.conflicts.get_mut(&path) {
            c.message = messages.into_iter().collect::<Vec<_>>().join("; ");
        }
    }
    ensure!(
        choices.keys().all(|id| merge.encountered.contains(id)),
        "unknown or no-longer-applicable organization merge choice"
    );
    let unresolved = merge
        .conflicts
        .values()
        .any(|c| c.selected.is_none() && c.superseded_by.is_none());
    // Archived immutable source evidence is never an executable query and is
    // append-only, so merge retains the exact union even without an ancestor.
    let mut merged = snapshot(&result);
    merged.source_saved_search_receipts = organization::union_source_search_receipts(
        base.iter().chain([&local, &remote])
    )?;
    merged.source_feed_subscription_receipts = organization::union_source_feed_receipts(
        base.iter().chain([&local, &remote])
    )?;
    let (candidate, validation_error) = match canonical_organization_snapshot(&merged) {
        Ok(candidate) if !unresolved => (Some(candidate), None),
        Ok(_) => (None, None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    Ok(OrganizationMergePreview {
        plan_id,
        base_sha256,
        local_sha256,
        remote_sha256,
        conflicts: merge.conflicts.into_values().collect(),
        choices: choices.clone(),
        candidate,
        validation_error,
    })
}

/// Reject stale or forged preview, reject unknown/incomplete choice maps, and
/// return only a completely validated target. If a combination exposes a new
/// structure conflict, call preview_organization_merge_with_choices for its
/// explicit options rather than falling back to a last-writer-wins state.
pub fn resolve_organization_merge(
    preview: &OrganizationMergePreview,
    base: Option<&OrganizationSnapshot>,
    local: &OrganizationSnapshot,
    remote: &OrganizationSnapshot,
    choices: &BTreeMap<String, OrganizationMergeChoice>,
) -> Result<OrganizationSnapshot> {
    let verified = preview_organization_merge_with_choices(base, local, remote, &preview.choices)?;
    ensure!(
        &verified == preview,
        "stale or altered organization merge preview"
    );
    let resolved = preview_organization_merge_with_choices(base, local, remote, choices)?;
    if let Some(candidate) = resolved.candidate.as_ref() {
        return Ok(candidate.clone());
    }
    let missing = resolved
        .unresolved()
        .iter()
        .map(|c| c.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    bail!(
        "organization merge requires explicit valid conflict choices: {}{}",
        missing,
        resolved
            .validation_error
            .map(|e| format!("; {e}"))
            .unwrap_or_default()
    )
}
