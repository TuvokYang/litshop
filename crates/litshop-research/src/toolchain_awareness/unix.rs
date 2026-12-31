use super::{Entry,ToolchainKind,Version};
use std::{collections::BTreeSet,fs,path::{Path,PathBuf},os::unix::fs::{MetadataExt,PermissionsExt}};

#[cfg(target_os="linux")]
#[path="linux_version.rs"]
mod linux_version;

const PREFIXES:&[&str]=&["/usr","/bin","/opt","/Library/Developer","/Applications/Xcode.app"];
fn anchor(path:&Path)->Option<&'static Path>{
    if !path.is_absolute()||path.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::CurDir)){return None}
    PREFIXES.iter().map(Path::new).find(|prefix|path.starts_with(prefix))
}

#[cfg(target_os="linux")]
fn readonly_mount(path:&Path)->bool{
    use std::os::unix::ffi::OsStrExt;
    let Ok(path)=std::ffi::CString::new(path.as_os_str().as_bytes())else{return false};
    let mut stat=std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    unsafe{libc::statvfs(path.as_ptr(),stat.as_mut_ptr())==0&&stat.assume_init().f_flag&libc::ST_RDONLY as libc::c_ulong!=0}
}
#[cfg(not(target_os="linux"))]
fn readonly_mount(_: &Path)->bool{false}

fn trusted_component(path:&Path)->bool{
    let Ok(m)=fs::symlink_metadata(path)else{return false};
    // Standard root-owned system locations and read-only system image mounts.
    // Never infer trust from the current user's ownership or PATH ordering.
    (m.uid()==0||readonly_mount(path))&&(m.file_type().is_symlink()||m.mode()&0o022==0)
}
fn trusted_chain(path:&Path)->bool{
    let Some(prefix)=anchor(path)else{return false};
    path.ancestors().take_while(|p|p.starts_with(prefix)).all(trusted_component)
}
fn trusted_directory(path:&Path)->Option<PathBuf>{
    if !trusted_chain(path){return None}
    let canonical=path.canonicalize().ok()?;
    (trusted_chain(&canonical)&&fs::metadata(&canonical).ok()?.is_dir()).then_some(canonical)
}
pub(super) fn validate_system(path:&Path)->Option<PathBuf>{
    if !trusted_chain(path){return None}
    let canonical=path.canonicalize().ok()?;
    if !trusted_chain(&canonical){return None}
    let m=fs::symlink_metadata(&canonical).ok()?;
    (m.is_file()&&!m.file_type().is_symlink()&&m.permissions().mode()&0o111!=0).then_some(canonical)
}
fn dirs()->Vec<PathBuf>{
    let mut paths=Vec::new();let mut seen=BTreeSet::new();
    let mut add=|p:&Path|{if let Some(p)=trusted_directory(p){if seen.insert(p.clone()){paths.push(p);}}};
    // The daemon's inherited PATH is only a hint. An arbitrary home/project
    // path cannot become a candidate, even if first in PATH.
    if let Some(path)=std::env::var_os("PATH"){for directory in std::env::split_paths(&path).take(64){add(&directory);}}
    for name in ["/usr/bin","/usr/local/bin","/bin","/opt/local/bin","/opt/homebrew/bin",
        "/Library/Developer/CommandLineTools/usr/bin","/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin"]{add(Path::new(name));}
    paths
}
fn version(path:&Path,kind:ToolchainKind)->Option<Version>{
    #[cfg(target_os="linux")]
    {linux_version::probe(path,kind)}
    #[cfg(not(target_os="linux"))]
    {
        // No executable invocation when no enforceable network fence exists.
        // Apple shims and third-party Homebrew paths are not compiler proofs.
        let _=(path,kind);None
    }
}
fn select(dirs:&[PathBuf],kind:ToolchainKind,names:&[String])->Option<Entry>{
    // One verified executable per kind; never invoke tools collected from an
    // unsanitized directory or unreviewed user-supplied executable.
    for dir in dirs{
        // Apple's /usr/bin C++ names are dispatch shims, and g++ is
        // commonly an alias for clang. Prefer actual installed toolchains;
        // an OS shim alone is not evidence a compiler is installed.
        #[cfg(target_os="macos")]
        if kind!=ToolchainKind::Node&&(dir==Path::new("/usr/bin")||dir==Path::new("/bin")){continue;}
        for name in names{
            if let Some(path)=validate_system(&dir.join(name)){
                let metadata=version(&path,kind);
                return Some(Entry::new(kind,path,true,metadata))
            }
        }
    }
    None
}
pub(super) fn discover()->Vec<Entry>{
    let dirs=dirs();let mut entries=Vec::new();
    let list=|name:&str|{
        let mut names=vec![name.to_owned()];
        for major in (8..=24).rev(){names.push(format!("{name}-{major}"));}
        names
    };
    for (kind,names) in [
        (ToolchainKind::Node,vec!["node".into(),"nodejs".into()]),
        (ToolchainKind::GnuCpp,list("g++")),
        (ToolchainKind::ClangCpp,list("clang++")),
    ]{
        if let Some(entry)=select(&dirs,kind,&names){entries.push(entry)}
    }
    entries
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn untrusted_path_never_accepted_as_system(){
        let dir=tempfile::tempdir().unwrap();
        let node=dir.path().join("node");
        std::fs::write(&node,b"fake").unwrap();
        std::fs::set_permissions(&node,std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(validate_system(&node).is_none());
    }
}
