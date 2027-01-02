//! Closed JSON projection for display-only telemetry supplied by the trusted
//! STA task owner. This module has no WebView/permission or mutation access.
use crate::protocol::{TaskDisplay,TaskDisplayContext,TaskDisplayCapabilities};
use serde_json::{Map,Value};
fn only(object:&Map<String,Value>,allowed:&[&str])->bool{object.keys().all(|key|allowed.contains(&key.as_str()))}
fn optional<T>(object:&Map<String,Value>,key:&str,decode:impl FnOnce(&Value)->Option<T>)->Option<Option<T>>{
 match object.get(key){None=>Some(None),Some(value)=>decode(value).map(Some)}
}
fn text(value:&Value)->Option<String>{value.as_str().map(str::to_owned)}
fn context(value:&Value)->Option<TaskDisplayContext>{
 let p=value.as_object()?;
 if !only(p,&["used","size","tools","conversation","systemPrompt","mcp","unclassified"]){return None}
 Some(TaskDisplayContext{used:p.get("used")?.as_u64()?,size:p.get("size")?.as_u64()?,tools:optional(p,"tools",Value::as_u64)?,
  conversation:optional(p,"conversation",Value::as_u64)?,system_prompt:optional(p,"systemPrompt",Value::as_u64)?,
  mcp:optional(p,"mcp",Value::as_u64)?,unclassified:optional(p,"unclassified",Value::as_u64)?})
}
fn capabilities(value:&Value)->Option<TaskDisplayCapabilities>{
 let p=value.as_object()?;
 if p.len()!=4||!only(p,&["text","image","embeddedResource","audio"]){return None}
 Some(TaskDisplayCapabilities{text:p.get("text")?.as_bool()?,image:p.get("image")?.as_bool()?,
  embedded_resource:p.get("embeddedResource")?.as_bool()?,audio:p.get("audio")?.as_bool()?})
}
pub(super) fn decode(value:&Value)->Option<TaskDisplay>{
 let p=value.as_object()?;
 if !only(p,&["revision","runtimeRevision","model","thinking","context","rounds","toolCalls","averageWallTps","capabilities","cacheWarning"]){return None}
 Some(TaskDisplay{revision:p.get("revision")?.as_u64()?,runtime_revision:text(p.get("runtimeRevision")?)?,
  model:optional(p,"model",text)?,thinking:optional(p,"thinking",text)?,context:optional(p,"context",context)?,
  rounds:optional(p,"rounds",Value::as_u64)?,tool_calls:optional(p,"toolCalls",Value::as_u64)?,
  average_wall_tps:optional(p,"averageWallTps",Value::as_f64)?,capabilities:optional(p,"capabilities",capabilities)?,cache_warning:optional(p,"cacheWarning",Value::as_bool)?})
}
#[cfg(test)]mod tests{
 use super::*;use crate::protocol::{TaskProjection,NativeTaskSelection};
 use serde_json::json;
 fn projection()->TaskProjection{
  TaskProjection::checked(7,NativeTaskSelection::Independent{chat_id:"12345678-aaaa-bbbb-cccc-123456789abc".into(),catalog_revision:"1".into()},"independent".into(),false,true,false,true).unwrap()
 }
 #[test]fn exact_json_shape_omits_unknown_and_preserves_zero(){
  let wire=json!({"revision":7,"runtimeRevision":"42","model":"GPT 6.3","rounds":0,
    "context":{"used":10,"size":100,"tools":0,"conversation":10,"unclassified":0},"averageWallTps":1.5,
    "capabilities":{"text":true,"image":false,"embeddedResource":true,"audio":false}});
  let d=decode(&wire).unwrap();assert_eq!(d.rounds,Some(0));assert_eq!(d.tool_calls,None);
  assert_eq!(d.context.as_ref().unwrap().tools,Some(0));assert!(projection().with_display(d).is_some());
  for (key,value) in [("profileId",json!("private")),("canSend",json!(true)),("thinking",Value::Null),("sessionEpoch",json!("private"))]{
   let mut bad=wire.clone();bad[key]=value;assert!(decode(&bad).is_none());
  }
  let mut bad=wire.clone();bad["capabilities"]["network"]=json!(true);assert!(decode(&bad).is_none());
  let mut bad=wire.clone();bad["context"]["apiKey"]=json!("private");assert!(decode(&bad).is_none());
  let mut bad=wire.clone();bad["model"]=json!("sk-PRIVATE");assert!(projection().with_display(decode(&bad).unwrap()).is_none());
  let mut bad=wire.clone();bad["revision"]=json!(8);assert!(projection().with_display(decode(&bad).unwrap()).is_none());
 }
}
