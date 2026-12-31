use litshop_plugins::agent_profiles::{AgentProfile,AgentRoles,AgentRoleKind::*};
use serde_json::json;
#[test]
fn profile_roles_and_legacy_role_declarations_do_not_expand_authority(){
 let profile=AgentProfile::new("Fixture".into(),std::env::temp_dir().join("provider")).unwrap();
 assert_eq!(AgentRoles::RESEARCH,[Coordinator,Executor,Verifier,Writer,Reviewer]);
 assert_eq!(AgentRoles::ALL,[Coordinator,Executor,Verifier,Writer,Reviewer,Translator,Assistant]);
 assert!(AgentRoles::ALL.iter().all(|r|profile.allows_role(*r)));
 assert!(profile.tool_ceiling().is_empty());
 let mut old=serde_json::to_value(&profile).unwrap();
 old["roles"]=json!({"coordinator":true,"executor":false,"reviewer":true});
 let p:AgentProfile=serde_json::from_value(old.clone()).unwrap();
 assert!(p.allows_role(Coordinator)&&p.allows_role(Reviewer));
 assert!(!p.allows_role(Executor)&&!p.allows_role(Verifier)&&!p.allows_role(Writer));
 assert!(p.allows_role(Translator)&&p.allows_role(Assistant));
 assert!(p.tool_ceiling().is_empty());
 old.as_object_mut().unwrap().remove("roles");
 let p:AgentProfile=serde_json::from_value(old).unwrap();
 assert_eq!(p.roles,AgentRoles::legacy());
 assert!(!p.allows_role(Verifier)&&!p.allows_role(Writer));
 let mut p=p;let id=p.id.clone();let revision=p.revision;
 p.roles.set(Translator,false);assert!(!p.allows_role(Translator)&&p.allows_role(Assistant));
 let encoded=serde_json::to_value(&p).unwrap();let restored:AgentProfile=serde_json::from_value(encoded).unwrap();
 assert_eq!(restored.revision,revision);assert!(!restored.allows_role(Translator)&&restored.allows_role(Assistant));
 p.roles.set(Translator,true);p.roles.set(Assistant,false);
 assert!(p.allows_role(Translator)&&!p.allows_role(Assistant));
 p.roles.set(Writer,true);p.roles.set(Reviewer,false);
 assert_eq!(p.id,id);
 assert!(p.allows_role(Writer)&&!p.allows_role(Reviewer)&&!p.allows_role(Verifier));
 let encoded=serde_json::to_value(&p).unwrap();assert_eq!(encoded["roles"]["writer"],true);
 assert!(p.tool_ceiling().is_empty());
}
