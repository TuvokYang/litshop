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
        "inspect_workspace_cleanup_candidate"=>&["path"],
        "list_workspace_transactions"=>&["after","limit"],
        "verify_workspace_artifact"=>&["receipt_id","path","expected_sha256","expected_previous_sha256"],
        "restore_workspace_file"=>&["receipt_id","path","expected_sha256"],
        _=>return None,
    })
}

/// Cross-platform lexical contract, also used by the local filesystem backend.
/// Never resolves a path or grants authority: callers must still check the
/// reviewed root identity, links, mounts and handle-relative filesystem access.
pub fn validate_workspace_relative_path(path:&str)->Result<()> {
    crate::sensitive_locator::reject_sensitive_locator(path)?;
    validate_workspace_path_shape(path)
}
/// Metadata-only compatibility validator. It does not authorize a path to be
/// opened, enumerated, or transferred: use validate_workspace_relative_path
/// for all actual tool/storage paths. Older archive exclusion names can be
/// verified structurally and omitted without exposing their original text.
pub fn validate_workspace_path_shape(path:&str)->Result<()> {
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
    Ok(())
}
/// Conservative temporary candidate policy. A name is only a candidate, not
/// proof of disposability. The host must never recurse or scan other roots.
/// Both transport and local provider repeat this lexical boundary.
pub fn validate_workspace_cleanup_path(path:&str)->Result<()>{
    validate_workspace_relative_path(path)?;
    let (dir,remainder)=path.split_once('/').context("cleanup requires an explicitly named temporary file")?;
    ensure!(dir=="tmp"&&!remainder.split('/').any(|part|part.starts_with('.')),
        "cleanup candidate must be inside the workspace temporary directory");
    // No filename suffix proves an item obsolete. An explicitly named .log,
    // .json, binary or other ordinary child of tmp is only a candidate.
    Ok(())
}

fn portable_path(value:&Value)->Result<&str>{
    let path=value.as_str().context("workspace path must be text")?;
    validate_workspace_relative_path(path)?;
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
        "inspect_workspace_cleanup_candidate"=>{
            validate_workspace_cleanup_path(portable_path(args.get("path").context("cleanup candidate path required")?)?)?;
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

// Successful tool data crosses a separate trust boundary from validated call
// arguments. Reject unexpected metadata, never sanitize it into a different
// claimed receipt. The actual file bytes in "data" are owner-reviewed evidence
// and must remain exact, even when their contents mention absolute paths.
fn closed_object(value:&Value,fields:&[&str])->Result<()>{
    let obj=value.as_object().context("invalid workspace result shape")?;
    ensure!(obj.len()==fields.len()&&fields.iter().all(|k|obj.contains_key(*k)),
        "unexpected workspace result metadata");
    Ok(())
}
fn uint(value:&Value)->Result<()>{
    ensure!(value.as_u64().is_some(),"invalid workspace numeric metadata");Ok(())
}
fn boolean(value:&Value)->Result<()>{
    ensure!(value.as_bool().is_some(),"invalid workspace flag metadata");Ok(())
}
fn nullable(value:&Value,check:impl FnOnce(&Value)->Result<()>)->Result<()>{
    if value.is_null(){Ok(())}else{check(value)}
}
fn one_of(value:&Value,allowed:&[&str])->Result<()>{
    ensure!(value.as_str().is_some_and(|s|allowed.contains(&s)),"invalid workspace result enum");Ok(())
}
fn receipt(value:&Value,project:&Value)->Result<()>{
    closed_object(value,&["id","project_id","kind","target","before_sha256","after_sha256","restore_of","source_was_pending"])?;
    canonical_uuid(&value["id"])?;
    ensure!(&value["project_id"]==project,"workspace receipt project mismatch");
    one_of(&value["kind"],&["create","replace","delete","restore","create_directory"])?;
    portable_path(&value["target"])?;
    nullable(&value["before_sha256"],|v|exact_sha(v,false))?;
    nullable(&value["after_sha256"],|v|exact_sha(v,false))?;
    nullable(&value["restore_of"],canonical_uuid)?;
    boolean(&value["source_was_pending"])
}
fn exact_target(value:&Value,args:&Value)->Result<()>{
    portable_path(value)?;
    ensure!(value==&args["path"],"workspace result target differs from approved request");Ok(())
}
fn listed_target(value:&Value,args:&Value)->Result<()>{
    let path=portable_path(value)?;
    ensure!(path.rsplit_once('/').map(|(parent,_)|parent).unwrap_or("")==
        args["directory"].as_str().unwrap_or(""),"workspace result is outside requested directory");Ok(())
}
/// Validate all structured workspace result fields before they enter a
/// provider reply, an XML disclosure review or an artifact card. This is not a
/// scientific correctness/commit proof: the local guarded backend owns truth.
/// Reject rather than redact a malformed result so no misleading/replayable
/// receipt is constructed after a possibly successful mutation.
pub(crate) fn validate_result(name:&str,args:&Value,value:&Value)->Result<()>{
    validate_result_scoped(name,args,value,None)
}
/// Independent workspace identity comes only from the host's launch binding,
/// never from the model's request or the returned JSON. Existing low-level
/// mutation receipts retain their historical project_id field (owner UUID).
pub(crate) fn validate_independent_result(name:&str,args:&Value,value:&Value,chat_id:&str)->Result<()>{
    validate_result_scoped(name,args,value,Some(chat_id))
}
fn validate_result_scoped(name:&str,args:&Value,value:&Value,chat:Option<&str>)->Result<()>{
    let extra:&[&str]=match name{
        "list_workspace"=>&["entries","truncated","skipped_unsafe","next_after"],
        "read_workspace_file"=>&["path","offset","total_bytes","sha256","encoding","data","next_offset"],
        "verify_workspace_artifact"=>&["receipt_id","kind","path","committed_receipt_verified","current_sha256",
            "current_bytes","current_digest_verified","previous_sha256","previous_bytes","previous_digest_verified",
            "restore_lineage_verified","execution_verified","scientific_validity_verified"],
        "list_workspace_transactions"=>&["entries","truncated","skipped_invalid","next_after"],
        "inspect_workspace_cleanup_candidate"=>&["path","size","sha256","disposable_proven","frees_disk_space"],
        "write_workspace_file"|"create_workspace_directory"|"delete_workspace_file"|"restore_workspace_file"=>&["receipt","committed"],
        _=>bail!("unknown workspace result"),
    };
    let mut fields=if chat.is_some(){vec!["chat_id","source","data_is_untrusted"]}
        else{vec!["project_id","generation","source","data_is_untrusted"]};
    fields.extend_from_slice(extra);closed_object(value,&fields)?;
    let identity=if let Some(chat_id)=chat{
        ensure!(value["source"]=="reviewed_chat_workspace"&&value["data_is_untrusted"]==true
            &&value["chat_id"]==chat_id,"invalid independent workspace result scope");
        &value["chat_id"]
    }else{
        ensure!(value["source"]=="reviewed_study_workspace"&&value["data_is_untrusted"]==true
            &&value["generation"].as_u64().is_some_and(|g|g>0),"invalid workspace result scope");
        &value["project_id"]
    };
    canonical_uuid(identity)?;
    match name{
        "list_workspace"=>{
            let entries=value["entries"].as_array().context("invalid workspace entries")?;
            ensure!(entries.len()<=MAX_PAGE as usize,"workspace result page exceeds bound");
            for entry in entries{
                closed_object(entry,&["path","kind","size"])?;listed_target(&entry["path"],args)?;
                one_of(&entry["kind"],&["file","directory"])?;
                nullable(&entry["size"],uint)?;
            }
            boolean(&value["truncated"])?;uint(&value["skipped_unsafe"])?;
            nullable(&value["next_after"],|v|listed_target(v,args))?;
        }
        "read_workspace_file"=>{
            exact_target(&value["path"],args)?;uint(&value["offset"])?;uint(&value["total_bytes"])?;
            exact_sha(&value["sha256"],false)?;encoding(&value["encoding"])?;
            ensure!(value["encoding"]==args.get("encoding").cloned().unwrap_or_else(||Value::String("base64".into()))
                &&value["data"].as_str().is_some(),"invalid workspace content metadata");
            nullable(&value["next_offset"],uint)?;
        }
        "inspect_workspace_cleanup_candidate"=>{
            exact_target(&value["path"],args)?;
            validate_workspace_cleanup_path(portable_path(&value["path"])?)?;
            ensure!(value["size"].as_u64().is_some_and(|n|n<=MAX_FILE_BYTES),"cleanup size exceeds bound");
            exact_sha(&value["sha256"],false)?;
            ensure!(value["disposable_proven"]==false&&value["frees_disk_space"]==false,"invalid cleanup claim");
        }
        "verify_workspace_artifact"=>{
            exact_target(&value["path"],args)?;canonical_uuid(&value["receipt_id"])?;
            ensure!(value["receipt_id"]==args["receipt_id"],"workspace result receipt mismatch");
            one_of(&value["kind"],&["create","replace","restore"])?;
            exact_sha(&value["current_sha256"],false)?;uint(&value["current_bytes"])?;
            nullable(&value["previous_sha256"],|v|exact_sha(v,false))?;
            nullable(&value["previous_bytes"],uint)?;
            for flag in ["committed_receipt_verified","current_digest_verified","previous_digest_verified",
                "restore_lineage_verified","execution_verified","scientific_validity_verified"]{boolean(&value[flag])?;}
        }
        "list_workspace_transactions"=>{
            let entries=value["entries"].as_array().context("invalid workspace transactions")?;
            ensure!(entries.len()<=MAX_PAGE as usize,"workspace result page exceeds bound");
            for entry in entries{
                closed_object(entry,&["receipt","committed","retained_content"])?;
                receipt(&entry["receipt"],identity)?;
                boolean(&entry["committed"])?;boolean(&entry["retained_content"])?;
            }
            boolean(&value["truncated"])?;uint(&value["skipped_invalid"])?;
            nullable(&value["next_after"],canonical_uuid)?;
        }
        _=>{
            receipt(&value["receipt"],identity)?;
            exact_target(&value["receipt"]["target"],args)?;
            ensure!(value["committed"]==true,"invalid workspace commit metadata");
            let kinds:&[&str]=match name{"write_workspace_file"=>&["create","replace"],
                "create_workspace_directory"=>&["create_directory"],"delete_workspace_file"=>&["delete"],
                "restore_workspace_file"=>&["restore"],_=>unreachable!()};
            one_of(&value["receipt"]["kind"],kinds)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    const PROJECT:&str="00000000-0000-4000-a000-000000000001";
    const RECEIPT:&str="00000000-0000-4000-a000-000000000002";
    fn scoped(mut value:Value)->Value{
        value["project_id"]=json!(PROJECT);value["generation"]=json!(1);
        value["source"]=json!("reviewed_study_workspace");value["data_is_untrusted"]=json!(true);value
    }
    #[test]
    fn independent_workspace_wire_cannot_impersonate_study_or_other_chat(){
        let args=json!({"path":"notes.txt","encoding":"utf8"});
        let mut independent=json!({"chat_id":PROJECT,"source":"reviewed_chat_workspace","data_is_untrusted":true,
            "path":"notes.txt","offset":0,"total_bytes":1,"sha256":"a".repeat(64),"encoding":"utf8","data":"x","next_offset":null});
        assert!(validate_independent_result("read_workspace_file",&args,&independent,PROJECT).is_ok());
        assert!(validate_result("read_workspace_file",&args,&independent).is_err());
        assert!(validate_independent_result("read_workspace_file",&args,&independent,RECEIPT).is_err());
        independent["project_id"]=json!(PROJECT);
        assert!(validate_independent_result("read_workspace_file",&args,&independent,PROJECT).is_err());
        let mut write=json!({"chat_id":PROJECT,"source":"reviewed_chat_workspace","data_is_untrusted":true,
            "receipt":{"project_id":PROJECT,"id":RECEIPT,"kind":"create","target":"notes.txt","before_sha256":null,"after_sha256":"a".repeat(64),"restore_of":null,"source_was_pending":false},"committed":true});
        assert!(validate_independent_result("write_workspace_file",&json!({"path":"notes.txt"}),&write,PROJECT).is_ok());
        write["receipt"]["project_id"]=json!(RECEIPT);
        assert!(validate_independent_result("write_workspace_file",&json!({"path":"notes.txt"}),&write,PROJECT).is_err());
    }
    #[test]
    fn temporary_candidate_wire_enforces_exact_tmp_relative_path_and_no_cleanup_claim(){
        let name="inspect_workspace_cleanup_candidate";
        assert_eq!(crate::agent_profiles::permission_class(name),Some(crate::agent_profiles::PermissionClass::ScopedRead));
        for path in ["tmp/run-1/output.log","tmp/stage.json","tmp/file","tmp/数据.bin"]{
            assert!(validate(name,&json!({"path":path})).is_ok());
        }
        for path in ["tmp","TMP/item","temp/item","cache/item","project.txt","tmp/.secret","tmp/../project.txt","/tmp/item","C:/tmp/item","tmp/dir/../item","tmp//item","tmp/dir\\foo","tmp/CON.txt"]{
            assert!(validate(name,&json!({"path":path})).is_err(),"{path}");
        }
        assert!(validate(name,&json!({"path":"tmp/item","approved":true})).is_err());
        let args=json!({"path":"tmp/result.log"});
        let good=scoped(json!({"path":"tmp/result.log","size":3,"sha256":"a".repeat(64),"disposable_proven":false,"frees_disk_space":false}));
        assert!(validate_result(name,&args,&good).is_ok());
        let mut bad=good.clone();bad["path"]=json!("/outside");
        assert!(validate_result(name,&args,&bad).is_err());
        let mut bad=good.clone();bad["disposable_proven"]=json!(true);
        assert!(validate_result(name,&args,&bad).is_err());
        let mut bad=good.clone();bad["frees_disk_space"]=json!(true);
        assert!(validate_result(name,&args,&bad).is_err());
        let mut bad=good.clone();bad["data"]=json!("contents");
        assert!(validate_result(name,&args,&bad).is_err());
    }
    #[test]
    fn workspace_result_paths_are_relative_and_exact_not_raw_evidence_rewritten(){
        let args=json!({"path":"数据/分析.txt","encoding":"utf8"});
        let evidence=r"Preserve source evidence: /home/example/raw.csv, C:\private\raw.csv, \\server\data";
        let good=scoped(json!({"path":args["path"],"offset":0,"total_bytes":evidence.len(),"sha256":"a".repeat(64),
            "encoding":"utf8","data":evidence,"next_offset":null}));
        assert!(validate_result("read_workspace_file",&args,&good).is_ok());
        let call=crate::research_xml::XmlToolCall{name:"read_workspace_file".into(),id:"proof".into(),arguments:args.clone()};
        let wire=crate::research_xml::encode_tool_result(&call,&good).unwrap();
        assert!(wire.contains("/home/example/raw.csv"));
        assert_eq!(good["data"],evidence);
        for target in ["/private/absolute","C:/absolute",r"C:\private\absolute",r"\\server\share",
            r"dir/child\mixed","C:relative","//server/share","../absolute","a/../b","a/./b","a//b","a/CON.txt","a/name.","other/safe.txt"]{
            let mut invalid=good.clone();invalid["path"]=json!(target);
            assert!(validate_result("read_workspace_file",&args,&invalid).is_err());
            let err=crate::research_xml::encode_tool_result(&call,&invalid).unwrap_err().to_string();
            assert!(!err.contains(target),"error disclosed invalid target");
        }
        let mut invalid=good.clone();invalid["workspace_root"]=json!("/private/absolute");
        assert!(crate::research_xml::encode_tool_result(&call,&invalid).is_err());
    }
    #[test]
    fn workspace_result_lists_receipts_and_cursors_require_closed_metadata(){
        let args=json!({"directory":"数据"});
        let good=scoped(json!({"entries":[{"path":"数据/a.txt","kind":"file","size":1}],
            "truncated":true,"skipped_unsafe":0,"next_after":"数据/a.txt"}));
        assert!(validate_result("list_workspace",&args,&good).is_ok());
        for field in ["entries","next_after"]{
            let mut bad=good.clone();
            if field=="entries"{bad["entries"][0]["path"]=json!("/private/root");}else{bad["next_after"]=json!("/private/root");}
            assert!(validate_result("list_workspace",&args,&bad).is_err());
        }
        let mut bad=good.clone();bad["entries"][0]["path"]=json!("other/a.txt");
        assert!(validate_result("list_workspace",&args,&bad).is_err());
        let mut bad=good.clone();bad["entries"][0]["full_path"]=json!("/private/root");
        assert!(validate_result("list_workspace",&args,&bad).is_err());
        let receipt=json!({"id":RECEIPT,"project_id":PROJECT,"kind":"create","target":"数据/a.txt",
            "before_sha256":null,"after_sha256":"a".repeat(64),"restore_of":null,"source_was_pending":false});
        let args=json!({"path":"数据/a.txt"});
        let committed=scoped(json!({"receipt":receipt,"committed":true}));
        assert!(validate_result("write_workspace_file",&args,&committed).is_ok());
        let artifact=crate::acp::WorkspaceArtifactReceipt::from_committed_result("write_workspace_file",&committed).unwrap();
        assert_eq!(artifact.path,"数据/a.txt");
        for bad in ["/private/root","C:root",r"\\host\share","a/CON.txt","a/trailing."]{
            let mut value=committed.clone();value["receipt"]["target"]=json!(bad);
            assert!(validate_result("write_workspace_file",&args,&value).is_err());
            assert!(crate::acp::WorkspaceArtifactReceipt::from_committed_result("write_workspace_file",&value).is_none());
        }
        let transactions=scoped(json!({"entries":[{"receipt":receipt,"committed":true,"retained_content":false}],
            "truncated":false,"skipped_invalid":0,"next_after":null}));
        assert!(validate_result("list_workspace_transactions",&json!({}),&transactions).is_ok());
        let mut value=transactions.clone();value["entries"][0]["receipt"]["target"]=json!("/private/root");
        assert!(validate_result("list_workspace_transactions",&json!({}),&value).is_err());
        let mut value=transactions;value["entries"][0]["receipt"]["storage"]=json!("/private/root");
        assert!(validate_result("list_workspace_transactions",&json!({}),&value).is_err());
    }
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
    fn sensitive_wire_returns_only_broker_routing_signal(){
        use crate::sensitive_locator::DeniedSensitiveLocator;
        for path in [".env.example",".ssh/id_ed25519","nested/.ＡＷＳ/credentials","C:\\Users\\A\\.SSH\\config","safe.txt:secret"]{
            let error=validate("read_workspace_file",&json!({"path":path})).unwrap_err();
            assert!(error.downcast_ref::<DeniedSensitiveLocator>().is_some());
            assert!(!error.to_string().contains(path));
            let args=json!({"directory":"data"});
            let result=scoped(json!({"entries":[{"path":format!("data/{path}"),"kind":"file","size":1}],
                "truncated":false,"skipped_unsafe":0,"next_after":null}));
            assert!(validate_result("list_workspace",&args,&result).is_err());
        }
        for path in [".agents/tools/run/main.ts","src/credentials.rs","results/final.txt","data/tmp/result.csv"]{
            assert!(validate("read_workspace_file",&json!({"path":path})).is_ok());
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
