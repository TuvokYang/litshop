//! Strict shared admission for reviewed evidence note creation. No quote
//! bytes, attachment paths or arbitrary historical revision selectors.
use anyhow::{ensure,Context,Result};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
pub const TOOL:&str="add_evidence_note";
pub const KEYS:&[&str]=&["id","expected_revision","text","uncertainty","sources"];
pub const MAX_TEXT:usize=16*1024;
pub const MAX_UNCERTAINTY:usize=2048;
pub const MAX_SOURCES:usize=8;
pub const MAX_QUOTE:u64=16*1024;
const SOURCE_KEYS:&[&str]=&["id","expected_revision","kind","source_id","comment","offset","length","manifest_fingerprint","text_sha256"];
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub enum Locator{Title,Abstract,Note(String),Annotation{annotation_id:String,comment:bool}}
#[derive(Clone,Debug)]
pub struct Source{
    pub id:String,pub revision:u64,pub locator:Locator,pub offset:u64,pub length:u32,
    pub manifest_fingerprint:String,pub text_sha256:String,
}
#[derive(Clone,Debug)]
pub struct Args{pub id:String,pub expected_revision:u64,pub text:String,pub uncertainty:String,pub sources:Vec<Source>}
fn canonical(v:&Value)->Result<String>{
    let s=v.as_str().context("canonical evidence UUID required")?;
    ensure!(uuid::Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s),"invalid evidence UUID");
    Ok(s.into())
}
fn positive(v:&Value)->Result<u64>{v.as_u64().filter(|n|*n>0).context("positive revision required")}
fn digest(v:&Value)->Result<String>{
    let s=v.as_str().context("evidence digest required")?;
    ensure!(s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid evidence digest");Ok(s.into())
}
fn text(v:&Value,max:usize)->Result<String>{
    let s=v.as_str().context("evidence text required")?;
    ensure!(!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')),"invalid evidence text");Ok(s.into())
}
pub fn source_schema()->Value{json!({"type":"array","minItems":1,"maxItems":MAX_SOURCES,"items":{
    "type":"object","additionalProperties":false,
    "required":["id","expected_revision","kind","offset","length","manifest_fingerprint","text_sha256"],
    "properties":{"id":{"type":"string","maxLength":36},"expected_revision":{"type":"integer","minimum":1},
    "kind":{"type":"string","enum":["title","abstract","note","annotation"]},"source_id":{"type":"string","maxLength":36},
    "comment":{"type":"boolean"},"offset":{"type":"integer","minimum":0,"maximum":MAX_QUOTE*128},"length":{"type":"integer","minimum":1,"maximum":MAX_QUOTE},
    "manifest_fingerprint":{"type":"string","pattern":"^[0-9a-f]{64}$"},"text_sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"}}}})}
pub fn parse_sources(v:&Value)->Result<Vec<Source>>{
    let rows=v.as_array().context("evidence sources required")?;
    ensure!((1..=MAX_SOURCES).contains(&rows.len()),"evidence source count");
    let mut seen=BTreeSet::new();let mut revisions=BTreeMap::new();let mut total=0u64;
    rows.iter().map(|row|{
        let obj=row.as_object().context("evidence source object required")?;
        ensure!(obj.keys().all(|k|SOURCE_KEYS.contains(&k.as_str())),"unknown source property");
        let id=canonical(&row["id"])?;let revision=positive(&row["expected_revision"])?;
        ensure!(revisions.insert(id.clone(),revision).is_none_or(|old|old==revision),"conflicting source revision");
        let offset=row["offset"].as_u64().context("source offset required")?;
        let length=row["length"].as_u64().filter(|n|(1..=MAX_QUOTE).contains(n)).context("source length required")?;
        ensure!(offset.checked_add(length).is_some_and(|end|end<=MAX_QUOTE*128),"invalid source byte range");
        total=total.checked_add(length).context("source byte count overflow")?;
        ensure!(total<=MAX_QUOTE,"aggregate quote budget");
        let locator=match row["kind"].as_str(){
            Some("title")|Some("abstract")=>{
                ensure!(!obj.contains_key("source_id")&&!obj.contains_key("comment"),"invalid source locator");
                if row["kind"]=="title"{Locator::Title}else{Locator::Abstract}
            }
            Some("note")=>{ensure!(!obj.contains_key("comment"),"invalid note locator");Locator::Note(canonical(&row["source_id"])?)}
            Some("annotation")=>Locator::Annotation{annotation_id:canonical(&row["source_id"])?,comment:obj.get("comment").map(|v|v.as_bool().context("boolean comment selector required")).transpose()?.unwrap_or(false)},
            _=>anyhow::bail!("unsupported evidence source locator"),
        };
        ensure!(seen.insert((id.clone(),revision,locator.clone(),offset,length)),"duplicate evidence source");
        Ok(Source{id,revision,locator,offset,length:length as u32,manifest_fingerprint:digest(&row["manifest_fingerprint"])?,text_sha256:digest(&row["text_sha256"])?})
    }).collect()
}
pub fn parse(v:&Value)->Result<Args>{
    let o=v.as_object().context("evidence note arguments required")?;
    ensure!(o.len()==KEYS.len()&&o.keys().all(|k|KEYS.contains(&k.as_str()))&&serde_json::to_vec(v)?.len()<=128*1024,"invalid evidence note fields");
    let id=canonical(&v["id"])?;let expected_revision=positive(&v["expected_revision"])?;
    let sources=parse_sources(&v["sources"])?;
    ensure!(sources.iter().all(|s|s.id!=id||s.revision==expected_revision),"target receipt revision differs");
    Ok(Args{id,expected_revision,text:text(&v["text"],MAX_TEXT)?,uncertainty:text(&v["uncertainty"],MAX_UNCERTAINTY)?,sources})
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn strict_nested_evidence_note_fields()->Result<()>{
        let id=uuid::Uuid::new_v4().to_string();
        let valid=json!({"id":id,"expected_revision":7,"text":"Claim","uncertainty":"Not validated","sources":[{"id":id,"expected_revision":7,"kind":"title","offset":0,"length":5,"manifest_fingerprint":"a".repeat(64),"text_sha256":"b".repeat(64)}]});
        assert_eq!(parse(&valid)?.sources.len(),1);
        for (key,value) in [("text",json!("invented quote")),("path",json!("source")),("kind",json!("attachment_utf8")),("source_id",json!(id)),("comment",json!(false)),("length",json!(0)),("offset",json!(u64::MAX)),("expected_revision",json!(8))]{
            let mut bad=valid.clone();bad["sources"][0][key]=value;assert!(parse(&bad).is_err(),"{key}");
        }
        let mut bad=valid.clone();bad["sources"]=json!([valid["sources"][0].clone(),valid["sources"][0].clone()]);assert!(parse(&bad).is_err());
        let mut bad=valid.clone();bad["uncertainty"]=json!(" ");assert!(parse(&bad).is_err());
        Ok(())
    }
}
