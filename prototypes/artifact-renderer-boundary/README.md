# Independent artifact renderer boundary — executable lab, not shipping

This is the next implementation step after the reviewed
`artifact_preview/interactive` owner/route admission. It supplies bounded
native offscreen frame and owner-input admission, and a fixed Linux
process-isolation startup/negative-canary diagnostic. **No HTML renderer is
enabled, no artifact is passed into a browser, and no product runtime
capability is minted.**

## Actual environment evidence

The current development sandbox has a Chromium launcher but not its real
executable. WebKitGTK libraries are present, but an accepted display/renderer
and native sandbox startup are not available. A separately compiled static
harmless C child was tested using the actual fixed Bubblewrap executable with
every namespace unshared, all capabilities dropped, clear environment, private
proc/dev/tmp, and only the test binary mounted read-only. Bubblewrap 0.12.0
failed before executing even this child: the loopback NETLINK_ROUTE socket
operation is not permitted. The outer environment also denies binding an
abstract Unix socket for the full synthetic test canary.

No network-sharing option, environment inheritance, alternate launcher,
sandbox disable switch, or changed host policy was used.

The checked-in-style developer diagnostic below reproduces the startup hold
and exercises the full fixed synthetic test on a normally configured host.
Its exit status is always 2 (runtime capability held), with a bounded
diagnostic reason; even a successful synthetic observation does not prove
browser isolation. It neither checks nor launches a real user's artifacts.

```sh
python prototypes/artifact-renderer-boundary/tests/probe_linux.py
```

Current verified output:
```json
{"interactiveRuntimeEnabled":false,"nativeIsolationAccepted":false,"reason":"bubblewrap_loopback_netlink_denied","status":"held"}
```

On a host where startup works, the probe checks:

- synthetic outside-file reads and writes denied, read-only runtime, only
  private scratch writable;
- no inherited environment values or unexpected descriptors;
- distinct user, mount, PID, IPC and network namespaces;
- actual host loopback TCP/abstract Unix canaries inaccessible, no connection
  observed by the parent;
- real descendant writes a heartbeat before close, pipe closes promptly after
  the exact test owner terminates, before its normal bounded lifetime.
  This is a limited observed teardown property, not complete browser-tree
  isolation or a claim of arbitrary process containment.

It uses an owner-created temporary directory and fixed source/binary,
never an input executable from a user, workspace, model, or browser. Windows
and macOS intentionally remain held; no unsupported-backend fallback.

## Portable offscreen frame/input protocol

`src/frame_transport.rs` has no non-standard-library dependencies. Run the
actual implementation's tests without Cargo workspace or Angular AOT:

```sh
rustc --edition 2021 --test prototypes/artifact-renderer-boundary/src/frame_transport.rs -o /tmp/litshop-artifact-frame-test
/tmp/litshop-artifact-frame-test
```

A dedicated runtime may produce **opaque BGRA** native offscreen frames via
a private OS pipe to its trusted owner. The first rendering profile requires
opaque pixels (alpha=255) rather than guessing a browser's premultiplication
semantics. The existing trusted Angular artifact canvas would receive only
the verified RGBA result, never untrusted DOM, JavaScript, URL, texture/OS
handle, or generic host message. No change to the approved artifact layout.

The binary fixed 56-byte header is:

| Byte offset | Field |
|---:|---|
| 0–3 | ASCII LAF1 |
| 4 | begin (1), chunk (2), end (3) |
| 5–7 | all reserved bytes zero |
| 8–23 | exact private owner nonce, nonzero |
| 24–31 | owner view revision, unsigned little endian, JS-safe |
| 32–39 | strictly consecutive frame sequence, unsigned little endian |
| 40–43 | width (begin only), unsigned little endian |
| 44–47 | height (begin only), unsigned little endian |
| 48–51 | exact ordered byte offset (chunk only), unsigned little endian |
| 52–55 | chunk length (chunk only), unsigned little endian |

Bounds: 1–1600×1–1200, exactly four bytes/pixel, ≤7,680,000 bytes/frame;
each chunk 1–65,536 bytes, at most 128 chunks. Thus one frame wire is at most
7,687,280 bytes, including all headers; at most one pending and one latest
immutable complete frame, 15,360,000 retained pixel bytes total; no queue.
Each owner is additionally capped at 9,000 frames, with the existing
exact candidate expiry and owner-local deadline still independently mandatory. Incomplete, sparse, out-of-order, oversized, malformed,
wrong owner/revision, replayed, disconnected or nonopaque data retires the
whole presentation. No automatic pipe resynchronization, fallback image or
new authority. The trusted owner authenticates which actual isolated child
owns that pipe; a nonce alone is not process isolation. The generic Read API
must run on its dedicated bounded owner worker with real deadline and child
termination, never block the UI or allow an untrusted process to hold a
scope indefinitely. The actual native owner must additionally limit paint
rate and deliver only the latest verified frame; a product WebView transport
may need a separate bounded tile/row decoder or native canvas bridge to meet
its current physical message-size budget.

The input gate admits only the exact currently painted frame witness:
bounded single primary pointer gestures, wheel, focus/blur, a small closed
key vocabulary, and explicit bounded printable user text. No clipboard,
file/drop, system shortcut, URL, device/OS handle or arbitrary commands.
Out-of-bounds, duplicate press, stale frame/scope, no focus, control text,
oversized text, resize or owner retirement fail closed. A real native
controller must first capture a genuine local user gesture; this prototype
does not parse browser-supplied trust flags, dispatch input to an engine, or
assert physical IME/drag acceptance. On real geometry changes, capture loss,
blur or retirement require the driver to cancel/release corresponding child
input, not carry it to another artifact.

Tests exercise exact pixel color/channel conversion across chunk boundaries,
latest-only display, all malformed/replay/scope/size/alpha cases, actual Unix
kernel stream incremental reads and peer disconnect, and scoped input state.
Portable state and framing are platform-independent; the extra UnixStream
test does not imply Windows or macOS runtime acceptance.

## Actual future owner wiring, with explicit hold

1. Retain the existing real `OwnerArtifactPreview` candidate revalidation,
   exact native gesture, owner epoch, nonce, expiry and one-shot route policy.
2. Construct an independently accepted native isolated renderer process and
   derive its actual backend/runtime witness. No current type can construct
   that witness; the lab's empty enum is a standalone placeholder for the
   existing sealed owner proof, not a second authorization path.
3. Bind its dedicated non-page-accessible byte/display/input links to the
   exact runtime child and owner scope. The artifact page never receives an
   OS pipe, application API, workspace path, or generic host callback. Only
   approved exact artifact bytes enter the existing independent resource gate,
   never into the workbench DOM.
4. Wire trusted native engine callbacks to the reviewed resource policy,
   frame producer and exact input consumer. Establish real platform
   filesystem/network containment including browser descendants and
   browser-internal/broker routes; test arbitrary self-frame/redirect and
   worker/navigation rejection on the chosen pinned engine before enabling.
5. Close/revoke must first retire view/input/frame authority, then terminate
   the exact runtime and all descendants and destroy the ephemeral profile.
   No repeated delivery, guessed success or system-browser fallback.

The isolated owner transport is ready for integration research. The missing
accepted native engine and OS containment are still release blockers to
arbitrary HTML/JS execution. Do not advertise this lab as a working HTML
preview or show its synthetic test pixels to the user.
