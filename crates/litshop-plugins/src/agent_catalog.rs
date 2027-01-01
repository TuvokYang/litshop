//! Built-in ACP discovery. Catalog scan is metadata-only and never invokes a
//! command, shell, npm shim, installer or authentication flow. A separate
//! immutable review is required before the bounded, actual ACP handshake.
//!
//! Provider launch contracts:
//! - https://github.com/agentclientprotocol/codex-acp (adapter, not plain codex)
//! - https://antigravity.google/docs/ide/extensions/acp/ (agy acp)
//! - https://geminicli.com/docs/cli/acp-mode/ (gemini --acp)
//! - https://opencode.ai/docs/cli/acp/ (opencode acp)
use crate::{
    acp::{AcpAuthMethod, AcpClient},
    agent_profiles::{self, AgentLaunchReview, AgentProfile},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest,Sha256};
use std::{
    collections::HashSet, env, fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_PATH_DIRS: usize = 128;
const MAX_MANIFEST: u64 = 128 * 1024;
const MAX_EXECUTABLE: u64 = 1024 * 1024 * 1024;
const MAX_PROBE_BYTES: usize = 16 * 1024;
const VERSION_DEADLINE: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT_SECONDS: u64 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum AgentKind { Codex, Antigravity, Gemini, OpenCode }
impl AgentKind {
    pub const fn id(self) -> &'static str {
        match self { Self::Codex=>"codex",Self::Antigravity=>"antigravity",Self::Gemini=>"gemini",Self::OpenCode=>"opencode" }
    }
    fn executable(self) -> &'static str {
        match self { Self::Codex=>"codex-acp",Self::Antigravity=>"agy",Self::Gemini=>"gemini",Self::OpenCode=>"opencode" }
    }
    fn acp_args(self) -> &'static [&'static str] {
        match self { Self::Codex=>&[],Self::Antigravity|Self::OpenCode=>&["acp"],Self::Gemini=>&["--acp"] }
    }
    fn catalog(self) -> AgentCatalogEntry {
        match self {
            Self::Codex => AgentCatalogEntry { kind:self,id:self.id(),name:"Codex ACP",install_url:"https://github.com/agentclientprotocol/codex-acp",npm_package:Some("@agentclientprotocol/codex-acp") },
            Self::Antigravity => AgentCatalogEntry { kind:self,id:self.id(),name:"Google Antigravity",install_url:"https://antigravity.google/docs/getting-started/?tab=cli",npm_package:None },
            Self::Gemini => AgentCatalogEntry { kind:self,id:self.id(),name:"Gemini CLI",install_url:"https://geminicli.com/docs/get-started/installation/",npm_package:Some("@google/gemini-cli") },
            Self::OpenCode => AgentCatalogEntry { kind:self,id:self.id(),name:"OpenCode",install_url:"https://opencode.ai/docs/",npm_package:Some("opencode-ai") },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentCatalogEntry {
    pub kind: AgentKind,
    pub id: &'static str,
    pub name: &'static str,
    pub install_url: &'static str,
    pub npm_package: Option<&'static str>,
}
pub fn builtin_agent_catalog() -> Vec<AgentCatalogEntry> {
    [AgentKind::Codex,AgentKind::Antigravity,AgentKind::Gemini,AgentKind::OpenCode]
        .into_iter().map(AgentKind::catalog).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum AgentStatus {
    Missing,
    /// An executable or package is present, but not yet user-reviewed/tested.
    Found,
    Unsupported,
    /// A successful real ACP v1 initialize. May still require provider login.
    Ready,
    Failed,
}

/// A failed managed slot remains a separate diagnostic even when a wholly
/// independent local installation is found. This is not launch authority.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ManagedInstallIssue{IntegrityFailure,UnsupportedLaunch}
impl ManagedInstallIssue{
    fn status(self)->AgentStatus{match self{Self::IntegrityFailure=>AgentStatus::Failed,Self::UnsupportedLaunch=>AgentStatus::Unsupported}}
    fn message(self)->&'static str{match self{Self::IntegrityFailure=>"Managed installation metadata or integrity check failed.",Self::UnsupportedLaunch=>"Managed install has an unsupported launch contract."}}
    fn unavailable(self,entry:AgentCatalogEntry)->AgentDetection{
        AgentDetection{entry,status:self.status(),candidate:None,message:self.message().into(),managed_issue:Some(self)}
    }
}
#[derive(Debug, Clone)]
pub struct AgentDetection {
    pub entry: AgentCatalogEntry,
    pub status: AgentStatus,
    pub candidate: Option<AgentCandidate>,
    pub message: String,
    pub managed_issue:Option<ManagedInstallIssue>,
}

/// A persisted managed install selector and the receipt digest observed by the
/// catalog. The installer verifies the full slot again on review/reverify.
/// This is a local integrity check, not a publisher signature or OS sandbox.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedAgentPin {
    pub root:PathBuf,
    pub kind:AgentKind,
    pub version:String,
    pub receipt_sha256:String,
}
impl ManagedAgentPin {
    pub fn validate(&self)->Result<()>{
        ensure!(clean_path(&self.root),"Managed agent root must be an absolute local directory");
        ensure!(!self.version.is_empty()&&self.version.len()<=64&&!self.version.starts_with('.')
            &&!self.version.ends_with('.')&&!self.version.contains("..")
            &&self.version.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'-'|b'+')),
            "Invalid managed agent version");
        ensure!(self.receipt_sha256.len()==64&&self.receipt_sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),
            "Invalid managed receipt fingerprint");
        Ok(())
    }
    fn receipt(&self)->PathBuf{self.root.join(self.kind.id()).join("versions").join(&self.version).join("receipt.json")}
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCandidate {
    pub kind: AgentKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub version_args: Vec<String>,
    pub source: String,
    /// Optional absolute Codex runtime selected from the explicit CODEX_PATH
    /// environment variable. It is NOT carried into a profile until a trusted
    /// version check establishes compatibility with this adapter.
    pub codex_path: Option<PathBuf>,
    min_codex_version: Option<String>,
    verified_override: bool,
    managed_pin: Option<ManagedAgentPin>,
    /// Node arguments prefix (the reviewed package's absolute entrypoint).
    prefix: Vec<String>,
}
impl AgentCandidate {
    fn make(kind:AgentKind,program:PathBuf,prefix:Vec<String>,source:String)->Self{
        let mut args=prefix.clone();
        args.extend(kind.acp_args().iter().map(|s|(*s).to_owned()));
        let mut version_args=prefix.clone();version_args.push("--version".to_owned());
        Self{kind,program,args,version_args,source,codex_path:None,min_codex_version:None,verified_override:false,managed_pin:None,prefix}
    }
    fn validate_preset(&self)->Result<()>{
        let mut expected=self.prefix.clone();
        expected.extend(self.kind.acp_args().iter().map(|v|(*v).to_owned()));
        if self.kind==AgentKind::Antigravity && self.args.last().is_some_and(|s|s=="--process-per-session"){expected.push("--process-per-session".into());}
        if self.kind==AgentKind::Gemini && self.args.last().is_some_and(|s|s=="--experimental-acp"){
            expected.pop();expected.push("--experimental-acp".into());
        }
        ensure!(self.args==expected,"Agent preset command arguments changed");
        let mut version=self.prefix.clone();version.push("--version".into());
        ensure!(version==self.version_args,"Agent preset version command changed");
        ensure!(native_executable(&self.program).as_ref()==Some(&self.program),"Agent must be an absolute native executable");
        if !self.prefix.is_empty(){
            ensure!(self.prefix.len()==1&&Path::new(&self.prefix[0]).is_absolute()
                && fs::metadata(&self.prefix[0]).is_ok_and(|m|m.is_file()),"Invalid direct Node package entrypoint");
        }
        Ok(())
    }
    /// Adding a preset is configuration only. No launch, credential access or
    /// library permission is granted. CODEX_PATH requires prior verification.
    pub fn profile(&self)->Result<AgentProfile>{
        self.validate_preset()?;
        let mut profile=AgentProfile::new(self.kind.catalog().name.to_owned(),self.program.clone())?;
        profile.id=format!("builtin-{}",self.kind.id());
        profile.args=self.args.clone();
        profile.managed_pin=self.managed_pin.clone();
        if self.verified_override{
            let configured=env::var_os("CODEX_PATH").context("CODEX_PATH changed after probe")?;
            ensure!(native_executable(Path::new(&configured))==self.codex_path,"CODEX_PATH changed after probe");
            profile.environment_refs.push("CODEX_PATH".into());
        }
        profile.validate()?;
        Ok(profile)
    }
    /// Builds exact immutable launch review, not a grant. GUI should perform
    /// this (hashing) on a worker and display the program, args, and hashes.
    pub fn review(&self)->Result<AgentCandidateReview>{
        self.validate_preset()?;
        let mut profile=self.profile()?;
        profile.timeout_seconds=HANDSHAKE_TIMEOUT_SECONDS;
        if let Some(override_path)=&self.codex_path{
            ensure!(self.kind==AgentKind::Codex && self.min_codex_version.is_some(),"Unverified Codex adapter minimum version");
            ensure!(env::var_os("CODEX_PATH").and_then(|v|native_executable(Path::new(&v))).as_ref()==Some(override_path),"CODEX_PATH changed before review");
            if !profile.environment_refs.iter().any(|s|s=="CODEX_PATH"){profile.environment_refs.push("CODEX_PATH".into());}
        }
        let launch=profile.review()?;
        if !self.prefix.is_empty(){
            let canonical=Path::new(&self.prefix[0]).canonicalize().context("Agent script disappeared during review")?;
            ensure!(launch.auxiliary_hashes().first().is_some_and(|(path,_)|path==&canonical),
                "Cannot bind this Node package entrypoint into the launch review");
        }
        let fallback=if self.managed_pin.is_none()&&self.kind==AgentKind::Gemini && self.args.last().is_some_and(|s|s=="--acp"){
            let mut old=profile.clone();
            old.args.pop();
            old.args.push("--experimental-acp".to_owned());
            let review=old.review()?;
            // This is one pre-reviewed alternative, not a dynamically
            // discovered command string.
            ensure!(review.sha256()==launch.sha256()&&review.auxiliary_hashes()==launch.auxiliary_hashes()&&review.network_route()==launch.network_route(),"Agent or effective route changed during review");
            Some(review)
        }else{None};
        Ok(AgentCandidateReview{candidate:self.clone(),launch,fallback})
    }
}

#[derive(Debug, Clone)]
pub struct AgentCandidateReview {
    candidate: AgentCandidate,
    launch: AgentLaunchReview,
    fallback: Option<AgentLaunchReview>,
}
impl AgentCandidateReview {
    pub fn candidate(&self)->&AgentCandidate{&self.candidate}
    pub fn program_sha256(&self)->&str{self.launch.sha256()}
    pub fn auxiliary_hashes(&self)->Vec<(PathBuf,String)>{self.launch.auxiliary_hashes().to_vec()}
    pub fn fallback_args(&self)->Option<&[String]>{self.fallback.as_ref().map(|v|v.profile().args.as_slice())}
    pub fn network_summary(&self)->String{self.launch.network_summary()}
}

#[derive(Debug, Clone)]
pub struct AgentProbe {
    pub candidate: AgentCandidate,
    pub status: AgentStatus,
    pub version: Option<String>,
    pub protocol_version: Option<u32>,
    pub auth_methods: Vec<AcpAuthMethod>,
    pub transport_witness:Option<crate::transport_probe::TransportProbeWitness>,
    pub message: String,
}

pub fn default_managed_root()->Result<PathBuf>{
    let registry=agent_profiles::default_registry_path()?;
    Ok(registry.parent().context("Agent registry has no device-local parent")?.join("agents"))
}

fn executable_name(stem:&str)->String{
    #[cfg(windows)] {format!("{stem}.exe")}
    #[cfg(not(windows))] {stem.to_owned()}
}
// The standalone codex-acp release archives retain the platform-specific
// binary name when unpacked (official v2.18.0 package.json bundle/package
// scripts). Only the current OS/architecture's exact leaf is admitted;
// neither an archive, a different platform's binary, nor plain Codex is ACP.
fn codex_standalone_leaf(os:&str,arch:&str)->Option<&'static str>{
    match (os,arch){
        ("windows","x86_64")=>Some("codex-acp-x64-windows.exe"),
        ("windows","aarch64")=>Some("codex-acp-arm64-windows.exe"),
        ("linux","x86_64")=>Some("codex-acp-x64-linux"),
        ("linux","aarch64")=>Some("codex-acp-arm64-linux"),
        ("macos","x86_64")=>Some("codex-acp-x64-darwin"),
        ("macos","aarch64")=>Some("codex-acp-arm64-darwin"),
        _=>None,
    }
}
/// Exact executable leaf already used by the pinned Antigravity installer.
/// No architecture or CLI-name guessing and no desktop GUI executable.
pub(crate) fn antigravity_standalone_leaf(os:&str,arch:&str)->Option<&'static str>{
    match (os,arch){
        ("windows","x86_64")=>Some("cli_windows_x64.exe"),
        ("windows","aarch64")=>Some("cli_windows_arm64.exe"),
        ("linux"|"macos","x86_64"|"aarch64")=>Some("antigravity"),
        _=>None,
    }
}
/// Conservative launcher identity for existing AGY-specific settings and
/// workspace restrictions, never evidence of a provider capability or trust.
/// Both Windows raw aliases are covered even in a manually created profile.
pub fn is_antigravity_launcher_path(path:&Path)->bool{
    path.file_stem().and_then(|n|n.to_str()).is_some_and(|n|
        n.eq_ignore_ascii_case("agy")||n.eq_ignore_ascii_case("antigravity"))
        ||path.file_name().and_then(|n|n.to_str()).is_some_and(|n|
            n.eq_ignore_ascii_case("cli_windows_x64.exe")||n.eq_ignore_ascii_case("cli_windows_arm64.exe"))
}
fn discovery_executable_names(kind:AgentKind)->Vec<String>{
    let mut names=vec![executable_name(kind.executable())];
    let leaf=match kind{
        AgentKind::Codex=>codex_standalone_leaf(env::consts::OS,env::consts::ARCH),
        AgentKind::Antigravity=>antigravity_standalone_leaf(env::consts::OS,env::consts::ARCH),
        _=>None,
    };
    if let Some(leaf)=leaf{names.push(leaf.to_owned());}
    names
}
fn clean_path(p:&Path)->bool{
    // Skip remote UNC/network locations during background discovery.
    #[cfg(windows)] {
        use std::path::Prefix;
        if !matches!(p.components().next(),Some(Component::Prefix(prefix))
            if matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))){return false}
    }
    p.is_absolute()&&p.to_str().is_some_and(|s|!s.is_empty()&&s.len()<=4096&&!s.chars().any(char::is_control))
        && !p.components().any(|c|matches!(c,Component::ParentDir))
}
fn open_regular(path:&Path)->Option<fs::File>{
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(unix)]{
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file=options.open(path).ok()?;
    if !file.metadata().ok()?.is_file(){return None}
    Some(file)
}
const MAX_RECEIPT_BYTES:u64=16*1024*1024;
fn receipt_digest(path:&Path)->Result<String>{
    let before=fs::symlink_metadata(path)?;
    ensure!(before.is_file()&&!before.file_type().is_symlink()&&before.len()<=MAX_RECEIPT_BYTES,"Invalid managed receipt");
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        ensure!(before.file_attributes()&0x400==0,"Reparse-point receipt refused");
    }
    let file=open_regular(path).context("Managed receipt unavailable")?;
    let mut sha=Sha256::new();
    let mut reader=file.take(MAX_RECEIPT_BYTES+1);
    let mut buf=[0u8;65536];let mut count=0u64;
    loop{let n=reader.read(&mut buf)?;if n==0{break}count+=n as u64;sha.update(&buf[..n]);}
    ensure!(count==before.len()&&count<=MAX_RECEIPT_BYTES,"Managed receipt size changed");
    Ok(format!("{:x}",sha.finalize()))
}
fn pin_at(root:&Path,kind:AgentKind,version:&str)->Result<ManagedAgentPin>{
    let root=root.canonicalize()?;
    // Validate version shape before constructing any user-derived path.
    let mut pin=ManagedAgentPin{root,kind,version:version.into(),receipt_sha256:"0".repeat(64)};
    pin.validate()?;
    pin.receipt_sha256=receipt_digest(&pin.receipt())?;
    Ok(pin)
}
fn normalized_managed_args(kind:AgentKind,args:&[String])->Result<Vec<String>>{
    let mut args=args.to_vec();
    if matches!(kind,AgentKind::Codex|AgentKind::Gemini){
        let first=args.first_mut().context("Managed Node entrypoint missing")?;
        let script=Path::new(first);
        ensure!(clean_path(script),"Invalid managed Node entrypoint");
        *first=script.canonicalize()?.into_os_string().into_string().map_err(|_|anyhow::anyhow!("Managed Node entrypoint must be UTF-8"))?;
    }
    Ok(args)
}
/// Called by ordinary profile review and launch revalidation, not just catalog
/// discovery. The active pointer cannot silently substitute another version.
pub(crate) fn verified_managed_receipt(profile:&AgentProfile,program:&Path)->Result<Option<(PathBuf,String)>>{
    let inferred=if profile.managed_pin.is_none(){
        if let Ok(root)=default_managed_root(){
            if let Ok(root)=root.canonicalize(){
                if let Ok(relative)=program.strip_prefix(&root){
                    let mut parts=relative.components();
                    let kind_id=parts.next().and_then(|p|p.as_os_str().to_str()).context("Invalid managed install path")?;
                    let kind=builtin_agent_catalog().into_iter().find(|entry|entry.id==kind_id).map(|entry|entry.kind).context("Unknown managed agent path")?;
                    ensure!(parts.next().is_some_and(|p|p.as_os_str()=="versions"),"Invalid managed install slot");
                    let version=parts.next().and_then(|v|v.as_os_str().to_str()).context("Managed install version missing")?;
                    Some(pin_at(&root,kind,version)?)
                }else{None}
            }else{None}
        }else{None}
    }else{None};
    let Some(pin)=profile.managed_pin.as_ref().or(inferred.as_ref()) else{return Ok(None)};
    pin.validate()?;
    ensure!(pin.root.canonicalize()?==pin.root,"Managed agent root changed; discover and review again");
    let receipt=pin.receipt();
    ensure!(receipt_digest(&receipt)?==pin.receipt_sha256,"Managed install receipt changed; rediscover the exact agent");
    let installed=crate::agent_installer::active_install(&pin.root,pin.kind)?.context("Managed active installation missing")?;
    ensure!(installed.version==pin.version && native_executable(&installed.program).as_deref()==Some(program)
        &&normalized_managed_args(pin.kind,&installed.args)?==normalized_managed_args(pin.kind,&profile.args)?,
        "Managed active launch contract changed; rediscover and review again");
    ensure!(receipt_digest(&receipt)?==pin.receipt_sha256,"Managed receipt changed during slot verification");
    Ok(Some((receipt,pin.receipt_sha256.clone())))
}
/// Structural native executable detection; not authenticity attestation.
fn native_executable(path:&Path)->Option<PathBuf>{
    if !clean_path(path){return None}
    let path=path.canonicalize().ok()?;
    if !clean_path(&path){return None}
    let mut file=open_regular(&path)?;let m=file.metadata().ok()?;
    if !m.is_file()||m.len()<4||m.len()>MAX_EXECUTABLE{return None}
    #[cfg(unix)]{
        use std::os::unix::fs::PermissionsExt;
        if m.permissions().mode()&0o111==0{return None}
    }
    let mut header=[0u8;4];
    file.read_exact(&mut header).ok()?;
    #[cfg(windows)]{
        if !path.extension().and_then(|x|x.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("exe"))||header[..2]!=*b"MZ"{return None}
    }
    #[cfg(target_os="linux")]{if header!=*b"\x7fELF"{return None}}
    #[cfg(target_os="macos")]{
        if !matches!(header,[0xfe,0xed,0xfa,0xce]|[0xce,0xfa,0xed,0xfe]|[0xfe,0xed,0xfa,0xcf]|[0xcf,0xfa,0xed,0xfe]|[0xca,0xfe,0xba,0xbe]|[0xbe,0xba,0xfe,0xca]|[0xca,0xfe,0xba,0xbf]){return None}
    }
    Some(path)
}
fn add_dir(out:&mut Vec<PathBuf>,seen:&mut HashSet<PathBuf>,p:PathBuf){
    if out.len()<MAX_PATH_DIRS&&clean_path(&p)&&seen.insert(p.clone()){out.push(p)}
}
// VS Code's Antigravity extension installs its ACP CLI under
// ~/.gemini/bin, even when that directory has not been added to PATH.
// Keep these exact home locations shared across supported platforms.
fn add_home_dirs(out:&mut Vec<PathBuf>,seen:&mut HashSet<PathBuf>,home:&Path){
    for leaf in [".gemini/bin",".local/bin",".opencode/bin",".agy/bin",".antigravity/bin",".npm-global/bin",".cargo/bin"]{
        add_dir(out,seen,home.join(leaf));
    }
}
// The per-user Google Gemini desktop installer stores successive versions at
// %LOCALAPPDATA%/Google/Gemini/app-X.Y.Z. This is a separate AGY candidate
// source, not a generic recursive executable search. In particular Gemini.exe
// (the GUI) is never treated as ACP. No version is executed during discovery.
const MAX_GEMINI_ROOT_ENTRIES:usize=512;
const MAX_GEMINI_VERSIONS:usize=32;
const AGY_APP_SUBDIRS:&[&str]=&["","bin","resources/bin","resources/app/bin",
    "resources/app","resources","resources/app.asar.unpacked/bin"];

fn plain_local_dir(path:&Path)->Option<PathBuf>{
    if !clean_path(path){return None}
    let meta=fs::symlink_metadata(path).ok()?;
    if !meta.is_dir()||meta.file_type().is_symlink(){return None}
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()&0x400!=0{return None}
    }
    let canonical=path.canonicalize().ok()?;
    clean_path(&canonical).then_some(canonical)
}
fn plain_child_dir(root:&Path,relative:&str)->Option<PathBuf>{
    let mut current=root.to_path_buf();
    for part in Path::new(relative).components(){
        let Component::Normal(name)=part else{return None};
        current=plain_local_dir(&current.join(name))?;
        if !current.starts_with(root){return None}
    }
    Some(current)
}
fn app_candidate_dirs(root:&Path)->Vec<PathBuf>{
    let Some(root)=plain_local_dir(root) else{return vec![]};
    AGY_APP_SUBDIRS.iter().filter_map(|relative| {
        if relative.is_empty(){Some(root.clone())}else{plain_child_dir(&root,relative)}
    }).collect()
}
fn gemini_version_dirs(root:&Path)->Vec<PathBuf>{
    let Some(root)=plain_local_dir(root) else{return vec![]};
    let Ok(items)=fs::read_dir(&root) else{return vec![]};
    let mut versions=Vec::new();
    // Fail closed if the directory cannot be completely enumerated within
    // the bound, rather than choosing an arbitrary old installation.
    for (index,item) in items.enumerate(){
        if index>=MAX_GEMINI_ROOT_ENTRIES{return vec![]}
        let Ok(item)=item else{return vec![]};
        let name=item.file_name();
        let Some(version)=name.to_str().and_then(|name|name.strip_prefix("app-"))
            .filter(|version|version.bytes().all(|b|b.is_ascii_digit()||b==b'.')).and_then(parse_version) else{continue};
        if let Some(path)=plain_child_dir(&root,name.to_str().unwrap()){versions.push((version,path));}
    }
    versions.sort_by(|a,b|b.0.cmp(&a.0).then_with(||a.1.cmp(&b.1)));
    versions.into_iter().take(MAX_GEMINI_VERSIONS).map(|(_,path)|path).collect()
}
fn app_agy_candidate(root:&Path)->Option<AgentCandidate>{
    let names=discovery_executable_names(AgentKind::Antigravity);
    for dir in app_candidate_dirs(root){
        for name in &names{
            let file=dir.join(name);
            let Some(program)=native_executable(&file) else{continue};
            // Do not follow an executable alias beyond this version directory
            // or turn a desktop GUI executable into an ACP candidate.
            if program.parent()!=Some(dir.as_path())||!provider_leaf(AgentKind::Antigravity,&program){continue}
            return Some(AgentCandidate::make(AgentKind::Antigravity,program,vec![],"local Google Gemini desktop ACP".into()))
        }
    }
    None
}
fn provider_leaf(kind:AgentKind,path:&Path)->bool{
    let Some(name)=path.file_name().and_then(|v|v.to_str()) else{return false};
    discovery_executable_names(kind).iter().any(|expected|{
        #[cfg(windows)] {name.eq_ignore_ascii_case(expected)}
        #[cfg(not(windows))] {name==expected}
    })
}
fn is_gemini_desktop_path(path:&Path)->bool{
    let mut previous_google=false;
    for component in path.components(){
        let name=component.as_os_str().to_str().unwrap_or("");
        if previous_google&&name.eq_ignore_ascii_case("Gemini"){return true}
        previous_google=name.eq_ignore_ascii_case("Google");
    }
    false
}
fn versioned_agy_candidate(root:&Path)->Option<AgentCandidate>{
    gemini_version_dirs(root).iter().find_map(|dir|app_agy_candidate(dir))
}
// npm's documented global prefix layout is <prefix>/node_modules and
// executables in <prefix> on Windows; <prefix>/lib/node_modules and
// executables in <prefix>/bin on Unix. Probe the explicit local prefix
// and bin once, without executing npm, expanding shell text, or reading
// ~/.npmrc (which may contain credentials). npm prefers lowercase config
// references in an npm-launched environment; Windows treats names as equal.
fn configured_npm_prefix(lower:Option<std::ffi::OsString>,upper:Option<std::ffi::OsString>)->Option<PathBuf>{
    [lower,upper].into_iter().flatten().map(PathBuf::from).find(|path|clean_path(path))
}
fn add_npm_prefix_dirs(out:&mut Vec<PathBuf>,seen:&mut HashSet<PathBuf>,prefix:&Path){
    if clean_path(prefix){
        add_dir(out,seen,prefix.to_path_buf());
        add_dir(out,seen,prefix.join("bin"));
    }
}
fn search_dirs(managed_root:&Path)->Vec<PathBuf>{
    let mut out=Vec::new();let mut seen=HashSet::new();
    if clean_path(managed_root){
        add_dir(&mut out,&mut seen,managed_root.join("bin"));
        for e in builtin_agent_catalog(){
            add_dir(&mut out,&mut seen,managed_root.join(e.id).join("bin"));
            add_dir(&mut out,&mut seen,managed_root.join(e.id));
        }
        add_dir(&mut out,&mut seen,managed_root.join("node").join("bin"));
        add_dir(&mut out,&mut seen,managed_root.join("node"));
    }
    if let Some(prefix)=configured_npm_prefix(env::var_os("npm_config_prefix"),env::var_os("NPM_CONFIG_PREFIX")){
        add_npm_prefix_dirs(&mut out,&mut seen,&prefix);
    }
    #[cfg(windows)]{
        if let Some(local)=env::var_os("LOCALAPPDATA").map(PathBuf::from){
            for leaf in ["agy/bin","Programs/nodejs","Programs/OpenCode","Programs/opencode","Microsoft/WinGet/Links"]{add_dir(&mut out,&mut seen,local.join(leaf));}
        }
        if let Some(roaming)=env::var_os("APPDATA").map(PathBuf::from){add_dir(&mut out,&mut seen,roaming.join("npm"));}
        for key in ["ProgramFiles","ProgramFiles(x86)"]{if let Some(p)=env::var_os(key).map(PathBuf::from){add_dir(&mut out,&mut seen,p.join("nodejs"));}}
        // An editor/GUI launcher may omit USERPROFILE. The standard Windows
        // home-directory lookup falls back to the actual user profile when
        // available. Never probe a relative/malformed/remote home or cwd.
        let home=env::var_os("USERPROFILE").map(PathBuf::from).filter(|p|clean_path(p))
            .or_else(||env::home_dir().filter(|p|clean_path(p)));
        if let Some(home)=home{add_home_dirs(&mut out,&mut seen,&home); }
    }
    #[cfg(not(windows))]{
        if let Some(home)=env::var_os("HOME").map(PathBuf::from){
            add_home_dirs(&mut out,&mut seen,&home);
        }
    }
    if let Some(path)=env::var_os("PATH"){for dir in env::split_paths(&path).take(MAX_PATH_DIRS){add_dir(&mut out,&mut seen,dir)}}
    #[cfg(not(windows))]{for p in ["/usr/local/bin","/usr/bin","/opt/homebrew/bin"]{add_dir(&mut out,&mut seen,PathBuf::from(p));}}
    out
}
fn bounded_json(path:&Path)->Option<Value>{
    let file=open_regular(path)?;let m=file.metadata().ok()?;if m.len()>MAX_MANIFEST{return None}
    let mut data=Vec::new();
    file.take(MAX_MANIFEST+1).read_to_end(&mut data).ok()?;
    if data.len() as u64>MAX_MANIFEST{return None}
    serde_json::from_slice(&data).ok()
}
fn npm_package_roots(dir:&Path)->Vec<PathBuf>{
    let mut roots=vec![dir.join("node_modules")];
    if let Some(parent)=dir.parent(){
        if dir.file_name().is_some_and(|n|n==".bin"){roots.push(parent.to_path_buf());}
        roots.push(parent.join("lib/node_modules"));roots.push(parent.join("node_modules"));
    }
    roots
}
fn package_candidate(kind:AgentKind,modules:&Path,node:&Path)->Option<AgentCandidate>{
    let expected=kind.catalog().npm_package?;
    let root=modules.join(expected).canonicalize().ok()?;
    let m=bounded_json(&root.join("package.json"))?;
    if m["name"].as_str()!=Some(expected){return None}
    let raw=m["bin"].as_str().or_else(||m["bin"][kind.executable()].as_str())?;
    let rel=Path::new(raw);
    // Npm metadata is untrusted data. Accept only a path inside this exact
    // package, not a shell expression, absolute entrypoint, or parent escape.
    if raw.len()>4096||raw.chars().any(char::is_control)||rel.is_absolute()||!rel.components().all(|c|matches!(c,Component::Normal(_)|Component::CurDir)){return None}
    let script=root.join(rel).canonicalize().ok()?;
    if !script.starts_with(&root)||!clean_path(&script)||!fs::metadata(&script).ok()?.is_file(){return None}
    let is_js=script.extension().and_then(|x|x.to_str()).is_some_and(|x|matches!(x,"js"|"cjs"|"mjs"));
    if !is_js{
        // Some npm programs expose an extensionless actual JS script.
        let mut head=Vec::new();open_regular(&script)?.take(256).read_to_end(&mut head).ok()?;
        let line=std::str::from_utf8(&head[..head.iter().position(|b|*b==b'\n').unwrap_or(head.len())]).ok()?;
        if !(line.starts_with("#!")&&line.split_ascii_whitespace().any(|w|w=="node"||w.ends_with("/node"))){return None}
    }
    let mut candidate=AgentCandidate::make(kind,node.to_owned(),vec![script.to_str()?.to_owned()],format!("installed npm package {expected}"));
    if kind==AgentKind::Codex{
        if let Some(min)=m["minimumCodexVersion"].as_str().filter(|s|parse_version(s).is_some()){
            candidate.min_codex_version=Some(min.to_owned());
            candidate.codex_path=env::var_os("CODEX_PATH").and_then(|p|native_executable(Path::new(&p)));
        }
    }
    Some(candidate)
}
fn discovered(entry:AgentCatalogEntry,candidate:AgentCandidate)->AgentDetection{
    AgentDetection{entry,status:AgentStatus::Found,candidate:Some(candidate),message:"Found locally; an exact reviewed ACP v1 handshake is required.".into(),managed_issue:None}
}
/// A failed managed installation may not be re-labelled as a local program.
/// Check both the selected path spelling and its existing canonical target;
/// package entrypoints and the optional Codex override are also launch inputs.
/// If the failed root itself cannot be resolved to a normal local directory,
/// no fallback candidate can be proven disjoint.
struct ExternalDiscoveryBoundary<'a>{declared:&'a Path,canonical:PathBuf}
impl<'a> ExternalDiscoveryBoundary<'a>{
    fn new(root:&'a Path)->Option<Self>{Some(Self{declared:root,canonical:plain_local_dir(root)?})}
    fn outside(&self,path:&Path)->bool{
        clean_path(path)&&!path.starts_with(self.declared)&&!path.starts_with(&self.canonical)
            &&path.canonicalize().ok().is_some_and(|actual|clean_path(&actual)&&!actual.starts_with(&self.canonical))
    }
    fn candidate(&self,candidate:&AgentCandidate)->bool{
        candidate.managed_pin.is_none()&&self.outside(&candidate.program)
            &&candidate.prefix.iter().all(|arg|self.outside(Path::new(arg)))
            &&candidate.codex_path.as_ref().is_none_or(|p|self.outside(p))
    }
}
fn discovered_independent(entry:AgentCatalogEntry,candidate:AgentCandidate,issue:Option<ManagedInstallIssue>)->AgentDetection{
    let mut detection=discovered(entry,candidate);
    if let Some(issue)=issue{
        detection.message=format!("{} Independent local program found; exact reviewed ACP handshake required.",issue.message());
        detection.managed_issue=Some(issue);
    }
    detection
}
/// Fixed provider names and bounded path probes only. No child is launched.
pub fn discover_agents(managed_root:&Path)->Vec<AgentDetection>{
    let dirs=search_dirs(managed_root);
    #[cfg(windows)]
    let desktop_root=env::var_os("LOCALAPPDATA").map(PathBuf::from).and_then(|local|{
        let root=plain_local_dir(&local)?;
        plain_child_dir(&root,"Google/Gemini")
    });
    #[cfg(not(windows))]
    let desktop_root:Option<PathBuf>=None;
    discover_at_with_desktop(managed_root,&dirs,desktop_root.as_deref())
}
#[cfg(test)]
fn discover_at(managed_root:&Path,dirs:&[PathBuf])->Vec<AgentDetection>{
    discover_at_with_desktop(managed_root,dirs,None)
}
fn discover_at_with_desktop(managed_root:&Path,dirs:&[PathBuf],desktop_root:Option<&Path>)->Vec<AgentDetection>{
    let node=dirs.iter().take(MAX_PATH_DIRS).find_map(|p|native_executable(&p.join(executable_name("node"))));
    builtin_agent_catalog().into_iter().map(|entry|{
        let kind=entry.kind;
        // The managed slot keeps its own integrity result. A valid managed
        // install still wins; a bad slot never supplies a fallback launcher.
        let issue=match crate::agent_installer::active_install(managed_root,kind){
            Ok(Some(installed))=>{
                if let Some(program)=native_executable(&installed.program){
                    let managed_source="verified managed install".to_owned();
                    match kind {
                        AgentKind::Codex|AgentKind::Gemini=>{
                            if let Some(root)=program.parent().and_then(Path::parent){
                                if let Some(mut candidate)=package_candidate(kind,&root.join("node_modules"),&program){
                                    candidate.source=managed_source.clone();
                                    // Installer has already proved the exact entrypoint +
                                    // ACP flag contract. Compare canonical script spelling
                                    // (Windows may return a verbatim path from canonicalize).
                                    let mut normalized=installed.args.clone();
                                    if let Some(first)=normalized.first_mut(){
                                        if let Ok(p)=Path::new(first).canonicalize(){
                                            if let Some(text)=p.to_str(){*first=text.to_owned();}
                                        }
                                    }
                                    if candidate.args==normalized{
                                        // Pin the local receipt and verify the complete slot again
                                        // against it before presenting a managed candidate.
                                        if let Ok(pin)=pin_at(managed_root,kind,&installed.version){
                                            candidate.managed_pin=Some(pin.clone());
                                            if candidate.profile().and_then(|p|verified_managed_receipt(&p,&candidate.program)).is_ok(){
                                                return discovered(entry,candidate)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        AgentKind::Antigravity|AgentKind::OpenCode=>{
                            let mut candidate=AgentCandidate::make(kind,program,vec![],managed_source);
                            if kind==AgentKind::Antigravity && installed.args==["acp".to_owned(),"--process-per-session".to_owned()]{
                                candidate.args=installed.args.clone();
                            }
                            if candidate.args==installed.args{
                                if let Ok(pin)=pin_at(managed_root,kind,&installed.version){
                                    candidate.managed_pin=Some(pin);
                                    if candidate.profile().and_then(|p|verified_managed_receipt(&p,&candidate.program)).is_ok(){
                                        return discovered(entry,candidate)
                                    }
                                }
                            }
                        }
                    }
                }
                Some(ManagedInstallIssue::UnsupportedLaunch)
            },
            Err(_)=>Some(ManagedInstallIssue::IntegrityFailure),
            Ok(None)=>None,
        };
        // Only on a failed managed slot. Ordinary successful/no-install
        // discovery order and existing managed launch review stay unchanged.
        let boundary=if let Some(issue)=issue{
            let Some(root)=ExternalDiscoveryBoundary::new(managed_root)else{return issue.unavailable(entry)};
            Some(root)
        }else{None};
        let outside=|p:&Path|boundary.as_ref().is_none_or(|b|b.outside(p));
        let external=|c:&AgentCandidate|boundary.as_ref().is_none_or(|b|b.candidate(c));
        if kind==AgentKind::Antigravity{
            let desktop=desktop_root.filter(|p|outside(p)).and_then(|root|{
                if boundary.is_some(){
                    gemini_version_dirs(root).iter().filter(|dir|outside(dir))
                        .find_map(|dir|app_agy_candidate(dir).filter(&external))
                }else{versioned_agy_candidate(root)}
            });
            if let Some(candidate)=desktop{return discovered_independent(entry,candidate,issue)}
        }
        // A Node runtime within the failed managed root cannot lend its
        // authority to an external npm package. Consider later local Node
        // candidates instead of stopping at the first managed runtime.
        let independent_node=if boundary.is_some(){
            dirs.iter().take(MAX_PATH_DIRS).filter(|dir|outside(dir))
                .filter_map(|dir|native_executable(&dir.join(executable_name("node"))))
                .find(|program|outside(program))
        }else{node.clone()};
        let mut seen_unsupported=false;
        let executable_names=discovery_executable_names(kind);
        for dir in dirs.iter().take(MAX_PATH_DIRS).filter(|dir|outside(dir)){
            for name in &executable_names{
                let direct=dir.join(name);
                if let Some(program)=native_executable(&direct){
                    // The displayed launch path is canonical. Do not accept
                    // an AGY-looking symlink whose resolved basename is a
                    // different provider/desktop GUI or other platform asset:
                    // that would also lose AGY-specific profile restrictions.
                    let matches_provider=match kind{
                        AgentKind::Antigravity=>provider_leaf(kind,&program),
                        AgentKind::Gemini=>!(is_gemini_desktop_path(&direct)||is_gemini_desktop_path(&program)),
                        _=>true,
                    };
                    if matches_provider{
                        let candidate=AgentCandidate::make(kind,program,vec![],"native local executable".into());
                        if external(&candidate){return discovered_independent(entry,candidate,issue)}
                    }
                }
                seen_unsupported|=fs::symlink_metadata(&direct).is_ok();
            }
            #[cfg(windows)]{seen_unsupported|=fs::symlink_metadata(dir.join(format!("{}.cmd",kind.executable()))).is_ok();}
            if let Some(node)=&independent_node{
                for modules in npm_package_roots(dir).into_iter().filter(|modules|outside(modules)){
                    if let Some(candidate)=package_candidate(kind,&modules,node).filter(&external){
                        return discovered_independent(entry,candidate,issue)
                    }
                }
            }else if let Some(pkg)=entry.npm_package{
                for modules in npm_package_roots(dir){seen_unsupported|=modules.join(pkg).join("package.json").is_file();}
            }
        }
        if let Some(issue)=issue{return issue.unavailable(entry)}
        let (status,message)=if seen_unsupported{(AgentStatus::Unsupported,"Local wrapper or executable is not supported; install a direct native binary or its official Node package.")}
        else if kind==AgentKind::Codex&&dirs.iter().take(MAX_PATH_DIRS).any(|d|native_executable(&d.join(executable_name("codex"))).is_some()){
            (AgentStatus::Missing,"Codex CLI found; a maintained codex-acp adapter is still required.")
        }else{(AgentStatus::Missing,"No local ACP agent found.")};
        AgentDetection{entry,status,candidate:None,message:message.into(),managed_issue:None}
    }).collect()
}

/// Resolve one explicitly selected file or directory to a local built-in ACP
/// candidate. This only reads bounded installation metadata; it never launches
/// the selected file, uses a shell shim, downloads, or falls back to an
/// unrelated PATH agent. The caller must independently review the returned
/// candidate and use probe_reviewed for an actual handshake.
pub fn discover_selected_agent(kind:AgentKind,selected:&Path,managed_root:&Path)->Result<AgentCandidate>{
    ensure!(clean_path(selected),"Select an absolute local executable or installation directory");
    let meta=fs::metadata(selected).context("Selected ACP location unavailable")?;
    let selection=selected.canonicalize()?;
    ensure!(clean_path(&selection),"Selected ACP location is not local");
    // Only inspect managed receipts for paths within the managed store.
    let selected_managed=managed_root.canonicalize().ok().is_some_and(|root|selection.starts_with(root));
    if selected_managed{
        let candidate=discover_at_with_desktop(managed_root,&[],None).into_iter()
            .find(|row|row.entry.kind==kind).and_then(|row|row.candidate)
            .filter(|candidate|candidate.managed_pin.is_some() &&
                (candidate.program==selection||(meta.is_dir()&&candidate.program.starts_with(&selection))));
        return candidate.context("Selected managed ACP installation is not the verified active slot")
    }
    if kind==AgentKind::Gemini&&(is_gemini_desktop_path(selected)||is_gemini_desktop_path(&selection)){
        anyhow::bail!("The Gemini desktop application is not a Gemini CLI ACP preset; select its AGY CLI instead")
    }
    if meta.is_file(){
        // A recognized npm wrapper is metadata only. Resolve its official
        // adjacent package manifest; a selected JS file must itself be the
        // manifest's exact entrypoint. No shell/JS is executed during discovery.
        if let Some(pkg)=kind.catalog().npm_package{
            let parent=selection.parent().context("Selected ACP file has no directory")?;
            let shim=selected.file_name().and_then(|name|name.to_str()).is_some_and(|name|
                name.eq_ignore_ascii_case(&format!("{}.cmd",kind.executable())));
            let js=selection.extension().and_then(|ext|ext.to_str()).is_some_and(|ext|matches!(ext,"js"|"mjs"|"cjs"));
            if shim||js{
                let local_dirs=[parent.to_owned(),parent.join("bin")];
                let node=local_dirs.iter().chain(search_dirs(managed_root).iter())
                    .find_map(|dir|native_executable(&dir.join(executable_name("node"))))
                    .context("No recognized local Node runtime for the selected official package")?;
                let mut roots=Vec::new();
                if shim{roots.extend(npm_package_roots(parent));}
                else{
                    for ancestor in parent.ancestors().take(8){
                        if ancestor.ends_with(pkg){
                            let mut root=ancestor;
                            for _ in pkg.split('/') {root=root.parent().context("Invalid package directory")?;}
                            roots.push(root.to_owned());
                        }
                    }
                }
                for root in roots{
                    if let Some(candidate)=package_candidate(kind,&root,&node){
                        let Some(entry)=candidate.prefix.first().map(Path::new) else{continue};
                        if (shim&&entry.starts_with(&root.join(pkg).canonicalize()?))
                            ||(js&&entry==selection){
                            return Ok(candidate)
                        }
                    }
                }
                anyhow::bail!("Selected wrapper or script does not identify the official ACP package entrypoint")
            }
        }
        // A GUI EXE or unknown executable is not an ACP preset.
        // The existing custom profile flow can still review explicit commands.
        ensure!(provider_leaf(kind,selected),"Selected file is not a recognized ACP executable for this provider");
        let program=native_executable(&selection).context("Selected executable is not a supported native binary")?;
        ensure!(provider_leaf(kind,&program),"Selected executable alias does not resolve to this ACP provider");
        return Ok(AgentCandidate::make(kind,program,vec![],"manually selected native ACP".into()))
    }
    ensure!(meta.is_dir(),"Selected ACP location is not a file or directory");
    let selection=plain_local_dir(&selection).context("Selected ACP directory unavailable")?;
    if kind==AgentKind::Antigravity{
        if let Some(candidate)=versioned_agy_candidate(&selection).or_else(||app_agy_candidate(&selection)){
            return Ok(candidate)
        }
    }
    let mut local_dirs=vec![selection.clone()];
    if let Some(bin)=plain_child_dir(&selection,"bin"){local_dirs.push(bin);}
    for dir in &local_dirs{
        for name in discovery_executable_names(kind){
            let Some(program)=native_executable(&dir.join(name)) else{continue};
            if program.starts_with(&selection)&&provider_leaf(kind,&program){
                return Ok(AgentCandidate::make(kind,program,vec![],"manually selected native ACP".into()))
            }
        }
    }
    // Official npm package metadata, not .cmd/.ps1 wrappers. The Node runtime
    // may come from an exact supported local search location, but the package
    // entrypoint MUST be inside the owner-selected installation directory.
    let node=local_dirs.iter().chain(search_dirs(managed_root).iter()).find_map(|dir|native_executable(&dir.join(executable_name("node"))));
    if let Some(node)=node{
        for dir in &local_dirs{
            let mut modules=vec![dir.clone()];
            modules.extend(npm_package_roots(dir));
            if let Some(pkg)=kind.catalog().npm_package{
                // Owner can select the actual scoped package directory, e.g.
                // .../node_modules/@google/gemini-cli, as well as its prefix.
                let mut ancestor=dir.as_path();
                for _ in pkg.split('/') {if let Some(parent)=ancestor.parent(){ancestor=parent;}}
                modules.push(ancestor.to_path_buf());
            }
            for root in modules{
                if let Some(candidate)=package_candidate(kind,&root,&node){
                    if candidate.prefix.first().is_some_and(|p|Path::new(p).starts_with(&selection)){
                        return Ok(candidate)
                    }
                }
            }
        }
    }
    if kind==AgentKind::Antigravity{
        anyhow::bail!("No AGY ACP executable in the selected installation directory; the Gemini desktop GUI alone is not an ACP CLI")
    }
    anyhow::bail!("No recognized ACP executable or official Node package in the selected installation directory")
}

/// Detect all recognized providers in one explicitly selected location so the
/// UI can offer the actual matches. An ambiguous folder remains a user choice.
pub fn discover_selected_agents(selected:&Path,managed_root:&Path)->Result<Vec<AgentCandidate>>{
    ensure!(clean_path(selected)&&fs::metadata(selected).is_ok(),"Selected ACP location unavailable");
    let candidates=builtin_agent_catalog().into_iter().filter_map(|entry|
        discover_selected_agent(entry.kind,selected,managed_root).ok()).collect::<Vec<_>>();
    ensure!(!candidates.is_empty(),"No recognized ACP provider in the selected location");
    Ok(candidates)
}

fn parse_version(s:&str)->Option<[u64;3]>{
    // Parse only numeric semver core; the user never sees the raw child output.
    // Reject prerelease strings for a minimum compatibility check.
    let s=s.trim().strip_prefix('v').unwrap_or(s.trim());
    if s.chars().filter(|c|*c=='.').count()!=2||!s.bytes().all(|b|b.is_ascii_digit()||b==b'.'){return None}
    let mut parts=s.split('.');
    Some([parts.next()?.parse().ok()?,parts.next()?.parse().ok()?,parts.next()?.parse().ok()?])
}
fn version_from_output(s:&str)->Option<String>{
    s.split_ascii_whitespace().take(128).find_map(|word|{
        let word=word.trim_matches(|c:char|matches!(c,'('|')'|','|';'|'"'));
        parse_version(word).map(|v|format!("{}.{}.{}",v[0],v[1],v[2]))
    })
}
fn bounded_read(mut pipe:impl Read)->Vec<u8>{
    let mut data=Vec::new();
    let _=(&mut pipe).take(MAX_PROBE_BYTES as u64+1).read_to_end(&mut data);
    if data.len()>MAX_PROBE_BYTES{data.truncate(MAX_PROBE_BYTES)}
    data
}
fn local_command(review:&AgentLaunchReview,program:&Path,args:&[String])->Result<String>{
    review.reverify()?;
    ensure!(program==review.program()||review.auxiliary_hashes().iter().any(|(p,_)|p==program),"Version probe program was not reviewed");
    let workspace=tempfile::Builder::new().prefix("lit-acp-probe-").tempdir()?;
    let mut cmd=Command::new(program);
    cmd.args(args).current_dir(workspace.path()).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for key in ["PATH","SystemRoot","WINDIR","COMSPEC","LANG","LC_ALL"]{if let Some(value)=env::var_os(key){cmd.env(key,value);}}
    for key in ["HOME","USERPROFILE","TMP","TEMP","TMPDIR","XDG_CONFIG_HOME","XDG_CACHE_HOME"]{cmd.env(key,workspace.path());}
    // Version probing intentionally does not send any credential reference.
    #[cfg(windows)]{
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        cmd.env("APPDATA",workspace.path()).env("LOCALAPPDATA",workspace.path());
    }
    #[cfg(unix)]{
        use std::os::unix::process::CommandExt;cmd.process_group(0);
    }
    review.network_route().apply_to_command(&mut cmd)?;
    review.reverify()?;
    let mut child=cmd.spawn().context("Could not spawn reviewed version probe")?;
    let stdout=child.stdout.take().context("Probe stdout missing")?;
    let stderr=child.stderr.take().context("Probe stderr missing")?;
    let (tx,rx)=std::sync::mpsc::channel();
    let tx2=tx.clone();
    thread::spawn(move||{let _=tx.send(bounded_read(stdout));});
    thread::spawn(move||{let _=tx2.send(bounded_read(stderr));});
    let deadline=Instant::now()+VERSION_DEADLINE;
    let status=loop{
        match child.try_wait(){
            Ok(Some(status))=>break status,
            Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(25)),
            _=>{
                // No pipe read or worker join may indefinitely hold a GUI probe.
                #[cfg(unix)] {unsafe{libc::kill(-(child.id() as i32),libc::SIGKILL);}}
                let _=child.kill();let _=child.wait();
                anyhow::bail!("Version probe timed out or could not be observed")
            }
        }
    };
    ensure!(status.success(),"Version probe exited unsuccessfully");
    let mut data=Vec::new();
    for _ in 0..2{
        if let Some(remaining)=deadline.checked_duration_since(Instant::now()){
            let bytes=rx.recv_timeout(remaining).map_err(|_|anyhow::anyhow!("Version probe output unavailable"))?;
            let remaining=MAX_PROBE_BYTES.saturating_sub(data.len());
            data.extend(bytes.into_iter().take(remaining));data.push(b'\n');
        }else{anyhow::bail!("Version probe exceeded deadline")}
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}
/// Probe only the exact reviewed binary, with a disposable HOME and no credentials.
pub(crate) fn check_agy_runtime_options(review:&AgentLaunchReview)->Result<()> {
    let isolated=review.profile().agy_host_customizations_disabled();
    if isolated||!review.profile().agy.is_default(){
        let help=local_command(review,review.program(),&["acp".into(),"--help".into()])?;
        review.profile().agy.check_help_with_isolation(&help,isolated)?;
    }
    Ok(())
}
fn initialize_reviewed(review:&AgentLaunchReview)->Result<(u32,Vec<AcpAuthMethod>,crate::transport_probe::TransportProbeWitness)>{
    let mut client=AcpClient::spawn_reviewed(review,true)?;
    let result=client.initialize()?;
    ensure!(result["protocolVersion"].as_u64()==Some(1),"ACP v1 handshake required");
    let methods=client.auth_methods().to_vec();
    review.reverify()?;
    let witness=crate::transport_probe::TransportProbeWitness::observed(review,client.agent_capabilities())?;
    let _=crate::transport_probe::remember(review,&witness);
    // Drop shuts down the reviewed direct child. No session/authentication or
    // document request is ever made during testing.
    drop(client);
    Ok((1,methods,witness))
}

/// Explicitly approved exact version/ACP check. Failures stay visible as
/// failures; neither filename, --version, nor installed metadata can set Ready.
pub fn probe_reviewed(review:&AgentCandidateReview,confirmed:bool)->Result<AgentProbe>{
    ensure!(confirmed,"Explicit trust in the reviewed ACP candidate is required");
    review.launch.reverify()?;
    let mut candidate=review.candidate.clone();
    let mut probe=AgentProbe{candidate:candidate.clone(),status:AgentStatus::Failed,version:None,protocol_version:None,auth_methods:vec![],transport_witness:None,message:"ACP initialization failed or timed out.".into()};
    probe.version=local_command(&review.launch,review.launch.program(),&candidate.version_args).ok().and_then(|s|version_from_output(&s));
    if let Some(path)=&candidate.codex_path{
        let min=candidate.min_codex_version.as_deref().and_then(parse_version).context("Codex adapter minimum version not known")?;
        let version=local_command(&review.launch,path,&["--version".to_owned()]).ok().and_then(|s|version_from_output(&s)).and_then(|s|parse_version(&s));
        if !version.is_some_and(|v|v>=min){
            probe.status=AgentStatus::Unsupported;probe.message="Reviewed CODEX_PATH is incompatible or its version could not be verified. Omit the override to use the adapter's bundled runtime.".into();return Ok(probe)
        }
        candidate.verified_override=true;
    }
    let mut result=initialize_reviewed(&review.launch);
    if result.is_err(){
        if let Some(fallback)=&review.fallback{
            // Only the exact old flag pre-reviewed alongside the current
            // Gemini flag may be attempted; never infer commands from output.
            fallback.reverify()?;
            result=initialize_reviewed(fallback);
            if result.is_ok(){candidate.args=fallback.profile().args.clone();}
        }
    }
    if let Ok((protocol_version,auth_methods,witness))=result{
        probe.candidate=candidate;
        probe.protocol_version=Some(protocol_version);
        probe.auth_methods=auth_methods;probe.transport_witness=Some(witness);
        probe.status=AgentStatus::Ready;
        probe.message=if probe.version.is_some(){"ACP v1 initialized successfully. Provider login/model access not tested."}else{"ACP v1 initialized successfully. Version unavailable; provider login/model access not tested."}.into();
    }
    Ok(probe)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn builtins_are_acp_specific(){
        let entries=builtin_agent_catalog();
        assert_eq!(entries.iter().map(|e|e.id).collect::<Vec<_>>(),["codex","antigravity","gemini","opencode"]);
        assert_eq!(AgentKind::Codex.executable(),"codex-acp");
        assert_eq!(AgentKind::Antigravity.acp_args(),["acp"]);
        assert_eq!(AgentKind::Gemini.acp_args(),["--acp"]);
        assert_eq!(AgentKind::OpenCode.acp_args(),["acp"]);
    }
    #[test]
    fn codex_archive_leaf_is_exact_and_platform_specific(){
        for (os,arch,expected) in [
            ("windows","x86_64",Some("codex-acp-x64-windows.exe")),
            ("windows","aarch64",Some("codex-acp-arm64-windows.exe")),
            ("linux","x86_64",Some("codex-acp-x64-linux")),
            ("linux","aarch64",Some("codex-acp-arm64-linux")),
            ("macos","x86_64",Some("codex-acp-x64-darwin")),
            ("macos","aarch64",Some("codex-acp-arm64-darwin")),
            ("windows","x86",None),("linux","riscv64",None),("freebsd","x86_64",None),
        ]{assert_eq!(codex_standalone_leaf(os,arch),expected);}
        assert_eq!(discovery_executable_names(AgentKind::Gemini),[executable_name("gemini")]);
        assert_eq!(discovery_executable_names(AgentKind::OpenCode),[executable_name("opencode")]);
        if let Some(expected)=codex_standalone_leaf(env::consts::OS,env::consts::ARCH){
            assert_eq!(discovery_executable_names(AgentKind::Codex),[executable_name("codex-acp"),expected.to_owned()]);
        }
    }
    #[test]
    fn antigravity_archive_leaf_matches_supported_install_platforms(){
        for (os,arch,expected) in [
            ("windows","x86_64",Some("cli_windows_x64.exe")),
            ("windows","aarch64",Some("cli_windows_arm64.exe")),
            ("linux","x86_64",Some("antigravity")),("linux","aarch64",Some("antigravity")),
            ("macos","x86_64",Some("antigravity")),("macos","aarch64",Some("antigravity")),
            ("windows","x86",None),("linux","riscv64",None),("freebsd","x86_64",None),
        ]{assert_eq!(antigravity_standalone_leaf(os,arch),expected);}
        let mut expected=vec![executable_name("agy")];
        if let Some(leaf)=antigravity_standalone_leaf(env::consts::OS,env::consts::ARCH){expected.push(leaf.to_owned());}
        assert_eq!(discovery_executable_names(AgentKind::Antigravity),expected);
        for name in ["agy","AGY.exe","antigravity","Antigravity.exe","cli_windows_x64.exe","CLI_WINDOWS_ARM64.EXE"]{
            assert!(is_antigravity_launcher_path(Path::new(name)), "{name}");
        }
        for name in ["Gemini.exe","cli_windows_other.exe","cli_windows_x64.bat","antigravity-desktop.exe","my-agy.exe"]{
            assert!(!is_antigravity_launcher_path(Path::new(name)), "{name}");
        }
    }
    #[test]
    fn native_antigravity_release_leaf_discovered_without_managed_pin()->Result<()>{
        let Some(leaf)=antigravity_standalone_leaf(env::consts::OS,env::consts::ARCH) else{return Ok(())};
        let td=tempfile::tempdir()?;
        let managed=td.path().join("managed");
        let bin=td.path().join(".gemini/bin");
        fs::create_dir_all(&bin)?;
        let direct=bin.join(leaf);structural_fixture(&direct)?;
        let rows=discover_at(&managed,&[bin.clone()]);
        let hit=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
        assert_eq!(hit.status,AgentStatus::Found);
        let c=hit.candidate.as_ref().unwrap();
        assert_eq!(c.program,direct.canonicalize()?);assert_eq!(c.args,["acp"]);
        assert!(c.managed_pin.is_none()&&c.profile()?.is_agy());
        for path in [&bin,&direct]{
            assert_eq!(discover_selected_agent(AgentKind::Antigravity,path,&managed)?.program,c.program);
        }
        let app=td.path().join("Google/Gemini/app-1.29.3");
        let nested=app.join("resources/bin");fs::create_dir_all(&nested)?;
        let local=nested.join(leaf);structural_fixture(&local)?;
        structural_fixture(&app.join(executable_name("Gemini")))?;
        let app_root=app.parent().unwrap();
        let rows=discover_at_with_desktop(&managed,&[],Some(app_root));
        assert_eq!(rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap().candidate.as_ref().unwrap().program,local.canonicalize()?);
        for p in [app_root,app.as_path(),local.as_path()]{
            assert_eq!(discover_selected_agent(AgentKind::Antigravity,p,&managed)?.program,local.canonicalize()?);
        }
        assert!(discover_selected_agents(&app.join(executable_name("Gemini")),&managed).is_err());
        Ok(())
    }
    #[cfg(any(unix,windows))]
    #[test]
    fn antigravity_direct_discovery_rejects_misleading_canonical_aliases()->Result<()>{
        fn link(from:&Path,to:&Path)->Result<bool>{
            #[cfg(unix)]{std::os::unix::fs::symlink(from,to)?;Ok(true)}
            #[cfg(windows)]{
                match std::os::windows::fs::symlink_file(from,to){
                    Ok(())=>Ok(true),
                    // Windows requires Developer Mode or symlink privilege.
                    // The Unix fixture always exercises the actual rejection.
                    Err(e) if e.kind()==std::io::ErrorKind::PermissionDenied||e.raw_os_error()==Some(1314)=>Ok(false),
                    Err(e)=>Err(e.into()),
                }
            }
        }
        let Some(leaf)=antigravity_standalone_leaf(env::consts::OS,env::consts::ARCH) else{return Ok(())};
        let td=tempfile::tempdir()?;let managed=td.path().join("managed");
        let bin=td.path().join("bin");let actual=td.path().join("actual");
        fs::create_dir_all(&bin)?;fs::create_dir_all(&actual)?;
        let gui=actual.join(executable_name("Gemini"));structural_fixture(&gui)?;
        let unknown=actual.join(executable_name("unrelated"));structural_fixture(&unknown)?;
        let wrong_name=if cfg!(windows)&&leaf=="cli_windows_x64.exe"{"cli_windows_arm64.exe"}else{"cli_windows_x64.exe"};
        let wrong=actual.join(wrong_name);structural_fixture(&wrong)?;
        let alias=bin.join(executable_name("agy"));
        if !link(&gui,&alias)?{return Ok(())}
        let raw_alias=bin.join(leaf);assert!(link(&wrong,&raw_alias)?);
        for source in [&gui,&unknown]{
            fs::remove_file(&alias)?;assert!(link(source,&alias)?);
            let rows=discover_at(&managed,std::slice::from_ref(&bin));
            let row=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
            assert_eq!(row.status,AgentStatus::Unsupported);assert!(row.candidate.is_none());
        }
        // A canonical alias of the right platform and provider remains
        // admissible for metadata discovery, followed by exact actual review.
        fs::remove_file(&alias)?;
        let valid=actual.join(leaf);structural_fixture(&valid)?;
        assert!(link(&valid,&alias)?);
        let rows=discover_at(&managed,std::slice::from_ref(&bin));
        let row=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
        assert_eq!(row.status,AgentStatus::Found);
        let candidate=row.candidate.as_ref().unwrap();
        assert_eq!(candidate.program,valid.canonicalize()?);assert!(candidate.profile()?.is_agy());
        Ok(())
    }
    #[test]
    fn configured_npm_prefix_is_single_absolute_path_without_shell_expansion()->Result<()>{
        let td=tempfile::tempdir()?;
        let lower=td.path().join("npm user prefix with spaces");
        let upper=td.path().join("old prefix");
        assert_eq!(configured_npm_prefix(Some(lower.clone().into_os_string()),Some(upper.clone().into_os_string())),Some(lower.clone()));
        assert_eq!(configured_npm_prefix(Some("relative/bin".into()),Some(upper.clone().into_os_string())),Some(upper));
        assert!(configured_npm_prefix(Some(".".into()),Some("$HOME/bin".into())).is_none());
        assert!(configured_npm_prefix(Some("".into()),Some("quoted path".into())).is_none());
        let bad=lower.join("..").join("elsewhere");
        let mut dirs=Vec::new();let mut seen=HashSet::new();
        add_npm_prefix_dirs(&mut dirs,&mut seen,&bad);
        add_npm_prefix_dirs(&mut dirs,&mut seen,Path::new("relative"));
        assert!(dirs.is_empty());
        add_npm_prefix_dirs(&mut dirs,&mut seen,&lower);
        add_npm_prefix_dirs(&mut dirs,&mut seen,&lower);
        assert_eq!(dirs,[lower.clone(),lower.join("bin")]);
        // The existing scanner derives both official global module layouts,
        // independent of actual OS, from these two exact directory probes.
        assert!(dirs.iter().flat_map(|d|npm_package_roots(d)).any(|p|p==lower.join("node_modules")));
        assert!(dirs.iter().flat_map(|d|npm_package_roots(d)).any(|p|p==lower.join("lib/node_modules")));
        Ok(())
    }
    #[test]
    fn wrong_platform_or_arch_archive_is_not_auto_selected()->Result<()>{
        let td=tempfile::tempdir()?;
        let expected=codex_standalone_leaf(env::consts::OS,env::consts::ARCH);
        for (os,arch) in [("windows","x86_64"),("windows","aarch64"),("linux","x86_64"),("linux","aarch64"),("macos","x86_64"),("macos","aarch64")]{
            let leaf=codex_standalone_leaf(os,arch).unwrap();
            if Some(leaf)==expected{continue;}
            let file=td.path().join(leaf);
            #[cfg(windows)] fs::write(&file,b"MZ\0\0 structural fixture")?;
            #[cfg(target_os="linux")] fs::write(&file,b"\x7fELF structural fixture")?;
            #[cfg(target_os="macos")] fs::write(&file,b"\xfe\xed\xfa\xcf structural fixture")?;
            #[cfg(not(any(windows,target_os="linux",target_os="macos")))] fs::write(&file,b"structural fixture")?;
            #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(&file,fs::Permissions::from_mode(0o755))?;}
        }
        let result=discover_at(&td.path().join("managed"),&[td.path().to_owned()]);
        let codex=result.iter().find(|d|d.entry.kind==AgentKind::Codex).unwrap();
        assert_eq!(codex.status,AgentStatus::Missing);
        assert!(codex.candidate.is_none());
        Ok(())
    }
    #[test]
    fn explicit_version_only(){
        assert_eq!(version_from_output("codex-cli 1.2.3\n"),Some("1.2.3".into()));
        assert_eq!(version_from_output("codex-cli 1.2.3-alpha.1"),None);
        assert!(parse_version("0.19.2")<parse_version("0.20.0"));
    }
    #[test]
    fn missing_and_script_not_executed()->Result<()>{
        let td=tempfile::tempdir()?;
        let p=td.path().join(executable_name("codex-acp"));
        fs::write(&p,"#!/bin/sh\ntouch BAD\n")?;
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(&p,fs::Permissions::from_mode(0o755))?;}
        assert!(native_executable(&p).is_none());
        let rows=discover_at(&td.path().join("managed"),&[td.path().to_owned()]);
        assert_eq!(rows[0].status,AgentStatus::Unsupported);
        assert_eq!(rows[1].status,AgentStatus::Missing);
        assert!(!td.path().join("BAD").exists());Ok(())
    }
    #[test]
    fn vscode_antigravity_discovery_uses_gemini_bin_without_path()->Result<()>{
        const CHILD_HOME:&str="LITSHOP_TEST_AGY_HOME";
        if let Some(home)=env::var_os(CHILD_HOME).map(PathBuf::from){
            let bin=home.join(".gemini").join("bin");
            let executable=bin.join(executable_name("agy"));
            let managed=home.join("managed");
            let dirs=search_dirs(&managed);
            assert!(dirs.contains(&bin));
            assert_eq!(dirs.iter().filter(|d|*d==&bin).count(),1);
            let rows=discover_agents(&managed);
            let agy=rows.iter().find(|d|d.entry.kind==AgentKind::Antigravity).unwrap();
            assert_eq!(agy.status,AgentStatus::Found);
            let candidate=agy.candidate.as_ref().unwrap();
            assert_eq!(candidate.program,executable.canonicalize()?);
            assert_eq!(candidate.args,["acp"]);
            return Ok(())
        }
        let td=tempfile::tempdir()?;
        let home=td.path().join("user profile");
        let bin=home.join(".gemini").join("bin");
        fs::create_dir_all(&bin)?;
        let executable=bin.join(executable_name("agy"));
        #[cfg(windows)]
        fs::write(&executable,b"MZ\0\0 synthetic metadata-only fixture")?;
        #[cfg(target_os="linux")]
        fs::write(&executable,b"\x7fELF synthetic metadata-only fixture")?;
        #[cfg(target_os="macos")]
        fs::write(&executable,b"\xfe\xed\xfa\xcf synthetic metadata-only fixture")?;
        #[cfg(not(any(windows,target_os="linux",target_os="macos")))]
        fs::write(&executable,b"synthetic metadata-only fixture")?;
        #[cfg(unix)]{
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable,fs::Permissions::from_mode(0o755))?;
        }
        // Run the real discovery entrypoint in a separate process without
        // PATH or another installed provider masking the home-directory case.
        // No test changes the parent's process-wide environment.
        let child=Command::new(env::current_exe()?)
            .args(["--exact","agent_catalog::tests::vscode_antigravity_discovery_uses_gemini_bin_without_path","--nocapture"])
            .env(CHILD_HOME,&home)
            .env("HOME",&home)
            .env("USERPROFILE",&home)
            .env("LOCALAPPDATA",home.join("local-appdata"))
            .env("APPDATA",home.join("appdata"))
            .env("ProgramFiles",home.join("program-files"))
            .env("ProgramFiles(x86)",home.join("program-files-x86"))
            .env("PATH","")
            .output()?;
        ensure!(child.status.success()&&String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "isolated AGY discovery failed: {} {}",String::from_utf8_lossy(&child.stdout),String::from_utf8_lossy(&child.stderr));
        Ok(())
    }
    fn structural_fixture(path:&Path)->Result<()>{
        #[cfg(windows)] fs::write(path,b"MZ\0\0 metadata-only fixture")?;
        #[cfg(target_os="linux")] fs::write(path,b"\x7fELF metadata-only fixture")?;
        #[cfg(target_os="macos")] fs::write(path,b"\xfe\xed\xfa\xcf metadata-only fixture")?;
        #[cfg(unix)]{
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path,fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }
    fn broken_managed_pointer(root:&Path,kind:AgentKind)->Result<()> {
        let path=root.join(kind.id());fs::create_dir_all(&path)?;
        fs::write(path.join("active.json"),b"invalid fixture active pointer")?;
        assert!(crate::agent_installer::active_install(root,kind).is_err());Ok(())
    }
    #[test]
    fn bad_managed_pointer_preserves_failure_and_finds_only_independent_native_candidate()->Result<()>{
        let td=tempfile::tempdir()?;let base=td.path().canonicalize()?;let managed=base.join("managed");let owned=managed.join("bin");let local=base.join("local");
        fs::create_dir_all(&owned)?;fs::create_dir(&local)?;
        broken_managed_pointer(&managed,AgentKind::Antigravity)?;
        let native_name=executable_name("agy");let managed_program=owned.join(&native_name);let local_program=local.join(&native_name);
        structural_fixture(&managed_program)?;structural_fixture(&local_program)?;
        let rows=discover_at(&managed,&[owned.clone(),local.clone()]);
        let agy=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
        assert_eq!(agy.status,AgentStatus::Found);assert_eq!(agy.managed_issue,Some(ManagedInstallIssue::IntegrityFailure));
        let candidate=agy.candidate.as_ref().unwrap();assert_eq!(candidate.program,local_program.canonicalize()?);
        assert!(candidate.managed_pin.is_none());assert!(candidate.profile()?.is_agy());assert_eq!(candidate.args,["acp"]);
        let rows=discover_at(&managed,std::slice::from_ref(&owned));let agy=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
        assert_eq!(agy.status,AgentStatus::Failed);assert_eq!(agy.managed_issue,Some(ManagedInstallIssue::IntegrityFailure));assert!(agy.candidate.is_none());
        // Managed-appearing and external-looking aliases cannot evade the
        // canonical boundary; no launch or handshake is performed by scan.
        #[cfg(unix)]{
            use std::os::unix::fs::symlink;
            fs::remove_file(&local_program)?;symlink(&managed_program,&local_program)?;
            let rows=discover_at(&managed,std::slice::from_ref(&local));let agy=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
            assert_eq!(agy.status,AgentStatus::Failed);assert!(agy.candidate.is_none());
            let unrelated=local.join("Gemini");structural_fixture(&unrelated)?;fs::remove_file(&local_program)?;symlink(&unrelated,&local_program)?;
            let rows=discover_at(&managed,std::slice::from_ref(&local));assert!(rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap().candidate.is_none());
        }
        Ok(())
    }
    #[test]
    fn bad_managed_pointer_does_not_relabel_managed_node_or_package_entrypoint()->Result<()>{
        let td=tempfile::tempdir()?;let base=td.path().canonicalize()?;let managed=base.join("managed");let owned=managed.join("bin");let local=base.join("local");
        fs::create_dir_all(&owned)?;fs::create_dir(&local)?;broken_managed_pointer(&managed,AgentKind::Codex)?;
        let managed_node=owned.join(executable_name("node"));let local_node=local.join(executable_name("node"));structural_fixture(&managed_node)?;structural_fixture(&local_node)?;
        let package=local.join("node_modules/@agentclientprotocol/codex-acp");fs::create_dir_all(&package)?;
        fs::write(package.join("package.json"),br#"{"name":"@agentclientprotocol/codex-acp","bin":{"codex-acp":"entry.js"}}"#)?;
        let entry=package.join("entry.js");fs::write(&entry,b"// metadata fixture only")?;
        let rows=discover_at(&managed,&[owned.clone(),local.clone()]);let codex=rows.iter().find(|r|r.entry.kind==AgentKind::Codex).unwrap();
        assert_eq!(codex.managed_issue,Some(ManagedInstallIssue::IntegrityFailure));assert_eq!(codex.status,AgentStatus::Found);
        let candidate=codex.candidate.as_ref().unwrap();assert_eq!(candidate.program,local_node.canonicalize()?);
        assert_eq!(candidate.prefix,[entry.canonicalize()?.to_str().unwrap()]);assert!(candidate.managed_pin.is_none());
        fs::remove_file(&local_node)?;
        let rows=discover_at(&managed,&[owned.clone(),local.clone()]);let codex=rows.iter().find(|r|r.entry.kind==AgentKind::Codex).unwrap();assert_eq!(codex.status,AgentStatus::Failed);assert!(codex.candidate.is_none());
        #[cfg(unix)]{
            use std::os::unix::fs::symlink;
            symlink(&managed_node,&local_node)?;
            let rows=discover_at(&managed,std::slice::from_ref(&local));assert!(rows.iter().find(|r|r.entry.kind==AgentKind::Codex).unwrap().candidate.is_none());
            fs::remove_file(&local_node)?;structural_fixture(&local_node)?;
            // External npm prefix with its actual package directory inside
            // the damaged managed root cannot reclassify that script.
            let managed_package=managed.join("package");fs::rename(&package,&managed_package)?;symlink(&managed_package,&package)?;
            let rows=discover_at(&managed,std::slice::from_ref(&local));assert!(rows.iter().find(|r|r.entry.kind==AgentKind::Codex).unwrap().candidate.is_none());
        }
        Ok(())
    }
    #[cfg(all(any(target_os="linux",target_os="macos",windows),any(target_arch="x86_64",target_arch="aarch64")))]
    #[test]
    fn valid_managed_receipt_wins_then_corrupt_slot_exposes_separately_reviewable_local_candidate()->Result<()>{
        let td=tempfile::tempdir()?;let base=td.path().canonicalize()?;let root=base.join("managed");let slot=root.join("opencode/versions/fixture-1");let local=base.join("local");
        fs::create_dir_all(&slot)?;fs::create_dir(&local)?;let name=executable_name("opencode");
        let program=slot.join(&name);let external=local.join(&name);structural_fixture(&program)?;structural_fixture(&external)?;
        let dependency=slot.join("dependency.bin");fs::write(&dependency,b"exact managed fixture")?;
        let receipt=serde_json::json!({"schema":2,"kind":"opencode","version":"fixture-1","pin_sha256":"a".repeat(64),"program":name.clone(),"entry":null,"args":["acp"],"files":{
            (name.clone()):format!("{:x}",Sha256::digest(fs::read(&program)?)),"dependency.bin":format!("{:x}",Sha256::digest(fs::read(&dependency)?))}});
        fs::write(slot.join("receipt.json"),serde_json::to_vec(&receipt)?)?;fs::write(root.join("opencode/active.json"),br#"{"schema":1,"version":"fixture-1"}"#)?;
        let rows=discover_at(&root,std::slice::from_ref(&local));let opencode=rows.iter().find(|r|r.entry.kind==AgentKind::OpenCode).unwrap();
        assert_eq!(opencode.status,AgentStatus::Found);assert!(opencode.managed_issue.is_none());let managed=opencode.candidate.as_ref().unwrap().clone();
        assert!(managed.managed_pin.is_some());assert_eq!(managed.program,program.canonicalize()?);
        fs::write(&dependency,b"changed managed fixture")?;
        let rows=discover_at(&root,std::slice::from_ref(&local));let opencode=rows.iter().find(|r|r.entry.kind==AgentKind::OpenCode).unwrap();
        assert_eq!(opencode.status,AgentStatus::Found);assert_eq!(opencode.managed_issue,Some(ManagedInstallIssue::IntegrityFailure));
        let candidate=opencode.candidate.as_ref().unwrap();assert!(candidate.managed_pin.is_none());assert_eq!(candidate.program,external.canonicalize()?);
        // Old managed profile review still fails; detection never changes or
        // recommends launching the old program under the local identity.
        assert!(managed.review().is_err());Ok(())
    }
    #[cfg(all(windows,any(target_arch="x86_64",target_arch="aarch64")))]
    #[test]
    fn windows_versioned_gemini_external_acp_found_after_corrupt_managed_pointer()->Result<()>{
        let td=tempfile::tempdir()?;let base=td.path().canonicalize()?;let managed=base.join("managed");broken_managed_pointer(&managed,AgentKind::Antigravity)?;
        let windows_local=base.join("Local AppData/Google/Gemini");let version=windows_local.join("app-1.29.3/resources/bin");
        fs::create_dir_all(&version)?;let leaf=antigravity_standalone_leaf(env::consts::OS,env::consts::ARCH).context("Unsupported Windows test arch")?;
        let actual=version.join(leaf);structural_fixture(&actual)?;let newer=windows_local.join("app-2.0.0");fs::create_dir_all(&newer)?;structural_fixture(&newer.join("Gemini.exe"))?;
        let rows=discover_at_with_desktop(&managed,&[],Some(&windows_local));let agy=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
        assert_eq!(agy.status,AgentStatus::Found);assert_eq!(agy.managed_issue,Some(ManagedInstallIssue::IntegrityFailure));
        let candidate=agy.candidate.as_ref().unwrap();assert_eq!(candidate.program,actual.canonicalize()?);assert_eq!(candidate.args,["acp"]);assert!(candidate.managed_pin.is_none());assert!(candidate.profile()?.is_agy());
        // Other-architecture alias remains ineligible on the actual target.
        fs::remove_file(&actual)?;let wrong=if leaf=="cli_windows_x64.exe"{"cli_windows_arm64.exe"}else{"cli_windows_x64.exe"};structural_fixture(&version.join(wrong))?;
        let rows=discover_at_with_desktop(&managed,&[],Some(&windows_local));let agy=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();assert_eq!(agy.status,AgentStatus::Failed);assert!(agy.candidate.is_none());Ok(())
    }
    #[test]
    fn gemini_desktop_numeric_version_and_nested_exact_cli()->Result<()>{
        let td=tempfile::tempdir()?;
        let root=td.path().join("Google/Gemini");
        let managed=td.path().join("managed");
        let older=root.join("app-1.9.3");
        let latest=root.join("app-1.29.3");
        let future=root.join("app-2.0.0");
        let malformed=root.join("app-99.0.0-preview");
        for folder in [&older,&latest,&future,&malformed]{fs::create_dir_all(folder.join("resources/bin"))?;}
        structural_fixture(&older.join(executable_name("agy")))?;
        structural_fixture(&latest.join("resources/bin").join(executable_name("agy")))?;
        structural_fixture(&future.join(executable_name("Gemini")))?; // GUI alone
        structural_fixture(&malformed.join(executable_name("agy")))?;
        let dirs=gemini_version_dirs(&root);
        assert_eq!(dirs,[future.canonicalize()?,latest.canonicalize()?,older.canonicalize()?]);
        let actual=latest.join("resources/bin").join(executable_name("agy")).canonicalize()?;
        assert_eq!(versioned_agy_candidate(&root).unwrap().program,actual);
        // Only AGY is checked inside the desktop installation.
        let rows=discover_at_with_desktop(&managed,&[],Some(&root));
        let agy=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
        assert_eq!(agy.status,AgentStatus::Found);
        assert_eq!(agy.candidate.as_ref().unwrap().args,["acp"]);
        assert!(rows.iter().filter(|r|r.entry.kind!=AgentKind::Antigravity).all(|r|r.status==AgentStatus::Missing));
        // Manual app root, exact version dir, or exact CLI file resolve the
        // same provider and command, without ever launching the fixture.
        for selection in [&root,&latest,&actual]{
            let c=discover_selected_agents(selection,&managed)?;
            assert_eq!(c.len(),1);
            assert_eq!(c[0].program,actual);
            assert_eq!(c[0].kind,AgentKind::Antigravity);
            assert_eq!(c[0].args,["acp"]);
        }
        assert!(discover_selected_agent(AgentKind::Antigravity,&future,&managed).is_err());
        assert!(discover_selected_agents(&future.join(executable_name("Gemini")),&managed).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn gemini_desktop_skips_external_version_and_nested_aliases()->Result<()>{
        let td=tempfile::tempdir()?;
        let root=td.path().join("Gemini");
        let old=root.join("app-1.0.0");
        let new=root.join("app-2.0.0");
        let outside=td.path().join("outside");
        fs::create_dir_all(&old)?;
        fs::create_dir_all(&new)?;
        fs::create_dir_all(&outside)?;
        structural_fixture(&outside.join("agy"))?;
        structural_fixture(&old.join("agy"))?;
        std::os::unix::fs::symlink(&outside,root.join("app-9.0.0"))?;
        std::os::unix::fs::symlink(&outside,new.join("bin"))?;
        std::os::unix::fs::symlink(outside.join("agy"),new.join("agy"))?;
        assert_eq!(versioned_agy_candidate(&root).unwrap().program,old.join("agy").canonicalize()?);
        assert!(discover_selected_agent(AgentKind::Antigravity,&new,&td.path().join("managed")).is_err());
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn windows_google_gemini_localappdata_scan_without_path()->Result<()>{
        const CHILD:&str="LITSHOP_TEST_GEMINI_DESKTOP_LOCALAPPDATA";
        if let Some(local)=env::var_os(CHILD).map(PathBuf::from){
            let rows=discover_agents(&local.join("managed"));
            let agy=rows.iter().find(|r|r.entry.kind==AgentKind::Antigravity).unwrap();
            assert_eq!(agy.status,AgentStatus::Found);
            assert_eq!(agy.candidate.as_ref().unwrap().program,
                local.join("Google/Gemini/app-1.29.3/resources/bin/agy.exe").canonicalize()?);
            return Ok(())
        }
        let td=tempfile::tempdir()?;
        let local=td.path().join("Local AppData");
        let bin=local.join("Google/Gemini/app-1.29.3/resources/bin");
        fs::create_dir_all(&bin)?;
        structural_fixture(&bin.join("agy.exe"))?;
        let child=Command::new(env::current_exe()?)
            .args(["--exact","agent_catalog::tests::windows_google_gemini_localappdata_scan_without_path","--nocapture"])
            .env(CHILD,&local).env("LOCALAPPDATA",&local)
            .env("USERPROFILE",td.path()).env("HOME",td.path()).env("APPDATA",td.path())
            .env("ProgramFiles",td.path()).env("ProgramFiles(x86)",td.path()).env("PATH","")
            .env_remove("npm_config_prefix").env_remove("NPM_CONFIG_PREFIX").output()?;
        ensure!(child.status.success()&&String::from_utf8_lossy(&child.stdout).contains("1 passed"),"Windows isolated Gemini desktop discovery fixture failed");
        Ok(())
    }
    #[test]
    fn npm_manifest_cannot_point_outside_package()->Result<()>{
        let td=tempfile::tempdir()?;
        let root=td.path().join("@google/gemini-cli");fs::create_dir_all(&root)?;
        fs::write(td.path().join("evil.js"),"evil")?;
        fs::write(root.join("package.json"),r#"{"name":"@google/gemini-cli","bin":{"gemini":"../../evil.js"}}"#)?;
        assert!(package_candidate(AgentKind::Gemini,td.path(),&td.path().join("node")).is_none());
        fs::write(root.join("index.js"),"// test")?;
        fs::write(root.join("package.json"),r#"{"name":"@google/gemini-cli","bin":{"gemini":"index.js"}}"#)?;
        let c=package_candidate(AgentKind::Gemini,td.path(),&td.path().join("node")).unwrap();
        assert_eq!(c.args[1],"--acp");
        assert_eq!(Path::new(&c.args[0]),root.join("index.js").canonicalize()?);
        Ok(())
    }
}
