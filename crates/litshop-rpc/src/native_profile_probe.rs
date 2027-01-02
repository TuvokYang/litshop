//! Safe public choices from one actually negotiated, current profile probe.
//! No renderer provider IDs, raw values, paths, capability overrides or grants.
use litshop_plugins::{
 acp_sessions::{AgentOptionView,NegotiatedCapabilities},
 agent_profiles::{AgentProfile,ProfileChoice,ConfigValue},
 agent_settings_projection::{public_model_label,public_thinking_label},
 execution_result_guard::ResultGuard,
};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
#[derive(Clone)]
pub struct NativeProbeChoices{options:BTreeMap<&'static str,Choice>}
#[derive(Clone)]
struct Choice{id:String,values:Vec<String>,selected:u8,current:String}
const MODEL_IDS:&[&str]=&["model","model_id","modelId","modelSelection","model_selection"];
const THINKING_IDS:&[&str]=&["thinking","thinking_level","thinkingLevel","thought_level","thoughtLevel","reasoning","reasoning_effort","reasoningEffort","effort"];
fn candidate(o:&AgentOptionView,category:&str,ids:&[&str])->bool{
 o.category.as_deref()==Some(category)||(o.category.is_none()&&ids.contains(&o.id.as_str()))
}
impl NativeProbeChoices{
 pub(super) fn from_probe(profile:&AgentProfile,caps:&NegotiatedCapabilities,guard:&ResultGuard)->Self{
  let mut result=Self{options:BTreeMap::new()};
  for (key,category,ids,public) in [
   ("model","model",MODEL_IDS,public_model_label as fn(&str)->bool),
   ("thinking","thought_level",THINKING_IDS,public_thinking_label as fn(&str)->bool)
  ]{
   let mut found=caps.options.iter().filter(|o|candidate(o,category,ids));
   let Some(o)=found.next()else{continue};
   if found.next().is_some()||o.legacy.is_some()||!o.research_control_allowed()||o.values.is_empty()||o.values.len()>64||
      caps.options.iter().filter(|v|v.id==o.id).count()!=1{continue}
   // The entire descriptor's values must be public; avoid a partial menu
   // or ambiguity where an opaque account ID would otherwise be hidden.
   let Some(values)=o.values.iter().map(|(v,_)|match v{ConfigValue::Select(s) if public(s)&&guard.check_bytes(s.as_bytes()).is_ok()=>Some(s.clone()),_=>None}).collect::<Option<Vec<_>>>()else{continue};
   if values.iter().collect::<BTreeSet<_>>().len()!=values.len(){continue}
   let ConfigValue::Select(current)=&o.current else{continue};
   if !values.contains(current){continue}
   // Ambiguous old aliases stay in the advanced native editor rather than
   // silently changing a different pre-existing configuration.
   let mut saved=profile.config_choices.iter().filter(|c|c.id==o.id||ids.contains(&c.id.as_str()));
   let selected=match saved.next(){
    None=>1,
    Some(c) if c.id==o.id=>match &c.value{ConfigValue::Select(s)=>match values.iter().position(|v|v==s){Some(i)=>i as u8+2,None=>continue},_=>continue},
    Some(_)=>continue,
   };
   if saved.next().is_some(){continue}
   let choice=Choice{id:o.id.clone(),values,selected,current:current.clone()};
   // Only labels and view-local positions are displayed. The raw option
   // ID stays in the native owner receipt even when ID and label coincide.
   result.options.insert(key,choice);
  }
  result
 }
 pub fn display(&self)->Option<Value>{
  if self.options.is_empty(){return None}
  Some(Value::Object(self.options.iter().map(|(key,c)|(key.to_string(),json!({"values":c.values,"selected":c.selected,"current":c.current}))).collect()))
 }
 pub fn matches(&self,patch:&BTreeMap<String,u8>)->bool{
  !patch.is_empty()&&patch.len()<=2&&patch.iter().all(|(key,index)|self.options.get(key.as_str()).is_some_and(|c|
    *index>=1&&usize::from(*index)<=c.values.len()+1&&*index!=c.selected))
 }
 pub(super) fn resolve(&self,profile:&AgentProfile,patch:&BTreeMap<String,u8>)->Option<Vec<ProfileChoice>>{
  if !self.matches(patch){return None}
  let mut choices=profile.config_choices.clone();
  for (key,index) in patch{
   let c=self.options.get(key.as_str())?;
   if *index==1{choices.retain(|v|v.id!=c.id);continue}
   let value=ConfigValue::Select(c.values.get(usize::from(*index)-2)?.clone());
   if let Some(existing)=choices.iter_mut().find(|v|v.id==c.id){existing.value=value;}
   else{choices.push(ProfileChoice{id:c.id.clone(),value});}
  }
  Some(choices)
 }
}

#[cfg(test)]mod tests{
 use super::*;
 #[test]fn opaque_view_patch_is_changed_bounded_and_preserves_unrelated_choices()->anyhow::Result<()>{
  let tmp=tempfile::tempdir()?;
  let mut profile=AgentProfile::new("Probe fixture".into(),tmp.path().join("unused"))?;
  profile.config_choices=vec![ProfileChoice{id:"unrelated-speed".into(),value:ConfigValue::Boolean(true)},
    ProfileChoice{id:"private-model-selector".into(),value:ConfigValue::Select("gpt-5".into())}];
  // Pure held receipt fixture, not an actual live provider probe. The
  // production receipt constructor requires a real NegotiatedCapabilities.
  let choices=NativeProbeChoices{options:BTreeMap::from([("model",Choice{id:"private-model-selector".into(),
    values:vec!["gpt-5".into(),"gpt-5-mini".into()],selected:2,current:"gpt-5".into()})])};
  let view=choices.display().unwrap();assert!(!view.to_string().contains("private-model-selector"));
  let patch=BTreeMap::from([("model".into(),3)]);
  let result=choices.resolve(&profile,&patch).unwrap();
  assert_eq!(result.len(),2);assert_eq!(result[0],profile.config_choices[0]);assert_eq!(result[1].value,ConfigValue::Select("gpt-5-mini".into()));
  assert_eq!(choices.resolve(&profile,&BTreeMap::from([("model".into(),1)])).unwrap(),vec![profile.config_choices[0].clone()]);
  for invalid in [BTreeMap::new(),BTreeMap::from([("model".into(),0)]),BTreeMap::from([("model".into(),2)]),
    BTreeMap::from([("model".into(),4)]),BTreeMap::from([("private-model-selector".into(),3)]),BTreeMap::from([("thinking".into(),2)])]{
   assert!(choices.resolve(&profile,&invalid).is_none());
  }
  Ok(())
 }
 // Run the actual ACP parser/session manager against a disposable stdio
 // peer. Re-exec one named test with a private HOME/XDG directory, never
 // inspect or create the user's actual device registry.
 #[cfg(unix)]
 #[test]fn real_stdio_ready_probe_uses_negotiated_choices_and_omits_opaque_options()->anyhow::Result<()>{
  use litshop_plugins::acp_sessions::{SessionManager,SessionPhase};
  use std::{fs,os::unix::fs::PermissionsExt,time::{Duration,Instant},thread,process::Command};
  const MARKER:&str="LITSHOP_NATIVE_PROFILE_PROBE_TEST_CHILD";
  if std::env::var_os(MARKER).is_none(){
   let home=tempfile::tempdir()?;
   let name=thread::current().name().map(str::to_owned).expect("named test");
   let out=Command::new(std::env::current_exe()?).args(["--exact",&name,"--nocapture"])
      .env_clear().env("PATH","/usr/bin:/bin").env("HOME",home.path()).env("XDG_CONFIG_HOME",home.path().join("config"))
      .env(MARKER,home.path()).output()?;
   anyhow::ensure!(out.status.success(),"actual ACP fixture failed: {}",String::from_utf8_lossy(&out.stderr));
   anyhow::ensure!(String::from_utf8_lossy(&out.stdout).contains("1 passed"),"actual ACP fixture did not run");
   return Ok(())
  }
  let home=std::path::PathBuf::from(std::env::var_os(MARKER).unwrap());
  anyhow::ensure!(std::env::var_os("HOME").as_deref()==Some(home.as_os_str())&&std::env::var_os("XDG_CONFIG_HOME").as_deref()==Some(home.join("config").as_os_str())&&
    home.parent()==Some(std::env::temp_dir().as_path())&&home.file_name().is_some_and(|n|n.to_string_lossy().starts_with(".tmp")),"fixture configuration root is not isolated");
  let temp=tempfile::tempdir_in(&home)?;
  let path=temp.path().join("peer");
  fs::write(&path,r#"#!/usr/bin/python3
import sys,json
opaque=sys.argv[1]=='opaque'
def reply(r,result): print(json.dumps(dict(jsonrpc='2.0',id=r['id'],result=result)),flush=True)
def option(id,category,values):
 return dict(id=id,category=category,name=category,type='select',currentValue=values[0],options=[dict(value=v,name=v) for v in values])
for line in sys.stdin:
 r=json.loads(line);m=r.get('method')
 if m=='initialize': reply(r,dict(protocolVersion=1,agentCapabilities={}))
 elif m=='session/new':
  reply(r,dict(sessionId='probe-fixture',configOptions=[
   option('private-model-id','model',['gpt-5','opaque-account' if opaque else 'gpt-5-mini']),
   option('private-thinking-id','thought_level',['low','high']),
   option('permission','mode',['manual','allowAlways'])]))
 else: raise AssertionError(m)
"#)?;
  fs::set_permissions(&path,fs::Permissions::from_mode(0o700))?;
  for mode in ["public","opaque"]{
   let mut profile=AgentProfile::new("Controlled fixture".into(),path.clone())?;
   profile.args=vec![mode.into()];profile.timeout_seconds=5;
   let mut manager=SessionManager::new();manager.open_new("probe".into(),profile.review()?,vec![],true,|_|None)?;
   let deadline=Instant::now()+Duration::from_secs(15);
   let status=loop{let status=manager.status("probe").expect("actual actor");if status.phase==SessionPhase::Ready{break status}
    anyhow::ensure!(!matches!(status.phase,SessionPhase::Failed|SessionPhase::Closed)&&Instant::now()<deadline,"fixture did not become Ready");thread::sleep(Duration::from_millis(10));};
   anyhow::ensure!(status.binding.profile_id==profile.id&&status.binding.profile_revision==profile.revision,"fixture scope");
   let choices=NativeProbeChoices::from_probe(&profile,status.negotiated.as_deref().expect("negotiated options"),&manager.result_guard());
   let display=choices.display().expect("actual thinking options");
   assert_eq!(display["thinking"],json!({"values":["low","high"],"selected":1,"current":"low"}));
   assert!(display.get("permission").is_none());assert!(!display.to_string().contains("private-thinking-id"));
   if mode=="public"{
    assert_eq!(display["model"],json!({"values":["gpt-5","gpt-5-mini"],"selected":1,"current":"gpt-5"}));
    let selected=choices.resolve(&profile,&BTreeMap::from([("model".into(),3),("thinking".into(),3)])).unwrap();
    assert_eq!(selected[0].id,"private-model-id");assert_eq!(selected[0].value,ConfigValue::Select("gpt-5-mini".into()));
    assert_eq!(selected[1].id,"private-thinking-id");assert_eq!(selected[1].value,ConfigValue::Select("high".into()));
   }else{assert!(display.get("model").is_none());}
   manager.close("probe")?;
  }
  Ok(())
 }

}
