//! Resolve the default library root without creating or moving data.
use anyhow::Result;
use std::{env, path::PathBuf};

fn existing_legacy_root(legacy: &[PathBuf]) -> Result<Option<PathBuf>> {
    use anyhow::{ensure, Context};
    for path in legacy {
        ensure!(path.is_absolute(), "Legacy library location is not absolute; specify an explicit library path");
        match std::fs::symlink_metadata(path) {
            // Any existing entry reserves the legacy location. Core validates it.
            Ok(_) => return Ok(Some(path.clone())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(e).with_context(|| format!("Cannot inspect existing library at {}", path.display())),
        }
    }
    Ok(None)
}

#[cfg(any(target_os = "windows", test))]
fn choose_windows_root(legacy: &[PathBuf], documents: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
    use anyhow::ensure;
    if let Some(path) = existing_legacy_root(legacy)? {
        return Ok(path);
    }
    let documents = documents()?;
    ensure!(documents.is_absolute(), "Windows returned a non-absolute Documents folder; specify an explicit library path");
    let current = documents.join("litshop");
    let previous = documents.join("LitWorkbench");
    Ok(existing_legacy_root(&[current.clone(), previous])?.unwrap_or(current))
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use anyhow::{ensure, Context};
    use std::{ffi::{c_void, OsString}, os::windows::ffi::OsStringExt, ptr};

    #[repr(C)]
    struct Guid { d1: u32, d2: u16, d3: u16, d4: [u8; 8] }
    const DOCUMENTS: Guid = Guid { d1: 0xFDD39AD0, d2: 0x238F, d3: 0x46AF, d4: [0xAD,0xB4,0x6C,0x85,0x48,0x03,0x69,0xC7] };
    const LOCAL_APP_DATA: Guid = Guid { d1: 0xF1B32785, d2: 0x6FBA, d3: 0x4FCF, d4: [0x9D,0x55,0x7B,0x8E,0x7F,0x15,0x70,0x91] };
    const KF_FLAG_DONT_VERIFY: u32 = 0x4000;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: *mut c_void, path: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, mode: u32) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(p: *mut c_void);
    }
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() } } }
    }
    struct ComPath(*mut u16);
    impl Drop for ComPath {
        fn drop(&mut self) { if !self.0.is_null() { unsafe { CoTaskMemFree(self.0.cast()) } } }
    }
    fn known_folder(id: &Guid, name: &str) -> Result<PathBuf> {
        let hr = unsafe { CoInitializeEx(ptr::null_mut(), 0) };
        // S_OK/S_FALSE increments the apartment refcount; changed mode already has an apartment.
        ensure!(hr >= 0 || hr as u32 == 0x80010106, "COM initialization failed (0x{:08X}); specify an explicit library path", hr as u32);
        let _com = Com(hr >= 0);
        let mut raw = ptr::null_mut();
        let hr = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, ptr::null_mut(), &mut raw) };
        // Free even on API failure, before COM uninitialization.
        let value = ComPath(raw);
        ensure!(hr >= 0 && !value.0.is_null(), "Cannot resolve Windows {name} folder (0x{:08X}); specify an explicit library path", hr as u32);
        // A successful call guarantees a NUL-terminated UTF-16 path.
        let len = (0..32768).find(|&i| unsafe { *value.0.add(i) == 0 }).context("Windows returned an invalid known-folder path")?;
        let path = PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(value.0, len) }));
        ensure!(path.is_absolute(), "Windows returned a non-absolute {name} path");
        Ok(path)
    }

    pub(super) fn root() -> Result<PathBuf> {
        let local = env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty());
        let mut legacy = Vec::new();
        if let Some(p) = local.as_ref() { legacy.push(PathBuf::from(p).join("litshop").join("library")); legacy.push(PathBuf::from(p).join("LitWorkbench").join("library")); }
        if let Some(p) = env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            for name in ["litshop", "LitWorkbench"] {
                let candidate = PathBuf::from(&p).join("AppData").join("Local").join(name).join("library");
                if !legacy.contains(&candidate) { legacy.push(candidate); }
            }
        }
        // Old GUI used USERPROFILE fallback; probe it before a shell lookup.
        if local.is_none() {
            if let Some(path) = existing_legacy_root(&legacy)? { return Ok(path); }
            let base = known_folder(&LOCAL_APP_DATA, "LocalAppData")?;
            for name in ["litshop", "LitWorkbench"] {
                let alt = base.join(name).join("library");
                if !legacy.contains(&alt) { legacy.push(alt); }
            }
        }
        choose_windows_root(&legacy, || known_folder(&DOCUMENTS, "Documents"))
    }

    #[cfg(test)]
    #[test]
    fn platform_resolves_actual_documents_known_folder() {
        let path = known_folder(&DOCUMENTS, "Documents").unwrap();
        assert!(path.is_absolute());
    }
}

/// Resolve the platform default. Callers first honor explicit and environment paths.
pub fn default_library_root() -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    { windows::root() }
    #[cfg(not(target_os = "windows"))]
    {
        let base = if let Some(base) = env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            PathBuf::from(base)
        } else if let Some(home) = env::var_os("HOME") {
            PathBuf::from(home).join(".local/share")
        } else {
            return Ok(PathBuf::from("lit-library"));
        };
        let current = base.join("litshop/library");
        let previous = base.join("litworkbench/library");
        if !base.is_absolute() { return Ok(current); }
        Ok(existing_legacy_root(&[current.clone(), previous])?.unwrap_or(current))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_library_uses_redirected_documents_without_creating_it() {
        let td = tempfile::tempdir().unwrap();
        let legacy = td.path().join("old/library");
        let docs = td.path().join("Redirected Documents");
        let p = choose_windows_root(&[legacy.clone()], || Ok(docs.clone())).unwrap();
        assert_eq!(p, docs.join("litshop"));
        assert!(!p.exists() && !legacy.exists());
    }
    #[test]
    fn old_documents_library_is_preserved_without_moving() {
        let td = tempfile::tempdir().unwrap();
        let previous = td.path().join("LitWorkbench");
        std::fs::create_dir_all(&previous).unwrap();
        assert_eq!(choose_windows_root(&[], || Ok(td.path().to_owned())).unwrap(), previous);
        assert!(!td.path().join("litshop").exists());
        std::fs::create_dir_all(td.path().join("litshop")).unwrap();
        assert_eq!(choose_windows_root(&[], || Ok(td.path().to_owned())).unwrap(), td.path().join("litshop"));
    }
    #[test]
    fn existing_legacy_wins_without_resolving_documents() {
        let td = tempfile::tempdir().unwrap();
        let legacy = td.path().join("old/library");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("sentinel"), b"unchanged").unwrap();
        let docs = td.path().join("Documents/litshop");
        std::fs::create_dir_all(&docs).unwrap();
        let p = choose_windows_root(&[legacy.clone()], || panic!("must not resolve Documents")).unwrap();
        assert_eq!(p, legacy);
        assert_eq!(std::fs::read(p.join("sentinel")).unwrap(), b"unchanged");
    }
    #[test]
    fn invalid_legacy_entry_is_reserved_and_failure_not_silent() {
        let td = tempfile::tempdir().unwrap();
        let old = td.path().join("library");
        std::fs::write(&old, b"not a library").unwrap();
        assert_eq!(choose_windows_root(&[old.clone()], || panic!()).unwrap(), old);
        assert!(choose_windows_root(&[], || anyhow::bail!("Known folder failure")).is_err());
        assert!(choose_windows_root(&[PathBuf::from("relative")], || panic!()).is_err());
        assert!(choose_windows_root(&[], || Ok(PathBuf::from("relative"))).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn dangling_legacy_symlink_does_not_create_a_second_library() {
        let td = tempfile::tempdir().unwrap();
        let old = td.path().join("library");
        std::os::unix::fs::symlink(td.path().join("missing"), &old).unwrap();
        assert_eq!(choose_windows_root(&[old.clone()], || panic!()).unwrap(), old);
        assert!(!old.exists());
    }
}
