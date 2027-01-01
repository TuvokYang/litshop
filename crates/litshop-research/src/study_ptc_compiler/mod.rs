//! Host-only checks for immutable executable PTC snapshots. Compilation never activates a plugin.
use crate::study_workspace::{EntryKind, RelativePath, WorkspaceLease, WriteExpectation};
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use litshop_plugins::{ptc_program_wire::validate_manifest_dependencies,ptc_wire::{decode_manifest, is_name}};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[cfg(target_os="linux")]
mod compiler_scratch;
#[cfg(target_os="linux")]
mod managed_compiler;
#[cfg(all(test,target_os="linux"))]
mod outer_diagnostic_log;
#[cfg(all(test,target_os="linux",any(target_arch="x86_64",target_arch="aarch64")))]
mod compiler_containment;
#[cfg(all(test,target_os="linux"))]
mod compile_receipt;
mod public_contract;
pub use public_contract::DeclaredPtcContract;
mod owner_compile_preview;
pub use owner_compile_preview::{PtcCompilePreparation,PtcCompilePreview,PtcCompileNotAttempted};
mod outer_package;
pub use outer_package::{observe_outer_ptc_package,OuterPtcPackageObservation,OuterPtcInspectionIssue};
mod outer_migration_preview;
pub use outer_migration_preview::{preview_legacy_ptc_migration,PtcMigrationPreview,PtcMigrationDestination};

const DIR: &str = ".agents/tools";
const SOURCE_MAX: usize = 65536;
const OUTPUT_MAX: usize = 512 * 1024;
const LOG_MAX: usize = 4096;
const TS: &str = include_str!("compiler.cjs");
const PY: &str = include_str!("compiler.py");

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PtcLanguage { TypeScript, Python }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    id: String,
    language: PtcLanguage,
    version: String,
    entry: String,
    #[serde(default)]
    allowed_tools: Vec<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    input_schema: Option<serde_json::Value>,
}
impl Manifest {
    fn declared_contract(&self)->Result<Option<DeclaredPtcContract>>{
        if self.schema==1 {return Ok(None)}
        Ok(Some(DeclaredPtcContract::new(&self.id,self.description.as_deref().context("missing public PTC description")?,
            self.input_schema.as_ref().context("missing public PTC input schema")?)?))
    }
}
struct Snapshot { manifest: Manifest, metadata: Vec<u8>, src: Vec<u8> }
/// Host-selected executable paths only; never populate these from a plugin or request.
pub struct PtcCompiler {
    node: Option<PathBuf>,
    ts_lib: Option<PathBuf>,
    python: Option<PathBuf>,
}
/// Only compile() can construct this. Possession of bytes alone is NOT execution authority.
pub struct CheckedPtcArtifact {
    id:String,lang:PtcLanguage,version:String,sha:String,bytes:Vec<u8>,tools:Vec<String>,
    project_id:uuid::Uuid,workspace_stamp:String,package_digest:String,manifest_digest:String,source_digest:String,
    entry:String,reported_compiler:String,driver_digest:String,contract:Option<DeclaredPtcContract>,
}
impl CheckedPtcArtifact {
    pub fn tool_id(&self)->&str { &self.id }
    pub fn language(&self)->PtcLanguage { self.lang }
    pub fn version_sha256(&self)->&str { &self.version }
    pub fn artifact_sha256(&self)->&str { &self.sha }
    pub fn bytes(&self)->&[u8] { &self.bytes }
    pub fn allowed_tools(&self)->&[String] { &self.tools }
    pub fn project_id(&self)->uuid::Uuid{self.project_id}
    /// Exact selected package bytes, local scope and two relative file identities.
    pub fn package_sha256(&self)->&str{&self.package_digest}
    pub fn manifest_sha256(&self)->&str{&self.manifest_digest}
    pub fn source_sha256(&self)->&str{&self.source_digest}
    pub fn manifest_path(&self)->String{format!("{DIR}/{}/manifest.json",self.id)}
    pub fn entry_path(&self)->String{format!("{DIR}/{}/{}",self.id,self.entry)}
    pub fn declared_contract(&self)->Option<&DeclaredPtcContract>{self.contract.as_ref()}
    /// Reported version and exact fixed driver bytes, NOT an authenticated
    /// executable hash or OS isolation witness.
    pub fn reported_compiler_version(&self)->&str{&self.reported_compiler}
    pub fn compiler_driver_sha256(&self)->&str{&self.driver_digest}
    pub(crate) fn require_workspace(&self,ws:&WorkspaceLease)->Result<()>{
        ensure!(self.project_id==ws.project_id()&&self.workspace_stamp==ws.ptc_workspace_stamp()?,"checked PTC belongs to another workspace");
        Ok(())
    }
}
fn digest(parts:&[&[u8]])->String {
    let mut h=Sha256::new();
    for p in parts { h.update((p.len() as u64).to_be_bytes());h.update(p); }
    format!("{:x}",h.finalize())
}
fn package_sha256(project:uuid::Uuid,scope:&str,snap:&Snapshot)->String{
    let manifest_path=format!("{DIR}/{}/manifest.json",snap.manifest.id);
    let entry_path=format!("{DIR}/{}/{}",snap.manifest.id,snap.manifest.entry);
    digest(&[b"litshop-ptc-package-v1",project.as_bytes(),scope.as_bytes(),manifest_path.as_bytes(),
        &snap.metadata,entry_path.as_bytes(),&snap.src])
}
fn directory(ws:&WorkspaceLease,dir:&str)->Result<Vec<crate::study_workspace::WorkspaceEntry>> {
    let ls=ws.list(Some(&RelativePath::new(dir)?),crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?;
    ensure!(!ls.truncated&&ls.skipped_unsafe==0,"unsafe or oversized tool directory");Ok(ls.entries)
}
/// Non-recursive. Declarative .json recipes are intentionally left to the existing engine.
pub fn discover_executable_tools(ws:&WorkspaceLease)->Result<Vec<String>> {
    Ok(directory(ws,DIR)?.into_iter().filter(|x|x.kind==EntryKind::Directory)
      .filter_map(|x|x.path.rsplit('/').next().filter(|n|is_name(n)).map(str::to_owned)).collect())
}
fn read_small(ws:&WorkspaceLease,path:&str,limit:usize)->Result<Vec<u8>> {
    let r=ws.read(&RelativePath::new(path)?,0,limit)?;
    ensure!(r.total_bytes==r.bytes.len() as u64,"tool file too large");
    Ok(r.bytes)
}
fn snapshot(ws:&WorkspaceLease,id:&str)->Result<Snapshot> {
    ensure!(is_name(id),"invalid executable tool id");
    let dir=format!("{DIR}/{id}");
    let entries=directory(ws,&dir)?;
    let read=|name:&str,limit| {
        let path=format!("{dir}/{name}");
        ensure!(entries.iter().any(|x|x.path==path&&x.kind==EntryKind::File&&x.size.is_some_and(|n|n<=limit as u64)),"invalid tool file");
        read_small(ws,&path,limit)
    };
    snapshot_from_members(id,read)
}
fn snapshot_from_members(id:&str,mut read:impl FnMut(&str,usize)->Result<Vec<u8>>)->Result<Snapshot>{
    ensure!(is_name(id),"invalid executable tool id");
    let metadata=read("manifest.json",16384)?;
    let decoded=decode_manifest(&metadata)?;
    let has_public=decoded.get("description").is_some()||decoded.get("input_schema").is_some();
    let m:Manifest=serde_json::from_value(decoded)?;
    ensure!((m.schema==2||(m.schema==1&&!has_public))&&m.id==id&&!m.version.is_empty()&&m.version.len()<=48
        &&m.version.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'-'|b'+')),"invalid tool identity");
    let entry=match m.language {PtcLanguage::TypeScript=>"index.ts",PtcLanguage::Python=>"main.py"};
    ensure!(m.entry==entry,"invalid tool entry");
    let src=read(entry,SOURCE_MAX)?;
    ensure!(!src.is_empty()&&std::str::from_utf8(&src).is_ok(),"invalid UTF-8 tool source");
    Ok(Snapshot {manifest:m,metadata,src})
}
#[derive(Clone,Copy)]
pub enum PtcLogKind { Compile, Execution }
/// Host-owned diagnostic classifications and positions only. Never pass source, model text,
/// raw compiler/worker stderr, environment data, argument payloads or a provider error.
pub fn write_ptc_log(ws:&WorkspaceLease,id:&str,kind:PtcLogKind,diagnostic:&str,approved:bool)->Result<()> {
    ensure!(approved&&is_name(id)&&!diagnostic.is_empty()&&diagnostic.len()<=LOG_MAX
      &&diagnostic.bytes().all(|b|b.is_ascii_alphanumeric()||b" _-:\n.".contains(&b)),"invalid or unapproved diagnostic");
    let dir=format!("{DIR}/{id}");
    let log=format!("{dir}/log");
    if let Some(x)=directory(ws,&dir)?.iter().find(|x|x.path==log) {
        ensure!(x.kind==EntryKind::Directory,"invalid log directory");
    } else {
        let review=ws.review_create_dir(&RelativePath::new(&log)?)?;
        ws.apply_create_dir(review,approved)?;
    }
    let leaf=match kind {PtcLogKind::Compile=>"compile.log",PtcLogKind::Execution=>"execution.log"};
    let path=format!("{log}/{leaf}");let rel=RelativePath::new(&path)?;
    let expected=match directory(ws,&log)?.into_iter().find(|x|x.path==path) {
        Some(x)=>{ensure!(x.kind==EntryKind::File&&x.size.is_some_and(|n|n<=LOG_MAX as u64),"invalid existing log");
          let current=ws.read(&rel,0,LOG_MAX)?;ensure!(current.total_bytes<=LOG_MAX as u64,"log changed"); WriteExpectation::Sha256(current.sha256)},
        None=>WriteExpectation::Missing,
    };
    let review=ws.review_write(&rel,expected,diagnostic.as_bytes().to_vec())?;
    ws.apply_write(review,approved)?;Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    compiler:String,issues:Vec<Issue>,
    // A fixed driver always reports this key, including explicit null.
    // Reject an omitted field rather than silently converting it to null.
    #[serde(deserialize_with="required_report_output")]
    output:Option<String>,
}
fn required_report_output<'de,D:serde::Deserializer<'de>>(deserializer:D)->std::result::Result<Option<String>,D::Error>{
    Option::<String>::deserialize(deserializer)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Issue {code:String,line:u32,column:u32}
impl PtcCompiler {
    /// Resolve only application-managed slots beneath an installer-owned absolute root.
    /// No PATH, workspace executable, dependency download or release fallback.
    pub fn from_managed_root(root:&Path)->Result<Self> {
        ensure!(root.is_absolute(),"managed runtime root must be absolute");
        let bin=if cfg!(windows) { "node.exe" } else { "bin/node" };
        let py=if cfg!(windows) { "python.exe" } else { "bin/python3" };
        Self::from_trusted_installation(Some(root.join("node").join(bin)),Some(root.join("typescript-5.7.3/lib")),Some(root.join("python").join(py)))
    }
    /// All paths are provider-owned installation slots (or None). Never searches PATH.
    /// The TypeScript JS and declaration files are independently content-pinned by the driver.
    pub fn from_trusted_installation(node:Option<PathBuf>,ts_lib:Option<PathBuf>,python:Option<PathBuf>)->Result<Self>{
        ensure!([&node,&ts_lib,&python].into_iter().flatten().all(|p|p.is_absolute()),"compiler paths must be absolute");
        Ok(Self{node,ts_lib,python})
    }
    /// Explicit host load with a workspace lease already approved for writing exact tool logs.
    pub fn compile(&self,ws:&WorkspaceLease,id:&str,approve_log:bool)->Result<CheckedPtcArtifact>{
        ensure!(approve_log&&ws.rights().write&&!ws.is_revoked()&&is_name(id),"reviewed compiler log write required");
        let mut log=String::from("INVALID_PACKAGE\n");
        let result=(|| {
            let scope=ws.ptc_workspace_stamp()?;
            let snap=snapshot(ws,id).map_err(|_|anyhow!("invalid workspace PTC package"))?;
            log="INVALID_PUBLIC_CONTRACT\n".into();
            let contract=snap.manifest.declared_contract().map_err(|_|anyhow!("invalid public PTC contract"))?;
            log="INVALID_DEPENDENCIES\n".into();
            // Use the same fixed protocol declaration contract as runtime.
            // Compiler success must not produce a manifest the broker always
            // refuses. The live session still grants nothing at compile time.
            validate_manifest_dependencies(&snap.manifest.allowed_tools)
                .map_err(|_|anyhow!("invalid executable PTC dependencies"))?;
            log="COMPILER_UNAVAILABLE\n".into();
            let r=self.check(&snap)?;
            if !r.issues.is_empty() {
                log=String::new();
                for d in r.issues.iter().take(20) {
                    let msg=match d.code.as_str() {
                        "TS2322"=>"type mismatch","TS2304"=>"unknown name","TS2307"=>"module unavailable",
                        "TS2339"=>"unknown property","TS7006"=>"implicit any","TS2345"=>"argument type mismatch",
                        "ENTRY"=>"expected named run with two parameters","PY_SYNTAX"=>"Python syntax error",
                        "TS_DIRECTIVE"=>"type check suppression not allowed",_=>"compiler diagnostic"
                    };
                    ensure!(d.code.len()<=16&&d.code.bytes().all(|b|b.is_ascii_uppercase()||b.is_ascii_digit()||b==b'_'),"invalid compiler diagnostic");
                    log.push_str(&format!("{} {}:{} {}\n",d.code,d.line,d.column,msg));
                }
                bail!("tool check failed: {}",log.trim_end());
            }
            let bytes=match snap.manifest.language {
                PtcLanguage::TypeScript=>STANDARD.decode(r.output.context("missing compiled JavaScript")?)?,
                PtcLanguage::Python=>snap.src.clone(),
            };
            ensure!(!bytes.is_empty()&&bytes.len()<=OUTPUT_MAX,"invalid checked artifact");
            let driver=match snap.manifest.language { PtcLanguage::Python=>PY, PtcLanguage::TypeScript=>TS };
            let version=digest(&[b"litshop-ptc-v1",&snap.metadata,&snap.src,r.compiler.as_bytes(),driver.as_bytes(),&bytes]);
            let sha=format!("{:x}",Sha256::digest(&bytes));
            log="PACKAGE_CHANGED\n".into();
            let latest=snapshot(ws,id)?;
            ensure!(latest.metadata==snap.metadata&&latest.src==snap.src&&scope==ws.ptc_workspace_stamp()?,"tool source or workspace changed during check");
            let package_digest=package_sha256(ws.project_id(),&scope,&snap);
            log="CHECK_OK\n".into(); Ok(CheckedPtcArtifact {
                id:id.to_owned(),lang:snap.manifest.language,version,sha,bytes,tools:snap.manifest.allowed_tools,
                project_id:ws.project_id(),workspace_stamp:scope,package_digest,manifest_digest:format!("{:x}",Sha256::digest(&snap.metadata)),
                source_digest:format!("{:x}",Sha256::digest(&snap.src)),entry:snap.manifest.entry,reported_compiler:r.compiler,
                driver_digest:format!("{:x}",Sha256::digest(driver.as_bytes())),contract,
            })
        })();
        write_ptc_log(ws,id,PtcLogKind::Compile,&log,approve_log)
            .map_err(|_|anyhow!("cannot safely save tool compile log"))?;
        result
    }
    fn check(&self,snap:&Snapshot)->Result<Report>{
        let mut cmd=match snap.manifest.language {
            PtcLanguage::TypeScript=>{
                let mut cmd=command(self.node.as_deref())?;
                cmd.args(["--max-old-space-size=128","--no-addons","--no-global-search-paths","-e",TS]);
                cmd.arg(self.ts_lib.as_ref().context("pinned TypeScript unavailable")?);cmd
            },
            PtcLanguage::Python=>{let mut cmd=command(self.python.as_deref())?;cmd.args(["-I","-S","-B","-c",PY]);cmd}
        };
        // Neither fixed compiler driver spawns any children. No inherited credentials or CWD.
        let tmp=tempfile::tempdir()?;
        cmd.env_clear().current_dir(tmp.path()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let child=cmd.spawn().map_err(|_|anyhow!("trusted compiler unavailable"))?;
        read_fixed_compiler_report(child,snap.src.clone())
    }
}
/// Shared bounded stdin/receipt reader for the existing fixed compiler
/// drivers. The caller must have independently obtained actual admission
/// before spawning. The legacy path retains its behavior.
fn read_fixed_compiler_report(mut child:std::process::Child,src:Vec<u8>)->Result<Report>{
        let mut stdin=child.stdin.take().unwrap();let stdout=child.stdout.take().unwrap();
        let writer=std::thread::spawn(move||stdin.write_all(&src));
        let reader=std::thread::spawn(move||{let mut bytes=vec![];stdout.take(OUTPUT_MAX as u64+1).read_to_end(&mut bytes).map(|_|bytes)});
        let start=Instant::now();
        let status=loop {
            match child.try_wait() {
                Ok(Some(status))=>break Some(status),Ok(None) if start.elapsed()<Duration::from_secs(10)=>std::thread::sleep(Duration::from_millis(10)),
                _=>{let _=child.kill();let _=child.wait();break None}
            }
        };
        let wr=writer.join();let rd=reader.join();
        ensure!(status.is_some_and(|s|s.success()),"trusted compiler failed or timed out");
        wr.map_err(|_|anyhow!("compiler input unavailable"))??;
        let out=rd.map_err(|_|anyhow!("compiler output unavailable"))??;
        decode_fixed_compiler_report(&out)
}
fn decode_fixed_compiler_report(out:&[u8])->Result<Report>{
    ensure!(out.len()<=OUTPUT_MAX,"compiler output too large");
    let r:Report=serde_json::from_slice(out).map_err(|_|anyhow!("invalid fixed compiler report"))?;
    ensure!(r.issues.len()<=20&&r.compiler.len()<=32,"invalid compiler result");Ok(r)
}
fn command(path:Option<&Path>)->Result<Command> { Ok(Command::new(path.context("managed compiler runtime unavailable")?)) }

#[cfg(all(test,target_os="linux"))]
mod tests {
    use super::*;
    use crate::study_workspace::{WorkspaceRootReview,WorkspaceRights};
    use std::{fs,os::unix::fs::PermissionsExt};
    use uuid::Uuid;
    struct Sample { _root:tempfile::TempDir, base:PathBuf,ws:WorkspaceLease }
    impl Sample {
        fn make(lang:PtcLanguage,src:&[u8])->Result<Self>{Self::make_with_id(lang,src,Uuid::new_v4())}
        fn make_with_id(lang:PtcLanguage,src:&[u8],project_id:Uuid)->Result<Self>{
            let root=tempfile::tempdir_in(std::env::current_dir()?)?;let ws=root.path().join("work");let lib=root.path().join("library");
            fs::create_dir(&ws)?;fs::set_permissions(&ws,fs::Permissions::from_mode(0o700))?;fs::create_dir(&lib)?;
            let base=ws.join(".agents/tools/ptc_example");fs::create_dir_all(&base)?;
            let (lang,entry)=match lang {PtcLanguage::Python=>("python","main.py"),PtcLanguage::TypeScript=>("typescript","index.ts")};
            fs::write(base.join("manifest.json"),serde_json::to_vec(&serde_json::json!({
                "schema":1,"id":"ptc_example","language":lang,"entry":entry,"version":"0.1.0","allowed_tools":["get_item"]
            }))?)?;
            fs::write(base.join(entry),src)?;
            for dir in [ws.join(".agents"),ws.join(".agents/tools"),base.clone()] {fs::set_permissions(dir,fs::Permissions::from_mode(0o700))?}
            for name in ["manifest.json",entry] {fs::set_permissions(base.join(name),fs::Permissions::from_mode(0o600))?}
            Ok(Self{ws:WorkspaceRootReview::new(project_id,&ws,&lib)?.approve(true,WorkspaceRights::ALL)?,base,_root:root})
        }
    }
    fn install()->Result<PtcCompiler>{PtcCompiler::from_trusted_installation(
        std::env::var_os("LITSHOP_TEST_PTC_NODE").map(PathBuf::from),
        std::env::var_os("LITSHOP_TEST_PTC_TS_LIB").map(PathBuf::from),
        std::env::var_os("LITSHOP_TEST_PTC_PYTHON").map(PathBuf::from))}
    #[test] fn unavailable_fails_closed_and_reports_without_changing_source()->Result<()>{
        let src=b"def run(input,ctx): return input";let s=Sample::make(PtcLanguage::Python,src)?;
        let c=PtcCompiler::from_trusted_installation(None,None,None)?;
        assert_eq!(discover_executable_tools(&s.ws)?,["ptc_example"]);
        assert!(c.compile(&s.ws,"ptc_example",false).is_err());assert!(!s.base.join("log").exists());
        assert!(c.compile(&s.ws,"ptc_example",true).is_err());
        assert_eq!(fs::read(s.base.join("log/compile.log"))?,b"COMPILER_UNAVAILABLE\n");
        assert_eq!(fs::read(s.base.join("main.py"))?,src);
        Ok(())
    }
    #[test] fn compiler_rejects_permanently_unusable_dependency_declarations_before_starting_runtime()->Result<()>{
        let src=b"def run(input,ctx): return input";
        let sample=Sample::make(PtcLanguage::Python,src)?;
        let compiler=PtcCompiler::from_trusted_installation(None,None,None)?;
        let file=sample.base.join("manifest.json");
        let mut manifest:serde_json::Value=serde_json::from_slice(&fs::read(&file)?)?;
        for invalid in [
            serde_json::json!(["write_workspace_file"]),
            serde_json::json!(["get_item","get_item"]),
            serde_json::json!(["unknown_tool"]),
            serde_json::json!(["get_item","search_library","get_citation_metadata","list_item_children","get_verified_excerpt","get_study_project","list_study_references","get_study_reference","get_study_task"]),
        ]{
            manifest["allowed_tools"]=invalid;
            fs::write(&file,serde_json::to_vec(&manifest)?)?;
            let err=compiler.compile(&sample.ws,"ptc_example",true).err().context("invalid dependency was accepted")?;
            assert!(err.to_string().contains("invalid executable PTC dependencies"));
            assert_eq!(fs::read(sample.base.join("log/compile.log"))?,b"INVALID_DEPENDENCIES\n");
            assert_eq!(fs::read(sample.base.join("main.py"))?,src);
        }
        manifest["allowed_tools"]=serde_json::json!(["get_item"]);
        fs::write(&file,serde_json::to_vec(&manifest)?)?;
        assert!(compiler.compile(&sample.ws,"ptc_example",true).is_err());
        assert_eq!(fs::read(sample.base.join("log/compile.log"))?,b"COMPILER_UNAVAILABLE\n");
        Ok(())
    }
    fn v2_manifest(sample:&Sample)->Result<serde_json::Value>{
        let mut manifest:serde_json::Value=serde_json::from_slice(&fs::read(sample.base.join("manifest.json"))?)?;
        manifest["schema"]=serde_json::json!(2);
        manifest["description"]=serde_json::json!("Return a selected item");
        manifest["input_schema"]=serde_json::json!({"type":"object","properties":{"id":{"type":"string","maxLength":128}},"required":["id"],"additionalProperties":false});
        Ok(manifest)
    }
    #[test] fn malformed_public_contract_has_safe_offline_diagnostic_before_compiler()->Result<()>{
        let s=Sample::make(PtcLanguage::Python,b"def run(input,ctx): return input")?;
        let compiler=PtcCompiler::from_trusted_installation(None,None,None)?;
        let manifest=v2_manifest(&s)?;
        let file=s.base.join("manifest.json");
        let mut missing=manifest.clone();missing.as_object_mut().unwrap().remove("input_schema");
        let mut open=manifest.clone();open["input_schema"]["additionalProperties"]=serde_json::json!(true);
        let mut malformed=manifest.clone();malformed["input_schema"]["$ref"]=serde_json::json!("https://example.invalid/private-schema");
        for bad in [missing,open,malformed]{
            fs::write(&file,serde_json::to_vec(&bad)?)?;
            assert!(compiler.compile(&s.ws,"ptc_example",true).is_err());
            assert_eq!(fs::read(s.base.join("log/compile.log"))?,b"INVALID_PUBLIC_CONTRACT\n");
        }
        fs::write(&file,serde_json::to_vec(&manifest)?)?;
        assert!(compiler.compile(&s.ws,"ptc_example",true).is_err());
        assert_eq!(fs::read(s.base.join("log/compile.log"))?,b"COMPILER_UNAVAILABLE\n");
        let mut legacy=manifest.clone();legacy["schema"]=serde_json::json!(1);
        fs::write(&file,serde_json::to_vec(&legacy)?)?;
        assert!(compiler.compile(&s.ws,"ptc_example",true).is_err());
        assert_eq!(fs::read(s.base.join("log/compile.log"))?,b"INVALID_PACKAGE\n");
        assert_eq!(fs::read(s.base.join("main.py"))?,b"def run(input,ctx): return input");
        Ok(())
    }
    #[test] fn workspace_stamp_is_exact_even_when_project_uuid_matches()->Result<()>{
        let id=Uuid::new_v4();
        let a=Sample::make_with_id(PtcLanguage::Python,b"def run(input,ctx): return input",id)?;
        let b=Sample::make_with_id(PtcLanguage::Python,b"def run(input,ctx): return input",id)?;
        assert_eq!(a.ws.project_id(),b.ws.project_id());
        assert_ne!(a.ws.ptc_workspace_stamp()?,b.ws.ptc_workspace_stamp()?);
        let stamp=a.ws.ptc_workspace_stamp()?;
        assert_eq!(a.ws.ptc_workspace_stamp()?,stamp);
        a.ws.revoke();assert!(a.ws.ptc_workspace_stamp().is_err());Ok(())
    }
    #[test] #[ignore="requires explicitly supplied trusted test toolchains"]
    fn checked_v2_contract_binds_exact_package_scope_and_descriptor_in_both_languages()->Result<()>{
        let c=install()?;
        for (language,source) in [(PtcLanguage::TypeScript,b"export function run(input:{id:string},ctx:ToolContext){return input.id;}".as_slice()),
            (PtcLanguage::Python,b"def run(input,ctx): return input['id']".as_slice())]{
            let s=Sample::make(language,source)?;
            let manifest=v2_manifest(&s)?;let file=s.base.join("manifest.json");
            let raw=serde_json::to_vec(&manifest)?;fs::write(&file,&raw)?;
            let first=c.compile(&s.ws,"ptc_example",true)?;
            let contract=first.declared_contract().context("missing checked contract")?;
            contract.validate_input(&serde_json::json!({"id":"test"}))?;
            assert!(contract.validate_input(&serde_json::json!({"other":"test"})).is_err());
            assert_eq!(first.manifest_sha256(),format!("{:x}",Sha256::digest(&raw)));
            assert_eq!(first.source_sha256(),format!("{:x}",Sha256::digest(source)));
            assert_eq!(first.manifest_path(),".agents/tools/ptc_example/manifest.json");
            first.require_workspace(&s.ws)?;
            let other=Sample::make_with_id(language,source,s.ws.project_id())?;
            assert!(first.require_workspace(&other.ws).is_err());
            let mut changed=manifest;changed["description"]=serde_json::json!("A different public descriptor");
            fs::write(&file,serde_json::to_vec(&changed)?)?;
            let second=c.compile(&s.ws,"ptc_example",true)?;
            assert_eq!(first.artifact_sha256(),second.artifact_sha256());
            assert_ne!(first.package_sha256(),second.package_sha256());
            assert_ne!(first.version_sha256(),second.version_sha256());
            assert_ne!(contract.sha256(),second.declared_contract().unwrap().sha256());
            assert_eq!(fs::read(s.base.join(if language==PtcLanguage::Python{"main.py"}else{"index.ts"}))?,source);
            assert_eq!(fs::read(s.base.join("log/compile.log"))?,b"CHECK_OK\n");
        }
        Ok(())
    }
    fn packaged_starter_fixture()->Result<(tempfile::TempDir,crate::study_project::StudyProject)> {
        // Use the actual default-enabled authoring asset, not a separately
        // maintained lookalike manifest or program.
        let author=crate::study_extensions::builtins().into_iter().find(|r|r.id=="builtin/skills/author-ptc").context("missing PTC authoring asset")?;
        let body=author.content();
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library=temp.path().join("library");litshop_core::Library::open(&library)?;
        let project=crate::study_project::StudyProject::create(&temp.path().join("projects"),&library,"Packaged starters","")?;
        let root=project.workspace().join(DIR);fs::create_dir_all(&root)?;
        let manifests=body.split("```json\n").skip(1).map(|s|s.split("```\n").next().unwrap_or(""));
        let mut count=0;
        for raw in manifests {
            let value=decode_manifest(raw.as_bytes())?;
            if value["version"]==1&&value["schema"].is_null(){
                let name=value["name"].as_str().context("missing recipe name")?;assert_eq!(name,"ptc_project_brief");
                fs::write(root.join(format!("{name}.json")),raw.as_bytes())?;
            }else{
                let id=value["id"].as_str().context("missing executable package id")?;assert!(is_name(id));
                let (language,fence,entry)=match id{
                    "ptc_normalize_title_ts"=>("typescript","```typescript\n","index.ts"),
                    "ptc_normalize_title_py"=>("python","```python\n","main.py"),
                    _=>anyhow::bail!("unexpected packaged starter"),
                };
                assert_eq!(value["language"],language);assert_eq!(value["entry"],entry);
                let source=body.split_once(fence).and_then(|(_,v)|v.split_once("```\n")).map(|(v,_)|v).context("missing packaged source")?;
                let folder=root.join(id);fs::create_dir(&folder)?;fs::write(folder.join("manifest.json"),raw.as_bytes())?;fs::write(folder.join(entry),source.as_bytes())?;
            }
            count+=1;
        }
        assert_eq!(count,3);
        Ok((temp,project))
    }
    #[test] fn packaged_ptc_starters_are_exact_candidates_not_runtime_registration()->Result<()> {
        let (_temp,project)=packaged_starter_fixture()?;
        let review=crate::study_ptc::PtcReview::discover(&project)?;
        let descriptors=review.descriptors();assert_eq!(descriptors.len(),1);assert_eq!(descriptors[0]["name"],"ptc_project_brief");
        let ws=project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
        let ids=discover_executable_tools(&ws)?;assert_eq!(ids,["ptc_normalize_title_py","ptc_normalize_title_ts"]);
        for id in ids {
            let source=snapshot(&ws,&id)?;let contract=source.manifest.declared_contract()?.context("missing Schema 2 contract")?;
            validate_manifest_dependencies(&source.manifest.allowed_tools)?;assert!(source.manifest.allowed_tools.is_empty());
            contract.validate_input(&serde_json::json!({"title":"  Example  "}))?;
            assert!(contract.validate_input(&serde_json::json!({})).is_err());
            assert!(contract.validate_input(&serde_json::json!({"title":"x".repeat(257)})).is_err());
            assert!(!project.workspace().join(DIR).join(&id).join("log").exists());
        }
        assert_eq!(crate::study_ptc_runtime::admission(),crate::study_ptc_runtime::Admission::Unavailable);Ok(())
    }
    #[test] #[ignore="requires explicitly supplied trusted test toolchains"]
    fn real_packaged_ptc_starters_pass_offline_compiler_without_execution()->Result<()> {
        let (_temp,project)=packaged_starter_fixture()?;
        let ws=project.review_workspace()?.approve(true,WorkspaceRights{list:true,read:true,write:true,delete:false})?;
        let compiler=install()?;
        for id in discover_executable_tools(&ws)? {
            let before=snapshot(&ws,&id)?;let checked=compiler.compile(&ws,&id,true)?;
            assert!(checked.declared_contract().is_some());
            let folder=project.workspace().join(DIR).join(&id);
            assert_eq!(fs::read(folder.join("log/compile.log"))?,b"CHECK_OK\n");
            assert!(!folder.join("log/execution.log").exists());
            assert_eq!(snapshot(&ws,&id)?.src,before.src);
        }
        assert_eq!(crate::study_ptc_runtime::admission(),crate::study_ptc_runtime::Admission::Unavailable);Ok(())
    }
    #[test] fn linked_entry_and_traversal_rejected()->Result<()>{
        use std::os::unix::fs::symlink;
        let s=Sample::make(PtcLanguage::Python,b"abc")?;
        fs::rename(s.base.join("main.py"),s.base.join("saved.py"))?;
        symlink("saved.py",s.base.join("main.py"))?;
        assert!(snapshot(&s.ws,"ptc_example").is_err());assert!(snapshot(&s.ws,"../ptc_example").is_err());Ok(())
    }
    #[test] #[ignore="requires explicitly supplied trusted test toolchains"]
    fn real_typescript_checks_emits_rejects_type_errors_and_pins_versions()->Result<()> {
        let src=b"export async function run(a: string,c:ToolContext){return c.call('get_item',{id:a});}";
        let s=Sample::make(PtcLanguage::TypeScript,src)?;let c=install()?;
        let a=c.compile(&s.ws,"ptc_example",true)?;assert_eq!(a.language(),PtcLanguage::TypeScript);
        assert!(std::str::from_utf8(a.bytes())?.contains("exports.run"));assert_eq!(a.allowed_tools(),["get_item"]);
        assert_eq!(fs::read(s.base.join("index.ts"))?,src);
        let again=c.compile(&s.ws,"ptc_example",true)?;assert_eq!(again.version_sha256(),a.version_sha256());
        fs::write(s.base.join("index.ts"),b"export function run(a:string,c:ToolContext){return 'ok';}")?;
        assert_ne!(c.compile(&s.ws,"ptc_example",true)?.version_sha256(),a.version_sha256());
        let invalid=b"export function run(a:string,c:ToolContext){ const privateToken:number='secret';return privateToken; }";
        fs::write(s.base.join("index.ts"),invalid)?;
        assert!(c.compile(&s.ws,"ptc_example",true).is_err());
        let log=fs::read_to_string(s.base.join("log/compile.log"))?;
        assert!(log.contains("TS2322 1:"));assert!(!log.contains("privateToken")&&!log.contains("secret"));
        assert_eq!(fs::read(s.base.join("index.ts"))?,invalid);
        Ok(())
    }
    #[test] #[ignore="requires explicitly supplied trusted test toolchains"]
    fn real_python_checks_syntax_does_not_execute_and_logs_position()->Result<()> {
        let src=b"raise Exception('never run')\ndef run(input,ctx): return input\n";
        let s=Sample::make(PtcLanguage::Python,src)?;let c=install()?;
        let a=c.compile(&s.ws,"ptc_example",true)?;assert_eq!(a.bytes(),src);
        let bad=b"def run(input,ctx) return 'usersecret'\n";
        fs::write(s.base.join("main.py"),bad)?;
        assert!(c.compile(&s.ws,"ptc_example",true).is_err());
        let log=fs::read_to_string(s.base.join("log/compile.log"))?;
        assert!(log.contains("PY_SYNTAX 1:"));assert!(!log.contains("usersecret"));
        assert_eq!(fs::read(s.base.join("main.py"))?,bad);Ok(())
    }
}
