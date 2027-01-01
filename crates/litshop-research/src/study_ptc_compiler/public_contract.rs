//! A deliberately small, exact JSON Schema contract shared by future native
//! and XML PTC registration. Checking a declaration is not registration,
//! execution permission, a source-type proof, or a credential disclosure.
use anyhow::{ensure, Result};
use litshop_plugins::ptc_wire::{identifier, is_name};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use super::digest;

const MAX_SCHEMA_BYTES:usize=12*1024;
const MAX_INPUT_BYTES:usize=8*1024;
const MAX_SCHEMA_NODES:usize=96;
const MAX_VALUE_NODES:usize=1024;
const MAX_DEPTH:usize=6;
const MAX_PROPERTIES:usize=12;
const MAX_STRING_CHARS:u64=4096;
const MAX_ARRAY_ITEMS:u64=64;
// Native JSON and JavaScript/Python/XML input must agree exactly. Do not
// advertise a numeric range whose integer values cannot survive JS JSON.
const EXACT_INTEGER:i64=9_007_199_254_740_991;

/// Private fields and validation-only construction. Public description is
/// authored, untrusted text; a future owner review and ResultGuard must vet
/// it before model disclosure. No caller can obtain a tool grant from this.
pub struct DeclaredPtcContract {
    definition:Value,
    digest:String,
}
impl DeclaredPtcContract {
    pub(super) fn new(id:&str,description:&str,schema:&Value)->Result<Self>{
        ensure!(is_name(id)&&!description.trim().is_empty()&&description.len()<=1024
            &&!description.chars().any(char::is_control),"invalid public PTC description");
        ensure!(schema["type"]=="object","PTC input must be a closed object");
        ensure!(serde_json::to_vec(schema)?.len()<=MAX_SCHEMA_BYTES,"PTC schema exceeds budget");
        let mut remaining=MAX_SCHEMA_NODES;
        validate_schema(schema,0,&mut remaining)?;
        let definition=canonical(json!({"name":id,"description":description,"inputSchema":schema}));
        let digest=digest(&[b"litshop-ptc-public-contract-v2",&serde_json::to_vec(&definition)?]);
        Ok(Self{definition,digest})
    }
    /// Owner-facing declaration metadata, never a registered callable tool.
    pub fn definition(&self)->&Value{&self.definition}
    pub fn sha256(&self)->&str{&self.digest}
    /// Pure local validation against the exact declared subset. Future
    /// dispatch must additionally verify live scope, guards and isolation.
    pub fn validate_input(&self,input:&Value)->Result<()> {
        let mut remaining=MAX_VALUE_NODES;
        validate_value(&self.definition["inputSchema"],input,&mut remaining)?;
        ensure!(serde_json::to_vec(input)?.len()<=MAX_INPUT_BYTES,"PTC input exceeds budget");
        Ok(())
    }
}
fn canonical(v:Value)->Value {
    match v {
        Value::Object(map)=>{
            let sorted:std::collections::BTreeMap<_,_>=map.into_iter().collect();
            Value::Object(sorted.into_iter().map(|(k,v)|(k,canonical(v))).collect())
        }
        Value::Array(values)=>Value::Array(values.into_iter().map(canonical).collect()),
        v=>v
    }
}
fn keys(schema:&Value,expected:&[&str])->bool{
    schema.as_object().is_some_and(|o|o.len()==expected.len()&&expected.iter().all(|k|o.contains_key(*k)))
}
fn spend(remaining:&mut usize)->Result<()> {
    ensure!(*remaining>0,"PTC contract exceeds node budget");*remaining-=1;Ok(())
}
fn validate_schema(schema:&Value,depth:usize,remaining:&mut usize)->Result<()> {
    spend(remaining)?;ensure!(depth<=MAX_DEPTH,"PTC schema too deep");
    match schema["type"].as_str(){
        Some("object")=>{
            ensure!(keys(schema,&["type","properties","required","additionalProperties"])
                &&schema["additionalProperties"]==false,"PTC object schema must be closed");
            let props=schema["properties"].as_object().filter(|p|p.len()<=MAX_PROPERTIES)
                .ok_or_else(||anyhow::anyhow!("invalid PTC properties"))?;
            let required=schema["required"].as_array().filter(|r|r.len()<=props.len())
                .ok_or_else(||anyhow::anyhow!("invalid PTC required fields"))?;
            let mut unique=BTreeSet::new();
            for field in required {
                ensure!(field.as_str().is_some_and(|n|props.contains_key(n)&&unique.insert(n)),"invalid PTC required fields");
            }
            for(name,value) in props{ensure!(identifier(name),"invalid PTC property name");validate_schema(value,depth+1,remaining)?;}
        }
        Some("array")=>{
            ensure!(keys(schema,&["type","items","maxItems"])&&schema["maxItems"].as_u64().is_some_and(|n|n<=MAX_ARRAY_ITEMS),"invalid PTC array schema");
            validate_schema(&schema["items"],depth+1,remaining)?;
        }
        Some("string")=>ensure!(keys(schema,&["type","maxLength"])&&schema["maxLength"].as_u64().is_some_and(|n|n<=MAX_STRING_CHARS),"invalid PTC string schema"),
        Some("integer")=>{
            ensure!(keys(schema,&["type","minimum","maximum"]),"invalid PTC integer schema");
            let min=schema["minimum"].as_i64();let max=schema["maximum"].as_i64();
            ensure!(min.zip(max).is_some_and(|(min,max)|min>=-EXACT_INTEGER&&max<=EXACT_INTEGER&&min<=max),"invalid PTC integer range");
        }
        Some("boolean")|Some("null")=>ensure!(keys(schema,&["type"]),"invalid PTC scalar schema"),
        _=>anyhow::bail!("unsupported PTC schema type")
    }
    Ok(())
}
fn validate_value(schema:&Value,value:&Value,remaining:&mut usize)->Result<()> {
    spend(remaining)?;
    match schema["type"].as_str(){
        Some("object")=>{
            let props=schema["properties"].as_object().ok_or_else(||anyhow::anyhow!("invalid checked PTC schema"))?;
            let object=value.as_object().filter(|o|o.len()<=props.len()).ok_or_else(||anyhow::anyhow!("PTC input schema mismatch"))?;
            ensure!(schema["required"].as_array().is_some_and(|r|r.iter().all(|n|n.as_str().is_some_and(|n|object.contains_key(n)))),"PTC input schema mismatch");
            for(name,v) in object{let field=props.get(name).ok_or_else(||anyhow::anyhow!("PTC input schema mismatch"))?;validate_value(field,v,remaining)?;}
        }
        Some("array")=>{
            let values=value.as_array().filter(|a|a.len() as u64<=schema["maxItems"].as_u64().unwrap_or(0)).ok_or_else(||anyhow::anyhow!("PTC input schema mismatch"))?;
            for v in values{validate_value(&schema["items"],v,remaining)?;}
        }
        Some("string")=>ensure!(value.as_str().is_some_and(|s|s.len()<=MAX_INPUT_BYTES&&s.chars().count() as u64<=schema["maxLength"].as_u64().unwrap_or(0)),"PTC input schema mismatch"),
        Some("integer")=>ensure!(value.as_i64().is_some_and(|v|schema["minimum"].as_i64().zip(schema["maximum"].as_i64()).is_some_and(|(min,max)|(min..=max).contains(&v))),"PTC input schema mismatch"),
        Some("boolean")=>ensure!(value.is_boolean(),"PTC input schema mismatch"),
        Some("null")=>ensure!(value.is_null(),"PTC input schema mismatch"),
        _=>anyhow::bail!("invalid checked PTC schema")
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(crate) fn example_schema()->Value{json!({"type":"object","properties":{
        "query":{"type":"string","maxLength":32},"limits":{"type":"array","maxItems":3,"items":{"type":"integer","minimum":1,"maximum":20}},
        "details":{"type":"object","properties":{"flag":{"type":"boolean"},"empty":{"type":"null"}},"required":["flag"],"additionalProperties":false}
    },"required":["query"],"additionalProperties":false})}
    #[test]fn declared_schema_and_input_are_exact_and_bounded()->Result<()> {
        let schema=example_schema();let c=DeclaredPtcContract::new("ptc_example","搜索摘要",&schema)?;
        c.validate_input(&json!({"query":"中文", "limits":[1,20],"details":{"flag":true,"empty":null}}))?;
        c.validate_input(&json!({"query":"x"}))?;
        for invalid in [json!({}),json!({"query":"x","extra":1}),json!({"query":1}),json!({"query":"x".repeat(33)}),
            json!({"query":"x","limits":[21]}),json!({"query":"x","limits":[1,2,3,4]}),json!({"query":"x","limits":[1.0]}),json!({"query":"x","details":{}})]{assert!(c.validate_input(&invalid).is_err());}
        assert_eq!(c.definition()["inputSchema"],schema);
        let same=DeclaredPtcContract::new("ptc_example","搜索摘要",&schema)?;
        assert_eq!(same.sha256(),c.sha256());
        assert_ne!(DeclaredPtcContract::new("ptc_example","其他描述",&schema)?.sha256(),c.sha256());
        let mut bad=schema.clone();bad["properties"]["limits"]["items"]["maximum"]=json!(EXACT_INTEGER+1);
        assert!(DeclaredPtcContract::new("ptc_example","text",&bad).is_err());
        for (key,value) in [("additionalProperties",json!(true)),("required",json!(["query","query"])),("required",json!(["unknown"])),("$ref",json!("https://example.invalid/schema"))]{
            let mut bad=schema.clone();bad[key]=value;assert!(DeclaredPtcContract::new("ptc_example","text",&bad).is_err());
        }
        assert!(DeclaredPtcContract::new("ptc_example",&"中".repeat(342),&schema).is_err());
        let mut deep=json!({"type":"boolean"});
        for _ in 0..=MAX_DEPTH {deep=json!({"type":"array","items":deep,"maxItems":1});}
        let too_deep=json!({"type":"object","properties":{"nested":deep},"required":[],"additionalProperties":false});
        assert!(DeclaredPtcContract::new("ptc_example","text",&too_deep).is_err());
        let wide=json!({"type":"object","properties":{"list":{"type":"array","maxItems":64,"items":{"type":"string","maxLength":4096}}},"required":["list"],"additionalProperties":false});
        let wide=DeclaredPtcContract::new("ptc_example","text",&wide)?;
        assert!(wide.validate_input(&json!({"list":["x".repeat(4096),"x".repeat(4096)]})).is_err());
        Ok(())
    }
}
