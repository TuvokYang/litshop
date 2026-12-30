use litshop_plugins::{agent_profiles::{AgentProfile,PermissionClass,permission_class},approval_policy::*,research_xml};
use std::collections::BTreeSet;
#[test]
fn policy_does_not_expand_legacy_ceiling_or_session_disclosure(){
    let mut profile=AgentProfile::new("Exact".into(),std::env::temp_dir().join("provider")).unwrap();
    profile.research_tools=Some(["complete","phase_report","ask_question","get_item"].into_iter().map(str::to_owned).collect());
    assert_eq!(profile.tool_ceiling(),BTreeSet::from(["get_item".to_owned()]));
    for tool in ["get_item","get_attachment_excerpt","get_verified_excerpt","read_workspace_file","list_study_tasks"]{
        assert!(research_xml::session_read(tool),"{tool}");
    }
    for tool in ["read_reviewed_mcp_resource","read_selected_browser_page","search_public_literature","update_item","future_read","delete_workspace_file"]{
        assert!(!research_xml::session_read(tool),"{tool}");
    }
    assert_eq!(permission_class("delete_workspace_file"),Some(PermissionClass::Delete));
    assert_eq!(permission_class("complete"),None);
    assert!(profile.approval_policies.is_default());
    let b=ApprovalBinding{profile_id:"p".into(),profile_revision:1,session_id:"s".into(),project_id:Some("p".into()),attempt_id:"a".into(),scope_fingerprint:"exact".into()};
    let mut policies=ApprovalPolicies::default();policies.edit=ApprovalMode::ScopedAuto;
    let d=|p,name,current:&ApprovalBinding,live,scope,exact,consent,proof,reviewer|route(p,name,&b,current,live,scope,exact,consent,proof,reviewer);
    assert_eq!(d(policies,"write_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::AllowScoped);
    assert_eq!(d(policies,"delete_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::AskOwner);
    assert_eq!(d(policies,"write_workspace_file",&b,true,false,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::Denied);
    assert_eq!(d(policies,"write_workspace_file",&b,true,true,true,false,ActionProof::RecoverableLocal,false),ApprovalDecision::AskOwner);
    let mut stale=b.clone();stale.attempt_id="later".into();
    assert_eq!(d(policies,"write_workspace_file",&stale,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::Denied);
    policies.edit=ApprovalMode::Reviewer;
    assert_eq!(d(policies,"write_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::AskOwner);
    assert_eq!(d(policies,"write_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,true),ApprovalDecision::AskReviewer);
    policies.external=ApprovalMode::ScopedAuto;
    assert_eq!(d(policies,"search_public_literature",&b,true,true,true,true,ActionProof::None,false),ApprovalDecision::AskOwner);
}
