//! Portable normalized manual session history, never the device sqlite DB.
//! No provider profile/revision, executable path/digest, native root, draft,
//! workspace grant, credentials or session authority are archived.
use super::*;
use crate::{archive_history::verify_manual_source_epochs,study_scheduler::StudyScheduleBinding,
    prompt_framework::portable_text_has_local_path};
use litshop_plugins::execution_result_guard::ResultGuard;
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};

const APP:i64=0x4c534d48; // LSMH
const TABLES:[(&str,&str);5]=[
    ("owner","CREATE TABLE owner(project_id TEXT PRIMARY KEY,generation INTEGER NOT NULL)"),
    ("source","CREATE TABLE source(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,project_generation INTEGER NOT NULL,task_id TEXT NOT NULL,task_revision INTEGER NOT NULL,status TEXT NOT NULL,attempt_id TEXT,claim_revision INTEGER,source_epoch TEXT,title TEXT NOT NULL,revision INTEGER NOT NULL,message_count INTEGER NOT NULL,UNIQUE(project_id,project_generation,task_id,task_revision))"),
    ("epoch","CREATE TABLE epoch(id TEXT NOT NULL,epoch TEXT NOT NULL,state TEXT NOT NULL,opened_ms INTEGER NOT NULL,ended_ms INTEGER,PRIMARY KEY(id,epoch))"),
    ("turn","CREATE TABLE turn(id TEXT NOT NULL,epoch TEXT NOT NULL,turn INTEGER NOT NULL,human_index INTEGER NOT NULL,assistant_index INTEGER,outcome TEXT NOT NULL,PRIMARY KEY(id,epoch,turn),UNIQUE(id,human_index),UNIQUE(id,assistant_index))"),
    ("message","CREATE TABLE message(id TEXT NOT NULL,seq INTEGER NOT NULL,human INTEGER NOT NULL,text TEXT NOT NULL,sha256 TEXT NOT NULL,PRIMARY KEY(id,seq))"),
];
const MAX_SESSIONS:usize=4096;
const MAX_EPOCHS:usize=8192;
pub(crate) const MAX_PORTABLE_MANUAL_BYTES:u64=512*1024*1024;
pub(crate) struct ManualArchiveLease{project:String,root:PathBuf,_file:fs::File}
impl ManualArchiveLease{
    pub(crate) fn take(project:&StudyProject,snapshot:&StudySnapshot)->Result<Self>{
        ensure!(project.try_snapshot()?==*snapshot,"Manual archive project changed");
        let file=activity_file(project,true)?;
        Ok(Self{project:snapshot.id.clone(),root:project.root().to_owned(),_file:file})
    }
    fn current(&self,project:&StudyProject,snapshot:&StudySnapshot)->bool{
        self.project==snapshot.id&&self.root==project.root()&&project.manual_activity_current(&self._file)
    }
}
struct Record{
    id:String,source:ManualTaskSource,title:String,revision:u64,count:usize,
    messages:Vec<(bool,String)>,epochs:Vec<ManualEpochReceipt>,turns:Vec<ManualTurnReceipt>,
}
fn text_safe(text:&str,result_guard:&ResultGuard)->Result<()>{
    result_guard.check_bytes(text.as_bytes())?;
    ensure!(!portable_text_has_local_path(text),"Manual history contains a recognized local absolute path; portable export refused");
    Ok(())
}
fn message_hash(id:&str,index:usize,human:bool,text:&str)->String{
    let mut h=Sha256::new();h.update(b"litshop-portable-manual-message-v1\0");h.update(id.as_bytes());
    h.update((index as u64).to_le_bytes());h.update([u8::from(human)]);h.update((text.len() as u64).to_le_bytes());h.update(text.as_bytes());
    format!("{:x}",h.finalize())
}
fn validate_record(r:&Record,project_id:&str,generation:u64,result_guard:&ResultGuard)->Result<()>{
    uuid(&r.id)?;r.source.valid()?;
    ensure!(r.source.project_id==project_id&&r.source.project_generation<=generation
        &&r.source.attempt_claim_revision.is_none_or(|v|v>0&&v<=r.source.task_revision)
        &&r.title.len()<=MAX_CHAT_TITLE_BYTES&&r.count==r.messages.len()&&r.count<=MAX_CHAT_RECORD_MESSAGES
        &&r.revision==1u64+r.count as u64&&r.epochs.len()<=MAX_EPOCHS&&r.turns.len()<=MAX_CHAT_RECORD_MESSAGES,
        "Invalid portable manual source or record budget");
    text_safe(&r.title,result_guard)?;
    let mut bytes=r.title.len();
    for (_,text) in &r.messages{
        bytes=bytes.checked_add(text.len()).context("Portable message byte overflow")?;
        ensure!(!text.is_empty()&&text.len()<=MAX_CHAT_MESSAGE_BYTES&&bytes<=MAX_CHAT_RECORD_BYTES,"Portable manual message exceeds bound");
        text_safe(text,result_guard)?;
    }
    let mut epochs=BTreeMap::new();
    for e in &r.epochs{
        uuid(&e.epoch)?;
        ensure!(Some(e.epoch.as_str())!=r.source.attempt_id.as_deref()&&Some(e.epoch.as_str())!=r.source.source_epoch.as_deref()
            &&e.opened_ms>0&&e.ended_ms.is_none_or(|end|end>=e.opened_ms)&&matches!(e.state.as_str(),"open"|"closed"|"interrupted"|"failed")
            &&(e.state!="open"||e.ended_ms.is_none())&&(!matches!(e.state.as_str(),"closed"|"failed")||e.ended_ms.is_some())
            &&epochs.insert(e.epoch.as_str(),e).is_none(),"Invalid portable manual epoch");
    }
    ensure!(r.epochs.iter().filter(|e|e.state=="open").count()<=1,"Multiple open historical manual epochs");
    let mut indices=BTreeSet::new();let mut turns=BTreeSet::new();
    for t in &r.turns{
        let epoch=epochs.get(t.epoch.as_str()).context("Portable manual turn has no epoch")?;
        ensure!(t.turn>0&&turns.insert((t.epoch.as_str(),t.turn))&&t.human_index<r.messages.len()
            &&r.messages[t.human_index].0&&indices.insert(t.human_index)
            &&matches!(t.outcome.as_str(),"admitted"|"completed"|"cancelled"|"cancelled_before_dispatch"|"failed"|"interrupted")
            &&(t.outcome!="admitted"||epoch.state=="open"&&t.assistant_index.is_none()),"Invalid portable manual turn");
        if let Some(index)=t.assistant_index{
            ensure!(index==t.human_index+1&&index<r.messages.len()&&!r.messages[index].0&&indices.insert(index),"Invalid manual assistant message binding");
        }
    }
    ensure!(indices.len()==r.messages.len(),"Portable manual messages must have exact admitted-turn receipts");
    Ok(())
}
fn verify_sources(project:&StudyProject,snapshot:&StudySnapshot,history:&Path,sources:&[ManualTaskSource],guard:&dyn Fn()->bool)->Result<()>{
    if !sources.is_empty(){
        let binding=StudyScheduleBinding::open(&project.root().join("schedule"))?;
        let fences=binding.verify_manual_sources(&snapshot.id,snapshot.generation,sources)?;
        verify_manual_source_epochs(&snapshot.id,history,&fences,guard)?;
    }
    Ok(())
}
fn open_read(path:&Path)->Result<Connection>{
    regular(path)?;
    ensure!(fs::metadata(path)?.len()<=MAX_PORTABLE_MANUAL_BYTES,"Portable manual history exceeds size cap");
    for suffix in ["-wal","-shm","-journal"]{
        let mut side=path.as_os_str().to_os_string();side.push(suffix);
        ensure!(matches!(fs::symlink_metadata(Path::new(&side)),Err(e) if e.kind()==std::io::ErrorKind::NotFound),"Unexpected portable manual SQLite sidecar");
    }
    let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.pragma_update(None,"trusted_schema","OFF")?;
    ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==APP
        &&db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1,"Unknown portable manual schema");
    let objects=db.prepare("SELECT type,name,sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' AND length(name)<=32 AND length(sql)<=4096 ORDER BY name")?
        .query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut expected=TABLES.map(|(n,sql)|("table".to_owned(),n.to_owned(),sql.to_owned()));expected.sort_by(|a,b|a.1.cmp(&b.1));
    ensure!(objects==expected&&db.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get::<_,usize>(0))?==TABLES.len(),"Unexpected portable manual schema objects");
    ensure!(db.query_row("PRAGMA quick_check(1)",[],|r|r.get::<_,String>(0))?=="ok","Portable manual integrity check failed");
    Ok(db)
}
/// Stream one bounded logical chat at a time. Whole archive never loads
/// all message bodies; hash and exact turn binding validation before callback.
fn visit_portable(project_id:&str,generation:u64,path:&Path,result_guard:&ResultGuard,guard:&dyn Fn()->bool,
    visitor:&mut dyn FnMut(Record)->Result<()>)->Result<Vec<ManualTaskSource>>{
    let mut db=open_read(path)?;
    let tx=db.transaction_with_behavior(TransactionBehavior::Deferred)?;
    // Bound all metadata columns before copying strings from an untrusted
    // SQLite member. Large crafted locators/digests cannot force unbounded
    // allocations; the actual message column is separately borrowed/bounded.
    ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM owner WHERE length(CAST(project_id AS BLOB))!=36)
        OR EXISTS(SELECT 1 FROM source WHERE length(CAST(id AS BLOB))!=36 OR length(CAST(project_id AS BLOB))!=36 OR length(CAST(task_id AS BLOB))!=36 OR length(CAST(status AS BLOB))>32 OR length(CAST(attempt_id AS BLOB))!=36 OR length(CAST(source_epoch AS BLOB))!=36)
        OR EXISTS(SELECT 1 FROM epoch WHERE length(CAST(id AS BLOB))!=36 OR length(CAST(epoch AS BLOB))!=36 OR length(CAST(state AS BLOB))>16)
        OR EXISTS(SELECT 1 FROM turn WHERE length(CAST(id AS BLOB))!=36 OR length(CAST(epoch AS BLOB))!=36 OR length(CAST(outcome AS BLOB))>32)
        OR EXISTS(SELECT 1 FROM message WHERE length(CAST(id AS BLOB))!=36 OR length(CAST(sha256 AS BLOB))!=64)",
        [],|r|r.get::<_,bool>(0))?,"Invalid portable manual metadata bounds");
    ensure!(tx.query_row("SELECT count(*) FROM owner",[],|r|r.get::<_,u64>(0))?==1
        &&tx.query_row("SELECT project_id,generation FROM owner",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?)))?==(project_id.into(),generation),
        "Foreign portable manual project");
    let count:usize=tx.query_row("SELECT count(*) FROM source",[],|r|r.get(0))?;
    ensure!((1..=MAX_SESSIONS).contains(&count),"Invalid manual source count");
    let rows=tx.prepare("SELECT id FROM source ORDER BY id")?.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut sources=vec![];let mut message_total=0usize;let mut epoch_total=0usize;let mut turn_total=0usize;
    for id in rows{
        ensure!(guard(),"Portable manual history cancelled");uuid(&id)?;
        let source=tx.query_row("SELECT project_id,project_generation,task_id,task_revision,status,attempt_id,claim_revision,source_epoch FROM source WHERE id=?1",[&id],source_row)?;
        let (title,revision,count):(String,u64,usize)=tx.query_row("SELECT title,revision,message_count FROM source WHERE id=?1 AND length(CAST(title AS BLOB))<=?2",params![&id,MAX_CHAT_TITLE_BYTES],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        ensure!(count<=MAX_CHAT_RECORD_MESSAGES,"Portable manual message count exceeds bound");
        let mut q=tx.prepare("SELECT seq,human,text,sha256 FROM message WHERE id=?1 ORDER BY seq LIMIT ?2")?;
        let mut iter=q.query(params![&id,count+1])?;
        let mut messages=Vec::with_capacity(count);let mut bytes=title.len();
        while let Some(row)=iter.next()?{
            ensure!(guard(),"Portable manual history cancelled");
            let seq:usize=row.get(0)?;let human:i64=row.get(1)?;
            let text=row.get_ref(2)?.as_str()?;
            ensure!(seq==messages.len()&&seq<count&&matches!(human,0|1)&&text.len()<=MAX_CHAT_MESSAGE_BYTES
                &&bytes.checked_add(text.len()).is_some_and(|n|n<=MAX_CHAT_RECORD_BYTES),"Invalid portable message order or budget");
            let digest:String=row.get(3)?;
            ensure!(digest==message_hash(&id,seq,human==1,text),"Portable manual message checksum differs");
            bytes+=text.len();messages.push((human==1,text.to_owned()));
        }
        ensure!(messages.len()==count,"Missing portable manual message");
        let mut q=tx.prepare("SELECT epoch,state,opened_ms,ended_ms FROM epoch WHERE id=?1 ORDER BY opened_ms,epoch LIMIT ?2")?;
        let epochs=q.query_map(params![&id,MAX_EPOCHS+1],|r|Ok(ManualEpochReceipt{epoch:r.get(0)?,state:r.get(1)?,opened_ms:r.get(2)?,ended_ms:r.get(3)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut q=tx.prepare("SELECT epoch,turn,human_index,assistant_index,outcome FROM turn WHERE id=?1 ORDER BY human_index LIMIT ?2")?;
        let turns=q.query_map(params![&id,MAX_CHAT_RECORD_MESSAGES+1],|r|Ok(ManualTurnReceipt{epoch:r.get(0)?,turn:r.get(1)?,human_index:r.get(2)?,assistant_index:r.get(3)?,outcome:r.get(4)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let record=Record{id,source:source.clone(),title,revision,count,messages,epochs,turns};
        validate_record(&record,project_id,generation,result_guard)?;
        message_total+=record.messages.len();epoch_total+=record.epochs.len();turn_total+=record.turns.len();
        sources.push(source);visitor(record)?;
    }
    ensure!(message_total==tx.query_row("SELECT count(*) FROM message",[],|r|r.get::<_,usize>(0))?
        &&epoch_total==tx.query_row("SELECT count(*) FROM epoch",[],|r|r.get::<_,usize>(0))?
        &&turn_total==tx.query_row("SELECT count(*) FROM turn",[],|r|r.get::<_,usize>(0))?,"Foreign manual archive rows");
    ensure!(guard(),"Portable manual history cancelled");tx.commit()?;Ok(sources)
}
fn insert_portable(db:&Connection,r:&Record)->Result<()>{
    let s=&r.source;
    db.execute("INSERT INTO source VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![&r.id,&s.project_id,s.project_generation,&s.task_id,s.task_revision,s.status_name(),&s.attempt_id,s.attempt_claim_revision,&s.source_epoch,&r.title,r.revision,r.count])?;
    for e in &r.epochs{db.execute("INSERT INTO epoch VALUES(?1,?2,?3,?4,?5)",params![&r.id,&e.epoch,&e.state,e.opened_ms,e.ended_ms])?;}
    for t in &r.turns{db.execute("INSERT INTO turn VALUES(?1,?2,?3,?4,?5,?6)",params![&r.id,&t.epoch,t.turn,t.human_index,t.assistant_index,&t.outcome])?;}
    for (i,(human,text)) in r.messages.iter().enumerate(){
        db.execute("INSERT INTO message VALUES(?1,?2,?3,?4,?5)",params![&r.id,i,i64::from(*human),text,message_hash(&r.id,i,*human,text)])?;
    }
    Ok(())
}
pub(crate) fn export_manual_history(project:&StudyProject,snapshot:&StudySnapshot,destination:&Path,history:&Path,
    lease:&ManualArchiveLease,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<bool>{
    ensure!(lease.current(project,snapshot)&&guard()&&!destination.try_exists()?,"Manual archive scope changed");
    let Some(db)=ManualCatalog::open_existing(project,snapshot)? else{return Ok(false)};
    let ids=db.inner.db.prepare("SELECT id FROM manual_source ORDER BY id LIMIT ?1")?
        .query_map([MAX_SESSIONS+1],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(ids.len()<=MAX_SESSIONS,"Manual archive session count exceeds bound");
    if ids.is_empty(){return Ok(false)}
    // Also honor per-chat writer presence of older application versions.
    let presences=ids.iter().map(|id|db.inner.hold_presence_file(id)).collect::<Result<Vec<_>>>()?;
    let headers=ids.iter().map(|id|db.get(id)).collect::<Result<Vec<_>>>()?;
    let sources=headers.iter().map(|h|h.source.clone()).collect::<Vec<_>>();
    verify_sources(project,snapshot,history,&sources,guard)?;
    let tmp=tempfile::NamedTempFile::new_in(destination.parent().context("Missing manual archive directory")?)?;
    let mut out=Connection::open(tmp.path())?;
    out.execute_batch("PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE; PRAGMA trusted_schema=OFF; PRAGMA user_version=1;
        ")?;
    for (_,sql) in TABLES{out.execute_batch(sql)?;}

    out.pragma_update(None,"application_id",APP)?;
    let tx=out.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO owner VALUES(?1,?2)",params![&snapshot.id,snapshot.generation])?;
    let mut used=0u64;
    for h in &headers{
        ensure!(guard()&&lease.current(project,snapshot),"Manual archive cancelled");
        let mut messages=Vec::with_capacity(h.chat.message_count);
        let checked=db.inner.visit_messages(&h.chat.id,h.chat.revision,guard,&mut |index,human,text|{
            ensure!(index==messages.len(),"Manual history sequence differs");
            text_safe(text,result_guard)?;used=used.checked_add(text.len() as u64+256).context("Manual archive budget overflow")?;
            ensure!(used<=MAX_PORTABLE_MANUAL_BYTES,"Manual archive exceeds bound");messages.push((human,text.into()));Ok(())
        })?;
        ensure!(checked.as_ref()==Some(&h.chat),"Manual record revision changed");
        let mut q=db.inner.db.prepare("SELECT epoch,state,opened_ms,ended_ms FROM manual_epoch WHERE id=?1 ORDER BY opened_ms,epoch LIMIT ?2")?;
        let epochs=q.query_map(params![&h.chat.id,MAX_EPOCHS+1],|r|Ok(ManualEpochReceipt{epoch:r.get(0)?,state:r.get(1)?,opened_ms:r.get(2)?,ended_ms:r.get(3)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut q=db.inner.db.prepare("SELECT epoch,turn,human_index,assistant_index,outcome FROM manual_turn WHERE id=?1 ORDER BY human_index LIMIT ?2")?;
        let turns=q.query_map(params![&h.chat.id,MAX_CHAT_RECORD_MESSAGES+1],|r|Ok(ManualTurnReceipt{epoch:r.get(0)?,turn:r.get(1)?,human_index:r.get(2)?,assistant_index:r.get(3)?,outcome:r.get(4)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
        used=used.checked_add((epochs.len() as u64+turns.len() as u64)*512+4096+h.chat.title.len() as u64).context("Manual archive budget overflow")?;
        ensure!(used<=MAX_PORTABLE_MANUAL_BYTES,"Manual archive exceeds bound");
        let r=Record{id:h.chat.id.clone(),source:h.source.clone(),title:h.chat.title.clone(),revision:h.chat.revision,count:h.chat.message_count,messages,epochs,turns};
        validate_record(&r,&snapshot.id,snapshot.generation,result_guard)?;insert_portable(&tx,&r)?;
    }
    ensure!(guard()&&lease.current(project,snapshot),"Manual archive publication revoked");
    tx.commit()?;drop(out);tmp.as_file().sync_all()?;
    let verified=visit_portable(&snapshot.id,snapshot.generation,tmp.path(),result_guard,guard,&mut |_|Ok(()))?;
    ensure!(verified==sources&&lease.current(project,snapshot)&&guard(),"Manual archive source changed");
    tmp.persist_noclobber(destination).map_err(|_|anyhow::anyhow!("Manual archive destination changed"))?.sync_all()?;
    drop(presences);
    Ok(true)
}
pub(crate) fn restore_manual_history(project:&StudyProject,snapshot:&StudySnapshot,final_root:&Path,portable:&Path,
    history:&Path,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<()>{
    ensure!(guard()&&final_root.is_absolute()&&final_root.file_name().and_then(|v|v.to_str())==Some(snapshot.id.as_str())
        &&ManualCatalog::open_existing(project,snapshot)?.is_none(),"Manual archive restore requires a fresh staged project");
    let sources=visit_portable(&snapshot.id,snapshot.generation,portable,result_guard,guard,&mut |_|Ok(()))?;
    verify_sources(project,snapshot,history,&sources,guard)?;
    let mut db=ManualCatalog::open_write(project,snapshot,true)?;
    let tx=db.inner.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let decoded=visit_portable(&snapshot.id,snapshot.generation,portable,result_guard,guard,&mut |r|{
        let row=ChatRecord{id:r.id.clone(),revision:r.revision,project:Some(ChatProject{id:r.source.project_id.clone(),root:final_root.into(),generation:r.source.project_generation}),
            readonly:false,body:ChatBody{title:r.title,draft:String::new(),messages:r.messages,workspace_policy:None}};
        message_storage::insert(&tx,&row)?;
        message_storage::association(&tx,None,&row)?;
        let s=r.source;
        tx.execute("INSERT INTO manual_source VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![&r.id,&s.project_id,s.project_generation,&s.task_id,s.task_revision,s.status_name(),&s.attempt_id,s.attempt_claim_revision,&s.source_epoch])?;
        for e in r.epochs{
            // A portable recorded-open epoch cannot have an actual local
            // worker. Retain its real opening time, no invented end time.
            let state=if e.state=="open"{"interrupted"}else{e.state.as_str()};
            tx.execute("INSERT INTO manual_epoch VALUES(?1,?2,?3,?4,?5,NULL,NULL,NULL)",params![&r.id,e.epoch,state,e.opened_ms,e.ended_ms])?;
        }
        for t in r.turns{
            let outcome=if t.outcome=="admitted"{"interrupted"}else{t.outcome.as_str()};
            tx.execute("INSERT INTO manual_turn VALUES(?1,?2,?3,?4,?5,?6)",params![&r.id,t.epoch,t.turn,t.human_index,t.assistant_index,outcome])?;
        }
        Ok(())
    })?;
    ensure!(decoded==sources&&guard(),"Portable manual restore cancelled or source changed");
    tx.commit()?;project.revalidate()?;
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn portable_manual_schema_receipts_and_text_fail_closed()->Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().join("manual.sqlite3");
        let project=Uuid::new_v4().to_string();let id=Uuid::new_v4().to_string();
        let mut row=Record{
            id:id.clone(),source:ManualTaskSource{project_id:project.clone(),project_generation:1,
                task_id:Uuid::new_v4().to_string(),task_revision:7,status:TaskStatus::Cancelled,
                attempt_id:None,attempt_claim_revision:None,source_epoch:None},
            title:"Synthetic archived task".into(),revision:3,count:2,
            messages:vec![(true,"Review src/evidence.csv and x / y".into()),(false,r"`\frac{1}{2}` </p>".into())],
            epochs:vec![ManualEpochReceipt{epoch:Uuid::new_v4().to_string(),state:"closed".into(),opened_ms:10,ended_ms:Some(20)}],
            turns:vec![],
        };
        row.turns.push(ManualTurnReceipt{epoch:row.epochs[0].epoch.clone(),turn:1,human_index:0,assistant_index:Some(1),outcome:"completed".into()});
        let db=Connection::open(&path)?;
        db.pragma_update(None,"application_id",APP)?;db.pragma_update(None,"user_version",1)?;
        for (_,sql) in TABLES{db.execute_batch(sql)?;}
        db.execute("INSERT INTO owner VALUES(?1,1)",[&project])?;
        insert_portable(&db,&row)?;drop(db);
        let g=ResultGuard::default();
        let mut seen=0;
        assert_eq!(visit_portable(&project,1,&path,&g,&||true,&mut |v|{assert_eq!(v.messages,row.messages);assert_eq!(v.epochs,row.epochs);assert_eq!(v.turns,row.turns);seen+=1;Ok(())})?,vec![row.source.clone()]);
        assert_eq!(seen,1);
        assert!(visit_portable(&Uuid::new_v4().to_string(),1,&path,&g,&||true,&mut |_|Ok(())).is_err());
        assert!(visit_portable(&project,1,&path,&g,&||false,&mut |_|Ok(())).is_err());
        let db=Connection::open(&path)?;
        db.execute("UPDATE message SET text='tampered' WHERE id=?1 AND seq=1",[&id])?;
        assert!(visit_portable(&project,1,&path,&g,&||true,&mut |_|panic!("tampered content accepted")).is_err());
        for invalid in ["Read /home/private/evidence", "Read C:\\Users\\owner\\evidence"]{
            db.execute("UPDATE message SET text=?2,sha256=?3 WHERE id=?1 AND seq=1",params![&id,invalid,message_hash(&id,1,false,invalid)])?;
            assert!(visit_portable(&project,1,&path,&g,&||true,&mut |_|panic!("private path accepted")).is_err());
        }
        let safe=&row.messages[1].1;
        db.execute("UPDATE message SET text=?2,sha256=?3 WHERE id=?1 AND seq=1",params![&id,safe,message_hash(&id,1,false,safe)])?;
        db.execute("UPDATE turn SET assistant_index=0 WHERE id=?1",[&id])?;
        assert!(visit_portable(&project,1,&path,&g,&||true,&mut |_|panic!("false turn accepted")).is_err());
        db.execute("UPDATE turn SET assistant_index=1 WHERE id=?1",[&id])?;
        db.execute("CREATE TABLE unexpected(device_path TEXT)",[])?;
        assert!(visit_portable(&project,1,&path,&g,&||true,&mut |_|panic!("foreign schema accepted")).is_err());
        Ok(())
    }
}
