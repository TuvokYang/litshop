//! Real private stdio daemon + compiled-in ordinary ACP peer. Does not open
//! owner HOME, provider configuration, commercial APIs, or research tasks.
#![cfg(unix)]
use anyhow::{Context,Result};
use litshop_rpc::{application_request::Method,application_response::Result as Reply,frame::Direction,*};
use litshop_research::agent_chat_catalog::ChatCatalog;
use std::{path::{Path,PathBuf},process::{Child,ChildStdin,ChildStdout,Command,Stdio},time::{Duration,Instant}};
type Phase=IndependentAgentPhase;
type Operation=IndependentAgentOperation;
struct Peer{child:Child,input:Option<ChildStdin>,output:ChildStdout,seq:u64,catalog:String,runtime:String}
impl Drop for Peer{fn drop(&mut self){self.input.take();let deadline=Instant::now()+Duration::from_secs(10);loop{if self.child.try_wait().ok().flatten().is_some(){return}if Instant::now()>=deadline{let _=self.child.kill();let _=self.child.wait();return}std::thread::sleep(Duration::from_millis(20));}}}
fn fixture_root(parent:&Path)->PathBuf{parent.join(format!("litshop-independent-agent-fixture-{}",uuid::Uuid::new_v4()))}
impl Peer{
 fn fixture(root:&Path,chat_claim:bool,runtime_claim:bool)->Result<Self>{
  let mut cmd=Command::new(env!("CARGO_BIN_EXE_litshopd"));cmd.args(["--independent-agent-owner","allow","--independent-agent-rpc-root"]).arg(root);
  Self::spawn(cmd,chat_claim,runtime_claim,chat_claim,runtime_claim&&chat_claim)
 }
 fn spawn(mut cmd:Command,chat_claim:bool,runtime_claim:bool,expected_chat:bool,expected_runtime:bool)->Result<Self>{
  let mut child=cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;let input=child.stdin.take();let output=child.stdout.take().context("output")?;
  let mut p=Self{child,input,output,seq:0,catalog:String::new(),runtime:String::new()};
  let init=Method::Initialize(Initialize{protocol_version:1,client_name:"Standalone native fixture".into(),host:Some(HostCapabilities{independent_chat_owner:chat_claim,independent_agent_owner:runtime_claim,..Default::default()})});
  let Reply::Capabilities(c)=p.call(init)? else{panic!("initialize failed")};
  assert_eq!(c.independent_chat_read,expected_chat);assert_eq!(c.independent_agent_runtime,expected_runtime);assert_eq!(c.independent_agent_session.is_empty(),!expected_runtime);
  assert!(!c.research_read&&!c.research_progress&&!c.synthetic_agent_runtime&&!c.agent_runtime_bridge&&!c.workspace_bridge&&!c.mutation&&!c.inbound_mcp_owner&&!c.agent_settings_owner);
  p.catalog=c.independent_chat_session;p.runtime=c.independent_agent_session;Ok(p)
 }
 fn call(&mut self,method:Method)->Result<Reply>{
  self.seq+=1;write_frame(self.input.as_mut().context("stdio closed")?,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:self.seq,method:Some(method)}))})?;
  let reply=read_frame(&mut self.output)?.context("daemon response")?;
  let Some(Direction::ApplicationResponse(res))=reply.direction else{panic!("unexpected reverse host effect")};assert_eq!(res.request_id,self.seq);Ok(res.result.context("result")?)
 }
 fn create(&mut self,id:&str)->Result<IndependentChatSummary>{let request=Method::CreateIndependentChat(CreateIndependentChat{owner_session:self.catalog.clone(),chat_id:id.into()});let Reply::IndependentChatCreated(s)=self.call(request)? else{panic!("create failed")};Ok(s)}
 fn status(&mut self,id:&str)->Result<IndependentAgentStatus>{
  let req=Method::IndependentAgentStatus(IndependentAgentStatusRequest{owner_session:self.runtime.clone(),chat_id:id.into()});
  let Reply::IndependentAgentStatus(s)=self.call(req)? else{panic!("standalone status failed")};assert_eq!(s.chat_id,id);assert_eq!(s.owner_session,self.runtime);Ok(s)
 }
 fn wait(&mut self,id:&str,stage:&str,f:impl Fn(&IndependentAgentStatus)->bool)->Result<IndependentAgentStatus>{
  let deadline=Instant::now()+Duration::from_secs(20);
  loop{
   let s=self.status(id)?;
   // Every polled cancellation capability must correspond to real text
   // from the currently admitted compiled-in peer; local Running/turn
   // admission alone does not mean session/prompt has reached it.
   assert!(!s.can_stop||(s.active_turn.is_some()&&s.active_agent_text.as_ref().is_some_and(|t|!t.is_empty())),"{stage}: stop exposed before peer acknowledgement");
   if f(&s){return Ok(s)}
   assert_ne!(s.phase,Phase::Failed as i32,"{stage}: actual standalone ACP failed (messages={}, outcome={}, archive_failed={}, active={}, reaped={})",s.message_count,s.last_outcome,s.archive_failed,s.active_turn.is_some(),s.worker_reaped);
   assert!(!s.archive_failed,"{stage}: normalized/physical archive failed");
   assert!(Instant::now()<deadline,"{stage}: expected actor state unavailable: phase {}, outcome {}, messages {}",s.phase,s.last_outcome,s.message_count);
   std::thread::sleep(Duration::from_millis(20));
  }
 }
 fn close(&mut self)->Result<()>{self.input.take();let deadline=Instant::now()+Duration::from_secs(10);loop{if let Some(s)=self.child.try_wait()?{assert!(s.success());return Ok(())}assert!(Instant::now()<deadline,"daemon failed to reap");std::thread::sleep(Duration::from_millis(20));}}
}
fn control(s:&IndependentAgentStatus,op:Operation,text:Option<&str>)->IndependentAgentControlRequest{
 IndependentAgentControlRequest{owner_session:s.owner_session.clone(),view_id:s.view_id.clone(),chat_id:s.chat_id.clone(),expected_catalog_revision:s.catalog_revision,session_epoch:s.session_epoch.clone(),active_turn:s.active_turn,operation:op as i32,text:text.map(str::to_owned)}
}
fn execute(p:&mut Peer,s:&IndependentAgentStatus,op:Operation,text:Option<&str>)->Result<IndependentAgentControlResult>{
 let Reply::IndependentAgentControlResult(r)=p.call(Method::IndependentAgentControl(control(s,op,text)))? else{panic!("actual control rejected")};assert!(r.accepted&&r.history_persisted);Ok(r)
}
fn phase(s:&IndependentAgentStatus,phase:Phase)->bool{s.phase==phase as i32}
#[test]
fn standalone_runtime_requires_fresh_fixture_and_explicit_dual_claim()->Result<()>{
 let temp=tempfile::tempdir()?;let parent=temp.path().canonicalize()?;let root=fixture_root(&parent);
 let mut unclaimed=Peer::fixture(&root,true,false)?;
 let id=uuid::Uuid::new_v4().to_string();unclaimed.create(&id)?;
 assert!(matches!(unclaimed.call(Method::IndependentAgentStatus(IndependentAgentStatusRequest{owner_session:String::new(),chat_id:id.clone()}))?,Reply::Error(e)if e.code==-32130));
 unclaimed.close()?;
 let mut ordinary=Command::new(env!("CARGO_BIN_EXE_litshopd"));ordinary.arg("--library").arg(root.join("library")).arg("--independent-chat-root").arg(root.join("config/litshop"));
 let mut ordinary=Peer::spawn(ordinary,true,true,true,false)?;assert!(matches!(ordinary.call(Method::IndependentAgentControl(IndependentAgentControlRequest::default()))?,Reply::Error(e)if e.code==-32130));
 ordinary.close()?;
 let status=Command::new(env!("CARGO_BIN_EXE_litshopd")).args(["--independent-agent-owner","allow","--independent-agent-rpc-root"]).arg(&root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
 assert!(!status.success(),"Existing storage cannot be adopted as an ACP fixture");
 let mixed=fixture_root(&parent);
 let status=Command::new(env!("CARGO_BIN_EXE_litshopd")).args(["--independent-agent-owner","allow","--independent-agent-rpc-root"]).arg(&mixed).arg("--library").arg(root.join("library")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
 assert!(!status.success());assert!(!mixed.exists());
 Ok(())
}
#[test]
fn actual_standalone_peer_start_send_stop_close_and_normalized_reopen()->Result<()>{
 let temp=tempfile::tempdir()?;let root=fixture_root(&temp.path().canonicalize()?);let mut p=Peer::fixture(&root,true,true)?;
 let id=uuid::Uuid::new_v4().to_string();let other=uuid::Uuid::new_v4().to_string();p.create(&id)?;p.create(&other)?;
 let initial=p.status(&id)?;assert!(phase(&initial,Phase::Disconnected)&&initial.can_start&&!initial.can_send&&initial.worker_reaped);
 let start=control(&initial,Operation::Start,None);execute(&mut p,&initial,Operation::Start,None)?;
 assert!(matches!(p.call(Method::IndependentAgentControl(start))?,Reply::Error(_)));
 let ready=p.wait(&id,"start",|s|phase(s,Phase::Ready)&&s.can_send)?;assert!(!ready.can_start);let epoch=ready.session_epoch.clone().unwrap();
 let rival=p.status(&other)?;assert!(!rival.can_start&&!rival.can_send&&rival.session_epoch.is_none());
 let ready=p.status(&id)?;let mut wrong=control(&ready,Operation::Send,Some("must not be admitted"));wrong.session_epoch=Some(uuid::Uuid::new_v4().to_string());
 assert!(matches!(p.call(Method::IndependentAgentControl(wrong))?,Reply::Error(_)));
 let ready=p.status(&id)?;let first_text="Actual ordinary ACP 中文";let first=execute(&mut p,&ready,Operation::Send,Some(first_text))?.admitted_turn.unwrap();
 let streaming=p.wait(&id,"first actual stream",|s|s.active_turn==Some(first)&&s.active_agent_text.as_deref()==Some("[Synthetic ACP fixture] "))?;
 assert!(streaming.can_stop&&!streaming.can_send);assert_eq!(streaming.message_count,1);
 let done=p.wait(&id,"first completed",|s|phase(s,Phase::Ready)&&s.last_outcome==IndependentAgentOutcome::Completed as i32&&s.can_send)?;
 assert_eq!(done.message_count,2);assert!(!done.archive_failed);
 let next=execute(&mut p,&done,Operation::Send,Some("cancel this actual request"))?.admitted_turn.unwrap();
 let running=p.wait(&id,"second peer acknowledged",|s|s.active_turn==Some(next)&&s.can_stop&&s.active_agent_text.as_deref()==Some("[Synthetic ACP fixture] "))?;
 execute(&mut p,&running,Operation::Stop,None)?;
 let cancelled=p.wait(&id,"cancel acknowledged",|s|phase(s,Phase::Ready)&&s.last_outcome==IndependentAgentOutcome::Cancelled as i32)?;
 assert!(cancelled.message_count>=3&&cancelled.message_count<=4);
 execute(&mut p,&cancelled,Operation::Close,None)?;
 let closed=p.wait(&id,"closed and reaped",|s|phase(s,Phase::Closed)&&s.worker_reaped&&s.can_start)?;
 assert_eq!(closed.session_epoch.as_deref(),Some(epoch.as_str()));let saved_count=closed.message_count;
 execute(&mut p,&closed,Operation::Start,None)?;
 let ready=p.wait(&id,"reopened",|s|phase(s,Phase::Ready)&&s.can_send)?;
 assert_ne!(ready.session_epoch.as_deref(),Some(epoch.as_str()));assert_eq!(ready.message_count,saved_count);
 // EOF actually cancels and reaps the new actor without replaying history.
 p.close()?;
 let db=ChatCatalog::open_readonly(&root.join("config/litshop/research-chats.sqlite3"))?;
 let saved=db.get(&id)?.context("durable history missing")?;assert!(saved.is_independent());assert_eq!(saved.body.messages.len(),saved_count as usize);
 assert_eq!(saved.body.messages[0],(true,first_text.into()));assert!(!saved.body.messages[1].0&&saved.body.messages[1].1.contains(first_text));
 assert_eq!(saved.body.messages[2],(true,"cancel this actual request".into()));
 assert!(db.get(&other)?.unwrap().body.messages.is_empty());assert!(!root.join("studies").exists());
 Ok(())
}
