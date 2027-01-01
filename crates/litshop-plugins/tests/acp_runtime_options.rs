#![cfg(feature = "test-agent")]
use litshop_plugins::{
    acp::AcpClient,
    acp_sessions::{SessionManager, SessionPhase},
    agent_profiles::{AgentProfile, AgentRegistry},
    agent_runtime_options::{AgyOptions, ContextBudget},
};
use std::{
    fs, thread,
    time::{Duration, Instant},
};

#[test]
fn saved_profile_launches_exact_agy_args_and_caps_next_turn_before_transmission(
) -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let binary = tmp
        .path()
        .join(if cfg!(windows) { "agy.exe" } else { "agy" });
    fs::copy(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture"), &binary)?;
    let mut p = AgentProfile::new("Papers".into(), binary)?;
    p.args = vec!["acp".into(), "--process-per-session".into()];
    p.agy = AgyOptions {
        agent: "papers".into(),
        sandbox: true,
        ..AgyOptions::default()
    };
    // A plain ACP profile must preserve its unmodified provider defaults.
    assert!(!p.launch_args()?.iter().any(|s|s.starts_with("--include-default-customizations")));
    p.research_access=litshop_plugins::agent_profiles::ResearchAccess::Read;
    let mut contradictory=p.clone();
    contradictory.args.push("--include-default-customizations=true".into());
    assert!(contradictory.review().is_err());
    p.context_budget = ContextBudget::parse("25")?;
    let reg = tmp.path().join("profiles.json");
    let mut registry = AgentRegistry::load(&reg)?;
    registry.insert(p.clone())?;
    registry.save(&reg)?;
    let restored = AgentRegistry::load(&reg)?.profiles.pop().unwrap();
    assert_eq!(restored, p);
    let mut bad = p.clone();
    bad.agy.disable_telemetry = true;
    // This older fixture binary's help deliberately does not advertise it.
    assert!(AcpClient::spawn_reviewed(&bad.review()?, true)
        .err()
        .unwrap()
        .to_string()
        .contains("--disable-telemetry"));
    let mut manager = SessionManager::new();
    let id = "budget-agent";
    manager.open_new(id.into(), restored.review()?, vec![], true, |_| None)?;
    let wait = |manager: &SessionManager,
                pred: fn(&litshop_plugins::acp_sessions::SessionStatus) -> bool| {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let s = manager.status(id).unwrap();
            assert_ne!(s.phase, SessionPhase::Failed, "{:?}", s.error);
            if pred(&s) {
                break s;
            }
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
    };
    let s = wait(&manager, |s| s.phase == SessionPhase::Ready);
    assert!(s.usage.context.is_none());
    assert!(litshop_plugins::agent_profiles::ProfileUseLease::exclusive(
        &litshop_plugins::agent_profiles::default_registry_path()?, &p.id).is_err());
    assert!(manager.send(id, "𐀀".repeat(7), true).is_err()); // 28 wire bytes, not 7
    assert_eq!(manager.send(id, "first".into(), true)?, 1);
    let s = wait(&manager, |s| s.completed_turn == Some(1));
    let u = s.usage.context.as_ref().unwrap();
    assert_eq!((u.used, u.size), (11, 100)); // provider capacity remains truthful
    assert!(manager.send(id, "x".repeat(15), true).is_err()); // 11+15 > host 25
    assert_eq!(manager.send(id, "x".repeat(14), true)?, 2);
    wait(&manager, |s| s.completed_turn == Some(2));
    manager.close(id)?;
    Ok(())
}

#[test]
fn manually_selected_antigravity_alias_cannot_use_fixed_or_nonempty_workspace() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    // The same controlled ACP fixture as the other runtime tests; no vendor
    // credentials, installation or network is needed. Name it the alias that
    // the settings path already recognizes.
    let aliases: &[&str] = if cfg!(windows) {
        &["antigravity.exe","cli_windows_x64.exe","cli_windows_arm64.exe"]
    } else {
        &["antigravity"]
    };
    let chosen_workspace = tmp.path().join("chosen");
    fs::create_dir(&chosen_workspace)?;
    let untouched = chosen_workspace.join("user-data");
    fs::write(&untouched, b"do not expose to provider")?;
    for alias in aliases {
        let binary = tmp.path().join(alias);
        fs::copy(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture"), &binary)?;
        let mut p = AgentProfile::new("Manual Antigravity".into(), binary)?;
        p.args = vec!["acp".into()];
        p.cwd = Some(chosen_workspace.clone());

        // An ordinary, non-research launch must receive the same workspace gate.
        let review = p.review()?;
        let mut manager = SessionManager::new();
        let rejected = manager
            .open_new("manual-alias".into(), review.clone(), vec![], true, |_| None)
            .unwrap_err();
        assert!(rejected.to_string().contains("private temporary or reviewed managed workspace"));
        assert!(manager.status("manual-alias").is_none());

        // The lower-level reviewed ACP entry point must also refuse to spawn in
        // the nonempty chosen workspace. Original bytes remain untouched.
        let rejected = AcpClient::spawn_reviewed(&review, true)
            .err()
            .expect("manual alias must use an empty workspace");
        assert!(rejected.to_string().contains("empty process workspace"));
        assert_eq!(fs::read(&untouched)?, b"do not expose to provider");
    }
    Ok(())
}

#[test]
fn preferences_apply_after_negotiation_for_agents_without_preflight_options() -> anyhow::Result<()>
{
    use litshop_plugins::agent_profiles::{ConfigValue, ProfileChoice};
    let mut p = AgentProfile::new(
        "Live-only fixture".into(),
        std::path::PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture")),
    )?;
    let select = |id: &str, value: &str| ProfileChoice {
        id: id.into(),
        value: ConfigValue::Select(value.into()),
    };
    p.config_choices = vec![
        select("thought", "max"),
        select("model", "large"),
        select("mode", "plan"),
        select("unknown", "anything"),
    ];
    let mut manager = SessionManager::new();
    let id = "configured-live";
    manager.open_new(
        id.into(),
        p.review()?,
        p.config_choices.iter().map(|c| c.acp()).collect(),
        true,
        |_| None,
    )?;
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let s = manager.status(id).unwrap();
        assert_ne!(s.phase, SessionPhase::Failed, "{:?}", s.error);
        if s.phase == SessionPhase::Ready {
            let caps = s.negotiated.as_ref().unwrap();
            assert!(!caps.option_defaults);
            for (k, v) in [("model", "large"), ("thought", "max")] {
                assert_eq!(
                    caps.options.iter().find(|o| o.id == k).unwrap().current,
                    ConfigValue::Select(v.into())
                );
            }
            assert!(s.runtime_error.as_deref().unwrap().contains("Ignored 2"));
            break;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
    }
    manager.close(id)?;
    Ok(())
}
