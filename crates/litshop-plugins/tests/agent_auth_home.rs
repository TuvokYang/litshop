#![cfg(feature = "test-agent")]
use anyhow::{Result,ensure};
use litshop_plugins::{acp::AcpClient, agent_profiles::{AgentProfile,default_registry_path}};
use std::path::PathBuf;

#[test]
fn auth_home_child() -> Result<()> {
    if std::env::var_os("LIT_AUTH_HOME_TEST_CHILD").is_none() { return Ok(()); }
    std::fs::create_dir_all(default_registry_path()?.parent().unwrap())?;
    let mut profile=AgentProfile::new("Synthetic isolated account".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")))?;
    profile.args=vec!["--fixture-auth-required".into(),"--fixture-persistent-auth".into()];
    profile.timeout_seconds=10;
    profile.persistent_auth_home=true;
    let review=profile.review()?;
    assert!(AcpClient::spawn_reviewed(&review,false).is_err());
    let mut client=AcpClient::spawn_reviewed(&review,true)?;
    client.initialize()?;
    assert_eq!(client.auth_status()?["state"],"unauthenticated");
    client.authenticate("fixture-login")?;
    assert_eq!(client.auth_status()?["state"],"authenticated");
    drop(client);
    let mut second=AcpClient::spawn_reviewed(&profile.review()?,true)?;
    second.initialize()?;
    assert_eq!(second.auth_status()?["state"],"authenticated");
    drop(second);
    let mut separate=profile.clone();separate.id="separate-profile".into();
    let mut third=AcpClient::spawn_reviewed(&separate.review()?,true)?;
    third.initialize()?;
    assert_eq!(third.auth_status()?["state"],"unauthenticated");
    profile.persistent_auth_home=false;
    let mut fourth=AcpClient::spawn_reviewed(&profile.review()?,true)?;
    fourth.initialize()?;
    assert_eq!(fourth.auth_status()?["state"],"unauthenticated");
    Ok(())
}

#[test]
fn actual_profile_auth_survives_process_restart_only_when_opted_in() -> Result<()> {
    let td=tempfile::tempdir()?;
    let output=std::process::Command::new(std::env::current_exe()?)
        .args(["--exact","auth_home_child","--nocapture"])
        .env("LIT_AUTH_HOME_TEST_CHILD","1")
        .env("XDG_CONFIG_HOME",td.path())
        .env("LOCALAPPDATA",td.path())
        .output()?;
    ensure!(output.status.success(),"synthetic actual ACP auth-home test failed: {}",String::from_utf8_lossy(&output.stdout));
    Ok(())
}
