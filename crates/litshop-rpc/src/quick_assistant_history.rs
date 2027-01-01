//! Dedicated private stdio archival scope. No live controls, path parameters,
//! artifact contents, workspace, actor identity or authorization are returned.
use crate::{roots::RootBinding,*};
use litshop_plugins::execution_result_guard::ResultGuard;
use litshop_research::{agent_chat_catalog::{ChatCatalog,ChatMessageCursor,FinalizedQuickChat,QuickChatOutcome,MAX_CHAT_PAGE_CHUNKS},study_project::validate_disjoint};
use std::path::Path;
use uuid::Uuid;
type Wire<T>=Result<T,RpcError>;
const DB:&str="research-chats.sqlite3";
const MAX_LIST:u32=32;
fn invalid()->RpcError{RpcError::new(-32170,"Invalid Quick Assistant history request")}
pub(crate) fn denied()->RpcError{RpcError::new(-32171,"Quick Assistant history owner scope unavailable")}
fn changed()->RpcError{RpcError::new(-32172,"Quick Assistant archive unavailable or changed")}
fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s)}
fn display_text(s:&str,max:usize)->Wire<()>{
    if s.len()>max||s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')){return Err(denied())}
    // Existing archive writer validated complete messages before persistence.
    // Reuse the baseline disclosure guard on each returned display field;
    // do not expose diagnostics or claim arbitrary local DB tamper immunity.
    ResultGuard::default().check_bytes(s.as_bytes()).map_err(|_|denied())
}
fn summary(row:&FinalizedQuickChat)->Wire<QuickAssistantArchiveSummary>{
    let h=&row.header;
    if !h.readonly||h.project.is_some()||!uuid(&h.id)||h.revision==0{return Err(denied())}
    display_text(&h.title,4096)?;
    let outcome=match row.outcome{
        QuickChatOutcome::Completed=>QuickAssistantArchiveOutcome::Completed,
        QuickChatOutcome::Cancelled=>QuickAssistantArchiveOutcome::Cancelled,
        QuickChatOutcome::Interrupted=>QuickAssistantArchiveOutcome::Interrupted,
        QuickChatOutcome::Failed=>QuickAssistantArchiveOutcome::Failed,
        QuickChatOutcome::Closed=>QuickAssistantArchiveOutcome::Closed,
    };
    Ok(QuickAssistantArchiveSummary{chat_id:h.id.clone(),revision:h.revision,title:h.title.clone(),message_count:h.message_count.try_into().map_err(|_|denied())?,outcome:outcome as i32})
}
pub(crate) struct Owner{root:RootBinding,library:RootBinding,catalog:Option<ChatCatalog>,session:String,active:bool}
impl Owner{
    pub(crate) fn new(root:&Path,library:&RootBinding)->anyhow::Result<Self>{
        let root=RootBinding::open(root)?;validate_disjoint(root.path(),library.path())?;
        library.verify_projection()?;Self::verify_catalog_paths(&root)?;
        // Retain one read-only connection and its QuickCatalogBinding for
        // this session. Never silently adopt a replaced SQLite file or an
        // initially absent catalog that later appears at the same spelling.
        let path=root.path().join(DB);
        let catalog=match std::fs::symlink_metadata(&path){
            Ok(_)=>Some(ChatCatalog::open_readonly(&path)?),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,
            Err(e)=>return Err(e.into()),
        };
        let this=Self{root,library:library.clone(),catalog,session:Uuid::new_v4().to_string(),active:false};this.revalidate()?;Ok(this)
    }
    pub(crate) fn activate(&mut self,host:Option<&HostCapabilities>){self.active=host.is_some_and(|h|h.quick_assistant_history_owner);}
    pub(crate) fn active(&self)->bool{self.active}
    pub(crate) fn session(&self)->&str{if self.active{&self.session}else{""}}
    fn verify_catalog_paths(root:&RootBinding)->anyhow::Result<()>{
        root.verify()?;
        for name in [DB,"research-chats.sqlite3-wal","research-chats.sqlite3-shm","research-chats.sqlite3-journal"]{root.verify_optional_plain_file(name)?;}
        Ok(())
    }
    fn revalidate(&self)->anyhow::Result<()>{
        self.library.verify_projection()?;Self::verify_catalog_paths(&self.root)?;
        if let Some(db)=&self.catalog{db.verify_quick_archive_read_scope()?;}else{
            match std::fs::symlink_metadata(self.root.path().join(DB)){
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                _=>anyhow::bail!("Quick Assistant history catalog changed; renew reviewed owner scope"),
            }
        }
        Ok(())
    }
    fn authorize(&self,session:&str)->Wire<()>{
        if !self.active||session!=self.session{return Err(denied())}self.revalidate().map_err(|_|denied())
    }
    fn read_db(&self)->Wire<Option<&ChatCatalog>>{
        self.revalidate().map_err(|_|denied())?;Ok(self.catalog.as_ref())
    }
    pub(crate) fn list(&self,req:ListQuickAssistantArchives)->Wire<QuickAssistantArchivePage>{
        self.authorize(&req.owner_session)?;
        if !(1..=MAX_LIST).contains(&req.limit)||req.before.is_some_and(|v|v==0||v>i64::MAX as u64){return Err(invalid())}
        let Some(db)=self.read_db()?else{self.revalidate().map_err(|_|denied())?;return Ok(QuickAssistantArchivePage{chats:vec![],next_before:None})};
        let (rows,next)=db.list_finalized_quick_chats_page(req.before.map(|v|v as i64),req.limit as usize).map_err(|_|denied())?;
        let chats=rows.iter().map(summary).collect::<Wire<Vec<_>>>()?;
        self.revalidate().map_err(|_|denied())?;
        Ok(QuickAssistantArchivePage{chats,next_before:next.map(|v|v as u64)})
    }
    pub(crate) fn read(&self,req:ReadQuickAssistantArchive)->Wire<QuickAssistantArchiveHistory>{
        self.authorize(&req.owner_session)?;
        if !uuid(&req.chat_id)||req.expected_revision==0||!(1..=MAX_CHAT_PAGE_CHUNKS as u32).contains(&req.limit){return Err(invalid())}
        let db=self.read_db()?.ok_or_else(changed)?;let cursor=req.cursor.unwrap_or_default();
        let (row,page)=db.read_finalized_quick_message_page(&req.chat_id,req.expected_revision,ChatMessageCursor{message_index:cursor.message_index as usize,byte_offset:cursor.byte_offset as usize},req.limit as usize)
            .map_err(|_|invalid())?.ok_or_else(changed)?;
        let summary=summary(&row)?;
        let chunks=page.chunks.into_iter().map(|c|{
            display_text(&c.text,litshop_research::agent_chat_catalog::MAX_CHAT_CHUNK_BYTES)?;
            Ok(IndependentChatText{message_index:c.message_index.try_into().map_err(|_|denied())?,byte_offset:c.byte_offset.try_into().map_err(|_|denied())?,human:c.human,text:c.text,message_complete:c.message_complete})
        }).collect::<Wire<Vec<_>>>()?;
        let next=page.next.map(|c|IndependentChatCursor{message_index:c.message_index as u32,byte_offset:c.byte_offset as u32});
        self.revalidate().map_err(|_|denied())?;
        if db.finalized_quick_chat(&req.chat_id).map_err(|_|denied())?.as_ref()!=Some(&row){return Err(changed())}
        Ok(QuickAssistantArchiveHistory{summary:Some(summary),chunks,next})
    }
    pub(crate) fn artifacts(&self,req:ListQuickAssistantArtifacts)->Wire<QuickAssistantArtifactIndex>{
        self.authorize(&req.owner_session)?;
        if !uuid(&req.chat_id)||req.expected_revision==0{return Err(invalid())}
        let db=self.read_db()?.ok_or_else(changed)?;
        let row=db.finalized_quick_chat(&req.chat_id).map_err(|_|denied())?.filter(|r|r.header.revision==req.expected_revision).ok_or_else(changed)?;
        let summary=summary(&row)?;
        let artifacts=db.list_quick_artifacts(&req.chat_id,req.expected_revision).map_err(|_|changed())?.into_iter().map(|a|{
            // Only a display leaf and opaque archive-local identifier. We do
            // not send a relative/absolute locator, payload, SHA or file URL.
            let display_name=a.relative_path().rsplit('/').next().filter(|s|!s.is_empty()&&!s.contains('\\')).ok_or_else(denied)?;
            display_text(display_name,1024)?;
            Ok(QuickAssistantArtifactSummary{artifact_id:a.id().to_owned(),display_name:display_name.to_owned(),byte_count:a.byte_count()})
        }).collect::<Wire<Vec<_>>>()?;
        self.revalidate().map_err(|_|denied())?;
        if db.finalized_quick_chat(&req.chat_id).map_err(|_|denied())?.as_ref()!=Some(&row){return Err(changed())}
        Ok(QuickAssistantArtifactIndex{summary:Some(summary),artifacts})
    }
}
