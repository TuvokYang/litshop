//! Internal device-owner publication of ONLY local context limit and role
//! eligibility. A trusted native caller supplies the held private registry
//! snapshot and exact device-path/owner verification; no RPC/renderer path,
//! provider launch, secret, arbitrary profile field or generic writer.
use litshop_plugins::{agent_profiles::{AgentRegistry,AgentRoles,ProfileUseLease},agent_runtime_options::ContextBudget};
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
pub(super) fn publish_defaults(path:&Path,before:&AgentRegistry,id:&str,revision:u64,budget:ContextBudget,roles:AgentRoles,verify:impl Fn()->bool)->NativeDefaultsPublication{
 use NativeDefaultsPublication::*;
 // Work only on the original registry clone. Its private loaded_digest is
 // retained, so AgentRegistry::save's full-byte CAS cannot silently adopt
 // a changed reader-default binding, altered neighboring profile or even
 // semantically equal externally rewritten bytes.
 let Some(old)=before.profiles.iter().find(|p|p.id==id&&p.revision==revision)else{return Rejected};
 if old.context_budget==budget&&old.roles==roles{return Rejected}
 let Some(next)=revision.checked_add(1).filter(|v|*v<=MAX_SAFE_PROFILE_REVISION)else{return Rejected};
 let mut profile=old.clone();profile.context_budget=budget;profile.roles=roles;profile.revision=next;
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
}
