# Whole-research relocation

A research is an entire UUID directory, not an isolated workspace:

```
<selected research parent>/<original study UUID>/
  study.json
  .study.lock
  schedule/          # existing SQLite scheduler history and lock
  workspace/         # all research artifacts and .agents
    .litshop-workspace/ # existing workspace receipts/revisions
```

Other existing files inside the research directory move together without any
rewrite, including unknown future archive data. Device-local chat catalog
association is not in this directory in the legacy format.

The host must close all task, chat, preview and sync writers before committing.
The core also checks the actual workspace lease and scheduler's existing
exclusive writer lock, revalidates physical identity and generation, rejects
active/abandoned attempts requiring recovery, refuses destination conflicts and
moves the entire tree using atomic no-replace rename. This retains inode-bound
workspace journal provenance, original study ID and history. Old roots do not
silently re-open and old project handles fail identity validation.

A reviewed destination receipt distinguishes a successful atomic move from
post-move directory sync/verification. If verification is incomplete, never
blindly retry. Inspect both exact original and selected target: exactly one
must exist and have the reviewed physical identities. Do not delete either
location if ambiguous. The host must persist the reviewed parent paths privately, together with
`recovery_ticket()` before commit. The ticket contains only identities and a
project-state digest (no paths). `StudyRelocation::recover` reconstructs the
review after restart and verifies the unique survivor without moving anything.
Device catalog rebind can be retried against the recovered review.

Legacy conversations remain in the device SQLite catalog. Following successful
verification, `StudyRelocation::rebind_chats` acquires their presence locks and
updates all matching same-ID associations in one SQLite transaction; prior
records, history, readonly and transcript bytes are retained. Repeating is
idempotent; a conflicting path, open conversation or excessive count fails
closed. No scope or permission is automatically granted at the new location.

**Limits:** same volume only, Linux tested separately as available; Windows
native move uses no-replace write-through and may refuse when handles prevent
directory moves. Windows physical acceptance is pending. Legacy custom
external workspaces and cross-volume relocation explicitly reject until
verified portable archive migration can preserve and rebind the workspace
journal. No fallback that drops workspace data or silently copies it is
provided. A host RPC/UI integration and durable cross-process review journal
are independent follow-up work.
