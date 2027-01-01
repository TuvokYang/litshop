# Fortls diagnostic capability probe
This is a deliberately opt-in, local diagnostic observation fixture, not a production language-server launcher. It uses an already installed, explicitly owner-selected canonical **fortls executable** and its reviewed SHA-256. No discovery, installs, network requests, external compiler, shell, real project, or persistent configuration. The existing interpreter/dependencies are not authenticated by the launcher hash; the fresh fixture workspace and stripped environment are **not** OS confinement. Only run a trusted installed server with ordinary local permissions.

On a POSIX host with Python 3.11+:

```sh
python3 crates/litshop-lsp/tests/fixtures/fortls_diagnostic_probe.py \
  --server /absolute/reviewed/fortls --sha256 <reviewed-lowercase-sha256>
cargo test --locked --offline -p litshop-lsp --test diagnostic_revision_fence
```

The fixture uses actual framed stdin/stdout. It requests UTF-16, advertises version support, reads the actual initialize response, opens a synthetic Fortran file with a duplicate declaration, changes the duplicate to a same-width distinct declaration in an unsaved buffer, and saves that exact new text. The disk hashes distinguish the dirty and saved stages. It sends didSave only if actually advertised and includes the text only when negotiated. Pull is requested only if the server advertises a diagnostic provider. Each stage observes a bounded interval (default two seconds); a silent stage is not a claim that no diagnostics exist, nor proof of server completion. It reports only diagnostic counts, actual wire versions, exact pull request IDs and negotiated capabilities, no raw server text or source paths. A clean shutdown and actual exit are required to complete the probe.

## Interpretation and UI contract

* A push with the actual exact current document version can be mapped by the existing LSP client after range and session checks. Stale versions cannot, even if their coordinates still fit the current buffer.
* Missing/null version is a legal LSP push but does not identify a buffer version. Treat diagnostics as **unavailable for this editor revision**, not “0 errors”; do not insert the host version, infer from receive order, timestamps or the most recent save. This applies to an empty unversioned array as well.
* Negotiated document pull can bind its result to the client-owned request ID and exact still-current document stamp. The client already rejects cancelled/stale results. No pull support is inferred if the server omits the capability.
* Saving does not add a version to didSave; there is no response ID to correlate with a push. Even when the current disk bytes are known, an unversioned delayed push is not authoritative last-save analysis. Future last-saved-only diagnostics would require separately isolated immutable snapshot analysis with actual source and server receipt proof (and an explicitly saved-snapshot label), not a fallback that paints dirty live text.

Official protocol: https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/
Fortls upstream implementation and CLI: https://github.com/fortran-lang/fortls and https://fortls.fortran-lang.org/

The Rust regression is a controlled protocol negative, not an external fortls run. It deliberately keeps delayed diagnostic coordinates valid in the changed snapshot, asserts unversioned/old pushes are rejected, exact empty current version works, and reopen cannot accept old version. Report an actual installed-server run separately; do not treat the script's source or silence as successful fortls diagnostics.
