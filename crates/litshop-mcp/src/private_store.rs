//! Authorization state is device-local. Validate database and SQLite sidecars
//! before opening, and again after SQLite establishes its durable journal. A
//! hostile process running as the same OS user is outside this ACL boundary.
use super::*;
use std::fs;

pub(crate) fn create_private_base(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut b=fs::DirBuilder::new();
        b.recursive(true).mode(0o700).create(path)?;
    }
    #[cfg(windows)]
    windows::create_base(path)?;
    #[cfg(not(any(unix,windows)))]
    fs::create_dir_all(path)?;
    validate_private(path,true)
}

pub(crate) fn validate_private(path:&Path, directory:bool)->Result<()> {
    let m=fs::symlink_metadata(path)?;
    if m.file_type().is_symlink() || if directory { !m.is_dir() } else { !m.is_file() } {
        bail!("authorization store path is linked or has unexpected type");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.uid()!=unsafe{libc::geteuid()} || m.mode()&0o077!=0 || (!directory && m.nlink()!=1) {
            bail!("authorization store path must be private, user-owned and not hardlinked");
        }
    }
    #[cfg(windows)]
    windows::validate(path,&m,directory)?;
    #[cfg(not(any(unix,windows)))]
    bail!("authorization store privacy validation unavailable on this platform");
    Ok(())
}

/// WAL shared memory is only supported for a local single-host store. Reject
/// known remote/FUSE mount classes rather than silently selecting unsafe WAL.
pub(crate) fn validate_local_filesystem(path:&Path)->Result<()> {
    #[cfg(target_os="linux")]
    {
        use std::{ffi::CString,os::unix::ffi::OsStrExt};
        let name=CString::new(path.as_os_str().as_bytes())?;
        let mut info=std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe{libc::statfs(name.as_ptr(),info.as_mut_ptr())}!=0{
            return Err(std::io::Error::last_os_error().into());
        }
        let magic=unsafe{info.assume_init().f_type} as u64 & 0xffff_ffff;
        if remote_linux_fs(magic){bail!("authorization WAL store must be on a device-local filesystem (remote/FUSE mount rejected)");}
    }
    #[cfg(windows)]
    windows::validate_local_filesystem(path)?;
    #[cfg(not(any(target_os="linux",windows)))]
    let _=path; // explicit caller contract: no network/synced authorization store
    Ok(())
}
#[cfg(target_os="linux")]
fn remote_linux_fs(magic:u64)->bool{
    matches!(magic,0x00006969|0xff534d42|0xfe534d42|0x65735546|0x01021997|0x5346414f|0x00c36400|0x564c)
}
fn sidecar(path:&Path,suffix:&str)->PathBuf {
    let mut name=path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}
pub(crate) fn validate_db_files(path:&Path)->Result<()> {
    validate_private(path,false)?;
    for suffix in ["-wal","-shm","-journal"] {
        let p=sidecar(path,suffix);
        match fs::symlink_metadata(&p) {
            Ok(_) => validate_private(&p,false)?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{ffi::c_void,os::windows::{ffi::OsStrExt,fs::MetadataExt,io::AsRawHandle},ptr::{null_mut,addr_of}};
    use windows_sys::Win32::{
        Foundation::{CloseHandle,LocalFree,HANDLE,GetLastError,ERROR_ALREADY_EXISTS},
        Security::{GetTokenInformation,TokenUser,TOKEN_USER,TOKEN_QUERY,PSID,ACL,ACE_HEADER,ACCESS_ALLOWED_ACE,IsValidAcl,IsValidSid,EqualSid,IsWellKnownSid,WinLocalSystemSid,WinBuiltinAdministratorsSid,WinCreatorOwnerSid,GetAce,INHERIT_ONLY_ACE,SECURITY_ATTRIBUTES,DACL_SECURITY_INFORMATION,OWNER_SECURITY_INFORMATION},
        Security::Authorization::{GetNamedSecurityInfoW,SE_FILE_OBJECT,ConvertSidToStringSidW,ConvertStringSecurityDescriptorToSecurityDescriptorW,SDDL_REVISION_1},
        System::{Threading::{OpenProcessToken,GetCurrentProcess},SystemServices::{ACCESS_ALLOWED_ACE_TYPE,ACCESS_DENIED_ACE_TYPE}},
        Storage::FileSystem::{CreateDirectoryW,GetVolumePathNameW,GetDriveTypeW,GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION,FILE_ATTRIBUTE_REPARSE_POINT},
    };
    struct Handle(HANDLE);
    impl Drop for Handle {fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
    struct Local(*mut c_void);
    impl Drop for Local{fn drop(&mut self){unsafe{LocalFree(self.0);}}}
    fn trusted(sid:PSID,user:PSID)->bool{
        unsafe{!sid.is_null()&&IsValidSid(sid)!=0&&(EqualSid(sid,user)!=0||IsWellKnownSid(sid,WinLocalSystemSid)!=0||IsWellKnownSid(sid,WinBuiltinAdministratorsSid)!=0)}
    }
    struct Identity{_token:Handle,buffer:Vec<u64>}
    impl Identity{
        fn current()->Result<Self>{
            let mut token=null_mut();
        if unsafe{OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut token)}==0{bail!("cannot identify authorization store user");}
        let token=Handle(token);
        let mut needed=0u32;
        unsafe{GetTokenInformation(token.0,TokenUser,null_mut(),0,&mut needed);}
        if needed==0||needed>65536 {bail!("invalid Windows token user descriptor");}
        let mut buffer=vec![0u64;((needed as usize)+7)/8];
        if unsafe{GetTokenInformation(token.0,TokenUser,buffer.as_mut_ptr().cast(),needed,&mut needed)}==0{bail!("cannot read Windows token user");}
        let user=unsafe{(*(buffer.as_ptr().cast::<TOKEN_USER>())).User.Sid};
        if user.is_null()||unsafe{IsValidSid(user)}==0{bail!("invalid Windows token user SID");}
        Ok(Self{_token:token,buffer})
        }
        fn user(&self)->PSID{unsafe{(*(self.buffer.as_ptr().cast::<TOKEN_USER>())).User.Sid}}
    }
    pub(super) fn create_base(path:&Path)->Result<()>{
        match fs::symlink_metadata(path){
            Ok(_)=>return Ok(()),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
        let parent=path.parent().context("authorization store parent missing")?;
        fs::create_dir_all(parent)?;
        let identity=Identity::current()?;
        let mut sid_text:*mut u16=null_mut();
        if unsafe{ConvertSidToStringSidW(identity.user(),&mut sid_text)}==0||sid_text.is_null(){bail!("cannot encode Windows user SID");}
        let _sid_guard=Local(sid_text.cast());
        let count=(0..256usize).find(|n|unsafe{*sid_text.add(*n)}==0).context("Windows SID text exceeds budget")?;
        let user=String::from_utf16(unsafe{std::slice::from_raw_parts(sid_text,count)})?;
        // New leaf is created with a protected inherited-private DACL, not
        // temporarily world-readable then fixed. Never rewrite existing ACLs.
        let sddl=format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{user})");
        let wide_sddl=sddl.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let mut descriptor=null_mut();
        if unsafe{ConvertStringSecurityDescriptorToSecurityDescriptorW(wide_sddl.as_ptr(),SDDL_REVISION_1,&mut descriptor,null_mut())}==0{
            bail!("cannot create private authorization store DACL");
        }
        let _descriptor=Local(descriptor);
        let attrs=SECURITY_ATTRIBUTES{nLength:std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,lpSecurityDescriptor:descriptor,bInheritHandle:0};
        let wide=path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
        if unsafe{CreateDirectoryW(wide.as_ptr(),&attrs)}==0&&unsafe{GetLastError()}!=ERROR_ALREADY_EXISTS{
            bail!("cannot create private authorization store directory");
        }
        Ok(())
    }
    pub(super) fn validate_local_filesystem(path:&Path)->Result<()>{
        const DRIVE_REMOVABLE:u32=2;
        const DRIVE_FIXED:u32=3;
        const DRIVE_RAMDISK:u32=6;
        let wide=path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
        let mut volume=vec![0u16;32768];
        if unsafe{GetVolumePathNameW(wide.as_ptr(),volume.as_mut_ptr(),volume.len() as u32)}==0{
            bail!("cannot identify local authorization WAL volume");
        }
        let drive=unsafe{GetDriveTypeW(volume.as_ptr())};
        if !matches!(drive,DRIVE_REMOVABLE|DRIVE_FIXED|DRIVE_RAMDISK){
            bail!("authorization WAL store must use a local device volume");
        }
        Ok(())
    }
    pub(super) fn validate(path:&Path,m:&fs::Metadata,directory:bool)->Result<()>{
        if m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT!=0 {bail!("authorization store reparse point forbidden");}
        if !directory {
            let f=fs::File::open(path)?;
            let mut info=BY_HANDLE_FILE_INFORMATION::default();
            if unsafe{GetFileInformationByHandle(f.as_raw_handle() as HANDLE,&mut info)}==0 || info.nNumberOfLinks!=1
                || info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT!=0 {
                bail!("authorization store file identity or hardlink validation failed");
            }
        }
        let identity=Identity::current()?;
        let user=identity.user();
        let wide=path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
        let mut owner:PSID=null_mut();
        let mut dacl:*mut ACL=null_mut();
        let mut descriptor=null_mut();
        let rc=unsafe{GetNamedSecurityInfoW(wide.as_ptr(),SE_FILE_OBJECT,OWNER_SECURITY_INFORMATION|DACL_SECURITY_INFORMATION,&mut owner,null_mut(),&mut dacl,null_mut(),&mut descriptor)};
        let _descriptor=Local(descriptor);
        if rc!=0||!trusted(owner,user)||dacl.is_null()||unsafe{IsValidAcl(dacl)}==0{
            bail!("authorization store owner or private DACL validation failed");
        }
        let count=unsafe{(*dacl).AceCount};
        for i in 0..count {
            let mut ace:*mut c_void=null_mut();
            if unsafe{GetAce(dacl,i as u32,&mut ace)}==0||ace.is_null(){bail!("invalid authorization DACL ACE");}
            let header=unsafe{&*ace.cast::<ACE_HEADER>()};
            match header.AceType as u32 {
                ACCESS_DENIED_ACE_TYPE=>{},
                ACCESS_ALLOWED_ACE_TYPE=>{
                    let entry=ace.cast::<ACCESS_ALLOWED_ACE>();
                    let sid=unsafe{addr_of!((*entry).SidStart)} as PSID;
                    // ACE header/mask (8 bytes), followed by SID header (8) and subauthorities.
                    if header.AceSize<16 {bail!("invalid authorization DACL SID");}
                    let sub_count=unsafe{*(sid.cast::<u8>().add(1))} as usize;
                    if 16usize+sub_count*4>header.AceSize as usize||unsafe{IsValidSid(sid)}==0 {bail!("invalid authorization DACL SID length");}
                    let mask=unsafe{(*entry).Mask};
                    let creator=directory && (header.AceFlags as u32 & INHERIT_ONLY_ACE)!=0 &&
                        unsafe{IsWellKnownSid(sid,WinCreatorOwnerSid)}!=0;
                    if mask!=0&&!trusted(sid,user)&&!creator{bail!("authorization store DACL grants access outside current user / system administrators");}
                }
                // Unknown/object/callback ACE semantics are not assumed private.
                _=>bail!("unsupported authorization store DACL ACE type"),
            }
        }
        Ok(())
    }
}
