// GPUI 0.2.2's own manifest build is gated by its *host* OS, and its
// resource is attached to a library rather than this final executable.
// Windows loads TaskDialogIndirect before main(), so embed an RT_MANIFEST
// at resource ID 1 directly into litshop-gui.exe on every Windows target.
use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/design/windows-app.manifest");
    println!("cargo:rerun-if-changed=src/design/windows-app.rc");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let source = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("src/design");
    let manifest = source.join("windows-app.manifest");
    match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => {
            // Link.exe's manifest tool merges the app manifest into the
            // executable activation context, retaining the CRT dependency.
            println!("cargo:rustc-link-arg-bin=litshop-gui=/MANIFEST:EMBED,ID=1");
            println!("cargo:rustc-link-arg-bin=litshop-gui=/MANIFESTINPUT:{}", manifest.display());
        }
        Ok("gnu") => {
            println!("cargo:rerun-if-env-changed=LIT_WINDOWS_WINDRES");
            println!("cargo:rerun-if-env-changed=LIT_WINDOWS_WINDRES_CPP");
            let target = env::var("TARGET").unwrap();
            let prefix = match target.as_str() {
                "x86_64-pc-windows-gnu" => "x86_64-w64-mingw32",
                "i686-pc-windows-gnu" => "i686-w64-mingw32",
                _ => panic!("unsupported Windows GNU target for manifest: {target}"),
            };
            let windres = env::var_os("LIT_WINDOWS_WINDRES")
                .unwrap_or_else(|| format!("{prefix}-windres").into());
            let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("litshop-gui-manifest.o");
            let cc_key = format!("CC_{}", target.replace('-', "_"));
            println!("cargo:rerun-if-env-changed={cc_key}");
            let mut compiler = Command::new(&windres);
            // Extracted MinGW installations may provide only gcc-posix,
            // not the alternatives symlink windres normally discovers.
            if let Some(cpp) = env::var_os("LIT_WINDOWS_WINDRES_CPP").or_else(|| env::var_os(&cc_key)) {
                compiler.arg("--preprocessor").arg(cpp)
                    .args(["--preprocessor-arg=-E", "--preprocessor-arg=-xc-header", "--preprocessor-arg=-DRC_INVOKED"]);
            }
            let status = compiler.current_dir(&source)
                .args(["--input-format=rc", "--output-format=coff", "-i", "windows-app.rc", "-o"])
                .arg(&output)
                .status()
                .unwrap_or_else(|e| panic!("failed to run {:?}: {e}; install MinGW binutils or set LIT_WINDOWS_WINDRES", windres));
            assert!(status.success(), "failed to compile required Windows manifest");
            println!("cargo:rustc-link-arg-bin=litshop-gui={}", output.display());
        }
        other => panic!("unsupported Windows environment for mandatory manifest: {other:?}"),
    }
}
