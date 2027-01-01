//! Project-private normalized extension of the existing chat ledger.
//! Never listed by the ordinary device catalog. No scheduler writes.
use super::*;
use rusqlite::OptionalExtension;
use crate::{study_project::{StudyProject,StudySnapshot},study_scheduler::TaskStatus};

const MANUAL_DB:&str="task-manual-chats.sqlite3";
#[path="manual_history_portable.rs"] mod portable;
pub(crate) use portable::{export_manual_history,restore_manual_history,ManualArchiveLease,MAX_PORTABLE_MANUAL_BYTES};

/// Actual live manual worker retains a shared project-private lease. A
/// portable export takes the exclusive lease even when no catalog exists,
/// so new manual actors cannot enter while the research is frozen.
pub(crate) struct ManualActivityLease{_file:fs::File}
fn activity_file(project:&StudyProject,exclusive:bool)->Result<fs::File>{
    project.lock_manual_activity(exclusive)
}
pub(crate) fn hold_manual_activity(project:&StudyProject)->Result<ManualActivityLease>{
    Ok(ManualActivityLease{_file:activity_file(project,false)?})
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ManualTaskSource {
    pub project_id:String,
    pub project_generation:u64,
    pub task_id:String,
    pub task_revision:u64,
    pub status:TaskStatus,
    /// May be absent for e.g. a never-started cancelled/invalidated task.
    pub attempt_id:Option<String>,
    pub attempt_claim_revision:Option<u64>,
    /// Only a verified historical transcript epoch, never a guessed ID.
    pub source_epoch:Option<String>,
}
impl ManualTaskSource {
    fn status_name(&self)->&'static str {match self.status {
        TaskStatus::Succeeded=>"succeeded",TaskStatus::Failed=>"failed",TaskStatus::Cancelled=>"cancelled",
        TaskStatus::Interrupted=>"interrupted",TaskStatus::Invalidated=>"invalidated",_=>"nonterminal",
    }}
    fn valid(&self)->Result<()>{
        uuid(&self.project_id)?;uuid(&self.task_id)?;
        ensure!(self.project_generation>0&&self.task_revision>0&&self.status_name()!="nonterminal"
            &&self.attempt_id.is_some()==self.attempt_claim_revision.is_some()
            &&(self.source_epoch.is_none()||self.attempt_id.is_some()),"Invalid manual task source");
        if let Some(a)=&self.attempt_id{uuid(a)?;}
        if let Some(e)=&self.source_epoch{uuid(e)?;}
        Ok(())
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ManualChatHeader { pub source:ManualTaskSource,pub chat:ChatHeader }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ManualEpochReceipt {
    pub epoch:String,pub state:String,pub opened_ms:u64,pub ended_ms:Option<u64>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ManualTurnReceipt {
    pub epoch:String,pub turn:u64,pub human_index:usize,
    pub assistant_index:Option<usize>,pub outcome:String,
}
fn now()->Result<u64>{
    Ok(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis().try_into()?)
}
fn parse_status(status:String)->rusqlite::Result<TaskStatus>{
    let s=match status.as_str(){"succeeded"=>TaskStatus::Succeeded,"failed"=>TaskStatus::Failed,
        "cancelled"=>TaskStatus::Cancelled,"interrupted"=>TaskStatus::Interrupted,
        "invalidated"=>TaskStatus::Invalidated,_=>return Err(rusqlite::Error::InvalidQuery)};
    Ok(s)
}
fn source_row(row:&rusqlite::Row<'_>)->rusqlite::Result<ManualTaskSource>{
    Ok(ManualTaskSource{project_id:row.get(0)?,project_generation:row.get(1)?,task_id:row.get(2)?,
        task_revision:row.get(3)?,status:parse_status(row.get(4)?)?,attempt_id:row.get(5)?,
        attempt_claim_revision:row.get(6)?,source_epoch:row.get(7)?})
}
pub(crate) struct ManualCatalog { inner:ChatCatalog,project_id:String }
impl ManualCatalog {
    fn check_marker(inner:&ChatCatalog,project_id:&str)->Result<()> {
        ensure!(inner.db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==3,
            "Invalid manual chat schema");
        let (project,version):(String,u32)=inner.db.query_row("SELECT project_id,version FROM manual_catalog WHERE singleton=1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(project==project_id&&matches!(version,1|2),"Manual chat catalog scope changed");
        let invalid:bool=inner.db.query_row("SELECT EXISTS(SELECT 1 FROM chat c LEFT JOIN manual_source s ON s.id=c.id WHERE s.id IS NULL OR c.owner IS NULL OR c.owner!=s.project_id OR s.project_id!=?1) OR EXISTS(SELECT 1 FROM manual_source s LEFT JOIN chat c ON c.id=s.id WHERE c.id IS NULL) OR EXISTS(SELECT 1 FROM independent_workspace)",[project_id],|r|r.get(0))?;
        ensure!(!invalid,"Manual chat catalog contains unbound records");
        Ok(())
    }
    pub(crate) fn open_existing(project:&StudyProject,expected:&StudySnapshot)->Result<Option<Self>>{
        project.revalidate()?;
        let path=project.root().join(MANUAL_DB);
        match fs::symlink_metadata(&path){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
            Err(e)=>return Err(e.into()),_=>{}
        }
        let inner=ChatCatalog::open_readonly(&path)?;
        Self::check_marker(&inner,&expected.id)?;
        project.revalidate()?;
        Ok(Some(Self{inner,project_id:expected.id.clone()}))
    }
    /// The caller owns an explicit active native launch or an existing writer
    /// presence. Only create after permission; a foreign/unmarked file fails.
    pub(crate) fn open_write(project:&StudyProject,expected:&StudySnapshot,create:bool)->Result<Self>{
        project.revalidate()?;
        let path=project.root().join(MANUAL_DB);
        let mut fresh=false;
        let init_path=project.root().join("task-manual-chats.init.lock");
        regular(&init_path)?;
        let mut options=fs::OpenOptions::new();options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        let init=options.open(&init_path)?;init.try_lock()?;
        regular(&init_path)?;
        if Self::open_existing(project,expected)?.is_none(){
            ensure!(create,"Manual chat catalog missing");
            let mut options=fs::OpenOptions::new();options.create_new(true).write(true);
            #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
            options.open(&path)?.sync_all()?;fresh=true;
        }
        let mut inner=ChatCatalog::open(&path)?;
        inner.db.pragma_update(None,"trusted_schema","OFF")?;
        if fresh {
            let tx=inner.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch("
              CREATE TABLE manual_catalog(singleton INTEGER PRIMARY KEY CHECK(singleton=1),project_id TEXT NOT NULL,version INTEGER NOT NULL);
              CREATE TABLE manual_source(id TEXT PRIMARY KEY REFERENCES chat(id),project_id TEXT NOT NULL,project_generation INTEGER NOT NULL,task_id TEXT NOT NULL,task_revision INTEGER NOT NULL,status TEXT NOT NULL,attempt_id TEXT,claim_revision INTEGER,source_epoch TEXT,UNIQUE(project_id,project_generation,task_id,task_revision));
              CREATE TABLE manual_epoch(id TEXT NOT NULL REFERENCES manual_source(id),epoch TEXT NOT NULL,state TEXT NOT NULL,opened_ms INTEGER NOT NULL,ended_ms INTEGER,profile_id TEXT,profile_revision INTEGER,executable_digest TEXT,PRIMARY KEY(id,epoch),CHECK((profile_id IS NULL AND profile_revision IS NULL AND executable_digest IS NULL) OR (profile_id IS NOT NULL AND profile_revision IS NOT NULL AND executable_digest IS NOT NULL)));
              CREATE UNIQUE INDEX one_manual_active_epoch ON manual_epoch(id) WHERE state='open';
              CREATE TABLE manual_turn(id TEXT NOT NULL,epoch TEXT NOT NULL,turn INTEGER NOT NULL,human_index INTEGER NOT NULL,assistant_index INTEGER,outcome TEXT NOT NULL,PRIMARY KEY(id,epoch,turn),UNIQUE(id,human_index),UNIQUE(id,assistant_index),FOREIGN KEY(id,epoch) REFERENCES manual_epoch(id,epoch));
              CREATE INDEX manual_by_task ON manual_source(task_id,task_revision,project_generation);
            ")?;
            tx.execute("INSERT INTO manual_catalog VALUES(1,?1,2)",[&expected.id])?;
            tx.commit()?;
        }
        Self::check_marker(&inner,&expected.id)?;
        project.revalidate()?;
        Ok(Self{inner,project_id:expected.id.clone()})
    }
    pub(crate) fn get(&self,id:&str)->Result<ManualChatHeader>{
        uuid(id)?;
        let source=self.inner.db.query_row("SELECT project_id,project_generation,task_id,task_revision,status,attempt_id,claim_revision,source_epoch FROM manual_source WHERE id=?1",[id],source_row)?;
        source.valid()?;ensure!(source.project_id==self.project_id,"Manual source project changed");
        let chat=self.inner.get_header(id)?.context("Manual history missing")?;
        ensure!(!chat.readonly&&chat.project.as_ref().is_some_and(|p|p.id==source.project_id&&p.generation==source.project_generation),"Manual history association changed");
        Ok(ManualChatHeader{source,chat})
    }
    pub(crate) fn find(&self,source:&ManualTaskSource)->Result<Option<ManualChatHeader>>{
        let id:Option<String>=self.inner.db.query_row("SELECT id FROM manual_source WHERE project_id=?1 AND project_generation=?2 AND task_id=?3 AND task_revision=?4",
            params![&source.project_id,source.project_generation,&source.task_id,source.task_revision],|r|r.get(0)).optional()?;
        id.map(|id|self.get(&id)).transpose()
    }
    /// Indexed, generation-bound lookup; never search only one page of older
    /// incarnations or select another generation's similarly numbered task.
    pub(crate) fn current(&self,generation:u64,task:&str,revision:u64)->Result<Option<ManualChatHeader>>{
        uuid(task)?;ensure!(generation>0&&revision>0,"Invalid manual source revision");
        let id:Option<String>=self.inner.db.query_row(
            "SELECT id FROM manual_source WHERE project_id=?1 AND project_generation=?2 AND task_id=?3 AND task_revision=?4",
            params![&self.project_id,generation,task,revision],|r|r.get(0)).optional()?;
        id.map(|id|self.get(&id)).transpose()
    }
    pub(crate) fn list(&self,task:&str,after:u64,limit:usize)->Result<Vec<ManualChatHeader>>{
        uuid(task)?;ensure!((1..=128).contains(&limit),"Invalid manual history page");
        let mut statement=self.inner.db.prepare("SELECT id FROM manual_source WHERE task_id=?1 ORDER BY task_revision,project_generation,id LIMIT ?2 OFFSET ?3")?;
        let ids=statement.query_map(params![task,limit,after],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id|self.get(id)).collect()
    }
    pub(crate) fn create(&mut self,source:&ManualTaskSource,id:&str,project:&StudyProject,title:&str)->Result<ManualChatHeader>{
        source.valid()?;ensure!(source.project_id==self.project_id&&self.find(source)?.is_none(),"Manual session already exists");
        let row=ChatRecord{id:id.into(),revision:1,project:Some(ChatProject{id:source.project_id.clone(),generation:source.project_generation,root:project.root().into()}),
            readonly:false,body:ChatBody{title:title.into(),..Default::default()}};
        let tx=self.inner.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        message_storage::insert(&tx,&row)?;message_storage::association(&tx,None,&row)?;
        tx.execute("INSERT INTO manual_source VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![id,&source.project_id,source.project_generation,&source.task_id,source.task_revision,source.status_name(),&source.attempt_id,source.attempt_claim_revision,&source.source_epoch])?;
        tx.commit()?;self.get(id)
    }
    pub(crate) fn hold(&self,id:&str)->Result<ChatPresence>{self.inner.hold(id)}
    pub(crate) fn page(&self,id:&str,revision:u64,cursor:ChatMessageCursor,limit:usize)->Result<Option<ChatMessagePage>>{
        self.get(id)?;self.inner.read_message_page(id,revision,cursor,limit)
    }
    pub(crate) fn is_open_epoch(&self,id:&str,epoch:&str)->Result<bool>{
        self.get(id)?;
        Ok(self.inner.db.query_row("SELECT EXISTS(SELECT 1 FROM manual_epoch WHERE id=?1 AND epoch=?2 AND state='open')",params![id,epoch],|r|r.get(0))?)
    }
    pub(crate) fn message_bytes(&self,header:&ManualChatHeader)->Result<usize>{
        let mut bytes=0usize;
        let found=self.inner.visit_messages(&header.chat.id,header.chat.revision,&||true,&mut |_,_,text|{
            bytes=bytes.checked_add(text.len()).context("Manual history bytes overflow")?;Ok(())
        })?;
        ensure!(found.as_ref()==Some(&header.chat),"Manual message prefix changed");
        Ok(bytes)
    }
    pub(crate) fn epochs(&self,id:&str,limit:usize)->Result<Vec<ManualEpochReceipt>>{
        self.get(id)?;ensure!((1..=128).contains(&limit),"Invalid epoch page");
        let mut q=self.inner.db.prepare("SELECT epoch,state,opened_ms,ended_ms FROM manual_epoch WHERE id=?1 ORDER BY opened_ms DESC,epoch LIMIT ?2")?;
        let rows=q.query_map(params![id,limit],|r|Ok(ManualEpochReceipt{epoch:r.get(0)?,state:r.get(1)?,opened_ms:r.get(2)?,ended_ms:r.get(3)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;Ok(rows)
    }
    pub(crate) fn turns(&self,id:&str,after:usize,limit:usize)->Result<Vec<ManualTurnReceipt>>{
        self.get(id)?;ensure!((1..=128).contains(&limit),"Invalid manual turn page");
        let mut q=self.inner.db.prepare("SELECT epoch,turn,human_index,assistant_index,outcome FROM manual_turn WHERE id=?1 AND human_index>=?2 ORDER BY human_index LIMIT ?3")?;
        let rows=q.query_map(params![id,after,limit],|r|Ok(ManualTurnReceipt{epoch:r.get(0)?,turn:r.get(1)?,human_index:r.get(2)?,assistant_index:r.get(3)?,outcome:r.get(4)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;Ok(rows)
    }
    pub(crate) fn begin(&mut self,p:&ChatPresence,header:&ManualChatHeader,epoch:&str,profile:&litshop_plugins::agent_profiles::AgentLaunchReview)->Result<()>{
        self.inner.require_presence(p)?;uuid(epoch)?;
        ensure!(self.get(p.id())?==*header,"Manual history changed");
        let tx=self.inner.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Presence is exclusive; an old open epoch without its writer is
        // interrupted, never replayed. Preserve every prior message receipt.
        tx.execute("UPDATE manual_turn SET outcome='interrupted' WHERE id=?1 AND outcome='admitted'",[p.id()])?;
        tx.execute("UPDATE manual_epoch SET state='interrupted',ended_ms=?2 WHERE id=?1 AND state='open'",params![p.id(),now()?])?;
        tx.execute("INSERT INTO manual_epoch VALUES(?1,?2,'open',?3,NULL,?4,?5,?6)",params![p.id(),epoch,now()?,&profile.profile().id,profile.profile().revision,profile.sha256()])?;
        tx.commit()?;Ok(())
    }
    pub(crate) fn append(&mut self,p:&ChatPresence,header:&mut ManualChatHeader,epoch:&str,turn:u64,human:bool,text:String,outcome:&str)->Result<()>{
        self.inner.require_presence(p)?;
        ensure!(p.id()==header.chat.id&&self.get(p.id())?==*header&&turn>0,"Manual revision changed");
        let tx=self.inner.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let open:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM manual_epoch WHERE id=?1 AND epoch=?2 AND state='open')",params![p.id(),epoch],|r|r.get(0))?;
        ensure!(open,"Manual epoch no longer current");
        let count=header.chat.message_count;
        let tail=if human||!text.is_empty(){vec![(human,text)]}else{vec![]};
        let receipt=message_storage::save_delta(&tx,p.id(),header.chat.revision,count,&header.chat.title,"",None,&tail)?;
        if human {
            tx.execute("INSERT INTO manual_turn VALUES(?1,?2,?3,?4,NULL,'admitted')",params![p.id(),epoch,turn,count])?;
        }else{
            ensure!(matches!(outcome,"completed"|"cancelled"|"cancelled_before_dispatch"|"failed"|"interrupted"),"Invalid manual outcome");
            let assistant=(!tail.is_empty()).then_some(count);
            ensure!(tx.execute("UPDATE manual_turn SET assistant_index=?4,outcome=?5 WHERE id=?1 AND epoch=?2 AND turn=?3 AND outcome='admitted'",params![p.id(),epoch,turn,assistant,outcome])?==1,"Missing exact admitted turn");
        }
        tx.commit()?;
        header.chat.revision=receipt.revision;header.chat.message_count=receipt.message_count;Ok(())
    }
    pub(crate) fn end(&mut self,p:&ChatPresence,epoch:&str,state:&str)->Result<()>{
        self.inner.require_presence(p)?;
        ensure!(matches!(state,"closed"|"failed"|"interrupted"),"Invalid manual terminal state");
        let tx=self.inner.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("UPDATE manual_turn SET outcome='interrupted' WHERE id=?1 AND epoch=?2 AND outcome='admitted'",params![p.id(),epoch])?;
        ensure!(tx.execute("UPDATE manual_epoch SET state=?3,ended_ms=?4 WHERE id=?1 AND epoch=?2 AND state='open'",params![p.id(),epoch,state,now()?])?==1,"Manual epoch changed");
        tx.commit()?;Ok(())
    }
}
