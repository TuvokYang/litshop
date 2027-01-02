# Physical Windows shared Workbench acceptance (operator, fixture only)

This gate is **not** the existing GPUI visible smoke. It deliberately fails if
there is no actual WebView2-owned renderer HWND, no visible accessibility
Document with the confirmed shell and fixture labels, or the physical child
does not survive native takeovers. The application and the existing smoke
script are unchanged. A future Windows runtime/provider that exposes a
different child hierarchy or accessibility tree must be investigated rather
than accepted as a fallback.

## Build the exact candidate

Use an existing reviewed Windows x64 build environment and reviewed lockfile.
For the complete workbench/settings/reader-assistant candidate, the
[private native Angular candidate script](NATIVE_WEBVIEW_CANDIDATE_BUILD.md)
builds all three exact owners, isolates the target directory, records their
manifests and invokes the reviewed feature plus the existing PE verifier:

    node scripts/build-native-webview-candidate.mjs --build

It requires preprepared offline dependencies and an actual x64 MSVC developer
prompt. Use its printed binary directory in the operator command below. The
manual workbench-only procedure remains documented for older targeted checks.

The GUI requires the Windows SDK shader compiler `fxc.exe`; MSVC C/C++
dependency builds (e.g. ring) separately require `cl.exe`, `link.exe` and
`lib.exe`. A standalone POC or a cross-target Cargo metadata/type check is
not an actual packaged Windows GUI. Do not install tools or runtime as part of
this gate.

In the x64 developer command prompt, verify those four commands exist and
the expected repository Rust toolchain/target (`rust-toolchain.toml`,
x86_64-pc-windows-msvc) is installed. Build the **canonical shared WebView**
using the repository's existing locked frontend build and
`ui/webview/angular/package-native-owner.mjs` Angular AOT manifest workflow exactly as
documented in that prototype's README. Set `LITSHOP_APPROVED_WEBVIEW_DIST` and
`LITSHOP_APPROVED_WEBVIEW_MANIFEST` to the actual approved output/manifest,
then build the normal candidate, explicitly enabling the host:

    cargo build --locked --release --target x86_64-pc-windows-msvc -p litshop -p litshop-gui --features litshop-gui/native-webview-host

Use an already available Edge WebView2 runtime; no installation, network or
credential checks run here. Preserve the asset-closure manifest and build log
as separate versioned evidence. The gate records candidate GUI and CLI
SHA256 and operator-supplied full source commit (the latter does not prove
the binaries' provenance on its own). The actual runtime process basename
and creation identity are observed; no external runtime executable hash
configuration/prod verification requirement is introduced.

## Actual physical run

* Use a **fresh, dedicated, offline, disposable Windows OS account and
  interactive unlocked Default desktop**, with an English locale, actual
  WebView2 runtime, Python 3.11+, Pillow and native English Windows OCR.
  Do not use a personal desktop/account/library or existing application
  data. Offline isolation is an operator prerequisite, not simulated or
  claimed enforced by this script. The script resolves actual LocalAppData
  using the same Known Folder API as Core; it rejects any existing
  `litshop` entry before invoking CLI. It does not open/read/delete that
  entry. An environment override alone is insufficient. The gate creates
  only a new fixture/output directory and private profile variables; a
  disposable account may acquire ordinary Litshop local settings.
* Run from a terminal beside the fixture window. Use a new absolute output
  directory that does not exist; choose the exact paired executables from
  the same candidate directory. Do not put real library files there.
* The following is the command shape (substitute paths and full commit):

    python scripts/windows-native-webview-operator.py --exe C:\candidate\litshop-gui.exe --cli C:\candidate\litshop.exe --out C:\fixture\fresh-witness --source-commit FULL_40_HEX_COMMIT --dedicated-offline-disposable-account

* Follow the printed operator prompts, without interacting with other
  windows. Maximize/focus the real app. Open File → New literature item,
  leave it visible, then Cancel when prompted. Select the seeded Cedar
  literature and expose the Markdown attachment. Open it in the native
  reader, then use the reader tab context menu → Close. Close the root
  normally when prompted. Do not create an item, type real data, choose an
  Agent/profile, send a prompt, visit a URL, or approve any provider action.
  The gate does not inject mouse/keyboard input, start other apps, invoke UIA
  action patterns, use DevTools, or terminate any process.

The report includes exact root-launched child identity, bounds-constrained
visible UIA allowlisted names, six required physical screenshot stages and their SHA256 (plus any bounded native-reader loading retries),
same-child conceal/resume for native dialog and reader, and a normal-close
fixture row/attachment readback. UIA uses only the physically owned child
and live authorized process identities, not a global desktop search.
Native modal/page text is independently checked using actual Windows OCR
and fixture-only phrases. No arbitrary accessibility text is logged. The
physical selected attachment's exact original digest and actual file bytes
are checked before and after reading. The gate does not test actual PDFium
or MPV loading (the fixture is Markdown); nor does it test provider
availability, writes, or commercial models.

A timeout, absent UIA provider, ambiguous child, stale process, inaccessible
owned runtime, invalid attachment, blocked OCR, foreign occlusion, nonzero
exit, or missing prerequisite is **FAIL**, not skip/pass. Retain the fresh
fixture output/report/logs for diagnosis. On interrupted/failed runs close
the launched fixture normally yourself; do not kill shared runtime or
foreign processes. Clean up only the disposable account/explicit fixture
after inspecting evidence. No automatic deletion.

## Pure tests vs physical evidence

    python -B scripts/windows-native-webview-operator-test.py

These three pure checks cover exact creation-ordered ancestry, same-child
identity and closed visible UIA projection. They are platform-neutral and
cannot establish native attachment, pixels, physical interaction or Windows
runtime readiness. No Windows physical run was performed during source
implementation.
