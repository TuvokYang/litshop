# Research result tool boundary

The result unit is immutable, owner-confirmed local literature of the existing research-result type. It is not a live workspace or an executing agent. The ordinary library writer and existing research archive seal remain authoritative.

## Read and associate

The combined project reference provider now accepts:
- search_research_results: title filter and bounded paging over the independently selected candidate set (maximum 16). It does not scan all research projects or discover unrelated private results.
- read_research_result: exact unit UUID, current revision and serialized seal SHA; section manifest (file descriptors), references, tasks, todos, or file. Sections page rather than return an unbounded sealed document. File selection is an archived attachment ID and range, not a host path; the Core reader verifies the whole original before releasing up to 32 KiB within a 128 KiB JSON response envelope. Metadata sections do not assert that an unselected payload was verified.
- link_research_result: exact unit/revision/seal. Existing reference mutation review callback, full archived attachment verification and project atomic reference append apply. No attachment is duplicated and no source research is mutated. Retained evidence stores the optional seal SHA alongside UUID/revision; older records intentionally omit the field. Existing terminal reference receipt retires the changed project generation. Later reading still requires a new reviewed result selection.

The same typed argument parser and capability ceiling govern native ACP and XML. Unsupported result types and vault-backed records are not decrypted or treated as plaintext. Private encrypted result support needs a separately reviewed vault adapter; this feature is not encryption.

## Prepare and publish

The actual main Coordinator runtime can admit prepare_research_result only with the explicit result_proposal launch selection, matching profile Edit ceiling, same live actor and claimed native permit. This operation receives a bounded list of selected workspace-relative files with one FinalReport and exact expected hashes. It verifies hashes using a scoped read-only lease (no contents returned), and appends a typed proposal event to the existing scheduler journal linked to the accepted main actor/turn/native receipt. It neither creates an archive nor publishes a literature record. It is not registered in ordinary chats or child task tool catalogs. The main Coordinator's current native-only runtime is preserved; this operation is not an XML Coordinator workflow.

An owner host can call prepare_proposed_archive on the sole Library writer and idle StudyStore. The same actor must have closed normally, its checklist must be complete, and its exact project generation must be current. The existing ResearchArchiveReview independently requires all active child tasks and TODOs complete and no active attempt; staged file hashes/roles/paths must match the immutable proposal. Existing PendingArchive confirmation is separately reviewed and one-shot; the proposal ID itself is not authority to publish. No background auto-publication or fake publish tool is registered. The owner controller exposes exact completed proposal selection and stage handoff; platform UI wiring is separate. Proposal identity is bound into the owner-reviewed immutable seal. Both stage and final commit check authoritative units through the sole writer, so a successfully renamed result (even after a late projection failure) prohibits republishing the same project/proposal. A prior receipt remains an inspection path, never a second publication authorization.

No filesystem snapshot functionality is introduced. Proposal data contains relative file identities and hashes only and is stored in the existing journal, without copying file payloads.
