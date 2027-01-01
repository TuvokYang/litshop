//! Deterministic local provider configuration fixture only.
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Write},
    thread,
    time::Duration,
};
fn emit(value: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}").unwrap();
    stdout.flush().unwrap();
}
fn options(model: &str, thought: &str, context: &str, speed: bool) -> Value {
    let reasoning = if model == "large" {
        json!([{"value":"medium","name":"Medium"},{"value":"max","name":"Maximum"}])
    } else {
        json!([{"value":"low","name":"Low"},{"value":"high","name":"High"}])
    };
    let context_options=if context=="2m" {json!([{"value":"1m","name":"1M"},{"value":"2m","name":"2M"}])}
        else {json!([{"value":"200k","name":"200K"},{"value":"1m","name":"1M"}])};
    json!([
        {"id":"model","name":"Model","category":"model","type":"select","currentValue":model,
            "options":[{"group":"local","name":"Local fixture","options":[{"value":"small","name":"Small"},{"value":"large","name":"Large"}]}]},
        {"id":"thought","name":"Reasoning","category":"thought_level","type":"select","currentValue":thought,"options":reasoning},
        {"id":"context","name":"Context size","category":"model_config","description":"Provider context window","type":"select","currentValue":context,
            "options":context_options},
        {"id":"speed","name":"Speed","category":"speed","type":"boolean","currentValue":speed}
    ])
}
fn update(session: &str, config: Value) {
    emit(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"config_option_update","configOptions":config}}}),
    );
}
fn main() {
    if let Some(mode)=std::env::args().find_map(|a|a.strip_prefix("--connect-failure-").map(str::to_owned)){connect_failure(&mode);return;}
    if std::env::args().nth(1).as_deref()==Some("acp"){
        let args=std::env::args().skip(1).collect::<Vec<_>>();
        if args==["acp","--help"]{println!("  --agent NAME\n  --sandbox\n  --process-per-session\n  --include-default-customizations (default true)");return;}
        assert_eq!(args,["acp","--process-per-session","--sandbox","--agent","papers","--include-default-customizations=false"]);
        queue_proof();return;
    }
    if std::env::args().any(|v|v=="--queue-lifecycle"){queue_lifecycle();return;}
    if std::env::args().any(|v|v=="--queue-proof"||v=="--cancel-dispatch-proof"||v=="--prompt-attachments"||v=="--prompt-audio"||v=="--prompt-audio-wrong-cap"||v=="--prompt-audio-pre-cancel"){queue_proof();return;}
    if std::env::args().any(|v|v=="--legacy-config"){legacy();return;}
    if std::env::args().any(|v|v=="--restricted-config"){restricted();return;}
    if std::env::args().any(|v|v=="--capacity-controls"){capacity_controls();return;}
    let (mut model, mut thought, mut context) = (
        String::from("small"),
        String::from("low"),
        String::from("200k"),
    );
    let mut speed = false;
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = req["id"].clone();
        match req["method"].as_str() {
            Some("initialize") => emit(
                json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":{}}}),
            ),
            Some("session/new") => {
                assert_eq!(req["params"]["mcpServers"], json!([]));
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"runtime-session","configOptions":options(&model,&thought,&context,speed),
                    "models":{"currentModelId":"deprecated-informational"},"modes":{"currentModeId":"legacy-mode"}}}),
                );
                // A foreign update is not an attached session's authority.
                update("foreign-session", options("large", "max", "1m", true));
                // Real unsolicited idle update, not a prompt or user action.
                thread::sleep(Duration::from_millis(160));
                thought = "high".into();
                update(
                    "runtime-session",
                    options(&model, &thought, &context, speed),
                );
            }
            Some("session/set_config_option") => {
                assert_eq!(req["params"]["sessionId"], "runtime-session");
                match req["params"]["configId"].as_str() {
                    Some("model") => {
                        assert_eq!(req["params"]["value"], "large");
                        // Observable in-flight exclusive config operation.
                        thread::sleep(Duration::from_millis(250));
                        // Interim notification is superseded by complete result.
                        update(
                            "runtime-session",
                            options(&model, &thought, &context, speed),
                        );
                        model = "large".into();
                        thought = "max".into();
                        context = "1m".into();
                    }
                    Some("speed") => {
                        assert_eq!(req["params"]["type"], "boolean");
                        speed = req["params"]["value"].as_bool().unwrap();
                    }
                    Some("context") => {
                        if req["params"]["value"]=="200k" {
                            // A separately authoritative update arrives while
                            // rejecting the old request. The client must now
                            // accept 2m and refuse the formerly advertised
                            // 200k without waiting for another notification.
                            let mut next=options(&model,&thought,&context,speed);
                            next[2]["options"]=json!([{"value":"1m","name":"1M"},{"value":"2m","name":"2M"}]);
                            update("runtime-session",next);
                            emit(
                                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Fixture option temporarily unavailable"}}),
                            );
                            continue;
                        }
                        assert_eq!(req["params"]["value"],"2m");
                        context="2m".into();
                    }
                    _ => panic!("Unexpected/stale config option sent"),
                }
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":options(&model,&thought,&context,speed)}}),
                );
            }
            Some("session/prompt") => {
                assert_eq!(req["params"]["sessionId"], "runtime-session");
                assert_eq!(model, "large");
                assert!(speed);
                thread::sleep(Duration::from_millis(280));
                thought = "medium".into();
                update(
                    "runtime-session",
                    options(&model, &thought, &context, speed),
                );
                emit(
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"runtime-session","update":{"sessionUpdate":"usage_update","used":17,"size":100,"cumulativeUsage":{"totalTokens":30}}}}),
                );
                emit(
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"runtime-session","update":{"sessionUpdate":"token_usage","usage":{"totalTokens":9}}}}),
                );
                emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn","usage":{"totalTokens":9}}}),
                );
            }
            Some("session/close") => emit(json!({"jsonrpc":"2.0","id":id,"result":{}})),
            _ => panic!("Unexpected ACP runtime fixture request"),
        }
    }
}

fn legacy(){
    let mut model="old";
    let mut mode="review";
    let mut model_calls=0usize;
    for line in io::stdin().lock().lines(){
        let req:Value=serde_json::from_str(&line.unwrap()).unwrap();
        let id=req["id"].clone();
        let p=&req["params"];
        match req["method"].as_str(){
            Some("initialize")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":{}}})),
            Some("session/new")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"legacy",
                "models":{"currentModelId":model,"availableModels":[{"modelId":"old","name":"Old"},{"modelId":"new","name":"New"}]},
                "modes":{"currentModeId":mode,"availableModes":[{"id":"review","name":"Review"},{"id":"plan","name":"Plan"},{"id":"chat","name":"Chat"}]}}})),
            Some("session/set_model")=>{
                assert_eq!(p.as_object().unwrap().len(),2);
                assert_eq!(p["sessionId"],"legacy");
                model_calls+=1;
                if model_calls==1{
                    assert_eq!(p["modelId"],"new");model="new";
                    emit(json!({"jsonrpc":"2.0","id":id,"result":{}}));
                }else{
                    assert_eq!(model_calls,2);assert_eq!(p["modelId"],"old");
                    // A provider may report its own mode change; the
                    // workbench must observe it without sending set_mode.
                    mode="chat";
                    emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"foreign","update":{"sessionUpdate":"current_mode_update","currentModeId":"plan"}}}));
                    emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"legacy","update":{"sessionUpdate":"current_mode_update","currentModeId":mode}}}));
                    emit(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method unavailable"}}));
                }
            },
            Some("session/set_mode")=>panic!("Workbench must never send set_mode"),
            _=>panic!("Unexpected legacy RPC: {}",req["method"]),
        }
    }
}

/// Deliberately deceptive advertised categories and obsolete launch options.
/// This real child fails if any forbidden config reaches the wire.
fn restricted(){
    let mut model="small";
    let controls=|model:&str|json!([
        {"id":"model","name":"Model","category":"model","type":"select","currentValue":model,"options":[{"value":"small","name":"Small"},{"value":"large","name":"Large"}]},
        {"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"chat","options":[{"value":"chat","name":"Chat"},{"value":"plan","name":"Plan"}]},
        {"id":"generic","name":"Approval mode","category":"model_config","type":"boolean","currentValue":false},
        {"id":"gitWorktree","name":"Storage","category":"model_config","type":"boolean","currentValue":false},
        {"id":"unknown","name":"Other","type":"boolean","currentValue":false}
    ]);
    for line in io::stdin().lock().lines(){
        let req:Value=serde_json::from_str(&line.unwrap()).unwrap();let id=req["id"].clone();let p=&req["params"];
        match req["method"].as_str(){
            Some("initialize")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"options":{}}}}})),
            Some("session/options")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":controls(model)}})),
            Some("session/new")=>{
                assert_eq!(p["configOptions"],json!([{"configId":"model","value":"large"}]));
                model="large";
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"restricted","configOptions":controls(model)}}));
            },
            Some("session/set_config_option")=>{
                assert_eq!(p["configId"],"model");assert_eq!(p["value"],"small");model="small";
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":controls(model)}}));
            },
            Some("session/prompt")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}})),
            _=>panic!("Unexpected restricted fixture RPC"),
        }
    }
}


/// Exact non-standard ACP capacity selections. No arbitrary numeric
/// setters: only the actual select values this controlled peer reports.
fn capacity_controls(){
    let(mut context,mut output)=("200k","4096");
    let controls=|context:&str,output:&str|json!([
        {"id":"contextWindow","name":"Context window","category":"context_window","type":"select","currentValue":context,"options":[{"value":"200k","name":"200K"},{"value":"1m","name":"1M"}]},
        {"id":"maxOutputTokens","name":"Max output tokens","category":"max_output_tokens","type":"select","currentValue":output,"options":[{"value":"4096","name":"4K"},{"value":"8192","name":"8K"}]},
        {"id":"approvalMode","name":"Max output tokens","category":"max_output_tokens","type":"select","currentValue":"a","options":[{"value":"a","name":"A"}]},
        {"id":"outputLimit","name":"Max output tokens","category":"output_token_limit","type":"boolean","currentValue":false},
        {"id":"arbitrary","name":"Max output tokens","category":"max_output_tokens","type":"select","currentValue":"a","options":[{"value":"a","name":"A"}]}
    ]);
    for line in io::stdin().lock().lines(){
        let req:Value=serde_json::from_str(&line.unwrap()).unwrap();let id=req["id"].clone();let p=&req["params"];
        match req["method"].as_str(){
            Some("initialize")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"options":{}}}}})),
            Some("session/options")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":controls(context,output)}})),
            Some("session/new")=>{
                assert_eq!(p["configOptions"],json!([{"configId":"contextWindow","value":"1m"},{"configId":"maxOutputTokens","value":"8192"}]));
                context="1m";output="8192";
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"capacities","configOptions":controls(context,output)}}));
            },
            Some("session/set_config_option")=>{
                assert_eq!(p["sessionId"],"capacities");
                match p["configId"].as_str(){
                    Some("maxOutputTokens")=>{assert_eq!(p["value"],"4096");output="4096";},
                    Some("contextWindow")=>{assert_eq!(p["value"],"200k");context="200k";},
                    _=>panic!("Unadvertised or forbidden capacity reached actual wire"),
                }
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":controls(context,output)}}));
            },
            Some("session/prompt")=>{
                assert_eq!(p["sessionId"],"capacities");
                match p["prompt"][0]["text"].as_str().unwrap(){
                    "refuse without starting"=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"refusal"}})),
                    "change during active turn"=>{
                        assert_eq!(context,"1m");context="200k";
                        update("capacities",controls(context,output));
                        emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
                    },
                    "finish reviewed configuration"=>{
                        // Same effective choices, different labels. This must
                        // neither invalidate the captured cache notice nor
                        // create a fresh notice while the turn ends.
                        let mut rows=controls(context,output);
                        rows[0]["name"]=json!("Context window (display)");
                        rows[0]["options"][0]["name"]=json!("200K (display)");
                        update("capacities",rows);
                        emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
                    },
                    "candidate-only update"=>{
                        // The accepted 200k value does not change; one extra
                        // option appears. No false pending warning.
                        let mut rows=controls(context,output);
                        rows[0]["options"].as_array_mut().unwrap().push(json!({"value":"2m","name":"2M"}));
                        update("capacities",rows);
                        emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
                    },
                    _=>panic!("Unexpected or pre-cancelled capacity prompt reached the peer"),
                }
            },
            Some("session/close")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{}})),
            _=>panic!("Unexpected capacity fixture RPC"),
        }
    }
}
fn queue_proof(){
    let cancellation_proof=std::env::args().any(|v|v=="--cancel-dispatch-proof");
    let mut actual_prompt_count=0usize;
    let typed=std::env::args().any(|v|v=="--prompt-attachments");
    let pre_cancel_audio=std::env::args().any(|v|v=="--prompt-audio-pre-cancel");
    let audio=pre_cancel_audio||std::env::args().any(|v|v=="--prompt-audio");
    let wrong_audio=std::env::args().any(|v|v=="--prompt-audio-wrong-cap");
    let mut lines=io::stdin().lock().lines();
    let model=|current:&str|json!([{"id":"model","name":"Model","category":"model","type":"select","currentValue":current,"options":[{"value":"a","name":"A"},{"value":"b","name":"B"}]}]);
    while let Some(Ok(line))=lines.next(){
        let req:Value=serde_json::from_str(&line).unwrap();let id=req["id"].clone();let p=&req["params"];
        match req["method"].as_str(){
            Some("initialize")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":if typed{json!({"promptCapabilities":{"image":true,"embeddedContext":true}})}else if audio{json!({"promptCapabilities":{"audio":true}})}else if wrong_audio{json!({"promptCapabilities":{"audio":"true"}})}else{json!({})}}})),
            Some("session/new")=>{
                // Emulate a vendor client writing process preferences. The
                // file belongs to its isolated HOME, never project discovery.
                let cwd=std::env::current_dir().unwrap();
                let home=std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
                assert_ne!(home,cwd);assert!(!home.starts_with(&cwd)&&!cwd.starts_with(&home));
                std::fs::write(home.join("vendor-test-preferences"),b"scoped").unwrap();
                assert!(std::fs::read_dir(&cwd).unwrap().next().is_none());
                // Exercise actual process cwd and the exact ACP attach parameter.
                let root=std::path::Path::new(p["cwd"].as_str().expect("ACP workspace path"));
                assert!(root.is_absolute()&&root.is_dir());
                assert_eq!(root.canonicalize().unwrap(),cwd.canonicalize().unwrap());
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"queue-session","configOptions":model("a")}}));
            },
            Some("session/prompt")=>{
                assert_eq!(p["sessionId"],"queue-session");
                let text=p["prompt"][0]["text"].as_str().unwrap();
                if cancellation_proof{
                    // A predispatch marker crossing the wire is a hard
                    // failure. Subsequent exact counts independently prove
                    // that no local-cancelled request reached this peer.
                    assert!(!text.starts_with("never-dispatch"),"Local cancelled prompt reached real peer");
                    actual_prompt_count+=1;
                    // A trailing delimiter allows the existing credential
                    // stream guard to release the complete safe marker while
                    // the active fixture waits for the actual ACP cancel.
                    let body=format!("COUNT:{actual_prompt_count}:{text}{}",if text=="active-cancel-proof"{" "}else{""});
                    emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"queue-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":body}}}}));
                    if text=="active-cancel-proof"{
                        let line=lines.next().unwrap().unwrap();let cancel:Value=serde_json::from_str(&line).unwrap();
                        assert_eq!(cancel["method"],"session/cancel");assert_eq!(cancel["params"]["sessionId"],"queue-session");
                        emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"cancelled"}}));
                    }else{
                        thread::sleep(Duration::from_millis(100));
                        emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
                    }
                    continue;
                }
                if text=="typed-proof"{
                    let blocks=p["prompt"].as_array().unwrap();
                    assert_eq!(blocks.len(),6);
                    let data=blocks[1]["text"].as_str().unwrap().split_once(": ").unwrap().1;
                    assert_eq!(serde_json::from_str::<Value>(data).unwrap(),json!({"name":"Paste.txt","text":"Exact 中文 text\nsecond line"}));
                    assert_eq!(blocks[3],json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a5n0AAAAASUVORK5CYII="}));
                    assert_eq!(blocks[5]["type"],"resource");assert_eq!(blocks[5]["resource"]["mimeType"],"application/pdf");
                    assert_eq!(blocks[5]["resource"]["blob"],"JVBERi0xLjcK");
                    let uri=blocks[5]["resource"]["uri"].as_str().unwrap();assert!(uri.starts_with("litshop-attachment://sha256/")&&!uri.contains("file:"));
                    assert_eq!(p.get("_meta"),None);
                }
                if text=="audio-proof"{
                    assert!(audio&&!pre_cancel_audio,"unadvertised or pre-cancelled audio prompt crossed the wire");
                    let blocks=p["prompt"].as_array().unwrap();
                    assert_eq!(blocks.len(),3);
                    assert_eq!(blocks[1],json!({"type":"text","text":"Owner-attached audio data: \"Voice.wav\""}));
                    assert_eq!(blocks[2],json!({"type":"audio","mimeType":"audio/wav","data":"UklGRiwAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQgAAAAAAHgAiP8AAA=="}));
                    assert!(p.get("_meta").is_none());
                }
                if text=="cancel-fixture"{
                    let line=lines.next().unwrap().unwrap();let cancel:Value=serde_json::from_str(&line).unwrap();
                    assert_eq!(cancel["method"],"session/cancel");assert_eq!(cancel["params"]["sessionId"],"queue-session");
                    emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"cancelled"}}));continue;
                }
                thread::sleep(Duration::from_millis(250));
                if text=="drift-fixture"{update("queue-session",model("b"));}
                if text=="abnormal-fixture"{
                    emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"max_tokens"}}));continue;
                }
                let response=match text{"scratch-identity"=>std::env::current_dir().unwrap().to_str().unwrap().into(),"xml-queued"=>r#"<tool_call name="get_item" id="read-1"><arguments>{&quot;id&quot;:&quot;entry&quot;}</arguments></tool_call>"#.into(),"xml-main-idle-proof"=>r#"<tool_call name="read_coordinator_progress" id="read-idle-1"><arguments>{}</arguments></tool_call>"#.into(),s if s.starts_with("<tool_result")=>"XML final".into(),other=>format!("ACK:{other}")};
                emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"queue-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":response}}}}));
                emit(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"queue-session","update":{"sessionUpdate":"usage_update","used":11,"size":100}}}));
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
            },
            _=>panic!("Unexpected queue fixture RPC: {}",req["method"]),
        }
    }
}


fn queue_lifecycle(){
    let mut lines=io::stdin().lock().lines();let mut prompts=0usize;
    while let Some(Ok(line))=lines.next(){
        let req:Value=serde_json::from_str(&line).unwrap();let id=req["id"].clone();let p=&req["params"];
        match req["method"].as_str(){
            Some("initialize")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1,"agentCapabilities":{"_meta":{"litshop.researchTools":{"version":1}},"sessionCapabilities":{"systemPrompt":{}}}}})),
            Some("session/new")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"queue-lifecycle"}})),
            Some("session/prompt")=>{
                prompts+=1;assert!(prompts<=3);
                assert_eq!(p["sessionId"],"queue-lifecycle");
                let text=p["prompt"][0]["text"].as_str().unwrap();
                let blocked=text=="blocked lifecycle";let absent=text=="no report";
                assert!(blocked||absent||text==if prompts==1{"first lifecycle"}else{"queued lifecycle"}||text=="reviewed recovery"&&prompts==2);
                let turn=p["_meta"]["litshop.researchTools"]["turnId"].as_str().unwrap();
                thread::sleep(Duration::from_millis(250));
                if absent{emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));continue;}
                let outcome=if blocked{"blocked"}else{"completed"};
                emit(json!({"jsonrpc":"2.0","id":"owned-complete","method":"_litshop/research/call","params":{"sessionId":"queue-lifecycle","turnId":turn,"callId":format!("complete-{prompts}"),"name":"complete","arguments":{"outcome":outcome,"report":"fixture report","checklist":[{"item":"review","done":true}],"dependencies":[]}}}));
                let r:Value=serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                assert_eq!(r["result"]["value"],json!({"report_recorded":true,"terminal":true,"success_verified":false}));
                emit(json!({"jsonrpc":"2.0","id":"post-complete","method":"_litshop/research/list","params":{"sessionId":"queue-lifecycle","turnId":turn}}));
                let r:Value=serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();assert!(r.get("error").is_some());
                emit(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
            },
            _=>panic!("Unexpected lifecycle queue RPC: {}",req["method"]),
        }
    }
}

/// Actual bounded host diagnostic tests; remote messages deliberately carry
/// a sentinel that must never become the owner's status or error string.
fn connect_failure(mode:&str){
    let mut authenticated=false;
    for line in io::stdin().lock().lines(){
        let q:Value=serde_json::from_str(&line.unwrap()).unwrap();let id=q["id"].clone();
        match q["method"].as_str(){
            Some("initialize")=>emit(json!({"jsonrpc":"2.0","id":id,"result":{
                "protocolVersion":if mode=="handshake"{2}else{1},
                "agentCapabilities":{},"authMethods":if mode=="unsupported"{json!([{"id":"terminal","type":"terminal","name":"Terminal only","command":"DO_NOT_RUN"}])}else{json!([{"id":"login","name":"Synthetic login"}])}
            }})),
            Some("session/new")=>{
                assert!(!authenticated||mode=="retry");
                emit(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"DO_NOT_DISPLAY_REMOTE_MESSAGE"}}));
            }
            Some("authenticate")=>{
                assert!(matches!(mode,"failed"|"retry")&&!authenticated);assert_eq!(q["params"]["methodId"],"login");authenticated=true;
                if mode=="failed"{emit(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"DO_NOT_DISPLAY_REMOTE_MESSAGE"}}));}
                else{emit(json!({"jsonrpc":"2.0","id":id,"result":{}}));}
            }
            _=>panic!("unexpected request before failed attach")
        }
    }
}
