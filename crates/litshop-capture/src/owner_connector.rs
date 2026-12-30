//! Bounded stoppable loopback capture adapter for the one existing desktop
//! Library writer. Same capture/recovery contract as the standalone connector.
use super::*;
use std::{net::{TcpListener,TcpStream,Shutdown},sync::{Arc,Mutex,mpsc,atomic::{AtomicBool,AtomicU8,Ordering}},thread::{self,JoinHandle},time::Instant};
const HEADER_MAX:usize=16*1024;
const HEADER_TIMEOUT:Duration=Duration::from_secs(5);
const BODY_TIMEOUT:Duration=Duration::from_secs(120);
const CLAIM_TIMEOUT:Duration=Duration::from_secs(5);
const REPLY_TIMEOUT:Duration=Duration::from_secs(170);
const QUEUED:u8=0;const CLAIMED:u8=1;const CANCELLED:u8=2;const DONE:u8=3;
struct Admission{running:AtomicBool,claim:Mutex<()>,browser:browser_session::BrowserSession}
impl Admission{
 fn new()->Self{Self{running:AtomicBool::new(true),claim:Mutex::new(()),browser:browser_session::BrowserSession::new()}}
 fn running(&self)->bool{self.running.load(Ordering::Acquire)}
 fn stop(&self){let _lock=self.claim.lock().ok();self.running.store(false,Ordering::Release);self.browser.stop();}
}
struct StopOnDrop(Arc<Admission>);impl Drop for StopOnDrop{fn drop(&mut self){self.0.stop();}}
/// Exactly the standalone native connector's canonical-root scope, never a path.
pub fn capture_scope_for_root(path:&Path)->Result<String>{Ok(hex::encode(Sha256::digest(path.canonicalize()?.as_os_str().as_encoded_bytes())))}
pub struct OwnerCapture{request:CaptureRequest,library_scope:String,collection:Option<provider_handoff::CaptureCollectionTarget>,admission:Arc<Admission>,state:Arc<AtomicU8>,expires:Instant,reply:mpsc::SyncSender<std::result::Result<String,String>>}
impl OwnerCapture{
 pub fn reject(self,reason:&str){if self.state.compare_exchange(QUEUED,CANCELLED,Ordering::AcqRel,Ordering::Acquire).is_ok(){let _=self.reply.try_send(Err(reason.to_owned()));}}
 pub fn execute(self,library:&mut Library)->Result<String>{self.execute_inner(library,||{})}
 fn execute_inner(self,library:&mut Library,on_claim:impl FnOnce())->Result<String>{
  let claim_result=(||->Result<()>{
   ensure!(capture_scope_for_root(library.root())?==self.library_scope,"connector library changed; capture not started");
   let _lock=self.admission.claim.lock().map_err(|_|anyhow!("capture admission unavailable"))?;
   ensure!(self.admission.running(),"connector stopped before capture");ensure!(Instant::now()<self.expires,"capture request expired before owner claim");
   ensure!(self.state.compare_exchange(QUEUED,CLAIMED,Ordering::AcqRel,Ordering::Acquire).is_ok(),"capture cancelled before owner claim");Ok(())
  })();
  if let Err(e)=claim_result{let _=self.state.compare_exchange(QUEUED,CANCELLED,Ordering::AcqRel,Ordering::Acquire);let _=self.reply.try_send(Err(e.to_string()));return Err(e)}
  // A claimed native atomic capture may finish after stop; durable UUID
  // allows later recovery. No further request can cross the admission gate.
  on_claim();let result=capture_with_collection(library,self.request,self.collection.as_ref());self.state.store(DONE,Ordering::Release);
  let response=result.as_ref().map(Clone::clone).map_err(|e|format!("capture rejected: {e:#}"));let _=self.reply.try_send(response);result
 }
}
/// One listener, one fixed reader, bounded one-entry owner queue. Never opens
/// a second native writer. Socket reads interrupt on stop or absolute deadline.
pub struct OwnerConnector{admission:Arc<Admission>,events:mpsc::Receiver<OwnerCapture>,listener:JoinHandle<()>,worker:JoinHandle<()>,port:u16,scope:String}
impl OwnerConnector{
 pub fn start(root:&Path,port:u16,token:&str)->Result<Self>{
  Self::start_with_collection(root,port,token,None)
 }
 pub fn start_with_collection(root:&Path,port:u16,token:&str,collection:Option<provider_handoff::CaptureCollectionTarget>)->Result<Self>{
  ensure!(valid_token(token),"connector token must contain 32–256 URL-safe characters");let root=root.canonicalize()?;let library_scope=capture_scope_for_root(&root)?;
  if let Some(target)=&collection{target.verify_root(&root)?;}
  let scope=collection.as_ref().map(|target|target.capture_scope()).unwrap_or_else(||library_scope.clone());
  let listener=TcpListener::bind((std::net::Ipv4Addr::LOCALHOST,port)).context("browser connector bind failed")?;listener.set_nonblocking(true)?;let port=listener.local_addr()?.port();
  let (requests,request_rx)=mpsc::sync_channel::<TcpStream>(1);let(event_tx,events)=mpsc::sync_channel::<OwnerCapture>(1);let admission=Arc::new(Admission::new());let busy=Arc::new(AtomicBool::new(false));
  let worker_admission=admission.clone();let worker_busy=busy.clone();let worker_scope=scope.clone();let token=token.to_owned();
  let worker=thread::Builder::new().name("lit-browser-request".into()).spawn(move||{let _stop=StopOnDrop(worker_admission.clone());while let Ok(mut stream)=request_rx.recv(){if worker_admission.running(){let _=handle_stream(&mut stream,&token,port,&worker_scope,&library_scope,collection.as_ref(),&root,&worker_admission,&event_tx);}let _=stream.shutdown(Shutdown::Both);worker_busy.store(false,Ordering::Release);}})?;
  let accept_admission=admission.clone();let accept_busy=busy.clone();
  let accept=thread::Builder::new().name("lit-browser-loopback".into()).spawn(move||{let _stop=StopOnDrop(accept_admission.clone());while accept_admission.running(){match listener.accept(){
   Ok((mut stream,addr))=>{if !addr.ip().is_loopback()||stream.set_read_timeout(Some(Duration::from_millis(250))).is_err()||stream.set_write_timeout(Some(Duration::from_millis(250))).is_err(){let _=stream.shutdown(Shutdown::Both);continue}
    if accept_busy.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){let _=send_json(&mut stream,503,json!({"error":"connector busy; retry same capture operation"}),None);let _=stream.shutdown(Shutdown::Both);continue}
    if requests.try_send(stream).is_err(){accept_busy.store(false,Ordering::Release);}
   }
   Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(20)),Err(_)=>break
  }}});
  let listener=match accept{Ok(h)=>h,Err(e)=>{admission.stop();return Err(e.into())}};Ok(Self{admission,events,listener,worker,port,scope})
 }
 pub fn port(&self)->u16{self.port}pub fn scope(&self)->&str{&self.scope}pub fn running(&self)->bool{self.admission.running()}
 pub fn finished(&self)->bool{self.listener.is_finished()&&self.worker.is_finished()}
 pub fn stop(&self){self.admission.stop();while let Ok(event)=self.events.try_recv(){event.reject("connector stopped before capture");}}
 pub fn browser_session(&self)->browser_session::BrowserSession{self.admission.browser.clone()}
 pub fn try_capture(&self)->Option<OwnerCapture>{self.events.try_recv().ok()}
}
impl Drop for OwnerConnector{fn drop(&mut self){self.stop();}}
fn read_chunk(stream:&mut TcpStream,buf:&mut [u8],admission:&Admission,deadline:Instant)->Result<usize>{loop{ensure!(admission.running(),"connector stopped");ensure!(Instant::now()<deadline,"connector request timeout");match stream.read(buf){Ok(n)=>return Ok(n),Err(e) if matches!(e.kind(),std::io::ErrorKind::WouldBlock|std::io::ErrorKind::TimedOut|std::io::ErrorKind::Interrupted)=>{},Err(e)=>return Err(e.into())}}}
struct Header{method:String,path:String,fields:BTreeMap<String,String>,prefix:Vec<u8>}
fn read_header(stream:&mut TcpStream,admission:&Admission)->Result<Header>{
 let deadline=Instant::now()+HEADER_TIMEOUT;let mut buf=Vec::new();let mut tmp=[0u8;4096];let end=loop{let n=read_chunk(stream,&mut tmp,admission,deadline)?;ensure!(n!=0,"incomplete HTTP headers");buf.extend_from_slice(&tmp[..n]);if let Some(at)=buf.windows(4).position(|s|s==b"\r\n\r\n"){ensure!(at+4<=HEADER_MAX,"HTTP headers exceed limit");break at+4}ensure!(buf.len()<=HEADER_MAX,"HTTP headers exceed limit");};
 let header=std::str::from_utf8(&buf[..end-4])?;ensure!(header.bytes().all(|b|b==b'\r'||b==b'\n'||b==b'\t'||(0x20..=0x7e).contains(&b)),"non-ASCII HTTP header");let mut lines=header.split("\r\n");let line=lines.next().context("HTTP request line missing")?;let parts=line.split(' ').collect::<Vec<_>>();ensure!(parts.len()==3&&parts[2]=="HTTP/1.1"&&!parts[0].is_empty()&&parts[1].starts_with('/')&&!parts[1].contains(['\r','\n','\t']),"invalid HTTP request line");let mut fields=BTreeMap::new();
 for line in lines{let(k,v)=line.split_once(':').context("invalid HTTP header")?;ensure!(!k.is_empty()&&k.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'),"invalid HTTP header name");let value=v.trim_matches([' ','\t']);ensure!(!value.contains(['\r','\n']),"invalid HTTP header value");ensure!(fields.len()<128,"too many HTTP headers");ensure!(fields.insert(k.to_ascii_lowercase(),value.to_owned()).is_none(),"duplicate HTTP header");}
 Ok(Header{method:parts[0].to_owned(),path:parts[1].to_owned(),fields,prefix:buf[end..].to_vec()})
}
fn send_json(stream:&mut TcpStream,code:u16,body:Value,cors:Option<&str>)->Result<()>{
 let reason=match code{200=>"OK",201=>"Created",204=>"No Content",400=>"Bad Request",401=>"Unauthorized",403=>"Forbidden",404=>"Not Found",405=>"Method Not Allowed",409=>"Conflict",413=>"Payload Too Large",415=>"Unsupported Media Type",422=>"Unprocessable Entity",_=>"Service Unavailable"};let bytes=if code==204{Vec::new()}else{serde_json::to_vec(&body)?};
 write!(stream,"HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",bytes.len())?;
 if let Some(cors)=cors{write!(stream,"Access-Control-Allow-Origin: {cors}\r\nAccess-Control-Allow-Methods: POST, GET, OPTIONS\r\nAccess-Control-Allow-Headers: Authorization, Content-Type\r\nAccess-Control-Allow-Private-Network: true\r\nVary: Origin\r\n")?;}
 stream.write_all(b"\r\n")?;stream.write_all(&bytes)?;stream.flush()?;Ok(())
}
fn handle_stream(stream:&mut TcpStream,token:&str,port:u16,scope:&str,library_scope:&str,collection:Option<&provider_handoff::CaptureCollectionTarget>,root:&Path,admission:&Arc<Admission>,events:&mpsc::SyncSender<OwnerCapture>)->Result<()>{
 let header=match read_header(stream,admission){Ok(h)=>h,Err(_)=>return send_json(stream,400,json!({"error":"invalid or incomplete HTTP request"}),None)};let Header{method,path,fields,mut prefix}=header;let origin=fields.get("origin").map(String::as_str);let cors=origin.filter(|v|extension_origin(v));let host=format!("127.0.0.1:{port}");
 if origin.is_some()&&cors.is_none()||fields.get("host").map(String::as_str)!=Some(host.as_str()){return send_json(stream,403,json!({"error":"origin or host denied"}),None)}
 let status_id=path.strip_prefix("/v1/capture-status/").filter(|id|valid_capture_operation(id));let browser_path=matches!(path.as_str(),"/v1/browser-prepare"|"/v1/browser-share"|"/v1/browser-clear"|"/v1/browser-prepare-navigation"|"/v1/browser-share-navigation"|"/v1/browser-nav-poll"|"/v1/browser-nav-claim"|"/v1/browser-nav-deny");if path!="/v1/capture"&&path!="/v1/status"&&status_id.is_none()&&!browser_path{return send_json(stream,404,json!({"error":"not found"}),cors)}
 // No chunked or ambiguous framing. Browser JSON fetch has concrete length.
 if fields.contains_key("transfer-encoding")||fields.contains_key("expect"){return send_json(stream,400,json!({"error":"unsupported HTTP framing"}),cors)}
 let length=match fields.get("content-length"){None=>0,Some(s) if !s.is_empty()&&s.bytes().all(|b|b.is_ascii_digit())=>match s.parse::<usize>(){Ok(n)=>n,Err(_)=>return send_json(stream,413,json!({"error":"capture request too large"}),cors)},_=>return send_json(stream,400,json!({"error":"invalid Content-Length"}),cors)};
 if length as u64>MAX_REQUEST||browser_path&&length>browser_session::MAX_BROWSER_WIRE{return send_json(stream,413,json!({"error":"capture request too large"}),cors)}
 if (method!="POST"&&(length!=0||!prefix.is_empty()))||prefix.len()>length{return send_json(stream,400,json!({"error":"invalid HTTP framing"}),cors)}
 if !admission.running(){return send_json(stream,503,json!({"error":"connector stopped"}),cors)}
 if method=="OPTIONS"&&cors.is_some(){return send_json(stream,204,json!({}),cors)}
 if !fields.get("authorization").and_then(|s|s.strip_prefix("Bearer ")).is_some_and(|v|token_matches(token,v)){return send_json(stream,401,json!({"error":"authorization required"}),cors)}
 let bound_ieee=collection.and_then(|target|target.expected_doi());
 if path=="/v1/status"&&method=="GET"{return send_json(stream,200,json!({"api_version":API_VERSION,"ready":true,"idempotent_capture":true,"capture_scope":scope,"pdf_capture":true,"max_pdf_bytes":MAX_PDF,"browser_snapshot":bound_ieee.is_none(),"browser_navigation_handoff":bound_ieee.is_none(),"provider_capture_review":true,"owner_local_pdf_review":bound_ieee.is_none(),"capture_collection":collection.and_then(|target|target.display_label()),"capture_expected_doi":bound_ieee}),cors)}
 if let Some(id)=status_id{if method!="GET"{return send_json(stream,405,json!({"error":"method not allowed"}),cors)}return match capture_operation_status(root,id){Ok(status)=>send_json(stream,200,json!({"api_version":API_VERSION,"operation_id":id,"capture_scope":scope,"status":status}),cors),Err(_)=>send_json(stream,503,json!({"error":"capture status cannot be determined safely"}),cors)}}
 if browser_path{
  if bound_ieee.is_some(){return send_json(stream,403,json!({"error":"connector is bound to the reviewed IEEE DOI"}),cors)}
  let Some(extension)=cors else{return send_json(stream,403,json!({"error":"extension origin required"}),None)};
  if method!="POST"{return send_json(stream,405,json!({"error":"method not allowed"}),cors)}
  if !fields.get("content-type").is_some_and(|s|s.split(';').next()==Some("application/json"))||length==0{return send_json(stream,415,json!({"error":"JSON required"}),cors)}
  let deadline=Instant::now()+HEADER_TIMEOUT;let mut tmp=[0u8;4096];while prefix.len()<length{let remaining=(length-prefix.len()).min(tmp.len());let n=read_chunk(stream,&mut tmp[..remaining],admission,deadline)?;ensure!(n!=0,"incomplete browser payload");prefix.extend_from_slice(&tmp[..n]);}
  let response=match path.as_str(){
   "/v1/browser-prepare"=>serde_json::from_slice::<browser_session::Prepare>(&prefix).map_err(anyhow::Error::from).and_then(|p|admission.browser.prepare(extension,p)).map(|generation|json!({"generation":generation})),
   "/v1/browser-share"=>serde_json::from_slice::<browser_session::Publish>(&prefix).map_err(anyhow::Error::from).and_then(|p|admission.browser.publish(extension,p)).map(|generation|json!({"generation":generation})),
   "/v1/browser-prepare-navigation"=>serde_json::from_slice::<browser_session::Prepare>(&prefix).map_err(anyhow::Error::from).and_then(|p|admission.browser.prepare_navigation(extension,p)).map(|generation|json!({"generation":generation})),
   "/v1/browser-share-navigation"=>serde_json::from_slice::<crate::browser_navigation::NavigationPublish>(&prefix).map_err(anyhow::Error::from).and_then(|p|admission.browser.publish_navigation(extension,p)).map(|generation|json!({"generation":generation})),
   "/v1/browser-nav-poll"=>serde_json::from_slice::<crate::browser_navigation::NavigationIdentity>(&prefix).map_err(anyhow::Error::from).and_then(|p|admission.browser.navigation_poll(extension,p)).map(|pending|json!({"pending":pending})),
   "/v1/browser-nav-claim"|"/v1/browser-nav-deny"=>serde_json::from_slice::<crate::browser_navigation::NavigationDecision>(&prefix).map_err(anyhow::Error::from).and_then(|p|admission.browser.navigation_decide(extension,p,path=="/v1/browser-nav-claim")).map(|claimed|json!({"claimed":claimed,"navigation_verified":false})),
   "/v1/browser-clear"=>serde_json::from_slice::<BTreeMap<String,String>>(&prefix).map_err(anyhow::Error::from).and_then(|p|{ensure!(p.is_empty(),"unexpected clear body");admission.browser.clear();Ok(json!({"cleared":true}))}),
   _=>unreachable!(),
  };
  return match response{Ok(value)=>send_json(stream,200,value,cors),Err(_)=>send_json(stream,422,json!({"error":"browser snapshot rejected"}),cors)}
 }
 if path!="/v1/capture"||method!="POST"{return send_json(stream,405,json!({"error":"method not allowed"}),cors)}if !fields.get("content-type").is_some_and(|s|s.split(';').next()==Some("application/json")){return send_json(stream,415,json!({"error":"JSON required"}),cors)}if !fields.contains_key("content-length")||length==0{return send_json(stream,400,json!({"error":"Content-Length required"}),cors)}
 let deadline=Instant::now()+BODY_TIMEOUT;let mut tmp=[0u8;65536];while prefix.len()<length{let remaining=(length-prefix.len()).min(tmp.len());let n=read_chunk(stream,&mut tmp[..remaining],admission,deadline)?;ensure!(n!=0,"incomplete capture payload");prefix.extend_from_slice(&tmp[..n]);}
 let request=match serde_json::from_slice::<CaptureRequest>(&prefix){Ok(r)=>r,Err(_)=>return send_json(stream,400,json!({"error":"invalid capture payload"}),cors)};drop(prefix);
 if request.api_version!=API_VERSION{return send_json(stream,409,json!({"error":"version mismatch","api_version":API_VERSION}),cors)}if request.expected_capture_scope.as_deref()!=Some(scope){return send_json(stream,409,json!({"error":"connector library changed; prior capture was not replayed"}),cors)}if !request.operation_id.as_deref().is_some_and(valid_capture_operation){return send_json(stream,400,json!({"error":"capture operation UUID required"}),cors)}
 let(reply,answer)=mpsc::sync_channel(1);let state=Arc::new(AtomicU8::new(QUEUED));let expires=Instant::now()+CLAIM_TIMEOUT;if !admission.running(){return send_json(stream,503,json!({"error":"connector stopped"}),cors)}
 if events.try_send(OwnerCapture{request,library_scope:library_scope.to_owned(),collection:collection.cloned(),admission:admission.clone(),state:state.clone(),expires,reply}).is_err(){return send_json(stream,503,json!({"error":"native library owner busy or unavailable"}),cors)}
 let deadline=Instant::now()+REPLY_TIMEOUT;loop{
  if (!admission.running()||Instant::now()>=expires)&&state.compare_exchange(QUEUED,CANCELLED,Ordering::AcqRel,Ordering::Acquire).is_ok(){return send_json(stream,503,json!({"error":"capture cancelled or timed out before native owner claim"}),cors)}
  match answer.recv_timeout(Duration::from_millis(100)){Ok(Ok(id))=>return send_json(stream,201,json!({"api_version":API_VERSION,"unit_id":id,"capture_scope":scope}),cors),Ok(Err(error))=>return send_json(stream,if state.load(Ordering::Acquire)==CANCELLED{503}else{422},json!({"error":error}),cors),Err(mpsc::RecvTimeoutError::Disconnected)=>return send_json(stream,503,json!({"error":"native library owner unavailable; check operation status"}),cors),Err(mpsc::RecvTimeoutError::Timeout) if Instant::now()>=deadline=>return send_json(stream,503,json!({"error":"capture response timed out; check operation status"}),cors),Err(mpsc::RecvTimeoutError::Timeout)=>{}}
 }
}
#[cfg(test)]
mod tests{
 use super::*;
 const TOKEN:&str="local_test_token_abcdefghijklmnopqrstuvwxyz_0123456789";const NEW_TOKEN:&str="local_test_token_restarted_abcdefghijklmnopqrstuvwxyz_0123456789";const ORIGIN:&str="chrome-extension://abcdefghijklmnopqrstuvwxyzabcdef";const ID:&str="c04ad34e-b662-4b7c-8f5a-12532bd7f40a";
 fn client()->reqwest::blocking::Client{reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(15)).build().unwrap()}
 fn post(port:u16,token:&str,request:CaptureRequest)->JoinHandle<(u16,Value)>{let token=token.to_owned();thread::spawn(move||{let r=client().post(format!("http://127.0.0.1:{port}/v1/capture")).bearer_auth(token).header("Origin",ORIGIN).json(&request).send().unwrap();let status=r.status().as_u16();(status,r.json().unwrap())})}
 fn get(port:u16,token:&str,path:&str)->Result<(u16,Value)>{let r=client().get(format!("http://127.0.0.1:{port}{path}")).bearer_auth(token).header("Origin",ORIGIN).send()?;let status=r.status().as_u16();Ok((status,r.json()?))}
 fn ready_get(port:u16,token:&str,path:&str)->Result<(u16,Value)>{for _ in 0..100{if let Ok((status,data))=get(port,token,path){if status!=503{thread::sleep(Duration::from_millis(25));return Ok((status,data))}}thread::sleep(Duration::from_millis(20));}bail!("connector did not return idle status")}
 fn next(service:&OwnerConnector)->Result<OwnerCapture>{let deadline=Instant::now()+Duration::from_secs(3);while Instant::now()<deadline{if let Some(event)=service.try_capture(){return Ok(event)}thread::sleep(Duration::from_millis(5));}bail!("native owner event not delivered")}
 fn finished(service:&OwnerConnector)->Result<()>{let deadline=Instant::now()+Duration::from_secs(4);while Instant::now()<deadline{if service.finished(){return Ok(())}thread::sleep(Duration::from_millis(10));}bail!("connector stop did not release fixed workers")}
 fn request(scope:&str,id:&str)->CaptureRequest{CaptureRequest{api_version:1,operation_id:Some(id.into()),expected_capture_scope:Some(scope.into()),title:"Self-authored browser owner fixture".into(),html:Some("<p>Evidence</p>".into()),selection:Some("Selected text".into()),metadata:json!({"DOI":"10.1234/owner"}),..Default::default()}}
 #[test]fn browser_snapshot_authenticated_bound_ephemeral()->Result<()>{
  let tmp=tempfile::tempdir()?;let owner=Library::open(tmp.path().join("library"))?;
  let service=OwnerConnector::start(owner.root(),0,TOKEN)?;let port=service.port();let browser=service.browser_session();
  let post_json=|path:&str,token:&str,origin:Option<&str>,value:Value|->Result<(u16,Value)>{
   let mut request=client().post(format!("http://127.0.0.1:{port}/v1/{path}")).bearer_auth(token).json(&value);
   if let Some(origin)=origin{request=request.header("Origin",origin);}
   let response=request.send()?;let status=response.status().as_u16();let data=response.json()?;
   thread::sleep(Duration::from_millis(40));Ok((status,data))
  };
  assert_eq!(ready_get(port,TOKEN,"/v1/status")?.1["browser_snapshot"],true);
  let digest=hex::encode(Sha256::digest(b"Title\0Visible evidence"));
  let prepare=json!({"tab_id":7,"origin":"https://example.org","digest":digest});
  assert_eq!(post_json("browser-prepare","wrong",Some(ORIGIN),prepare.clone())?.0,401);
  assert_eq!(post_json("browser-prepare",TOKEN,None,prepare.clone())?.0,403);
  assert_eq!(post_json("browser-prepare",TOKEN,Some("https://example.org"),prepare.clone())?.0,403);
  let(code,response)=post_json("browser-prepare",TOKEN,Some(ORIGIN),prepare)?;
  assert_eq!(code,200);let generation=response["generation"].as_str().unwrap();
  let publish=json!({"generation":generation,"tab_id":7,"origin":"https://example.org","title":"Title","text":"Visible evidence"});
  assert_eq!(post_json("browser-share",TOKEN,Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),publish.clone())?.0,422);
  let mut wrong=publish.clone();wrong["tab_id"]=json!(8);
  assert_eq!(post_json("browser-share",TOKEN,Some(ORIGIN),wrong)?.0,422);
  assert_eq!(post_json("browser-share",TOKEN,Some(ORIGIN),publish.clone())?.0,200);
  let review=browser.review().unwrap();assert_eq!(review.read()?.text(),"Visible evidence");
  assert_eq!(post_json("browser-share",TOKEN,Some(ORIGIN),publish)?.0,422);
  assert_eq!(post_json("browser-clear",TOKEN,Some(ORIGIN),json!({}))?.0,200);
  assert!(review.read().is_err());assert!(browser.snapshot().is_none());
  assert!(owner.list()?.is_empty());service.stop();finished(&service)?;Ok(())
 }
 #[test]fn browser_navigation_real_loopback_exact_handoff_no_replay()->Result<()>{
  let tmp=tempfile::tempdir()?;let owner=Library::open(tmp.path().join("library"))?;let service=OwnerConnector::start(owner.root(),0,TOKEN)?;let port=service.port();let browser=service.browser_session();
  let post=|path:&str,token:&str,origin:&str,value:Value|->Result<(u16,Value)>{let response=client().post(format!("http://127.0.0.1:{port}/v1/{path}")).bearer_auth(token).header("Origin",origin).json(&value).send()?;let status=response.status().as_u16();let data=response.json()?;thread::sleep(Duration::from_millis(35));Ok((status,data))};
  assert_eq!(ready_get(port,TOKEN,"/v1/status")?.1["browser_navigation_handoff"],true);
  let origin="https://example.org";let url="https://example.org/papers/one";let document="123.45";let links=vec![crate::browser_navigation::InputLink{label:"Paper two".into(),url:"https://example.org/papers/two".into()}];let digest=crate::browser_navigation::digest("Title","Visible Paper two",url,document,&links);
  let prepare=json!({"tab_id":7,"origin":origin,"digest":digest});let(code,data)=post("browser-prepare-navigation",TOKEN,ORIGIN,prepare)?;assert_eq!(code,200);
  let share=json!({"generation":data["generation"],"tab_id":7,"origin":origin,"title":"Title","text":"Visible Paper two","url":url,"document":document,"links":links});assert_eq!(post("browser-share-navigation",TOKEN,ORIGIN,share)?.0,200);
  let selected=browser.review().unwrap();let flag=Arc::new(std::sync::atomic::AtomicBool::new(false));let id=selected.queue_navigation("L1",flag.clone())?;
  let identity=json!({"tab_id":7,"origin":origin,"url":url,"document":document,"digest":digest});assert_eq!(post("browser-nav-poll","wrong",ORIGIN,identity.clone())?.0,401);
  let different="chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";assert!(post("browser-nav-poll",TOKEN,different,identity.clone())?.1["pending"].is_null());
  let mut stale=identity.clone();stale["document"]=json!("999");assert!(post("browser-nav-poll",TOKEN,ORIGIN,stale.clone())?.1["pending"].is_null());assert_eq!(post("browser-nav-claim",TOKEN,ORIGIN,json!({"identity":stale,"action_id":id}))?.0,422);
  let pending=post("browser-nav-poll",TOKEN,ORIGIN,identity.clone())?.1;assert_eq!(pending["pending"]["target_url"],"https://example.org/papers/two");let claim=json!({"identity":identity,"action_id":id});let(code,value)=post("browser-nav-claim",TOKEN,ORIGIN,claim.clone())?;assert_eq!(code,200);assert_eq!(value["navigation_verified"],false);assert!(!selected.current());assert_eq!(post("browser-nav-claim",TOKEN,ORIGIN,claim)?.0,422);
  assert!(owner.list()?.is_empty());service.stop();finished(&service)?;Ok(())
 }
 #[test]fn existing_owner_capture_busy_wrong_scope_and_restart_retry()->Result<()>{
  let tmp=tempfile::tempdir()?;let mut owner=Library::open(tmp.path().join("library"))?;let service=OwnerConnector::start(owner.root(),0,TOKEN)?;let port=service.port();let scope=service.scope().to_owned();assert!(Library::open(owner.root()).is_err());
  let(status,info)=ready_get(port,TOKEN,"/v1/status")?;assert_eq!(status,200);assert_eq!(info["capture_scope"],scope);assert_eq!(info["pdf_capture"],true);
  let cors=client().request(reqwest::Method::OPTIONS,format!("http://127.0.0.1:{port}/v1/capture")).header("Origin",ORIGIN).header("Access-Control-Request-Method","POST").header("Access-Control-Request-Headers","authorization,content-type").send()?;assert_eq!(cors.status().as_u16(),204);assert_eq!(cors.headers().get("access-control-allow-origin").unwrap(),ORIGIN);thread::sleep(Duration::from_millis(25));
  assert_eq!(ready_get(port,"wrong-token","/v1/status")?.0,401);assert_eq!(post(port,TOKEN,request(&"f".repeat(64),ID)).join().unwrap().0,409);assert!(service.try_capture().is_none());assert!(owner.list()?.is_empty());
  let submitted=request(&scope,ID);let c=post(port,TOKEN,submitted.clone());let event=next(&service)?;let busy=get(port,TOKEN,"/v1/status");assert!(busy.is_err()||busy.unwrap().0==503);assert!(service.try_capture().is_none());assert_eq!(event.execute(&mut owner)?,ID);let(code,result)=c.join().unwrap();assert_eq!(code,201);assert_eq!(result["unit_id"],ID);
  let committed=owner.load(ID)?;assert_eq!(committed.notes[0].text,"Selected text");assert_eq!(committed.metadata.doi.as_deref(),Some("10.1234/owner"));assert_eq!(ready_get(port,TOKEN,&format!("/v1/capture-status/{ID}"))?.1["status"],"committed");
  service.stop();finished(&service)?;drop(service);let restarted=OwnerConnector::start(owner.root(),port,NEW_TOKEN)?;assert_eq!(restarted.scope(),scope);assert_eq!(ready_get(port,TOKEN,"/v1/status")?.0,401);let replay=post(port,NEW_TOKEN,submitted);assert_eq!(next(&restarted)?.execute(&mut owner)?,ID);assert_eq!(replay.join().unwrap().0,201);assert_eq!(serde_json::to_value(owner.load(ID)?)?,serde_json::to_value(committed)?);assert_eq!(owner.list()?.len(),1);owner.verify_unit(ID)?;restarted.stop();finished(&restarted)?;Ok(())
 }
 #[test]fn stop_denies_queued_event_expired_event_and_changed_owner()->Result<()>{
  let tmp=tempfile::tempdir()?;let mut owner=Library::open(tmp.path().join("library"))?;let mut other=Library::open(tmp.path().join("other"))?;let service=OwnerConnector::start(owner.root(),0,TOKEN)?;let port=service.port();let scope=service.scope().to_owned();let c=post(port,TOKEN,request(&scope,ID));let stale=next(&service)?;service.stop();assert!(stale.execute(&mut owner).is_err());assert_eq!(c.join().unwrap().0,503);finished(&service)?;drop(service);assert!(owner.list()?.is_empty());
  let service=OwnerConnector::start(owner.root(),port,NEW_TOKEN)?;let c=post(port,NEW_TOKEN,request(&scope,ID));let wrong=next(&service)?;assert!(wrong.execute(&mut other).is_err());assert_eq!(c.join().unwrap().0,503);assert!(other.list()?.is_empty());let _=ready_get(port,NEW_TOKEN,"/v1/status")?;let c=post(port,NEW_TOKEN,request(&scope,ID));next(&service)?.reject("native library owner busy");assert_eq!(c.join().unwrap().0,503);let _=ready_get(port,NEW_TOKEN,"/v1/status")?;let c=post(port,NEW_TOKEN,request(&scope,ID));let expired=next(&service)?;assert_eq!(c.join().unwrap().0,503);assert!(expired.execute(&mut owner).is_err());assert!(owner.list()?.is_empty());service.stop();finished(&service)?;Ok(())
 }
 #[test]fn stop_after_claim_allows_only_that_durable_atomic_capture()->Result<()>{
  let tmp=tempfile::tempdir()?;let owner=Library::open(tmp.path().join("library"))?;let service=OwnerConnector::start(owner.root(),0,TOKEN)?;let port=service.port();let scope=service.scope().to_owned();let req=request(&scope,ID);let c=post(port,TOKEN,req.clone());let event=next(&service)?;let(claimed,ack)=mpsc::sync_channel(1);let(resume,resume_rx)=mpsc::sync_channel(1);
  let job=thread::spawn(move||{let mut writer=owner;let result=event.execute_inner(&mut writer,||{claimed.send(()).unwrap();resume_rx.recv().unwrap();});(writer,result)});ack.recv_timeout(Duration::from_secs(3))?;service.stop();resume.send(())?;let(mut owner,result)=job.join().map_err(|_|anyhow!("owner fixture panic"))?;assert_eq!(result?,ID);assert_eq!(c.join().unwrap().0,201);finished(&service)?;drop(service);let previous=owner.load(ID)?;
  let restarted=OwnerConnector::start(owner.root(),port,NEW_TOKEN)?;assert_eq!(ready_get(port,NEW_TOKEN,&format!("/v1/capture-status/{ID}"))?.1["status"],"committed");let c=post(port,NEW_TOKEN,req);assert_eq!(next(&restarted)?.execute(&mut owner)?,ID);assert_eq!(c.join().unwrap().0,201);assert_eq!(serde_json::to_value(owner.load(ID)?)?,serde_json::to_value(previous)?);assert_eq!(owner.list()?.len(),1);restarted.stop();finished(&restarted)?;Ok(())
 }
 #[test]fn owner_selected_collection_is_bound_and_published_in_initial_unit()->Result<()>{
  use provider_handoff::CaptureCollectionTarget;
  let temp=tempfile::tempdir()?;let mut owner=Library::open(temp.path().join("library"))?;let other=Library::open(temp.path().join("other"))?;
  let selected=owner.create_collection(0,"Research",None)?;
  let other_collection=owner.create_collection(1,"Elsewhere",None)?;
  let revision=owner.organization()?.revision;
  let target=CaptureCollectionTarget::review(&owner,revision,&selected)?;
  let second=CaptureCollectionTarget::review(&owner,revision,&other_collection)?;
  assert_ne!(target.capture_scope(),second.capture_scope());
  assert!(OwnerConnector::start_with_collection(other.root(),0,TOKEN,Some(target.clone())).is_err());
  assert!(CaptureCollectionTarget::review(&owner,revision-1,&selected).is_err());
  let service=OwnerConnector::start_with_collection(owner.root(),0,TOKEN,Some(target.clone()))?;
  let port=service.port();let scope=service.scope().to_owned();
  assert_ne!(scope,capture_scope_for_root(owner.root())?);
  assert_eq!(ready_get(port,TOKEN,"/v1/status")?.1["capture_scope"],scope);
  assert_eq!(post(port,TOKEN,request(&second.capture_scope(),ID)).join().unwrap().0,409);
  assert!(service.try_capture().is_none());assert!(owner.list()?.is_empty());let _=ready_get(port,TOKEN,"/v1/status")?;
  let submitted=request(&scope,ID);let c=post(port,TOKEN,submitted.clone());assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(c.join().unwrap().0,201);
  let before=owner.load(ID)?;assert_eq!(before.metadata.collections,vec![litshop_core::collection_membership_key(&selected)?]);assert_eq!(litshop_core::collection_path_hint(&before.metadata,&selected),Some("Research"));let first=owner.load_revision(ID,1)?;assert_eq!(first.metadata.collections,before.metadata.collections);assert_eq!(litshop_core::collection_path_hint(&first.metadata,&selected),Some("Research"));assert_eq!(owner.collection_members(&selected)?.len(),1);assert!(owner.collection_members(&other_collection)?.is_empty());owner.verify_unit(ID)?;
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let replay=post(port,TOKEN,submitted);assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(replay.join().unwrap().0,201);assert_eq!(serde_json::to_value(owner.load(ID)?)?,serde_json::to_value(before)?);
  // Exact organization revision reviewed at native start must still match
  // at publication. A rename after request queueing cannot silently reclassify.
  let new_id="8d2eb0c8-82fc-4509-b0ab-51631c7fb803";
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let blocked=post(port,TOKEN,request(&scope,new_id));let event=next(&service)?;
  owner.rename_collection(revision,&selected,"Renamed")?;
  assert!(event.execute(&mut owner).is_err());assert_eq!(blocked.join().unwrap().0,422);assert_eq!(owner.list()?.len(),1);assert!(!operation_path_exists(owner.root(),new_id)?);
  service.stop();finished(&service)?;drop(service);
  let fresh=CaptureCollectionTarget::review(&owner,owner.organization()?.revision,&selected)?;assert_ne!(fresh.capture_scope(),scope);
  let restarted=OwnerConnector::start_with_collection(owner.root(),port,NEW_TOKEN,Some(fresh))?;
  assert_eq!(ready_get(port,NEW_TOKEN,"/v1/status")?.0,200);assert_eq!(post(port,NEW_TOKEN,request(&scope,new_id)).join().unwrap().0,409);assert!(restarted.try_capture().is_none());assert_eq!(owner.list()?.len(),1);
  restarted.stop();finished(&restarted)?;Ok(())
 }
 #[test]fn owner_provider_capture_denies_authenticated_markup_and_private_locators()->Result<()>{
  use provider_handoff::CaptureCollectionTarget;
  let temp=tempfile::tempdir()?;let mut owner=Library::open(temp.path().join("library"))?;
  let selected=owner.create_collection(0,"Research",None)?;let target=CaptureCollectionTarget::review(&owner,1,&selected)?;
  let service=OwnerConnector::start_with_collection(owner.root(),0,TOKEN,Some(target))?;let scope=service.scope().to_owned();let port=service.port();
  let status=ready_get(port,TOKEN,"/v1/status")?.1;assert_eq!(status["provider_capture_review"],true);assert_eq!(status["capture_collection"],"Research");
 let mut req=request(&scope,ID);req.url=Some("https://kns.cnki.net/detail/detail.aspx?filename=DEMO2026&dbcode=CJFQ&opaque=DO_NOT_PERSIST#private".into());
  req.metadata=json!({"title":"Synthetic scholarly record","DOI":"10.1234/demo","URL":"https://other.invalid/signed/DO_NOT_PERSIST","source-bibliographic-meta":{"secret":"DO_NOT_PERSIST"}});
  let rejected=post(port,TOKEN,req.clone());assert!(next(&service)?.execute(&mut owner).is_err());assert_eq!(rejected.join().unwrap().0,422);assert!(owner.list()?.is_empty());
  let _=ready_get(port,TOKEN,"/v1/status")?;
  req.html=None;req.selection=None;
  let captured=post(port,TOKEN,req);assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(captured.join().unwrap().0,201);
  let manifest=owner.load(ID)?;assert_eq!(manifest.metadata.url.as_deref(),Some("https://kns.cnki.net/detail/detail.aspx?dbcode=CJFQ&filename=DEMO2026"));assert!(!serde_json::to_string(&manifest)?.contains("DO_NOT_PERSIST"));assert!(manifest.notes.is_empty());owner.verify_unit(ID)?;
  assert_eq!(public_capture_url("https://ieeexplore.ieee.org/private/secret.pdf?opaque=h").as_deref(),Some("https://ieeexplore.ieee.org/"));
  assert_eq!(public_capture_url("https://cnki.net/article?filename=one&FILENAME=two").as_deref(),Some("https://cnki.net/article"));
  service.stop();finished(&service)?;Ok(())
 }
 #[test]fn owner_reviewed_ordinary_file_http_exact_collection_and_independent_restore()->Result<()>{
  use provider_handoff::CaptureCollectionTarget;
  let temp=tempfile::tempdir()?;let mut owner=Library::open(temp.path().join("library"))?;
  let selected=owner.create_collection(0,"Research",None)?;
  let other=owner.create_collection(1,"Other",None)?;
  // Existing record has the same DOI. A reviewed new capture must not
  // implicitly merge, append to, delete or reclassify the existing original.
  let existing=owner.create_with_metadata("Prior record",Metadata{doi:Some("10.1234/local-file".into()),collections:vec![litshop_core::collection_membership_key(&other)?],..Default::default()})?;
  let existing_before=owner.load(&existing)?;
  let org_rev=owner.organization()?.revision;
  let target=CaptureCollectionTarget::review(&owner,org_rev,&selected)?;
  let other_target=CaptureCollectionTarget::review(&owner,org_rev,&other)?;
  let service=OwnerConnector::start_with_collection(owner.root(),0,TOKEN,Some(target))?;
  let scope=service.scope().to_owned();let port=service.port();
  let info=ready_get(port,TOKEN,"/v1/status")?.1;
  assert_eq!(info["owner_local_pdf_review"],true);assert_eq!(info["capture_collection"],"Research");
  let mut bytes=b"%PDF-1.4\n".to_vec();let mut offsets=vec![];
  for(i,obj)in["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>"].iter().enumerate(){
   offsets.push(bytes.len());bytes.extend_from_slice(format!("{} 0 obj\n{obj}\nendobj\n",i+1).as_bytes());
  }
  let xref=bytes.len();bytes.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
  for offset in offsets{bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
  bytes.extend_from_slice(format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
  let source=temp.path().join("downloaded.pdf");fs::write(&source,&bytes)?;
  let pdf=CapturedPdf{mime:"application/pdf".into(),sha256:hex::encode(Sha256::digest(fs::read(&source)?)),data_base64:base64::engine::general_purpose::STANDARD.encode(fs::read(&source)?)};
  let mut req=request(&scope,ID);req.title="Owned local paper".into();req.url=Some("http://127.0.0.1:18901/article?access_token=DO_NOT_PERSIST".into());req.html=None;req.selection=None;req.pdf=Some(pdf.clone());
  req.metadata=json!({"title":"Owned local paper","DOI":"10.1234/LOCAL-FILE","URL":"http://127.0.0.1:18901/article","author":[{"literal":"Owner Example"}],"pdf_capture_source":"owner_selected_file","collections":["Other"]});
  let mut wrong=req.clone();wrong.expected_capture_scope=Some(other_target.capture_scope());
  assert_eq!(post(port,TOKEN,wrong).join().unwrap().0,409);assert!(service.try_capture().is_none());
  for invalid in [req.clone(),req.clone(),req.clone(),req.clone(),req.clone(),req.clone()].into_iter().enumerate().map(|(i,mut x)|{
    match i{
      0=>x.pdf.as_mut().unwrap().sha256="f".repeat(64),
      1=>x.html=Some("<p>not approved snapshot</p>".into()),
      2=>x.metadata["URL"]=json!("http://127.0.0.1:18901/different-article"),
      3=>x.pdf=None,
      4=>x.metadata["title"]=json!("Different displayed record"),
      _=>x.metadata["pdf_capture_source"]=json!("unreviewed"),
    };x
  }){
   let _=ready_get(port,TOKEN,"/v1/status")?;
   let denied=post(port,TOKEN,invalid);assert!(next(&service)?.execute(&mut owner).is_err());assert_eq!(denied.join().unwrap().0,422);
   assert!(owner.list()?.iter().all(|r|r.id==existing));assert!(!operation_path_exists(owner.root(),ID)?);
  }
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let saved=post(port,TOKEN,req.clone());assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(saved.join().unwrap().0,201);
  let manifest=owner.load(ID)?;
  assert_eq!(manifest.metadata.doi.as_deref(),Some("10.1234/local-file"));
  assert_eq!(manifest.metadata.url.as_deref(),Some("http://127.0.0.1:18901/article"));
  assert_eq!(manifest.metadata.extra["lit_pdf_capture_source_v1"],"owner_selected_file_assertion");
  assert!(!serde_json::to_string(&manifest)?.contains("DO_NOT_PERSIST"));
  assert_eq!(manifest.metadata.collections,vec![litshop_core::collection_membership_key(&selected)?]);
  assert_eq!(owner.collection_members(&selected)?.len(),1);
  assert_eq!(owner.collection_members(&other)?[0].id,existing);
  assert_eq!(owner.load(&existing)?,existing_before);
  assert!(manifest.notes.is_empty());assert_eq!(manifest.attachments.len(),1);
  let attachment=&manifest.attachments[0];assert_eq!(attachment.sha256,pdf.sha256);
  assert_eq!(fs::read(owner.unit_path(ID)?.join(&attachment.relative_path))?,bytes);
  owner.verify_unit(ID)?;
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let retry=post(port,TOKEN,req.clone());assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(retry.join().unwrap().0,201);assert_eq!(owner.load(ID)?,manifest);
  let new="8d2eb0c8-82fc-4509-b0ab-51631c7fb803";req.operation_id=Some(new.into());
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let stale=post(port,TOKEN,req);let event=next(&service)?;
  owner.rename_collection(org_rev,&selected,"Renamed")?;
  assert!(event.execute(&mut owner).is_err());assert_eq!(stale.join().unwrap().0,422);assert!(!operation_path_exists(owner.root(),new)?);
  service.stop();finished(&service)?;
  let bundle=temp.path().join("captured.lit");owner.export_lit(ID,&bundle)?;
  let mut independent=Library::open(temp.path().join("independent"))?;
  assert_eq!(independent.import_lit(&bundle)?,ID);independent.rebuild_index()?;independent.verify_index()?;independent.verify_unit(ID)?;
  let recovered=independent.load(ID)?;
  assert_eq!(recovered.metadata,manifest.metadata);assert_eq!(recovered.attachments,manifest.attachments);
  assert_eq!(fs::read(independent.unit_path(ID)?.join(&attachment.relative_path))?,bytes);
  assert_eq!(independent.search("Owned local paper")?[0].id,ID);
  assert_eq!(fs::read(&source)?,bytes);
  Ok(())
 }
 #[test]fn owner_reviewed_provider_pdf_http_classification_and_duplicate_no_clobber()->Result<()>{
  use provider_handoff::CaptureCollectionTarget;
  let temp=tempfile::tempdir()?;let mut owner=Library::open(temp.path().join("library"))?;
  let selected=owner.create_collection(0,"Research",None)?;
  let other=owner.create_collection(1,"Other",None)?;
  let target=CaptureCollectionTarget::review(&owner,owner.organization()?.revision,&selected)?;
  let service=OwnerConnector::start_with_collection(owner.root(),0,TOKEN,Some(target))?;
  let scope=service.scope().to_owned();let port=service.port();
  let info=ready_get(port,TOKEN,"/v1/status")?.1;
  assert_eq!(info["capture_collection"],"Research");assert_eq!(info["provider_capture_review"],true);
  // Self-authored one-page valid PDF container with exact xref offsets.
  let mut bytes=b"%PDF-1.4\n".to_vec();let mut offsets=vec![];
  for (i,obj) in ["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>"].iter().enumerate(){
   offsets.push(bytes.len());bytes.extend_from_slice(format!("{} 0 obj\n{obj}\nendobj\n",i+1).as_bytes());
  }
  let xref=bytes.len();bytes.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
  for offset in offsets{bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
  bytes.extend_from_slice(format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
  let pdf=CapturedPdf{mime:"application/pdf".into(),sha256:hex::encode(Sha256::digest(&bytes)),data_base64:base64::engine::general_purpose::STANDARD.encode(&bytes)};
  let mut req=request(&scope,ID);req.url=Some("https://ieeexplore.ieee.org/document/1234?opaque=DO_NOT_PERSIST".into());req.html=None;req.selection=None;req.pdf=Some(pdf.clone());
  req.metadata=json!({"title":"Synthetic scholarly record","DOI":"10.1234/owned","provider_evidence":"citation"});
  let denied=post(port,TOKEN,req.clone());assert!(next(&service)?.execute(&mut owner).is_err());assert_eq!(denied.join().unwrap().0,422);assert!(owner.list()?.is_empty());
  let _=ready_get(port,TOKEN,"/v1/status")?;
  req.metadata["provider_pdf_source"]=json!("owner_selected_file");
  let admitted=post(port,TOKEN,req.clone());assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(admitted.join().unwrap().0,201);
  let before=owner.load(ID)?;
  assert_eq!(before.metadata.extra["lit_provider_pdf_source"],"owner_selected_file");
  assert_eq!(before.metadata.extra["lit_provider_identity"],"ieee:1234");
  assert_eq!(before.metadata.url.as_deref(),Some("https://ieeexplore.ieee.org/document/1234"));
  assert!(!serde_json::to_string(&before)?.contains("DO_NOT_PERSIST"));
  assert_eq!(before.attachments.len(),1);let a=&before.attachments[0];let path=owner.unit_path(ID)?.join(&a.relative_path);
  assert_eq!(a.sha256,pdf.sha256);assert_eq!(fs::read(&path)?,bytes);
  assert_eq!(owner.collection_members(&selected)?.len(),1);assert!(owner.collection_members(&other)?.is_empty());
  assert_eq!(owner.load_revision(ID,1)?.metadata.collections,before.metadata.collections);
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let retry=post(port,TOKEN,req.clone());assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(retry.join().unwrap().0,201);
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let duplicate_id="8d2eb0c8-82fc-4509-b0ab-51631c7fb803";
  req.operation_id=Some(duplicate_id.into());req.title="Another title for same DOI".into();req.url=Some("https://kns.cnki.net/detail/detail.aspx?dbcode=CJFQ&filename=OTHER".into());
  let duplicate=post(port,TOKEN,req);assert!(next(&service)?.execute(&mut owner).is_err());
  let (status,error)=duplicate.join().unwrap();assert_eq!(status,422);
  assert!(error["error"].as_str().unwrap().contains("matching literature identity already exists"));
  assert!(!error.to_string().contains(ID));assert!(!operation_path_exists(owner.root(),duplicate_id)?);
  assert_eq!(owner.load(ID)?,before);assert_eq!(fs::read(&path)?,bytes);owner.verify_unit(ID)?;
  assert_eq!(owner.collection_members(&selected)?.len(),1);assert!(owner.collection_members(&other)?.is_empty());
  service.stop();finished(&service)?;Ok(())
 }
 #[test]fn owner_reviewed_ieee_result_exact_doi_and_collection_http()->Result<()>{
  use provider_handoff::{CaptureCollectionTarget,IeeeResultHandoff};
  use crate::literature_search::{LiteratureQuery,SearchProvider,parse_search_fixture};
  let temp=tempfile::tempdir()?;let mut owner=Library::open(temp.path().join("library"))?;
  let selected=owner.create_collection(0,"Research",None)?;
  let other=owner.create_collection(1,"Other",None)?;
  let rev=owner.organization()?.revision;
  let mut fixture=json!({"status":"ok","message-type":"work-list","message":{"total-results":2,"items":[
   {"member":263,"DOI":"10.1234/Owned","title":["Synthetic IEEE paper"],"type":"journal-article"},
   {"member":263,"DOI":"10.1234/other","title":["Other paper"],"type":"journal-article"}]}});
  let query=LiteratureQuery::new(SearchProvider::CrossrefIeee,"synthetic",2)?;
  let page=parse_search_fixture(&query,&serde_json::to_vec(&fixture)?)?;
  let hit=page.hits.iter().find(|h|h.record().metadata.doi.as_deref()==Some("10.1234/owned")).context("fixture result missing")?;
  let wrong=page.hits.iter().find(|h|h.record().metadata.doi.as_deref()==Some("10.1234/other")).context("other fixture result missing")?;
  let handoff=IeeeResultHandoff::prepare(hit)?;
  assert_eq!(handoff.url(),"https://doi.org/10.1234/owned");
  let generic=parse_search_fixture(&LiteratureQuery::new(SearchProvider::Crossref,"synthetic",2)?,&serde_json::to_vec(&fixture)?)?;
  assert!(IeeeResultHandoff::prepare(&generic.hits[0]).is_err());
  fixture["message"]["items"][0]["member"]=json!(999);
  assert!(parse_search_fixture(&query,&serde_json::to_vec(&fixture)?).is_err());
  let target=CaptureCollectionTarget::review_ieee_result(&owner,rev,Some(&selected),hit)?;
  assert_ne!(target.capture_scope(),CaptureCollectionTarget::review_ieee_result(&owner,rev,Some(&selected),wrong)?.capture_scope());
  assert_ne!(target.capture_scope(),CaptureCollectionTarget::review_ieee_result(&owner,rev,Some(&other),hit)?.capture_scope());
  assert_ne!(target.capture_scope(),CaptureCollectionTarget::review_ieee_result(&owner,rev,None,hit)?.capture_scope());
  assert_ne!(target.capture_scope(),CaptureCollectionTarget::review(&owner,rev,&selected)?.capture_scope());
  let service=OwnerConnector::start_with_collection(owner.root(),0,TOKEN,Some(target))?;
  let scope=service.scope().to_owned();let port=service.port();
  let info=ready_get(port,TOKEN,"/v1/status")?.1;
  assert_eq!(info["capture_collection"],"Research");assert_eq!(info["capture_expected_doi"],"10.1234/owned");
  assert_eq!(info["browser_snapshot"],false);assert_eq!(info["browser_navigation_handoff"],false);
  assert_eq!(info["owner_local_pdf_review"],false);
  let result=client().post(format!("http://127.0.0.1:{port}/v1/browser-clear")).bearer_auth(TOKEN).header("Origin",ORIGIN).json(&json!({})).send()?;
  assert_eq!(result.status().as_u16(),403);let _=ready_get(port,TOKEN,"/v1/status")?;
  // Self-authored one-page valid PDF container with exact xref offsets.
  let mut bytes=b"%PDF-1.4\n".to_vec();let mut offsets=vec![];
  for (i,obj) in ["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>"].iter().enumerate(){
   offsets.push(bytes.len());bytes.extend_from_slice(format!("{} 0 obj\n{obj}\nendobj\n",i+1).as_bytes());
  }
  let xref=bytes.len();bytes.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
  for offset in offsets{bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
  bytes.extend_from_slice(format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
  let pdf=CapturedPdf{mime:"application/pdf".into(),sha256:hex::encode(Sha256::digest(&bytes)),data_base64:base64::engine::general_purpose::STANDARD.encode(&bytes)};
  let mut req=request(&scope,ID);req.url=Some("https://ieeexplore.ieee.org/document/1234?opaque=PRIVATE_URL".into());req.html=None;req.selection=None;
  req.pdf=Some(pdf.clone());req.metadata=json!({"title":"Synthetic IEEE paper","DOI":"10.1234/owned","provider_pdf_source":"owner_selected_file"});
  for (url,doi) in [
   ("https://ieeexplore.ieee.org/document/1234","10.1234/other"),
   ("https://kns.cnki.net/detail/detail.aspx?dbcode=CJFQ&filename=DEMO","10.1234/owned"),
   ("https://example.invalid/article","10.1234/owned"),
   ("https://ieeexplore.ieee.org/paper.pdf","10.1234/owned"),
   ("https://ieeexplore.ieee.org/document/1234",""),
  ]{
   let mut bad=req.clone();bad.url=Some(url.into());bad.metadata["DOI"]=json!(doi);
   let denied=post(port,TOKEN,bad);assert!(next(&service)?.execute(&mut owner).is_err());assert_eq!(denied.join().unwrap().0,422);
   assert!(owner.list()?.is_empty());let _=ready_get(port,TOKEN,"/v1/status")?;
  }
  let mut bad=req.clone();bad.expected_capture_scope=Some("b".repeat(64));
  assert_eq!(post(port,TOKEN,bad).join().unwrap().0,409);let _=ready_get(port,TOKEN,"/v1/status")?;
  assert_eq!(post(port,NEW_TOKEN,req.clone()).join().unwrap().0,401);let _=ready_get(port,TOKEN,"/v1/status")?;
  let admitted=post(port,TOKEN,req.clone());assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(admitted.join().unwrap().0,201);
  let before=owner.load(ID)?;assert_eq!(before.metadata.doi.as_deref(),Some("10.1234/owned"));
  assert_eq!(before.metadata.url.as_deref(),Some("https://ieeexplore.ieee.org/document/1234"));
  assert!(!serde_json::to_string(&before)?.contains("PRIVATE_URL"));
  assert_eq!(before.attachments.len(),1);let attachment=&before.attachments[0];assert_eq!(attachment.sha256,pdf.sha256);
  assert_eq!(fs::read(owner.unit_path(ID)?.join(&attachment.relative_path))?,bytes);
  assert_eq!(owner.collection_members(&selected)?.len(),1);assert!(owner.collection_members(&other)?.is_empty());
  assert_eq!(owner.load_revision(ID,1)?.metadata.collections,before.metadata.collections);
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let replay=post(port,TOKEN,req.clone());assert_eq!(next(&service)?.execute(&mut owner)?,ID);assert_eq!(replay.join().unwrap().0,201);
  let _=ready_get(port,TOKEN,"/v1/status")?;
  let mut duplicate=req.clone();duplicate.operation_id=Some("8d2eb0c8-82fc-4509-b0ab-51631c7fb803".into());
  let denied=post(port,TOKEN,duplicate);assert!(next(&service)?.execute(&mut owner).is_err());assert_eq!(denied.join().unwrap().0,422);
  assert_eq!(owner.load(ID)?,before);owner.verify_unit(ID)?;
  service.stop();finished(&service)?;
  // Changing organization after the result-bound review rejects a new
  // otherwise valid captured article before the first immutable unit commit.
  let target=CaptureCollectionTarget::review_ieee_result(&owner,rev,None,wrong)?;
  let second=OwnerConnector::start_with_collection(owner.root(),port,NEW_TOKEN,Some(target))?;
  let info=ready_get(port,NEW_TOKEN,"/v1/status")?.1;
  assert!(info["capture_collection"].is_null());assert_eq!(info["capture_expected_doi"],"10.1234/other");
  assert_eq!(post(port,TOKEN,req.clone()).join().unwrap().0,401);let _=ready_get(port,NEW_TOKEN,"/v1/status")?;
  assert_eq!(post(port,NEW_TOKEN,req.clone()).join().unwrap().0,409);let _=ready_get(port,NEW_TOKEN,"/v1/status")?;
  owner.create_collection(rev,"New organization",None)?;
  let mut fresh=req;fresh.expected_capture_scope=Some(second.scope().to_owned());fresh.operation_id=Some("8d2eb0c8-82fc-4509-b0ab-51631c7fb803".into());fresh.url=Some("https://ieeexplore.ieee.org/document/5678".into());fresh.metadata["DOI"]=json!("10.1234/other");
  let denied=post(port,NEW_TOKEN,fresh);assert!(next(&second)?.execute(&mut owner).is_err());assert_eq!(denied.join().unwrap().0,422);
  assert_eq!(owner.list()?.len(),1);assert_eq!(owner.load(ID)?,before);assert!(owner.collection_members(&other)?.is_empty());second.stop();finished(&second)?;
  Ok(())
 }
 fn raw(port:u16,request:&str)->Result<String>{let mut s=TcpStream::connect((std::net::Ipv4Addr::LOCALHOST,port))?;s.set_read_timeout(Some(Duration::from_secs(2)))?;s.write_all(request.as_bytes())?;let mut data=String::new();let _=s.read_to_string(&mut data);Ok(data)}
 #[test]fn strict_framing_and_slow_body_stop_releases_listener()->Result<()>{
  let tmp=tempfile::tempdir()?;let owner=Library::open(tmp.path().join("library"))?;let service=OwnerConnector::start(owner.root(),0,TOKEN)?;let port=service.port();let host=format!("127.0.0.1:{port}");let _=ready_get(port,TOKEN,"/v1/status")?;
  for headers in ["Content-Length: 1\r\nContent-Length: 2\r\n","Transfer-Encoding: chunked\r\n","Content-Length: x\r\n"]{let req=format!("POST /v1/capture HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {TOKEN}\r\n{headers}\r\n");assert!(raw(port,&req)?.starts_with("HTTP/1.1 400"));let _=ready_get(port,TOKEN,"/v1/status")?;}
  let req=format!("GET /v1/status HTTP/1.1\r\nHost: outside.invalid\r\nAuthorization: Bearer {TOKEN}\r\n\r\n");assert!(raw(port,&req)?.starts_with("HTTP/1.1 403"));let _=ready_get(port,TOKEN,"/v1/status")?;let req=format!("GET /v1/status HTTP/1.1\r\nHost: {host}\r\nOrigin: https://outside.invalid\r\nAuthorization: Bearer {TOKEN}\r\n\r\n");assert!(raw(port,&req)?.starts_with("HTTP/1.1 403"));let _=ready_get(port,TOKEN,"/v1/status")?;
  let mut stalled=TcpStream::connect((std::net::Ipv4Addr::LOCALHOST,port))?;stalled.write_all(format!("POST /v1/capture HTTP/1.1\r\nHost: {host}\r\nOrigin: {ORIGIN}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 1000000\r\n\r\n{{").as_bytes())?;thread::sleep(Duration::from_millis(150));assert!(service.try_capture().is_none());let start=Instant::now();service.stop();finished(&service)?;assert!(start.elapsed()<Duration::from_secs(3));assert!(service.try_capture().is_none());drop(stalled);drop(service);let rebound=OwnerConnector::start(owner.root(),port,NEW_TOKEN)?;assert_eq!(ready_get(port,NEW_TOKEN,"/v1/status")?.0,200);assert!(owner.list()?.is_empty());rebound.stop();finished(&rebound)?;Ok(())
 }
}
