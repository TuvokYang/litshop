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
mode=sys.argv[1]
r=get()
assert r['method']=='initialize'
caps={'mcpCapabilities':{'http':True},'sessionCapabilities':{'resume':{}}}
if mode!='absent':
 caps['_meta']={'antigravity':{'systemPrompt':{'append':{'true':True,'false':False,'malformed':'true','generic':True}[mode]},'tier':True,'turnUsage':True}}
if mode=='generic':
 caps['sessionCapabilities']['systemPrompt']={}
reply(r,dict(protocolVersion=1,agentCapabilities=caps))
r=get(); p=r['params']
assert not p['mcpServers']
if r['method']=='session/new':
 if mode=='true':
  assert 'systemPrompt' not in p and p['_meta']=={'antigravity':{'systemPrompt':{'append':'reviewed'}}}
 elif mode=='generic':
  assert '_meta' not in p and p['systemPrompt']=={'mode':'append','content':[{'type':'text','text':'reviewed'}]}
 else:
  assert 'systemPrompt' not in p and '_meta' not in p
 reply(r,{'sessionId':'S'})
else:
 assert mode=='true' and r['method']=='session/resume' and '_meta' not in p and 'systemPrompt' not in p
 reply(r,{})
"#;
fn setup(mode:&str) -> AcpClient {
    let mut cfg = AcpConfig::new(
        PathBuf::from("/usr/bin/python3"),
        vec!["-c".into(), PEER.into(), mode.into()],
    );
    cfg.trusted_external_process = true;
    cfg.timeout = Duration::from_secs(5);
    let mut client = AcpClient::spawn(cfg).unwrap();
    client.initialize().unwrap();
    assert_eq!(client.supports_new_session_instructions(),matches!(mode,"true"|"generic"));
    assert!(!client.supports_account_quota());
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
    let mut client = setup("true");
    assert_eq!(client.new_session().unwrap(), "S");
    assert_eq!(client.fallback_system_prompt(), None);
}
#[test]
fn resume_does_not_send_an_unnegotiated_session_new_extension() {
    let mut client = setup("true");
    client.resume_session("S").unwrap();
    assert_eq!(client.fallback_system_prompt(), Some("reviewed"));
}

#[test]
fn explicit_false_missing_and_malformed_advertisements_use_reviewed_fallback() {
    for mode in ["false","absent","malformed"] {
        let mut client=setup(mode);
        assert_eq!(client.new_session().unwrap(),"S");
        assert_eq!(client.fallback_system_prompt(),Some("reviewed"));
    }
}
#[test]
fn generic_carrier_wins_when_both_are_advertised() {
    let mut client=setup("generic");
    assert_eq!(client.new_session().unwrap(),"S");
    assert_eq!(client.fallback_system_prompt(),None);
}
