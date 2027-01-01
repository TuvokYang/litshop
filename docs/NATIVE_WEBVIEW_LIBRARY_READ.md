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
