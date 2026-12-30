//! Narrow workspace JSON contract at both ACP and XML transport boundaries.
//! This validates untrusted wire data only. The research provider repeats
//! validation and checks its exact reviewed project/workspace authority.
//! No filesystem operation, owner decision, or path resolution exists here.
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{Map, Value};

const MAX_ARGUMENT_BYTES:usize = 192*1024;
const MAX_READ_BYTES:u64 = 32_768;
const MAX_WRITE_BYTES:usize = 65_536;
const MAX_BASE64_BYTES:usize = 87_384;
const MAX_FILE_BYTES:u64 = 64*1024*1024;
const MAX_PAGE:u64 = 32;

pub(crate) fn is_workspace_tool(name:&str)->bool {
    crate::agent_profiles::WORKSPACE_READ_TOOLS.contains(&name)
        || crate::agent_profiles::WORKSPACE_WRITE_TOOLS.contains(&name)
}

/// Must remain exactly in sync with StudyWorkspaceToolRegistry. No root,
/// project ID, generation, approval bit, terminal command or absolute path
/// can be supplied by the remote model.
pub(crate) fn allowed_keys(name:&str)->Option<&'static [&'static str]>{
    Some(match name {
        "list_workspace"=>&["directory","after","limit"],
        "read_workspace_file"=>&["path","offset","max_bytes","encoding"],
        "create_workspace_directory"=>&["path"],
        "write_workspace_file"=>&["path","expected_sha256","encoding","data"],
        "delete_workspace_file"=>&["path","expected_sha256"],
        "list_workspace_transactions"=>&["after","limit"],
        "verify_workspace_artifact"=>&["receipt_id","path","expected_sha256","expected_previous_sha256"],
        "restore_workspace_file"=>&["receipt_id","path","expected_sha256"],
        _=>return None,
    })
}

fn portable_path(value:&Value)->Result<&str>{
    let path=value.as_str().context("workspace path must be text")?;
    ensure!(!path.is_empty() && path.len()<=1024 && !path.contains(['\\',':','\0']) && !path.chars().any(char::is_control),
        "invalid workspace path");
    let parts:Vec<_>=path.split('/').collect();
    ensure!(parts.len()<=32,"workspace path depth exceeded");
    for part in parts {
        ensure!(!part.is_empty() && part.len()<=255 && part!="." && part!=".." && !part.ends_with([' ','.'])
            && !part.eq_ignore_ascii_case(".litshop-workspace") && !part.contains(['<','>','"','|','?','*']),
            "invalid or reserved workspace path component");
        let stem=part.split('.').next().unwrap_or("").to_ascii_uppercase();
        ensure!(!matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"CONIN$"|"CONOUT$")
            && !["COM","LPT"].iter().any(|p|stem.strip_prefix(p).is_some_and(|s|matches!(s,"1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³"))),
            "reserved workspace filename");
    }
    Ok(path)
}
fn exact_sha(value:&Value,allow_missing:bool)->Result<()> {
    let hash=value.as_str().context("workspace SHA-256 expectation must be text")?;
    ensure!((allow_missing && hash=="missing") || (hash.len()==64 && hash.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))),
        "invalid workspace SHA-256 expectation");
    Ok(())
}
fn canonical_uuid(value:&Value)->Result<()> {
    let id=value.as_str().context("workspace transaction ID must be text")?;
    ensure!(id.len()==36 && uuid::Uuid::parse_str(id).ok().is_some_and(|u|!u.is_nil()&&u.hyphenated().to_string()==id),
        "invalid workspace transaction ID");
    Ok(())
}
fn optional_uint(args:&Map<String,Value>,key:&str,min:u64,max:u64)->Result<()>{
    if let Some(value)=args.get(key) {
        ensure!(value.as_u64().is_some_and(|n|(min..=max).contains(&n)),"invalid bounded workspace integer");
    }
    Ok(())
}
fn encoding(value:&Value)->Result<&str> {
    let enc=value.as_str().context("workspace encoding must be text")?;
    ensure!(matches!(enc,"utf8"|"base64"),"invalid workspace content encoding");
    Ok(enc)
}

pub(crate) fn validate(name:&str,args:&Value)->Result<()>{
    let args=args.as_object().context("workspace tool requires an argument object")?;
    let keys=allowed_keys(name).context("unknown workspace tool")?;
    ensure!(args.len()<=keys.len() && args.keys().all(|k|keys.contains(&k.as_str())),
        "unknown workspace argument property");
    // Check every field's type and bound before any provider/owner call.
    match name {
        "list_workspace"=>{
            let directory=args.get("directory").map(portable_path).transpose()?.unwrap_or("");
            if let Some(after)=args.get("after"){
                let after=portable_path(after)?;
                ensure!(after.rsplit_once('/').map(|(parent,_)|parent).unwrap_or("")==directory,
                    "workspace cursor is outside directory");
            }
            optional_uint(args,"limit",1,MAX_PAGE)?;
        }
        "read_workspace_file"=>{
            portable_path(args.get("path").context("workspace file path required")?)?;
            optional_uint(args,"offset",0,MAX_FILE_BYTES)?;
            optional_uint(args,"max_bytes",1,MAX_READ_BYTES)?;
            if let Some(enc)=args.get("encoding"){encoding(enc)?;}
        }
        "create_workspace_directory"=>{
            portable_path(args.get("path").context("workspace directory path required")?)?;
        }
        "write_workspace_file"=>{
            portable_path(args.get("path").context("workspace file path required")?)?;
            exact_sha(args.get("expected_sha256").context("workspace write expectation required")?,true)?;
            let enc=encoding(args.get("encoding").context("workspace write encoding required")?)?;
            let data=args.get("data").and_then(Value::as_str).context("workspace write data required")?;
            if enc=="utf8" {
                ensure!(data.len()<=MAX_WRITE_BYTES,"workspace write byte budget");
            } else {
                ensure!(data.len()<=MAX_BASE64_BYTES,"workspace base64 budget");
                let bytes=STANDARD.decode(data).context("invalid workspace base64 data")?;
                ensure!(bytes.len()<=MAX_WRITE_BYTES && STANDARD.encode(&bytes)==data,
                    "workspace base64 data must be bounded and canonical");
            }
        }
        "delete_workspace_file"=>{
            portable_path(args.get("path").context("workspace file path required")?)?;
            exact_sha(args.get("expected_sha256").context("workspace delete digest required")?,false)?;
        }
        "list_workspace_transactions"=>{
            if let Some(after)=args.get("after"){canonical_uuid(after)?;}
            optional_uint(args,"limit",1,MAX_PAGE)?;
        }
        "verify_workspace_artifact"=>{
            canonical_uuid(args.get("receipt_id").context("artifact receipt ID required")?)?;
            portable_path(args.get("path").context("artifact relative path required")?)?;
            exact_sha(args.get("expected_sha256").context("artifact expected SHA required")?,false)?;
            if let Some(previous)=args.get("expected_previous_sha256"){exact_sha(previous,false)?;}
            ensure!(serde_json::to_vec(args)?.len()<=2*1024,"artifact verification arguments too large");
        }
        "restore_workspace_file"=>{
            canonical_uuid(args.get("receipt_id").context("workspace receipt ID required")?)?;
            portable_path(args.get("path").context("workspace restore destination required")?)?;
            exact_sha(args.get("expected_sha256").context("workspace restore digest required")?,false)?;
        }
        _=>bail!("unknown workspace tool"),
    }
    ensure!(serde_json::to_vec(args)?.len()<=MAX_ARGUMENT_BYTES,"workspace argument byte budget");
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn digest_only_artifact_wire_is_exact(){
        let args=json!({"receipt_id":uuid::Uuid::new_v4().to_string(),"path":"output.csv","expected_sha256":"a".repeat(64)});
        assert!(validate("verify_workspace_artifact",&args).is_ok());
        let mut prior=args.clone();prior["expected_previous_sha256"]=json!("b".repeat(64));
        assert!(validate("verify_workspace_artifact",&prior).is_ok());
        for (key,value) in [("receipt_id",json!(uuid::Uuid::nil().to_string())),("path",json!("../output.csv")),("expected_sha256",json!("missing")),
            ("expected_previous_sha256",json!("B".repeat(64))),("expected_previous_sha256",Value::Null),("root",json!("/tmp"))]{
            let mut invalid=args.clone();invalid[key]=value;assert!(validate("verify_workspace_artifact",&invalid).is_err(),"{key}");
        }
    }
    #[test]
    fn exact_portable_paths_and_bounded_workspace_payloads(){
        for path in ["/tmp/file","../file","a/..","a//b","C:/x","a\\b","a/CON.txt","a/COM¹","LPT2.foo",
            ".LITSHOP-WORKSPACE/secret","a. ","a:stream","NUL","a/\u{7f}","a/","a/<x>"] {
            assert!(validate("read_workspace_file",&json!({"path":path})).is_err(),"{path}");
        }
        assert!(validate("list_workspace",&json!({"directory":"dir","after":"dir/a","limit":32})).is_ok());
        assert!(validate("list_workspace",&json!({"directory":"dir","after":"other/a"})).is_err());
        assert!(validate("list_workspace",&json!({"directory":null})).is_err());
        assert!(validate("list_workspace",&json!({"path":"dir"})).is_err());
        assert!(validate("read_workspace_file",&json!({"path":"论文/数据.txt","max_bytes":32768,"offset":67108864,"encoding":"base64"})).is_ok());
        assert!(validate("read_workspace_file",&json!({"path":"a","max_bytes":32769})).is_err());
        assert!(validate("read_workspace_file",&json!({"path":"a","offset":67108865})).is_err());
        assert!(validate("write_workspace_file",&json!({"path":"a","expected_sha256":"missing","encoding":"base64","data":"AA=="})).is_ok());
        assert!(validate("write_workspace_file",&json!({"path":"a","expected_sha256":"missing","encoding":"utf8","data":"证据"})).is_ok());
        for bad in ["AA","AB==","AA==\n","@@=="] {
            assert!(validate("write_workspace_file",&json!({"path":"a","expected_sha256":"missing","encoding":"base64","data":bad})).is_err());
        }
        assert!(validate("write_workspace_file",&json!({"path":"a","expected_sha256":"missing","encoding":"utf8","data":"x".repeat(MAX_WRITE_BYTES+1)})).is_err());
        assert!(validate("write_workspace_file",&json!({"path":"a","encoding":"utf8","data":"x"})).is_err());
        assert!(validate("delete_workspace_file",&json!({"path":"a","expected_sha256":"missing"})).is_err());
        assert!(validate("delete_workspace_file",&json!({"path":"a","expected_sha256":"A".repeat(64)})).is_err());
        let receipt="00000000-0000-4000-a000-000000000001";
        assert!(validate("restore_workspace_file",&json!({"path":"a","receipt_id":receipt,"expected_sha256":"b".repeat(64)})).is_ok());
        assert!(validate("restore_workspace_file",&json!({"path":"a","receipt_id":"00000000-0000-0000-0000-000000000000","expected_sha256":"b".repeat(64)})).is_err());
        assert!(validate("create_workspace_directory",&json!({"path":"a","approved":true})).is_err());
        assert!(validate("list_workspace_transactions",&json!({"limit":33})).is_err());
    }
}
