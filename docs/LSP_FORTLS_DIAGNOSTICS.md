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

## Same native-owner reservation and worker acceptance

The Linux-only ignored Rust case `actual_installed_fortls_reserved_owner_exchange`
now exercises the same move-only launch review, exact document reservation,
actual strict-frame driver, `LspService`, `EditorWorker` and real retirement
watch as the controlled process tests. It takes only an explicitly reviewed
canonical executable named `fortls` and lowercase SHA-256, rechecks the bounded
launcher contents/identity immediately before spawning, and uses the reviewed
Fortls template's sole `--disable_autoupdate` argument. No discovery, fallback
server, inherited credentials or real project. No installation, download,
shell launcher or production service is enabled. A launcher digest cannot
authenticate its interpreter or package dependencies; a trusted installed
server and an isolated host with appropriate independent process/network
controls remain prerequisites. The stripped environment is not confinement.

After independently verifying a trusted installed launcher, run explicitly:

```sh
LITSHOP_TEST_FORTLS=/absolute/canonical/fortls \
LITSHOP_TEST_FORTLS_SHA256=<reviewed-lowercase-sha256> \
cargo test --locked --offline -j1 -p litshop-lsp --test owned_stdio_driver \
  actual_installed_fortls_reserved_owner_exchange -- --ignored --exact --nocapture
```

The selected case fails if either selection value is absent or verification
fails. It requires an actual initialize response, correct Fortran owner/epoch
and didOpen admission, records current diagnostic frames only through the
native port, and sends didChange/pull only where negotiated. Silence or an
unversioned push is explicitly not zero diagnostics. The dirty buffer never
overwrites the synthetic source. Successful shutdown requires the actual
shutdown response, clean exit/reap, strict-reader join and exact retirement
watch before admitting any later editor review. Deadlines, overflow,
unexpected packets or forced shutdown do not count as clean acceptance.
Observed current diagnostic frames are reported as such, not attributed to a
specific pull response based on receive order. This test is not a production
sandbox, process-tree or physical GPUI acceptance.

The complete controlled/ordinary suite, including the nonexecuting launcher
witness negative, continues to run without an installed language server:

```sh
cargo test --locked --offline -j1 -p litshop-lsp -- \
  --include-ignored --test-threads=1 --skip actual_installed_fortls_reserved_owner_exchange
```

**Current installed-server status:** the existing isolated fortls probe venv
contains Python and pip only; no fortls executable or package metadata was
present, and no identifiable verified cached fortls wheel/sdist or matching
installed server was available in the inspected local toolchain/cache locations.
No server was installed or invoked. The explicit installed-server case remains
unexecuted; the existing Python helper above remains a separate observation
probe and is not substituted for this Rust worker acceptance.

**Verified controlled acceptance:** on exact source tree
`8642b8b192362be0d286f4ccce8d1182aa302899` (feature checkpoint
`9a8293974d67c275ed3f0ce7781e9f556c574177`), the locked/offline single-job
suite above exited 0: **32/32** (17 crate unit, 2 diagnostic revision, 5
owned-driver including the new nonexecuting witness negative, 3 protocol,
5 reviewed service). The one installed-fortls case was explicitly excluded
and is not counted. Dedicated LSP-only warm target; build 2.11 s, available
disk 2,981,347,328 → 2,981,208,064 bytes, no resource-guard stop. Canonical
path, wrong digest, symlink alias and same-size launcher substitution are
checked without executing the synthetic file. The separately named
installed-fortls case, invoked with both selection variables explicitly
unset, returned exit 101 and "No reviewed installed fortls executable
specified" before any process start; that is expected denial, not a real
language-server failure or successful acceptance. Core/GPUI were not
compiled by these tests; the installed-server, physical Windows/macOS and
production launch/confinement gates remain open.
