# Windows visible user-interface acceptance

This test executes the delivered GUI PE with native user input and native screen
capture, not a headless Rust test or cross-compile. It records evidence for the
exact GUI and companion CLI SHA-256, plus the closed pinned runtime profile
verified before and after the UI steps. It must run in a **dedicated unlocked
interactive Windows desktop** (not Session 0, a locked RDP session, Wine, or a
headless runner). The desktop must have at least a 1280×720 effective client
area, the Windows English OCR recognition capability (Windows.Media.Ocr),
Windows PowerShell, and Python 3.12 + Pillow 11.3.0. Install the OCR language
capability through Windows Settings if needed; the script does not modify
system language settings or install optional Windows features.

On the same runner immediately after building the exact release:

    python -m pip install Pillow==11.3.0
    python scripts/windows-visible-ui-smoke.py --exe target/release/litshop-gui.exe --cli target/release/litshop.exe --out windows-ui-evidence --dedicated-desktop
    python scripts/package-windows-verified.py --exe target/release/litshop-gui.exe --cli target/release/litshop.exe --evidence windows-ui-evidence/ui-smoke.json --out verified-windows-local-release.zip

A fresh disposable library under the evidence directory is seeded with two
unrelated synthetic titles by the CLI. The acceptance sequence:
1. Real GPUI window, responsive Win32 message loop, OCR sees both fixture rows.
2. Use the application's Edit → Advanced search, type the query, click the
   real Search control. The table must show the target and omit the distractor.
3. Clear search, File → New literature item, type a third title in the form.
   It must remain absent from the table until saved.
4. Click Create; all three rows must be visible. Close normally and use the
   companion CLI to independently read the persisted library.
5. Reopen the exact same GUI executable and fixture; see all three rows.
6. Search for the new item, prove the other rows are filtered, close normally.

The OCR predicates only accept title rows below the recognized central table
header, not query input or the inspector. Screenshots are clipped to the test
window's client and only captured when it owns the foreground and screen
corners. The fixture path and configuration directories are isolated, and
inherited LIT_* settings are discarded. A dedicated runner is mandatory
because the test uses native mouse and keyboard input. No screenshots from a
user's actual library are collected.

The JSON receipt, OCR JSON, screenshot hashes and process logs are bounded,
persisted in the evidence folder and checked by the package gate. Any absent
desktop, unrecognized control, startup error/modal, OCR failure, unexpected
result, forced process termination, wrong binary hash, or failed normal close
blocks the release. Windows desktop automation has not been run from Linux;
the pure predicate tests are not a substitute for native evidence.

The CI workflow builds both release and debug, exercises the exact binaries,
and verifies a local portable archive with pinned PDFium/MPV runtime members,
companion files, notices and per-member hashes. It uploads only evidence, not
the runtime-bearing ZIP, because redistribution/corresponding-source review is
still required. This basic UI smoke does not verify native PDF/media loading. A hosted windows-latest runner without
an interactive desktop or native OCR fails closed; use a dedicated interactive
Windows runner to satisfy the gate. This is a basic-operations gate, not
complete Zotero parity, performance, PDF, sync, or plugin acceptance.
