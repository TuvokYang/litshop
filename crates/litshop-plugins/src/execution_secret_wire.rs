//! Metadata-only owner request wire. No value, path, scope, credential target
//! or environment injection can be expressed by a model.
use anyhow::{ensure,Context,Result};
use serde::{Serialize,Deserialize};
use serde_json::{json,Value};
pub const TOOL:&str="request_execution_secret";
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request{pub name:String,pub purpose:String,pub variable:String}
fn text(s:&str,max:usize)->bool{
    !s.trim().is_empty()&&s.trim()==s&&s.len()<=max&&!s.chars().any(|c|c.is_control()||matches!(c as u32,0x200b..=0x200f|0x202a..=0x202e|0x2060..=0x206f|0xfeff))
}
pub fn parse(args:&Value)->Result<Request>{
    ensure!(serde_json::to_vec(args)?.len()<=2048,"Secret request metadata exceeds limit");
    let request:Request=serde_json::from_value(args.clone()).context("Only public name, purpose and variable are permitted")?;
    let mut variable=request.variable.bytes();
    ensure!(text(&request.name,128)&&text(&request.purpose,512)&&request.variable.len()<=96&&
        variable.next().is_some_and(|b|b.is_ascii_uppercase()||b==b'_')&&variable.all(|b|b.is_ascii_uppercase()||b.is_ascii_digit()||b==b'_'),
        "Invalid public secret request metadata");Ok(request)
}
pub fn definition()->Value{
    json!({"name":TOOL,"description":"Ask the owner to enter an execution secret in a private control. Returns only its public alias and availability. Never request or provide the secret value in conversation.","inputSchema":{"type":"object","additionalProperties":false,"required":["name","purpose","variable"],"properties":{
        "name":{"type":"string","minLength":1,"maxLength":128},"purpose":{"type":"string","minLength":1,"maxLength":512},"variable":{"type":"string","minLength":1,"maxLength":96}
    }}})
}
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt{pub alias:String,pub name:String,pub purpose:String,pub variable:String,pub status:String,pub available:bool}
impl Receipt{
    pub fn validate(&self,request:&Request)->Result<()>{
        ensure!(self.name==request.name&&self.purpose==request.purpose&&self.variable==request.variable
            &&self.alias.strip_prefix("secret:").is_some_and(|s|uuid::Uuid::parse_str(s).is_ok_and(|id|!id.is_nil()&&id.to_string()==s))
            &&matches!(self.status.as_str(),"available"|"missing"|"disabled"|"backend_unavailable")
            &&self.available==(self.status=="available"),"Invalid secret metadata receipt");
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn refuses_values_scope_paths_and_extra_fields(){
        let args=json!({"name":"Service API","purpose":"Query published papers","variable":"SERVICE_API_KEY"});
        let r=parse(&args).unwrap();
        for (k,v) in [("value",json!("secret")),("project_id",json!("project")),("path",json!("/tmp/key")),("scope",json!("global"))]{
            let mut bad=args.clone();bad[k]=v;assert!(parse(&bad).is_err());
        }
        let receipt=Receipt{alias:format!("secret:{}",uuid::Uuid::new_v4()),name:r.name.clone(),purpose:r.purpose.clone(),variable:r.variable.clone(),status:"available".into(),available:true};
        assert!(receipt.validate(&r).is_ok());
        let mut bad=serde_json::to_value(receipt).unwrap();bad["value"]=json!("x");
        assert!(serde_json::from_value::<Receipt>(bad).is_err());
    }
}
