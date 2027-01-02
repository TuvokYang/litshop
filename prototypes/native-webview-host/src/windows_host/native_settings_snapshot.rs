//! The native UI bridge has already scrubbed and verified the real device
//! projection. This second gate extracts only its closed handoff authority;
//! it does not accept a renderer snapshot, a raw profile or a path.
use crate::protocol::{SettingsCapabilities,SettingsProfile,SettingsProjection,MAX_SETTINGS_SNAPSHOT,settings_role};
use serde_json::Value;
use std::collections::{BTreeMap,BTreeSet};
fn fields(v:&Value,names:&[&str])->bool{v.as_object().is_some_and(|m|m.keys().all(|k|names.contains(&k.as_str())))}
pub(super) fn checked_snapshot(bytes:&[u8])->Option<(Value,SettingsProjection)>{
 if bytes.is_empty()||bytes.len()>MAX_SETTINGS_SNAPSHOT-2048{return None}
 let v:Value=serde_json::from_slice(bytes).ok()?;
 if !fields(&v,&["version","viewId","revision","locale","profiles","capabilities","resources","ownerRules","mcpPresets"])||
  v.get("version")?.as_u64()?!=1||!matches!(v.get("locale")?.as_str()?,"zh-CN"|"en-US"){return None}
 let c=v.get("capabilities")?;if !fields(c,&["addProfile","editProfile","deleteProfile","editRoles","editResource","editWorkspacePolicy","reviewPending"])||
  c.as_object()?.len()!=7||c.get("editResource")?.as_bool()?||c.get("editWorkspacePolicy")?.as_bool()?||c.get("reviewPending")?.as_bool()?{return None}
 let capabilities=SettingsCapabilities{add:c.get("addProfile")?.as_bool()?,edit:c.get("editProfile")?.as_bool()?,delete:c.get("deleteProfile")?.as_bool()?,roles:c.get("editRoles")?.as_bool()?};
 let rows=v.get("profiles")?.as_array()?;if rows.len()>64{return None}
 let mut profiles=BTreeMap::new();
 for p in rows{
  if !fields(p,&["id","revision","name","enabled","roles","provider","contextBudget","transport","toolCount","policies","model","thinking","modelConfigured","thinkingConfigured","modelOverview","connection","prompt","network"]){return None}
  let id=p.get("id")?.as_str()?.to_owned();let revision=p.get("revision")?.as_u64()?;
  let name=p.get("name")?.as_str()?.to_owned();let enabled=p.get("enabled")?.as_bool()?;
  let timeout_seconds=match p.get("connection"){Some(c)=>{let value=u32::try_from(c.get("timeoutSeconds")?.as_u64()?).ok()?;if !(1..=3600).contains(&value){return None}Some(value)},None=>None};
  let context_budget=match p.get("contextBudget"){Some(n)=>{let value=u32::try_from(n.as_u64()?).ok()?;if value==0{return None}Some(value)},None=>None};
  let roles=p.get("roles")?.as_array()?;let mut seen=BTreeSet::new();
  for role in roles{let r=role.as_str()?;if !settings_role(r)||!seen.insert(r.to_owned()){return None}}
  if profiles.insert(id,SettingsProfile{revision,name,enabled,timeout_seconds,context_budget,roles:seen}).is_some(){return None}
 }
 if let Some(r)=v.get("resources"){let rows=r.as_array()?;if rows.len()>16||rows.iter().any(|x|!fields(x,&["id","revision","name","level","module","selected","effective","editable"])||x.get("level").and_then(Value::as_str)!=Some("global")||!matches!(x.get("module").and_then(Value::as_str),Some("skills"|"workflows"))||x.get("editable").and_then(Value::as_bool)!=Some(false)){return None}}
 if let Some(r)=v.get("ownerRules"){let rows=r.as_array()?;if rows.len()>1||rows.iter().any(|x|!fields(x,&["level","savedRevision","rules"])||x.get("level").and_then(Value::as_str)!=Some("global")){return None}}
 if let Some(r)=v.get("mcpPresets"){let rows=r.as_array()?;if rows.len()>64||rows.iter().any(|x|!fields(x,&["name","kind","state"])||x.get("kind").and_then(Value::as_str)!=Some("outbound")||x.get("state").and_then(Value::as_str)!=Some("saved")){return None}}
 let projection=SettingsProjection{view_id:v.get("viewId")?.as_str()?.into(),revision:v.get("revision")?.as_u64()?,profiles,capabilities};
 Some((v,projection))
}
#[cfg(test)]mod tests{
 use super::*;use serde_json::json;use crate::protocol::{SettingsGate,SettingsRequest};
 #[test]fn host_decoder_has_no_scope_or_new_permissions(){
  let v=json!({"version":1,"viewId":"view-1","revision":1,"locale":"zh-CN","profiles":[{"id":"profile-1","revision":2,"name":"Model","enabled":true,"roles":["researcher"]}],
   "capabilities":{"addProfile":true,"editProfile":true,"deleteProfile":true,"editRoles":true,"editResource":false,"editWorkspacePolicy":false,"reviewPending":false}});
  let parse=|v:&Value|checked_snapshot(&serde_json::to_vec(v).unwrap());
  let (_,projection)=parse(&v).unwrap();let binding="a".repeat(64);let mut gate=SettingsGate::new(binding.clone()).unwrap();gate.ready();gate.offer(&SettingsRequest::Read{binding});assert!(gate.publish(projection));
  for field in ["scope","pending","workspacePolicy","roleBindings","program","apiKey"]{let mut bad=v.clone();bad[field]=json!({});assert!(parse(&bad).is_none())}
  for field in ["editResource","editWorkspacePolicy","reviewPending"]{let mut bad=v.clone();bad["capabilities"][field]=json!(true);assert!(parse(&bad).is_none())}
  for field in ["program","apiKey","path"]{let mut bad=v.clone();bad["profiles"][0][field]=json!("/private");assert!(parse(&bad).is_none())}
  let mut bad=v.clone();bad["profiles"][0]["roles"]=json!(["researcher","researcher"]);assert!(parse(&bad).is_none());
  let mut bad=v.clone();bad["resources"]=json!([{"level":"task","module":"skills","editable":false}]);assert!(parse(&bad).is_none());
  for budget in [json!(0),json!(4294967296u64),json!("8192"),json!(null)]{let mut bad=v.clone();bad["profiles"][0]["contextBudget"]=budget;assert!(parse(&bad).is_none())}
  let mut good=v.clone();good["profiles"][0]["contextBudget"]=json!(8192);let (_,p)=parse(&good).unwrap();assert_eq!(p.profiles["profile-1"].context_budget,Some(8192));

 }
}
