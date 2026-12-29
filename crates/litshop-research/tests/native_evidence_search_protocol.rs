//! Actual native ACP stdio and strict whole-response XML through the same
//! exact-scoped literature dispatcher. Fresh synthetic library only.
#![cfg(unix)]
use anyhow::{bail,ensure,Context,Result};
use litshop_core::Library;
use litshop_plugins::{acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup},research_xml::{parse_tool_call,encode_tool_result},evidence_wire::TOOL};
use litshop_research::{ResearchHost,ResearchScopeRequest,ResearchSessionLease};
use serde_json::{json,Value};
use std::{collections::BTreeSet,path::PathBuf,sync::{Arc,Mutex},time::Duration};
fn frame(args:&Value)->String{let encoded=args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;");format!("<tool_call name=\"{TOOL}\" id=\"evidence-1\"><arguments>{encoded}</arguments></tool_call>")}
#[test]
fn actual_native_attachment_search_and_exact_xml_scope_boundary()->Result<()>{
    let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");let mut library=Library::open(&root)?;
    let a=library.create("Owned paper")?;let b=library.create("Excluded paper")?;
    let text=format!("{}αβ {}αβ {} PRIVATE_NOT_IN_CONTEXT","x".repeat(254),"y".repeat(10),"z".repeat(20));
    let path=tmp.path().join("owned.txt");std::fs::write(&path,&text)?;let other=tmp.path().join("excluded.txt");std::fs::write(&other,"αβ private excluded")?;
    library.add_attachment(&a,&path)?;library.add_attachment(&b,&other)?;let m=library.load(&a)?;let denied_m=library.load(&b)?;let attachment=&m.attachments[0];let denied_attachment=&denied_m.attachments[0];
    let args=json!({"id":a,"expected_revision":m.revision,"attachment_id":attachment.id,"version":attachment.version,"sha256":attachment.sha256,"offset":0,"scan_bytes":256,"context_bytes":8,"limit":8,"query":"αβ"});
    let denied=json!({"id":b,"expected_revision":denied_m.revision,"attachment_id":denied_attachment.id,"version":denied_attachment.version,"sha256":denied_attachment.sha256,"offset":0,"query":"αβ"});
    let scope=ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([a.clone()])};let host=ResearchHost::new(root.clone(), |_|bail!("read-only fixture"))?;
    let old=host.issue(host.prepare_scoped(false,"legacy fixture",scope.clone())?,true)?;assert!(!old.tool_names().iter().any(|n|n==TOOL));assert!(old.call_tool(TOOL,&args).is_err());
    let review=host.prepare_restricted(false,"evidence fixture",Some(scope),&BTreeSet::from([TOOL.to_owned()]))?;let native_lease=host.issue(review,true)?;let lease=Arc::new(ResearchSessionLease::new(Some(native_lease),None)?);
    let seen=Arc::new(Mutex::new(Vec::<Value>::new()));let dispatch=lease.clone();let witness=seen.clone();
    let native=AcpNativeTools::new_guarded(lease.tool_definitions().to_vec(),move|name,args,guard|{let result=dispatch.call_tool_guarded(name,args,guard)?;witness.lock().unwrap().push(result.clone());Ok(result)})?;
    let python=std::env::var_os("LIT_ACP_REFERENCE_PYTHON").map(PathBuf::from).unwrap_or_else(||PathBuf::from("/usr/bin/python3"));let fixture=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_attachment_find_agent.py");
    let mut config=AcpConfig::new(python,vec!["-B".into(),fixture.to_string_lossy().into_owned()]);config.trusted_external_process=true;config.timeout=Duration::from_secs(30);
    let mut client=AcpClient::spawn(config)?;client.initialize()?;let authority=lease.clone();client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Literal evidence fixture".into()))?.with_session_authority_guard(move||authority.authorized()))?;let remote=client.new_session()?;
    assert!(client.prompt(&remote,&json!({"args":args,"denied":denied,"fixture_text":text}).to_string())?.text.contains("NATIVE_ATTACHMENT_FIND_VERIFIED"));
    let results=seen.lock().unwrap();assert_eq!(results.len(),2);let first=results[0].clone();drop(results);
    let call=parse_tool_call(&frame(&args),&[TOOL])?.context("XML call missing")?;let xml=lease.call_tool(&call.name,&call.arguments)?;assert_eq!(xml,first);assert!(encode_tool_result(&call,&xml)?.contains("untrusted_json"));
    assert!(parse_tool_call(&frame(&denied),&[]).is_err());assert!(lease.call_tool(TOOL,&denied).is_err());
    let mut invalid=args.clone();invalid["scan_bytes"]=json!(65536);assert!(parse_tool_call(&frame(&invalid),&[TOOL]).is_err());assert!(lease.call_tool(TOOL,&invalid).is_err());
    assert!(parse_tool_call(&frame(&args).replace("&quot;query&quot;:","&quot;offset&quot;:0,&quot;query&quot;:"),&[TOOL]).is_err());
    ensure!(library.load(&a)?==m,"read search changed source manifest");assert_eq!(std::fs::read_to_string(&path)?,text);
    library.add_note(&a,"Owner synthetic revision change")?;assert!(lease.call_tool(TOOL,&args).is_err());lease.revoke()?;assert!(lease.call_tool(TOOL,&args).is_err());Ok(())
}
#[test]
fn literal_search_uses_exact_html_block_not_binary_or_unscoped_text()->Result<()>{
    let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");let mut library=Library::open(&root)?;let id=library.create("HTML paper")?;
    let path=tmp.path().join("paper.html");std::fs::write(&path,"<html><body><p>Fresh semantic αβ evidence.</p><p>Second αβ block.</p></body></html>")?;library.add_attachment(&id,&path)?;let m=library.load(&id)?;let a=&m.attachments[0];let host=ResearchHost::new(root, |_|bail!("read-only fixture"))?;
    let lease=host.issue(host.prepare_restricted(false,"HTML fixture",Some(ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([id.clone()])}),&BTreeSet::from([TOOL.to_owned()]))?,true)?;
    let args=json!({"id":id,"expected_revision":m.revision,"attachment_id":a.id,"version":a.version,"sha256":a.sha256,"segment":1,"offset":0,"query":"αβ"});let result=lease.call_tool(TOOL,&args)?;
    assert_eq!(result["location"]["kind"],"html_block");assert_eq!(result["location"]["block"],1);assert_eq!(result["evidence_kind"],"native_html_semantic_text");assert_eq!(result["matches"].as_array().unwrap().len(),1);assert!(!result.to_string().contains("Second"));assert_eq!(result["whole_attachment_coverage_claimed"],false);
    let call=parse_tool_call(&frame(&args),&[TOOL])?.unwrap();assert_eq!(lease.call_tool(&call.name,&call.arguments)?,result);let mut wrong=args;wrong["segment"]=json!(999);assert!(lease.call_tool(TOOL,&wrong).is_err());assert_eq!(library.load(&id)?,m);Ok(())
}
