//! Device-local normalized message ledger. Public archive/wire ChatRecord
//! remains unchanged. Ordinary draft saves never deserialize or update old
//! messages; exact previously admitted content is fenced by a rolling hash.
use super::{ChatAppendReceipt,ChatBody,ChatHeader,ChatMessageChunk,ChatMessageCursor,ChatMessagePage,ChatProject,ChatRecord,
    MAX_CHAT_RECORD_BYTES,MAX_CHAT_RECORD_MESSAGES,MAX_CHAT_TITLE_BYTES,MAX_CHAT_DRAFT_BYTES,MAX_CHAT_MESSAGE_BYTES,MAX_CHAT_CHUNK_BYTES,MAX_CHAT_PAGE_BYTES,uuid,valid_body,valid_project};
use anyhow::{ensure,Context,Result};
use litshop_plugins::approval_policy::{WorkspaceAccessFlags,WorkspaceAccessPolicy};
use rusqlite::{Connection,OptionalExtension,params};
use sha2::{Digest,Sha256};
use std::path::PathBuf;

const ZERO:[u8;32]=[0;32];
type Chain=[u8;32];

#[derive(Clone)]
pub(super) struct Header{
    // A metadata-only record. Messages are loaded only for an explicit read.
    pub record:ChatRecord,
    count:usize,
    bytes:usize,
    head:Chain,
}
fn next_hash(previous:Chain,seq:usize,owner:bool,text:&str)->Chain{
    let mut digest=Sha256::new();
    digest.update(b"litshop-chat-message-v3\0");
    digest.update(previous);
    digest.update((seq as u64).to_le_bytes());
    digest.update([u8::from(owner)]);
    digest.update((text.len() as u64).to_le_bytes());
    digest.update(text.as_bytes());
    digest.finalize().into()
}
fn summarize(messages:&[(bool,String)]) -> (usize,Chain){
    let mut bytes=0usize;let mut head=ZERO;
    for (seq,(owner,text)) in messages.iter().enumerate(){
        bytes+=text.len();head=next_hash(head,seq,*owner,text);
    }
    (bytes,head)
}
fn policy_number(policy:Option<WorkspaceAccessPolicy>)->Option<i64>{
    policy.map(|p|[p.inside.read,p.inside.write,p.inside.execute,p.outside.read,p.outside.write,p.outside.execute]
        .into_iter().enumerate().fold(0i64,|bits,(i,v)|bits|((i64::from(v))<<i)))
}
fn policy_decode(bits:Option<i64>)->Result<Option<WorkspaceAccessPolicy>>{
    bits.map(|b|{
        ensure!((0..64).contains(&b),"Invalid stored workspace preference");
        let flag=|i:u32|b&(1i64<<i)!=0;
        Ok(WorkspaceAccessPolicy{inside:WorkspaceAccessFlags{read:flag(0),write:flag(1),execute:flag(2)},
            outside:WorkspaceAccessFlags{read:flag(3),write:flag(4),execute:flag(5)}})
    }).transpose()
}
fn check_record(record:&ChatRecord)->Result<()>{
    uuid(&record.id)?;
    ensure!(record.revision>0&&record.revision<=i64::MAX as u64,"Unsupported chat revision");
    if let Some(p)=&record.project{valid_project(p)?;ensure!(p.root.to_str().is_some(),"Invalid project root");}
    valid_body(&record.body)
}
impl Header{
    fn from_record(record:&ChatRecord)->Result<Self>{
        check_record(record)?;
        let (bytes,head)=summarize(&record.body.messages);
        let copy=ChatRecord{
            id:record.id.clone(),revision:record.revision,project:record.project.clone(),readonly:record.readonly,
            body:ChatBody{title:record.body.title.clone(),draft:record.body.draft.clone(),messages:vec![],workspace_policy:record.body.workspace_policy},
        };
        // Metadata has its own row, not a duplicated conversation payload.
        Ok(Self{record:copy,count:record.body.messages.len(),bytes,head})
    }
    fn check_tail(&self,db:&Connection)->Result<()>{
        check_tail(db,&self.record.id,self.count,self.head)
    }
    fn check_prefix(&self,body:&ChatBody)->Result<()>{
        ensure!(body.messages.len()>=self.count,"Previously saved messages cannot be removed or rewritten");
        let (bytes,head)=summarize(&body.messages[..self.count]);
        ensure!(bytes==self.bytes&&head==self.head,"Previously saved messages cannot be removed or rewritten");
        Ok(())
    }
}

// Same typed projection for the live header and historical association state.
type Raw=(String,u64,Option<String>,Option<String>,Option<u64>,i64,String,String,Option<i64>,usize,usize,Vec<u8>);
fn raw(row:&rusqlite::Row<'_>)->rusqlite::Result<Raw>{
    Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,
        row.get(6)?,row.get(7)?,row.get(8)?,row.get(9)?,row.get(10)?,row.get(11)?))
}
fn decode_header(value:Raw)->Result<Header>{
    let (id,revision,owner,root,generation,readonly,title,draft,policy,count,bytes,digest)=value;
    let project=match(owner,root,generation){
        (None,None,None)=>None,
        (Some(id),Some(root),Some(generation))=>Some(ChatProject{id,root:PathBuf::from(root),generation}),
        _=>anyhow::bail!("Chat ownership metadata mismatch"),
    };
    ensure!(matches!(readonly,0|1)&&count<=MAX_CHAT_RECORD_MESSAGES&&bytes<=MAX_CHAT_RECORD_BYTES,"Invalid stored chat metadata");
    let record=ChatRecord{id,revision,project,readonly:readonly==1,
        body:ChatBody{title,draft,messages:vec![],workspace_policy:policy_decode(policy)?}};
    check_record(&record)?;
    ensure!(record.body.title.len()+record.body.draft.len()+bytes<=MAX_CHAT_RECORD_BYTES,"Stored chat byte count exceeds limit");
    let head:Chain=digest.try_into().map_err(|_|anyhow::anyhow!("Invalid message ledger digest"))?;
    ensure!(count>0||bytes==0&&head==ZERO,"Invalid empty message ledger");
    Ok(Header{record,count,bytes,head})
}
const HEAD_COLUMNS:&str="id,revision,owner,project_root,project_generation,readonly,title,draft,workspace_policy,message_count,message_bytes,message_head";
pub(super) fn header(db:&Connection,id:&str)->Result<Option<Header>>{
    uuid(id)?;
    let query=format!("SELECT {HEAD_COLUMNS} FROM chat WHERE id=? AND length(record)=0");
    let value=db.query_row(&query,[id],raw).optional()?.map(decode_header).transpose()?;
    if let Some(h)=&value{
        ensure!(h.record.id==id,"Chat header mismatch");
        if h.record.is_independent(){
            let bound:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM independent_workspace WHERE id=?)",[id],|r|r.get(0))?;
            ensure!(bound,"Independent conversation has no persisted workspace");
        }
    }else{
        let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM chat WHERE id=?)",[id],|r|r.get(0))?;
        ensure!(!exists,"Unmigrated or invalid chat record");
    }
    Ok(value)
}
fn check_tail(db:&Connection,id:&str,count:usize,head:Chain)->Result<()>{
    let row:Option<(usize,Vec<u8>)>=db.query_row("SELECT seq,chain FROM chat_message WHERE chat_id=? ORDER BY seq DESC LIMIT 1",
        [id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    match row{
        None=>ensure!(count==0,"Incomplete message ledger"),
        Some((seq,digest))=>ensure!(seq+1==count&&digest==head.as_slice(),"Message ledger tail mismatch"),
    }
    Ok(())
}
/// Lean read cursor header: does not fetch draft text, workspace policy or
/// any message payload. It pins only the metadata needed for paging.
pub(super) struct PageHeader{pub header:ChatHeader,bytes:usize,head:Chain}
pub(super) fn page_header(db:&Connection,id:&str)->Result<Option<PageHeader>>{
    uuid(id)?;
    let value:Option<(String,u64,Option<String>,Option<String>,Option<u64>,i64,String,usize,usize,Vec<u8>)>=
        db.query_row("SELECT id,revision,owner,project_root,project_generation,readonly,title,message_count,message_bytes,message_head FROM chat WHERE id=? AND length(record)=0",[id],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?))).optional()?;
    let Some((key,revision,owner,root,generation,readonly,title,count,bytes,head))=value else{
        let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM chat WHERE id=?)",[id],|r|r.get(0))?;
        ensure!(!exists,"Unmigrated or invalid chat record");return Ok(None)
    };
    ensure!(key==id&&revision>0&&matches!(readonly,0|1)&&title.len()<=MAX_CHAT_TITLE_BYTES&&count<=MAX_CHAT_RECORD_MESSAGES
        &&bytes<=MAX_CHAT_RECORD_BYTES&&title.len()+bytes<=MAX_CHAT_RECORD_BYTES,"Invalid stored chat header");
    let project=match(owner,root,generation){
        (None,None,None)=>None,
        (Some(id),Some(root),Some(generation))=>{
            let p=ChatProject{id,root:PathBuf::from(root),generation};valid_project(&p)?;Some(p)
        }
        _=>anyhow::bail!("Chat ownership metadata mismatch"),
    };
    let head:Chain=head.try_into().map_err(|_|anyhow::anyhow!("Invalid message ledger digest"))?;
    ensure!(count>0||bytes==0&&head==ZERO,"Invalid empty message ledger");
    let header=ChatHeader{id:key,revision,project,readonly:readonly==1,title,message_count:count};
    if header.is_independent(){
        let bound:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM independent_workspace WHERE id=?)",[id],|r|r.get(0))?;
        ensure!(bound,"Independent conversation has no persisted workspace");
    }
    Ok(Some(PageHeader{header,bytes,head}))
}
/// Scan one transaction-pinned immutable prefix without retaining messages.
/// Full live reads include one extra row to reject an inconsistent tail.
pub(super) fn visit(db:&Connection,h:&Header,complete:bool,
    visitor:&mut dyn FnMut(usize,bool,&str)->Result<()>)->Result<ChatHeader>{
    let mut q=db.prepare("SELECT seq,owner,text,chain FROM chat_message WHERE chat_id=?1 ORDER BY seq LIMIT ?2")?;
    let limit=h.count.checked_add(usize::from(complete)).context("Message count overflow")?;
    let mut rows=q.query(params![h.record.id,limit])?;
    let mut head=ZERO;let mut bytes=0usize;let mut seen=0usize;
    while let Some(row)=rows.next()?{
        let seq:usize=row.get(0)?;let owner:i64=row.get(1)?;
        // Check the byte bound before copying an untrusted corrupt row.
        let text=row.get_ref(2)?.as_str()?;
        let digest=row.get_ref(3)?.as_blob()?;
        ensure!(seq==seen&&seq<h.count&&matches!(owner,0|1)&&text.len()<=MAX_CHAT_MESSAGE_BYTES,"Message ledger sequence mismatch");
        bytes=bytes.checked_add(text.len()).context("Message bytes overflow")?;
        ensure!(bytes<=h.bytes,"Message ledger byte count mismatch");
        head=next_hash(head,seq,owner==1,text);
        ensure!(digest==head.as_slice(),"Message ledger integrity mismatch");
        visitor(seq,owner==1,text)?;
        seen+=1;
    }
    ensure!(seen==h.count&&bytes==h.bytes&&head==h.head,"Incomplete message ledger");
    let mut header=ChatHeader::from_record(&h.record);header.message_count=h.count;Ok(header)
}
fn checked_messages(db:&Connection,mut h:Header,complete:bool)->Result<ChatRecord>{
    let mut messages=vec![];
    visit(db,&h,complete,&mut |_,human,text|{messages.push((human,text.to_owned()));Ok(())})?;
    h.record.body.messages=messages;Ok(h.record)
}
pub(super) fn read(db:&Connection,id:&str)->Result<Option<ChatRecord>>{
    header(db,id)?.map(|h|checked_messages(db,h,true)).transpose()
}
fn cursor_shape(cursor:ChatMessageCursor,count:usize)->Result<()>{
    ensure!(cursor.message_index<=count&&(cursor.message_index<count||cursor.byte_offset==0),"Invalid chat message cursor");
    Ok(())
}
fn push_chunks(cursor:&mut ChatMessageCursor,human:bool,text:&str,limit:usize,bytes:&mut usize,chunks:&mut Vec<ChatMessageChunk>)->Result<()>{
    ensure!(cursor.byte_offset<=text.len()&&text.is_char_boundary(cursor.byte_offset),"Invalid chat message byte cursor");
    // A byte cursor at end-of-message also yields the same empty complete
    // chunk as the legacy browser RPC, without silently skipping its identity.
    while chunks.len()<limit&&*bytes<MAX_CHAT_PAGE_BYTES{
        let offset=cursor.byte_offset;
        let mut end=(offset+MAX_CHAT_CHUNK_BYTES.min(MAX_CHAT_PAGE_BYTES-*bytes)).min(text.len());
        while !text.is_char_boundary(end){end-=1;}
        if end==offset&&offset!=text.len(){break}
        *bytes+=end-offset;let complete=end==text.len();
        chunks.push(ChatMessageChunk{message_index:cursor.message_index,byte_offset:offset,human,text:text[offset..end].to_owned(),message_complete:complete});
        if complete{cursor.message_index+=1;cursor.byte_offset=0;break}
        cursor.byte_offset=end;
    }
    Ok(())
}
fn finish_page(header:ChatHeader,cursor:ChatMessageCursor,chunks:Vec<ChatMessageChunk>)->Result<ChatMessagePage>{
    ensure!(!chunks.is_empty()||cursor.message_index==header.message_count,"Missing message page");
    let next=(cursor.message_index<header.message_count).then_some(cursor);
    Ok(ChatMessagePage{header,chunks,next})
}
pub(super) fn page(db:&Connection,h:PageHeader,mut cursor:ChatMessageCursor,limit:usize)->Result<ChatMessagePage>{
    let count=h.header.message_count;
    cursor_shape(cursor,count)?;check_tail(db,&h.header.id,count,h.head)?;
    let mut chunks=vec![];let mut bytes=0;
    if cursor.message_index==count{return finish_page(h.header,cursor,chunks)}
    // This is an indexed prefix boundary, not a scan from the beginning.
    // Full get/export additionally verify the entire immutable hash chain.
    let mut head=if cursor.message_index==0{ZERO}else{
        let old:Vec<u8>=db.query_row("SELECT chain FROM chat_message WHERE chat_id=?1 AND seq=?2",params![h.header.id,cursor.message_index-1],|r|r.get(0))?;
        old.try_into().map_err(|_|anyhow::anyhow!("Invalid message ledger boundary"))?
    };
    let mut q=db.prepare("SELECT seq,owner,text,chain FROM chat_message WHERE chat_id=?1 AND seq>=?2 ORDER BY seq LIMIT ?3")?;
    let mut rows=q.query(params![h.header.id,cursor.message_index,limit])?;
    while chunks.len()<limit&&bytes<MAX_CHAT_PAGE_BYTES&&cursor.message_index<count{
        let row=rows.next()?.context("Missing requested chat message")?;
        let seq:usize=row.get(0)?;let owner:i64=row.get(1)?;
        let text=row.get_ref(2)?.as_str()?;let digest=row.get_ref(3)?.as_blob()?;
        ensure!(seq==cursor.message_index&&matches!(owner,0|1)&&text.len()<=h.bytes&&text.len()<=MAX_CHAT_MESSAGE_BYTES,"Message page identity mismatch");
        head=next_hash(head,seq,owner==1,text);
        ensure!(digest==head.as_slice(),"Message page digest mismatch");
        push_chunks(&mut cursor,owner==1,text,limit,&mut bytes,&mut chunks)?;
        if cursor.message_index==seq{break}
    }
    if cursor.message_index==count{ensure!(head==h.head,"Message page tail mismatch");}
    finish_page(h.header,cursor,chunks)
}
pub(super) fn legacy_page(record:ChatRecord,mut cursor:ChatMessageCursor,limit:usize)->Result<ChatMessagePage>{
    let header=ChatHeader::from_record(&record);cursor_shape(cursor,header.message_count)?;
    let mut chunks=vec![];let mut bytes=0;
    while cursor.message_index<header.message_count&&chunks.len()<limit&&bytes<MAX_CHAT_PAGE_BYTES{
        let index=cursor.message_index;let (owner,text)=&record.body.messages[index];
        push_chunks(&mut cursor,*owner,text,limit,&mut bytes,&mut chunks)?;
        if index==cursor.message_index{break}
    }
    finish_page(header,cursor,chunks)
}
fn append(db:&Connection,id:&str,count:usize,head:Chain,tail:&[(bool,String)])->Result<Chain>{
    let mut head=head;
    if tail.is_empty(){return Ok(head)}
    let mut q=db.prepare_cached("INSERT INTO chat_message(chat_id,seq,owner,text,chain) VALUES(?1,?2,?3,?4,?5)")?;
    for (i,(owner,text)) in tail.iter().enumerate(){
        let seq=count+i;head=next_hash(head,seq,*owner,text);
        q.execute(params![id,seq,i64::from(*owner),text,head.as_slice()])?;
    }
    Ok(head)
}
fn project_values(h:&Header)->(Option<&str>,Option<&str>,Option<u64>){
    let p=h.record.project.as_ref();
    (p.map(|v|v.id.as_str()),p.map(|v|v.root.to_str().expect("validated UTF-8 root")),p.map(|v|v.generation))
}
pub(super) fn insert(db:&Connection,record:&ChatRecord)->Result<()>{
    let h=Header::from_record(record)?;
    let (owner,root,generation)=project_values(&h);
    db.execute("INSERT INTO chat(id,revision,owner,changed,record,project_root,project_generation,readonly,title,draft,workspace_policy,message_count,message_bytes,message_head)
        VALUES(?1,?2,?3,(SELECT coalesce(max(changed),0)+1 FROM chat),X'',?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![record.id,record.revision,owner,root,generation,i64::from(record.readonly),record.body.title,record.body.draft,
            policy_number(record.body.workspace_policy),h.count,h.bytes,h.head.as_slice()])?;
    ensure!(append(db,&record.id,0,ZERO,&record.body.messages)?==h.head,"Message append mismatch");
    Ok(())
}
// Update only metadata and add suffix rows. Caller transaction provides
// serialized writer and must commit or rollback the exact revision as a unit.
pub(super) fn replace(db:&Connection,previous:&Header,record:&ChatRecord,touch_changed:bool)->Result<()>{
    let h=Header::from_record(record)?;
    ensure!(record.id==previous.record.id&&record.revision==previous.record.revision.checked_add(1).context("Revision overflow")?,
        "Unexpected chat revision");
    previous.check_prefix(&record.body)?;
    previous.check_tail(db)?;
    ensure!(append(db,&record.id,previous.count,previous.head,&record.body.messages[previous.count..])?==h.head,"Message append mismatch");
    update_header(db,previous,&h,touch_changed)
}
fn update_header(db:&Connection,previous:&Header,h:&Header,touch_changed:bool)->Result<()>{
    let record=&h.record;
    let (owner,root,generation)=project_values(h);
    let n=db.execute("UPDATE chat SET revision=?1,owner=?2,project_root=?3,project_generation=?4,readonly=?5,title=?6,draft=?7,
        workspace_policy=?8,message_count=?9,message_bytes=?10,message_head=?11,
        changed=CASE WHEN ?12 THEN (SELECT max(changed)+1 FROM chat) ELSE changed END
        WHERE id=?13 AND revision=?14 AND length(record)=0",
        params![record.revision,owner,root,generation,i64::from(record.readonly),record.body.title,record.body.draft,
            policy_number(record.body.workspace_policy),h.count,h.bytes,h.head.as_slice(),touch_changed,record.id,previous.record.revision])?;
    ensure!(n==1,"Chat changed; reload");Ok(())
}
pub(super) fn save(db:&Connection,id:&str,revision:u64,body:&ChatBody)->Result<ChatRecord>{
    valid_body(body)?;
    let prior=header(db,id)?.context("Chat no longer exists")?;
    ensure!(!prior.record.readonly&&prior.record.revision==revision,"Chat changed or is read-only; reload");
    prior.check_prefix(body)?;
    let count=prior.count;
    let receipt=append_delta(db,prior,&body.title,&body.draft,body.workspace_policy,&body.messages[count..])?;
    Ok(ChatRecord{id:receipt.id,revision:receipt.revision,project:receipt.project,readonly:false,body:body.clone()})
}
pub(super) fn save_delta(db:&Connection,id:&str,revision:u64,count:usize,title:&str,draft:&str,policy:Option<WorkspaceAccessPolicy>,tail:&[(bool,String)])->Result<ChatAppendReceipt>{
    let prior=header(db,id)?.context("Chat no longer exists")?;
    ensure!(!prior.record.readonly&&prior.record.revision==revision&&prior.count==count,"Chat changed or message cursor is stale; reload");
    append_delta(db,prior,title,draft,policy,tail)
}
// Only the quick-origin ledger calls this path under its own exact
// actor/turn and presence transaction. Ordinary readonly save stays denied.
pub(super) fn append_quick_delta(db:&Connection,id:&str,revision:u64,count:usize,title:&str,tail:&[(bool,String)])->Result<ChatAppendReceipt>{
    let prior=header(db,id)?.context("Quick conversation no longer exists")?;
    ensure!(prior.record.readonly&&prior.record.project.is_none()&&prior.record.revision==revision&&prior.count==count
        &&prior.record.body.draft.is_empty()&&prior.record.body.workspace_policy.is_none(),"Quick archive revision changed");
    append_delta(db,prior,title,"",None,tail)
}
fn append_delta(db:&Connection,prior:Header,title:&str,draft:&str,policy:Option<WorkspaceAccessPolicy>,tail:&[(bool,String)])->Result<ChatAppendReceipt>{
    prior.check_tail(db)?;
    let count=prior.count.checked_add(tail.len()).context("Message count overflow")?;
    let bytes=tail.iter().try_fold(prior.bytes,|n,(_,text)|n.checked_add(text.len())).context("Message bytes overflow")?;
    ensure!(title.len()<=MAX_CHAT_TITLE_BYTES&&draft.len()<=MAX_CHAT_DRAFT_BYTES&&count<=MAX_CHAT_RECORD_MESSAGES&&bytes<=MAX_CHAT_RECORD_BYTES
        &&tail.iter().all(|(_,text)|text.len()<=MAX_CHAT_MESSAGE_BYTES)
        &&title.len()+draft.len()+bytes<=MAX_CHAT_RECORD_BYTES,"Conversation exceeds the local record limit");
    let unchanged=tail.is_empty()&&prior.record.body.title==title&&prior.record.body.draft==draft&&prior.record.body.workspace_policy==policy;
    if unchanged{return Ok(ChatAppendReceipt{id:prior.record.id,revision:prior.record.revision,project:prior.record.project,message_count:prior.count})}
    let revision=prior.record.revision.checked_add(1).context("Revision overflow")?;
    ensure!(revision<=i64::MAX as u64,"Unsupported chat revision");
    let head=append(db,&prior.record.id,prior.count,prior.head,tail)?;
    let next=Header{record:ChatRecord{id:prior.record.id.clone(),revision,project:prior.record.project.clone(),readonly:prior.record.readonly,
        body:ChatBody{title:title.to_owned(),draft:draft.to_owned(),messages:vec![],workspace_policy:policy}},count,bytes,head};
    update_header(db,&prior,&next,true)?;
    Ok(ChatAppendReceipt{id:next.record.id,revision,project:next.record.project,message_count:count})
}

// Historical association receipts refer to immutable admitted message prefix
// rows instead of serializing the same transcript repeatedly. Legacy raw
// prior/next blobs are retained unchanged; they remain valid old evidence.
fn insert_association_state(db:&Connection,assoc_revision:u64,side:i64,record:&ChatRecord)->Result<()>{
    let h=Header::from_record(record)?;
    let (owner,root,generation)=project_values(&h);
    db.execute("INSERT INTO association_state(id,association_revision,side,revision,owner,project_root,project_generation,readonly,title,draft,workspace_policy,message_count,message_bytes,message_head)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![record.id,assoc_revision,side,record.revision,owner,root,generation,i64::from(record.readonly),
            record.body.title,record.body.draft,policy_number(record.body.workspace_policy),h.count,h.bytes,h.head.as_slice()])?;
    Ok(())
}
pub(super) fn association(db:&Connection,prior:Option<&ChatRecord>,next:&ChatRecord)->Result<()>{
    db.execute("INSERT INTO association(id,revision,prior,next) VALUES(?1,?2,?3,X'')",
        params![next.id,next.revision,prior.map(|_|&[] as &[u8])])?;
    if let Some(prior)=prior{insert_association_state(db,next.revision,0,prior)?;}
    insert_association_state(db,next.revision,1,next)
}
#[cfg(test)]
pub(super) fn associated_record(db:&Connection,id:&str,rev:u64,side:i64)->Result<Option<ChatRecord>>{
    let old:Option<Vec<u8>>=db.query_row(if side==0{"SELECT prior FROM association WHERE id=? AND revision=?"}else{"SELECT next FROM association WHERE id=? AND revision=?"},
        params![id,rev],|r|r.get(0))?;
    let Some(old)=old else{return Ok(None)};
    if !old.is_empty(){return Ok(Some(serde_json::from_slice(&old)?))}
    let q=format!("SELECT {HEAD_COLUMNS} FROM association_state WHERE id=? AND association_revision=? AND side=?");
    let h=decode_header(db.query_row(&q,params![id,rev,side],raw)?)?;
    Ok(Some(checked_messages(db,h,false)?))
}

pub(super) fn migrate(db:&Connection)->Result<()>{
    db.execute_batch("ALTER TABLE chat ADD COLUMN project_root TEXT;
        ALTER TABLE chat ADD COLUMN project_generation INTEGER;
        ALTER TABLE chat ADD COLUMN readonly INTEGER NOT NULL DEFAULT 0 CHECK(readonly IN (0,1));
        ALTER TABLE chat ADD COLUMN title TEXT NOT NULL DEFAULT '';
        ALTER TABLE chat ADD COLUMN draft TEXT NOT NULL DEFAULT '';
        ALTER TABLE chat ADD COLUMN workspace_policy INTEGER CHECK(workspace_policy BETWEEN 0 AND 63);
        ALTER TABLE chat ADD COLUMN message_count INTEGER NOT NULL DEFAULT 0 CHECK(message_count BETWEEN 0 AND 8192);
        ALTER TABLE chat ADD COLUMN message_bytes INTEGER NOT NULL DEFAULT 0 CHECK(message_bytes BETWEEN 0 AND 2097152);
        ALTER TABLE chat ADD COLUMN message_head BLOB NOT NULL DEFAULT X'0000000000000000000000000000000000000000000000000000000000000000' CHECK(length(message_head)=32);
        CREATE TABLE chat_message(chat_id TEXT NOT NULL REFERENCES chat(id),seq INTEGER NOT NULL CHECK(seq BETWEEN 0 AND 8191),
            owner INTEGER NOT NULL CHECK(owner IN(0,1)),text TEXT NOT NULL,chain BLOB NOT NULL CHECK(length(chain)=32),
            PRIMARY KEY(chat_id,seq)) WITHOUT ROWID;
        CREATE TABLE association_state(id TEXT NOT NULL,association_revision INTEGER NOT NULL,side INTEGER NOT NULL CHECK(side IN(0,1)),
            revision INTEGER NOT NULL,owner TEXT,project_root TEXT,project_generation INTEGER,readonly INTEGER NOT NULL CHECK(readonly IN(0,1)),
            title TEXT NOT NULL,draft TEXT NOT NULL,workspace_policy INTEGER CHECK(workspace_policy BETWEEN 0 AND 63),
            message_count INTEGER NOT NULL CHECK(message_count BETWEEN 0 AND 8192),message_bytes INTEGER NOT NULL CHECK(message_bytes BETWEEN 0 AND 2097152),
            message_head BLOB NOT NULL CHECK(length(message_head)=32),PRIMARY KEY(id,association_revision,side),
            FOREIGN KEY(id,association_revision) REFERENCES association(id,revision)) WITHOUT ROWID;")?;
    // Keyset pages, then one bounded row at a time: migration never buffers
    // the complete catalog or rewrites an original association event.
    let mut cursor=String::new();
    loop{
        let ids={let mut q=db.prepare("SELECT id FROM chat WHERE id>? ORDER BY id LIMIT 128")?;
            let rows=q.query_map([&cursor],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;rows};
        if ids.is_empty(){break}
        for id in ids{
            let record=super::ChatCatalog::read_legacy(db,&id)?.context("Legacy chat missing")?;
            let h=Header::from_record(&record)?;let (_,root,generation)=project_values(&h);
            ensure!(append(db,&id,0,ZERO,&record.body.messages)?==h.head,"Migrated message digest mismatch");
            let n=db.execute("UPDATE chat SET record=X'',project_root=?1,project_generation=?2,readonly=?3,title=?4,draft=?5,workspace_policy=?6,
                message_count=?7,message_bytes=?8,message_head=?9 WHERE id=?10 AND revision=?11",
                params![root,generation,i64::from(record.readonly),record.body.title,record.body.draft,policy_number(record.body.workspace_policy),
                    h.count,h.bytes,h.head.as_slice(),id,record.revision])?;
            ensure!(n==1,"Legacy chat changed during migration");
            cursor=id;
        }
    }
    db.pragma_update(None,"user_version",3)?;
    Ok(())
}
