//! Private stdio owner capability for standalone conversation metadata,
//! immutable display text and explicit creation. Never opens or resumes ACP.
use crate::{roots::RootBinding,*};
use litshop_research::{agent_chat_catalog::{ChatBody,ChatCatalog,ChatHeader,ChatMessageCursor,MAX_CHAT_PAGE_CHUNKS},study_project::validate_disjoint};
use std::path::{Path,PathBuf};
use uuid::Uuid;
type Wire<T>=Result<T,RpcError>;
const DB:&str="research-chats.sqlite3";
const MAX_LIST:u32=32;
const MAX_CHUNKS:u32=MAX_CHAT_PAGE_CHUNKS as u32;
fn invalid()->RpcError{RpcError::new(-32602,"Invalid standalone conversation parameters")}
fn denied()->RpcError{RpcError::new(-32120,"Standalone conversation owner scope unavailable")}
fn changed()->RpcError{RpcError::new(-32121,"Conversation changed; reload the list")}
/// The fixed ordinary conversation catalog controls, shared by the actual
/// owner and host-only retained native root proof. Missing DB/sidecars are
/// valid for a first explicit creation; this check never creates or opens
/// catalog storage and confers no read/write/launch authority.
pub(crate) fn verify_catalog_root(root:&RootBinding)->anyhow::Result<()>{
    root.verify()?;
    for name in [DB,"research-chats.sqlite3-wal","research-chats.sqlite3-shm","research-chats.sqlite3-journal"]{root.verify_optional_plain_file(name)?;}
    root.verify()
}
fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s)}
pub(crate) struct Owner {root:RootBinding,workspace_base:Option<RootBinding>,session:String,active:bool}
impl Owner{
    pub(crate) fn new(root:&Path,base:Option<&Path>,library:&RootBinding,studies:Option<&RootBinding>)->anyhow::Result<Self>{
        let root=RootBinding::open(root)?;
        let workspace_base=base.map(RootBinding::open).transpose()?;
        validate_disjoint(root.path(),library.path())?;
        if let Some(studies)=studies{validate_disjoint(root.path(),studies.path())?;}
        if let Some(base)=&workspace_base{
            validate_disjoint(base.path(),root.path())?;
            validate_disjoint(base.path(),library.path())?;
            if let Some(studies)=studies{validate_disjoint(base.path(),studies.path())?;}
        }
        let this=Self{root,workspace_base,session:Uuid::new_v4().to_string(),active:false};
        this.revalidate()?;Ok(this)
    }
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>){self.active=host.is_some_and(|h|h.independent_chat_owner);}
    /// Trusted native WebView startup only. No workspace base or writable
    /// owner mode may be activated for this in-process archival reader.
    pub(crate) fn activate_native_webview_read(&mut self)->anyhow::Result<()>{
        anyhow::ensure!(!self.active&&self.workspace_base.is_none(),"Dedicated read-only conversation catalog required");
        self.revalidate()?;self.active=true;Ok(())
    }
    /// Recheck the actual existing catalog root and optional SQLite objects,
    /// not a cached label or merely an active flag. No schema initialization.
    pub(crate) fn native_webview_root_binding(&self)->&RootBinding{&self.root}
    pub(crate) fn native_webview_read_current(&self)->bool{
        self.active&&self.workspace_base.is_none()&&self.revalidate().is_ok()
    }
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn writable(&self)->bool{self.active&&self.workspace_base.is_some()}
    pub(crate) fn session(&self)->&str{if self.active{&self.session}else{""}}
    fn revalidate(&self)->anyhow::Result<()>{
        verify_catalog_root(&self.root)?;
        if let Some(base)=&self.workspace_base{base.verify()?;}
        Ok(())
    }
    fn authorize(&self,session:&str)->Wire<()>{
        if !self.active||session!=self.session{return Err(denied())}
        self.revalidate().map_err(|_|denied())
    }
    fn read_db(&self)->Wire<Option<ChatCatalog>>{
        let path=self.root.path().join(DB);
        match std::fs::symlink_metadata(&path){
            Ok(_)=>ChatCatalog::open_readonly(&path).map(Some).map_err(|_|denied()),
            Err(e)if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),
            Err(_)=>Err(denied()),
        }
    }
    fn summary(&self,db:&ChatCatalog,r:&ChatHeader)->Wire<IndependentChatSummary>{
        if !r.is_independent()||!uuid(&r.id)||r.revision==0||r.title.len()>4096{return Err(denied())}
        // Only a local verified binding state, never the path or its contents.
        let ready=db.independent_workspace(&r.id).is_ok_and(|path|{
            self.workspace_base.as_ref().is_none_or(|base|path==base.path().join(&r.id).join("workspace"))
        });
        let title=r.title.chars().filter(|c|!c.is_control()).collect();
        Ok(IndependentChatSummary{chat_id:r.id.clone(),revision:r.revision,title,message_count:r.message_count.try_into().map_err(|_|denied())?,
            workspace_state:(if ready{IndependentWorkspaceState::Ready}else{IndependentWorkspaceState::Unavailable}) as i32})
    }
    pub(crate) fn list(&self,req:ListIndependentChats)->Wire<IndependentChatPage>{
        self.authorize(&req.owner_session)?;
        if !(1..=MAX_LIST).contains(&req.limit)||req.before.is_some_and(|u|u==0||u>i64::MAX as u64){return Err(invalid())}
        let Some(db)=self.read_db()?else{return Ok(IndependentChatPage{chats:vec![],next_before:None})};
        let (rows,next)=db.list_independent_headers_page(req.before.map(|u|u as i64),req.limit as usize).map_err(|_|denied())?;
        let chats=rows.iter().map(|r|self.summary(&db,r)).collect::<Wire<Vec<_>>>()?;
        self.revalidate().map_err(|_|denied())?;
        Ok(IndependentChatPage{chats,next_before:next.map(|v|v as u64)})
    }
    pub(crate) fn read(&self,req:ReadIndependentChat)->Wire<IndependentChatHistory>{
        self.authorize(&req.owner_session)?;
        if !uuid(&req.chat_id)||req.expected_revision==0||!(1..=MAX_CHUNKS).contains(&req.limit){return Err(invalid())}
        let db=self.read_db()?.ok_or_else(changed)?;
        let row=db.get_header(&req.chat_id).map_err(|_|denied())?.filter(|r|r.is_independent()&&r.revision==req.expected_revision).ok_or_else(changed)?;
        let cursor=req.cursor.unwrap_or_default();
        let page=db.read_message_page(&req.chat_id,req.expected_revision,ChatMessageCursor{message_index:cursor.message_index as usize,byte_offset:cursor.byte_offset as usize},req.limit as usize)
            .map_err(|_|invalid())?.filter(|p|p.header==row&&p.header.is_independent()).ok_or_else(changed)?;
        let summary=self.summary(&db,&row)?;
        let chunks=page.chunks.into_iter().map(|c|IndependentChatText{message_index:c.message_index as u32,byte_offset:c.byte_offset as u32,human:c.human,text:c.text,message_complete:c.message_complete}).collect();
        let next=page.next.map(|c|IndependentChatCursor{message_index:c.message_index as u32,byte_offset:c.byte_offset as u32});
        self.revalidate().map_err(|_|denied())?;
        // Recheck only the metadata; the indexed page already validated the
        // requested revision and message chain boundary in one read transaction.
        if !db.get_header(&req.chat_id).map_err(|_|denied())?.is_some_and(|r|r==row){return Err(changed())}
        Ok(IndependentChatHistory{summary:Some(summary),chunks,next})
    }
    pub(crate) fn create(&self,library:&RootBinding,req:CreateIndependentChat)->Wire<IndependentChatSummary>{
        self.authorize(&req.owner_session)?;
        let base=self.workspace_base.as_ref().ok_or_else(denied)?;
        if !uuid(&req.chat_id){return Err(invalid())}
        library.verify_projection().map_err(|_|denied())?;
        let db_path:PathBuf=self.root.path().join(DB);
        let mut db=ChatCatalog::open(&db_path).map_err(|_|denied())?;
        let _presence=db.hold(&req.chat_id).map_err(|_|denied())?;
        self.revalidate().map_err(|_|denied())?;
        // Stable caller-generated idempotency ID. A retry never creates a
        // second workspace nor replaces an existing record.
        if let Some(existing)=db.get_header(&req.chat_id).map_err(|_|denied())?{
            if !existing.is_independent(){return Err(changed())}
        }else{
            let body=ChatBody{title:String::new(),draft:String::new(),messages:vec![],workspace_policy:None};
            db.insert_independent_at(&req.chat_id,&body,base.path(),library.path(),true).map_err(|_|denied())?;
        };
        self.revalidate().map_err(|_|denied())?;
        let row=db.get_header(&req.chat_id).map_err(|_|denied())?.ok_or_else(changed)?;
        let summary=self.summary(&db,&row)?;
        if summary.workspace_state!=IndependentWorkspaceState::Ready as i32{return Err(changed())}
        Ok(summary)
    }
}
