//! Read-only directory-relative metadata. No traversal of a link or mount
//! boundary inside an already selected root. Executable symlinks are only
//! inspected as link objects; target payload is never read.
use anyhow::{ensure,Context,Result};
use std::{ffi::{CStr,CString,OsStr},fs::File,io::{self,Read},os::{fd::{AsRawFd,FromRawFd},unix::{ffi::OsStrExt,fs::MetadataExt}},path::{Component,Path}};
pub(super) struct Dir(File);
fn c(name:&OsStr)->Result<CString>{
    let b=name.as_bytes();ensure!(!b.is_empty()&&b!=b"."&&b!=b".."&&!b.contains(&b'/'),"Invalid metadata component");Ok(CString::new(b)?)
}
fn open_child(parent:&File,name:&OsStr,flags:i32,confined:bool)->io::Result<File>{
    let name=c(name).map_err(io::Error::other)?;
    // A registered absolute root can intentionally be on another volume.
    // Nested lookups on Linux reject every mount crossing, including bind
    // mounts sharing a device ID. Older kernels without openat2 fail closed.
    #[cfg(target_os="linux")]
    let fd=if confined{
        #[repr(C)]struct How{flags:u64,mode:u64,resolve:u64}
        let how=How{flags:(flags|libc::O_CLOEXEC|libc::O_NOFOLLOW|libc::O_NONBLOCK) as u64,mode:0,resolve:0x01|0x02|0x04|0x08};
        unsafe{libc::syscall(libc::SYS_openat2,parent.as_raw_fd(),name.as_ptr(),&how,std::mem::size_of::<How>()) as i32}
    }else{unsafe{libc::openat(parent.as_raw_fd(),name.as_ptr(),flags|libc::O_CLOEXEC|libc::O_NOFOLLOW|libc::O_NONBLOCK)}};
    #[cfg(not(target_os="linux"))]
    let fd=unsafe{libc::openat(parent.as_raw_fd(),name.as_ptr(),flags|libc::O_CLOEXEC|libc::O_NOFOLLOW|libc::O_NONBLOCK)};
    if fd<0{return Err(io::Error::last_os_error())}
    let file=unsafe{File::from_raw_fd(fd)};
    if confined&&file.metadata()?.dev()!=parent.metadata()?.dev(){return Err(io::Error::other("Metadata volume boundary"))}
    Ok(file)
}
impl Dir{
    pub(super) fn open(path:&Path)->Result<Self>{
        ensure!(path.is_absolute(),"Explicit absolute metadata root required");
        let mut root=File::open("/")?;let mut depth=0;
        for part in path.components(){match part{
            Component::RootDir=>{},Component::Normal(name)=>{depth+=1;ensure!(depth<=64,"Metadata root depth exceeded");root=open_child(&root,name,libc::O_RDONLY|libc::O_DIRECTORY,false)?;},
            _=>anyhow::bail!("Invalid metadata root"),
        }}
        ensure!(depth>0,"Filesystem root not a metadata root");Ok(Self(root))
    }
    pub(super) fn child(&self,name:&str)->Result<Option<Self>>{
        match open_child(&self.0,OsStr::new(name),libc::O_RDONLY|libc::O_DIRECTORY,true){
            Ok(f)=>Ok(Some(Self(f))),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.into()),
        }
    }
    pub(super) fn small_file(&self,name:&str,max:usize)->Result<Option<Vec<u8>>>{
        let mut f=match open_child(&self.0,OsStr::new(name),libc::O_RDONLY,true){
            Ok(f)=>f,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into()),
        };
        let m=f.metadata()?;
        ensure!(m.is_file()&&m.nlink()==1&&m.len()<=max as u64,"Unsafe metadata read");
        let mut data=Vec::new();f.by_ref().take(max as u64+1).read_to_end(&mut data)?;
        let now=f.metadata()?;
        ensure!(data.len()<=max&&data.len() as u64==m.len()&&now.len()==m.len()&&now.mtime()==m.mtime()&&now.mtime_nsec()==m.mtime_nsec()&&now.ctime()==m.ctime()&&now.ctime_nsec()==m.ctime_nsec(),"Metadata file changed");
        Ok(Some(data))
    }
    pub(super) fn owner_config_file(&self,name:&str,max:usize)->Result<Option<Vec<u8>>>{
        let dir=self.0.metadata()?;
        let owner=unsafe{libc::geteuid()};
        ensure!(dir.uid()==owner&&dir.mode()&0o022==0,"Device metadata registry is not owner-managed");
        let f=match open_child(&self.0,OsStr::new(name),libc::O_RDONLY,true){
            Ok(f)=>f,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into()),
        };
        let m=f.metadata()?;
        ensure!(m.uid()==owner&&m.mode()&0o022==0&&m.is_file()&&m.nlink()==1&&m.len()<=max as u64,"Device metadata registry is not owner-managed");
        let mut data=Vec::new();let mut f=f;f.by_ref().take(max as u64+1).read_to_end(&mut data)?;
        let now=f.metadata()?;
        ensure!(data.len()<=max&&data.len() as u64==m.len()&&now.len()==m.len()&&now.ctime()==m.ctime()&&now.ctime_nsec()==m.ctime_nsec(),"Device metadata registry changed");
        Ok(Some(data))
    }
    pub(super) fn entry(&self,name:&str)->Result<Option<&'static str>>{
        let name=c(OsStr::new(name))?;let mut m=std::mem::MaybeUninit::<libc::stat>::uninit();
        let r=unsafe{libc::fstatat(self.0.as_raw_fd(),name.as_ptr(),m.as_mut_ptr(),libc::AT_SYMLINK_NOFOLLOW)};
        if r!=0{
            let e=io::Error::last_os_error();if e.kind()==io::ErrorKind::NotFound{return Ok(None)}return Err(e.into())
        }
        let m=unsafe{m.assume_init()};
        Ok(match m.st_mode&libc::S_IFMT{libc::S_IFREG=>Some("file"),libc::S_IFLNK=>Some("link_unresolved"),_=>None})
    }
    /// Only needed for the fixed system Python symlink. Never open the
    /// returned target as a path; caller checks a single conventional name.
    pub(super) fn link_name(&self,name:&str)->Result<Option<String>>{
        let name=c(OsStr::new(name))?;let mut buf=[0u8;256];
        let n=unsafe{libc::readlinkat(self.0.as_raw_fd(),name.as_ptr(),buf.as_mut_ptr().cast(),buf.len())};
        if n<0{return Ok(None)}
        ensure!((n as usize)<buf.len(),"Metadata link too long");
        let s=std::str::from_utf8(&buf[..n as usize])?;
        if s.contains('/')||s=="."||s==".."{return Ok(None)}Ok(Some(s.to_owned()))
    }
    pub(super) fn names(&self,max:usize)->Result<Vec<String>>{
        let fd=unsafe{libc::fcntl(self.0.as_raw_fd(),libc::F_DUPFD_CLOEXEC,0)};
        if fd<0{return Err(io::Error::last_os_error().into())}
        let d=unsafe{libc::fdopendir(fd)};
        if d.is_null(){unsafe{libc::close(fd)};return Err(io::Error::last_os_error().into())}
        struct Listing(*mut libc::DIR);impl Drop for Listing{fn drop(&mut self){unsafe{libc::closedir(self.0)};}}
        let d=Listing(d);unsafe{libc::rewinddir(d.0)};
        let mut names=Vec::new();
        loop{
            let errno=errno_ptr();
            unsafe{*errno=0};
            let p=unsafe{libc::readdir(d.0)};
            if p.is_null(){ensure!(unsafe{*errno}==0,"Directory metadata enumeration failed");break}
            let raw=unsafe{CStr::from_ptr((*p).d_name.as_ptr())}.to_bytes();
            if raw==b"."||raw==b".."{continue}
            ensure!(names.len()<max,"Directory metadata scan limit");
            let name=std::str::from_utf8(raw).context("Environment metadata name unavailable")?;
            names.push(name.to_owned());
        }
        names.sort();Ok(names)
    }
}
#[cfg(any(target_os="linux",target_os="android"))] fn errno_ptr()->*mut libc::c_int{unsafe{libc::__errno_location()}}
#[cfg(any(target_os="macos",target_os="ios",target_os="freebsd",target_os="dragonfly"))] fn errno_ptr()->*mut libc::c_int{unsafe{libc::__error()}}
