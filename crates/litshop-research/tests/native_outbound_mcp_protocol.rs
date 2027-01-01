//! Real owned loopback HTTP MCP + synthetic native ACP and strict XML path.
#![cfg(target_os="linux")]
use anyhow::{Context,Result};
use litshop_plugins::{
    acp::{AcpClient,AcpConfig,AcpEvent,AcpNativeTools,AcpSessionSetup,NativeResearchPhase,NativeResearchCountKind},
    mcp_client::{CatalogKind,McpAuthentication,McpProtocol},
    mcp_runtime::McpConnectionManager,
    research_xml::{parse_tool_call,encode_tool_result}
};
use litshop_research::{outbound_mcp::{OutboundMcpReview,McpSelection,CALL_TOOL,READ_RESOURCE},ResearchSessionLease,
    lazy_transport::{LazyTransport,tool_directory}};
use serde_json::{json,Value};
use std::{io::{BufRead,BufReader},path::PathBuf,process::{Child,Command,Stdio},sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::Duration};
struct Server(Child);
impl Drop for Server {fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}}
#[test]
fn actual_native_mcp_call_and_resource_review_then_xml_stale()->Result<()>{
    let temp=tempfile::tempdir()?;
    let log=temp.path().join("wire.jsonl");
    let fixture=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_outbound_mcp.py");
    let mut server=Server(Command::new("/usr/bin/python3").arg("-B").arg(&fixture).arg("server").arg(&log).stdout(Stdio::piped()).spawn()?);
    let mut port=String::new();
    BufReader::new(server.0.stdout.take().context("fixture stdout")?).read_line(&mut port)?;
    let endpoint=format!("http://127.0.0.1:{}/mcp",port.trim().parse::<u16>()?);
    let manager=McpConnectionManager::default();
    let conn=manager.prepare_connect("owned-fixture".into(),&endpoint,McpProtocol::V2026_07_28,McpAuthentication::None,Duration::from_secs(10))?;
    let id=manager.approve_connect(conn,true,None)?;
    for kind in [CatalogKind::Tools,CatalogKind::Resources]{manager.execute_catalog(manager.prepare_catalog(id,kind,None)?,true)?;}
    let tools=manager.catalog_snapshot(id,CatalogKind::Tools)?;
    let resources=manager.catalog_snapshot(id,CatalogKind::Resources)?;
    let selection=vec![McpSelection::new(tools.clone(),"calculate")?,McpSelection::new(tools.clone(),"other_selected")?,McpSelection::new(resources,"fixture://remote/paper")?];
    let review=OutboundMcpReview::prepare(manager.clone(),"owned",selection.clone())?;
    assert_eq!(review.owner_scope()["selections"].as_array().unwrap().len(),3);
    let defs=review.tool_definitions().to_vec();
    assert!(!serde_json::to_string(&defs)?.contains("not_selected"));
    let owner_seen=Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen=owner_seen.clone();
    let mcp=review.approve(true,move|r|{
        assert_eq!(r.session_label(),"owned");seen.lock().unwrap().push(r.payload().clone());
        Ok(r.payload()["arguments"]["topic"]!="denied")
    })?;
    let lease=Arc::new(ResearchSessionLease::with_mcp(None,None,None,None,Some(mcp))?);
    let dispatch=lease.clone();
    let surface=LazyTransport::new(uuid::Uuid::new_v4(),None,&defs,None)?;
    let native=surface.native(AcpNativeTools::new_guarded(defs.clone(),move|name,args,guard|dispatch.call_tool_guarded(name,args,guard))?)?;
    let mut cfg=AcpConfig::new("/usr/bin/python3".into(),vec!["-B".into(),fixture.display().to_string(),"agent".into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(30);
    let mut client=AcpClient::spawn(cfg)?;client.initialize()?;
    let authority=lease.clone();
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some(tool_directory(&defs)?))?.with_session_authority_guard(move||authority.authorized()))?;
    let session=client.new_session()?;
    let mut events=Vec::new();
    assert!(client.prompt_with_events(&session,"owned fixture",|e|events.push(e))?.text.contains("OWNED_MCP_VERIFIED"));
    assert!(events.iter().any(|e|matches!(e,AcpEvent::NativeResearchTool{phase:NativeResearchPhase::Denied,..})));
    assert!(!events.iter().any(|e|matches!(e,AcpEvent::NativeResearchTool{phase:NativeResearchPhase::DeniedOrUncertain,..})));
    let receipts=events.iter().filter_map(|e|if let AcpEvent::NativeResearchReceipt{receipt,..}=e{(receipt.count_kind==Some(NativeResearchCountKind::Blocks)).then_some(receipt)}else{None}).collect::<Vec<_>>();
    assert_eq!(receipts.len(),2);
    assert!(receipts.iter().all(|r|r.count_kind==Some(NativeResearchCountKind::Blocks)&&r.returned_entries==Some(1)));
    assert!(!serde_json::to_string(&events)?.contains("owned resource"));

    assert_eq!(owner_seen.lock().unwrap().len(),3);
    let id_arg=defs.iter().find(|d|d["name"]==CALL_TOOL).unwrap()["inputSchema"]["properties"]["selection_id"]["enum"][0].as_str().unwrap();
    let args=json!({"selection_id":id_arg,"arguments":{"topic":"approved fixture"}});
    let frame=format!("<tool_call name=\"{CALL_TOOL}\" id=\"xml\"><arguments>{}</arguments></tool_call>",args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;"));
    let call=parse_tool_call(&frame,&[CALL_TOOL,READ_RESOURCE])?.context("XML call missing")?;
    let sibling=defs.iter().find(|d|d["name"]==CALL_TOOL).unwrap()["inputSchema"]["properties"]["selection_id"]["enum"][1].as_str().unwrap();
    let cold=json!({"selection_id":sibling,"arguments":{"second":"cold"}});
    assert!(surface.xml_call(CALL_TOOL,&cold,||lease.authorized(),||panic!("Unloaded sibling must not invoke")).is_err());
    let result=surface.xml_call(&call.name,&call.arguments,||lease.authorized(),||lease.call_tool(&call.name,&call.arguments))?;
    assert!(encode_tool_result(&call,&result)?.contains("&lt;tool_call&gt;"));
    assert_eq!(owner_seen.lock().unwrap().len(),4);
    // Cancellation while the separate owner decision is pending may never
    // send the requested remote call after a late affirmative decision.
    let active=Arc::new(AtomicBool::new(true));let owner=active.clone();
    let pending_review=OutboundMcpReview::prepare(manager.clone(),"cancel",selection.clone())?;
    let pending_id=pending_review.tool_definitions().iter().find(|d|d["name"]==CALL_TOOL).unwrap()["inputSchema"]["properties"]["selection_id"]["enum"][0].as_str().unwrap().to_owned();
    let pending=ResearchSessionLease::with_mcp(None,None,None,None,Some(pending_review.approve(true,move|_|{
        owner.store(false,Ordering::Release);Ok(true)
    })?))?;
    assert!(pending.call_tool_guarded(CALL_TOOL,&json!({"selection_id":pending_id,"arguments":{"topic":"never sent"}}),&||active.load(Ordering::Acquire)).is_err());
    assert!(manager.is_live(id));
    manager.execute_catalog(manager.prepare_catalog(id,CatalogKind::Tools,None)?,true)?;
    assert!(!lease.authorized());
    assert!(lease.call_tool(CALL_TOOL,&args).is_err());
    assert!(surface.xml_call(CALL_TOOL,&args,||lease.authorized(),||panic!("Refreshed remote catalogue must not invoke")).is_err());
    assert!(OutboundMcpReview::prepare(manager.clone(),"stale",selection).is_err());
    lease.revoke()?;assert!(manager.is_live(id));manager.disconnect(id,true)?;
    let methods:Vec<String>=std::fs::read_to_string(log)?.lines().map(|line|serde_json::from_str::<Value>(line).unwrap()["method"].as_str().unwrap().to_owned()).collect();
    assert_eq!(methods,["server/discover","tools/list","resources/list","tools/call","resources/read","tools/call","tools/list"]);
    Ok(())
}
