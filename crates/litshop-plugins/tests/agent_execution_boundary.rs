//! Host-side synthetic acceptance, never opens a real user document.
#![cfg(target_os="linux")]
use anyhow::Result;
use litshop_plugins::{acp::{AcpClient,AcpConfig},agent_profiles::AgentProfile};
use std::{fs,path::PathBuf,time::Duration};

#[test]
fn strict_profile_and_legacy_strict_request_fail_before_any_process() -> Result<()> {
    let dir=tempfile::tempdir()?;
    let path=dir.path().join("synthetic-marker");
    let mut profile=AgentProfile::new("strict fixture".into(),"/usr/bin/python3".into())?;
    // Legacy serialized profile retains its clearly trusted workflow.
    let json=serde_json::to_value(&profile)?;
    let legacy:AgentProfile=serde_json::from_value(json)?;
    assert!(!legacy.require_os_isolation&&!AgentProfile::os_isolation_available());
    profile.require_os_isolation=true;
    profile.args=vec!["-c".into(),"import pathlib,sys;pathlib.Path(sys.argv[1]).touch()".into(),path.to_string_lossy().into_owned()];
    profile.validate()?;
    let loaded:AgentProfile=serde_json::from_value(serde_json::to_value(&profile)?)?;
    assert!(loaded.require_os_isolation&&loaded.fresh_copy("strict copy".into())?.require_os_isolation);
    assert!(loaded.review().err().unwrap().to_string().contains("no trusted-process fallback"));
    let mut cfg=AcpConfig::new(profile.program.clone(),profile.args.clone());
    cfg.trusted_external_process=true;
    cfg.require_os_isolation=true;
    assert!(AcpClient::spawn(cfg).err().unwrap().to_string().contains("no trusted-process fallback"));
    assert!(!path.exists());
    Ok(())
}

#[test]
fn actual_explicit_trusted_transport_does_not_create_os_file_isolation()->Result<()> {
    let dir=tempfile::tempdir()?;
    let sentinel=dir.path().join("synthetic-outside");
    let child=dir.path().join("peer.py");
    fs::write(&sentinel,b"fixture only")?;
    fs::write(&child,r#"import pathlib,sys,json,os
# Synthetic exact fixture path, outside disposable ACP cwd.
p=pathlib.Path(sys.argv[1])
assert not p.is_relative_to(pathlib.Path.cwd())
assert p.read_bytes()==b'fixture only'
p.unlink()
for row in sys.stdin:
    req=json.loads(row)
    if req.get("method")=="initialize":
        print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}),flush=True)
"#)?;
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-B".into(),child.to_string_lossy().into_owned(),sentinel.to_string_lossy().into_owned()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut client=AcpClient::spawn(cfg)?;
    assert_eq!(client.initialize()?["protocolVersion"],1);
    assert!(!sentinel.exists(),"temporary cwd/env never promised OS confinement");
    Ok(())
}
