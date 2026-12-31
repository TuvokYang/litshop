//! PTC executable worker protocol. This component owns no process, file or
//! network handles, and cannot grant access. A host binds one broker to one
//! isolated worker, one compilation pin and one live task attempt. Never
//! attach a general agent stream to it.
use anyhow::{bail, ensure, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, io::{self, Write}, time::{Duration, Instant}};

pub const FRAME_BYTES: usize = 32 * 1024;
const TOTAL_BYTES: usize = 128 * 1024;
const MAX_CALLS: u8 = 8;
pub const TIME_LIMIT: Duration = Duration::from_secs(10);
const READS: &[&str] = &["get_item", "search_library", "get_citation_metadata",
    "list_item_children", "get_verified_excerpt", "get_study_project",
    "list_study_references", "get_study_reference", "get_study_task", "list_study_tasks"];

/// Incremental framing without waiting for a newline or allocating an
/// attacker-supplied length. The transport owner separately deadlines reads.
#[derive(Default)]
pub struct FrameDecoder { pending: Vec<u8>, failed: bool }
impl FrameDecoder {
    pub fn push(&mut self, byte: u8) -> Result<Option<Vec<u8>>> {
        ensure!(!self.failed, "closed PTC stream");
        if byte == b'\n' && !self.pending.is_empty() {
            return Ok(Some(std::mem::take(&mut self.pending)));
        }
        if byte == b'\n' || self.pending.len() == FRAME_BYTES {
            self.failed = true; bail!("invalid PTC frame");
        }
        self.pending.push(byte);
        Ok(None)
    }
    pub fn finish(&self) -> Result<()> {
        ensure!(!self.failed && self.pending.is_empty(), "incomplete PTC frame"); Ok(())
    }
}

#[derive(Deserialize)]
#[serde(tag="op", rename_all="snake_case", deny_unknown_fields)]
enum FromWorker {
    Call { seq: u8, name: String, args: Value },
    Done { seq: u8, data: Value },
    Fail { seq: u8 },
}
pub enum Action { Reply(Vec<u8>), Complete(Value) }

struct Limited(Vec<u8>, usize);
impl Write for Limited {
    fn write(&mut self, s: &[u8]) -> io::Result<usize> {
        if s.len() > self.1.saturating_sub(self.0.len()) { return Err(io::Error::other("PTC frame too large")); }
        self.0.extend_from_slice(s); Ok(s.len())
    }
    fn flush(&mut self)->io::Result<()> { Ok(()) }
}
fn encode(value: &Value, remaining: &mut usize) -> Result<Vec<u8>> {
    let mut dest = Limited(Vec::new(), FRAME_BYTES.min(*remaining));
    serde_json::to_writer(&mut dest, value)?;
    *remaining -= dest.0.len(); dest.0.push(b'\n'); Ok(dest.0)
}

/// Validate an immutable executable package's dependency declaration at
/// compilation as well as invocation. This checks only the fixed protocol
/// contract; it neither establishes that the host sandbox is available nor
/// supplies the actor-specific reviewed lease required by Broker::start.
pub fn validate_manifest_dependencies(manifest: &[String]) -> Result<()> {
    ensure!(manifest.len() <= MAX_CALLS as usize, "invalid PTC dependency declaration");
    let unique:BTreeSet<_>=manifest.iter().map(String::as_str).collect();
    ensure!(unique.len()==manifest.len() && unique.iter().all(|name|READS.contains(name)),
        "invalid PTC dependency declaration");
    Ok(())
}

/// Wire-level allowlist is an additional ceiling, not authentication.
/// 'leased' must be the current host's reviewed tool names, not a claim
/// made in the manifest. Invocation must still enter the guarded dispatcher.
pub struct Broker {
    allowed: BTreeSet<String>,
    next: u8,
    remaining: usize,
    end: Instant,
    closed: bool,
}
impl Broker {
    pub fn start(manifest: &[String], leased: &[String], input: &Value, now: Instant) -> Result<(Self,Vec<u8>)> {
        ensure!(input.is_object(), "invalid PTC request");
        validate_manifest_dependencies(manifest)?;
        let allowed:BTreeSet<_> = manifest.iter().cloned().collect();
        ensure!(allowed.iter().all(|n| leased.contains(n)), "PTC dependency unavailable");
        let mut remaining = TOTAL_BYTES;
        // Serialize by reference; never clone an unbounded input to build the envelope.
        let mut w = Limited(Vec::new(), FRAME_BYTES);
        #[derive(serde::Serialize)] struct Start<'a>{v:u8,op:&'a str,input:&'a Value}
        serde_json::to_writer(&mut w,&Start{v:1,op:"run",input})?;
        remaining -= w.0.len(); w.0.push(b'\n');
        Ok((Self{allowed,next:1,remaining,end:now+TIME_LIMIT,closed:false},w.0))
    }
    pub fn deadline(&self)->Instant {self.end}
    /// No waiting or spawning. Requires complete bounded frame. Host kills
    /// worker on any error, deadline or cancellation, even while stdout is silent.
    pub fn accept(&mut self, frame:&[u8], alive:&dyn Fn()->bool,
        mut dispatch:impl FnMut(&str,&Value)->Result<Value>)->Result<Action> {
        ensure!(!self.closed,"closed PTC invocation");
        self.closed=true; // Deny retries after malformed, denied or terminal frames.
        let live=||Instant::now()<self.end && alive();
        ensure!(live(),"PTC invocation expired");
        ensure!(!frame.is_empty() && frame.len() <= FRAME_BYTES && frame.len()<=self.remaining, "PTC frame budget exceeded");
        self.remaining-=frame.len();
        let data=crate::strict_json::decode(frame,crate::strict_json::JsonPolicy::Acp)
            .map_err(|_|anyhow::anyhow!("invalid PTC JSON"))?;
        let event:FromWorker=serde_json::from_value(data).map_err(|_|anyhow::anyhow!("invalid PTC event"))?;
        match event {
            FromWorker::Call{seq,name,args}=>{
                ensure!(seq==self.next && seq<=MAX_CALLS && self.allowed.contains(&name) && args.is_object(), "PTC call denied");
                ensure!(live(),"PTC invocation expired");
                let result=dispatch(&name,&args).map_err(|_|anyhow::anyhow!("PTC dependency refused"))?;
                ensure!(live(),"PTC invocation expired");
                // Sender remains untrusted. No more writes after a denied result.
                let mut envelope=serde_json::Map::new();
                envelope.insert("op".into(),json!("result")); envelope.insert("seq".into(),json!(seq)); envelope.insert("data".into(),result);
                let bytes=encode(&Value::Object(envelope),&mut self.remaining)?;
                self.next+=1; self.closed=false; Ok(Action::Reply(bytes))
            }
            FromWorker::Done{seq,data}=>{
                ensure!(seq==self.next && live(),"invalid PTC completion");
                Ok(Action::Complete(json!({"data_is_untrusted":true,"data":data})))
            }
            FromWorker::Fail{seq}=>{ensure!(seq==self.next,"invalid PTC failure");bail!("PTC worker failed")}
        }
    }
}

/// Compare the frozen exact code and compiled-artifact identity, not the mutable path.
pub fn verify_artifact(bytes:&[u8],version:&str,pin:&str,expected_bytes_digest:&str)->Result<()> {
    use sha2::{Digest,Sha256};
    let valid=|d:&str|d.len()==64 && d.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b));
    ensure!(valid(pin) && version==pin && valid(expected_bytes_digest) && !bytes.is_empty() && bytes.len()<=1024*1024, "invalid PTC artifact pin");
    ensure!(format!("{:x}",Sha256::digest(bytes))==expected_bytes_digest,"changed PTC artifact"); Ok(())
}

/// Drive pipes already returned by a *trusted OS containment backend*.
/// No process is created here. kill_tree must be idempotent, terminate the
/// whole sandbox and wake blocked pipe IO. Not an isolation proof. Rejected
/// frames kill the peer; a silent or non-reading peer is also terminated.
/// Host dispatch must be cancellation-aware if it can block.
pub fn serve_io(
    broker: &mut Broker,
    opening: &[u8],
    stdout: impl std::io::Read,
    mut stdin: impl Write,
    alive: &(dyn Fn() -> bool + Sync),
    kill_tree: &(dyn Fn() + Sync),
    mut dispatch: impl FnMut(&str, &Value) -> Result<Value>,
) -> Result<Value> {
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::thread;
    let end=broker.deadline();
    let live=||Instant::now()<end && alive();
    let mut buf=BufReader::with_capacity(4096,stdout);
    // Disconnecting this channel on all paths (including unwinding)
    // tells the watchdog to kill the process tree before scope teardown.
    thread::scope(|scope| {
        let (stop,signal)=channel::<()>();
        scope.spawn(move ||{
            while live() {
                match signal.recv_timeout(Duration::from_millis(16)) {
                    Err(RecvTimeoutError::Timeout)=>{},
                    _=>break,
                }
            }
            kill_tree();
        });
        let outcome=(||{
            ensure!(live(),"PTC invocation expired");
            stdin.write_all(opening)?; stdin.flush()?;
            let mut decoder=FrameDecoder::default();
            loop {
                ensure!(live(),"PTC invocation expired");
                let bytes=buf.fill_buf()?;
                ensure!(!bytes.is_empty(),"PTC worker disconnected");
                let mut count=0;
                let mut frame=None;
                for &b in bytes {
                    count+=1;
                    if let Some(v)=decoder.push(b)? {frame=Some(v);break;}
                }
                buf.consume(count);
                if let Some(frame)=frame {
                    match broker.accept(&frame,alive,&mut dispatch)? {
                        Action::Reply(v)=>{stdin.write_all(&v)?;stdin.flush()?;}
                        Action::Complete(v)=>{ensure!(live(),"PTC invocation expired"); return Ok(v);}
                    }
                }
            }
        })();
        drop(stop); outcome
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    fn broker(allowed:bool)->(Broker,Vec<u8>){
        let deps=if allowed {vec!["get_item".to_owned()]} else {vec![]};
        Broker::start(&deps,&deps,&json!({"q":"x"}),Instant::now()).unwrap()
    }
    #[test]
    fn actual_host_io_has_ordered_typed_round_trip_and_cleanup(){
        let (mut broker,first)=broker(true);
        let peer=b"{\"op\":\"call\",\"seq\":1,\"name\":\"get_item\",\"args\":{\"key\":\"A\"}}\n{\"op\":\"done\",\"seq\":2,\"data\":5.25}\n";
        let killed=AtomicBool::new(false);let mut wrote=Vec::new();let mut called=0;
        let value=serve_io(&mut broker,&first,peer.as_slice(),&mut wrote,&||true,&||{killed.store(true,Ordering::Release);},|name,args|{
            assert_eq!(name,"get_item");assert_eq!(args["key"],"A");called+=1;Ok(json!(7.75))
        }).unwrap();
        assert_eq!(value,json!({"data_is_untrusted":true,"data":5.25}));assert!(killed.load(Ordering::Acquire));assert_eq!(called,1);
        let rows=String::from_utf8(wrote).unwrap().lines().map(|s|serde_json::from_str::<Value>(s).unwrap()).collect::<Vec<_>>();
        assert_eq!(rows,vec![json!({"v":1,"op":"run","input":{"q":"x"}}),json!({"op":"result","seq":1,"data":7.75})]);
    }
    #[test]
    fn unregistered_replayed_or_malformed_request_cannot_dispatch(){
        for bad in [
            r#"{"op":"call","seq":0,"name":"get_item","args":{}}"#,
            r#"{"op":"call","seq":1,"name":"write_workspace_file","args":{}}"#,
            r#"{"op":"call","seq":1,"name":"ptc_child","args":{}}"#,
            r#"{"op":"call","seq":1,"name":"get_item","args":{"key":1,"key":2}}"#,
            r#"{"op":"done","seq":1,"data":3,"grant":true}"#,
        ]{
            let (mut p,_)=broker(true);
            assert!(p.accept(bad.as_bytes(),&||true,|_,_|panic!("unauthorized dispatch")).is_err());
            assert!(p.accept(br#"{"op":"done","seq":1,"data":null}"#,&||true,|_,_|unreachable!()).is_err());
        }
        let name="get_item".to_string();
        assert!(Broker::start(&[name],&[],&json!({}),Instant::now()).is_err());
    }
    #[test]
    fn declaration_and_broker_contract_are_identical_but_lease_still_required(){
        let allowed:Vec<_>=READS.iter().take(MAX_CALLS as usize).map(|n|n.to_string()).collect();
        assert!(validate_manifest_dependencies(&allowed).is_ok());
        assert!(Broker::start(&allowed,&allowed,&json!({}),Instant::now()).is_ok());
        assert!(Broker::start(&allowed,&allowed[..allowed.len()-1],&json!({}),Instant::now()).is_err());
        for invalid in [
            vec!["write_workspace_file".into()],
            vec!["unknown_tool".into()],
            vec!["ptc_nested".into()],
            vec!["get_item".into(),"get_item".into()],
            READS.iter().take(MAX_CALLS as usize+1).map(|n|n.to_string()).collect(),
        ]{
            assert!(validate_manifest_dependencies(&invalid).is_err());
            // Even an incorrect broad host list cannot turn an invalid
            // declaration into an allowed worker call.
            assert!(Broker::start(&invalid,&invalid,&json!({}),Instant::now()).is_err());
        }
        assert!(Broker::start(&[],&[],&json!({}),Instant::now()).is_ok());
    }
    #[test]
    fn cancellation_expiry_and_bounds_checked_before_release(){
        let (mut p,_)=broker(true);let req=br#"{"op":"call","seq":1,"name":"get_item","args":{}}"#;
        let live=AtomicBool::new(true);
        assert!(p.accept(req,&||live.load(Ordering::Acquire),|_,_|{live.store(false,Ordering::Release);Ok(json!("secret"))}).is_err());
        let (mut p,_)=Broker::start(&[],&[],&json!({}),Instant::now()-2*TIME_LIMIT).unwrap();
        assert!(p.accept(br#"{"op":"done","seq":1,"data":1}"#,&||true,|_,_|unreachable!()).is_err());
        let mut decoder=FrameDecoder::default();
        for _ in 0..FRAME_BYTES {decoder.push(b'a').unwrap();}
        assert!(decoder.push(b'x').is_err());assert!(decoder.finish().is_err());
        let (mut p,_)=broker(true);assert!(p.accept(req,&||true,|_,_|Ok(json!("x".repeat(FRAME_BYTES)))).is_err());
        let (mut p,_)=broker(true);
        for seq in 1..=MAX_CALLS{
            let req=json!({"op":"call","seq":seq,"name":"get_item","args":{}});
            assert!(p.accept(req.to_string().as_bytes(),&||true,|_,_|Ok(Value::Null)).is_ok());
        }
        let excess=json!({"op":"call","seq":MAX_CALLS+1,"name":"get_item","args":{}});
        assert!(p.accept(excess.to_string().as_bytes(),&||true,|_,_|panic!()).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn silent_peer_released_on_cancellation(){
        use std::os::unix::net::UnixStream;use std::net::Shutdown;
        let (parent,peer)=UnixStream::pair().unwrap();
        let live=AtomicBool::new(true);
        let (mut b,s)=broker(false);
        std::thread::scope(|scope|{
            scope.spawn(||{std::thread::sleep(Duration::from_millis(30));live.store(false,Ordering::Release);});
            assert!(serve_io(&mut b,&s,&parent,&parent,&||live.load(Ordering::Acquire),
                &||{let _=peer.shutdown(Shutdown::Both);},|_,_|unreachable!()).is_err());
        });
    }
}
