//! Resolve the default library root without creating or moving data.
use anyhow::Result;
use std::{env, path::PathBuf};

pub const MAX_LIBRARY_LOCATIONS: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LibraryLocationProfile {
    pub label: String,
    pub root: PathBuf,
}

#[derive(Default, Debug)]
pub struct LibraryLocationConfig {
    pub profiles: Vec<LibraryLocationProfile>,
    pub preferred: Option<PathBuf>,
}

/// Per-user shared GUI/CLI location file. On Windows resolve the actual
/// LocalAppData known folder independent of launch environment. Resolution errors
/// are propagated so a configured library cannot silently fall back to Documents.
pub fn library_location_config_path() -> Result<Option<PathBuf>> {
    #[cfg(target_os = "windows")]
    {
        // A process-local environment override (e.g. an IDE, terminal or
        // helper launcher) must not choose a different persistent pointer.
        // The Windows user's actual known folder is the canonical authority.
        let base = windows::local_app_data()?;
        require_accessible_profile_directory(&base)?;
        Ok(Some(base.join("litshop/profiles.json")))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|p| PathBuf::from(p).join(".config"))
            })
            .map(|p| p.join("litshop/profiles.json")))
    }
}

/// KF_FLAG_DONT_VERIFY may return the last registered location even when
/// a redirected profile volume is offline. Distinguish an accessible
/// known-folder base with no litshop config (valid first run) from an
/// inaccessible profile base (error, never silently select Documents).
#[cfg(any(windows, test))]
fn require_accessible_profile_directory(base: &std::path::Path) -> Result<()> {
    use anyhow::{Context, ensure};
    ensure!(
        base.is_absolute(),
        "LocalAppData configuration path is not absolute"
    );
    let metadata = std::fs::metadata(base)
        .with_context(|| format!("Windows LocalAppData is unavailable: {}", base.display()))?;
    ensure!(
        metadata.is_dir(),
        "Windows LocalAppData is not a directory: {}",
        base.display()
    );
    // Opening the directory verifies access without scanning its content,
    // creating directories or modifying a newly initialized user profile.
    let _directory = std::fs::read_dir(base)
        .with_context(|| format!("Cannot access Windows LocalAppData: {}", base.display()))?;
    Ok(())
}

/// Read the shared startup preference. A prior version wrote under
/// LOCALAPPDATA supplied by the launch environment. Read that old file only
/// if the canonical known-folder file does not exist; a new explicit save
/// always writes the canonical file. An invalid canonical file is an error,
/// not an invitation to pick an old pointer or Documents instead.
pub fn read_library_location_config() -> Result<LibraryLocationConfig> {
    let Some(primary) = library_location_config_path()? else {
        return Ok(LibraryLocationConfig::default());
    };
    #[cfg(windows)]
    let legacy = env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("litshop/profiles.json"));
    #[cfg(not(windows))]
    let legacy: Option<PathBuf> = None;
    read_primary_or_legacy(&primary, legacy.as_deref())
}
fn read_primary_or_legacy(
    primary: &std::path::Path,
    legacy: Option<&std::path::Path>,
) -> Result<LibraryLocationConfig> {
    match std::fs::symlink_metadata(primary) {
        Ok(_) => read_library_location_config_at(primary),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match legacy.filter(|path| *path != primary) {
                Some(path) => read_library_location_config_at(path),
                None => Ok(LibraryLocationConfig::default()),
            }
        }
        Err(e) => Err(e.into()),
    }
}

fn ordinary_config(m: &std::fs::Metadata) -> bool {
    if !m.is_file() || m.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return false;
        }
    }
    true
}

/// Read the legacy v1 remembered list or the v2 selected default; never open
/// a library or write this per-user file during resolution.
pub fn read_library_location_config_at(path: &std::path::Path) -> Result<LibraryLocationConfig> {
    use anyhow::{Context, ensure};
    use std::{fs, io::Read};
    ensure!(
        path.is_absolute(),
        "Library location configuration path is not absolute"
    );
    let before = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LibraryLocationConfig::default());
        }
        Err(e) => return Err(e.into()),
    };
    ensure!(
        ordinary_config(&before) && before.len() <= 1024 * 1024,
        "Invalid library location configuration"
    );
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    let md = file.metadata()?;
    ensure!(
        ordinary_config(&md) && md.len() <= 1024 * 1024,
        "Invalid library location configuration file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            before.dev() == md.dev() && before.ino() == md.ino(),
            "Library location configuration changed during open"
        );
    }
    let mut bytes = vec![];
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "Library location configuration too large"
    );
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    let version = value["version"]
        .as_u64()
        .context("Missing library location configuration version")?;
    ensure!(
        matches!(version, 1 | 2),
        "Unknown library location configuration format"
    );
    let rows = value["profiles"]
        .as_array()
        .context("Missing library location list")?;
    ensure!(
        rows.len() <= MAX_LIBRARY_LOCATIONS,
        "Library location list too large"
    );
    let mut profiles = vec![];
    for row in rows {
        let label = row["label"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .context("Invalid library label")?
            .to_owned();
        let root: PathBuf = serde_json::from_value(row["root"].clone())?;
        ensure!(root.is_absolute(), "Saved library path is not absolute");
        profiles.push(LibraryLocationProfile { label, root });
    }
    let preferred = if version == 2 {
        let value = value
            .get("preferred")
            .context("Missing preferred library field")?;
        if value.is_null() {
            None
        } else {
            let root: PathBuf = serde_json::from_value(value.clone())?;
            ensure!(root.is_absolute(), "Preferred library is not absolute");
            Some(root)
        }
    } else {
        None
    };
    Ok(LibraryLocationConfig {
        profiles,
        preferred,
    })
}

/// Invalid/stale preferred pointers are a visible error, not permission to
/// silently create or open a different default library.
pub fn preferred_library_root_at(path: &std::path::Path) -> Result<Option<PathBuf>> {
    preferred_from_config(read_library_location_config_at(path)?)
}
fn preferred_from_config(config: LibraryLocationConfig) -> Result<Option<PathBuf>> {
    use anyhow::Context;
    config
        .preferred
        .map(|root| {
            crate::validate_existing_library_root(&root)
                .with_context(|| format!("Preferred library unavailable: {}", root.display()))
        })
        .transpose()
}

fn existing_legacy_root(legacy: &[PathBuf]) -> Result<Option<PathBuf>> {
    use anyhow::{Context, ensure};
    for path in legacy {
        ensure!(
            path.is_absolute(),
            "Legacy library location is not absolute; specify an explicit library path"
        );
        match std::fs::symlink_metadata(path) {
            // Any existing entry reserves the legacy location. Core validates it.
            Ok(_) => return Ok(Some(path.clone())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("Cannot inspect existing library at {}", path.display())
                });
            }
        }
    }
    Ok(None)
}

/// Canonical LocalAppData is the first legacy-library authority, independent
/// of a launching shell's environment. Old absolute environment-based
/// locations remain read-only detection candidates, never fresh defaults.
#[cfg(any(target_os = "windows", test))]
fn windows_legacy_candidates(
    known_local_app_data: &std::path::Path,
    environment_local_app_data: Option<&std::path::Path>,
    environment_user_profile: Option<&std::path::Path>,
) -> Result<Vec<PathBuf>> {
    // Distinguish unavailable canonical authority from an empty first run.
    // Do not fall back to a new Documents library if access has been lost.
    require_accessible_profile_directory(known_local_app_data)?;
    let mut legacy = Vec::new();
    let mut append = |base: &std::path::Path| {
        for name in ["litshop", "LitWorkbench"] {
            let candidate = base.join(name).join("library");
            if !legacy.contains(&candidate) {
                legacy.push(candidate);
            }
        }
    };
    append(known_local_app_data);
    if let Some(base) = environment_local_app_data.filter(|p| p.is_absolute()) {
        append(base);
    }
    if let Some(profile) = environment_user_profile.filter(|p| p.is_absolute()) {
        append(&profile.join("AppData").join("Local"));
    }
    Ok(legacy)
}

#[cfg(any(target_os = "windows", test))]
fn choose_windows_root(
    legacy: &[PathBuf],
    documents: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    use anyhow::ensure;
    if let Some(path) = existing_legacy_root(legacy)? {
        return Ok(path);
    }
    let documents = documents()?;
    ensure!(
        documents.is_absolute(),
        "Windows returned a non-absolute Documents folder; specify an explicit library path"
    );
    let current = documents.join("litshop");
    let previous = documents.join("LitWorkbench");
    Ok(existing_legacy_root(&[current.clone(), previous])?.unwrap_or(current))
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use anyhow::{Context, ensure};
    use std::{
        ffi::{OsString, c_void},
        os::windows::ffi::OsStringExt,
        ptr,
    };

    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }
    const DOCUMENTS: Guid = Guid {
        d1: 0xFDD39AD0,
        d2: 0x238F,
        d3: 0x46AF,
        d4: [0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7],
    };
    const LOCAL_APP_DATA: Guid = Guid {
        d1: 0xF1B32785,
        d2: 0x6FBA,
        d3: 0x4FCF,
        d4: [0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91],
    };
    const KF_FLAG_DONT_VERIFY: u32 = 0x4000;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            id: *const Guid,
            flags: u32,
            token: *mut c_void,
            path: *mut *mut u16,
        ) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, mode: u32) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(p: *mut c_void);
    }
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() }
            }
        }
    }
    struct ComPath(*mut u16);
    impl Drop for ComPath {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(self.0.cast()) }
            }
        }
    }
    fn known_folder(id: &Guid, name: &str) -> Result<PathBuf> {
        let hr = unsafe { CoInitializeEx(ptr::null_mut(), 0) };
        // S_OK/S_FALSE increments the apartment refcount; changed mode already has an apartment.
        ensure!(
            hr >= 0 || hr as u32 == 0x80010106,
            "COM initialization failed (0x{:08X}); specify an explicit library path",
            hr as u32
        );
        let _com = Com(hr >= 0);
        let mut raw = ptr::null_mut();
        let hr =
            unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, ptr::null_mut(), &mut raw) };
        // Free even on API failure, before COM uninitialization.
        let value = ComPath(raw);
        ensure!(
            hr >= 0 && !value.0.is_null(),
            "Cannot resolve Windows {name} folder (0x{:08X}); specify an explicit library path",
            hr as u32
        );
        // A successful call guarantees a NUL-terminated UTF-16 path.
        let len = (0..32768)
            .find(|&i| unsafe { *value.0.add(i) == 0 })
            .context("Windows returned an invalid known-folder path")?;
        let path = PathBuf::from(OsString::from_wide(unsafe {
            std::slice::from_raw_parts(value.0, len)
        }));
        ensure!(
            path.is_absolute(),
            "Windows returned a non-absolute {name} path"
        );
        Ok(path)
    }

    pub(super) fn local_app_data() -> Result<PathBuf> {
        known_folder(&LOCAL_APP_DATA, "LocalAppData")
    }

    pub(super) fn root() -> Result<PathBuf> {
        let canonical = local_app_data()?;
        let local = env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
        let profile = env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from);
        let legacy = windows_legacy_candidates(&canonical, local.as_deref(), profile.as_deref())?;
        choose_windows_root(&legacy, || known_folder(&DOCUMENTS, "Documents"))
    }

    #[cfg(test)]
    #[test]
    fn platform_resolves_actual_documents_known_folder() {
        let path = known_folder(&DOCUMENTS, "Documents").unwrap();
        assert!(path.is_absolute());
    }
    // Native Windows acceptance: the real shell known-folder result must
    // be first even if a caller carries a stale absolute launcher fallback.
    // Never mutate process environment or the actual user profile.
    #[cfg(test)]
    #[test]
    fn platform_prioritizes_actual_local_app_data_known_folder() -> Result<()> {
        let actual = local_app_data()?;
        let temporary = tempfile::tempdir()?;
        let stale = temporary.path().canonicalize()?.join("Stale LocalAppData");
        let candidates = windows_legacy_candidates(&actual, Some(&stale), None)?;
        assert_eq!(candidates[0], actual.join("litshop/library"));
        assert_eq!(candidates[1], actual.join("LitWorkbench/library"));
        assert!(!stale.exists());
        Ok(())
    }
}

/// Resolve the platform default. Callers first honor explicit and environment paths.
pub fn default_library_root() -> Result<PathBuf> {
    if let Some(root) = preferred_from_config(read_library_location_config()?)? {
        return Ok(root);
    }
    #[cfg(target_os = "windows")]
    {
        windows::root()
    }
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
        if !base.is_absolute() {
            return Ok(current);
        }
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
    fn redirected_known_local_legacy_wins_over_stale_launcher_environment() -> Result<()> {
        let td = tempfile::tempdir()?;
        let base = td.path().canonicalize()?;
        let known_local = base.join("Redirected actual LocalAppData");
        let env_local = base.join("Launcher supplied LocalAppData");
        let user_profile = base.join("Old UserProfile");
        let actual = known_local.join("LitWorkbench/library");
        let alternate = env_local.join("litshop/library");
        let profile_legacy = user_profile.join("AppData/Local/litshop/library");
        for path in [&actual, &alternate, &profile_legacy] {
            std::fs::create_dir_all(path)?;
        }
        let lib = crate::Library::open(&actual)?;
        let actual = lib.root().to_owned();
        // Keep other legacy locations intact even when the selected old
        // library exists. A launcher environment cannot override it.
        std::fs::write(alternate.join("sentinel"), b"other")?;
        std::fs::write(profile_legacy.join("sentinel"), b"profile")?;
        let candidates = windows_legacy_candidates(&known_local, Some(&env_local), Some(&user_profile))?;
        assert_eq!(choose_windows_root(&candidates, || panic!("must not resolve Documents"))?.canonicalize()?, actual);
        for (path, bytes) in [(&alternate, b"other".as_slice()), (&profile_legacy, b"profile".as_slice())] {
            assert_eq!(std::fs::read(path.join("sentinel"))?, bytes);
        }
        // A relative environment string is not a usable legacy authority.
        let candidates = windows_legacy_candidates(&known_local, Some(std::path::Path::new("relative")), None)?;
        assert_eq!(candidates.len(), 2);
        assert_eq!(choose_windows_root(&candidates, || panic!("must not resolve Documents"))?.canonicalize()?, actual);
        Ok(())
    }

    #[test]
    fn legacy_detection_keeps_absolute_environment_fallback_and_new_documents_default() -> Result<()> {
        let td = tempfile::tempdir()?;
        let base = td.path().canonicalize()?;
        let known = base.join("Actual LocalAppData");
        let environment = base.join("Previous launcher");
        let profile = base.join("Previous profile");
        let docs = base.join("Redirected Documents");
        std::fs::create_dir(&known)?;
        let candidates = windows_legacy_candidates(&known, Some(&environment), Some(&profile))?;
        assert_eq!(candidates.len(), 6);
        assert_eq!(choose_windows_root(&candidates, || Ok(docs.clone()))?, docs.join("litshop"));
        assert!(!docs.exists() && !known.join("litshop").exists() && !environment.exists() && !profile.exists());
        let previous = environment.join("LitWorkbench/library");
        std::fs::create_dir_all(&previous)?;
        assert_eq!(choose_windows_root(&candidates, || panic!("must retain old launcher library"))?, previous);
        let deduped = windows_legacy_candidates(&known, Some(&known), None)?;
        assert_eq!(deduped.len(), 2);
        // Canonical folder disappearance is a visible failure rather than a
        // different launcher/library/documents choice.
        std::fs::remove_dir(&known)?;
        assert!(windows_legacy_candidates(&known, Some(&environment), Some(&profile)).is_err());
        assert!(!docs.exists());
        Ok(())
    }

    #[test]
    fn old_documents_library_is_preserved_without_moving() {
        let td = tempfile::tempdir().unwrap();
        let previous = td.path().join("LitWorkbench");
        std::fs::create_dir_all(&previous).unwrap();
        assert_eq!(
            choose_windows_root(&[], || Ok(td.path().to_owned())).unwrap(),
            previous
        );
        assert!(!td.path().join("litshop").exists());
        std::fs::create_dir_all(td.path().join("litshop")).unwrap();
        assert_eq!(
            choose_windows_root(&[], || Ok(td.path().to_owned())).unwrap(),
            td.path().join("litshop")
        );
    }
    #[test]
    fn existing_legacy_wins_without_resolving_documents() {
        let td = tempfile::tempdir().unwrap();
        let legacy = td.path().join("old/library");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("sentinel"), b"unchanged").unwrap();
        let docs = td.path().join("Documents/litshop");
        std::fs::create_dir_all(&docs).unwrap();
        let p = choose_windows_root(&[legacy.clone()], || panic!("must not resolve Documents"))
            .unwrap();
        assert_eq!(p, legacy);
        assert_eq!(std::fs::read(p.join("sentinel")).unwrap(), b"unchanged");
    }
    #[test]
    fn invalid_legacy_entry_is_reserved_and_failure_not_silent() {
        let td = tempfile::tempdir().unwrap();
        let old = td.path().join("library");
        std::fs::write(&old, b"not a library").unwrap();
        assert_eq!(
            choose_windows_root(&[old.clone()], || panic!()).unwrap(),
            old
        );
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
        assert_eq!(
            choose_windows_root(&[old.clone()], || panic!()).unwrap(),
            old
        );
        assert!(!old.exists());
    }
    #[test]
    fn preferred_config_shared_resolver_rejects_stale_or_invalid_pointer() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let path = base.join("profiles.json");
        assert!(preferred_library_root_at(&path)?.is_none());
        fs_write(&path, serde_json::json!({"version":1,"profiles":[]}))?;
        assert!(preferred_library_root_at(&path)?.is_none());
        let root = base.join("litshop");
        let lib = crate::Library::open(&root)?;
        fs_write(
            &path,
            serde_json::json!({"version":2,"preferred":root,"profiles":[]}),
        )?;
        assert_eq!(
            preferred_library_root_at(&path)?,
            Some(lib.root().to_owned())
        );
        fs_write(
            &path,
            serde_json::json!({"version":2,"preferred":base.join("missing"),"profiles":[]}),
        )?;
        assert!(preferred_library_root_at(&path).is_err());
        assert!(!base.join("missing").exists());
        fs_write(&path, serde_json::json!({"version":2,"profiles":[]}))?;
        assert!(preferred_library_root_at(&path).is_err());
        fs_write(
            &path,
            serde_json::json!({"version":2,"preferred":"relative","profiles":[]}),
        )?;
        assert!(preferred_library_root_at(&path).is_err());
        Ok(())
    }
    #[test]
    fn canonical_preference_survives_a_different_process_environment() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let primary = base.join("Known LocalAppData").join("profiles.json");
        let previous_env = base.join("Launcher A").join("profiles.json");
        let other_env = base.join("Launcher B").join("profiles.json");
        for path in [&primary, &previous_env, &other_env] {
            std::fs::create_dir_all(path.parent().unwrap())?;
        }
        let old = crate::Library::open(base.join("Documents").join("litshop"))?;
        let chosen = crate::Library::open(base.join("Chosen Drive").join("litshop"))?;
        fs_write(
            &previous_env,
            serde_json::json!({"version":2,"preferred":old.root(),"profiles":[]}),
        )?;
        assert_eq!(
            preferred_from_config(read_primary_or_legacy(&primary, Some(&previous_env))?)?,
            Some(old.root().to_owned())
        );
        // An explicit handoff saves the primary known-folder pointer, never
        // the current process's transient environment directory.
        fs_write(
            &primary,
            serde_json::json!({"version":2,"preferred":chosen.root(),"profiles":[]}),
        )?;
        for legacy in [
            Some(previous_env.as_path()),
            Some(other_env.as_path()),
            None,
        ] {
            assert_eq!(
                preferred_from_config(read_primary_or_legacy(&primary, legacy)?)?,
                Some(chosen.root().to_owned())
            );
        }
        assert_eq!(
            preferred_library_root_at(&previous_env)?,
            Some(old.root().to_owned())
        );
        // Stale and corrupt canonical preferences cannot fall back to the
        // prior valid environment file or a freshly created Documents root.
        fs_write(
            &primary,
            serde_json::json!({"version":2,"preferred":base.join("Missing Drive"),"profiles":[]}),
        )?;
        assert!(
            preferred_from_config(read_primary_or_legacy(&primary, Some(&previous_env))?).is_err()
        );
        std::fs::write(&primary, b"corrupt")?;
        assert!(read_primary_or_legacy(&primary, Some(&previous_env)).is_err());
        Ok(())
    }
    #[test]
    fn first_run_requires_accessible_known_folder_not_an_existing_litshop_config() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let local = root.join("New LocalAppData");
        assert!(require_accessible_profile_directory(&local).is_err());
        std::fs::create_dir(&local)?;
        require_accessible_profile_directory(&local)?;
        let preference = local.join("litshop").join("profiles.json");
        assert!(
            read_primary_or_legacy(&preference, None)?
                .preferred
                .is_none()
        );
        assert!(!preference.parent().unwrap().exists());
        let not_a_folder = root.join("Not a folder");
        std::fs::write(&not_a_folder, b"keep")?;
        assert!(require_accessible_profile_directory(&not_a_folder).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o000))?;
            let result = require_accessible_profile_directory(&local);
            std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o700))?;
            if unsafe { libc::geteuid() } != 0 {
                assert!(result.is_err());
            }
        }
        assert_eq!(std::fs::read(not_a_folder)?, b"keep");
        Ok(())
    }

    fn fs_write(path: &std::path::Path, value: serde_json::Value) -> Result<()> {
        std::fs::write(path, serde_json::to_vec(&value)?)?;
        Ok(())
    }
}
