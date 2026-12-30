# Every Windows delivery must run

The v96 Windows runtime failure is a failed product acceptance, not a
compilation result. v97 fixes the known GPUI packaging defect, but the
exact v97 candidate has **not** successfully run on native Windows.
Neither a Linux build, successful PE link, manifest check, nor a Wine
run is a native Windows acceptance.

The following rule applies to every Windows executable package, including
development builds and hotfixes:

1. Build or materialize the exact GUI and CLI intended for the package.
   Capture their SHA-256 before testing. Check the actual PE optional
   header: GUI subsystem 2 (Windows GUI), CLI subsystem 3 (Windows CUI).
   The GUI must also embed the Common Controls v6 manifest. A GUI
   built as a console executable is a failed build, not a release.
2. On an authorized, genuinely native Windows desktop, open a new isolated
   synthetic library. Validate a visible, responsive main window. Use
   actual UI input to search, create a literature item, save it, close the
   application and reopen it. Confirm persisted content and search after
   reopening. Record the Windows version, exact executable hashes,
   per-stage screenshots/observations, and diagnostic logs. A missing
   interactive desktop or failed operation blocks delivery.
3. On the same Windows runner, run `scripts/package-windows-verified.py`
   against the exact two executables and full-operation evidence receipt.
   It fails closed for missing, incomplete, mismatched or failed evidence;
   it also verifies both PE subsystems and the actual embedded Win32
   manifest. It requires both executables in the same default Cargo profile,
   whitelists and verifies every pinned PDFium/MPV runtime DLL, companion JAR,
   original upstream notice and generated provenance/reference file, and matches
   those hashes to the runtime profile recorded before and after the native UI
   test. It verifies the complete ZIP member set, CRCs and every packaged SHA-256,
   not just the executables. A receipt predating runtime binding is insufficient.
   The generated ZIP is a **local verified candidate**, not a distribution approval.
4. Keep the real Windows receipt with the package, and never package a
   different executable from a previous run. This is a baseline usability
   gate, not proof of all V1 capabilities, comparative performance, or native
   PDF rendering and media playback. Those need independent functional tests.
5. Preserve the complete original third-party notices and their upstream release
   references. **Redistribution remains on hold** until separate license and
   corresponding-source review is complete. The packager has no override for
   that review; CI checks local ZIP creation but uploads only native smoke and
   runtime verification evidence, never the runtime-bearing binary ZIP.

No genuine native Windows host is currently connected. The cloud computer is
Linux, with 19 GB available disk and no KVM/GPU device; no authorized CI
repository is configured. The test workflow and packager are prepared and
can be run on a Windows desktop runner once one is available. Do not
silently promote the retained v97 cross-built package.

## Evidence and trust

The packager validates the structured receipt, evidence artifact paths and
content hashes. A synthetic receipt used in tests is not real test evidence;
the workflow must obtain the successful receipt by actually executing the
native UI test on an authorized Windows runner. A mutable local JSON file
is not a remote attestation. An external runner must be authorized by the
owner, with no user library data or secrets disclosed.

Unit tests of the gate explicitly exercise failure paths. They do not test
Windows runtime behavior. The UI harness runs only on true Windows and is
allowed to fail when a compatible interactive display is unavailable.

### Native dedicated runner command

The visual harness requires Python 3.12, Pillow 11.3.0, the Windows English
OCR capability (Windows.Media.Ocr, local only), Windows PowerShell, and at
least a 1280×720 effective client area on an unlocked dedicated desktop.
It sends real keyboard/mouse events only to the isolated foreground
application, so do not run it on a desktop someone is actively using.

```powershell
python -m pip install Pillow==11.3.0
python scripts/verify-windows-manifest.py target/release/litshop-gui.exe --cli target/release/litshop.exe
python scripts/windows-visible-ui-smoke.py --exe target/release/litshop-gui.exe --cli target/release/litshop.exe --out windows-ui-evidence --dedicated-desktop
python scripts/package-windows-verified.py --exe target/release/litshop-gui.exe --cli target/release/litshop.exe --evidence windows-ui-evidence/ui-smoke.json --out verified-windows-local-release.zip
```

The native UI harness and its PowerShell OCR helper are not yet proven on
a real Windows session; failures at any stage block package creation.
Use a dedicated runner with an interactive desktop; a hosted Windows CI
machine lacking that capability does not pass.

## Windowed launch and local startup diagnostics

Double-click **litshop-gui.exe** directly in Explorer. Do not use a console
script as the normal GUI entry point. Both debug and release Windows
builds set the GUI subsystem; the separate CLI remains console based.
The ACP stdio transport and background Node/citeproc/diagnostic child
processes likewise request CREATE_NO_WINDOW. This does not hide an
interactive terminal that the user intentionally opens or one explicitly
created by an independently trusted external program.

On failed GPUI/platform or initial library-window startup, the error
dialog remains visible and a best-effort local startup diagnostic is
written to `%LOCALAPPDATA%/litshop/logs/startup-*.log`. These small
logs contain only allowlisted phase labels and numerical OS/HRESULT
codes, never full exception text, arguments, paths, environment values
or document content. Failure to write a diagnostic must not suppress
the startup error dialog.

When the user explicitly chooses manual native testing instead of a
dedicated Windows runner, a cross-built candidate may be designated
**MANUAL TEST**, not a verified release. Its exact PE subsystem check
does not prove that every Windows startup dependency works on the
user's system or that a child process cannot independently create a
terminal window. Verify on the target Windows desktop.
