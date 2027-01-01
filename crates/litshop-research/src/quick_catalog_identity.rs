//! Optional physical identity fence for the owner-only quick archive lane.
//! Ordinary catalog schema/APIs retain their prior behavior. Quick owners
//! fail closed if the actual local file cannot be pinned. Holding the file
//! prevents inode reuse; named path revalidation detects a replaced catalog.
//! This is not an OS sandbox against arbitrary same-user mutation.
use super::*;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct QuickCatalogBinding{path:PathBuf,file:Arc<fs::File>,identity:(u64,u64)}
impl QuickCatalogBinding{
    pub(super) fn capture(path:&Path)->Result<Self>{
        regular(path)?;
        let path=fs::canonicalize(path)?;
        let file=open_plain(&path)?;let identity=file_identity(&file)?;
        let binding=Self{path,file:Arc::new(file),identity};
        binding.verify()?;Ok(binding)
    }
    pub(crate) fn path(&self)->&Path{&self.path}
    pub(crate) fn same(&self,other:&Self)->bool{self.path==other.path&&self.identity==other.identity}
    pub(crate) fn verify(&self)->Result<()>{
        ensure!(fs::canonicalize(&self.path)?==self.path,"Quick archive catalog path changed");
        regular(&self.path)?;
        let named=open_plain(&self.path)?;
        ensure!(file_identity(&self.file)?==self.identity&&file_identity(&named)?==self.identity,
            "Quick archive catalog physical identity changed");
        Ok(())
    }
}
fn open_plain(path:&Path)->Result<fs::File>{
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC);}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);}
    Ok(options.open(path)?)
}
#[cfg(unix)]
fn file_identity(file:&fs::File)->Result<(u64,u64)>{
    use std::os::unix::fs::MetadataExt;
    let m=file.metadata()?;
    ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.nlink()==1,"Quick archive catalog not an ordinary unique file");
    Ok((m.dev(),m.ino()))
}
#[cfg(windows)]
fn file_identity(file:&fs::File)->Result<(u64,u64)>{
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{Foundation::HANDLE,Storage::FileSystem::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION,FILE_ATTRIBUTE_REPARSE_POINT}};
    let meta=file.metadata()?;
    let mut info=BY_HANDLE_FILE_INFORMATION::default();
    ensure!(meta.is_file()&&!meta.file_type().is_symlink()
        &&unsafe{GetFileInformationByHandle(file.as_raw_handle() as HANDLE,&mut info)}!=0
        &&info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT==0&&info.nNumberOfLinks==1,
        "Quick archive catalog native identity unavailable");
    Ok((info.dwVolumeSerialNumber as u64,((info.nFileIndexHigh as u64)<<32)|info.nFileIndexLow as u64))
}
#[cfg(not(any(unix,windows)))]
fn file_identity(_file:&fs::File)->Result<(u64,u64)>{anyhow::bail!("Quick archive physical identity unavailable")}
