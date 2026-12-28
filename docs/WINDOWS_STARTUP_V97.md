# Windows startup regression — v96

The user observed `Failed to launch: Error creating DirectWriteTextSystem`
on the exact v96 Windows x64 development package. This is a failed native
Windows startup acceptance, not a passed release.

Verified released PE SHA-256:
`54da2e8ad902e54fb71a342dacddf88fe80d7a6241437bc7cc26e2f23d8780b0`.
Its PE import table imports `D3DCompileFromFile` from
`d3dcompiler_47.dll`, contains both HLSL filenames and Linux absolute
Cargo source paths. The pinned upstream gpui 0.2.2 crate checksum is
`979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707`.
The Windows debug branch resolves the build-host CARGO_MANIFEST_DIR and
calls canonicalize on the resulting HLSL path before calling
D3DCompileFromFile. DirectWrite GPUState initialization loads the emoji
shader through that branch. A normal Windows system cannot resolve a
Linux build host source directory. Error context was collapsed in the popup.

The verified source defect is removed in the vendored GPUI patch:
all shader stages use embedded source with their shared include resolved
in memory, D3DCompile, and explicit error-stage/HRESULT propagation.
No OS DLL changes, registry edits, user library migration, or font
installation are required for this defect. A separate failure may exist
on a particular host; the new diagnostics preserve the cause.
See crates/litshop-gui/vendor/gpui/litshop-PATCH.md.

## Native runtime release gate

The Windows workflows now run both native MSVC release and debug GUI
executables, not just Rust unit tests or PE inspection. The smoke script
uses an isolated empty library and config, checks a real visible,
responsive GPUI main window with the exact expected title and a valid
SQLite index for five seconds; rejects any startup dialog or early exit;
and records PE SHA, Windows version, observed windows and stdout/stderr.
A Linux invocation fails closed. Hosted Windows may itself lack an
interactive desktop, in which case acceptance fails rather than becoming
a synthetic pass. This is not a pixel fidelity or feature parity test.

Run on a native Windows interactive desktop:
```powershell
python scripts/windows-startup-smoke.py --exe target/release/litshop-gui.exe --out windows-startup-evidence
```

Windows runtime acceptance remains OPEN until the corresponding actual
runtime evidence exists. Do not distribute a Linux-cross-built binary
as a verified Windows release.
