//! Internal device-owner publication of ONLY explicitly allowlisted saved
//! metadata, local context limit and role eligibility. A trusted native caller supplies the held private registry
//! snapshot and exact device-path/owner verification; no RPC/renderer path,
//! provider launch, secret, arbitrary profile field or generic writer.
use litshop_plugins::{agent_profiles::{AgentProfile,AgentRegistry,AgentRoles,ProfileChoice,ProfileUseLease},agent_runtime_options::ContextBudget};
use std::path::Path;
const MAX_SAFE_PROFILE_REVISION:u64=9_007_199_254_740_991;
/// A returned commit receipt is never a permission or refreshed projection.
/// An error from save itself is ambiguous (e.g. post-persist durability
/// failure); never claim denial/rollback or retry it automatically.
pub enum NativeDefaultsPublication{
 Applied{registry:AgentRegistry,profile_revision:u64},
 Rejected,
 Uncertain,
}
/// The complete SAFE saved-metadata form. No executable, arguments,
/// workspace, environment, provider overrides, prompt, auth or tool policy.
#[derive(Debug,Clone)]
pub struct NativeProfileConfiguration{pub name:Option<String>,pub enabled:bool,pub timeout_seconds:u64,pub context_budget:ContextBudget,pub roles:AgentRoles}
/// Same independent conservative public-display label bounds as the physical
/// protocol; the native ResultGuard additionally checks actual live secrets.
pub fn safe_configuration_name(name:&str)->bool{
 let lower=name.to_ascii_lowercase();
 !name.trim().is_empty()&&name==name.trim()&&name.len()<=256&&
 !name.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'|'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))&&
 !["sk-","sk_","aiza","ghp_","gho_","github_pat_","bearer ","authorization:","password=","password:","secret=","secret:","api_key=","apikey=","api key:","access_token=","refresh_token=","token=","-----begin","eyj","x-amz-signature"].iter().any(|p|lower.contains(p))
}
pub(super) fn publish_defaults(path:&Path,before:&AgentRegistry,id:&str,revision:u64,budget:ContextBudget,roles:AgentRoles,verify:impl Fn()->bool)->NativeDefaultsPublication{
 use NativeDefaultsPublication::*;
 let Some(old)=before.profiles.iter().find(|p|p.id==id&&p.revision==revision)else{return Rejected};
 if old.context_budget==budget&&old.roles==roles{return Rejected}
 let mut profile=old.clone();profile.context_budget=budget;profile.roles=roles;
 publish_exact(path,before,id,revision,profile,verify)
}
pub(super) fn publish_configuration(path:&Path,before:&AgentRegistry,id:&str,revision:u64,config:NativeProfileConfiguration,verify:impl Fn()->bool)->NativeDefaultsPublication{
 publish_configuration_choices(path,before,id,revision,config,None,verify)
}
/// Internal exact probe resolver is the only caller allowed to provide
/// resolved configuration choices; ordinary metadata Apply has None.
pub(super) fn publish_configuration_choices(path:&Path,before:&AgentRegistry,id:&str,revision:u64,config:NativeProfileConfiguration,choices:Option<Vec<ProfileChoice>>,verify:impl Fn()->bool)->NativeDefaultsPublication{
 use NativeDefaultsPublication::*;
 let Some(old)=before.profiles.iter().find(|p|p.id==id&&p.revision==revision)else{return Rejected};
 if !((1..=3600).contains(&config.timeout_seconds))||config.name.as_deref().is_some_and(|name|!safe_configuration_name(name)){return Rejected}
 let mut profile=old.clone();
 if let Some(name)=config.name{profile.name=name;}
 if let Some(choices)=choices{profile.config_choices=choices;}
 profile.enabled=config.enabled;profile.timeout_seconds=config.timeout_seconds;profile.context_budget=config.context_budget;profile.roles=config.roles;
 if &profile==old{return Rejected}
 publish_exact(path,before,id,revision,profile,verify)
}
fn publish_exact(path:&Path,before:&AgentRegistry,id:&str,revision:u64,mut profile:AgentProfile,verify:impl Fn()->bool)->NativeDefaultsPublication{
 use NativeDefaultsPublication::*;
 // Work only on the original registry clone. Its private loaded_digest is
 // retained, so AgentRegistry::save's full-byte CAS cannot silently adopt
 // a changed reader-default binding, altered neighboring profile or even
 // semantically equal externally rewritten bytes. Both named callers above
 // construct the desired profile by cloning the exact existing one.
 let Some(next)=revision.checked_add(1).filter(|v|*v<=MAX_SAFE_PROFILE_REVISION)else{return Rejected};profile.revision=next;
 let mut registry=before.clone();
 // Reuse actual validation and default-reader fallback semantics; no
 // project/session/active prompt or provider configuration changes.
 if registry.update(profile,revision).is_err()||registry.validate().is_err()||!verify(){return Rejected}
 // Existing owner-reviewed role preference policy rejects active/in-use
 // profiles; use the exact same retained exclusive profile lease.
 let Ok(_lease)=ProfileUseLease::exclusive(path,id)else{return Rejected};
 if !verify(){return Rejected}
 match registry.save(path){Ok(())=>Applied{registry,profile_revision:next},Err(_)=>Uncertain}
}
#[cfg(test)]mod tests{
 use super::*;
 use litshop_plugins::agent_profiles::{AgentProfile,AgentRoleKind};
 use std::{fs,cell::Cell};
 fn fixture()->anyhow::Result<(tempfile::TempDir,std::path::PathBuf,AgentRegistry,String,String)>{
  let dir=tempfile::tempdir()?;let path=dir.path().join("agent-profiles.json");
  let mut p=AgentProfile::new("Saved local fixture".into(),dir.path().join("unused-agent"))?;
  p.context_budget=ContextBudget::parse("8k")?;
  p.custom_prompt="PRIVATE TEST PROMPT".into();
  let id=p.id.clone();let other=AgentProfile::new("Other profile".into(),dir.path().join("other-agent"))?;let other_id=other.id.clone();
  let mut registry=AgentRegistry::default();registry.insert(p)?;registry.insert(other)?;registry.set_default(Some(&id))?;
  registry.set_reader_default(AgentRoleKind::Translator,Some(&id))?;registry.set_reader_default(AgentRoleKind::Assistant,Some(&id))?;
  registry.save(&path)?;let before=AgentRegistry::load(&path)?;Ok((dir,path,before,id,other_id))
 }
 #[test]fn actual_apply_only_changes_two_fields_and_revision_and_reader_fallback()->anyhow::Result<()>{
  let (_dir,path,before,id,other_id)=fixture()?;let old=before.profiles.iter().find(|p|p.id==id).unwrap();
  let mut roles=old.roles;roles.set(AgentRoleKind::Translator,false);
  let budget=ContextBudget::parse("12k")?;
  let NativeDefaultsPublication::Applied{registry,profile_revision}=publish_defaults(&path,&before,&id,1,budget,roles,||true)else{panic!("actual registry commit failed")};
  assert_eq!(profile_revision,2);let loaded=AgentRegistry::load(&path)?;
  let mut expected=old.clone();expected.revision=2;expected.context_budget=budget;expected.roles=roles;
  assert_eq!(loaded.profiles.iter().find(|p|p.id==id),Some(&expected));assert_eq!(registry.profiles,loaded.profiles);
  assert_eq!(loaded.profiles.iter().find(|p|p.id==other_id),before.profiles.iter().find(|p|p.id==other_id));
  assert_eq!(loaded.default_id.as_deref(),Some(id.as_str()));
  assert!(loaded.reader_default(AgentRoleKind::Translator).is_none());assert_eq!(loaded.reader_default(AgentRoleKind::Assistant).map(|p|p.id.as_str()),Some(id.as_str()));
  Ok(())
 }
 #[test]fn exact_lease_stale_revision_revocation_noop_leave_registry_bytes()->anyhow::Result<()>{
  let (_dir,path,before,id,_)=fixture()?;let raw=fs::read(&path)?;
  let roles=before.profiles[0].roles;let budget=ContextBudget::parse("12k")?;
  assert!(matches!(publish_defaults(&path,&before,&id,2,budget,roles,||true),NativeDefaultsPublication::Rejected));
  assert!(matches!(publish_defaults(&path,&before,&id,1,before.profiles[0].context_budget,roles,||true),NativeDefaultsPublication::Rejected));
  let lease=ProfileUseLease::shared_at(&path,&id)?;
  assert!(matches!(publish_defaults(&path,&before,&id,1,budget,roles,||true),NativeDefaultsPublication::Rejected));drop(lease);
  let calls=Cell::new(0);assert!(matches!(publish_defaults(&path,&before,&id,1,budget,roles,||{calls.set(calls.get()+1);calls.get()==1}),NativeDefaultsPublication::Rejected));
  assert_eq!(calls.get(),2);assert_eq!(fs::read(&path)?,raw);Ok(())
 }
 #[test]fn full_loaded_digest_conflict_and_uncertain_never_overwrite_or_retry()->anyhow::Result<()>{
  let (_dir,path,before,id,_)=fixture()?;
  // Semantically identical external rewrite; the old exact digest must fail.
  let mut replaced=fs::read(&path)?;replaced.push(b'\n');fs::write(&path,&replaced)?;
  let roles=before.profiles[0].roles;let budget=ContextBudget::parse("12k")?;
  let calls=Cell::new(0);
  assert!(matches!(publish_defaults(&path,&before,&id,1,budget,roles,||{calls.set(calls.get()+1);true}),NativeDefaultsPublication::Uncertain));
  assert_eq!(fs::read(&path)?,replaced);assert_eq!(calls.get(),2);
  assert_eq!(AgentRegistry::load(&path)?.profiles,before.profiles);Ok(())
 }
 #[test]fn actual_saved_metadata_apply_preserves_private_configuration_and_default_rules()->anyhow::Result<()>{
  let (_dir,path,before,id,other_id)=fixture()?;let old=before.profiles.iter().find(|p|p.id==id).unwrap();let mut roles=old.roles;roles.set(AgentRoleKind::Writer,false);
  let config=NativeProfileConfiguration{name:Some("实验模型 \"A\"".into()),enabled:false,timeout_seconds:240,context_budget:ContextBudget::parse("12k")?,roles};
  let mut expected=old.clone();expected.name=config.name.clone().unwrap();expected.enabled=false;expected.timeout_seconds=240;expected.context_budget=config.context_budget;expected.roles=roles;expected.revision=2;
  let NativeDefaultsPublication::Applied{profile_revision:2,..}=publish_configuration(&path,&before,&id,1,config,||true)else{panic!("actual metadata save failed")};
  let loaded=AgentRegistry::load(&path)?;assert_eq!(loaded.profiles.iter().find(|p|p.id==id),Some(&expected));
  assert_eq!(loaded.profiles.iter().find(|p|p.id==other_id),before.profiles.iter().find(|p|p.id==other_id));assert!(loaded.default_id.is_none());
  assert!(loaded.reader_default(AgentRoleKind::Translator).is_none()&&loaded.reader_default(AgentRoleKind::Assistant).is_none());Ok(())
 }
 #[test]fn invalid_name_timeout_and_metadata_noop_leave_original_bytes()->anyhow::Result<()>{
  let (_dir,path,before,id,_)=fixture()?;let original=fs::read(&path)?;let old=&before.profiles[0];
  let default=NativeProfileConfiguration{name:None,enabled:old.enabled,timeout_seconds:old.timeout_seconds,context_budget:old.context_budget,roles:old.roles};
  assert!(matches!(publish_configuration(&path,&before,&id,1,default.clone(),||true),NativeDefaultsPublication::Rejected));
  for bad in [""," Secret","C:/secret","\\private","sk-real-credential","Bearer abc","token=secret","hidden\u{202e}name"]{
   let mut config=default.clone();config.name=Some(bad.into());assert!(matches!(publish_configuration(&path,&before,&id,1,config,||true),NativeDefaultsPublication::Rejected),"{bad}");
  }
  for timeout in [0,3601]{let mut config=default.clone();config.timeout_seconds=timeout;assert!(matches!(publish_configuration(&path,&before,&id,1,config,||true),NativeDefaultsPublication::Rejected));}
  assert_eq!(fs::read(&path)?,original);Ok(())
 }

 #[test]fn exact_selected_options_use_one_actual_registry_cas_preserving_private_fields()->anyhow::Result<()>{
  use litshop_plugins::agent_profiles::ConfigValue;
  let (_dir,path,before,id,other_id)=fixture()?;let old=&before.profiles[0];
  let config=NativeProfileConfiguration{name:None,enabled:old.enabled,timeout_seconds:old.timeout_seconds,context_budget:old.context_budget,roles:old.roles};
  let choices=vec![ProfileChoice{id:"model".into(),value:ConfigValue::Select("gpt-5-mini".into())}];
  let mut expected=old.clone();expected.config_choices=choices.clone();expected.revision+=1;
  assert!(matches!(publish_configuration_choices(&path,&before,&id,1,config.clone(),Some(choices.clone()),||true),NativeDefaultsPublication::Applied{profile_revision:2,..}));
  let loaded=AgentRegistry::load(&path)?;assert_eq!(loaded.profiles.iter().find(|p|p.id==id),Some(&expected));
  assert_eq!(loaded.profiles.iter().find(|p|p.id==other_id),before.profiles.iter().find(|p|p.id==other_id));
  let raw=fs::read(&path)?;
  assert!(!matches!(publish_configuration_choices(&path,&before,&id,1,config,Some(choices),||true),NativeDefaultsPublication::Applied{..}));
  assert_eq!(fs::read(&path)?,raw);Ok(())
 }

}
