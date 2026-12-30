# Windows CUA selected-window static-label adapter (native acceptance prototype)

This isolated Cargo workspace builds **the same source** located at
`crates/litshop-cua/src/windows/`. The main CUA crate has no integration or
registration of this Windows adapter in this prototype checkpoint. It is
not an ACP or MCP tool, not a shipping dependency, and not native Windows
acceptance. Until a real supported host passes the necessary native tests,
the common CUA provider must advertise **all capabilities false** on this
backend. Do not distribute the diagnostic as a production component.

## Native boundary

- An owner-held picker explicitly arms a single-use selection generation.
  The owner manually focuses the external application; the selection takes
  only the current visible foreground top-level window. No desktop/window
  enumeration, automated focus changes or caller/Agent-supplied HWND.
  Native identity binds HWND, PID/thread, process creation time, same user,
  session and integrity, title/class, rectangle, and pinned process lifetime.
  Replacing/dropping the picker or revoking it invalidates outstanding
  selection/capture/review generations; expired or cancelled operations deny.
- Initial owner approval is required before the one-shot UIA helper captures
  anything. The helper is a fixed native x64 PE with the approved installed
  filename and independently trusted SHA-256. The actual local path must be
  ordinary absolute DOS drive spelling with no device/ADS, reparse or
  ambiguous segments. The file and path ancestors are opened with deny
  write/delete sharing, no reparse points, exact identities/normalized
  volume-GUID path; hard-linked worker files deny. The launch uses the
  pinned volume-GUID path, not the input drive letter. Worker verification
  is repeated before and after the operation.
- The trusted worker blocks for one bounded stdin request. Its parent binds
  it to an unnamed, kill-on-close job limited to one process **before**
  sending the request; job setup failure denies, never launches an
  unassigned UIA action. Native system directories provide the clean child
  environment; no inherited API keys, proxy or user PATH. Bounded async
  pipe IO and the eight-second capture deadline prevent a blocked provider
  or pipe from blocking the owner thread indefinitely. No synchronous
  unbounded reader join. The job is a lifetime/descendant guard, **not**
  filesystem/network sandboxing or proof of package/DLL supply-chain trust.
  An authenticated installer, its protected installation directory and
  native loader acceptance remain required for production.
- The helper uses only Windows UI Automation MTA, `ElementFromHandle` and
  a bounded rooted `RawViewWalker`. Every element reports the same target
  process and rooted native HWND (or no native HWND). Password, edit,
  document and combobox controls reject the entire snapshot before value
  reads. Only noninteractive visible Text/Header/HeaderItem role names
  with native rectangle/hit checks contribute labels. Credential-like
  labels, ambiguous controls and geometry deny. No `ValuePattern`,
  `TextPattern`, screenshot, clipboard, filesystem tools, script execution,
  click, text entry, scroll or global input capability.
- Immutable local preview is reviewed a second time with the exact snapshot
  SHA-256. Review can move focus back to the owner UI: it still verifies
  matching native window identity, live process, generation and expiry,
  without recapturing accessibility content. Approved diagnostic text
  contains only the reviewed labels, no HWND/PID, coordinates, native path
  or window title. No data is exposed to an Agent by this harness.
- Bounds: 500 ms UIA connection/transaction timeouts, 256 visited nodes,
  depth 32, 128 labels, 1 KiB per label, 32 KiB total text, 128 KiB IPC.
  Provider metadata can be misleading, dynamic or incomplete: native hit
  checks are not proof of visual occlusion, and labels may be private.
  This is not a DLP classifier. Explicit owner review is mandatory.

## Native acceptance harness (manual; requires real Windows x64)

Build the isolated native worker and example fixtures only:

```text
cargo build --locked --examples
cargo build --locked --bin litshop-windows-uia-broker-prototype
```

Use the actual resulting trusted worker executable copied to a clean reviewed
local diagnostic directory under its original name
`litshop-windows-uia-broker-prototype.exe`. Compute its SHA-256 independently.
The native worker pin deliberately rejects multiply linked artifacts (Cargo
may hard-link its intermediate and top-level executable), redirected/reparse
paths and unavailable volume-GUID launch routes. No unsafe fallback.

1. Start the separate `owned_static_fixture.exe` window. Run
   `owner_smoke.exe ABSOLUTE_WORKER_EXE TRUSTED_LOWERCASE_SHA256 allow-static`.
   Type SELECT, then manually focus the fixture in the countdown. The harness
   requires the exact owned class/title. Type CAPTURE in the owner terminal,
   then manually return focus to that same fixture. Review every returned
   label and type the exact displayed digest to approve. The expected
   labels are “Owned evidence label” and “Measured fixture 3.14”; the test
   also revokes the generation and verifies no later approved text access.
2. Separately start `owned_static_fixture.exe --deny-edit` and run the same
   owner-smoke procedure with `deny-edit`. That fixture contains only a
   synthetic dummy password/edit control. The negative harness requires a
   fixed typed sensitive-control refusal; arbitrary timeouts/launch/focus
   errors are not treated as successful credential denial.
3. Native production acceptance still needs Windows 10/11 tests for
   overlapping/unrelated windows, stale HWND/PID incarnation, focus change
   during capture, process/window close, worker pin replacement attempts,
   cancellation during blocked UIA providers, malformed/oversized responses,
   installed loader provenance and the actual common owner picker. The
   isolated controlled fixture is not broad compatibility or capture
   performance evidence.

The native harness never reads another arbitrary application, never changes
focus or inputs automatically, and cannot be called from ACP. Linux support
requires a separate owner-selected platform provider with its own native
validation; do not infer Linux/Wayland or screenshot support from UIA.

## Technical references

- [Microsoft UI Automation threading](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading)
- [IUIAutomation2 timeout settings](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nn-uiautomationclient-iuiautomation2)
- [Windows job objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)
- [Windows file handle sharing/reparse behavior](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)
