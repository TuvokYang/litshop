# Windows managed workspace prerequisite (not enabled)

This module is intentionally separate from the Linux `managed_workspace` API.
No profile/UI path enables Windows persistent managed workspaces in this
checkpoint. Existing ephemeral/fixed-directory profiles are unchanged.

Implemented Win32 prerequisite:

* explicitly reviewed private-root creation at a dedicated path; declining a
  preview does not create a file or directory, existing roots are not silently
  adopted by the creation operation;
* canonical bounded fixed-drive Windows paths only, no UNC/reparse objects and
  native local NTFS persistent ACLs required;
* protected explicit owner/current-token SID and a single allow ACE; verify
  actual handle owner, valid DACL, one exact current-user full-access ACE,
  protection from inheritance and expected file/directory inheritance flags;
* no-delete/no-write sharing for the opened directory ancestors, held across
  review, creation and lease lifetime; each has native FileId/volume/creation
  identity, rechecked after creation and on later verification;
* explicitly created private registration and lease files, no hard links (one
  native link only); scoped identity checks bind root, registration directory,
  workspace directory, lock, exact reviewed profile/executable, opaque random
  v4 ID. Hold the native exclusive file lease for each worker lifetime;
* allocation gate and bounded count, reject overlap via native directory
  identities (not case-sensitive path strings), bounded registration and
  exact reopen approval; interrupted or altered data isn't silently deleted,
  adopted or overwritten.

**Evidence boundary:** cross-target compilation only, no physical Windows
NTFS/runtime proof. Windows share conflicts or filesystem/ACL behavior may
cause a conservative refusal, including during creation; no activation until
those paths and process-level contention/recovery have been tested on actual
Windows. A current-account process (including an explicitly trusted ACP
agent), administrator, SYSTEM, or backup/restore privileges can violate this
threat boundary: it is not a Windows sandbox. Crash durability of directory
entries and against machine power interruption is not claimed by Rust
`sync_all` on the registration file. A valid older registration is usable
only after explicit current review and exact identity checks; invalid or
partial records remain retained for manual recovery.

Three ignored Windows native tests cover decline, independent lease/reopen/
retention, held-path rename refusal, profile and overlap rejection and
hard-link rejection. Execute them on a disposable local NTFS working tree:

```
cargo test -p litshop-plugins --lib managed_workspace_windows::tests -- --ignored
```

Add actual cross-process locking races, ACL tamper and reparse-point fixture
tests on a physical Windows machine before enabling UI. Do not use a real
library, synchronize these device-only records, or assume a compatible
filesystem based solely on nominal Windows version.

## Opt-in diagnostic example

A separate Windows executable is available to validate real NTFS/ACL/lease
behavior without launching an ACP agent or loading a literature library.
The program defaults to **no filesystem changes** (a required parent argument,
exact displayed new path, and typed `YES` are mandatory). Choose an existing
ordinary local NTFS scratch parent; do not choose a real library, cloud drive,
synchronized directory or UNC path. Example PowerShell (choose the actual
canonical local scratch directory if the environment path is redirected):

```powershell
.\windows_managed_workspace_diagnostic.exe --parent "$env:LOCALAPPDATA"
```

Only one new private opaque diagnostic container is created, after consent.
It contains a synthetic library, a few private managed workspaces, and short
synthetic test markers. All fixtures are retained, even after failure; this
tool **never automatically deletes files or enables managed workspace mode**.
The precise path is shown before consent. No network calls or model/tool
connections are performed.

Successful checks are printed immediately, followed by a JSON report on
complete success. This exercises actual protected ACL/owner/file identity
checks, decline/overlap rejection, independent workspaces, held directory
rename refusal, actual child-process lock exclusion then successful reopening,
marker retention, inherited ACL rejection, replaced workspace identity and
hardlinked lease rejection. A failure stops the test, reports the underlying
error locally, and does not treat earlier checks as full success. Child probe
mode is restricted to the dedicated private synthetic diagnostic container;
it never creates data or starts an agent. The native launch capability remains
disabled regardless of the diagnostic outcome, until the product has a
separately reviewed Windows activation path and all runtime gates pass.

To build the optional executable from the same source:

```
cargo build --locked -p litshop-plugins --example windows_managed_workspace_diagnostic
```

This checkpoint cross-links a Windows x64 console PE only. It has not been
executed on a real Windows machine; a successful cross-link does not validate
the NTFS/runtime behavior.
