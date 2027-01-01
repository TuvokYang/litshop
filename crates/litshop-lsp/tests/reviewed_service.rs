//! Actual owner-port/stdio integration and precise negative authority checks.
//! This is not a production process backend or installed language-server test.
#![cfg(unix)]
use anyhow::{ensure,Result};
use litshop_lsp::{language_registry::*,service::*,*};
use serde_json::json;
use std::{fs,io::{BufReader,Cursor},path::{Path,PathBuf},process::{Child,ChildStdin,ChildStdout,Command,Stdio}};
use uuid::Uuid;

const OLD:&str="program p\n  integer :: item\nend program p\n";
const NEW:&str="program p\n  integer :: next\nend program p\n";
fn configured(program:PathBuf,args:Vec<String>)->Result<LanguageServerRegistry>{
    let mut registry=LanguageServerRegistry::default();
    registry.put(ServerProfile{id:"fixture".into(),label:"Controlled peer".into(),kind:ServerKind::Custom,
        enabled:true,languages:vec![LanguageId::Fortran],program,args,
        initialization_options:json!({"fixture":true}),settings:json!({})})?;
    Ok(registry)
}
fn launch(registry:&LanguageServerRegistry,roots:&[PathBuf])->Result<LaunchSpec>{
    registry.review_launch("fixture",LanguageId::Fortran,roots)?.approve(registry,true,true)
}
fn synthetic() -> Result<(tempfile::TempDir,PathBuf,PathBuf,LanguageServerRegistry)>{
    use std::os::unix::fs::PermissionsExt;
    let temp=tempfile::tempdir()?;let base=fs::canonicalize(temp.path())?;
    let program=base.join("fixture-program");
    fs::write(&program,b"Not launched")?;
    fs::set_permissions(&program,fs::Permissions::from_mode(0o700))?;
    let root=base.join("project");fs::create_dir(&root)?;
    let file=root.join("probe.f90");fs::write(&file,OLD)?;
    let registry=configured(program,vec![])?;
    Ok((temp,root,file,registry))
}
fn encoded(value:serde_json::Value)->Result<Vec<u8>>{let mut out=Vec::new();write_frame(&mut out,&value)?;Ok(out)}
struct FixtureMemory{reader:Cursor<Vec<u8>>,writer:Vec<u8>}
impl OwnedLspStdio for FixtureMemory{
    type Reader=Cursor<Vec<u8>>;type Writer=Vec<u8>;
    fn io(&mut self)->(&mut Self::Reader,&mut Self::Writer){(&mut self.reader,&mut self.writer)}
    fn retire(&mut self)->Result<()>{Ok(())} // No process was created in this memory-only negative.
}
fn memory()->Result<FixtureMemory>{Ok(FixtureMemory{reader:Cursor::new(encoded(json!({
    "jsonrpc":"2.0","id":1,"result":{"capabilities":{"textDocumentSync":1}}
}))?),writer:Vec::new()})}

#[test]
fn service_rejects_unreviewed_multi_root_and_stale_launch_before_transport()->Result<()>{
    let (temp,root,_file,mut registry)=synthetic()?;
    let other=fs::canonicalize(temp.path())?.join("other");fs::create_dir(&other)?;
    let approved=launch(&registry,&[root.clone(),other])?;
    assert!(LspService::<FixtureMemory>::start(approved,&registry,|_|panic!("unreviewed multi-root was launched")).is_err());
    let approved=launch(&registry,&[root])?;
    registry.put(registry.get("fixture").unwrap().clone())?;
    assert!(LspService::<FixtureMemory>::start(approved,&registry,|_|panic!("stale registry was launched")).is_err());
    Ok(())
}

#[test]
fn service_refuses_foreign_document_and_replaced_physical_file()->Result<()>{
    let (temp,root,file,registry)=synthetic()?;
    let outside=fs::canonicalize(temp.path())?.join("foreign.f90");fs::write(&outside,OLD)?;
    let mut service=LspService::start(launch(&registry,&[root.clone()])?,&registry,|_|memory())?;
    assert!(matches!(service.receive(&registry)?,ServiceEvent::Initialized(_)));
    assert!(service.open_document(&registry,Uuid::new_v4(),&outside,1,OLD.into()).is_err());
    let alias=root.join("alias.f90");std::os::unix::fs::symlink(&outside,&alias)?;
    assert!(service.open_document(&registry,Uuid::new_v4(),&alias,1,OLD.into()).is_err());
    let wrong=root.join("wrong.py");fs::write(&wrong,OLD)?;
    assert!(service.open_document(&registry,Uuid::new_v4(),&wrong,1,OLD.into()).is_err());
    let id=Uuid::new_v4();
    let stamp=service.open_document(&registry,id,&file,1,OLD.into())?;
    assert!(service.current_diagnostics(&registry,&stamp,NEW)?.is_none());
    assert!(service.open_document(&registry,Uuid::new_v4(),&file,1,OLD.into()).is_err());
    fs::rename(&file,root.join("old.f90"))?;fs::write(&file,OLD)?;
    assert!(service.change_document(&registry,&stamp,2,NEW.into()).is_err());
    assert_eq!(service.phase(),LspPhase::Failed);
    assert!(service.current_diagnostics(&registry,&stamp,OLD).is_err());
    service.retire()?;Ok(())
}

struct FixtureProcess{reader:BufReader<ChildStdout>,writer:ChildStdin,child:Child,exited:bool}
impl OwnedLspStdio for FixtureProcess{
    type Reader=BufReader<ChildStdout>;type Writer=ChildStdin;
    fn io(&mut self)->(&mut Self::Reader,&mut Self::Writer){(&mut self.reader,&mut self.writer)}
    fn retire(&mut self)->Result<()>{
        if !self.exited{
            let status=self.child.wait()?;self.exited=true;
            ensure!(status.success(),"Controlled LSP peer did not exit successfully");
        }Ok(())
    }
}
impl Drop for FixtureProcess{
    fn drop(&mut self){if !self.exited{let _=self.child.kill();let _=self.child.wait();}}
}

#[test]
#[ignore="explicit local Python controlled process; not a real installed language server or production permission backend"]
fn actual_reviewed_stdio_service_diagnostics_exact_editor_projection()->Result<()>{
    let temp=tempfile::tempdir()?;let base=fs::canonicalize(temp.path())?;
    let root=base.join("workspace");fs::create_dir(&root)?;
    let file=root.join("probe.f90");fs::write(&file,OLD)?;
    let home=base.join("home");fs::create_dir(&home)?;
    let python=fs::canonicalize("/usr/bin/python3")?;
    let peer=fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/service_stdio_peer.py"))?;
    let registry=configured(python.clone(),vec![peer.to_str().unwrap().into()])?;
    let mut service=LspService::start(launch(&registry,&[root.clone()])?,&registry,|spec|{
        assert_eq!(spec.executable(),python);assert_eq!(spec.working_directory(),root);
        assert_eq!(spec.args(),&[peer.to_str().unwrap().to_owned()]);
        let mut child=Command::new(spec.executable()).args(spec.args()).current_dir(spec.working_directory())
            .env_clear().env("PATH","/usr/bin:/bin").env("HOME",&home).env("PYTHONNOUSERSITE","1")
            .env("PYTHONDONTWRITEBYTECODE","1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
        let reader=BufReader::new(child.stdout.take().unwrap());let writer=child.stdin.take().unwrap();
        Ok(FixtureProcess{reader,writer,child,exited:false})
    })?;
    assert!(matches!(service.receive(&registry)?,ServiceEvent::Initialized(c) if c.pull_diagnostics));
    let first=service.open_document(&registry,Uuid::new_v4(),&file,1,OLD.into())?;
    assert_eq!(service.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(first.clone()));
    let view=service.current_diagnostics(&registry,&first,OLD)?.unwrap();
    assert_eq!(view.status,DiagnosticStatus::Observed);
    let frame=serde_json::to_value(view.frame.unwrap())?;
    assert_eq!(frame["stamp"]["documentId"],first.document_id.to_string());
    assert_eq!(frame["stamp"]["serverEpoch"],first.server_epoch.to_string());
    assert_eq!(frame["update"]["kind"],"diagnostics");
    assert_eq!(frame["update"]["items"][0]["severity"],"warning");
    assert_eq!(frame["update"]["items"][0]["code"],"7");
    assert!(!frame.to_string().contains("file:")&&!frame.to_string().contains("probe.f90"));
    let seq=frame["sequence"].as_u64().unwrap();
    assert!(service.current_diagnostics(&registry,&first,NEW)?.is_none());
    let second=service.change_document(&registry,&first,2,NEW.into())?;
    assert!(service.current_diagnostics(&registry,&first,OLD)?.is_none());
    assert_eq!(service.current_diagnostics(&registry,&second,NEW)?.unwrap().status,DiagnosticStatus::Awaiting);
    assert_eq!(service.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(second.clone()));
    let view=service.current_diagnostics(&registry,&second,NEW)?.unwrap();
    assert_eq!(view.status,DiagnosticStatus::Unavailable(ProjectionUnavailable::Unversioned));
    assert!(serde_json::to_value(view.frame.unwrap())?["update"]["items"].is_null());
    assert!(view.frame.unwrap().sequence>seq);
    assert_eq!(service.receive(&registry)?,ServiceEvent::Ignored);
    assert_eq!(service.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(second.clone()));
    assert_eq!(service.current_diagnostics(&registry,&second,NEW)?.unwrap().status,DiagnosticStatus::Unavailable(ProjectionUnavailable::Unversioned));
    assert_eq!(service.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(second.clone()));
    let view=service.current_diagnostics(&registry,&second,NEW)?.unwrap();
    assert_eq!(view.status,DiagnosticStatus::Observed);
    assert_eq!(serde_json::to_value(view.frame.unwrap())?["update"]["items"],json!([]));
    service.request_diagnostics(&registry,&second)?;
    assert_eq!(service.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(second.clone()));
    assert_eq!(service.current_diagnostics(&registry,&second,NEW)?.unwrap().status,DiagnosticStatus::Observed);
    assert_eq!(fs::read_to_string(&file)?,OLD,"Dirty editor did not write disk");
    service.close_document(&registry,&second)?;
    assert!(service.current_diagnostics(&registry,&second,NEW)?.is_none());
    service.shutdown(&registry)?;assert_eq!(service.receive(&registry)?,ServiceEvent::Shutdown);
    service.exit(&registry)?;assert_eq!(service.phase(),LspPhase::Exited);
    service.retire()?;Ok(())
}

#[test]
#[ignore="explicit local Python controlled process; owner worker channel, not a production language server backend"]
fn actual_editor_worker_channel_coalesces_edits_and_refuses_stale_owner_delivery()->Result<()>{
    use litshop_lsp::editor_host::{EditorWorker,WorkerStatus};
    let temp=tempfile::tempdir()?;let root=fs::canonicalize(temp.path())?;
    let file=root.join("probe.f90");fs::write(&file,OLD)?;
    let python=fs::canonicalize("/usr/bin/python3")?;
    let peer=fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/service_stdio_peer.py"))?;
    let registry=configured(python,vec![peer.to_str().unwrap().into()])?;
    let mut service=LspService::start(launch(&registry,&[root.clone()])?,&registry,|spec|{
        let mut child=Command::new(spec.executable()).args(spec.args()).current_dir(spec.working_directory())
            .env_clear().env("PATH","/usr/bin:/bin").env("HOME",&root).env("PYTHONNOUSERSITE","1")
            .env("PYTHONDONTWRITEBYTECODE","1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
        let reader=BufReader::new(child.stdout.take().unwrap());let writer=child.stdin.take().unwrap();
        Ok(FixtureProcess{reader,writer,child,exited:false})
    })?;
    assert!(matches!(service.receive(&registry)?,ServiceEvent::Initialized(_)));
    let id=Uuid::new_v4();
    let (mut worker,mut port)=EditorWorker::attach(service,&registry,id,&file,1,OLD.into())?;
    assert_eq!(port.language(),LanguageId::Fortran);
    assert!(port.matches_owner(id,&file,LanguageId::Fortran,OLD));
    assert!(!port.matches_owner(Uuid::new_v4(),&file,LanguageId::Fortran,OLD));
    assert!(!port.matches_owner(id,&file,LanguageId::Fortran,NEW));
    assert!(!port.matches_owner(id,&file,LanguageId::Cpp,OLD));
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(_)));
    assert!(port.update_pending());
    // A delayed GUI callback cannot paint a valid-range earlier frame
    // against a changed actual buffer before didChange reaches its worker.
    assert!(port.take_current(NEW).is_none());
    let intermediate=OLD.replace("item","temp");
    assert!(port.submit_text(intermediate)?);
    assert!(port.submit_text(NEW.into())?);
    assert!(!port.submit_text(NEW.into())?);
    assert!(worker.wait_for_command(std::time::Duration::from_millis(100)));
    worker.commands(&registry)?; // exactly one actual didChange; latest revision 3
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(_)));
    let first=port.take_current(NEW).unwrap();
    assert_eq!(first.frame.stamp.revision,3);
    assert_eq!(first.status,DiagnosticStatus::Unavailable(ProjectionUnavailable::Unversioned));
    assert!(serde_json::to_value(first.frame)?["update"]["items"].is_null());
    assert_eq!(worker.receive(&registry)?,ServiceEvent::Ignored);
    assert!(port.take_current(NEW).is_none());
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(_)));
    assert_eq!(port.take_current(NEW).unwrap().status,DiagnosticStatus::Unavailable(ProjectionUnavailable::Unversioned));
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(_)));
    let current=port.take_current(NEW).unwrap();
    assert_eq!(current.status,DiagnosticStatus::Observed);
    assert_eq!(serde_json::to_value(current.frame)?["update"]["items"],json!([]));
    worker.request_diagnostics(&registry)?;
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(_)));
    assert!(port.update_pending());
    // Closing owner drops the real pending frame and supersedes an edit
    // that has not yet been admitted to stdio.
    assert!(port.submit_text("discarded pending edit".into())?);
    port.close();assert_eq!(port.status(),WorkerStatus::Closing);
    assert!(port.take_current(NEW).is_none());
    worker.commands(&registry)?; // actual didClose/shutdown, not extra didChange
    assert_eq!(worker.receive(&registry)?,ServiceEvent::Shutdown);
    assert_eq!(port.status(),WorkerStatus::Retired); // actual fixture wait succeeded
    assert_eq!(worker.phase(),LspPhase::Exited);
    assert_eq!(fs::read_to_string(&file)?,OLD);
    Ok(())
}

#[test]
#[ignore="explicit controlled local semantic full/delta process; not installed server or physical editor painting"]
fn actual_editor_worker_semantic_full_delta_stale_and_null_distinct()->Result<()>{
    use litshop_lsp::editor_host::{EditorDelivery,EditorWorker,WorkerStatus};
    let temp=tempfile::tempdir()?;let root=fs::canonicalize(temp.path())?;
    let file=root.join("probe.f90");fs::write(&file,OLD)?;
    let python=fs::canonicalize("/usr/bin/python3")?;
    let peer=fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/semantic_stdio_peer.py"))?;
    let registry=configured(python,vec![peer.to_str().unwrap().into()])?;
    let mut service=LspService::start(launch(&registry,&[root.clone()])?,&registry,|spec|{
        let mut child=Command::new(spec.executable()).args(spec.args()).current_dir(spec.working_directory())
            .env_clear().env("PATH","/usr/bin:/bin").env("HOME",&root).env("PYTHONNOUSERSITE","1")
            .env("PYTHONDONTWRITEBYTECODE","1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
        let reader=BufReader::new(child.stdout.take().unwrap());let writer=child.stdin.take().unwrap();
        Ok(FixtureProcess{reader,writer,child,exited:false})
    })?;
    assert!(matches!(service.receive(&registry)?,ServiceEvent::Initialized(c) if c.semantic_delta&&c.semantic_legend.is_some()));
    let (mut worker,mut port)=EditorWorker::attach(service,&registry,Uuid::new_v4(),&file,1,OLD.into())?;
    worker.request_semantic_tokens(&registry)?;
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::SemanticTokensUpdated(_)));
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::DiagnosticsUpdated(_)));
    let ordered=port.take_updates(OLD);
    assert_eq!(ordered.len(),2);
    let [EditorDelivery::SemanticTokens(first),EditorDelivery::Diagnostics(diagnostic)]=ordered.as_slice()else{panic!("Expected ordered independent semantic and diagnostic slots")};
    assert!(first.frame.sequence<diagnostic.frame.sequence);
    assert_eq!(first.status,SemanticStatus::Observed);
    let json=serde_json::to_value(&first.frame)?;
    assert_eq!(json["update"]["kind"],"semanticTokens");assert_eq!(json["update"]["tokens"][0]["tokenType"],"variable");
    assert_eq!(json["update"]["tokens"][0]["modifiers"],json!(["readonly"]));
    assert!(json["update"]["resultId"].is_null()); // raw provider IDs private
    worker.request_semantic_tokens(&registry)?; // held; next change cancels
    assert!(port.submit_text(NEW.into())?);
    worker.commands(&registry)?;
    assert_eq!(worker.receive(&registry)?,ServiceEvent::Ignored);
    assert!(port.take_updates(NEW).is_empty());
    worker.request_semantic_tokens(&registry)?;
    assert!(matches!(worker.receive(&registry)?,ServiceEvent::SemanticTokensUpdated(_)));
    let mut current=port.take_updates(NEW);assert_eq!(current.len(),1);
    let EditorDelivery::SemanticTokens(delta)=current.pop().unwrap()else{panic!("Expected semantic replacement")};
    assert_eq!(delta.frame.stamp.revision,2);assert_eq!(delta.status,SemanticStatus::Observed);
    let json=serde_json::to_value(delta.frame)?;
    assert_eq!(json["update"]["tokens"][0]["tokenType"],"keyword");
    assert_eq!(json["update"]["tokens"][0]["modifiers"],json!([]));
    assert_eq!(&NEW[json["update"]["tokens"][0]["bytes"]["start"].as_u64().unwrap() as usize
        ..json["update"]["tokens"][0]["bytes"]["end"].as_u64().unwrap() as usize],"next");
    for (expected,items) in [
        (SemanticStatus::Observed,json!([])),
        (SemanticStatus::Unavailable(ProjectionUnavailable::NoResult),serde_json::Value::Null),
        (SemanticStatus::Observed,json!([{"range":{"start":{"line":1,"character":13},"end":{"line":1,"character":17}},
            "bytes":{"start":23,"end":27},"tokenType":"variable","modifiers":[]}])),
        (SemanticStatus::Unavailable(ProjectionUnavailable::Malformed),serde_json::Value::Null),
        (SemanticStatus::Observed,json!([])),
    ]{
        worker.request_semantic_tokens(&registry)?;
        assert!(matches!(worker.receive(&registry)?,ServiceEvent::SemanticTokensUpdated(_)));
        let mut deliveries=port.take_updates(NEW);assert_eq!(deliveries.len(),1);
        let EditorDelivery::SemanticTokens(delivery)=deliveries.pop().unwrap()else{panic!("Expected semantic replacement")};
        assert_eq!(delivery.status,expected);assert_eq!(serde_json::to_value(delivery.frame)?["update"]["tokens"],items);
    }
    port.close();worker.commands(&registry)?;
    assert_eq!(worker.receive(&registry)?,ServiceEvent::Shutdown);
    assert_eq!(port.status(),WorkerStatus::Retired);assert_eq!(fs::read_to_string(&file)?,OLD);
    Ok(())
}
