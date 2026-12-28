#![cfg(feature = "test-agent")]
use anyhow::Result;
use litshop_plugins::{acp::AcpClient, agent_profiles::{AgentProfile,AgentRegistry}};
use std::{fs,path::PathBuf};

#[test]
fn reviewed_profile_executes_real_acp_transport_without_implicit_launch()->Result<()>{
    let td=tempfile::tempdir()?;
    let path=td.path().join("agents.json");
    let program=PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"));
    let mut profile=AgentProfile::new("Synthetic ACP".into(),program)?;
    profile.cwd=Some(td.path().to_path_buf());
    profile.timeout_seconds=10;
    let mut registry=AgentRegistry::load(&path)?;registry.insert(profile)?;registry.save(&path)?;
    let registry=AgentRegistry::load(&path)?;
    let review=registry.profiles[0].review()?;
    assert_eq!(review.cwd(),Some(td.path().canonicalize()?.as_path()));
    assert!(AcpClient::spawn_reviewed(&review,false).is_err());
    let mut c=AcpClient::spawn_reviewed(&review,true)?;
    assert_eq!(c.initialize()?["protocolVersion"],1);
    let session=c.new_session()?;
    assert_eq!(c.prompt(&session,"synthetic question")?.text,"Answer [S1]");
    // No raw credential fields or environment values in serialized settings.
    let settings=fs::read_to_string(path)?;
    assert!(settings.contains("environment_refs")&&!settings.contains("trusted_external_process"));
    Ok(())
}

#[test]
fn reviewed_environment_child()->Result<()>{
    if std::env::var_os("LIT_AGENT_TEST_CHILD").is_none(){return Ok(())}
    let td=tempfile::tempdir()?;let path=td.path().join("agents.json");
    let mut p=AgentProfile::new("Owned environment fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")))?;
    p.args=vec!["--fixture-env-check".into()];p.environment_refs=vec!["LIT_AGENT_TEST_ALLOWED".into()];p.timeout_seconds=10;
    let mut registry=AgentRegistry::load(&path)?;registry.insert(p.clone())?;registry.save(&path)?;
    let raw=fs::read_to_string(&path)?;assert!(raw.contains("LIT_AGENT_TEST_ALLOWED")&&!raw.contains("owned-ref-value")&&!raw.contains("owned-ambient-value"));
    let mut c=AcpClient::spawn_reviewed(&p.review()?,true)?;c.initialize()?;let session=c.new_session()?;
    assert_eq!(c.prompt(&session,"environment fixture question")?.text,"Answer [S1]");
    // Absent explicitly selected variable cannot silently become ambient authority.
    p.environment_refs.push("LIT_AGENT_TEST_NONEXISTENT_FRESH".into());
    assert!(AcpClient::spawn_reviewed(&p.review()?,true).is_err());
    Ok(())
}
#[test]
fn actual_reviewed_environment_names_are_selectively_forwarded()->Result<()>{
    let output=std::process::Command::new(std::env::current_exe()?)
        .args(["--exact","reviewed_environment_child","--nocapture"])
        .env("LIT_AGENT_TEST_CHILD","1")
        .env("LIT_AGENT_TEST_ALLOWED","owned-ref-value")
        .env("LIT_AGENT_TEST_AMBIENT","owned-ambient-value")
        .env_remove("LIT_AGENT_TEST_NONEXISTENT_FRESH")
        .output()?;
    assert!(output.status.success(),"owned child fixture failed: {}",String::from_utf8_lossy(&output.stderr));Ok(())
}
