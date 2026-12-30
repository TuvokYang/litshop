use anyhow::Result;
use litshop_plugins::acp_sessions::{new_conversation_id,SavedConversation};
use serde_json::{json,Value};
use std::fs;

fn receipt(scope:Option<Value>)->Value{
    let mut value=json!({"format":2,"local_id":"old-local-1","binding":{"profile_id":"profile","profile_revision":1,"executable_sha256":"0".repeat(64)},"remote_id":"remote-1","truncated":false,"turns":[]});
    if let Some(scope)=scope{value["project_scope"]=scope;}
    value
}

#[test]
fn project_filing_round_trips_without_mutating_legacy_sources()->Result<()>{
    let tmp=tempfile::tempdir()?;
    let scope=json!({"project_id":"study-a","project_revision":3,"task_id":null,"task_attempt_id":null});
    for (i,owner) in [None,Some(scope.clone())].into_iter().enumerate(){
        let input=tmp.path().join(format!("input-{i}.json"));let output=tmp.path().join(format!("output-{i}.json"));
        let original=serde_json::to_vec(&receipt(owner.clone()))?;fs::write(&input,&original)?;
        let history=SavedConversation::read(&input)?;
        assert_eq!(history.can_resume_in_project("study-a"),owner.is_some());
        assert!(!history.can_resume_in_project("study-b"));
        history.save_new(&output,true)?;
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&output)?)?,receipt(owner));
        assert_eq!(fs::read(&input)?,original);
    }
    Ok(())
}
#[test]
fn task_or_malformed_project_scope_never_becomes_an_ordinary_chat()->Result<()>{
    let tmp=tempfile::tempdir()?;let path=tmp.path().join("history.json");
    let scope=json!({"project_id":"study-a","project_revision":2,"task_id":"task-a","task_attempt_id":new_conversation_id()});
    fs::write(&path,serde_json::to_vec(&receipt(Some(scope)))?)?;
    assert!(!SavedConversation::read(&path)?.can_resume_in_project("study-a"));
    fs::write(&path,serde_json::to_vec(&receipt(Some(json!({"project_id":"study-a","project_revision":null,"task_id":null,"task_attempt_id":null}))))?)?;
    assert!(SavedConversation::read(&path).is_err());
    let ids=(0..1024).map(|_|new_conversation_id()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(),1024);assert!(ids.iter().all(|id|id.len()==36));Ok(())
}
