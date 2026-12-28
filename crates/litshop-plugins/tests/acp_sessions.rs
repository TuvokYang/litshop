#![cfg(feature="test-agent")]
use litshop_plugins::{acp_sessions::{SessionManager,SessionPhase,SavedConversation,HistoryRestoreBlock},agent_profiles::AgentProfile};
use std::{path::PathBuf,time::{Instant,Duration},thread,fs};
fn wait(manager:&SessionManager,id:&str,phase:SessionPhase){
 let until=Instant::now()+Duration::from_secs(20);
 loop{let status=manager.status(id).unwrap();if status.phase==phase{return;}assert!(!matches!(status.phase,SessionPhase::Failed|SessionPhase::Closed),"unexpected terminal phase: {:?}",status);assert!(Instant::now()<until,"session deadline");thread::sleep(Duration::from_millis(10));}
}
#[test]
fn actual_independent_children_cancel_and_explicit_history(){
 let mut profile=AgentProfile::new("Owned fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"))).unwrap();profile.timeout_seconds=10;
 // Restore requires a stable explicitly reviewed cwd, not a recreated temp path.
 let workspace=tempfile::tempdir().unwrap();profile.cwd=Some(workspace.path().to_path_buf());
 let review=profile.review().unwrap();
 let mut manager=SessionManager::new();
 assert!(manager.open_new("denied".into(),review.clone(),vec![],false,|_|None).is_err());
 manager.open_new("a".into(),review.clone(),vec![],true,|_|None).unwrap();
 manager.open_new("b".into(),review.clone(),vec![],true,|_|None).unwrap();
 wait(&manager,"a",SessionPhase::Ready);wait(&manager,"b",SessionPhase::Ready);
 // Fixture intentionally returns the SAME remote mock session ID in separate
 // processes; local conversation/process namespaces must still never collide.
 assert_eq!(manager.status("a").unwrap().remote_id,manager.status("b").unwrap().remote_id);
 assert!(manager.send("a","unapproved".into(),false).is_err());
 let a=manager.send("a","wait for cancellation — only A".into(),true).unwrap();
 let b=manager.send("b","only B".into(),true).unwrap();
 wait(&manager,"b",SessionPhase::Ready);
 assert_eq!(manager.status("a").unwrap().phase,SessionPhase::Running);
 assert_eq!(manager.last_turn("b").unwrap().turn,b);
 assert_eq!(manager.last_turn("b").unwrap().result.text,"Answer [S1]");
 assert!(manager.send("a","busy".into(),true).is_err());
 assert!(manager.cancel("a",a+1).is_err());
 manager.cancel("a",a).unwrap();wait(&manager,"a",SessionPhase::Ready);
 assert_eq!(manager.last_turn("a").unwrap().result.stop_reason,"cancelled");
 let c=manager.send("a","after A cancellation".into(),true).unwrap();
 assert!(manager.cancel("a",a).is_err());wait(&manager,"a",SessionPhase::Ready);
 assert_eq!(manager.last_turn("a").unwrap().turn,c);
 let ah=manager.history("a").unwrap();let bh=manager.history("b").unwrap();
 assert!(ah.turns.iter().all(|t|!t.user_text.contains("only B")));
 assert!(bh.turns.iter().all(|t|!t.user_text.contains("only A")));
 assert!(manager.drain_updates("a").unwrap().iter().all(|e|e.local_id=="a"));
 assert!(manager.drain_updates("b").unwrap().iter().all(|e|e.local_id=="b"));
 let dir=tempfile::tempdir().unwrap();let path=dir.path().join("conversation.json");
 assert!(ah.save_new(&path,false).is_err());assert!(!path.exists());
 ah.save_new(&path,true).unwrap();assert!(ah.save_new(&path,true).is_err());
 let restored=SavedConversation::read(&path).unwrap();
 assert_eq!(restored.binding,ah.binding);assert_eq!(restored.turns.len(),ah.turns.len());
 let mut changed=profile.clone();changed.revision+=1;
 assert!(manager.open_saved(restored,changed.review().unwrap(),true,true,|_|None).is_err());
 manager.close("a").unwrap();manager.close("b").unwrap();
 wait(&manager,"a",SessionPhase::Closed);wait(&manager,"b",SessionPhase::Closed);
 let until=Instant::now()+Duration::from_secs(3);
 while manager.forget_closed("a").is_err(){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(10));}
 // Explicit load of the exact persisted profile+binary identity, no automatic
 // transcript resend. The fixture emits a specific replay update only.
 let saved=SavedConversation::read(&path).unwrap();
 manager.open_saved(saved,review.clone(),false,true,|_|None).unwrap();
 wait(&manager,"a",SessionPhase::Ready);
 let replay=manager.drain_updates("a").unwrap();
 assert!(replay.iter().any(|e|e.turn.is_none()&&matches!(&e.event,litshop_plugins::acp::AcpEvent::AgentText{text} if text=="Explicit replay")));
 let next=manager.send("a","one new explicit message".into(),true).unwrap();
 assert!(next>c);wait(&manager,"a",SessionPhase::Ready);
 assert_eq!(manager.last_turn("a").unwrap().user_text,"one new explicit message");
 manager.close("a").unwrap();wait(&manager,"a",SessionPhase::Closed);
}

#[test]
fn actual_close_during_initialization_is_bounded(){
 let mut profile=AgentProfile::new("Owned stalled fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"))).unwrap();profile.timeout_seconds=120;profile.args=vec!["--fixture-stall-init".into()];
 let mut manager=SessionManager::new();manager.open_new("opening".into(),profile.review().unwrap(),vec![],true,|_|None).unwrap();
 thread::sleep(Duration::from_millis(250));
 assert_eq!(manager.status("opening").unwrap().phase,SessionPhase::Opening);
 let start=Instant::now();manager.close("opening").unwrap();wait(&manager,"opening",SessionPhase::Closed);assert!(start.elapsed()<Duration::from_secs(5));
 assert!(manager.history("opening").is_err());
}


#[test]
fn temporary_workspace_history_export_remains_available_but_restore_is_denied_before_launch(){
 let mut profile=AgentProfile::new("Owned ephemeral fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"))).unwrap();profile.timeout_seconds=10;
 let review=profile.review().unwrap();assert!(review.cwd().is_none());
 let mut manager=SessionManager::new();
 manager.open_new("temp".into(),review.clone(),vec![],true,|_|None).unwrap();
 wait(&manager,"temp",SessionPhase::Ready);
 manager.send("temp","still exportable".into(),true).unwrap();wait(&manager,"temp",SessionPhase::Ready);
 let td=tempfile::tempdir().unwrap();let file=td.path().join("conversation.json");
 manager.history("temp").unwrap().save_new(&file,true).unwrap();
 assert_eq!(SavedConversation::read(&file).unwrap().turns[0].user_text,"still exportable");
 manager.close("temp").unwrap();wait(&manager,"temp",SessionPhase::Closed);
 let until=Instant::now()+Duration::from_secs(3);
 while manager.forget_closed("temp").is_err(){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(10));}
 for resume in [false,true]{
    let err=manager.open_saved(SavedConversation::read(&file).unwrap(),review.clone(),resume,true,|_|panic!("no auth on rejected restore")).unwrap_err();
    assert!(err.to_string().contains("originally configured stable working directory"));
    assert!(manager.status("temp").is_none());
 }
 assert!(file.is_file());
}


fn finish_and_forget(manager:&mut SessionManager,id:&str){
 manager.close(id).unwrap();wait(manager,id,SessionPhase::Closed);
 let until=Instant::now()+Duration::from_secs(3);
 while manager.forget_closed(id).is_err(){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(10));}
}
fn assert_block(manager:&mut SessionManager,history:SavedConversation,review:&litshop_plugins::agent_profiles::AgentLaunchReview,block:HistoryRestoreBlock){
 let id=history.local_id.clone();
 for resume in [false,true]{
    let err=manager.open_saved(history.clone(),review.clone(),resume,true,|_|panic!("no auth on blocked history")).unwrap_err();
    assert_eq!(err.downcast_ref::<HistoryRestoreBlock>(),Some(&block));
    assert!(manager.status(&id).is_none());
 }
}
#[test]
fn fixed_directory_history_binds_object_not_only_path_and_legacy_stays_exportable(){
 let td=tempfile::tempdir().unwrap();let cwd=td.path().join("fixed");fs::create_dir(&cwd).unwrap();
 let mut profile=AgentProfile::new("Owned fixed folder".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"))).unwrap();profile.cwd=Some(cwd.clone());profile.timeout_seconds=10;
 let reviewed=profile.review().unwrap();let fingerprint=reviewed.cwd_fingerprint().unwrap().to_owned();
 let mut manager=SessionManager::new();
 manager.open_new("fixed".into(),reviewed.clone(),vec![],true,|_|None).unwrap();
 wait(&manager,"fixed",SessionPhase::Ready);
 manager.send("fixed","approved synthetic message".into(),true).unwrap();wait(&manager,"fixed",SessionPhase::Ready);
 let history=manager.history("fixed").unwrap();assert_eq!(history.format,2);assert_eq!(history.binding.cwd_fingerprint.as_deref(),Some(fingerprint.as_str()));
 let path=td.path().join("v2.json");history.save_new(&path,true).unwrap();
 let json=fs::read_to_string(&path).unwrap();assert!(!json.contains(cwd.to_str().unwrap()));assert!(json.contains(&fingerprint));
 finish_and_forget(&mut manager,"fixed");
 // Directory contents and associated mtime/ctime legitimately change.
 fs::write(cwd.join("ordinary-agent-output.txt"),"owned output").unwrap();
 let still=profile.review().unwrap();assert_eq!(still.cwd_fingerprint(),Some(fingerprint.as_str()));
 let persisted=SavedConversation::read(&path).unwrap();
 assert!(persisted.check_restore_binding(&still).is_ok());
 manager.open_saved(persisted.clone(),still,false,true,|_|None).unwrap();
 wait(&manager,"fixed",SessionPhase::Ready);finish_and_forget(&mut manager,"fixed");
 // A genuine legacy format-1 file may be read/exported, never promoted into
 // an invented v2 workspace proof merely by selecting the current profile.
 let mut old=serde_json::to_value(&persisted).unwrap();old["format"]=serde_json::json!(1);old["binding"].as_object_mut().unwrap().remove("cwd_fingerprint");
 let legacy=td.path().join("legacy.json");fs::write(&legacy,serde_json::to_vec(&old).unwrap()).unwrap();
 let loaded=SavedConversation::read(&legacy).unwrap();assert_eq!(loaded.format,1);assert_eq!(loaded.turns[0].user_text,"approved synthetic message");
 let copied=td.path().join("legacy-export.json");loaded.save_new(&copied,true).unwrap();
 assert_eq!(SavedConversation::read(&copied).unwrap().format,1);
 assert_block(&mut manager,loaded,&reviewed,HistoryRestoreBlock::Legacy);
 // Different object at byte-identical canonical path: both a fresh profile
 // review and an old stale review must fail before any child is started.
 fs::rename(&cwd,td.path().join("old-fixed")).unwrap();fs::create_dir(&cwd).unwrap();
 let changed=profile.review().unwrap();assert_eq!(reviewed.cwd(),changed.cwd());assert_ne!(reviewed.cwd_fingerprint(),changed.cwd_fingerprint());
 assert_block(&mut manager,persisted.clone(),&changed,HistoryRestoreBlock::DirectoryChanged);
 assert_block(&mut manager,persisted,&reviewed,HistoryRestoreBlock::DirectoryChanged);
 assert!(litshop_plugins::acp::AcpClient::spawn_reviewed(&reviewed,true).is_err());
 assert!(td.path().join("old-fixed/ordinary-agent-output.txt").is_file());
}

#[cfg(unix)]
#[test]
fn configured_symlink_retarget_is_denied_for_same_profile_revision(){
 use std::os::unix::fs::symlink;
 let td=tempfile::tempdir().unwrap();let a=td.path().join("a");let b=td.path().join("b");fs::create_dir(&a).unwrap();fs::create_dir(&b).unwrap();
 let alias=td.path().join("selected");symlink(&a,&alias).unwrap();
 let mut profile=AgentProfile::new("Owned symlink fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"))).unwrap();profile.cwd=Some(alias.clone());profile.timeout_seconds=10;
 let original=profile.review().unwrap();let mut manager=SessionManager::new();
 manager.open_new("aliased".into(),original.clone(),vec![],true,|_|None).unwrap();wait(&manager,"aliased",SessionPhase::Ready);
 let history=manager.history("aliased").unwrap();finish_and_forget(&mut manager,"aliased");
 fs::remove_file(&alias).unwrap();symlink(&b,&alias).unwrap();
 let revised=profile.review().unwrap();assert_eq!(original.profile().revision,revised.profile().revision);assert_eq!(original.sha256(),revised.sha256());
 assert_ne!(original.cwd(),revised.cwd());assert_ne!(original.cwd_fingerprint(),revised.cwd_fingerprint());
 assert_block(&mut manager,history.clone(),&revised,HistoryRestoreBlock::DirectoryChanged);
 assert_block(&mut manager,history,&original,HistoryRestoreBlock::DirectoryChanged);
 assert!(a.is_dir()&&b.is_dir());
}

#[cfg(target_os="linux")]
#[test]
fn actual_managed_child_uses_approved_cwd_and_keeps_lease_until_exit() -> anyhow::Result<()> {
    use litshop_plugins::managed_workspace::{WorkspacePreview,ManagedLease};
    use std::os::unix::fs::DirBuilderExt;
    let td=tempfile::Builder::new().prefix(".managed-session-").tempdir_in(std::env::current_dir()?.canonicalize()?)?;
    let root=td.path().join("private"); let library=td.path().join("library");
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    fs::DirBuilder::new().mode(0o700).create(&library)?;
    let mut p=AgentProfile::new("owned managed fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")))?;
    p.args=vec!["--fixture-managed-cwd".into()];p.timeout_seconds=10;
    let review=p.review()?;
    let mut manager=SessionManager::new();
    let denied=WorkspacePreview::new(&root,&library,review.clone())?;
    assert!(manager.open_new_managed("denied".into(),review.clone(),denied,vec![],false,|_|None).is_err());
    assert_eq!(fs::read_dir(&root)?.count(),0);
    let a=WorkspacePreview::new(&root,&library,review.clone())?;
    let aid=a.id();let acwd=a.proposed_path();
    let b=WorkspacePreview::new(&root,&library,review.clone())?;
    let bid=b.id();let bcwd=b.proposed_path();
    manager.open_new_managed("a".into(),review.clone(),a,vec![],true,|_|None)?;
    manager.open_new_managed("b".into(),review.clone(),b,vec![],true,|_|None)?;
    wait(&manager,"a",SessionPhase::Ready);wait(&manager,"b",SessionPhase::Ready);
    assert_ne!(acwd,bcwd);
    for path in [&acwd,&bcwd]{assert_eq!(fs::read(path.join("owned-marker"))?,b"retained child cwd");}
    assert!(ManagedLease::reopen(&root,&library,&aid,&review,true).is_err());
    assert!(ManagedLease::reopen(&root,&library,&bid,&review,true).is_err());
    manager.send("a","owned prompt".into(),true)?;wait(&manager,"a",SessionPhase::Ready);
    let history=manager.history("a")?;
    assert!(history.binding.cwd_fingerprint.is_none());
    assert_eq!(history.format,3);
    assert_eq!(history.binding.managed.as_ref().unwrap().workspace_id,aid);
    assert!(history.preview_managed_restore(&root,&library,review.clone()).is_err()); // leased
    finish_and_forget(&mut manager,"a");
    assert_block(&mut manager,history.clone(),&review,HistoryRestoreBlock::Managed);
    let historyfile=td.path().join("managed.json");
    history.save_new(&historyfile,true)?;
    let raw=fs::read_to_string(&historyfile)?;
    assert!(!raw.contains(acwd.to_str().unwrap()));
    let history=SavedConversation::read(&historyfile)?;
    let mut forged=history.clone();forged.remote_id="different-session".into();
    assert!(forged.preview_managed_restore(&root,&library,review.clone()).is_err());
    let mut forged=history.clone();forged.binding.managed.as_mut().unwrap().registration_sha256="0".repeat(64);
    assert!(forged.preview_managed_restore(&root,&library,review.clone()).is_err());
    let denied=history.preview_managed_restore(&root,&library,review.clone())?;
    assert!(manager.open_saved_managed(history.clone(),review.clone(),denied,false,false,|_|None).is_err());
    let preview=history.preview_managed_restore(&root,&library,review.clone())?;
    assert_eq!(preview.proposed_path(),acwd);
    manager.open_saved_managed(history.clone(),review.clone(),preview,false,true,|_|None)?;
    wait(&manager,"a",SessionPhase::Ready);
    assert!(ManagedLease::reopen(&root,&library,&aid,&review,true).is_err());
    assert_eq!(manager.history("a")?.turns.len(),1);
    let restored=manager.send("a","one new explicit prompt".into(),true)?;
    assert!(restored>history.turns[0].turn); wait(&manager,"a",SessionPhase::Ready);
    let saved_again=manager.history("a")?;
    assert_eq!(saved_again.binding,history.binding);
    finish_and_forget(&mut manager,"a");
    let preview=saved_again.preview_managed_restore(&root,&library,review.clone())?;
    manager.open_saved_managed(saved_again,review.clone(),preview,true,true,|_|None)?;
    wait(&manager,"a",SessionPhase::Ready);finish_and_forget(&mut manager,"a");
    let retained=ManagedLease::reopen(&root,&library,&aid,&review,true)?;
    assert_eq!(retained.path(),acwd);
    assert_eq!(fs::read(acwd.join("owned-marker"))?,b"retained child cwd");
    assert!(ManagedLease::reopen(&root,&library,&bid,&review,true).is_err());
    finish_and_forget(&mut manager,"b");
    assert!(ManagedLease::reopen(&root,&library,&bid,&review,true).is_ok());
    drop(retained);
    let stale=history.preview_managed_restore(&root,&library,review.clone())?;
    fs::rename(&acwd,acwd.with_file_name("retained-original"))?;
    fs::DirBuilder::new().mode(0o700).create(&acwd)?;
    assert!(manager.open_saved_managed(history,review.clone(),stale,true,true,|_|None).is_err());
    let old=WorkspacePreview::new(&root,&library,review.clone())?.approve(true)?;
    let old_path=old.path().to_owned();let old_id=old.id();drop(old);
    assert!(old_path.is_dir()&&!old_path.parent().unwrap().join("history-binding.json").exists());
    assert!(ManagedLease::reopen(&root,&library,&old_id,&review,true).is_ok());
    Ok(())
}

#[cfg(target_os="linux")]
#[test]
fn actual_managed_session_owner_verification_and_reopen() -> anyhow::Result<()> {
    use litshop_plugins::{managed_workspace::WorkspacePreview,research_verification::{ArtifactSelection,ArtifactRole,ReceiptSelection}};
    use std::os::unix::fs::DirBuilderExt;
    fn result<T>(job:&litshop_plugins::acp_sessions::VerificationJob<T>)->anyhow::Result<T>{
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(20);
        loop{match job.try_recv(){
            Ok(r)=>return r,
            Err(std::sync::mpsc::TryRecvError::Empty) if std::time::Instant::now()<deadline=>std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(e)=>return Err(e.into()),
        }}
    }
    let td=tempfile::Builder::new().prefix(".verification-session-").tempdir_in(std::env::current_dir()?.canonicalize()?)?;
    let root=td.path().join("private");let library=td.path().join("library");
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    fs::DirBuilder::new().mode(0o700).create(&library)?;
    let mut p=AgentProfile::new("owned verify fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")))?;
    p.args=vec!["--fixture-managed-cwd".into()];p.timeout_seconds=10;
    let launch=p.review()?;let mut manager=SessionManager::new();
    let preview=WorkspacePreview::new(&root,&library,launch.clone())?;
    let cwd=preview.proposed_path();
    manager.open_new_managed("a".into(),launch.clone(),preview,vec![],true,|_|None)?;
    wait(&manager,"a",SessionPhase::Ready);
    assert_eq!(manager.managed_verification_path("a")?,cwd);
    fs::write(cwd.join("result.txt"),b"synthetic result")?;
    let selected=vec![ArtifactSelection::new("owned-marker".into(),ArtifactRole::Input)?,ArtifactSelection::new("result.txt".into(),ArtifactRole::Output)?];
    let method="Synthetic fixture; inert description".to_owned();
    let denied=manager.prepare_verification("a",selected.clone(),method.clone())?;
    assert!(manager.approve_verification("a",denied,false).is_err());
    let pending=manager.prepare_verification("a",selected.clone(),method.clone())?;
    fs::write(cwd.join("result.txt"),b"changed")?;
    assert!(manager.approve_verification("a",pending,true).is_err());
    let job=manager.prepare_verification_job("a",selected,method)?;
    let review=result(&job)?;
    assert!(manager.approve_verification_job("a",manager.prepare_verification("a",vec![
        ArtifactSelection::new("owned-marker".into(),ArtifactRole::Input)?,
        ArtifactSelection::new("result.txt".into(),ArtifactRole::Output)?],"denied".into())?,false).is_err());
    let approval=manager.approve_verification_job("a",review,true)?;
    let (committed,digest)=result(&approval)?;
    assert_eq!(committed.status,"owner_reviewed_artifact_hashes");
    assert_eq!(committed.artifacts.len(),2);
    let path=cwd.parent().unwrap().join(format!("verification-{}.json",committed.receipt_id));
    let saved=fs::read(&path)?;
    let selection=ReceiptSelection::new(committed.receipt_id,digest)?;
    let history=manager.history("a")?;
    finish_and_forget(&mut manager,"a");
    assert!(manager.prepare_verification_reopen("a",selection.clone()).is_err());
    let restored=history.preview_managed_restore(&root,&library,launch.clone())?;
    manager.open_saved_managed(history,launch,restored,false,true,|_|None)?;
    wait(&manager,"a",SessionPhase::Ready);
    let job=manager.prepare_verification_reopen_job("a",selection.clone())?;
    let reopen=result(&job)?;
    let approval=manager.approve_verification_reopen_job("a",reopen,true)?;
    let (reverified,_)=result(&approval)?;
    assert_eq!(reverified.status,"owner_reverified_artifact_hashes");
    assert_eq!(fs::read(&path)?,saved);
    let stale=manager.prepare_verification_reopen("a",selection)?;
    manager.close("a")?;
    assert!(manager.approve_verification_reopen("a",stale,true).is_err());
    finish_and_forget(&mut manager,"a");
    Ok(())
}
