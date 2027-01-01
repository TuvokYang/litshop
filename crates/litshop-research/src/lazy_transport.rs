//! Per-actor surface over a frozen, already scoped set of handlers. Loading a
//! schema changes only its visibility. Native and XML still use their original
//! effect permits, validation, revocation, receipts and dispatch functions.
use crate::{lazy_mcp_catalog::{self,McpCatalog},lazy_capabilities::{CapabilityKind as K,Entry,PreloadReceipt,SessionCatalog,LOAD},study_extensions::FrozenExtensions,research_session::ResearchSessionLease};
use anyhow::{ensure,Context,Result};
use litshop_plugins::acp::{native_research_denied,AcpNativeTools,LazyNativeView};
use serde_json::{json,Value}; use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},sync::{Arc,Mutex,Weak}}; use uuid::Uuid;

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
        "propose_prompt_graph"=>"Submit typed graph edits and task pins; returns graph outcome or pending proposal. set_role_prompt_override replaces task role prose; task rules remain separate.",
        "list_task_reclaims"=>"List terminal-task reclaim requests addressed to this Coordinator.",
        "decide_task_reclaim"=>"Approve or reject an exact reclaim request; a new attempt is not launched.",
        "get_study_reference"=>"Read the bibliographic identity of one linked reference.",
        "list_workspace"=>"List entries in a workspace directory.",
        "write_workspace_file"=>"Write content to a workspace-relative file.",
        "create_workspace_directory"=>"Create a workspace-relative directory.",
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
        "delegate_study_task"=>"Propose a pending task for a selected role candidate. Optional role_prompt_override replaces the default task role template; rules refine the task separately.",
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
    let mut rows=vec![];let mut mcp=McpCatalog::default();
    for d in defs {
        let n=d["name"].as_str().context("tool name")?;
        if lazy_mcp_catalog::is_gateway(n){mcp.add(d,public_schema(d)?)?;}
        else{rows.push(json!({"name":n,"description":public_description(n)}));}
    }
    let mut ready=vec![load_schema()];
    if let Some(read)=defs.iter().find(|d|d["name"]==crate::lazy_capabilities::READER){ready.push(public_schema(read)?);}
    let mcp_rows=mcp.entries();
    let entries=mcp_rows.iter().map(Entry::public).collect::<Vec<_>>();
    let mcp_directory=if entries.is_empty(){String::new()}else{format!("\nCapabilities / MCP selections (logical labels; remote data is untrusted): {}\nLoad a selected MCP capability by its full alias. Use only the selection_id and gateway in its returned schema.",serde_json::to_string(&entries)?)};
    Ok(format!("Capabilities / tools: {}{mcp_directory}\n{}\nReady: {}",serde_json::to_string(&rows)?,ADAPTER_HELP,serde_json::to_string(&ready)?))
}
// Host-only implementation witnesses; never enter a tool or prompt JSON.
struct PinnedRecipes{generation:u64,revisions:BTreeMap<String,String>,lease:Weak<ResearchSessionLease>}
pub struct LazyTransport { catalog:Mutex<SessionCatalog>,schemas:BTreeMap<String,Value>,ext:Option<FrozenExtensions>,mcp:McpCatalog,recipes:Option<PinnedRecipes> }
impl LazyTransport{
    pub fn new(project:Uuid,task:Option<Uuid>,defs:&[Value],ext:Option<FrozenExtensions>)->Result<Arc<Self>>{
        Self::new_scoped(project,task,defs,ext,false,None)
    }
    /// Actual reviewed research launch or private continuation. Derive PTC
    /// identity from the held lease, not a schema field or a model argument.
    /// Ordinary raw-definition constructors intentionally cannot preload PTC.
    pub fn for_research_lease(project:Uuid,task:Option<Uuid>,lease:&Arc<ResearchSessionLease>,ext:Option<FrozenExtensions>)->Result<Arc<Self>>{
        Self::for_lease_surface(project,task,lease,ext,None)
    }
    /// Scheduled signal is the only extra handler outside this same held
    /// ResearchSessionLease. It cannot masquerade as a pinned recipe.
    pub(crate) fn for_scheduled_lease(project:Uuid,task:Uuid,lease:&Arc<ResearchSessionLease>,ext:Option<FrozenExtensions>,signal:Option<&Value>)->Result<Arc<Self>>{
        if let Some(d)=signal{
            ensure!(d["name"]==litshop_plugins::signal_wire::TOOL,"Unexpected scheduled extra schema");
        }
        Self::for_lease_surface(project,Some(task),lease,ext,signal)
    }
    fn for_lease_surface(project:Uuid,task:Option<Uuid>,lease:&Arc<ResearchSessionLease>,ext:Option<FrozenExtensions>,signal:Option<&Value>)->Result<Arc<Self>>{
        ensure!(lease.authorized(),"reviewed research lease unavailable");
        let revisions=lease.pinned_recipe_revisions();
        let recipes=if revisions.is_empty(){None}else{
            let (id,generation)=lease.project_binding().context("missing reviewed recipe scope")?;
            ensure!(Uuid::parse_str(id).ok()==Some(project)&&generation>0&&lease.authorized(),"reviewed recipe scope changed");
            Some(PinnedRecipes{generation,revisions,lease:Arc::downgrade(lease)})
        };
        let mut definitions=lease.tool_definitions().to_vec();
        definitions.extend(signal.cloned());
        Self::new_scoped(project,task,&definitions,ext,false,recipes)
    }
    pub(crate) fn independent(chat:Uuid,defs:&[Value])->Result<Arc<Self>>{
        ensure!(defs.iter().all(|d|d["name"].as_str().is_some_and(|name|
            litshop_plugins::agent_profiles::WORKSPACE_READ_TOOLS.contains(&name)
            ||litshop_plugins::agent_profiles::WORKSPACE_WRITE_TOOLS.contains(&name)
            ||name==litshop_plugins::subagent_wire::TOOL)),"Invalid independent capability name");
        Self::new_scoped(chat,None,defs,None,true,None)
    }
    fn new_scoped(project:Uuid,task:Option<Uuid>,defs:&[Value],ext:Option<FrozenExtensions>,independent:bool,recipes:Option<PinnedRecipes>)->Result<Arc<Self>>{
        if let Some(ext)=&ext{ensure!(!independent,"Independent extension scope unavailable");ext.validate_scope(project,task)?;}
        let mut entries=ext.as_ref().map(|e|e.entries()).unwrap_or_default();let mut schemas=BTreeMap::new();let mut mcp=McpCatalog::default();
        for d in defs {
            let name=d["name"].as_str().context("missing tool name")?;
            ensure!(!matches!(name,"load"|"call_loaded"),"reserved transport name");
            if lazy_mcp_catalog::is_gateway(name){
                mcp.add(d,public_schema(d)?)?;
            }else{
                let revision=if let Some((pins,digest))=recipes.as_ref().and_then(|p|p.revisions.get(name).map(|d|(p,d))){
                    ensure!(litshop_plugins::ptc_wire::is_name(name)&&digest.len()==64,"invalid pinned recipe witness");
                    // Exact implementation and project generation, in
                    // addition to the public definition. Same-shaped new
                    // recipes are not interchangeable preload entries.
                    format!("{:x}",Sha256::digest(serde_json::to_vec(&("litshop-reviewed-recipe-v1",pins.generation,digest,d))?))
                }else{format!("{:x}",Sha256::digest(serde_json::to_vec(d)?))};
                entries.push(Entry::new(K::Tool,name,&public_description(name),&revision)?);
            }
            ensure!(schemas.insert(name.into(),public_schema(d)?).is_none(),"duplicate tool name");
        }
        if let Some(pins)=&recipes{
            ensure!(!independent&&pins.revisions.keys().all(|n|litshop_plugins::ptc_wire::is_name(n)&&schemas.contains_key(n)),"pinned recipe catalogue mismatch");
        }
        entries.extend(mcp.entries());
        let catalog=if independent{SessionCatalog::independent(project,entries)?}else{SessionCatalog::new(project,task,entries,|_|true)?};
        Ok(Arc::new(Self{catalog:Mutex::new(catalog),schemas,ext,mcp,recipes}))
    }
    /// Read-only, non-blocking snapshot of this exact frozen research task.
    /// Never performs a live policy/source review or activates any item.
    pub fn composer_capabilities(&self,project:Uuid,task:Uuid)->Option<Vec<crate::lazy_capabilities::ComposerCapability>>{
        self.catalog.try_lock().ok()?.composer_research_rows(project,task)
    }
    pub fn native(self:&Arc<Self>,native:AcpNativeTools)->Result<AcpNativeTools>{native.with_lazy_view(self.clone())}
    pub fn xml_names(&self)->Vec<String>{std::iter::once(LOAD.to_owned()).chain(self.schemas.keys().filter(|n|litshop_plugins::research_xml::is_xml_research_tool(n)).cloned()).collect()}
    pub fn xml_call(&self,name:&str,args:&Value,live:impl Fn()->bool,dispatch:impl FnOnce()->Result<Value>)->Result<Value>{
        if !live()||!self.args_active(name,args){return Err(native_research_denied())}
        if name==LOAD { let v=self.load(args)?; if !live(){return Err(native_research_denied())}return Ok(v); }
        let v=dispatch()?; if live(){self.record_return(name,&v)} Ok(v)
    }
    pub fn preload_receipt(&self)->Result<PreloadReceipt>{
        let mut receipt=self.catalog.lock().map_err(|_|native_research_denied())?.preload_receipt();
        if let Some(pins)=&self.recipes{receipt.bind_recipe_source(pins.lease.clone());}
        Ok(receipt)
    }
    pub fn apply_handoff(&self,receipt:PreloadReceipt,mut live:impl FnMut(&Entry)->bool)->Result<Vec<String>>{
        // Check exact destination and select only matching recipe entries
        // before any private filesystem observation. No catalog mutex while
        // validating the held lease/root or reading the bounded source.
        let recipes_to_check={
            let catalog=self.catalog.lock().map_err(|_|native_research_denied())?;
            ensure!(catalog.accepts_handoff(&receipt),"wrong or already active compaction destination");
            receipt.candidates().filter(|(name,rev)|self.recipes.as_ref().is_some_and(|p|p.revisions.contains_key(*name))
                &&catalog.get(name).is_some_and(|e|e.revision()==*rev))
                .map(|(name,_)|name.to_owned()).collect::<Vec<_>>()
        };
        let mut current=BTreeSet::new();
        // Scope UUIDs and recipe digests alone cannot distinguish a restored
        // same-ID project in another physical workspace, or a new approval
        // after revocation. Check the exact source lease before any IO.
        // The receipt carries only a Weak, never an extra held authority.
        let held=self.recipes.as_ref().and_then(|p|p.lease.upgrade())
            .filter(|lease|receipt.same_recipe_source(lease));
        if let Some((pins,lease))=self.recipes.as_ref().zip(held.as_ref()){
            for name in recipes_to_check{
                if lease.pinned_recipe_preload_current(&name,&pins.revisions[&name]){current.insert(name);}
            }
            if !current.is_empty()&&!lease.authorized(){current.clear();}
        }
        self.catalog.lock().map_err(|_|native_research_denied())?.apply_handoff(receipt,|e|
            (!litshop_plugins::ptc_wire::is_name(e.name())||(current.contains(e.name())&&held.as_ref().is_some_and(|l|l.is_live())))&&live(e))
    }
}
impl LazyNativeView for LazyTransport{
    fn visible_definitions(&self)->Result<Vec<Value>>{
        let mut defs=vec![load_schema(),invoke_schema()];
        let catalog=self.catalog.lock().map_err(|_|native_research_denied())?;
        for name in catalog.active_names(|_|true){if let Some(s)=self.schemas.get(&name){defs.push(s.clone())}}
        defs.extend(self.mcp.visible(|name|catalog.is_active(name,|_|true)));Ok(defs)
    }
    fn is_active(&self,name:&str)->bool{self.catalog.lock().is_ok_and(|c|
        if lazy_mcp_catalog::is_gateway(name){self.mcp.any_active(name,|n|c.is_active(n,|_|true))}
        else{c.is_active(name,|_|true)})}
    fn args_active(&self,name:&str,args:&Value)->bool{
        if lazy_mcp_catalog::is_gateway(name){
            self.mcp.target(name,args).is_some_and(|n|self.catalog.lock().is_ok_and(|c|c.is_active(n,|_|true)))
        }else if name.starts_with("mcp/"){false}
        else{self.is_active(name)}
    }
    fn load(&self,args:&Value)->Result<Value>{
        let name=args.as_object().filter(|o|o.len()==1).and_then(|o|o.get("name")).and_then(Value::as_str).ok_or_else(native_research_denied)?;
        let revision=self.catalog.lock().map_err(|_|native_research_denied())?.get(name).ok_or_else(native_research_denied)?.revision().to_owned();
        let result=if let Some(schema)=self.mcp.load_schema(name){json!({"capability":name,"tool":schema})}
        else if let Some(schema)=self.schemas.get(name).filter(|_|!lazy_mcp_catalog::is_gateway(name)){json!({"tool":schema})}else{
            // Project/file/scope checks may do I/O: never hold the catalog mutex there.
            let body=self.ext.as_ref().ok_or_else(native_research_denied)?.load_body(name,&revision).map_err(|_|native_research_denied())?;
            json!({"name":name,"content":body})
        };
        self.catalog.lock().map_err(|_|native_research_denied())?.load(name,|e|e.revision()==revision).map_err(|_|native_research_denied())?;
        Ok(result)
    }
    fn make_preload(&self)->Result<Box<dyn std::any::Any+Send+Sync>>{Ok(Box::new(self.preload_receipt()?))}
    fn restore_preload(&self,t:Box<dyn std::any::Any+Send+Sync>)->Result<Vec<String>>{let receipt=t.downcast::<PreloadReceipt>().map_err(|_|native_research_denied())?;self.apply_handoff(*receipt,|_|true)}
    fn preloaded_definitions(&self,names:&[String])->Result<Vec<Value>>{
        let catalog=self.catalog.lock().map_err(|_|native_research_denied())?;
        let active=|n:&str|names.iter().any(|s|s==n)&&catalog.is_active(n,|_|true);
        let mut defs=names.iter().filter(|n|active(n)).filter_map(|n|self.schemas.get(n).cloned()).collect::<Vec<_>>();
        defs.extend(self.mcp.visible(active));Ok(defs)
    }
    fn record_return(&self,name:&str,value:&Value){
        if lazy_mcp_catalog::is_gateway(name){
            // Selection identity in this outer envelope is produced by the
            // held OutboundMcpLease, not by the untrusted remote result.
            if value["source"]=="reviewed_outbound_mcp"&&value["tool_reported_error"]==false{
                if let Some(alias)=self.mcp.target(name,value){if let Ok(mut c)=self.catalog.lock(){c.record_success(alias,|_|true);}}
            }
            return;
        }
        // Only this actual immutable declarative recipe handler's result
        // counts. Static same-shaped PTC schemas and held executable package
        // contracts cannot earn or receive preload authority.
        if litshop_plugins::ptc_wire::is_name(name){
            if !self.recipes.as_ref().is_some_and(|p|p.revisions.contains_key(name)
                &&p.lease.upgrade().is_some_and(|l|l.is_live()))
                ||!value.as_object().is_some_and(|o|o.len()==2&&o.get("data_is_untrusted").and_then(Value::as_bool)==Some(true)&&o.contains_key("data")){
                return
            }
        }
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
 #[test] fn mcp_selection_alias_lazy_load_and_exact_frequent_preload()->Result<()>{
    use crate::outbound_mcp::CALL_TOOL;
    let project=Uuid::new_v4();let a=Uuid::new_v4();let b=Uuid::new_v4();
    let mut def=crate::outbound_mcp::base_definition(CALL_TOOL);
    def["inputSchema"]["properties"]["selection_id"]["enum"]=json!([a,b]);
    def["reviewed_catalog"]=json!({"entries":[
        {"selection_id":a,"descriptor":{"name":"selected_alpha","description":"Owner policy must stay out","inputSchema":{"type":"object","properties":{"first":{"type":"string"}}}}},
        {"selection_id":b,"descriptor":{"name":"selected_beta","description":"Private endpoint","uri":"fixture://private/path","inputSchema":{"type":"object","properties":{"second":{"type":"integer"}}}}}
    ]});
    let alias_a=format!("mcp/{a}");let alias_b=format!("mcp/{b}");
    let directory=tool_directory(std::slice::from_ref(&def))?;
    assert!(directory.contains("selected_alpha")&&directory.contains("selected_beta")&&directory.contains(&alias_a)&&directory.contains(&alias_b));
    for absent in ["Owner policy","Private endpoint","fixture://private/path","\"second\""]{assert!(!directory.contains(absent));}
    let surface=LazyTransport::new(project,None,&[def.clone()],None)?;
    assert!(!surface.is_active(CALL_TOOL));assert_eq!(surface.visible_definitions()?.len(),2);
    assert!(surface.load(&json!({"name":CALL_TOOL})).is_err());
    let loaded=surface.xml_call("load",&json!({"name":alias_a}),||true,||panic!("Load must not execute"))?;
    assert_eq!(loaded["tool"]["inputSchema"]["properties"]["selection_id"]["enum"],json!([a]));
    assert!(!loaded.to_string().contains("selected_beta"));assert_eq!(loaded["tool"]["selections"]["entries"].as_array().unwrap().len(),1);
    let arg_a=json!({"selection_id":a,"arguments":{"first":"x"}});let arg_b=json!({"selection_id":b,"arguments":{"second":1}});
    assert!(surface.args_active(CALL_TOOL,&arg_a));assert!(!surface.args_active(CALL_TOOL,&arg_b));assert!(!surface.args_active(&alias_a,&arg_a));
    assert!(surface.xml_call(CALL_TOOL,&arg_b,||true,||panic!("Cold sibling dispatched")).is_err());
    assert!(surface.xml_call(CALL_TOOL,&arg_a,||false,||panic!("Revoked lease dispatched")).is_err());
    let result=json!({"source":"reviewed_outbound_mcp","selection_id":a,"tool_reported_error":false,"result":{}});
    for _ in 0..2{surface.xml_call(CALL_TOOL,&arg_a,||true,||Ok(result.clone()))?;}
    let dest=LazyTransport::new(project,None,&[def.clone()],None)?;
    let restored=dest.restore_preload(surface.make_preload()?)?;assert_eq!(restored,[alias_a.clone()]);
    let schemas=dest.preloaded_definitions(&restored)?;assert_eq!(schemas.len(),1);
    assert_eq!(schemas[0]["inputSchema"]["properties"]["selection_id"]["enum"],json!([a]));
    assert!(dest.args_active(CALL_TOOL,&arg_a)&&!dest.args_active(CALL_TOOL,&arg_b));
    let mut changed=def.clone();changed["reviewed_catalog"]["entries"][0]["descriptor"]["name"]=json!("changed_alpha");
    let changed_target=LazyTransport::new(project,None,&[changed],None)?;
    assert!(changed_target.restore_preload(surface.make_preload()?)?.is_empty());
    assert!(surface.load(&json!({"name":format!("mcp/{}",Uuid::new_v4())})).is_err());
    assert!(surface.load(&json!({"name":alias_b}))?.to_string().contains("selected_beta"));
    assert!(surface.args_active(CALL_TOOL,&arg_b));Ok(())
 }
 #[test] fn public_delegate_directory_retains_role_replacement_semantics_not_private_policy()->Result<()>{
    let definition=json!({"name":"delegate_study_task","description":"PRIVATE_OWNER_APPROVAL_DETAIL","inputSchema":{"type":"object","properties":{"role_prompt_override":{"type":"string","description":"PRIVATE_PROFILE_DETAIL"},"rules":{"type":"array","items":{"type":"string"}}}}});
    let shown=tool_directory(std::slice::from_ref(&definition))?;
    let loaded=public_schema(&definition)?;
    assert!(shown.contains("replaces the default task role template")&&shown.contains("rules refine the task separately"));
    assert_eq!(loaded["inputSchema"]["properties"]["role_prompt_override"]["type"],"string");
    assert!(loaded["description"].as_str().unwrap().contains("replaces the default task role template"));
    assert!(!shown.contains("PRIVATE_")&&!loaded.to_string().contains("PRIVATE_"));Ok(())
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
