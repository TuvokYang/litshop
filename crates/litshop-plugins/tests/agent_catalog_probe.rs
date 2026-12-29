#![cfg(feature="test-agent")]
use anyhow::Result;
use litshop_plugins::{agent_catalog::{discover_agents,probe_reviewed,AgentKind,AgentStatus}, agent_profiles::AgentProfile, acp::AcpClient};
use std::{fs,path::PathBuf};

fn executable(stem:&str)->String{
    #[cfg(windows)]{format!("{stem}.exe")}
    #[cfg(not(windows))]{stem.to_owned()}
}
#[test]
fn real_subprocess_handshake_requires_review_and_distinguishes_legacy_flag()->Result<()>{
    let td=tempfile::tempdir()?;
    let bins=td.path().join("bin");fs::create_dir(&bins)?;
    let fixture=PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"));
    for name in ["codex-acp","gemini"]{
        fs::copy(&fixture,bins.join(executable(name)))?;
    }
    let rows=discover_agents(td.path());
    let codex=rows.iter().find(|r|r.entry.kind==AgentKind::Codex).unwrap();
    assert_eq!(codex.status,AgentStatus::Found);
    let reviewed=codex.candidate.as_ref().unwrap().review()?;
    assert!(probe_reviewed(&reviewed,false).is_err());
    let ready=probe_reviewed(&reviewed,true)?;
    assert_eq!(ready.status,AgentStatus::Ready);
    assert_eq!(ready.version.as_deref(),Some("0.99.1"));
    assert_eq!(ready.protocol_version,Some(1));
    assert!(ready.auth_methods.iter().any(|a|a.id=="fixture-login"));
    let gemini=rows.iter().find(|r|r.entry.kind==AgentKind::Gemini).unwrap().candidate.as_ref().unwrap();
    let old_review=gemini.review()?;
    assert_eq!(old_review.fallback_args().unwrap(),&["--experimental-acp".to_owned()]);
    let old=probe_reviewed(&old_review,true)?;
    assert_eq!(old.status,AgentStatus::Ready);
    assert_eq!(old.candidate.args,vec!["--experimental-acp".to_owned()]);
    // For direct Node entrypoints the reviewed digest is not merely Node.exe.
    let node=bins.join(executable("node"));fs::copy(&fixture,&node)?;
    let script=td.path().join("entry.js");fs::write(&script,b"// first exact version")?;
    let mut profile=AgentProfile::new("node entry".into(),node)?;
    profile.args=vec![script.to_str().unwrap().to_owned()];
    let review=profile.review()?;
    assert_eq!(review.auxiliary_hashes().len(),1);
    assert_eq!(review.auxiliary_hashes()[0].0,script.canonicalize()?);
    fs::write(&script,b"// second changed version")?;
    assert!(AcpClient::spawn_reviewed(&review,true).is_err());
    // Changing the exact reviewed executable after approval invalidates it.
    let prog=ready.candidate.program;
    fs::write(&prog,b"not an agent")?;
    assert!(probe_reviewed(&reviewed,true).is_err());
    Ok(())
}

#[test]
fn managed_dependency_and_receipt_tampering_refuses_launch()->Result<()>{
    use serde_json::json;
    use sha2::{Digest,Sha256};
    let td=tempfile::tempdir()?;
    let root=td.path();
    let slot=root.join("opencode/versions/fixture-1");
    fs::create_dir_all(&slot)?;
    let exe=executable("opencode");
    let program=slot.join(&exe);
    fs::copy(PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),&program)?;
    let dependency=slot.join("owned-extra.bin");
    fs::write(&dependency,b"original managed dependency")?;
    fn receipt(path:&std::path::Path,exe:&str,dep:&std::path::Path)->Result<serde_json::Value>{
        Ok(json!({"schema":2,"kind":"opencode","version":"fixture-1","pin_sha256":"a".repeat(64),"program":exe,"entry":null,"args":["acp"],"files":{
            (exe):format!("{:x}",Sha256::digest(fs::read(path)?)),
            "owned-extra.bin":format!("{:x}",Sha256::digest(fs::read(dep)?))
        }}))
    }
    let initial=receipt(&program,&exe,&dependency)?;
    fs::write(slot.join("receipt.json"),serde_json::to_vec(&initial)?)?;
    fs::write(root.join("opencode/active.json"),br#"{"schema":1,"version":"fixture-1"}"#)?;
    let rows=discover_agents(root);
    let detected=rows.iter().find(|d|d.entry.kind==AgentKind::OpenCode).unwrap();
    assert_eq!(detected.status,AgentStatus::Found);
    let candidate=detected.candidate.as_ref().unwrap();
    let profile=candidate.profile()?;
    assert!(profile.managed_pin.is_some());
    let reviewed=profile.review()?;
    assert!(reviewed.auxiliary_fingerprint().is_some());
    let saved:AgentProfile=serde_json::from_value(serde_json::to_value(&profile)?)?;
    assert_eq!(saved.managed_pin,profile.managed_pin);
    // Unchanged launcher, changed sibling dependency: reject at both boundaries.
    fs::write(&dependency,b"modified managed dependency")?;
    assert!(candidate.review().is_err());
    assert!(saved.review().is_err());
    assert!(AcpClient::spawn_reviewed(&reviewed,true).is_err());
    // Even replacing the local receipt to match changed bytes doesn't bypass
    // the captured receipt pin.
    fs::write(slot.join("receipt.json"),serde_json::to_vec(&receipt(&program,&exe,&dependency)?)?)?;
    assert!(saved.review().is_err());
    assert!(AcpClient::spawn_reviewed(&reviewed,true).is_err());
    Ok(())
}
