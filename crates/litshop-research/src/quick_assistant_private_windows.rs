//! Windows private Quick Assistant cleanup candidate (local fixed NTFS).
//! This is an owner data boundary, NOT an MXC/process sandbox. The production
//! platform acceptance gate remains held until real native tests pass.
//! Use documented Win32 pinned ancestors and exact deletion handles; no
//! recursive removal and no undocumented NtCreateFile flag combinations.
use super::quick_assistant_lifecycle::{QuickAssistantState,QuickAssistantPhase,QuickArtifactCandidate};
use anyhow::{ensure,Context,Result};
use sha2::{Digest,Sha256};
use std::{fs::{self,File,OpenOptions},io::{Read,Write,Seek,SeekFrom},os::windows::{ffi::OsStrExt,fs::OpenOptionsExt,io::{AsRawHandle,FromRawHandle}},
    path::{Component,Path,PathBuf,Prefix},ptr::{null,null_mut}};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{CloseHandle,LocalFree,HANDLE,INVALID_HANDLE_VALUE,GENERIC_READ,GENERIC_WRITE},
    Security::{Authorization::{ConvertSidToStringSidW,ConvertStringSecurityDescriptorToSecurityDescriptorW,GetSecurityInfo,SE_FILE_OBJECT},
        EqualSid,GetAce,GetSecurityDescriptorControl,GetTokenInformation,IsValidAcl,IsValidSid,ACCESS_ALLOWED_ACE,ACL,
        CONTAINER_INHERIT_ACE,DACL_SECURITY_INFORMATION,OBJECT_INHERIT_ACE,INHERITED_ACE,OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR,PSID,SECURITY_ATTRIBUTES,SE_DACL_PROTECTED,TOKEN_QUERY,TOKEN_USER,TokenUser},
    Storage::FileSystem::*,System::Threading::{GetCurrentProcess,OpenProcessToken},
};
const JOURNAL_LIMIT:u64=16*1024;
const ARTIFACT_LIMIT:usize=16*1024*1024;
const ERROR_HANDLE_EOF_VALUE:i32=38;
const DELETE_ACCESS:u32=0x00010000;
const DRIVE_FIXED_VALUE:u32=3;
const FILE_PERSISTENT_ACLS_VALUE:u32=8;
const SDDL_REVISION_1:u32=1;

fn win(ok:i32,what:&str)->Result<()> {
    if ok==0 {return Err(std::io::Error::last_os_error()).context(what.to_owned());}
    Ok(())
}
fn wide(path:&Path)->Result<Vec<u16>>{
    let mut w:Vec<u16>=path.as_os_str().encode_wide().collect();
    ensure!(!w.contains(&0)&&w.len()<32760,"invalid Windows quick assistant path");
    w.push(0);Ok(w)
}
struct LocalAllocation(*mut core::ffi::c_void);
impl Drop for LocalAllocation {
    fn drop(&mut self){if !self.0.is_null(){unsafe {LocalFree(self.0);}}}
}
struct Token(HANDLE);
impl Drop for Token {fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
struct CurrentSid{storage:Vec<usize>}
impl CurrentSid{
    fn load()->Result<Self>{
        let mut raw:HANDLE=null_mut();
        win(unsafe{OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut raw)},"open process token")?;
        let token=Token(raw);let mut n=0;
        unsafe{GetTokenInformation(token.0,TokenUser,null_mut(),0,&mut n);}
        ensure!(n>=std::mem::size_of::<TOKEN_USER>() as u32&&n<=65536,"invalid Windows SID size");
        let mut storage=vec![0usize;(n as usize).div_ceil(std::mem::size_of::<usize>())];
        win(unsafe{GetTokenInformation(token.0,TokenUser,storage.as_mut_ptr().cast(),n,&mut n)},"read current user token")?;
        let result=Self{storage};ensure!(unsafe{IsValidSid(result.sid())}!=0,"invalid token SID");
        Ok(result)
    }
    fn sid(&self)->PSID{unsafe{(*(self.storage.as_ptr().cast::<TOKEN_USER>())).User.Sid}}
    fn text(&self)->Result<String>{
        let mut raw:*mut u16=null_mut();
        win(unsafe{ConvertSidToStringSidW(self.sid(),&mut raw)},"convert token SID")?;
        let _guard=LocalAllocation(raw.cast());
        ensure!(!raw.is_null(),"missing SID string");
        let mut n=0usize;
        while n<256&&unsafe{*raw.add(n)}!=0{n+=1;}
        ensure!(n<256,"oversized Windows SID");
        let s=String::from_utf16(unsafe{std::slice::from_raw_parts(raw,n)})?;
        ensure!(s.starts_with("S-")&&s.bytes().all(|b|b==b'S'||b==b'-'||b.is_ascii_digit()),"invalid SID string");
        Ok(s)
    }
}

fn canonical_local(path:&Path)->Result<PathBuf>{
    ensure!(path.is_absolute()&&path.to_str().is_some_and(|s|s.len()<=4096&&!s.chars().any(char::is_control)),"quick assistant path must be bounded absolute UTF-8");
    let first=path.components().next().context("empty quick assistant path")?;
    let drive=match first{
        Component::Prefix(p)=>match p.kind(){Prefix::Disk(d)|Prefix::VerbatimDisk(d)=>d,_=>anyhow::bail!("quick assistant workspace requires local fixed drive")},
        _=>anyhow::bail!("invalid Windows drive"),
    };
    // Check drive type before canonicalization, so a UNC/network alias cannot
    // be opened simply because it resolves to a path-looking string.
    let drive_root=format!("{}:\\",drive as char);
    ensure!(unsafe{GetDriveTypeW(wide(Path::new(&drive_root))?.as_ptr())}==DRIVE_FIXED_VALUE,"quick assistant drive is not fixed local storage");
    let canonical=path.canonicalize()?;
    let same_local=matches!(canonical.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::VerbatimDisk(d) if d.eq_ignore_ascii_case(&drive)));
    ensure!(same_local,"quick assistant drive resolved elsewhere");
    // Accept conventional or verbatim drive spelling, never aliases, dots,
    // junctions, case aliases or short filenames. Callers can choose canonical
    // spelling explicitly in the native review.
    let text=path.to_str().context("invalid quick assistant path")?;
    let prefixed=if text.starts_with(r"\\?\"){path.to_owned()}else{PathBuf::from(format!(r"\\?\{text}"))};
    ensure!(canonical==prefixed,"quick assistant path must be canonical");
    Ok(canonical)
}

#[derive(Debug,Clone,PartialEq,Eq)]
struct Identity {volume:u64,id:[u8;16],born:i64}
impl Identity{
    fn digest(&self)->String{
        let mut h=Sha256::new();h.update(b"lit-quick-windows-v1\0");h.update(self.volume.to_le_bytes());h.update(self.id);h.update(self.born.to_le_bytes());format!("{:x}",h.finalize())
    }
}
fn inspect_handle(file:&File,directory:bool)->Result<Identity>{
    let h=file.as_raw_handle();
    let mut standard=FILE_STANDARD_INFO::default();
    win(unsafe{GetFileInformationByHandleEx(h,FileStandardInfo,(&mut standard as *mut FILE_STANDARD_INFO).cast(),std::mem::size_of::<FILE_STANDARD_INFO>() as u32)},"inspect quick assistant object type")?;
    ensure!(unsafe{GetFileType(h)}==FILE_TYPE_DISK&&!standard.DeletePending&&standard.Directory==directory,"quick assistant object not a stable disk member");
    let mut basic=FILE_BASIC_INFO::default();let mut id=FILE_ID_INFO::default();
    win(unsafe{GetFileInformationByHandleEx(h,FileBasicInfo,(&mut basic as *mut FILE_BASIC_INFO).cast(),std::mem::size_of::<FILE_BASIC_INFO>() as u32)},"read Windows object attributes")?;
    win(unsafe{GetFileInformationByHandleEx(h,FileIdInfo,(&mut id as *mut FILE_ID_INFO).cast(),std::mem::size_of::<FILE_ID_INFO>() as u32)},"read Windows file ID")?;
    ensure!(basic.CreationTime>0&&id.FileId.Identifier!=[0;16]
        &&basic.FileAttributes&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DEVICE)==0
        &&(basic.FileAttributes&FILE_ATTRIBUTE_DIRECTORY!=0)==directory,"quick assistant object is reparse/wrong type or has no stable ID");
    let mut flags=0;let mut name=[0u16;32];
    win(unsafe{GetVolumeInformationByHandleW(h,null_mut(),0,null_mut(),null_mut(),&mut flags,name.as_mut_ptr(),name.len() as u32)},"verify quick assistant volume")?;
    let fs_name=String::from_utf16(&name[..name.iter().position(|v|*v==0).unwrap_or(name.len())])?;
    ensure!(fs_name=="NTFS"&&flags&FILE_PERSISTENT_ACLS_VALUE!=0,"quick assistant storage requires local NTFS persistent ACLs");
    if !directory{
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        win(unsafe{GetFileInformationByHandle(h,&mut info)},"inspect quick assistant file link count")?;
        ensure!(info.nNumberOfLinks==1,"quick assistant registration or lease has multiple hard links");
    }
    Ok(Identity{volume:id.VolumeSerialNumber,id:id.FileId.Identifier,born:basic.CreationTime})
}
fn verify_owner(file:&File,directory:bool,strict:bool)->Result<Identity>{
    let identity=inspect_handle(file,directory)?;
    let user=CurrentSid::load()?;
    let mut owner:PSID=null_mut();let mut dacl:*mut ACL=null_mut();let mut raw:PSECURITY_DESCRIPTOR=null_mut();
    let status=unsafe{GetSecurityInfo(file.as_raw_handle(),SE_FILE_OBJECT,OWNER_SECURITY_INFORMATION|DACL_SECURITY_INFORMATION,&mut owner,null_mut(),&mut dacl,null_mut(),&mut raw)};
    let _guard=LocalAllocation(raw.cast());
    ensure!(status==0&&!owner.is_null()&&!dacl.is_null()&&!raw.is_null(),"cannot verify quick assistant owner and DACL");
    ensure!(unsafe{IsValidSid(owner)!=0&&EqualSid(owner,user.sid())!=0&&IsValidAcl(dacl)!=0},"quick assistant object owner/DACL invalid");
    let mut control=0u16;let mut revision=0u32;
    win(unsafe{GetSecurityDescriptorControl(raw,&mut control,&mut revision)},"inspect quick assistant descriptor protection")?;
    ensure!((!strict||control&SE_DACL_PROTECTED!=0)&&unsafe{(*dacl).AceCount}==1,"quick assistant object must have protected single-user DACL");
    let mut ace=null_mut();
    win(unsafe{GetAce(dacl,0,&mut ace)},"inspect quick assistant single-user ACE")?;
    ensure!(!ace.is_null(),"missing quick assistant ACE");
    let a=ace.cast::<ACCESS_ALLOWED_ACE>();
    let expected_flags=if directory{(OBJECT_INHERIT_ACE|CONTAINER_INHERIT_ACE) as u8}else{0};
    let h=unsafe{(*a).Header};
    ensure!(h.AceType==0&&(if strict{h.AceFlags==expected_flags}else{h.AceFlags&!((OBJECT_INHERIT_ACE|CONTAINER_INHERIT_ACE|INHERITED_ACE) as u8)==0})&&h.AceSize as usize>=std::mem::size_of::<ACCESS_ALLOWED_ACE>(),"unexpected quick assistant ACE type/flags");
    let sid=unsafe{std::ptr::addr_of_mut!((*a).SidStart).cast()};
    ensure!(unsafe{(*a).Mask==FILE_ALL_ACCESS&&IsValidSid(sid)!=0&&EqualSid(sid,user.sid())!=0},"quick assistant DACL is not current-user full access only");
    Ok(identity)
}
fn verify_private(file:&File,directory:bool)->Result<Identity>{verify_owner(file,directory,true)}
struct SecurityDescriptor(LocalAllocation);
impl SecurityDescriptor{
    fn new(directory:bool)->Result<Self>{
        let sid=CurrentSid::load()?.text()?;
        let inheritance=if directory{"OICI"}else{""};
        let mut s:Vec<u16>=format!("O:{sid}D:P(A;{inheritance};FA;;;{sid})").encode_utf16().collect();s.push(0);
        let mut raw:PSECURITY_DESCRIPTOR=null_mut();
        win(unsafe{ConvertStringSecurityDescriptorToSecurityDescriptorW(s.as_ptr(),SDDL_REVISION_1,&mut raw,null_mut())},"build private Windows ACL")?;
        ensure!(!raw.is_null(),"missing private descriptor");Ok(Self(LocalAllocation(raw.cast())))
    }
    fn attrs(&self)->SECURITY_ATTRIBUTES{SECURITY_ATTRIBUTES{nLength:std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,lpSecurityDescriptor:self.0.0,bInheritHandle:0}}
}

// Hold every ancestor from drive root down, with no FILE_SHARE_DELETE or FILE_SHARE_WRITE.
// This prevents path component rename/replacement by other ordinary
// processes during creation/read. ACLs on the private object itself are
// verified by handles, not by a path security query.
#[derive(Debug)]
struct PinnedPath {path:PathBuf,handles:Vec<File>,identities:Vec<Identity>}
impl PinnedPath{
    fn open(path:&Path)->Result<Self>{
        let path=canonical_local(path)?;
        let mut ancestors:Vec<_>=path.ancestors().filter(|p|p.has_root()).collect();ancestors.reverse();
        let mut handles=Vec::new();let mut identities=Vec::new();
        for p in ancestors{
            let f=OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES|READ_CONTROL)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT).open(p)?;
            identities.push(inspect_handle(&f,true)?);handles.push(f);
        }
        let mut volume=[0u16;32768];
        let root=handles.first().context("missing quick assistant volume")?;
        let n=unsafe{GetFinalPathNameByHandleW(root.as_raw_handle(),volume.as_mut_ptr(),volume.len() as u32,VOLUME_NAME_GUID|FILE_NAME_NORMALIZED)} as usize;
        ensure!(n>0&&n<volume.len(),"quick assistant volume identity unavailable");
        let volume=String::from_utf16(&volume[..n])?;
        ensure!(volume.strip_prefix(r"\\?\Volume{").and_then(|v|v.split_once('}')).is_some_and(|(id,tail)|Uuid::parse_str(id).is_ok()&&(tail.is_empty()||tail=="\\")),"quick assistant requires a real physical volume root, not SUBST");
        ensure!(identities.iter().all(|id|id.volume==identities[0].volume),"quick assistant volume boundary changed");
        ensure!(!handles.is_empty()&&canonical_local(&path)?==path,"quick assistant path changed while pinning");
        Ok(Self{path,handles,identities})
    }
    fn identity(&self)->&Identity{self.identities.last().expect("nonempty pinned path")}
    fn verify_pins(&self)->Result<()>{
        ensure!(canonical_local(&self.path)?==self.path,"quick assistant pathname changed");
        for (h,expected) in self.handles.iter().zip(&self.identities){
            ensure!(inspect_handle(h,true)?==*expected,"quick assistant ancestor changed");
        }
        Ok(())
    }
    fn private(&self)->Result<Identity>{
        self.verify_pins()?;
        let id=verify_private(self.handles.last().expect("nonempty pinned path"),true)?;
        ensure!(&id==self.identity(),"quick assistant directory replaced");Ok(id)
    }
}
fn create_directory(parent:&PinnedPath,name:&str)->Result<PinnedPath>{
    ensure!(!name.is_empty()&&name.len()<=96&&name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'),"quick assistant child name invalid");
    parent.verify_pins()?;
    let path=parent.path.join(name);
    let sd=SecurityDescriptor::new(true)?;let attrs=sd.attrs();
    win(unsafe{CreateDirectoryW(wide(&path)?.as_ptr(),&attrs)},"create new private Windows directory")?;
    let result=PinnedPath::open(&path)?;result.private()?;parent.verify_pins()?;
    ensure!(result.identities.starts_with(&parent.identities),"parent replaced during directory creation");
    Ok(result)
}

fn ordinary_child(parent:&PinnedPath,name:&str,strict:bool)->Result<PinnedPath>{
    parent.verify_pins()?;
    crate::study_workspace::RelativePath::new(name)?;
    ensure!(!name.contains('/'),"Quick Assistant requires one component");
    let child=PinnedPath::open(&parent.path.join(name))?;
    ensure!(child.identities.starts_with(&parent.identities)&&child.identities.len()==parent.identities.len()+1
        &&child.path.file_name().and_then(|n|n.to_str())==Some(name),"Quick Assistant child name or parent changed");
    verify_owner(child.handles.last().context("missing child handle")?,true,strict)?;
    parent.verify_pins()?;Ok(child)
}
fn no_overlap(path:&Path,protected:&Path)->Result<()>{
    ensure!(protected.is_absolute()&&!path.starts_with(protected)&&!protected.starts_with(path),"Quick Assistant transient root overlaps protected data");
    match fs::symlink_metadata(protected){
        Ok(_)=>crate::study_project::validate_disjoint(path,protected),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
            let parent=path.ancestors().find(|p|p.is_dir()).context("Missing quick assistant base ancestor")?;
            crate::study_project::validate_disjoint(protected,parent)
        },
        Err(e)=>Err(e.into()),
    }
}
fn no_streams(file:&File,directory:bool)->Result<()>{
    let mut storage=[0u64;512];
    let ok=unsafe{GetFileInformationByHandleEx(file.as_raw_handle(),FileStreamInfo,storage.as_mut_ptr().cast(),(storage.len()*8) as u32)};
    if ok==0{
        let e=std::io::Error::last_os_error();
        // NTFS directories may have no unnamed DATA stream. Only the
        // explicit no-more-streams condition is accepted, not access denied
        // or an unsupported information query.
        if directory&&e.raw_os_error()==Some(ERROR_HANDLE_EOF_VALUE){return Ok(())}
        return Err(e).context("Quick Assistant stream observation unavailable")
    }
    let p=storage.as_ptr().cast::<u8>();let info=unsafe{&*p.cast::<FILE_STREAM_INFO>()};
    let off=std::mem::offset_of!(FILE_STREAM_INFO,StreamName);let n=info.StreamNameLength as usize;
    ensure!(info.NextEntryOffset==0&&n%2==0&&off+n<=storage.len()*8,"Quick Assistant object has additional or unknown data streams");
    let name=unsafe{std::slice::from_raw_parts(p.add(off).cast::<u16>(),n/2)};
    let default="::$DATA".encode_utf16().collect::<Vec<_>>();
    ensure!(name==default.as_slice()&&(!directory||info.StreamSize==0),"Quick Assistant alternate data stream retained");
    Ok(())
}
fn last(dir:&PinnedPath)->Result<&File>{dir.handles.last().context("Missing pinned directory")}
fn only_names(dir:&PinnedPath,expected:&[&str])->Result<bool>{
    dir.private()?;no_streams(last(dir)?,true)?;
    let mut seen=std::collections::BTreeSet::new();
    for entry in fs::read_dir(&dir.path)?{
        let name=entry?.file_name();let Some(name)=name.to_str()else{return Ok(false)};
        let Some(expected)=expected.iter().find(|v|**v==name)else{return Ok(false)};
        if !seen.insert(*expected){return Ok(false)}
    }
    no_streams(last(dir)?,true)?;dir.private()?;Ok(seen.len()==expected.len())
}
fn journal_file(base:&PinnedPath,name:&str,create:bool)->Result<File>{
    base.private()?;
    let path=base.path.join(name);
    let sd=if create{Some(SecurityDescriptor::new(false)?)}else{None};
    let attrs=sd.as_ref().map(|sd|sd.attrs());
    let access=if create{GENERIC_READ|GENERIC_WRITE|READ_CONTROL}else{GENERIC_READ|READ_CONTROL};
    let share=if create{FILE_SHARE_READ}else{FILE_SHARE_READ|FILE_SHARE_WRITE};
    let handle=unsafe{CreateFileW(wide(&path)?.as_ptr(),access,share,attrs.as_ref().map_or(null(),|v|v as *const _),
        if create{CREATE_NEW}else{OPEN_EXISTING},FILE_ATTRIBUTE_NORMAL|FILE_FLAG_OPEN_REPARSE_POINT|if create{FILE_FLAG_WRITE_THROUGH}else{0},null_mut())};
    if handle==INVALID_HANDLE_VALUE||handle.is_null(){return Err(std::io::Error::last_os_error()).context("Quick Assistant journal open refused")}
    let f=unsafe{File::from_raw_handle(handle)};
    verify_private(&f,false)?;no_streams(&f,false)?;
    ensure!(canonical_local(&path)?==path&&inspect_handle(&f,false)?.volume==base.identity().volume,"Quick Assistant journal name/volume changed");
    base.verify_pins()?;Ok(f)
}
fn append_record(file:&mut File,state:&QuickAssistantState)->Result<()>{
    ensure!(state.valid(),"Invalid Quick Assistant journal record");verify_private(file,false)?;no_streams(file,false)?;
    let n=file.metadata()?.len();let mut bytes=serde_json::to_vec(state)?;bytes.push(b'\n');
    ensure!(n.saturating_add(bytes.len() as u64)<=JOURNAL_LIMIT,"Quick Assistant journal exceeds bound");
    ensure!(file.seek(SeekFrom::End(0))?==n,"Quick Assistant journal position changed");
    file.write_all(&bytes)?;file.sync_all()?;Ok(())
}
pub(super) struct RootReview{parent:PinnedPath,base_identity:Option<Identity>,library:PathBuf,research_base:PathBuf}
impl RootReview{
    pub(super) fn prepare(base:&Path,library:&Path,research_base:&Path)->Result<Self>{
        ensure!(base.file_name().and_then(|s|s.to_str())==Some("quick-assistant-transient"),"Fixed Quick Assistant private root required");
        no_overlap(base,library)?;no_overlap(base,research_base)?;
        let parent=PinnedPath::open(base.parent().context("Quick Assistant config parent missing")?)?;
        let path=parent.path.join("quick-assistant-transient");
        let base_identity=match fs::symlink_metadata(&path){
            Ok(_)=>Some(ordinary_child(&parent,"quick-assistant-transient",true)?.private()?),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,
            Err(e)=>return Err(e.into()),
        };
        Ok(Self{parent,base_identity,library:library.to_owned(),research_base:research_base.to_owned()})
    }
    pub(super) fn create(self,state:&QuickAssistantState)->Result<PrivateRoot>{
        ensure!(state.valid()&&state.phase==QuickAssistantPhase::Created,"Invalid Quick Assistant root state");
        let path=self.parent.path.join("quick-assistant-transient");
        self.parent.verify_pins()?;no_overlap(&path,&self.library)?;no_overlap(&path,&self.research_base)?;
        let base=if let Some(expected)=self.base_identity{
            let p=ordinary_child(&self.parent,"quick-assistant-transient",true)?;
            ensure!(p.private()?==expected,"Quick Assistant private base replaced");p
        }else{create_directory(&self.parent,"quick-assistant-transient")?};
        let journal_name=format!("lease-{}.jsonl",state.lease_id);
        let mut journal=journal_file(&base,&journal_name,true)?;
        // CREATE_NEW + no write/delete sharing provides a single writer.
        // No mandatory byte range lock: independent read-only observation
        // must be able to read a stable completed record. A partial record
        // is rejected rather than recovered by the inspector.
        append_record(&mut journal,state)?;
        // NTFS write-through journal first. Directory-entry persistence is
        // not claimed as equivalent to POSIX directory fsync; recovery
        // inspection treats unmatched/orphan UUID directories as unknown.
        let journal_id=verify_private(&journal,false)?;
        let session_name=state.lease_id.to_string();
        let session=create_directory(&base,&session_name)?;
        let workspace=create_directory(&session,"workspace")?;
        let tmp=create_directory(&workspace,"tmp")?;
        let path=workspace.path.clone();
        Ok(PrivateRoot{base,session_name,session:Some(session),workspace:Some(workspace),tmp:Some(tmp),path,
            journal,journal_id,journal_name,last:state.clone(),removed_tmp:false,removed_workspace:false,removed_session:false})
    }
}
pub(super) struct PrivateRoot{
    base:PinnedPath,session_name:String,session:Option<PinnedPath>,workspace:Option<PinnedPath>,tmp:Option<PinnedPath>,
    path:PathBuf,journal:File,journal_id:Identity,journal_name:String,last:QuickAssistantState,
    removed_tmp:bool,removed_workspace:bool,removed_session:bool,
}
impl PrivateRoot{
    pub(super) fn workspace(&self)->&Path{&self.path}
    fn verify_base(&self)->Result<()>{
        self.base.private()?;
        let named=journal_file(&self.base,&self.journal_name,false)?;
        ensure!(verify_private(&named,false)?==self.journal_id&&verify_private(&self.journal,false)?==self.journal_id,"Quick Assistant journal replaced");
        Ok(())
    }
    pub(super) fn append(&mut self,state:&QuickAssistantState)->Result<()>{
        self.verify_base()?;ensure!(state.follows(&self.last),"Invalid Quick Assistant journal transition");
        append_record(&mut self.journal,state)?;self.verify_base()?;self.last=state.clone();Ok(())
    }
    pub(super) fn verify_current(&self)->Result<()>{
        self.verify_base()?;
        self.session.as_ref().context("Quick Assistant session unavailable")?.private()?;
        self.workspace.as_ref().context("Quick Assistant workspace unavailable")?.private()?;
        self.tmp.as_ref().context("Quick Assistant tmp unavailable")?.private()?;
        Ok(())
    }
    fn artifact_parent(&self,path:&str)->Result<(PinnedPath,String)>{
        self.verify_current()?;
        let relative=crate::study_workspace::RelativePath::new(path)?;
        let mut members=relative.as_str().split('/').collect::<Vec<_>>();
        let leaf=members.pop().context("Missing Quick Assistant artifact name")?.to_owned();
        ensure!(members.len()<=32,"Quick Assistant artifact path too deep");
        let workspace=self.workspace.as_ref().context("Missing workspace pin")?;
        let mut parent=PinnedPath::open(&workspace.path)?;
        ensure!(parent.identity()==workspace.identity(),"Quick Assistant workspace replaced");
        for name in members{parent=ordinary_child(&parent,name,false)?;}
        Ok((parent,leaf))
    }
    pub(super) fn read_candidate(&self,path:&str,max_bytes:usize)->Result<QuickArtifactCandidate>{
        ensure!((1..=ARTIFACT_LIMIT).contains(&max_bytes),"Quick Assistant artifact byte limit");
        let (parent,name)=self.artifact_parent(path)?;
        let mut file=open_artifact(&parent,&name,false)?;
        let result=read_artifact(&mut file,max_bytes)?;
        self.verify_current()?;parent.verify_pins()?;
        Ok(result)
    }
    pub(super) fn retire_artifact(&mut self,path:&str,expected_identity:&str,expected_bytes:u64,expected_sha:&str,verify_archive:impl Fn()->Result<()>)->Result<()>{
        ensure!(self.last.phase==QuickAssistantPhase::CleanupPending,"Quick Assistant archive not settled");
        let (parent,name)=self.artifact_parent(path)?;
        // No FILE_SHARE_WRITE/DELETE while held: the DELETE handle itself
        // identifies the ordinary original inode, never a later pathname.
        let mut file=open_artifact(&parent,&name,true)?;
        let candidate=read_artifact(&mut file,ARTIFACT_LIMIT)?;
        ensure!(candidate.identity==expected_identity&&candidate.bytes.len() as u64==expected_bytes
            &&format!("{:x}",Sha256::digest(&candidate.bytes))==expected_sha,"Selected Quick Assistant artifact changed since durable seal");
        verify_archive()?;self.verify_current()?;parent.verify_pins()?;
        ensure!(artifact_stamp(&file,ARTIFACT_LIMIT)?==expected_identity,"Selected artifact changed before retirement");
        mark_delete(&file)?;drop(file);
        verify_absent(&parent.path.join(&name))?;
        self.verify_current()?;Ok(())
    }
    pub(super) fn remove_empty_tree(&mut self)->Result<bool>{
        ensure!(self.last.phase==QuickAssistantPhase::CleanupPending,"Quick Assistant archive not settled");
        self.verify_base()?;
        if self.removed_session{return Ok(true)}
        if !self.removed_tmp{
            let session=self.session.as_ref().context("Uncertain session cleanup")?;
            let workspace=self.workspace.as_ref().context("Uncertain workspace cleanup")?;
            let tmp=self.tmp.as_ref().context("Uncertain tmp cleanup")?;
            if !only_names(session,&["workspace"])?||!only_names(workspace,&["tmp"])?||!only_names(tmp,&[])?{return Ok(false)}
            delete_empty(self.tmp.take().unwrap())?;self.removed_tmp=true;
        }
        if !self.removed_workspace{
            let session=self.session.as_ref().context("Uncertain session cleanup")?;
            let workspace=self.workspace.as_ref().context("Uncertain workspace cleanup")?;
            if !only_names(session,&["workspace"])?||!only_names(workspace,&[])?{return Ok(false)}
            delete_empty(self.workspace.take().unwrap())?;self.removed_workspace=true;
        }
        let session=self.session.as_ref().context("Uncertain session cleanup")?;
        if !only_names(session,&[])?{return Ok(false)}
        delete_empty(self.session.take().unwrap())?;self.removed_session=true;
        verify_absent(&self.base.path.join(&self.session_name))?;self.verify_base()?;Ok(true)
    }
}
fn artifact_stamp(f:&File,max:usize)->Result<String>{
    let id=verify_owner(f,false,false)?;no_streams(f,false)?;
    let mut basic=FILE_BASIC_INFO::default();let mut s=FILE_STANDARD_INFO::default();
    win(unsafe{GetFileInformationByHandleEx(f.as_raw_handle(),FileBasicInfo,(&mut basic as *mut FILE_BASIC_INFO).cast(),std::mem::size_of::<FILE_BASIC_INFO>() as u32)},"Inspect Quick Assistant artifact time")?;
    win(unsafe{GetFileInformationByHandleEx(f.as_raw_handle(),FileStandardInfo,(&mut s as *mut FILE_STANDARD_INFO).cast(),std::mem::size_of::<FILE_STANDARD_INFO>() as u32)},"Inspect Quick Assistant artifact size")?;
    ensure!(s.EndOfFile>=0&&(s.EndOfFile as u64)<=max as u64&&s.NumberOfLinks==1&&!s.DeletePending,"Invalid Quick Assistant artifact size or link count");
    Ok(format!("{}:{}:{}:{}",id.digest(),s.EndOfFile,basic.LastWriteTime,basic.ChangeTime))
}
fn open_artifact(parent:&PinnedPath,name:&str,delete:bool)->Result<File>{
    parent.verify_pins()?;crate::study_workspace::RelativePath::new(name)?;
    ensure!(!name.contains('/'),"Invalid Quick Assistant artifact name");
    let path=parent.path.join(name);
    let file=OpenOptions::new().access_mode(GENERIC_READ|READ_CONTROL|if delete{DELETE_ACCESS}else{0})
        .share_mode(FILE_SHARE_READ).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&path)?;
    let id=verify_owner(&file,false,false)?;
    ensure!(id.volume==parent.identity().volume&&canonical_local(&path)?==path,"Quick Assistant artifact volume or name changed");
    no_streams(&file,false)?;parent.verify_pins()?;Ok(file)
}
fn read_artifact(file:&mut File,max:usize)->Result<QuickArtifactCandidate>{
    let identity=artifact_stamp(file,max)?;
    file.seek(SeekFrom::Start(0))?;
    let mut bytes=Vec::new();Read::by_ref(file).take((max+1) as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len()<=max&&file.metadata()?.len()==bytes.len() as u64&&artifact_stamp(file,max)?==identity,"Quick Assistant artifact changed");
    Ok(QuickArtifactCandidate{bytes,identity})
}
fn mark_delete(file:&File)->Result<()>{
    #[repr(C)]struct Disposition{delete_file:u8}
    let info=Disposition{delete_file:1}; // FILE_DISPOSITION_INFO BOOLEAN
    win(unsafe{SetFileInformationByHandle(file.as_raw_handle(),FileDispositionInfo,(&info as *const Disposition).cast(),std::mem::size_of::<Disposition>() as u32)},"Quick Assistant exact handle retirement refused")
}
fn verify_absent(path:&Path)->Result<()>{
    match fs::symlink_metadata(path){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),
        _=>anyhow::bail!("Quick Assistant deletion pending or named object changed; no cleanup success"),
    }
}
fn delete_empty(target:PinnedPath)->Result<()>{
    ensure!(only_names(&target,&[])?,"Quick Assistant directory contains unknown members");
    let path=target.path.clone();let expected=target.private()?;
    // Retain all ancestor no-write/no-delete handles while releasing
    // ONLY the target pin, then acquire a DELETE handle to the named object.
    // Compare the original 128-bit file ID + birth time before any delete.
    // No subsequent rename can target a replacement through that handle.
    let PinnedPath{path:_,mut handles,identities:_}=target;
    drop(handles.pop());
    let f=OpenOptions::new().access_mode(GENERIC_READ|READ_CONTROL|DELETE_ACCESS).share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT).open(&path)?;
    ensure!(verify_private(&f,true)?==expected&&canonical_local(&path)?==path,"Quick Assistant directory replaced before retirement");
    no_streams(&f,true)?;
    ensure!(fs::read_dir(&path)?.next().is_none(),"Quick Assistant directory no longer empty");
    no_streams(&f,true)?;ensure!(verify_private(&f,true)?==expected,"Quick Assistant directory changed");
    mark_delete(&f)?;drop(f);verify_absent(&path)?;drop(handles);Ok(())
}
pub(super) fn inspect(base:&Path,lease_id:Uuid)->Result<QuickAssistantState>{
    ensure!(base.file_name().and_then(|n|n.to_str())==Some("quick-assistant-transient")&&lease_id.get_version_num()==4,"Invalid Quick Assistant journal identity");
    let base=PinnedPath::open(base)?;base.private()?;inspect_at(&base,lease_id)
}
fn inspect_at(base:&PinnedPath,lease_id:Uuid)->Result<QuickAssistantState>{
    let mut file=journal_file(base,&format!("lease-{lease_id}.jsonl"),false)?;
    ensure!(file.metadata()?.len()<=JOURNAL_LIMIT,"Quick Assistant journal exceeds bound");
    let mut bytes=Vec::new();Read::by_ref(&mut file).take(JOURNAL_LIMIT+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=JOURNAL_LIMIT&&bytes.ends_with(b"\n"),"Incomplete Quick Assistant journal");
    let mut prior:Option<QuickAssistantState>=None;
    for line in bytes.split_inclusive(|b|*b==b'\n'){
        let state:QuickAssistantState=serde_json::from_slice(line)?;
        ensure!(state.valid()&&state.lease_id==lease_id&&if let Some(p)=&prior{state.follows(p)}else{state.phase==QuickAssistantPhase::Created},"Invalid Quick Assistant journal sequence");
        prior=Some(state)
    }
    base.verify_pins()?;prior.context("Empty Quick Assistant journal")
}
pub(super) fn inspect_pending(base:&Path)->Result<Vec<QuickAssistantState>>{
    match fs::symlink_metadata(base){Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(vec![]),Err(e)=>return Err(e.into()),_=>{}}
    let base=PinnedPath::open(base)?;base.private()?;
    let mut pending=Vec::new();let mut names=std::collections::BTreeSet::new();let mut journals=std::collections::BTreeSet::new();
    for (index,entry) in fs::read_dir(&base.path)?.enumerate(){
        ensure!(index<4096,"Quick Assistant recovery directory exceeds bound");
        let name=entry?.file_name();let Some(name)=name.to_str()else{anyhow::bail!("Unknown Quick Assistant recovery member")};
        if let Some(raw)=name.strip_prefix("lease-").and_then(|v|v.strip_suffix(".jsonl")){
            let id=Uuid::parse_str(raw)?;ensure!(id.get_version_num()==4&&id.to_string()==raw,"Malformed Quick Assistant recovery marker");
            journals.insert(id);
            let state=inspect_at(&base,id)?;
            if state.phase!=QuickAssistantPhase::Cleaned{ensure!(pending.len()<256,"Quick Assistant pending observation exceeds bound");pending.push(state)}
        }else if let Ok(id)=Uuid::parse_str(name){
            ensure!(id.get_version_num()==4&&id.to_string()==name,"Unknown Quick Assistant private member");names.insert(id);
        }else{anyhow::bail!("Unknown Quick Assistant recovery member")}
    }
    ensure!(names.is_subset(&journals),"Quick Assistant orphan private directory; no recovery deletion");
    ensure!(!names.iter().any(|id|!pending.iter().any(|s|s.lease_id==*id)),"Cleaned Quick Assistant marker has unexpected private directory");
    base.verify_pins()?;pending.sort_by_key(|s|s.lease_id);Ok(pending)
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{agent_chat_catalog::{ChatCatalog,QuickChatWriter,QuickChatOutcome},quick_assistant_lifecycle::QuickAssistantReview,study_workspace::RelativePath};
    use litshop_plugins::execution_result_guard::ResultGuard;
    #[test]
    #[ignore="requires physical Windows local NTFS; no elevation; actual ACL/ADS/handle deletion acceptance"]
    fn windows_quick_assistant_exact_private_cleanup_and_durable_artifact()->Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().canonicalize()?;
        let device=path.join("device");let library=path.join("library");let study=path.join("studies");
        fs::create_dir(&device)?;fs::create_dir(&library)?;fs::create_dir(&study)?;
        fs::write(library.join("canary"),b"library")?;fs::write(study.join("canary"),b"study")?;
        let base=device.join("quick-assistant-transient");
        let chat=Uuid::new_v4();let mut host=QuickAssistantReview::prepare_at(chat,&base,&library,&study)?.approve(true)?;
        let lease=host.state().lease_id;let workspace=host.temporary_workspace().unwrap().to_owned();
        let other=QuickAssistantReview::prepare_at(Uuid::new_v4(),&base,&library,&study)?.approve(true)?;
        let other_workspace=other.temporary_workspace().unwrap().to_owned();
        let db_path=path.join("chat.sqlite3");let mut db=ChatCatalog::open(&db_path)?;
        host.bind_archive_catalog(&db)?;
        let guard=ResultGuard::default();let writer=QuickChatWriter::create(&mut db,&chat.to_string(),"Windows private fixture",&guard)?;
        host.request_stop()?;assert!(host.poll_reap()?);
        let archive=writer.finish(&mut db,QuickChatOutcome::Closed)?;host.finalize_archive(&archive)?;
        let artifact=workspace.join("tmp").join("result.txt");
        fs::write(&artifact,b"selected actual bytes")?;
        let names_alias=workspace.join("tmp").join("result.txt:unarchived");
        fs::write(&names_alias,b"ADS must survive")?;
        let selected=RelativePath::new("tmp/result.txt")?;
        assert!(host.prepare_artifact_seal(&archive,&selected,&guard).is_err());
        assert!(!host.cleanup(&archive)?);
        assert_eq!(fs::read(&names_alias)?,b"ADS must survive");
        // Explicit disposable fixture operation, not a cleanup authority.
        fs::remove_file(&names_alias)?;
        let link=workspace.join("tmp").join("linked.txt");
        fs::hard_link(&artifact,&link)?;
        assert!(host.prepare_artifact_seal(&archive,&selected,&guard).is_err());
        fs::remove_file(&link)?;
        let review=host.prepare_artifact_seal(&archive,&selected,&guard)?;
        let seal=host.approve_artifact_seal(&mut db,&archive,review,true,&guard)?;
        let header=seal.header().clone();
        assert!(host.retire_sealed_artifact(&db,&archive,&seal,false).is_err());
        assert!(artifact.is_file());
        // Same content replacement cannot be retired under old identity.
        let prior=workspace.join("tmp").join("prior.txt");
        fs::rename(&artifact,&prior)?;fs::write(&artifact,b"selected actual bytes")?;
        assert!(host.retire_sealed_artifact(&db,&archive,&seal,true).is_err());
        assert!(artifact.is_file()&&prior.is_file());
        // New exact owner review for new physical artifact, then actual
        // SQLite copy and secure exact-handle disposal.
        let changed=RelativePath::new("tmp/prior.txt")?;
        let prior_review=host.prepare_artifact_seal(&archive,&changed,&guard)?;
        let prior_seal=host.approve_artifact_seal(&mut db,&archive,prior_review,true,&guard)?;
        host.retire_sealed_artifact(&db,&archive,&prior_seal,true)?;
        // The same relative path cannot be silently replaced in the archive;
        // preserve the changed unsealed duplicate until explicit owner action.
        assert!(!host.cleanup(&archive)?);
        assert!(artifact.exists());assert!(!prior.exists());
        // Simulate separately chosen external fixture cleanup of unknown
        // duplicate, then host retires only known empty owned directories.
        fs::remove_file(&artifact)?;
        assert!(host.cleanup(&archive)?);
        assert!(!workspace.exists()&&other_workspace.exists());
        let reopened=ChatCatalog::open_readonly(&db_path)?;
        assert_eq!(reopened.read_quick_artifact(&header)?,b"selected actual bytes");
        assert_eq!(inspect(&base,lease)?.phase,QuickAssistantPhase::Cleaned);
        assert_eq!(inspect_pending(&base)?.iter().map(|s|s.lease_id).collect::<Vec<_>>(),vec![other.state().lease_id]);
        assert_eq!(fs::read(library.join("canary"))?,b"library");
        assert_eq!(fs::read(study.join("canary"))?,b"study");
        Ok(())
    }
    #[test]
    #[ignore="requires physical Windows local NTFS; no elevation; reparse fixture if permitted"]
    fn windows_quick_assistant_rejects_reparse_and_ancestor_replacement()->Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().canonicalize()?;
        let device=path.join("device");let library=path.join("library");let study=path.join("studies");
        fs::create_dir(&device)?;fs::create_dir(&library)?;fs::create_dir(&study)?;
        fs::write(library.join("canary"),b"library")?;
        let base=device.join("quick-assistant-transient");
        let mut state=QuickAssistantState::new(Uuid::new_v4());
        let mut root=RootReview::prepare(&base,&library,&study)?.create(&state)?;
        for phase in [QuickAssistantPhase::Stopping,QuickAssistantPhase::ArchivePending,QuickAssistantPhase::CleanupPending]{
            state.phase=phase;if phase==QuickAssistantPhase::CleanupPending{state.archive_revision=Some(1);}root.append(&state)?;
        }
        let workspace=root.workspace().to_owned();
        // Held directory/ancestor handles must block physical rename. No
        // admin privilege, mount or external executable is needed.
        assert!(fs::rename(workspace.parent().unwrap(),device.join("moved")).is_err());
        let link=workspace.join("tmp").join("outside");
        match std::os::windows::fs::symlink_dir(&library,&link){
            Ok(())=>{assert!(!root.remove_empty_tree()?);assert!(link.exists());std::fs::remove_dir(&link)?;},
            Err(e)=>{eprintln!("Reparse fixture not admitted by this account: {}; use a standard developer-mode test account for this subcase",e);}
        }
        assert!(root.remove_empty_tree()?);
        assert_eq!(fs::read(library.join("canary"))?,b"library");
        Ok(())
    }
}
