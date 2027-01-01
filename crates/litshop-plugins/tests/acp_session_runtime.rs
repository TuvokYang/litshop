#![cfg(feature = "test-agent")]
use litshop_plugins::{
    acp::AcpEvent,
    acp_sessions::{SessionManager, SessionPhase, SessionStatus},
    agent_profiles::{AgentProfile, ConfigValue},
    agent_telemetry::CumulativeUsage,
};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
fn wait(
    manager: &SessionManager,
    id: &str,
    predicate: impl Fn(&SessionStatus) -> bool,
) -> SessionStatus {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let s = manager.status(id).unwrap();
        if predicate(&s) {
            return s;
        }
        assert!(
            !matches!(s.phase, SessionPhase::Failed | SessionPhase::Closed),
            "unexpected session failure: {s:?}"
        );
        assert!(Instant::now() < deadline, "session runtime deadline: {s:?}");
        thread::sleep(Duration::from_millis(10));
    }
}
fn current(s: &SessionStatus, id: &str) -> ConfigValue {
    s.negotiated
        .as_ref()
        .unwrap()
        .options
        .iter()
        .find(|o| o.id == id)
        .unwrap()
        .current
        .clone()
}
fn select(s: &str) -> ConfigValue {
    ConfigValue::Select(s.to_owned())
}
#[test]
fn actual_session_config_idle_updates_exact_cas_and_provider_dependency_state() {
    let mut profile = AgentProfile::new(
        "Runtime config fixture".into(),
        PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture")),
    )
    .unwrap();
    profile.timeout_seconds = 10;
    let review = profile.review().unwrap();
    let mut manager = SessionManager::new();
    manager
        .open_new("a".into(), review.clone(), vec![], true, |_| None)
        .unwrap();
    manager
        .open_new("b".into(), review, vec![], true, |_| None)
        .unwrap();
    let ready =
        |s: &SessionStatus| s.phase == SessionPhase::Ready && !s.config_pending && !s.quota_pending;
    let a = wait(&manager, "a", |s| {
        ready(s) && current(s, "thought") == select("high")
    });
    let b = wait(&manager, "b", |s| {
        ready(s) && current(s, "thought") == select("high")
    });
    assert!(a.config_revision >= 2);
    assert_eq!(a.started_turn_count,Some(0));
    assert_eq!(b.started_turn_count,Some(0));
    assert_eq!(current(&a, "model"), select("small"));
    assert_eq!(
        a.negotiated.as_ref().unwrap().current_model,
        None,
        "modern model takes precedence"
    );
    assert_eq!(
        a.negotiated.as_ref().unwrap().current_mode.as_deref(),
        Some("legacy-mode")
    );
    let categories = a
        .negotiated
        .as_ref()
        .unwrap()
        .options
        .iter()
        .map(|o| o.category.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(
        categories,
        vec![
            Some("model"),
            Some("thought_level"),
            Some("model_config"),
            Some("speed")
        ]
    );
    assert!(!a.supports_account_quota);
    assert!(manager.refresh_account_quota("a").is_err());
    assert!(manager
        .set_config_option("a", a.config_revision - 1, "model", select("large"))
        .is_err());
    assert!(manager
        .set_config_option("a", a.config_revision, "unadvertised", select("large"))
        .is_err());
    assert!(manager
        .set_config_option("a", a.config_revision, "thought", select("max"))
        .is_err());
    assert!(manager
        .set_config_option("a", a.config_revision, "speed", select("true"))
        .is_err());

    manager
        .set_config_option("a", a.config_revision, "model", select("large"))
        .unwrap();
    assert!(manager.status("a").unwrap().config_pending);
    assert!(manager
        .send("a", "must not overlap config".into(), true)
        .is_err());
    assert_eq!(manager.status("a").unwrap().started_turn_count,Some(0));
    assert!(manager
        .set_config_option("a", a.config_revision, "speed", ConfigValue::Boolean(true))
        .is_err());
    let changed = wait(&manager, "a", |s| {
        ready(s) && current(s, "model") == select("large")
    });
    assert!(
        changed.config_revision > a.config_revision
            && changed.runtime_revision > a.runtime_revision
    );
    assert_eq!(current(&changed, "thought"), select("max"));
    assert_eq!(current(&changed, "context"), select("1m"));
    let effort = changed
        .negotiated
        .as_ref()
        .unwrap()
        .options
        .iter()
        .find(|o| o.id == "thought")
        .unwrap();
    assert_eq!(
        effort
            .values
            .iter()
            .map(|(v, _)| v.clone())
            .collect::<Vec<_>>(),
        vec![select("medium"), select("max")]
    );
    assert_eq!(
        current(&manager.status("b").unwrap(), "model"),
        select("small")
    );
    assert_eq!(
        manager.status("b").unwrap().config_revision,
        b.config_revision
    );
    assert!(manager
        .set_config_option("a", a.config_revision, "speed", ConfigValue::Boolean(true))
        .is_err());
    manager
        .set_config_option(
            "a",
            changed.config_revision,
            "speed",
            ConfigValue::Boolean(true),
        )
        .unwrap();
    let fast = wait(&manager, "a", |s| {
        ready(s) && current(s, "speed") == ConfigValue::Boolean(true)
    });
    manager
        .set_config_option("a", fast.config_revision, "context", select("200k"))
        .unwrap();
    let rejected = wait(&manager, "a", |s| ready(s) && s.runtime_error.is_some());
    assert_eq!(current(&rejected, "context"), select("1m"));
    assert!(rejected.config_revision > fast.config_revision);
    assert!(manager.set_config_option("a", rejected.config_revision, "context", select("200k")).is_err());
    assert!(manager.set_config_option("a", fast.config_revision, "context", select("2m")).is_err());
    manager.set_config_option("a", rejected.config_revision, "context", select("2m")).unwrap();
    let after_rejection=wait(&manager,"a",|s|ready(s)&&current(s,"context")==select("2m"));
    assert!(after_rejection.runtime_error.is_none());
    let turn = manager
        .send("a", "owned fixture prompt".into(), true)
        .unwrap();
    assert_eq!(manager.status("a").unwrap().phase, SessionPhase::Running);
    assert_eq!(manager.status("a").unwrap().started_turn_count,Some(1));
    assert_eq!(manager.status("b").unwrap().started_turn_count,Some(0));
    assert!(manager
        .set_config_option(
            "a",
            after_rejection.config_revision,
            "speed",
            ConfigValue::Boolean(false)
        )
        .is_err());
    let done = wait(&manager, "a", |s| {
        ready(s) && s.completed_turn == Some(turn)
    });
    assert_eq!(current(&done, "thought"), select("medium"));
    assert_eq!(done.started_turn_count,Some(1));
    assert!(done.config_revision > rejected.config_revision);
    assert!(done.runtime_error.is_none());
    assert_eq!(done.usage.context.as_ref().unwrap().used, 17);
    assert_eq!(done.usage.context.as_ref().unwrap().size, 100);
    assert!(
        matches!(&done.usage.context.as_ref().unwrap().cumulative,CumulativeUsage::Reported(n) if n.total_tokens==30)
    );
    assert_eq!(
        done.usage.model_call.as_ref().unwrap().counts.total_tokens,
        9
    );
    assert_eq!(done.usage.turn.as_ref().unwrap().counts.total_tokens, 9);
    let persisted = serde_json::to_value(manager.history("a").unwrap()).unwrap();
    assert!(persisted.get("usage").is_none() && persisted.get("configOptions").is_none());
    let persisted_text = persisted.to_string();
    assert!(
        !persisted_text.contains("total_tokens")
            && !persisted_text.contains("account_quota")
            && !persisted_text.contains("configOptions")
    );
    assert!(manager
        .drain_updates("a")
        .unwrap()
        .iter()
        .all(|u| !matches!(
            u.event,
            AcpEvent::ConfigOptions { .. } | AcpEvent::Telemetry { .. }
        )));
    manager.close("a").unwrap();
    manager.close("b").unwrap();
    wait(&manager, "a", |s| s.phase == SessionPhase::Closed);
    wait(&manager, "b", |s| s.phase == SessionPhase::Closed);
}

#[test]
fn actual_capability_gated_quota_refresh_and_typed_turn_usage() {
    let mut profile = AgentProfile::new(
        "Telemetry fixture".into(),
        PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),
    )
    .unwrap();
    profile.args = vec!["--fixture-telemetry".into()];
    profile.timeout_seconds = 10;
    let mut manager = SessionManager::new();
    manager
        .open_new(
            "quota".into(),
            profile.review().unwrap(),
            vec![],
            true,
            |_| None,
        )
        .unwrap();
    let percent = |s: &SessionStatus| {
        s.usage
            .account_quota
            .as_ref()
            .and_then(|q| q.pools.first())
            .and_then(|p| p.meters.first())
            .and_then(|m| m.used_percent)
    };
    let first = wait(&manager, "quota", |s| {
        s.phase == SessionPhase::Ready && s.supports_account_quota && percent(s) == Some(30.)
    });
    assert_eq!(current(&first, "model"), select("b"));
    // Explicit local request; the first quota/status response is 20, the
    // earlier notification inside that exchange says 10 and must lose.
    manager.refresh_account_quota("quota").unwrap();
    let one = wait(&manager, "quota", |s| {
        !s.quota_pending && percent(s) == Some(20.)
    });
    assert!(one.runtime_revision > first.runtime_revision);
    assert_eq!(one.config_revision, first.config_revision);
    manager.refresh_account_quota("quota").unwrap();
    let two = wait(&manager, "quota", |s| {
        !s.quota_pending && percent(s) == Some(40.)
    });
    assert_eq!(current(&two, "model"), select("a"));
    assert!(two.config_revision > one.config_revision);
    // A rejected third actual request is unknown, not stale 40 or fake zero.
    manager.refresh_account_quota("quota").unwrap();
    let pending=manager.status("quota").unwrap();
    assert!(pending.quota_pending && pending.usage.account_quota.is_none());
    let denied = wait(&manager, "quota", |s| {
        !s.quota_pending && s.runtime_error.is_some()
    });
    assert!(denied.usage.account_quota.is_none());
    assert_eq!(current(&denied,"model"), select("b"));
    assert!(denied.config_revision>two.config_revision);
    assert!(manager.set_config_option("quota",denied.config_revision,"model",select("a")).is_err());
    manager.set_config_option("quota",denied.config_revision,"model",select("c")).unwrap();
    let fresh=wait(&manager,"quota",|s|s.phase==SessionPhase::Ready&&!s.config_pending&&current(s,"model")==select("c"));
    assert!(fresh.runtime_error.is_none());
    let turn = manager
        .send("quota", "owned telemetry fixture".into(), true)
        .unwrap();
    let done = wait(&manager, "quota", |s| {
        s.phase == SessionPhase::Ready && s.completed_turn == Some(turn)
    });
    assert_eq!(done.usage.context.as_ref().unwrap().used, 12);
    assert_eq!(
        done.usage.model_call.as_ref().unwrap().counts.total_tokens,
        7
    );
    assert_eq!(done.usage.turn.as_ref().unwrap().counts.total_tokens, 7);
    // Neither idle foreign text nor ACL request becomes the prompt response.
    assert!(manager.last_turn("quota").unwrap().result.text.is_empty());
    manager.close("quota").unwrap();
    wait(&manager, "quota", |s| s.phase == SessionPhase::Closed);
}

#[test]
fn actual_legacy_config_exact_wire_no_guessed_ids_or_fallback(){
    use litshop_plugins::acp::LegacySelector;
    let mut profile=AgentProfile::new("Legacy fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture"))).unwrap();
    profile.args=vec!["--legacy-config".into()];
    profile.timeout_seconds=10;
    let mut manager=SessionManager::new();
    manager.open_new("legacy".into(),profile.review().unwrap(),vec![
        litshop_plugins::acp::AcpConfigChoice{config_id:"mode".into(),value:serde_json::json!("plan"),kind:None}
    ],true,|_|None).unwrap();
    let ready=|s:&SessionStatus|s.phase==SessionPhase::Ready&&!s.config_pending;
    let a=wait(&manager,"legacy",ready);
    let model=LegacySelector::Model.local_id();let mode=LegacySelector::Mode.local_id();
    assert_eq!(current(&a,model),select("old"));assert_eq!(current(&a,mode),select("review"));
    assert!(a.runtime_error.as_ref().unwrap().contains("Ignored 1"));
    assert!(!a.negotiated.as_ref().unwrap().options.iter().find(|o|o.id==mode).unwrap().research_control_allowed());
    assert!(manager.set_config_option("legacy",a.config_revision,model,select("guessed")).is_err());
    manager.set_config_option("legacy",a.config_revision,model,select("new")).unwrap();
    let b=wait(&manager,"legacy",|s|ready(s)&&current(s,model)==select("new"));
    assert!(b.runtime_error.is_none());
    assert!(manager.set_config_option("legacy",a.config_revision,mode,select("plan")).is_err());
    assert!(manager.set_config_option("legacy",b.config_revision,mode,select("plan")).is_err());
    assert_eq!(current(&manager.status("legacy").unwrap(),mode),select("review"));
    manager.set_config_option("legacy",b.config_revision,model,select("old")).unwrap();
    let d=wait(&manager,"legacy",|s|ready(s)&&s.negotiated.as_ref().unwrap().options.iter().all(|o|o.id!=model));
    assert_eq!(d.negotiated.as_ref().unwrap().current_model.as_deref(),Some("new"));
    assert!(d.runtime_error.is_some());assert_eq!(current(&d,mode),select("chat"));
    assert!(manager.set_config_option("legacy",d.config_revision,model,select("old")).is_err());
    manager.close("legacy").unwrap();
    wait(&manager,"legacy",|s|s.phase==SessionPhase::Closed);
}

#[test]
fn live_context_breakdown_is_replaced_not_accumulated_or_saved() {
    let mut profile=AgentProfile::new("Context breakdown fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"))).unwrap();
    profile.args=vec!["--fixture-context-breakdown".into()];
    profile.timeout_seconds=10;
    let mut manager=SessionManager::new();
    manager.open_new("context".into(),profile.review().unwrap(),vec![],true,|_|None).unwrap();
    let before=wait(&manager,"context",|s|s.phase==SessionPhase::Ready&&
        s.usage.context.as_ref().is_some_and(|c|c.used==80));
    let context=before.usage.context.as_ref().unwrap();
    assert_eq!(context.breakdown.as_ref().unwrap().unclassified,25);
    assert!(before.usage.account_quota.is_none()&&before.usage.turn.is_none());
    let turn=manager.send("context","owned context fixture".into(),true).unwrap();
    let after=wait(&manager,"context",|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(turn));
    let context=after.usage.context.as_ref().unwrap();
    assert_eq!((context.used,context.size),(55,200));
    assert!(context.breakdown.is_none());
    assert!(after.usage.account_quota.is_none());
    assert!(after.runtime_revision>before.runtime_revision);
    let saved=serde_json::to_string(&manager.history("context").unwrap()).unwrap();
    assert!(!saved.contains("unclassified")&&!saved.contains("contextBreakdown"));
    manager.close("context").unwrap();
    wait(&manager,"context",|s|s.phase==SessionPhase::Closed);
}

#[test]
fn actual_research_config_restricted_launch_and_live_wire(){
    use litshop_plugins::acp::AcpConfigChoice;
    use serde_json::json;
    let mut profile=AgentProfile::new("Restricted fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture"))).unwrap();
    profile.args=vec!["--restricted-config".into()];profile.timeout_seconds=10;
    let choice=|id:&str,value:serde_json::Value|AcpConfigChoice{config_id:id.into(),kind:value.is_boolean().then(||"boolean".into()),value};
    let choices=vec![choice("mode",json!("plan")),choice("generic",json!(true)),choice("gitWorktree",json!(true)),choice("unknown",json!(true)),choice("model",json!("large"))];
    let mut manager=SessionManager::new();
    manager.open_new("restricted".into(),profile.review().unwrap(),choices,true,|_|None).unwrap();
    let ready=|s:&SessionStatus|s.phase==SessionPhase::Ready&&!s.config_pending;
    let opened=wait(&manager,"restricted",ready);
    assert_eq!(current(&opened,"model"),select("large"));
    assert!(opened.runtime_error.as_ref().unwrap().contains("Ignored 4"));
    let opts=&opened.negotiated.as_ref().unwrap().options;
    assert_eq!(opts.iter().filter(|o|o.research_control_allowed()).map(|o|o.id.as_str()).collect::<Vec<_>>(),vec!["model"]);
    assert!(manager.set_config_option("restricted",opened.config_revision,"mode",select("plan")).is_err());
    for denied in ["generic","gitWorktree","unknown"]{
        assert!(manager.set_config_option("restricted",opened.config_revision,denied,ConfigValue::Boolean(true)).is_err());
    }
    manager.set_config_option("restricted",opened.config_revision,"model",select("small")).unwrap();
    let changed=wait(&manager,"restricted",|s|ready(s)&&current(s,"model")==select("small"));
    assert!(changed.runtime_error.is_none());
    let turn=manager.send("restricted","owned fixture".into(),true).unwrap();
    wait(&manager,"restricted",|s|ready(s)&&s.completed_turn==Some(turn));
    manager.close("restricted").unwrap();wait(&manager,"restricted",|s|s.phase==SessionPhase::Closed);
}

#[test]
fn actual_research_capacity_controls_are_exact_advertised_choices_not_token_estimates(){
    use litshop_plugins::{acp::AcpConfigChoice,acp_sessions::ModelCapacityControl};
    use serde_json::json;
    let mut profile=AgentProfile::new("Capacity fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture"))).unwrap();
    profile.args=vec!["--capacity-controls".into()];profile.timeout_seconds=10;
    let choice=|id:&str,value:serde_json::Value|AcpConfigChoice{config_id:id.into(),kind:value.is_boolean().then(||"boolean".into()),value};
    let choices=vec![choice("contextWindow",json!("1m")),choice("maxOutputTokens",json!("8192")),
        choice("approvalMode",json!("a")),choice("outputLimit",json!(true)),choice("arbitrary",json!("a"))];
    let mut manager=SessionManager::new();
    manager.open_new("capacity".into(),profile.review().unwrap(),choices,true,|_|None).unwrap();
    let ready=|s:&SessionStatus|s.phase==SessionPhase::Ready&&!s.config_pending;
    let opened=wait(&manager,"capacity",ready);
    assert_eq!(current(&opened,"contextWindow"),select("1m"));
    assert_eq!(current(&opened,"maxOutputTokens"),select("8192"));
    let projected=opened.negotiated.as_ref().unwrap().options.iter()
        .filter_map(|o|o.model_capacity_control().map(|kind|(o.id.as_str(),kind))).collect::<Vec<_>>();
    assert_eq!(projected,vec![("contextWindow",ModelCapacityControl::ContextWindow),("maxOutputTokens",ModelCapacityControl::MaxOutput)]);
    // A setting choice does not establish observed model capacity or usage.
    assert!(opened.usage.context.is_none());
    assert!(manager.set_config_option("capacity",opened.config_revision,"maxOutputTokens",select("999999")).is_err());
    assert!(manager.set_config_option("capacity",opened.config_revision,"approvalMode",select("a")).is_err());
    assert!(manager.set_config_option("capacity",opened.config_revision,"outputLimit",ConfigValue::Boolean(true)).is_err());
    assert!(manager.set_config_option("capacity",opened.config_revision,"arbitrary",select("a")).is_err());
    manager.set_config_option("capacity",opened.config_revision,"maxOutputTokens",select("4096")).unwrap();
    let changed=wait(&manager,"capacity",|s|ready(s)&&current(s,"maxOutputTokens")==select("4096"));
    assert!(changed.config_revision>opened.config_revision);
    assert!(manager.set_config_option("capacity",opened.config_revision,"contextWindow",select("200k")).is_err());
    manager.set_config_option("capacity",changed.config_revision,"contextWindow",select("200k")).unwrap();
    let changed=wait(&manager,"capacity",|s|ready(s)&&current(s,"contextWindow")==select("200k"));
    assert!(changed.usage.context.is_none());
    manager.close("capacity").unwrap();wait(&manager,"capacity",|s|s.phase==SessionPhase::Closed);
}
