//! Independent compaction handoff ledger, inside the existing normalized
//! ChatCatalog SQLite owner database. This is a persistence/reducer
//! foundation ONLY. No production entry is exported. The eventual adapter
//! must supply a real accepted independent summary, frozen setup preview,
//! privately staged target and actual writer admission receipt. The
//! deterministic tests exercise bookkeeping with synthetic identities;
//! no method here opens, sends, switches or resumes an ACP actor.
use super::{ChatCatalog,ChatPresence,MAX_CHAT_RECORD_MESSAGES};
use anyhow::{ensure,Context,Result};
use rusqlite::{Connection,OptionalExtension,TransactionBehavior,params};
use sha2::{Digest,Sha256};
use std::path::Path;

const REVIEW_TABLE:&str="independent_compaction_review_v1";
const EVENT_TABLE:&str="independent_compaction_event_v1";
const REVIEW_INDEX:&str="independent_compaction_review_chat_epoch_v1";
const MAX_OPEN_REVIEWS:usize=8;
const MAX_TOTAL_REVIEWS:usize=1024;
// Additive private tables, initialized only by an explicitly approved
// journal review in a v3 catalog transaction. Existing message/association
// tables, schema version and portable history format are not rewritten.
// The chat UUID is intentionally a detached historical identity, NOT an
// FK/cascade to the live chat row. Current owner APIs do not delete persisted
// conversations; a future explicit deletion must handle active actors and
// claims separately. No journal alone blocks ordinary chat-row deletion or
// silently destroys evidence. Review/claim always require a live exact
// independent row; only factual settlement/explicit retirement survives a
// later removal. Portable history does not reactivate this ledger.
const REVIEW_SCHEMA:&str="CREATE TABLE independent_compaction_review_v1(
 review_id TEXT PRIMARY KEY NOT NULL, chat_id TEXT NOT NULL,
 catalog_revision INTEGER NOT NULL CHECK(catalog_revision>0), message_count INTEGER NOT NULL CHECK(message_count BETWEEN 1 AND 8192),
 message_head BLOB NOT NULL CHECK(length(message_head)=32), workspace_sha256 TEXT NOT NULL CHECK(length(workspace_sha256)=64),
 source_epoch TEXT NOT NULL, through_turn INTEGER NOT NULL CHECK(through_turn BETWEEN 2 AND 1024),
 prefix_sha256 TEXT NOT NULL CHECK(length(prefix_sha256)=64), transcript_sha256 TEXT NOT NULL CHECK(length(transcript_sha256)=64),
 summary_receipt TEXT NOT NULL UNIQUE, summary_sha256 TEXT NOT NULL CHECK(length(summary_sha256)=64),
 target_epoch TEXT NOT NULL UNIQUE CHECK(target_epoch<>source_epoch), setup_sha256 TEXT NOT NULL CHECK(length(setup_sha256)=64),
 handoff_sha256 TEXT NOT NULL CHECK(length(handoff_sha256)=64))";
const EVENT_SCHEMA:&str="CREATE TABLE independent_compaction_event_v1(
 review_id TEXT NOT NULL REFERENCES independent_compaction_review_v1(review_id), seq INTEGER NOT NULL CHECK(seq IN(1,2)),
 state TEXT NOT NULL, claim_id TEXT, first_turn INTEGER, payload_sha256 TEXT,
 PRIMARY KEY(review_id,seq),
 CHECK((seq=1 AND state='claimed' AND claim_id IS NOT NULL AND first_turn IS NULL AND payload_sha256 IS NULL)
 OR (seq=1 AND state='abandoned' AND claim_id IS NULL AND first_turn IS NULL AND payload_sha256 IS NULL)
 OR (seq=2 AND state='admitted' AND claim_id IS NOT NULL AND first_turn=1 AND first_turn IS NOT NULL AND length(payload_sha256)=64 AND payload_sha256 IS NOT NULL)
 OR (seq=2 AND state='uncertain' AND claim_id IS NOT NULL AND first_turn IS NULL AND payload_sha256 IS NULL)))";
const INDEX_SCHEMA:&str="CREATE INDEX independent_compaction_review_chat_epoch_v1 ON independent_compaction_review_v1(chat_id,source_epoch)";

fn identity(id:&str)->Result<()>{
    ensure!(super::Uuid::parse_str(id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==id),"Invalid independent compaction identity");Ok(())
}
fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn digest(s:&str)->bool{s.len()==64&&s.bytes().all(|c|c.is_ascii_digit()||matches!(c,b'a'..=b'f'))}
fn schema(db:&Connection)->Result<()> {
    ensure!(db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==3
        &&db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==1280525123,"Independent journal requires normalized owner catalog");
    let existing=|kind:&str,name:&str|db.query_row("SELECT sql FROM sqlite_schema WHERE type=? AND name=?",params![kind,name],|r|r.get::<_,String>(0)).optional();
    match (existing("table",REVIEW_TABLE)?,existing("table",EVENT_TABLE)?,existing("index",REVIEW_INDEX)?){
        (None,None,None)=>{db.execute_batch(REVIEW_SCHEMA)?;db.execute_batch(EVENT_SCHEMA)?;db.execute_batch(INDEX_SCHEMA)?;}
        (Some(review),Some(events),Some(index))=>ensure!(review==REVIEW_SCHEMA&&events==EVENT_SCHEMA&&index==INDEX_SCHEMA,"Independent compaction journal schema changed"),
        _=>anyhow::bail!("Incomplete independent compaction journal"),
    }
    Ok(())
}

/// Exact opaque identity fields only, never prompt text, source content,
/// user credentials, profile values, paths or remote provider IDs.
/// Deliberately private until actual sealed input types exist.
#[derive(Clone,PartialEq,Eq)]
struct ReviewDraft{
    chat:String,revision:u64,count:usize,source_epoch:String,through:u64,
    prefix:String,transcript:String,summary_receipt:String,summary:String,
    target_epoch:String,setup:String,handoff:String,
}
impl ReviewDraft{
    fn validate(&self)->Result<()>{
        for id in [&self.chat,&self.source_epoch,&self.summary_receipt,&self.target_epoch]{identity(id)?;}
        ensure!(self.source_epoch!=self.target_epoch&&self.revision>0&&(1..=MAX_CHAT_RECORD_MESSAGES).contains(&self.count)
            &&(2..=1024).contains(&self.through)&&[&self.prefix,&self.transcript,&self.summary,&self.setup,&self.handoff].into_iter().all(|d|digest(d)),
            "Invalid independent compaction review identity");Ok(())
    }
}
#[derive(Clone,PartialEq,Eq)]
struct RecordedReview{ id:String, draft:ReviewDraft, head:Vec<u8>,workspace:String }
#[derive(PartialEq,Eq)]
enum State{Reviewed,Abandoned,Claimed(String),Admitted(String),Uncertain(String)}
/// Move-only exact claim identity. It is NOT permission to send.
struct Claim{review:String,chat:String,id:String}
/// Future real transport adapter must derive the actual admitted evidence
/// from the physical writer boundary, not from a provider claim or JSON.
/// This enum/resolve path is private, has no production callers.
enum Resolution{Admitted{target_epoch:String,first_turn:u64,payload_sha256:String},Uncertain}

fn read(db:&Connection,id:&str)->Result<RecordedReview>{
    identity(id)?;
    let record=db.query_row("SELECT chat_id,catalog_revision,message_count,message_head,workspace_sha256,source_epoch,through_turn,
        prefix_sha256,transcript_sha256,summary_receipt,summary_sha256,target_epoch,setup_sha256,handoff_sha256
        FROM independent_compaction_review_v1 WHERE review_id=?",[id],|r|Ok(RecordedReview{id:id.into(),
        draft:ReviewDraft{chat:r.get(0)?,revision:r.get(1)?,count:r.get(2)?,source_epoch:r.get(5)?,through:r.get(6)?,
            prefix:r.get(7)?,transcript:r.get(8)?,summary_receipt:r.get(9)?,summary:r.get(10)?,
            target_epoch:r.get(11)?,setup:r.get(12)?,handoff:r.get(13)?},head:r.get(3)?,workspace:r.get(4)?}))?;
    record.draft.validate()?;ensure!(record.head.len()==32&&digest(&record.workspace),"Independent journal source identity corrupt");Ok(record)
}
fn state(db:&Connection,review:&RecordedReview)->Result<State>{
    let mut q=db.prepare("SELECT seq,state,claim_id,first_turn,payload_sha256 FROM independent_compaction_event_v1 WHERE review_id=? ORDER BY seq LIMIT 3")?;
    let mut rows=q.query([&review.id])?;let mut s=State::Reviewed;
    while let Some(r)=rows.next()?{
        let seq:u64=r.get(0)?;let kind:String=r.get(1)?;let id:Option<String>=r.get(2)?;
        if let Some(id)=&id{identity(id)?;}
        let turn:Option<u64>=r.get(3)?;let payload:Option<String>=r.get(4)?;
        s=match (s,id){
            (State::Reviewed,Some(id)) if seq==1&&kind=="claimed"&&turn.is_none()&&payload.is_none()=>State::Claimed(id),
            (State::Reviewed,None) if seq==1&&kind=="abandoned"&&turn.is_none()&&payload.is_none()=>State::Abandoned,
            (State::Claimed(old),Some(id)) if old==id&&seq==2&&kind=="admitted"&&turn==Some(1)&&payload.as_deref()==Some(review.draft.handoff.as_str())=>State::Admitted(id),
            (State::Claimed(old),Some(id)) if old==id&&seq==2&&kind=="uncertain"&&turn.is_none()&&payload.is_none()=>State::Uncertain(id),
            _=>anyhow::bail!("Invalid independent compaction event sequence"),
        };
    }
    Ok(s)
}
/// Recheck exact normalized header/count and authoritative workspace
/// identity in the same immediate transaction as review/claim. The future
/// adapter also revalidates its guarded frozen archive/prefix digest and
/// exact actor observation BEFORE invoking this journal.
fn current_source(db:&Connection,draft:&ReviewDraft,workspace:&Path)->Result<(Vec<u8>,String)>{
    let header=ChatCatalog::read_header(db,&draft.chat)?.context("Independent chat missing")?;
    ensure!(header.is_independent()&&header.revision==draft.revision&&header.message_count==draft.count,"Independent review source changed");
    let (path,identity,head):(String,String,Vec<u8>)=db.query_row("SELECT w.root,w.identity,c.message_head
        FROM independent_workspace w JOIN chat c ON c.id=w.id WHERE w.id=?",[&draft.chat],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    ensure!(Path::new(&path)==workspace&&head.len()==32
        &&crate::study_project::independent_chat_workspace_identity(workspace,&draft.chat)?==identity,
        "Independent workspace source changed");
    Ok((head,sha(identity.as_bytes())))
}

/// Hard metadata limits only. Reviewed and Claimed rows are unresolved;
/// terminal abandon/admitted/uncertain release an unresolved slot but never
/// a total receipt slot or a previously claimed epoch. Explicit cap refusal
/// is preferable to silently deleting historical one-use receipts.
fn check_review_capacity(db:&Connection,chat:&str)->Result<()> {
    let total:usize=db.query_row("SELECT count(*) FROM independent_compaction_review_v1 WHERE chat_id=?",[chat],|r|r.get(0))?;
    ensure!(total<MAX_TOTAL_REVIEWS,"Independent compaction receipt limit reached; history retained");
    let open:usize=db.query_row("SELECT count(*) FROM independent_compaction_review_v1 r WHERE r.chat_id=? AND NOT EXISTS(
        SELECT 1 FROM independent_compaction_event_v1 e WHERE e.review_id=r.review_id AND (e.seq=2 OR e.state='abandoned'))",
        [chat],|r|r.get(0))?;
    ensure!(open<MAX_OPEN_REVIEWS,"Independent compaction unresolved review limit reached; explicitly retire unused review or unresolved claim");
    Ok(())
}

impl ChatCatalog{
    fn record_independent_compaction_review(&mut self,presence:&ChatPresence,library:&Path,draft:ReviewDraft,
        approved:bool,current:&dyn Fn()->bool)->Result<RecordedReview>{
        ensure!(self.writable&&approved&&current()&&presence.id()==draft.chat,"Explicit exact independent review required");
        draft.validate()?;let root=self.review_independent_workspace_held(presence,library)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        schema(&tx)?;let (head,workspace)=current_source(&tx,&draft,root.path())?;
        check_review_capacity(&tx,&draft.chat)?;
        ensure!(current(),"Independent review cancelled");
        let id=super::Uuid::new_v4().to_string();
        tx.execute("INSERT INTO independent_compaction_review_v1(review_id,chat_id,catalog_revision,message_count,message_head,workspace_sha256,
            source_epoch,through_turn,prefix_sha256,transcript_sha256,summary_receipt,summary_sha256,target_epoch,setup_sha256,handoff_sha256)
            VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![id,draft.chat,draft.revision,draft.count,head,workspace,draft.source_epoch,draft.through,draft.prefix,draft.transcript,
                draft.summary_receipt,draft.summary,draft.target_epoch,draft.setup,draft.handoff])?;
        ensure!(current(),"Independent review cancelled");tx.commit()?;
        Ok(RecordedReview{id,draft,head,workspace})
    }
    fn claim_independent_compaction_review(&mut self,presence:&ChatPresence,library:&Path,review:&RecordedReview,current:&dyn Fn()->bool)->Result<Claim>{
        ensure!(self.writable&&current()&&presence.id()==review.draft.chat,"Independent claim scope unavailable");
        let root=self.review_independent_workspace_held(presence,library)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;schema(&tx)?;
        ensure!(read(&tx,&review.id)?==*review&&state(&tx,review)?==State::Reviewed,"Independent review changed or already claimed");
        let (head,workspace)=current_source(&tx,&review.draft,root.path())?;
        ensure!(head==review.head&&workspace==review.workspace,"Independent source prefix or workspace changed");
        // A different summary/review cannot claim a second target for an
        // already claimed source epoch, even after an uncertain outcome.
        let existing:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM independent_compaction_review_v1 r JOIN independent_compaction_event_v1 e ON e.review_id=r.review_id
            WHERE r.chat_id=? AND r.source_epoch=? AND e.seq=1 AND e.state='claimed')",params![review.draft.chat,review.draft.source_epoch],|r|r.get(0))?;
        ensure!(!existing&&current(),"Independent source epoch already claimed or cancelled");
        let id=super::Uuid::new_v4().to_string();
        tx.execute("INSERT INTO independent_compaction_event_v1(review_id,seq,state,claim_id) VALUES(?,1,'claimed',?)",params![review.id,id])?;
        ensure!(current(),"Independent claim cancelled");tx.commit()?;
        Ok(Claim{review:review.id.clone(),chat:review.draft.chat.clone(),id})
    }
    /// Explicitly abandon only an unclaimed review. Keep its exact summary
    /// receipt and target identity forever; a future fresh owner review may
    /// use a different receipt/target for the still-unclaimed source epoch.
    /// This does not prove a prior claimed send failed and never retires it.
    fn abandon_independent_compaction_review(&mut self,presence:&ChatPresence,review:&RecordedReview,
        approved:bool,current:&dyn Fn()->bool)->Result<()>{
        ensure!(self.writable&&approved&&current()&&presence.id()==review.draft.chat,"Explicit independent review abandonment required");
        self.require_presence(presence)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;schema(&tx)?;
        ensure!(read(&tx,&review.id)?==*review&&state(&tx,review)?==State::Reviewed&&current(),"Independent review stale or already claimed");
        tx.execute("INSERT INTO independent_compaction_event_v1(review_id,seq,state) VALUES(?,1,'abandoned')",[&review.id])?;
        ensure!(current(),"Independent review abandonment cancelled");tx.commit()?;Ok(())
    }
    /// A new process cannot recreate a lost physical writer admission
    /// witness. The only recovery transition for a durable unresolved claim
    /// is explicit owner-reviewed uncertainty, never a second claim/send.
    fn retire_independent_compaction_claim_uncertain(&mut self,presence:&ChatPresence,review:&RecordedReview,
        expected_claim:&str,approved:bool,current:&dyn Fn()->bool)->Result<()> {
        ensure!(self.writable&&approved&&current()&&presence.id()==review.draft.chat,"Explicit independent claim retirement required");
        self.require_presence(presence)?;identity(expected_claim)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;schema(&tx)?;
        ensure!(read(&tx,&review.id)?==*review&&state(&tx,review)?==State::Claimed(expected_claim.into())&&current(),
            "Independent claim retirement stale or terminal");
        tx.execute("INSERT INTO independent_compaction_event_v1(review_id,seq,state,claim_id) VALUES(?,2,'uncertain',?)",
            params![review.id,expected_claim])?;
        ensure!(current(),"Independent claim retirement cancelled");tx.commit()?;Ok(())
    }
    /// Settle only a genuine already-recorded claim. No source revision
    /// check here: the writer fact may precede a legitimate new chat append.
    /// Never classify a confirmed admission as an unperformed operation
    /// solely because a later view became stale; unknown outcome is explicit.
    fn resolve_independent_compaction_claim(&mut self,presence:&ChatPresence,claim:Claim,resolution:Resolution)->Result<()>{
        ensure!(self.writable&&presence.id()==claim.chat,"Independent claim owner mismatch");self.require_presence(presence)?;
        let tx=self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;schema(&tx)?;
        let review=read(&tx,&claim.review)?;
        ensure!(review.draft.chat==claim.chat&&state(&tx,&review)?==State::Claimed(claim.id.clone()),"Independent claim stale or terminal");
        match resolution{
            Resolution::Admitted{target_epoch,first_turn,payload_sha256}=>{
                ensure!(target_epoch==review.draft.target_epoch&&first_turn==1&&payload_sha256==review.draft.handoff,"Independent exact admission evidence differs");
                tx.execute("INSERT INTO independent_compaction_event_v1(review_id,seq,state,claim_id,first_turn,payload_sha256) VALUES(?,2,'admitted',?,1,?)",
                    params![claim.review,claim.id,payload_sha256])?;
            },
            Resolution::Uncertain=>{tx.execute("INSERT INTO independent_compaction_event_v1(review_id,seq,state,claim_id) VALUES(?,2,'uncertain',?)",params![claim.review,claim.id])?;},
        }
        tx.commit()?;Ok(())
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use super::super::ChatBody;
    use std::fs;
    fn id()->String{super::super::Uuid::new_v4().to_string()}
    // Synthetic bookkeeping identities only; no summary or provider call.
    fn draft(chat:&str,revision:u64,count:usize,source_epoch:&str)->ReviewDraft{
        ReviewDraft{chat:chat.into(),revision,count,source_epoch:source_epoch.into(),through:2,prefix:"1".repeat(64),transcript:"2".repeat(64),
            summary_receipt:id(),summary:"3".repeat(64),target_epoch:id(),setup:"4".repeat(64),handoff:"5".repeat(64)}
    }
    #[test]
    fn independent_review_limits_require_explicit_retirement_and_keep_all_receipts()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;let root=temp.path();
        let library=root.join("library");fs::create_dir(&library)?;
        let mut c=ChatCatalog::open(&root.join("chats.sqlite3"))?;let chat=id();
        let body=ChatBody{messages:vec![(true,"Original message".into()),(false,"Original response".into())],..ChatBody::default()};
        let row=c.insert_independent_at(&chat,&body,&root.join("chats"),&library,true)?;
        let presence=c.hold(&chat)?;let epoch=id();
        let mut retained=vec![];
        for _ in 0..MAX_OPEN_REVIEWS{
            retained.push(c.record_independent_compaction_review(&presence,&library,draft(&chat,row.revision,2,&epoch),true,&||true)?);
        }
        let denied=draft(&chat,row.revision,2,&epoch);
        assert!(c.record_independent_compaction_review(&presence,&library,denied.clone(),true,&||true).is_err());
        assert!(c.abandon_independent_compaction_review(&presence,&retained[0],false,&||true).is_err());
        assert!(c.abandon_independent_compaction_review(&presence,&retained[0],true,&||false).is_err());
        c.abandon_independent_compaction_review(&presence,&retained[0],true,&||true)?;
        assert!(state(&c.db,&retained[0])?==State::Abandoned);
        assert!(c.abandon_independent_compaction_review(&presence,&retained[0],true,&||true).is_err());
        assert!(c.claim_independent_compaction_review(&presence,&library,&retained[0],&||true).is_err());
        let fresh=c.record_independent_compaction_review(&presence,&library,denied,true,&||true)?;
        let claim=c.claim_independent_compaction_review(&presence,&library,&fresh,&||true)?;
        assert!(c.abandon_independent_compaction_review(&presence,&fresh,true,&||true).is_err());
        assert!(c.claim_independent_compaction_review(&presence,&library,&retained[1],&||true).is_err());
        c.resolve_independent_compaction_claim(&presence,claim,Resolution::Uncertain)?;
        for review in &retained[1..]{c.abandon_independent_compaction_review(&presence,review,true,&||true)?;}
        assert!(check_review_capacity(&c.db,&chat).is_ok());
        // Fill the remaining total receipt budget with valid-sized synthetic
        // terminal metadata in ONE test transaction. Do not issue thousands
        // of separate FULL-sync transactions or touch original message rows.
        let tx=c.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for _ in retained.len()+1..MAX_TOTAL_REVIEWS{
            let d=draft(&chat,row.revision,2,&id());let review_id=id();
            tx.execute("INSERT INTO independent_compaction_review_v1(review_id,chat_id,catalog_revision,message_count,message_head,workspace_sha256,
                source_epoch,through_turn,prefix_sha256,transcript_sha256,summary_receipt,summary_sha256,target_epoch,setup_sha256,handoff_sha256)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![review_id,d.chat,d.revision,d.count,retained[0].head,retained[0].workspace,
                    d.source_epoch,d.through,d.prefix,d.transcript,d.summary_receipt,d.summary,d.target_epoch,d.setup,d.handoff])?;
            tx.execute("INSERT INTO independent_compaction_event_v1(review_id,seq,state) VALUES(?,1,'abandoned')",[&review_id])?;
        }
        tx.commit()?;
        assert!(c.record_independent_compaction_review(&presence,&library,draft(&chat,row.revision,2,&id()),true,&||true).is_err());
        assert_eq!(c.db.query_row("SELECT count(*) FROM independent_compaction_review_v1 WHERE chat_id=?",[&chat],|r|r.get::<_,usize>(0))?,MAX_TOTAL_REVIEWS);
        assert!(state(&c.db,&retained[0])?==State::Abandoned);
        assert_eq!(c.get(&chat)?.unwrap().body.messages,body.messages);
        // Capacity is per chat, not a global disk-powering block.
        let other=id();let other_row=c.insert_independent_at(&other,&body,&root.join("chats"),&library,true)?;
        let other_presence=c.hold(&other)?;
        assert!(c.record_independent_compaction_review(&other_presence,&library,draft(&other,other_row.revision,2,&id()),true,&||true).is_ok());
        Ok(())
    }
    #[test]
    fn detached_journal_evidence_does_not_block_chat_row_deletion_or_revive_claims()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;let root=temp.path();
        let library=root.join("library");fs::create_dir(&library)?;
        let mut c=ChatCatalog::open(&root.join("chats.sqlite3"))?;c.db.pragma_update(None,"foreign_keys","ON")?;
        let body=ChatBody{messages:vec![(true,"Synthetic visible request".into()),(false,"Synthetic visible response".into())],..ChatBody::default()};
        let chat=id();let row=c.insert_independent_at(&chat,&body,&root.join("chats"),&library,true)?;let presence=c.hold(&chat)?;
        let unclaimed=c.record_independent_compaction_review(&presence,&library,draft(&chat,row.revision,2,&id()),true,&||true)?;
        let claimed=c.record_independent_compaction_review(&presence,&library,draft(&chat,row.revision,2,&id()),true,&||true)?;
        let ticket=c.claim_independent_compaction_review(&presence,&library,&claimed,&||true)?;
        // No production chat deletion command exists. This direct SQL on
        // disposable fixture rows models future explicit deletion, with
        // SQLite foreign keys enabled. The journal must not add a blocker
        // or cascade old one-use metadata/effect evidence.
        assert_eq!(c.db.pragma_query_value(None,"foreign_keys",|r|r.get::<_,i64>(0))?,1);
        let tx=c.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM chat_message WHERE chat_id=?",[&chat])?;
        tx.execute("DELETE FROM independent_workspace WHERE id=?",[&chat])?;
        assert_eq!(tx.execute("DELETE FROM chat WHERE id=?",[&chat])?,1);
        tx.commit()?;
        assert!(c.get(&chat)?.is_none());
        assert!(read(&c.db,&unclaimed.id)?==unclaimed&&state(&c.db,&unclaimed)?==State::Reviewed);
        assert!(state(&c.db,&claimed)?==State::Claimed(ticket.id.clone()));
        assert!(c.claim_independent_compaction_review(&presence,&library,&unclaimed,&||true).is_err());
        assert!(c.record_independent_compaction_review(&presence,&library,draft(&chat,row.revision,2,&id()),true,&||true).is_err());
        c.abandon_independent_compaction_review(&presence,&unclaimed,true,&||true)?;
        let claim_id=ticket.id.clone();drop(ticket);
        c.retire_independent_compaction_claim_uncertain(&presence,&claimed,&claim_id,true,&||true)?;
        assert!(state(&c.db,&claimed)?==State::Uncertain(claim_id));
        // Ordinary legacy/imported row deletion remains unaffected while
        // detached compaction evidence for the other chat still exists.
        let legacy=id();c.import_legacy(&legacy,&body)?;
        let tx=c.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM chat_message WHERE chat_id=?",[&legacy])?;
        assert_eq!(tx.execute("DELETE FROM chat WHERE id=?",[&legacy])?,1);tx.commit()?;
        assert!(c.get(&legacy)?.is_none());
        assert_eq!(c.db.query_row("SELECT count(*) FROM independent_compaction_review_v1 WHERE chat_id=?",[&chat],|r|r.get::<_,usize>(0))?,2);
        Ok(())
    }
    #[test]
    fn independent_compaction_journal_one_use_uncertain_and_exact_admitted_owner_fact()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;let root=temp.path();
        let path=root.join("chats.sqlite3");let library=root.join("library");fs::create_dir(&library)?;
        let mut c=ChatCatalog::open(&path)?;let chat=id();
        let body=ChatBody{messages:vec![(true,"Original visible question".into()),(false,"Original visible response".into())],..ChatBody::default()};
        let row=c.insert_independent_at(&chat,&body,&root.join("chats"),&library,true)?;
        let presence=c.hold(&chat)?;let source=id();let input=draft(&chat,row.revision,2,&source);
        assert!(c.record_independent_compaction_review(&presence,&library,input.clone(),false,&||true).is_err());
        assert_eq!(c.db.query_row("SELECT count(*) FROM sqlite_schema WHERE name=?",[REVIEW_TABLE],|r|r.get::<_,usize>(0))?,0);
        assert!(c.record_independent_compaction_review(&presence,&library,input.clone(),true,&||false).is_err());
        let review=c.record_independent_compaction_review(&presence,&library,input.clone(),true,&||true)?;
        assert!(state(&c.db,&review)?==State::Reviewed);
        assert!(c.record_independent_compaction_review(&presence,&library,input,true,&||true).is_err());
        // Another review can exist while the first is merely reviewed, but
        // only one target can ever be durably claimed for the source epoch.
        let second=c.record_independent_compaction_review(&presence,&library,draft(&chat,row.revision,2,&source),true,&||true)?;
        assert!(c.claim_independent_compaction_review(&presence,&library,&review,&||false).is_err());
        let claim=c.claim_independent_compaction_review(&presence,&library,&review,&||true)?;
        assert!(state(&c.db,&review)?==State::Claimed(claim.id.clone()));
        assert!(c.claim_independent_compaction_review(&presence,&library,&review,&||true).is_err());
        assert!(c.claim_independent_compaction_review(&presence,&library,&second,&||true).is_err());
        // Process loss leaves Claimed, not Delivered. Explicit retirement
        // can only record uncertainty and cannot open a retry route.
        let lost=claim.id.clone();drop(claim);drop(presence);drop(c);
        let mut c=ChatCatalog::open(&path)?;let presence=c.hold(&chat)?;
        assert!(read(&c.db,&review.id)?==review&&state(&c.db,&review)?==State::Claimed(lost.clone()));
        assert!(c.retire_independent_compaction_claim_uncertain(&presence,&review,&lost,false,&||true).is_err());
        assert!(c.retire_independent_compaction_claim_uncertain(&presence,&review,&id(),true,&||true).is_err());
        c.retire_independent_compaction_claim_uncertain(&presence,&review,&lost,true,&||true)?;
        assert!(state(&c.db,&review)?==State::Uncertain(lost.clone()));
        assert!(c.retire_independent_compaction_claim_uncertain(&presence,&review,&lost,true,&||true).is_err());
        assert!(c.claim_independent_compaction_review(&presence,&library,&second,&||true).is_err());
        // Entirely different source identity for testing an admitted local
        // writer fact. A stale catalog cursor cannot initiate a new claim.
        let stale=c.record_independent_compaction_review(&presence,&library,draft(&chat,row.revision,2,&id()),true,&||true)?;
        let added=c.append_held(&presence,row.revision,2,"","",None,&[(true,"Next visible message".into())])?;
        assert!(c.claim_independent_compaction_review(&presence,&library,&stale,&||true).is_err());
        let valid=c.record_independent_compaction_review(&presence,&library,draft(&chat,added.revision,3,&id()),true,&||true)?;
        let claim=c.claim_independent_compaction_review(&presence,&library,&valid,&||true)?;
        let claim_id=claim.id.clone();
        // A genuine new message may have been persisted after admission.
        let appended=c.append_held(&presence,added.revision,3,"","",None,&[(false,"Later visible answer".into())])?;
        assert_eq!(appended.message_count,4);
        let wrong=Claim{review:claim.review.clone(),chat:claim.chat.clone(),id:claim.id.clone()};
        assert!(c.resolve_independent_compaction_claim(&presence,wrong,Resolution::Admitted{target_epoch:id(),first_turn:1,payload_sha256:valid.draft.handoff.clone()}).is_err());
        let wrong=Claim{review:claim.review.clone(),chat:claim.chat.clone(),id:claim.id.clone()};
        assert!(c.resolve_independent_compaction_claim(&presence,wrong,Resolution::Admitted{target_epoch:valid.draft.target_epoch.clone(),first_turn:2,payload_sha256:valid.draft.handoff.clone()}).is_err());
        let wrong=Claim{review:claim.review.clone(),chat:claim.chat.clone(),id:claim.id.clone()};
        assert!(c.resolve_independent_compaction_claim(&presence,wrong,Resolution::Admitted{target_epoch:valid.draft.target_epoch.clone(),first_turn:1,payload_sha256:"6".repeat(64)}).is_err());
        c.resolve_independent_compaction_claim(&presence,claim,Resolution::Admitted{target_epoch:valid.draft.target_epoch.clone(),first_turn:1,payload_sha256:valid.draft.handoff.clone()})?;
        assert!(state(&c.db,&valid)?==State::Admitted(claim_id));
        assert!(c.claim_independent_compaction_review(&presence,&library,&valid,&||true).is_err());
        // Existing normalized visible history is not rewritten by any
        // journal state, and a study-filed/legacy record is not eligible.
        assert_eq!(c.get(&chat)?.unwrap().body.messages[..2],body.messages[..]);
        assert_eq!(c.db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?,3);
        let legacy=id();let old=c.import_legacy(&legacy,&body)?;let p=c.hold(&legacy)?;
        assert!(c.record_independent_compaction_review(&p,&library,draft(&legacy,old.revision,2,&id()),true,&||true).is_err());
        Ok(())
    }
}
