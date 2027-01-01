//! Device-local durable Reader maintenance ledger journal. Fixed logical
//! conversation file, physical root/leaf witnesses, bounded exact typed
//! records and SQLite append CAS. No prompt, provider connection, network
//! permission, automatic maintenance or arbitrary model-supplied path.
use anyhow::{bail,ensure,Context,Result};
use rusqlite::{params,Connection,OpenFlags,TransactionBehavior};
use std::{fs,io::Read,path::{Path,PathBuf},time::{Duration,Instant}};
use crate::{
    agent_chat_catalog::regular,
    reader_maintenance_ledger::{AppendOutcome,BudgetSpec,Hash,Ledger,LogicalReader,OwnedJournal,Record,validate_storage_chain},
    study_project::existing_directory_identity_chain,
    study_scheduler::{file_identity,path_identity},
};

const APP_ID:i64=0x4c524d4c; // LRML; never adopt a foreign SQLite database.
const VERSION:i64=1;
const MAX_ROWS:usize=4096;
const MAX_RECORD_BYTES:usize=8192;
const MAX_DB_BYTES:u64=64*1024*1024;
const WAIT:Duration=Duration::from_millis(150);
const REVIEW_AGE:Duration=Duration::from_secs(120);
const SCOPE_DDL:&str="CREATE TABLE reader_scope(singleton INTEGER PRIMARY KEY CHECK(singleton=1),conversation BLOB NOT NULL CHECK(length(conversation)=16),library_identity BLOB NOT NULL CHECK(length(library_identity)=32),source_selection BLOB NOT NULL CHECK(length(source_selection)=32)) STRICT";
const JOURNAL_DDL:&str="CREATE TABLE reader_journal(sequence INTEGER PRIMARY KEY CHECK(sequence BETWEEN 1 AND 4096),previous BLOB NOT NULL CHECK(length(previous)=32),digest BLOB NOT NULL CHECK(length(digest)=32),body BLOB NOT NULL CHECK(length(body) BETWEEN 1 AND 8192)) STRICT";

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum DeviceJournalMode{CreateNew,OpenExisting}
#[derive(Clone)]
struct Root{
    path:PathBuf,canonical:PathBuf,chain:Vec<(u64,u64)>,canonical_chain:Vec<(u64,u64)>,
}
impl Root{
    fn capture(parent:&Path)->Result<Self>{
        ensure!(parent.is_absolute()&&!parent.components().any(|c|matches!(c,std::path::Component::CurDir|std::path::Component::ParentDir)),"Invalid Reader device directory");
        let chain=existing_directory_identity_chain(parent)?;let canonical=parent.canonicalize()?;
        let canonical_chain=existing_directory_identity_chain(&canonical)?;
        ensure!(chain.last().is_some()&&chain.last()==canonical_chain.last(),"Reader device directory changed");
        let root=Self{path:parent.to_owned(),canonical,chain,canonical_chain};root.verify()?;Ok(root)
    }
    fn verify(&self)->Result<()>{
        ensure!(existing_directory_identity_chain(&self.path)?==self.chain&&self.path.canonicalize()?==self.canonical
            &&existing_directory_identity_chain(&self.canonical)?==self.canonical_chain
            &&existing_directory_identity_chain(&self.path)?==self.chain,"Reader device directory changed; reopen review");
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;let mode=fs::symlink_metadata(&self.path)?.permissions().mode();
            ensure!(mode&0o022==0,"Reader device directory is not protected against other writers");
        }
        Ok(())
    }
}
fn sidecar(path:&Path,suffix:&str)->PathBuf{
    let mut p=path.as_os_str().to_owned();p.push(suffix);PathBuf::from(p)
}
fn optional_file(path:&Path)->Result<bool>{
    regular(path)?;
    match fs::symlink_metadata(path){
        Ok(m)=>{
            ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.len()<=MAX_DB_BYTES,"Reader ledger file invalid or oversized");
            #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;ensure!(m.permissions().mode()&0o077==0,"Reader ledger file not owner-private");}
            Ok(true)
        }
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),
        Err(e)=>Err(e.into()),
    }
}
fn identity(root:&Root,path:&Path)->Result<Option<(u64,u64)>>{
    ensure!(path.parent()==Some(root.path.as_path()),"Reader ledger outside device root");root.verify()?;
    let exists=optional_file(path)?;
    let journal=optional_file(&sidecar(path,"-journal"))?;
    // Fixed rollback journal. Never create/remove/co-opt WAL recovery or
    // import a database in an unreviewed journal mode.
    ensure!(!optional_file(&sidecar(path,"-wal"))?&&!optional_file(&sidecar(path,"-shm"))?,"Unsupported Reader ledger sidecars");
    ensure!(exists||!journal,"Reader ledger missing with recovery journal");
    let id=if exists{Some(path_identity(path)?)}else{None};
    root.verify()?;Ok(id)
}
/// A foreign or interrupted initialization must not be opened in
/// read-write mode just because the filename matches. SQLite may perform
/// rollback recovery during open. Inspect its fixed file header first.
fn existing_header(root:&Root,path:&Path,leaf:(u64,u64))->Result<()>{
    ensure!(identity(root,path)?==Some(leaf),"Reader ledger header binding changed");
    let mut file=fs::File::open(path)?;ensure!(file_identity(&file)?==leaf,"Reader ledger header file changed");
    let mut header=[0u8;100];file.read_exact(&mut header)?;
    ensure!(&header[..16]==b"SQLite format 3\0"
        &&i32::from_be_bytes(header[60..64].try_into()?) as i64==VERSION
        &&i32::from_be_bytes(header[68..72].try_into()?) as i64==APP_ID
        &&file_identity(&file)?==leaf&&identity(root,path)?==Some(leaf),"Foreign or incomplete Reader ledger header");
    Ok(())
}
/// Move-only exact owner storage review. A new file and the existing file
/// are distinct operations; a missing ledger never silently resets budget.
pub struct DeviceJournalReview{
    logical:LogicalReader,root:Root,path:PathBuf,expected:Option<(u64,u64)>,mode:DeviceJournalMode,deadline:Instant,
}
impl DeviceJournalReview{
    /// Only the real fixed private device registry parent, never a workspace
    /// or path supplied by a provider/model. Directory creation is not hidden
    /// in this operation. First-run device configuration must exist already.
    pub fn prepare(logical:LogicalReader,mode:DeviceJournalMode)->Result<Self>{
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        Self::prepare_at(logical,mode,registry.parent().context("Reader device directory unavailable")?)
    }
    fn prepare_at(logical:LogicalReader,mode:DeviceJournalMode,parent:&Path)->Result<Self>{
        logical.validate()?;let root=Root::capture(parent)?;
        let path=root.path.join(format!("reader-maintenance-{}.sqlite3",logical.conversation.simple()));
        let expected=identity(&root,&path)?;
        ensure!(matches!(mode,DeviceJournalMode::CreateNew)==expected.is_none(),"Reader ledger creation/reopen identity differs");
        Ok(Self{logical,root,path,expected,mode,deadline:Instant::now()+REVIEW_AGE})
    }
    fn current(&self)->Result<()>{
        ensure!(Instant::now()<self.deadline&&identity(&self.root,&self.path)?==self.expected,"Reader ledger review expired or changed");Ok(())
    }
    /// Create requires an explicit initial exact budget (including verified
    /// prior spend, or None that blocks paid work). Reopen must use the saved
    /// ledger, never initialize an empty/replaced store or change its budget.
    pub fn approve(self,owner_approved:bool,budget:Option<BudgetSpec>)->Result<Ledger<DeviceJournal>>{
        ensure!(owner_approved,"Reader ledger approval denied");self.current()?;
        match self.mode{
            DeviceJournalMode::CreateNew=>ensure!(budget.is_some_and(|b|b.logical==self.logical),"Exact initial Reader budget required"),
            DeviceJournalMode::OpenExisting=>ensure!(budget.is_none(),"Existing Reader budget cannot be reset"),
        }
        let journal=DeviceJournal::open(self)?;
        // Existing empty/incomplete stores refuse in Ledger::open; never
        // silently repair, truncate, seed or delete them.
        Ledger::open(journal,budget)
    }
}
pub struct DeviceJournal{
    conn:Connection,logical:LogicalReader,root:Root,path:PathBuf,leaf:(u64,u64),poisoned:bool,initial_deadline:Option<Instant>,
    #[cfg(test)] fault_after_commit:bool,
}
fn validate_schema(conn:&Connection)->Result<()>{
    ensure!(conn.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==APP_ID
        &&conn.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==VERSION,"Foreign Reader ledger schema/version");
    let mut stmt=conn.prepare("SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY name LIMIT 3")?;
    let rows=stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected=vec![("table".to_owned(),"reader_journal".to_owned(),"reader_journal".to_owned(),Some(JOURNAL_DDL.to_owned())),
        ("table".to_owned(),"reader_scope".to_owned(),"reader_scope".to_owned(),Some(SCOPE_DDL.to_owned()))];
    ensure!(rows==expected,"Unexpected Reader ledger schema (no triggers or extra tables)");Ok(())
}
fn validate_scope(conn:&Connection,logical:LogicalReader)->Result<()>{
    let mut stmt=conn.prepare("SELECT singleton, CASE WHEN length(conversation)=16 THEN conversation END, CASE WHEN length(library_identity)=32 THEN library_identity END, CASE WHEN length(source_selection)=32 THEN source_selection END FROM reader_scope LIMIT 2")?;
    let rows=stmt.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Option<Vec<u8>>>(1)?,r.get::<_,Option<Vec<u8>>>(2)?,r.get::<_,Option<Vec<u8>>>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(rows.len()==1&&rows[0].0==1&&rows[0].1.as_deref()==Some(logical.conversation.as_bytes().as_slice())
        &&rows[0].2.as_deref()==Some(logical.library_identity.as_slice())&&rows[0].3.as_deref()==Some(logical.source_selection.as_slice()),"Reader ledger source scope differs");
    Ok(())
}
fn read_records(conn:&Connection,logical:LogicalReader)->Result<Vec<Record>>{
    validate_schema(conn)?;validate_scope(conn,logical)?;
    let mut stmt=conn.prepare("SELECT sequence,CASE WHEN length(previous)=32 THEN previous END,CASE WHEN length(digest)=32 THEN digest END,CASE WHEN length(body) BETWEEN 1 AND 8192 THEN body END FROM reader_journal ORDER BY sequence LIMIT 4097")?;
    let mut rows=stmt.query([])?;let mut records=Vec::new();
    while let Some(row)=rows.next()?{
        ensure!(records.len()<MAX_ROWS,"Reader ledger row limit");
        let seq=row.get::<_,i64>(0)?;let prior=row.get::<_,Option<Vec<u8>>>(1)?.context("Invalid previous receipt")?;
        let digest=row.get::<_,Option<Vec<u8>>>(2)?.context("Invalid receipt digest")?;
        let bytes=row.get::<_,Option<Vec<u8>>>(3)?.context("Oversized or empty Reader ledger payload")?;
        ensure!(bytes.len()<=MAX_RECORD_BYTES,"Reader ledger record limit");
        let item:Record=serde_json::from_slice(&bytes)?;
        ensure!(seq>0&&item.sequence==seq as u64&&item.previous.as_slice()==prior.as_slice()&&item.digest.as_slice()==digest.as_slice()
            &&serde_json::to_vec(&item)?==bytes,"Reader ledger record bytes differ");
        records.push(item);
    }
    validate_storage_chain(logical,&records,None)?;Ok(records)
}
impl DeviceJournal{
    fn open(review:DeviceJournalReview)->Result<Self>{
        review.current()?;
        let created=review.mode==DeviceJournalMode::CreateNew;
        let leaf=if created{
            let mut opts=fs::OpenOptions::new();opts.read(true).write(true).create_new(true);
            #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
            review.current()?;
            let file=opts.open(&review.path)?;let leaf=file_identity(&file)?;
            ensure!(identity(&review.root,&review.path)?==Some(leaf),"Reader ledger changed during creation");
            file.sync_all()?;
            #[cfg(unix)] fs::File::open(&review.root.path)?.sync_all()?;
            leaf
        }else{review.expected.context("Reader ledger missing")?};
        ensure!(identity(&review.root,&review.path)?==Some(leaf)&&Instant::now()<review.deadline,"Reader ledger changed before open");
        if !created{existing_header(&review.root,&review.path,leaf)?;}
        let mut conn=Connection::open_with_flags(&review.path,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        ensure!(identity(&review.root,&review.path)?==Some(leaf),"Reader ledger changed during open");
        conn.busy_timeout(WAIT)?;conn.pragma_update(None,"trusted_schema","OFF")?;conn.pragma_update(None,"synchronous","FULL")?;
        ensure!(conn.pragma_query_value(None,"journal_mode",|r|r.get::<_,String>(0))?.eq_ignore_ascii_case("delete"),"Reader ledger journal mode differs");
        if created{
            let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure!(identity(&review.root,&review.path)?==Some(leaf)&&Instant::now()<review.deadline
                &&tx.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==0
                &&tx.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0))?==0,"Reader ledger initialization identity changed");
            tx.execute_batch(&format!("{SCOPE_DDL};{JOURNAL_DDL}; PRAGMA application_id={APP_ID}; PRAGMA user_version={VERSION};"))?;
            tx.execute("INSERT INTO reader_scope VALUES(1,?1,?2,?3)",params![review.logical.conversation.as_bytes().as_slice(),
                review.logical.library_identity.as_slice(),review.logical.source_selection.as_slice()])?;
            validate_schema(&tx)?;validate_scope(&tx,review.logical)?;
            ensure!(identity(&review.root,&review.path)?==Some(leaf)&&Instant::now()<review.deadline,"Reader ledger initialization review expired");
            // A failed initialization may leave residue. Never delete or
            // reset it automatically; owner must inspect/recover.
            tx.commit()?;
            #[cfg(unix)] fs::File::open(&review.root.path)?.sync_all()?;
        }
        ensure!(Instant::now()<review.deadline,"Reader ledger review expired before opening");
        let journal=Self{conn,logical:review.logical,root:review.root,path:review.path,leaf,poisoned:false,initial_deadline:created.then_some(review.deadline),
            #[cfg(test)]fault_after_commit:false};
        journal.verify()?;validate_schema(&journal.conn)?;validate_scope(&journal.conn,journal.logical)?;
        Ok(journal)
    }
    fn verify(&self)->Result<()>{
        ensure!(identity(&self.root,&self.path)?==Some(self.leaf),"Reader ledger binding changed");Ok(())
    }
    fn uncertain(&mut self)->AppendOutcome{self.poisoned=true;AppendOutcome::Unknown}
}
impl OwnedJournal for DeviceJournal{
    fn load(&mut self)->Result<Vec<Record>>{
        ensure!(!self.poisoned,"Reader ledger outcome uncertain; reopen exact device file");
        self.verify()?;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let rows=read_records(&tx,self.logical)?;
        ensure!(identity(&self.root,&self.path)?==Some(self.leaf),"Reader ledger changed during read");
        tx.commit()?;self.verify()?;Ok(rows)
    }
    fn append(&mut self,expected:Hash,record:&Record)->AppendOutcome{
        if self.poisoned{return AppendOutcome::Unknown}
        if self.initial_deadline.is_some_and(|d|Instant::now()>=d){return AppendOutcome::Rejected}
        // No row COMMIT has been attempted on a failed preflight.
        if self.verify().is_err(){self.poisoned=true;return AppendOutcome::Unknown}
        let payload=match serde_json::to_vec(record){Ok(p) if p.len()<=MAX_RECORD_BYTES=>p,_=>return AppendOutcome::Rejected};
        let tx=match self.conn.transaction_with_behavior(TransactionBehavior::Immediate){Ok(t)=>t,Err(_)=>return AppendOutcome::Rejected};
        let prepared=(||->Result<()>{
            let rows=read_records(&tx,self.logical)?;
            ensure!(rows.last().map_or([0;32],|r|r.digest)==expected&&record.previous==expected
                &&record.sequence==rows.len() as u64+1,"Reader ledger compare-and-append conflict");
            validate_storage_chain(self.logical,&rows,Some(record))?;
            tx.execute("INSERT INTO reader_journal(sequence,previous,digest,body) VALUES(?1,?2,?3,?4)",
                params![record.sequence as i64,record.previous.as_slice(),record.digest.as_slice(),payload])?;
            ensure!(identity(&self.root,&self.path)?==Some(self.leaf)&&self.initial_deadline.is_none_or(|d|Instant::now()<d),"Reader ledger changed or expired before commit");
            Ok(())
        })();
        if prepared.is_err(){
            // Definite no-row result only with observed rollback and same
            // physical binding; no automatic retry of a consumed review.
            return if tx.rollback().is_ok()&&self.verify().is_ok(){AppendOutcome::Rejected}else{self.uncertain()}
        }
        // COMMIT attempted: any exception or unconfirmed current binding is
        // unknown, never a retryable denial or a dispatch permit.
        if tx.commit().is_err(){return self.uncertain()}
        #[cfg(test)]if self.fault_after_commit{return self.uncertain()}
        let observed=(||->Result<()>{
            self.verify()?;
            validate_schema(&self.conn)?;validate_scope(&self.conn,self.logical)?;
            let saved=self.conn.query_row("SELECT CASE WHEN length(digest)=32 THEN digest END FROM reader_journal WHERE sequence=?1",params![record.sequence as i64],|r|r.get::<_,Option<Vec<u8>>>(0))?;
            ensure!(saved.as_deref()==Some(record.digest.as_slice()),"Reader ledger commit receipt differs");
            self.verify()?;Ok(())
        })();
        if observed.is_err(){self.uncertain()}else{self.initial_deadline=None;AppendOutcome::Committed(record.digest)}
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::reader_maintenance_ledger::{Currency,Event,ExactIntent,PaidAction,ReaderActor};
    use uuid::Uuid;
    fn logical()->LogicalReader{LogicalReader{conversation:Uuid::new_v4(),library_identity:[1;32],source_selection:[2;32]}}
    fn actor(scope:LogicalReader)->ReaderActor{ReaderActor{logical:scope,actor:Uuid::new_v4(),epoch:[3;16],config_revision:1,
        accepted_configuration:[4;32],retained_prefix:[5;32]}}
    fn budget(scope:LogicalReader)->BudgetSpec{BudgetSpec{logical:scope,currency:Currency::Usd,cap:1000,known_prior:Some(0)}}
    fn review(parent:&Path,scope:LogicalReader,mode:DeviceJournalMode)->Result<DeviceJournalReview>{DeviceJournalReview::prepare_at(scope,mode,parent)}
    fn existing(parent:&Path,scope:LogicalReader)->Result<DeviceJournal>{DeviceJournal::open(review(parent,scope,DeviceJournalMode::OpenExisting)?)}
    fn append(j:&mut DeviceJournal,expected:Hash,record:&Record){
        assert!(matches!(j.append(expected,record),AppendOutcome::Committed(hash) if hash==record.digest));
    }
    #[test]
    fn actual_device_reader_budget_reopen_exact_scope_and_no_reset()->Result<()>{
        let t=tempfile::tempdir()?;let scope=logical();let a=actor(scope);
        let new=review(t.path(),scope,DeviceJournalMode::CreateNew)?;let path=new.path.clone();
        assert!(!path.exists());
        let denied=review(t.path(),scope,DeviceJournalMode::CreateNew)?;
        assert!(denied.approve(false,Some(budget(scope))).is_err());assert!(!path.exists());
        let mut ledger=new.approve(true,Some(budget(scope)))?;
        ledger.observe_user_turn(a,[8;32],Some(17))?;assert_eq!(ledger.view()?.spent,17);drop(ledger);
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;assert_eq!(fs::metadata(&path)?.permissions().mode()&0o077,0);}
        let fresh=review(t.path(),scope,DeviceJournalMode::OpenExisting)?.approve(true,None)?;
        assert_eq!(fresh.view()?.spent,17);assert_eq!(fresh.view()?.logical,scope);drop(fresh);
        assert!(review(t.path(),scope,DeviceJournalMode::CreateNew).is_err());
        assert!(review(t.path(),scope,DeviceJournalMode::OpenExisting)?.approve(true,Some(budget(scope))).is_err());
        let wrong=LogicalReader{source_selection:[9;32],..scope};
        assert!(review(t.path(),wrong,DeviceJournalMode::OpenExisting)?.approve(true,None).is_err());
        Ok(())
    }
    #[test]
    fn actual_device_journal_second_writer_cas_and_bounded_busy_timeout()->Result<()>{
        let t=tempfile::tempdir()?;let scope=logical();let a=actor(scope);
        let created=review(t.path(),scope,DeviceJournalMode::CreateNew)?;let path=created.path.clone();
        drop(created.approve(true,Some(budget(scope)))?);
        let mut one=existing(t.path(),scope)?;let mut two=existing(t.path(),scope)?;
        let head=one.load()?.last().unwrap().digest;assert_eq!(two.load()?.last().unwrap().digest,head);
        let x=Record::create(2,head,Event::UserTurn{turn_receipt:[6;32],actor:a,amount:Some(5)})?;
        let y=Record::create(2,head,Event::UserTurn{turn_receipt:[7;32],actor:a,amount:Some(6)})?;
        append(&mut one,head,&x);assert!(matches!(two.append(head,&y),AppendOutcome::Rejected));
        assert_eq!(two.load()?.last().unwrap().digest,x.digest);
        let blocker=Connection::open(&path)?;blocker.execute_batch("BEGIN IMMEDIATE")?;
        let z=Record::create(3,x.digest,Event::UserTurn{turn_receipt:[9;32],actor:a,amount:Some(7)})?;
        let started=Instant::now();assert!(matches!(two.append(x.digest,&z),AppendOutcome::Rejected));
        assert!(started.elapsed()<Duration::from_secs(2),"SQLite append must not hang on lock timeout");
        blocker.execute_batch("ROLLBACK")?;
        assert_eq!(two.load()?.len(),2);
        // No hidden retry. This separate fresh fixture append proves the
        // preceding timeout had no new committed ledger row.
        append(&mut two,x.digest,&z);drop(one);drop(two);
        let ledger=review(t.path(),scope,DeviceJournalMode::OpenExisting)?.approve(true,None)?;
        assert_eq!(ledger.view()?.spent,12);Ok(())
    }
    #[test]
    fn actual_device_journal_commit_ack_lost_reopen_reap_settlement()->Result<()>{
        let t=tempfile::tempdir()?;let scope=logical();let a=actor(scope);
        drop(review(t.path(),scope,DeviceJournalMode::CreateNew)?.approve(true,Some(budget(scope)))?);
        let mut db=existing(t.path(),scope)?;let head=db.load()?.last().unwrap().digest;
        let intent=ExactIntent{call:Uuid::new_v4(),actor:a,action:PaidAction::Compact,price_version:2,tariff_witness:[6;32],
            plan_witness:[7;32],upper:77,scheduled_ms:1000,expires_exclusive_ms:2000};
        let reserve=Record::create(2,head,Event::Reserve{intent})?;append(&mut db,head,&reserve);
        let admit=Record::create(3,reserve.digest,Event::Admit{call:intent.call,actor:a,at_ms:1001})?;
        db.fault_after_commit=true;
        assert!(matches!(db.append(reserve.digest,&admit),AppendOutcome::Unknown));assert!(db.load().is_err());drop(db);
        let mut ledger=review(t.path(),scope,DeviceJournalMode::OpenExisting)?.approve(true,None)?;
        assert_eq!(ledger.unresolved(),vec![intent]);assert_eq!(ledger.view()?.reserved,77);
        assert!(ledger.retire_reaped(intent,false).is_err());
        ledger.retire_reaped(intent,true)?;assert_eq!(ledger.view()?.reserved,0);assert_eq!(ledger.view()?.spent,77);
        assert!(ledger.view()?.blocked);assert!(ledger.retire_reaped(intent,true).is_err());
        drop(ledger);let reopened=review(t.path(),scope,DeviceJournalMode::OpenExisting)?.approve(true,None)?;
        assert_eq!(reopened.view()?.spent,77);assert!(reopened.view()?.blocked);assert!(reopened.unresolved().is_empty());Ok(())
    }
    #[test]
    fn actual_device_journal_rejects_changed_parent_foreign_schema_and_valid_hash_illegal_event()->Result<()>{
        let t=tempfile::tempdir()?;let parent=t.path().join("device");fs::create_dir(&parent)?;
        let scope=logical();let a=actor(scope);
        let pending=review(&parent,scope,DeviceJournalMode::CreateNew)?;
        let path=pending.path.clone();fs::rename(&parent,t.path().join("old-device"))?;fs::create_dir(&parent)?;
        assert!(pending.approve(true,Some(budget(scope))).is_err());assert!(!path.exists());
        drop(review(&parent,scope,DeviceJournalMode::CreateNew)?.approve(true,Some(budget(scope)))?);
        let mut db=existing(&parent,scope)?;let head=db.load()?.last().unwrap().digest;
        // Canonical hash and exact scope are not sufficient when the event
        // itself is impossible: no reservation preceded this admission.
        let illegal=Record::create(2,head,Event::Admit{call:Uuid::new_v4(),actor:a,at_ms:1})?;
        assert!(matches!(db.append(head,&illegal),AppendOutcome::Rejected));assert_eq!(db.load()?.len(),1);drop(db);
        let conn=Connection::open(&path)?;
        conn.execute("INSERT INTO reader_journal VALUES(2,?1,?2,?3)",params![illegal.previous.as_slice(),illegal.digest.as_slice(),serde_json::to_vec(&illegal)?])?;
        drop(conn);
        assert!(review(&parent,scope,DeviceJournalMode::OpenExisting)?.approve(true,None).is_err());
        let conn=Connection::open(&path)?;conn.execute_batch("DELETE FROM reader_journal WHERE sequence=2;CREATE TRIGGER unexpected BEFORE INSERT ON reader_journal BEGIN SELECT 1; END;")?;drop(conn);
        assert!(review(&parent,scope,DeviceJournalMode::OpenExisting)?.approve(true,None).is_err());
        Ok(())
    }
}
