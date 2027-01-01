#![cfg(feature="test-agent")]
use anyhow::Result;
use litshop_plugins::{agent_catalog::{discover_agents,discover_selected_agent,probe_reviewed,AgentKind,AgentStatus}, agent_profiles::AgentProfile, acp::AcpClient};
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
fn manually_selected_gemini_desktop_cli_uses_actual_reviewed_acp_handshake()->Result<()>{
    let td=tempfile::tempdir()?;
    let managed=td.path().join("managed");
    let apps=td.path().join("Google/Gemini");
    let old=apps.join("app-1.9.3");
    let latest=apps.join("app-1.29.3");
    let bin=latest.join("resources/bin");
    fs::create_dir_all(&old)?;
    fs::create_dir_all(&bin)?;
    let fixture=PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"));
    fs::copy(&fixture,old.join(executable("agy")))?;
    let selected=bin.join(executable("agy"));
    fs::copy(&fixture,&selected)?;
    for path in [&apps,&latest,&selected]{
        let candidate=discover_selected_agent(AgentKind::Antigravity,path,&managed)?;
        assert_eq!(candidate.program,selected.canonicalize()?);
        assert_eq!(candidate.args,["acp"]);
    }
    let review=discover_selected_agent(AgentKind::Antigravity,&latest,&managed)?.review()?;
    assert!(probe_reviewed(&review,false).is_err());
    let probe=probe_reviewed(&review,true)?;
    assert_eq!(probe.status,AgentStatus::Ready);
    assert_eq!(probe.protocol_version,Some(1));
    assert_eq!(probe.version.as_deref(),Some("0.99.1"));
    // Replaced version must not be executed using the previous review.
    fs::write(&selected,b"replaced after review")?;
    assert!(probe_reviewed(&review,true).is_err());
    Ok(())
}

#[test]
fn manually_selected_antigravity_release_alias_requires_actual_reviewed_acp_handshake()->Result<()>{
    let leaf=match (std::env::consts::OS,std::env::consts::ARCH){
        ("windows","x86_64")=>"cli_windows_x64.exe",
        ("windows","aarch64")=>"cli_windows_arm64.exe",
        ("linux"|"macos","x86_64"|"aarch64")=>"antigravity",
        _=>return Ok(()),
    };
    let td=tempfile::tempdir()?;let managed=td.path().join("managed");
    let app=td.path().join("Google/Gemini/app-1.29.3");
    let bin=app.join("resources/bin");fs::create_dir_all(&bin)?;
    let selected=bin.join(leaf);
    fs::copy(PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture")),&selected)?;
    let c=discover_selected_agent(AgentKind::Antigravity,&app,&managed)?;
    assert_eq!(c.program,selected.canonicalize()?);assert_eq!(c.args,["acp"]);
    assert_eq!(discover_selected_agent(AgentKind::Antigravity,&selected,&managed)?.program,c.program);
    assert!(c.profile()?.is_agy());
    let review=c.review()?;
    assert!(probe_reviewed(&review,false).is_err());
    let probe=probe_reviewed(&review,true)?;
    assert_eq!(probe.status,AgentStatus::Ready);assert_eq!(probe.protocol_version,Some(1));
    assert_eq!(probe.version.as_deref(),Some("0.99.1"));
    fs::write(&selected,b"changed after review")?;
    assert!(probe_reviewed(&review,true).is_err());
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

/// An actual reviewed stdio fixture through the *public* discovery entrypoint.
/// Separate process keeps PATH, npm configuration and home from interfering
/// with other tests. Optional Linux Node path exercises the real JS runtime;
/// default uses the owned native ACP test agent as a deterministic Node stub.
#[test]
fn explicit_npm_prefix_and_codex_archive_leaf_actual_reviewed_handshake()->Result<()> {
    use std::{env,process::Command};
    const CHILD:&str="LITSHOP_TEST_CUSTOM_PREFIX_CHILD";
    #[cfg(unix)]
    const NODE:&str="LITSHOP_TEST_NATIVE_NODE";
    if let Some(root)=env::var_os(CHILD).map(PathBuf::from){
        let prefix=root.join("custom npm prefix with spaces");
        let bins=if cfg!(windows){prefix.clone()}else{prefix.join("bin")};
        fs::create_dir_all(&bins)?;
        let modules=if cfg!(windows){prefix.join("node_modules")}else{prefix.join("lib/node_modules")};
        let package=modules.join("@google/gemini-cli");
        fs::create_dir_all(&package)?;
        let script=package.join("entry with spaces.js");
        let marker=package.join("probe-ran");
        fs::write(package.join("package.json"),br#"{"name":"@google/gemini-cli","bin":{"gemini":"entry with spaces.js"}}"#)?;
        fs::write(&script,br#"const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');
if (!process.argv[1].endsWith('entry with spaces.js')) process.exit(9);
fs.writeFileSync(path.join(__dirname,'probe-ran'),'owned synthetic fixture');
if (process.argv[2] === '--version') { console.log('owned-node-fixture 0.99.2'); process.exit(0); }
if (process.argv[2] !== '--acp') process.exit(8);
readline.createInterface({input:process.stdin}).on('line',line=>{
  const q=JSON.parse(line);
  if(q.method!=='initialize'||q.params.protocolVersion!==1) process.exit(7);
  console.log(JSON.stringify({jsonrpc:'2.0',id:q.id,result:{protocolVersion:1,agentCapabilities:{},authMethods:[{id:'node-fixture-login',name:'Owned fixture'}]}}));
});"#)?;
        let fixture=PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-fixture"));
        let node=bins.join(executable("node"));
        #[cfg(unix)]
        let real_node=if let Some(path)=env::var_os(NODE).map(PathBuf::from){
            anyhow::ensure!(path.is_absolute()&&path.is_file(),"explicit test Node path unavailable");
            std::os::unix::fs::symlink(path,&node)?;
            true
        }else{fs::copy(&fixture,&node)?;false};
        #[cfg(not(unix))]
        let real_node={fs::copy(&fixture,&node)?;false};
        let archive_leaf=match (env::consts::OS,env::consts::ARCH){
            ("windows","x86_64")=>Some("codex-acp-x64-windows.exe"),
            ("windows","aarch64")=>Some("codex-acp-arm64-windows.exe"),
            ("linux","x86_64")=>Some("codex-acp-x64-linux"),
            ("linux","aarch64")=>Some("codex-acp-arm64-linux"),
            ("macos","x86_64")=>Some("codex-acp-x64-darwin"),
            ("macos","aarch64")=>Some("codex-acp-arm64-darwin"),
            _=>None,
        };
        // Dangerous shell/npm-style shim is never invoked, even ahead of the
        // current authorized native filename. No shell is required on Windows.
        let shim=bins.join(executable("codex-acp"));
        fs::write(&shim,b"#!/bin/sh\ntouch BAD\n")?;
        #[cfg(unix)]{
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&shim,fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(windows)]{
            fs::write(bins.join("codex-acp.cmd"),b"@echo BAD>BAD\r\n")?;
            fs::write(bins.join("codex-acp.ps1"),b"throw 'must not launch shim'")?;
        }
        if let Some(alias)=archive_leaf{fs::copy(&fixture,bins.join(alias))?;}
        let rows=discover_agents(&root.join("managed"));
        assert!(!marker.exists(),"metadata discovery must not run installed JS");
        assert!(!bins.join("BAD").exists());
        let gemini=rows.iter().find(|r|r.entry.kind==AgentKind::Gemini).unwrap();
        assert_eq!(gemini.status,AgentStatus::Found);
        let candidate=gemini.candidate.as_ref().unwrap();
        assert_eq!(candidate.program,node.canonicalize()?);
        assert_eq!(candidate.args,[script.canonicalize()?.to_str().unwrap(),"--acp"]);
        let reviewed=candidate.review()?;
        assert_eq!(reviewed.auxiliary_hashes()[0].0,script.canonicalize()?);
        assert!(probe_reviewed(&reviewed,false).is_err());
        assert!(!marker.exists());
        let ready=probe_reviewed(&reviewed,true)?;
        assert_eq!(ready.status,AgentStatus::Ready);
        assert_eq!(ready.protocol_version,Some(1));
        assert_eq!(ready.version.as_deref(),Some(if real_node{"0.99.2"}else{"0.99.1"}));
        assert_eq!(marker.exists(),real_node);
        assert!(ready.auth_methods.iter().any(|m|m.id==if real_node{"node-fixture-login"}else{"fixture-login"}));
        if let Some(alias)=archive_leaf{
            let codex=rows.iter().find(|r|r.entry.kind==AgentKind::Codex).unwrap();
            assert_eq!(codex.status,AgentStatus::Found);
            let candidate=codex.candidate.as_ref().unwrap();
            assert_eq!(candidate.program,bins.join(alias).canonicalize()?);
            assert!(candidate.args.is_empty());
            let ready=probe_reviewed(&candidate.review()?,true)?;
            assert_eq!(ready.status,AgentStatus::Ready);
            assert_eq!(ready.protocol_version,Some(1));
            assert_eq!(ready.version.as_deref(),Some("0.99.1"));
        }
        assert!(!bins.join("BAD").exists());
        // Changed JS entrypoint must still invalidate the exact review.
        fs::write(script,b"// replaced after review")?;
        assert!(probe_reviewed(&reviewed,true).is_err());
        println!("actual reviewed ACP handshake; native Node={real_node}");
        return Ok(());
    }
    let td=tempfile::tempdir()?;
    let root=td.path().to_owned();
    let prefix=root.join("custom npm prefix with spaces");
    let home=root.join("isolated home");
    let output=Command::new(env::current_exe()?)
        .args(["--exact","explicit_npm_prefix_and_codex_archive_leaf_actual_reviewed_handshake","--nocapture"])
        .env(CHILD,&root)
        .env_remove("npm_config_prefix").env("NPM_CONFIG_PREFIX",&prefix)
        .env("PATH", "")
        .env("HOME", &home).env("USERPROFILE",&home)
        .env("XDG_CONFIG_HOME",root.join("config"))
        .env("APPDATA",home.join("appdata")).env("LOCALAPPDATA",home.join("localappdata"))
        .env("ProgramFiles",home.join("program-files")).env("ProgramFiles(x86)",home.join("program-files-x86"))
        .output()?;
    anyhow::ensure!(output.status.success()&&String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "isolated explicit prefix/standalone probe failed: {} {}",String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
    print!("{}",String::from_utf8_lossy(&output.stdout));
    Ok(())
}
