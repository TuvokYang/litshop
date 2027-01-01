# In-process native WebView library read access

The exact independent library checkpoint
`9b21d872c0d4f1bd434624a753cca2fa46cad05d` (tree
`dd14f3ada461bae19744cb275657b035e5f67c2c`, parent Alpha.85 dev
`7bd5d4801b89c3f54d767fb881784b3ad2b7ccb6`) reuses the original
`ReadScope` domain dispatcher in-process. No Node, HTTP or CLI subprocess,
arbitrary path selection, raw manifest or writer/provider permission is
added. The native host constructs one immutable reviewed root scope and
keeps its serial adapter instance on the background owner.

Library routes are exactly `library`, `library/results`,
`library/results/page` and `library/select`; the same original read-only
JSON DTO is returned. The index/selection must retain exact issued ID,
title and decimal revision; result paging consumes a one-use browser alias
for the actual host-retained sealed candidate cursor. Changing scope even
at the same physical path, a stale stored result, cancelled admission and
metadata-writer scope cannot acquire this reader. The adapter does not
publish authoring metadata, raw attachments, file paths, note bodies,
transcripts or execution controls. Root-checked library and research reads
share one closed internal typed operation allowlist, never generic browser
RPC `Method`. External transport/visibility admission belongs to the
actual window owner; the native read port is not OS confinement.

## Actual Linux tests

Root's coordinated locked/offline build of the exact library checkpoint
completed in 2m57s; the five real Core fixtures passed **5/5**, exit 0,
1.82s (no failures or skips among those selected):

```sh
cargo test --locked --offline -j1 -p litshop-rpc --lib \
  native_webview_library::tests:: -- --nocapture
```

- Actual indexed library and attachment/note counts, exact visible author
  metadata, selected revision, unknown/forged route/body refusal, stale
  revision after a concurrent authorized writer update, explicit clear,
  same-root new scope rejection, no private source content.
- Revoked current guard and actual separate metadata-writer scope denied.
- Sparse real type-labelled but unsealed result candidates, the actual
  one-use host cursor and refusal to treat a label as a result.
- Real staged/published sealed library result verified by the full existing
  domain seal, bounded scalar projection, unchanged original manifest.
- Actual same-path storage-root physical replacement refused by the existing
  RootBinding; no silent alternate root or fallback.

A subsequent normal combined initial research + library source test
(`0cb5df342c1459d59ffeb7892a9f300fac919333`) built in 37.26s, passed
6 selected tests (both adapters), one explicitly ignored external fixture.
That is not the final research route review.

The independent test source and receipts are not a physical native WebView
window, Windows/macOS test, final unified route dispatcher acceptance or
production mutation/ACP launch capability. Full original WebView UI
embedding and supported host authority are separate, actual integration
gates. No dev/main or browser presentation changes were made by this branch.

## Unified serial read-owner adapter

A separate integration feature normally merges the library checkpoint and
reviewed native research read adapter. `NativeWebviewReadDispatcher` owns
one ordinary exact `ReadScope` by move, the issued library selection and
the retained research view. The native owner may construct it on its
single background worker (the dispatcher does not launch any thread,
process, service or UI itself). A reviewed, existing research base and
optional reviewed progress archive base are supplied only during trusted
local `ReadScope` construction, never read from a UI request.

`dispatch(current, NativeWebviewMethod::{Get,Post}, route, raw_body)`
accepts only exact canonical route names, not arbitrary URL/path or RPC
method. GET requires no body. POST takes original raw bytes up to 2 KiB
and validates a flat object of exact JSON strings or canonical JS-safe
decimal unsigned integers, strict UTF-8, no duplicates after key
unescaping, no nesting/trailing values. Do not parse then reserialize an
untrusted request first. The per-view adapters validate exact field names
and revisions. The combined response is limited to 1 MiB and returns only
the existing canonical presentation DTO. Stable error categories do not
forward internal domain errors or paths.

Capabilities combine the actual ordinary read scope with the actual
implemented native projections. No unsupported chat, writable metadata,
live Agent or asset-version route is advertised. Clear takes the original
`{view:"library"|"research"}` selection and clears only that view. No
stored literature or research task is deleted. All other route aliases and
operations fail closed. A stale job rejected before admission leaves
existing state unchanged; actual observed revocation during an admitted
job is latched, drops the entire owned read scope and all cursors, and
returns a retired result. A later host must construct a separately
reviewed current scope and repeat list/selection; no stale view or implicit
root rebind. The native host still checks its actual visibility fence
before releasing any response.

New test source: duplicate/escaped-duplicate keys, invalid UTF-8/method/
route/scalar denial; actual same-source library and research dispatch,
genuine project/events, exact empty signal projection and per-view clear
with unchanged original writer/scheduler; pre-admission denial and
mid-admission revocation with new exact scope required. The new unified
module itself has not yet been compiled or executed, and does not establish
physical native window rendering or any production mutation authority.
