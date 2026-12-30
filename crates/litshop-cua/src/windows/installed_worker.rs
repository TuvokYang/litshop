//! Owner/deployment-side native executable pin, not an Agent authority.
//! A digest from a trusted installer is required; this is not itself a
//! signed-package verifier or a guarantee about the Windows DLL loader.
use super::*;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_READ, VOLUME_NAME_GUID,
    },
};
const MAX_WORKER_BYTES: u64 = 64 * 1024 * 1024;

fn raw(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    volume: u32,
    index: u64,
}
fn identity(file: &File, directory: bool) -> Result<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        GetFileInformationByHandle(raw(file), &mut info)?;
    }
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
            && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0) == directory,
        "worker path is a reparse point or wrong object type"
    );
    if !directory {
        ensure!(
            info.nNumberOfLinks == 1 && file.metadata()?.is_file(),
            "worker must be a single-link regular file"
        );
    }
    let id = Identity {
        volume: info.dwVolumeSerialNumber,
        index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
    };
    ensure!(id.index != 0, "worker file identity unavailable");
    Ok(id)
}
fn open_pinned(path: &Path, directory: bool) -> Result<File> {
    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT.0;
    if directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS.0;
    }
    // Deny concurrent write/delete even for path ancestors. This may refuse
    // a busy or unsuitable owner installation; never weaken share flags.
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(flags)
        .open(path)?;
    identity(&file, directory)?;
    Ok(file)
}
fn volume_path(file: &File) -> Result<String> {
    let mut buffer = vec![0u16; 32768];
    let n = unsafe {
        GetFinalPathNameByHandleW(
            raw(file),
            &mut buffer,
            FILE_NAME_NORMALIZED | VOLUME_NAME_GUID,
        )
    } as usize;
    ensure!(
        n > 0 && n < buffer.len(),
        "worker final volume path unavailable"
    );
    let name = String::from_utf16(&buffer[..n])?;
    ensure!(
        name.starts_with(r"\\?\Volume{") && !name.contains('\0'),
        "worker requires a stable local volume GUID route"
    );
    Ok(name)
}
fn file_digest(file: &File) -> Result<String> {
    let mut stream = file.try_clone()?;
    let size = stream.metadata()?.len();
    ensure!(
        size >= 96 && size <= MAX_WORKER_BYTES,
        "worker executable size outside bounds"
    );
    stream.seek(SeekFrom::Start(0))?;
    let mut dos = [0u8; 64];
    stream.read_exact(&mut dos)?;
    ensure!(&dos[..2] == b"MZ", "worker is not a native PE executable");
    let offset = u32::from_le_bytes(dos[60..64].try_into()?) as u64;
    ensure!(
        offset >= 64 && offset <= 1024 * 1024 && offset + 26 <= size,
        "worker PE header outside bounds"
    );
    stream.seek(SeekFrom::Start(offset))?;
    let mut pe = [0u8; 26];
    stream.read_exact(&mut pe)?;
    ensure!(
        &pe[..4] == b"PE\0\0"
            && u16::from_le_bytes(pe[4..6].try_into()?) == 0x8664
            && u16::from_le_bytes(pe[22..24].try_into()?) & 0x2002 == 0x0002
            && u16::from_le_bytes(pe[24..26].try_into()?) == 0x20b,
        "worker requires a native Windows x64 PE executable"
    );
    stream.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut read = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        ensure!(
            read <= MAX_WORKER_BYTES,
            "worker executable exceeded digest bound"
        );
        hash.update(&buffer[..n]);
    }
    ensure!(
        read == size && stream.metadata()?.len() == size,
        "worker executable size changed"
    );
    Ok(format!("{:x}", hash.finalize()))
}

/// Non-serializable exact pinned worker. The digest must come from an
/// independently trusted installer/owned fixture, never worker or Agent input.
/// Product installation and native loader acceptance remain separate gates.
pub struct InstalledWorker {
    launch_path: PathBuf,
    executable: Mutex<File>,
    file_id: Identity,
    sha: String,
    _directories: Vec<File>,
}
impl InstalledWorker {
    pub fn pin_reviewed(path: &Path, trusted_sha256: &str) -> Result<Self> {
        ensure!(
            trusted_sha256.len() == 64
                && trusted_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "trusted worker SHA-256 required"
        );
        let spelling = path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("worker path is not valid Unicode"))?;
        let components = install_segments(spelling)?;
        let mut path = PathBuf::from(&spelling[..3]);
        let root = open_pinned(&path, true)?;
        let root_id = identity(&root, true)?;
        let volume = volume_path(&root)?;
        ensure!(
            volume.ends_with("}\\") && volume.matches('\\').count() == 4,
            "worker root did not resolve to a volume root"
        );
        let mut directories = vec![root];
        let mut final_name = volume.clone();
        for segment in &components[..components.len() - 1] {
            path.push(segment);
            final_name.push_str(segment);
            let dir = open_pinned(&path, true)?;
            ensure!(
                identity(&dir, true)?.volume == root_id.volume && volume_path(&dir)? == final_name,
                "worker path changed volume or used an alias"
            );
            directories.push(dir);
            final_name.push('\\');
        }
        let basename = components.last().unwrap();
        path.push(basename);
        final_name.push_str(basename);
        let executable = open_pinned(&path, false)?;
        let file_id = identity(&executable, false)?;
        ensure!(
            file_id.volume == root_id.volume && volume_path(&executable)? == final_name,
            "worker final path used an alias or changed volume"
        );
        ensure!(
            file_digest(&executable)? == trusted_sha256,
            "worker executable digest mismatch"
        );
        let installed = Self {
            launch_path: PathBuf::from(final_name),
            executable: Mutex::new(executable),
            file_id,
            sha: trusted_sha256.to_owned(),
            _directories: directories,
        };
        installed.verify()?;
        Ok(installed)
    }
    pub(super) fn verify(&self) -> Result<()> {
        let executable = self
            .executable
            .lock()
            .map_err(|_| anyhow::anyhow!("pinned worker verification unavailable"))?;
        ensure!(
            identity(&executable, false)? == self.file_id && file_digest(&executable)? == self.sha,
            "pinned worker bytes or identity changed"
        );
        // Launch the verified stable volume-GUID path, not the mutable DOS
        // drive-letter namespace originally presented by the owner.
        let opened = open_pinned(&self.launch_path, false)?;
        ensure!(
            identity(&opened, false)? == self.file_id
                && volume_path(&opened)? == self.launch_path.to_str().unwrap_or_default(),
            "worker launch path no longer names the pinned file"
        );
        Ok(())
    }
    pub(super) fn launch_path(&self) -> &Path {
        &self.launch_path
    }
}
