//! Windows backend: local fixed NTFS only. Each name lookup is a *single
//! component* relative to a held directory handle; never concatenate paths for
//! file I/O. Ancestors remain pinned without FILE_SHARE_DELETE. Reject
//! reparses, short-name aliases, alternate streams, non-private ACLs and hard
//! links. Mutations use the exact exclusive file handle verified by digest.
//! Replacements have two no-replace moves: the prior file is retained first,
//! then the new file is published. Failure leaves a discoverable intent.
//! Flush errors are fatal, never converted to success. This does not assert
//! that a particular controller honors power-loss durability.
use super::*;
use anyhow::{anyhow, Context};
use std::{
    ffi::c_void,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    mem::{offset_of, size_of, MaybeUninit},
    os::windows::io::{AsRawHandle, FromRawHandle},
    path::{Component, Prefix},
    ptr::{null, null_mut},
    sync::{Arc, Mutex},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, HANDLE, INVALID_HANDLE_VALUE},
    Security::{
        self as sec,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
    },
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const MAX_RECORD: usize = 16 * 1024;
const MAX_SCAN: usize = 8192;
const MAX_TRANSACTION_SCAN: usize = 65_536;
const LOCK: &str = "lease.lock";
const PROJECT: &str = "project.json";
const TXNS: &str = "transactions";
const INTENT: &str = "intent.json";
const COMMITTED: &str = "committed.json";
const CONTENT: &str = "content";
const STAGED: &str = "new-content";
const DRIVE_FIXED: u32 = 3;
const OBJ_DONT_REPARSE: u32 = 0x1000;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const FILE_OPEN: u32 = 1;
const FILE_CREATE: u32 = 2;
const FILE_DIRECTORY_FILE: u32 = 1;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_WRITE_THROUGH: u32 = 2;
const FILE_OPEN_REPARSE_POINT: u32 = 0x00200000;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}
#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: HANDLE,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_qos: *mut c_void,
}
#[repr(C)]
struct IoStatusBlock {
    status_or_pointer: usize,
    information: usize,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtCreateFile(
        file: *mut HANDLE,
        access: u32,
        attributes: *mut ObjectAttributes,
        status: *mut IoStatusBlock,
        allocation_size: *const i64,
        file_attributes: u32,
        share: u32,
        disposition: u32,
        options: u32,
        ea_buffer: *const c_void,
        ea_length: u32,
    ) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}

fn raw(f: &File) -> HANDLE {
    f.as_raw_handle()
}
fn win_ok(v: i32) -> io::Result<()> {
    if v == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn query<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
    let mut out = MaybeUninit::<T>::zeroed();
    win_ok(unsafe {
        GetFileInformationByHandleEx(
            raw(file),
            class,
            out.as_mut_ptr().cast(),
            size_of::<T>() as u32,
        )
    })?;
    Ok(unsafe { out.assume_init() })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity {
    volume: u64,
    file: [u8; 16],
}
fn identity(file: &File) -> Result<Identity> {
    let id: FILE_ID_INFO = query(file, FileIdInfo)?;
    ensure!(
        id.FileId.Identifier != [0; 16],
        "workspace file identity unavailable"
    );
    Ok(Identity {
        volume: id.VolumeSerialNumber,
        file: id.FileId.Identifier,
    })
}
fn plain(file: &File, directory: bool) -> Result<FILE_STANDARD_INFO> {
    ensure!(
        unsafe { GetFileType(raw(file)) } == FILE_TYPE_DISK,
        "workspace requires an ordinary disk object"
    );
    let tag: FILE_ATTRIBUTE_TAG_INFO = query(file, FileAttributeTagInfo)?;
    let standard: FILE_STANDARD_INFO = query(file, FileStandardInfo)?;
    ensure!(
        tag.FileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) == 0
            && tag.ReparseTag == 0
            && !standard.DeletePending
            && standard.Directory == directory
            && (tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) == directory,
        "unsafe workspace object (reparse, special, or wrong type)"
    );
    if !directory {
        ensure!(
            standard.NumberOfLinks == 1 && standard.EndOfFile >= 0,
            "unsafe workspace file (linked or invalid)"
        );
    }
    Ok(standard)
}
fn final_name(file: &File) -> Result<Vec<u16>> {
    let mut buf = vec![0u16; 32768];
    let n = unsafe {
        GetFinalPathNameByHandleW(
            raw(file),
            buf.as_mut_ptr(),
            buf.len() as u32,
            VOLUME_NAME_GUID | FILE_NAME_NORMALIZED,
        )
    };
    ensure!(
        n != 0 && (n as usize) < buf.len(),
        "normalized workspace object name unavailable"
    );
    buf.truncate(n as usize);
    Ok(buf)
}
fn check_name(file: &File, name: &str) -> Result<()> {
    let normalized = final_name(file)?;
    let last = normalized
        .rsplit(|ch| *ch == b'\\' as u16)
        .next()
        .unwrap_or_default();
    ensure!(
        last.eq(name.encode_utf16().collect::<Vec<_>>().as_slice()),
        "workspace name is an alias or case mismatch; use the actual name"
    );
    Ok(())
}

struct Token(HANDLE);
impl Drop for Token {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Descriptor(sec::PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0.cast());
        }
    }
}
fn user_sid() -> Result<Vec<u64>> {
    let mut token = null_mut();
    win_ok(unsafe { OpenProcessToken(GetCurrentProcess(), sec::TOKEN_QUERY, &mut token) })?;
    let token = Token(token);
    let mut needed = 0u32;
    unsafe {
        sec::GetTokenInformation(token.0, sec::TokenUser, null_mut(), 0, &mut needed);
    }
    ensure!(
        needed >= size_of::<sec::TOKEN_USER>() as u32 && needed <= 16 * 1024,
        "workspace user token is invalid"
    );
    let mut data = vec![0u64; (needed as usize + 7) / 8];
    win_ok(unsafe {
        sec::GetTokenInformation(
            token.0,
            sec::TokenUser,
            data.as_mut_ptr().cast(),
            (data.len() * 8) as u32,
            &mut needed,
        )
    })?;
    let token_user = unsafe { &*data.as_ptr().cast::<sec::TOKEN_USER>() };
    ensure!(
        unsafe { sec::IsValidSid(token_user.User.Sid) } != 0,
        "invalid user SID"
    );
    let len = unsafe { sec::GetLengthSid(token_user.User.Sid) } as usize;
    ensure!(
        (8..=sec::SECURITY_MAX_SID_SIZE as usize).contains(&len),
        "invalid SID length"
    );
    let mut sid = vec![0u64; (len + 7) / 8];
    win_ok(unsafe { sec::CopySid(len as u32, sid.as_mut_ptr().cast(), token_user.User.Sid) })?;
    Ok(sid)
}
fn equivalent(a: sec::PSID, b: sec::PSID) -> bool {
    unsafe {
        !a.is_null()
            && !b.is_null()
            && sec::IsValidSid(a) != 0
            && sec::IsValidSid(b) != 0
            && sec::EqualSid(a, b) != 0
    }
}
fn trusted_sid(sid: sec::PSID, user: sec::PSID) -> bool {
    if equivalent(sid, user) {
        return true;
    }
    for ty in [sec::WinLocalSystemSid, sec::WinBuiltinAdministratorsSid] {
        let mut data = [0u64; 9];
        let mut len = sec::SECURITY_MAX_SID_SIZE;
        if unsafe { sec::CreateWellKnownSid(ty, null_mut(), data.as_mut_ptr().cast(), &mut len) }
            != 0
            && equivalent(sid, data.as_mut_ptr().cast())
        {
            return true;
        }
    }
    false
}
// Strict private roots/descendants, no broad allow ACEs or unfamiliar ACL
// forms. Standard user, SYSTEM and builtin administrators may access.
// Administrators and the same user are outside the security boundary.
fn private_acl(file: &File) -> Result<()> {
    let mut user = user_sid()?;
    let user = user.as_mut_ptr().cast();
    let mut owner = null_mut();
    let mut dacl = null_mut();
    let mut desc = null_mut();
    let code = unsafe {
        GetSecurityInfo(
            raw(file),
            SE_FILE_OBJECT,
            sec::OWNER_SECURITY_INFORMATION | sec::DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut desc,
        )
    };
    let _desc = Descriptor(desc);
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    ensure!(
        equivalent(owner, user) && !dacl.is_null(),
        "workspace requires a user-owned private NTFS ACL"
    );
    let count = unsafe { (*dacl).AceCount };
    ensure!(count <= 256, "workspace ACL exceeds limit");
    for i in 0..u32::from(count) {
        let mut ace = null_mut();
        win_ok(unsafe { sec::GetAce(dacl, i, &mut ace) })?;
        ensure!(!ace.is_null(), "invalid workspace ACE");
        let header = unsafe { &*ace.cast::<sec::ACE_HEADER>() };
        if header.AceFlags & sec::INHERIT_ONLY_ACE as u8 != 0 {
            continue;
        }
        match header.AceType {
            // ACCESS_ALLOWED_ACE. Deny other principal access, even read.
            0 => {
                ensure!(
                    usize::from(header.AceSize)
                        >= offset_of!(sec::ACCESS_ALLOWED_ACE, SidStart) + 8,
                    "invalid workspace allow ACE"
                );
                let entry = unsafe { &*ace.cast::<sec::ACCESS_ALLOWED_ACE>() };
                let sid = (&entry.SidStart as *const u32).cast_mut().cast();
                // An ACL is kernel-supplied, but still bound the variable SID.
                let len = unsafe { sec::GetLengthSid(sid) } as usize;
                ensure!(
                    len >= 8
                        && offset_of!(sec::ACCESS_ALLOWED_ACE, SidStart) + len
                            <= usize::from(header.AceSize)
                        && trusted_sid(sid, user),
                    "workspace ACL grants another principal access"
                );
            }
            1 => {} // ACCESS_DENIED_ACE cannot grant access.
            _ => bail!("workspace requires a simple private ACL"),
        }
    }
    Ok(())
}

fn private_directory(file: &File) -> Result<()> {
    plain(file, true)?;
    private_acl(file)?;
    // Case-sensitive NTFS subtrees are not portable and would permit
    // case-distinct aliases for the reserved control and journal names.
    let info: FILE_CASE_SENSITIVE_INFO = query(file, FileCaseSensitiveInfo)
        .context("Windows case-sensitive directory status unavailable")?;
    ensure!(
        info.Flags == 0,
        "case-sensitive workspace directories are unsupported"
    );
    Ok(())
}

fn component(name: &str) -> Result<Vec<u16>> {
    ensure!(
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains(['/', '\\', ':', '\0'])
            && !name.chars().any(char::is_control)
            && !name.ends_with([' ', '.']),
        "invalid relative Windows component"
    );
    if !name.eq_ignore_ascii_case(CONTROL) {
        RelativePath::new(name)?;
    }
    let value: Vec<_> = name.encode_utf16().collect();
    ensure!(
        value.len() <= 255,
        "workspace name exceeds NTFS component limit"
    );
    Ok(value)
}
fn relative_open(
    parent: &File,
    name: &str,
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
) -> io::Result<File> {
    let mut name = component(name).map_err(io::Error::other)?;
    let len = (name.len() * 2) as u16;
    let mut name = UnicodeString {
        length: len,
        maximum_length: len,
        buffer: name.as_mut_ptr(),
    };
    let mut attrs = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: raw(parent),
        object_name: &mut name,
        attributes: OBJ_DONT_REPARSE | OBJ_CASE_INSENSITIVE,
        security_descriptor: null_mut(),
        security_qos: null_mut(),
    };
    let mut status = IoStatusBlock {
        status_or_pointer: 0,
        information: 0,
    };
    let mut handle = null_mut();
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &mut attrs,
            &mut status,
            null(),
            0,
            share,
            disposition,
            options | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
            null(),
            0,
        )
    };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32,
        ));
    }
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::other("invalid NT handle"));
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

#[derive(Debug, Clone)]
struct Directory {
    file: Arc<File>,
    // Hold each ancestor without FILE_SHARE_DELETE until operation completes.
    ancestors: Vec<Arc<File>>,
    id: Identity,
}
impl Directory {
    fn assert_valid(&self) -> Result<()> {
        plain(&self.file, true)?;
        ensure!(
            identity(&self.file)? == self.id,
            "workspace directory identity changed"
        );
        Ok(())
    }
    fn check_private(&self) -> Result<()> {
        self.assert_valid()?;
        private_directory(&self.file)
    }
    fn sync(&self) -> Result<()> {
        self.assert_valid()?;
        // Win32 directory flush support depends on OS/filesystem. Refuse all
        // further mutation when the actual handle flush fails.
        self.file
            .sync_all()
            .context("NTFS directory flush unavailable")
    }
}
fn dir_child(
    parent: &Directory,
    name: &str,
    create: bool,
    private: bool,
    writable: bool,
) -> io::Result<Directory> {
    parent.assert_valid().map_err(io::Error::other)?;
    let access = FILE_GENERIC_READ | FILE_TRAVERSE | if writable { FILE_GENERIC_WRITE } else { 0 };
    let file = relative_open(
        &parent.file,
        name,
        access,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        if create { FILE_CREATE } else { FILE_OPEN },
        FILE_DIRECTORY_FILE | if create { FILE_WRITE_THROUGH } else { 0 },
    )?;
    plain(&file, true).map_err(io::Error::other)?;
    check_name(&file, name).map_err(io::Error::other)?;
    let id = identity(&file).map_err(io::Error::other)?;
    if id.volume != parent.id.volume {
        return Err(io::Error::other("workspace volume boundary"));
    }
    if private {
        private_directory(&file).map_err(io::Error::other)?;
    }
    let mut ancestors = parent.ancestors.clone();
    ancestors.push(parent.file.clone());
    Ok(Directory {
        file: Arc::new(file),
        ancestors,
        id,
    })
}
fn dir_at(parent: &Directory, name: &str) -> Result<Directory> {
    parent.check_private()?;
    let mut current = parent.clone();
    if !name.is_empty() {
        for part in name.split('/') {
            ensure!(
                !part.eq_ignore_ascii_case(CONTROL),
                "reserved workspace directory"
            );
            current = dir_child(&current, part, false, true, true)?;
        }
    }
    Ok(current)
}
fn private_child(parent: &Directory, name: &str, create: bool) -> Result<Directory> {
    parent.check_private()?;
    if create {
        parent.sync()?; // probe before side effects
        match dir_child(parent, name, true, true, true) {
            Ok(dir) => {
                dir.sync()?;
                parent.sync()?;
                return Ok(dir);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(dir_child(parent, name, false, true, true)?)
}
fn mkdir(parent: &Directory, name: &str) -> Result<Directory> {
    mkdir_guarded(parent, name, &|| true)
}
fn mkdir_guarded(parent: &Directory, name: &str, current: &dyn Fn() -> bool) -> Result<Directory> {
    parent.check_private()?;
    parent.sync()?;
    ensure!(
        current(),
        "workspace directory authorization canceled before publication"
    );
    let dir = dir_child(parent, name, true, true, true)?;
    dir.sync()?;
    parent.sync()?;
    Ok(dir)
}
fn volume_root(letter: u8) -> Result<Directory> {
    ensure!(
        letter.is_ascii_alphabetic(),
        "workspace requires a fixed drive"
    );
    let drive = format!("{}:\\", letter as char);
    let text: Vec<_> = drive.encode_utf16().chain(Some(0)).collect();
    ensure!(
        unsafe { GetDriveTypeW(text.as_ptr()) } == DRIVE_FIXED,
        "workspace requires local fixed NTFS drive"
    );
    let path: Vec<_> = format!("\\\\?\\{drive}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_GENERIC_READ | FILE_TRAVERSE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_handle(handle) };
    plain(&file, true)?;
    let mut fs = [0u16; 32];
    win_ok(unsafe {
        GetVolumeInformationByHandleW(
            raw(&file),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    })?;
    let fs_name =
        String::from_utf16_lossy(&fs[..fs.iter().position(|v| *v == 0).unwrap_or(fs.len())]);
    ensure!(fs_name == "NTFS", "workspace requires local NTFS");
    let normalized = String::from_utf16(&final_name(&file)?)?;
    // Excludes SUBST aliases and folder mounts offered as a drive root.
    let volume_name = normalized
        .strip_prefix(r"\\?\Volume{")
        .and_then(|v| v.split_once('}'))
        .is_some_and(|(id, tail)| Uuid::parse_str(id).is_ok() && (tail.is_empty() || tail == "\\"));
    ensure!(volume_name, "workspace drive is not a real volume root");
    let id = identity(&file)?;
    Ok(Directory {
        file: Arc::new(file),
        ancestors: Vec::new(),
        id,
    })
}
fn absolute_dir(path: &Path, private: bool) -> Result<Directory> {
    let mut iter = path.components();
    let drive = match iter.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => bail!("workspace requires a fixed local drive"),
        },
        _ => bail!("workspace path must be absolute"),
    };
    ensure!(
        matches!(iter.next(), Some(Component::RootDir)),
        "workspace path must be absolute"
    );
    let parts: Vec<_> = iter
        .map(|part| match part {
            Component::Normal(n) => n.to_str().context("invalid Unicode workspace component"),
            _ => bail!("workspace path is not canonical"),
        })
        .collect::<Result<_>>()?;
    ensure!(
        !parts.is_empty() && parts.len() <= 64,
        "workspace cannot use a volume root or excessive depth"
    );
    let mut root = volume_root(drive)?;
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        ensure!(
            !part.eq_ignore_ascii_case(CONTROL),
            "workspace path crosses reserved control directory"
        );
        root = dir_child(&root, part, false, last && private, last && private)?;
    }
    Ok(root)
}
/// Host-only secure configuration directory. Uses the same held no-reparse
/// local NTFS directory and owner/private DACL checks as workspace storage;
/// no Agent path or filesystem permission is created.
pub(crate) struct SecretHostDirectory(Directory);
impl SecretHostDirectory{
    pub(crate) fn open(path:&Path)->Result<Self>{Ok(Self(absolute_dir(path,true)?))}
    pub(crate) fn create_child(&self,name:&str)->Result<Self>{
        self.0.check_private()?;
        let directory=match dir_child(&self.0,name,true,true,true){
            Ok(dir)=>dir,
            Err(e)if e.kind()==io::ErrorKind::AlreadyExists=>dir_child(&self.0,name,false,true,true)?,
            Err(e)=>return Err(e.into()),
        };
        Ok(Self(directory))
    }
    pub(crate) fn verify(&self,path:&Path)->Result<()>{
        self.0.check_private()?;
        let current=absolute_dir(path,true)?;
        ensure!(ids(&current)?==ids(&self.0)?,"Secure directory changed");
        Ok(())
    }
    pub(crate) fn verify_file(&self,name:&str)->Result<()>{
        self.0.check_private()?;
        let file=match relative_open(&self.0.file,name,FILE_GENERIC_READ,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,FILE_OPEN,FILE_NON_DIRECTORY_FILE){
            Ok(f)=>f,
            Err(e)if e.kind()==io::ErrorKind::NotFound=>return Ok(()),
            Err(e)=>return Err(e.into()),
        };
        plain(&file,false)?;check_name(&file,name)?;private_acl(&file)?;
        Ok(())
    }
}
/// Exact owner-selected file, held without write/delete sharing. The
/// current directory ancestors and file are retained across approval; all
/// path components, DACL, ordinary-file identity, length and timestamp are
/// reverified before and after each bounded host read. No raw path or bytes
/// are exposed to an Agent tool by this helper.
pub(crate) struct SecretHostFile{
    path:PathBuf,
    directory:Directory,
    name:String,
    file:File,
    stamp:(Identity,u64,i64,i64),
}
impl SecretHostFile{
    pub(crate) fn prepare(path:&Path)->Result<Self>{
        let directory=absolute_dir(path.parent().context("Secret file parent unavailable")?,true)?;
        let name=path.file_name().and_then(|v|v.to_str()).context("Secret filename unavailable")?.to_owned();
        let file=relative_open(&directory.file,&name,FILE_GENERIC_READ,FILE_SHARE_READ,FILE_OPEN,FILE_NON_DIRECTORY_FILE)?;
        check_name(&file,&name)?;private_acl(&file)?;
        let stamp=attrs(&file)?;
        ensure!((4..=16*1024).contains(&stamp.1),"Secret file exceeds supported size");
        Ok(Self{path:path.to_owned(),directory,name,file,stamp})
    }
    fn verify(&self)->Result<()>{
        self.directory.check_private()?;
        let current=absolute_dir(self.path.parent().context("Secret file parent unavailable")?,true)?;
        ensure!(ids(&current)?==ids(&self.directory)?,"Secret file parent changed");
        let file=relative_open(&current.file,&self.name,FILE_GENERIC_READ,FILE_SHARE_READ,FILE_OPEN,FILE_NON_DIRECTORY_FILE)?;
        check_name(&file,&self.name)?;private_acl(&file)?;private_acl(&self.file)?;
        ensure!(attrs(&file)?==self.stamp&&attrs(&self.file)?==self.stamp,"Reviewed secret file changed");
        Ok(())
    }
    pub(crate) fn read_checked(&mut self)->Result<zeroize::Zeroizing<Vec<u8>>>{
        self.verify()?;
        self.file.seek(SeekFrom::Start(0))?;
        let mut bytes=zeroize::Zeroizing::new(Vec::with_capacity(self.stamp.1 as usize));
        (&mut self.file).take(16*1024+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64==self.stamp.1,"Reviewed secret file changed");
        self.verify()?;
        Ok(bytes)
    }
}
fn ids(dir: &Directory) -> Result<Vec<Identity>> {
    dir.ancestors
        .iter()
        .map(|f| identity(f))
        .chain(std::iter::once(Ok(dir.id)))
        .collect()
}
#[derive(Debug)]
pub(super) struct RootBinding {
    root: Directory,
    library: Directory,
    path: PathBuf,
    literature: PathBuf,
}
impl RootBinding {
    pub(super) fn inspect(root: &Path, literature: &Path) -> Result<Self> {
        let root_handle = absolute_dir(root, true)?;
        let library = absolute_dir(literature, false)?;
        ensure!(
            !ids(&root_handle)?.contains(&library.id) && !ids(&library)?.contains(&root_handle.id),
            "workspace must be independent of literature storage"
        );
        Ok(Self {
            root: root_handle,
            library,
            path: root.to_owned(),
            literature: literature.to_owned(),
        })
    }
    fn verify(&self) -> Result<()> {
        self.root.check_private()?;
        self.library.assert_valid()?;
        let now = Self::inspect(&self.path, &self.literature)?;
        ensure!(
            now.root.id == self.root.id
                && now.library.id == self.library.id
                && ids(&now.root)? == ids(&self.root)?
                && ids(&now.library)? == ids(&self.library)?,
            "workspace root or literature binding changed after review"
        );
        Ok(())
    }
}

fn streams(file: &File) -> Result<()> {
    let mut storage = [0u64; 512];
    win_ok(unsafe {
        GetFileInformationByHandleEx(
            raw(file),
            FileStreamInfo,
            storage.as_mut_ptr().cast(),
            (storage.len() * 8) as u32,
        )
    })?;
    let p = storage.as_ptr().cast::<u8>();
    let info = unsafe { &*p.cast::<FILE_STREAM_INFO>() };
    let off = offset_of!(FILE_STREAM_INFO, StreamName);
    let len = info.StreamNameLength as usize;
    ensure!(
        info.NextEntryOffset == 0 && len % 2 == 0 && off + len <= storage.len() * 8,
        "workspace alternate data streams are not allowed"
    );
    let name = unsafe { std::slice::from_raw_parts(p.add(off).cast::<u16>(), len / 2) };
    ensure!(
        name.eq("::$DATA".encode_utf16().collect::<Vec<_>>().as_slice()),
        "workspace alternate streams not allowed"
    );
    Ok(())
}
fn checked_file(file: &File) -> Result<FILE_STANDARD_INFO> {
    let m = plain(file, false)?;
    private_acl(file)?;
    streams(file)?;
    Ok(m)
}
fn entry_at(parent: &Directory, name: &str) -> io::Result<File> {
    parent.check_private().map_err(io::Error::other)?;
    relative_open(
        &parent.file,
        name,
        FILE_GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        FILE_OPEN,
        0,
    )
}
fn open_file(parent: &Directory, name: &str, mutable: bool) -> io::Result<File> {
    parent.check_private().map_err(io::Error::other)?;
    let file = relative_open(
        &parent.file,
        name,
        FILE_GENERIC_READ
            | if mutable {
                FILE_GENERIC_WRITE | DELETE
            } else {
                0
            },
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE,
    )?;
    check_name(&file, name).map_err(io::Error::other)?;
    checked_file(&file).map_err(io::Error::other)?;
    if identity(&file).map_err(io::Error::other)?.volume != parent.id.volume {
        return Err(io::Error::other("workspace file volume boundary"));
    }
    Ok(file)
}
fn new_file(parent: &Directory, name: &str) -> Result<File> {
    parent.check_private()?;
    let file = relative_open(
        &parent.file,
        name,
        FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
        FILE_SHARE_READ,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE | FILE_WRITE_THROUGH,
    )?;
    check_name(&file, name)?;
    checked_file(&file)?;
    Ok(file)
}
fn ensure_missing(parent: &Directory, name: &str) -> Result<()> {
    match entry_at(parent, name) {
        Err(e) if e.raw_os_error() == Some(2) => Ok(()),
        Ok(_) => bail!("workspace destination already exists"),
        Err(e) => Err(e).context("workspace destination is unsafe or unavailable"),
    }
}
fn rename(file: &File, dest: &Directory, name: &str) -> Result<()> {
    rename_guarded(file, dest, name, &|| true)
}
fn rename_guarded(
    file: &File,
    dest: &Directory,
    name: &str,
    current: &dyn Fn() -> bool,
) -> Result<()> {
    dest.check_private()?;
    checked_file(file)?;
    ensure!(
        identity(file)?.volume == dest.id.volume,
        "workspace rename across volume"
    );
    let name = component(name)?;
    let off = offset_of!(FILE_RENAME_INFO, FileName);
    let len = size_of::<FILE_RENAME_INFO>() + name.len() * 2;
    // u64 storage ensures alignment for FILE_RENAME_INFO.
    let mut bytes = vec![0u64; (len + 7) / 8];
    let ptr = bytes.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*ptr).RootDirectory = raw(&dest.file);
        (*ptr).FileNameLength = (name.len() * 2) as u32;
        // Zero-initialized ReplaceIfExists/Flags: never overwrite.
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            ptr.cast::<u8>().add(off).cast::<u16>(),
            name.len(),
        );
    }
    ensure!(
        current(),
        "workspace mutation authorization canceled before publication"
    );
    win_ok(unsafe {
        SetFileInformationByHandle(raw(file), FileRenameInfo, ptr.cast(), len as u32)
    })
    .context("secure handle-relative workspace rename failed")?;
    check_name(file, &String::from_utf16(&name)?)?;
    checked_file(file)?;
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    id: Identity,
    size: u64,
    mtime: i64,
    ctime: i64,
    sha256: String,
}
fn attrs(file: &File) -> Result<(Identity, u64, i64, i64)> {
    let s = checked_file(file)?;
    let b: FILE_BASIC_INFO = query(file, FileBasicInfo)?;
    Ok((
        identity(file)?,
        s.EndOfFile as u64,
        b.LastWriteTime,
        b.ChangeTime,
    ))
}
fn metadata_from_filetime(ticks:i64)->Result<SnapshotFileMetadata>{
    // NTFS LastWriteTime is signed 100ns ticks since 1601-01-01.
    let unix=ticks as i128-116444736000000000i128;
    Ok(SnapshotFileMetadata{
        unix_mode:None,
        modified_unix_seconds:i64::try_from(unix.div_euclid(10_000_000))?,
        modified_nanoseconds:u32::try_from(unix.rem_euclid(10_000_000)*100)?,
    })
}
fn apply_snapshot_metadata(file:&File,metadata:Option<&SnapshotFileMetadata>)->Result<()>{
    // Preserve verified NTFS ACL ownership. Unix mode cannot be translated
    // into DACLs; the caller refuses that incompatible metadata explicitly.
    if let Some(m)=metadata{
        ensure!(m.supported_on_current_platform(),"snapshot metadata cannot be restored on NTFS");
        let ticks=(m.modified_unix_seconds as i128)*10_000_000+
            (m.modified_nanoseconds as i128)/100+116444736000000000i128;
        let ticks=u64::try_from(ticks)?;
        ensure!(ticks<=i64::MAX as u64,"snapshot modification time out of NTFS range");
        let time=windows_sys::Win32::Foundation::FILETIME{dwLowDateTime:ticks as u32,dwHighDateTime:(ticks>>32) as u32};
        win_ok(unsafe{SetFileTime(raw(file),null(),null(),&time)})
            .context("unable to restore verified snapshot modification time")?;
        file.sync_all()?;
        ensure!(metadata_from_filetime(attrs(file)?.2)?.matches_desired(m),
            "NTFS did not preserve reviewed snapshot modification time");
    }else{file.sync_all()?;}
    checked_file(file)?;
    Ok(())
}
fn capture_handle(file: &mut File, range: Option<(u64, usize)>) -> Result<(Snapshot, Vec<u8>)> {
    capture_handle_guarded(file, range, &|| true)
}
fn capture_handle_guarded(
    file: &mut File,
    range: Option<(u64, usize)>,
    current: &dyn Fn() -> bool,
) -> Result<(Snapshot, Vec<u8>)> {
    capture_handle_bounded(file,range,MAX_FILE_BYTES,current)
}
fn capture_handle_bounded(
    file:&mut File,range:Option<(u64,usize)>,bound:u64,current:&dyn Fn()->bool,
)->Result<(Snapshot,Vec<u8>)>{
    ensure!(current(), "workspace verification authorization unavailable");
    let before = attrs(file)?;
    ensure!(
        before.1 <= bound,
        "workspace file exceeds verified read limit"
    );
    let (start, max) = range.unwrap_or((0, 0));
    ensure!(
        start <= before.1,
        "workspace read offset beyond end of file"
    );
    let end = start.saturating_add(max as u64).min(before.1);
    let mut selected = Vec::with_capacity((end - start) as usize);
    let mut digest = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut pos = 0u64;
    file.seek(SeekFrom::Start(0))?;
    loop {
        ensure!(current(), "workspace verification authorization unavailable");
        let n = file.read(&mut buf)?;
        ensure!(current(), "workspace verification authorization unavailable");
        if n == 0 {
            break;
        }
        ensure!(
            pos + n as u64 <= bound,
            "workspace file grew beyond verified read limit"
        );
        digest.update(&buf[..n]);
        let lo = start.max(pos);
        let hi = end.min(pos + n as u64);
        if lo < hi {
            selected.extend_from_slice(&buf[(lo - pos) as usize..(hi - pos) as usize]);
        }
        pos += n as u64;
    }
    ensure!(
        pos == before.1 && before == attrs(file)?,
        "workspace file changed during verification"
    );
    ensure!(current(), "workspace verification authorization unavailable");
    Ok((
        Snapshot {
            id: before.0,
            size: pos,
            mtime: before.2,
            ctime: before.3,
            sha256: format!("{:x}", digest.finalize()),
        },
        selected,
    ))
}
fn capture(
    parent: &Directory,
    name: &str,
    range: Option<(u64, usize)>,
) -> Result<(Snapshot, Vec<u8>)> {
    let mut f = open_file(parent, name, false)?;
    capture_handle(&mut f, range)
}
fn same_moved(a: &Snapshot, b: &Snapshot) -> bool {
    a.id == b.id && a.size == b.size && a.sha256 == b.sha256
}

fn save_record<T: Serialize>(dir: &Directory, name: &str, record: &T) -> Result<()> {
    let data = serde_json::to_vec(record)?;
    ensure!(data.len() <= MAX_RECORD, "oversized workspace record");
    let mut file = new_file(dir, &format!(".pending-{}", Uuid::new_v4()))?;
    file.write_all(&data)?;
    file.sync_all()?;
    dir.sync()?;
    rename(&file, dir, name)?;
    file.sync_all()?;
    dir.sync()
}
fn read_record<T: serde::de::DeserializeOwned>(dir: &Directory, name: &str) -> Result<T> {
    let file = open_file(dir, name, false)?;
    let mut data = Vec::new();
    file.take((MAX_RECORD + 1) as u64).read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_RECORD, "oversized workspace record");
    Ok(serde_json::from_slice(&data)?)
}
fn acquire_lock(control: &Directory) -> Result<File> {
    // An opened handle with requested read/write and share mode 0 denies
    // competing leases by kernel share enforcement, even in another process.
    let file = match relative_open(
        &control.file,
        LOCK,
        FILE_GENERIC_READ | FILE_GENERIC_WRITE,
        0,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE | FILE_WRITE_THROUGH,
    ) {
        Ok(f) => {
            f.sync_all()?;
            control.sync()?;
            f
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => relative_open(
            &control.file,
            LOCK,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?,
        Err(e) => return Err(e).context("workspace already leased or unavailable"),
    };
    check_name(&file, LOCK)?;
    checked_file(&file)?;
    Ok(file)
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ProjectBinding {
    schema: u32,
    project_id: Uuid,
    root: Identity,
}
pub(super) fn acquire(
    review: WorkspaceRootReview,
    rights: WorkspaceRights,
) -> Result<WorkspaceLease> {
    review.root.verify()?;
    let control = private_child(&review.root.root, CONTROL, true)?;
    let lock = acquire_lock(&control)?;
    let binding = ProjectBinding {
        schema: 1,
        project_id: review.project_id,
        root: review.root.root.id,
    };
    match open_file(&control, PROJECT, false) {
        Ok(_) => ensure!(
            read_record::<ProjectBinding>(&control, PROJECT)? == binding,
            "workspace already bound to another project or location"
        ),
        Err(e) if e.raw_os_error() == Some(2) => {
            ensure_missing(&control, TXNS)?;
            save_record(&control, PROJECT, &binding)?;
        }
        Err(e) => return Err(e.into()),
    }
    let txns = private_child(&control, TXNS, true)?;
    let inner = Lease {
        binding: review.root,
        control,
        txns,
        lock,
        project: binding,
        gate: Mutex::new(()),
    };
    let lease = WorkspaceLease {
        project_id: review.project_id,
        lease_id: Uuid::new_v4(),
        rights,
        revoked: std::sync::atomic::AtomicBool::new(false),
        inner,
    };
    lease.inner.verify(&lease)?;
    Ok(lease)
}
pub(super) struct Lease {
    binding: RootBinding,
    control: Directory,
    txns: Directory,
    lock: File,
    project: ProjectBinding,
    gate: Mutex<()>,
}
/// Fixed host-owned environment metadata only. This is not a WorkspaceLease:
/// no writing, arbitrary output or execution capability is exposed. The same
/// held NTFS handles reject reparses and path aliases before content reads.
pub(crate) struct EnvironmentMetadataDir(Directory);
impl EnvironmentMetadataDir{
    pub(crate) fn open(path:&Path)->Result<Self>{Ok(Self(absolute_dir(path,false)?))}
    pub(crate) fn child(&self,name:&str)->Result<Option<Self>>{
        match dir_child(&self.0,name,false,false,false){
            Ok(d)=>Ok(Some(Self(d))),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.into()),
        }
    }
    pub(crate) fn names(&self,max:usize)->Result<Vec<String>>{names_pinned(&self.0,max)}
    pub(crate) fn entry(&self,name:&str)->Result<Option<&'static str>>{
        self.0.assert_valid()?;
        let file=match relative_open(&self.0.file,name,FILE_READ_ATTRIBUTES|0x00100000,FILE_SHARE_READ|FILE_SHARE_WRITE,FILE_OPEN,0){
            Ok(f)=>f,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into()),
        };
        let tag:FILE_ATTRIBUTE_TAG_INFO=query(&file,FileAttributeTagInfo)?;
        let standard:FILE_STANDARD_INFO=query(&file,FileStandardInfo)?;
        ensure!(!standard.DeletePending&&identity(&file)?.volume==self.0.id.volume,"Unsafe environment entry");
        if tag.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT!=0{return Ok(Some("link_unresolved"));}
        check_name(&file,name)?;
        Ok((!standard.Directory&&tag.FileAttributes&FILE_ATTRIBUTE_DEVICE==0).then_some("file"))
    }
    pub(crate) fn owner_config_file(&self,name:&str,max:usize)->Result<Option<Vec<u8>>>{
        self.0.check_private()?;
        let mut f=match open_file(&self.0,name,false){Ok(f)=>f,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into())};
        let m=checked_file(&f)?;
        ensure!(m.EndOfFile>=0&&m.EndOfFile as u64<=max as u64,"Device metadata registry exceeds bounds");
        let mut bytes=Vec::new();Read::by_ref(&mut f).take(max as u64+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len()<=max&&bytes.len() as u64==m.EndOfFile as u64,"Device metadata registry changed");
        Ok(Some(bytes))
    }
    pub(crate) fn small_file(&self,name:&str,max:usize)->Result<Option<Vec<u8>>>{
        self.0.assert_valid()?;
        let mut f=match relative_open(&self.0.file,name,FILE_GENERIC_READ,FILE_SHARE_READ,FILE_OPEN,FILE_NON_DIRECTORY_FILE){
            Ok(f)=>f,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into()),
        };
        check_name(&f,name)?;
        let m=plain(&f,false)?;
        ensure!(identity(&f)?.volume==self.0.id.volume&&m.EndOfFile>=0&&m.EndOfFile as u64<=max as u64,"Environment metadata exceeds the read boundary");
        let mut bytes=Vec::new();Read::by_ref(&mut f).take(max as u64+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len()<=max&&bytes.len() as u64==m.EndOfFile as u64,"Environment metadata changed");
        Ok(Some(bytes))
    }
}
fn names(dir: &Directory, max: usize) -> Result<Vec<String>> {
    dir.check_private()?;
    names_pinned(dir,max)
}
fn names_pinned(dir:&Directory,max:usize)->Result<Vec<String>>{
    dir.assert_valid()?;
    // Restart enumeration on this exact held directory. No pathname-based
    // read_dir; parsing is bounded by the aligned resident buffer.
    let mut storage = vec![0u64; 8192];
    let mut class = FileIdBothDirectoryRestartInfo;
    let mut values = Vec::new();
    loop {
        let bytes = storage.len() * 8;
        storage.fill(0);
        let r = unsafe {
            GetFileInformationByHandleEx(
                raw(&dir.file),
                class,
                storage.as_mut_ptr().cast(),
                bytes as u32,
            )
        };
        if r == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(18) {
                break;
            } // ERROR_NO_MORE_FILES
            return Err(err.into());
        }
        class = FileIdBothDirectoryInfo;
        let ptr = storage.as_ptr().cast::<u8>();
        let prefix = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
        let mut off = 0usize;
        loop {
            ensure!(off + prefix <= bytes, "invalid NTFS directory record");
            // Only read the fixed record fields through their own offsets;
            // the flex-array may be shorter than the aligned struct size.
            let next = unsafe { std::ptr::read_unaligned(ptr.add(off).cast::<u32>()) } as usize;
            let len = unsafe {
                std::ptr::read_unaligned(
                    ptr.add(off + offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength))
                        .cast::<u32>(),
                )
            } as usize;
            ensure!(
                len > 0
                    && len % 2 == 0
                    && off + prefix + len <= bytes
                    && (next == 0 || next >= prefix + len && off + next <= bytes),
                "invalid NTFS directory name"
            );
            let count = len / 2;
            let mut units = Vec::with_capacity(count);
            for i in 0..count {
                units.push(unsafe {
                    std::ptr::read_unaligned(ptr.add(off + prefix + i * 2).cast::<u16>())
                });
            }
            let name = String::from_utf16(&units).unwrap_or_default();
            if name != "." && name != ".." {
                ensure!(values.len() < max, "workspace directory exceeds scan limit");
                values.push(name);
            }
            if next == 0 {
                break;
            }
            off += next;
        }
    }
    values.sort();
    Ok(values)
}
fn receipt(
    lease: &WorkspaceLease,
    kind: MutationKind,
    path: &RelativePath,
    before: Option<String>,
    after: Option<String>,
    restore_of: Option<Uuid>,
) -> MutationReceipt {
    MutationReceipt {
        id: Uuid::new_v4(),
        project_id: lease.project_id,
        kind,
        target: path.as_str().into(),
        before_sha256: before,
        after_sha256: after,
        restore_of,
        source_was_pending: false,
    }
}
impl Lease {
    pub(super) fn check_snapshot_storage(&self,path:&Path)->Result<()> {
        let present=match std::fs::symlink_metadata(path){
            Ok(_)=>true,Err(e)if e.kind()==io::ErrorKind::NotFound=>false,Err(e)=>return Err(e.into()),
        };
        let existing=if present{path}else{path.parent().context("snapshot parent unavailable")?};
        let directory=absolute_dir(existing,present)?;
        for root in [&self.binding.root,&self.binding.library] {
            ensure!(!ids(&directory)?.contains(&root.id)&&(!present||!ids(root)?.contains(&directory.id)),
                "snapshot storage overlaps live data");
        }
        Ok(())
    }
    pub(super) fn snapshot_entry(&self,lease:&WorkspaceLease,path:&RelativePath)->Result<WorkspaceSnapshotStat>{
        let _gate=self.gate()?;self.verify(lease)?;
        let (parent,name)=self.parent(path)?;
        let stat=match entry_at(&parent,&name){
            Err(e)if e.kind()==io::ErrorKind::NotFound=>WorkspaceSnapshotStat::Missing,
            Err(e)=>return Err(e.into()),
            Ok(entry)=>{
                check_name(&entry,&name)?;
                ensure!(identity(&entry)?.volume==parent.id.volume,"workspace volume changed");
                let std:FILE_STANDARD_INFO=query(&entry,FileStandardInfo)?;
                if std.Directory&&private_directory(&entry).is_ok(){WorkspaceSnapshotStat::Directory}
                else if let Ok(m)=checked_file(&entry){WorkspaceSnapshotStat::File(m.EndOfFile as u64)}
                else if litshop_sync::workspace_webdav::is_workspace_dependency_path(path.as_str()){
                    WorkspaceSnapshotStat::DependencyLink(self.dependency_observation(path,Some(&entry))?)
                }else{bail!("workspace checkpoint path is not an ordinary entry")}
            }
        };
        self.verify_parent(path,&parent)?;self.verify(lease)?;
        Ok(stat)
    }
    pub(super) fn verify(&self, lease: &WorkspaceLease) -> Result<()> {
        ensure!(!lease.is_revoked(), "workspace lease revoked");
        self.binding.verify()?;
        let current = private_child(&self.binding.root, CONTROL, false)?;
        ensure!(
            current.id == self.control.id,
            "workspace control directory changed"
        );
        let current = private_child(&self.control, TXNS, false)?;
        ensure!(
            current.id == self.txns.id,
            "workspace transaction directory changed"
        );
        // Exclusive kernel share lock prevents any other opener or rename.
        checked_file(&self.lock)?;
        check_name(&self.lock, LOCK)?;
        ensure!(
            read_record::<ProjectBinding>(&self.control, PROJECT)? == self.project,
            "project root binding changed"
        );
        Ok(())
    }
    pub(super) fn disk_sample(&self,lease:&WorkspaceLease)->Result<crate::workspace_resources::DiskSample>{
        use std::os::windows::ffi::OsStrExt;
        let _gate=self.gate.try_lock().map_err(|_|anyhow!("workspace busy"))?;
        self.verify(lease)?;
        // The original directory and ancestors are held without delete
        // sharing. Query this exact reviewed local directory; then reverify
        // all identities before publishing free bytes. No drive enumeration.
        let path:Vec<u16>=self.binding.path.as_os_str().encode_wide().chain(Some(0)).collect();
        let(mut available,mut total)=(0u64,0u64);
        ensure!(unsafe{GetDiskFreeSpaceExW(path.as_ptr(),&mut available,&mut total,null_mut())}!=0,"workspace disk unavailable");
        self.verify(lease)?;
        crate::workspace_resources::DiskSample::checked(available,total).context("invalid workspace disk count")
    }
    fn gate(&self) -> Result<std::sync::MutexGuard<'_, ()>> {
        self.gate
            .lock()
            .map_err(|_| anyhow!("workspace gate unavailable"))
    }
    fn parent(&self, path: &RelativePath) -> Result<(Directory, String)> {
        let (parent, name) = path.parent_and_name();
        Ok((dir_at(&self.binding.root, parent)?, name.into()))
    }
    fn verify_parent(&self, path: &RelativePath, parent: &Directory) -> Result<()> {
        let (now, _) = self.parent(path)?;
        parent.check_private()?;
        ensure!(
            now.id == parent.id && ids(&now)? == ids(parent)?,
            "workspace parent changed"
        );
        Ok(())
    }
    pub(super) fn temporary_identity(&self,lease:&WorkspaceLease)->Result<Option<Identity>>{
        let _g=self.gate()?;
        self.verify(lease)?;
        let entry=match entry_at(&self.binding.root,"tmp"){
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{self.verify(lease)?;return Ok(None)}
            Err(e)=>return Err(e.into()),
            Ok(entry)=>entry,
        };
        check_name(&entry,"tmp")?;
        private_directory(&entry)?;
        let expected=identity(&entry)?;
        ensure!(expected.volume==self.binding.root.id.volume,"workspace/tmp volume changed");
        let dir=dir_at(&self.binding.root,"tmp")?;
        ensure!(dir.id==expected,"workspace/tmp identity changed");
        self.verify(lease)?;
        let reopened=dir_at(&self.binding.root,"tmp")?;
        ensure!(reopened.id==expected&&ids(&dir)?==ids(&reopened)?,"workspace/tmp identity changed");
        Ok(Some(expected))
    }
    fn dependency_observation(&self,path:&RelativePath,entry:Option<&File>)
        ->Result<litshop_sync::workspace_webdav::WorkspaceDependencyLink>{
        use litshop_sync::workspace_webdav::{WorkspaceDependencyLink as Link,DependencyLinkIssue as Issue};
        let raw_path=path.as_str().to_owned();
        let Some(entry)=entry else{return Ok(Link::unresolved(raw_path,Issue::UnsafeEntry));};
        let tag:FILE_ATTRIBUTE_TAG_INFO=query(entry,FileAttributeTagInfo)?;
        let standard:FILE_STANDARD_INFO=query(entry,FileStandardInfo)?;
        if tag.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT!=0||tag.ReparseTag!=0{
            // No Windows reparse target resolution until secure platform
            // metadata support. Preserve an explicit repair record.
            return Ok(Link::unresolved(raw_path,Issue::OutsideOrUnavailable))
        }
        if !standard.Directory&&standard.NumberOfLinks>1{return Ok(Link::unresolved(raw_path,Issue::HardLinked))}
        ensure!(checked_file(entry).is_err()&&private_directory(entry).is_err(),"dependency entry is now ordinary");
        Ok(Link::unresolved(raw_path,Issue::UnsafeEntry))
    }
    pub(super) fn inspect_dependency_link(&self,lease:&WorkspaceLease,path:&RelativePath)
        ->Result<litshop_sync::workspace_webdav::WorkspaceDependencyLink>{
        let _g=self.gate()?;
        self.verify(lease)?;
        let (parent,name)=self.parent(path)?;
        let entry=entry_at(&parent,&name).ok();
        ensure!(entry.is_some()||names(&parent,MAX_SCAN)?.iter().any(|v|v==&name),"dependency entry disappeared");
        let result=self.dependency_observation(path,entry.as_ref())?;
        self.verify_parent(path,&parent)?;
        self.verify(lease)?;
        Ok(result)
    }
    pub(super) fn list(
        &self,
        lease: &WorkspaceLease,
        dir: Option<&RelativePath>,
        after: Option<&RelativePath>,
        limit: usize,
        portable:bool,
    ) -> Result<WorkspaceList> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let directory = dir_at(
            &self.binding.root,
            dir.map(RelativePath::as_str).unwrap_or(""),
        )?;
        let mut entries = Vec::new();
        let mut skipped = 0;
        let mut skipped_sensitive=0;
        let mut sensitive_before_page_end=0;
        let mut dependency_links=Vec::new();
        let mut links_before_page_end=0;
        for name in names(&directory, MAX_SCAN)? {
            if name.eq_ignore_ascii_case(CONTROL) {
                continue;
            }
            let path = dir
                .map(|p| format!("{}/{name}", p.as_str()))
                .unwrap_or_else(|| name.clone());
            if after.is_some_and(|p| path.as_str() <= p.as_str()) {
                continue;
            }
            use litshop_plugins::sensitive_locator::{classify,SensitiveLocatorKind};
            if classify(&path).is_some_and(|v|v.kind()!=SensitiveLocatorKind::InvalidLocator){
                skipped_sensitive+=1;continue;
            }
            if RelativePath::new(&path).is_err() {
                skipped += 1;
                continue;
            }
            let dependency=portable&&litshop_sync::workspace_webdav::is_workspace_dependency_path(&path);
            let entry=match entry_at(&directory,&name){
                Ok(entry)=>entry,
                Err(_) if dependency=>{
                    dependency_links.push(self.dependency_observation(&RelativePath::new(&path)?,None)?);
                    continue;
                }
                Err(_)=>{skipped+=1;continue}
            };
            let checked = (|| -> Result<(EntryKind, Option<u64>)> {
                check_name(&entry, &name)?;
                ensure!(
                    identity(&entry)?.volume == directory.id.volume,
                    "volume changed"
                );
                let std: FILE_STANDARD_INFO = query(&entry, FileStandardInfo)?;
                if std.Directory {
                    private_directory(&entry)?;
                    Ok((EntryKind::Directory, None))
                } else {
                    let m = checked_file(&entry)?;
                    Ok((EntryKind::File, Some(m.EndOfFile as u64)))
                }
            })();
            let Ok((kind, size)) = checked else {
                if dependency{
                    dependency_links.push(self.dependency_observation(&RelativePath::new(&path)?,Some(&entry))?);
                }else{skipped+=1;}
                continue;
            };
            entries.push(WorkspaceEntry { path, kind, size });
            if entries.len()<=limit{sensitive_before_page_end=skipped_sensitive;links_before_page_end=dependency_links.len();}
            if entries.len() > limit {
                break;
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let truncated = entries.len() > limit;
        entries.truncate(limit);
        self.verify(lease)?;
        let now = dir_at(
            &self.binding.root,
            dir.map(RelativePath::as_str).unwrap_or(""),
        )?;
        ensure!(
            ids(&now)? == ids(&directory)?,
            "workspace directory changed"
        );
        Ok(WorkspaceList {
            entries,
            truncated,
            skipped_unsafe: skipped,
            skipped_sensitive:if truncated{sensitive_before_page_end}else{skipped_sensitive},
            dependency_links:{if truncated{dependency_links.truncate(links_before_page_end);}dependency_links},
        })
    }
    pub(super) fn read(
        &self,
        lease: &WorkspaceLease,
        path: &RelativePath,
        offset: u64,
        max: usize,
    ) -> Result<WorkspaceRead> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let (parent, name) = self.parent(path)?;
        let mut f = open_file(&parent, &name, false)?;
        let (snapshot, bytes) = capture_handle(&mut f, Some((offset, max)))?;
        self.verify(lease)?;
        self.verify_parent(path, &parent)?;
        check_name(&f, &name)?;
        ensure!(
            attrs(&f)?.0 == snapshot.id,
            "workspace file identity changed"
        );
        Ok(WorkspaceRead {
            path: path.as_str().into(),
            offset,
            bytes,
            total_bytes: snapshot.size,
            sha256: snapshot.sha256,
        })
    }
    pub(super) fn archive_stream(&self,lease:&WorkspaceLease,path:&RelativePath,out:&mut dyn Write,current:&dyn Fn()->bool)->Result<WorkspaceArchiveRead>{
        Ok(self.archive_stream_metadata(lease,path,out,current)?.0)
    }
    pub(super) fn archive_stream_metadata(&self,lease:&WorkspaceLease,path:&RelativePath,out:&mut dyn Write,current:&dyn Fn()->bool)
        ->Result<(WorkspaceArchiveRead,SnapshotFileMetadata)>{
        let _g = self.gate()?;
        ensure!(current(), "workspace archive read canceled or revoked");
        self.verify(lease)?;
        let (parent, name) = self.parent(path)?;
        // open_file pins the exact NTFS name and denies write/delete sharing.
        let mut file = open_file(&parent, &name, false)?;
        let before = attrs(&file)?;
        let read = copy_archive_bytes(&mut file, out, before.1, current)?;
        self.verify_parent(path, &parent)?;
        check_name(&file, &name)?;
        let reopened = open_file(&parent, &name, false)?;
        ensure!(
            before == attrs(&file)? && before == attrs(&reopened)?,
            "workspace archive file changed during verification"
        );
        self.verify(lease)?;
        ensure!(current(), "workspace archive read canceled or revoked");
        Ok((read,metadata_from_filetime(before.2)?))
    }
    pub(super) fn review_write(
        &self,
        lease: &WorkspaceLease,
        path: &RelativePath,
        expected: WriteExpectation,
        data: Vec<u8>,
    ) -> Result<WriteReview> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let (parent, name) = self.parent(path)?;
        let snapshot = match expected {
            WriteExpectation::Missing => {
                ensure_missing(&parent, &name)?;
                None
            }
            WriteExpectation::Sha256(h) => {
                let (s, _) = capture(&parent, &name, None)?;
                ensure!(s.sha256 == h, "workspace write conflict: digest mismatch");
                Some(s)
            }
        };
        self.verify(lease)?;
        self.verify_parent(path, &parent)?;
        Ok(WriteReview {
            receipt: receipt(
                lease,
                if snapshot.is_some() {
                    MutationKind::Replace
                } else {
                    MutationKind::Create
                },
                path,
                snapshot.as_ref().map(|s| s.sha256.clone()),
                Some(hash(&data)),
                None,
            ),
            lease_id: lease.lease_id,
            data,
            expected: snapshot,
            parent_id: parent.id,
        })
    }
    fn begin(&self, record: &MutationReceipt) -> Result<Directory> {
        let tx = mkdir(&self.txns, &record.id.to_string())?;
        save_record(&tx, INTENT, record)?;
        Ok(tx)
    }
    fn finish(
        &self,
        tx: &Directory,
        parent: &Directory,
        record: &MutationReceipt,
    ) -> Result<MutationReceipt> {
        (|| -> Result<()> {
            parent.sync()?;
            tx.sync()?;
            save_record(tx, COMMITTED, record)?;
            Ok(())
        })()
        .with_context(|| {
            format!(
                "mutation may already be committed; inspect retained transaction {}",
                record.id
            )
        })?;
        Ok(record.clone())
    }
    fn prepare(&self, tx: &Directory, name: &str, data: &[u8]) -> Result<(File, Snapshot)> {
        let mut file = new_file(tx, name)?;
        file.write_all(data)?;
        file.sync_all()?;
        tx.sync()?;
        let s = capture_handle(&mut file, None)?.0;
        Ok((file, s))
    }
    fn exact_mutable(&self, parent: &Directory, name: &str, expected: &Snapshot) -> Result<File> {
        let mut file = open_file(parent, name, true)?;
        ensure!(
            capture_handle(&mut file, None)?.0 == *expected,
            "workspace file changed since exact review"
        );
        Ok(file)
    }
    pub(super) fn apply_write(
        &self,
        lease: &WorkspaceLease,
        review: WriteReview,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let path = RelativePath::new(&review.receipt.target)?;
        let (parent, name) = self.parent(&path)?;
        ensure!(
            parent.id == review.parent_id,
            "workspace parent replaced since review"
        );
        parent.sync()?; // unsupported directory flush fails before mutation
        let old = match &review.expected {
            Some(s) => Some(self.exact_mutable(&parent, &name, s)?),
            None => {
                ensure_missing(&parent, &name)?;
                None
            }
        };
        let tx = self.begin(&review.receipt)?;
        let (mut prepared_file, prepared) = self.prepare(&tx, STAGED, &review.data)?;
        ensure!(
            Some(&prepared.sha256) == review.receipt.after_sha256.as_ref(),
            "workspace staged digest mismatch"
        );
        self.verify(lease)?;
        self.verify_parent(&path, &parent)?;
        let result = (|| -> Result<()> {
            if let (Some(mut old), Some(expected)) = (old, review.expected.as_ref()) {
                // This exact previously reviewed, verified handle excludes
                // other write/delete opens. Publish original into transaction
                // BEFORE new destination, never exchange or overwrite a name.
                ensure!(
                    capture_handle(&mut old, None)?.0 == *expected,
                    "workspace file changed before replacement"
                );
                old.sync_all()?;
                rename_guarded(&old, &tx, CONTENT, &|| !lease.is_revoked() && current())?;
                old.sync_all()?;
                parent.sync()?;
                tx.sync()?;
                ensure!(
                    same_moved(&capture_handle(&mut old, None)?.0, expected),
                    "retained original changed"
                );
                // Keep the old handle alive until new file is published; if
                // destination is taken, the approved original stays intact.
                ensure_missing(&parent, &name)?;
                rename(&prepared_file, &parent, &name)?;
            } else {
                ensure_missing(&parent, &name)?;
                rename_guarded(&prepared_file, &parent, &name, &|| {
                    !lease.is_revoked() && current()
                })?;
            }
            prepared_file.sync_all()?;
            ensure!(
                same_moved(&capture_handle(&mut prepared_file, None)?.0, &prepared),
                "published workspace data changed"
            );
            Ok(())
        })();
        if let Err(e) = result {
            let _ = parent.sync();
            let _ = tx.sync();
            return Err(e).with_context(|| {
                format!(
                    "workspace replacement/publication incomplete; inspect retained transaction {}",
                    review.receipt.id
                )
            });
        }
        self.finish(&tx, &parent, &review.receipt)
    }
    /// The native NTFS route uses the same exclusive handle-relative
    /// publication as ordinary mutations, but streams an owner snapshot.
    pub(super) fn apply_snapshot_file(&self,lease:&WorkspaceLease,path:&RelativePath,expected:WriteExpectation,expected_metadata:Option<&SnapshotFileMetadata>,
        source:Option<SnapshotFileSource<'_>>,current:&dyn Fn()->bool)->Result<MutationReceipt>{
        let _g=self.gate()?;self.verify(lease)?;
        let (parent,name)=self.parent(path)?;parent.sync()?;
        let mut old=match expected{
            WriteExpectation::Missing=>{ensure_missing(&parent,&name)?;None}
            WriteExpectation::Sha256(sha)=>{
                let mut file=open_file(&parent,&name,true)?;
                let snap=capture_handle_bounded(&mut file,None,MAX_ARCHIVE_FILE_BYTES,current)?.0;
                ensure!(snap.sha256==sha&&expected_metadata.is_none_or(|m|metadata_from_filetime(snap.mtime).is_ok_and(|now|now==*m)),
                    "workspace snapshot restore conflict");Some((file,snap))
            }
        };
        let record=receipt(lease,match (&old,&source){
            (_,None)=>MutationKind::Delete,
            (Some(_),Some(_))=>MutationKind::Replace,
            (None,Some(_))=>MutationKind::Create,
        },path,old.as_ref().map(|(_,s)|s.sha256.clone()),source.as_ref().map(|s|s.sha256.to_owned()),None);
        let tx=self.begin(&record)?;
        let prepared=if let Some(s)=source{
            let mut file=new_file(&tx,STAGED)?;
            let result=copy_archive_bytes(s.reader,&mut file,s.bytes,current)?;
            ensure!(result.sha256==s.sha256,"workspace snapshot source digest changed");
            apply_snapshot_metadata(&file,s.metadata)?;tx.sync()?;
            let snap=capture_handle_bounded(&mut file,None,MAX_ARCHIVE_FILE_BYTES,current)?.0;
            ensure!(snap.size==s.bytes&&snap.sha256==s.sha256,"workspace staged snapshot bytes changed");
            Some((file,snap))
        }else{None};
        if let Some((file,snap))=old.as_mut(){
            ensure!(capture_handle_bounded(file,None,MAX_ARCHIVE_FILE_BYTES,current)?.0==*snap,"workspace changed before snapshot restore");
        }else{ensure_missing(&parent,&name)?;}
        self.verify(lease)?;self.verify_parent(path,&parent)?;
        ensure!(current()&&!lease.is_revoked(),"snapshot restore authorization revoked");
        let result=(||->Result<()>{
            // Cancellation is checked before the first rename. Once the
            // old file moves, finish the transaction or retain both files.
            if let Some((old,snap))=old.as_mut(){
                old.sync_all()?;
                rename_guarded(old,&tx,CONTENT,&||!lease.is_revoked()&&current())?;
                old.sync_all()?;parent.sync()?;tx.sync()?;
                let retained=capture_handle_bounded(old,None,MAX_ARCHIVE_FILE_BYTES,&||true)?.0;
                ensure!(same_moved(&retained,snap)&&retained.mtime==snap.mtime,"retained original changed");
            }
            if let Some((mut file,snap))=prepared{
                ensure_missing(&parent,&name)?;
                if old.is_some(){rename(&file,&parent,&name)?;}
                else{rename_guarded(&file,&parent,&name,&||!lease.is_revoked()&&current())?;}
                file.sync_all()?;
                let published=capture_handle_bounded(&mut file,None,MAX_ARCHIVE_FILE_BYTES,&||true)?.0;
                ensure!(same_moved(&published,&snap)&&published.mtime==snap.mtime,"published snapshot bytes or time changed");
            }
            Ok(())
        })();
        if let Err(e)=result{
            let _=parent.sync();let _=tx.sync();
            return Err(e).with_context(||format!("snapshot restore incomplete; inspect retained transaction {}",record.id))
        }
        self.finish(&tx,&parent,&record)
    }
    pub(super) fn review_delete(
        &self,
        lease: &WorkspaceLease,
        path: &RelativePath,
        expected: &str,
    ) -> Result<DeleteReview> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let (parent, name) = self.parent(path)?;
        let (s, _) = capture(&parent, &name, None)?;
        ensure!(
            s.sha256 == expected,
            "workspace delete conflict: digest mismatch"
        );
        self.verify(lease)?;
        self.verify_parent(path, &parent)?;
        Ok(DeleteReview {
            receipt: receipt(
                lease,
                MutationKind::Delete,
                path,
                Some(s.sha256.clone()),
                None,
                None,
            ),
            lease_id: lease.lease_id,
            expected: s,
            parent_id: parent.id,
        })
    }
    pub(super) fn apply_delete(
        &self,
        lease: &WorkspaceLease,
        review: DeleteReview,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let path = RelativePath::new(&review.receipt.target)?;
        let (parent, name) = self.parent(&path)?;
        ensure!(
            parent.id == review.parent_id,
            "workspace parent replaced since review"
        );
        parent.sync()?;
        let mut old = self.exact_mutable(&parent, &name, &review.expected)?;
        let tx = self.begin(&review.receipt)?;
        self.verify(lease)?;
        self.verify_parent(&path, &parent)?;
        let result = (|| -> Result<()> {
            ensure!(
                capture_handle(&mut old, None)?.0 == review.expected,
                "workspace file changed before deletion"
            );
            old.sync_all()?;
            rename_guarded(&old, &tx, CONTENT, &|| !lease.is_revoked() && current())?;
            old.sync_all()?;
            ensure!(
                same_moved(&capture_handle(&mut old, None)?.0, &review.expected),
                "retained original changed"
            );
            Ok(())
        })();
        if let Err(e) = result {
            let _ = parent.sync();
            let _ = tx.sync();
            return Err(e).with_context(|| {
                format!(
                    "workspace deletion incomplete; inspect retained transaction {}",
                    review.receipt.id
                )
            });
        }
        self.finish(&tx, &parent, &review.receipt)
    }
    fn transaction_record(
        &self,
        lease: &WorkspaceLease,
        id: Uuid,
    ) -> Result<(Directory, MutationReceipt, bool)> {
        let tx = private_child(&self.txns, &id.to_string(), false)?;
        let intent: MutationReceipt = read_record(&tx, INTENT)?;
        ensure!(
            intent.id == id && intent.project_id == lease.project_id,
            "invalid workspace transaction receipt"
        );
        RelativePath::new(&intent.target)?;
        let committed = match entry_at(&tx, COMMITTED) {
            Ok(_) => {
                let commit: MutationReceipt = read_record(&tx, COMMITTED)?;
                ensure!(commit == intent, "workspace transaction marker mismatch");
                true
            }
            Err(e) if e.raw_os_error() == Some(2) => false,
            Err(e) => return Err(e.into()),
        };
        Ok((tx, intent, committed))
    }
    pub(super) fn read_committed_artifact(&self,lease:&WorkspaceLease,id:Uuid,path:&RelativePath,sha:&str,max:usize)
        ->Result<(MutationReceipt,WorkspaceRead,Option<Vec<u8>>)>{
        let _g=self.gate()?;self.verify(lease)?;
        let (tx,receipt,committed)=self.transaction_record(lease,id)?;
        ensure!(committed&&receipt.target==path.as_str()&&receipt.after_sha256.as_deref()==Some(sha)&&
            matches!(receipt.kind,MutationKind::Create|MutationKind::Replace|MutationKind::Restore),"artifact committed receipt mismatch");
        let (parent,name)=self.parent(path)?;
        let mut file=open_file(&parent,&name,false)?;
        let (current,bytes)=capture_handle(&mut file,Some((0,max)))?;
        ensure!(current.sha256==sha&&current.size==bytes.len() as u64,"artifact revision changed or exceeds bound");
        let before=if receipt.kind==MutationKind::Replace{
            let (previous,data)=capture(&tx,CONTENT,Some((0,max)))?;
            ensure!(receipt.before_sha256.as_deref()==Some(previous.sha256.as_str()),"retained artifact digest mismatch");
            (previous.size==data.len() as u64).then_some(data)
        }else{None};
        let (again_current,_)=capture_handle(&mut file,None)?;
        ensure!(again_current==current,"artifact changed during retained revision read");
        self.verify(lease)?;self.verify_parent(path,&parent)?;check_name(&file,&name)?;
        ensure!(attrs(&file)?.0==current.id,"artifact file identity changed");
        let (_,again,done)=self.transaction_record(lease,id)?;
        ensure!(done&&again==receipt,"artifact committed receipt changed");
        Ok((receipt,WorkspaceRead{path:path.as_str().into(),offset:0,bytes,total_bytes:current.size,sha256:current.sha256},before))
    }
    /// Digest-only native evidence. All paths are opened via the existing
    /// checked relative NT/Win32 handles. Keep the current file, retained
    /// replacement file, and intent/commit marker handles pinned (no write
    /// or delete sharing) until the complete proof is released.
    pub(super) fn verify_committed_artifact(
        &self,
        lease: &WorkspaceLease,
        id: Uuid,
        path: &RelativePath,
        sha: &str,
        expected_previous: Option<&str>,
        current: &dyn Fn() -> bool,
    ) -> Result<WorkspaceArtifactVerification> {
        let active = || current() && !lease.is_revoked();
        ensure!(active(), "workspace verification authorization unavailable");
        let _g = self.gate()?;
        ensure!(active(), "workspace verification authorization unavailable");
        self.verify(lease)?;
        let (tx, receipt, committed) = self.transaction_record(lease, id)?;
        ensure!(committed, "artifact committed receipt mismatch");
        validate_workspace_artifact_receipt(
            &receipt, lease.project_id, id, path, sha, expected_previous,
        )?;

        // Reopen each exact marker using the pinned tx handle, authenticate
        // its complete bounded JSON and hold both read handles. No attacker
        // controlled filename, path concatenation, or file content release.
        let mut intent_file = open_file(&tx, INTENT, false)?;
        let mut commit_file = open_file(&tx, COMMITTED, false)?;
        let marker = |file: &mut File| -> Result<Snapshot> {
            ensure!(
                attrs(file)?.1 <= MAX_RECORD as u64,
                "artifact transaction marker exceeds bound"
            );
            let (snapshot, bytes) =
                capture_handle_guarded(file, Some((0, MAX_RECORD)), &active)?;
            ensure!(
                snapshot.size == bytes.len() as u64,
                "artifact transaction marker exceeds bound"
            );
            let actual: MutationReceipt = serde_json::from_slice(&bytes)?;
            ensure!(actual == receipt, "artifact committed receipt changed");
            Ok(snapshot)
        };
        let intent_snapshot = marker(&mut intent_file)?;
        let commit_snapshot = marker(&mut commit_file)?;

        let (parent, name) = self.parent(path)?;
        let mut file = open_file(&parent, &name, false)?;
        let current_snapshot = capture_handle_guarded(&mut file, None, &active)?.0;
        ensure!(current_snapshot.sha256 == sha, "artifact revision changed");

        let mut retained = if receipt.kind == MutationKind::Replace {
            let mut previous_file = open_file(&tx, CONTENT, false)?;
            let prior = capture_handle_guarded(&mut previous_file, None, &active)?.0;
            ensure!(
                receipt.before_sha256.as_deref() == Some(prior.sha256.as_str()),
                "retained artifact digest mismatch"
            );
            Some((previous_file, prior))
        } else {
            None
        };

        // Verify the full byte digests again, not just names or timestamps.
        // The read handles remain pinned across both passes and root/marker
        // checks, with cancellation and revocation checked per 64KiB chunk.
        ensure!(
            capture_handle_guarded(&mut file, None, &active)?.0 == current_snapshot,
            "artifact changed during verification"
        );
        if let Some((previous_file, prior)) = &mut retained {
            ensure!(
                capture_handle_guarded(previous_file, None, &active)?.0 == *prior,
                "retained artifact changed during verification"
            );
        }
        ensure!(active(), "workspace verification authorization unavailable");
        self.verify(lease)?;
        self.verify_parent(path, &parent)?;
        let (again_tx, again, done) = self.transaction_record(lease, id)?;
        ensure!(
            done && again == receipt && again_tx.id == tx.id && ids(&again_tx)? == ids(&tx)?,
            "artifact committed receipt changed"
        );
        validate_workspace_artifact_receipt(
            &again, lease.project_id, id, path, sha, expected_previous,
        )?;
        // Confirm the exact pinned handles still have their canonical names
        // and secure file identities. attrs() also rechecks DACL, reparse,
        // link-count and alternate stream policy on each opened file.
        let check_pinned = |file: &File, name: &str, snapshot: &Snapshot| -> Result<()> {
            check_name(file, name)?;
            ensure!(
                attrs(file)? == (snapshot.id, snapshot.size, snapshot.mtime, snapshot.ctime),
                "artifact pinned file changed"
            );
            Ok(())
        };
        check_pinned(&file, &name, &current_snapshot)?;
        if let Some((previous_file, prior)) = &retained {
            check_pinned(previous_file, CONTENT, prior)?;
        }
        ensure!(
            marker(&mut intent_file)? == intent_snapshot
                && marker(&mut commit_file)? == commit_snapshot,
            "artifact pinned transaction marker changed"
        );
        check_pinned(&intent_file, INTENT, &intent_snapshot)?;
        check_pinned(&commit_file, COMMITTED, &commit_snapshot)?;
        ensure!(active(), "workspace verification authorization unavailable");
        Ok(WorkspaceArtifactVerification {
            receipt,
            current_bytes: current_snapshot.size,
            previous_bytes: retained.as_ref().map(|(_, prior)| prior.size),
        })
    }
    pub(super) fn transactions(
        &self,
        lease: &WorkspaceLease,
        after: Option<Uuid>,
        limit: usize,
    ) -> Result<TransactionList> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let mut entries = Vec::new();
        let mut skipped = 0;
        for name in names(&self.txns, MAX_TRANSACTION_SCAN)? {
            let Ok(id) = Uuid::parse_str(&name) else {
                skipped += 1;
                continue;
            };
            if id.to_string() != name {
                skipped += 1;
                continue;
            }
            if after.is_some_and(|v| id <= v) {
                continue;
            }
            let Ok((tx, receipt, committed)) = self.transaction_record(lease, id) else {
                skipped += 1;
                continue;
            };
            let retained_content = open_file(&tx, CONTENT, false).is_ok();
            entries.push(TransactionEntry {
                receipt,
                committed,
                retained_content,
            });
            if entries.len() > limit {
                break;
            }
        }
        entries.sort_by_key(|v| v.receipt.id);
        let truncated = entries.len() > limit;
        entries.truncate(limit);
        self.verify(lease)?;
        Ok(TransactionList {
            entries,
            truncated,
            skipped_invalid: skipped,
        })
    }
    fn restore_source(
        &self,
        lease: &WorkspaceLease,
        id: Uuid,
    ) -> Result<(Directory, MutationReceipt, Snapshot, bool)> {
        let (tx, intent, committed) = self.transaction_record(lease, id)?;
        ensure!(
            matches!(intent.kind, MutationKind::Delete | MutationKind::Replace),
            "transaction has no original content for restore"
        );
        let (snapshot, _) = capture(&tx, CONTENT, None)?;
        ensure!(
            Some(&snapshot.sha256) == intent.before_sha256.as_ref(),
            "workspace trash content failed verification"
        );
        Ok((tx, intent, snapshot, !committed))
    }
    pub(super) fn review_restore(
        &self,
        lease: &WorkspaceLease,
        id: Uuid,
        path: &RelativePath,
        expected: &str,
    ) -> Result<RestoreReview> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let (_, _, snapshot, pending) = self.restore_source(lease, id)?;
        ensure!(
            snapshot.sha256 == expected,
            "workspace restore digest mismatch"
        );
        let (parent, name) = self.parent(path)?;
        ensure_missing(&parent, &name)?;
        self.verify(lease)?;
        self.verify_parent(path, &parent)?;
        let mut record = receipt(
            lease,
            MutationKind::Restore,
            path,
            None,
            Some(snapshot.sha256.clone()),
            Some(id),
        );
        record.source_was_pending = pending;
        Ok(RestoreReview {
            receipt: record,
            lease_id: lease.lease_id,
            expected: snapshot,
            parent_id: parent.id,
        })
    }
    pub(super) fn apply_restore(
        &self,
        lease: &WorkspaceLease,
        review: RestoreReview,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let path = RelativePath::new(&review.receipt.target)?;
        let (parent, name) = self.parent(&path)?;
        ensure!(
            parent.id == review.parent_id,
            "workspace parent replaced since review"
        );
        parent.sync()?;
        ensure_missing(&parent, &name)?;
        let (source, _, snapshot, pending) = self.restore_source(
            lease,
            review
                .receipt
                .restore_of
                .context("missing restore source")?,
        )?;
        ensure!(
            snapshot == review.expected && pending == review.receipt.source_was_pending,
            "workspace trash changed since review"
        );
        let mut input = open_file(&source, CONTENT, false)?;
        ensure!(
            capture_handle(&mut input, None)?.0 == review.expected,
            "workspace trash changed"
        );
        let tx = self.begin(&review.receipt)?;
        let mut output = new_file(&tx, STAGED)?;
        input.seek(SeekFrom::Start(0))?;
        let size = io::copy(&mut (&mut input).take(MAX_FILE_BYTES + 1), &mut output)?;
        ensure!(
            size == review.expected.size,
            "workspace trash size mismatch"
        );
        output.sync_all()?;
        tx.sync()?;
        let prepared = capture_handle(&mut output, None)?.0;
        ensure!(
            prepared.sha256 == review.expected.sha256
                && capture_handle(&mut input, None)?.0 == review.expected,
            "workspace trash changed during restore"
        );
        self.verify(lease)?;
        self.verify_parent(&path, &parent)?;
        ensure_missing(&parent, &name)?;
        let result = (|| -> Result<()> {
            rename_guarded(&output, &parent, &name, &|| {
                !lease.is_revoked() && current()
            })?;
            output.sync_all()?;
            ensure!(
                same_moved(&capture_handle(&mut output, None)?.0, &prepared),
                "workspace restore changed during publication"
            );
            Ok(())
        })();
        if let Err(e) = result {
            let _ = parent.sync();
            let _ = tx.sync();
            return Err(e).with_context(|| {
                format!(
                    "workspace restore incomplete; inspect retained transaction {}",
                    review.receipt.id
                )
            });
        }
        self.finish(&tx, &parent, &review.receipt)
    }
    pub(super) fn review_create_dir(
        &self,
        lease: &WorkspaceLease,
        path: &RelativePath,
    ) -> Result<DirectoryReview> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let (parent, name) = self.parent(path)?;
        ensure_missing(&parent, &name)?;
        self.verify(lease)?;
        self.verify_parent(path, &parent)?;
        Ok(DirectoryReview {
            receipt: receipt(lease, MutationKind::CreateDirectory, path, None, None, None),
            lease_id: lease.lease_id,
            parent_id: parent.id,
        })
    }
    pub(super) fn apply_create_dir(
        &self,
        lease: &WorkspaceLease,
        review: DirectoryReview,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        let _g = self.gate()?;
        self.verify(lease)?;
        let path = RelativePath::new(&review.receipt.target)?;
        let (parent, name) = self.parent(&path)?;
        ensure!(
            parent.id == review.parent_id,
            "workspace parent replaced since review"
        );
        parent.sync()?;
        ensure_missing(&parent, &name)?;
        let tx = self.begin(&review.receipt)?;
        self.verify(lease)?;
        self.verify_parent(&path, &parent)?;
        ensure_missing(&parent, &name)?;
        mkdir_guarded(&parent, &name, &|| !lease.is_revoked() && current()).with_context(|| {
            format!(
                "workspace directory creation incomplete; inspect retained transaction {}",
                review.receipt.id
            )
        })?;
        self.finish(&tx, &parent, &review.receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        library: PathBuf,
        id: Uuid,
    }
    impl Fixture {
        fn new() -> Result<Self> {
            let temp = tempfile::tempdir()?;
            let root = temp.path().join("project");
            let library = temp.path().join("library");
            fs::create_dir(&root)?;
            fs::create_dir(&library)?;
            Ok(Self {
                _temp: temp,
                root: root.canonicalize()?,
                library: library.canonicalize()?,
                id: Uuid::new_v4(),
            })
        }
        fn review(&self) -> Result<WorkspaceRootReview> {
            WorkspaceRootReview::new(self.id, &self.root, &self.library)
        }
        fn lease(&self) -> Result<WorkspaceLease> {
            self.review()?.approve(true, WorkspaceRights::ALL)
        }
    }
    fn p(s: &str) -> RelativePath {
        RelativePath::new(s).unwrap()
    }

    #[test]
    fn ntfs_tmp_preparation_preserves_existing_file_and_refuses_replacement()->Result<()>{
        let f=Fixture::new()?;
        let lease=f.lease()?;
        assert!(lease.prepare_temporary_directory(false,&||true).is_err());
        assert!(!f.root.join("tmp").exists());
        let proof=lease.prepare_temporary_directory(true,&||true)?;
        lease.revalidate_temporary_directory(&proof)?;
        fs::write(f.root.join("tmp/output.log"),b"retained temporary bytes")?;
        lease.prepare_temporary_directory(true,&||true)?;
        assert_eq!(fs::read(f.root.join("tmp/output.log"))?,b"retained temporary bytes");
        fs::rename(f.root.join("tmp"),f.root.join("retained-tmp"))?;
        fs::write(f.root.join("tmp"),b"do not overwrite")?;
        assert!(lease.prepare_temporary_directory(true,&||true).is_err());
        assert!(lease.revalidate_temporary_directory(&proof).is_err());
        assert_eq!(fs::read(f.root.join("tmp"))?,b"do not overwrite");
        assert_eq!(fs::read(f.root.join("retained-tmp/output.log"))?,b"retained temporary bytes");
        Ok(())
    }

    // Must be executed on real Windows NTFS, not inferred from a cross-link.
    #[test]
    fn ntfs_roundtrip_and_pending_restore() -> Result<()> {
        let f = Fixture::new()?;
        assert!(f.review()?.approve(false, WorkspaceRights::ALL).is_err());
        assert!(!f.root.join(CONTROL).exists());
        let lease = f.lease()?;
        assert!(f.lease().is_err());
        let d = p("data");
        lease.apply_create_dir(lease.review_create_dir(&d)?, true)?;
        let path = p("data/result.csv");
        lease.apply_write(
            lease.review_write(&path, WriteExpectation::Missing, b"old".to_vec())?,
            true,
        )?;
        let old_hash = hash(b"old");
        let replaced = lease.apply_write(
            lease.review_write(
                &path,
                WriteExpectation::Sha256(old_hash.clone()),
                b"new".to_vec(),
            )?,
            true,
        )?;
        assert_eq!(lease.read(&path, 0, 8)?.bytes, b"new");
        assert_eq!(lease.list(Some(&d), 8)?.entries.len(), 1);
        let new_hash = hash(b"new");
        let deleted = lease.apply_delete(lease.review_delete(&path, &new_hash)?, true)?;
        assert!(!f.root.join(path.as_str()).exists());
        let transactions = lease.transactions(16)?;
        assert_eq!(transactions.entries.len(), 4);
        assert!(transactions.entries.iter().all(|v| v.committed));
        drop(lease);
        // Simulate interruption: original moved but commit marker missing.
        fs::remove_file(
            f.root
                .join(CONTROL)
                .join(TXNS)
                .join(deleted.id.to_string())
                .join(COMMITTED),
        )?;
        let lease = f.lease()?;
        let pending = lease.review_restore(deleted.id, &path, &new_hash)?;
        assert!(pending.receipt().source_was_pending);
        lease.apply_restore(pending, true)?;
        lease.apply_restore(
            lease.review_restore(replaced.id, &p("original.csv"), &old_hash)?,
            true,
        )?;
        assert_eq!(fs::read(f.root.join("original.csv"))?, b"old");
        assert_eq!(fs::read(f.root.join(path.as_str()))?, b"new");
        assert!(lease
            .transactions(16)?
            .entries
            .iter()
            .any(|e| e.receipt.id == replaced.id && e.retained_content));
        Ok(())
    }

    // Native Windows-only regression. Cross-typing this test is not proof
    // that Windows DACL/share-mode/NTFS behavior has been exercised.
    #[test]
    fn ntfs_digest_only_artifact_verifies_full_retained_bytes_and_cancels() -> Result<()> {
        use std::cell::Cell;
        let f = Fixture::new()?;
        let lease = f.lease()?;
        let path = p("result.bin");
        let old = vec![0x41; MAX_READ_BYTES + 17];
        let new = vec![0x42; MAX_READ_BYTES * 2 + 23];
        let old_sha = hash(&old);
        let new_sha = hash(&new);
        let created = lease.apply_write(
            lease.review_write(&path, WriteExpectation::Missing, old.clone())?,
            true,
        )?;
        let original = lease.verify_committed_artifact(
            created.id, &path, &old_sha, None, &|| true,
        )?;
        assert_eq!(original.current_bytes, old.len() as u64);
        assert_eq!(original.previous_bytes, None);
        let replaced = lease.apply_write(
            lease.review_write(&path, WriteExpectation::Sha256(old_sha.clone()), new.clone())?,
            true,
        )?;
        let check = |previous: Option<&str>| {
            lease.verify_committed_artifact(
                replaced.id, &path, &new_sha, previous, &|| true,
            )
        };
        let verified = check(Some(&old_sha))?;
        assert_eq!(verified.receipt, replaced);
        assert_eq!(verified.current_bytes, new.len() as u64);
        assert_eq!(verified.previous_bytes, Some(old.len() as u64));
        assert_eq!(check(None)?.previous_bytes, Some(old.len() as u64));
        assert!(check(Some(&hash(b"not previous"))).is_err());
        assert!(lease.verify_committed_artifact(
            created.id, &path, &old_sha, None, &|| true,
        ).is_err());
        assert!(lease.verify_committed_artifact(
            replaced.id, &p("other.bin"), &new_sha, Some(&old_sha), &|| true,
        ).is_err());
        assert!(lease.verify_committed_artifact(
            replaced.id, &path, &new_sha, Some(&old_sha), &|| false,
        ).is_err());

        // Verify cancellation is checked while hashing a large held file,
        // not merely once before opening it or after the final digest.
        let (parent, name) = lease.inner.parent(&path)?;
        let mut handle = open_file(&parent, &name, false)?;
        let calls = Cell::new(0u32);
        let live = || {
            calls.set(calls.get() + 1);
            calls.get() < 4
        };
        assert!(capture_handle_guarded(&mut handle, None, &live).is_err());
        assert!(calls.get() >= 4);
        drop(handle);

        let tx = f.root.join(CONTROL).join(TXNS).join(replaced.id.to_string());
        // Since these are test-owned bytes, mutate the retained evidence and
        // the terminal marker deliberately to ensure they fail closed.
        let retained = tx.join(CONTENT);
        fs::write(&retained, b"tampered")?;
        assert!(check(None).is_err());
        assert_eq!(fs::read(f.root.join(path.as_str()))?, new);
        fs::write(&retained, &old)?;
        assert!(check(Some(&old_sha)).is_ok());
        fs::remove_file(tx.join(COMMITTED))?;
        assert!(check(None).is_err());
        assert_eq!(fs::read(&retained)?, old);
        assert_eq!(fs::read(f.root.join(path.as_str()))?, new);
        lease.revoke();
        assert!(check(None).is_err());
        drop(lease);
        let denied = f.review()?.approve(true, WorkspaceRights {
            list: true, read: false, write: false, delete: false,
        })?;
        let denied_error = denied.verify_committed_artifact(
            replaced.id, &path, &new_sha, None, &|| true,
        ).unwrap_err();
        assert!(denied_error.to_string().contains("workspace permission denied"));
        Ok(())
    }

    #[test]
    fn ntfs_rejects_hardlinks_streams_and_stale_reviews() -> Result<()> {
        let f = Fixture::new()?;
        let lease = f.lease()?;
        let outside = f.library.join("secret");
        fs::write(&outside, b"outside")?;
        fs::hard_link(&outside, f.root.join("hard"))?;
        fs::write(f.root.join("ads"), b"primary")?;
        fs::write(f.root.join("ads:alternate"), b"hidden")?;
        for name in ["hard", "ads"] {
            assert!(lease.read(&p(name), 0, 32).is_err(), "{name}");
            assert!(
                lease.review_delete(&p(name), &hash(b"outside")).is_err(),
                "{name}"
            );
        }
        let r = lease.review_write(&p("new"), WriteExpectation::Missing, b"ours".to_vec())?;
        fs::write(f.root.join("new"), b"theirs")?;
        assert!(lease.apply_write(r, true).is_err());
        assert_eq!(fs::read(f.root.join("new"))?, b"theirs");
        let deletion = lease.review_delete(&p("new"), &hash(b"theirs"))?;
        fs::write(f.root.join("new"), b"changed")?;
        assert!(lease.apply_delete(deletion, true).is_err());
        assert_eq!(fs::read(f.root.join("new"))?, b"changed");
        assert_eq!(fs::read(&outside)?, b"outside");
        assert!(WorkspaceRootReview::new(f.id, &f.library, &f.library).is_err());
        assert!(lease.list(None, 32)?.skipped_unsafe >= 2);
        lease.revoke();
        assert!(lease.read(&p("new"), 0, 32).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "run on Windows with Developer Mode or symlink privilege"]
    fn ntfs_reparse_file_and_directory_refused() -> Result<()> {
        let f = Fixture::new()?;
        let lease = f.lease()?;
        let outside = f.library.join("secret");
        fs::write(&outside, b"outside")?;
        std::os::windows::fs::symlink_file(&outside, f.root.join("symlink"))?;
        std::os::windows::fs::symlink_dir(&f.library, f.root.join("linkdir"))?;
        assert!(lease.read(&p("symlink"), 0, 32).is_err());
        assert!(lease.read(&p("linkdir/secret"), 0, 32).is_err());
        assert!(lease.list(Some(&p("linkdir")), 8).is_err());
        assert!(lease
            .review_write(
                &p("linkdir/new"),
                WriteExpectation::Missing,
                b"bad".to_vec()
            )
            .is_err());
        assert!(!f.library.join("new").exists());
        assert_eq!(fs::read(&outside)?, b"outside");
        Ok(())
    }

    #[test]
    fn nt_path_component_and_handle_layout_guards() {
        for bad in [
            "",
            "..",
            "a:b",
            "a/b",
            "a\\b",
            "NUL",
            "ab.",
            "COM¹.txt",
            "foo?bar",
        ] {
            assert!(component(bad).is_err(), "accepted {bad}");
        }
        assert!(component("结果.csv").is_ok());
        assert_eq!(size_of::<IoStatusBlock>(), 2 * size_of::<usize>());
        assert_eq!(
            offset_of!(ObjectAttributes, root_directory),
            if size_of::<usize>() == 8 { 8 } else { 4 }
        );
        assert!(offset_of!(FILE_RENAME_INFO, FileName) >= 2 * size_of::<usize>());
    }
}
