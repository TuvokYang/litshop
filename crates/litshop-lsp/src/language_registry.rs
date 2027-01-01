//! Host-native language server registry and explicit launch review.
//! No transport, process spawn, auto-install, project execution, network,
//! credential injection or inferred LSP capabilities. The protocol adapter
//! negotiates actual server capabilities after a separately approved launch.
use anyhow::{bail,ensure,Context,Result};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use uuid::Uuid;
use std::{collections::{BTreeMap,BTreeSet},fs::{self,File,OpenOptions},path::{Path,PathBuf},time::SystemTime};

pub const MAX_PROFILES:usize=64;
pub const MAX_WORKSPACE_ROOTS:usize=16;
const MAX_REGISTRY_BYTES:usize=256*1024;
const MAX_OPTIONS_BYTES:usize=32*1024;
const MAX_ARGS:usize=64;
const MAX_ARGS_BYTES:usize=16*1024;

/// LSP TextDocumentItem.languageId, not a syntax-grammar name or a provider
/// capability hint. Unknown extensions do not automatically start a server.
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum LanguageId{
    Python,TypeScript,TypeScriptReact,JavaScript,JavaScriptReact,C,Cpp,Fortran,Vhdl,Verilog,SystemVerilog,
}
impl LanguageId{
    pub const ALL:[Self;11]=[Self::Python,Self::TypeScript,Self::TypeScriptReact,Self::JavaScript,Self::JavaScriptReact,
        Self::C,Self::Cpp,Self::Fortran,Self::Vhdl,Self::Verilog,Self::SystemVerilog];
    pub fn wire(self)->&'static str{
        match self{
            Self::Python=>"python",Self::TypeScript=>"typescript",Self::TypeScriptReact=>"typescriptreact",
            Self::JavaScript=>"javascript",Self::JavaScriptReact=>"javascriptreact",Self::C=>"c",Self::Cpp=>"cpp",
            Self::Fortran=>"fortran",Self::Vhdl=>"vhdl",Self::Verilog=>"verilog",Self::SystemVerilog=>"systemverilog",
        }
    }
    pub fn display(self)->&'static str{
        match self{
            Self::Python=>"Python",Self::TypeScript=>"TypeScript",Self::TypeScriptReact=>"TypeScript JSX",
            Self::JavaScript=>"JavaScript",Self::JavaScriptReact=>"JavaScript JSX",Self::C=>"C",Self::Cpp=>"C++",
            Self::Fortran=>"Fortran",Self::Vhdl=>"VHDL",Self::Verilog=>"Verilog",Self::SystemVerilog=>"SystemVerilog",
        }
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum FileLanguage{Known(LanguageId),Ambiguous(&'static [LanguageId]),Unknown}
/// Deliberately refuse to guess C/C++ headers. An owner selection (or the
/// exact reviewed C/C++ compilation context in a later host) can resolve
/// the language. A .v file is HDL in this explicitly supported registry;
/// do not advertise Coq support. Explicit language may be set by owner.
pub fn language_for_path(path:&Path)->FileLanguage{
    use LanguageId::*;
    let Some(ext)=path.extension().and_then(|v|v.to_str())else{return FileLanguage::Unknown};
    if ext=="C"{return FileLanguage::Known(Cpp);}
    let ext=ext.to_ascii_lowercase();
    let language=match ext.as_str(){
        "py"|"pyw"|"pyi"=>Python,
        "ts"|"mts"|"cts"=>TypeScript,"tsx"=>TypeScriptReact,
        "js"|"mjs"|"cjs"=>JavaScript,"jsx"=>JavaScriptReact,
        "c"=>C,"cc"|"cpp"|"cxx"|"c++"|"hpp"|"hh"|"hxx"|"h++"|"inl"=>Cpp,
        "h"=>return FileLanguage::Ambiguous(&[C,Cpp]),
        "f"|"for"|"f77"|"f90"|"f95"|"f03"|"f05"|"f08"|"f18"|"fpp"=>Fortran,
        "vhd"|"vhdl"=>Vhdl,"v"|"vh"=>Verilog,"sv"|"svh"=>SystemVerilog,
        _=>return FileLanguage::Unknown
    };
    FileLanguage::Known(language)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ServerKind{Pyright,TypeScriptLanguageServer,TypeScriptNative7,Clangd,Fortls,VhdlLs,Verible,Custom}
/// Documentation-backed recommendations only, not installed binaries,
/// advertised server capabilities, executable permissions or project trust.
#[derive(Clone,Copy,Debug)]
pub struct ServerTemplate{
    pub kind:ServerKind,pub name:&'static str,pub command:&'static str,pub args:&'static [&'static str],
    pub languages:&'static [LanguageId],pub project_markers:&'static [&'static str],pub documentation:&'static str,
}
const PY_LANG:&[LanguageId]=&[LanguageId::Python];
const TS_LANG:&[LanguageId]=&[LanguageId::TypeScript,LanguageId::TypeScriptReact,LanguageId::JavaScript,LanguageId::JavaScriptReact];
const CPP_LANG:&[LanguageId]=&[LanguageId::C,LanguageId::Cpp];
const FORTRAN_LANG:&[LanguageId]=&[LanguageId::Fortran];
const VHDL_LANG:&[LanguageId]=&[LanguageId::Vhdl];
const VERILOG_LANG:&[LanguageId]=&[LanguageId::Verilog,LanguageId::SystemVerilog];
pub const SERVER_TEMPLATES:&[ServerTemplate]=&[
    ServerTemplate{kind:ServerKind::Pyright,name:"Pyright",command:"pyright-langserver",args:&["--stdio"],languages:PY_LANG,
        project_markers:&["pyrightconfig.json","pyproject.toml"],documentation:"https://github.com/microsoft/pyright/blob/main/docs/configuration.md"},
    ServerTemplate{kind:ServerKind::TypeScriptLanguageServer,name:"TypeScript Language Server",command:"typescript-language-server",args:&["--stdio"],languages:TS_LANG,
        project_markers:&["tsconfig.json","jsconfig.json","package.json"],documentation:"https://github.com/typescript-language-server/typescript-language-server/blob/master/docs/configuration.md"},
    // TypeScript 7 has its own native LSP. Not a silent substitute for
    // the classic JS tsserver bridge or a claim about current features.
    ServerTemplate{kind:ServerKind::TypeScriptNative7,name:"TypeScript 7 native LSP",command:"tsc",args:&["--lsp","--stdio"],languages:TS_LANG,
        project_markers:&["tsconfig.json","jsconfig.json","package.json"],documentation:"https://github.com/microsoft/TypeScript/blob/main/tsc/cmd/tsc/lsp.go"},
    ServerTemplate{kind:ServerKind::Clangd,name:"clangd",command:"clangd",args:&[],languages:CPP_LANG,
        project_markers:&[".clangd","compile_commands.json","compile_flags.txt","build/compile_commands.json"],documentation:"https://clangd.llvm.org/installation"},
    ServerTemplate{kind:ServerKind::Fortls,name:"fortls",command:"fortls",args:&["--disable_autoupdate"],languages:FORTRAN_LANG,
        project_markers:&[".fortlsrc",".fortls.json",".fortls"],documentation:"https://fortls.fortran-lang.org/options.html"},
    ServerTemplate{kind:ServerKind::VhdlLs,name:"VHDL-LS",command:"vhdl_ls",args:&[],languages:VHDL_LANG,
        project_markers:&["vhdl_ls.toml"],documentation:"https://github.com/VHDL-LS/rust_hdl/wiki/Language-Server-Configuration"},
    ServerTemplate{kind:ServerKind::Verible,name:"Verible",command:"verible-verilog-ls",args:&[],languages:VERILOG_LANG,
        project_markers:&["verible.filelist",".rules.verible_lint"],documentation:"https://github.com/chipsalliance/verible/blob/master/verible/verilog/tools/ls/README.md"},
];
impl ServerTemplate{
    pub fn initialization_defaults(&self)->Value{
        if self.kind==ServerKind::TypeScriptLanguageServer{json!({"disableAutomaticTypingAcquisition":true})}else{json!({})}
    }
    pub fn settings_defaults(&self)->Value{
        if self.kind==ServerKind::TypeScriptNative7{
            // Current native source parses workspace/configuration for these
            // sections (js/ts takes precedence) and these ATA preferences.
            let disabled=json!({"tsserver":{"automaticTypeAcquisition":{"enabled":false}},"disableAutomaticTypeAcquisition":true});
            json!({"javascript":disabled.clone(),"typescript":disabled.clone(),"js/ts":disabled})
        }else{json!({})}
    }
}
pub fn template(kind:ServerKind)->Option<&'static ServerTemplate>{SERVER_TEMPLATES.iter().find(|row|row.kind==kind)}
pub fn recommendations(language:LanguageId)->impl Iterator<Item=&'static ServerTemplate>{
    SERVER_TEMPLATES.iter().filter(move|row|row.languages.contains(&language))
}
fn empty_object()->Value{json!({})}
fn valid_profile_id(id:&str)->bool{!id.is_empty()&&id.len()<=64&&id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))}
fn display_field(value:&str,max:usize)->bool{!value.trim().is_empty()&&value.len()<=max&&!value.chars().any(char::is_control)}
fn argument_field(value:&str)->bool{value.len()<=4096&&!value.chars().any(char::is_control)}
fn credential_like_key(value:&str)->bool{
    let key=value.to_ascii_lowercase().replace(['_','-'],"");
    ["apikey","password","secret","clientsecret","accesstoken","bearertoken","authorization","credential","credentials","privatekey"].contains(&key.as_str())
}
fn bounded_object(value:&Value)->Result<()>{
    ensure!(value.is_object(),"LSP configuration must be a bounded JSON object");
    fn visit(v:&Value,depth:usize,count:&mut usize)->Result<()>{
        *count+=1;ensure!(depth<=16&&*count<=4096,"LSP configuration shape exceeds limit");
        match v{
            Value::Object(o)=>for (k,v) in o{ensure!(display_field(k,256)&&!credential_like_key(k),"LSP settings must not contain credential fields");visit(v,depth+1,count)?;},
            Value::Array(a)=>for v in a{visit(v,depth+1,count)?;},
            Value::String(s)=>ensure!(s.len()<=4096&&!s.chars().any(char::is_control),"Invalid LSP configuration string"),
            _=>{}
        }
        Ok(())
    }
    let mut count=0;visit(value,0,&mut count)?;
    ensure!(serde_json::to_vec(value)?.len()<=MAX_OPTIONS_BYTES,"LSP configuration exceeds the byte bound");Ok(())
}
fn absolute_program(path:&Path)->Result<()>{
    ensure!(path.is_absolute()&&path.to_str().is_some_and(|value|display_field(value,4096)),"Use an explicitly selected absolute language server executable");
    let name=path.file_name().and_then(|n|n.to_str()).context("Missing language server executable name")?.to_ascii_lowercase();
    let stem=name.strip_suffix(".exe").unwrap_or(&name);
    ensure!(!["cmd","powershell","pwsh","sh","bash","zsh","fish","dash","wscript","cscript","mshta"].contains(&stem)
        &&![".cmd",".bat",".ps1"].iter().any(|ext|name.ends_with(*ext)),
        "Shell launchers are not supported; select the actual executable or interpreter plus explicit entry argument");
    #[cfg(windows)]ensure!(name.ends_with(".exe"),"Windows language server launch requires an actual .exe, not an npm shell shim");
    Ok(())
}
/// Device-local owner configuration, never loaded automatically from a
/// repository, model response, provider stdout or project JSON. Allows an
/// installed custom stdio server for an explicit list of languages.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProfile{
    pub id:String,pub label:String,pub kind:ServerKind,
    pub enabled:bool,pub languages:Vec<LanguageId>,
    pub program:PathBuf,pub args:Vec<String>,
    #[serde(default="empty_object")]pub initialization_options:Value,
    #[serde(default="empty_object")]pub settings:Value,
}
impl ServerProfile{
    /// The recommendation is initially disabled. An owner must choose an
    /// actual installed program (no PATH resolution, install or auto-start).
    pub fn from_template(kind:ServerKind,id:String,program:PathBuf)->Result<Self>{
        let row=template(kind).context("A custom server needs explicit configuration")?;
        let result=Self{id,label:row.name.into(),kind,enabled:false,languages:row.languages.to_vec(),program,
            args:row.args.iter().map(|s|(*s).into()).collect(),initialization_options:row.initialization_defaults(),settings:row.settings_defaults()};
        result.validate()?;Ok(result)
    }
    pub fn validate(&self)->Result<()>{
        ensure!(valid_profile_id(&self.id)&&display_field(&self.label,128),"Invalid language server profile identity");
        absolute_program(&self.program)?;
        let langs=self.languages.iter().copied().collect::<BTreeSet<_>>();
        ensure!(!langs.is_empty()&&langs.len()==self.languages.len()&&langs.len()<=LanguageId::ALL.len(),"Invalid or duplicate server languages");
        if let Some(row)=template(self.kind){ensure!(self.languages.iter().all(|l|row.languages.contains(l)),"Language differs from this server template; use a custom profile");}
        ensure!(self.args.len()<=MAX_ARGS&&self.args.iter().all(|arg|argument_field(arg)&&!arg.strip_prefix("--").is_some_and(|flag|credential_like_key(flag.split('=').next().unwrap_or(""))))
            &&self.args.iter().map(|arg|arg.len()).sum::<usize>()<=MAX_ARGS_BYTES,"Language server arguments exceed allowed bounds");
        // argv is an exact array, not a shell command. Refuse explicit
        // alternative transport switches: our host is stdio-only.
        ensure!(!self.args.iter().any(|arg|{
            let flag=arg.trim_start_matches('-').split('=').next().unwrap_or("");arg.starts_with('-')&&matches!(flag,"socket"|"port"|"node-ipc"|"ipc"|"pipe"|"listen")
        }),"Only the stdio language server transport is supported");
        bounded_object(&self.initialization_options)?;bounded_object(&self.settings)?;
        if matches!(self.kind,ServerKind::Pyright|ServerKind::TypeScriptLanguageServer|ServerKind::TypeScriptNative7){
            ensure!(self.args.iter().filter(|arg|arg.as_str()=="--stdio").count()==1,"This language server requires its explicit --stdio argument");
        }
        if self.kind==ServerKind::TypeScriptNative7{
            ensure!(self.args.iter().filter(|arg|arg.as_str()=="--lsp").count()==1
                &&!self.args.iter().any(|arg|arg.trim_start_matches('-').split('=').next()==Some("runExternalCode")),
                "TypeScript 7 requires --lsp and must not enable external project plugins");
            for section in ["javascript","typescript","js/ts"]{
                let settings=&self.settings[section];
                ensure!(settings["tsserver"]["automaticTypeAcquisition"]["enabled"].as_bool()==Some(false)
                    &&settings["disableAutomaticTypeAcquisition"].as_bool()==Some(true),
                    "TypeScript native type-acquisition preferences must remain disabled");
            }
        }
        if self.kind==ServerKind::Fortls{
            ensure!(self.args.iter().any(|arg|arg=="--disable_autoupdate")&&!self.args.iter().any(|arg|arg.starts_with("--disable_autoupdate=")),
                "fortls requires the explicit disable-autoupdate option");
        }
        if self.kind==ServerKind::TypeScriptLanguageServer{
            ensure!(self.initialization_options.get("disableAutomaticTypingAcquisition").and_then(Value::as_bool)==Some(true),
                "TypeScript automatic type acquisition must be explicitly disabled");
        }
        Ok(())
    }
}
/// Persistable bounded data only. The host owns device-local storage and
/// approval; parser never reads a project-provided profile or runs a server.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryDocument{version:u32,profiles:Vec<ServerProfile>}
pub struct LanguageServerRegistry{instance:Uuid,revision:u64,profiles:BTreeMap<String,ServerProfile>}
impl Default for LanguageServerRegistry{
    fn default()->Self{Self{instance:Uuid::new_v4(),revision:0,profiles:BTreeMap::new()}}
}
impl LanguageServerRegistry{
    pub fn from_json(bytes:&[u8])->Result<Self>{
        ensure!(bytes.len()<=MAX_REGISTRY_BYTES,"Language server registry exceeds bounded size");
        let doc:RegistryDocument=serde_json::from_slice(bytes)?;
        ensure!(doc.version==1&&doc.profiles.len()<=MAX_PROFILES,"Unsupported language server registry");
        let mut registry=Self::default();
        for profile in doc.profiles{
            ensure!(!registry.profiles.contains_key(&profile.id),"Duplicate language server identity");
            registry.put(profile)?;
        }
        Ok(registry)
    }
    pub fn to_json(&self)->Result<Vec<u8>>{
        let doc=RegistryDocument{version:1,profiles:self.profiles.values().cloned().collect()};
        let bytes=serde_json::to_vec_pretty(&doc)?;ensure!(bytes.len()<=MAX_REGISTRY_BYTES,"Language server registry exceeds bounded size");Ok(bytes)
    }
    pub fn get(&self,id:&str)->Option<&ServerProfile>{self.profiles.get(id)}
    pub fn profiles(&self)->impl Iterator<Item=&ServerProfile>{self.profiles.values()}
    pub fn configured_for(&self,language:LanguageId)->impl Iterator<Item=&ServerProfile>{
        self.profiles.values().filter(move|row|row.languages.contains(&language))
    }
    /// Never choose by list order: multiple matching configurations require
    /// an explicit owner profile choice before launch.
    pub fn put(&mut self,profile:ServerProfile)->Result<()>{
        profile.validate()?;
        ensure!(self.profiles.contains_key(&profile.id)||self.profiles.len()<MAX_PROFILES,"Language server profile limit reached");
        let id=profile.id.clone();let next=self.revision.checked_add(1).context("Language server configuration revision exhausted")?;
        let previous=self.profiles.insert(id.clone(),profile);
        if let Err(error)=self.to_json(){
            if let Some(previous)=previous{self.profiles.insert(id,previous);}else{self.profiles.remove(&id);}
            return Err(error);
        }
        self.revision=next;Ok(())
    }
    pub fn remove(&mut self,id:&str)->Result<bool>{
        if !self.profiles.contains_key(id){return Ok(false);}
        let next=self.revision.checked_add(1).context("Language server configuration revision exhausted")?;
        self.profiles.remove(id);self.revision=next;Ok(true)
    }
    /// Explicit pre-launch review. Does not spawn a executable, probe
    /// --version, parse project configuration, install, connect or search PATH.
    pub fn review_launch(&self,id:&str,language:LanguageId,roots:&[PathBuf])->Result<LaunchReview>{
        let profile=self.profiles.get(id).context("Select an installed language server profile")?;
        profile.validate()?;
        ensure!(profile.enabled&&profile.languages.contains(&language),"Language server is disabled or not configured for this language");
        let program=ProgramWitness::open(&profile.program)?;
        let workspace=WorkspaceRoots::open(roots)?;
        let review=LaunchReview{registry_instance:self.instance,registry_revision:self.revision,profile:profile.clone(),language,program,workspace};
        review.check_current(self)?;Ok(review)
    }
}

fn link_or_reparse(metadata:&fs::Metadata)->bool{
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;metadata.file_type().is_symlink()||metadata.file_attributes()&0x400!=0}
    #[cfg(not(windows))]{metadata.file_type().is_symlink()}
}
fn existing_path_chain(path:&Path,directory:bool)->Result<()>{
    ensure!(path.is_absolute()&&path.to_str().is_some_and(|v|display_field(v,4096)),"LSP root or document must be an absolute local path");
    for part in path.ancestors(){
        let md=fs::symlink_metadata(part)?;
        ensure!(!link_or_reparse(&md)&&if part==path&&!directory{md.is_file()}else{md.is_dir()},
            "LSP root or document contains a link, reparse point or wrong storage type");
    }
    Ok(())
}
fn open_checked(path:&Path,directory:bool)->Result<File>{
    existing_path_chain(path,directory)?;
    let mut options=OpenOptions::new();options.read(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC|if directory{libc::O_DIRECTORY}else{libc::O_NONBLOCK});}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS,FILE_FLAG_OPEN_REPARSE_POINT};
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT|if directory{FILE_FLAG_BACKUP_SEMANTICS}else{0});}
    let file=options.open(path)?;
    physical_id(&file,directory)?;Ok(file)
}
fn physical_id(file:&File,directory:bool)->Result<(u64,u64)>{
    let metadata=file.metadata()?;
    ensure!(!link_or_reparse(&metadata)&&if directory{metadata.is_dir()}else{metadata.is_file()},"Reviewed physical LSP storage identity changed");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;return Ok((metadata.dev(),metadata.ino()));}
    #[cfg(windows)]{
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::HANDLE,Storage::FileSystem::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION,FILE_ATTRIBUTE_REPARSE_POINT}};
        let mut info=BY_HANDLE_FILE_INFORMATION::default();
        ensure!(unsafe{GetFileInformationByHandle(file.as_raw_handle() as HANDLE,&mut info)}!=0
            &&info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT==0,"Native LSP storage identity unavailable");
        return Ok((u64::from(info.dwVolumeSerialNumber),(u64::from(info.nFileIndexHigh)<<32)|u64::from(info.nFileIndexLow)));
    }
    #[cfg(not(any(unix,windows)))]{bail!("Physical LSP identity unavailable on this platform")}
}
#[derive(PartialEq,Eq)]
struct ProgramStamp{identity:(u64,u64),len:u64,modified:SystemTime,change:(i128,i128)}
fn program_stamp(file:&File)->Result<ProgramStamp>{
    let metadata=file.metadata()?;
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;ensure!(metadata.permissions().mode()&0o111!=0,"Selected language server is not executable");}
    #[cfg(unix)]let change={use std::os::unix::fs::MetadataExt;(i128::from(metadata.ctime()),i128::from(metadata.ctime_nsec()))};
    #[cfg(windows)]let change={use std::os::windows::fs::MetadataExt;(i128::from(metadata.creation_time()),i128::from(metadata.last_write_time()))};
    #[cfg(not(any(unix,windows)))]let change=(0,0);
    Ok(ProgramStamp{identity:physical_id(file,false)?,len:metadata.len(),modified:metadata.modified()?,change})
}
/// This is an exact local path/physical identity fence, not a binary
/// authenticity, signature, dependency or OS execution verification claim.
/// The explicitly chosen symlink/shim may resolve to a regular executable;
/// the review displays and uses its actual resolved path, never PATH search.
struct ProgramWitness{selected:PathBuf,resolved:PathBuf,held:File,stamp:ProgramStamp}
impl ProgramWitness{
    fn open(selected:&Path)->Result<Self>{
        absolute_program(selected)?;
        let resolved=fs::canonicalize(selected)?;
        absolute_program(&resolved)?;
        let held=open_checked(&resolved,false)?;
        let stamp=program_stamp(&held)?;
        let result=Self{selected:selected.to_owned(),resolved,held,stamp};result.check()?;Ok(result)
    }
    fn check(&self)->Result<()>{
        ensure!(fs::canonicalize(&self.selected)?==self.resolved&&program_stamp(&self.held)?==self.stamp
            &&program_stamp(&open_checked(&self.resolved,false)?)?==self.stamp,"Reviewed executable route changed; select it again");
        Ok(())
    }
}
struct RootWitness{path:PathBuf,held:File,id:(u64,u64)}
impl RootWitness{
    fn open(path:&Path)->Result<Self>{
        // Owner chooses exact physical root; do not walk up from a document
        // or inherit a mutable current directory/foreign project.
        let originally=open_checked(path,true)?;
        let resolved=fs::canonicalize(path)?;
        ensure!(resolved.parent().is_some(),"A drive/filesystem root is not a bounded project workspace");
        let held=open_checked(&resolved,true)?;
        let id=physical_id(&held,true)?;
        ensure!(physical_id(&originally,true)?==id,"LSP workspace selection changed");
        let root=Self{path:resolved,held,id};root.check()?;Ok(root)
    }
    fn check(&self)->Result<()>{
        ensure!(physical_id(&self.held,true)?==self.id&&physical_id(&open_checked(&self.path,true)?,true)?==self.id,
            "Reviewed physical workspace root changed");
        Ok(())
    }
}
/// Physical file location bound to the explicitly authorized ordinary editor
/// buffer. Bytes deliberately are not equated to disk: a dirty buffer is a
/// different reviewed snapshot. Replacing a file (even a legitimate atomic
/// save) requires a new binding/session, rather than following a pathname.
pub(crate) struct DocumentBinding{path:PathBuf,held:File,id:(u64,u64),parent:RootWitness}
impl DocumentBinding{
    pub(crate) fn open(workspace:&WorkspaceRoots,path:&Path)->Result<Self>{
        workspace.document_root(path)?;
        ensure!(fs::canonicalize(path)?==path,"Select a canonical ordinary editor file");
        let held=open_checked(path,false)?;
        let id=physical_id(&held,false)?;
        let parent=RootWitness::open(path.parent().context("Missing ordinary editor parent")?)?;
        let binding=Self{path:path.to_owned(),held,id,parent};
        binding.check(workspace)?;Ok(binding)
    }
    pub(crate) fn check(&self,workspace:&WorkspaceRoots)->Result<()>{
        workspace.document_root(&self.path)?;
        self.parent.check()?;
        ensure!(fs::canonicalize(&self.path)?==self.path
            &&physical_id(&self.held,false)?==self.id
            &&physical_id(&open_checked(&self.path,false)?,false)?==self.id,
            "Reviewed ordinary editor file was replaced");
        #[cfg(unix)]{
            use std::os::unix::fs::MetadataExt;
            ensure!(self.held.metadata()?.nlink()==1,"Linked ordinary editor files are not admitted");
        }
        #[cfg(windows)]{
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::{Foundation::HANDLE,Storage::FileSystem::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION}};
            let mut info=BY_HANDLE_FILE_INFORMATION::default();
            ensure!(unsafe{GetFileInformationByHandle(self.held.as_raw_handle() as HANDLE,&mut info)}!=0
                &&info.nNumberOfLinks==1,"Linked ordinary editor files are not admitted");
        }
        Ok(())
    }
    pub(crate) fn path(&self)->&Path{&self.path}
    pub(crate) fn identity(&self)->(u64,u64){self.id}
}

/// Ordered explicit roots; first is the exact CWD/primary root. No
/// auto-discovery, implicit parent scan, mkdir, project search or file IO by
/// a language server. This guards host document routing, not OS sandboxing.
pub struct WorkspaceRoots{roots:Vec<RootWitness>}
impl WorkspaceRoots{
    pub fn open(paths:&[PathBuf])->Result<Self>{
        ensure!(!paths.is_empty()&&paths.len()<=MAX_WORKSPACE_ROOTS,"Select one or more bounded project workspace roots");
        let mut roots:Vec<RootWitness>=Vec::with_capacity(paths.len());
        for path in paths{
            let root=RootWitness::open(path)?;
            ensure!(!roots.iter().any(|prior|prior.id==root.id||prior.path.starts_with(&root.path)||root.path.starts_with(&prior.path)),
                "Duplicate or nested LSP workspace roots need an explicit non-overlapping selection");
            roots.push(root);
        }
        let result=Self{roots};result.check_current()?;Ok(result)
    }
    pub fn paths(&self)->impl Iterator<Item=&Path>{self.roots.iter().map(|root|root.path.as_path())}
    pub fn primary(&self)->&Path{&self.roots[0].path}
    pub fn len(&self)->usize{self.roots.len()}
    pub fn is_empty(&self)->bool{self.roots.is_empty()}
    pub fn check_current(&self)->Result<()>{for root in &self.roots{root.check()?;}Ok(())}
    /// The host supplies an existing owner-selected regular file, never a
    /// server-supplied arbitrary URI. Reject aliases from within a root that
    /// lead outside. Virtual/new-file handling is a separate editor lane.
    pub fn document_root(&self,path:&Path)->Result<usize>{
        self.check_current()?;
        existing_path_chain(path,false)?;
        let resolved=fs::canonicalize(path)?;
        existing_path_chain(&resolved,false)?;
        let index=self.roots.iter().position(|root|resolved.starts_with(&root.path)).context("Document lies outside the reviewed language server roots")?;
        self.roots[index].check()?;Ok(index)
    }
    pub fn marker_hints(&self,kind:ServerKind)->Result<Vec<ProjectMarkerHint>>{
        self.check_current()?;
        let Some(row)=template(kind)else{return Ok(vec![])};
        let mut out=vec![];
        for (root_index,root) in self.roots.iter().enumerate(){
            for &marker in row.project_markers{
                let location=root.path.join(marker);
                let status=match fs::symlink_metadata(&location){
                    Ok(md) if md.is_file()&&!link_or_reparse(&md)&&existing_path_chain(&location,false).is_ok()
                        &&fs::canonicalize(&location).is_ok_and(|path|path.starts_with(&root.path))=>MarkerStatus::Present,
                    Ok(_)=>MarkerStatus::Unavailable,
                    Err(error) if error.kind()==std::io::ErrorKind::NotFound=>MarkerStatus::NotFound,
                    Err(_)=>MarkerStatus::Unavailable,
                };
                out.push(ProjectMarkerHint{root_index,marker,status});
            }
        }
        self.check_current()?;Ok(out)
    }
    /// Pass only the observed initialize result's capabilities object, not
    /// registry defaults. No capability guessed from server name/version.
    pub fn route_after_initialize(&self,actual_capabilities:&Value)->WorkspaceRoute{
        if self.len()==1{return WorkspaceRoute::SingleRoot;}
        if actual_capabilities.pointer("/workspace/workspaceFolders/supported").and_then(Value::as_bool)==Some(true){
            WorkspaceRoute::MultipleRootsSupported
        }else{WorkspaceRoute::SeparateActorsRequired}
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum MarkerStatus{Present,NotFound,Unavailable}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ProjectMarkerHint{pub root_index:usize,pub marker:&'static str,pub status:MarkerStatus}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum WorkspaceRoute{SingleRoot,MultipleRootsSupported,SeparateActorsRequired}
/// Owner-visible immutable settings and exact executable/root witnesses.
/// Deliberately no Clone; a stale or denied review can't be reused.
pub struct LaunchReview{
    registry_instance:Uuid,registry_revision:u64,profile:ServerProfile,language:LanguageId,
    program:ProgramWitness,workspace:WorkspaceRoots,
}
impl LaunchReview{
    pub fn profile(&self)->&ServerProfile{&self.profile}
    pub fn language(&self)->LanguageId{self.language}
    pub fn selected_program(&self)->&Path{&self.program.selected}
    pub fn executable(&self)->&Path{&self.program.resolved}
    pub fn workspace(&self)->&WorkspaceRoots{&self.workspace}
    pub fn check_current(&self,registry:&LanguageServerRegistry)->Result<()>{
        ensure!(registry.instance==self.registry_instance&&registry.revision==self.registry_revision
            &&registry.get(&self.profile.id)==Some(&self.profile),"Language server configuration changed; review again");
        self.profile.validate()?;self.program.check()?;self.workspace.check_current()
    }
    /// This only prepares host input. Native launch must separately verify
    /// actual process isolation/permissions, especially child process and
    /// network/install constraints. Owner trust alone is not containment.
    pub fn approve(self,registry:&LanguageServerRegistry,approved:bool,workspace_reviewed:bool)->Result<LaunchSpec>{
        ensure!(approved&&workspace_reviewed,"Explicit installed language server and workspace action review required");
        self.check_current(registry)?;Ok(LaunchSpec{review:self,approval_id:Uuid::new_v4()})
    }
}
/// Move-only launch plan, no Command/spawn/network code. Its getters are for
/// an actual native host, not model tools or public remote serialization.
pub struct LaunchSpec{review:LaunchReview,approval_id:Uuid}
impl LaunchSpec{
    pub(crate) fn approval_id(&self)->Uuid{self.approval_id}
    pub fn executable(&self)->&Path{self.review.executable()}
    pub fn args(&self)->&[String]{&self.review.profile.args}
    pub fn language(&self)->LanguageId{self.review.language()}
    pub fn kind(&self)->ServerKind{self.review.profile.kind}
    pub fn working_directory(&self)->&Path{self.review.workspace.primary()}
    pub fn workspace(&self)->&WorkspaceRoots{&self.review.workspace}
    pub fn initialization_options(&self)->&Value{&self.review.profile.initialization_options}
    /// This is only the exact owner-reviewed configuration object already in
    /// local memory. No host preferences/credentials, environment variables
    /// or project files are read in response to a server configuration query.
    /// The protocol adapter must independently verify requested scopeUri.
    pub fn configuration_section(&self,section:Option<&str>)->Option<Value>{
        let root=&self.review.profile.settings;
        let Some(section)=section else{return Some(root.clone());};
        if !display_field(section,256){return None;}
        if let Some(exact)=root.get(section){return Some(exact.clone());}
        let mut current=root;
        for part in section.split('.'){
            if part.is_empty(){return None;}
            current=current.get(part)?;
        }
        Some(current.clone())
    }
    /// Native host must call immediately before spawn; no implicit fallback,
    /// environment expansion or silent project switch. No actual OS sandbox
    /// proof is generated by this module.
    pub fn verify_current(&self,registry:&LanguageServerRegistry)->Result<()>{self.review.check_current(registry)}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_language_ids_and_official_stdio_templates_are_not_capabilities(){
        use LanguageId::*;
        for (path,expected) in [("main.py",Python),("model.pyi",Python),("app.mts",TypeScript),("view.tsx",TypeScriptReact),
            ("app.cjs",JavaScript),("view.jsx",JavaScriptReact),("main.c",C),("MAIN.C",Cpp),("main.cxx",Cpp),
            ("module.F90",Fortran),("legacy.for",Fortran),("pkg.VHD",Vhdl),("top.v",Verilog),("rtl.svh",SystemVerilog)]{
            assert_eq!(language_for_path(Path::new(path)),FileLanguage::Known(expected));
            assert!(recommendations(expected).next().is_some());
        }
        assert_eq!(language_for_path(Path::new("ambiguous.h")),FileLanguage::Ambiguous(&[C,Cpp]));
        assert_eq!(language_for_path(Path::new("credential.pem")),FileLanguage::Unknown);
        assert_eq!(TypeScriptReact.wire(),"typescriptreact");assert_eq!(JavaScriptReact.wire(),"javascriptreact");
        assert_eq!(Vhdl.wire(),"vhdl");assert_eq!(SystemVerilog.wire(),"systemverilog");
        assert_eq!(template(ServerKind::Pyright).unwrap().args,&["--stdio"]);
        assert_eq!(template(ServerKind::TypeScriptLanguageServer).unwrap().initialization_defaults()["disableAutomaticTypingAcquisition"],true);
        let native=template(ServerKind::TypeScriptNative7).unwrap();
        assert_eq!(native.args,&["--lsp","--stdio"]);assert_eq!(native.settings_defaults()["js/ts"]["tsserver"]["automaticTypeAcquisition"]["enabled"],false);
        assert_eq!(template(ServerKind::Fortls).unwrap().args,&["--disable_autoupdate"]);
        assert!(template(ServerKind::VhdlLs).unwrap().project_markers.contains(&"vhdl_ls.toml"));
        assert!(template(ServerKind::Verible).unwrap().project_markers.contains(&"verible.filelist"));
        assert!(template(ServerKind::Clangd).unwrap().args.is_empty());
        assert_eq!(recommendations(TypeScript).count(),2,"native and classic are separate explicit choices, never silent fallback");
    }
    #[test]
    fn bounded_device_registry_rejects_implicit_shell_network_and_wrong_server_configuration()->Result<()>{
        let path=if cfg!(windows){PathBuf::from(r"C:\Installed\node.exe")}else{PathBuf::from("/installed/node")};
        let mut profile=ServerProfile::from_template(ServerKind::Pyright,"python".into(),path.clone())?;
        assert!(!profile.enabled);
        profile.enabled=true;profile.args=vec!["/installed/pyright/langserver.index.js".into(),"--stdio".into()];
        profile.settings=json!({"python":{"analysis":{"typeCheckingMode":"basic"}}});
        let mut registry=LanguageServerRegistry::default();registry.put(profile.clone())?;
        assert_eq!(registry.get("python"),Some(&profile));
        let bytes=registry.to_json()?;let decoded=LanguageServerRegistry::from_json(&bytes)?;
        assert_eq!(decoded.get("python"),Some(&profile));
        let bad=|modify:fn(&mut ServerProfile)|{let mut c=profile.clone();modify(&mut c);assert!(c.validate().is_err());};
        bad(|p|p.program=PathBuf::from("node"));
        bad(|p|p.args.push("--socket=9000".into()));
        bad(|p|p.args.clear());
        bad(|p|p.languages.push(LanguageId::Cpp));
        bad(|p|p.settings=json!({"password":"never retain this credential field"}));
        bad(|p|p.args.push("--api-key=test".into()));
        let duplicate=serde_json::to_vec(&json!({"version":1,"profiles":[profile.clone(),profile.clone()]}))?;
        assert!(LanguageServerRegistry::from_json(&duplicate).is_err());
        let mut old=ServerProfile::from_template(ServerKind::TypeScriptLanguageServer,"classic".into(),path.clone())?;
        old.initialization_options=json!({"disableAutomaticTypingAcquisition":false});assert!(old.validate().is_err());
        let mut native=ServerProfile::from_template(ServerKind::TypeScriptNative7,"native".into(),path.clone())?;
        native.args.push("--runExternalCode".into());assert!(native.validate().is_err());
        let mut fortran=ServerProfile::from_template(ServerKind::Fortls,"fortran".into(),path)?;
        fortran.args.clear();assert!(fortran.validate().is_err());
        Ok(())
    }
    #[cfg(unix)]
    fn fixture()->Result<(tempfile::TempDir,PathBuf,PathBuf,PathBuf,LanguageServerRegistry)>{
        use std::os::unix::fs::PermissionsExt;
        let temp=tempfile::tempdir()?;
        let base=fs::canonicalize(temp.path())?;
        let program=base.join("synthetic-language-server");
        // The contents deliberately are not an executable implementation.
        // This test verifies path review only and must never invoke it.
        fs::write(&program,b"not launched")?;fs::set_permissions(&program,fs::Permissions::from_mode(0o700))?;
        let a=base.join("project a");let b=base.join("project b");fs::create_dir(&a)?;fs::create_dir(&b)?;
        fs::write(a.join("main.c"),b"int local;")?;fs::write(b.join("other.c"),b"int other;")?;
        fs::write(a.join("compile_commands.json"),b"[]")?;
        let mut profile=ServerProfile::from_template(ServerKind::Clangd,"clangd".into(),program.clone())?;
        profile.enabled=true;profile.settings=json!({"editor":{"tabSize":4}});
        let mut registry=LanguageServerRegistry::default();registry.put(profile)?;
        Ok((temp,program,a,b,registry))
    }
    #[cfg(unix)]
    #[test]
    fn real_root_launch_review_refuses_aliases_and_observes_actual_multi_root_capabilities()->Result<()>{
        use std::os::unix::fs::symlink;
        let (temp,program,a,b,registry)=fixture()?;
        let alias=a.join("foreign");symlink(&b,&alias)?;
        let review=registry.review_launch("clangd",LanguageId::C,&[a.clone(),b.clone()])?;
        assert_eq!(review.executable(),program);
        assert_eq!(review.workspace().document_root(&a.join("main.c"))?,0);
        assert_eq!(review.workspace().document_root(&b.join("other.c"))?,1);
        assert!(review.workspace().document_root(&alias.join("other.c")).is_err());
        assert!(review.workspace().document_root(&program).is_err());
        assert!(review.workspace().marker_hints(ServerKind::Clangd)?.iter().any(|h|h.root_index==0&&h.marker=="compile_commands.json"&&h.status==MarkerStatus::Present));
        assert_eq!(review.workspace().route_after_initialize(&json!({})),WorkspaceRoute::SeparateActorsRequired);
        assert_eq!(review.workspace().route_after_initialize(&json!({"workspace":{"workspaceFolders":{"supported":false}}})),WorkspaceRoute::SeparateActorsRequired);
        assert_eq!(review.workspace().route_after_initialize(&json!({"workspace":{"workspaceFolders":{"supported":true}}})),WorkspaceRoute::MultipleRootsSupported);
        let approved=review.approve(&registry,true,true)?;
        approved.verify_current(&registry)?;
        assert_eq!(approved.working_directory(),a);
        assert_eq!(approved.configuration_section(Some("editor.tabSize")),Some(json!(4)));
        assert!(approved.configuration_section(Some("credential.password")).is_none());
        assert!(registry.review_launch("clangd",LanguageId::C,&[a.clone(),a.clone()]).is_err());
        assert!(registry.review_launch("clangd",LanguageId::C,&[a.clone(),alias]).is_err());
        assert!(registry.review_launch("clangd",LanguageId::C,&[a.clone(),fs::canonicalize(temp.path())?]).is_err());
        assert!(registry.review_launch("clangd",LanguageId::C,&[a.clone()])?.approve(&registry,false,true).is_err());
        assert!(registry.review_launch("clangd",LanguageId::C,&[a])?.approve(&registry,true,false).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn reviewed_program_and_roots_cannot_follow_replacement_or_registry_recreation()->Result<()>{
        let (_temp,program,a,b,mut registry)=fixture()?;
        let approved=registry.review_launch("clangd",LanguageId::C,&[a.clone()])?.approve(&registry,true,true)?;
        let reconstructed=LanguageServerRegistry::from_json(&registry.to_json()?)?;
        assert!(approved.verify_current(&reconstructed).is_err());
        let original=registry.get("clangd").unwrap().clone();
        registry.put(original)?;assert!(approved.verify_current(&registry).is_err());
        let approved=registry.review_launch("clangd",LanguageId::C,&[a.clone()])?.approve(&registry,true,true)?;
        let moved=a.with_file_name("moved project");fs::rename(&a,moved)?;fs::create_dir(&a)?;
        assert!(approved.verify_current(&registry).is_err(),"same pathname is not a reviewed physical workspace");
        let approved=registry.review_launch("clangd",LanguageId::C,&[b])?.approve(&registry,true,true)?;
        let old=program.with_file_name("old-server");fs::rename(&program,old)?;
        use std::os::unix::fs::PermissionsExt;
        fs::write(&program,b"not launched")?;fs::set_permissions(&program,fs::Permissions::from_mode(0o700))?;
        assert!(approved.verify_current(&registry).is_err(),"same executable path is not the reviewed physical route");
        Ok(())
    }
}
