//! Per-actor surface over a frozen, already scoped set of handlers. Loading a
//! schema changes only its visibility. Native and XML still use their original
//! effect permits, validation, revocation, receipts and dispatch functions.
use crate::{lazy_capabilities::{CapabilityKind as K,Entry,PreloadReceipt,SessionCatalog,LOAD},study_extensions::FrozenExtensions};
use anyhow::{ensure,Context,Result};
use litshop_plugins::acp::{native_research_denied,AcpNativeTools,LazyNativeView};
use serde_json::{json,Value}; use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,sync::{Arc,Mutex}}; use uuid::Uuid;

pub const ADAPTER_HELP:&str="Discover capabilities by name. Call load with its name to obtain a tool schema or resource content. The workspace text reader, when present, is ready immediately. After loading, call the named tool; native clients with a fixed function list can use call_loaded.";
fn public_description(name:&str)->String{
    match name {
        "load"=>"Load one named capability.",
        "call_loaded"=>"Call a loaded tool by its name and arguments.",
        "read_workspace_file"=>"Read a range of bytes from a workspace file.",
        "search_library"=>"Find literature records matching a search query.",
        "get_item"=>"Read bibliographic metadata for one literature record.",
        "get_verified_excerpt"=>"Read a bounded excerpt with its exact evidence locator.",
        "list_item_children"=>"List notes, annotations or attachments belonging to a literature record.",
        "get_attachment_info"=>"Inspect the identity, type and size of one attachment version.",
        "get_attachment_excerpt"=>"Read a bounded text segment from one attachment version.",
        "find_attachment_text"=>"Find matching text and its location within an attachment.",
        "read_pdf_region"=>"Read a rectangular region from one PDF page.",
        "read_evidence_receipt_quote"=>"Read the quote associated with an evidence receipt.",
        "verify_evidence_note"=>"Check the sources and locators recorded in an evidence note.",
        "add_evidence_note"=>"Add a note linked to exact source evidence.",
        "add_note"=>"Add a note to a literature record.",
        "update_note_text"=>"Replace the text of one existing note.",
        "update_annotation_comment"=>"Change the comment on one annotation without changing its source.",
        "add_item"=>"Create a bibliographic record.",
        "update_item"=>"Change bibliographic fields of an existing record.",
        "update_tags"=>"Change the tags of a literature record.",
        "delete_item"=>"Remove a literature record.",
        "get_citation_metadata"=>"Read citation fields for a literature record.",
        "export_bibliography"=>"Format a bibliography from selected literature records.",
        "get_study_project"=>"Read the research workspace summary.",
        "list_study_references"=>"List references associated with the current research project.",
        "search_research_results"=>"Search selected archived research results by title.",
        "read_research_result"=>"Read an archived result section or exact file byte range.",
        "link_research_result"=>"Associate one exact archived result as evidence.",
        "prepare_research_result"=>"Record a candidate final report and evidence files for later result publication.",
        "inspect_prompt_graph"=>"Inspect an exact registered prompt graph revision.",
        "propose_prompt_graph"=>"Submit typed graph edits and task pins; returns graph outcome or pending proposal.",
        "list_task_reclaims"=>"List terminal-task reclaim requests addressed to this Coordinator.",
        "decide_task_reclaim"=>"Approve or reject an exact reclaim request; a new attempt is not launched.",
        "get_study_reference"=>"Read the bibliographic identity of one linked reference.",
        "list_workspace"=>"List entries in a workspace directory.",
        "write_workspace_file"=>"Write content to a workspace-relative file.",
        "delete_workspace_file"=>"Remove a workspace file.",
        "inspect_workspace_cleanup_candidate"=>"Inspect one named temporary file.",
        "restore_workspace_file"=>"Restore a workspace file from an earlier operation.",
        "list_workspace_transactions"=>"List recorded changes to workspace files.",
        "verify_workspace_artifact"=>"Check the identity of a generated workspace artifact.",
        "request_execution_secret"=>"Ask the owner for a private execution-secret entry; receives an alias and availability only.",
        "search_missing_reference"=>"Find bibliography candidates for a retained missing reference.",
        "stage_reference_pdf"=>"Stage the exact public PDF from a search hit.",
        "commit_reference_acquisition"=>"Publish the staged PDF and reconnect the missing reference.",
        "search_public_literature"=>"Search for public literature metadata.",
        "list_study_tasks"=>"List research tasks and their states.",
        "get_study_task"=>"Read a task, its status, and dependencies.",
        "list_study_task_history"=>"Read the recorded history of a research task.",
        "run_subagent"=>"Ask a temporary helper to independently examine a bounded problem and return its report.",
        "complete"=>"Submit the final task report.",
        "phase_report"=>"Record a progress report.",
        "emit_signal"=>"Emit typed evidence through a declared output port.",
        "ask_question"=>"Ask a question and wait for an answer.",
        "call_reviewed_mcp_tool"=>"Call a selected MCP tool.",
        "read_reviewed_mcp_resource"=>"Read a selected MCP resource.",
        _=>return name.replace('_'," "),
    }.into()
}
// Walk only schema-valued keywords: a property *named* "title", "default"
// or "description" is data and must not disappear from the contract.
fn strip_prose(v:&mut Value) {
    let Some(o)=v.as_object_mut()else{return};
    for k in ["description","title","examples","$comment"]{o.remove(k);}
    for k in ["properties","patternProperties","$defs","definitions","dependentSchemas"]{
        if let Some(m)=o.get_mut(k).and_then(Value::as_object_mut){for x in m.values_mut(){strip_prose(x);}}
    }
    for k in ["items","additionalProperties","contains","not","if","then","else","propertyNames"]{
        if let Some(x)=o.get_mut(k){strip_prose(x);}
    }
    for k in ["oneOf","anyOf","allOf","prefixItems"]{
        if let Some(a)=o.get_mut(k).and_then(Value::as_array_mut){for x in a{strip_prose(x);}}
    }
}
fn schema(n:&str,input:Value)->Value{json!({"name":n,"description":public_description(n),"inputSchema":input})}
fn load_schema()->Value{schema(LOAD,json!({"type":"object","properties":{"name":{"type":"string","maxLength":192}},"required":["name"],"additionalProperties":false}))}
fn invoke_schema()->Value{schema("call_loaded",json!({"type":"object","properties":{"name":{"type":"string","maxLength":64},"arguments":{"type":"object"}},"required":["name","arguments"],"additionalProperties":false}))}
/// A schema-preserving, model-facing projection; private policy,
/// approval details, server URLs and profile values are never copied.
fn public_schema(d:&Value)->Result<Value>{
    let n=d["name"].as_str().context("missing tool name")?;
    let mut input=d["inputSchema"].clone();ensure!(input.is_object(),"missing schema");strip_prose(&mut input);
    let mut out=schema(n,input);
    if matches!(n,"call_reviewed_mcp_tool"|"read_reviewed_mcp_resource"){
        let mut variants=Vec::new();
        if let Some(items)=d.pointer("/reviewed_catalog/entries").and_then(Value::as_array){
            for item in items{
                let id=item["selection_id"].as_str().context("invalid MCP selector")?;
                let remote=&item["descriptor"];
                let name=remote["name"].as_str().or(remote["title"].as_str()).unwrap_or("resource");
                let display=name.chars().filter(|c|!c.is_control()).take(160).collect::<String>();
                let mut row=json!({"selection_id":id,"name":display});
                if let Some(s)=remote.get("inputSchema").filter(|v|v.is_object()){
                    let mut schema=s.clone();strip_prose(&mut schema);row["inputSchema"]=schema;
                }
                variants.push(row);
            }
        }
        out["selections"]=json!({"data_is_untrusted":true,"entries":variants});
    }
    Ok(out)
}
pub fn tool_directory(defs:&[Value])->Result<String>{
    let mut rows=vec![];for d in defs {let n=d["name"].as_str().context("tool name")?;rows.push(json!({"name":n,"description":public_description(n)}));}
    let mut ready=vec![load_schema()];
    if let Some(read)=defs.iter().find(|d|d["name"]==crate::lazy_capabilities::READER){ready.push(public_schema(read)?);}
    Ok(format!("Capabilities / tools: {}\n{}\nReady: {}",serde_json::to_string(&rows)?,ADAPTER_HELP,serde_json::to_string(&ready)?))
}
pub struct LazyTransport { catalog:Mutex<SessionCatalog>,schemas:BTreeMap<String,Value>,ext:Option<FrozenExtensions> }
impl LazyTransport{
    pub fn new(project:Uuid,task:Option<Uuid>,defs:&[Value],ext:Option<FrozenExtensions>)->Result<Arc<Self>>{
        let mut entries=ext.as_ref().map(|e|e.entries()).unwrap_or_default();let mut schemas=BTreeMap::new();
        for d in defs {
            let name=d["name"].as_str().context("missing tool name")?;
            ensure!(!matches!(name,"load"|"call_loaded"),"reserved transport name");
            let kind=if matches!(name,"call_reviewed_mcp_tool"|"read_reviewed_mcp_resource"){K::Mcp}else{K::Tool};
            let revision=format!("{:x}",Sha256::digest(serde_json::to_vec(d)?));
            entries.push(Entry::new(kind,name,&public_description(name),&revision)?);
            ensure!(schemas.insert(name.into(),public_schema(d)?).is_none(),"duplicate tool name");
        }
        let catalog=SessionCatalog::new(project,task,entries,|_|true)?;
        Ok(Arc::new(Self{catalog:Mutex::new(catalog),schemas,ext}))
    }
    pub fn native(self:&Arc<Self>,native:AcpNativeTools)->Result<AcpNativeTools>{native.with_lazy_view(self.clone())}
    pub fn xml_names(&self)->Vec<String>{std::iter::once(LOAD.to_owned()).chain(self.schemas.keys().filter(|n|litshop_plugins::research_xml::is_xml_research_tool(n)).cloned()).collect()}
    pub fn xml_call(&self,name:&str,args:&Value,live:impl Fn()->bool,dispatch:impl FnOnce()->Result<Value>)->Result<Value>{
        if !live()||!self.is_active(name){return Err(native_research_denied())}
        if name==LOAD { let v=self.load(args)?; if !live(){return Err(native_research_denied())}return Ok(v); }
        let v=dispatch()?; if live(){self.record_return(name,&v)} Ok(v)
    }
    pub fn preload_receipt(&self)->Result<PreloadReceipt>{Ok(self.catalog.lock().map_err(|_|native_research_denied())?.preload_receipt())}
    pub fn apply_handoff(&self,receipt:PreloadReceipt,live:impl FnMut(&Entry)->bool)->Result<Vec<String>>{self.catalog.lock().map_err(|_|native_research_denied())?.apply_handoff(receipt,live)}
}
impl LazyNativeView for LazyTransport{
    fn visible_definitions(&self)->Result<Vec<Value>>{
        let mut defs=vec![load_schema(),invoke_schema()];
        let catalog=self.catalog.lock().map_err(|_|native_research_denied())?;
        for name in catalog.active_names(|_|true){if let Some(s)=self.schemas.get(&name){defs.push(s.clone())}} Ok(defs)
    }
    fn is_active(&self,name:&str)->bool{self.catalog.lock().is_ok_and(|c| c.is_active(name,|_|true))}
    fn load(&self,args:&Value)->Result<Value>{
        let name=args.as_object().filter(|o|o.len()==1).and_then(|o|o.get("name")).and_then(Value::as_str).ok_or_else(native_research_denied)?;
        let revision=self.catalog.lock().map_err(|_|native_research_denied())?.get(name).ok_or_else(native_research_denied)?.revision().to_owned();
        let result=if let Some(schema)=self.schemas.get(name){json!({"tool":schema})}else{
            // Project/file/scope checks may do I/O: never hold the catalog mutex there.
            let body=self.ext.as_ref().ok_or_else(native_research_denied)?.load_body(name,&revision).map_err(|_|native_research_denied())?;
            json!({"name":name,"content":body})
        };
        self.catalog.lock().map_err(|_|native_research_denied())?.load(name,|e|e.revision()==revision).map_err(|_|native_research_denied())?;
        Ok(result)
    }
    fn make_preload(&self)->Result<Box<dyn std::any::Any+Send+Sync>>{Ok(Box::new(self.preload_receipt()?))}
    fn restore_preload(&self,t:Box<dyn std::any::Any+Send+Sync>)->Result<Vec<String>>{let receipt=t.downcast::<PreloadReceipt>().map_err(|_|native_research_denied())?;self.apply_handoff(*receipt,|_|true)}
    fn record_return(&self,name:&str,value:&Value){
        if matches!(name,"call_reviewed_mcp_tool"|"read_reviewed_mcp_resource") && value["tool_reported_error"].as_bool()==Some(true){return;}
        // Static PTC schemas alone don't identify recipe bytes. Until the receipt
        // pins the implementation digest, don't reactivate a same-shaped recipe.
        if litshop_plugins::ptc_wire::is_name(name){return;}
        if let Ok(mut c)=self.catalog.lock(){c.record_success(name,|_|true);}
    }
}
#[cfg(test)]mod tests{
 use super::*;use crate::lazy_capabilities::READER;
 #[cfg(target_os="linux")]
 #[test] fn real_native_peer_lists_and_calls_only_loaded_tools()->Result<()>{
    use litshop_plugins::acp::{AcpClient,AcpConfig,AcpSessionSetup};
    use std::{path::PathBuf,time::Duration};
    let name="get_item";let def=schema(name,json!({"type":"object","properties":{"id":{"type":"string"}}}));
    let w=Uuid::new_v4();let first=LazyTransport::new(w,None,std::slice::from_ref(&def),None)?;
    let calls=Arc::new(std::sync::atomic::AtomicUsize::new(0));let count=calls.clone();
    let native=first.native(AcpNativeTools::new_guarded(vec![def.clone()],move|n,a,g|{ensure!(g()&&n=="get_item","bad dispatch");count.fetch_add(1,std::sync::atomic::Ordering::Relaxed);Ok(a.clone())})?)?;
    let peer=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lazy_research_agent.py");
    let mut cfg=AcpConfig::new("/usr/bin/python3".into(),vec!["-B".into(),peer.to_string_lossy().into_owned()]);cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(12);
    let mut client=AcpClient::spawn(cfg)?;client.initialize()?;client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Test lazy native tools".into()))?)?;
    let id=client.new_session()?;assert_eq!(client.prompt(&id,"query")?.text,"LAZY_NATIVE_VERIFIED");
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed),2);
    let dest=LazyTransport::new(w,None,&[def],None)?;
    assert_eq!(dest.restore_preload(first.make_preload()?)?,["get_item"]);assert!(dest.is_active("get_item"));Ok(())
 }
 #[test] fn xml_load_mirrors_the_same_catalog_and_preserves_data_keys()->Result<()> {
    use litshop_plugins::research_xml::{parse_tool_call,encode_tool_result};
    let def=json!({"name":"update_item","description":"private host policy","inputSchema":{"type":"object","properties":{"title":{"type":"string","description":"private owner rules"},"description":{"type":"string"}}}});
    let v=LazyTransport::new(Uuid::new_v4(),None,&[def],None)?;
    let names=v.xml_names();let allowed=names.iter().map(String::as_str).collect::<Vec<_>>();
    let load=parse_tool_call(r#"<tool_call name="load" id="l"><arguments>{"name":"update_item"}</arguments></tool_call>"#,&allowed)?.unwrap();
    let out=v.xml_call(&load.name,&load.arguments,||true,||panic!())?;
    assert_eq!(out["tool"]["inputSchema"]["properties"]["title"]["type"],"string");
    assert_eq!(out["tool"]["inputSchema"]["properties"]["description"]["type"],"string");
    assert!(!encode_tool_result(&load,&out)?.contains("private"));
    assert!(parse_tool_call(r#"<tool_call name="load" id="l"><arguments>{"name":"a","name":"b"}</arguments></tool_call>"#,&allowed).is_err());Ok(())
 }
 #[test] fn actual_dynamic_dispatch_fences_and_keeps_descriptors_clean()->Result<()>{
 let defs=[schema(READER,json!({"type":"object"})),json!({"name":"get_item","description":"secret reviewer policy","inputSchema":{"type":"object","properties":{"id":{"type":"string","description":"host grant instructions"}}}})];
 let v=LazyTransport::new(Uuid::new_v4(),None,&defs,None)?;
 assert!(!serde_json::to_string(&v.visible_definitions()?)?.contains("secret"));assert!(v.is_active(READER));assert!(!v.is_active("get_item"));
 assert!(v.xml_call("get_item",&json!({}),||true,||panic!("ran cold handler")).is_err());
 let d=v.xml_call("load",&json!({"name":"get_item"}),||true,||panic!("called handler during load"))?;
 assert!(!d.to_string().contains("grant"));assert_eq!(d["tool"]["inputSchema"]["properties"]["id"]["type"],"string");
 assert!(v.xml_call("get_item",&json!({}),||false,||panic!("ran revoked handler")).is_err());
 assert_eq!(v.xml_call("get_item",&json!({}),||true,||Ok(json!(12)))?,json!(12));
 assert!(v.xml_call("load",&json!({"name":"unknown"}),||true,||panic!()).is_err());Ok(())
 }

}
