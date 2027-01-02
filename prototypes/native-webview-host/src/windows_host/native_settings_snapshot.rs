//! The native UI bridge has already scrubbed and verified the real device
//! projection. This second gate extracts only its closed handoff authority;
//! it does not accept a renderer snapshot, a raw profile or a path.
use crate::protocol::{SettingsCapabilities,SettingsProfile,SettingsProjection,MAX_SETTINGS_SNAPSHOT,settings_role,settings_builtin_id,settings_owner_rule_revision,settings_owner_rule_rows};
use serde_json::Value;
use std::collections::{BTreeMap,BTreeSet};
fn fields(v:&Value,names:&[&str])->bool{v.as_object().is_some_and(|m|m.keys().all(|k|names.contains(&k.as_str())))}
fn public_model_label(value:&str)->bool{
    if value.len()>64||!value.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'.')){return false}
    let mut tokens=value.split('-');
    let Some(family)=tokens.next() else{return false};
    if !matches!(family,"gpt"|"claude"|"gemini"|"deepseek"|"grok"|"qwen"|"mistral"|"llama"|"o1"|"o3"|"o4"){return false}
    let mut suffix=false;
    for token in tokens{
        suffix=true;
        let version=token.strip_prefix('v').or_else(||token.strip_prefix('r')).unwrap_or(token);
        let number=!version.is_empty()&&version.len()<=10&&version.split('.').all(|p|!p.is_empty()&&p.len()<=4&&p.bytes().all(|b|b.is_ascii_digit()));
        let dated=token.len()==8&&token.bytes().all(|b|b.is_ascii_digit())&&
            token[..4].parse::<u16>().is_ok_and(|y|(2020..=2099).contains(&y))&&
            token[4..6].parse::<u8>().is_ok_and(|m|(1..=12).contains(&m))&&
            token[6..].parse::<u8>().is_ok_and(|d|(1..=31).contains(&d));
        if !number&&!dated&&!matches!(token,"mini"|"nano"|"codex"|"pro"|"astra"|"preview"|"turbo"|"chat"|"latest"|"max"|"medium"|"low"|"high"|"sonnet"|"haiku"|"opus"|"flash"|"lite"|"thinking"|"reasoner"|"large"|"small"|"instruct"|"sol"|"carbon"|"neon"|"helium"|"fable"|"transcribe"|"realtime"|"tts"){return false}
    }
    suffix||matches!(family,"o1"|"o3"|"o4")
}
fn public_thinking_label(value:&str)->bool{
    matches!(value,"none"|"off"|"minimal"|"low"|"medium"|"high"|"xhigh"|"max"|"auto"|"default"|"extra-high")
}
fn safe_probe_label(kind:&str,value:&str)->bool{
 match kind{"model"=>public_model_label(value),"thinking"=>public_thinking_label(value),_=>false}
}
pub(super) fn checked_snapshot(bytes:&[u8])->Option<(Value,SettingsProjection)>{
 if bytes.is_empty()||bytes.len()>MAX_SETTINGS_SNAPSHOT-2048{return None}
 let v:Value=serde_json::from_slice(bytes).ok()?;
 if !fields(&v,&["version","viewId","revision","locale","profiles","capabilities","resources","ownerRules","mcpPresets","addAgentChoices","nativeMcpManager","nativeMcpPanel","nativeGlobalBuiltin","nativeGlobalRules"])||
  v.get("version")?.as_u64()?!=1||!matches!(v.get("locale")?.as_str()?,"zh-CN"|"en-US"){return None}
 let c=v.get("capabilities")?;if !fields(c,&["addProfile","editProfile","deleteProfile","editRoles","editResource","editWorkspacePolicy","reviewPending"])||
  c.as_object()?.len()!=7||c.get("editResource")?.as_bool()?||c.get("editWorkspacePolicy")?.as_bool()?||c.get("reviewPending")?.as_bool()?{return None}
 let mcp_manager=match v.get("nativeMcpManager"){None=>false,Some(Value::Bool(true))=>true,_=>return None};
 let mcp_rows=if let Some(panel)=v.get("nativeMcpPanel"){
  if !mcp_manager||!fields(panel,&["presets","rows"])||panel.as_object()?.len()!=2{return None}
  let mode=panel.get("presets")?.as_str()?;if !matches!(mode,"available"|"unavailable"){return None}
  let rows=panel.get("rows")?.as_array()?;if rows.len()>128{return None}
  let mut result=BTreeMap::new();let mut saved=0;let mut connected=0;
  for row in rows{
   if !fields(row,&["alias","name","kind","status"])||row.as_object()?.len()!=4{return None}
   let alias=row.get("alias")?.as_str()?;if !crate::protocol::canonical_uuid(alias,true){return None}
   let name=row.get("name")?.as_str()?;
   if name.is_empty()||name.len()>128||name.trim()!=name||name.contains(['/','\\'])||name.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')){return None}
   let kind=row.get("kind")?.as_str()?;let status=row.get("status")?.as_str()?;
   match kind{"preset" if mode=="available"&&status=="saved"=>saved+=1,"connection" if matches!(status,"ready"|"busy"|"revoked")=>connected+=1,_=>return None}
   if saved>64||connected>64||result.insert(alias.into(),(kind.into(),status.into())).is_some(){return None}
  }
  Some(result)
 }else{None};
 let global_builtin=match v.get("nativeGlobalBuiltin"){None=>false,Some(Value::Bool(true))=>true,_=>return None};
 let capabilities=SettingsCapabilities{add:c.get("addProfile")?.as_bool()?,edit:c.get("editProfile")?.as_bool()?,delete:c.get("deleteProfile")?.as_bool()?,roles:c.get("editRoles")?.as_bool()?,mcp_manager,global_builtin};
 let rows=v.get("profiles")?.as_array()?;if rows.len()>64{return None}
 let mut profiles=BTreeMap::new();
 for p in rows{
  if !fields(p,&["id","revision","name","enabled","roles","provider","contextBudget","transport","toolCount","policies","model","thinking","modelConfigured","thinkingConfigured","modelOverview","connection","prompt","network","probeChoices","probeStatus"]){return None}
  let id=p.get("id")?.as_str()?.to_owned();let revision=p.get("revision")?.as_u64()?;
  let name=p.get("name")?.as_str()?.to_owned();let enabled=p.get("enabled")?.as_bool()?;
  let timeout_seconds=match p.get("connection"){Some(c)=>{let value=u32::try_from(c.get("timeoutSeconds")?.as_u64()?).ok()?;if !(1..=3600).contains(&value){return None}Some(value)},None=>None};
  let context_budget=match p.get("contextBudget"){Some(n)=>{let value=u32::try_from(n.as_u64()?).ok()?;if value==0{return None}Some(value)},None=>None};
  let roles=p.get("roles")?.as_array()?;let mut seen=BTreeSet::new();
  for role in roles{let r=role.as_str()?;if !settings_role(r)||!seen.insert(r.to_owned()){return None}}
  if let Some(status)=p.get("probeStatus"){if !capabilities.edit||!matches!(status.as_str(),Some("ready"|"failed"|"closed")){return None}}
  let mut probe_choices=BTreeMap::new();
  if let Some(probe)=p.get("probeChoices"){
   if p.get("probeStatus").and_then(Value::as_str)!=Some("ready")||!capabilities.edit||!fields(probe,&["model","thinking"])||probe.as_object()?.is_empty(){return None}
   for (kind,choice) in probe.as_object()?{
    if !fields(choice,&["values","selected","current"])||choice.as_object()?.len()!=3{return None}
    let values=choice.get("values")?.as_array()?;if values.is_empty()||values.len()>64{return None}
    let mut labels=BTreeSet::new();for label in values{let label=label.as_str()?;
     if !safe_probe_label(kind,label)||!labels.insert(label){return None}
    }
    if !labels.contains(choice.get("current")?.as_str()?){return None}
    let selected=u8::try_from(choice.get("selected")?.as_u64()?).ok()?;let max=values.len() as u8+1;
    if !(1..=max).contains(&selected){return None}
    probe_choices.insert(kind.clone(),(selected,max));
   }
  }
  if profiles.insert(id,SettingsProfile{revision,name,enabled,timeout_seconds,context_budget,roles:seen,probe_choices}).is_some(){return None}
 }
 let mut global_builtins=BTreeMap::new();
 if let Some(r)=v.get("resources"){
  let rows=r.as_array()?;if rows.len()>16{return None}
  for row in rows{
   if !fields(row,&["id","revision","name","level","module","selected","effective","editable"])||row.get("level").and_then(Value::as_str)!=Some("global")||!matches!(row.get("module").and_then(Value::as_str),Some("skills"|"workflows"))||row.get("editable").and_then(Value::as_bool)!=Some(false){return None}
   if global_builtin{
    if row.as_object()?.len()!=8{return None}
    let id=row.get("id")?.as_str()?;let module=row.get("module")?.as_str()?;let revision=row.get("revision")?.as_u64()?;let selected=row.get("selected")?.as_bool()?;
    if !settings_builtin_id(id)||!id.starts_with(&format!("builtin.{module}."))||revision!=v.get("revision")?.as_u64()?||row.get("effective")?.as_bool()?!=selected||
       row.get("name")?.as_str()?.trim().is_empty()||global_builtins.insert(id.to_owned(),(revision,selected)).is_some(){return None}
   }
  }
 }
 if global_builtin&&global_builtins.is_empty(){return None}
 let rules_layer=if let Some(r)=v.get("ownerRules"){
  let rows=r.as_array()?;if rows.len()>1{return None}
  if let Some(x)=rows.first(){
   if !fields(x,&["level","savedRevision","rules"])||x.as_object()?.len()!=3||x.get("level")?.as_str()? !="global"{return None}
   let revision=settings_owner_rule_revision(x.get("savedRevision")?.as_str()?)?;
   let rules=x.get("rules")?.as_array()?.iter().map(|s|s.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>()?;
   if !settings_owner_rule_rows(&rules)||(revision==0&&!rules.is_empty()){return None}
   Some((revision,rules))
  }else{None}
 }else{None};
 let global_rules=match v.get("nativeGlobalRules"){None=>None,Some(Value::Bool(true))=>Some(rules_layer?),_=>return None};
 if let Some(r)=v.get("mcpPresets"){let rows=r.as_array()?;if rows.len()>64||rows.iter().any(|x|!fields(x,&["name","kind","state"])||x.get("kind").and_then(Value::as_str)!=Some("outbound")||x.get("state").and_then(Value::as_str)!=Some("saved")){return None}}
 let mut add_presets=BTreeSet::new();
 if let Some(value)=v.get("addAgentChoices"){
  let rows=value.as_array()?;if !capabilities.add||rows.len()!=5{return None}
  for row in rows{
   if !fields(row,&["preset","status"])||row.as_object()?.len()!=2{return None}
   let preset=row.get("preset")?.as_str()?;let status=row.get("status")?.as_str()?;
   let valid_status=if preset=="custom"{status=="manual"}else{matches!(status,"found"|"missing"|"scanning"|"unsupported"|"unavailable")};
   if !matches!(preset,"codex"|"antigravity"|"gemini"|"opencode"|"custom")||!valid_status{return None}
   if !add_presets.insert(preset.to_owned()){return None}
  }
 }
 let projection=SettingsProjection{view_id:v.get("viewId")?.as_str()?.into(),revision:v.get("revision")?.as_u64()?,profiles,capabilities,add_presets,global_builtins,global_rules,mcp_rows};
 Some((v,projection))
}
#[cfg(test)]mod tests{
 use super::*;use serde_json::json;use crate::protocol::{SettingsGate,SettingsRequest};
 #[test]fn add_choices_are_closed_private_preset_status_rows(){
  let v=json!({"version":1,"viewId":"view-1","revision":1,"locale":"zh-CN","profiles":[],
   "capabilities":{"addProfile":true,"editProfile":true,"deleteProfile":true,"editRoles":true,"editResource":false,"editWorkspacePolicy":false,"reviewPending":false},
   "addAgentChoices":[{"preset":"codex","status":"found"},{"preset":"antigravity","status":"missing"},{"preset":"gemini","status":"scanning"},{"preset":"opencode","status":"unsupported"},{"preset":"custom","status":"manual"}]});
  let parse=|v:&Value|checked_snapshot(&serde_json::to_vec(v).unwrap());
  assert_eq!(parse(&v).unwrap().1.add_presets.len(),5);
  for (field,invalid) in [("program",json!("/private")),("preset",json!("custom")),("status",json!("ready")),("install",json!(true))]{
   let mut bad=v.clone();bad["addAgentChoices"][0][field]=invalid;assert!(parse(&bad).is_none());
  }
  let mut bad=v.clone();bad["capabilities"]["addProfile"]=json!(false);assert!(parse(&bad).is_none());
 }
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
 #[test]fn probe_display_is_exact_ready_public_labels_without_private_option_ids(){
  let base=json!({"version":1,"viewId":"view-1","revision":1,"locale":"zh-CN","profiles":[{"id":"profile-1","revision":2,"name":"Model","enabled":true,"roles":["researcher"],
   "probeStatus":"ready","probeChoices":{"model":{"values":["gpt-5","gpt-5-mini"],"selected":2,"current":"gpt-5"}}}],
   "capabilities":{"addProfile":true,"editProfile":true,"deleteProfile":true,"editRoles":true,"editResource":false,"editWorkspacePolicy":false,"reviewPending":false}});
  let parse=|v:&Value|checked_snapshot(&serde_json::to_vec(v).unwrap());
  assert_eq!(parse(&base).unwrap().1.profiles["profile-1"].probe_choices["model"],(2,3));
  for bad in [json!({"values":["gpt-5"],"selected":1,"current":"gpt-5","providerId":"private"}),json!({"values":["sk-secret"],"selected":1,"current":"sk-secret"}),
   json!({"values":["gpt-5","gpt-5"],"selected":1,"current":"gpt-5"}),json!({"values":["gpt-5"],"selected":3,"current":"gpt-5"}),json!({"values":["gpt-5"],"selected":1,"current":"gpt-6"})]{
   let mut v=base.clone();v["profiles"][0]["probeChoices"]["model"]=bad;assert!(parse(&v).is_none());
  }
  let mut stale=base.clone();stale["profiles"][0]["probeStatus"]=json!("failed");assert!(parse(&stale).is_none());
  let mut readonly=base.clone();readonly["capabilities"]["editProfile"]=json!(false);assert!(parse(&readonly).is_none());
 }

 #[test]fn physical_global_builtin_marker_requires_actual_bounded_global_read_rows(){
  let value=json!({"version":1,"viewId":"view-1","revision":3,"locale":"zh-CN","profiles":[],
   "capabilities":{"addProfile":true,"editProfile":true,"deleteProfile":true,"editRoles":true,"editResource":false,"editWorkspacePolicy":false,"reviewPending":false},
   "nativeGlobalBuiltin":true,"resources":[{"id":"builtin.skills.author-skill","revision":3,"name":"Author skill","level":"global","module":"skills","selected":true,"effective":true,"editable":false}]});
  let parse=|v:&Value|checked_snapshot(&serde_json::to_vec(v).unwrap());
  assert_eq!(parse(&value).unwrap().1.global_builtins["builtin.skills.author-skill"],(3,true));
  for (key,bad) in [("id",json!("workspace.skills.author-skill")),("id",json!("builtin.workflows.author-skill")),("revision",json!(4)),("level",json!("task")),("effective",json!(false)),("editable",json!(true)),("digest",json!("private"))]{
   let mut v=value.clone();v["resources"][0][key]=bad;assert!(parse(&v).is_none());
  }
  let mut invalid=value.clone();invalid["nativeGlobalBuiltin"]=json!(false);assert!(parse(&invalid).is_none());
  let mut absent=value.clone();absent.as_object_mut().unwrap().remove("nativeGlobalBuiltin");
  assert!(parse(&absent).unwrap().1.global_builtins.is_empty());
 }


 #[test]fn owner_rules_write_marker_requires_one_real_global_revision(){
  let v=json!({"version":1,"viewId":"view-1","revision":1,"locale":"zh-CN","profiles":[],
  "capabilities":{"addProfile":false,"editProfile":false,"deleteProfile":false,"editRoles":false,"editResource":false,"editWorkspacePolicy":false,"reviewPending":false},
  "nativeGlobalRules":true,"ownerRules":[{"level":"global","savedRevision":"0","rules":[]}]});
  let parse=|v:&Value|checked_snapshot(&serde_json::to_vec(v).unwrap());
  assert_eq!(parse(&v).unwrap().1.global_rules,Some((0,vec![])));
  let mut bad=v.clone();bad["ownerRules"][0]["level"]=json!("task");assert!(parse(&bad).is_none());
  let mut bad=v.clone();bad["ownerRules"][0]["rules"]=json!(["Invented revision zero"]);assert!(parse(&bad).is_none());
  let mut bad=v.clone();bad["ownerRules"][0]["savedRevision"]=json!(0);assert!(parse(&bad).is_none());
  let mut bad=v.clone();bad.as_object_mut().unwrap().remove("ownerRules");assert!(parse(&bad).is_none());
  let mut read=v.clone();read.as_object_mut().unwrap().remove("nativeGlobalRules");assert!(parse(&read).unwrap().1.global_rules.is_none());
 }
}
