//! Optional host-owned LayerFS 2.0.1 immutable snapshot storage. This is NOT
//! an execution adapter, mount manager, MCP server, or authorization provider.
//! Every operation has fixed arguments, no shell, and a private ordinary-tree
//! staging boundary. The caller retains the canonical research workspace.
use anyhow::{anyhow, ensure, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest,Sha256};
use std::{ffi::OsString,fs,io::Read,path::{Path,PathBuf},process::{Command,Stdio,ExitStatus},sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
use crate::workspace_snapshots::{SnapshotBackend,SnapshotManifest,SnapshotVersion,validate_manifest,manifest_digest,verify_materialized_tree};

pub const VERSION:&str="2.0.1";
pub const RELEASE_COMMIT_PREFIX:&str="55f2f59";
pub const WSL_INSTALL_URL:&str="https://learn.microsoft.com/windows/wsl/install";
pub const INSTALL_GUIDE_URL:&str="https://github.com/Ephemeral-AI-Lab/layerfs/blob/v2.0.1/docs/install/README.md";
pub const BACKEND_ID:&str="layerfs";
const STORE_DEFAULT:&str="litshop-snapshots";
const MAX_OUTPUT:usize=4*1024*1024;
const MAX_ERR:usize=64*1024;
const PROBE_TIMEOUT:Duration=Duration::from_secs(12);
const COPY_TIMEOUT:Duration=Duration::from_secs(3600);

/// Only explicitly owner-selected local executable / WSL distro, never Agent
/// input. This configuration remains in private device settings.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="adapter",rename_all="snake_case",deny_unknown_fields)]
pub enum Candidate{
    Native{executable:PathBuf},
    Wsl{distro:String,executable:String,linux_home:String},
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Probe{pub version:String,pub commit:String,pub adapter:&'static str,pub fingerprint:String}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum WslStatus{NotWindows,Missing,NeedsRestart,NoWsl2Distribution,Ready(Vec<String>),CheckFailed}

fn check_guard(guard:&dyn Fn()->bool)->Result<()>{ensure!(guard(),"Snapshot operation cancelled");Ok(())}
fn safe_name(s:&str)->bool{!s.is_empty()&&s.len()<=63&&s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)&&s.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)&&s.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'_'|b'-'|b'.'))&&!matches!(s,"con"|"prn"|"aux"|"nul")}
fn safe_distro(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'.'))}
fn full_commit(s:&str)->bool{s.len()==66&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn guest_path(path:&str)->bool{path.starts_with('/')&&path.len()<4096&&!path.contains(['\0','\r','\n','\\'])&&path.split('/').skip(1).all(|s|!s.is_empty()&&s!="."&&s!="..")}
fn guest_private_root(path:&str)->bool{guest_path(path)&&path.starts_with("/home/")&&path.split('/').count()>=4}
fn path_text(path:&Path)->Result<String>{let s=path.to_str().ok_or_else(||anyhow!("LayerFS requires Unicode paths"))?;ensure!(path.is_absolute()&&!s.contains(['\0','\r','\n'])&&s.len()<4096,"Invalid snapshot path");Ok(s.into())}

struct ProcessAnswer{status:ExitStatus,out:Vec<u8>,err:Vec<u8>}
fn drain<R:Read+Send+'static>(mut reader:R,limit:usize,overflow:Arc<AtomicBool>)->mpsc::Receiver<std::io::Result<Vec<u8>>>{
    let(tx,rx)=mpsc::sync_channel(1);
    thread::spawn(move||{let mut output=Vec::new();let mut buf=[0u8;8192];let result=(||{
        loop{let n=reader.read(&mut buf)?;if n==0{break}let take=n.min(limit.saturating_sub(output.len()));output.extend_from_slice(&buf[..take]);if take!=n{overflow.store(true,Ordering::Release);}}
        Ok(output)
    })();let _=tx.send(result);});rx
}
fn run(mut command:Command,timeout:Duration,guard:&dyn Fn()->bool)->Result<ProcessAnswer>{
    check_guard(guard)?;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]{use std::os::windows::process::CommandExt;command.creation_flags(0x08000000);}
    let mut child=command.spawn().map_err(|_|anyhow!("Unable to start the selected LayerFS component"))?;
    let overflow=Arc::new(AtomicBool::new(false));
    let out=drain(child.stdout.take().ok_or_else(||anyhow!("LayerFS output unavailable"))?,MAX_OUTPUT,overflow.clone());
    let err=drain(child.stderr.take().ok_or_else(||anyhow!("LayerFS output unavailable"))?,MAX_ERR,overflow.clone());
    let deadline=Instant::now()+timeout;
    let status=loop{
        if !guard()||Instant::now()>=deadline||overflow.load(Ordering::Acquire){
            let _=child.kill();let _=child.wait();bail!("LayerFS operation interrupted or exceeded its bound; outcome may be uncertain. Inspect its state before retrying");
        }
        match child.try_wait(){Ok(Some(status))=>break status,Ok(None)=>thread::sleep(Duration::from_millis(20)),Err(_)=>{let _=child.kill();let _=child.wait();bail!("LayerFS outcome uncertain")}}
    };
    // A guest process can keep a pipe open after its launcher exits. Do not
    // wait indefinitely or turn a lost response into success or a blind retry.
    let out=out.recv_timeout(Duration::from_secs(2)).map_err(|_|anyhow!("LayerFS output incomplete"))?.map_err(|_|anyhow!("LayerFS output unavailable"))?;
    let err=err.recv_timeout(Duration::from_secs(2)).map_err(|_|anyhow!("LayerFS output incomplete"))?.map_err(|_|anyhow!("LayerFS output unavailable"))?;
    ensure!(!overflow.load(Ordering::Acquire),"LayerFS output exceeded the response bound");check_guard(guard)?;Ok(ProcessAnswer{status,out,err})
}
#[cfg(windows)]
fn wsl_program()->Result<PathBuf>{
    // Use the system executable, not PATH or a project-local executable.
    let root=std::env::var_os("SystemRoot").map(PathBuf::from).ok_or_else(||anyhow!("Windows system folder unavailable"))?;
    ensure!(root.is_absolute(),"Windows system directory unavailable");
    let path=root.join("System32").join("wsl.exe");ensure!(path.is_file(),"WSL component missing");Ok(path)
}
#[cfg(windows)]
fn wsl_command()->Result<Command>{let mut c=Command::new(wsl_program()?);c.env_clear();c.env("SystemRoot",std::env::var_os("SystemRoot").ok_or_else(||anyhow!("Windows system folder unavailable"))?);Ok(c)}
#[cfg(any(windows,test))]
fn decode_wsl(bytes:&[u8])->Result<String>{
    if bytes.starts_with(&[0xff,0xfe])||bytes.iter().skip(1).step_by(2).take(128).filter(|b|**b==0).count()>4{
        let bytes=bytes.strip_prefix(&[0xff,0xfe]).unwrap_or(bytes);ensure!(bytes.len()%2==0,"Invalid WSL response");
        let units=bytes.chunks_exact(2).map(|b|u16::from_le_bytes([b[0],b[1]])).collect::<Vec<_>>();
        Ok(String::from_utf16(&units).map_err(|_|anyhow!("Invalid WSL response"))?)
    }else{Ok(String::from_utf8(bytes.to_vec()).map_err(|_|anyhow!("Invalid WSL response"))?)}
}
#[cfg(any(windows,test))]
fn parse_wsl_list(bytes:&[u8])->Result<Vec<String>>{
    let text=decode_wsl(bytes)?;let mut names=Vec::new();
    for line in text.lines().take(1024){let line=line.trim().trim_start_matches('*').trim();let fields=line.split_whitespace().collect::<Vec<_>>();
        if fields.len()>=3&&fields.last()==Some(&"2")&&safe_distro(fields[0])&&fields.len()==3&&!names.iter().any(|n|n==fields[0]){names.push(fields[0].to_owned())}
    }Ok(names)
}
#[cfg(windows)]
pub fn probe_wsl()->WslStatus{
    let mut command=match wsl_command(){Ok(c)=>c,Err(_)=>return WslStatus::Missing};command.args(["--list","--verbose"]);
    match run(command,PROBE_TIMEOUT,&||true){
        Ok(a) if a.status.success()=>match parse_wsl_list(&a.out){Ok(n) if !n.is_empty()=>WslStatus::Ready(n),Ok(_)=>WslStatus::NoWsl2Distribution,Err(_)=>WslStatus::CheckFailed},
        Ok(a) if matches!(a.status.code(),Some(3010)|Some(1641))=>WslStatus::NeedsRestart,
        Ok(a) if matches!(a.status.code().map(|n|n as u32),Some(0x8007019e)|Some(0x80370102))=>WslStatus::Missing,
        _=>WslStatus::CheckFailed,
    }
}
#[cfg(not(windows))]
pub fn probe_wsl()->WslStatus{WslStatus::NotWindows}

fn sha_file(path:&Path)->Result<String>{
    let mut file=fs::File::open(path).map_err(|_|anyhow!("Selected LayerFS executable unavailable"))?;let meta=file.metadata()?;
    ensure!(meta.is_file()&&meta.len()<=256*1024*1024,"LayerFS executable invalid or too large");let mut h=Sha256::new();let mut buf=[0u8;64*1024];let mut n=0u64;
    loop{let k=file.read(&mut buf)?;if k==0{break}n+=k as u64;ensure!(n<=meta.len(),"LayerFS executable changed");h.update(&buf[..k]);}
    ensure!(n==meta.len()&&file.metadata()?.len()==n,"LayerFS executable changed");Ok(format!("{:x}",h.finalize()))
}
#[derive(Clone)]
struct Launcher{candidate:Candidate,binary_fingerprint:String,native_home:Option<PathBuf>}
impl Launcher{
    fn select(candidate:&Candidate)->Result<Self>{match candidate{
        Candidate::Native{executable}=>{
            ensure!(cfg!(any(target_os="linux",target_os="macos")),"LayerFS has no native Windows backend; select WSL2");
            ensure!(executable.is_absolute(),"Select an absolute LayerFS executable");
            let executable=fs::canonicalize(executable).map_err(|_|anyhow!("LayerFS executable unavailable"))?;
            let binary_fingerprint=sha_file(&executable)?;
            #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;ensure!(fs::metadata(&executable)?.permissions().mode()&0o022==0,"LayerFS executable is writable by other users");}
            Ok(Self{candidate:Candidate::Native{executable},binary_fingerprint,native_home:None})
        }
        Candidate::Wsl{distro,executable,linux_home}=>{
            ensure!(safe_distro(distro)&&guest_path(executable)&&guest_private_root(linux_home),"Select a WSL2 distribution, absolute guest executable, and dedicated Linux home directory");
            ensure!(matches!(probe_wsl(),WslStatus::Ready(names) if names.contains(distro)),"The selected WSL2 distribution is not available");
            let mut result=Self{candidate:candidate.clone(),binary_fingerprint:String::new(),native_home:None};
            result.check_guest_root()?;result.binary_fingerprint=result.guest_sha()?;Ok(result)
        }
    }}
    #[cfg(windows)]fn guest_base(&self)->Result<Command>{
        let Candidate::Wsl{distro,..}=&self.candidate else{bail!("WSL adapter required")};
        let mut c=wsl_command()?;c.args(["--distribution",distro,"--exec","/usr/bin/env","-i","PATH=/usr/bin:/bin","LC_ALL=C","NO_COLOR=1"]);Ok(c)
    }
    #[cfg(not(windows))]fn guest_base(&self)->Result<Command>{bail!("WSL2 only runs on Windows")}
    fn guest_output(&self,program:&str,args:&[&str])->Result<Vec<u8>>{
        // Only called with hard-coded system programs and typed reviewed
        // arguments; this function is not exported to tools or UI.
        let mut c=self.guest_base()?;c.arg(program).args(args);
        let ans=run(c,PROBE_TIMEOUT,&||true)?;ensure!(ans.status.success(),"WSL2 path or owner could not be verified");Ok(ans.out)
    }
    fn check_guest_root(&self)->Result<()> {
        let Candidate::Wsl{linux_home,..}=&self.candidate else{return Ok(())};
        let uid=self.guest_output("/usr/bin/id",&["-u"])?;
        let uid=std::str::from_utf8(&uid).map_err(|_|anyhow!("WSL owner unavailable"))?.trim().parse::<u32>().map_err(|_|anyhow!("WSL owner unavailable"))?;
        ensure!(uid!=0,"The selected WSL2 distribution must use an ordinary Linux user");
        let actual=self.guest_output("/usr/bin/realpath",&["-m","--",linux_home])?;
        ensure!(std::str::from_utf8(&actual).is_ok_and(|s|s.trim_end_matches(['\r','\n'])==linux_home),"WSL LayerFS home is redirected");
        // LayerFS itself enforces a private owner-only local ext4/xfs/btrfs
        // Store. No permission changes, create/adopt, or root escalation here.
        Ok(())
    }
    fn verify_wsl_parent(&self,local:&Path)->Result<()> {
        let Candidate::Wsl{..}=&self.candidate else{return Ok(())};
        let parent=local.parent().ok_or_else(||anyhow!("Private staging parent unavailable"))?;
        let parent=ordinary_dir(parent)?;
        // Prove the host and guest views refer to the *same* reviewed stage
        // parent before disclosing any staged content or requesting export.
        // The nonce is outside the snapshot tree, never part of its manifest.
        // On a non-default DrvFs mapping this fails before import/export.
        let mut marker=tempfile::Builder::new().prefix(".litshop-wsl-stage-").tempfile_in(parent)?;
        let nonce=uuid::Uuid::new_v4().to_string();use std::io::Write;
        marker.write_all(nonce.as_bytes())?;marker.as_file().sync_all()?;
        let path=self.backend_path(marker.path())?;
        let data=self.guest_output("/usr/bin/cat",&["--",&path])?;
        ensure!(data==nonce.as_bytes(),"WSL2 staging path does not match the reviewed local directory");
        // The marker remains solely in this owned temporary file and drops.
        Ok(())
    }
    fn guest_sha(&self)->Result<String>{
        let Candidate::Wsl{executable,..}=&self.candidate else{bail!("WSL adapter required")};
        let mut c=self.guest_base()?;c.args(["/usr/bin/sha256sum","--",executable]);let ans=run(c,PROBE_TIMEOUT,&||true)?;
        ensure!(ans.status.success(),"WSL LayerFS executable unavailable");let text=std::str::from_utf8(&ans.out).map_err(|_|anyhow!("LayerFS executable digest unavailable"))?;
        let hash=text.split_whitespace().next().unwrap_or_default();ensure!(hash.len()==64&&hash.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),"Invalid LayerFS executable digest");Ok(hash.into())
    }
    fn check_binary(&self)->Result<()>{let hash=match &self.candidate{Candidate::Native{executable}=>sha_file(executable)?,Candidate::Wsl{..}=>self.guest_sha()?};ensure!(hash==self.binary_fingerprint,"LayerFS executable changed; review its version again");Ok(())}
    fn command(&self)->Result<Command>{
        match &self.candidate{
            Candidate::Native{executable}=>{
                let mut c=Command::new(executable);c.env_clear().env("PATH","/usr/bin:/bin").env("NO_COLOR","1").env("LC_ALL","C").env("LAYERFS_CALLER","litshop");
                if let Some(root)=&self.native_home{c.env("LAYERFS_ROOT",root).env("HOME",root);c.current_dir(root.parent().ok_or_else(||anyhow!("Private LayerFS home unavailable"))?);}
                else{c.current_dir("/");}Ok(c)
            }
            Candidate::Wsl{executable,linux_home,..}=>{
                let mut c=self.guest_base()?;c.arg(format!("LAYERFS_ROOT={linux_home}")).arg(format!("HOME={linux_home}")).arg("LAYERFS_CALLER=litshop").arg(executable);Ok(c)
            }
        }
    }
    fn probe(&self)->Result<Probe>{
        self.check_binary()?;let mut c=self.command()?;c.args(["--version","--json"]);let ans=run(c,PROBE_TIMEOUT,&||true)?;let version=json_success(ans)?;
        ensure!(version["version"]==VERSION&&version["dirty"]==false,"LayerFS version unsupported; select release 2.0.1");
        let commit=version["commit"].as_str().filter(|s|s.len()>=7&&s.len()<=64&&s.starts_with(RELEASE_COMMIT_PREFIX)&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))).ok_or_else(||anyhow!("LayerFS release identity could not be verified"))?;
        let mut c=self.command()?;c.args(["help","--json"]);let help=json_success(run(c,PROBE_TIMEOUT,&||true)?)?;
        let calls=help["calls"].as_array().ok_or_else(||anyhow!("LayerFS CLI call table unavailable"))?;
        for(family,call)in [("home","get"),("home","init"),("store","get"),("store","create"),("project","init"),("project","export"),("commit","get")]{ensure!(calls.iter().any(|v|v["family"]==family&&v["call"]==call),"Required LayerFS CLI capability missing");}
        let exporter=calls.iter().find(|v|v["family"]=="project"&&v["call"]=="export").ok_or_else(||anyhow!("LayerFS export unavailable"))?;
        ensure!(exporter["options"].as_array().is_some_and(|xs|["at","branch"].iter().all(|name|xs.iter().any(|v|v["name"]==*name))),"LayerFS immutable export capability missing");
        Ok(Probe{version:VERSION.into(),commit:commit.into(),adapter:if matches!(self.candidate,Candidate::Wsl{..}){"wsl2"}else{"native"},fingerprint:self.binary_fingerprint.clone()})
    }
    fn backend_path(&self,local:&Path)->Result<String>{
        let path=path_text(local)?;match &self.candidate{Candidate::Native{..}=>Ok(path),Candidate::Wsl{..}=>windows_stage_path(&path)}
    }
}
pub fn probe(candidate:&Candidate)->Result<Probe>{Launcher::select(candidate)?.probe()}
fn windows_stage_path(raw:&str)->Result<String>{
    // DrvFs default per-drive path: no UNC, named pipe, device name, relative
    // path, ADS or mount crossover. Non-default WSL automount roots fail via
    // the full materialized-manifest gate rather than a guessed fallback.
    let raw=raw.strip_prefix("\\\\?\\").unwrap_or(raw);
    let bytes=raw.as_bytes();ensure!(bytes.len()>3&&bytes[0].is_ascii_alphabetic()&&bytes[1]==b':'&&matches!(bytes[2],b'\\'|b'/'),"WSL snapshot staging requires an ordinary local drive");
    let tail=raw[3..].replace('\\',"/");ensure!(tail.split('/').all(|c|!c.is_empty()&&c!="."&&c!=".."&&!c.contains([':', '\0','\r','\n'])),"Invalid WSL stage path");
    Ok(format!("/mnt/{}/{}",(bytes[0]as char).to_ascii_lowercase(),tail))
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]enum Refusal{NotFound,Other}
fn json_success(ans:ProcessAnswer)->Result<Value>{
    ensure!(ans.status.success(),"LayerFS command refused or outcome uncertain; inspect the local backend");
    let v:Value=serde_json::from_slice(&ans.out).map_err(|_|anyhow!("Invalid LayerFS response"))?;ensure!(v.is_object()&&v.get("error").is_none(),"LayerFS refused the operation");Ok(v)
}
fn json_reply(ans:ProcessAnswer)->Result<std::result::Result<Value,Refusal>>{
    if ans.status.success(){return json_success(ans).map(Ok)}
    // Only a definitive typed NotFound is an eligible initialization result.
    // Never retry Unknown/Unresolved/Stopped or arbitrary stderr as a command.
    if ans.status.code()==Some(125){
        if let Ok(v)=serde_json::from_slice::<Value>(&ans.err).or_else(|_|serde_json::from_slice::<Value>(&ans.out)){
            if v["error"]=="NotFound"&&v["attempted"].as_bool()!=Some(true){return Ok(Err(Refusal::NotFound));}
        }
    }Ok(Err(Refusal::Other))
}

#[derive(Clone,Copy)]enum Call<'a>{HomeGet,HomeInit,StoreGet(&'a str),StoreCreate(&'a str),ProjectInit(&'a str,&'a str),CommitGet(&'a str,&'a str),ProjectExport(&'a str,&'a str,&'a str)}
impl Call<'_>{
    fn argv(self)->Vec<OsString>{let args:Vec<&str>=match self{
        Self::HomeGet=>vec!["home","get","--with","tree","--detail","--json"],Self::HomeInit=>vec!["home","init","--detail","--json"],
        Self::StoreGet(store)=>vec!["store","get",store,"--detail","--json"],Self::StoreCreate(store)=>vec!["store","create",store,"--detail","--json"],
        Self::ProjectInit(project,path)=>vec!["project","init",project,path,"--timeout","3600000","--detail","--json"],
        Self::CommitGet(project,commit)=>vec!["commit","get",project,commit,"--branch","main","--detail","--json"],
        Self::ProjectExport(project,path,commit)=>vec!["project","export",project,path,"--branch","main","--at",commit,"--detail","--json"],
    };args.into_iter().map(OsString::from).collect()}
}
fn ordinary_dir(path:&Path)->Result<PathBuf>{
    let meta=fs::symlink_metadata(path).map_err(|_|anyhow!("Private snapshot stage unavailable"))?;
    ensure!(meta.is_dir()&&!meta.file_type().is_symlink(),"Snapshot stage must be an ordinary directory");
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(meta.file_attributes()&0x400==0,"Snapshot stage is a reparse point");}
    fs::canonicalize(path).map_err(|_|anyhow!("Snapshot stage unavailable"))
}
fn canonical_absent(path:&Path)->Result<PathBuf>{
    ensure!(path.is_absolute()&&matches!(fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound),"Destination must be absent");
    let parent=ordinary_dir(path.parent().ok_or_else(||anyhow!("Snapshot destination parent missing"))?)?;
    let name=path.file_name().ok_or_else(||anyhow!("Snapshot destination missing"))?;let target=parent.join(name);
    ensure!(matches!(fs::symlink_metadata(&target),Err(e) if e.kind()==std::io::ErrorKind::NotFound),"Destination changed");Ok(target)
}
fn private_native_home(path:&Path)->Result<PathBuf>{
    ensure!(path.is_absolute(),"Select a dedicated private LayerFS directory");
    let canonical=if path.exists(){ordinary_dir(path)?}else{canonical_absent(path)?};
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;let parent=canonical.parent().ok_or_else(||anyhow!("Private home parent missing"))?;
        let m=fs::metadata(parent)?;ensure!(m.uid()==unsafe{libc::geteuid()}&&m.mode()&0o022==0,"LayerFS private root parent must be controlled by its owner");
        if canonical.exists(){let m=fs::metadata(&canonical)?;ensure!(m.uid()==unsafe{libc::geteuid()}&&m.mode()&0o077==0,"LayerFS private root is not owner-only");}}
    Ok(canonical)
}

/// Each saved version has its own LayerFS project and immutable initial Commit.
/// No merge/modify/delete of previous versions; Litshop owns version lineage.
/// A private Store may deduplicate content, but no storage reduction is claimed.
pub struct Engine{launcher:Launcher,store:String}
impl Engine{
    /// No initialization or network/mount/execution side effects. The owner
    /// explicitly chooses this optional backend; only admit(true) provisions.
    pub fn new(candidate:&Candidate,native_home:PathBuf,store:&str)->Result<Self>{
        ensure!(safe_name(store),"Invalid private LayerFS Store name");let mut launcher=Launcher::select(candidate)?;launcher.probe()?;
        if matches!(launcher.candidate,Candidate::Native{..}){launcher.native_home=Some(private_native_home(&native_home)?);}
        Ok(Self{launcher,store:store.into()})
    }
    pub fn private_default(candidate:&Candidate,native_home:PathBuf)->Result<Self>{Self::new(candidate,native_home,STORE_DEFAULT)}
    /// Actual private storage admission, not a model/tool authorization.
    /// Provision is only true on an explicit owner Apply action.
    pub fn admit(&self,provision:bool,guard:&dyn Fn()->bool)->Result<()>{self.store(provision,guard)}
    pub fn binary_fingerprint(&self)->&str{&self.launcher.binary_fingerprint}
    fn run(&self,call:Call<'_>,guard:&dyn Fn()->bool)->Result<std::result::Result<Value,Refusal>>{
        check_guard(guard)?;self.launcher.check_binary()?;self.launcher.check_guest_root()?;
        if let Some(home)=&self.launcher.native_home{ensure!(private_native_home(home)?==*home,"LayerFS private root changed");}
        let mut c=self.launcher.command()?;c.args(call.argv());json_reply(run(c,COPY_TIMEOUT,guard)?)
    }
    fn require(&self,call:Call<'_>,guard:&dyn Fn()->bool)->Result<Value>{self.run(call,guard)?.map_err(|_|anyhow!("LayerFS call refused or outcome uncertain; inspect backend before retrying"))}
    fn reported_home(&self,home:&Value)->Result<()> {
        let actual=home["home"].as_str().ok_or_else(||anyhow!("LayerFS home identity unavailable"))?;
        let expected=match &self.launcher.candidate{Candidate::Native{..}=>self.launcher.native_home.as_ref().and_then(|p|p.to_str()).ok_or_else(||anyhow!("LayerFS private root unavailable"))?,Candidate::Wsl{linux_home,..}=>linux_home.as_str()};
        ensure!(actual==expected||actual==format!("{expected}/home"),"LayerFS private home binding changed");Ok(())
    }
    fn store(&self,provision:bool,guard:&dyn Fn()->bool)->Result<()>{
        let mut home=self.require(Call::HomeGet,guard)?;
        self.reported_home(&home)?;ensure!(home["version"]==VERSION,"LayerFS home version changed");
        if home["state"]!="ready"{
            ensure!(provision&&home["state"]=="broken"&&home["reason"]=="missing","LayerFS home is not ready; cannot restore or repair automatically");
            let value=self.require(Call::HomeInit,guard)?;self.reported_home(&value)?;
            ensure!(value["outcome"]=="created"||value["outcome"]=="unchanged","LayerFS home initialization unverified");
            home=self.require(Call::HomeGet,guard)?;self.reported_home(&home)?;
        }
        ensure!(home["state"]=="ready"&&home["version"]==VERSION,"LayerFS home is not ready");
        let machine=if matches!(self.launcher.candidate,Candidate::Wsl{..})||cfg!(target_os="linux"){"linux-host"}else{"macos-host"};
        // home.get --with tree reads records only (no connection or worker).
        // Refuse foreign stores *before* store.get or project dispatch.
        let tree=&home["tree"];let top=tree["stores"].as_array().ok_or_else(||anyhow!("LayerFS Store inventory unavailable"))?;
        ensure!(!top.iter().any(|s|s["store"]==self.store),"Remote LayerFS Stores are unsupported");
        let machines=tree["machines"].as_array().ok_or_else(||anyhow!("LayerFS host inventory unavailable"))?;
        let mut found=0;
        for row in machines{let stores=match row.get("stores"){None|Some(Value::Null)=>continue,Some(Value::Array(a))=>a,_=>bail!("Invalid LayerFS Store inventory")};
            for item in stores.iter().filter(|s|s["store"]==self.store){ensure!(row["machine"]==machine&&item["engine"]=="sqlite","Remote LayerFS Stores are unsupported");found+=1;}
        }
        ensure!(found<=1,"Ambiguous LayerFS Store identity");
        if found==0{ensure!(provision,"Private LayerFS Store unavailable; no automatic reconstruction");
            let v=self.require(Call::StoreCreate(&self.store),guard)?;ensure!(v["ok"]==true&&v["engine"]=="sqlite"&&v["store"]==self.store&&v["machine"]==machine,"LayerFS Store creation unverified");}
        let store=self.require(Call::StoreGet(&self.store),guard)?;
        ensure!(store["engine"]=="sqlite"&&store["state"]=="ready"&&store["machine"]==machine,"LayerFS Store must be local SQLite; no remote or machine-managed Store accepted");Ok(())
    }
    fn project(&self,m:&SnapshotManifest)->String{format!("{}/s{}",self.store,m.snapshot_id.simple())}
    fn distinct_from_home(&self,path:&Path)->Result<()>{if let Some(home)=&self.launcher.native_home{ensure!(!path.starts_with(home)&&!home.starts_with(path),"Snapshot stage overlaps LayerFS private storage");}Ok(())}
    fn commit(&self,project:&str,commit:&str,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(full_commit(commit),"LayerFS returned an invalid full Commit identity");
        let v=self.require(Call::CommitGet(project,commit),guard)?;ensure!(v["commit"]==commit&&v["via"]=="init"&&v["branch"]=="main","LayerFS initial Commit identity unverified");Ok(())
    }
    fn export(&self,manifest:&SnapshotManifest,project:&str,commit:&str,destination:&Path,guard:&dyn Fn()->bool)->Result<()>{
        let dest=canonical_absent(destination)?;self.distinct_from_home(&dest)?;self.launcher.verify_wsl_parent(&dest)?;let p=self.launcher.backend_path(&dest)?;
        let v=self.require(Call::ProjectExport(project,&p,commit),guard)?;
        ensure!(v["commit"]==commit&&v["symlink_count"]==0,"LayerFS export identity or file types unverified");
        verify_materialized_tree(manifest,&dest,guard)?;check_guard(guard)
    }
}
impl SnapshotBackend for Engine{
    fn backend_id(&self)->&'static str{BACKEND_ID}
    fn private_storage_path(&self)->Option<&Path>{self.launcher.native_home.as_deref()}
    fn save(&mut self,manifest:&SnapshotManifest,staged_tree:&Path,guard:&dyn Fn()->bool)->Result<String>{
        validate_manifest(manifest)?;let stage=ordinary_dir(staged_tree)?;self.distinct_from_home(&stage)?;
        verify_materialized_tree(manifest,&stage,guard)?;self.launcher.verify_wsl_parent(&stage)?;self.store(false,guard)?;
        let path=self.launcher.backend_path(&stage)?;let project=self.project(manifest);
        let v=self.require(Call::ProjectInit(&project,&path),guard)?;
        // Init can converge on an existing project: do not silently accept it
        // as a new snapshot. No force, adopt, deleting or modifying history.
        ensure!(v["outcome"]=="created"&&v["unchanged"].as_bool()!=Some(true),"LayerFS snapshot already exists or initialization outcome unverified");
        let commit=v["commit"].as_str().filter(|s|full_commit(s)).ok_or_else(||anyhow!("LayerFS Commit identity missing"))?;
        self.commit(&project,commit,guard)?;verify_materialized_tree(manifest,&stage,guard)?;
        // Prove the actual stored snapshot, not merely the input/return code.
        let verify=tempfile::Builder::new().prefix("litshop-layerfs-verify-").tempdir_in(stage.parent().ok_or_else(||anyhow!("Private staging parent unavailable"))?)?;
        self.export(manifest,&project,commit,&verify.path().join("tree"),guard)?;
        Ok(format!("lfs2:{commit}"))
    }
    fn materialize(&mut self,version:&SnapshotVersion,destination:&Path,guard:&dyn Fn()->bool)->Result<()>{
        validate_manifest(&version.manifest)?;ensure!(version.backend==BACKEND_ID&&version.manifest_sha256==manifest_digest(&version.manifest)?,"Snapshot manifest identity mismatch");
        let commit=version.handle.strip_prefix("lfs2:").filter(|s|full_commit(s)).ok_or_else(||anyhow!("Invalid LayerFS snapshot handle"))?;
        canonical_absent(destination)?;self.store(false,guard)?;let project=self.project(&version.manifest);self.commit(&project,commit,guard)?;
        self.export(&version.manifest,&project,commit,destination,guard)
    }
}

#[cfg(all(test,target_os="linux"))]
pub(crate) fn write_cli_fixture(fixture:&Path){
    use std::os::unix::fs::PermissionsExt;
        let script=r#"#!/usr/bin/python3
import json,sys,os,shutil,pathlib
args=sys.argv[1:]
commit='a'*66
root=pathlib.Path(os.environ.get('LAYERFS_ROOT','/does-not-exist'))
def answer(value): print(json.dumps(value));sys.exit(0)
def refuse(code): print(json.dumps({'error':code}),file=sys.stderr);sys.exit(125)
if args==['--version','--json']: answer({'version':'2.0.1','commit':'55f2f59abcdef','dirty':False})
if args==['help','--json']: answer({'calls':[dict(family=f,call=c,options=[{'name':'branch'},{'name':'at'}] if f=='project' and c=='export' else []) for f,c in [('home','get'),('home','init'),('store','get'),('store','create'),('project','init'),('project','export'),('commit','get')]]})
assert os.environ.get('LAYERFS_CALLER')=='litshop'
assert args[-2:]==['--detail','--json']
f,c=args[:2]
machine='linux-host' if sys.platform=='linux' else 'macos-host'
if (f,c)==('home','get'):
  stores=[{'store':'litshop-snapshots','engine':'sqlite'}] if (root/'store').exists() else []
  answer({'home':str(root),'version':'2.0.1','state':'ready' if root.exists() else 'broken','reason':'missing','tree':{'stores':[],'machines':[{'machine':machine,'stores':stores}]}})
if (f,c)==('home','init'): root.mkdir(mode=0o700); answer({'home':str(root),'outcome':'created'})
if (f,c)==('store','get'):
  if not (root/'store').exists(): refuse('NotFound')
  answer({'engine':'sqlite','state':'ready','machine':'linux-host' if sys.platform=='linux' else 'macos-host'})
if (f,c)==('store','create'): (root/'store').mkdir(mode=0o700);answer({'ok':True,'engine':'sqlite','store':args[2],'machine':machine})
project=root/'store'/args[2].split('/')[1]
if (f,c)==('project','init'):
  if project.exists(): answer({'outcome':'unchanged','unchanged':True,'commit':commit})
  assert args[4:]==['--timeout','3600000','--detail','--json']
  shutil.copytree(args[3],project);answer({'outcome':'created','unchanged':False,'commit':commit})
if (f,c)==('commit','get'):
  assert args[3:]==[commit,'--branch','main','--detail','--json']
  if not project.exists(): refuse('NotFound')
  answer({'commit':commit,'via':'init','branch':'main'})
if (f,c)==('project','export'):
  assert args[4:]==['--branch','main','--at',commit,'--detail','--json']
  shutil.copytree(project,args[3]);answer({'commit':commit,'symlink_count':0})
raise AssertionError('unexpected command')
"#;
        fs::write(fixture,script).unwrap();fs::set_permissions(fixture,fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn typed_argv_never_executes_shell_or_retired_api(){
        let commit="a".repeat(66);let argv=Call::ProjectExport("litshop/safe","/tmp/path with ; shell chars",&commit).argv();
        assert_eq!(argv.iter().map(|v|v.to_str().unwrap()).collect::<Vec<_>>(),vec!["project","export","litshop/safe","/tmp/path with ; shell chars","--branch","main","--at",commit.as_str(),"--detail","--json"]);
        assert!(!full_commit(&"a".repeat(64)));assert!(!full_commit(&"A".repeat(66)));assert!(!safe_name("--force"));
        assert!(windows_stage_path("C:\\Users\\Owner\\A b").is_ok());assert!(windows_stage_path("\\\\other\\share\\x").is_err());assert!(windows_stage_path("C:\\foo\\..\\x").is_err());
    }
    #[test]fn parses_wsl2_exact_distribution_without_install(){
        let input="  NAME               STATE           VERSION\r\n* Ubuntu-24.04       Stopped         2\r\n  Legacy             Running         1\r\n  Debian             Running         2\r\n";
        let utf16=input.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        assert_eq!(parse_wsl_list(&utf16).unwrap(),vec!["Ubuntu-24.04","Debian"]);assert_eq!(parse_wsl_list(input.as_bytes()).unwrap(),vec!["Ubuntu-24.04","Debian"]);
    }
    #[cfg(target_os="linux")]
    #[test]fn synthetic_cli_roundtrip_and_immutable_commit_pin(){
        use std::os::unix::fs::{DirBuilderExt,PermissionsExt};
        let d=tempfile::tempdir().unwrap();let fixture=d.path().join("layerfs-fixture");
        write_cli_fixture(&fixture);
        let stage=d.path().join("stage");let mut dir=fs::DirBuilder::new();dir.mode(0o700);dir.create(&stage).unwrap();dir.create(stage.join("empty")).unwrap();
        fs::write(stage.join("paper.txt"),b"research fixture").unwrap();fs::set_permissions(stage.join("paper.txt"),fs::Permissions::from_mode(0o600)).unwrap();
        // Deserialize the persisted wire contract so added optional metadata
        // fields exercise their backwards-compatible defaults.
        let manifest:SnapshotManifest=serde_json::from_value(serde_json::json!({"project_id":uuid::Uuid::new_v4(),"snapshot_id":uuid::Uuid::new_v4(),"scope":"entire_workspace","entries":[{"path":"empty","kind":{"kind":"directory"}},{"path":"paper.txt","kind":{"kind":"file","bytes":16,"sha256":format!("{:x}",Sha256::digest(b"research fixture"))}}]})).unwrap();
        let home=d.path().join("backend");let candidate=Candidate::Native{executable:fixture};let mut engine=Engine::private_default(&candidate,home.clone()).unwrap();
        engine.admit(true,&||true).unwrap();let handle=engine.save(&manifest,&stage,&||true).unwrap();assert_eq!(handle,format!("lfs2:{}","a".repeat(66)));
        assert!(engine.save(&manifest,&stage,&||true).is_err()); // no overwrite or retry
        let version=SnapshotVersion{manifest:manifest.clone(),manifest_sha256:manifest_digest(&manifest).unwrap(),backend:BACKEND_ID.into(),handle};
        let restore=d.path().join("restore");engine.materialize(&version,&restore,&||true).unwrap();assert_eq!(fs::read(restore.join("paper.txt")).unwrap(),b"research fixture");assert!(restore.join("empty").is_dir());
        assert!(engine.materialize(&version,&restore,&||true).is_err());assert!(engine.materialize(&version,&d.path().join("cancelled"),&||false).is_err());
        let mut wrong=version.clone();wrong.handle=format!("lfs2:{}","b".repeat(66));assert!(engine.materialize(&wrong,&d.path().join("wrong"),&||true).is_err());
        // A corrupt backend or omitted empty directory must never yield a
        // verified restore, even with a syntactically valid success reply.
        let stored=home.join("store").join(format!("s{}",manifest.snapshot_id.simple()));fs::remove_dir(stored.join("empty")).unwrap();
        assert!(engine.materialize(&version,&d.path().join("bad"),&||true).is_err());
        assert_eq!(fs::read(stage.join("paper.txt")).unwrap(),b"research fixture");assert!(stage.join("empty").is_dir());
    }

}
