//! Duplicate-safe JSON decoding at the raw transport boundary. Once a value
//! has been decoded into serde_json::Value, duplicate properties are lost.
//! ACP retains ordinary JSON numbers and existing frame/recursion budgets;
//! XML retains its narrower integer-only, depth and member limits.
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

#[derive(Clone,Copy)]
pub(crate) enum JsonPolicy {
    Acp,
    Xml,
}
impl JsonPolicy {
    fn max_depth(self)->usize{
        match self{Self::Acp=>128,Self::Xml=>32}
    }
    fn max_members(self)->usize{
        // ACP frames are independently capped at four MiB. Do not impose
        // XML's tool-specific member cap on general ACP protocol data.
        match self{Self::Acp=>usize::MAX,Self::Xml=>1024}
    }
    fn permits_float(self)->bool{matches!(self,Self::Acp)}
}
struct StrictJson { depth:usize, policy:JsonPolicy }
impl StrictJson {
    fn child(&self)->Self{Self{depth:self.depth+1,policy:self.policy}}
}
impl<'de> DeserializeSeed<'de> for StrictJson {
    type Value=Value;
    fn deserialize<D:Deserializer<'de>>(self,d:D)->Result<Value,D::Error>{
        if self.depth>self.policy.max_depth(){return Err(de::Error::custom("JSON nesting exceeds budget"));}
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for StrictJson{
    type Value=Value;
    fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("JSON without duplicate object keys")}
    fn visit_bool<E:de::Error>(self,v:bool)->Result<Value,E>{Ok(Value::Bool(v))}
    fn visit_i64<E:de::Error>(self,v:i64)->Result<Value,E>{Ok(Value::Number(v.into()))}
    fn visit_u64<E:de::Error>(self,v:u64)->Result<Value,E>{Ok(Value::Number(v.into()))}
    fn visit_f64<E:de::Error>(self,v:f64)->Result<Value,E>{
        if !self.policy.permits_float(){return Err(E::custom("XML tool numeric arguments must be exact integers"));}
        Number::from_f64(v).map(Value::Number).ok_or_else(||E::custom("non-finite JSON number"))
    }
    fn visit_str<E:de::Error>(self,v:&str)->Result<Value,E>{Ok(Value::String(v.to_owned()))}
    fn visit_string<E:de::Error>(self,v:String)->Result<Value,E>{Ok(Value::String(v))}
    fn visit_unit<E:de::Error>(self)->Result<Value,E>{Ok(Value::Null)}
    fn visit_none<E:de::Error>(self)->Result<Value,E>{Ok(Value::Null)}
    fn visit_seq<A:SeqAccess<'de>>(self,mut seq:A)->Result<Value,A::Error>{
        let mut out=Vec::new();
        while let Some(v)=seq.next_element_seed(self.child())?{
            if out.len()>=self.policy.max_members(){return Err(de::Error::custom("JSON array exceeds budget"));}
            out.push(v);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A:MapAccess<'de>>(self,mut map:A)->Result<Value,A::Error>{
        let mut out=Map::new();
        while let Some(k)=map.next_key::<String>()?{
            // Decoded key equality catches escaped spellings of the same
            // property too. Never consume an ambiguous duplicate value.
            if out.len()>=self.policy.max_members()||out.contains_key(&k){
                return Err(de::Error::custom("duplicate or excessive JSON object members"));
            }
            out.insert(k,map.next_value_seed(self.child())?);
        }
        Ok(Value::Object(out))
    }
}
pub(crate) fn decode(input:&[u8],policy:JsonPolicy)->serde_json::Result<Value>{
    let mut de=serde_json::Deserializer::from_slice(input);
    let value=StrictJson{depth:0,policy}.deserialize(&mut de)?;
    de.end()?;
    Ok(value)
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn raw_decoder_rejects_duplicates_at_every_level(){
        for policy in [JsonPolicy::Acp,JsonPolicy::Xml]{
            for input in [
                r#"{"name":"a","name":"b"}"#,
                r#"{"params":{"arguments":{"q":1,"\u0071":2}}}"#,
                r#"{"list":[{"id":1,"id":2}]}"#,
                r#"{} {}"#,
            ]{
                assert!(decode(input.as_bytes(),policy).is_err(),"{input}");
            }
        }
    }
    #[test]
    fn acp_retains_general_number_and_container_semantics(){
        let input=br#"{"v":-12,"float":0.25,"big":18446744073709551615,"nested":[null,true,{"x":"\u0041"}]}"#;
        assert_eq!(decode(input,JsonPolicy::Acp).unwrap(),serde_json::from_slice::<Value>(input).unwrap());
        assert!(decode(input,JsonPolicy::Xml).is_err());
        let large=json!(vec![0;1025]).to_string();
        assert!(decode(large.as_bytes(),JsonPolicy::Acp).is_ok());
        assert!(decode(large.as_bytes(),JsonPolicy::Xml).is_err());
    }
}
