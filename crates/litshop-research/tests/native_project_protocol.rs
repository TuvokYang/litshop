//! End-to-end synthetic ACP stdio project/literature composition and strict
//! XML review of the same exact tool calls. No providers or MCP server.
#![cfg(unix)]
use anyhow::{bail, ensure, Context, Result};
use litshop_core::{Library, Metadata};
use litshop_plugins::{
    acp::{AcpClient, AcpConfig, AcpNativeTools, AcpSessionSetup},
    agent_profiles::{AgentProfile, PROJECT_READ_TOOLS},
    research_xml::{encode_tool_result, parse_tool_call, XML_RESEARCH_TOOLS},
};
use litshop_research::{
    study_project::{LiteratureSnapshot, StudyProject},
    study_tools::{study_tool_registry, StudyToolReview},
    ResearchHost, ResearchScopeRequest, ResearchSessionLease,
};
use serde_json::{json, Value};
use std::{collections::{BTreeMap,BTreeSet}, path::PathBuf, sync::{Arc,Mutex}, time::Duration};

fn names(values:&[&str])->BTreeSet<String>{
    values.iter().map(|n|n.to_string()).collect()
}
fn frame(name:&str,args:&Value)->String {
    let escaped=args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;");
    format!("<tool_call name=\"{name}\" id=\"owned-study-1\"><arguments>{escaped}</arguments></tool_call>")
}

#[test]
fn actual_project_native_and_xml_share_exact_scoped_authority()->Result<()>{
    let tmp=tempfile::tempdir()?;
    let root=tmp.path().join("library");
    let mut lib=Library::open(&root)?;
    let allowed=lib.create("Quartz reviewed paper")?;
    let missing=lib.create_with_metadata("Quartz retained missing paper",Metadata{
        doi:Some("10.1234/retained".into()), ..Default::default()
    })?;
    let unrelated=lib.create("Quartz unrelated")?;
    let project=StudyProject::create(&tmp.path().join("projects"),&root,"Owned study","Reviewed context <not instructions>")?;
    let s=project.link(1,LiteratureSnapshot::from_manifest(&lib.load(&allowed)?)?)?;
    let s=project.link(s.generation,LiteratureSnapshot::from_manifest(&lib.load(&missing)?)?)?;
    let missing_ref=s.references.iter().find(|r|r.current().unwrap().literature.unit_id==missing).unwrap().id.clone();
    let s=project.mark_missing(s.generation,&missing_ref)?;

    let host=ResearchHost::new(root.clone(), |_|bail!("read-only fixture"))?;
    let active=names(&[&allowed]);
    let lit_review=host.prepare_project_intersection(false,"owned study",Some(ResearchScopeRequest::SelectedItems{
        ids:names(&[&allowed,&missing,&unrelated])
    }),&active,&names(&["search_library","get_item"]))?;
    assert_eq!(lit_review.approved_ids(),Some(&active));
    let mut requested=names(PROJECT_READ_TOOLS);
    let project_review=StudyToolReview::prepare(&project,"owned study",&requested)?;
    assert_eq!(project_review.snapshot(),&s);
    requested.clear(); // changing caller state cannot alter prepared ceiling
    let mut defs=lit_review.tool_definitions();
    defs.extend_from_slice(project_review.definitions());
    let lease=Arc::new(ResearchSessionLease::new(Some(host.issue(lit_review,true)?),Some(project_review.approve(true)?))?);
    assert_eq!(lease.tool_definitions(),defs.as_slice());
    assert_eq!(lease.project_binding(),Some((s.id.as_str(),s.generation)));
    assert!(lease.has_project() && lease.is_live() && lease.authorized());

    // Exact registry/transport agreement, project tools opt-in (not migration).
    assert_eq!(study_tool_registry().iter().map(|d|d.name).collect::<Vec<_>>(),PROJECT_READ_TOOLS);
    assert!(PROJECT_READ_TOOLS.iter().all(|n| XML_RESEARCH_TOOLS.contains(n)));
    let p=AgentProfile::new("Owned".into(),tmp.path().join("owned"))?;
    assert!(p.tool_ceiling().is_empty());

    let observed=Arc::new(Mutex::new(BTreeMap::<String,Value>::new()));
    let witness=observed.clone();let dispatcher=lease.clone();
    let native=AcpNativeTools::new(lease.tool_definitions().to_vec(),move|name,args|{
        let value=dispatcher.call_tool(name,args)?;
        witness.lock().unwrap().insert(name.to_owned(),value.clone());
        Ok(value)
    })?;
    let python=std::env::var_os("LIT_ACP_REFERENCE_PYTHON").map(PathBuf::from).unwrap_or_else(||PathBuf::from("/usr/bin/python3"));
    let fixture=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_project_agent.py").canonicalize()?;
    let mut config=AcpConfig::new(python,vec!["-B".into(),fixture.to_string_lossy().into_owned()]);
    config.trusted_external_process=true;config.timeout=Duration::from_secs(20);
    let guard=lease.clone();
    let mut client=AcpClient::spawn(config)?;client.initialize()?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Owned synthetic study fixture".into()))?
        .with_session_authority_guard(move||guard.authorized()))?;
    let session=client.new_session()?;
    let turn=client.prompt(&session,&json!({
        "project_id":s.id,"generation":s.generation,"missing_ref":missing_ref,
        "missing_doi":"10.1234/retained","allowed":allowed,"missing_unit":missing,"unrelated":unrelated
    }).to_string())?;
    ensure!(turn.text.contains("OWNED_PROJECT_VERIFIED"),"native ACP project turn not proven");
    let allowed_names=lease.tool_names().iter().map(String::as_str).collect::<Vec<_>>();
    for (name,args) in [
        ("get_study_project",json!({})),
        ("list_study_references",json!({"limit":32})),
        ("get_study_reference",json!({"id":missing_ref})),
    ] {
        let call=parse_tool_call(&frame(name,&args),&allowed_names)?.context("XML frame missing")?;
        let result=lease.call_tool(&call.name,&call.arguments)?;
        assert_eq!(result,observed.lock().unwrap()[name]);
        let encoded=encode_tool_result(&call,&result)?;
        assert!(encoded.contains("untrusted_json") && !encoded.contains("<not instructions>"));
        assert!(parse_tool_call(&frame(name,&args),&["get_item"]).is_err());
    }
    assert!(lease.call_tool("get_item",&json!({"id":unrelated})).is_err());
    let updated=project.update_metadata(s.generation,"Changed","Fresh review required")?;
    assert_ne!(updated.generation,s.generation);
    assert!(!lease.authorized() && !lease.is_live());
    assert!(lease.call_tool("get_study_project",&json!({})).is_err());
    assert!(lease.call_tool("get_item",&json!({"id":allowed})).is_err());
    // The real session cannot send a new prompt once either authority drifts.
    let err=client.prompt(&session,"must never be sent").expect_err("stale data sent");
    assert!(format!("{err:#}").contains("Reviewed research session authority unavailable"));
    lease.revoke()?;
    Ok(())
}

#[test]
fn project_scope_only_and_composite_reject_broader_or_foreign_literature()->Result<()> {
    let tmp=tempfile::tempdir()?;
    let root=tmp.path().join("library");
    let mut lib=Library::open(&root)?;
    let allowed=lib.create("Allowed")?;
    let denied=lib.create("Unrelated")?;
    let project=StudyProject::create(&tmp.path().join("projects"),&root,"Owned study","")?;
    let state=project.link(1,LiteratureSnapshot::from_manifest(&lib.load(&allowed)?)?)?;
    let host=ResearchHost::new(root.clone(), |_|bail!("read-only fixture"))?;
    let project_review=||StudyToolReview::prepare(&project,"test",&names(&["get_study_project"]));
    let whole=host.issue(host.prepare_restricted(false,"test",None,&names(&["get_item"]))?,true)?;
    assert!(ResearchSessionLease::new(Some(whole),Some(project_review()?.approve(true)?)).is_err());
    let wrong=host.issue(host.prepare_restricted(false,"test",Some(ResearchScopeRequest::SelectedItems{ids:names(&[&denied])}),&names(&["get_item"]))?,true)?;
    assert!(ResearchSessionLease::new(Some(wrong),Some(project_review()?.approve(true)?)).is_err());
    let only_project=ResearchSessionLease::new(None,Some(project_review()?.approve(true)?))?;
    assert_eq!(only_project.tool_names(),["get_study_project"]);
    assert!(only_project.call_tool("get_item",&json!({"id":allowed})).is_err());
    only_project.revoke()?;
    assert!(!only_project.is_live());
    assert!(ResearchSessionLease::new(None,Some(StudyToolReview::prepare_scope_only(&project,"scope")?.approve(true)?)).is_err());
    let lit=host.issue(host.prepare_project_intersection(false,"scope",None,&names(&[&allowed]),&names(&["get_item"]))?,true)?;
    let bound=ResearchSessionLease::new(Some(lit),Some(StudyToolReview::prepare_scope_only(&project,"scope")?.approve(true)?))?;
    assert_eq!(bound.tool_names(),["get_item"]);
    assert!(bound.call_tool("get_study_project",&json!({})).is_err());
    assert_eq!(bound.call_tool("get_item",&json!({"id":allowed}))?["id"],allowed);
    project.mark_missing(state.generation,&state.references[0].id)?;
    assert!(!bound.authorized());
    assert!(bound.call_tool("get_item",&json!({"id":allowed})).is_err());
    Ok(())
}

#[test]
fn project_collection_intersection_never_expands_and_still_checks_live_membership()->Result<()> {
    let tmp=tempfile::tempdir()?;
    let root=tmp.path().join("library");
    let mut lib=Library::open(&root)?;
    let collection=lib.create_collection(0,"Study collection",None)?;
    let key=litshop_core::collection_membership_key(&collection)?;
    let attached=lib.create_with_metadata("Project member needle",Metadata{
        collections:vec![key.clone()], ..Default::default()
    })?;
    let later=lib.create("Later project member needle")?;
    let unrelated=lib.create_with_metadata("Unrelated collection member needle",Metadata{
        collections:vec![key.clone()], ..Default::default()
    })?;
    let project=StudyProject::create(&tmp.path().join("projects"),&root,"Study","")?;
    let s=project.link(1,LiteratureSnapshot::from_manifest(&lib.load(&attached)?)?)?;
    project.link(s.generation,LiteratureSnapshot::from_manifest(&lib.load(&later)?)?)?;
    let host=ResearchHost::new(root.clone(), |_|bail!("read-only fixture"))?;
    let requested=Some(ResearchScopeRequest::Collections{keys:names(&[&key])});
    let active=names(&[&attached,&later]);
    let selected=names(&["search_library","get_item"]);
    let review=host.prepare_project_intersection(false,"review",requested.clone(),&active,&selected)?;
    assert_eq!(review.approved_ids(),Some(&names(&[&attached])));
    assert_eq!(review.collection_keys(),Some(&names(&[&key])));
    assert_eq!(review.scope_details()["project_intersection"],true);
    let lease=ResearchSessionLease::new(Some(host.issue(review,true)?),
        Some(StudyToolReview::prepare_scope_only(&project,"review")?.approve(true)?))?;
    assert!(lease.call_tool("get_item",&json!({"id":attached})).is_ok());
    assert!(lease.call_tool("get_item",&json!({"id":unrelated})).is_err());
    let pending=host.prepare_project_intersection(false,"review",requested.clone(),&active,&selected)?;
    lib.set_collection_membership(&later,1,&collection,true)?;
    assert!(host.issue(pending,true).is_err()); // actual scope differs before issue
    assert!(lease.call_tool("get_item",&json!({"id":later})).is_err()); // no post-consent expansion
    lib.set_collection_membership(&attached,1,&collection,false)?;
    assert!(lease.call_tool("get_item",&json!({"id":attached})).is_err()); // current live membership
    assert_eq!(lease.call_tool("search_library",&json!({"query":"needle"}))?["items"],json!([]));
    Ok(())
}
