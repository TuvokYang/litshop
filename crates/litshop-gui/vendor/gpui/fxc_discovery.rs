//! Locate the host Windows SDK HLSL compiler without PowerShell or shell
//! output parsing. Pure directory selection is also tested on non-Windows.
use std::{ffi::OsString,fs,path::{Path,PathBuf}};

const COMPILER:&str="fxc.exe";

fn sdk_version(path:&Path)->Option<[u32;4]>{
    let mut parts=path.file_name()?.to_str()?.split('.');
    let mut version=[0;4];
    for n in &mut version{
        let part=parts.next()?;
        if part.is_empty()||!part.bytes().all(|b|b.is_ascii_digit()){return None}
        *n=part.parse().ok()?;
    }
    if parts.next().is_some(){return None}
    Some(version)
}
fn compiler_at(bin:&Path)->Option<PathBuf>{
    let path=bin.join("x64").join(COMPILER);
    path.is_file().then_some(path)
}
/// Inspect only one level of each known SDK bin root, not an unbounded
/// recursive search. Prefer the newest *numeric* SDK version (10.0.9000
/// is older than 10.0.10000), and discover only the x64 compiler.
pub(crate) fn newest_sdk_compiler(roots:&[PathBuf])->Option<PathBuf>{
    let mut best:Option<([u32;4],PathBuf)>=None;
    let mut unversioned=Vec::new();
    for root in roots {
        if let Some(exe)=compiler_at(root){
            if let Some(version)=sdk_version(root){
                if best.as_ref().is_none_or(|(old,_)|version>*old){best=Some((version,exe));}
            }else{unversioned.push(exe);}
        }
        // Developer environments may already point directly to bin/<sdk>/x64.
        if root.file_name().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("x64")){
            let exe=root.join(COMPILER);
            if exe.is_file(){
                if let Some(version)=root.parent().and_then(sdk_version){
                    if best.as_ref().is_none_or(|(old,_)|version>*old){best=Some((version,exe));}
                }else{unversioned.push(exe);}
            }
        }
        let Ok(entries)=fs::read_dir(root)else{continue};
        for entry in entries.flatten(){
            let path=entry.path();
            let Some(version)=sdk_version(&path)else{continue};
            if best.as_ref().is_some_and(|(old,_)|version<=*old){continue}
            if let Some(exe)=compiler_at(&path){best=Some((version,exe));}
        }
    }
    best.map(|(_,path)|path).or_else(||unversioned.into_iter().next())
}

/// Resolve one existing executable from an explicit path/PATH or an installed
/// SDK. Invalid explicit overrides are errors rather than silent fallbacks.
pub(crate) fn choose_compiler(
    explicit:Option<OsString>,
    path:Option<OsString>,
    sdk_roots:&[PathBuf],
)->Result<PathBuf,String>{
    if let Some(explicit)=explicit{
        let explicit=PathBuf::from(explicit);
        if explicit.is_absolute()&&explicit.is_file(){return Ok(explicit)}
        return Err("GPUI_FXC_PATH must be an absolute path to an existing fxc.exe".into());
    }
    if let Some(path)=path{
        for dir in std::env::split_paths(&path){
            // Empty/relative entries can select an unrelated executable in
            // the checkout; select only explicit absolute PATH directories.
            if !dir.is_absolute(){continue}
            let exe=dir.join(COMPILER);
            if exe.is_file(){return Ok(exe);}
        }
    }
    newest_sdk_compiler(sdk_roots).ok_or_else(||
        "Could not locate fxc.exe. Install the Windows 10/11 SDK (x64 tools) using Visual Studio Build Tools, or set GPUI_FXC_PATH to the installed x64 fxc.exe.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TestDir(PathBuf);
    impl TestDir {
        fn new()->Self{
            let base=std::env::temp_dir().join(format!("litshop-fxc-test-{}-{}",std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            fs::create_dir(&base).unwrap(); Self(base)
        }
        fn file(&self,rel:&str)->PathBuf{
            let p=self.0.join(rel);fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(&p,b"fixture").unwrap();p
        }
    }
    impl Drop for TestDir{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    #[test]
    fn newest_numeric_version_and_x64_only(){
        let t=TestDir::new();
        t.file("sdk/bin/10.0.9000.0/x64/fxc.exe");
        let newest=t.file("sdk/bin/10.0.10000.0/x64/fxc.exe");
        t.file("sdk/bin/10.0.99999.0/x86/fxc.exe");
        t.file("sdk/bin/10.0.99999.0.tmp/x64/fxc.exe");
        t.file("sdk/bin/x64/fxc.exe");
        assert_eq!(newest_sdk_compiler(&[t.0.join("sdk/bin")]),Some(newest));
    }
    #[test]
    fn path_priority_and_invalid_override_fail_closed(){
        let t=TestDir::new();
        let first=t.file("PATH A/fxc.exe");
        t.file("PATH B/fxc.exe");
        let sdk=t.file("Windows Kits/10/bin/10.0.26100.0/x64/fxc.exe");
        let roots=[t.0.join("Windows Kits/10/bin")];
        let path=std::env::join_paths([PathBuf::from("."),t.0.join("PATH A"),t.0.join("PATH B")]).unwrap();
        assert_eq!(choose_compiler(None,Some(path.clone()),&roots).unwrap(),first);
        assert_eq!(choose_compiler(Some(sdk.clone().into_os_string()),Some(path.clone()),&roots).unwrap(),sdk);
        assert!(choose_compiler(Some(t.0.join("not found").into_os_string()),Some(path),&roots).is_err());
        assert_eq!(choose_compiler(None,None,&roots).unwrap(),sdk);
    }
    #[test]
    fn developer_versioned_root_and_unversioned_fallback(){
        let t=TestDir::new();
        let older=t.file("sdk/10.0.1.0/x64/fxc.exe");
        let newest=t.file("sdk/10.0.10.0/x64/fxc.exe");
        let legacy=t.file("legacy/x64/fxc.exe");
        assert_eq!(newest_sdk_compiler(&[older.parent().unwrap().to_owned(),newest.parent().unwrap().parent().unwrap().to_owned()]),Some(newest));
        assert_eq!(newest_sdk_compiler(&[t.0.join("legacy")]),Some(legacy));
        assert!(choose_compiler(None,None,&[t.0.join("absent")]).is_err());
    }
}
