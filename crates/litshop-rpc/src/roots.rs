use anyhow::{ensure, Result};
use std::{
    fs::{self, Metadata},
    path::{Component, Path, PathBuf},
};
#[derive(Clone, PartialEq, Eq)]
struct Identity(u64, u64);
fn plain(m: &Metadata) -> bool {
    if m.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}
#[cfg(unix)]
fn identity(path: &Path, dir: bool) -> Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path)?;
    ensure!(
        plain(&m)
            && if dir {
                m.is_dir()
            } else {
                m.is_file() && m.nlink() == 1
            },
        "Invalid storage object"
    );
    Ok(Identity(m.dev(), m.ino()))
}
#[cfg(windows)]
fn identity(path: &Path, dir: bool) -> Result<Identity> {
    use std::{
        mem::MaybeUninit,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let m = fs::symlink_metadata(path)?;
    ensure!(
        plain(&m) && if dir { m.is_dir() } else { m.is_file() },
        "Invalid storage object"
    );
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            FILE_FLAG_OPEN_REPARSE_POINT | if dir { FILE_FLAG_BACKUP_SEMANTICS } else { 0 },
        )
        .open(path)?;
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    ensure!(
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } != 0,
        "Storage identity unavailable"
    );
    let info = unsafe { info.assume_init() };
    ensure!(
        info.dwFileAttributes & 0x400 == 0 && (dir || info.nNumberOfLinks == 1),
        "Invalid storage object"
    );
    Ok(Identity(
        info.dwVolumeSerialNumber.into(),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}
#[cfg(not(any(unix, windows)))]
fn identity(_: &Path, _: bool) -> Result<Identity> {
    anyhow::bail!("Storage identity unsupported")
}

#[cfg(unix)]
fn plain_handle_identity(file:&fs::File,dir:bool)->Result<Identity>{
    use std::os::unix::fs::MetadataExt;let m=file.metadata()?;
    ensure!(plain(&m)&&if dir{m.is_dir()}else{m.is_file()&&m.nlink()==1},"Invalid owned storage handle");Ok(Identity(m.dev(),m.ino()))
}
#[cfg(windows)]
fn plain_handle_identity(file:&fs::File,dir:bool)->Result<Identity>{
    use std::{mem::MaybeUninit,os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION};
    let m=file.metadata()?;ensure!(plain(&m)&&if dir{m.is_dir()}else{m.is_file()},"Invalid owned storage handle");
    let mut info=MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    ensure!(unsafe{GetFileInformationByHandle(file.as_raw_handle(),info.as_mut_ptr())}!=0,"Storage identity unavailable");
    let info=unsafe{info.assume_init()};ensure!(info.dwFileAttributes&0x400==0&&(dir||info.nNumberOfLinks==1),"Invalid owned storage handle");
    Ok(Identity(info.dwVolumeSerialNumber.into(),(u64::from(info.nFileIndexHigh)<<32)|u64::from(info.nFileIndexLow)))
}
#[cfg(not(any(unix,windows)))]
fn plain_handle_identity(_: &fs::File,_:bool)->Result<Identity>{anyhow::bail!("Storage identity unsupported")}
fn clear_ancestors(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && !path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir)),
        "Storage root must be an absolute local directory"
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        ensure!(
            matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
            "Storage root must be a local drive"
        );
    }
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() || !ancestor.is_absolute() {
            continue;
        }
        identity(ancestor, true)?;
    }
    Ok(())
}
/// Retain identity for this owner-reviewed directory for the connection. No
/// dynamic root strings are accepted from a remote method. Revalidate before
/// and after dispatch. This is not a hostile concurrent-filesystem sandbox.
#[derive(Clone,PartialEq,Eq)]
pub(crate) struct RootBinding {
    path: PathBuf,
    id: Identity,
}
impl RootBinding {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        clear_ancestors(path)?;
        let original = identity(path, true)?;
        let path = path.canonicalize()?;
        clear_ancestors(&path)?;
        let id = identity(&path, true)?;
        ensure!(id == original, "Storage root changed");
        Ok(Self { path, id })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn verify(&self) -> Result<()> {
        clear_ancestors(&self.path)?;
        ensure!(
            identity(&self.path, true)? == self.id,
            "Storage root changed; restart reviewed daemon"
        );
        Ok(())
    }
    /// Read-only lifetime pin for a retained native root witness. Holding
    /// the exact physical directory handle prevents recycling its identity
    /// while the witness is live. This is not a traversal or write handle;
    /// all future reads still go through the ordinary reviewed root checks.
    pub(crate) fn hold_directory_identity(&self)->Result<fs::File>{
        self.verify()?;
        let mut options=fs::OpenOptions::new();options.read(true);
        #[cfg(windows)]{
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS,FILE_FLAG_OPEN_REPARSE_POINT};
            options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let handle=options.open(&self.path)?;
        ensure!(plain_handle_identity(&handle,true)?==self.id,"Reviewed directory identity changed");
        self.verify()?;
        Ok(handle)
    }
    /// Fixed child selected by trusted Rust code only, never an RPC path.
    /// Atomic registry replacement is permitted, not symlink/reparse/hardlink aliases.
    pub(crate) fn verify_optional_plain_file(&self,name:&str)->Result<()> {
        self.verify()?;
        ensure!(!name.is_empty()&&!name.contains(['/', '\\'])&&name!="."&&name!="..","Invalid control filename");
        let path=self.path.join(name);
        match fs::symlink_metadata(&path){
            Ok(_)=>{identity(&path,false)?;},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
        Ok(())
    }
    /// Trusted fixed copy filename and held generated handle only, never
    /// a caller path. Validate the on-disk object rather than trusting a name.
    pub(crate) fn verify_plain_handle(&self,name:&str,file:&fs::File)->Result<()>{
        self.verify()?;ensure!(!name.is_empty()&&!name.contains(['/', '\\'])&&name!="."&&name!="..","Invalid fixed display filename");
        ensure!(plain_handle_identity(file,false)?==identity(&self.path.join(name),false)?,"Owned display copy changed");
        self.verify()
    }
    pub(crate) fn verify_projection(&self) -> Result<()> {
        self.verify()?;
        identity(&self.path.join("units"), true)?;
        identity(&self.path.join("library.sqlite"), false)?;
        for suffix in ["library.sqlite-wal", "library.sqlite-shm"] {
            let path = self.path.join(suffix);
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    identity(&path, false)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    /// Additional writer-control checks. Existing storage controls cannot be
    /// symlink/reparse aliases. Core retains the lifetime writer lock.
    pub(crate) fn verify_write(&self) -> Result<()> {
        self.verify_projection()?;
        identity(&self.path.join("staging"), true)?;
        for (name, dir) in [
            (".writer.lock", false),
            ("metadata-ingest", true),
            ("metadata-edit-batches", true),
        ] {
            let path = self.path.join(name);
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    identity(&path, dir)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

/// Retained identity of authority and writer control paths. If an external
/// process replaces the lock file or top-level unit/staging directory, the
/// old daemon does not continue mutating a disconnected location.
pub(crate) struct WriterProof {
    lock: Identity,
    units: Identity,
    staging: Identity,
}
impl WriterProof {
    pub(crate) fn capture(root: &RootBinding) -> Result<Self> {
        root.verify_write()?;
        Ok(Self {
            lock: identity(&root.path.join(".writer.lock"), false)?,
            units: identity(&root.path.join("units"), true)?,
            staging: identity(&root.path.join("staging"), true)?,
        })
    }
    pub(crate) fn verify(&self, root: &RootBinding) -> Result<()> {
        root.verify_write()?;
        ensure!(
            self.lock == identity(&root.path.join(".writer.lock"), false)?
                && self.units == identity(&root.path.join("units"), true)?
                && self.staging == identity(&root.path.join("staging"), true)?,
            "Metadata writer authority changed"
        );
        Ok(())
    }
}
