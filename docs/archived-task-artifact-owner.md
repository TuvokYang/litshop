# Archived task artifacts — exact selected result owner

## Actual scope and missing Angular owner

The existing Angular research board/task history carries exact current
project/task/attempt/history projections, including terminal task selection.
It does **not** carry a user-selected, verified sealed result (unit revision,
review digest, manifest and exact archived successful task/run). Selecting
an old task in that pane is not permission to discover or choose a sealed
result, and does not prove which group files it produced.

The native workbench's existing active task artifact lane
(`crates/litshop-gui/src/native_webview_owner/artifact.rs`) holds a different,
currently active scheduled attempt and live reviewed workspace lease. It
intentionally retires on nonrunning selection. Do not reuse it for archived
artifacts, restore its old lease, or infer a result by project ID, title,
basename, hash alone, latest publication, or current workspace contents.

The existing actual sealed result native dialog has precisely the missing
witness: `select_listed_sealed_result` selects and verifies the exact indexed
result, and the same `Dialog::Detail` is used by the embedded library result
view and the native modal. Its existing group file preview reads the selected
immutable archive via `read_selected_sealed_result_file`. That is **research
group evidence**, not a task artifact attribution service.

## Implemented owner connection (source candidate)

New `research_results_ui/task_artifacts.rs` is a reusable native owner
controller; the existing result-detail UI is a thin caller. No new RPC,
Agent tool, ordinary HTTP route, filesystem path command, model, network,
workspace lease or active task capability is created.

1. Only an actual verified `ResultSelection` received by the existing
   selected result owner binds its private controller. It creates a fresh
   opaque result-view identity and opaque task options for that exact
   archive. Task metadata is paged (24 rows); failed/missing completion rows
   are not selectable. A successful archived row is merely a lookup option,
   not proof of usable task artifacts.
2. A genuine current user selection passes an opaque task option. The
   controller matches the actual current selected result and exact view,
   derives `ArchivedAttemptIdentity` from the actual successful row, and
   consumes this selection into an attempt-view-scoped prepare work item.
   No renderer-provided task ID/path/digest is used as authority.
3. Prepare uses only the already-held matching publication target root, or
   the owner-controlled default project base joined with the archive's
   validated canonical project UUID. `StudyProject::open` and snapshot
   re-establish project identity; no user path, workspace file or network
   read. The only task-attribution operation is
   `prepare_sealed_task_artifacts`, which rechecks actual local durable
   completed-attempt provenance against the exact immutable sealed result.
   Missing project/receipt, mismatched evidence or failed verification
   yields unavailable, not the research group file list. The actual
   service determines whether a file's original path and digest match
   that attempt's durable committed mutation receipt.
4. The controller retains only the returned TaskAttempt opaque aliases;
   its projection contains label, safe relative display name, role,
   bounded size and available read affordance. It never lists group files
   as task files. No receipt digest, raw project/task/run identity, absolute
   workspace path, profile, or permission data is projected. A partial
   capture is explicitly labelled.
5. A current exact user click for a held file alias is admitted once.
   The task owner is moved into the existing bounded native library job;
   `SealedTaskArtifactOwner::read_choice` consumes the exact alias before
   immutable archive read and revalidates receipt/owner authority. The
   controller accepts the reply only for the same actual result view,
   attempt view and pending choice. Replayed or pre-consumed aliases,
   changed owner or scope and failed verification cannot deliver content.
   The result is displayed as safe inert text (up to 8 KiB) or actual
   binary byte count, with a 2 MiB read cap. This is not arbitrary native
   execution or a restored editable workspace. No original workspace
   content is read to reconstruct artifacts.
6. Backs, new result selection, same-result reopen, library identity
   change, owner destruction and failed/pending jobs retire the private
   controller. Existing dialog lifetime and writer cancellation gate
   every actual operation; replies also check exact current result
   identity. Each explicit fresh task selection is a new independent
   owner view, never an automatic retry.

The existing archive group list and preview now explicitly say
"研究组成果" and "研究组成果预览"; they retain the existing group reader.
The task list has a separate "归档任务成果" section. Merely opening a result
does not automatically read any task or file.

## Future Angular handoff — deliberately not enabled

The controller defines a private serializable read-only `Projection`:
opaque `resultView`, page/total actual task count, bounded task options
(`id,title,status,selectable`); optional selected attempt
(`id,taskChoice,title,availability,captureComplete,files,preview`).
Files contain opaque id, relative display path, actual role and size,
`canRead` (false after consumption). Preview is closed inert text/truncated
or binary size only. No path is accepted as an intent.

The closed controller `Intent` variants are Select
(`result_view,task_choice`) and Read
(`result_view,attempt_view,file_choice`). A future physical Angular
owner must first receive the actual exact verified result selection
from the native owner, bind it to physical top-frame owner/current result
and a genuine user gesture, then validate exact field keys/types/opaque
view IDs and bounded serialization. Result/attempt selection lifecycle
and read currentness remain managed by the **same** controller, not a new
RPC or UI-computed task→file map. Do not attach this to ordinary read-only
HTTP or live task artifact dispatch. Angular wiring and actual physical
owner acceptance are not implemented by this patch.

## Verification

Source candidate supplied separately. Both Rust files passed rustc
parse-only (no dependencies compiled). Added controller tests cover
opaque scope/alias binding, real archived task identity derivation using
a synthetic controller-only selection, no group-file fallback, in-flight
one-use admission, missing local owner, stale same-result reopen and
safe bounded inert source projection. These are source tests pending
actual full compile/run; the synthetic selection is not an actual .lit
receipt and does not claim successful artifact read.

The actual research service fixture
`actual_sealed_task_artifact_mapper_matches_only_exact_completed_receipts`
must first compile and pass; it exercises true committed receipt provenance,
matching archived files, same filename/different digest refusal, legacy
unavailable, consumed alias and changed owner. Then run both new GUI
controller tests and the existing result-owner/native library tests.
Finally exercise the actual sealed result dialog/embedded owner in a
disposable local fixture: select a verified result, choose completed
task A, confirm only its archived receipt-matched file is offered and
read once; select task B with no proof and confirm unavailable; explicit
group preview remains separate; close/reopen/switch result/library
during an operation and ensure no late delivery. For a full real
Angular production release, the future exact native owner connection
described above must also be implemented/verified; do not present the
current native dialog as completed Angular integration.
