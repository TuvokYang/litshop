# Workspace versioning and independent conversations

## Design constraints

Workspace snapshots protect research data from accidental edits, overwrites and
deletions. They are not a substitute for execution isolation, the literature
unit format, research archives, or remote backups. The native workspace backend
remains the default on Windows, Linux and macOS. LayerFS is an optional version
backend; a Windows installation requires WSL2. A backend preference is distinct
from a verified active backend. Installation and activation must be explicit;
failure to activate does not silently migrate a workspace or erase its current
backend. [Microsoft's WSL installation guide](https://learn.microsoft.com/windows/wsl/install)
and the pinned [LayerFS 2.0.1 release](https://github.com/Ephemeral-AI-Lab/layerfs/releases/tag/v2.0.1)
are the authoritative setup references.

## Data ownership

- Research: stable research ID, one coordinator, persistent scheduled child
  tasks, related literature and a research workspace.
- Conversation: stable conversation ID, its own persisted dialogue history and
  independent default workspace. Temporary subagents may assist it, but it
  cannot launch a research scheduler task or create a research DAG.
- Snapshot history belongs to the workspace owner (research or conversation)
  and is outside the agent-writable tree. Workspace references, archive and
  remote synchronization remain in the existing Litshop domain.
- Keep formal dependencies, including `.venv` and `node_modules`. Exclude
  root `tmp` and secret values. Never follow arbitrary external links.
- Snapshot identities are immutable; rollback creates new history rather than
  deleting historical versions. A rollback must identify the exact source,
  target, affected relative files, and current-version preconditions. Preserve
  the displaced version first; do not overwrite unrelated concurrent edits.

## Execution integration

The host checkpoint manager captures the reviewed workspace using existing
relative-path, no-follow, byte and owner-scope boundaries. The snapshot
backend receives staged regular content and version metadata, not a broad
live-filesystem grant. A failure must be reported before proceeding with a
destructive operation that relies on the checkpoint. Read-only operations do
not require checkpoints. Group related writes under a reviewed run/turn
checkpoint, with a fresh fence before destructive operations as appropriate.

The optional LayerFS adapter uses pinned, typed calls for immutable versions
and materializes a reviewed source version into an ordinary filesystem
staging area, rather than weakening the existing mount checks. It must not
treat WSL2's Linux paths as equivalent to the Windows workspace or execute a
Windows virtual environment from Linux. Per-task copy-on-write branches are a
separate capability from shared-workspace rollback, and may only be advertised
after independent task workspace execution and merge are verified.

The execution sandbox remains MXC. Enabling LayerFS grants no new filesystem,
network or credential permissions. Current version history must also remain
recoverable through Litshop's portable archive/backup path, independent of
LayerFS and WSL2. No uncommitted mount overlay is considered durable.

## Acceptance gates

- Exact native restore, interrupted checkpoint/reopen, conflict and changed
  precondition refusal, preserved unrelated files, no secret or temporary
  content export, dependency directory and link closure.
- LayerFS adapter verifies version, operation status and materialized content;
  rejects unsafe or unavailable capabilities and does not spoof success.
  Actual Linux and WSL2 activation require independent host testing.
- Windows settings show WSL2 availability, official install link, and an
  explicitly reviewed installation action if supported. No automatic
  privileged execution or arbitrary installation script.
- Ordinary conversations can be created, reopened and associated with their
  own workspace; research-only task tools are never admitted merely by
  entering a conversation. The temporary subagent capability is separately
  verified.
