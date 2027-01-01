//! Explicit owner-picked ordinary text file. This is not a literature
//! attachment, Agent tool grant, or library revision writer. A successful
//! save replaces only the selected file; no old-version archive is created.
//! On an uncertain external race, retain recoverable exchanged content rather
//! than deleting a potentially newer file.
use super::*;
use std::ffi::OsStr;
use std::time::SystemTime;

pub const MAX_EDITABLE_TEXT_BYTES:u64=2*1024*1024;
#[derive(Clone,Debug,PartialEq,Eq)]
struct Snapshot{identity:(u64,u64),len:u64,modified:SystemTime,change:(i64,i64),sha256:String}
impl Snapshot{
    fn same_moved(&self,other:&Self)->bool{
        self.identity==other.identity&&self.len==other.len&&self.sha256==other.sha256
    }
}
/// Only local owner code receives this path-bound object. It is not a
/// serializable capability. Original bytes are transient memory, not history.
pub struct EditableTextSource{
    path:PathBuf,protected_root:PathBuf,parent_identity:(u64,u64),snapshot:Snapshot,bytes:Vec<u8>,
}
/// One explicit file-picker/validation/language registry. These labels
/// describe the selected extension only, not detected syntax/highlighting.
/// No scripts are executed and no credential or unknown file type is opened.
pub const EDITABLE_TEXT_TYPES:&[(&str,&str)]=&[
    ("txt","Plain Text"),("md","Markdown"),("markdown","Markdown"),("html","HTML"),("htm","HTML"),("xhtml","HTML"),
    ("rs","Rust"),("py","Python"),("pyw","Python"),("c","C"),("h","C/C++ Header"),("cpp","C++"),("cc","C++"),("cxx","C++"),
    ("hpp","C++ Header"),("hh","C++ Header"),("hxx","C++ Header"),("ts","TypeScript"),("tsx","TypeScript JSX"),
    ("js","JavaScript"),("jsx","JavaScript JSX"),("mjs","JavaScript"),("cjs","JavaScript"),("java","Java"),("go","Go"),
    ("json","JSON"),("jsonl","JSON Lines"),("toml","TOML"),("yaml","YAML"),("yml","YAML"),("ini","INI"),("cfg","Config"),
    ("conf","Config"),("properties","Properties"),("xml","XML"),("css","CSS"),("scss","SCSS"),("sh","Shell Script"),
    ("bash","Shell Script"),("zsh","Shell Script"),("ps1","PowerShell"),("bat","Batch"),("cmd","Batch"),("tex","LaTeX"),
    ("bib","BibTeX"),("csv","CSV"),("tsv","TSV"),("sql","SQL"),("r","R"),("lua","Lua"),("rb","Ruby"),("kt","Kotlin"),
    ("swift","Swift"),("cmake","CMake"),("log","Log Text"),
];
/// Separate native picker group: explicit additional source extensions
/// supported by the reviewed LSP language registry. This is an ordinary
/// text admission allowlist, not a parser or server capability claim.
/// Keep each picker filter bounded independently (at most 64 extensions).
pub const EDITABLE_LSP_SOURCE_TYPES:&[(&str,&str)]=&[
    ("pyi","Python"),("mts","TypeScript"),("cts","TypeScript"),
    ("C","C++"),("c++","C++"),("h++","C++ Header"),("inl","C++"),
    ("f","Fortran"),("for","Fortran"),("f77","Fortran"),("f90","Fortran"),
    ("f95","Fortran"),("f03","Fortran"),("f05","Fortran"),("f08","Fortran"),
    ("f18","Fortran"),("fpp","Fortran"),
    ("vhd","VHDL"),("vhdl","VHDL"),("v","Verilog"),("vh","Verilog"),
    ("sv","SystemVerilog"),("svh","SystemVerilog"),
];
pub fn editable_text_language(path:&Path)->Option<&'static str>{
    let ext=path.extension()?.to_str()?;
    if ext=="C"{return Some("C++");}
    EDITABLE_TEXT_TYPES.iter().chain(EDITABLE_LSP_SOURCE_TYPES)
        .find(|(suffix,_)|suffix.eq_ignore_ascii_case(ext)).map(|(_,label)|*label)
}
fn credential_location(path:&Path)->bool{
    let blocked_dir=[".ssh",".aws",".gnupg",".kube",".azure"];
    if path.ancestors().skip(1).any(|ancestor|ancestor.file_name().and_then(OsStr::to_str).is_some_and(|name|blocked_dir.iter().any(|d|name.eq_ignore_ascii_case(d)))){return true;}
    let Some(name)=path.file_name().and_then(OsStr::to_str).map(str::to_ascii_lowercase)else{return true};
    let reserved_prefixes=[".env",".netrc",".npmrc",".pypirc","id_rsa","id_dsa","id_ecdsa","id_ed25519","authorized_keys"];
    if reserved_prefixes.iter().any(|prefix|name==*prefix||name.strip_prefix(*prefix).is_some_and(|rest|rest.starts_with(['.','-','_']))){return true;}
    let config=path.extension().and_then(OsStr::to_str).is_some_and(|ext|["txt","json","jsonl","toml","yaml","yml","ini","cfg","conf","properties","xml","csv"].iter().any(|suffix|suffix.eq_ignore_ascii_case(ext)));
    let credential_stems=["credentials","credential","secret","secrets","private_key","private-key","service_account","service-account","access_token","access-token","token","tokens","client_secret","client-secret","api_key","api-key","application_default_credentials"];
    config&&credential_stems.iter().any(|prefix|name==*prefix||name.strip_prefix(*prefix).is_some_and(|rest|rest.starts_with(['.','-','_'])))
}
fn private_key_header(bytes:&[u8])->bool{
    bytes.windows(11).enumerate().any(|(offset,prefix)|{
        if prefix!=b"-----BEGIN "{return false;}
        let tail=&bytes[offset+11..];let tail=&tail[..tail.len().min(69)];
        tail.windows(5).position(|w|w==b"-----").is_some_and(|end|end<=64&&tail[..end].windows(11).any(|w|w==b"PRIVATE KEY"))
    })
}
fn ensure_not_binary(bytes:&[u8])->Result<()>{
    let signatures:&[&[u8]]=&[
        b"%PDF-",b"\x89PNG\r\n\x1a\n",b"\xff\xd8\xff",b"GIF87a",b"GIF89a",b"PK\x03\x04",b"PK\x05\x06",b"PK\x07\x08",
        b"\x7fELF",b"SQLite format 3\0",b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1",b"\x1f\x8b",b"7z\xbc\xaf\x27\x1c",
        b"Rar!\x1a\x07",b"\0asm",b"\xfe\xed\xfa\xce",b"\xfe\xed\xfa\xcf",b"\xce\xfa\xed\xfe",b"\xcf\xfa\xed\xfe",
    ];
    let pe=bytes.starts_with(b"MZ")&&bytes.get(0x3c..0x40).and_then(|offset|offset.try_into().ok()).map(u32::from_le_bytes)
        .and_then(|offset|bytes.get(offset as usize..)).is_some_and(|section|section.starts_with(b"PE\0\0"));
    ensure!(!pe&&!signatures.iter().any(|signature|bytes.starts_with(signature)),"Binary files cannot be opened in the ordinary text editor");
    ensure!(!private_key_header(bytes),"Private-key documents are not available in the ordinary text editor");
    Ok(())
}
fn ensure_editor_text(text:&str)->Result<()>{
    // Actual decoded text, not raw UTF-16 NUL bytes. Permit ordinary text
    // whitespace, reject NUL and non-text control content even when a codec
    // could otherwise round-trip it. No arbitrary binary classification claim.
    ensure!(!text.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'|'\u{000c}'|'\u{0085}')),"Unsupported binary/control characters in ordinary text");
    // Refuse recognizable private-key material even when renamed to an
    // otherwise allowed extension or encoded in another supported charset.
    ensure!(!private_key_header(text.as_bytes()),"Private-key documents are not available in the ordinary text editor");
    Ok(())
}
fn ensure_ordinary_location(path:&Path,protected:&Path)->Result<PathBuf>{
    ensure!(path.is_absolute()&&editable_text_language(path).is_some(),"Choose an ordinary supported text or source file");
    ensure!(!credential_location(path),"Credential and private-key files are not supported by the ordinary text editor");
    // Reject every original reparse/symlink ancestor; canonicalisation alone
    // could otherwise convert the owner's chosen link into a different file.
    for p in path.ancestors(){
        let md=fs::symlink_metadata(p)?;
        reject_reparse(&md)?;
        ensure!(if p==path{md.is_file()}else{md.is_dir()},"Not an ordinary selected text file");
    }
    let path=fs::canonicalize(path)?;
    ensure!(!credential_location(&path),"Credential and private-key files are not supported by the ordinary text editor");
    let protected=fs::canonicalize(protected)?;
    ensure!(!path.starts_with(&protected),"Literature attachments are immutable; choose a separate editable text file");
    let parent=path.parent().context("Text file parent unavailable")?;
    for ancestor in parent.ancestors(){
        // Refuse other library trees too. No user-selected path can make
        // immutable historical originals editable by choosing another library.
        ensure!(!ancestor.join("units").is_dir(),"Managed literature storage is read-only in the text editor");
    }
    Ok(path)
}
fn open_directory(path:&Path)->Result<File>{
    let mut opts=OpenOptions::new();opts.read(true);
    #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;opts.custom_flags(libc::O_DIRECTORY|libc::O_NOFOLLOW|libc::O_CLOEXEC);}
    #[cfg(windows)] {use std::os::windows::fs::OpenOptionsExt;use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS,FILE_FLAG_OPEN_REPARSE_POINT};opts.custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT);}
    let f=opts.open(path)?;identity(&f,true)?;Ok(f)
}
fn identity(file:&File,directory:bool)->Result<(u64,u64)>{
    let md=file.metadata()?;reject_reparse(&md)?;
    ensure!(if directory{md.is_dir()}else{md.is_file()},"Selected text storage type changed");
    #[cfg(unix)]{
        use std::os::unix::fs::MetadataExt;
        ensure!(directory||md.nlink()==1,"Hardlinked text files cannot be replaced");
        return Ok((md.dev(),md.ino()));
    }
    #[cfg(windows)]{
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::HANDLE,Storage::FileSystem::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION,FILE_ATTRIBUTE_REPARSE_POINT}};
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        ensure!(unsafe{GetFileInformationByHandle(file.as_raw_handle() as HANDLE,&mut info)}!=0&&info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT==0&&(directory||info.nNumberOfLinks==1),"Text file native identity unavailable");
        return Ok((u64::from(info.dwVolumeSerialNumber),(u64::from(info.nFileIndexHigh)<<32)|u64::from(info.nFileIndexLow)));
    }
    #[cfg(not(any(unix,windows)))] bail!("Native text editing is unavailable on this platform");
}
fn change(md:&fs::Metadata)->(i64,i64){
    #[cfg(unix)] {use std::os::unix::fs::MetadataExt;(md.ctime(),md.ctime_nsec())}
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;(md.creation_time() as i64,md.last_write_time() as i64)}
    #[cfg(not(any(unix,windows)))] {(0,0)}
}
fn stamp(file:&File)->Result<Snapshot>{
    let md=file.metadata()?;let id=identity(file,false)?;
    ensure!(md.len()<=MAX_EDITABLE_TEXT_BYTES,"Text document exceeds the 2 MiB editor limit");
    Ok(Snapshot{identity:id,len:md.len(),modified:md.modified()?,change:change(&md),sha256:String::new()})
}
fn open_member(parent:&File,parent_path:&Path,name:&OsStr)->Result<File>{
    #[cfg(target_os="linux")]{
        use std::os::unix::{ffi::OsStrExt,io::{AsRawFd,FromRawFd}};
        let name=std::ffi::CString::new(name.as_bytes())?;
        let fd=unsafe{libc::openat(parent.as_raw_fd(),name.as_ptr(),libc::O_RDONLY|libc::O_NOFOLLOW|libc::O_CLOEXEC|libc::O_NONBLOCK)};
        if fd<0{return Err(io::Error::last_os_error().into())}
        let f=unsafe{File::from_raw_fd(fd)};identity(&f,false)?;return Ok(f)
    }
    #[cfg(not(target_os="linux"))]{
        ensure!(identity(parent,true)?==identity(&open_directory(parent_path)?,true)?,"Text parent changed");
        let path=parent_path.join(name);reject_reparse(&fs::symlink_metadata(&path)?)?;
        let mut opts=OpenOptions::new();opts.read(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC|libc::O_NONBLOCK);}
        #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);}
        let f=opts.open(&path)?;identity(&f,false)?;Ok(f)
    }
}
fn capture(parent:&File,parent_path:&Path,name:&OsStr)->Result<(Snapshot,Vec<u8>)>{
    let mut f=open_member(parent,parent_path,name)?;let mut before=stamp(&f)?;
    let mut bytes=Vec::with_capacity(before.len as usize);
    (&mut f).take(MAX_EDITABLE_TEXT_BYTES+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64==before.len&&stamp(&f)?==before&&stamp(&open_member(parent,parent_path,name)?)?==before,"Selected text changed while reading");
    before.sha256=hex::encode(Sha256::digest(&bytes));Ok((before,bytes))
}
fn retire_stage_member(dir:&File,path:&Path,name:&OsStr,expected:&Snapshot)->Result<()>{
    ensure!(identity(&open_directory(path)?,true)?==identity(dir,true)?
        &&capture(dir,path,name)?.0.same_moved(expected),"Recovery folder changed; do not remove any content");
    #[cfg(target_os="linux")]{
        use std::os::unix::{ffi::OsStrExt,io::AsRawFd};
        let name=std::ffi::CString::new(name.as_bytes())?;
        ensure!(unsafe{libc::unlinkat(dir.as_raw_fd(),name.as_ptr(),0)}==0,"Could not retire exact exchanged text");
    }
    #[cfg(not(target_os="linux"))] fs::remove_file(path.join(name))?;
    sync_directory(dir)?;
    ensure!(identity(&open_directory(path)?,true)?==identity(dir,true)?,"Recovery folder changed; inspection required");
    fs::remove_dir(path)?;Ok(())
}
fn sync_directory(dir:&File)->Result<()>{
    #[cfg(unix)] {dir.sync_all()?;}
    #[cfg(not(unix))] {let _=dir;}
    Ok(())
}
#[cfg(target_os="linux")]
fn exchange(left:&File,a:&OsStr,right:&File,b:&OsStr)->Result<()>{
    use std::os::unix::{ffi::OsStrExt,io::AsRawFd};
    let a=std::ffi::CString::new(a.as_bytes())?;let b=std::ffi::CString::new(b.as_bytes())?;
    ensure!(unsafe{libc::renameat2(left.as_raw_fd(),a.as_ptr(),right.as_raw_fd(),b.as_ptr(),libc::RENAME_EXCHANGE)}==0,"Atomic text replacement unavailable or conflicting: {}",io::Error::last_os_error());
    Ok(())
}
#[cfg(windows)]
fn replace_windows(target:&Path,replacement:&Path,backup:&Path)->Result<()>{
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
    let wide=|p:&Path|p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let (a,b,c)=(wide(target),wide(replacement),wide(backup));
    ensure!(unsafe{ReplaceFileW(a.as_ptr(),b.as_ptr(),c.as_ptr(),0,std::ptr::null_mut(),std::ptr::null_mut())}!=0,
        "Atomic text replacement unavailable or conflicting: {}",io::Error::last_os_error());Ok(())
}
impl EditableTextSource{
    pub fn open(path:&Path,protected_library_root:&Path)->Result<Self>{
        let path=ensure_ordinary_location(path,protected_library_root)?;
        let protected_root=fs::canonicalize(protected_library_root)?;
        let parent_path=path.parent().context("Text parent missing")?;
        let parent=open_directory(parent_path)?;let parent_identity=identity(&parent,true)?;
        let name=path.file_name().context("Text name missing")?;
        let (snapshot,bytes)=capture(&parent,parent_path,name)?;
        ensure_not_binary(&bytes)?;
        ensure!(identity(&open_directory(parent_path)?,true)?==parent_identity,"Text parent changed");
        Ok(Self{path,protected_root,parent_identity,snapshot,bytes})
    }
    pub fn bytes(&self)->&[u8]{&self.bytes}
    /// Strictly decode the exact captured source; a plausible binary or
    /// credential payload must not become a rendered editable document.
    pub fn decode(&self,encoding:litshop_publication::text_encoding::TextEncoding)->Result<litshop_publication::text_encoding::DecodedText>{
        ensure_not_binary(&self.bytes)?;
        let decoded=encoding.decode_strict(&self.bytes)?;
        ensure_editor_text(&decoded.text)?;Ok(decoded)
    }
    /// The only public commit port accepts a strict reviewed source decode
    /// and exact edited bytes. A codec failure, NUL/control/private key or
    /// changed source is rejected before atomic exchange.
    pub fn save_encoded_text(&self,selected:&litshop_publication::text_encoding::DecodedText,bytes:&[u8],expected_text:&str,current:&dyn Fn()->bool)
        ->Result<(Self,litshop_publication::text_encoding::DecodedText)>{
        ensure!(bytes.len() as u64<=MAX_EDITABLE_TEXT_BYTES,"Text document exceeds the 2 MiB editor limit");
        ensure!(self.decode(selected.encoding)?==*selected,"Text encoding source changed");
        ensure_editor_text(expected_text)?;ensure_not_binary(bytes)?;
        let decoded=selected.encoding.decode_strict(bytes)?;
        ensure_editor_text(&decoded.text)?;
        ensure!(decoded.text==expected_text&&decoded.bom==selected.bom,"Encoded text differs from reviewed text");
        let receipt=self.save(bytes,current)?;Ok((receipt,decoded))
    }
    pub fn path(&self)->&Path{&self.path}
    pub fn sha256(&self)->&str{&self.snapshot.sha256}
    /// Device-local opaque preference identity. No source locator or native
    /// identifiers are serialized outside this digest. A changed file, parent,
    /// path or captured content starts a fresh identity; an exact save receipt
    /// can explicitly carry a prior owner choice forward.
    pub fn encoding_preference_key(&self)->String{
        let mut hash=Sha256::new();hash.update(b"litshop-ordinary-text-encoding-v1\0");
        let path=self.path.as_os_str().as_encoded_bytes();
        hash.update((path.len() as u64).to_be_bytes());hash.update(path);
        for value in [self.parent_identity.0,self.parent_identity.1,self.snapshot.identity.0,self.snapshot.identity.1,self.snapshot.len]{hash.update(value.to_be_bytes());}
        for value in [self.snapshot.change.0,self.snapshot.change.1]{hash.update(value.to_be_bytes());}
        let (before,delta)=match self.snapshot.modified.duration_since(std::time::UNIX_EPOCH){Ok(d)=>(false,d),Err(e)=>(true,e.duration())};
        hash.update([u8::from(before)]);hash.update(delta.as_secs().to_be_bytes());hash.update(delta.subsec_nanos().to_be_bytes());
        hash.update(self.snapshot.sha256.as_bytes());hex::encode(hash.finalize())
    }
    /// Reopen/encoding review against this exact captured ordinary source.
    /// The editor must not remember a choice for a superseded physical file.
    pub fn check_current(&self)->Result<()>{
        let parent=self.exact_parent()?;
        let path=self.path.parent().context("Text parent missing")?;
        let name=self.path.file_name().context("Text name missing")?;
        ensure!(capture(&parent,path,name)?.0==self.snapshot,"Text file changed elsewhere; reopen before changing encoding");
        Ok(())
    }
    pub fn can_save()->bool{cfg!(any(target_os="linux",windows))}
    fn exact_parent(&self)->Result<File>{
        ensure!(ensure_ordinary_location(&self.path,&self.protected_root)?==self.path,"Selected text path changed");
        let parent=open_directory(self.path.parent().context("Text parent missing")?)?;
        ensure!(identity(&parent,true)?==self.parent_identity,"Selected text parent changed");Ok(parent)
    }
    /// Explicit local owner save. The bytes must have been strictly encoded
    /// by the text editor. No arbitrary path, model invocation, or implicit
    /// rewrite. The caller replaces its stale editor token with this receipt.
    fn save(&self,bytes:&[u8],current:&dyn Fn()->bool)->Result<Self>{
        ensure!(Self::can_save(),"Safe atomic text replacement is unavailable on this platform");
        ensure!(bytes.len() as u64<=MAX_EDITABLE_TEXT_BYTES&&current(),"Text save cancelled or exceeds editor limit");
        let parent_path=self.path.parent().context("Text parent missing")?;
        let name=self.path.file_name().context("Text name missing")?;
        let parent=self.exact_parent()?;
        ensure!(capture(&parent,parent_path,name)?.0==self.snapshot,"Text file changed elsewhere; reopen before saving");
        if bytes==self.bytes.as_slice(){return Self::open(&self.path,&self.protected_root)}
        let original=open_member(&parent,parent_path,name)?;
        let permissions=original.metadata()?.permissions();
        ensure!(!permissions.readonly(),"Selected text is read-only");
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;ensure!(permissions.mode()&0o7000==0,"Special-permission files cannot be edited");}
        let stage=tempfile::Builder::new().prefix(".litshop-text-save-").tempdir_in(parent_path)?;
        let staged_path=stage.path().join("new");
        let mut f=OpenOptions::new().write(true).create_new(true).open(&staged_path)?;
        f.set_permissions(permissions)?;f.write_all(bytes)?;f.sync_all()?;drop(f);
        let stage_parent=open_directory(stage.path())?;let prepared=capture(&stage_parent,stage.path(),OsStr::new("new"))?.0;
        ensure!(prepared.sha256==hex::encode(Sha256::digest(bytes)),"Staged text verification failed");
        // The actual selected file and its named parent are pinned again
        // before atomic exchange. A racing write may still occur; the
        // displaced entry is checked after exchange before it is retired.
        ensure!(identity(&self.exact_parent()?,true)?==self.parent_identity&&capture(&parent,parent_path,name)?.0==self.snapshot
            &&current(),"Text file changed elsewhere or save cancelled");
        let stage_path=stage.keep(); // Never auto-delete a possible displaced source.
        #[cfg(target_os="linux")]
        let result=exchange(&stage_parent,OsStr::new("new"),&parent,name);
        #[cfg(windows)]
        let result=replace_windows(&self.path,&stage_path.join("new"),&stage_path.join("old"));
        #[cfg(not(any(target_os="linux",windows)))]
        let result:Result<()>=Err(anyhow!("Safe atomic text replacement unavailable"));
        if let Err(error)=result{
            // No blind cleanup: a failed native publication can have an
            // uncertain disposition, especially on a non-local filesystem.
            return Err(error.context(format!("Text save not confirmed; inspect recovery folder {}",stage_path.display())));
        }
        #[cfg(windows)] let old_name=OsStr::new("old");
        #[cfg(not(windows))] let old_name=OsStr::new("new");
        let old=capture(&stage_parent,&stage_path,old_name);
        let installed=capture(&parent,parent_path,name);
        let verified=old.as_ref().is_ok_and(|(s,_)|s.same_moved(&self.snapshot))
            &&installed.as_ref().is_ok_and(|(s,_)|s.same_moved(&prepared))
            &&self.exact_parent().is_ok()&&current();
        if !verified{
            // Only roll back if both exchanged entries are still exactly
            // the observed files; otherwise preserve both for human recovery.
            if let (Ok((displaced,_)),Ok((new,_)))=(&old,&installed){
                if new.same_moved(&prepared)&&capture(&stage_parent,&stage_path,old_name).is_ok_and(|(s,_)|s.same_moved(displaced))
                    &&capture(&parent,parent_path,name).is_ok_and(|(s,_)|s.same_moved(new))&&self.exact_parent().is_ok(){
                    #[cfg(target_os="linux")] let rollback=exchange(&stage_parent,old_name,&parent,name);
                    #[cfg(windows)] let rollback=replace_windows(&self.path,&stage_path.join(old_name),&stage_path.join("rejected"));
                    #[cfg(not(any(target_os="linux",windows)))] let rollback:Result<()>=Err(anyhow!("rollback unavailable"));
                    #[cfg(windows)] let rejected=OsStr::new("rejected");
                    #[cfg(not(windows))] let rejected=old_name;
                    if rollback.is_ok()&&capture(&parent,parent_path,name).is_ok_and(|(s,_)|s.same_moved(displaced))
                        &&capture(&stage_parent,&stage_path,rejected).is_ok_and(|(s,_)|s.same_moved(&prepared)){
                        sync_directory(&parent)?;sync_directory(&stage_parent)?;
                        retire_stage_member(&stage_parent,&stage_path,rejected,&prepared)?;
                        sync_directory(&parent)?;
                        bail!("Text file changed elsewhere; the external edit was preserved")
                    }
                }
            }
            bail!("Text save conflicted; original and exchanged files require recovery review at {}",stage_path.display())
        }
        // Commit durability before retiring only the exact old entry. No
        // retained history copy on success. Do not blindly remove unknown files.
        sync_directory(&parent)?;sync_directory(&stage_parent)?;
        ensure!(capture(&stage_parent,&stage_path,old_name)?.0.same_moved(&self.snapshot)
            &&capture(&parent,parent_path,name)?.0.same_moved(&prepared)&&self.exact_parent().is_ok(),
            "Text save uncertain; recovery content retained at {}",stage_path.display());
        retire_stage_member(&stage_parent,&stage_path,old_name,&self.snapshot)?;sync_directory(&parent)?;
        let receipt=Self::open(&self.path,&self.protected_root)?;
        ensure!(receipt.snapshot.same_moved(&prepared)&&receipt.bytes==bytes,"Saved text changed immediately after publication");
        Ok(receipt)
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    #[test]fn exact_text_save_replaces_original_without_history_and_rejects_stale_editor()->Result<()>{
        let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
        let folder=t.path().join("workspace");fs::create_dir(&folder)?;
        let path=folder.join("paper.md");fs::write(&path,"original")?;
        let old=EditableTextSource::open(&path,&library)?;let receipt=old.save("中 revised".as_bytes(),&||true)?;
        assert_eq!(receipt.bytes(),"中 revised".as_bytes());assert_eq!(fs::read(&path)?,receipt.bytes());
        assert_eq!(fs::read_dir(&folder)?.count(),1,"No old source version or retained backup");
        assert!(old.save(b"stale",&||true).is_err());assert_eq!(fs::read(&path)?,receipt.bytes());
        fs::write(&path,"external!!")?;assert!(receipt.save(b"must not overwrite",&||true).is_err());
        assert_eq!(fs::read(&path)?,b"external!!");assert_eq!(fs::read_dir(&folder)?.count(),1);Ok(())
    }
    #[test]fn ordinary_text_editor_rejects_library_and_aliases_pdf_and_cancel()->Result<()>{
        let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;fs::create_dir(library.join("units"))?;
        let protected=library.join("units/source.md");fs::write(&protected,b"protected")?;
        assert!(EditableTextSource::open(&protected,&library).is_err());
        let other=t.path().join("another-library");fs::create_dir(&other)?;fs::create_dir(other.join("units"))?;
        let other_source=other.join("units/source.md");fs::write(&other_source,b"other")?;
        assert!(EditableTextSource::open(&other_source,&library).is_err());
        let file=t.path().join("editable.txt");fs::write(&file,b"plain")?;
        let alias=t.path().join("alias.txt");std::os::unix::fs::symlink(&file,&alias)?;
        assert!(EditableTextSource::open(&alias,&library).is_err());
        fs::remove_file(&alias)?;fs::hard_link(&file,&alias)?;
        assert!(EditableTextSource::open(&file,&library).is_err());fs::remove_file(&alias)?;
        let pdf=t.path().join("file.pdf");fs::write(&pdf,b"PDF")?;assert!(EditableTextSource::open(&pdf,&library).is_err());
        let source=EditableTextSource::open(&file,&library)?;assert!(source.save(b"cancel",&||false).is_err());assert_eq!(fs::read(&file)?,b"plain");Ok(())
    }
    #[test]fn selected_encoding_save_is_exact_and_unrepresentable_text_never_writes()->Result<()>{
        use litshop_publication::text_encoding::TextEncoding;
        let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
        let folder=t.path().join("workspace");fs::create_dir(&folder)?;
        let path=folder.join("title.txt");
        let raw=TextEncoding::Gbk.encode_strict("你好\r\n",false)?;fs::write(&path,&raw)?;
        let source=EditableTextSource::open(&path,&library)?;
        let selected=TextEncoding::Gbk.decode_strict(source.bytes())?;
        assert_eq!(selected.text,"你好\r\n");
        assert!(selected.encode_strict("cannot represent 😀").is_err());assert_eq!(fs::read(&path)?,raw);
        let encoded=selected.encode_strict("新标题\r\n")?;
        let saved=source.save(&encoded,&||true)?;
        assert_eq!(fs::read(&path)?,encoded);assert_eq!(TextEncoding::Gbk.decode_strict(saved.bytes())?.text,"新标题\r\n");
        assert_eq!(fs::read_dir(&folder)?.count(),1);
        Ok(())
    }
    #[test]fn concurrent_edit_at_exchange_keeps_external_content()->Result<()>{
        let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
        let folder=t.path().join("workspace");fs::create_dir(&folder)?;
        let path=folder.join("source.txt");fs::write(&path,b"old")?;
        let source=EditableTextSource::open(&path,&library)?;let steps=std::cell::Cell::new(0);
        let current=||{steps.set(steps.get()+1);if steps.get()==2{fs::write(&path,b"new external").unwrap();}true};
        assert!(source.save(b"editor save",&current).is_err());
        assert_eq!(fs::read(&path)?,b"new external");assert_eq!(fs::read_dir(&folder)?.count(),1);Ok(())
    }
    #[test]fn encoding_preference_identity_follows_exact_native_save_receipt()->Result<()>{
        let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
        let a=t.path().join("a.txt");let b=t.path().join("b.txt");
        fs::write(&a,b"old")?;fs::write(&b,b"old")?;
        let source=EditableTextSource::open(&a,&library)?;
        let key=source.encoding_preference_key();
        assert_eq!(key.len(),64);
        assert_eq!(key,EditableTextSource::open(&a,&library)?.encoding_preference_key());
        assert_ne!(key,EditableTextSource::open(&b,&library)?.encoding_preference_key());
        source.check_current()?;
        let saved=source.save(b"new",&||true)?;
        assert_ne!(saved.encoding_preference_key(),key);
        assert_eq!(saved.encoding_preference_key(),EditableTextSource::open(&a,&library)?.encoding_preference_key());
        assert!(source.check_current().is_err());
        fs::write(&a,b"external")?;
        assert!(saved.check_current().is_err());
        assert_ne!(saved.encoding_preference_key(),EditableTextSource::open(&a,&library)?.encoding_preference_key());
        Ok(())
    }

    #[test]fn explicit_source_type_registry_refuses_credentials_and_binary_content()->Result<()>{
        use litshop_publication::text_encoding::TextEncoding;
        let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
        assert!(EDITABLE_TEXT_TYPES.len()<=64&&EDITABLE_LSP_SOURCE_TYPES.len()<=64,"Native picker supports at most 64 extensions per filter");
        for (extension,label) in EDITABLE_TEXT_TYPES.iter().chain(EDITABLE_LSP_SOURCE_TYPES){
            let path=t.path().join(format!("example.{extension}"));
            fs::write(&path,b"owner-selected plain source\n")?;
            assert_eq!(editable_text_language(&path),Some(*label));
            assert_eq!(EditableTextSource::open(&path,&library)?.decode(TextEncoding::Utf8)?.text,"owner-selected plain source\n");
        }
        assert_eq!(editable_text_language(Path::new("example.TS")),Some("TypeScript"));
        assert_eq!(editable_text_language(Path::new("example.H")),Some("C/C++ Header"));
        assert_eq!(editable_text_language(Path::new("example.C")),Some("C++"));
        let scientific=[("solver.F90","Fortran","program test\n  print *, '测试'\nend program test\n"),
            ("counter.vhdl","VHDL","entity counter is end entity;\n"),
            ("counter.v","Verilog","module counter; endmodule\n"),
            ("counter.sv","SystemVerilog","module counter; logic test; endmodule\n")];
        for (name,label,content) in scientific{
            let path=t.path().join(name);fs::write(&path,content)?;
            assert_eq!(editable_text_language(&path),Some(label));
            let source=EditableTextSource::open(&path,&library)?;
            assert_eq!(source.decode(TextEncoding::Utf8)?.text,content);
            assert_eq!(fs::read(&path)?,content.as_bytes());
        }
        let managed=library.join("original.sv");fs::write(&managed,b"module original; endmodule\n")?;
        assert!(EditableTextSource::open(&managed,&library).is_err());
        let binary=t.path().join("renamed.f90");fs::write(&binary,b"%PDF-1.7")?;
        assert!(EditableTextSource::open(&binary,&library).is_err());
        for name in [".env",".env.json",".env-production.json","credentials.json","credentials-prod.json","private_key.txt","service-account.yaml","id_rsa.txt","example.pem","example.key","example.exe","example.pdf"]{
            let path=t.path().join(name);fs::write(&path,b"not displayed")?;
            assert!(EditableTextSource::open(&path,&library).is_err(),"{name}");
        }
        let ssh=t.path().join(".ssh");fs::create_dir(&ssh)?;let key=ssh.join("config.txt");fs::write(&key,b"local credentials")?;
        assert!(EditableTextSource::open(&key,&library).is_err());
        let renamed_binary=t.path().join("image.ts");fs::write(&renamed_binary,b"\x89PNG\r\n\x1a\n")?;
        assert!(EditableTextSource::open(&renamed_binary,&library).is_err());
        let nul=t.path().join("nul.rs");fs::write(&nul,b"one\0two")?;
        assert!(EditableTextSource::open(&nul,&library)?.decode(TextEncoding::Utf8).is_err());
        let private=t.path().join("sample.json");
        let synthetic="-----BEGIN OPENSSH PRIVATE KEY-----\nsynthetic fixture only\n-----END OPENSSH PRIVATE KEY-----";
        fs::write(&private,TextEncoding::Utf16Le.encode_strict(synthetic,true)?)?;
        assert!(EditableTextSource::open(&private,&library)?.decode(TextEncoding::Utf16Le).is_err());
        let valid=t.path().join("valid_utf16.ts");let valid_text="const title = '测试';\r\n";
        fs::write(&valid,TextEncoding::Utf16Le.encode_strict(valid_text,true)?)?;
        let source=EditableTextSource::open(&valid,&library)?;let selected=source.decode(TextEncoding::Utf16Le)?;
        assert_eq!(selected.text,valid_text);
        let illegal=selected.encode_strict("bad\0source")?;
        assert!(source.save_encoded_text(&selected,&illegal,"bad\0source",&||true).is_err());
        let denied=selected.encode_strict(synthetic)?;
        assert!(source.save_encoded_text(&selected,&denied,synthetic,&||true).is_err());
        assert_eq!(fs::read(&valid)?,source.bytes());
        let edited="const title = '更新';\r\n";let bytes=selected.encode_strict(edited)?;
        let (saved,decoded)=source.save_encoded_text(&selected,&bytes,edited,&||true)?;
        assert_eq!(decoded.text,edited);assert_eq!(saved.bytes(),bytes);assert_eq!(fs::read(&valid)?,bytes);
        Ok(())
    }

}
