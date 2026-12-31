use litshop_plugins::agent_profiles::{AgentProfile,AgentRoles,AgentRoleKind::*};
use serde_json::json;
#[test]
fn profile_roles_and_legacy_role_declarations_do_not_expand_authority(){
 let profile=AgentProfile::new("Fixture".into(),std::env::temp_dir().join("provider")).unwrap();
 assert_eq!(AgentRoles::RESEARCH,[Coordinator,Executor,Verifier,Writer,Reviewer,Researcher]);
 assert_eq!(AgentRoles::ALL,[Coordinator,Executor,Verifier,Writer,Reviewer,Translator,Assistant,Researcher]);
 assert!(AgentRoles::ALL.iter().all(|r|profile.allows_role(*r)));
 assert!(profile.tool_ceiling().is_empty());
 let mut old=serde_json::to_value(&profile).unwrap();
 old["roles"]=json!({"coordinator":true,"executor":false,"reviewer":true});
 let p:AgentProfile=serde_json::from_value(old.clone()).unwrap();
 assert!(p.allows_role(Coordinator)&&p.allows_role(Reviewer));
 assert!(!p.allows_role(Executor)&&!p.allows_role(Verifier)&&!p.allows_role(Writer));
 assert!(p.allows_role(Translator)&&p.allows_role(Assistant)&&p.allows_role(Researcher));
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
 p.roles.set(Researcher,false);let encoded=serde_json::to_value(&p).unwrap();let restored:AgentProfile=serde_json::from_value(encoded).unwrap();assert!(!restored.allows_role(Researcher)&&restored.allows_role(Writer));
 assert!(p.tool_ceiling().is_empty());
}

#[test]
fn owner_reader_role_switches_persist_independently_without_changing_model_or_research_roles()->anyhow::Result<()>{
 use litshop_plugins::{agent_profiles::{AgentRegistry,ProfileChoice,ConfigValue},agent_settings_projection::{PreparedRoleChange,profile_rows}};
 let temp=tempfile::tempdir()?;let path=temp.path().join("profiles.json");
 let mut profile=AgentProfile::new("Reader fixture".into(),std::env::current_exe()?)?;
 profile.config_choices=vec![ProfileChoice{id:"model".into(),value:ConfigValue::Select("gpt-5.2-codex".into())}];
 profile.roles.set(Writer,false);
 let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;registry.save(&path)?;
 let original=std::fs::read(&path)?;
 let declined=PreparedRoleChange::prepare(&path,&profile.id,1,Translator,false)?.confirm(false)?;
 assert!(declined.is_none());assert_eq!(std::fs::read(&path)?,original);
 let saved=PreparedRoleChange::prepare(&path,&profile.id,1,Translator,false)?.confirm(true)?.unwrap();
 let p=&saved.profiles[0];assert_eq!(p.revision,2);
 assert!(!p.roles.translator&&p.roles.assistant);
 assert!(AgentRoles::RESEARCH.iter().all(|r|p.roles.allows(*r)==profile.roles.allows(*r)));
 assert_eq!(p.config_choices,profile.config_choices);assert_eq!(p.research_tools,profile.research_tools);
 assert!(profile_rows(&saved)?[0].roles.contains(&Assistant));
 assert!(!profile_rows(&saved)?[0].roles.contains(&Translator));
 // Re-enable translation and disable assistant independently; stale
 // owner review cannot replay against the newer role revision.
 let stale=PreparedRoleChange::prepare(&path,&profile.id,2,Assistant,false)?;
 let saved=PreparedRoleChange::prepare(&path,&profile.id,2,Translator,true)?.confirm(true)?.unwrap();
 assert!(saved.profiles[0].roles.translator&&saved.profiles[0].roles.assistant);
 assert!(stale.confirm(true).is_err());
 let saved=PreparedRoleChange::prepare(&path,&profile.id,3,Assistant,false)?.confirm(true)?.unwrap();
 let p=&saved.profiles[0];assert_eq!(p.revision,4);
 assert!(p.roles.translator&&!p.roles.assistant);
 assert!(AgentRoles::RESEARCH.iter().all(|r|p.roles.allows(*r)==profile.roles.allows(*r)));
 assert_eq!(p.config_choices,profile.config_choices);assert_eq!(p.research_tools,profile.research_tools);
 assert_eq!(AgentRegistry::load(&path)?.profiles,saved.profiles);
 Ok(())
}
