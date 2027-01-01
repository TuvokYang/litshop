//! Exercise the real daemon and the compiled-in ACP fixture peer. The peer
//! supplies deterministic text; there is no commercial model, account or
//! research task. The isolated child uses the same ordinary SessionManager
//! and ChatCatalog write path as the native desktop.
#![cfg(unix)]
use anyhow::{Context,Result};
use litshop_rpc::{application_request::Method,application_response::Result as Reply,frame::Direction,*};
use litshop_research::agent_chat_catalog::{ChatBody,ChatCatalog};
use std::{path::{Path,PathBuf},process::{Child,ChildStdin,ChildStdout,Command,Stdio},time::{Duration,Instant}};
struct Peer{child:Child,input:Option<ChildStdin>,output:ChildStdout,id:u64,session:String}
impl Drop for Peer{fn drop(&mut self){self.input.take();let until=Instant::now()+Duration::from_secs(5);loop{if self.child.try_wait().ok().flatten().is_some(){return}if Instant::now()>=until{let _=self.child.kill();let _=self.child.wait();return}std::thread::sleep(Duration::from_millis(20));}}}
impl Peer{
 fn spawn(root:&Path,with_base:bool,claim:bool)->Result<Self>{
  let mut cmd=Command::new(env!("CARGO_BIN_EXE_litshopd"));cmd.arg("--library").arg(root.join("library")).arg("--independent-chat-root").arg(root.join("config/litshop"));
  if with_base{cmd.arg("--independent-chat-workspace-base").arg(root.join("chats"));}
  let mut child=cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
  let input=child.stdin.take();let output=child.stdout.take().context("daemon output")?;let mut peer=Self{child,input,output,id:0,session:String::new()};
  let Reply::Capabilities(c)=peer.call(Method::Initialize(Initialize{protocol_version:1,client_name:"ordinary chat scoped acceptance".into(),host:Some(HostCapabilities{independent_chat_owner:claim,..Default::default()})}))? else{panic!("initialize failed")};
  assert_eq!(c.independent_chat_read,claim);assert_eq!(c.independent_chat_create,claim&&with_base);assert!(!c.agent_runtime_bridge&&!c.workspace_bridge&&!c.mutation&&!c.synthetic_agent_runtime);
  peer.session=c.independent_chat_session;assert_eq!(peer.session.is_empty(),!claim);Ok(peer)
 }
 fn call(&mut self,method:Method)->Result<Reply>{
  self.id+=1;write_frame(self.input.as_mut().context("owner closed")?,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:self.id,method:Some(method)}))})?;
  let answer=read_frame(&mut self.output)?.context("daemon answer")?;let Some(Direction::ApplicationResponse(r))=answer.direction else{panic!("unexpected host request")};assert_eq!(r.request_id,self.id);Ok(r.result.context("response result")?)
 }
 fn list(&mut self)->Result<IndependentChatPage>{let req=Method::ListIndependentChats(ListIndependentChats{owner_session:self.session.clone(),limit:32,before:None});let Reply::IndependentChatPage(p)=self.call(req)? else{panic!("list failed")};Ok(p)}
 fn create(&mut self,id:&str)->Result<IndependentChatSummary>{let req=Method::CreateIndependentChat(CreateIndependentChat{owner_session:self.session.clone(),chat_id:id.into()});let Reply::IndependentChatCreated(s)=self.call(req)? else{panic!("create failed")};Ok(s)}
 fn read(&mut self,row:&IndependentChatSummary,cursor:Option<IndependentChatCursor>)->Result<IndependentChatHistory>{let req=Method::ReadIndependentChat(ReadIndependentChat{owner_session:self.session.clone(),chat_id:row.chat_id.clone(),expected_revision:row.revision,cursor,limit:32});let Reply::IndependentChatHistory(h)=self.call(req)? else{panic!("history failed")};Ok(h)}
}
fn fresh(root:&Path)->Result<()>{
 drop(litshop_core::Library::open(&root.join("library"))?);
 for name in ["config/litshop","chats","home","tmp"]{std::fs::create_dir_all(root.join(name))?;}
 Ok(())
}
#[test]
fn reviewed_ordinary_catalog_creation_history_and_reopen()->Result<()>{
 let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;fresh(&root)?;
 let db_path=root.join("config/litshop/research-chats.sqlite3");
 let id=uuid::Uuid::new_v4().to_string();
 {
  let mut unclaimed=Peer::spawn(&root,true,false)?;
  assert!(matches!(unclaimed.call(Method::ListIndependentChats(ListIndependentChats{owner_session:String::new(),limit:32,before:None}))?,Reply::Error(_)));
 }
 {
  let mut reader=Peer::spawn(&root,false,true)?;
  assert!(reader.list()?.chats.is_empty());assert!(!db_path.exists());
  let session=reader.session.clone();assert!(matches!(reader.call(Method::CreateIndependentChat(CreateIndependentChat{owner_session:session,chat_id:id.clone()}))?,Reply::Error(_)));
 }
 let mut owner=Peer::spawn(&root,true,true)?;
 let created=owner.create(&id)?;assert_eq!(created.revision,1);assert_eq!(created.workspace_state,IndependentWorkspaceState::Ready as i32);
 assert!(root.join("chats").join(&id).join("workspace").join("tmp").is_dir());
 assert_eq!(owner.create(&id)?,created);assert_eq!(owner.list()?.chats,vec![created.clone()]);
 // The actual ACP fixture process runs under a separate isolated test child;
 // avoid changing process-wide user HOME/config in concurrent test workers.
 let result=Command::new(std::env::current_exe()?).args(["--exact","standalone_acp_fixture_worker","--ignored","--nocapture"])
  .env_clear().env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config")).env("TMPDIR",root.join("tmp"))
  .env("LITSHOP_STANDALONE_FIXTURE_ROOT",&root).env("LITSHOP_STANDALONE_FIXTURE_ID",&id).output()?;
 assert!(result.status.success(),"isolated ordinary ACP fixture worker failed");
 let saved=owner.list()?.chats;assert_eq!(saved.len(),1);let row=&saved[0];assert_eq!(row.message_count,3);assert!(row.revision>created.revision);
 assert!(matches!(owner.call(Method::ReadIndependentChat(ReadIndependentChat{owner_session:owner.session.clone(),chat_id:id.clone(),expected_revision:created.revision,cursor:None,limit:32}))?,Reply::Error(_)));
 let mut cursor=None;let mut messages=Vec::<(bool,String)>::new();
 loop{let page=owner.read(row,cursor.clone())?;assert_eq!(page.summary.as_ref(),Some(row));for chunk in page.chunks{
  if chunk.byte_offset==0{messages.push((chunk.human,String::new()));}
  let last=messages.last_mut().unwrap();assert_eq!(last.0,chunk.human);assert_eq!(last.1.len(),chunk.byte_offset as usize);last.1.push_str(&chunk.text);
 }cursor=page.next;if cursor.is_none(){break}}
 assert_eq!(messages[0],(true,"Standalone actual ACP \u{4e2d}\u{6587}".into()));
 assert!(!messages[1].0&&messages[1].1.contains("Standalone actual ACP"));
 assert_eq!(messages[2],(true,"\u{6587}\u{1f642}".repeat(48_000)));
 let db=ChatCatalog::open_readonly(&db_path)?;assert_eq!(db.get(&id)?.unwrap().body.messages,messages);drop(db);drop(owner);
 let mut reader=Peer::spawn(&root,false,true)?;assert_eq!(reader.list()?.chats,vec![row.clone()]);
 let other=uuid::Uuid::new_v4().to_string();let mut db=ChatCatalog::open(&db_path)?;
 db.import_legacy(&other,&ChatBody{title:"Imported history, no ordinary workspace".into(),..Default::default()})?;drop(db);assert_eq!(reader.list()?.chats,vec![row.clone()]);
 // Actual lost workspace state (do not relocate/adopt path implicitly).
 std::fs::rename(root.join("chats").join(&id).join("workspace"),root.join("chats").join(&id).join("workspace-retired"))?;
 assert_eq!(reader.list()?.chats[0].workspace_state,IndependentWorkspaceState::Unavailable as i32);
 Ok(())
}
#[test]
#[ignore="only launched as an explicitly isolated fixture child"]
fn standalone_acp_fixture_worker()->Result<()>{
 use litshop_plugins::{acp::AcpSessionSetup,acp_sessions::{SessionManager,SessionPhase},agent_profiles::{AgentProfile,AgentRegistry}};
 let root=PathBuf::from(std::env::var_os("LITSHOP_STANDALONE_FIXTURE_ROOT").context("fixture root required")?);let id=std::env::var("LITSHOP_STANDALONE_FIXTURE_ID")?;
 let expected=root.join("config/litshop/agent-profiles.json");assert_eq!(litshop_plugins::agent_profiles::default_registry_path()?,expected);
 let mut profile=AgentProfile::new("Literal synthetic peer".into(),PathBuf::from(env!("CARGO_BIN_EXE_litshopd")).canonicalize()?)?;
 profile.args=vec!["--synthetic-acp-peer-v1".into()];profile.timeout_seconds=10;
 let mut profiles=AgentRegistry::load(&expected)?;profiles.insert(profile.clone())?;profiles.save(&expected)?;
 let mut db=ChatCatalog::open(&root.join("config/litshop/research-chats.sqlite3"))?;let presence=db.hold(&id)?;
 let row=db.get(&id)?.context("actual created conversation missing")?;assert!(row.is_independent());let mut body=row.body;
 let mut manager=SessionManager::new();
 manager.open_new_with_setup(id.clone(),profile.review()?,vec![],AcpSessionSetup::default().for_independent_chat(&id)?,true,|_|None)?;
 let wait=|m:&SessionManager,f:&dyn Fn(&litshop_plugins::acp_sessions::SessionStatus)->bool|->Result<()>{
  let deadline=Instant::now()+Duration::from_secs(20);loop{let state=m.status(&id).context("fixture session disappeared")?;if f(&state){return Ok(())}anyhow::ensure!(!matches!(state.phase,SessionPhase::Failed|SessionPhase::Closed)&&Instant::now()<deadline,"fixture session unavailable");std::thread::sleep(Duration::from_millis(25));}
 };
 wait(&manager,&|s|s.phase==SessionPhase::Ready)?;
 let prompt="Standalone actual ACP \u{4e2d}\u{6587}";let turn=manager.send(&id,prompt.into(),true)?;
 wait(&manager,&|s|s.completed_turn==Some(turn))?;
 let result=manager.last_turn(&id).context("actual ACP turn missing")?;assert_eq!(result.turn,turn);assert_eq!(result.result.stop_reason,"end_turn");
 body.messages.push((true,prompt.into()));body.messages.push((false,result.result.text));body.messages.push((true,"\u{6587}\u{1f642}".repeat(48_000)));
 body.title="Standalone conversation".into();db.save_held(&presence,row.revision,&body)?;
 let epoch=manager.status(&id).unwrap().session_epoch;manager.close(&id)?;let deadline=Instant::now()+Duration::from_secs(10);
 while !manager.worker_reaped(&id,&epoch){anyhow::ensure!(Instant::now()<deadline,"fixture worker not reaped");std::thread::sleep(Duration::from_millis(25));}
 Ok(())
}
