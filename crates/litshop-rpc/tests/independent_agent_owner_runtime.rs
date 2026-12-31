//! Actual native owner-port integration with persisted profile, real ACP peer
//! and normalized SQLite catalog. No HTTP, production credentials, or research.
#![cfg(unix)]
use anyhow::{Context, Result};
use litshop_plugins::{agent_profiles::{default_registry_path, AgentProfile, AgentRegistry}, execution_result_guard::ResultGuard};
use litshop_research::agent_chat_catalog::{ChatBody, ChatCatalog};
use litshop_rpc::independent_agent_owner_runtime::{
    IndependentAgentOwnerRuntime, OwnerAgentAction, OwnerAgentOutcome, OwnerAgentPhase, OwnerAgentView,
};
use std::{path::{Path,PathBuf}, process::Command, time::{Duration,Instant}};

fn wait(runtime: &mut IndependentAgentOwnerRuntime, chat: &str, f: impl Fn(&OwnerAgentView)->bool) -> Result<OwnerAgentView> {
    let until=Instant::now()+Duration::from_secs(20);
    loop {
        let view=runtime.status(chat)?;
        if f(&view) { return Ok(view); }
        assert!(!view.archive_failed && view.phase!=OwnerAgentPhase::Failed,
            "Actual native ACP actor failed: {:?}, {:?}",view.phase,view.outcome);
        anyhow::ensure!(Instant::now()<until,"Actual native ACP state did not arrive");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn actual_owner_runtime_explicit_profile_review_and_control() -> Result<()> {
    let temp=tempfile::tempdir()?;
    let root=temp.path().canonicalize()?.join(format!("litshop-native-owner-fixture-{}",uuid::Uuid::new_v4()));
    std::fs::create_dir(&root)?;
    for name in ["config/litshop","home","cache","data","tmp","chats"] { std::fs::create_dir_all(root.join(name))?; }
    let result=Command::new(std::env::current_exe()?)
        .args(["--exact","isolated_owner_runtime_worker","--ignored","--nocapture"])
        .env_clear().env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config"))
        .env("XDG_CACHE_HOME",root.join("cache")).env("XDG_DATA_HOME",root.join("data"))
        .env("TMPDIR",root.join("tmp")).env("LITSHOP_OWNER_RUNTIME_FIXTURE",&root).output()?;
    let stdout=String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success()&&stdout.contains("test isolated_owner_runtime_worker ... ok"),
        "Actual isolated owner runtime failed or did not run:\n{}\n{}",
        stdout,String::from_utf8_lossy(&result.stderr));
    Ok(())
}

#[test]
#[ignore="isolated owner-runtime fixture only"]
fn isolated_owner_runtime_worker() -> Result<()> {
    let root=PathBuf::from(std::env::var_os("LITSHOP_OWNER_RUNTIME_FIXTURE").context("isolated fixture root")?);
    let suffix=root.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix("litshop-native-owner-fixture-"))
        .context("Fresh isolated owner fixture root required")?;
    anyhow::ensure!(uuid::Uuid::parse_str(suffix)?.get_version_num()==4&&root.canonicalize()?==root,
        "Invalid isolated owner fixture identity");
    let config=root.join("config/litshop");
    let library=root.join("library");
    anyhow::ensure!(!library.exists()&&!config.join("agent-profiles.json").exists()
        &&!config.join("research-chats.sqlite3").exists(),"Fixture refuses existing owner records");
    drop(litshop_core::Library::open(&library)?);
    let registry=config.join("agent-profiles.json");
    assert_eq!(default_registry_path()?,registry);
    let mut profile=AgentProfile::new("Selected fixture".into(),Path::new(env!("CARGO_BIN_EXE_litshopd")).canonicalize()?)?;
    profile.args=vec!["--synthetic-acp-peer-v1".into()];
    profile.timeout_seconds=10;
    let mut profiles=AgentRegistry::load(&registry)?;
    profiles.insert(profile.clone())?;
    let mut strict=profile.clone(); strict.id=uuid::Uuid::new_v4().to_string();
    strict.name="Unavailable strict backend".into(); strict.require_os_isolation=true;
    profiles.insert(strict.clone())?;
    let mut outside=profile.clone(); outside.id=uuid::Uuid::new_v4().to_string(); outside.name="Unrelated cwd".into();
    outside.cwd=Some(root.join("home")); profiles.insert(outside.clone())?;
    profiles.save(&registry)?;

    let catalog_path=config.join("research-chats.sqlite3");
    let mut db=ChatCatalog::open(&catalog_path)?;
    let chat=ChatCatalog::new_id();let other=ChatCatalog::new_id();
    let first=db.insert_independent_at(&chat,&ChatBody::default(),&root.join("chats"),&library,true)?;
    db.insert_independent_at(&other,&ChatBody::default(),&root.join("chats"),&library,true)?;
    let legacy=ChatCatalog::new_id(); db.import_legacy(&legacy,&ChatBody::default())?;
    let mut runtime=IndependentAgentOwnerRuntime::open(&config,&library,ResultGuard::default())?;
    assert!(runtime.prepare_launch(&chat,first.revision,&profile.id,99).is_err());
    assert!(runtime.prepare_launch(&chat,first.revision,&strict.id,strict.revision).is_err());
    assert!(runtime.prepare_launch(&chat,first.revision,&outside.id,outside.revision).is_err());
    assert!(runtime.prepare_launch(&legacy,1,&profile.id,profile.revision).is_err());
    let review=runtime.prepare_launch(&chat,first.revision,&profile.id,profile.revision)?;
    assert_eq!(review.chat().id,chat);assert_eq!(review.launch().profile(),&profile);
    assert_eq!(review.workspace(),db.independent_workspace(&chat)?.as_path());
    assert!(!review.os_contained());
    assert!(runtime.start(review,false,|_|None).is_err());
    assert_eq!(runtime.status(&chat)?.phase,OwnerAgentPhase::Disconnected);

    // Real registry revision changes between preview and admission invalidate
    // the exact one-use review rather than selecting a new profile implicitly.
    let stale=runtime.prepare_launch(&chat,first.revision,&profile.id,profile.revision)?;
    let prior=profile.revision; profile.revision+=1; profile.name="Selected updated fixture".into();
    profiles=AgentRegistry::load(&registry)?;profiles.update(profile.clone(),prior)?;profiles.save(&registry)?;
    assert!(runtime.start(stale,true,|_|None).is_err());
    assert!(db.get(&chat)?.unwrap().body.messages.is_empty());

    let review=runtime.prepare_launch(&chat,first.revision,&profile.id,profile.revision)?;
    let epoch=runtime.start(review,true,|_|None)?;
    assert!(db.hold(&chat).is_err(),"Actual live session must hold catalog presence");
    let ready=wait(&mut runtime,&chat,|v|v.can_send())?;
    assert_eq!(ready.epoch.as_deref(),Some(epoch.as_str()));
    let newer=runtime.status(&chat)?;
    assert!(runtime.control(ready,OwnerAgentAction::Send("stale action".into()),true).is_err());
    // Any consumed/replaced view fails, and no raw browser capability exists.
    assert!(runtime.control(newer,OwnerAgentAction::Send("stale replacement".into()),true).is_err());
    let refused=runtime.status(&chat)?;
    assert!(runtime.control(refused,OwnerAgentAction::Send("not owner approved".into()),false).is_err());
    assert!(db.get(&chat)?.unwrap().body.messages.is_empty());
    let ready=runtime.status(&chat)?;
    let first_text="Actual native owner ACP 中文";
    let sent=runtime.control(ready,OwnerAgentAction::Send(first_text.into()),true)?;
    assert!(sent.history_persisted);assert!(sent.admitted_turn.is_some());
    let completed=wait(&mut runtime,&chat,|v|v.can_send()&&v.outcome==OwnerAgentOutcome::Completed)?;
    assert_eq!(completed.header.message_count,2);
    let saved=db.get(&chat)?.context("Durable chat missing")?;
    assert_eq!(saved.body.messages[0],(true,first_text.into()));
    assert!(!saved.body.messages[1].0&&saved.body.messages[1].1.contains(first_text));

    // A real cancellation after the actual provider text acknowledgement.
    let sent=runtime.control(completed,OwnerAgentAction::Send("Cancel actual request".into()),true)?;
    let turn=sent.admitted_turn.unwrap();
    let running=wait(&mut runtime,&chat,|v|v.can_cancel()&&v.active_turn==Some(turn)&&!v.preview_text.is_empty())?;
    runtime.control(running,OwnerAgentAction::Cancel,true)?;
    let cancelled=wait(&mut runtime,&chat,|v|v.can_send()&&matches!(v.outcome,OwnerAgentOutcome::Cancelled|OwnerAgentOutcome::CancelledBeforeDispatch))?;
    let count=cancelled.header.message_count;
    assert!(count>=3&&count<=4);
    runtime.control(cancelled,OwnerAgentAction::Close,true)?;
    let closed=wait(&mut runtime,&chat,|v|v.worker_reaped&&v.phase==OwnerAgentPhase::Closed)?;
    assert!(closed.can_start());assert!(db.hold(&chat).is_ok());
    assert_eq!(closed.header.message_count,count);

    // Fresh review/new epoch; prior history is durable but never replayed.
    let review=runtime.prepare_launch(&chat,closed.header.revision,&profile.id,profile.revision)?;
    let new_epoch=runtime.start(review,true,|_|None)?;
    assert_ne!(new_epoch,epoch);
    let reopened=wait(&mut runtime,&chat,|v|v.can_send())?;
    assert_eq!(reopened.header.message_count,count);
    // Actual owner ingress is projected before both transport and normalized
    // history. This is synthetic token-shaped text, not a real credential.
    let synthetic_key="sk-proj-SyntheticCode0123456789Example";
    let admitted=runtime.control(reopened,OwnerAgentAction::Send(format!("synthetic test {synthetic_key}")),true)?;
    assert!(admitted.history_persisted);
    let protected=wait(&mut runtime,&chat,|v|v.can_send()&&v.outcome==OwnerAgentOutcome::Completed)?;
    assert_eq!(protected.header.message_count,count+2);
    runtime.shutdown()?;
    let loaded=ChatCatalog::open_readonly(&catalog_path)?;
    let messages=loaded.get(&chat)?.unwrap().body.messages;
    assert_eq!(messages.len(),count+2);
    assert_eq!(messages[2],(true,"Cancel actual request".into()));
    assert!(messages[count].1.contains("******")&&!messages[count].1.contains(synthetic_key));
    assert!(!messages[count+1].0&&!messages[count+1].1.contains(synthetic_key));
    assert!(loaded.get(&other)?.unwrap().body.messages.is_empty());
    // Replacing a live workspace identity revokes the actor. No path is
    // implicitly re-adopted and no ordinary prompt is sent to the replacement.
    let review=runtime.prepare_launch(&other,1,&profile.id,profile.revision)?;
    runtime.start(review,true,|_|None)?;
    wait(&mut runtime,&other,|v|v.can_send())?;
    let workspace=db.independent_workspace(&other)?;
    std::fs::rename(&workspace,workspace.with_file_name("fixture-retired-workspace"))?;
    std::fs::create_dir(&workspace)?;
    assert!(runtime.status(&other).is_err());
    let _=runtime.shutdown();
    assert!(db.hold(&other).is_ok(),"Revoked actor must release presence after reaping");
    assert!(runtime.prepare_launch(&other,1,&profile.id,profile.revision).is_err());
    assert!(loaded.get(&other)?.unwrap().body.messages.is_empty());
    assert!(!root.join("studies").exists());
    Ok(())
}
