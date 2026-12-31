//! Local owner-only secret metadata and credential storage. No model-facing
//! tool, RPC argument, transcript or debug formatter contains secret values.
//! Current MXC execution is deliberately unavailable, so new credentials
//! cannot be injected into a real command by this build.
use anyhow::{anyhow,ensure,Result};
use litshop_capture::literature_search::{LiteratureQuery,SearchProvider,SearchPage};
use litshop_network::ResolvedRoute;
use rusqlite::{Connection,OpenFlags,params};
use serde::{Serialize,Deserialize};
use std::{collections::{BTreeMap,BTreeSet},fs,path::{Path,PathBuf},time::{Instant,Duration}};
use uuid::Uuid;
#[path="session_execution_secrets.rs"] mod session_execution_secrets;
pub use session_execution_secrets::{SessionSecretRegistry,SessionSecretFile,OwnerSecretInput};
pub(crate) use session_execution_secrets::{SessionSecretScope,SessionSecretTicket,MAX_SESSION_SECRET_REQUESTS};
use zeroize::Zeroizing;
#[cfg(windows)]use zeroize::Zeroize;
const MAX_SECRET_BYTES:usize=4096;
const MAX_SECRET_FILE_BYTES:usize=16*1024;
const MAX_SECRETS:usize=128;
const MAX_PROJECTS:usize=64;
const DB:&str="execution-secrets.sqlite3";
const MANAGER_LOCK:&str=".execution-secrets.lock";
const APP_ID:i64=0x4c535345;
fn invalid()->anyhow::Error{anyhow!("Secret manager request unavailable or invalid")}
fn denied()->anyhow::Error{anyhow!("Isolated execution authorization unavailable")}
/// Value ownership transfers from the owner password field. Never Serialize,
/// Debug, Display or Clone. Only the sealed provider and matcher see bytes.
pub struct SecretValue(Zeroizing<String>);
impl SecretValue{
    pub fn new(input:Zeroizing<String>)->Result<Self>{
        ensure!((4..=MAX_SECRET_BYTES).contains(&input.len())&&!input.chars().any(char::is_control),"Secret value length or characters invalid");
        Ok(Self(input))
    }
    pub fn from_owned(input:String)->Result<Self>{Self::new(Zeroizing::new(input))}
    fn from_file_bytes(mut bytes:Zeroizing<Vec<u8>>)->Result<Self>{
        ensure!((4..=MAX_SECRET_FILE_BYTES).contains(&bytes.len()),"Reviewed secret file exceeds size limit");
        let raw=std::mem::take(&mut *bytes);
        let text=match String::from_utf8(raw){
            Ok(s)=>Zeroizing::new(s),
            Err(e)=>{let _wipe=Zeroizing::new(e.into_bytes());return Err(anyhow!("Secret file must contain UTF-8 text"));}
        };
        ensure!(!text.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t')),"Unsupported secret file content");
        Ok(Self(text))
    }
    fn bytes(&self)->&[u8]{self.0.as_bytes()}
    fn duplicate(&self)->Self{Self(Zeroizing::new(self.0.to_string()))}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum StorageMode{SessionOnly,OsVault}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum SecretStatus{Available,Missing,Disabled,BackendUnavailable}
/// A presentation-only mask, not serializable and not a model descriptor.
pub struct DisplayMask(String);
impl DisplayMask{pub fn as_str(&self)->&str{&self.0}}
/// Strict owner-side metadata only. No value, fingerprint, credential target
/// or host path is serializable. This is not a model capability descriptor.
#[derive(Clone,Serialize)]
pub struct SecretDescriptor{
    pub id:Uuid,pub alias:String,pub revision:u64,pub name:String,pub purpose:String,pub variable:String,
    pub projects:Vec<Uuid>,pub enabled:bool,pub storage:StorageMode,pub status:SecretStatus,
    #[serde(skip_serializing_if="Option::is_none")] pub literature_service:Option<SearchProvider>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretDraft{
    pub name:String,pub purpose:String,pub variable:String,pub projects:Vec<Uuid>,
}
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry{
    id:Uuid,revision:u64,name:String,purpose:String,variable:String,
    projects:Vec<Uuid>,enabled:bool,storage:StorageMode,
    #[serde(default)] locator_hash:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")] literature_service:Option<SearchProvider>,
}
fn variable_valid(name:&str)->bool{
    let mut iter=name.bytes();
    if !(1..=96).contains(&name.len())||!iter.next().is_some_and(|b|b.is_ascii_uppercase()||b==b'_')||
        !iter.all(|b|b.is_ascii_uppercase()||b.is_ascii_digit()||b==b'_'){return false}
    // Prevent executable/library/shell/interpreter/search-path and security
    // configuration injection through a credential named as a loader switch.
    if ["LD_","DYLD_","PYTHON","NODE_","CONDA_","BASH_","ZDOT","RUBY","PERL","JAVA_","CLR_","DOTNET_","RUST_","GIT_CONFIG","SSH_","LITSHOP_","MXC_","SSL_","OPENSSL_","CURL_","REQUESTS_","CARGO_"].iter().any(|p|name.starts_with(p)){return false}
    !matches!(name,"PATH"|"HOME"|"USERPROFILE"|"SYSTEMROOT"|"WINDIR"|"COMSPEC"|"SHELL"|"ENV"|"IFS"|"PATHEXT"|"PSMODULEPATH"|"TEMP"|"TMP"|"TMPDIR"|"BASH_ENV"|"PROMPT_COMMAND"|"HTTP_PROXY"|"HTTPS_PROXY"|"ALL_PROXY"|"NO_PROXY"|"SSLKEYLOGFILE"|"AWS_CONFIG_FILE"|"AWS_SHARED_CREDENTIALS_FILE"|"GIT_ASKPASS"|"GIT_SSH"|"GIT_SSH_COMMAND"|"GOOGLE_APPLICATION_CREDENTIALS")
}
fn looks_sensitive(text:&str)->bool{
    let lower=text.to_ascii_lowercase();
    ["authorization:","bearer ","password=","password:","passwd=","secret=","secret:","token=","token:","api_key=","api-key=","apikey=","client_secret=","-----begin ","sk-","ghp_","github_pat_","xoxb-"].iter().any(|p|lower.contains(p))
        || text.contains("://") // purpose is plain display metadata, not URLs
}
fn clean_text(text:&str,max:usize)->bool{
    !text.is_empty()&&text.len()<=max&&text.trim()==text&&!text.chars().any(char::is_control)&&!text.contains(['/','\\','~'])&&!looks_sensitive(text)
}
impl Entry{
    fn validate(&self)->Result<()>{
        ensure!(!self.id.is_nil()&&self.revision>0&&clean_text(&self.name,96)&&clean_text(&self.purpose,1024)&&variable_valid(&self.variable),"Invalid non-secret metadata");
        ensure!(self.name.chars().all(|c|c.is_alphanumeric()||matches!(c,' '|'-'|'_'|'.')),"Invalid secret name");
        if let Some(provider)=self.literature_service{ensure!(provider.requires_api_key()&&self.projects.is_empty()&&self.locator_hash.is_none(),"Invalid literature credential scope");}
        else{ensure!(!self.projects.is_empty()&&self.projects.len()<=MAX_PROJECTS&&self.projects.iter().all(|p|!p.is_nil())&&self.projects.iter().copied().collect::<BTreeSet<_>>().len()==self.projects.len(),"Invalid project scope");}
        ensure!(self.locator_hash.as_ref().is_none_or(|h|h.len()==64&&h.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))),"Invalid private alias binding");
        Ok(())
    }
    fn text(&self)->[&str;3]{[&self.name,&self.purpose,&self.variable]}
}
/// Output boundary object. Contains only zeroizing host-owned patterns; no
/// formatting or return of matched values. Caller rejects matched structured
/// results and retains a bounded overlap between streaming chunks. Never claim
/// this matches arbitrary encodings/transforms invented by hostile programs.
#[derive(Clone,PartialEq,Eq)]
struct ScopedAlias{value:String,projects:Vec<Uuid>}
pub struct SecretMatcher{patterns:Vec<Zeroizing<Vec<u8>>>,aliases:Vec<Option<ScopedAlias>>,project:Option<Uuid>}
impl SecretMatcher{
    fn new(source:Vec<SecretValue>)->Self{Self::with_aliases(source.into_iter().map(|v|(None,v)).collect())}
    fn with_aliases(source:Vec<(Option<ScopedAlias>,SecretValue)>)->Self{
        use base64::{Engine as _,engine::general_purpose::{STANDARD,STANDARD_NO_PAD,URL_SAFE,URL_SAFE_NO_PAD}};
        let mut patterns:Vec<Zeroizing<Vec<u8>>>=Vec::new();
        let mut aliases:Vec<Option<ScopedAlias>>=Vec::new();
        for (alias,secret) in source{
            let mut add=|value:Zeroizing<Vec<u8>>|{
                if value.is_empty(){return}
                if let Some(i)=patterns.iter().position(|old|old.as_slice()==value.as_slice()){
                    if aliases[i]!=alias{aliases[i]=None;}
                }else{patterns.push(value);aliases.push(alias.clone());}
            };
            let raw=secret.bytes();add(Zeroizing::new(raw.to_vec()));
            // PEM/configuration lines may appear separately in a diagnostic.
            // Avoid short ubiquitous tokens and retain a fixed per-value
            // budget. Entire secret and all common encodings remain covered.
            for line in secret.0.lines().take(256){
                if line.len()>=12&&!line.starts_with("-----"){add(Zeroizing::new(line.as_bytes().to_vec()));}
            }
            for engine in [STANDARD,STANDARD_NO_PAD,URL_SAFE,URL_SAFE_NO_PAD]{
                add(Zeroizing::new(engine.encode(raw).into_bytes()));
            }
            for alphabet in [b"0123456789abcdef",b"0123456789ABCDEF"]{
                let mut hex=Zeroizing::new(Vec::with_capacity(raw.len()*2));
                for &b in raw{hex.push(alphabet[(b>>4) as usize]);hex.push(alphabet[(b&15) as usize]);}
                add(hex);
                for full in [true,false]{
                    let mut uri=Zeroizing::new(Vec::with_capacity(raw.len()*3));
                    for &b in raw{
                        if !full&&(b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'~')){uri.push(b)}
                        else{uri.extend_from_slice(&[b'%',alphabet[(b>>4) as usize],alphabet[(b&15) as usize]])}
                    }
                    add(uri);
                }
            }
            // JSON escapes are another common plaintext representation.
            // Serialization uses only this host-owned string; its temporary
            // allocation is immediately wrapped and erased on drop.
            if let Ok(encoded)=serde_json::to_string(secret.0.as_str()){
                let encoded=Zeroizing::new(encoded.into_bytes());
                if encoded.len()>=2{add(Zeroizing::new(encoded[1..encoded.len()-1].to_vec()));}
            }
        }
        Self{patterns,aliases,project:None}
    }
    pub fn max_pattern_bytes(&self)->usize{self.patterns.iter().map(|p|p.len()).max().unwrap_or(0)}
    pub fn contains_bytes(&self,bytes:&[u8])->bool{
        if bytes.len().saturating_mul(self.patterns.len())>256*1024*1024{return true}
        self.patterns.iter().any(|p|contains(bytes,p.as_slice()))
    }
    /// Safe provider/request/transcript projection, not a credential getter.
    /// Raw/common encoded matches map only to scoped opaque aliases. Any
    /// overlapping different identity or unrelated scope is withheld.
    /// None means the caller must not send the original text (budget/safety).
    pub fn project_text(&self,text:&str)->Option<String>{self.project_text_for_scope(text,self.project)}
    pub fn project_text_for_scope(&self,text:&str,project:Option<Uuid>)->Option<String>{
        if text.len().saturating_mul(self.patterns.len())>256*1024*1024{return None}
        let mut spans=Vec::<(usize,usize,Option<&str>)>::new();
        for (pattern,alias) in self.patterns.iter().zip(&self.aliases){
            for start in memchr::memmem::find_iter(text.as_bytes(),pattern.as_slice()){
                if spans.len()>=65536{return None}
                let scoped=alias.as_ref().filter(|a|project.is_some_and(|id|a.projects.contains(&id))).map(|a|a.value.as_str());
                spans.push((start,start.checked_add(pattern.len())?,scoped));
            }
        }
        if spans.is_empty(){return Some(text.to_owned())}
        spans.sort_unstable_by_key(|(a,b,_)|(*a,std::cmp::Reverse(*b)));
        let mut merged=Vec::<(usize,usize,Option<&str>)>::new();
        for (a,b,alias) in spans{
            if let Some(last)=merged.last_mut(){
                if a<last.1{
                    last.1=last.1.max(b);
                    if last.2!=alias{last.2=None;}
                    continue
                }
            }
            merged.push((a,b,alias));
        }
        let mut out=String::new();let mut pos=0;
        for (a,b,alias) in merged{
            out.push_str(text.get(pos..a)?);
            if let Some(alias)=alias{
                out.push_str("[******; ");out.push_str(alias);out.push(']');
            }else{out.push_str("[credential withheld]");}
            pos=b;
        }
        out.push_str(text.get(pos..)?);
        // Even alias syntax or the fixed notice can coincide with an unusual
        // short credential; don't release a full value by accidental overlap.
        if self.contains_bytes(out.as_bytes()){return None}
        Some(out)
    }
    pub fn contains_json(&self,value:&serde_json::Value)->bool{
        // Iterative traversal, bounded by the host's structured result limit.
        let mut todo=vec![value];let mut n=0usize;
        while let Some(v)=todo.pop(){
            n+=1;if n>65536||todo.len()>65536{return true} // fail closed, no unbounded oracle
            match v{
                serde_json::Value::String(s)=>if self.contains_bytes(s.as_bytes()){return true},
                serde_json::Value::Array(a)=>{if a.len().saturating_add(todo.len())>65536{return true}todo.extend(a);},
                serde_json::Value::Object(o)=>{if o.len().saturating_add(todo.len())>65536{return true}for(k,v)in o{if self.contains_bytes(k.as_bytes()){return true}todo.push(v);}},
                serde_json::Value::Number(n)=>if self.contains_bytes(Zeroizing::new(n.to_string()).as_bytes()){return true},
                serde_json::Value::Bool(b)=>if self.contains_bytes(if *b{b"true"}else{b"false"}){return true},
                serde_json::Value::Null=>if self.contains_bytes(b"null"){return true},
            }
        }
        false
    }
}
fn contains(text:&[u8],pattern:&[u8])->bool{!pattern.is_empty()&&memchr::memmem::find(text,pattern).is_some()}
/// Route sensitive file locators into the owner alias-review lane. This is
/// pure lexical classification: it never probes, scans, deletes or reads a
/// path. The ordinary workspace reader must not open these files.
pub fn is_sensitive_locator(locator:&str)->bool{
    use unicode_normalization::UnicodeNormalization;
    let path:String=locator.nfkc().flat_map(char::to_lowercase).collect::<String>().replace('\\',"/");
    let parts:Vec<_>=path.split('/').filter(|s|!s.is_empty()).collect();
    if parts.iter().any(|p|matches!(*p,".ssh"|".aws"|".azure"|".gnupg"|".kube"|".litship"|".litshop"|"gcloud"|"credentials"|"credential"|"secrets"|"secret"|"id_rsa"|"id_dsa"|"id_ecdsa"|"id_ed25519"|".netrc"|"_netrc"|".npmrc"|".pypirc")){return true}
    parts.last().is_some_and(|p|p.starts_with(".env")||p.starts_with("credentials.")||[".pem",".key",".p12",".pfx",".kdbx",".jks"].iter().any(|s|p.ends_with(s)))
}
/// Native provider interface, intentionally not exposed as a general getter.
/// Each value is accessed only by its exact catalog ID, never enumerated.
trait CredentialProvider:Send+Sync{
    fn available(&self)->bool;
    fn put(&self,id:Uuid,value:&SecretValue)->Result<()>;
    fn read(&self,id:Uuid)->Result<Option<SecretValue>>;
    fn delete(&self,id:Uuid)->Result<()>;
}
#[cfg(not(windows))]
struct NativeVault;
#[cfg(not(windows))]
impl CredentialProvider for NativeVault{
    fn available(&self)->bool{false}
    fn put(&self,_:Uuid,_:&SecretValue)->Result<()>{Err(anyhow!("OS credential vault unavailable"))}
    fn read(&self,_:Uuid)->Result<Option<SecretValue>>{Err(anyhow!("OS credential vault unavailable"))}
    fn delete(&self,_:Uuid)->Result<()>{Err(anyhow!("OS credential vault unavailable"))}
}
#[cfg(windows)]
mod windows_vault {
    use super::*;
    use windows_sys::Win32::{
        Foundation::{GetLastError,ERROR_NOT_FOUND},
        Security::Credentials::{CREDENTIALW,CRED_TYPE_GENERIC,CRED_PERSIST_LOCAL_MACHINE,CredWriteW,CredReadW,CredDeleteW,CredFree},
    };
    pub(super) struct NativeVault;
    fn target(id:Uuid)->Vec<u16>{format!("Litshop/ExecutionSecret/v1/{id}").encode_utf16().chain(Some(0)).collect()}
    fn unavailable()->anyhow::Error{anyhow!("OS credential vault unavailable or rejected operation")}
    impl CredentialProvider for NativeVault{
        fn available(&self)->bool{true} // Supported adapter; each OS call still must succeed.
        fn put(&self,id:Uuid,value:&SecretValue)->Result<()>{
            ensure!(value.bytes().len()<=2560,"Windows credential size limit");
            let mut name=target(id);let mut bytes=Zeroizing::new(value.bytes().to_vec());
            let mut credential:CREDENTIALW=unsafe{std::mem::zeroed()};
            credential.Type=CRED_TYPE_GENERIC;credential.TargetName=name.as_mut_ptr();
            credential.CredentialBlobSize=bytes.len() as u32;
            credential.CredentialBlob=bytes.as_mut_ptr();
            credential.Persist=CRED_PERSIST_LOCAL_MACHINE;
            if unsafe{CredWriteW(&credential,0)}==0{return Err(unavailable())}
            Ok(())
        }
        fn read(&self,id:Uuid)->Result<Option<SecretValue>>{
            let name=target(id);let mut pointer: *mut CREDENTIALW=std::ptr::null_mut();
            if unsafe{CredReadW(name.as_ptr(),CRED_TYPE_GENERIC,0,&mut pointer)}==0{
                if unsafe{GetLastError()}==ERROR_NOT_FOUND{return Ok(None)}return Err(unavailable())
            }
            struct Wipe(*mut CREDENTIALW);
            impl Drop for Wipe{
                fn drop(&mut self){
                    if self.0.is_null(){return}
                    unsafe{
                        let c=&mut *self.0;
                        if !c.CredentialBlob.is_null()&&c.CredentialBlobSize<=2560{
                            std::slice::from_raw_parts_mut(c.CredentialBlob,c.CredentialBlobSize as usize).zeroize();
                        }
                        CredFree(self.0.cast());
                    }
                }
            }
            let _wipe=Wipe(pointer);
            ensure!(!pointer.is_null(),"OS credential unavailable");
            let c=unsafe{&*pointer};
            ensure!(c.Type==CRED_TYPE_GENERIC&&!c.CredentialBlob.is_null()&&(4..=2560).contains(&c.CredentialBlobSize),"Invalid stored credential");
            let bytes=unsafe{std::slice::from_raw_parts(c.CredentialBlob,c.CredentialBlobSize as usize)};
            let text=std::str::from_utf8(bytes).map_err(|_|unavailable())?.to_owned();
            Ok(Some(SecretValue::from_owned(text)?))
        }
        fn delete(&self,id:Uuid)->Result<()>{
            let name=target(id);
            if unsafe{CredDeleteW(name.as_ptr(),CRED_TYPE_GENERIC,0)}==0&&unsafe{GetLastError()}!=ERROR_NOT_FOUND{return Err(unavailable())}
            Ok(())
        }
    }
}
#[cfg(windows)]
use windows_vault::NativeVault;

#[cfg(unix)]
fn private_dir(path:&Path,create:bool)->Result<()>{
    use std::os::unix::fs::{DirBuilderExt,MetadataExt};
    ensure!(path.is_absolute()&&!path.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::CurDir)),"Secure directory path invalid");
    for p in path.parent().into_iter().flat_map(Path::ancestors){
        let m=fs::symlink_metadata(p).map_err(|_|invalid())?;
        ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Secure directory ancestor invalid");
    }
    if create{
        match fs::DirBuilder::new().mode(0o700).create(path){
            Ok(())=>{},Err(e)if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(_)=>return Err(invalid()),
        }
    }
    let m=fs::symlink_metadata(path).map_err(|_|invalid())?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink()&&m.mode()&0o077==0&&m.mode()&0o700==0o700,
        "Secure directory must be owner-private (0700)");
    #[cfg(any(target_os="linux",target_os="macos"))]
    ensure!(m.uid()==unsafe{libc::geteuid()},"Secure directory must be owned by the current user");
    Ok(())
}
#[cfg(unix)]
fn private_file(path:&Path)->Result<()>{
    use std::os::unix::fs::MetadataExt;
    match fs::symlink_metadata(path){
        Ok(m)=>{
            ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.nlink()==1&&m.mode()&0o077==0,"Unsafe secure metadata file");
            #[cfg(any(target_os="linux",target_os="macos"))]
            ensure!(m.uid()==unsafe{libc::geteuid()},"Unsafe secure metadata owner");
        }
        Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(_)=>return Err(invalid())
    }Ok(())
}
struct SecureDirectory{
    path:PathBuf,
    #[cfg(unix)]identity:(u64,u64),
    #[cfg(windows)]identity:crate::study_workspace::SecretHostDirectory,
}
impl SecureDirectory{
    fn default_home()->Result<Self>{
        #[cfg(windows)]let home=std::env::var_os("USERPROFILE").map(PathBuf::from).ok_or_else(invalid)?;
        #[cfg(not(windows))]let home=std::env::var_os("HOME").map(PathBuf::from).ok_or_else(invalid)?;
        ensure!(home.is_absolute(),"Local device home unavailable");
        #[cfg(unix)]{
            let root=home.join(".litship");private_dir(&root,true)?;
            let leaf=root.join("security");private_dir(&leaf,true)?;Self::open(&leaf)
        }
        #[cfg(windows)]{
            let owner=crate::study_workspace::SecretHostDirectory::open(&home)?;
            let lit=owner.create_child(".litship")?;let leaf=lit.create_child("security")?;
            Ok(Self{path:home.join(".litship").join("security"),identity:leaf})
        }
        #[cfg(not(any(unix,windows)))]{let _=home;Err(invalid())}
    }
    fn open(path:&Path)->Result<Self>{
        #[cfg(unix)]{
            use std::os::unix::fs::MetadataExt;
            private_dir(path,false)?;
            let m=fs::symlink_metadata(path).map_err(|_|invalid())?;
            Ok(Self{path:path.to_owned(),identity:(m.dev(),m.ino())})
        }
        #[cfg(windows)]{Ok(Self{path:path.to_owned(),identity:crate::study_workspace::SecretHostDirectory::open(path)?})}
        #[cfg(not(any(unix,windows)))]{let _=path;Err(invalid())}
    }
    fn verify(&self)->Result<()>{
        #[cfg(unix)]{
            use std::os::unix::fs::MetadataExt;
            private_dir(&self.path,false)?;
            let m=fs::symlink_metadata(&self.path).map_err(|_|invalid())?;
            ensure!((m.dev(),m.ino())==self.identity,"Secure directory changed");
            for name in [DB,MANAGER_LOCK,"execution-secrets.sqlite3-journal","execution-secrets.sqlite3-wal","execution-secrets.sqlite3-shm"]{private_file(&self.path.join(name))?;}
        }
        #[cfg(windows)]{
            self.identity.verify(&self.path)?;
            for name in [DB,MANAGER_LOCK,"execution-secrets.sqlite3-journal","execution-secrets.sqlite3-wal","execution-secrets.sqlite3-shm"]{self.identity.verify_file(name)?;}
        }
        Ok(())
    }
}
/// File import is a separate owner action from a model's alias request.
/// The exact path and retained handle are private fields; constructing this
/// token performs *metadata checks only*. Cancellation drops it without reading.
pub struct ReviewedSecretFile{
    manager:Uuid,
    draft:SecretDraft,
    deadline:Instant,
    locator_hash:String,
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    file:reviewed_file::BoundFile,
}
/// Specialized trusted owner data-import parser token, without predeclared
/// variable names. Raw file bytes are available only in the private parser
/// callback after exact path review; no generic file-reading tool exposes it.
pub(crate) struct ReviewedOwnerFile{
    manager:Uuid,deadline:Instant,
    #[cfg(any(target_os="linux",target_os="macos",windows))]
    file:reviewed_file::BoundFile,
}
#[cfg(any(target_os="linux",target_os="macos"))]
mod reviewed_file{
    use super::*;
    use std::{ffi::CString,io::{Read,Seek,SeekFrom},os::{fd::{AsRawFd,FromRawFd},unix::{ffi::OsStrExt,fs::MetadataExt}},path::Component};
    #[derive(PartialEq,Eq)]
    struct Stamp(u64,u64,u64,i64,i64,i64,i64);
    fn stamp(f:&fs::File)->Result<Stamp>{
        let m=f.metadata().map_err(|_|invalid())?;
        ensure!(m.is_file()&&m.nlink()==1&&m.uid()==unsafe{libc::geteuid()}&&m.mode()&0o077==0,
            "Secret file must be ordinary, single-linked and owner-private");
        ensure!((4..=MAX_SECRET_FILE_BYTES as u64).contains(&m.len()),"Secret file exceeds supported size");
        Ok(Stamp(m.dev(),m.ino(),m.len(),m.mtime(),m.mtime_nsec(),m.ctime(),m.ctime_nsec()))
    }
    // Exact absolute path only, each component relative to its retained
    // directory descriptor and O_NOFOLLOW. No scanning or arbitrary model
    // path fallback. Owner chooses through the native file picker.
    fn open(path:&Path)->Result<fs::File>{
        ensure!(path.is_absolute(),"Exact local absolute file selection required");
        let mut iter=path.components().peekable();
        ensure!(iter.next()==Some(Component::RootDir),"Invalid secret file selection");
        let root=CString::new("/").map_err(|_|invalid())?;
        let fd=unsafe{libc::open(root.as_ptr(),libc::O_RDONLY|libc::O_DIRECTORY|libc::O_CLOEXEC|libc::O_NOFOLLOW)};
        ensure!(fd>=0,"Secret file unavailable");let mut directory=unsafe{fs::File::from_raw_fd(fd)};
        while let Some(part)=iter.next(){
            let Component::Normal(name)=part else{return Err(invalid())};
            let name=CString::new(name.as_bytes()).map_err(|_|invalid())?;
            let final_file=iter.peek().is_none();
            let flags=if final_file{libc::O_RDONLY|libc::O_NOFOLLOW|libc::O_NONBLOCK|libc::O_CLOEXEC}else{libc::O_RDONLY|libc::O_DIRECTORY|libc::O_NOFOLLOW|libc::O_CLOEXEC};
            let fd=unsafe{libc::openat(directory.as_raw_fd(),name.as_ptr(),flags)};
            ensure!(fd>=0,"Secret file unavailable or linked");let file=unsafe{fs::File::from_raw_fd(fd)};
            if final_file{stamp(&file)?;return Ok(file)}directory=file;
        }
        Err(invalid())
    }
    pub(super) struct BoundFile{path:PathBuf,read:fs::File,expected:Stamp}
    impl BoundFile{
        pub(super) fn prepare(path:&Path)->Result<Self>{
            let read=open(path)?;let expected=stamp(&read)?;
            Ok(Self{path:path.to_owned(),read,expected})
        }
        pub(super) fn read_checked(&mut self)->Result<SecretValue>{
            ensure!(stamp(&self.read)?==self.expected&&stamp(&open(&self.path)?)?==self.expected,"Reviewed secret file identity changed");
            let mut bytes=Zeroizing::new(Vec::with_capacity(self.expected.2 as usize));
            self.read.seek(SeekFrom::Start(0)).map_err(|_|invalid())?;
            (&mut self.read).take(MAX_SECRET_FILE_BYTES as u64+1).read_to_end(&mut bytes).map_err(|_|invalid())?;
            ensure!(bytes.len() as u64==self.expected.2&&stamp(&self.read)?==self.expected&&stamp(&open(&self.path)?)?==self.expected,"Reviewed secret file changed");
            SecretValue::from_file_bytes(bytes)
        }
    }
}
#[cfg(windows)]
mod reviewed_file{
    use super::*;
    pub(super) struct BoundFile(crate::study_workspace::SecretHostFile);
    impl BoundFile{
        pub(super) fn prepare(path:&Path)->Result<Self>{
            crate::study_workspace::SecretHostFile::prepare(path).map(Self).map_err(|_|invalid())
        }
        pub(super) fn read_checked(&mut self)->Result<SecretValue>{
            SecretValue::from_file_bytes(self.0.read_checked().map_err(|_|invalid())?)
        }
    }
}
/// One live owner-manager per application. Session credentials disappear on
/// manager drop; SQLite only contains non-secret descriptor metadata.
pub struct SecretManager{
    secure:SecureDirectory,db:Connection,_manager_lock:fs::File,session:BTreeMap<Uuid,SecretValue>,vault:Box<dyn CredentialProvider>,manager_id:Uuid,locator_salt:Uuid,
}
impl SecretManager{
    pub fn open_default()->Result<Self>{Self::open_secure(SecureDirectory::default_home()?,Box::new(NativeVault))}
    fn open_secure(secure:SecureDirectory,vault:Box<dyn CredentialProvider>)->Result<Self>{
        secure.verify().map_err(|_|invalid())?;
        let mut lock_options=fs::OpenOptions::new();
        lock_options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;lock_options.mode(0o600);#[cfg(any(target_os="linux",target_os="macos"))]lock_options.custom_flags(libc::O_NOFOLLOW);}
        #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;lock_options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);}
        let manager_lock=lock_options.open(secure.path.join(MANAGER_LOCK)).map_err(|_|invalid())?;
        manager_lock.try_lock().map_err(|_|anyhow!("Secret manager already held by another owner process"))?;
        secure.verify().map_err(|_|invalid())?;
        let path=secure.path.join(DB);
        let mut options=fs::OpenOptions::new();options.create_new(true).write(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        match options.open(&path){Ok(f)=>f.sync_all().map_err(|_|invalid())?,Err(e)if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(_)=>return Err(invalid())}
        secure.verify().map_err(|_|invalid())?;
        let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|_|invalid())?;
        db.busy_timeout(Duration::from_secs(2)).map_err(|_|invalid())?;
        db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA synchronous=FULL;").map_err(|_|invalid())?;
        let app:i64=db.pragma_query_value(None,"application_id",|r|r.get(0)).map_err(|_|invalid())?;
        if app==0{
            ensure!(db.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0)).map_err(|_|invalid())?==0,"Foreign secure catalog");
            db.execute_batch("BEGIN IMMEDIATE;CREATE TABLE secret(id TEXT PRIMARY KEY,body BLOB NOT NULL);CREATE TABLE private_binding(salt TEXT PRIMARY KEY);PRAGMA application_id=1280529221;PRAGMA user_version=1;COMMIT;").map_err(|_|invalid())?;
        }else{
            ensure!(app==APP_ID&&db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0)).map_err(|_|invalid())?==1,"Foreign secure catalog");
        }
        let count:i64=db.query_row("SELECT count(*) FROM private_binding",[],|r|r.get(0)).map_err(|_|invalid())?;
        if count==0{db.execute("INSERT INTO private_binding VALUES(?1)",[Uuid::new_v4().to_string()]).map_err(|_|invalid())?;}
        ensure!(count<=1,"Invalid private alias metadata");
        let salt:String=db.query_row("SELECT salt FROM private_binding",[],|r|r.get(0)).map_err(|_|invalid())?;
        let locator_salt=Uuid::parse_str(&salt).map_err(|_|invalid())?;
        ensure!(!locator_salt.is_nil()&&locator_salt.to_string()==salt,"Invalid private alias metadata");
        let m=Self{secure,db,_manager_lock:manager_lock,session:BTreeMap::new(),vault,manager_id:Uuid::new_v4(),locator_salt};
        m.entries()?;Ok(m)
    }
    pub fn storage_available(&self,mode:StorageMode)->bool{match mode{StorageMode::SessionOnly=>true,StorageMode::OsVault=>self.vault.available()}}
    fn entries(&self)->Result<Vec<Entry>>{
        self.secure.verify().map_err(|_|invalid())?;
        let mut stmt=self.db.prepare("SELECT id,body FROM secret ORDER BY id LIMIT 129").map_err(|_|invalid())?;
        let mut rows=stmt.query([]).map_err(|_|invalid())?;let mut out=vec![];
        let mut names=BTreeSet::new();
        while let Some(row)=rows.next().map_err(|_|invalid())?{
            let id:String=row.get(0).map_err(|_|invalid())?;
            let raw=row.get_ref(1).map_err(|_|invalid())?.as_blob().map_err(|_|invalid())?;
            ensure!(raw.len()<=8192,"Invalid secure catalog metadata");
            let e:Entry=serde_json::from_slice(raw).map_err(|_|invalid())?;
            e.validate().map_err(|_|invalid())?;
            ensure!(e.id.to_string()==id&&names.insert(e.name.to_lowercase()),"Invalid secure catalog identity");
            out.push(e);
        }
        ensure!(out.len()<=MAX_SECRETS,"Secure catalog capacity");Ok(out)
    }
    fn value(&self,e:&Entry)->Result<Option<SecretValue>>{
        match e.storage{StorageMode::SessionOnly=>Ok(self.session.get(&e.id).map(SecretValue::duplicate)),StorageMode::OsVault=>self.vault.read(e.id)}
    }
    fn descriptor(&self,e:Entry)->SecretDescriptor{
        let status=if !e.enabled{SecretStatus::Disabled}else{match self.value(&e){Ok(Some(_))=>SecretStatus::Available,Ok(None)=>SecretStatus::Missing,Err(_)=>SecretStatus::BackendUnavailable}};
        SecretDescriptor{id:e.id,alias:format!("secret:{}",e.id),revision:e.revision,name:e.name,purpose:e.purpose,variable:e.variable,projects:e.projects,enabled:e.enabled,storage:e.storage,status,literature_service:e.literature_service}
    }
    pub fn descriptors(&self)->Result<Vec<SecretDescriptor>>{
        let entries=self.entries()?;
        // Re-opened metadata must not display known secret values, even if
        // tampered while the app was closed. Only exact owned credential IDs
        // are checked; no system credential enumeration.
        self.check_metadata(&entries,None)?;
        Ok(entries.into_iter().map(|e|self.descriptor(e)).collect())
    }
    fn check_metadata(&self,entries:&[Entry],new:Option<&SecretValue>)->Result<()>{
        let mut known=Vec::new();
        for e in entries{
            if e.storage==StorageMode::OsVault&&!self.vault.available(){continue}
            if let Some(v)=self.value(e).map_err(|_|invalid())?{known.push(v)}
        }
        if let Some(v)=new{known.push(v.duplicate())}
        let matcher=SecretMatcher::new(known);
        ensure!(!entries.iter().flat_map(Entry::text).any(|s|matcher.contains_bytes(s.as_bytes())),"Secret value cannot appear in metadata");
        Ok(())
    }
    /// Owner dialog may validate only the non-secret fields before accepting
    /// masked input; cancellation never creates a credential or descriptor.
    pub fn validate_draft(&self,draft:&SecretDraft)->Result<()>{
        let mut entries=self.entries()?;
        ensure!(entries.len()<MAX_SECRETS&&!entries.iter().any(|x|x.name.to_lowercase()==draft.name.to_lowercase()),"Secret name exists or capacity reached");
        let e=Entry{id:Uuid::new_v4(),revision:1,name:draft.name.clone(),purpose:draft.purpose.clone(),variable:draft.variable.clone(),projects:draft.projects.clone(),enabled:true,storage:StorageMode::SessionOnly,locator_hash:None,literature_service:None};
        e.validate()?;entries.push(e);self.check_metadata(&entries,None)
    }
    /// Owner-local display only. Short values and multiline/file contents
    /// remain completely masked; a longer printable one-line value reveals
    /// only a limited prefix/suffix, and the length stays fixed.
    pub fn display_mask(&self,id:Uuid)->Result<Option<DisplayMask>>{
        let e=self.entries()?.into_iter().find(|e|e.id==id).ok_or_else(invalid)?;
        let Some(v)=self.value(&e)?else{return Ok(None)};
        let text=v.0.as_str();
        if text.len()<16||!text.is_ascii()||text.chars().any(char::is_control){
            return Ok(Some(DisplayMask("******".into())))
        }
        Ok(Some(DisplayMask(format!("{}******{}",&text[..3],&text[text.len()-2..]))))
    }
    /// Ingress from an explicitly owner-approved paste/dialog only. Never
    /// register text generated by a provider as a trusted credential. Value
    /// remains session-only; it cannot be used until an isolated run review.
    pub fn register_ingress_session_secret(&mut self,project:Uuid,mut draft:SecretDraft,value:SecretValue,owner_confirmed:bool)->Result<SecretDescriptor>{
        ensure!(owner_confirmed&&!project.is_nil(),"Owner secret registration required");
        draft.projects=vec![project];
        self.insert(draft,value,StorageMode::SessionOnly)
    }
    /// Strict alias lookup returns metadata only, not a credential or a
    /// reusable execution grant. Unknown and out-of-scope aliases fail closed.
    pub fn descriptor_for_alias(&self,project:Uuid,alias:&str)->Result<SecretDescriptor>{
        let id=Uuid::parse_str(alias.strip_prefix("secret:").ok_or_else(invalid)?).map_err(|_|invalid())?;
        ensure!(alias==format!("secret:{id}"),"Invalid secret alias");
        self.descriptors()?.into_iter().find(|e|e.id==id&&e.projects.contains(&project)).ok_or_else(invalid)
    }
    /// Trusted host boundary only. The returned object cannot serialize or
    /// expose secret values; blocked output gets a fixed generic denial.
    pub fn matcher_for_host(&self)->Result<SecretMatcher>{
        let mut source=vec![];
        for e in self.entries()?{
            if e.storage==StorageMode::OsVault&&!self.vault.available(){continue}
            if let Some(v)=self.value(&e).map_err(|_|invalid())?{
                let alias=e.enabled.then(||ScopedAlias{value:format!("secret:{}",e.id),projects:e.projects.clone()});source.push((alias,v));
            }
        }
        Ok(SecretMatcher::with_aliases(source))
    }
    /// Companion to the owner-only .env parser, never a model wire endpoint.
    pub(crate) fn prepare_owner_file(&self,path:&Path)->Result<ReviewedOwnerFile>{
        self.secure.verify().map_err(|_|invalid())?;
        #[cfg(any(target_os="linux",target_os="macos",windows))]{
            Ok(ReviewedOwnerFile{manager:self.manager_id,deadline:Instant::now()+Duration::from_secs(180),file:reviewed_file::BoundFile::prepare(path)?})
        }
        #[cfg(not(any(target_os="linux",target_os="macos",windows)))]{
            let _=path;Err(anyhow!("Reviewed file import unavailable on this platform"))
        }
    }
    /// The trusted parser's output must be host-only zeroizing typed data,
    /// not arbitrary result text. This crate-private callback is never
    /// exposed to an agent tool, plugin, endpoint or third-party command.
    pub(crate) fn read_owner_file_for_parser<R>(&self,review:&mut ReviewedOwnerFile,approved:bool,parser:impl FnOnce(&[u8])->Result<R>)->Result<R>{
        ensure!(approved&&review.manager==self.manager_id&&Instant::now()<review.deadline,"File review expired or refused");
        self.secure.verify().map_err(|_|invalid())?;
        #[cfg(any(target_os="linux",target_os="macos",windows))]{
            let value=review.file.read_checked()?;
            parser(value.bytes())
        }
        #[cfg(not(any(target_os="linux",target_os="macos",windows)))]{
            let _=(review,parser);Err(anyhow!("Reviewed file import unavailable on this platform"))
        }
    }
    /// For one project's request/transcript filtering. All known values are
    /// matched, including disabled and unrelated ones; only exact authorized
    /// metadata scope gets an opaque alias. This never authorizes execution.
    pub fn matcher_for_project(&self,project:Uuid)->Result<SecretMatcher>{
        ensure!(!project.is_nil(),"Invalid research scope");
        let mut matcher=self.matcher_for_host()?;
        matcher.project=Some(project);
        Ok(matcher)
    }
    /// Only the owner-prompt controller may pass an explicitly selected
    /// path. The tool protocol carries a request for an alias, never this path.
    pub fn prepare_secret_file(&self,path:&Path,draft:SecretDraft)->Result<ReviewedSecretFile>{
        self.validate_draft(&draft)?;
        #[cfg(any(target_os="linux",target_os="macos",windows))]{
            Ok(ReviewedSecretFile{manager:self.manager_id,draft,deadline:Instant::now()+Duration::from_secs(180),locator_hash:self.hash_locator(path)?,file:reviewed_file::BoundFile::prepare(path)?})
        }
        #[cfg(not(any(target_os="linux",target_os="macos",windows)))]{
            let _=(path,draft);Err(anyhow!("Reviewed secret file import is unavailable on this platform"))
        }
    }
    pub fn import_reviewed_secret_file(&mut self,mut review:ReviewedSecretFile,approved:bool,storage:StorageMode)->Result<SecretDescriptor>{
        ensure!(approved&&review.manager==self.manager_id&&Instant::now()<review.deadline,"Secret file review expired or refused");
        ensure!(self.storage_available(storage),"Requested credential storage unavailable");
        #[cfg(any(target_os="linux",target_os="macos",windows))]{
            let draft=review.draft;
            self.validate_draft(&draft)?;
            let value=review.file.read_checked()?;
            self.insert_inner(draft,value,storage,Some(review.locator_hash),None)
        }
        #[cfg(not(any(target_os="linux",target_os="macos",windows)))]{
            let _=(review,storage);Err(anyhow!("Reviewed secret file import is unavailable on this platform"))
        }
    }
    fn hash_locator(&self,path:&Path)->Result<String>{
        use sha2::{Digest,Sha256};
        ensure!(path.is_absolute()&&!path.components().any(|p|matches!(p,std::path::Component::ParentDir|std::path::Component::CurDir)),"Invalid alias locator");
        let mut hash=Sha256::new();hash.update(b"litshop-secret-locator-v1");hash.update(self.locator_salt.as_bytes());hash.update(path.as_os_str().as_encoded_bytes());
        Ok(format!("{:x}",hash.finalize()))
    }
    /// No access to the selected file occurs on lookup. An already reviewed
    /// exact locator resolves only to its existing project-scoped alias.
    pub fn alias_for_registered_locator(&self,project:Uuid,path:&Path)->Result<Option<String>>{
        let hash=self.hash_locator(path)?;
        let entries=self.entries()?;
        Ok(entries.into_iter().find(|e|e.enabled&&e.projects.contains(&project)&&e.locator_hash.as_deref()==Some(&hash)).map(|e|format!("secret:{}",e.id)))
    }
    pub fn insert(&mut self,draft:SecretDraft,value:SecretValue,storage:StorageMode)->Result<SecretDescriptor>{self.insert_inner(draft,value,storage,None,None)}
    fn insert_inner(&mut self,draft:SecretDraft,value:SecretValue,storage:StorageMode,locator_hash:Option<String>,literature_service:Option<SearchProvider>)->Result<SecretDescriptor>{
        ensure!(self.storage_available(storage),"OS vault unavailable; select session-only storage explicitly");
        let mut entries=self.entries()?;
        ensure!(entries.len()<MAX_SECRETS&&!entries.iter().any(|x|x.name.to_lowercase()==draft.name.to_lowercase()),"Secret name exists or capacity reached");
        if let Some(hash)=locator_hash.as_deref(){
            ensure!(!entries.iter().any(|e|e.locator_hash.as_deref()==Some(hash)&&e.projects.iter().any(|p|draft.projects.contains(p))),"Secret file already has an alias in this research");
        }
        let e=Entry{id:Uuid::new_v4(),revision:1,name:draft.name,purpose:draft.purpose,variable:draft.variable,projects:draft.projects,enabled:true,storage,locator_hash,literature_service};
        e.validate()?;entries.push(e.clone());self.check_metadata(&entries,Some(&value))?;
        let body=serde_json::to_vec(&e).map_err(|_|invalid())?;
        // Publish value first; failed catalog creation cannot silently expose
        // it. Generic native target has a random fixed ID and is never listed.
        if storage==StorageMode::OsVault{
            self.vault.put(e.id,&value)?;
            let verified=self.vault.read(e.id).is_ok_and(|v|v.is_some_and(|x|x.bytes()==value.bytes()));
            if !verified{let _=self.vault.delete(e.id);return Err(anyhow!("OS credential persistence verification failed"))}
        }
        let result=self.db.execute("INSERT INTO secret(id,body) VALUES(?1,?2)",params![e.id.to_string(),body]);
        if result.is_err(){if storage==StorageMode::OsVault{let _=self.vault.delete(e.id);}return Err(invalid())}
        if storage==StorageMode::SessionOnly{self.session.insert(e.id,value);}
        self.secure.verify().map_err(|_|invalid())?;
        Ok(self.descriptor(e))
    }
    /// Dedicated global service credential: never grants process environment,
    /// project access or arbitrary HTTP. One credential per provider; normal
    /// owner vault management can disable/remove it before replacement.
    pub fn register_literature_api_key(&mut self,provider:SearchProvider,value:SecretValue,storage:StorageMode,approved:bool)->Result<SecretDescriptor>{
        ensure!(approved&&provider.requires_api_key()&&(4..=4096).contains(&value.0.len())&&value.bytes().iter().all(|b|b.is_ascii_graphic()),"Literature API credential review unavailable");
        ensure!(!self.entries()?.iter().any(|e|e.literature_service==Some(provider)),"Literature provider credential already exists; remove or replace in owner vault");
        let (name,variable)=match provider{SearchProvider::WebOfScience=>("Web of Science API","WOS_API_KEY"),SearchProvider::IeeeXplore=>("IEEE Xplore API","IEEE_XPLORE_API_KEY"),_=>return Err(invalid())};
        self.insert_inner(SecretDraft{name:name.into(),purpose:"Owner approved bibliographic service requests".into(),variable:variable.into(),projects:vec![]},value,storage,None,Some(provider))
    }
    pub fn prepare_literature_search(&self,query:LiteratureQuery,route:ResolvedRoute)->Result<LiteratureApiReview>{
        ensure!(query.provider().requires_api_key(),"Literature API credential is not needed for this provider");
        let entries=self.entries()?;let found:Vec<_>=entries.iter().filter(|e|e.literature_service==Some(query.provider())&&e.enabled).collect();
        ensure!(found.len()==1,"Configure an enabled credential for this literature provider");
        let e=found[0];ensure!(self.value(e)?.is_some(),"Literature provider credential unavailable");
        let matcher=self.matcher_for_host()?;ensure!(!matcher.contains_bytes(query.text().as_bytes()),"Literature query contains a protected value");
        litshop_plugins::execution_result_guard::ResultGuard::default().check_bytes(query.text().as_bytes())?;
        Ok(LiteratureApiReview{manager:self.manager_id,id:e.id,revision:e.revision,query,route,credential_name:e.name.clone(),deadline:Instant::now()+Duration::from_secs(180)})
    }
    pub fn approve_literature_search(&self,review:LiteratureApiReview,approved:bool)->Result<LiteratureApiGrant>{
        ensure!(approved&&review.manager==self.manager_id&&Instant::now()<review.deadline,"Literature API review expired or refused");
        let e=self.entries()?.into_iter().find(|e|e.id==review.id&&e.revision==review.revision&&e.enabled&&e.literature_service==Some(review.query.provider())).ok_or_else(invalid)?;
        let value=self.value(&e)?.ok_or_else(invalid)?;let matcher=self.matcher_for_host()?;
        ensure!(!matcher.contains_bytes(review.query.text().as_bytes()),"Literature query contains a protected value");
        Ok(LiteratureApiGrant{review,value,matcher})
    }
    pub fn set_enabled(&mut self,id:Uuid,expected_revision:u64,enabled:bool)->Result<SecretDescriptor>{
        let mut e=self.entries()?.into_iter().find(|e|e.id==id&&e.revision==expected_revision).ok_or_else(invalid)?;
        if e.enabled!=enabled{e.enabled=enabled;e.revision=e.revision.checked_add(1).ok_or_else(invalid)?;
            self.db.execute("UPDATE secret SET body=?1 WHERE id=?2",params![serde_json::to_vec(&e).map_err(|_|invalid())?,id.to_string()]).map_err(|_|invalid())?;
        }
        Ok(self.descriptor(e))
    }
    pub fn remove(&mut self,id:Uuid,expected_revision:u64)->Result<()>{
        let e=self.entries()?.into_iter().find(|e|e.id==id&&e.revision==expected_revision).ok_or_else(invalid)?;
        if e.storage==StorageMode::OsVault{self.vault.delete(id)?;}
        self.session.remove(&id);
        self.db.execute("DELETE FROM secret WHERE id=?1",[id.to_string()]).map_err(|_|invalid())?;
        self.secure.verify().map_err(|_|invalid())?;Ok(())
    }
    /// Opaque grant binds exact owner-reviewed project/task/attempt/command
    /// identity. The current build cannot issue actual execution permits.
    pub fn review_execution(&self,binding:ExecutionBinding,ids:&[Uuid])->Result<SecretExecutionReview>{
        binding.validate()?;
        ensure!(!ids.is_empty()&&ids.len()<=32&&ids.iter().copied().collect::<BTreeSet<_>>().len()==ids.len(),"Invalid selected secret identities");
        let entries=self.entries()?;
        let mut revisions=BTreeMap::new();let mut variables=BTreeSet::new();
        for id in ids{
            let e=entries.iter().find(|e|e.id==*id&&e.enabled&&e.projects.contains(&binding.project_id)).ok_or_else(denied)?;
            ensure!(variables.insert(&e.variable)&&self.value(e)?.is_some(),"Execution secret unavailable or duplicate environment variable");
            revisions.insert(*id,e.revision);
        }
        Ok(SecretExecutionReview{manager:self.manager_id,binding,revisions,deadline:Instant::now()+Duration::from_secs(180)})
    }
    pub fn approve_execution(&self,review:SecretExecutionReview,approved:bool)->Result<SecretExecutionGrant>{
        ensure!(approved&&review.manager==self.manager_id&&Instant::now()<review.deadline,"Secret execution review expired or refused");
        // Do not transform a general MXC diagnostic or client boolean into
        // proof that the child is isolated. Current backend is not accepted.
        ensure!(crate::execution_availability::ExecutionAvailability::current_build().program_available(),"Isolated execution is not yet available; secrets remain unissued");
        Err(denied())
    }
    /// Host-only, no model-facing getter. A verified execution permit has
    /// no public constructor and this build cannot create one. It will be
    /// supplied by a future independently accepted isolated runner.
    #[allow(dead_code)]
    pub(crate) fn consume_for_verified_execution(&self,grant:SecretExecutionGrant,proof:VerifiedIsolatedExecution)->Result<SecretEnvironment>{
        let review=grant.0;
        ensure!(review.manager==self.manager_id&&review.binding==proof.binding&&Instant::now()<review.deadline,"Secret execution review expired or scope changed");
        let entries=self.entries()?;let mut pairs=vec![];
        for(id,rev)in review.revisions{
            let e=entries.iter().find(|e|e.id==id&&e.revision==rev&&e.enabled&&e.projects.contains(&review.binding.project_id)).ok_or_else(denied)?;
            let value=self.value(e)?.ok_or_else(denied)?;
            pairs.push((e.variable.clone(),value));
        }
        Ok(SecretEnvironment{pairs})
    }
}
/// Exact native owner request. Never serialized, no API key getter. One
/// move-only approval consumes the reviewed credential revision and route.
pub struct LiteratureApiReview{manager:Uuid,id:Uuid,revision:u64,query:LiteratureQuery,route:ResolvedRoute,credential_name:String,deadline:Instant}
impl LiteratureApiReview{
    pub fn query(&self)->&LiteratureQuery{&self.query}
    pub fn endpoint(&self)->&'static str{self.query.provider().endpoint()}
    pub fn route_summary(&self)->String{self.route.summary()}
    pub fn credential_name(&self)->&str{&self.credential_name}
}
pub struct LiteratureApiGrant{review:LiteratureApiReview,value:SecretValue,matcher:SecretMatcher}
impl LiteratureApiGrant{
    pub fn execute(self,cancel:&std::sync::atomic::AtomicBool)->Result<SearchPage>{
        ensure!(Instant::now()<self.review.deadline&&!cancel.load(std::sync::atomic::Ordering::Acquire),"Literature API approval expired or cancelled");
        // Recheck route in the same bounded host lane. Neither credentials nor
        // result provenance leave this adapter as request URLs or raw JSON.
        ensure!(litshop_capture::literature_search::resolve_literature_route()?==self.review.route,"Reviewed literature network route changed");
        let page=litshop_capture::literature_search::search_literature_authenticated(&self.review.query,&self.review.route,cancel,self.value.0.as_str())?;
        let projected=serde_json::to_value(&page)?;
        ensure!(!self.matcher.contains_json(&projected),"Literature provider response withheld by credential boundary");
        litshop_plugins::execution_result_guard::ResultGuard::default().check_json(&projected)?;
        Ok(page)
    }
}
/// The host computes this digest from the actual reviewed program, argument
/// vector, working directory and isolation policy. No model can mint a permit.
#[derive(Clone,PartialEq,Eq)]
pub struct ExecutionBinding{pub project_id:Uuid,pub task_id:Uuid,pub attempt_id:Uuid,pub invocation_sha256:String}
impl ExecutionBinding{
    fn validate(&self)->Result<()>{
        ensure!(!self.project_id.is_nil()&&!self.task_id.is_nil()&&!self.attempt_id.is_nil()&&self.invocation_sha256.len()==64&&self.invocation_sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),"Invalid execution binding");Ok(())
    }
}
pub struct SecretExecutionReview{manager:Uuid,binding:ExecutionBinding,revisions:BTreeMap<Uuid,u64>,deadline:Instant}
pub struct SecretExecutionGrant(SecretExecutionReview);
pub(crate) struct VerifiedIsolatedExecution{binding:ExecutionBinding}
/// Sealed environment material for a future accepted runner. No Command or
/// generic closure is exposed in this build; process/debug/argv never see it.
pub(crate) struct SecretEnvironment{pairs:Vec<(String,SecretValue)>}
impl SecretEnvironment{
    #[allow(dead_code)]
    pub(crate) fn matcher(&self)->SecretMatcher{SecretMatcher::new(self.pairs.iter().map(|(_,v)|v.duplicate()).collect())}
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use std::os::unix::fs::{DirBuilderExt,PermissionsExt,symlink};
    fn private_temp()->Result<(tempfile::TempDir,PathBuf)>{
        let tmp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let p=tmp.path().join("security");
        fs::DirBuilder::new().mode(0o700).create(&p)?;
        Ok((tmp,p))
    }
    fn manager(p:&Path)->Result<SecretManager>{SecretManager::open_secure(SecureDirectory::open(p)?,Box::new(NativeVault))}
    fn draft(project:Uuid,name:&str)->SecretDraft{
        SecretDraft{name:name.into(),purpose:"Research service".into(),variable:"RESEARCH_API_KEY".into(),projects:vec![project]}
    }
    fn secret(s:&str)->SecretValue{SecretValue::from_owned(s.to_owned()).unwrap()}
    #[test]
    fn literature_api_credentials_are_provider_scoped_and_never_execution_aliases()->Result<()>{
        let (_tmp,p)=private_temp()?;let mut m=manager(&p)?;let raw="Synthetic-Literature-Service-Credential";
        let provider=SearchProvider::WebOfScience;let query=||LiteratureQuery::new(provider,"synthetic paper",3);
        assert!(m.prepare_literature_search(query()?,ResolvedRoute::direct()).is_err());
        assert!(m.register_literature_api_key(provider,secret(raw),StorageMode::SessionOnly,false).is_err());
        let desc=m.register_literature_api_key(provider,secret(raw),StorageMode::SessionOnly,true)?;
        assert!(desc.projects.is_empty());assert_eq!(desc.literature_service,Some(provider));
        assert!(m.descriptor_for_alias(Uuid::new_v4(),&desc.alias).is_err());
        assert!(m.prepare_literature_search(LiteratureQuery::new(SearchProvider::IeeeXplore,"synthetic",2)?,ResolvedRoute::direct()).is_err());
        assert!(m.prepare_literature_search(LiteratureQuery::new(provider,raw,2)?,ResolvedRoute::direct()).is_err());
        let review=m.prepare_literature_search(query()?,ResolvedRoute::direct())?;assert_eq!(review.endpoint(),provider.endpoint());
        assert!(m.approve_literature_search(review,false).is_err());
        let review=m.prepare_literature_search(query()?,ResolvedRoute::direct())?;
        let disabled=m.set_enabled(desc.id,desc.revision,false)?;assert!(m.approve_literature_search(review,true).is_err());
        m.set_enabled(desc.id,disabled.revision,true)?;
        let review=m.prepare_literature_search(query()?,ResolvedRoute::direct())?;let grant=m.approve_literature_search(review,true)?;
        // Cancellation before execution must not contact a real provider.
        assert!(grant.execute(&std::sync::atomic::AtomicBool::new(true)).is_err());
        assert!(!serde_json::to_string(&m.descriptors()?)?.contains(raw));
        let out=m.matcher_for_host()?.project_text_for_scope(raw,Some(Uuid::new_v4())).unwrap();assert!(!out.contains(raw)&&!out.contains(&desc.alias));
        assert!(!fs::read(p.join(DB))?.windows(raw.len()).any(|v|v==raw.as_bytes()));Ok(())
    }
    #[test]
    fn ephemeral_catalog_no_plaintext_and_owner_scope()->Result<()>{
        let (_tmp,p)=private_temp()?;let project=Uuid::new_v4();let mut m=manager(&p)?;
        assert!(manager(&p).is_err(),"multiple local owner managers cannot mutate catalog");
        assert!(!m.storage_available(StorageMode::OsVault));
        let text="FixtureOnly_diagnostic_secret_71!";
        let desc=m.insert(draft(project,"Example key"),secret(text),StorageMode::SessionOnly)?;
        assert_eq!(desc.status,SecretStatus::Available);
        assert!(m.descriptor_for_alias(Uuid::new_v4(),&desc.alias).is_err());
        assert_eq!(m.descriptor_for_alias(project,&desc.alias)?.id,desc.id);
        assert!(!serde_json::to_string(&m.descriptors()?)?.contains(text));
        let mask=m.display_mask(desc.id)?.unwrap();assert_eq!(mask.as_str(),"Fix******1!");
        let own=m.matcher_for_project(project)?.project_text(&format!("value {text}")).unwrap();
        assert!(own.contains(&desc.alias)&&!own.contains(text));
        let foreign=m.matcher_for_project(Uuid::new_v4())?.project_text(&format!("value {text}")).unwrap();
        assert!(foreign.contains("[credential withheld]")&&!foreign.contains(&desc.alias)&&!foreign.contains(text));
        let mut leaking=draft(project,"Another key");leaking.purpose=text.into();
        assert!(m.validate_draft(&leaking).is_err());
        let leaked=m.matcher_for_host()?;
        assert!(leaked.contains_bytes(text.as_bytes()));
        use base64::{Engine as _,engine::general_purpose::STANDARD};
        assert!(leaked.contains_bytes(STANDARD.encode(text).as_bytes()));
        assert!(leaked.contains_json(&serde_json::json!({(text):"fixture"})));
        assert!(!leaked.contains_bytes(b"ordinary safe result"));
        let execution=ExecutionBinding{project_id:project,task_id:Uuid::new_v4(),attempt_id:Uuid::new_v4(),invocation_sha256:"a".repeat(64)};
        let review=m.review_execution(execution.clone(),&[desc.id])?;
        assert!(m.approve_execution(review,true).is_err(),"No accepted isolation, no environment material");
        let mut invalid=execution.clone();invalid.project_id=Uuid::new_v4();
        assert!(m.review_execution(invalid,&[desc.id]).is_err());
        drop(m);
        for f in fs::read_dir(&p)?{
            let f=f?;
            if f.file_type()?.is_file(){assert!(!contains(&fs::read(f.path())?,text.as_bytes()));}
        }
        let m=manager(&p)?;
        let stored=m.descriptors()?.pop().unwrap();
        assert_eq!(stored.id,desc.id);assert_eq!(stored.status,SecretStatus::Missing,"memory secret cannot persist plaintext");
        assert!(m.review_execution(execution,&[stored.id]).is_err());
        Ok(())
    }
    #[test]
    fn owner_selected_file_does_not_read_links_or_unreviewed_changes()->Result<()>{
        let (tmp,p)=private_temp()?;let project=Uuid::new_v4();let mut m=manager(&p)?;
        let file=tmp.path().join("owner.pem");
        let text="-----BEGIN PRIVATE KEY-----\nSYNTHETIC_ONLY_KEY_LINE_123456\n-----END PRIVATE KEY-----\n";
        fs::write(&file,text)?;fs::set_permissions(&file,fs::Permissions::from_mode(0o600))?;
        let link=tmp.path().join("link");symlink(&file,&link)?;
        assert!(m.prepare_secret_file(&link,draft(project,"Link key")).is_err());
        let hard=tmp.path().join("hard");fs::hard_link(&file,&hard)?;
        assert!(m.prepare_secret_file(&file,draft(project,"Linked key")).is_err());fs::remove_file(hard)?;
        let review=m.prepare_secret_file(&file,draft(project,"Owner key"))?;
        assert!(m.import_reviewed_secret_file(review,false,StorageMode::SessionOnly).is_err());
        assert!(m.alias_for_registered_locator(project,&file)?.is_none());
        let review=m.prepare_secret_file(&file,draft(project,"Owner key"))?;
        let replacement=tmp.path().join("replacement");fs::write(&replacement,text)?;
        fs::set_permissions(&replacement,fs::Permissions::from_mode(0o600))?;fs::rename(replacement,&file)?;
        assert!(m.import_reviewed_secret_file(review,true,StorageMode::SessionOnly).is_err());
        let review=m.prepare_secret_file(&file,draft(project,"Owner key"))?;
        let desc=m.import_reviewed_secret_file(review,true,StorageMode::SessionOnly)?;
        assert!(m.matcher_for_host()?.contains_bytes(b"SYNTHETIC_ONLY_KEY_LINE_123456"));
        assert_eq!(m.alias_for_registered_locator(project,&file)?.as_deref(),Some(desc.alias.as_str()));
        assert!(m.alias_for_registered_locator(Uuid::new_v4(),&file)?.is_none());
        let db=fs::read(p.join(DB))?;
        assert!(!contains(&db,text.as_bytes()));assert!(!contains(&db,file.as_os_str().as_encoded_bytes()));
        assert!(is_sensitive_locator("C:\\Users\\owner\\.ssh\\id_ed25519"));
        assert!(is_sensitive_locator("~/.litship/security/execution-secrets.sqlite3"));
        assert!(!is_sensitive_locator("workspace/results.csv"));
        Ok(())
    }
}

#[path="workspace_dotenv.rs"] mod workspace_dotenv;
pub use workspace_dotenv::{DotenvEntryDescriptor,DotenvEntryState,DotenvImportReceipt,DotenvImportReview,DotenvImportStatus};
