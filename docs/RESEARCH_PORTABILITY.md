# Research portability

The user's confirmed archive extension is `.research` (literature units
retain `.lit`). A study is identified by its persistent research UUID.
The default research directory is `<studies-base>/<research-id>/`, with its
existing internal `workspace/` unchanged. A custom workspace is still
explicitly bound by the host; portability must not silently change it.

## Archive contract

A complete export is a portable, versioned snapshot of exactly one study:

- Research metadata, original research/task identities, DAG and dependency
  relationships, coordinator and child tasks, TODO history, communications,
  reports, notes, artifacts, and run/usage statistics.
- Research-scoped conversation and turn/tool history and attachment bytes;
  never export an entire device-level database containing unrelated studies.
- Complete workspace content, including reproducibility inputs and results,
  research-local `.agents/` resources. Internal host credentials, active
  grants, provider configuration/keys, device-bound leases, caches and
  absolute machine bindings are not portable. User-authored files are
  reviewed as workspace content; no generic secret detector is perfect.
- Linked literature as independent validated `.lit` packages, with stable
  reference/attachment identity, DOI/URL/title and citation lineage. Missing
  references are explicit, not silently omitted.
- Manifest version, inventory, byte sizes, digests and required feature
  declarations. An incomplete export must not masquerade as a full backup.

Archive creation and verification use bounded streaming I/O, ZIP64, explicit
size limits and safe relative names; no symlink, special file, traversal,
absolute path or duplicate/case-colliding member. Workspace snapshots require
consistent source identity and no conflicting writer. Failure never modifies
the source or publishes a partially valid archive.

## Restoration

1. Verify the archive and every nested literature package in a private
   staging directory. Preserve the archive intact on failure.
2. Resolve package literature into the selected local library: exact identical
   identity may be reused; new units are imported; divergent material is
   preserved or presented as a conflict, never silently overwritten solely
   because a DOI matches. Record original-to-local item/attachment/reference
   mappings. Retain unmatched citations with their metadata and missing state.
3. Restore study and task IDs and history, using the mapping when resolving
   archived references rather than rewriting historical messages. Rebind the
   workspace in the destination with a fresh host grant. Do not restore old
   process/session credentials or silently start agent tasks.
4. Publish the verified research, with an explicit receipt describing
   unresolved references, conflicts and any retained staging data. A failed
   cross-store operation must be retryable without losing originals or
   creating uncontrolled duplicates.

Same-device relocation is a separate operation: the entire UUID directory
moves together, only when quiescent, with no replacement of an occupied
destination and a recoverable chat binding change. A cross-volume or external
workspace case is not treated as successful until copying, integrity and
new binding are actually verified.

This is an acceptance contract, not a claim that all implementation paths
are shipped. Test native restore on clean installations and interrupted
operations before releasing.
