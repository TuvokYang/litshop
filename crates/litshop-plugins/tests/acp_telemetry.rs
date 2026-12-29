#![cfg(feature = "test-agent")]
use litshop_plugins::{
    acp::{AcpClient, AcpConfig, AcpEvent, AcpRemoteError},
    agent_telemetry::{CumulativeUsage, TelemetryUpdate},
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
fn client(flag: &str) -> AcpClient {
    let mut cfg = AcpConfig::new(
        PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),
        vec![flag.into()],
    );
    cfg.trusted_external_process = true;
    cfg.timeout = Duration::from_secs(10);
    let mut c = AcpClient::spawn(cfg).unwrap();
    c.initialize().unwrap();
    c
}
#[test]
fn actual_acp_quota_snapshot_order_usage_idle_and_rejection() {
    let mut c = client("--fixture-telemetry");
    assert!(c.supports_account_quota());
    assert_eq!(
        c.quota_status().unwrap().pools[0].meters[0].used_percent,
        Some(20.)
    );
    let session = c.new_session().unwrap();
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        c.drain_idle_events(&session, |e| events.push(e)).unwrap();
        if events.len() >= 2 {
            std::thread::sleep(Duration::from_millis(30));
            c.drain_idle_events(&session, |e| events.push(e)).unwrap();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!events
        .iter()
        .any(|e| matches!(e, AcpEvent::AgentText { .. } | AcpEvent::UserText { .. })));
    assert_eq!(
        c.session_state(&session).unwrap()["configOptions"][0]["currentValue"],
        "b"
    );
    assert_eq!(
        c.account_quota().unwrap().pools[0].meters[0].used_percent,
        Some(30.)
    );
    events.clear();
    assert_eq!(
        c.quota_status_with_events(&session, |e| events.push(e))
            .unwrap()
            .pools[0]
            .meters[0]
            .used_percent,
        Some(40.)
    );
    assert_eq!(
        c.session_state(&session).unwrap()["configOptions"][0]["currentValue"],
        "a"
    );
    assert!(events
        .iter()
        .any(|e| matches!(e, AcpEvent::ConfigOptions { .. })));
    events.clear();
    c.prompt_with_events(&session, "owned telemetry fixture", |e| events.push(e))
        .unwrap();
    assert!(events.iter().any(|e|matches!(e,AcpEvent::Telemetry{update:TelemetryUpdate::Context(ctx)} if ctx.used==12&&ctx.cost.as_ref().is_some_and(|cost|cost.unit=="USD"&&cost.amount==0.045)&&matches!(&ctx.cumulative,CumulativeUsage::Reported(x) if x.total_tokens==50))));
    assert!(events.iter().any(|e|matches!(e,AcpEvent::Telemetry{update:TelemetryUpdate::ModelCall(x)} if x.counts.total_tokens==7)));
    assert!(events.iter().any(|e|matches!(e,AcpEvent::Telemetry{update:TelemetryUpdate::Turn(x)} if x.counts.total_tokens==7)));
    let error = c.quota_status().unwrap_err();
    assert_eq!(error.downcast_ref::<AcpRemoteError>().unwrap().code, -32000);
    assert!(c.account_quota().is_none());
}
#[test]
fn actual_acp_quota_not_advertised_never_requests() {
    let mut c = client("--fixture-telemetry-no-quota");
    assert!(!c.supports_account_quota());
    assert!(c.quota_status().is_err());
    assert!(c.account_quota().is_none());
    // The agent has panicked on any unsolicited quota request; an accepted
    // new session proves the guard did not send one.
    let session = c.new_session().unwrap();
    assert_eq!(session, "telemetry-session");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        c.drain_idle_events(&session, |e| events.push(e)).unwrap();
        if !events.is_empty() {
            std::thread::sleep(Duration::from_millis(30));
            c.drain_idle_events(&session, |e| events.push(e)).unwrap();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(c.account_quota().is_none());
    assert!(!events.iter().any(|e| matches!(
        e,
        AcpEvent::Telemetry {
            update: TelemetryUpdate::AccountQuota(_)
        }
    )));
}
