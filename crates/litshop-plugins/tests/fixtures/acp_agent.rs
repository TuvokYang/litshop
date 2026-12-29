//! Deterministic local ACP mock agent; only built with test-agent feature.
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
fn emit(value: Value) {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    writeln!(out, "{}", value).unwrap();
    out.flush().unwrap();
}
fn main() {
    if std::env::args().any(|a|a=="--fixture-context-breakdown"||a=="--fixture-context-unadvertised"){
        context_breakdown_main(std::env::args().any(|a|a=="--fixture-context-breakdown"));
        return;
    }
    if std::env::args().any(|a|a=="--fixture-telemetry"||a=="--fixture-telemetry-no-quota"){
        telemetry_main(std::env::args().any(|a|a=="--fixture-telemetry"));
        return;
    }
    if std::env::args().any(|a|a=="--version"){
        println!("owned-acp-fixture 0.99.1");
        return;
    }
    let named_old_gemini=std::env::current_exe().ok().and_then(|p|p.file_stem().map(|n|n=="gemini")).unwrap_or(false);
    if named_old_gemini&&std::env::args().any(|a|a=="--acp"){
        std::process::exit(2);
    }
    if std::env::args().any(|a|a=="--fixture-env-check"){
        assert_eq!(std::env::var("LIT_AGENT_TEST_ALLOWED").as_deref(),Ok("owned-ref-value"));
        assert!(std::env::var_os("LIT_AGENT_TEST_AMBIENT").is_none());
    }
    if std::env::args().any(|a|a=="--fixture-proxy-check"){
        assert_eq!(std::env::var("HTTP_PROXY").as_deref(),Ok("http://127.0.0.1:19993/"));
        assert_eq!(std::env::var("HTTPS_PROXY").as_deref(),Ok("http://127.0.0.1:19993/"));
        assert_eq!(std::env::var("ALL_PROXY").as_deref(),Ok("http://127.0.0.1:19993/"));
        assert!(std::env::var("NO_PROXY").unwrap().contains("localhost"));
        assert!(std::env::var("NO_PROXY").unwrap().contains("fixture.test"));
        assert_eq!(std::env::var("npm_config_proxy").as_deref(),Ok("http://127.0.0.1:19993/"));
    }
    let requires_auth = std::env::args().any(|arg| arg == "--fixture-auth-required");
    let persistent_marker = std::env::args().any(|arg| arg == "--fixture-persistent-auth").then(|| {
        std::path::PathBuf::from(std::env::var_os("HOME").expect("fixture isolated HOME")).join("synthetic-auth-marker")
    });
    let mut authenticated = !requires_auth || persistent_marker.as_ref().is_some_and(|p|p.is_file());
    let mut model = String::from("fixture-small");
    let mut safe_mode = true;
    let options = |model: &str, safe: bool| {
        json!([
          {"id":"model","name":"Model","type":"select","currentValue":model,"options":[{"value":"fixture-small","name":"Small"},{"value":"fixture-large","name":"Large"}]},
          {"id":"safe","name":"Safe mode","type":"boolean","currentValue":safe}
        ])
    };
    let stdin = io::stdin();
    let mut input = stdin.lock().lines();
    while let Some(Ok(line)) = input.next() {
        let v: Value = serde_json::from_str(&line).unwrap();
        let id = v["id"].clone();
        match v["method"].as_str() {
            Some("initialize") => {
                if std::env::args().any(|a|a=="--fixture-stall-init"){std::thread::sleep(std::time::Duration::from_secs(60));}
                assert_eq!(v["params"]["protocolVersion"], 1);
                assert!(v["params"]["clientCapabilities"].get("fs").is_none());
                assert!(v["params"]["clientCapabilities"].get("terminal").is_none());
                assert_eq!(
                    v["params"]["clientCapabilities"]["session"]["configOptions"]["boolean"],
                    json!({})
                );
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,
                    "agentCapabilities":{"loadSession":true,"auth":{"status":{},"logout":{}},"sessionCapabilities":{"list":{},"resume":{},"close":{},"options":{}}},
                    "authMethods":[{"id":"fixture-login","name":"Fixture login"},
                    {"id":"terminal-login","name":"Terminal login","type":"terminal","command":"DO_NOT_LAUNCH_FIXTURE_AUTH_TERMINAL","args":[]},
                    {"id":"ambiguous-auth","name":"Ambiguous agent","type":"agent"},{"id":"ambiguous-auth","name":"Ambiguous terminal","type":"terminal"}]}}),
                );
            }
            Some("auth/status") => {
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"state":if authenticated{"authenticated"}else{"unauthenticated"}}}),
                );
            }
            Some("authenticate") => {
                assert_eq!(v["params"]["methodId"], "fixture-login");
                authenticated = true;
                if let Some(marker)=persistent_marker.as_ref(){std::fs::write(marker,b"synthetic local login").unwrap();}
                emit(json!({"jsonrpc":"2.0","id":id,"result":{}}));
            }
            Some("logout") => {
                authenticated = false;
                if let Some(marker)=persistent_marker.as_ref(){let _=std::fs::remove_file(marker);}
                emit(json!({"jsonrpc":"2.0","id":id,"result":{}}));
            }
            Some("session/options") => {
                assert!(v["params"]["cwd"].as_str().is_some());
                if v["params"]["sessionId"] == "configured-auth" && !authenticated {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required for session options"}}),
                    );
                    continue;
                }
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":options(&model,safe_mode)}}),
                );
            }
            Some("session/list") => {
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"sessions":[{"sessionId":"history-session","cwd":"/fixture","title":"Previous explicit session"}]}}),
                );
            }
            Some("session/load") | Some("session/resume") => {
                if std::env::args().any(|a|a=="--fixture-managed-cwd"){
                    let cwd=std::env::current_dir().unwrap();
                    assert_eq!(cwd,std::path::PathBuf::from(v["params"]["cwd"].as_str().unwrap()));
                    assert_eq!(std::fs::read(cwd.join("owned-marker")).unwrap(),b"retained child cwd");
                    assert_eq!(v["params"]["sessionId"],"mock-session");
                }
                assert_eq!(v["params"]["mcpServers"], json!([]));
                let session = v["params"]["sessionId"].as_str().unwrap();
                if session == "configured-auth" {
                    assert!(authenticated);
                }
                for c in v["params"]["configOptions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    match c["configId"].as_str() {
                        Some("model") => {
                            let selected = c["value"].as_str().unwrap();
                            assert!(["fixture-small", "fixture-large"].contains(&selected));
                            model = selected.into();
                        }
                        Some("safe") => {
                            assert_eq!(c["type"], "boolean");
                            safe_mode = c["value"].as_bool().unwrap();
                        }
                        _ => panic!("Unexpected historic config selection"),
                    }
                }
                if v["method"] == "session/resume" && session == "bad-resume" {
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"UNAUTHORIZED_RESUME_REPLAY"}}}}),
                    );
                }
                if v["method"] == "session/load" {
                    if session == "denied-replay" && !authenticated {
                        emit(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"FAILED_AUTH_PRIVATE_REPLAY"}}}}),
                        );
                        emit(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"config_option_update","configOptions":[{"id":"unauthorized","type":"boolean","currentValue":true}]}}}),
                        );
                        emit(
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                        );
                        continue;
                    }
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Explicit replay"}}}}),
                    );
                }
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":options(&model,safe_mode)}}),
                );
            }
            Some("session/close") => {
                emit(json!({"jsonrpc":"2.0","id":id,"result":{}}));
            }
            Some("session/set_config_option") => {
                match v["params"]["configId"].as_str() {
                    Some("model") => model = v["params"]["value"].as_str().unwrap().into(),
                    Some("safe") => {
                        assert_eq!(v["params"]["type"], "boolean");
                        safe_mode = v["params"]["value"].as_bool().unwrap();
                    }
                    _ => panic!("Unexpected option"),
                }
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":options(&model,safe_mode)}}),
                );
            }
            Some("session/new") => {
                assert!(std::path::Path::new(v["params"]["cwd"].as_str().unwrap()).is_dir());
                if std::env::args().any(|a|a=="--fixture-managed-cwd"){
                    let cwd=std::env::current_dir().unwrap();
                    assert_eq!(cwd,std::path::PathBuf::from(v["params"]["cwd"].as_str().unwrap()));
                    std::fs::write(cwd.join("owned-marker"),b"retained child cwd").unwrap();
                }
                assert_eq!(v["params"]["mcpServers"], json!([]));
                if !authenticated {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                    );
                    continue;
                }
                for c in v["params"]["configOptions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    match c["configId"].as_str() {
                        Some("model") => model = c["value"].as_str().unwrap().into(),
                        Some("safe") => safe_mode = c["value"].as_bool().unwrap(),
                        _ => panic!("Unexpected config"),
                    }
                }
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"mock-session","configOptions":options(&model,safe_mode)}}),
                );
            }
            Some("session/prompt") => {
                let prompt = v["params"]["prompt"][0]["text"].as_str().unwrap();
                let session = v["params"]["sessionId"].as_str().unwrap();
                assert_ne!(prompt, "PRE_SEND_SECRET_MUST_NOT_REACH_AGENT");
                if prompt == "malformed error response" {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":"not-an-integer","message":"credential-like fixture must not reach frontend"}}),
                    );
                    continue;
                }
                if prompt == "invalid stop reason" {
                    emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"unknown"}}));
                    continue;
                }
                if prompt == "ignored traffic flood" {
                    for _ in 0..20_001 {
                        emit(
                            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other-session","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"hidden fixture"}}}}),
                        );
                    }
                    emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
                    continue;
                }
                emit(
                    json!({"jsonrpc":"2.0","id":"permission-1","method":"session/request_permission",
                    "params":{"sessionId":session,"options":[
                        {"kind":"allow_once","optionId":"allow","name":"Allow"},
                        {"kind":"reject_once","optionId":"deny","name":"Deny"}
                    ],"toolCall":{"toolCallId":"test"}}}),
                );
                let reply: Value = serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
                assert_eq!(reply["id"], "permission-1");
                assert_eq!(reply["result"]["outcome"]["optionId"], "deny");
                // The same opaque ID in a rejection and approval option
                // cannot identify what the provider would actually select.
                for (suffix,session_id,options) in [
                    ("duplicate",session,json!([{"kind":"reject_once","optionId":"ambiguous","name":"Deny"},{"kind":"allow_always","optionId":"ambiguous","name":"Always allow"}])),
                    ("malformed",session,json!([{"kind":"reject_once","optionId":"","name":"Deny"}])),
                    ("wrong-session","unowned",json!([{"kind":"reject_once","optionId":"deny","name":"Deny"}])),
                    ("persistent-only",session,json!([{"kind":"reject_always","optionId":"always-deny","name":"Always deny"}])),
                ]{
                    let permission_id=format!("permission-{suffix}");
                    emit(json!({"jsonrpc":"2.0","id":permission_id,"method":"session/request_permission","params":{"sessionId":session_id,"options":options,"toolCall":{"toolCallId":"test"}}}));
                    let reply:Value=serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
                    assert_eq!(reply["id"],permission_id);assert_eq!(reply["result"]["outcome"],json!({"outcome":"cancelled"}));
                }
                emit(
                    json!({"jsonrpc":"2.0","id":"read-1","method":"fs/read_text_file",
                    "params":{"path":"/private/file","sessionId":session}}),
                );
                let reply: Value = serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
                assert_eq!(reply["error"]["code"], -32601);
                emit(
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"plan","entries":[{"content":"Review excerpt","status":"completed","priority":"high"}]}}}),
                );
                emit(
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Denied file request","status":"failed","kind":"read","rawInput":{"secret":"never expose tool payload"}}}}),
                );
                emit(
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"notice","severity":"info","title":"Fixture notice"}}}),
                );
                for (kind, target_session, text) in [
                    ("agent_thought_chunk", session, "hidden thought"),
                    ("agent_message_chunk", "other-session", "wrong session"),
                    ("agent_message_chunk", session, "Answer "),
                    ("agent_message_chunk", session, "[S1]"),
                ] {
                    emit(json!({"jsonrpc":"2.0","method":"session/update","params":{
                        "sessionId":target_session,"update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}
                    }}));
                }
                if prompt.starts_with("wait for cancellation") {
                    let cancel: Value =
                        serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
                    assert_eq!(cancel["method"], "session/cancel");
                    assert_eq!(cancel["params"]["sessionId"], session);
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"LATE_DRAFT_TEXT"}}}}),
                    );
                    emit(
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"tool_call_update","toolCallId":"late-completion","title":"Tool cancellation settled","status":"failed","kind":"read"}}}),
                    );
                    emit(
                        json!({"jsonrpc":"2.0","id":"permission-after-cancel","method":"session/request_permission","params":{"sessionId":session,"options":[{"kind":"allow_once","optionId":"allow","name":"Allow"},{"kind":"reject_once","optionId":"deny","name":"Deny"}],"toolCall":{"toolCallId":"late-completion"}}}),
                    );
                    let denied: Value =
                        serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
                    assert_eq!(denied["id"], "permission-after-cancel");
                    assert_eq!(denied["result"]["outcome"]["outcome"], "cancelled");
                    if prompt.ends_with("error") {
                        emit(
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Ambiguous cancellation error"}}),
                        );
                    } else {
                        emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"cancelled"}}));
                    }
                    continue;
                }
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
            }
            _ => panic!("Unexpected ACP request"),
        }
    }
}

// Independent telemetry-only fixture; no credentials, real provider, or prompt cost.
fn telemetry_main(supports_quota:bool){
    let quota=|percent:u64|json!({"pools":[{"poolId":"codex","meters":[{"meterId":"primary","usedPercent":percent,"window":"PT5H","resetsAt":"2026-12-30T00:00:00Z"}]}]});
    let options=|mode:&str|json!([{"id":"model","name":"Model","type":"select","currentValue":mode,"options":[{"value":"a","name":"A"},{"value":"b","name":"B"}]}]);
    let mut reads=0;
    let mut idle_denied=false;
    let stdin=io::stdin();
    for line in stdin.lock().lines(){
        let v:Value=serde_json::from_str(&line.unwrap()).unwrap();
        let id=v["id"].clone();
        match v["method"].as_str(){
            Some("initialize")=>{
                assert_eq!(v["params"]["clientCapabilities"]["session"]["tokenUsage"],json!({}));
                let capabilities=if supports_quota{json!({"quota":{}})}else{json!({})};
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":capabilities}}));
            },
            Some("quota/status")=>{
                assert!(supports_quota);
                assert_eq!(v["params"],json!({}));
                reads+=1;
                match reads{
                    1=>{
                        emit(json!({"jsonrpc":"2.0","method":"quota/status_update","params":quota(10)}));
                        emit(json!({"jsonrpc":"2.0","id":id,"result":quota(20)}));
                    },
                    2=>{
                        emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"telemetry-session","update":{"sessionUpdate":"config_option_update","configOptions":options("a")}}}));
                        emit(json!({"jsonrpc":"2.0","id":id,"result":quota(40)}));
                    },
                    _=>{
                        // Leave a deterministic interval to test the pending
                        // quota state, then change exact model choices before
                        // rejecting the unrelated quota RPC.
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        let mut next=options("b");
                        next[0]["options"]=json!([{"value":"b","name":"B"},{"value":"c","name":"C"}]);
                        emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"telemetry-session","update":{"sessionUpdate":"config_option_update","configOptions":next}}}));
                        emit(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Synthetic auth required"}}));
                    },
                }
            },
            Some("session/new")=>{
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"telemetry-session","configOptions":options("a")}}));
                emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"telemetry-session","update":{"sessionUpdate":"config_option_update","configOptions":options("b")}}}));
                emit(json!({"jsonrpc":"2.0","method":"quota/status_update","params":quota(30)})); // intentionally unsolicited in no-quota variant
                // Wrong-session usage and stray text must never be displayed.
                emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"foreign","update":{"sessionUpdate":"usage_update","used":999,"size":1000}}}));
                emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"telemetry-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"IDLE_TEXT_MUST_NOT_REPLAY"}}}}));
                emit(json!({"jsonrpc":"2.0","id":"idle-permission","method":"session/request_permission","params":{"sessionId":"telemetry-session","toolCall":{"toolCallId":"idle"},"options":[{"optionId":"always","name":"Allow always","kind":"allow_always"}]}}));
            },
            Some("session/set_config_option")=>{
                assert!(reads>=3);
                assert_eq!(v["params"]["configId"],"model");
                assert_eq!(v["params"]["value"],"c");
                let mut next=options("c");
                next[0]["options"]=json!([{"value":"b","name":"B"},{"value":"c","name":"C"}]);
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":next}}));
            },
            Some("session/prompt")=>{
                assert!(idle_denied);
                emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"telemetry-session","update":{"sessionUpdate":"usage_update","used":12,"size":100,"cost":{"amount":0.045,"currency":"USD"},"cumulativeUsage":{"totalTokens":50}}}}));
                emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"telemetry-session","update":{"sessionUpdate":"token_usage","usage":{"totalTokens":7}}}}));
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn","usage":{"totalTokens":7}}}));
            },
            None if id=="idle-permission"=>{
                assert_eq!(v["result"]["outcome"]["outcome"],"cancelled");
                idle_denied=true;
            },
            _=>panic!("Unexpected telemetry fixture method"),
        }
    }
}


// Exact synthetic peer, not a claim that any managed commercial provider
// emits the Litshop extension. No actual provider account or model call.
fn context_breakdown_main(advertised:bool){
    const EXT:&str="litshop.contextBreakdown";
    let usage=|session:&str,used:u64,meta:Value|emit(json!({
        "jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,
        "update":{"sessionUpdate":"usage_update","used":used,"size":200,"_meta":meta}}
    }));
    for line in io::stdin().lock().lines(){
        let req:Value=serde_json::from_str(&line.unwrap()).unwrap();
        let id=req["id"].clone();
        match req["method"].as_str(){
            Some("initialize")=>{
                assert_eq!(req["params"]["clientCapabilities"]["_meta"][EXT],json!({"version":1}));
                let caps=if advertised{json!({"_meta":{(EXT):{"version":1}}})}else{json!({})};
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":caps}}));
            },
            Some("session/new")=>{
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"breakdown"}}));
                usage("foreign",99,json!({(EXT):{"version":1,"tools":99}}));
                usage("breakdown",80,json!({(EXT):{"version":1,"tools":12,"conversation":30,"systemPrompt":8,"mcp":5}}));
            },
            Some("session/prompt")=>{
                assert_eq!(req["params"]["sessionId"],"breakdown");
                usage("breakdown",75,json!({(EXT):{"version":1,"tools":0,"conversation":30}}));
                usage("breakdown",65,json!({(EXT):{"version":1,"tools":40,"conversation":60}}));
                usage("breakdown",55,json!({}));
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
            },
            _=>panic!("Unexpected context-breakdown fixture RPC"),
        }
    }
}
