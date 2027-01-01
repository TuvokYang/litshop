//! Exact compiled-in deterministic ACP acceptance peer, independently
//! launched by the REAL SessionManager. This is not an AI provider. It has
//! no filesystem, network, terminal, tools, credentials or external paths.
//! Prompts are literal text echoed as actual ACP protocol messages.
use anyhow::{ensure, Result};
use serde_json::{json,Value};
use std::{io::{self,BufRead,BufReader,Read,Write},sync::mpsc,thread,time::{Duration,Instant}};
const ID:&str="litshop-synthetic-acp-session-v1";
const MAX_LINE:u64=64*1024;
fn emit(out:&mut impl Write,v:Value)->Result<()>{
    serde_json::to_writer(&mut *out,&v)?;out.write_all(b"\n")?;out.flush()?;Ok(())
}
fn result(out:&mut impl Write,id:Value,value:Value)->Result<()>{emit(out,json!({"jsonrpc":"2.0","id":id,"result":value}))}
fn chunk(out:&mut impl Write,text:&str)->Result<()>{
    emit(out,json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":ID,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}}))
}
struct Pending{id:Value,text:String,finish:Instant}
/// Internal child entry point. No user-supplied arguments are interpreted.
#[doc(hidden)]
pub fn run_synthetic_acp_peer()->Result<()>{run_peer(false)}
/// Separate acceptance peer; requires an actual ACP authenticate exchange
/// with an advertised agent-handled synthetic method. No real auth service.
#[doc(hidden)]
pub fn run_synthetic_acp_auth_peer()->Result<()>{run_peer(true)}
fn run_peer(require_auth:bool)->Result<()>{
    let (tx,rx)=mpsc::sync_channel::<Result<Value>>(8);
    thread::Builder::new().name("synthetic-acp-reader".into()).spawn(move||{
        let stdin=io::stdin();let mut input=BufReader::new(stdin.lock());
        loop{
            let mut line=Vec::new();
            let read=(&mut input).take(MAX_LINE+1).read_until(b'\n',&mut line);
            match read{
                Ok(0)=>break,
                Ok(n) if n as u64<=MAX_LINE&&line.last()==Some(&b'\n')=>{
                    let message=serde_json::from_slice(&line).map_err(Into::into);
                    if tx.send(message).is_err(){break}
                },
                _=>{let _=tx.send(Err(anyhow::anyhow!("synthetic ACP input exceeded bounds")));break}
            }
        }
    })?;
    let stdout=io::stdout();let mut out=stdout.lock();
    let mut initialized=false;let mut attached=false;let mut authenticated=!require_auth;let mut pending:Option<Pending>=None;
    loop{
        if pending.as_ref().is_some_and(|p|Instant::now()>=p.finish){
            let p=pending.take().unwrap();chunk(&mut out,&p.text)?;
            result(&mut out,p.id,json!({"stopReason":"end_turn"}))?;
        }
        let wait=pending.as_ref().map_or(Duration::from_millis(100),|p|p.finish.saturating_duration_since(Instant::now()).min(Duration::from_millis(100)));
        let v=match rx.recv_timeout(wait){Ok(v)=>v?,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(mpsc::RecvTimeoutError::Disconnected)=>return Ok(())};
        ensure!(v["jsonrpc"]=="2.0","synthetic ACP invalid version");
        let method=v["method"].as_str().unwrap_or("");
        let id=v.get("id").cloned();
        match method{
            "initialize" if !initialized&&id.is_some()=>{
                ensure!(v["params"]["protocolVersion"]==1,"synthetic ACP protocol version");
                initialized=true;
                let methods=if require_auth{json!([{"id":"fixture-native-auth-method","name":"Synthetic owner authentication","type":"agent"},{"id":"never-run-terminal-method","name":"Unsupported synthetic terminal","type":"terminal"}])}else{json!([])};
                result(&mut out,id.unwrap(),json!({"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}}},"authMethods":methods,"agentInfo":{"name":"litshop-synthetic-peer","version":"1"}}))?;
            },
            "authenticate" if require_auth&&initialized&&!attached&&!authenticated&&id.is_some()=>{
                ensure!(v["params"]["methodId"]=="fixture-native-auth-method","Unexpected synthetic auth method");
                authenticated=true;result(&mut out,id.unwrap(),json!({}))?;
            },
            "session/new" if initialized&&!attached&&id.is_some()=>{
                ensure!(v["params"].get("mcpServers").and_then(Value::as_array).is_none_or(|a|a.is_empty()),"synthetic peer refuses MCP");
                if !authenticated{
                    emit(&mut out,json!({"jsonrpc":"2.0","id":id.unwrap(),"error":{"code":-32000,"message":"Synthetic agent authentication required"}}))?;
                    continue;
                }
                attached=true;result(&mut out,id.unwrap(),json!({"sessionId":ID}))?;
            },
            "session/prompt" if attached&&pending.is_none()&&id.is_some()=>{
                ensure!(v["params"]["sessionId"]==ID,"synthetic ACP wrong session");
                let blocks=v["params"]["prompt"].as_array().ok_or_else(||anyhow::anyhow!("synthetic prompt requires text"))?;
                ensure!(blocks.len()==1&&blocks[0]["type"]=="text","synthetic peer accepts literal text only");
                let text=blocks[0]["text"].as_str().ok_or_else(||anyhow::anyhow!("synthetic text missing"))?;
                ensure!(!text.trim().is_empty()&&text.len()<=4096,"synthetic prompt bound");
                chunk(&mut out,"[Synthetic ACP fixture] ")?;
                // Always leaves an actual in-flight protocol turn available
                // for stop and stream observation; no text is executed.
                pending=Some(Pending{id:id.unwrap(),text:text.to_owned(),finish:Instant::now()+Duration::from_millis(1000)});
            },
            "session/cancel" if attached=>{
                ensure!(v["params"]["sessionId"]==ID,"synthetic ACP wrong cancel session");
                if let Some(p)=pending.take(){result(&mut out,p.id,json!({"stopReason":"cancelled"}))?;}
            },
            "session/close" if attached=>{
                if let Some(p)=pending.take(){result(&mut out,p.id,json!({"stopReason":"cancelled"}))?;}
                if let Some(id)=id{result(&mut out,id,json!({}))?;}
                return Ok(());
            },
            _=>{if let Some(id)=id{emit(&mut out,json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Synthetic ACP method unavailable"}}))?;}else{anyhow::bail!("synthetic ACP unsupported notification");}}
        }
    }
}
