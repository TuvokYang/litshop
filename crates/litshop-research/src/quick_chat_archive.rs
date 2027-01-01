//! Owner-only quick-assistant transcript integration. Uses the existing
//! normalized chat/message ledger, not research tasks or Reader Assistant.
//! A quick-origin row is always read-only to ordinary conversation writers.
//! This port owns persistence only; no grant, process, workspace or artifact
//! cleanup is conferred by a persisted epoch, turn or archive witness.
use super::*;
use litshop_plugins::execution_result_guard::ResultGuard;
use rusqlite::OptionalExtension;
use sha2::{Digest,Sha256};

pub(super) fn ensure_schema(db:&Connection)->Result<()>{
    db.execute_batch("CREATE TABLE IF NOT EXISTS quick_chat_origin(
        id TEXT PRIMARY KEY NOT NULL REFERENCES chat(id),
        nonce TEXT NOT NULL,
        epoch TEXT,
        last_turn INTEGER NOT NULL DEFAULT 0 CHECK(last_turn>=0),
        pending_turn INTEGER CHECK(pending_turn>0),
        last_outcome INTEGER CHECK(last_outcome BETWEEN 1 AND 4),
        final_outcome INTEGER CHECK(final_outcome BETWEEN 1 AND 5),
        CHECK(pending_turn IS NULL OR (epoch IS NOT NULL AND pending_turn=last_turn AND final_outcome IS NULL))
    );")?;
    Ok(())
}
fn has_table(db:&Connection)->Result<bool>{
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='quick_chat_origin')",[],|r|r.get(0))?)
}
pub(super) fn has_origin(db:&Connection,id:&str)->Result<bool>{
    Ok(has_table(db)?&&db.query_row("SELECT EXISTS(SELECT 1 FROM quick_chat_origin WHERE id=?)",[id],|r|r.get::<_,bool>(0))?)
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum QuickChatOutcome{Completed,Cancelled,Interrupted,Failed,Closed}
impl QuickChatOutcome{
    fn code(self)->i64{match self{Self::Completed=>1,Self::Cancelled=>2,Self::Interrupted=>3,Self::Failed=>4,Self::Closed=>5}}
    fn decode(code:i64)->Result<Self>{
        match code{1=>Ok(Self::Completed),2=>Ok(Self::Cancelled),3=>Ok(Self::Interrupted),4=>Ok(Self::Failed),5=>Ok(Self::Closed),_=>anyhow::bail!("Invalid quick archive outcome")}
    }
}
#[derive(Clone,Debug,Eq,PartialEq)]
struct State{
    nonce:String,epoch:Option<String>,last_turn:u64,pending_turn:Option<u64>,
    last_outcome:Option<QuickChatOutcome>,final_outcome:Option<QuickChatOutcome>,
}
fn state(db:&Connection,id:&str)->Result<Option<State>>{
    if !has_table(db)?{return Ok(None);}
    let row=db.query_row("SELECT nonce,epoch,last_turn,pending_turn,last_outcome,final_outcome FROM quick_chat_origin WHERE id=?",
        [id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,u64>(2)?,r.get::<_,Option<u64>>(3)?,r.get::<_,Option<i64>>(4)?,r.get::<_,Option<i64>>(5)?))).optional()?;
    row.map(|(nonce,epoch,last_turn,pending_turn,last,final_)|{
        uuid(&nonce)?;if let Some(epoch)=epoch.as_ref(){uuid(epoch)?;}
        let last_outcome=last.map(QuickChatOutcome::decode).transpose()?;
        let final_outcome=final_.map(QuickChatOutcome::decode).transpose()?;
        ensure!(pending_turn.is_none_or(|t|epoch.is_some()&&t>0&&t==last_turn&&final_outcome.is_none())
            &&last_outcome!=Some(QuickChatOutcome::Closed)&&(epoch.is_some()||last_turn==0&&last_outcome.is_none()),"Invalid quick archive state");
        Ok(State{nonce,epoch,last_turn,pending_turn,last_outcome,final_outcome})
    }).transpose()
}
fn check_header(h:&ChatHeader)->Result<()>{
    ensure!(h.readonly&&h.project.is_none(),"Quick archive must remain readonly and outside research tasks");Ok(())
}
fn update_state(db:&Connection,id:&str,next:&State)->Result<()>{
    ensure!(db.execute("UPDATE quick_chat_origin SET epoch=?1,last_turn=?2,pending_turn=?3,last_outcome=?4,final_outcome=?5 WHERE id=?6 AND nonce=?7",
        params![next.epoch,next.last_turn,next.pending_turn,next.last_outcome.map(QuickChatOutcome::code),next.final_outcome.map(QuickChatOutcome::code),id,next.nonce])?==1,
        "Quick archive actor changed");
    Ok(())
}
/// Bounded owner-read projection of a finalized Quick Assistant archive.
/// Never contains the private actor nonce, epoch, profile or workspace path.
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct FinalizedQuickChat{pub header:ChatHeader,pub outcome:QuickChatOutcome}
fn finalized_quick_chat(db:&Connection,id:&str)->Result<Option<FinalizedQuickChat>>{
    let Some(state)=state(db,id)?else{return Ok(None)};
    let Some(outcome)=state.final_outcome else{return Ok(None)};
    let header=ChatCatalog::read_header(db,id)?.context("Missing finalized quick archive")?;
    check_header(&header)?;
    Ok(Some(FinalizedQuickChat{header,outcome}))
}
impl ChatCatalog{
    /// Verify the held physical catalog identity for an owner-read scope.
    /// No path, identity token, mutable port or actor authority is exposed.
    pub fn verify_quick_archive_read_scope(&self)->Result<()>{
        self.quick_catalog_binding()?;Ok(())
    }
    /// Archival list only. Neither active/pending quick threads nor ordinary,
    /// imported or research-owned conversations appear in this projection.
    pub fn list_finalized_quick_chats_page(&self,before:Option<i64>,limit:usize)->Result<(Vec<FinalizedQuickChat>,Option<i64>)>{
        ensure!((1..=MAX_ROWS).contains(&limit)&&before.is_none_or(|n|n>0),"Invalid quick archive page");
        let binding=self.quick_catalog_binding()?;let tx=self.db.unchecked_transaction()?;
        if !has_table(&tx)?{tx.commit()?;self.verify_quick_binding(&binding)?;return Ok((Vec::new(),None));}
        let mut ids={
            let mut q=tx.prepare("SELECT chat.id,changed FROM chat JOIN quick_chat_origin origin ON origin.id=chat.id
                WHERE chat.owner IS NULL AND origin.final_outcome IS NOT NULL AND (?1 IS NULL OR changed<?1)
                ORDER BY changed DESC,chat.id LIMIT ?2")?;
            let rows=q.query_map(params![before,limit+1],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;rows
        };
        let more=ids.len()>limit;ids.truncate(limit);
        let next=if more{ids.last().map(|(_,n)|*n)}else{None};
        let rows=ids.iter().map(|(id,_)|finalized_quick_chat(&tx,id)?.context("Finalized quick archive changed")).collect::<Result<Vec<_>>>()?;
        tx.commit()?;self.verify_quick_binding(&binding)?;Ok((rows,next))
    }
    pub fn finalized_quick_chat(&self,id:&str)->Result<Option<FinalizedQuickChat>>{
        uuid(id)?;let binding=self.quick_catalog_binding()?;let tx=self.db.unchecked_transaction()?;
        let row=finalized_quick_chat(&tx,id)?;tx.commit()?;self.verify_quick_binding(&binding)?;Ok(row)
    }
    /// The origin/final outcome/exact revision and bounded text chain page
    /// are read in the same SQLite transaction. No active actor or grant can
    /// be opened by an archive read, even with a syntactically valid chat ID.
    pub fn read_finalized_quick_message_page(&self,id:&str,revision:u64,cursor:ChatMessageCursor,limit:usize)->Result<Option<(FinalizedQuickChat,ChatMessagePage)>>{
        uuid(id)?;ensure!(revision>0&&(1..=MAX_CHAT_PAGE_CHUNKS).contains(&limit),"Invalid quick archive message page");
        let binding=self.quick_catalog_binding()?;let tx=self.db.unchecked_transaction()?;
        let Some(row)=finalized_quick_chat(&tx,id)?.filter(|r|r.header.revision==revision)else{tx.commit()?;self.verify_quick_binding(&binding)?;return Ok(None)};
        let h=message_storage::page_header(&tx,id)?.context("Missing quick archive message header")?;
        ensure!(h.header==row.header,"Quick archive revision changed");
        let page=message_storage::page(&tx,h,cursor,limit)?;
        ensure!(page.header==row.header,"Quick archive page changed");
        tx.commit()?;self.verify_quick_binding(&binding)?;Ok(Some((row,page)))
    }
    /// Native local read only. The existing ordinary RPC list stays
    /// unchanged; neither this marker nor a history view is live authority.
    pub fn is_quick_conversation(&self,id:&str)->Result<bool>{
        let tx=self.db.unchecked_transaction()?;
        let found=state(&tx,id)?.is_some();
        if found{check_header(&Self::read_header(&tx,id)?.context("Missing quick conversation")?)?;}
        tx.commit()?;Ok(found)
    }
    /// Native research sidebar's independent conversations and quick
    /// origin history, in the same bounded monotonic cursor order. Legacy
    /// unowned read-only imports are not silently recategorized as quick.
    pub fn list_native_conversation_headers_page(&self,before:Option<i64>,limit:usize)->Result<(Vec<ChatHeader>,Option<i64>)>{
        ensure!((1..=MAX_ROWS).contains(&limit)&&before.is_none_or(|n|n>0),"Invalid conversation page");
        if !has_table(&self.db)?{return self.list_independent_headers_page(before,limit);}
        let tx=self.db.unchecked_transaction()?;
        let mut ids={
            let mut q=tx.prepare("SELECT chat.id,changed FROM chat WHERE owner IS NULL AND (?1 IS NULL OR changed<?1)
                AND (EXISTS(SELECT 1 FROM independent_workspace w WHERE w.id=chat.id) OR EXISTS(SELECT 1 FROM quick_chat_origin q WHERE q.id=chat.id))
                ORDER BY changed DESC,chat.id LIMIT ?2")?;
            let rows=q.query_map(params![before,limit+1],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;rows
        };
        let more=ids.len()>limit;ids.truncate(limit);
        let next=if more{ids.last().map(|(_,n)|*n)}else{None};
        let rows=ids.iter().map(|(id,_)|{
            let h=Self::read_header(&tx,id)?.context("Missing conversation")?;
            if state(&tx,id)?.is_some(){check_header(&h)?;}else{ensure!(h.is_independent(),"Invalid independent conversation");}
            Ok(h)
        }).collect::<Result<Vec<_>>>()?;
        tx.commit()?;Ok((rows,next))
    }
}

/// Exclusive creation-only writer for one newly created quick chat. No
/// reopen/resume API: crash/closed/old quick history remains readable, never
/// authorizes a new remote actor or automatically replays its messages.
pub struct QuickChatWriter{
    presence:ChatPresence,header:ChatHeader,state:State,binding:QuickCatalogBinding,
}
impl QuickChatWriter{
    pub fn create(db:&mut ChatCatalog,id:&str,title:&str,guard:&ResultGuard)->Result<Self>{
        ensure!(db.writable&&!title.trim().is_empty(),"Quick conversation requires native catalog and title");
        uuid(id)?;guard.check_bytes(title.as_bytes())?;
        let binding=db.quick_catalog_binding()?;
        let presence=db.hold(id)?;
        let row=ChatRecord{id:id.into(),revision:1,project:None,readonly:true,
            body:ChatBody{title:title.into(),..Default::default()}};
        valid_body(&row.body)?;
        let state=State{nonce:ChatCatalog::new_id(),epoch:None,last_turn:0,pending_turn:None,last_outcome:None,final_outcome:None};
        let tx=db.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        message_storage::insert(&tx,&row)?;
        message_storage::association(&tx,None,&row)?;
        tx.execute("INSERT INTO quick_chat_origin(id,nonce) VALUES(?1,?2)",params![id,state.nonce])?;
        guard.check_bytes(title.as_bytes())?;
        tx.commit()?;db.verify_quick_binding(&binding)?;
        Ok(Self{presence,header:ChatHeader::from_record(&row),state,binding})
    }
    pub fn header(&self)->&ChatHeader{&self.header}
    pub fn session_epoch(&self)->Option<&str>{self.state.epoch.as_deref()}
    pub fn active_turn(&self)->Option<u64>{self.state.pending_turn}
    fn verify(&self,db:&Connection)->Result<()>{
        ensure!(ChatCatalog::read_header(db,&self.header.id)?.as_ref()==Some(&self.header)
            &&state(db,&self.header.id)?.as_ref()==Some(&self.state)&&self.state.final_outcome.is_none(),
            "Quick archive revision, actor or turn changed");check_header(&self.header)
    }
    /// Current owner-only read, transactionally bound to the exact held
    /// writer and revision. Never recover or resume an older actor.
    pub(crate) fn projection_record(&self,db:&ChatCatalog)->Result<ChatRecord>{
        db.require_presence(&self.presence)?;db.verify_quick_binding(&self.binding)?;
        let tx=db.db.unchecked_transaction()?;
        self.verify(&tx)?;
        let row=ChatCatalog::read(&tx,&self.header.id)?.context("Missing quick conversation")?;
        ensure!(ChatHeader::from_record(&row)==self.header,"Quick conversation changed");
        tx.commit()?;db.verify_quick_binding(&self.binding)?;Ok(row)
    }
    /// Bind the actual newly opened SessionManager epoch once. No remote
    /// session ID is stored or used here; this accepts the local worker epoch.
    pub fn bind_actor(&mut self,db:&mut ChatCatalog,epoch:&str)->Result<()>{
        uuid(epoch)?;ensure!(self.state.epoch.is_none(),"Quick conversation already bound to actor");
        db.require_presence(&self.presence)?;db.verify_quick_binding(&self.binding)?;
        let tx=db.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.verify(&tx)?;
        let mut next=self.state.clone();next.epoch=Some(epoch.into());
        update_state(&tx,&self.header.id,&next)?;tx.commit()?;db.verify_quick_binding(&self.binding)?;self.state=next;Ok(())
    }
    fn append(&mut self,db:&mut ChatCatalog,next:State,title:&str,tail:&[(bool,String)],guard:&ResultGuard)->Result<()>{
        db.require_presence(&self.presence)?;db.verify_quick_binding(&self.binding)?;
        guard.check_bytes(title.as_bytes())?;
        for (_,text) in tail{guard.check_bytes(text.as_bytes())?;}
        let tx=db.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.verify(&tx)?;
        let receipt=message_storage::append_quick_delta(&tx,&self.header.id,self.header.revision,self.header.message_count,title,tail)?;
        ensure!(receipt.id==self.header.id&&receipt.project.is_none()&&receipt.message_count==self.header.message_count+tail.len(),"Invalid quick archive append");
        update_state(&tx,&self.header.id,&next)?;
        // No redaction/substitution after physical admission: recheck the
        // exact same guarded bytes at the transaction publication boundary.
        guard.check_bytes(title.as_bytes())?;for (_,text) in tail{guard.check_bytes(text.as_bytes())?;}
        tx.commit()?;db.verify_quick_binding(&self.binding)?;self.header.revision=receipt.revision;self.header.message_count=receipt.message_count;
        self.header.title=title.into();self.state=next;Ok(())
    }
    fn projected_user_title(&self,text:&str,guard:&ResultGuard)->Result<String>{
        ensure!(!text.trim().is_empty()&&text.len()<=MAX_CHAT_MESSAGE_BYTES,"Invalid quick user text");
        guard.check_bytes(text.as_bytes())?;
        // The local display title comes from the full already-guarded user
        // prompt, never from provider metadata or an unguarded raw prefix.
        let title=if self.header.message_count==0{
            let one=text.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut short=one.chars().take(48).collect::<String>();
            if one.chars().nth(48).is_some(){short.push('…');}
            if !short.is_empty()&&!short.chars().any(char::is_control)&&guard.check_bytes(short.as_bytes()).is_ok(){short}else{self.header.title.clone()}
        }else{self.header.title.clone()};
        guard.check_bytes(title.as_bytes())?;Ok(title)
    }
    pub fn has_message_slots(&self)->bool{
        self.header.message_count.checked_add(2).is_some_and(|n|n<=MAX_CHAT_RECORD_MESSAGES)
    }
    /// Host-side preflight BEFORE actual SessionManager admission. Reject
    /// deterministic history overflow or stale row without any provider
    /// send. Keep a slot and at least one byte for the answer; the actual
    /// provider output is unknown, so later archive/transport failure still
    /// requires explicit uncertainty handling (never a replay or cleanup).
    pub fn preflight_user(&self,db:&ChatCatalog,epoch:&str,text:&str,guard:&ResultGuard)->Result<()>{
        ensure!(self.session_epoch()==Some(epoch)&&self.active_turn().is_none()&&self.has_message_slots(),"Quick conversation actor or history capacity changed");
        db.require_presence(&self.presence)?;db.verify_quick_binding(&self.binding)?;
        let title=self.projected_user_title(text,guard)?;
        let tx=db.db.unchecked_transaction()?;
        self.verify(&tx)?;
        let row=ChatCatalog::read(&tx,&self.header.id)?.context("Quick conversation unavailable")?;
        ensure!(ChatHeader::from_record(&row)==self.header,"Quick archive changed before send");
        let used=row.body.messages.iter().try_fold(title.len(),|n,(_,m)|n.checked_add(m.len())).context("Quick archive size overflow")?;
        ensure!(used.checked_add(text.len()).and_then(|n|n.checked_add(1)).is_some_and(|n|n<=MAX_CHAT_RECORD_BYTES),
            "Quick conversation archive limit; start a new conversation");
        guard.check_bytes(text.as_bytes())?;guard.check_bytes(title.as_bytes())?;tx.commit()?;db.verify_quick_binding(&self.binding)
    }
    /// Trusted host calls only after its actual worker admitted the turn.
    /// Failure means inspect/stop that actor, never retry physical delivery.
    pub fn append_admitted_user(&mut self,db:&mut ChatCatalog,epoch:&str,turn:u64,text:&str,guard:&ResultGuard)->Result<()>{
        ensure!(self.session_epoch()==Some(epoch)&&self.active_turn().is_none()&&turn>self.state.last_turn&&turn<=i64::MAX as u64,
            "Quick conversation actor or admitted turn changed");
        let title=self.projected_user_title(text,guard)?;
        let mut next=self.state.clone();next.last_turn=turn;next.pending_turn=Some(turn);next.last_outcome=None;
        self.append(db,next,&title,&[(true,text.into())],guard)
    }
    /// Exactly one terminal result for the exact admitted turn. Empty
    /// answers/cancelled-before-response never create a fabricated bubble.
    pub fn complete_turn(&mut self,db:&mut ChatCatalog,epoch:&str,turn:u64,outcome:QuickChatOutcome,text:&str,guard:&ResultGuard)->Result<()>{
        ensure!(self.session_epoch()==Some(epoch)&&self.active_turn()==Some(turn)&&outcome!=QuickChatOutcome::Closed,
            "Quick terminal result is stale or invalid");
        let mut next=self.state.clone();next.pending_turn=None;next.last_outcome=Some(outcome);
        let title=self.header.title.clone();
        let tail=if text.is_empty(){vec![]}else{vec![(false,text.into())]};
        self.append(db,next,&title,&tail,guard)
    }
    /// Only the native lifecycle calls this once the actual actor is reaped.
    /// This receipt proves durable archive state, *not* process death or
    /// artifact persistence. Those are independently required for cleanup.
    /// A failed/uncertain commit consumes this writer, so never replay.
    pub fn finish(self,db:&mut ChatCatalog,outcome:QuickChatOutcome)->Result<QuickChatArchiveWitness>{
        db.require_presence(&self.presence)?;db.verify_quick_binding(&self.binding)?;
        ensure!(self.active_turn().is_none()||matches!(outcome,QuickChatOutcome::Interrupted|QuickChatOutcome::Cancelled|QuickChatOutcome::Failed),
            "An outstanding turn must be observed or explicitly interrupted");
        ensure!(outcome!=QuickChatOutcome::Completed||self.state.last_outcome==Some(QuickChatOutcome::Completed),"No actual completed quick turn");
        let tx=db.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.verify(&tx)?;
        let mut next=self.state.clone();
        if next.pending_turn.take().is_some(){next.last_outcome=Some(outcome);}
        next.final_outcome=Some(outcome);
        update_state(&tx,&self.header.id,&next)?;
        // Re-read the full immutable normalized prefix and chain before
        // claiming archival durability. No lossy history reconstruction.
        let row=ChatCatalog::read(&tx,&self.header.id)?.context("Missing quick transcript")?;
        ensure!(ChatHeader::from_record(&row)==self.header,"Quick transcript changed");
        let transcript_sha256: [u8;32]=Sha256::digest(encode(&row)?).into();
        tx.commit()?;db.verify_quick_binding(&self.binding)?;
        Ok(QuickChatArchiveWitness{catalog:self.presence.db.clone(),header:self.header,state:next,transcript_sha256,binding:self.binding})
    }
}

/// Move-only receipt of the exact finalized SQLite row. No workspace path,
/// provider credential, launch permission, artifact or reaping claim.
pub struct QuickChatArchiveWitness{catalog:PathBuf,header:ChatHeader,state:State,transcript_sha256:[u8;32],binding:QuickCatalogBinding}
impl QuickChatArchiveWitness{
    pub fn chat_id(&self)->&str{&self.header.id}
    pub(crate) fn catalog_path(&self)->&Path{&self.catalog}
    pub(crate) fn catalog_binding(&self)->&QuickCatalogBinding{&self.binding}
    pub fn session_epoch(&self)->Option<&str>{self.state.epoch.as_deref()}
    pub fn revision(&self)->u64{self.header.revision}
    pub fn message_count(&self)->usize{self.header.message_count}
    pub(super) fn verify_connection(&self,db:&Connection,binding:&QuickCatalogBinding)->Result<()>{
        ensure!(binding.same(&self.binding)&&binding.path()==self.catalog&&self.state.final_outcome.is_some(),"Quick archive belongs to another physical catalog");
        binding.verify()?;self.binding.verify()?;
        let row=ChatCatalog::read(db,&self.header.id)?.context("Missing quick transcript")?;
        let digest:[u8;32]=Sha256::digest(encode(&row)?).into();
        ensure!(ChatHeader::from_record(&row)==self.header&&digest==self.transcript_sha256
            &&state(db,&self.header.id)?.as_ref()==Some(&self.state),"Finalized quick archive changed");
        check_header(&self.header)
    }
    pub fn verify(&self,db:&ChatCatalog)->Result<()>{
        let binding=db.quick_catalog_binding()?;
        let tx=db.db.unchecked_transaction()?;
        self.verify_connection(&tx,&binding)?;
        tx.commit()?;db.verify_quick_binding(&self.binding)
    }
    pub fn verify_persisted(&self)->Result<()>{self.verify(&ChatCatalog::open_readonly(&self.catalog)?)}
    pub(crate) fn projection_record(&self,db:&ChatCatalog)->Result<ChatRecord>{
        let binding=db.quick_catalog_binding()?;
        let tx=db.db.unchecked_transaction()?;
        self.verify_connection(&tx,&binding)?;
        let row=ChatCatalog::read(&tx,&self.header.id)?.context("Missing quick archive")?;
        tx.commit()?;db.verify_quick_binding(&self.binding)?;Ok(row)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[cfg(unix)]
    #[test]fn held_finalized_quick_history_refuses_physical_catalog_replacement()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("chat.sqlite3");let mut db=ChatCatalog::open(&path)?;
        let guard=ResultGuard::default();let id=ChatCatalog::new_id();
        let archive=QuickChatWriter::create(&mut db,&id,"Final archive",&guard)?.finish(&mut db,QuickChatOutcome::Closed)?;
        drop(db);let reader=ChatCatalog::open_readonly(&path)?;reader.verify_quick_archive_read_scope()?;
        assert_eq!(reader.finalized_quick_chat(&id)?.unwrap().header.revision,archive.revision());
        let old=td.path().join("old.sqlite3");std::fs::rename(&path,&old)?;std::fs::copy(&old,&path)?;
        assert!(reader.verify_quick_archive_read_scope().is_err());
        assert!(reader.list_finalized_quick_chats_page(None,1).is_err());
        assert!(reader.finalized_quick_chat(&id).is_err());
        assert!(reader.read_finalized_quick_message_page(&id,archive.revision(),ChatMessageCursor::default(),1).is_err());
        assert!(reader.list_quick_artifacts(&id,archive.revision()).is_err());
        // A separately reviewed, newly opened catalog can read the same
        // copied bytes. The existing held physical scope must never do so.
        let fresh=ChatCatalog::open_readonly(&path)?;assert!(fresh.finalized_quick_chat(&id)?.is_some());
        Ok(())
    }
    #[test]fn finalized_quick_history_is_origin_scoped_paged_and_readonly()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("chat.sqlite3");let mut db=ChatCatalog::open(&path)?;
        let guard=ResultGuard::default();
        let legacy=ChatCatalog::new_id();db.import_legacy(&legacy,&ChatBody{title:"Legacy".into(),..Default::default()})?;
        let active=ChatCatalog::new_id();let mut pending=QuickChatWriter::create(&mut db,&active,"Pending",&guard)?;
        let epoch=ChatCatalog::new_id();pending.bind_actor(&mut db,&epoch)?;pending.append_admitted_user(&mut db,&epoch,1,"Not archived",&guard)?;
        let mut ids=Vec::new();for title in ["First", "Second"]{
            let id=ChatCatalog::new_id();let actor=ChatCatalog::new_id();let mut w=QuickChatWriter::create(&mut db,&id,title,&guard)?;
            w.bind_actor(&mut db,&actor)?;w.append_admitted_user(&mut db,&actor,1,title,&guard)?;
            w.complete_turn(&mut db,&actor,1,QuickChatOutcome::Completed,"Answer",&guard)?;
            let receipt=w.finish(&mut db,QuickChatOutcome::Closed)?;ids.push((id,receipt.revision()));
        }
        let reader=ChatCatalog::open_readonly(&path)?;
        let (page,cursor)=reader.list_finalized_quick_chats_page(None,1)?;assert_eq!(page.len(),1);assert_eq!(page[0].header.id,ids[1].0);assert_eq!(page[0].outcome,QuickChatOutcome::Closed);
        let (next,end)=reader.list_finalized_quick_chats_page(cursor,1)?;assert_eq!(next[0].header.id,ids[0].0);assert!(end.is_none());
        assert!(reader.finalized_quick_chat(&active)?.is_none());assert!(reader.finalized_quick_chat(&legacy)?.is_none());
        let (id,rev)=&ids[0];assert!(reader.read_finalized_quick_message_page(id,rev+1,ChatMessageCursor::default(),1)?.is_none());
        let (header,page)=reader.read_finalized_quick_message_page(id,*rev,ChatMessageCursor::default(),1)?.unwrap();
        assert_eq!(header.header.id,*id);assert_eq!(page.chunks.len(),1);assert!(page.chunks[0].human);assert_eq!(page.chunks[0].text,"First");
        let (_,page)=reader.read_finalized_quick_message_page(id,*rev,page.next.unwrap(),1)?.unwrap();assert!(!page.chunks[0].human);assert_eq!(page.chunks[0].text,"Answer");assert!(page.next.is_none());
        Ok(())
    }
    #[test]fn quick_origin_retains_exact_transcript_without_ordinary_workspace_or_write_authority()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("chat.sqlite3");let mut db=ChatCatalog::open(&path)?;
        let guard=ResultGuard::default();let id=ChatCatalog::new_id();let epoch=ChatCatalog::new_id();
        let legacy=ChatCatalog::new_id();db.import_legacy(&legacy,&ChatBody{title:"Legacy".into(),..Default::default()})?;
        let mut writer=QuickChatWriter::create(&mut db,&id,"Quick conversation",&guard)?;
        assert!(db.is_quick_conversation(&id)?);
        assert!(!db.is_quick_conversation(&legacy)?);
        assert!(db.independent_workspace(&id).is_err());
        assert!(db.list_independent_headers_page(None,16)?.0.is_empty());
        assert_eq!(db.list_native_conversation_headers_page(None,16)?.0,vec![writer.header().clone()]);
        writer.bind_actor(&mut db,&epoch)?;
        assert!(writer.bind_actor(&mut db,&ChatCatalog::new_id()).is_err());
        let foreign=ChatCatalog::new_id();
        assert!(writer.append_admitted_user(&mut db,&foreign,1,"Question",&guard).is_err());
        writer.append_admitted_user(&mut db,&epoch,1,"Question",&guard)?;
        assert!(writer.append_admitted_user(&mut db,&epoch,1,"Duplicate",&guard).is_err());
        assert!(writer.complete_turn(&mut db,&foreign,1,QuickChatOutcome::Completed,"Forged",&guard).is_err());
        writer.complete_turn(&mut db,&epoch,1,QuickChatOutcome::Completed,"Answer",&guard)?;
        assert!(writer.complete_turn(&mut db,&epoch,1,QuickChatOutcome::Completed,"Duplicate",&guard).is_err());
        writer.append_admitted_user(&mut db,&epoch,2,"Second",&guard)?;
        writer.complete_turn(&mut db,&epoch,2,QuickChatOutcome::Cancelled,"",&guard)?;
        let receipt=writer.finish(&mut db,QuickChatOutcome::Closed)?;
        assert_eq!(receipt.message_count(),3);assert_eq!(receipt.session_epoch(),Some(epoch.as_str()));
        receipt.verify(&db)?;receipt.verify_persisted()?;
        let row=db.get(&id)?.unwrap();assert!(row.readonly);assert_eq!(row.body.title,"Question");
        assert_eq!(row.body.messages,vec![(true,"Question".into()),(false,"Answer".into()),(true,"Second".into())]);
        assert!(db.save(&id,row.revision,&row.body).is_err());
        let target=ChatProject{id:ChatCatalog::new_id(),root:td.path().to_owned(),generation:1};
        assert!(db.associate(&id,row.revision,None,&target,true,&row.body).is_err());
        let presence=db.hold(&id)?;
        assert!(db.activate_legacy_at(&presence,row.revision,td.path(),td.path()).is_err());drop(presence);
        drop(db);let db=ChatCatalog::open_readonly(&path)?;
        assert_eq!(db.list_native_conversation_headers_page(None,16)?.0,vec![ChatHeader::from_record(&row)]);
        receipt.verify(&db)?;
        let page=db.read_message_page(&id,row.revision,ChatMessageCursor::default(),16)?.unwrap();
        assert_eq!(page.chunks.len(),3);assert_eq!(page.chunks[1].text,"Answer");
        Ok(())
    }
    #[test]fn archive_witness_rejects_rewritten_same_revision_normalized_prefix()->Result<()>{
        let td=tempfile::tempdir()?;let mut db=ChatCatalog::open(&td.path().join("chat.sqlite3"))?;
        let id=ChatCatalog::new_id();let epoch=ChatCatalog::new_id();let guard=ResultGuard::default();
        let mut w=QuickChatWriter::create(&mut db,&id,"Quick conversation",&guard)?;
        w.bind_actor(&mut db,&epoch)?;w.append_admitted_user(&mut db,&epoch,1,"Question",&guard)?;
        w.complete_turn(&mut db,&epoch,1,QuickChatOutcome::Completed,"Answer",&guard)?;
        let receipt=w.finish(&mut db,QuickChatOutcome::Closed)?;
        receipt.verify(&db)?;
        // Test-only external rewrite recomputes a consistent rolling chain
        // at the very same visible revision/count/title. Read still works,
        // but this is not the transcript the original writer finalized.
        let head:Vec<u8>=db.db.query_row("SELECT chain FROM chat_message WHERE chat_id=?1 AND seq=0",[&id],|r|r.get(0))?;
        let mut hash=Sha256::new();hash.update(b"litshop-chat-message-v3\0");hash.update(head);
        hash.update(1u64.to_le_bytes());hash.update([0]);hash.update(6u64.to_le_bytes());hash.update(b"Forged");
        let chain:[u8;32]=hash.finalize().into();
        db.db.execute("UPDATE chat_message SET text=?1,chain=?2 WHERE chat_id=?3 AND seq=1",params!["Forged",chain.as_slice(),id])?;
        db.db.execute("UPDATE chat SET message_head=?1 WHERE id=?2",params![chain.as_slice(),id])?;
        assert_eq!(db.get(&id)?.unwrap().body.messages[1].1,"Forged");
        assert!(receipt.verify(&db).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]fn retained_quick_catalog_identity_denies_same_path_database_replacement()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("chat.sqlite3");let mut db=ChatCatalog::open(&path)?;
        let id=ChatCatalog::new_id();let guard=ResultGuard::default();
        let writer=QuickChatWriter::create(&mut db,&id,"Quick",&guard)?;
        let receipt=writer.finish(&mut db,QuickChatOutcome::Closed)?;receipt.verify(&db)?;
        // Identical database content at the same name is not the held file.
        // Existing SQLite connection still sees the moved original, but no
        // artifact/cleanup receipt may use it or the replacement.
        let moved=td.path().join("retained-original.sqlite3");fs::rename(&path,&moved)?;fs::copy(&moved,&path)?;
        assert!(receipt.verify(&db).is_err());
        assert!(receipt.verify_persisted().is_err());
        let replacement=ChatCatalog::open_readonly(&path)?;
        assert_eq!(replacement.get(&id)?.unwrap().body.title,"Quick");
        assert!(receipt.verify(&replacement).is_err());
        Ok(())
    }
    #[test]fn preflight_rejects_predictable_archive_overflow_without_appending_or_admitting()->Result<()>{
        let td=tempfile::tempdir()?;let mut db=ChatCatalog::open(&td.path().join("chat.sqlite3"))?;
        let id=ChatCatalog::new_id();let epoch=ChatCatalog::new_id();let guard=ResultGuard::default();
        let mut w=QuickChatWriter::create(&mut db,&id,"Quick",&guard)?;w.bind_actor(&mut db,&epoch)?;
        w.preflight_user(&db,&epoch,"Q",&guard)?;w.append_admitted_user(&mut db,&epoch,1,"Q",&guard)?;
        let answer="a".repeat(MAX_CHAT_RECORD_BYTES-8);
        w.complete_turn(&mut db,&epoch,1,QuickChatOutcome::Completed,&answer,&guard)?;
        let header=w.header().clone();
        assert!(w.preflight_user(&db,&epoch,"too many bytes",&guard).is_err());
        assert!(w.preflight_user(&db,&ChatCatalog::new_id(),"Q",&guard).is_err());
        assert_eq!(db.get_header(&id)?.unwrap(),header);assert_eq!(w.active_turn(),None);
        w.preflight_user(&db,&epoch,"ok",&guard)?;
        Ok(())
    }
    #[test]fn interrupted_quick_actor_retains_admitted_question_without_invented_answer()->Result<()>{
        let td=tempfile::tempdir()?;let mut db=ChatCatalog::open(&td.path().join("chat.sqlite3"))?;
        let id=ChatCatalog::new_id();let epoch=ChatCatalog::new_id();let guard=ResultGuard::default();
        let mut w=QuickChatWriter::create(&mut db,&id,"Quick conversation",&guard)?;
        w.bind_actor(&mut db,&epoch)?;w.append_admitted_user(&mut db,&epoch,1,"Question",&guard)?;
        let receipt=w.finish(&mut db,QuickChatOutcome::Interrupted)?;
        receipt.verify(&db)?;assert_eq!(db.get(&id)?.unwrap().body.messages,vec![(true,"Question".into())]);
        Ok(())
    }
}
