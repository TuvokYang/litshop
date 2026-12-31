//! True read-only project schedule + native ACP + strict XML parity.
#![cfg(unix)]
use anyhow::{ensure, Context, Result};
use litshop_core::Library;
use litshop_plugins::{
    acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup},
    agent_profiles::{AgentProfile,TODO_READ_TOOLS},
    research_xml::{parse_tool_call,encode_tool_result},
};
use litshop_research::{
    study_project::StudyProject,
    study_tools::StudyToolReview,
    study_todo_tools::StudyTodoReview,
    study_scheduler::{StudyStore,TaskSpec,TaskStatus},
    ResearchSessionLease,
};
use serde_json::{json, Value};
use std::{collections::{BTreeMap,BTreeSet},path::PathBuf,sync::Arc,time::Duration};

const TOOL:&str="inspect_study_task_dependencies";
fn spec(title:&str,dependencies:Vec<String>,parent_id:Option<String>)->TaskSpec {
    TaskSpec{prompt_config:None, title:title.into(),prompt:"PRIVATE_SYNTHETIC_PROMPT".into(),dependencies,parent_id}
}
fn complete(store:&mut StudyStore,id:&str)->Result<()> {
    let rev=store.snapshot()?.tasks.into_iter().find(|t|t.id==id).context("task")?.revision;
    let c=store.claim_ready(1,&BTreeMap::from([(id.to_owned(),rev)]))?;
    ensure!(c.len()==1 && c[0].task.id==id,"fixture unexpected claim");
    store.mark_running(id,&c[0].run_id)?;
    store.finish(id,&c[0].run_id,TaskStatus::Succeeded,"PRIVATE_SYNTHETIC_OUTPUT")
}
fn xml(args:&Value)->String {
    format!("<tool_call name=\"{TOOL}\" id=\"exact-dep\"><arguments>{}</arguments></tool_call>",args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;"))
}
#[test]
fn real_diamond_invalidation_native_xml_exact_revision() -> Result<()> {
    let tmp=tempfile::tempdir()?;
    let lib=Library::open(tmp.path().join("library"))?;
    let project=StudyProject::create(&tmp.path().join("projects"),lib.root(),"Dependency fixture","")?;
    let control=project.root().join("schedule");
    std::fs::create_dir(&control)?;
    let mut store=StudyStore::create(&control,"Study","Inspect dependencies")?;
    let a=store.add_task(spec("Ancestor",vec![],None))?;
    let b=store.add_task(spec("Branch B",vec![a.clone()],None))?;
    let c=store.add_task(spec("Branch C",vec![a.clone()],None))?;
    let d=store.add_task(spec("Target",vec![b.clone(),c.clone()],None))?;
    let unrelated=store.add_task(spec("Organizational child",vec![],Some(d.clone())))?;
    for id in [&a,&b,&c] {complete(&mut store,id)?;}
    let rev=store.snapshot()?.tasks.into_iter().find(|t|t.id==a).unwrap().revision;
    store.invalidate(&a,rev,"Evidence withdrawn")?;
    let snapshot=store.snapshot()?;
    let d_rev=snapshot.tasks.iter().find(|t|t.id==d).unwrap().revision;
    let names=BTreeSet::from([TOOL.to_owned()]);
    assert!(TODO_READ_TOOLS.contains(&TOOL));
    assert!(!AgentProfile::new("fixture".into(),tmp.path().join("peer"))?.tool_ceiling().contains(TOOL));
    let grant=StudyTodoReview::prepare(&project,"native+XML exact graph",&names)?.approve(true, |_|panic!("read must not request write"))?;
    let scope=StudyToolReview::prepare_scope_only(&project,"synthetic project")?.approve(true)?;
    let lease=Arc::new(ResearchSessionLease::with_todo(None,Some(scope),None,None,None,None,Some(grant))?);
    let mut args=json!({"id":d,"expected_revision":d_rev,"expected_schedule_revision":snapshot.revision,"offset":0,"limit":2});
    let first=lease.call_tool(TOOL,&args)?;
    assert_eq!(first["predecessor_count"],3);
    assert_eq!(first["blocking_frontier_count"],1);
    assert_eq!(first["direct_dependencies_ready"],false);
    assert_eq!(first["blocking_path_node_count"],3);
    assert_eq!(first["next_offset"],2);
    for row in first["items"].as_array().unwrap(){
        assert_eq!(row["depth"],1);
        assert_eq!(row["toward_target"],d);
        assert_eq!(row["blocking_path_toward_target"],d);
        assert_eq!(row["usability_reason"],"upstream_unusable");
        assert_eq!(row["result_usable"],false);
    }
    args["offset"]=json!(2);
    let last=lease.call_tool(TOOL,&args)?;
    let root=&last["items"][0];
    assert_eq!(root["id"],a);
    assert_eq!(root["status"],"invalidated");
    assert_eq!(root["blocking_frontier"],true);
    assert_eq!(root["depth"],2);
    assert_eq!(root["blocking_depth"],2);
    let branch=if b<c {&b}else{&c};
    assert_eq!(root["toward_target"],*branch);
    assert_eq!(root["blocking_path_toward_target"],*branch);
    assert!(last["next_offset"].is_null());
    for result in [&first,&last]{
        let wire=result.to_string();
        assert!(!wire.contains("PRIVATE_SYNTHETIC") && !wire.contains(&unrelated) && !wire.contains(project.root().to_str().unwrap()));
    }
    let dispatcher=lease.clone();
    let guard=lease.clone();
    let native=AcpNativeTools::new_guarded(lease.tool_definitions().to_vec(),move|name,args,current|dispatcher.call_tool_guarded(name,args,current))?;
    let fixture=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_dependency_agent.py").canonicalize()?;
    let python=std::env::var_os("LIT_ACP_REFERENCE_PYTHON").map(PathBuf::from).unwrap_or_else(||PathBuf::from("/usr/bin/python3"));
    let mut config=AcpConfig::new(python,vec!["-B".into(),fixture.to_string_lossy().into_owned()]);
    config.trusted_external_process=true;config.timeout=Duration::from_secs(20);
    let mut client=AcpClient::spawn(config)?;client.initialize()?;
    let reviewed=project.snapshot()?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Owned synthetic dependency graph".into()))?.for_project(&reviewed.id,reviewed.generation)?.with_session_authority_guard(move||guard.authorized()))?;
    let session=client.new_session()?;
    let turn=client.prompt(&session,&json!({"args":args,"first":first,"last":last,"foreign":uuid::Uuid::new_v4().to_string()}).to_string())?;
    ensure!(turn.text.contains("OWNED_DEPENDENCY_VERIFIED"),"ACP fixture did not verify graph");
    for offset in [0,2] {
        args["offset"]=json!(offset);
        let call=parse_tool_call(&xml(&args),&[TOOL])?.context("missing XML invocation")?;
        let value=lease.call_tool(&call.name,&call.arguments)?;
        assert_eq!(value,if offset==0 {first.clone()} else {last.clone()});
        assert!(encode_tool_result(&call,&value)?.contains("untrusted_json"));
    }
    let mut malformed=args.clone();malformed["limit"]=json!(33);
    assert!(parse_tool_call(&xml(&malformed),&[TOOL]).is_err());
    assert!(lease.call_tool(TOOL,&malformed).is_err());
    assert!(lease.call_tool("list_study_tasks",&json!({"offset":0,"limit":1})).is_err());
    assert_eq!(store.snapshot()?,snapshot);
    store.add_task(spec("New committed task",vec![],None))?;
    assert!(lease.call_tool(TOOL,&args).is_err());
    lease.revoke()?;
    assert!(!lease.authorized() && lease.call_tool(TOOL,&args).is_err());
    Ok(())
}
