//! Device-local restore fencing. A remote manifest cannot authorize writing
//! through a pre-existing alias in a resumable stage. All app restore callers
//! for the same canonical parent and destination serialize through one stable
//! OS file lock; never unlink that lock on completion or recoverable failure.
use super::*;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileId(u64, u64);

fn ordinary(meta: &fs::Metadata) -> bool {
    if !meta.is_file() || meta.file_type().is_symlink() { return false; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return false; }
    }
    true
}
fn identity(file: &File) -> Result<FileId> {
    let meta = file.metadata()?;
    ensure!(ordinary(&meta), "restore file must be ordinary (not a symlink/reparse point)");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "restore file has multiple hard links; retained without modification");
        Ok(FileId(meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        ensure!(unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } != 0,
            "restore file identity unavailable");
        ensure!(info.nNumberOfLinks == 1 && info.dwFileAttributes & 0x400 == 0,
            "restore file has multiple hard links or a reparse point; retained without modification");
        Ok(FileId(info.dwVolumeSerialNumber as u64, ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64))
    }
    #[cfg(not(any(unix, windows)))]
    bail!("restore file identity unsupported on this platform")
}
fn options(write: bool, create_new: bool) -> OpenOptions {
    let mut o = OpenOptions::new();
    o.read(true).write(write).create_new(create_new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE};
        // No delete sharing while the lock or current output handle is open.
        o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    o
}
fn current_identity(path: &Path) -> Result<FileId> {
    ensure!(ordinary(&fs::symlink_metadata(path)?), "restore file alias rejected");
    identity(&options(false, false).open(path)?)
}
/// An existing stage is never opened with truncate=true. Check the actual
/// open handle against the path and require its link count before any write.
pub(super) fn open_resume_file(path: &Path) -> Result<File> {
    let f = match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(ordinary(&m), "restore file alias rejected");
            options(true, false).open(path)?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match options(true, true).open(path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Competing lock creation may win; never follow a link.
                    ensure!(ordinary(&fs::symlink_metadata(path)?), "restore file alias rejected");
                    options(true, false).open(path)?
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(e) => return Err(e.into()),
    };
    verify_resume_file(path, &f)?;
    Ok(f)
}
pub(super) fn verify_resume_file(path: &Path, file: &File) -> Result<()> {
    ensure!(identity(file)? == current_identity(path)?, "restore file replaced; retained without publication");
    Ok(())
}
pub(super) fn verify_staged_file(path: &Path) -> Result<()> {
    current_identity(path)?;
    Ok(())
}

pub(super) struct RestoreGuard {
    path: PathBuf,
    lock_path: PathBuf,
    lock: File,
}
impl RestoreGuard {
    pub(super) fn acquire(destination: &Path) -> Result<Self> {
        let parent = destination.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let parent = fs::canonicalize(parent)?;
        ensure!(fs::metadata(&parent)?.is_dir(), "restore parent must be a directory");
        let name = destination.file_name().context("restore destination filename required")?;
        let path = parent.join(name);
        // Case-fold and normalize on every platform to converge equivalent
        // Windows/macOS destinations (extra serialization on case-sensitive
        // filesystems is harmless). Parent is canonical, so aliases agree.
        let spelling = name.to_string_lossy();
        let normalized: String = spelling.trim_end_matches([' ', '.']).to_lowercase().nfc().collect();
        ensure!(!normalized.is_empty() && !normalized.starts_with(".litshop-restore-")
            && !normalized.starts_with(".lit-download-") && !normalized.starts_with(".lit-dir-download-"),
            "invalid or reserved restore destination filename");
        #[cfg(windows)]
        ensure!(spelling.as_ref() == spelling.trim_end_matches([' ', '.']) && !spelling.contains(':'), "ambiguous Windows restore destination filename");
        let lock_path = parent.join(format!(".litshop-restore-{}.lock", &sha(normalized.as_bytes())[..32]));
        ensure!(path != lock_path, "restore destination collides with its lock");
        absent(&path)?;
        let lock = open_resume_file(&lock_path)?;
        lock.try_lock().context("another local restore holds this destination")?;
        let guard = Self { path, lock_path, lock };
        guard.verify()?;
        Ok(guard)
    }
    pub(super) fn path(&self) -> &Path { &self.path }
    pub(super) fn verify(&self) -> Result<()> {
        // Keep and recheck the same ordinary, singly-linked lock inode. A
        // replaced lock or newly occupied destination cannot publish. The
        // caller owns this parent; hostile same-user directory modifications
        // outside cooperating Litshop processes are not an OS sandbox.
        verify_resume_file(&self.lock_path, &self.lock)?;
        absent(&self.path)
    }
}
fn absent(path: &Path) -> Result<()> {
    ensure!(matches!(fs::symlink_metadata(path), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound),
        "restore destination already exists; staging retained");
    Ok(())
}

/// Unlike `std::fs::rename`, this can never replace an existing empty
/// directory if another process occupies the target between check and commit.
/// Fail closed where the filesystem lacks native no-replace publication.
pub(super) fn publish_directory(stage: &Path, destination: &Path) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let src = CString::new(stage.as_os_str().as_bytes())?;
        let dst = CString::new(destination.as_os_str().as_bytes())?;
        #[cfg(target_os = "linux")]
        let code = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, src.as_ptr(), libc::AT_FDCWD, dst.as_ptr(), libc::RENAME_NOREPLACE) };
        #[cfg(target_os = "macos")]
        let code = unsafe { libc::renamex_np(src.as_ptr(), dst.as_ptr(), libc::RENAME_EXCL) };
        if code != 0 { return Err(std::io::Error::last_os_error().into()); }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let src: Vec<u16> = stage.as_os_str().encode_wide().chain(Some(0)).collect();
        let dst: Vec<u16> = destination.as_os_str().encode_wide().chain(Some(0)).collect();
        ensure!(!src[..src.len()-1].contains(&0) && !dst[..dst.len()-1].contains(&0), "invalid restore path");
        if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) } == 0 { return Err(std::io::Error::last_os_error().into()); }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    bail!("atomic no-replace directory publication unsupported on this platform")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_restore_lock_is_stable_across_aliases_and_releases_after_error() -> Result<()> {
        let td = tempfile::tempdir()?;
        let path = td.path().join("Restored.lit");
        let first = RestoreGuard::acquire(&path)?;
        assert!(RestoreGuard::acquire(&td.path().join(".").join("restored.lit")).is_err());
        #[cfg(unix)] {
            let alias = td.path().join("alias");
            std::os::unix::fs::symlink(td.path(), &alias)?;
            assert!(RestoreGuard::acquire(&alias.join("Restored.lit")).is_err());
        }
        let lock = first.lock_path.clone();
        let identity = identity(&first.lock)?;
        drop(first);
        let second = RestoreGuard::acquire(&path)?;
        assert_eq!(second.lock_path, lock);
        assert_eq!(current_identity(&lock)?, identity);
        Ok(())
    }
    #[test]
    fn local_restore_rejects_hardlinked_stage_and_lock_without_mutating_alias() -> Result<()> {
        let td = tempfile::tempdir()?;
        let original = td.path().join("keep.txt");
        fs::write(&original, b"keep")?;
        let alias = td.path().join("stage");
        fs::hard_link(&original, &alias)?;
        assert!(open_resume_file(&alias).is_err());
        let destination = td.path().join("new.lit");
        let guard = RestoreGuard::acquire(&destination)?;
        let lock_path = guard.lock_path.clone();
        drop(guard);
        fs::remove_file(&lock_path)?;
        fs::hard_link(&original, &lock_path)?;
        assert!(RestoreGuard::acquire(&destination).is_err());
        assert_eq!(fs::read(&original)?, b"keep");
        Ok(())
    }
    #[test]
    fn local_restore_refuses_replaced_or_linked_lock() -> Result<()> {
        let td = tempfile::tempdir()?;
        let destination = td.path().join("target");
        let guard = RestoreGuard::acquire(&destination)?;
        let lock = guard.lock_path.clone();
        #[cfg(unix)] {
            // Simulate uncoordinated external cleanup. An existing holder
            // must refuse publication through a replacement lock inode.
            fs::remove_file(&lock)?;
            fs::write(&lock, b"replacement")?;
            assert!(guard.verify().is_err());
            drop(guard);
            fs::remove_file(&lock)?;
            let other=td.path().join("other"); fs::write(&other,b"unchanged")?;
            std::os::unix::fs::symlink(&other,&lock)?;
            assert!(RestoreGuard::acquire(&destination).is_err());
            assert_eq!(fs::read(other)?, b"unchanged");
        }
        #[cfg(windows)] {
            // The retained lock handle disallows delete sharing.
            assert!(fs::remove_file(&lock).is_err());
            guard.verify()?;
        }
        Ok(())
    }
    #[test]
    fn local_restore_noreplace_preserves_existing_empty_directory() -> Result<()> {
        let td = tempfile::tempdir()?;
        let stage = td.path().join("stage");
        let destination = td.path().join("occupied");
        fs::create_dir(&stage)?;
        fs::write(stage.join("note"), b"candidate")?;
        fs::create_dir(&destination)?;
        assert!(publish_directory(&stage, &destination).is_err());
        assert_eq!(fs::read_dir(&destination)?.count(), 0);
        assert_eq!(fs::read(stage.join("note"))?, b"candidate");
        fs::remove_dir(&destination)?;
        publish_directory(&stage, &destination)?;
        assert_eq!(fs::read(destination.join("note"))?, b"candidate");
        Ok(())
    }
}
