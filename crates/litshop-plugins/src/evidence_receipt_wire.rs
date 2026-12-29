//! Shared strict admission for native and XML evidence receipt verification.
//! Parsing confers no historical/source/attachment authority.
use anyhow::{ensure, Context, Result};
use serde_json::Value;
pub const TOOL:&str="verify_evidence_note";
pub const KEYS:&[&str]=&["id","expected_revision","note_id","include_attachments"];
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct VerifyEvidenceNoteArgs{
    pub id:String,
    pub expected_revision:u64,
    pub note_id:String,
    pub include_attachments:bool,
}
fn id(v:&Value)->Result<String>{
    let text=v.as_str().context("canonical evidence UUID required")?;
    ensure!(uuid::Uuid::parse_str(text).is_ok_and(|id|!id.is_nil()&&id.to_string()==text),"invalid evidence UUID");
    Ok(text.to_owned())
}
pub fn parse(args:&Value)->Result<VerifyEvidenceNoteArgs>{
    let map=args.as_object().context("evidence argument object required")?;
    ensure!(map.keys().all(|n|KEYS.contains(&n.as_str()))&&serde_json::to_vec(args)?.len()<=512,"invalid evidence arguments");
    Ok(VerifyEvidenceNoteArgs{
        id:id(&args["id"])?,
        expected_revision:args["expected_revision"].as_u64().filter(|r|*r>0).context("exact current revision required")?,
        note_id:id(&args["note_id"])?,
        include_attachments:map.get("include_attachments").map(|v|v.as_bool().context("attachment opt-in must be boolean")).transpose()?.unwrap_or(false),
    })
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_admission(){
        let id=uuid::Uuid::new_v4().to_string();
        let note=uuid::Uuid::new_v4().to_string();
        let valid=json!({"id":id,"expected_revision":2,"note_id":note});
        assert!(!parse(&valid).unwrap().include_attachments);
        for (key,value) in [("id",json!(uuid::Uuid::nil().to_string())),("note_id",json!("not uuid")),("expected_revision",json!(0)),("include_attachments",json!("true")),("path",json!("x")),("historical_revision",json!(1))]{
            let mut invalid=valid.clone();invalid[key]=value;assert!(parse(&invalid).is_err(),"{key}");
        }
        let mut attach=valid;attach["include_attachments"]=json!(true);assert!(parse(&attach).unwrap().include_attachments);
    }
}
