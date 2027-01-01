//! Model-facing grammar only. Opaque provider hits and staged receipts are
//! never URLs or file paths. Actual authority remains in the study lease.
use anyhow::{ensure,Context,Result};
use serde_json::{json,Value};
pub const SEARCH:&str="search_missing_reference";
pub const STAGE:&str="stage_reference_pdf";
pub const COMMIT:&str="commit_reference_acquisition";
pub const TOOLS:&[&str]=&[SEARCH,STAGE,COMMIT];
pub fn is_tool(name:&str)->bool{TOOLS.contains(&name)}
pub fn allowed_keys(name:&str)->Option<&'static [&'static str]>{
    Some(match name{
        SEARCH=>&["reference_id"],
        STAGE=>&["hit_id"],
        COMMIT=>&["stage_id","reference_id","expected_project_generation"],
        _=>return None,
    })
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum Invocation {
    Search{reference_id:String},
    Stage{hit_id:String},
    Commit{stage_id:String,reference_id:String,generation:u64},
}
fn uuid(value:&Value)->Result<String>{
    let s=value.as_str().context("Acquisition identity must be a string")?;
    ensure!(uuid::Uuid::parse_str(s).is_ok_and(|id|!id.is_nil()&&id.to_string()==s),"Invalid canonical acquisition identity");
    Ok(s.into())
}
pub fn parse(name:&str,value:&Value)->Result<Invocation>{
    let keys=allowed_keys(name).context("Unknown acquisition tool")?;
    let obj=value.as_object().context("Acquisition arguments require an object")?;
    ensure!(obj.len()==keys.len()&&obj.keys().all(|k|keys.contains(&k.as_str()))&&serde_json::to_vec(value)?.len()<=4096,"Exact acquisition argument set required");
    Ok(match name{
        SEARCH=>Invocation::Search{reference_id:uuid(&obj["reference_id"])?},
        STAGE=>Invocation::Stage{hit_id:uuid(&obj["hit_id"])?},
        COMMIT=>Invocation::Commit{stage_id:uuid(&obj["stage_id"])?,reference_id:uuid(&obj["reference_id"])?,
            generation:obj["expected_project_generation"].as_u64().filter(|n|*n>0&&*n<u64::MAX).context("Invalid project generation")?},
        _=>unreachable!(),
    })
}
pub fn definition(name:&str)->Option<Value>{
    let id=||json!({"type":"string","minLength":36,"maxLength":36});
    let(description,props)=match name{
        SEARCH=>("Find public bibliography candidates using a retained missing reference's original DOI or title. Returns opaque hit IDs and candidate metadata; results from non-download providers require separate manual capture for full text.",json!({"reference_id":id()})),
        STAGE=>("Stage a matching official public PDF from an opaque search hit. Unsupported sources require manual capture; returns a staged receipt when bytes have been verified.",json!({"hit_id":id()})),
        COMMIT=>("Publish a staged reference PDF and reconnect the exact missing reference if bibliographic identity still matches. Returns a committed reference receipt.",json!({"stage_id":id(),"reference_id":id(),"expected_project_generation":{"type":"integer","minimum":1}})),
        _=>return None,
    };
    Some(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"required":allowed_keys(name)?,"properties":props}}))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn terminal_receipt_needs_exact_old_scope_generation_and_reference(){
        let id=uuid::Uuid::new_v4().to_string();let stage=uuid::Uuid::new_v4().to_string();
        let args=json!({"reference_id":id,"stage_id":stage,"expected_project_generation":5});
        let value=json!({"reference_id":id,"generation":6,"committed":true,"terminal":true,"requires_fresh_scope":true});
        assert!(crate::reference_wire::terminal_receipt(COMMIT,&args,&value).is_some());
        for (key,v) in [("generation",json!(7)),("reference_id",json!(uuid::Uuid::new_v4().to_string())),("committed",json!(false)),("terminal",json!(false)),("requires_fresh_scope",json!(false))]{
            let mut bad=value.clone();bad[key]=v;
            assert!(crate::reference_wire::terminal_receipt(COMMIT,&args,&bad).is_none());
        }
        assert!(crate::reference_wire::terminal_receipt(STAGE,&args,&value).is_none());
    }
    #[test]
    fn opaque_ids_disallow_urls_and_extra_parameters(){
        let id=uuid::Uuid::new_v4().to_string();
        let good=json!({"reference_id":id});
        assert!(parse(SEARCH,&good).is_ok());
        for bad in [json!({"reference_id":"https://example.org/"}),json!({"reference_id":"/tmp/file"}),json!({"reference_id":id,"url":"https://example.org/"})]{
            assert!(parse(SEARCH,&bad).is_err());
        }
        assert!(parse(STAGE,&json!({"hit_id":id,"path":"/tmp/file"})).is_err());
        assert!(parse(COMMIT,&json!({"stage_id":id,"reference_id":id,"expected_project_generation":0})).is_err());
    }
}
