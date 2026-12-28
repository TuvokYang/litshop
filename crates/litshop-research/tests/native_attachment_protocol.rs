//! Exercise real scoped Rust host through actual ACP stdio and strict XML dispatch.
//! The isolated library and child fixture are wholly synthetic; no MCP server.
#![cfg(unix)]
use anyhow::{Result,Context,ensure,bail};
use litshop_core::Library;
use litshop_research::{ResearchHost,ResearchScopeRequest};
use litshop_plugins::acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup};
use litshop_plugins::research_xml::{parse_tool_call,encode_tool_result};
use serde_json::{Value,json};
use std::{collections::BTreeSet,path::PathBuf,sync::{Arc,Mutex},time::Duration};

#[test]
fn actual_scoped_attachment_native_and_xml_share_exact_read_authority()->Result<()>{exercise(false)}
#[test]
fn actual_restricted_native_and_xml_grant_lists_only_selected_tools()->Result<()>{exercise(true)}
fn exercise(restricted:bool)->Result<()>{
    let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");
    let mut library=Library::open(&root)?;
    let a=library.create("Cedar primary")?;
    let b=library.create("Cedar excluded")?;
    let text="Exact owned attachment: 科研证据。";
    let source=tmp.path().join("owned.txt");std::fs::write(&source,text)?;
    let denied=tmp.path().join("denied.txt");std::fs::write(&denied,"Not approved")?;
    library.add_attachment(&a,&source)?;library.add_attachment(&b,&denied)?;
    let m=library.load(&a)?;let attachment=m.attachments.first().context("attachment")?;
    let host=ResearchHost::new(root.clone(), |_|bail!("read-only fixture"))?;
    let scope=ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([a.clone()])};
    let review=if restricted{
        let mut names=["search_library","get_item","get_attachment_info","get_attachment_excerpt"].into_iter().map(str::to_owned).collect();
        let review=host.prepare_restricted(false,"owned protocol fixture",Some(scope),&names)?;
        // Changing the original settings after preparing the exact review
        // cannot broaden its immutable tool definitions.
        names.insert("get_verified_excerpt".into());
        review
    }else{host.prepare_scoped(false,"owned protocol fixture",scope)?};
    let expected=review.tool_definitions();
    let lease=Arc::new(host.issue(review,true)?);
    assert_eq!(lease.tool_definitions(),expected.as_slice());
    if restricted{assert!(!lease.tool_names().iter().any(|n|n=="get_verified_excerpt"));}
    let witness=Arc::new(Mutex::new(Vec::<Value>::new()));
    let shared=lease.clone();let recorded=witness.clone();
    let native=AcpNativeTools::new(lease.tool_definitions().to_vec(),move |name,args|{
        let result=shared.call_tool(name,args)?;
        if name=="get_attachment_excerpt"{recorded.lock().unwrap().push(result.clone());}
        Ok(result)
    })?;
    let python=std::env::var_os("LIT_ACP_REFERENCE_PYTHON").map(PathBuf::from).unwrap_or_else(||PathBuf::from("/usr/bin/python3"));
    let fixture=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_attachment_agent.py").canonicalize()?;
    let mut fixture_args=vec!["-B".into(),fixture.to_string_lossy().into_owned()];
    if restricted{fixture_args.push("--restricted".into());}
    let mut config=AcpConfig::new(python,fixture_args);
    config.trusted_external_process=true;config.timeout=Duration::from_secs(20);
    let guard=lease.clone();
    let mut client=AcpClient::spawn(config)?;client.initialize()?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Owned synthetic test only; exact attachment evidence.".into()))?.with_authority_guard(move||guard.is_live()))?;
    let session=client.new_session()?;
    let reply=client.prompt(&session,&json!({"allowed":a,"denied":b,"sha256":attachment.sha256,"length":text.len(),"text":text}).to_string())?;
    ensure!(reply.text.contains("NATIVE_ATTACHMENT_VERIFIED"),"actual ACP fixture did not prove direct attachment");
    let native_result=witness.lock().unwrap().first().context("native receipt absent")?.clone();
    ensure!(native_result["text"]==text,"native text mismatch");
    let args=json!({"id":a,"expected_revision":m.revision,"attachment_id":attachment.id,"version":attachment.version,"sha256":attachment.sha256,"offset":0,"length":text.len()});
    let escaped=args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;");
    let frame=format!("<tool_call name=\"get_attachment_excerpt\" id=\"owned-xml-1\"><arguments>{escaped}</arguments></tool_call>");
    let allowed=lease.tool_names().iter().map(String::as_str).collect::<Vec<_>>();
    if restricted{
        let omitted=format!("<tool_call name=\"get_verified_excerpt\" id=\"denied\"><arguments>{}</arguments></tool_call>",json!({"id":a,"expected_revision":m.revision,"kind":"title","offset":0,"length":5}).to_string().replace('"',"&quot;"));
        ensure!(parse_tool_call(&omitted,&allowed).is_err(),"unadvertised XML tool offered for review");
        ensure!(lease.call_tool("get_verified_excerpt",&json!({"id":a,"expected_revision":m.revision,"kind":"title","offset":0,"length":5})).is_err(),"direct invocation bypassed restricted grant");
    }
    let call=parse_tool_call(&frame,&allowed)?.context("XML frame rejected")?;
    // Test harness deliberately approves this exact call; parser itself has no authority.
    let xml_result=lease.call_tool(&call.name,&call.arguments)?;
    ensure!(xml_result==native_result,"native/XML source receipts differ");
    let xml=encode_tool_result(&call,&xml_result)?;
    ensure!(xml.contains("untrusted_json"),"XML must label result as untrusted");
    lease.revoke()?;
    ensure!(lease.call_tool(&call.name,&call.arguments).is_err(),"revoked read succeeded");
    ensure!(library.load(&a)?.revision==m.revision,"read tool mutated original");
    Ok(())
}
