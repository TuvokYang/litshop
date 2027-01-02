# Owner-reviewed declarative PTC registration (source candidate)

This deliberately narrow host-only storage step is separate from the existing
per-project/profile PTC execution pins. Neither a model request, a saved
registration, a version digest nor a successful save is a tool grant, load,
runner, permission or activation. Arbitrary executable TypeScript/Python,
provider calls, shell, network and sandbox claims are not introduced.

## Actual scope and request boundary

`PtcSaveRequest::from_reviewed_lease` accepts the name of an existing
owner-reviewed declarative recipe only, deriving its exact raw bytes and
digest from the actual current `ResearchSessionLease`. The same live
already-held workspace read boundary rechecks the source; there is no
path input or reacquisition of a historical lease. An inert request carries
the actual project/generation/lifecycle actor/attempt and a physical
project/library/workspace scope witness. The model cannot supply any of
those identities, target scope, profile, expected version or approval.
The original bounded parser/dataflow stays authoritative.

The owner chooses Global, Research, or Task in the distinct host review.
Research scope binds to this physical project, not only a UUID that can be
copied; Task requires the actual held task attempt lineage. Task scope is
not available from a coordinator/ordinary research lease with no task.
Origin stays private, and global save is not an automatic promotion or
disclosure to another research/actor. Every candidate's full literal
strings are checked for local paths and the actual owner ResultGuard;
JSON-pointer expressions are not treated as filesystem paths. Exact
original reviewed recipe bytes, not reserialized/reconstructed code, are
saved only after an affirmative owner decision.

`prepare_owner` uses the actual existing device settings directory;
`ptc-registrations.sqlite3` is an inert append-only version catalog, not the
existing execution-pin trust database. The settings directory must be
physically disjoint from the held library/project/workspace. Before use
the review pins the physical ordinary parent/ancestors and existing DB
identity (or witnessed absence), verifies fixed local catalog files and
exact schema, and reads the expected head without creation or migration.
Approval rechecks the same live actor, source, scope, directory/leaf and
exact previous saved version; SQLite immediate transaction append is
bounded and a concurrent/stale review cannot replace another version.
Same exact bytes in the same scope are a no-op, not a second version.
Different scopes have independent histories. Decline performs no write.
Post-commit uncertainty produces no success receipt or automatic replay;
the root checks are cooperative physical identity fences, not an OS
sandbox or defense against arbitrary hostile concurrent filesystem writes.

## Integration status and acceptance boundary

This module is a host-only request/review/registration seam; it does not
register a model tool or add a WebView/native settings control. The genuine
future model-request entry must pass only a name from its currently held
actor and the existing managed ResultGuard, present the move-only actual
owner review, and never imply activation. Global registration does not
make a recipe available for execution: a later explicitly reviewed fresh
session import/factory must use the existing held workspace/tool/dependency
and result-guard checks, independently of this storage receipt. Current
production local declarative PTC behavior and active prompt snapshots
are unchanged; no executable PTC route is added.

Source tests exercise real synthetic StudyProject/Library, current
ResearchSessionLease with reviewed read/list+recipe+lifecycle bindings,
actual SQLite registration and scope/version CAS, source edits/revocation,
foreign/unsupported scope, replaced physical parent, path and credential
disclosure fences, no execution-name expansion. Test selectors:
`study_ptc_registry::tests` in litshop-research. The local isolated
in-memory SQLite DDL smoke and Rust AST syntax checks passed; no full Rust
build or actual product model request/GUI acceptance has yet been run at
this source checkpoint (the existing environment is disk constrained).
