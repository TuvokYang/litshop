//! Managed ACP installation: reviewed immutable release pins, private version
//! slots and atomic activation. Never executes setup scripts, shell wrappers,
//! npm lifecycle scripts or writes a system installation/PATH.
//!
//! Release pins: ACP Registry entries antigravity-acp 1.6.2 and opencode
//! 2.6.7 (2026-12-28 registry snapshot); official npm registry package-lock
//! snapshots for Codex ACP 2.18.0 and Gemini CLI 0.74.1; Node.js release
//! v24.24.0 SHASUMS256.txt (nodejs.org/dist/v24.24.0/SHASUMS256.txt).
use crate::agent_catalog::AgentKind;
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::read::GzDecoder;
use fs2::FileExt;
use litshop_network::{resolve_device_route, ProxyTarget};
use reqwest::{blocking::Client, redirect, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tempfile::{Builder, NamedTempFile};

const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const MAX_EXPANDED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 30_000;
const MAX_RECEIPT: u64 = 16 * 1024 * 1024;
const NODE_VERSION: &str = "24.24.0";
const CODEX_LOCK: &str = include_str!("agent_install_locks/codex/package-lock.json");
const GEMINI_LOCK: &str = include_str!("agent_install_locks/gemini/package-lock.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledAgent {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub version: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallProgress {
    Downloading { bytes: u64, total: Option<u64> },
    Verifying,
    Extracting,
    InstallingDependencies,
    Activating,
    Complete,
}
#[derive(Debug, Copy, Clone)]
enum Format {
    Tar,
    Zip,
    Raw,
}
#[derive(Debug, Clone)]
struct Asset {
    url: String,
    integrity: Integrity,
    format: Format,
}
#[derive(Debug, Clone)]
enum Integrity {
    Sha256(String),
    Sha512(String),
}
#[derive(Debug, Clone)]
enum Distribution {
    Native(Asset),
    Node {
        runtime: Asset,
        runtime_entry: String,
        packages: &'static str,
    },
}
/// A plan can only be constructed from compiled-in reviewed publisher pins.
/// The UI shows the version/publisher/transport before authorizing installation.
#[derive(Debug, Clone)]
pub struct InstallPlan {
    kind: AgentKind,
    version: &'static str,
    publisher: &'static str,
    source: &'static str,
    program: String,
    entry: Option<&'static str>,
    args: Vec<&'static str>,
    distribution: Distribution,
    route: Option<litshop_network::ResolvedRoute>,
}
impl InstallPlan {
    pub fn kind(&self) -> AgentKind { self.kind }
    pub fn version(&self) -> &str { self.version }
    pub fn source(&self) -> &str { self.source }
    pub fn publisher(&self) -> &str { self.publisher }
    fn pin_digest(&self)->String {
        fn asset_pin(a:&Asset)->serde_json::Value{
            let integrity=match &a.integrity{
                Integrity::Sha256(h)=>format!("sha256:{h}"),
                Integrity::Sha512(h)=>format!("sha512:{h}"),
            };
            let format=match a.format{Format::Tar=>"tar.gz",Format::Zip=>"zip",Format::Raw=>"raw"};
            serde_json::json!({"url":a.url,"integrity":integrity,"format":format})
        }
        let payload=match &self.distribution{
            Distribution::Native(a)=>asset_pin(a),
            Distribution::Node{runtime,runtime_entry,packages}=>serde_json::json!({"runtime":asset_pin(runtime),"node_entry":runtime_entry,"lock_sha256":format!("{:x}",Sha256::digest(packages.as_bytes()))}),
        };
        let pin=serde_json::json!({"schema":1,"kind":self.kind.id(),"version":self.version,"publisher":self.publisher,"source":self.source,"program":self.program,"entry":self.entry,"args":self.args,"distribution":payload});
        format!("{:x}",Sha256::digest(pin.to_string().as_bytes()))
    }
    pub fn details(&self) -> String {
        let content = match &self.distribution {
            Distribution::Native(a) => format!("{}\nSHA-256: {}\n{}", a.url,
                match &a.integrity { Integrity::Sha256(s) => s, _ => "" },
                "Official ACP registry release pin. Private versioned install; no scripts or admin rights."),
            Distribution::Node { runtime, packages, .. } => format!("Node.js {} ({})
SHA-256: {}
{} {}
Pinned dependency lock SHA-256: {:x}
Extracted without npm lifecycle scripts; launches Node directly.",
                NODE_VERSION, runtime.url, match &runtime.integrity { Integrity::Sha256(s) => s, _ => "" }, self.publisher, self.version, Sha256::digest(packages.as_bytes())),
        };
        format!("{content}\nExisting version slots may be reused only after local receipt and pin verification (not a fresh publisher download).\nDownload route: {}", self.route.as_ref().map(|r| r.summary()).unwrap_or_else(|| "not reviewed".to_string()))
    }
}

fn os_arch() -> Result<(&'static str, &'static str)> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    ensure!(matches!(os, "linux" | "windows" | "macos") && matches!(arch, "x86_64" | "aarch64"),
        "managed ACP installation is unavailable on {os}/{arch}");
    Ok((os, arch))
}
fn asset(url: impl Into<String>, sha: &str, format: Format) -> Asset {
    Asset { url: url.into(), integrity: Integrity::Sha256(sha.into()), format }
}
fn node_asset(os: &str, arch: &str) -> Result<(Asset, String, String)> {
    let (platform, sha, format) = match (os, arch) {
        ("windows", "x86_64") => ("win-x64", "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc", Format::Zip),
        ("windows", "aarch64") => ("win-arm64", "e182bd1026a6811c5ef22d8380dcc0bbb78006f752ee911f830f9b418e0da22f", Format::Zip),
        ("linux", "x86_64") => ("linux-x64", "dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937", Format::Tar),
        ("linux", "aarch64") => ("linux-arm64", "b6f6681e3560e4d61ffbcd6686e25640624276f4b6b28015647bbeee0fb9a5a8", Format::Tar),
        ("macos", "x86_64") => ("darwin-x64", "584e8ea7a28ae61bd74d550c23883026b6febf7c0def35588a0ff62128875272", Format::Tar),
        ("macos", "aarch64") => ("darwin-arm64", "a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14", Format::Tar),
        _ => bail!("no verified Node runtime for this platform"),
    };
    let file = if os == "windows" { "node.exe" } else { "node" };
    let stem = format!("node-v{NODE_VERSION}-{platform}");
    let ext = if os == "windows" { "zip" } else { "tar.gz" };
    let runtime_entry = if os == "windows" { format!("{stem}/{file}") } else { format!("{stem}/bin/{file}") };
    Ok((asset(format!("https://nodejs.org/dist/v{NODE_VERSION}/{stem}.{ext}"), sha, format), runtime_entry, format!("runtime/{file}")))
}
/// Resolve platform-matching immutable pins and a device-local proxy snapshot.
/// Does not make network requests or modify the installation.
pub fn plan_install(kind: AgentKind) -> Result<InstallPlan> {
    let (os, arch) = os_arch()?;
    let mut plan=pinned_plan(kind, os, arch)?;
    plan.route=Some(resolve_device_route(&ProxyTarget::Download)?);
    Ok(plan)
}
fn pinned_plan(kind: AgentKind, os: &str, arch: &str) -> Result<InstallPlan> {
    use AgentKind::*;
    let mut plan = match kind {
        Codex | Gemini => {
            let (runtime, runtime_entry, program) = node_asset(os, arch)?;
            let (version, publisher, source, entry, args, packages) = if kind == Codex {
                ("2.18.0", "OpenAI / ACP contributors", "https://registry.npmjs.org/@agentclientprotocol/codex-acp", "node_modules/@agentclientprotocol/codex-acp/dist/index.js", vec![], CODEX_LOCK)
            } else {
                ("0.74.1", "Google", "https://registry.npmjs.org/@google/gemini-cli", "node_modules/@google/gemini-cli/bundle/gemini.js", vec!["--acp"], GEMINI_LOCK)
            };
            InstallPlan { kind,version,publisher,source,program, entry:Some(entry),args,distribution:Distribution::Node {runtime,runtime_entry,packages},route:None}
        }
        Antigravity => {
            let (suffix, name, sha, format) = match (os,arch) {
                ("linux","x86_64") => ("linux-x64","cli_linux_x64.tar.gz","5d27b2b25f8a142815bf412d9a0bbde5e0cba4839f04616e6032f142b190736a",Format::Tar),
                ("linux","aarch64") => ("linux-arm","cli_linux_arm64.tar.gz","857296f25ea145a2f435690a67bb9b5ffabcf1d6d9841be3d03a3a0cd0b25a69",Format::Tar),
                ("macos","x86_64") => ("darwin-x64","cli_mac_x64.tar.gz","a721cb3281d1e503a5e176f2ad6747f163e4a9c89b2293fcc5b2105f1967c2e3",Format::Tar),
                ("macos","aarch64") => ("darwin-arm","cli_mac_arm64.tar.gz","4efcdc73c64d8b4021f0eab2b448da902fad8d7398c632fc32de66964e82e59a",Format::Tar),
                ("windows","x86_64") => ("windows-x64","cli_windows_x64.exe","3f01a04dff7563f0d88090016de55a3efcbc30fce91b129b0e74565474eb1054",Format::Raw),
                ("windows","aarch64") => ("windows-arm","cli_windows_arm64.exe","ca742caff430143c711c7d8742351ec5a40683a6160f6b9649d47fb36ccc8e3e",Format::Raw),
                _ => bail!("no verified Antigravity release for this platform"),
            };
            let program=crate::agent_catalog::antigravity_standalone_leaf(os,arch).context("No matching Antigravity executable leaf")?;
            InstallPlan{kind,version:"1.6.2",publisher:"Google LLC",source:"https://antigravity.google/docs/ide/extensions",program:program.into(),entry:None,args:vec!["acp","--process-per-session"],
                distribution:Distribution::Native(asset(format!("https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.2-5702762789470208/{suffix}/{name}"),sha,format)),route:None}
        }
        OpenCode => {
            let (name, sha, format) = match (os,arch) {
                ("linux","x86_64") => ("opencode-linux-x64.tar.gz","528ca8f31e1260ac12e3a1898227637fec5254fd0286f0b56dbe740b8ba87217",Format::Tar),
                ("linux","aarch64") => ("opencode-linux-arm64.tar.gz","0dfa90d9c80b232d017b6d14432306e47ed491eb9e99efdf2a8c2b4e261ee184",Format::Tar),
                ("macos","x86_64") => ("opencode-darwin-x64.zip","b13e35a091aa5660a878ec47f572665c954259de610bdcbbe8377f2a6ee9350c",Format::Zip),
                ("macos","aarch64") => ("opencode-darwin-arm64.zip","d9e33dc8611784f98bfdf290a43fa3cd08c6c3da81e241bea583fe09c728ce51",Format::Zip),
                ("windows","x86_64") => ("opencode-windows-x64.zip","f0714eb89b2dc8390b75f1a739f7ac6bd1a873b046db6673672dd9d8d939f1c2",Format::Zip),
                ("windows","aarch64") => ("opencode-windows-arm64.zip","bef0125416678332c391f9ef3f806b4b83961350572017f8639c6ded2660c385",Format::Zip),
                _ => bail!("no verified OpenCode release for this platform"),
            };
            let program = if os == "windows" {"opencode.exe"} else {"opencode"};
            InstallPlan {kind,version:"2.6.7",publisher:"Anomaly",source:"https://github.com/anomalyco/opencode",program:program.into(),entry:None,args:vec!["acp"],distribution:Distribution::Native(asset(format!("https://github.com/anomalyco/opencode/releases/download/v2.6.7/{name}"),sha,format)),route:None}
        }
    };
    // Don't pretend glibc releases are usable on musl hosts.
    if os == "linux" && cfg!(target_env = "musl") {
        if kind == OpenCode {
            let (name, sha) = if arch == "x86_64" {("opencode-linux-x64-musl.tar.gz","18c3cc58bf2b81da9722d435e7af45609d194b3a504dc2cbf5806785176451a6")}
                else {("opencode-linux-arm64-musl.tar.gz","5395ecbc685f6ead39d783c8fbb9cbdd0fbbd09b6435283e1ca7cb15f96074cc")};
            plan.distribution = Distribution::Native(asset(format!("https://github.com/anomalyco/opencode/releases/download/v2.6.7/{name}"), sha, Format::Tar));
        } else { bail!("no reviewed musl distribution for this agent"); }
    }
    Ok(plan)
}

#[derive(Deserialize)]
struct Lock {
    #[serde(rename="lockfileVersion")]
    version: u32,
    packages: BTreeMap<String, LockPackage>,
}
#[derive(Deserialize)]
struct LockPackage {
    resolved: Option<String>,
    integrity: Option<String>,
    #[serde(default)]
    os: Vec<String>,
    #[serde(default)]
    cpu: Vec<String>,
    #[serde(default)]
    libc: Vec<String>,
    #[serde(default)]
    optional: bool,
    #[serde(rename="hasInstallScript",default)]
    has_install_script: bool,
}
fn selector(values: &[String], expected: &str) -> bool {
    !values.iter().any(|v| v.strip_prefix('!') == Some(expected))
        && (values.iter().all(|v| v.starts_with('!')) || values.iter().any(|v| v == expected))
}
fn locked_packages(lock: &str, os: &str, arch: &str) -> Result<Vec<(PathBuf, Asset)>> {
    let lock: Lock = serde_json::from_str(lock)?;
    ensure!(lock.version == 3 && lock.packages.len() <= 512, "unexpected pinned lock format");
    let platform = match os {"windows"=>"win32","macos"=>"darwin",v=>v};
    let cpu = if arch == "aarch64" {"arm64"} else {"x64"};
    let libc = if cfg!(target_env="musl") {"musl"} else {"glibc"};
    let mut out = Vec::new();
    for (name, p) in lock.packages {
        if name.is_empty() {continue}
        let components = name.split('/').collect::<Vec<_>>();
        // Exactly the reviewed npm lock tree: package paths can't escape stage.
        let mut i = 0;
        while i < components.len() {
            ensure!(components[i] == "node_modules", "unexpected lock path {name}");
            i += 1;
            ensure!(i < components.len(), "missing package in lock path");
            if components[i].starts_with('@') {i += 1; ensure!(i < components.len(), "missing scoped package")}
            i += 1;
        }
        let path = safe_relative(Path::new(&name))?;
        if !selector(&p.os, platform) || !selector(&p.cpu, cpu) || !selector(&p.libc,libc) {
            ensure!(p.optional, "required dependency is not available on this platform");
            continue;
        }
        // Optional native build/install scripts cannot silently be executed.
        if p.has_install_script { ensure!(p.optional, "required dependency has an unapproved lifecycle script"); continue; }
        let url = p.resolved.context("missing package URL")?;
        let parsed = Url::parse(&url)?;
        ensure!(parsed.scheme()=="https" && parsed.host_str()==Some("registry.npmjs.org") && parsed.username().is_empty()
            && parsed.password().is_none() && parsed.port().is_none(), "unapproved registry package URL");
        let integrity = p.integrity.context("missing package hash")?;
        let hash = integrity.strip_prefix("sha512-").context("npm package requires SHA-512 integrity")?;
        ensure!(STANDARD.decode(hash)?.len()==64, "bad pinned registry integrity");
        out.push((path,Asset{url,integrity:Integrity::Sha512(hash.into()),format:Format::Tar}));
    }
    Ok(out)
}

fn cancelled(cancel: &AtomicBool) -> Result<()> { ensure!(!cancel.load(Ordering::Relaxed),"installation cancelled"); Ok(()) }
fn check_https(url: &Url, origin: &str) -> bool {
    url.scheme()=="https" && url.username().is_empty() && url.password().is_none() && url.port().is_none()
        && match (origin,url.host_str()) {
            (a,Some(b)) if a==b=>true,
            ("github.com",Some("release-assets.githubusercontent.com"|"objects.githubusercontent.com"|"github-production-release-asset-2e65be.s3.amazonaws.com"))=>true,
            _=>false,
        }
}
fn client_for_asset(route: &litshop_network::ResolvedRoute, url:&Url) -> Result<Client> {
    let host = url.host_str().context("download URL missing host")?.to_owned();
    ensure!(matches!(host.as_str(),"github.com"|"storage.googleapis.com"|"nodejs.org"|"registry.npmjs.org") && check_https(url,&host), "invalid official asset URL");
    let builder = route.blocking_client_builder()?
        .user_agent(concat!("litshop-managed-acp/",env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(180))
        .redirect(redirect::Policy::custom(move |attempt| {
            if attempt.previous().len()<5 && check_https(attempt.url(), &host) {attempt.follow()} else {attempt.error("unapproved ACP download redirect")}
        }));
    Ok(builder.build()?)
}
fn download(route: &litshop_network::ResolvedRoute, a: &Asset, dest:&mut File, cancel:&AtomicBool, progress:&mut impl FnMut(InstallProgress)) -> Result<()> {
    cancelled(cancel)?;
    let url=Url::parse(&a.url)?;
    let mut response=client_for_asset(route,&url)?.get(url).send()?.error_for_status()?;
    let total=response.content_length();
    ensure!(total.is_none_or(|n| n<=MAX_ARCHIVE), "download exceeds size limit");
    progress(InstallProgress::Downloading{bytes:0,total});
    let mut sha256=Sha256::new(); let mut sha512=Sha512::new();
    let mut buf=[0u8;64*1024]; let mut bytes=0u64;
    loop{
        cancelled(cancel)?;
        let n=response.read(&mut buf)?;
        if n==0 {break}
        bytes=bytes.checked_add(n as u64).context("download size overflow")?;
        ensure!(bytes<=MAX_ARCHIVE,"download exceeds size limit");
        dest.write_all(&buf[..n])?;
        sha256.update(&buf[..n]);sha512.update(&buf[..n]);
        progress(InstallProgress::Downloading{bytes,total});
    }
    ensure!(bytes>0 && total.is_none_or(|n|n==bytes),"incomplete download");
    progress(InstallProgress::Verifying);
    let matches=match &a.integrity{
        Integrity::Sha256(s)=>format!("{:x}",sha256.finalize())==*s,
        Integrity::Sha512(s)=>STANDARD.encode(sha512.finalize())==*s,
    };
    ensure!(matches,"official asset checksum mismatch");
    dest.sync_all()?;
    cancelled(cancel)?;
    Ok(())
}

/// Cross-platform path policy, including Windows reserved device names.
fn safe_relative(path: &Path) -> Result<PathBuf> {
    let mut out=PathBuf::new();
    for c in path.components() {
        let Component::Normal(name)=c else {
            if matches!(c,Component::CurDir) && out.as_os_str().is_empty() {continue}
            bail!("unsafe archive path");
        };
        let s=name.to_str().context("non-UTF8 archive path")?;
        ensure!(!s.is_empty() && !s.ends_with(['.',' ']) && !s.bytes().any(|b| b<32 || matches!(b,b'\\'|b':'|b'<'|b'>'|b'"'|b'|'|b'?'|b'*')), "unsafe archive name");
        let stem=s.split('.').next().unwrap_or("").to_ascii_lowercase();
        let device_number = stem.strip_prefix("com").or_else(|| stem.strip_prefix("lpt"));
        ensure!(!matches!(stem.as_str(),"con"|"prn"|"aux"|"nul"|"conin$"|"conout$")
            && !device_number.is_some_and(|n| matches!(n,"1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³")),"reserved device name");
        out.push(name);
    }
    ensure!(!out.as_os_str().is_empty(), "empty archive path");
    Ok(out)
}
fn safe_meta(path:&Path) -> Result<fs::Metadata> {
    let m=fs::symlink_metadata(path)?;
    ensure!(!m.file_type().is_symlink(),"symlink in managed ACP path");
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 ==0,"reparse point in managed ACP path");
    }
    Ok(m)
}
fn checked_dir(path:&Path)->Result<()> {
    ensure!(safe_meta(path)?.is_dir(), "not a managed directory");
    Ok(())
}
fn write_executable(path:&Path, mode:u32)->Result<()> {
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        // Preserve executability only; strip setuid/setgid, group/other writes.
        let bits=if mode & 0o111 !=0 {0o755} else {0o644};
        fs::set_permissions(path,fs::Permissions::from_mode(bits))?;
    }
    #[cfg(not(unix))] let _=(path,mode);
    Ok(())
}
#[derive(Default)]
struct ExtractBudget {
    bytes:u64,
    files:usize,
    entries:BTreeSet<String>,
}
impl ExtractBudget {
    fn account(&mut self,n:u64,path:&Path) -> Result<()> {
        self.bytes=self.bytes.checked_add(n).context("extraction size overflow")?;
        self.files+=1;
        ensure!(self.bytes<=MAX_EXPANDED && self.files<=MAX_FILES,"archive extraction budget exceeded");
        ensure!(self.entries.insert(path.to_string_lossy().to_ascii_lowercase()),"duplicate archive path");
        Ok(())
    }
}
/// Select either exactly one executable from the Node archive or a safe tree.
enum ExtractMode<'a> {
    Tree { strip_package: bool },
    Single { source: &'a str, destination: &'a str },
}
fn selected_path(path:&Path,mode:&ExtractMode<'_>)->Result<Option<PathBuf>>{
    let safe=safe_relative(path)?;
    match mode {
        ExtractMode::Tree{strip_package:false}=>Ok(Some(safe)),
        ExtractMode::Tree{strip_package:true}=>{
            let relative=safe.strip_prefix("package").context("invalid registry package archive root")?;
            if relative.as_os_str().is_empty(){Ok(None)}else{Ok(Some(safe_relative(relative)?))}
        },
        ExtractMode::Single{source,destination}=>{
            if safe == Path::new(source){Ok(Some(safe_relative(Path::new(destination))?))}else{Ok(None)}
        }
    }
}
fn write_entry(root:&Path,path:&Path,read:&mut impl Read,size:u64,mode:u32,cancel:&AtomicBool)->Result<()>{
    let dest=root.join(path);
    if let Some(parent)=dest.parent(){fs::create_dir_all(parent)?}
    let mut file=OpenOptions::new().create_new(true).write(true).open(&dest)?;
    let mut copied=0u64;let mut buf=[0u8;64*1024];
    loop{
        cancelled(cancel)?;
        let n=read.read(&mut buf)?;
        if n==0{break}
        copied=copied.checked_add(n as u64).context("entry overflow")?;
        ensure!(copied<=size,"entry length exceeds archive header");
        file.write_all(&buf[..n])?;
    }
    ensure!(copied==size,"truncated archive entry");
    file.sync_all()?;
    write_executable(&dest,mode)?;
    Ok(())
}
fn extract(file:&Path,format:Format,root:&Path,mode:ExtractMode<'_>,cancel:&AtomicBool, budget:&mut ExtractBudget)->Result<()>{
    let mut entries=0usize;
    let mut expanded=0u64;
    let mut selected=false;
    match format{
        Format::Raw=>bail!("raw format requires explicit program destination"),
        Format::Tar=>{
            let gzip=GzDecoder::new(File::open(file)?);
            let mut archive=tar::Archive::new(gzip);
            for entry in archive.entries()? {
                cancelled(cancel)?;
                let mut e=entry?;
                entries+=1;
                let size=e.header().size()?;
                expanded=expanded.checked_add(size).context("archive expansion overflow")?;
                ensure!(entries<=MAX_FILES && expanded<=MAX_EXPANDED,"archive exceeds extraction budget");
                ensure!(!e.path_bytes().contains(&b'\\'),"archive uses forbidden raw backslash separator");
                let path=e.path()?.into_owned();
                let ty=e.header().entry_type();
                let Some(relative)=selected_path(&path,&mode)? else {continue};
                if ty.is_dir(){ensure!(matches!(mode,ExtractMode::Tree{..}),"expected an executable file");fs::create_dir_all(root.join(relative))?;continue}
                ensure!(ty.is_file(),"archive special/link entry rejected");
                budget.account(size,&root.join(&relative))?;
                let bits=e.header().mode()?;
                write_entry(root,&relative,&mut e,size,bits,cancel)?;
                selected=true;
            }
        },
        Format::Zip=>{
            let mut archive=zip::ZipArchive::new(File::open(file)?)?;
            ensure!(archive.len()<=MAX_FILES,"archive entry budget exceeded");
            for i in 0..archive.len(){
                cancelled(cancel)?;
                let mut e=archive.by_index(i)?;
                let size=e.size();
                expanded=expanded.checked_add(size).context("archive expansion overflow")?;
                ensure!(expanded<=MAX_EXPANDED,"archive exceeds extraction budget");
                ensure!(!e.name_raw().contains(&b'\\'),"archive uses forbidden raw backslash separator");
                let enclosed=e.enclosed_name().context("unsafe ZIP path")?;
                let Some(relative)=selected_path(&enclosed,&mode)? else{continue};
                let bits=e.unix_mode().unwrap_or(0o644);
                let file_type=bits & 0o170000;
                if e.is_dir(){ensure!(matches!(mode,ExtractMode::Tree{..}) && matches!(file_type,0|0o040000),"ZIP directory special entry");fs::create_dir_all(root.join(relative))?;continue}
                ensure!(matches!(file_type,0|0o100000),"ZIP special/link entry rejected");
                budget.account(size,&root.join(&relative))?;
                write_entry(root,&relative,&mut e,size,bits,cancel)?;
                selected=true;
            }
        }
    }
    ensure!(selected,"no required files were extracted");
    Ok(())
}

fn fetch_extract(route:&litshop_network::ResolvedRoute,asset:&Asset,root:&Path,mode:ExtractMode<'_>,cancel:&AtomicBool,progress:&mut impl FnMut(InstallProgress),budget:&mut ExtractBudget)->Result<()>{
    let mut archive=NamedTempFile::new_in(root)?;
    download(route,asset,archive.as_file_mut(),cancel,progress)?;
    progress(InstallProgress::Extracting);
    extract(archive.path(),asset.format,root,mode,cancel,budget)?;
    Ok(())
}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema:u32,
    kind:String,
    version:String,
    pin_sha256:String,
    program:String,
    entry:Option<String>,
    args:Vec<String>,
    files:BTreeMap<String,String>,
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Active {
    schema:u32,
    version:String,
}
fn valid_version(v:&str)->bool { !v.is_empty() && v.len()<=64 && v.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'-'|b'+')) && !v.starts_with('.') && !v.contains("..") && !v.ends_with('.') }
fn kind_root(root:&Path,kind:AgentKind)->PathBuf{root.join(kind.id())}
fn checked_existing_slot(root:&Path,kind:AgentKind,version:&str)->Result<PathBuf>{
    ensure!(valid_version(version),"invalid managed version");
    checked_dir(root)?;
    let kind_path=kind_root(root,kind);checked_dir(&kind_path)?;
    let versions=kind_path.join("versions");checked_dir(&versions)?;
    let slot=versions.join(version);checked_dir(&slot)?;
    Ok(slot)
}
fn read_json<T:for<'a>Deserialize<'a>>(path:&Path)->Result<T>{
    let m=safe_meta(path)?;
    ensure!(m.is_file()&&m.len()<=MAX_RECEIPT,"invalid managed ACP metadata");
    Ok(serde_json::from_reader(File::open(path)?.take(MAX_RECEIPT+1))?)
}
fn hash_file(path:&Path,cancel:&AtomicBool)->Result<String>{
    let mut sha=Sha256::new();let mut buf=[0u8;64*1024];let mut f=File::open(path)?;
    loop{cancelled(cancel)?;let n=f.read(&mut buf)?;if n==0{break}sha.update(&buf[..n]);}
    Ok(format!("{:x}",sha.finalize()))
}
fn collect_files(root:&Path,cancel:&AtomicBool)->Result<BTreeMap<String,String>>{
    let mut paths=vec![root.to_path_buf()];let mut out=BTreeMap::new();let mut count=0usize;let mut bytes=0u64;
    while let Some(dir)=paths.pop(){
        checked_dir(&dir)?;
        for e in fs::read_dir(dir)?{
            cancelled(cancel)?;
            let path=e?.path();
            let rel=safe_relative(path.strip_prefix(root)?)?;
            let m=safe_meta(&path)?;
            count+=1;ensure!(count<=MAX_FILES,"managed installation entry limit");
            if m.is_dir(){paths.push(path);continue}
            ensure!(m.is_file(),"managed installation contains a special entry");
            if rel==Path::new("receipt.json"){continue;}
            bytes=bytes.checked_add(m.len()).context("installed byte overflow")?;
            ensure!(bytes<=MAX_EXPANDED,"managed installation size limit");
            let key=rel.to_string_lossy().replace('\\',"/");
            ensure!(out.insert(key,hash_file(&path,cancel)?).is_none(),"duplicate installed entry");
        }
    }
    Ok(out)
}
fn atomic_json<T:Serialize>(value:&T,path:&Path)->Result<()>{
    let parent=path.parent().context("metadata path missing parent")?;
    let mut temp=NamedTempFile::new_in(parent)?;
    serde_json::to_writer(temp.as_file_mut(),value)?;
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e|e.error)?;
    #[cfg(unix)] File::open(parent)?.sync_all()?;
    Ok(())
}
fn verify_slot(root:&Path,kind:AgentKind,version:&str,cancel:&AtomicBool)->Result<InstalledAgent>{
    let slot=checked_existing_slot(root,kind,version)?;
    let r:Receipt=read_json(&slot.join("receipt.json"))?;
    ensure!(r.schema==2 && r.kind==kind.id() && r.version==version &&
        r.pin_sha256.len()==64 && r.pin_sha256.bytes().all(|v|v.is_ascii_hexdigit()),
        "managed ACP receipt mismatch");
    // Same-version install pins are immutable. Older local slots retain their
    // original pin digest for explicit rollback, not a publisher signature.
    let (os,arch)=os_arch()?;
    let current=pinned_plan(kind,os,arch)?;
    if version==current.version{
        ensure!(r.pin_sha256==current.pin_digest(),"managed slot was created with different release pins");
    }
    let program=safe_relative(Path::new(&r.program))?;
    let program_path=slot.join(&program);
    ensure!(safe_meta(&program_path)?.is_file(),"missing managed launcher");
    #[cfg(windows)] ensure!(program_path.extension().is_some_and(|v|v.eq_ignore_ascii_case("exe")),"not a native Windows executable");
    let mut args=Vec::new();
    // Launch contract is explicitly limited to the known provider entrypoint and ACP args.
    let (expected_program,expected_entry,expected_args)=match kind{
        AgentKind::Codex=>(if cfg!(windows){"runtime/node.exe"}else{"runtime/node"},Some("node_modules/@agentclientprotocol/codex-acp/dist/index.js"),vec![]),
        AgentKind::Gemini=>(if cfg!(windows){"runtime/node.exe"}else{"runtime/node"},Some("node_modules/@google/gemini-cli/bundle/gemini.js"),vec!["--acp"]),
        AgentKind::OpenCode=>(if cfg!(windows){"opencode.exe"}else{"opencode"},None,vec!["acp"]),
        AgentKind::Antigravity=>(crate::agent_catalog::antigravity_standalone_leaf(std::env::consts::OS,std::env::consts::ARCH).context("No matching Antigravity executable leaf")?,None,vec!["acp","--process-per-session"]),
    };
    ensure!(r.program==expected_program && r.entry.as_deref()==expected_entry && r.args.iter().map(String::as_str).eq(expected_args.into_iter()),"managed launch contract mismatch");
    if let Some(entry)=&r.entry {
        let path=slot.join(safe_relative(Path::new(entry))?);
        ensure!(safe_meta(&path)?.is_file(),"missing managed JS entry");
        args.push(path.into_os_string().into_string().map_err(|_|anyhow!("non-UTF8 managed entry path"))?);
    }
    args.extend(r.args);
    ensure!(r.files==collect_files(&slot,cancel)?,"managed installation content changed");
    ensure!(!r.files.is_empty(),"empty managed install receipt");
    Ok(InstalledAgent{program:program_path,args,version:r.version})
}
/// Detect a previously managed install; validate its receipt and all extracted
/// bytes before returning a launcher. This is not an OS sandbox or publisher
/// signature check; a same-user adversary can still replace a receipt.
pub fn active_install(root:&Path,kind:AgentKind)->Result<Option<InstalledAgent>>{
    ensure!(root.is_absolute(),"managed ACP root must be absolute");
    if !root.try_exists()? {return Ok(None)}
    checked_dir(root)?;
    let path=kind_root(root,kind);
    if !path.try_exists()? {return Ok(None)}
    checked_dir(&path)?;
    let active=path.join("active.json");
    if !active.try_exists()?{return Ok(None)}
    let active:Active=read_json(&active)?;
    ensure!(active.schema==1,"unsupported active pointer");
    Ok(Some(verify_slot(root,kind,&active.version,&AtomicBool::new(false))?))
}
fn lock_for_install(root:&Path,kind:AgentKind)->Result<(PathBuf,File)> {
    ensure!(root.is_absolute(),"managed ACP root must be absolute");
    ensure!(!root.components().any(|c| matches!(c,Component::ParentDir)), "managed ACP root escapes its parent");
    // Inspect existing ancestors before creating any directory. Never follow a
    // substituted symlink/reparse point to turn an approved private install
    // into a write in an unrelated folder.
    for ancestor in root.ancestors().filter(|p|p.has_root()) {
        if ancestor.try_exists()? {checked_dir(ancestor)?;}
        else if fs::symlink_metadata(ancestor).is_ok() {bail!("invalid managed ACP ancestor")}
    }
    fs::create_dir_all(root)?;checked_dir(root)?;
    let root=fs::canonicalize(root)?;
    fn ensure_child_dir(path:&Path)->Result<()>{
        match fs::symlink_metadata(path){
            Ok(_)=>checked_dir(path),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
                match fs::create_dir(path){
                    Ok(())=>{},
                    Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
                    Err(e)=>return Err(e.into()),
                }
                checked_dir(path)
            }
            Err(e)=>Err(e.into()),
        }
    }
    let kind_path=kind_root(&root,kind);
    ensure_child_dir(&kind_path)?;
    let versions=kind_path.join("versions");
    ensure_child_dir(&versions)?;
    let lock=kind_path.join("install.lock");
    match fs::symlink_metadata(&lock){
        Ok(_)=>ensure!(safe_meta(&lock)?.is_file(),"invalid install lock"),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(e)=>return Err(e.into()),
    }
    let mut options=OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]{
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC);
    }
    #[cfg(windows)]{
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file=options.open(&lock)?;
    ensure!(file.metadata()?.is_file(),"invalid opened install lock");
    #[cfg(windows)]{
        use std::os::windows::fs::MetadataExt;
        ensure!(file.metadata()?.file_attributes() & 0x400==0,"reparse point in install lock");
    }
    file.try_lock_exclusive().context("another installation of this agent is active")?;
    Ok((root,file))
}
/// Activate a previously installed version. Explicit approval is required;
/// activation is just an atomic pointer update and doesn't modify older slots.
pub fn activate_version(root:&Path,kind:AgentKind,version:&str,approved:bool)->Result<InstalledAgent>{
    ensure!(approved,"managed ACP rollback not approved");
    let (root,_lock)=lock_for_install(root,kind)?;
    let agent=verify_slot(&root,kind,version,&AtomicBool::new(false))?;
    atomic_json(&Active{schema:1,version:version.into()},&kind_root(&root,kind).join("active.json"))?;
    Ok(agent)
}
/// Fetch exactly the immutable, reviewed distribution, verify integrity, stage
/// and atomically publish a version slot. Installation only follows explicit
/// user approval. It never starts an external agent or logs in.
pub fn install(root:&Path,plan:&InstallPlan,approved:bool,cancel:&AtomicBool,mut progress:impl FnMut(InstallProgress))->Result<InstalledAgent>{
    ensure!(approved,"managed ACP installation not approved");
    cancelled(cancel)?;
    let route=resolve_device_route(&ProxyTarget::Download)?;
    ensure!(plan.route.as_ref()==Some(&route),"download proxy changed; review the install plan again");
    install_with_route(root,plan,&route,cancel,&mut progress)
}
fn install_with_route(root:&Path,plan:&InstallPlan,route:&litshop_network::ResolvedRoute,cancel:&AtomicBool,progress:&mut impl FnMut(InstallProgress))->Result<InstalledAgent>{
    cancelled(cancel)?;
    let (root,_lock)=lock_for_install(root,plan.kind)?;
    let versions=kind_root(&root,plan.kind).join("versions");
    let slot=versions.join(plan.version);
    if slot.try_exists()?{
        let a=verify_slot(&root,plan.kind,plan.version,cancel)?;
        cancelled(cancel)?;
        progress(InstallProgress::Activating);
        cancelled(cancel)?;
        atomic_json(&Active{schema:1,version:plan.version.into()},&kind_root(&root,plan.kind).join("active.json"))?;
        progress(InstallProgress::Complete);
        return Ok(a)
    }
    let stage=Builder::new().prefix(".install-").tempdir_in(&versions)?;
    let mut budget=ExtractBudget::default();
    match &plan.distribution{
        Distribution::Native(a)=>{
            if matches!(a.format,Format::Raw) {
                let path=stage.path().join(safe_relative(Path::new(&plan.program))?);
                let mut f=OpenOptions::new().write(true).create_new(true).open(path)?;
                download(route,a,&mut f,cancel,progress)?;
            } else {fetch_extract(route,a,stage.path(),ExtractMode::Tree{strip_package:false},cancel,progress,&mut budget)?;}
        }
        Distribution::Node{runtime,runtime_entry,packages}=>{
            fetch_extract(route,runtime,stage.path(),ExtractMode::Single{source:runtime_entry,destination:&plan.program},cancel,progress,&mut budget)?;
            let (os,arch)=os_arch()?;
            progress(InstallProgress::InstallingDependencies);
            for (relative,asset) in locked_packages(packages,os,arch)?{
                cancelled(cancel)?;
                let target=stage.path().join(relative);
                fs::create_dir_all(&target)?;
                fetch_extract(route,&asset,&target,ExtractMode::Tree{strip_package:true},cancel,progress,&mut budget)?;
            }
        }
    }
    cancelled(cancel)?;
    let program=stage.path().join(&plan.program);
    ensure!(safe_meta(&program)?.is_file(),"verified distribution lacks its native program");
    write_executable(&program,0o755)?;
    if let Some(entry)=plan.entry {ensure!(safe_meta(&stage.path().join(entry))?.is_file(),"verified distribution lacks its entrypoint")}
    let files=collect_files(stage.path(),cancel)?;
    let receipt=Receipt{schema:2,kind:plan.kind.id().into(),version:plan.version.into(),pin_sha256:plan.pin_digest(),program:plan.program.clone(),entry:plan.entry.map(str::to_owned),args:plan.args.iter().map(|s|s.to_string()).collect(),files};
    atomic_json(&receipt,&stage.path().join("receipt.json"))?;
    cancelled(cancel)?;
    // Slot publication and activation are independent. A crash between them
    // leaves a complete inactive slot which can be explicitly activated.
    fs::rename(stage.path(),&slot)?;
    let agent=verify_slot(&root,plan.kind,plan.version,cancel)?;
    cancelled(cancel)?;
    progress(InstallProgress::Activating);
    cancelled(cancel)?;
    // Atomic pointer publication is the point of no return.
    atomic_json(&Active{schema:1,version:plan.version.into()},&kind_root(&root,plan.kind).join("active.json"))?;
    progress(InstallProgress::Complete);
    Ok(agent)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn platform_plans_use_only_reviewed_pins_and_platform_artifacts() {
        for (os,arch) in [("linux","x86_64"),("linux","aarch64"),("macos","x86_64"),("macos","aarch64"),("windows","x86_64"),("windows","aarch64")] {
            for kind in [AgentKind::Codex,AgentKind::Gemini,AgentKind::OpenCode,AgentKind::Antigravity] {
                let p=pinned_plan(kind,os,arch).unwrap();
                assert_eq!(p.kind(),kind);
                assert_eq!(p.program.ends_with(".exe"),os=="windows");
                assert!(valid_version(p.version()));
                match p.distribution {
                    Distribution::Node{packages,..}=>{
                        let pkgs=locked_packages(packages,os,arch).unwrap();
                        assert!(!pkgs.is_empty());
                        for (_,a) in pkgs {assert!(a.url.starts_with("https://registry.npmjs.org/"))}
                    }
                    Distribution::Native(a)=>assert!(matches!(a.integrity,Integrity::Sha256(ref x) if x.len()==64)),
                }
            }
        }
        assert!(pinned_plan(AgentKind::OpenCode,"freebsd","x86_64").is_err());
    }
    #[test]
    fn path_policy_rejects_escape_and_device_paths(){
        for p in ["../escape","/root","file:stream","nul","com1.txt","conin$","LPT²","name."] {
            assert!(safe_relative(Path::new(p)).is_err(),"{p}");
        }
        #[cfg(unix)] assert!(safe_relative(Path::new("a\\b")).is_err());
        assert_eq!(safe_relative(Path::new("./node_modules/@acp/test.js")).unwrap(),Path::new("node_modules/@acp/test.js"));
    }
    #[test]
    fn lock_rejects_foreign_url_or_install_script(){
        let bad=r#"{"lockfileVersion":3,"packages":{"node_modules/pkg":{"resolved":"https://evil.invalid/x","integrity":"sha512-invalid"}}}"#;
        assert!(locked_packages(bad,"linux","x86_64").is_err());
        let script=r#"{"lockfileVersion":3,"packages":{"node_modules/pkg":{"hasInstallScript":true,"resolved":"https://registry.npmjs.org/pkg/-/pkg.tgz","integrity":"sha512-invalid"}}}"#;
        assert!(locked_packages(script,"linux","x86_64").is_err());
    }
    #[test]
    fn zip_traversal_is_denied_and_cancellation_interrupts_extraction(){
        let td=tempfile::tempdir().unwrap();let archive=td.path().join("test.zip");
        let mut z=zip::ZipWriter::new(File::create(&archive).unwrap());
        let o=zip::write::SimpleFileOptions::default();
        z.start_file("../escaped",o).unwrap();z.write_all(b"unsafe").unwrap();z.finish().unwrap();
        let target=td.path().join("stage");fs::create_dir(&target).unwrap();
        let cancel=AtomicBool::new(false);
        assert!(extract(&archive,Format::Zip,&target,ExtractMode::Tree{strip_package:false},&cancel,&mut ExtractBudget::default()).is_err());
        assert!(!td.path().join("escaped").exists());
        cancel.store(true,Ordering::Relaxed);
        assert!(extract(&archive,Format::Zip,&target,ExtractMode::Tree{strip_package:false},&cancel,&mut ExtractBudget::default()).is_err());
    }
    #[test]
    fn tar_special_entry_is_denied(){
        let td=tempfile::tempdir().unwrap();let archive=td.path().join("test.tgz");
        let writer=flate2::write::GzEncoder::new(File::create(&archive).unwrap(),flate2::Compression::default());
        let mut t=tar::Builder::new(writer);
        let mut h=tar::Header::new_gnu();h.set_mode(0o777);h.set_size(0);h.set_entry_type(tar::EntryType::Symlink);h.set_link_name("../escape").unwrap();h.set_cksum();
        t.append_data(&mut h,"bad",std::io::empty()).unwrap();
        t.into_inner().unwrap().finish().unwrap();
        let target=td.path().join("stage");fs::create_dir(&target).unwrap();
        assert!(extract(&archive,Format::Tar,&target,ExtractMode::Tree{strip_package:false},&AtomicBool::new(false),&mut ExtractBudget::default()).is_err());
        assert!(!target.join("bad").exists());
    }
    fn mock_slot(root:&Path,version:&str,data:&[u8]) {
        let slot=root.join("opencode").join("versions").join(version);fs::create_dir_all(&slot).unwrap();
        let program=if cfg!(windows){"opencode.exe"}else{"opencode"};
        fs::write(slot.join(program),data).unwrap();
        let files=collect_files(&slot,&AtomicBool::new(false)).unwrap();
        let r=Receipt{schema:2,kind:"opencode".into(),version:version.into(),pin_sha256:"a".repeat(64),program:program.into(),entry:None,args:vec!["acp".into()],files};
        atomic_json(&r,&slot.join("receipt.json")).unwrap();
    }
    #[test]
    fn same_version_slot_must_match_current_release_pin(){
        let td=tempfile::tempdir().unwrap();
        let plan=plan_install(AgentKind::OpenCode).unwrap_or_else(|_|{
            let (os,arch)=os_arch().unwrap();pinned_plan(AgentKind::OpenCode,os,arch).unwrap()
        });
        mock_slot(td.path(),plan.version(),b"fake receipt, wrong pin");
        assert!(verify_slot(td.path(),AgentKind::OpenCode,plan.version(),&AtomicBool::new(false)).is_err());
    }
    #[test]
    fn activation_is_explicit_and_atomic_and_integrity_is_checked(){
        let td=tempfile::tempdir().unwrap();
        assert!(active_install(td.path(),AgentKind::OpenCode).unwrap().is_none());
        mock_slot(td.path(),"1.0.0",b"first");mock_slot(td.path(),"2.0.0",b"second");
        assert!(activate_version(td.path(),AgentKind::OpenCode,"1.0.0",false).is_err());
        let first=activate_version(td.path(),AgentKind::OpenCode,"1.0.0",true).unwrap();
        assert_eq!(first.version,"1.0.0");
        let second=activate_version(td.path(),AgentKind::OpenCode,"2.0.0",true).unwrap();
        assert_eq!(active_install(td.path(),AgentKind::OpenCode).unwrap().unwrap(),second);
        fs::write(&first.program,b"modified").unwrap();
        assert!(activate_version(td.path(),AgentKind::OpenCode,"1.0.0",true).is_err());
        assert_eq!(active_install(td.path(),AgentKind::OpenCode).unwrap().unwrap(),second);
        assert!(activate_version(td.path(),AgentKind::OpenCode,"../other",true).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn dangling_lock_symlink_cannot_create_unapproved_target(){
        let td=tempfile::tempdir().unwrap();
        let parent=td.path().join("opencode");fs::create_dir_all(&parent).unwrap();
        let outside=td.path().join("unapproved");
        std::os::unix::fs::symlink(&outside,parent.join("install.lock")).unwrap();
        assert!(lock_for_install(td.path(),AgentKind::OpenCode).is_err());
        assert!(!outside.exists());
    }
    #[test]
    fn cancelled_or_unapproved_install_does_not_touch_disk(){
        let td=tempfile::tempdir().unwrap();let root=td.path().join("never-created");
        let (os,arch)=os_arch().unwrap();
        let p=pinned_plan(AgentKind::OpenCode,os,arch).unwrap();
        assert!(install(&root,&p,false,&AtomicBool::new(false),|_|{}).is_err());
        assert!(install(&root,&p,true,&AtomicBool::new(true),|_|{}).is_err());
        assert!(!root.exists());
    }
    #[test]
    #[ignore = "initialize an explicitly provisioned official managed slot without any login/session/prompt"]
    fn official_installed_acp_initialize(){
        let root=PathBuf::from(std::env::var_os("LITSHOP_TEST_INSTALLED_ROOT").expect("explicit installed slot root"));
        let kind=match std::env::var("LITSHOP_TEST_AGENT").as_deref(){
            Ok("codex")=>AgentKind::Codex,Ok("gemini")=>AgentKind::Gemini,Ok("antigravity")=>AgentKind::Antigravity,
            _=>AgentKind::OpenCode,
        };
        let agent=active_install(&root,kind).unwrap().expect("managed slot verified");
        let mut cfg=crate::acp::AcpConfig::new(agent.program,agent.args);
        cfg.timeout=Duration::from_secs(25);
        cfg.trusted_external_process=true;
        let mut client=crate::acp::AcpClient::spawn(cfg).unwrap();
        let result=client.initialize().unwrap();
        assert_eq!(result["protocolVersion"],serde_json::json!(1));
        eprintln!("actual {} ACP initialize: protocolVersion={}",kind.id(),result["protocolVersion"]);
    }
    #[test]
    #[ignore = "downloads official pinned artifacts and verifies extraction; not normal unit suite"]
    fn official_release_install_and_reopen(){
        // This opt-in test requires no login or model call. It verifies an
        // actual distribution from the same pins used in the UI.
        let kind=match std::env::var("LITSHOP_TEST_AGENT").as_deref(){
            Ok("antigravity")=>AgentKind::Antigravity,
            Ok("codex")=>AgentKind::Codex,
            Ok("gemini")=>AgentKind::Gemini,
            _=>AgentKind::OpenCode,
        };
        let (os,arch)=os_arch().unwrap();
        let plan=pinned_plan(kind,os,arch).unwrap();
        let td=tempfile::tempdir().unwrap();
        let cancel=AtomicBool::new(false);
        let route=if std::env::var_os("LITSHOP_TEST_USE_SYSTEM_PROXY").is_some(){
            litshop_network::ResolvedRoute::from_route(&litshop_network::ProxyRoute::System).unwrap()
        }else{litshop_network::ResolvedRoute::direct()};
        let a=install_with_route(td.path(),&plan,&route,&cancel,&mut |_|{}).unwrap();
        assert_eq!(a.version,plan.version());
        assert_eq!(a,active_install(td.path(),kind).unwrap().unwrap());
        assert!(a.program.is_file());
        // On Linux the direct launcher must run without shell script.
        #[cfg(target_os="linux")] {
            use std::{process::{Command,Stdio},thread,time::Instant};
            let mut cmd=Command::new(&a.program);
            if plan.entry.is_some(){cmd.arg(&a.args[0]);}
            let mut child=cmd.arg("--version").current_dir(td.path()).env_clear().env("HOME",td.path()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            let start=Instant::now();
            loop{if let Some(status)=child.try_wait().unwrap(){assert!(status.success(),"managed version command failed: {status}");break}
                if start.elapsed()>Duration::from_secs(15){let _=child.kill();let _=child.wait();panic!("managed version command timed out")}
                thread::sleep(Duration::from_millis(50));}
        }
        eprintln!("verified actual official managed {} {}",kind.id(),a.version);
    }
}
