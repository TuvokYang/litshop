#![cfg(unix)]
use litshop_plugins::acp::{AcpClient, AcpConfig, AcpNativeTools, AcpSessionSetup};
use serde_json::json;
use std::{path::PathBuf, time::Duration};

// Recorded capability subset from unmodified AGY 1.6.2. The responder is a
// synthetic protocol peer, not a claim that an authenticated AGY turn ran.
const PEER: &str = r#"
import sys,json
def get(): return json.loads(sys.stdin.readline())
def reply(r,v): print(json.dumps(dict(jsonrpc='2.0',id=r['id'],result=v)),flush=True)
r=get()
assert r['method']=='initialize'
reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'antigravity':{'systemPrompt':{'append':True}}},'mcpCapabilities':{'http':True},'sessionCapabilities':{'resume':{}}}))
r=get(); p=r['params']
assert not p['mcpServers'] and 'systemPrompt' not in p
if r['method']=='session/new':
 assert p['_meta']=={'antigravity':{'systemPrompt':{'append':'reviewed'}}}
 reply(r,{'sessionId':'S'})
else:
 assert r['method']=='session/resume' and '_meta' not in p
 reply(r,{})
"#;
fn setup() -> AcpClient {
    let mut cfg = AcpConfig::new(
        PathBuf::from("/usr/bin/python3"),
        vec!["-c".into(), PEER.into()],
    );
    cfg.trusted_external_process = true;
    cfg.timeout = Duration::from_secs(5);
    let mut client = AcpClient::spawn(cfg).unwrap();
    client.initialize().unwrap();
    let tools = AcpNativeTools::new(
        vec![json!({"name":"search_library","inputSchema":{"type":"object"}})],
        |_, _| Ok(json!(null)),
    )
    .unwrap();
    assert!(client
        .set_session_setup(AcpSessionSetup::new(Some(tools), None).unwrap())
        .is_err());
    client
        .set_session_setup(AcpSessionSetup::new(None, Some("reviewed".into())).unwrap())
        .unwrap();
    client
}
#[test]
fn new_sends_reviewed_append_once_without_granting_tools() {
    let mut client = setup();
    assert_eq!(client.new_session().unwrap(), "S");
    assert_eq!(client.fallback_system_prompt(), None);
}
#[test]
fn resume_does_not_send_an_unnegotiated_session_new_extension() {
    let mut client = setup();
    client.resume_session("S").unwrap();
    assert_eq!(client.fallback_system_prompt(), Some("reviewed"));
}
