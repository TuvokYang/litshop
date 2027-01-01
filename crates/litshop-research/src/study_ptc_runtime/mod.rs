//! Entry for owner-pinned **executable** PTC, independent of declarative PTC.
//! No ordinary Node/Python process is ever started on the application host.
use crate::{study_ptc_compiler::{CheckedPtcArtifact, PtcLanguage, PtcLogKind, write_ptc_log},
    study_workspace::WorkspaceRights, study_project::StudyProject, ResearchSessionLease};
use anyhow::{ensure, bail, Result};
use litshop_plugins::{acp::OwnedTurnGuard, ptc_program_wire::{self, Broker}};
use serde_json::Value;
use std::{io::{Read, Write}, time::Instant};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Admission { Unavailable }
pub fn admission() -> Admission { Admission::Unavailable }

/// Only a backend implemented inside this module can supply scoped pipes.
/// A successful handshake, external process handle or manifest cannot do so.
/// The backend must synchronously verify isolation, launch only the fixed
/// worker, stage immutable bytes read-only, and retain tree-kill capability.
struct IsolatedWorker {
    stdout: Box<dyn Read + Send>, stdin: Box<dyn Write + Send>,
    kill: Box<dyn Fn() + Sync + Send>,
}
fn isolated_worker(_worker:&str,_artifact_name:&str,_bytes:&[u8])->Result<IsolatedWorker>{
    // This intentionally has no bare interpreter, env switch or "trusted"
    // mode. MXC is separately held, and the Zotero worker is Node-specific.
    // A new audited native backend may implement this one sealed boundary.
    bail!("PTC isolation unverified on this host")
}

/// The caller must supply host-side task context, not values from model input.
/// Never register a callable tool merely because the compiler returned bytes.
/// For a real attempt on the currently held backend this returns a classified
/// error with a bounded, redacted per-tool execution.log (if approved).
pub fn invoke_checked(
    artifact:&CheckedPtcArtifact,
    pinned_version:&str,
    input:&Value,
    session:&ResearchSessionLease,
    turn:OwnedTurnGuard,
    project:&StudyProject,
    approve_log:bool,
)->Result<Value>{
    ensure!(approve_log && turn() && session.authorized(), "inactive PTC session");
    project.revalidate()?;
    let snapshot=project.snapshot()?;
    ensure!(session.project_root()==Some(project.root())
        && session.project_binding()==Some((snapshot.id.as_str(),snapshot.generation)), "invalid PTC project binding");
    ensure!(artifact.project_id()==uuid::Uuid::parse_str(&snapshot.id)?,"checked PTC belongs to another project");
    let logs=project.review_workspace()?.approve(approve_log,WorkspaceRights{list:true,read:true,write:true,delete:false})?;
    artifact.require_workspace(&logs)?;
    let turn_for_log=turn.clone();
    let mut status="INVALID_PIN_OR_SCOPE";
    let result=(||{
        ptc_program_wire::verify_artifact(artifact.bytes(),artifact.version_sha256(),pinned_version,artifact.artifact_sha256())?;
        if let Some(contract)=artifact.declared_contract(){
            status="INVALID_INPUT";
            contract.validate_input(input)?;
        }
        let (mut broker,hello)=Broker::start(artifact.allowed_tools(),session.tool_names(),input,Instant::now())?;
        let (script,entry)=match artifact.language(){
            PtcLanguage::TypeScript=>(include_str!("worker.cjs"),"artifact.cjs"),
            PtcLanguage::Python=>(include_str!("worker.py"),"artifact.py"),
        };
        status="ISOLATION_UNAVAILABLE";
        let child=isolated_worker(script,entry,artifact.bytes())?;
        status="EXECUTION_FAILED";
        let expiry=broker.deadline();
        let guarded:OwnedTurnGuard=std::sync::Arc::new(move ||turn() && Instant::now()<expiry);
        let live=||guarded() && session.authorized();
        let out=ptc_program_wire::serve_io(&mut broker,&hello,child.stdout,child.stdin,&live,&child.kill,|name,args|
            session.call_tool_owned_guarded(name,args,guarded.clone()))?;
        ensure!(live(),"PTC session ended");status="EXECUTION_OK";Ok(out)
    })();
    if turn_for_log() && session.authorized() && project.revalidate().is_ok() {
        write_ptc_log(&logs,artifact.tool_id(),PtcLogKind::Execution,status,approve_log)?;
    }
    result
}

#[cfg(all(test, unix))]
mod domain_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{study_ptc_compiler::PtcCompiler, study_tools::StudyToolReview};
    use std::{collections::BTreeSet,fs,sync::Arc};
    #[test]
    fn compiler_or_interpreter_presence_never_admits_sandbox(){
        assert_eq!(admission(),Admission::Unavailable);
        assert!(isolated_worker("","artifact.py",b"x").is_err());
        assert!(isolated_worker("","artifact.cjs",b"x").is_err());
    }
    #[test]
    #[ignore="requires trusted LITSHOP_TEST_PTC_PYTHON"]
    fn checked_python_is_not_executed_and_denial_logged_in_exact_tool_folder()->Result<()>{
        let python=std::env::var_os("LITSHOP_TEST_PTC_PYTHON").ok_or_else(||anyhow::anyhow!("missing Python fixture runtime"))?;
        let tmp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let lib=tmp.path().join("lib");litshop_core::Library::open(&lib)?;
        let p=StudyProject::create(&tmp.path().join("projects"),&lib,"PTC check","")?;
        let dir=p.workspace().join(".agents/tools/ptc_bounds");fs::create_dir_all(&dir)?;
        fs::write(dir.join("manifest.json"),br#"{"schema":1,"id":"ptc_bounds","version":"1.0","language":"python","entry":"main.py","allowed_tools":["get_study_project"]}"#)?;
        fs::write(dir.join("main.py"),"def run(input,ctx):\n    return ctx.call('get_study_project', {})\n")?;
        let logs=p.review_workspace()?.approve(true,WorkspaceRights{list:true,read:true,write:true,delete:false})?;
        let c=PtcCompiler::from_trusted_installation(None,None,Some(python.into()))?;
        let a=c.compile(&logs,"ptc_bounds",true)?;drop(logs);
        let s=ResearchSessionLease::new(None,Some(StudyToolReview::prepare(&p,"test",&BTreeSet::from(["get_study_project".to_string()]))?.approve(true)?))?;
        let other=StudyProject::create(&tmp.path().join("projects"),&lib,"Other project","")?;
        let other_dir=other.workspace().join(".agents/tools/ptc_bounds");fs::create_dir_all(&other_dir)?;
        let other_session=ResearchSessionLease::new(None,Some(StudyToolReview::prepare(&other,"test",&BTreeSet::from(["get_study_project".to_string()]))?.approve(true)?))?;
        assert!(invoke_checked(&a,a.version_sha256(),&serde_json::json!({}),&other_session,Arc::new(||true),&other,true).is_err());
        assert!(!other_dir.join("log").exists());
        let err=invoke_checked(&a,a.version_sha256(),&serde_json::json!({}),&s,Arc::new(||true),&p,true).unwrap_err();
        assert!(err.to_string().contains("isolation unverified"));
        assert_eq!(fs::read_to_string(dir.join("log/execution.log"))?,"ISOLATION_UNAVAILABLE");
        let err=invoke_checked(&a,&"0".repeat(64),&serde_json::json!({}),&s,Arc::new(||true),&p,true).unwrap_err();
        assert!(err.to_string().contains("pin"));
        assert_eq!(fs::read_to_string(dir.join("log/execution.log"))?,"INVALID_PIN_OR_SCOPE");
        s.revoke()?;Ok(())
    }
}
