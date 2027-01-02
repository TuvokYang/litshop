# Private native Angular test candidate

This opt-in build prepares the same checkout's **workbench, settings and
reader-assistant** Angular AOT owners. It does not change the ordinary
GPUI/default Cargo build, release packaging or GitHub workflow.

## Prepare the three owner assets

Use the repository's supported Node version and already installed, reviewed
Angular lockfile dependencies. If missing, prepare them separately in the
authorized environment with `npm --prefix ui/webview/angular ci --ignore-scripts`.
The candidate script does not run npm installation, download dependencies, start
an HTTP server or expose any private owner.

From the repository checkout on Linux, Windows or macOS:

```text
node scripts/build-native-webview-candidate.mjs --prepare-only
```

A fresh ignored `target/native-webview-candidate-*` directory contains each
owner's isolated production AOT output, verified UTF-8 asset manifest,
individual build/manifest logs and `approved-owner-inputs.json`. The latter
records the six canonical inputs and SHA-256 of each manifest and lockfile.
The script uses the existing exact module-closure packer, not arbitrary
WebView assets or a preview entry. This mode **does not invoke Cargo**.

## Build an actual Windows x64 test candidate

From an existing reviewed x64 Native Tools prompt on Windows, with stable
MSVC Rust and the installed SDK (`cl.exe`, `link.exe`, `lib.exe`, `fxc.exe`),
prepare the locked Cargo dependency cache and pinned PDFium/libmpv archives
in advance. Set `LIT_NATIVE_RUNTIME_CACHE` to the canonical absolute cache
directory if not already in the normal
`target/x86_64-pc-windows-msvc/.litshop-native-cache` or
`target/.litshop-native-cache`. See [Windows build](WINDOWS_BUILD.md) for the
exact pinned archive names and checksums. The script refuses developer skip
and local DLL overrides and uses both Cargo and native-runtime offline modes.
It does not install the SDK, WebView2 or any other software.

```text
node scripts/build-native-webview-candidate.mjs --build
```

The default is an isolated release-profile **test candidate**; pass
`--build --debug` for debug. The actual Cargo command includes
`--locked --offline --target x86_64-pc-windows-msvc`,
`-p litshop -p litshop-gui --features litshop-gui/native-webview-host`
and a separate explicit target directory under the fresh candidate.
All three manifests are supplied directly to that child Cargo process.
There is no silent fallback to the normal build.

For a dedicated, offline physical artifact acceptance run only:

```text
node scripts/build-native-webview-candidate.mjs --build --debug --artifact-test
```

This is the only command that additionally passes the exact
`litshop-gui/native-artifact-owner-test` feature. The candidate must use the
debug profile; release and prepare-only reject the flag. A normal debug or
release build does not gain that capability by implication. The debug test
feature is not a physical acceptance result: run the reviewed operator fixture
to verify the actual owner lane before using it beyond the fixture.

The candidate script prints the directory containing both executables and
their pinned adjacent native runtimes after the existing PE verifier succeeds.
`candidate-build.json` records the verified executable hashes and the exact
asset manifest receipts. The logs are kept alongside those receipts. A failed
build leaves evidence but does not print or mark a successful candidate.
It does not run the executables or change the normal installer.

Packing an owner is not proof of native Windows UI behavior or of a feature that
is intentionally still disabled by the host (such as the pending artifact lane
physical acceptance). For the real WebView2 HWND, input, lifetime and fixture
tests, follow [the physical Windows operator gate](WINDOWS_NATIVE_WEBVIEW_OPERATOR_GATE.md).
Never run that gate on a personal library or production account.

The lightweight argument, path, dependency and command-plan checks can be run
without AOT or Cargo:

```text
node --test scripts/tests/test_native_webview_candidate.mjs
```
