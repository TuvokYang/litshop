//! Windows discovery uses Known Folder system paths and reads VERSIONINFO
//! resources; it never launches node.exe, clang++.exe, cl.exe, cmd, VS bootstrap
//! scripts or user-controlled PATH wrappers.
use super::{Entry,ToolchainKind,Version,version_component};
use std::{collections::BTreeSet,ffi::{c_void,OsString},fs,path::{Path,PathBuf},os::windows::{ffi::{OsStrExt,OsStringExt},fs::MetadataExt},ptr};

#[repr(C)]
struct Guid{data1:u32,data2:u16,data3:u16,data4:[u8;8]}
const PROGRAM_FILES:Guid=Guid{data1:0x905e63b6,data2:0xc1bf,data3:0x494e,data4:[0xb2,0x9c,0x65,0xb7,0x32,0xd3,0xd2,0x1a]};
const PROGRAM_FILES_X86:Guid=Guid{data1:0x7c5a40ef,data2:0xa0fb,data3:0x4bfc,data4:[0x87,0x4a,0xc0,0xf2,0xe0,0xb9,0xfa,0x8e]};
const PROGRAM_FILES_X64:Guid=Guid{data1:0x6d809377,data2:0x6af0,data3:0x444b,data4:[0x89,0x57,0xa3,0x77,0x3f,0x02,0x20,0x0e]};
#[link(name="shell32")]
unsafe extern "system"{fn SHGetKnownFolderPath(id:*const Guid,flags:u32,token:*mut c_void,path:*mut *mut u16)->i32;}
#[link(name="ole32")]
unsafe extern "system"{
    fn CoTaskMemFree(p:*mut c_void);
    fn CoInitializeEx(p:*mut c_void,mode:u32)->i32;
    fn CoUninitialize();
}
#[link(name="version")]
unsafe extern "system"{
    fn GetFileVersionInfoSizeW(path:*const u16,handle:*mut u32)->u32;
    fn GetFileVersionInfoW(path:*const u16,handle:u32,len:u32,data:*mut c_void)->i32;
    fn VerQueryValueW(block:*const c_void,subblock:*const u16,result:*mut *mut c_void,len:*mut u32)->i32;
}
fn known(id:&Guid)->Option<PathBuf>{
    struct Com(bool);
    impl Drop for Com{fn drop(&mut self){if self.0{unsafe{CoUninitialize()}}}}
    struct Allocation(*mut u16);
    impl Drop for Allocation{fn drop(&mut self){if !self.0.is_null(){unsafe{CoTaskMemFree(self.0.cast())}}}}
    let hr=unsafe{CoInitializeEx(ptr::null_mut(),0)};
    if hr<0&&hr as u32!=0x80010106{return None}
    let _com=Com(hr>=0);
    let mut raw=ptr::null_mut();let status=unsafe{SHGetKnownFolderPath(id,0x4000,ptr::null_mut(),&mut raw)};
    let raw=Allocation(raw);
    if status<0||raw.0.is_null(){return None}
    let len=(0..32768).find(|i|unsafe{*raw.0.add(*i)==0})?;
    let path=PathBuf::from(OsString::from_wide(unsafe{std::slice::from_raw_parts(raw.0,len)}));
    path.is_absolute().then_some(path)
}
fn bases()->Vec<PathBuf>{
    [&PROGRAM_FILES,&PROGRAM_FILES_X64,&PROGRAM_FILES_X86].into_iter().filter_map(known)
        .filter_map(|p|canonical_directory(&p)).collect::<BTreeSet<_>>().into_iter().collect()
}
fn safe_component(path:&Path)->bool{
    fs::symlink_metadata(path).is_ok_and(|m|m.file_attributes()&0x400==0&&!m.file_type().is_symlink())
}
fn canonical_directory(path:&Path)->Option<PathBuf>{
    if !path.is_absolute()||path.components().any(|c|matches!(c,std::path::Component::CurDir|std::path::Component::ParentDir)){return None}
    // A drive-root is a real directory, a bare prefix is not a lookup.
    if !path.ancestors().filter(|p|p.has_root()).all(safe_component){return None}
    let canonical=path.canonicalize().ok()?;
    fs::metadata(&canonical).ok()?.is_dir().then_some(canonical)
}
fn under_base(path:&Path,bases:&[PathBuf])->Option<PathBuf>{
    // Caller-supplied/inherited directories must not be followed outside a
    // canonical system Program Files tree. Reparse points fail closed.
    if !path.is_absolute()||path.components().any(|c|matches!(c,std::path::Component::CurDir|std::path::Component::ParentDir)){return None}
    let parent=canonical_directory(path.parent()?)?;
    if !bases.iter().any(|b|parent.starts_with(b)){return None}
    let file=parent.join(path.file_name()?);
    let m=fs::symlink_metadata(&file).ok()?;
    (m.is_file()&&m.file_attributes()&0x400==0&&!m.file_type().is_symlink()).then_some(file)
}
pub(super) fn validate_system(path:&Path)->Option<PathBuf>{under_base(path,&bases())}
pub(super) fn display_system(path:&Path)->Option<String>{
    for (id,label) in [(&PROGRAM_FILES_X64,"%ProgramFiles%"),(&PROGRAM_FILES_X86,"%ProgramFiles(x86)%"),(&PROGRAM_FILES,"%ProgramFiles%")]{
        let Some(base)=known(id).and_then(|p|canonical_directory(&p))else{continue};
        if let Some(relative)=path.strip_prefix(&base).ok().and_then(super::clean_relative){
            return Some(format!("{label}/{relative}"))
        }
    }
    None
}
fn version(path:&Path)->Option<Version>{
    // Read only a bounded native PE version resource. No load/execute.
    if validate_system(path).as_deref()!=Some(path){return None}
    let wide:Vec<_>=path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut handle=0;
    let len=unsafe{GetFileVersionInfoSizeW(wide.as_ptr(),&mut handle)};
    if len==0||len>1024*1024{return None}
    let mut bytes=vec![0u8;len as usize];
    if unsafe{GetFileVersionInfoW(wide.as_ptr(),0,len,bytes.as_mut_ptr().cast())}==0{return None}
    let mut raw=ptr::null_mut();let mut raw_len=0;
    let root=[b'\\' as u16,0];
    if unsafe{VerQueryValueW(bytes.as_ptr().cast(),root.as_ptr(),&mut raw,&mut raw_len)}==0||raw_len<52||raw.is_null(){return None}
    let offset=(raw as usize).checked_sub(bytes.as_ptr() as usize)?;
    if offset.checked_add(52)?>bytes.len(){return None}
    let word=|n:usize|u32::from_le_bytes(bytes[offset+n*4..offset+n*4+4].try_into().unwrap());
    if word(0)!=0xfeef04bd{return None}
    let ms=word(2);let ls=word(3);
    if ms==0&&ls==0{return None}
    Some(Version{value:format!("{}.{}.{}.{}",ms>>16,ms&0xffff,ls>>16,ls&0xffff),source:"file_version_resource"})
}

fn candidate(base:&[PathBuf],path:PathBuf,kind:ToolchainKind)->Option<Entry>{
    let path=under_base(&path,base)?;
    let metadata=version(&path);Some(Entry::new(kind,path,true,metadata))
}
fn existing_directory(path:&Path,bases:&[PathBuf])->Option<PathBuf>{
    // Restrict before canonicalization where possible to avoid inspecting
    // unrelated inherited PATH entries. Known folder paths use verbatim
    // prefixes after canonicalize; normalize absolute drive aliases only.
    fn plain(p:&Path)->String{let s=p.to_string_lossy().replace('/',"\\");s.strip_prefix("\\\\?\\").unwrap_or(&s).to_ascii_lowercase()}
    let spelling=plain(path);
    if !bases.iter().any(|b|{
        let b=plain(b);spelling==b||spelling.strip_prefix(&b).is_some_and(|tail|tail.starts_with('\\'))
    }){return None}
    let path=canonical_directory(path)?;
    bases.iter().any(|b|path.starts_with(b)).then_some(path)
}
fn versioned_tools(dir:&Path,bases:&[PathBuf])->Vec<PathBuf>{
    let Some(dir)=existing_directory(dir,bases)else{return Vec::new()};
    let Ok(read)=fs::read_dir(dir)else{return Vec::new()};
    let mut rows=Vec::new();
    for entry in read.take(64).flatten(){
        let name=entry.file_name();let Some(name)=name.to_str()else{continue};
        if !version_component(name){continue}
        let Some(parts)=name.split('.').map(|p|p.parse::<u32>().ok()).collect::<Option<Vec<_>>>()else{continue};
        if let Some(path)=existing_directory(&entry.path(),bases){rows.push((parts,path));}
    }
    rows.sort_by(|a,b|b.0.cmp(&a.0));rows.into_iter().map(|(_,p)|p).collect()
}
pub(super) fn discover()->Vec<Entry>{
    let bases=bases();let mut entries=Vec::new();let mut dirs=Vec::new();let mut seen=BTreeSet::new();
    if let Some(path)=std::env::var_os("PATH"){
        for directory in std::env::split_paths(&path).take(64){
            if let Some(directory)=existing_directory(&directory,&bases){if seen.insert(directory.clone()){dirs.push(directory);}}
        }
    }
    for base in &bases{
        for path in ["nodejs","LLVM/bin","mingw64/bin"]{
            if let Some(directory)=existing_directory(&base.join(path),&bases){if seen.insert(directory.clone()){dirs.push(directory);}}
        }
    }
    // Detect installed Visual Studio toolsets without invoking vswhere,
    // vcvarsall or any executable from a custom path. Version metadata is
    // the file's resource, not the name of its containing toolset folder.
    for year in ["2022","2019","2017"]{
        for base in &bases{
            for edition in ["BuildTools","Community","Professional","Enterprise","Preview"]{
                let root=base.join("Microsoft Visual Studio").join(year).join(edition);
                let toolsets=versioned_tools(&root.join("VC/Tools/MSVC"),&bases);
                for toolset in toolsets.into_iter().take(4){
                    #[cfg(target_arch="aarch64")]
                    let host_targets=["bin/Hostarm64/arm64","bin/Hostx64/x64"];
                    #[cfg(not(target_arch="aarch64"))]
                    let host_targets=["bin/Hostx64/x64","bin/Hostx86/x86"];
                    for target in host_targets{
                        if let Some(dir)=existing_directory(&toolset.join(target),&bases){if seen.insert(dir.clone()){dirs.push(dir);}}
                    }
                }
                for llvm in ["VC/Tools/Llvm/x64/bin","VC/Tools/Llvm/bin"]{
                    if let Some(dir)=existing_directory(&root.join(llvm),&bases){if seen.insert(dir.clone()){dirs.push(dir);}}
                }
            }
        }
    }
    for (kind,name) in [(ToolchainKind::Node,"node.exe"),(ToolchainKind::GnuCpp,"g++.exe"),
        (ToolchainKind::ClangCpp,"clang++.exe"),(ToolchainKind::MsvcCpp,"cl.exe")]{
        if let Some(found)=dirs.iter().find_map(|dir|candidate(&bases,dir.join(name),kind)){entries.push(found)}
    }
    entries
}
