//! One closed wire contract shared by ACP native, XML and the actual provider.
//! This is a literal bounded text locator, never an FTS expression or path.
use anyhow::{ensure,Context,Result};
use serde_json::Value;
pub const TOOL:&str="find_attachment_text";
pub const MAX_QUERY:usize=256;
pub const MIN_SCAN:u32=256;
pub const MAX_SCAN:u32=65024;
pub const MAX_CONTEXT:u32=256;
pub const MAX_MATCHES:u32=16;
pub const DEFAULT_SCAN:u32=32768;
pub const DEFAULT_CONTEXT:u32=96;
pub const DEFAULT_LIMIT:u32=8;
pub const KEYS:&[&str]=&["id","expected_revision","attachment_id","version","sha256","segment","query","offset","scan_bytes","context_bytes","limit"];
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct FindAttachmentTextArgs{pub id:String,pub expected_revision:u64,pub attachment_id:String,pub version:u64,pub sha256:String,pub segment:Option<u64>,pub query:String,pub offset:u64,pub scan_bytes:u32,pub context_bytes:u32,pub limit:u32}
impl FindAttachmentTextArgs{
    /// Extra verified lookahead for a match crossing the scan boundary and
    /// its right context. Only match starts before scan_bytes count as scanned.
    pub fn fetch_length(&self)->u32{self.scan_bytes+(self.query.len() as u32).saturating_sub(1)+self.context_bytes}
}
fn id(v:&Value)->Result<String>{let s=v.as_str().context("canonical source UUID required")?;ensure!(uuid::Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s),"invalid source UUID");Ok(s.into())}
fn positive(v:&Value)->Result<u64>{v.as_u64().filter(|n|*n>0).context("source revision or version required")}
fn optional_u32(args:&Value,key:&str,min:u32,max:u32,default:u32)->Result<u32>{match args.get(key){None=>Ok(default),Some(v)=>{let n=v.as_u64().context("invalid bounded search integer")?;ensure!(n>=u64::from(min)&&n<=u64::from(max),"search integer outside bounds");Ok(n as u32)}}}
pub fn parse(args:&Value)->Result<FindAttachmentTextArgs>{
    let obj=args.as_object().context("search argument object required")?;ensure!(obj.len()<=KEYS.len()&&obj.keys().all(|k|KEYS.contains(&k.as_str()))&&serde_json::to_vec(args)?.len()<=4096,"unknown or oversized evidence search arguments");
    let id=id(&args["id"])?;let attachment_id=self::id(&args["attachment_id"])?;
    let sha256=args["sha256"].as_str().context("exact attachment SHA required")?;ensure!(sha256.len()==64&&sha256.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid attachment SHA");
    let query=args["query"].as_str().context("literal query required")?;ensure!(!query.trim().is_empty()&&query.len()<=MAX_QUERY&&!query.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\t')),"invalid literal query");
    let segment=args.get("segment").map(|v|{let n=positive(v)?;ensure!(n<=u64::from(u32::MAX),"segment ordinal outside bounds");Ok(n)}).transpose()?;
    let v=FindAttachmentTextArgs{id,expected_revision:positive(&args["expected_revision"])?,attachment_id,version:positive(&args["version"])?,sha256:sha256.into(),segment,query:query.into(),offset:args["offset"].as_u64().context("UTF-8 start offset required")?,scan_bytes:optional_u32(args,"scan_bytes",MIN_SCAN,MAX_SCAN,DEFAULT_SCAN)?,context_bytes:optional_u32(args,"context_bytes",0,MAX_CONTEXT,DEFAULT_CONTEXT)?,limit:optional_u32(args,"limit",1,MAX_MATCHES,DEFAULT_LIMIT)?};
    ensure!(v.fetch_length()<=65536&&v.offset.checked_add(u64::from(v.fetch_length())).is_some(),"search range overflow");Ok(v)
}
#[cfg(test)]mod tests{use super::*;use serde_json::json;
    fn valid()->Value{json!({"id":"6f07d7a0-1ca4-40bf-9ad0-349029ceb592","expected_revision":1,"attachment_id":"7abca11d-2189-4e2a-a311-4616294efa29","version":1,"sha256":"a".repeat(64),"query":"α","offset":0})}
    #[test]fn strict_shared_bounds(){let v=parse(&valid()).unwrap();assert_eq!(v.fetch_length(),DEFAULT_SCAN+1+DEFAULT_CONTEXT);let mut a=valid();a["scan_bytes"]=json!(MAX_SCAN);a["context_bytes"]=json!(MAX_CONTEXT);a["query"]=json!("a".repeat(MAX_QUERY));assert_eq!(parse(&a).unwrap().fetch_length(),65535);
        for(k,v)in [("path",json!("/tmp/x")),("query",json!("\0")),("query",json!("   ")),("segment",json!(null)),("segment",json!(0)),("limit",json!(17)),("scan_bytes",json!(255)),("context_bytes",json!(257)),("offset",json!(u64::MAX)),("id",json!("00000000-0000-0000-0000-000000000000"))]{let mut a=valid();a[k]=v;assert!(parse(&a).is_err(),"accepted {k}");}
    }
}
