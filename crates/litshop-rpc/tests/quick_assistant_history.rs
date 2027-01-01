//! Real private daemon stdio, persisted Quick Assistant writer and bounded
//! archive pages. No ACP process, provider, workspace action or fake output.
#![cfg(unix)]
use anyhow::{Context,Result};
use litshop_rpc::{application_request::Method,application_response::Result as Reply,frame::Direction,*};
use litshop_plugins::execution_result_guard::ResultGuard;
use litshop_research::agent_chat_catalog::{ChatBody,ChatCatalog,QuickChatOutcome,QuickChatWriter};
use std::{path::Path,process::{Child,ChildStdin,ChildStdout,Command,Stdio},time::{Duration,Instant}};
struct Peer{child:Child,input:Option<ChildStdin>,output:ChildStdout,id:u64,session:String}
impl Drop for Peer{fn drop(&mut self){self.input.take();let until=Instant::now()+Duration::from_secs(5);loop{if self.child.try_wait().ok().flatten().is_some(){return}if Instant::now()>=until{let _=self.child.kill();let _=self.child.wait();return}std::thread::sleep(Duration::from_millis(20));}}}
impl Peer{
    fn spawn(root:&Path,reviewed:bool,claim:bool)->Result<Self>{
        let mut cmd=Command::new(env!("CARGO_BIN_EXE_litshopd"));cmd.arg("--library").arg(root.join("library"));
        if reviewed{cmd.arg("--quick-assistant-history-root").arg(root.join("config/litshop"));}
        let mut child=cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let input=child.stdin.take();let output=child.stdout.take().context("daemon output")?;
        let mut peer=Self{child,input,output,id:0,session:String::new()};
        let Reply::Capabilities(c)=peer.call(Method::Initialize(Initialize{protocol_version:1,client_name:"quick archive scoped acceptance".into(),host:Some(HostCapabilities{quick_assistant_history_owner:claim,..Default::default()})}))? else{panic!("initialize failed")};
        assert_eq!(c.quick_assistant_history_read,reviewed&&claim);assert_eq!(!c.quick_assistant_history_session.is_empty(),reviewed&&claim);
        assert!(!c.independent_chat_read&&!c.independent_chat_create&&!c.native_independent_agent_owner&&!c.independent_agent_runtime&&!c.native_research_owner&&!c.mutation&&!c.workspace_bridge&&!c.agent_runtime_bridge);
        peer.session=c.quick_assistant_history_session;Ok(peer)
    }
    fn call(&mut self,method:Method)->Result<Reply>{
        self.id+=1;write_frame(self.input.as_mut().context("owner closed")?,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:self.id,method:Some(method)}))})?;
        let frame=read_frame(&mut self.output)?.context("daemon response")?;let Some(Direction::ApplicationResponse(r))=frame.direction else{panic!("unexpected reverse host action")};
        assert_eq!(r.request_id,self.id);Ok(r.result.context("response result")?)
    }
    fn list_with(&mut self,session:String,before:Option<u64>,limit:u32)->Result<Reply>{self.call(Method::ListQuickAssistantArchives(ListQuickAssistantArchives{owner_session:session,before,limit}))}
    fn read(&mut self,id:&str,revision:u64,cursor:Option<IndependentChatCursor>)->Result<Reply>{self.call(Method::ReadQuickAssistantArchive(ReadQuickAssistantArchive{owner_session:self.session.clone(),chat_id:id.into(),expected_revision:revision,cursor,limit:1}))}
}
#[test]
fn private_quick_history_real_archive_scope_revision_pages_and_artifact_index()->Result<()>{
    let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
    drop(litshop_core::Library::open(&root.join("library"))?);std::fs::create_dir_all(root.join("config/litshop"))?;
    let path=root.join("config/litshop/research-chats.sqlite3");let mut db=ChatCatalog::open(&path)?;let guard=ResultGuard::default();
    let legacy=ChatCatalog::new_id();db.import_legacy(&legacy,&ChatBody{title:"Legacy not quick".into(),..Default::default()})?;
    let id=ChatCatalog::new_id();let actor=ChatCatalog::new_id();let mut writer=QuickChatWriter::create(&mut db,&id,"Quick",&guard)?;
    writer.bind_actor(&mut db,&actor)?;writer.append_admitted_user(&mut db,&actor,1,"Actual stored question",&guard)?;
    writer.complete_turn(&mut db,&actor,1,QuickChatOutcome::Completed,"Actual stored answer",&guard)?;let archive=writer.finish(&mut db,QuickChatOutcome::Closed)?;
    let pending=ChatCatalog::new_id();let mut pending_writer=QuickChatWriter::create(&mut db,&pending,"Unfinished",&guard)?;
    let pending_actor=ChatCatalog::new_id();pending_writer.bind_actor(&mut db,&pending_actor)?;pending_writer.append_admitted_user(&mut db,&pending_actor,1,"Not archived",&guard)?;
    let mut ordinary=Peer::spawn(&root,false,true)?;assert!(matches!(ordinary.list_with(String::new(),None,1)?,Reply::Error(_)));drop(ordinary);
    let mut unclaimed=Peer::spawn(&root,true,false)?;assert!(matches!(unclaimed.list_with(String::new(),None,1)?,Reply::Error(_)));drop(unclaimed);
    let mut peer=Peer::spawn(&root,true,true)?;let session=peer.session.clone();
    assert!(matches!(peer.list_with(ChatCatalog::new_id(),None,1)?,Reply::Error(_)));
    assert!(matches!(peer.list_with(session.clone(),None,0)?,Reply::Error(_)));
    let Reply::QuickAssistantArchivePage(list)=peer.list_with(session.clone(),None,32)? else{panic!("archive list failed")};
    assert_eq!(list.chats.len(),1);assert!(list.next_before.is_none());let row=&list.chats[0];
    assert_eq!(row.chat_id,id);assert_eq!(row.revision,archive.revision());assert_eq!(row.message_count,2);assert_eq!(row.outcome,QuickAssistantArchiveOutcome::Closed as i32);
    assert!(matches!(peer.read(&id,row.revision+1,None)?,Reply::Error(_)));assert!(matches!(peer.read(&pending,pending_writer.header().revision,None)?,Reply::Error(_)));assert!(matches!(peer.read(&legacy,1,None)?,Reply::Error(_)));
    let Reply::QuickAssistantArchiveHistory(first)=peer.read(&id,row.revision,None)? else{panic!("archive read failed")};assert_eq!(first.summary.as_ref(),Some(row));assert!(first.chunks[0].human);assert_eq!(first.chunks[0].text,"Actual stored question");
    let Reply::QuickAssistantArchiveHistory(second)=peer.read(&id,row.revision,first.next)? else{panic!("archive read failed")};assert!(!second.chunks[0].human);assert_eq!(second.chunks[0].text,"Actual stored answer");assert!(second.next.is_none());
    let req=ListQuickAssistantArtifacts{owner_session:session.clone(),chat_id:id.clone(),expected_revision:row.revision};
    let Reply::QuickAssistantArtifactIndex(index)=peer.call(Method::ListQuickAssistantArtifacts(req))? else{panic!("artifact index failed")};assert_eq!(index.summary.as_ref(),Some(row));assert!(index.artifacts.is_empty());
    // The ordinary reader must still refuse Quick origin, even with this
    // separately scoped owner session string.
    assert!(matches!(peer.call(Method::ReadIndependentChat(ReadIndependentChat{owner_session:session.clone(),chat_id:id.clone(),expected_revision:row.revision,cursor:None,limit:1}))?,Reply::Error(_)));
    // A new catalog inode at the same spelling is not the reviewed scope.
    // Use the exact same valid SQLite bytes, so a header/revision-only check
    // could not distinguish it. No writes from these old handles afterward.
    drop(pending_writer);drop(db);
    let old=root.join("config/litshop/old-catalog.sqlite3");std::fs::rename(&path,&old)?;std::fs::copy(&old,&path)?;
    assert!(matches!(peer.list_with(session.clone(),None,32)?,Reply::Error(_)));
    assert!(matches!(peer.read(&id,row.revision,None)?,Reply::Error(_)));
    assert!(matches!(peer.call(Method::ListQuickAssistantArtifacts(ListQuickAssistantArtifacts{owner_session:session,chat_id:id,expected_revision:row.revision}))?,Reply::Error(_)));
    drop(peer);
    // A newly reviewed owner may inspect the copy; replacing the root
    // itself then invalidates this new session independently.
    let mut renewed=Peer::spawn(&root,true,true)?;let session=renewed.session.clone();
    assert!(matches!(renewed.list_with(session.clone(),None,32)?,Reply::QuickAssistantArchivePage(_)));
    std::fs::rename(root.join("config/litshop"),root.join("old_config"))?;std::fs::create_dir(root.join("config/litshop"))?;
    assert!(matches!(renewed.list_with(session,None,32)?,Reply::Error(_)));assert!(!root.join("config/litshop/research-chats.sqlite3").exists());
    Ok(())
}
#[test]
fn absent_catalog_scope_does_not_silently_adopt_new_sqlite_file()->Result<()>{
    let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
    drop(litshop_core::Library::open(&root.join("library"))?);std::fs::create_dir_all(root.join("config/litshop"))?;
    let mut peer=Peer::spawn(&root,true,true)?;let token=peer.session.clone();
    let Reply::QuickAssistantArchivePage(page)=peer.list_with(token.clone(),None,32)?else{panic!("Missing catalog should be a genuine empty page")};assert!(page.chats.is_empty());
    let path=root.join("config/litshop/research-chats.sqlite3");assert!(!path.exists());drop(ChatCatalog::open(&path)?);
    assert!(matches!(peer.list_with(token,None,32)?,Reply::Error(_)));drop(peer);
    let mut fresh=Peer::spawn(&root,true,true)?;let token=fresh.session.clone();
    let Reply::QuickAssistantArchivePage(page)=fresh.list_with(token,None,32)?else{panic!("Renewed review failed")};assert!(page.chats.is_empty());Ok(())
}
