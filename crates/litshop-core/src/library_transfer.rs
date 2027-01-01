//! Reviewed local library switching, copy-migration and compatible-history merge.
//! Only authoritative snapshot contents move. Source data, credentials and
//! device identity remain untouched. Preview acquires an existing target lock
//! without opening its index, and simulates merge on a private disposable copy.
use super::*;
use std::path::Component;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryTransferMode {
    Switch,
    Migrate,
    Merge,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity(u64, u64);

fn identity_file(file: &File, directory: bool) -> Result<Identity> {
    let md = file.metadata()?;
    reject_reparse(&md)?;
    ensure!(
        if directory { md.is_dir() } else { md.is_file() },
        "invalid transfer storage object"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            directory || md.nlink() == 1,
            "hardlinked transfer storage file"
        );
        return Ok(Identity(md.dev(), md.ino()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } != 0
                && info.dwFileAttributes & 0x400 == 0
                && (directory || info.nNumberOfLinks == 1),
            "invalid transfer storage identity"
        );
        return Ok(Identity(
            info.dwVolumeSerialNumber as u64,
            ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        ));
    }
    #[cfg(not(any(unix, windows)))]
    bail!("library transfer unavailable on this platform");
}

fn identity(path: &Path, directory: bool) -> Result<Identity> {
    let md = fs::symlink_metadata(path)?;
    reject_reparse(&md)?;
    ensure!(
        if directory { md.is_dir() } else { md.is_file() },
        "invalid transfer storage object"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            directory || md.nlink() == 1,
            "hardlinked transfer storage file"
        );
        return Ok(Identity(md.dev(), md.ino()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        return identity_file(&f, directory);
    }
    #[cfg(not(any(unix, windows)))]
    bail!("library transfer unavailable on this platform");
}

fn absolute(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path.components().all(|c| matches!(
                c,
                Component::Prefix(_) | Component::RootDir | Component::Normal(_)
            )),
        "choose an absolute path without parent traversal"
    );
    Ok(())
}
fn check_chain(path: &Path) -> Result<Vec<Identity>> {
    absolute(path)?;
    path.ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| identity(p, true))
        .collect()
}
fn canonical_dir(path: &Path) -> Result<PathBuf> {
    check_chain(path)?;
    let resolved = path.canonicalize()?;
    check_chain(&resolved)?;
    ensure!(
        identity(path, true)? == identity(&resolved, true)?,
        "transfer path changed during resolution"
    );
    Ok(resolved)
}
fn overlaps(a: &Path, b: &Path) -> Result<bool> {
    let aa = check_chain(a)?;
    let bb = check_chain(b)?;
    Ok(a.starts_with(b) || b.starts_with(a) || aa.contains(&bb[0]) || bb.contains(&aa[0]))
}
/// A genuinely nested library target is unsafe. The dedicated litshop
/// child selected from a filesystem root is independent of any *legacy*
/// library markers at that drive/share root: its files are not under the
/// ancestor's managed units/staging directories. Source overlap/identity
/// checks are still mandatory at the transfer review and commit boundaries.
#[derive(Debug)]
pub struct NestedLibraryTarget;
impl std::fmt::Display for NestedLibraryTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("target is nested within an existing library; choose a separate directory")
    }
}
impl std::error::Error for NestedLibraryTarget {}

fn dedicated_root_child(path: &Path, ancestor: &Path) -> bool {
    ancestor.is_absolute()
        && ancestor.parent().is_none()
        && path.parent() == Some(ancestor)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("litshop"))
}
fn reject_nested_library_by(
    path: &Path,
    has_library_markers: impl Fn(&Path) -> bool,
) -> Result<()> {
    for ancestor in path
        .ancestors()
        .skip(1)
        .filter(|ancestor| ancestor.is_absolute())
    {
        if has_library_markers(ancestor) && !dedicated_root_child(path, ancestor) {
            return Err(NestedLibraryTarget.into());
        }
    }
    Ok(())
}
fn reject_nested_library(path: &Path) -> Result<()> {
    reject_nested_library_by(path, |p| {
        // Generic folder names and a stale lock file are not enough to
        // identify a library. Require the same native SQLite signature
        // used by Existing::capture; actual source overlap is separately
        // checked using physical directory identities.
        if !(p.join("units").is_dir()
            && p.join("staging").is_dir()
            && p.join(".writer.lock").is_file())
        {
            return false;
        }
        let mut header = [0u8; 16];
        File::open(p.join("library.sqlite"))
            .and_then(|mut file| file.read_exact(&mut header))
            .is_ok()
            && &header == b"SQLite format 3\0"
    })
}

fn require_absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => bail!("migration destination already exists; never overwrite it"),
    }
}
fn check_root_entries(path: &Path) -> Result<()> {
    // A prepared transfer must never follow a symlink/reparse root object,
    // including a malicious SQLite or writer-lock alias. No device content is copied.
    for e in fs::read_dir(path)? {
        let p = e?.path();
        let md = fs::symlink_metadata(&p)?;
        reject_reparse(&md)?;
        if md.is_file() {
            identity(&p, false)?;
        } else {
            ensure!(md.is_dir(), "unexpected library root object");
        }
    }
    Ok(())
}

/// A selected filesystem root receives a litshop child instead of using or
/// modifying the root itself (Windows drive/UNC root and Unix /).
pub fn normalize_library_location(path: &Path) -> Result<PathBuf> {
    absolute(path)?;
    Ok(if path.parent().is_none() {
        path.join("litshop")
    } else {
        path.to_owned()
    })
}
fn location_mode(path: &Path) -> Result<LibraryTransferMode> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LibraryTransferMode::Migrate),
        Err(e) => Err(e.into()),
        Ok(md) => {
            reject_reparse(&md)?;
            ensure!(md.is_dir(), "selected library location is not a directory");
            check_chain(path)?;
            if fs::read_dir(path)?.next().is_none() {
                Ok(LibraryTransferMode::Migrate)
            } else {
                Existing::capture(path)?;
                Ok(LibraryTransferMode::Merge)
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Existing {
    path: PathBuf,
    root: Identity,
    units: Identity,
    staging: Identity,
    writer: Identity,
}
impl Existing {
    fn capture(path: &Path) -> Result<Self> {
        let path = canonical_dir(path)?;
        reject_nested_library(&path)?;
        check_root_entries(&path)?;
        // Native roots have an actual derived SQLite database in addition to
        // the unit/staging structure and sole writer lock. Avoid treating an
        // unrelated nonempty directory as a library and initializing it.
        let db = path.join("library.sqlite");
        identity(&db, false)?;
        let mut header = [0u8; 16];
        File::open(&db)?.read_exact(&mut header)?;
        ensure!(
            &header == b"SQLite format 3\0",
            "existing directory is not a recognized litshop library"
        );
        Ok(Self {
            root: identity(&path, true)?,
            units: identity(&path.join("units"), true)?,
            staging: identity(&path.join("staging"), true)?,
            writer: identity(&path.join(".writer.lock"), false)?,
            path,
        })
    }
    fn verify(&self) -> Result<()> {
        ensure!(
            canonical_dir(&self.path)? == self.path
                && identity(&self.path, true)? == self.root
                && identity(&self.path.join("units"), true)? == self.units
                && identity(&self.path.join("staging"), true)? == self.staging
                && identity(&self.path.join(".writer.lock"), false)? == self.writer,
            "reviewed library directory or lock changed"
        );
        check_root_entries(&self.path)?;
        Ok(())
    }
}

#[derive(Debug)]
enum Target {
    Existing(Existing),
    New {
        path: PathBuf,
        parent: PathBuf,
        parent_id: Identity,
        empty_id: Option<Identity>,
    },
}
impl Target {
    fn path(&self) -> &Path {
        match self {
            Self::Existing(e) => &e.path,
            Self::New { path, .. } => path,
        }
    }
    fn capture(path: &Path, source: &Existing, mode: LibraryTransferMode) -> Result<Self> {
        absolute(path)?;
        if mode != LibraryTransferMode::Migrate {
            let target = Existing::capture(path)?;
            ensure!(
                !overlaps(&source.path, &target.path)?,
                "libraries must be independent"
            );
            return Ok(Self::Existing(target));
        }
        let leaf = path
            .file_name()
            .context("missing migration directory name")?;
        let parent = canonical_dir(path.parent().context("migration parent is unavailable")?)?;
        let path = parent.join(leaf);
        let empty_id = match fs::symlink_metadata(&path) {
            Ok(_) => {
                check_chain(&path)?;
                ensure!(
                    fs::read_dir(&path)?.next().is_none(),
                    "migration target must be empty"
                );
                Some(identity(&path, true)?)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        reject_nested_library(&path)?;
        ensure!(
            !path.starts_with(&source.path)
                && !source.path.starts_with(&path)
                && !check_chain(&parent)?.contains(&source.root),
            "migration target must be outside source library"
        );
        let parent_id = identity(&parent, true)?;
        Ok(Self::New {
            path,
            parent,
            parent_id,
            empty_id,
        })
    }
    fn verify(&self, source: &Existing) -> Result<()> {
        match self {
            Self::Existing(target) => {
                target.verify()?;
                ensure!(!overlaps(&source.path, &target.path)?, "libraries overlap");
            }
            Self::New {
                path,
                parent,
                parent_id,
                empty_id,
            } => {
                ensure!(
                    canonical_dir(parent)? == *parent && identity(parent, true)? == *parent_id,
                    "migration parent changed"
                );
                if let Some(id) = empty_id {
                    check_chain(path)?;
                    ensure!(
                        identity(path, true)? == *id && fs::read_dir(path)?.next().is_none(),
                        "selected empty directory changed; review again"
                    );
                } else {
                    require_absent(path)?;
                }
                reject_nested_library(path)?;
                ensure!(
                    !check_chain(parent)?.contains(&source.root),
                    "migration target is inside source"
                );
            }
        }
        Ok(())
    }
}

/// Validate an existing native library root without creating or changing it.
pub fn validate_existing_library_root(path: &Path) -> Result<PathBuf> {
    Ok(Existing::capture(path)?.path)
}

/// Inspect a native existing library under its already-created writer lock.
/// Unlike Library::open, does not initialize, repair, or reindex its directory.
pub fn export_existing_library_snapshot(
    root: &Path,
    dest: &Path,
) -> Result<LibrarySnapshotCatalog> {
    let target = Existing::capture(root)?;
    let parent = canonical_dir(dest.parent().context("missing snapshot parent")?)?;
    ensure!(
        !check_chain(&parent)?.contains(&target.root),
        "snapshot destination must be outside library"
    );
    absolute(dest)?;
    let lock_path = target.path.join(".writer.lock");
    let mut opts = OpenOptions::new();
    opts.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let lock = opts.open(&lock_path)?;
    ensure!(
        identity_file(&lock, false)? == target.writer
            && identity(&lock_path, false)? == target.writer,
        "library lock changed"
    );
    let _lock = WriterLock::try_acquire(lock)
        .context("target library is already open; close its writer before review")?;
    target.verify()?;
    let catalog = backup::export_snapshot_at(&target.path, dest)?;
    target.verify()?;
    ensure!(
        verify_library_snapshot(dest)? == catalog,
        "snapshot changed after export"
    );
    Ok(catalog)
}

/// Directory publication must not replace an empty destination created after
/// preflight. Never fall back to a check-then-replacing rename.
pub(crate) fn publish_new_directory(source: &Path, dest: &Path) -> Result<()> {
    publish_new_path(source, dest)
}

/// Shared native no-replace rename, valid for a completed regular file or
/// directory. No replacing rename or copy-to-final-name fallback.
pub(crate) fn publish_new_path(source: &Path, dest: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let a = CString::new(source.as_os_str().as_bytes())?;
        let b = CString::new(dest.as_os_str().as_bytes())?;
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error())
                .context("publish new library without overwrite");
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let a = CString::new(source.as_os_str().as_bytes())?;
        let b = CString::new(dest.as_os_str().as_bytes())?;
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } != 0 {
            return Err(io::Error::last_os_error())
                .context("publish new library without overwrite");
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
        let a: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let b: Vec<u16> = dest.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(io::Error::last_os_error())
                .context("publish new library without overwrite");
        }
        return Ok(());
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    bail!("atomic no-replace library publication unsupported on this platform");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilePublication {
    /// Both complete names now refer to the same inode until temp cleanup.
    Linked,
    /// The complete file was renamed; the temp name is no longer ours.
    Moved,
}

/// Publish the completed, synchronized .lit stage in the same directory.
/// Hard-link publication is safe when available; filesystems that cannot
/// link must support a native atomic no-replace rename or fail closed.
/// Never create the final name and stream/copy into it.
pub(crate) fn publish_new_file(source:&Path,dest:&Path)->Result<FilePublication>{
    publish_new_file_with(source,dest,|a,b|fs::hard_link(a,b))
}
fn publish_new_file_with(
    source:&Path,dest:&Path,
    link:impl FnOnce(&Path,&Path)->io::Result<()>,
)->Result<FilePublication>{
    ensure!(source!=dest&&source.parent().is_some()&&source.parent()==dest.parent(),
        "atomic file publication requires distinct same-directory paths");
    identity(source,false)?;
    if link(source,dest).is_ok(){return Ok(FilePublication::Linked)}
    publish_new_path(source,dest).context("Atomic .lit publication failed; destination was not copied")?;
    Ok(FilePublication::Moved)
}

struct TransferStage {
    path: PathBuf,
    id: Identity,
}
impl TransferStage {
    fn create(source: &Path, target: &Path) -> Result<Self> {
        let base = canonical_dir(&std::env::temp_dir().canonicalize()?)?;
        Self::create_in(&base, source, target)
    }
    fn create_in(base: &Path, source: &Path, target: &Path) -> Result<Self> {
        let base = canonical_dir(base)?;
        let p = base.join(format!(".litshop-transfer-{}", Uuid::new_v4()));
        let ancestors = check_chain(&base)?;
        ensure!(
            !ancestors.contains(&identity(source, true)?),
            "temporary staging is inside source"
        );
        if target.exists() {
            ensure!(
                !ancestors.contains(&identity(target, true)?),
                "temporary staging is inside target"
            );
        }
        ensure!(
            !p.starts_with(source)
                && !source.starts_with(&p)
                && !p.starts_with(target)
                && !target.starts_with(&p),
            "temporary transfer directory overlaps a library"
        );
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&p)?;
        let id = identity(&p, true)?;
        Ok(Self { path: p, id })
    }
    fn verify(&self) -> Result<()> {
        check_chain(&self.path)?;
        ensure!(
            identity(&self.path, true)? == self.id,
            "transfer staging changed"
        );
        Ok(())
    }
    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}
impl Drop for TransferStage {
    fn drop(&mut self) {
        if self.verify().is_ok() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn same_authority(a: &LibrarySnapshotCatalog, b: &LibrarySnapshotCatalog) -> bool {
    a.format == b.format
        && a.format_version == b.format_version
        && a.units == b.units
        && a.organization == b.organization
        && a.organization_control == b.organization_control
}
fn conflicts(report: &LibraryRestoreReport) -> bool {
    !report.conflicts.is_empty() || report.organization_conflict.is_some()
}

/// Non-serializable consent witness owned by the GUI, not a script/agent tool.
pub struct LibraryTransferReview {
    mode: LibraryTransferMode,
    source: Existing,
    target: Target,
    stage: TransferStage,
    source_catalog: Option<LibrarySnapshotCatalog>,
    target_catalog: Option<LibrarySnapshotCatalog>,
    preview: Option<LibraryRestoreReport>,
}
pub struct LibraryTransferApplied {
    /// Only a verified conflict-free target is handed off. Its writer lock
    /// remains held so the receiver never has to reopen a different root.
    pub library: Option<Library>,
    pub report: Option<LibraryRestoreReport>,
}
impl LibraryTransferReview {
    /// The owner selected a concrete directory, not an abstract migration
    /// action. Empty/new directories migrate; nonempty must be a native library
    /// and require a distinct explicit reviewed merge decision.
    pub fn prepare_location(source: &Library, path: &Path) -> Result<Self> {
        let target = normalize_library_location(path)?;
        let mode = location_mode(&target)?;
        Self::prepare(source, &target, mode)
    }
    pub fn prepare(source: &Library, target: &Path, mode: LibraryTransferMode) -> Result<Self> {
        let source_binding = Existing::capture(source.root())?;
        let target = Target::capture(target, &source_binding, mode)?;
        let stage = TransferStage::create(&source_binding.path, target.path())?;
        let source_catalog = if mode != LibraryTransferMode::Switch {
            let p = stage.join("source");
            let catalog = source.export_library_snapshot(&p)?;
            ensure!(
                verify_library_snapshot(&p)? == catalog,
                "source snapshot changed"
            );
            Some(catalog)
        } else {
            None
        };
        let target_catalog = if let Target::Existing(e) = &target {
            Some(export_existing_library_snapshot(
                &e.path,
                &stage.join("target"),
            )?)
        } else {
            None
        };
        let preview = if mode == LibraryTransferMode::Merge {
            let replica = stage.join("replica");
            Library::restore_snapshot_new(&stage.join("target"), &replica)?;
            let mut replica = Library::open(&replica)?;
            let report = replica.restore_snapshot_into(&stage.join("source"))?;
            Some(report)
        } else {
            None
        };
        stage.verify()?;
        source_binding.verify()?;
        target.verify(&source_binding)?;
        Ok(Self {
            mode,
            source: source_binding,
            target,
            stage,
            source_catalog,
            target_catalog,
            preview,
        })
    }
    pub fn mode(&self) -> LibraryTransferMode {
        self.mode
    }
    pub fn source(&self) -> &Path {
        &self.source.path
    }
    pub fn target(&self) -> &Path {
        self.target.path()
    }
    pub fn source_count(&self) -> usize {
        self.source_catalog.as_ref().map_or(0, |c| c.units.len())
    }
    pub fn target_count(&self) -> usize {
        self.target_catalog.as_ref().map_or(0, |c| c.units.len())
    }
    pub fn preview(&self) -> Option<&LibraryRestoreReport> {
        self.preview.as_ref()
    }
    pub fn has_conflicts(&self) -> bool {
        self.preview.as_ref().is_some_and(conflicts)
    }
    /// Consume exact reviewed source/target snapshots and revalidate both held
    /// writers before any authoritative mutation. The caller explicitly
    /// confirms the plan (including partial compatible merge); conflicts never
    /// automatically switch the preferred library.
    pub fn apply(self, source: &Library, approved: bool) -> Result<LibraryTransferApplied> {
        ensure!(approved, "explicit library transfer approval required");
        ensure!(
            source.root() == self.source.path,
            "current library changed; review again"
        );
        self.source.verify()?;
        self.target.verify(&self.source)?;
        self.stage.verify()?;
        if let Some(expected) = &self.source_catalog {
            ensure!(
                verify_library_snapshot(&self.stage.join("source"))? == *expected,
                "reviewed source snapshot changed"
            );
            let actual = source.export_library_snapshot(&self.stage.join("source-fresh"))?;
            ensure!(
                same_authority(expected, &actual),
                "source history changed; review transfer again"
            );
        }
        let mut report = None;
        let mut target = match &self.target {
            Target::Existing(bound) => {
                let lib = Library::open(&bound.path)?;
                bound.verify()?;
                let expected = self
                    .target_catalog
                    .as_ref()
                    .context("missing target review")?;
                ensure!(
                    verify_library_snapshot(&self.stage.join("target"))? == *expected,
                    "reviewed target snapshot changed"
                );
                let actual = lib.export_library_snapshot(&self.stage.join("target-fresh"))?;
                ensure!(
                    same_authority(expected, &actual),
                    "target history changed; review transfer again"
                );
                lib
            }
            Target::New {
                path,
                parent,
                empty_id,
                ..
            } => {
                self.target.verify(&self.source)?;
                if empty_id.is_some() {
                    // Fully restore and validate in a private sibling on the
                    // target volume before touching the selected empty directory.
                    let sibling = TransferStage::create_in(parent, &self.source.path, path)?;
                    let ready = sibling.join("ready");
                    report = Some(Library::restore_snapshot_new(
                        &self.stage.join("source"),
                        &ready,
                    )?);
                    sibling.verify()?;
                    self.target.verify(&self.source)?;
                    // remove_dir is atomic and refuses nonempty directories.
                    // The next publish is atomic no-replace; if an adversarial
                    // concurrent creator wins, never overwrite it. Restore an
                    // empty directory on failure only when still absent.
                    fs::remove_dir(path)?;
                    if let Err(error) = publish_new_directory(&ready, path) {
                        if require_absent(path).is_ok() {
                            let _ = fs::create_dir(path);
                        }
                        return Err(
                            error.context("empty target publication failed; source preserved")
                        );
                    }
                    sync_dir(parent)?;
                } else {
                    report = Some(Library::restore_snapshot_new(
                        &self.stage.join("source"),
                        path,
                    )?);
                }
                Library::open(path)?
            }
        };
        if self.mode == LibraryTransferMode::Merge {
            self.source.verify()?;
            self.target.verify(&self.source)?;
            report = Some(target.restore_snapshot_into(&self.stage.join("source"))?);
        }
        ensure!(
            target.warnings().is_empty(),
            "target index has warnings; original library remains active"
        );
        target.verify_index()?;
        let library = if report.as_ref().is_some_and(conflicts) {
            None
        } else {
            Some(target)
        };
        Ok(LibraryTransferApplied { library, report })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    fn atomic_lit_export_no_replace_fallback()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let base=tmp.path().canonicalize()?;
        // Produce a real completed package solely from a synthetic unit.
        let mut lib=Library::open(base.join("library"))?;
        let id=lib.create("Atomic export fixture")?;
        lib.add_note(&id,"verified synthetic note")?;
        let before=lib.unit_pack_inventory(&id,true)?;
        let archive=base.join("completed.lit");
        let mut moved_stage=None;
        lib.export_lit_using(&id,&archive,|source,target|{
            moved_stage=Some(source.to_owned());
            publish_new_file_with(source,target,|_,_|Err(io::Error::new(io::ErrorKind::Unsupported,"simulated no hard links")))
        })?;
        assert!(!moved_stage.unwrap().exists());
        let mut recovered=Library::open(base.join("recovered"))?;
        assert_eq!(recovered.import_lit(&archive)?,id);
        assert_eq!(recovered.load(&id)?,lib.load(&id)?);
        recovered.verify_unit(&id)?;
        // Simulate a competing publisher taking the target during the
        // hard-link attempt. The real native fallback must not replace it;
        // the actual export caller cleans its own completed temp on error.
        let collided=base.join("occupied.lit");
        let previous=b"existing owner file";
        let mut failed_stage=None;
        let outcome=lib.export_lit_using(&id,&collided,|source,target|{
            failed_stage=Some(source.to_owned());
            let staged_bytes=fs::read(source)?;
            let result=publish_new_file_with(source,target,|_:&Path,target:&Path|{
                fs::write(target,previous)?;
                Err(io::Error::new(io::ErrorKind::AlreadyExists,"racing destination"))
            });
            assert!(result.is_err());
            assert_eq!(fs::read(source)?,staged_bytes);
            result
        });
        assert!(outcome.is_err());
        assert!(!failed_stage.unwrap().exists());
        assert_eq!(fs::read(&collided)?,previous);
        assert!(lib.export_lit(&id,&collided).is_err());
        assert_eq!(fs::read(&collided)?,previous);
        assert_eq!(lib.unit_pack_inventory(&id,true)?,before);
        lib.verify_unit(&id)?;
        Ok(())
    }
    #[test]
    fn switch_and_migration_keep_source_and_device_private() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let source_path = base.join("a");
        let mut source = Library::open(&source_path)?;
        let id = source.create("Original")?;
        source.add_note(&id, "history")?;
        let attachment = base.join("attachment.txt");
        fs::write(&attachment, b"synthetic attachment")?;
        source.add_attachment(&id, &attachment)?;
        let org = source.organization()?.revision;
        let collection = source.create_collection(org, "Original collection", None)?;
        source.rename_collection(
            source.organization()?.revision,
            &collection,
            "Revised collection",
        )?;
        let organization_history = source.organization_history()?;
        fs::create_dir_all(source_path.join("device"))?;
        fs::write(source_path.join("device").join("secret"), "never copy")?;
        let target = base.join("b");
        let review =
            LibraryTransferReview::prepare(&source, &target, LibraryTransferMode::Migrate)?;
        assert!(!target.exists());
        let result = review.apply(&source, true)?;
        let mut migrated = result.library.unwrap();
        assert_eq!(source.load(&id)?, migrated.load(&id)?);
        assert_eq!(migrated.organization_history()?, organization_history);
        assert!(!target.join("device/secret").exists());
        assert_eq!(fs::read(source_path.join("device/secret"))?, b"never copy");
        migrated.create("Target only")?;
        drop(migrated);
        let switch = LibraryTransferReview::prepare(&source, &target, LibraryTransferMode::Switch)?;
        assert_eq!(switch.target_count(), 2);
        assert!(switch.apply(&source, false).is_err());
        let switch = LibraryTransferReview::prepare(&source, &target, LibraryTransferMode::Switch)?;
        assert_eq!(switch.apply(&source, true)?.library.unwrap().root(), target);
        assert!(source.load(&id).is_ok());
        Ok(())
    }
    #[test]
    fn merge_previews_divergence_without_mutating_target_and_preserves_both_histories() -> Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let mut source = Library::open(base.join("a"))?;
        let shared = source.create("Shared")?;
        let snapshot = base.join("snapshot");
        source.export_library_snapshot(&snapshot)?;
        let target_path = base.join("b");
        Library::restore_snapshot_new(&snapshot, &target_path)?;
        source.set_title(&shared, "Source divergent")?;
        let added = source.create("Source only")?;
        let mut target = Library::open(&target_path)?;
        target.set_title(&shared, "Target divergent")?;
        let target_only = target.create("Target only")?;
        drop(target);
        let before = fs::read(target_path.join("library.sqlite"))?;
        let review =
            LibraryTransferReview::prepare(&source, &target_path, LibraryTransferMode::Merge)?;
        assert!(review.has_conflicts());
        assert!(review.preview().unwrap().conflicts.contains_key(&shared));
        assert_eq!(fs::read(target_path.join("library.sqlite"))?, before);
        assert!(LibraryReader::open(&target_path)?.load(&added).is_err());
        let applied = review.apply(&source, true)?;
        assert!(applied.library.is_none());
        let report = applied.report.unwrap();
        assert!(report.conflicts.contains_key(&shared));
        assert!(report.installed_or_advanced.contains(&added));
        let target = Library::open(&target_path)?;
        assert_eq!(source.load(&shared)?.title, "Source divergent");
        assert_eq!(target.load(&shared)?.title, "Target divergent");
        assert!(source.load(&target_only).is_err());
        assert!(target.load(&target_only).is_ok() && target.load(&added).is_ok());
        Ok(())
    }
    #[test]
    fn stale_review_and_overlapping_roots_never_apply() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let mut source = Library::open(base.join("a"))?;
        let id = source.create("First")?;
        assert!(LibraryTransferReview::prepare(
            &source,
            &source.root().join("nested"),
            LibraryTransferMode::Migrate
        )
        .is_err());
        assert!(LibraryTransferReview::prepare(
            &source,
            source.root(),
            LibraryTransferMode::Switch
        )
        .is_err());
        let target = base.join("b");
        let review =
            LibraryTransferReview::prepare(&source, &target, LibraryTransferMode::Migrate)?;
        source.set_title(&id, "Changed after approval")?;
        assert!(review.apply(&source, true).is_err());
        assert!(!target.exists());
        let review =
            LibraryTransferReview::prepare(&source, &target, LibraryTransferMode::Migrate)?;
        fs::create_dir(&target)?;
        assert!(review.apply(&source, true).is_err());
        assert_eq!(fs::read_dir(&target)?.count(), 0);
        Ok(())
    }
    #[test]
    fn existing_target_lock_and_symlink_are_rejected() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let source = Library::open(base.join("a"))?;
        let target = Library::open(base.join("b"))?;
        assert!(LibraryTransferReview::prepare(
            &source,
            target.root(),
            LibraryTransferMode::Switch
        )
        .is_err());
        #[cfg(unix)]
        {
            let real = target.root().to_owned();
            drop(target);
            let alias = base.join("alias");
            std::os::unix::fs::symlink(real, &alias)?;
            assert!(
                LibraryTransferReview::prepare(&source, &alias, LibraryTransferMode::Switch)
                    .is_err()
            );
        }
        Ok(())
    }
    #[test]
    fn target_changes_after_review_are_not_merged() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let mut source = Library::open(base.join("a"))?;
        let id = source.create("New source")?;
        let target_path = base.join("b");
        drop(Library::open(&target_path)?);
        let review =
            LibraryTransferReview::prepare(&source, &target_path, LibraryTransferMode::Merge)?;
        let mut target = Library::open(&target_path)?;
        let other = target.create("Concurrent target edit")?;
        drop(target);
        assert!(review.apply(&source, true).is_err());
        let target = Library::open(&target_path)?;
        assert!(target.load(&id).is_err());
        assert!(target.load(&other).is_ok());
        Ok(())
    }
    #[test]
    fn dedicated_filesystem_root_child_ignores_only_legacy_root_markers() -> Result<()> {
        #[cfg(unix)]
        let roots = [PathBuf::from("/")];
        #[cfg(windows)]
        let roots = [
            PathBuf::from("F:\\"),
            PathBuf::from(r"\\?\F:\"),
            PathBuf::from(r"\\server\share\"),
            PathBuf::from(r"\\?\UNC\server\share\"),
        ];
        for root in roots {
            let dedicated = root.join("litshop");
            assert!(dedicated_root_child(&dedicated, &root));
            reject_nested_library_by(&dedicated, |p| p == root)?;
            // Direct non-dedicated names and all deeper targets remain
            // fenced when the ancestor really represents a library.
            for bad in [
                root.join("arbitrary"),
                root.join("units").join("litshop"),
                root.join("staging").join("litshop"),
                root.join("ordinary").join("litshop"),
                dedicated.join("nested"),
            ] {
                assert!(
                    reject_nested_library_by(&bad, |p| p == root).is_err(),
                    "{bad:?}"
                );
            }
            let ordinary = root.join("ordinary");
            let nested = ordinary.join("litshop");
            assert!(reject_nested_library_by(&nested, |p| p == ordinary).is_err());
        }
        // Actual non-root marker fixture: ordinary library ancestor still
        // cannot become a hidden nested target.
        let tmp = tempfile::tempdir()?;
        let ancestor = tmp.path().join("ancestor");
        fs::create_dir_all(ancestor.join("units"))?;
        fs::create_dir(ancestor.join("staging"))?;
        fs::write(ancestor.join(".writer.lock"), b"")?;
        let ancestor = ancestor.canonicalize()?;
        let nested = ancestor.join("litshop");
        // Leftover generic names do not constitute an active library.
        reject_nested_library(&nested)?;
        fs::write(ancestor.join("library.sqlite"), b"not a database")?;
        reject_nested_library(&nested)?;
        // A recognized ancestor still fences genuinely nested targets.
        fs::write(ancestor.join("library.sqlite"), b"SQLite format 3\0")?;
        let error = reject_nested_library(&nested).unwrap_err();
        assert!(error.downcast_ref::<NestedLibraryTarget>().is_some());
        Ok(())
    }

    #[test]
    fn selected_empty_dir_auto_migrates_and_disk_root_is_normalized() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let mut source = Library::open(base.join("source"))?;
        let id = source.create("Paper")?;
        let target = base.join("litshop");
        fs::create_dir(&target)?;
        let review = LibraryTransferReview::prepare_location(&source, &target)?;
        assert_eq!(review.mode(), LibraryTransferMode::Migrate);
        assert_eq!(fs::read_dir(&target)?.count(), 0);
        let applied = review.apply(&source, true)?;
        assert_eq!(applied.library.unwrap().load(&id)?.title, "Paper");
        #[cfg(unix)]
        assert_eq!(
            normalize_library_location(Path::new("/"))?,
            PathBuf::from("/litshop")
        );
        #[cfg(windows)]
        assert_eq!(
            normalize_library_location(Path::new("D:\\"))?,
            PathBuf::from("D:\\litshop")
        );
        let invalid = base.join("invalid");
        fs::create_dir(&invalid)?;
        fs::write(invalid.join("unrelated"), b"keep")?;
        assert!(LibraryTransferReview::prepare_location(&source, &invalid).is_err());
        assert_eq!(fs::read(invalid.join("unrelated"))?, b"keep");
        Ok(())
    }
    #[test]
    fn selected_empty_directory_changed_after_review_is_preserved() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let source = Library::open(base.join("source"))?;
        let target = base.join("litshop");
        fs::create_dir(&target)?;
        let review = LibraryTransferReview::prepare_location(&source, &target)?;
        fs::write(target.join("new-file"), b"keep")?;
        assert!(review.apply(&source, true).is_err());
        assert_eq!(fs::read(target.join("new-file"))?, b"keep");
        Ok(())
    }
    #[test]
    fn compatible_merge_preserves_target_only_skips_duplicate_and_requires_consent() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let mut source = Library::open(base.join("source"))?;
        let duplicate = source.create("Same authoritative ID")?;
        let snapshot = base.join("snapshot");
        source.export_library_snapshot(&snapshot)?;
        let target = base.join("target");
        Library::restore_snapshot_new(&snapshot, &target)?;
        let source_only = source.create("Source only")?;
        let mut other = Library::open(&target)?;
        let target_only = other.create("Target only")?;
        drop(other);
        let rejected = LibraryTransferReview::prepare_location(&source, &target)?;
        assert_eq!(rejected.mode(), LibraryTransferMode::Merge);
        assert!(!rejected.has_conflicts());
        assert!(rejected.apply(&source, false).is_err());
        assert!(LibraryReader::open(&target)?.load(&source_only).is_err());
        let reviewed = LibraryTransferReview::prepare_location(&source, &target)?;
        let applied = reviewed.apply(&source, true)?;
        let report = applied.report.unwrap();
        assert!(report.unchanged.contains(&duplicate));
        assert!(report.installed_or_advanced.contains(&source_only));
        assert!(report.local_only.contains(&target_only));
        let lib = applied.library.unwrap();
        assert_eq!(lib.load(&duplicate)?, source.load(&duplicate)?);
        assert!(lib.load(&source_only).is_ok() && lib.load(&target_only).is_ok());
        assert!(source.load(&target_only).is_err());
        Ok(())
    }
}
