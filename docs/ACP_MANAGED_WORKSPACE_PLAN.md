# Managed persistent ACP conversation workspace (prerequisite implementation; launch deferred)

## Current safe baseline

A default Agent process has an isolated disposable working directory and a
separate temporary environment home. Remote load/resume of an old ephemeral
conversation is intentionally refused; explicit fixed reviewed folders and
the format-2 original native directory proof support remote attach when the
Agent supports it. Legacy format 1 remains local readable/exportable.
No managed persistent folder is created automatically.

## Proposed optional mode

- Profile has an explicit mode selection (temporary default, fixed existing
  folder, or managed conversation folder). Legacy profiles preserve existing
  behavior; no quiet migration to persistent storage. No added credentials,
  configuration values or trusted executable data in a .lit package, WebDAV
  unit, library path or transferable transcript.
- Device-local managed root (Windows LOCALAPPDATA; Linux XDG_DATA_HOME or
  private local equivalent), never the user's library or sync root. Fail
  closed on overlap, unsafe ancestor, non-local/unverified volume, symlink,
  reparse or unsafe permissions. Verify ownership, Unix mode 0700, Windows
  explicit private DACL and actual local volume before admitting a root.
  Platform-specific runtime tests required, not merely cross-compilation.
- Reserve a fresh cryptographically random workspace ID, preview the actual
  prospective canonical parent plus generated path and explain persistence,
  disk use, and that external process retains ordinary OS permissions.
  Only the native user approval creates the directory, using exclusive
  non-clobber creation and verifying the final ordinary private directory.
  Do not accept arbitrary paths/IDs from an imported transcript.
- Record a device-local durable workspace registration with exact native
  identity, profile identity, random workspace ID, approved path and creation
  phase. Atomic journal/registration/sync semantics: process or power failure
  before registration leaves an identifiable pending owned directory, not
  an automatically attached workspace. Recovery shows pending state and
  requires explicit inspection/confirmation. Never auto-delete a failed or
  unregistered directory.
- Each conversation has an independent ID and exclusive per-workspace
  device-local lease/advisory lock, held for the worker's lifetime and
  released by OS on crash. Reopening verifies device registration,
  immutable approved launch identity, current canonical/native workspace
  proof, remote session ID, and native approval. Deny concurrent/foreign
  attach; never resume into another workspace. Keep temporary environment
  isolation and only explicitly selected environment variable references.
- Saved history future format binds the registered opaque workspace ID and
  durable proof, not import-controlled absolute directory, executable args,
  env values or access tokens. Existing format-1/2 histories retain local
  view/export and existing fixed-folder compatibility; missing durable
  managed binding does not authorize creation or adoption.
- Retention attested and user-visible: connected and retained workspaces
  listed by ID/size/status/last reviewed; configured count/size thresholds
  prevent new managed allocations until reviewed. An unsandboxed process can
  exceed soft disk budget, so do not claim hard OS quota. No autonomous
  deletion/truncation of user or agent files; removal is separate explicit
  reviewed destructive action, with safe path/identity guard and optional
  manual backup. Existing temporary default still closes and cleans its own
  ephemeral directory.

## Required acceptance

Linux and physical Windows ACL/reparse/security tests; startup and crash
between exclusive creation, identity capture, durable registration and
process launch; two independent managed sessions simultaneously and lease
conflict with second process; actual pinned official ACP v1 strict-cwd
fixture load vs resume after prior child exit; stale file/dir/symlink
replacement refusal; legacy and unregistered history fail closed; profile
migration leaves old behavior unchanged; user declines creation causes no
persistent directory; original transcript remains exportable; cleanup
cannot delete arbitrary or user-reviewed external folders. UI shows actual
proposed path/retention before approval, no silent workspace creation or
source read. No claim OS sandbox or arbitrary Agent compatibility.

## Linux prerequisite

`litshop_plugins::managed_workspace` is a separately testable allocation and
registration prerequisite, not an enabled profile option or GUI feature.
The caller supplies an existing, canonical 0700 private root and existing
library path. It rejects overlapping paths, symlink traversal, writable or
foreign ancestors and non-whitelisted filesystem types. The filesystem type
allowlist (ext, XFS, Btrfs) alone is not proof of the underlying block device's
locality; the future trusted root-setup flow must verify that before activation.
A random UUID preview is consumed by explicit approval; denial writes nothing.
Creation is exclusive and the synced registration is the commit marker.
Failed allocations remain pending (no adoption or automatic deletion), and
all retained entries count toward a conservative 64-directory limit. A locked
file in a separate registration directory provides a cooperating-process
exclusive lease, and native cwd fingerprint and executable/profile identity
are checked again before every proposed use. This is not secure against a
malicious same-UID process racing path replacement or changing registration.
No history import is permitted to choose the root; a future device-local
profile and native approval flow must own that decision.

There is no Windows implementation or fallback. Managed mode is not exposed
by existing public launch APIs; default temporary and fixed-directory
behavior remain unchanged. Remote session-ID registration, startup recovery
inspection/native dashboard, exact reopen preview, stable private root setup,
Windows DACL and volume verification, hardening against same-user races, and
the full actual pinned-SDK launch/restore lifecycle remain open. No claim of
an OS sandbox or complete managed workspace support.
