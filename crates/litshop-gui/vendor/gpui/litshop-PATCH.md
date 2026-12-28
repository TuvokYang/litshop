# litshop Windows startup portability patch
Upstream: gpui 0.2.2 (crates.io archive SHA-256
979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707;
verified against v96 Cargo.lock). Original Apache license retained.

The Windows dev build of GPUI 0.2.2 attempts to compile HLSL at runtime
using D3DCompileFromFile and the build-time CARGO_MANIFEST_DIR. On an
ordinary Windows computer the Linux build path cannot be canonicalized;
the first emoji vertex shader is loaded during DirectWriteTextSystem
initialization, so GPUI reports only "Error creating DirectWriteTextSystem".

This patch embeds both original HLSL sources and the single shared local
alpha_correction.hlsl include, checks the include layout, and invokes
D3DCompile on the combined memory buffer for all debug shaders. No
external files, path, include resolution, or new DLL requirement (both
APIs come from d3dcompiler_47.dll). Release shader generation remains
unchanged. The GPUI error popup and stderr now expose the full anyhow
chain; DirectWrite startup stages report names and numeric HRESULT.
Invalid default locale lookup falls back to en-US, and successful lookup
excludes its trailing UTF-16 terminator. No fallback bypasses GPU/DirectWrite
initialization errors.

Regression test: portable_debug_shaders_compile_from_memory (GPUI Windows
debug test, invokes D3DCompile for 8 modules x 2 profiles through the same
runtime path). Must run on a Windows runner; Linux filesystem and PE
inspection alone are not real Windows launch validation.
