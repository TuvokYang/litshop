#![cfg(feature = "test-agent")]
use litshop_plugins::acp::{AcpClient, AcpConfig, SourceExcerpt};
use std::{path::PathBuf, time::Duration};

fn client() -> (AcpClient, String) {
    let mut config = AcpConfig::new(PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")), vec![]);
    config.trusted_external_process = true;
    config.timeout = Duration::from_secs(10);
    let mut c = AcpClient::spawn(config).unwrap();
    assert_eq!(c.initialize().unwrap()["protocolVersion"], 1);
    let session = c.new_session().unwrap();
    (c, session)
}

#[test]
fn real_child_process_streaming_and_denial() {
    let (mut c, session) = client();
    let mut streamed = String::new();
    let result = c
        .prompt_with_updates(&session, "test", |s| streamed.push_str(s))
        .unwrap();
    assert_eq!(streamed, "Answer [S1]");
    assert_eq!(result.text, "Answer [S1]");
    assert_eq!(result.stop_reason, "end_turn");
}

#[test]
fn real_child_cancellation_and_source_draft() {
    let (mut c, session) = client();
    let handle = c.cancel_handle();
    let result = c
        .prompt_with_updates(&session, "wait for cancellation", |_| handle.cancel())
        .unwrap();
    assert_eq!(result.stop_reason, "cancelled");
    let draft = c
        .summarize(
            &session,
            "Summarize",
            &[SourceExcerpt {
                item_id: "document-a".into(),
                attachment_id: Some("pdf".into()),
                locator: Some("page 1".into()),
                text: "Research evidence".into(),
            }],
        )
        .unwrap();
    assert!(draft.requires_review);
    assert_eq!(draft.sources[0].item_id, "document-a");
    assert_eq!(draft.text, "Answer [S1]");
}

#[test]
fn actual_auth_negotiation_config_options_and_session_events() {
    use litshop_plugins::acp::{AcpConfigChoice, AcpEvent, AcpRemoteError};
    use serde_json::json;
    let mut config = AcpConfig::new(
        PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),
        vec!["--fixture-auth-required".into()],
    );
    config.trusted_external_process = true;
    config.timeout = Duration::from_secs(10);
    let mut c = AcpClient::spawn(config).unwrap();
    c.initialize().unwrap();
    assert_eq!(c.auth_status().unwrap()["state"], "unauthenticated");
    let failure = c.new_session().unwrap_err();
    assert_eq!(
        failure.downcast_ref::<AcpRemoteError>().unwrap().code,
        -32000
    );
    // A valid auth-required response leaves the transport reusable; selecting
    // an unadvertised auth method is rejected without launching anything.
    assert!(c.authenticate("unadvertised").is_err());
    assert!(c.authenticate("terminal-login").is_err());
    assert!(c.authenticate("ambiguous-auth").is_err());
    let advertised = serde_json::to_string(c.auth_methods()).unwrap();
    assert!(
        !advertised.contains("DO_NOT_LAUNCH_FIXTURE_AUTH_TERMINAL")
            && !advertised.contains("ambiguous-auth")
    );
    c.authenticate("fixture-login").unwrap();
    assert_eq!(c.auth_status().unwrap()["state"], "authenticated");
    let options = c.session_options(None).unwrap();
    assert!(options["configOptions"].is_array());
    let session = c
        .new_session_with_config(&[AcpConfigChoice {
            config_id: "model".into(),
            value: json!("fixture-large"),
            kind: None,
        }])
        .unwrap();
    assert_eq!(
        c.session_state(&session).unwrap()["configOptions"][0]["currentValue"],
        "fixture-large"
    );
    assert!(c
        .set_config_option(
            &session,
            AcpConfigChoice {
                config_id: "model".into(),
                value: json!("unknown"),
                kind: None
            }
        )
        .is_err());
    let config = c
        .set_config_option(
            &session,
            AcpConfigChoice {
                config_id: "safe".into(),
                value: json!(false),
                kind: Some("boolean".into()),
            },
        )
        .unwrap();
    assert_eq!(config["configOptions"][1]["currentValue"], false);
    let mut events = vec![];
    let response = c
        .prompt_with_events(&session, "Summarize approved excerpt", |e| events.push(e))
        .unwrap();
    assert_eq!(response.text, "Answer [S1]");
    assert!(events.iter().any(|e| matches!(e, AcpEvent::Plan { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, AcpEvent::ToolStatus { .. })));
    assert!(events.iter().any(|e| matches!(e, AcpEvent::Notice { .. })));
    let serialized = serde_json::to_string(&events).unwrap();
    assert!(
        !serialized.contains("hidden thought")
            && !serialized.contains("never expose tool payload")
            && !serialized.contains("wrong session")
    );
    assert_eq!(
        c.list_sessions(None).unwrap()["sessions"][0]["sessionId"],
        "history-session"
    );
    let mut replay = Vec::new();
    c.load_session("history-session", |e| replay.push(e))
        .unwrap();
    assert!(replay
        .iter()
        .any(|e| matches!(e,AcpEvent::AgentText{text} if text=="Explicit replay")));
    c.close_session("history-session").unwrap();
    assert!(c.prompt("history-session", "closed").is_err());
    c.resume_session("history-session").unwrap();
    c.close_session("history-session").unwrap();
    c.logout().unwrap();
    assert_eq!(c.auth_status().unwrap()["state"], "unauthenticated");
}

#[test]
fn actual_child_attach_native_consent_denial_and_single_retry() {
    use litshop_plugins::acp::{AcpAttach, AcpEvent,AcpConnectFailure};
    let mut config = AcpConfig::new(
        PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),
        vec!["--fixture-auth-required".into()],
    );
    config.trusted_external_process = true;
    config.timeout = Duration::from_secs(10);
    let mut c = AcpClient::spawn(config).unwrap();
    c.initialize().unwrap();
    let operation = AcpAttach::New { choices: vec![] };
    let denied=c.attach_with_native_consent(operation.clone(), |methods| {
        assert!(methods.iter().any(|m|m.id=="fixture-login"));
        assert!(methods.iter().all(|m|m.kind=="agent"));None
    }).unwrap_err();
    assert_eq!(AcpConnectFailure::from_error(&denied),AcpConnectFailure::AuthenticationDeclined);
    assert_eq!(c.auth_status().unwrap()["state"], "unauthenticated");
    assert!(c
        .attach_with_native_consent(operation.clone(), |_| Some("unknown".into()))
        .is_err());
    assert_eq!(c.auth_status().unwrap()["state"], "unauthenticated");
    let session = c
        .attach_with_native_consent(operation, |methods| {
            Some(
                methods
                    .iter()
                    .find(|m| m.id == "fixture-login")
                    .unwrap()
                    .id
                    .clone(),
            )
        })
        .unwrap();
    assert!(session.replay.is_empty());
    assert_eq!(c.auth_status().unwrap()["state"], "authenticated");
    assert_eq!(
        c.prompt(&session.session_id, "approved attachment")
            .unwrap()
            .text,
        "Answer [S1]"
    );
    let loaded = c
        .attach_with_native_consent(
            AcpAttach::Load {
                session_id: "history-session".into(),
            },
            |_| panic!("unexpected login prompt"),
        )
        .unwrap();
    assert!(loaded
        .replay
        .iter()
        .any(|e| matches!(e,AcpEvent::AgentText{text} if text=="Explicit replay")));
    assert!(!loaded.replay_truncated);
    c.close_session(&loaded.session_id).unwrap();
    let resumed = c
        .attach_with_native_consent(
            AcpAttach::Resume {
                session_id: loaded.session_id,
            },
            |_| panic!("unexpected login prompt"),
        )
        .unwrap();
    assert!(resumed.replay.is_empty());
    c.logout().unwrap();
    assert_eq!(c.auth_status().unwrap()["state"], "unauthenticated");
}

#[test]
fn actual_child_cancel_handle_is_one_turn_and_presend_cancellation_is_private() {
    use litshop_plugins::acp::AcpEvent;
    let (mut c, session) = client();
    let before = c.cancel_handle();
    before.cancel();
    let cancelled = c
        .prompt(&session, "PRE_SEND_SECRET_MUST_NOT_REACH_AGENT")
        .unwrap();
    assert_eq!(cancelled.stop_reason, "cancelled");
    assert!(cancelled.text.is_empty());
    // The fixture aborts if it ever receives the sentinel prompt. Reusing the
    // original handle while the next turn is active cannot affect that turn.
    let next = c
        .prompt_with_updates(&session, "ordinary next turn", |_| before.cancel())
        .unwrap();
    assert_eq!(next.stop_reason, "end_turn");
    assert_eq!(next.text, "Answer [S1]");
    let handle = c.cancel_handle();
    let mut events = Vec::new();
    let result = c
        .prompt_with_events(&session, "wait for cancellation", |event| {
            if matches!(event, AcpEvent::AgentText { .. }) {
                handle.cancel();
            }
            events.push(event);
        })
        .unwrap();
    assert_eq!(result.stop_reason, "cancelled");
    assert!(!result.text.contains("LATE_DRAFT_TEXT"));
    assert!(!serde_json::to_string(&events)
        .unwrap()
        .contains("LATE_DRAFT_TEXT"));
    assert!(events
        .iter()
        .any(|e| matches!(e,AcpEvent::ToolStatus{id,..} if id=="late-completion")));
    let third = c
        .prompt_with_updates(&session, "ordinary after cancellation", |_| handle.cancel())
        .unwrap();
    assert_eq!(third.stop_reason, "end_turn");
    assert_eq!(third.text, "Answer [S1]");
}
#[test]
fn actual_child_unconfirmed_cancellation_faults_connection_instead_of_reusing_session() {
    let (mut c, session) = client();
    let handle = c.cancel_handle();
    let e = c
        .prompt_with_updates(&session, "wait for cancellation error", |_| handle.cancel())
        .unwrap_err();
    assert!(e.to_string().contains("instead of confirming cancellation"));
    assert!(c.session_state(&session).is_none());
    assert!(c
        .prompt(&session, "must not reuse uncertain session")
        .is_err());
    assert!(c.new_session().is_err());
}
#[test]
fn failed_load_never_publishes_replay_or_state_before_native_consent() {
    use litshop_plugins::acp::{AcpAttach, AcpEvent, AcpRemoteError};
    let mut cfg = AcpConfig::new(
        PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),
        vec!["--fixture-auth-required".into()],
    );
    cfg.trusted_external_process = true;
    cfg.timeout = Duration::from_secs(10);
    let mut c = AcpClient::spawn(cfg).unwrap();
    c.initialize().unwrap();
    let mut replay = Vec::new();
    let e = c
        .load_session("denied-replay", |event| replay.push(event))
        .unwrap_err();
    assert_eq!(e.downcast_ref::<AcpRemoteError>().unwrap().code, -32000);
    assert!(replay.is_empty() && c.session_state("denied-replay").is_none());
    assert!(c.prompt("denied-replay", "must not be active").is_err());
    let operation = AcpAttach::Load {
        session_id: "denied-replay".into(),
    };
    assert!(c
        .attach_with_native_consent(operation.clone(), |_| None)
        .is_err());
    assert!(c.session_state("denied-replay").is_none());
    let loaded = c
        .attach_with_native_consent(operation, |methods| Some(methods[0].id.clone()))
        .unwrap();
    assert!(loaded
        .replay
        .iter()
        .any(|e| matches!(e,AcpEvent::AgentText{text} if text=="Explicit replay")));
    let serialized = serde_json::to_string(&loaded.replay).unwrap();
    assert!(
        !serialized.contains("FAILED_AUTH_PRIVATE_REPLAY") && !serialized.contains("unauthorized")
    );
    assert_eq!(loaded.state["configOptions"][0]["id"], "model");
    assert!(c
        .load_session("denied-replay", |_| panic!("duplicate attach replay"))
        .is_err());
    assert_eq!(
        c.prompt("denied-replay", "authorized after consent")
            .unwrap()
            .text,
        "Answer [S1]"
    );
}
#[test]
fn malformed_response_and_wrong_resume_replay_are_fatal_not_recoverable() {
    for (prompt, expected) in [
        ("malformed error response", "invalid ACP error code"),
        ("invalid stop reason", "Invalid ACP prompt stop reason"),
        (
            "ignored traffic flood",
            "ACP transport update budget exceeded",
        ),
    ] {
        let (mut c, session) = client();
        let err = c.prompt(&session, prompt).unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
        assert!(c.session_state(&session).is_none());
        assert!(c.prompt(&session, "must not reuse").is_err());
    }
    let (mut c, session) = client();
    assert!(c
        .resume_session("bad-resume")
        .unwrap_err()
        .to_string()
        .contains("replayed history"));
    assert!(c.session_state("bad-resume").is_none() && c.session_state(&session).is_none());
}

#[test]
fn actual_historic_session_preflight_choices_native_auth_and_resume() {
    use litshop_plugins::acp::{AcpAttach, AcpConfigChoice, AcpEvent};
    use serde_json::json;
    let mut config = AcpConfig::new(
        PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),
        vec!["--fixture-auth-required".into()],
    );
    config.trusted_external_process = true;
    config.timeout = Duration::from_secs(10);
    let mut c = AcpClient::spawn(config).unwrap();
    c.initialize().unwrap();
    let chosen = AcpConfigChoice {
        config_id: "model".into(),
        value: json!("fixture-large"),
        kind: None,
    };
    let operation = AcpAttach::LoadWithConfig {
        session_id: "configured-auth".into(),
        choices: vec![chosen.clone()],
    };
    assert!(c
        .attach_with_native_consent(operation.clone(), |_| None)
        .is_err());
    assert!(c.session_state("configured-auth").is_none());
    let loaded = c
        .attach_with_native_consent(operation, |methods| Some(methods[0].id.clone()))
        .unwrap();
    assert!(loaded
        .replay
        .iter()
        .any(|e| matches!(e,AcpEvent::AgentText{text} if text=="Explicit replay")));
    assert_eq!(
        loaded.state["configOptions"][0]["currentValue"],
        "fixture-large"
    );
    c.close_session(&loaded.session_id).unwrap();
    let invalid = AcpConfigChoice {
        config_id: "model".into(),
        value: json!("not-advertised"),
        kind: None,
    };
    let error=c.resume_session_with_config("configured-auth",&[invalid]).unwrap_err();
    assert_eq!(litshop_plugins::acp::AcpConnectFailure::from_error(&error),litshop_plugins::acp::AcpConnectFailure::ConfigRejected);
    assert!(c.session_state("configured-auth").is_none());
    let resumed = c
        .attach_with_native_consent(
            AcpAttach::ResumeWithConfig {
                session_id: "configured-auth".into(),
                choices: vec![AcpConfigChoice {
                    config_id: "safe".into(),
                    value: json!(false),
                    kind: Some("boolean".into()),
                }],
            },
            |_| panic!("unexpected login"),
        )
        .unwrap();
    assert!(resumed.replay.is_empty());
    assert_eq!(resumed.state["configOptions"][1]["currentValue"], false);
    let old = c.cancel_handle();
    c.logout().unwrap();
    c.authenticate("fixture-login").unwrap();
    let session = c.new_session().unwrap();
    old.cancel();
    assert_eq!(
        c.prompt(&session, "new authorized session")
            .unwrap()
            .stop_reason,
        "end_turn"
    );
}
