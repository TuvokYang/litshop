//! Scope-limited owner-side research history transfer. This is neither a
//! provider session archive nor a tool permission / model-profile migration.
use anyhow::{ensure,Context,Result};
use rusqlite::{Connection,OpenFlags,params};
use serde::{Deserialize,Serialize};
use sha2::{Sha256,Digest};
use std::{collections::BTreeSet,path::{Path,PathBuf},fs};
use crate::{study_project::StudyProject,agent_chat_catalog::{ChatCatalog,ChatProject,ChatRecord,MAX_CHAT_V1_JSON_BYTES},
    prompt_attachments::{AttachmentStore,ArchivedAttachment}};
use litshop_plugins::{turn_transcript::{TranscriptRecord,TranscriptStart,TranscriptTerminal,TurnTranscriptStore},
    turn_telemetry::{TurnTelemetryRecord,TurnTelemetryStore}};
const APPLICATION:i64=0x4c534852;
const LIMIT:u64=512*1024*1024;
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
// source digest records the canonical original typed telemetry receipt;
// safe digest covers the portable projection whose envelope hash is different.
struct Turn { start:TranscriptStart,terminal:Option<TranscriptTerminal>,statistics:Option<TurnTelemetryRecord>, telemetry_source_sha256:Option<String>, telemetry_safe_sha256:Option<String> }
impl Turn {fn record(&self)->TranscriptRecord{TranscriptRecord{start:self.start.clone(),terminal:self.terminal.clone()}}}
fn device()->Result<PathBuf>{let p=litshop_plugins::agent_profiles::default_registry_path()?;Ok(p.parent().context("Missing device root")?.to_owned())}
fn binding(p:&StudyProject)->Result<ChatProject>{let x=p.snapshot()?;Ok(ChatProject{id:x.id,generation:x.generation,root:p.root().to_owned()})}
fn owner_uuid(s:&str)->Result<()> {ensure!(uuid::Uuid::parse_str(s)?.to_string()==s,"Invalid research archive identity");Ok(())}
fn hash<T:Serialize>(v:&T)->Result<String>{Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(v)?)))}
fn no_profiles(t:&mut TurnTelemetryRecord){
    // Preserve historical model identifiers, time, token, tool observations,
    // per-turn cost and safe timing; remove device/profile/account associations.
    t.profile_id="archived".into();t.profile_revision=1;t.executable_sha256="0".repeat(64);
    t.config_before.options.clear();t.config_after.options.clear();
    t.quota_before=None;t.quota_after=None;t.quota_after_observed=false;
}
fn size_guard(path:&Path)->Result<()> {
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.len()<=LIMIT,"Invalid research history file");Ok(())
}
pub fn export_history(project:&StudyProject,destination:&Path,guard:&dyn Fn()->bool)->Result<()>{
    export_history_from_device(project,destination,&device()?,guard)
}
/// Trusted local host only; never a model or wire supplied path.
pub fn export_history_from_device(project:&StudyProject,destination:&Path,base:&Path,guard:&dyn Fn()->bool)->Result<()>{
    ensure!(base.is_absolute()&&guard(),"Unreviewed history root");
    project.revalidate()?;let p=binding(project)?;
    export_from(&p,base,destination,guard)?;
    project.revalidate()?;ensure!(binding(project)?==p,"Research changed during history export");Ok(())
}
fn export_from(p:&ChatProject,base:&Path,path:&Path,guard:&dyn Fn()->bool)->Result<()>{
    owner_uuid(&p.id)?;ensure!(guard()&&!path.try_exists()?,"History destination unavailable");
    let transcripts=match TurnTranscriptStore::open_existing(base)?{Some(s)=>s.export_project_exact(&p.id)?,None=>vec![]};
    let telemetry=TurnTelemetryStore::open_existing(base)?;
    let tmp=tempfile::NamedTempFile::new_in(path.parent().context("Missing history parent")?)?;
    let mut db=Connection::open(tmp.path())?;
    db.execute_batch("CREATE TABLE owner(id TEXT PRIMARY KEY);CREATE TABLE chat(id TEXT PRIMARY KEY,body BLOB NOT NULL);
        CREATE TABLE turn(epoch TEXT,number INTEGER,body BLOB NOT NULL,PRIMARY KEY(epoch,number));
        CREATE TABLE attachment(chat TEXT,seq INTEGER,body BLOB NOT NULL,payload BLOB,PRIMARY KEY(chat,seq));
        PRAGMA synchronous=FULL;PRAGMA user_version=1;")?;
    db.pragma_update(None,"application_id",APPLICATION)?;
    let tx=db.transaction()?;tx.execute("INSERT INTO owner VALUES(?1)",[&p.id])?;
    let mut used=0u64;
    // Stage each checked conversation into the destination transaction
    // immediately. A later source integrity failure drops the complete
    // temporary archive instead of publishing an incomplete prefix.
    ChatCatalog::visit_project_archive_records(&base.join("research-chats.sqlite3"),p,guard,&mut |id,body|{
        used=used.checked_add(body.len() as u64).context("Research history byte overflow")?;
        ensure!(guard()&&used<=LIMIT,"History export cancelled or byte budget exceeded");
        tx.execute("INSERT INTO chat VALUES(?1,?2)",params![id,body])?;
        for (seq,mut a) in AttachmentStore::export_conversation(&base.join("prompt-attachments"),id)?.into_iter().enumerate(){
            let bytes=a.bytes.take();let body=serde_json::to_vec(&a)?;
            used+=body.len() as u64+bytes.as_ref().map_or(0,|b|b.len() as u64);
            ensure!(guard()&&used<=LIMIT,"History export cancelled or byte budget exceeded");
            tx.execute("INSERT INTO attachment VALUES(?1,?2,?3,?4)",params![id,seq,body,bytes])?;
        }
        Ok(())
    })?;
    for r in transcripts{
        ensure!(guard(),"History export cancelled");
        let mut source_hash=None;let statistics=if let Some(id)=r.terminal.as_ref().and_then(|t|t.telemetry_id.as_deref()){
            let mut t=telemetry.as_ref().context("Missing referenced telemetry")?.read_exact(id,&r.start.session_epoch,r.start.turn)?;
            ensure!(t.local_session_id==r.start.local_id,"Telemetry session mismatch");source_hash=Some(hash(&t)?);no_profiles(&mut t);Some(t)
        }else{None};
        let epoch=r.start.session_epoch.clone();let n=r.start.turn;
        let safe_hash=statistics.as_ref().map(hash).transpose()?;let body=serde_json::to_vec(&Turn{start:r.start,terminal:r.terminal,statistics,telemetry_source_sha256:source_hash,telemetry_safe_sha256:safe_hash})?;used+=body.len() as u64;
        ensure!(used<=LIMIT,"Research history byte budget");tx.execute("INSERT INTO turn VALUES(?1,?2,?3)",params![epoch,n,body])?;
    }
    tx.commit()?;drop(db);size_guard(tmp.path())?;
    validate_history(&p.id,tmp.path())?;
    tmp.as_file().sync_all()?;ensure!(guard(),"History export cancelled");
    tmp.persist_noclobber(path).map_err(|_|anyhow::anyhow!("History export destination changed"))?.sync_all()?;Ok(())
}
struct Contents{chats:Vec<ChatRecord>,turns:Vec<Turn>,attachments:Vec<(String,Vec<ArchivedAttachment>)>}
fn load(id:&str,path:&Path)->Result<Contents>{read_history(id,path,true)}
// Validate a portable v1 database without retaining its entire payload.
// Restore still explicitly materializes Contents, and remains bounded by
// the v1 archive cap. Validation must not weaken any of the original checks.
fn read_history(id:&str,path:&Path,retain:bool)->Result<Contents>{
    owner_uuid(id)?;size_guard(path)?;
    let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.pragma_update(None,"trusted_schema","OFF")?;
    ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==APPLICATION
        &&db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1
        &&db.query_row("SELECT count(*) FROM owner",[],|r|r.get::<_,i64>(0))?==1
        &&db.query_row("SELECT id FROM owner",[],|r|r.get::<_,String>(0))?==id,"Foreign research history");
    ensure!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get::<_,u64>(0))?==4
        &&db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('owner','chat','turn','attachment')",[],|r|r.get::<_,u64>(0))?==4,"Invalid portable history database schema");
    ensure!(db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0))?=="ok","Research history corrupt");
    let mut chats=vec![];let mut ids=BTreeSet::new();let mut chat_ids=vec![];
    let mut q=db.prepare("SELECT id,body FROM chat LIMIT 1025")?;let mut rows=q.query([])?;
    while let Some(r)=rows.next()?{
        let key:String=r.get(0)?;owner_uuid(&key)?;
        let bytes=r.get_ref(1)?.as_blob()?;
        ensure!(bytes.len()<=MAX_CHAT_V1_JSON_BYTES,"Oversize archived chat record");
        let chat:ChatRecord=serde_json::from_slice(bytes)?;
        ensure!(chat.id==key&&chat.project.is_none()&&chat.readonly&&chat.body.workspace_policy.is_none()&&ids.insert(key.clone()),"Invalid archived chat");
        crate::agent_chat_catalog::validate_archived_chat(&chat)?;
        chat_ids.push(key);
        if retain{chats.push(chat);}
    }
    ensure!(chat_ids.len()<=1024,"History chat budget");
    let mut turns=vec![];let mut turn_count=0usize;
    let mut q=db.prepare("SELECT epoch,number,body FROM turn LIMIT 1025")?;let mut rows=q.query([])?;
    while let Some(r)=rows.next()?{
        let t:Turn=serde_json::from_slice(r.get_ref(2)?.as_blob()?)?;
        ensure!(t.start.session_epoch==r.get::<_,String>(0)?&&t.start.turn==r.get::<_,u64>(1)?,"History turn identity mismatch");
        TurnTranscriptStore::check_archived_record(id,&t.record())?;
        if let Some(s)=&t.statistics{
            ensure!(t.telemetry_source_sha256.as_ref().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))&&t.telemetry_safe_sha256.as_ref()==Some(&hash(s)?),"Telemetry archive digest mismatch");
            ensure!(s.profile_id=="archived"&&s.profile_revision==1&&s.executable_sha256=="0".repeat(64)
                &&s.config_before.options.is_empty()&&s.config_after.options.is_empty()&&s.quota_before.is_none()&&s.quota_after.is_none()&&!s.quota_after_observed
                &&s.session_epoch.as_deref()==Some(&t.start.session_epoch)&&s.turn==t.start.turn&&s.local_session_id==t.start.local_id
                &&t.terminal.as_ref().and_then(|x|x.telemetry_id.as_deref())==Some(&s.id),"Invalid archived telemetry");
        }else{ensure!(t.telemetry_source_sha256.is_none()&&t.telemetry_safe_sha256.is_none()&&t.terminal.as_ref().and_then(|x|x.telemetry_id.as_ref()).is_none(),"Missing archive telemetry proof");}
        turn_count+=1;
        if retain{turns.push(t);}
    }ensure!(turn_count<=1024,"History turn budget");
    let mut attachments=vec![];let mut count=0u64;
    for chat_id in chat_ids{
        let mut q=db.prepare("SELECT body,payload FROM attachment WHERE chat=?1 ORDER BY seq LIMIT 4097")?;
        let mut rows=q.query([&chat_id])?;let mut a=vec![];let mut seen=BTreeSet::new();
        while let Some(r)=rows.next()?{
            let mut item:ArchivedAttachment=serde_json::from_slice(r.get_ref(0)?.as_blob()?)?;
            ensure!(item.bytes.is_none(),"Unexpected embedded attachment data");
            item.bytes=r.get(1)?;item.validate(&chat_id)?;
            ensure!(seen.insert(item.meta.id.clone()),"Duplicate archived attachment");count+=1;
            if retain{a.push(item);}
        }ensure!(seen.len()<=4096,"Attachment count budget");
        if retain{attachments.push((chat_id,a));}
    }
    ensure!(count==db.query_row("SELECT count(*) FROM attachment",[],|r|r.get::<_,u64>(0))?,"Foreign attachment records");
    Ok(Contents{chats,turns,attachments})
}
pub fn validate_history(project_id:&str,path:&Path)->Result<()> {read_history(project_id,path,false).map(|_|())}
/// Read-only portable projection for a research history view. No profile
/// identifiers, credentials, options, or account balances enter the UI layer.
#[derive(Serialize)]
pub struct PortableTurn {
    pub start:TranscriptStart,
    pub terminal:Option<TranscriptTerminal>,
    pub reported_model:Option<String>,
    pub statistics:Option<litshop_plugins::turn_telemetry::TurnStatistics>,
}
pub fn portable_turns(project:&StudyProject,task_id:Option<&str>,after:usize,limit:usize)->Result<Vec<PortableTurn>>{
    ensure!((1..=128).contains(&limit)&&after<=1024,"Invalid portable history cursor");
    project.revalidate()?;let p=binding(project)?;
    let mut data=load(&p.id,&p.root.join("history.sqlite3"))?;
    data.turns.retain(|t|t.start.scope.task_id.as_deref()==task_id);
    data.turns.sort_by(|a,b|(&a.start.started_at_unix_ms,&a.start.session_epoch,&a.start.turn).cmp(&(&b.start.started_at_unix_ms,&b.start.session_epoch,&b.start.turn)));
    Ok(data.turns.into_iter().skip(after).take(limit).map(|t|{
        let model=t.statistics.as_ref().and_then(model);
        PortableTurn{start:t.start,terminal:t.terminal,reported_model:model,statistics:t.statistics.map(|x|x.statistics)}
    }).collect())
}

fn model(t:&TurnTelemetryRecord)->Option<String>{
    t.model_calls.first().and_then(|x|x.model.as_ref()).filter(|m|!t.model_calls_truncated
      &&t.model_calls.len()==t.statistics.observed_model_calls&&t.model_calls.iter().all(|x|x.model.as_ref()==Some(*m))).cloned()
}
fn history_telemetry(t:&Turn)->Option<crate::coordinator_history::HistoryTelemetry>{
    let r=t.statistics.as_ref()?;
    Some(crate::coordinator_history::HistoryTelemetry{receipt_id:r.id.clone(),reported_model:model(r),statistics:r.statistics.clone()})
}
/// An actual canonical scheduler-selected terminal attempt may read its
/// portable historical projection, not claim an actor/profile/epoch grant.
pub(crate) fn portable_task_page(project:&StudyProject,attempt:&crate::study_scheduler::ProgressAttempt,
    completion:Option<crate::task_history::TaskCompletionReceipt>,cursor:Option<crate::coordinator_history::HistoryCursor>,limit:usize
)->Result<Option<crate::task_history::TaskHistoryPage>>{
    use crate::{coordinator_history::{HistoryCursor,HistoryChunk,HistoryOrigin,MAX_CHUNK,MAX_HISTORY_PAGE},study_scheduler::TaskStatus,
      research_progress_service::ArchiveAvailability,task_history::TaskHistoryPage};
    let path=project.root().join("history.sqlite3");if !path.try_exists()?{return Ok(None)}
    if !matches!(attempt.status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted){return Ok(None)}
    ensure!((1..=MAX_HISTORY_PAGE).contains(&limit),"Invalid portable page limit");
    let p=binding(project)?;
    let mut turns=load(&p.id,&path)?.turns;
    turns.retain(|t|t.start.scope.task_id.as_deref()==Some(&attempt.task_id)&&t.start.scope.task_attempt_id.as_deref()==Some(&attempt.attempt_id));
    if turns.is_empty(){return Ok(None)}
    let epoch=turns[0].start.session_epoch.clone();
    ensure!(turns.iter().all(|t|t.start.local_id==attempt.attempt_id&&t.start.session_epoch==epoch
        &&t.start.scope.project_revision.is_some_and(|v|v<=p.generation)
        &&attempt.started_ms.is_some_and(|s|t.start.started_at_unix_ms>=s)
        &&t.terminal.as_ref().is_none_or(|x|attempt.ended_ms.is_some_and(|e|x.ended_at_unix_ms<=e))),"Portable task history scope mismatch");
    turns.sort_by_key(|t|t.start.turn);
    let mut c=cursor.clone().unwrap_or(HistoryCursor{turn_index:0,origin:HistoryOrigin::Human,byte_offset:0});
    ensure!(c.turn_index<turns.len(),"Invalid portable history cursor");
    let mut chunks=Vec::new();
    while chunks.len()<limit&&c.turn_index<turns.len(){
        let t=&turns[c.turn_index];
        let text=match c.origin{HistoryOrigin::Human=>t.start.user_text.as_str(),
            HistoryOrigin::Assistant=>t.terminal.as_ref().context("Missing archived assistant")?.assistant_text.as_str()};
        ensure!(c.byte_offset<=text.len()&&text.is_char_boundary(c.byte_offset)&&(c.byte_offset<text.len()||text.is_empty()),"Invalid portable history offset");
        let mut end=(c.byte_offset+MAX_CHUNK).min(text.len());while !text.is_char_boundary(end){end-=1;}
        let done=end==text.len();
        let telemetry=(c.origin==HistoryOrigin::Assistant&&c.byte_offset==0).then(||history_telemetry(t)).flatten();
        chunks.push(HistoryChunk{turn_index:c.turn_index,session_epoch:epoch.clone(),turn:t.start.turn,project_generation:t.start.scope.project_revision.unwrap_or(0),
            profile_name:String::new(),started_ms:t.start.started_at_unix_ms,ended_ms:t.terminal.as_ref().map(|x|x.ended_at_unix_ms),
            outcome:t.terminal.as_ref().map(|x|x.outcome),origin:c.origin,byte_offset:c.byte_offset,message_complete:done,
            text:text[c.byte_offset..end].to_owned(),source_truncated:c.origin==HistoryOrigin::Assistant&&t.terminal.as_ref().is_some_and(|x|x.truncated),telemetry});
        if !done{c.byte_offset=end;}else if c.origin==HistoryOrigin::Human&&t.terminal.is_some(){c.origin=HistoryOrigin::Assistant;c.byte_offset=0;}
        else{c.turn_index+=1;c.origin=HistoryOrigin::Human;c.byte_offset=0;}
    }
    Ok(Some(TaskHistoryPage{task_id:attempt.task_id.clone(),attempt_id:attempt.attempt_id.clone(),claim_revision:attempt.claim_revision,
        availability:ArchiveAvailability::Available,total_turns:turns.len(),session_epoch:Some(epoch),chunks,next:(c.turn_index<turns.len()).then_some(c),
        completion:cursor.is_none().then_some(completion).flatten()}))
}
/// The existing Coordinator page already verified canonical actor epochs;
/// supplement only matching archived history chunks, never active grants.
pub(crate) fn enrich_coordinator_history(project:&StudyProject,page:&mut crate::coordinator_history::CoordinatorHistoryPage)->Result<()>{
    use crate::coordinator_history::HistoryOrigin;
    let path=project.root().join("history.sqlite3");if !path.try_exists()?{return Ok(())}
    let p=binding(project)?;let data=load(&p.id,&path)?;
    for chunk in &mut page.chunks{
        if let Some(t)=data.turns.iter().find(|t|t.start.scope.task_id.is_none()&&t.start.local_id==page.conversation_id
            &&t.start.session_epoch==chunk.session_epoch&&t.start.turn==chunk.turn&&t.start.scope.project_revision==Some(chunk.project_generation)){
            let text=if chunk.origin==HistoryOrigin::Human{Some(t.start.user_text.as_str())}else{t.terminal.as_ref().map(|x|x.assistant_text.as_str())};
            ensure!(text.and_then(|s|s.get(chunk.byte_offset..chunk.byte_offset+chunk.text.len()))==Some(&chunk.text),"Portable Coordinator history mismatch");
            chunk.profile_name.clear();
            if chunk.origin==HistoryOrigin::Assistant&&chunk.byte_offset==0&&chunk.telemetry.is_none(){chunk.telemetry=history_telemetry(t);}
        }
    }
    Ok(())
}

/// Host-only local restore after the target research root is finalized and
/// bound. Preflight every store; publication is individually durable and
/// no-clobber/idempotent, but not a distributed transaction.
/// Preflight the exact prospective new root BEFORE publishing the research.
pub fn preflight_history(project_id:&str,root:&Path,generation:u64,path:&Path,guard:&dyn Fn()->bool)->Result<()> {
    preflight_history_from_device(project_id,root,generation,path,&device()?,guard)
}
pub fn preflight_history_from_device(project_id:&str,root:&Path,generation:u64,path:&Path,base:&Path,guard:&dyn Fn()->bool)->Result<()> {
    ensure!(root.is_absolute()&&base.is_absolute()&&generation>0&&guard(),"Invalid prospective research root");
    let p=ChatProject{id:project_id.to_owned(),root:root.to_owned(),generation};
    let data=load(project_id,path)?;preflight_into(&p,base,&data,guard)
}
fn preflight_into(p:&ChatProject,base:&Path,data:&Contents,guard:&dyn Fn()->bool)->Result<()>{
    ensure!(guard(),"History restore cancelled");
    if !base.try_exists()?{return Ok(())}
    if base.join("research-chats.sqlite3").try_exists()?{
        ChatCatalog::open(&base.join("research-chats.sqlite3"))?.restore_archived_records(p,&data.chats,false)?;
    }
    let transcripts=TurnTranscriptStore::open_existing(base)?;
    let telemetry=TurnTelemetryStore::open_existing(base)?;
    for t in &data.turns{
        ensure!(guard(),"History restore cancelled");
        if let Some(s)=&transcripts{s.restore_archived_record(&p.id,&t.record(),false)?;}
        if let (Some(store),Some(s))=(&telemetry,&t.statistics){store.restore_archived_record(s,false)?;}
    }
    for (chat,rows) in &data.attachments{
        ensure!(guard(),"History restore cancelled");
        let actual=AttachmentStore::export_conversation(&base.join("prompt-attachments"),chat)?;
        ensure!(actual.is_empty()||actual==*rows,"Existing attachment history conflicts");
    }Ok(())
}
pub fn restore_history(project:&StudyProject,path:&Path,guard:&dyn Fn()->bool)->Result<()> {
    let base=device()?;
    restore_history_inner(project,path,&base,true,guard)
}
pub fn restore_history_into_device(project:&StudyProject,path:&Path,base:&Path,guard:&dyn Fn()->bool)->Result<()> {
    // Explicitly bound host roots must exist. Never fall back to, create,
    // or inspect the process's ambient user home in this mode.
    ensure!(base.is_absolute()&&base.is_dir()&&guard(),"Reviewed history root unavailable");
    restore_history_inner(project,path,base,false,guard)
}
fn restore_history_inner(project:&StudyProject,path:&Path,base:&Path,default_device:bool,guard:&dyn Fn()->bool)->Result<()> {
    ensure!(guard(),"History restore cancelled");
    project.revalidate()?;let p=binding(project)?;
    let data=load(&p.id,path)?;
    if data.chats.is_empty()&&data.turns.is_empty(){return Ok(())}
    preflight_into(&p,base,&data,guard)?;
    if !base.try_exists()?{ensure!(default_device,"Reviewed history root disappeared");let _=ChatCatalog::device()?;}
    restore_into(&p,base,path,guard)?;
    project.revalidate()?;ensure!(binding(project)?==p,"Research changed during history restore");Ok(())
}
fn restore_into(p:&ChatProject,base:&Path,path:&Path,guard:&dyn Fn()->bool)->Result<()> {
    let data=load(&p.id,path)?;ensure!(guard(),"History restore cancelled");
    preflight_into(p,base,&data,guard)?;
    let mut catalog=ChatCatalog::open(&base.join("research-chats.sqlite3"))?;
    let transcripts=TurnTranscriptStore::open(base)?;
    let attachments=AttachmentStore::open(&base.join("prompt-attachments"))?;
    let telemetry=TurnTelemetryStore::open(base)?;
    for apply in [false,true] {
        ensure!(guard(),"History restore cancelled");
        catalog.restore_archived_records(p,&data.chats,apply)?;
        for t in &data.turns{
            ensure!(guard(),"History restore cancelled");
            transcripts.restore_archived_record(&p.id,&t.record(),apply)?;
            if let Some(s)=&t.statistics{telemetry.restore_archived_record(s,apply)?;}
        }
        for (chat,rows) in &data.attachments{
            ensure!(guard(),"History restore cancelled");attachments.restore_conversation(chat,rows,apply)?;
        }
    }Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::agent_chat_catalog::ChatBody;
    use litshop_plugins::turn_transcript::TranscriptScope;
    use litshop_plugins::turn_telemetry::{TurnOutcome,TurnStatistics,TurnConfigSnapshot,TokenBasis,ToolObservation};
    fn uuid()->String{uuid::Uuid::new_v4().to_string()}
    #[test]
    fn streamed_v1_export_exact_and_incomplete_stage_never_publishes()->Result<()>{
        let origin=tempfile::tempdir()?;let dest=tempfile::tempdir()?;
        let p=ChatProject{id:uuid(),generation:2,root:origin.path().join("study")};
        let source=origin.path().join("research-chats.sqlite3");
        let mut catalog=ChatCatalog::open(&source)?;
        // Canonical ids give a known order, so later corruption must fail
        // after at least one successfully staged record.
        let ids=["00000000-0000-4000-8000-000000000001","00000000-0000-4000-8000-000000000002"];
        let body=ChatBody{title:"多记录\"".into(),draft:"草稿".into(),
            messages:vec![(true,"研究\n\t🧪".repeat(50000)),(false,String::new())],
            workspace_policy:Some(litshop_plugins::approval_policy::WorkspaceAccessPolicy::new_session())};
        let first=catalog.insert(ids[0],&p,&body)?;
        let second=catalog.insert(ids[1],&p,&body)?;
        let mut exported=vec![];
        ChatCatalog::visit_project_archive_records(&source,&p,&||true,&mut |id,blob|{
            let mut expected=if id==ids[0]{first.clone()}else{second.clone()};
            expected.project=None;expected.readonly=true;expected.body.workspace_policy=None;
            assert_eq!(blob,serde_json::to_vec(&expected)?);
            exported.push(id.to_owned());Ok(())
        })?;
        assert_eq!(exported,ids);
        let good=dest.path().join("good.sqlite3");
        export_from(&p,origin.path(),&good,&||true)?;
        let verified=read_history(&p.id,&good,false)?;
        assert!(verified.chats.is_empty()&&verified.turns.is_empty()&&verified.attachments.is_empty());
        assert_eq!(load(&p.id,&good)?.chats.len(),2);
        let raw=Connection::open(&good)?;
        assert_eq!(raw.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?,1);
        assert_eq!(raw.query_row("SELECT count(*) FROM chat",[],|r|r.get::<_,usize>(0))?,2);
        drop(raw);
        // Cancellation stops at a record boundary. No archive is published.
        let calls=std::cell::Cell::new(0);
        let aborted=dest.path().join("cancelled.sqlite3");
        assert!(export_from(&p,origin.path(),&aborted,&||{let n=calls.get();calls.set(n+1);n<5}).is_err());
        assert!(!aborted.exists());
        // A bad final record must also leave no published partial output.
        Connection::open(&source)?.execute("UPDATE chat_message SET text='corrupt' WHERE chat_id=?1 AND seq=0",[ids[1]])?;
        let mut staged=0;
        assert!(ChatCatalog::visit_project_archive_records(&source,&p,&||true,&mut |_,_|{staged+=1;Ok(())}).is_err());
        assert_eq!(staged,1);
        let bad=dest.path().join("bad.sqlite3");
        assert!(export_from(&p,origin.path(),&bad,&||true).is_err());
        assert!(!bad.exists());
        assert_eq!(catalog.get(ids[0])?.unwrap(),first);
        Ok(())
    }
    #[test]
    fn exact_cross_device_history_and_collision()->Result<()>{
        let origin=tempfile::tempdir()?;let target=tempfile::tempdir()?;let package=tempfile::tempdir()?;
        let p=ChatProject{id:uuid(),generation:3,root:origin.path().join("study")};
        let other=ChatProject{id:uuid(),generation:1,root:origin.path().join("private")};
        let chat=uuid();let foreign=uuid();
        let b=ChatBody{title:"研究".into(),messages:vec![(true,"原文\n".into()),(false,"完整回答".into())],..Default::default()};
        let mut cat=ChatCatalog::open(&origin.path().join("research-chats.sqlite3"))?;
        cat.insert(&chat,&p,&b)?;cat.insert(&foreign,&other,&ChatBody{title:"Other research secret".into(),..Default::default()})?;
        let a=AttachmentStore::open(&origin.path().join("prompt-attachments"))?;
        let payload=b"original attachment";
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        let item=a.import_bytes(&chat,"data.txt",payload,&guard)?;
        let turn_id=uuid();a.mark_sent(&chat,&[item.clone()],&turn_id)?;a.bind_attempt_message(&chat,&turn_id,0)?;
        a.import_bytes(&foreign,"private.txt",b"foreign attachment",&guard)?;
        let source=TurnTranscriptStore::open(origin.path())?;
        let epoch=uuid();
        let start=TranscriptStart{local_id:chat.clone(),session_epoch:epoch.clone(),turn:1,
            scope:TranscriptScope{project_id:Some(p.id.clone()),project_revision:Some(3),task_id:None,task_attempt_id:None},
            started_at_unix_ms:100,user_text:"精确原文本".into()};
        let tid=uuid();
        let stats=TurnStatistics{tokens:litshop_plugins::agent_telemetry::CanonicalTokens{write:Some(7),..Default::default()},
           token_basis:TokenBasis::ObservedModelCalls,observed_model_calls:1,tools:ToolObservation::default(),elapsed_ms:50,
           average_tps:Some(140.),max_tps:None,rpm:None,cache_hit_percent:None};
        let original=TurnTelemetryRecord{environment:None,id:tid.clone(),local_session_id:chat.clone(),session_epoch:Some(epoch.clone()),
            profile_id:"secret_profile_identity".into(),profile_revision:9,executable_sha256:"a".repeat(64),turn:1,started_at_unix_ms:110,ended_at_unix_ms:160,
            outcome:TurnOutcome::Completed,config_before:TurnConfigSnapshot{model:Some("test-model".into()),..Default::default()},config_after:Default::default(),
            context_before:None,context_after:None,cumulative_before:None,cumulative_after:None,cost_before:None,cost_after:None,
            quota_before:None,quota_after:None,quota_after_observed:false,reported_turn:None,
            model_calls:vec![litshop_plugins::agent_telemetry::ModelCallUsage{model:Some("test-model".into()),counts:litshop_plugins::agent_telemetry::TokenUsage{total_tokens:7,input_tokens:None,output_tokens:Some(7),cached_read_tokens:None,cached_write_tokens:None,thought_tokens:None}}],
            model_calls_truncated:false,statistics:stats.clone(),native_tool_timing:None};
        TurnTelemetryStore::open(origin.path())?.append(&original)?;
        let terminal=TranscriptTerminal{start_sha256:hash(&start)?,outcome:TurnOutcome::Completed,ended_at_unix_ms:200,assistant_text:"完整的历史答复".into(),truncated:false,telemetry_id:Some(tid.clone())};
        let record=TranscriptRecord{start,terminal:Some(terminal)};
        source.restore_archived_record(&p.id,&record,true)?;
        let mut foreign_record=record.clone();foreign_record.start.local_id=foreign.clone();foreign_record.start.session_epoch=uuid();
        foreign_record.start.scope.project_id=Some(other.id.clone());foreign_record.terminal=None;
        source.restore_archived_record(&other.id,&foreign_record,true)?;
        let path=package.path().join("history.sqlite3");
        export_from(&p,origin.path(),&path,&||true)?;
        validate_history(&p.id,&path)?;assert!(validate_history(&other.id,&path).is_err());
        let raw=fs::read(&path)?;
        assert!(!raw.windows(b"Other research secret".len()).any(|x|x==b"Other research secret"));
        assert!(!raw.windows(b"foreign attachment".len()).any(|x|x==b"foreign attachment"));
        assert!(!raw.windows(b"secret_profile_identity".len()).any(|x|x==b"secret_profile_identity"));
        let archived=load(&p.id,&path)?;
        assert_eq!(archived.turns[0].telemetry_source_sha256,Some(hash(&original)?));
        assert_ne!(archived.turns[0].telemetry_source_sha256,archived.turns[0].telemetry_safe_sha256);
        assert_eq!(history_telemetry(&archived.turns[0]).unwrap().reported_model.as_deref(),Some("test-model"));
        let mut dest=p.clone();dest.root=target.path().join("restored");dest.generation=4;
        restore_into(&dest,target.path(),&path,&||true)?;
        restore_into(&dest,target.path(),&path,&||true)?; // exact retry
        let restored=ChatCatalog::open(&target.path().join("research-chats.sqlite3"))?;
        let row=restored.get(&chat)?.unwrap();
        assert_eq!(row.body,b);assert!(row.readonly&&row.project==Some(dest.clone()));
        assert!(restored.get(&foreign)?.is_none());
        let turns=TurnTranscriptStore::open(target.path())?;
        assert_eq!(turns.export_project_exact(&p.id)?.len(),1);
        assert_eq!(turns.read(&epoch,1)?.terminal.unwrap().assistant_text,"完整的历史答复");
        assert!(turns.export_project_exact(&other.id)?.is_empty());
        let receipt=TurnTelemetryStore::open(target.path())?.read_exact(&tid,&epoch,1)?;
        assert_eq!(receipt.statistics,stats);assert_eq!(receipt.profile_id,"archived");
        assert_eq!(receipt.model_calls[0].model.as_deref(),Some("test-model"));
        let attachments=AttachmentStore::open(&target.path().join("prompt-attachments"))?;
        assert_eq!(attachments.read_verified(&chat,&item.id)?.bytes,payload);
        assert_eq!(attachments.list_history(&chat)?[0].message_index,Some(0));
        let mut conflict=dest;conflict.root=target.path().join("other");
        assert!(restore_into(&conflict,target.path(),&path,&||true).is_err());
        assert_ne!(restored.get(&chat)?.unwrap().project,Some(conflict));
        Ok(())
    }
}

/// Scheduler-derived original attempt timing and generation fence. A
/// portable source can have a verified partial transcript if interrupted;
/// never invent a terminal receipt to make it look complete.
pub(crate) struct ManualEpochFence{
    pub source:crate::agent_chat_catalog::ManualTaskSource,
    pub started_ms:u64,pub ended_ms:u64,pub role_generation:Option<u64>,
}
/// Validate every actual transcript row for a retained original epoch. No
/// inference from task UUID and no acceptance of a foreign epoch/attempt.
pub(crate) fn verify_manual_source_epochs(id:&str,path:&Path,fences:&[ManualEpochFence],guard:&dyn Fn()->bool)->Result<()>{
    let mut pending=std::collections::BTreeMap::<String,Vec<&ManualEpochFence>>::new();
    for fence in fences{
        let epoch=fence.source.source_epoch.as_ref().context("Original manual epoch missing")?;
        pending.entry(epoch.clone()).or_default().push(fence);
    }
    if pending.is_empty(){return Ok(())}
    size_guard(path)?;
    let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.pragma_update(None,"trusted_schema","OFF")?;
    ensure!(db.query_row("SELECT id FROM owner",[],|r|r.get::<_,String>(0))?==id,"Foreign physical history");
    let mut q=db.prepare("SELECT body FROM turn WHERE epoch=?1 ORDER BY number")?;
    for (epoch,rows) in pending{
        ensure!(guard(),"Manual source archive verification cancelled");
        let mut query=q.query([&epoch])?;
        let mut count=0usize;
        while let Some(row)=query.next()?{
            ensure!(guard(),"Manual source archive verification cancelled");
            let raw=row.get_ref(0)?.as_blob()?;
            ensure!(raw.len()<=16*1024*1024,"Source turn archive exceeds bound");
            let turn:Turn=serde_json::from_slice(raw)?;
            ensure!(rows.iter().all(|f|{let s=&f.source;
                turn.start.session_epoch==epoch&&Some(turn.start.local_id.as_str())==s.attempt_id.as_deref()
                &&turn.start.scope.project_id.as_deref()==Some(s.project_id.as_str())
                &&turn.start.scope.task_id.as_deref()==Some(s.task_id.as_str())
                &&turn.start.scope.task_attempt_id.as_deref()==s.attempt_id.as_deref()
                &&turn.start.scope.project_revision.is_some_and(|g|g<=s.project_generation&&f.role_generation.is_none_or(|expected|g==expected))
                &&turn.start.started_at_unix_ms>=f.started_ms&&turn.start.started_at_unix_ms<=f.ended_ms
                &&turn.terminal.as_ref().is_none_or(|t|t.ended_at_unix_ms<=f.ended_ms)
            }),"Original manual epoch has foreign or out-of-window transcript");
            count+=1;
        }
        ensure!(count>0,"Original manual source transcript epoch unavailable in archive");
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn portable_manual_source_epoch_rejects_wrong_attempt_and_keeps_partial()->Result<()>{
    use crate::{agent_chat_catalog::ManualTaskSource,study_scheduler::TaskStatus};
    use uuid::Uuid;use litshop_plugins::turn_transcript::TranscriptScope;
    let temp=tempfile::tempdir()?;let origin=temp.path().join("origin");fs::create_dir(&origin)?;
    let project=Uuid::new_v4().to_string();let task=Uuid::new_v4().to_string();
    let attempt=Uuid::new_v4().to_string();let epoch=Uuid::new_v4().to_string();
    let p=ChatProject{id:project.clone(),root:temp.path().join("source"),generation:4};
    let source=TurnTranscriptStore::open(&origin)?;
    let start=TranscriptStart{local_id:attempt.clone(),session_epoch:epoch.clone(),turn:1,
        scope:TranscriptScope{project_id:Some(project.clone()),project_revision:Some(2),task_id:Some(task.clone()),task_attempt_id:Some(attempt.clone())},
        started_at_unix_ms:120,user_text:"Partial original task".into()};
    source.restore_archived_record(&project,&TranscriptRecord{start,terminal:None},true)?;
    let path=temp.path().join("history.sqlite3");export_from(&p,&origin,&path,&||true)?;
    let mut fence=ManualEpochFence{source:ManualTaskSource{project_id:project.clone(),project_generation:3,task_id:task,
        task_revision:7,status:TaskStatus::Interrupted,attempt_id:Some(attempt),attempt_claim_revision:Some(3),source_epoch:Some(epoch)},
        started_ms:100,ended_ms:150,role_generation:Some(2)};
    verify_manual_source_epochs(&project,&path,std::slice::from_ref(&fence),&||true)?;
    fence.ended_ms=119;
    assert!(verify_manual_source_epochs(&project,&path,std::slice::from_ref(&fence),&||true).is_err());
    fence.ended_ms=150;fence.role_generation=Some(1);
    assert!(verify_manual_source_epochs(&project,&path,std::slice::from_ref(&fence),&||true).is_err());
    fence.role_generation=Some(2);fence.source.attempt_id=Some(Uuid::new_v4().to_string());
    assert!(verify_manual_source_epochs(&project,&path,&[fence],&||true).is_err());
    Ok(())
}
