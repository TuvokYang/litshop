//! Strict native/XML admission for exactly one receipt-addressed historical
//! stored-text quote, never an arbitrary historical selector.
use anyhow::{ensure,Context,Result};
use serde_json::Value;
pub const TOOL:&str="read_evidence_receipt_quote";
pub const KEYS:&[&str]=&["id","expected_revision","note_id","note_sha256","source_index","manifest_fingerprint","text_sha256"];
pub const VERIFY_DEPENDENCY:&str=crate::evidence_receipt_wire::TOOL;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Args{
    pub id:String,pub expected_revision:u64,pub note_id:String,pub note_sha256:String,
    pub source_index:usize,pub manifest_fingerprint:String,pub text_sha256:String,
}
fn id(v:&Value)->Result<String>{
    let text=v.as_str().context("canonical evidence UUID required")?;
    ensure!(uuid::Uuid::parse_str(text).is_ok_and(|u|!u.is_nil()&&u.to_string()==text),"invalid evidence UUID");Ok(text.into())
}
fn digest(v:&Value)->Result<String>{
    let s=v.as_str().context("evidence digest required")?;
    ensure!(s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid evidence digest");Ok(s.into())
}
pub fn parse(v:&Value)->Result<Args>{
    let map=v.as_object().context("evidence quote arguments required")?;
    ensure!(map.len()==KEYS.len()&&map.keys().all(|k|KEYS.contains(&k.as_str()))&&serde_json::to_vec(v)?.len()<=1024,"invalid evidence quote fields");
    Ok(Args{id:id(&v["id"])?,
        expected_revision:v["expected_revision"].as_u64().filter(|r|*r>0).context("current revision required")?,
        note_id:id(&v["note_id"])?,note_sha256:digest(&v["note_sha256"])?,
        source_index:v["source_index"].as_u64().filter(|i|*i<16).context("receipt source index 0–15 required")? as usize,
        manifest_fingerprint:digest(&v["manifest_fingerprint"])?,text_sha256:digest(&v["text_sha256"])?})
}
#[cfg(test)]mod tests{
    use super::*;
    use serde_json::json;
    #[test]fn strict_receipt_only_arguments()->Result<()>{
        let valid=json!({"id":uuid::Uuid::new_v4().to_string(),"expected_revision":3,"note_id":uuid::Uuid::new_v4().to_string(),
            "note_sha256":"a".repeat(64),"source_index":0,"manifest_fingerprint":"b".repeat(64),"text_sha256":"c".repeat(64)});
        assert_eq!(parse(&valid)?.source_index,0);
        for (key,value) in [("source_index",json!(16)),("source_index",json!(-1)),("source_index",json!(1.5)),("expected_revision",json!(0)),
            ("id",json!(uuid::Uuid::nil().to_string())),("note_id",json!("relative/path")),("note_sha256",json!("A".repeat(64))),
            ("manifest_fingerprint",json!("x".repeat(64))),("text_sha256",json!("a".repeat(65))),("historical_revision",json!(1)),
            ("source_id",json!("foreign")),("offset",json!(0)),("length",json!(1)),("path",json!("/tmp/foo"))]{
            let mut bad=valid.clone();bad[key]=value;assert!(parse(&bad).is_err(),"{key}");
        }
        Ok(())
    }
}
