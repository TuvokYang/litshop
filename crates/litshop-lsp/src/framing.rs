//! LSP base framing: ASCII CRLF header, exact UTF-8 byte length, one
//! bounded strict JSON-RPC 2.0 message. No resynchronization after a bad
//! frame (a real stream owner must retire the connection).
use anyhow::{bail,ensure,Context,Result};
use serde::de::{self,DeserializeSeed,Deserializer,MapAccess,SeqAccess,Visitor};
use serde_json::{Map,Number,Value,json};
use std::{fmt,io::{Read,Write}};

pub const MAX_FRAME_BYTES:usize=8*1024*1024;
pub const MAX_HEADER_BYTES:usize=8192;
const MAX_JSON_NODES:usize=600_000;
const MAX_ID_BYTES:usize=256;
const MAX_METHOD_BYTES:usize=256;

struct StrictValue(Value);
struct StrictSeed<'a>{remaining:&'a mut usize}
impl<'de> DeserializeSeed<'de> for StrictSeed<'_>{
    type Value=StrictValue;
    fn deserialize<D:Deserializer<'de>>(self,d:D)->std::result::Result<Self::Value,D::Error>{
        if *self.remaining==0{return Err(de::Error::custom("LSP JSON node budget exceeded"));}
        *self.remaining-=1;
        struct V<'a>{remaining:&'a mut usize}
        impl<'de> Visitor<'de> for V<'_>{
            type Value=StrictValue;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("one strict JSON value")}
            fn visit_bool<E:de::Error>(self,v:bool)->std::result::Result<Self::Value,E>{Ok(StrictValue(Value::Bool(v)))}
            fn visit_i64<E:de::Error>(self,v:i64)->std::result::Result<Self::Value,E>{Ok(StrictValue(Value::Number(v.into())))}
            fn visit_u64<E:de::Error>(self,v:u64)->std::result::Result<Self::Value,E>{Ok(StrictValue(Value::Number(v.into())))}
            fn visit_f64<E:de::Error>(self,v:f64)->std::result::Result<Self::Value,E>{
                Ok(StrictValue(Value::Number(Number::from_f64(v).ok_or_else(||E::custom("Non-finite JSON number"))?)))
            }
            fn visit_str<E:de::Error>(self,v:&str)->std::result::Result<Self::Value,E>{Ok(StrictValue(Value::String(v.into())))}
            fn visit_string<E:de::Error>(self,v:String)->std::result::Result<Self::Value,E>{Ok(StrictValue(Value::String(v)))}
            fn visit_unit<E:de::Error>(self)->std::result::Result<Self::Value,E>{Ok(StrictValue(Value::Null))}
            fn visit_none<E:de::Error>(self)->std::result::Result<Self::Value,E>{Ok(StrictValue(Value::Null))}
            fn visit_seq<A:SeqAccess<'de>>(self,mut a:A)->std::result::Result<Self::Value,A::Error>{
                let mut values=Vec::new();
                while let Some(v)=a.next_element_seed(StrictSeed{remaining:&mut *self.remaining})?{
                    if values.len()>=MAX_JSON_NODES{return Err(de::Error::custom("LSP JSON array limit"));}
                    values.push(v.0);
                }Ok(StrictValue(Value::Array(values)))
            }
            fn visit_map<A:MapAccess<'de>>(self,mut a:A)->std::result::Result<Self::Value,A::Error>{
                let mut values=Map::new();
                while let Some(key)=a.next_key::<String>()?{
                    if key.len()>1024||values.len()>=MAX_JSON_NODES||values.contains_key(&key){
                        return Err(de::Error::custom("Duplicate or excessive LSP JSON object key"));
                    }
                    values.insert(key,a.next_value_seed(StrictSeed{remaining:&mut *self.remaining})?.0);
                }Ok(StrictValue(Value::Object(values)))
            }
        }
        d.deserialize_any(V{remaining:self.remaining})
    }
}
fn strict_json(body:&[u8])->Result<Value>{
    ensure!(!body.is_empty()&&body.len()<=MAX_FRAME_BYTES,"LSP body size outside limit");
    let text=std::str::from_utf8(body).context("LSP body is not UTF-8")?;
    let mut decoder=serde_json::Deserializer::from_str(text);
    // Shared seed enforces the total nested budget *before* constructing
    // each node; compact hostile JSON cannot first allocate an arbitrary
    // tree and only then be rejected by a post-parse traversal.
    let mut remaining=MAX_JSON_NODES;
    let value=StrictSeed{remaining:&mut remaining}.deserialize(&mut decoder).context("Invalid strict LSP JSON")?.0;
    decoder.end().context("Trailing LSP JSON")?;
    Ok(value)
}

#[derive(Clone,Debug,Eq,PartialEq,Ord,PartialOrd,Hash)]
pub enum RpcId{Number(i32),String(String)}
impl RpcId{
    fn parse(value:&Value)->Result<Self>{
        if let Some(n)=value.as_i64(){return Ok(Self::Number(i32::try_from(n).context("Invalid LSP request ID")?));}
        if let Some(s)=value.as_str(){
            ensure!(!s.is_empty()&&s.len()<=MAX_ID_BYTES&&!s.chars().any(char::is_control),"Invalid LSP string ID");
            return Ok(Self::String(s.into()));
        }bail!("Invalid LSP JSON-RPC ID")
    }
    pub fn to_value(&self)->Value{match self{Self::Number(n)=>json!(n),Self::String(s)=>json!(s)}}
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct RpcResponseError{pub code:i32,pub message:String}
#[derive(Debug,PartialEq)]
pub enum Message{
    Request{id:RpcId,method:String,params:Option<Value>},
    Notification{method:String,params:Option<Value>},
    Response{id:RpcId,result:std::result::Result<Value,RpcResponseError>},
}
fn valid_method(s:&str)->bool{!s.is_empty()&&s.len()<=MAX_METHOD_BYTES&&s.bytes().all(|b|b.is_ascii_graphic())}
fn bounded_error(value:&Value)->Result<RpcResponseError>{
    let obj=value.as_object().context("Invalid LSP response error")?;
    ensure!(obj.keys().all(|k|matches!(k.as_str(),"code"|"message"|"data")),"Invalid LSP response error fields");
    let code=obj.get("code").and_then(Value::as_i64).and_then(|c|i32::try_from(c).ok()).context("Invalid LSP error code")?;
    let message=obj.get("message").and_then(Value::as_str).context("Invalid LSP error message")?;
    ensure!(message.len()<=64*1024,"LSP error message exceeds bound");
    // Arbitrary response.error.data is deliberately not exposed as an
    // executable instruction or host permission.
    Ok(RpcResponseError{code,message:message.into()})
}
pub fn decode_message(value:Value)->Result<Message>{
    let mut obj=match value{Value::Object(obj)=>obj,_=>bail!("LSP requires one JSON-RPC object, no batches")};
    ensure!(obj.remove("jsonrpc").as_ref().and_then(Value::as_str)==Some("2.0"),"Invalid LSP JSON-RPC version");
    let id=obj.remove("id").as_ref().map(RpcId::parse).transpose()?;
    if let Some(method)=obj.remove("method"){
        let method=method.as_str().filter(|s|valid_method(s)).context("Invalid LSP method")?.to_owned();
        let params=obj.remove("params");
        ensure!(params.as_ref().is_none_or(|v|v.is_object()||v.is_array()),"Invalid LSP structured params");
        ensure!(obj.is_empty(),"Mixed or unknown LSP request/notification fields");
        Ok(if let Some(id)=id{Message::Request{id,method,params}}else{Message::Notification{method,params}})
    }else{
        let id=id.context("Missing LSP response ID")?;
        let result=obj.remove("result");let error=obj.remove("error");
        ensure!(obj.is_empty()&&result.is_some()!=error.is_some(),"Invalid LSP response envelope");
        Ok(Message::Response{id,result:if let Some(result)=result{Ok(result)}else{Err(bounded_error(&error.unwrap())?)}})
    }
}
fn content_length(header:&[u8])->Result<usize>{
    let header=std::str::from_utf8(header).context("LSP header is not ASCII")?;
    ensure!(header.ends_with("\r\n\r\n")&&header.bytes().all(|b|b.is_ascii()&&(b>=32&&b<127||matches!(b,b'\r'|b'\n'|b'\t'))),"Invalid LSP header");
    let mut length=None;let mut content_type=false;
    for line in header[..header.len()-4].split("\r\n"){
        let (name,value)=line.split_once(':').context("Invalid LSP header field")?;
        ensure!(!name.is_empty()&&name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'),"Invalid LSP header name");
        let value=value.trim_matches([' ','\t']);
        if name.eq_ignore_ascii_case("Content-Length"){
            ensure!(length.is_none()&&!value.is_empty()&&value.len()<=10&&value.bytes().all(|b|b.is_ascii_digit()),"Invalid or duplicate LSP Content-Length");
            let n=value.parse::<usize>().context("LSP Content-Length overflow")?;
            ensure!((1..=MAX_FRAME_BYTES).contains(&n),"LSP frame exceeds bound");length=Some(n);
        }else if name.eq_ignore_ascii_case("Content-Type"){
            ensure!(!content_type,"Duplicate LSP Content-Type");content_type=true;
            let mut parts=value.split(';');
            ensure!(parts.next().is_some_and(|v|v.trim().eq_ignore_ascii_case("application/vscode-jsonrpc")),"Unsupported LSP content type");
            if let Some(param)=parts.next(){
                let (key,charset)=param.trim().split_once('=').context("Invalid LSP charset")?;
                let charset=charset.trim();
                let charset=if let Some(q)=charset.strip_prefix('"'){q.strip_suffix('"').context("Invalid LSP charset quoting")?}else{charset};
                ensure!(key.trim().eq_ignore_ascii_case("charset")&&matches!(charset.to_ascii_lowercase().as_str(),"utf-8"|"utf8"),"Unsupported LSP charset");
            }
            ensure!(parts.next().is_none(),"Unknown LSP content type parameter");
        }else{bail!("Unknown LSP header field")}
    }
    length.context("Missing LSP Content-Length")
}
/// Clean EOF is only None before a new header. A partial header/body, a
/// malformed envelope or bad UTF-8 is a connection error, not a recoverable
/// search for a magic substring in possible untrusted payload.
pub fn read_frame(reader:&mut impl Read)->Result<Option<Message>>{
    let mut header=Vec::with_capacity(128);let mut next=[0u8;1];
    loop{
        match reader.read(&mut next){
            Ok(0) if header.is_empty()=>return Ok(None),
            Ok(0)=>bail!("Truncated LSP header"),
            Ok(_)=>header.push(next[0]),
            Err(e) if e.kind()==std::io::ErrorKind::Interrupted=>continue,
            Err(e)=>return Err(e.into()),
        }
        ensure!(header.len()<=MAX_HEADER_BYTES,"LSP header exceeds bound");
        if header.ends_with(b"\r\n\r\n"){break;}
    }
    let length=content_length(&header)?;
    let mut body=vec![0u8;length];
    reader.read_exact(&mut body).context("Truncated LSP body")?;
    Ok(Some(decode_message(strict_json(&body)?)?))
}
/// Serializes first so length is actual UTF-8 bytes, not Unicode characters.
pub fn write_frame(writer:&mut impl Write,value:&Value)->Result<()>{
    write_frame_guarded(writer,value,&||true)?;Ok(())
}
/// Validate and serialize the entire bounded frame before the final short
/// owner admission check. False writes no header/body and is not a transport
/// failure. Once admitted, finish that one frame without holding any owner
/// mailbox lock, even if a later edit/close occurs during the actual write.
pub(crate) fn write_frame_guarded(writer:&mut impl Write,value:&Value,current:&dyn Fn()->bool)->Result<bool>{
    // Outbound Value constructors share the same strict envelope shape.
    // If preparation itself rejects a now-superseded buffer, do not turn
    // the obsolete edit into a transport failure either.
    let prepared=(||->Result<(String,Vec<u8>)>{
        decode_message(value.clone())?;
        let body=serde_json::to_vec(value)?;
        ensure!((1..=MAX_FRAME_BYTES).contains(&body.len()),"Outgoing LSP frame exceeds bound");
        Ok((format!("Content-Length: {}\r\n\r\n",body.len()),body))
    })();
    if !current(){return Ok(false)}
    let (header,body)=prepared?;
    writer.write_all(header.as_bytes())?;
    writer.write_all(&body)?;writer.flush()?;Ok(true)
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::io::Cursor;
    fn raw(s:&[u8])->Vec<u8>{let mut v=format!("Content-Length: {}\r\n\r\n",s.len()).into_bytes();v.extend_from_slice(s);v}
    struct Fragmented<R>(R);
    impl<R:Read> Read for Fragmented<R>{fn read(&mut self,b:&mut[u8])->std::io::Result<usize>{let n=b.len().min(3);self.0.read(&mut b[..n])}}
    #[test]fn coalesced_fragmented_utf8_frames_and_eof()->Result<()>{
        let mut out=Vec::new();
        write_frame(&mut out,&json!({"jsonrpc":"2.0","method":"example","params":{"text":"中文😀"}}))?;
        write_frame(&mut out,&json!({"jsonrpc":"2.0","id":2,"result":null}))?;
        let mut r=Fragmented(Cursor::new(out));
        assert!(matches!(read_frame(&mut r)?,Some(Message::Notification{params:Some(v),..}) if v["text"]=="中文😀"));
        assert_eq!(read_frame(&mut r)?,Some(Message::Response{id:RpcId::Number(2),result:Ok(Value::Null)}));
        assert_eq!(read_frame(&mut r)?,None);Ok(())
    }
    #[test]fn shared_nested_json_budget_is_enforced_during_decode(){
        let mut body=String::from(r#"{"jsonrpc":"2.0","method":"nested","params":["#);
        for i in 0..MAX_JSON_NODES/2+1{
            if i>0{body.push(',');}body.push_str("[0]");
        }
        body.push_str("]}");
        assert!(body.len()<MAX_FRAME_BYTES);
        assert!(read_frame(&mut Cursor::new(raw(body.as_bytes()))).is_err());
    }
    #[test]fn rejects_ambiguous_json_and_bad_headers(){
        for body in [
            br#"{"jsonrpc":"2.0","id":1,"id":2,"result":null}"#.as_slice(),
            br#"{"jsonrpc":"2.0","method":"m","params":{"x":1,"x":2}}"#,
            br#"{"jsonrpc":"2.0","id":1,"result":null,"error":{"code":1,"message":"x"}}"#,
            br#"{"jsonrpc":"2.0","method":"m","result":null}"#,
            br#"{"jsonrpc":"1.0","id":1,"result":0}"#,
            br#"{"jsonrpc":"2.0","id":1.2,"result":0}"#,
            b"\xff",
            b"[]",
        ]{assert!(read_frame(&mut Cursor::new(raw(body))).is_err());}
        for header in [
            "Content-Length: 1\r\nContent-Length: 1\r\n\r\n",
            "Content-Length: 9999999999\r\n\r\n",
            "Content-Length: -1\r\n\r\n",
            "Content-Length: 10\r\n\r\n{}",
            "Content-Length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-16\r\n\r\n{}",
            "Content-Length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=\"utf-8\r\n\r\n{}",
            "Content-Length: 1\n\n",
        ]{assert!(read_frame(&mut Cursor::new(header.as_bytes())).is_err());}
        assert!(read_frame(&mut Cursor::new(vec![b'x';MAX_HEADER_BYTES+1])).is_err());
    }
}
