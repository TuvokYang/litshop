// GPUI 0.2.2's own manifest build is gated by its *host* OS, and its
// resource is attached to a library rather than this final executable.
// Windows loads TaskDialogIndirect before main(), so embed an RT_MANIFEST
// at resource ID 1 directly into litshop-gui.exe on every Windows target.
use std::{env, fs, path::PathBuf, process::Command};

#[path = "build_support/windows_resources.rs"]
mod windows_resources;

fn main() {
    println!("cargo:rerun-if-changed=src/design/windows-app.manifest");
    println!("cargo:rerun-if-changed=src/design/windows-app.ico");
    println!("cargo:rerun-if-changed=build_support/windows_resources.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let source = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("src/design");
    let manifest = source.join("windows-app.manifest");
    let abi = env::var("CARGO_CFG_TARGET_ENV").unwrap();
    let res = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("litshop.res");
    fs::write(&res, windows_resources::build(&env::var("CARGO_PKG_VERSION").unwrap(), abi == "gnu"))
        .expect("write litshop executable resources");
    match abi.as_str() {
        "msvc" => {
            // Link.exe's manifest tool merges the app manifest into the
            // executable activation context, retaining the CRT dependency.
            println!("cargo:rustc-link-arg-bin=litshop-gui={}", res.display());
            println!("cargo:rustc-link-arg-bin=litshop-gui=/MANIFEST:EMBED,ID=1");
            println!("cargo:rustc-link-arg-bin=litshop-gui=/MANIFESTINPUT:{}", manifest.display());
        }
        "gnu" => {
            println!("cargo:rerun-if-env-changed=LIT_WINDOWS_WINDRES");
            let target = env::var("TARGET").unwrap();
            let prefix = match target.as_str() {
                "x86_64-pc-windows-gnu" => "x86_64-w64-mingw32",
                "i686-pc-windows-gnu" => "i686-w64-mingw32",
                _ => panic!("unsupported Windows GNU target for manifest: {target}"),
            };
            let windres = env::var_os("LIT_WINDOWS_WINDRES")
                .unwrap_or_else(|| format!("{prefix}-windres").into());
            let output = res.with_extension("o");
            let status = Command::new(&windres)
                .args(["--input-format=res", "--output-format=coff", "-i"]).arg(&res)
                .arg("-o").arg(&output)
                .status()
                .unwrap_or_else(|e| panic!("failed to run {:?}: {e}; install MinGW binutils or set LIT_WINDOWS_WINDRES", windres));
            assert!(status.success(), "failed to compile required Windows manifest");
            println!("cargo:rustc-link-arg-bin=litshop-gui={}", output.display());
        }
        other => panic!("unsupported Windows environment for mandatory manifest: {other:?}"),
    }
}
