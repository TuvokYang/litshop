//! Private, device-local attachment staging. SQLite stores bounded immutable
//! chunks and their cursor in one FULL rollback-journal transaction. The data
//! is never a .lit resource until the native writer commits the exact review.
//! A same-user hostile process remains outside the OS-private ACL boundary.
use crate::private_store::{create_private_base, validate_db_files, validate_local_filesystem, validate_private};
use crate::{hex, now, secret};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::{self, Read}, path::{Path, PathBuf}, time::Duration};

pub(crate) const STAGE_CHUNK_BYTES:usize=512*1024;
pub(crate) const MAX_STAGED_BYTES:u64=litshop_core::MAX_STAGED_ATTACHMENT_BYTES;
const TOTAL_QUOTA:u64=1024*1024*1024;
const CLIENT_QUOTA:u64=512*1024*1024;
const MAX_ACTIVE:u64=32;
const MAX_CLIENT_ACTIVE:u64=8;
const MAX_DB_BYTES:u64=1280*1024*1024;
const TTL:u64=24*3600;
const ROLLBACK_GRACE:u64=5;
const DB_NAME:&str="mcp-attachment-stages-v1.db";
const APPLICATION_ID:i64=0x4c495441;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct StageBinding{
    pub client_id:String,
    pub grant_id:String,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct StageSpec{
    pub operation_id:String,
    pub unit_id:String,
    pub expected_revision:u64,
    pub file_name:String,
    pub media_type:String,
    pub size:u64,
    pub sha256:String,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct StageStatus{
    pub stage_id:String,
    pub spec:StageSpec,
    pub core_operation_id:String,
    pub category:String,
    pub received:u64,
    pub ready:bool,
    pub expires_at:u64,
}
#[derive(Clone)]
pub(crate) struct StageStore{
    base:PathBuf,
    path:PathBuf,
    namespace:String,
}
fn digest(bytes:&[u8])->String{hex(&Sha256::digest(bytes))}
fn lower_hex(s:&str,n:usize)->bool{s.len()==n&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn canonical_uuid(s:&str)->bool{
    s.len()==36&&s.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_digit()||(b'a'..=b'f').contains(&b)})
}
fn token(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))}
fn validate_binding(b:&StageBinding)->Result<()>{ensure!(token(&b.client_id)&&token(&b.grant_id),"invalid staging authorization binding");Ok(())}
fn validate_id(s:&str)->Result<()>{ensure!(s.len()==43&&token(s),"invalid stage ID");Ok(())}
fn validate_spec(s:&StageSpec)->Result<()>{
    ensure!(canonical_uuid(&s.operation_id)&&canonical_uuid(&s.unit_id)&&s.expected_revision>0,"invalid stage operation or target");
    ensure!(s.size>0&&s.size<=MAX_STAGED_BYTES&&lower_hex(&s.sha256,64),"invalid staged size or SHA-256");
    ensure!(s.media_type==litshop_core::original_attachment_media_type(&s.file_name)?,"staged media type must match original attachment name");
    Ok(())
}
fn core_operation(ns:&str,b:&StageBinding,op:&str)->String{
    let mut h=Sha256::new();
    h.update(b"lit-mcp-staged-attachment-v1\0");h.update(ns);h.update(b"\0");
    h.update(b.client_id.as_bytes());h.update(b"\0");h.update(b.grant_id.as_bytes());h.update(b"\0");h.update(op.as_bytes());
    let mut a=[0u8;16];a.copy_from_slice(&h.finalize()[..16]);a[6]=(a[6]&15)|128;a[8]=(a[8]&63)|128;
    let t=hex(&a);format!("{}-{}-{}-{}-{}",&t[..8],&t[8..12],&t[12..16],&t[16..20],&t[20..])
}
fn check_disk(path:&Path)->Result<()>{
    // The dedicated store is rollback-journal mode: database and any active
    // journal each have a hard physical upper bound, without a pinned WAL
    // snapshot growing without limit while an approval is pending.
    validate_db_files(path)?;
    ensure!(fs::metadata(path)?.len()<=MAX_DB_BYTES,"staging database exceeds physical budget");
    for suffix in ["-journal","-wal","-shm"] {
        let mut x=path.as_os_str().to_os_string();x.push(suffix);
        match fs::symlink_metadata(PathBuf::from(x)){
            Ok(m)=>ensure!(suffix=="-journal"&&m.len()<=MAX_DB_BYTES+32*1024*1024,"unexpected or oversized staging sidecar"),
            Err(e)if e.kind()==io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
    }
    Ok(())
}
impl StageStore{
    /// Base is the already trusted authorization-store directory, never a
    /// client-supplied path. All issuer/library namespaces share the device
    /// quota. Namespace is the authorization DB's opaque SHA-256 filename stem.
    pub(crate) fn open(base:&Path,namespace:&str)->Result<Self>{
        ensure!(base.is_absolute()&&lower_hex(namespace,64),"invalid staging location or namespace");
        create_private_base(base)?;
        let base=fs::canonicalize(base)?;validate_private(&base,true)?;validate_local_filesystem(&base)?;
        let path=base.join(DB_NAME);
        let mut options=fs::OpenOptions::new();options.create_new(true).write(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        match options.open(&path){
            Ok(f)=>{f.sync_all()?;#[cfg(unix)] fs::File::open(&base)?.sync_all()?;},
            Err(e)if e.kind()==io::ErrorKind::AlreadyExists=>{},
            Err(e)=>return Err(e.into()),
        }
        let store=Self{base,path,namespace:namespace.into()};
        let mut conn=store.connect_unchecked()?;
        // SQLite can enable incremental vacuum only before the first table.
        // On a populated v1 DB this is a no-op (no full VACUUM is performed).
        conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL")?;
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app:i64=tx.query_row("PRAGMA application_id",[],|r|r.get(0))?;
        let version:i64=tx.query_row("PRAGMA user_version",[],|r|r.get(0))?;
        if app==0&&version==0{
            let tables:u64=tx.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table'",[],|r|r.get(0))?;
            ensure!(tables==0,"unrecognized staging database");
            tx.execute_batch(&format!("PRAGMA application_id={APPLICATION_ID};PRAGMA user_version=1;
                CREATE TABLE stage_clock(id INTEGER PRIMARY KEY CHECK(id=1), last_seen INTEGER NOT NULL CHECK(last_seen>=0));
                INSERT INTO stage_clock(id,last_seen) VALUES(1,0);
                CREATE TABLE stages(
                    stage_id TEXT PRIMARY KEY CHECK(length(stage_id)=43),
                    namespace TEXT NOT NULL CHECK(length(namespace)=64),
                    client TEXT NOT NULL CHECK(length(client) BETWEEN 1 AND 128),
                    grant_key TEXT NOT NULL CHECK(length(grant_key) BETWEEN 1 AND 128),
                    operation TEXT NOT NULL CHECK(length(operation)=36),
                    spec TEXT NOT NULL CHECK(length(spec)<=2048),
                    size INTEGER NOT NULL CHECK(size BETWEEN 1 AND {MAX_STAGED_BYTES}),
                    received INTEGER NOT NULL CHECK(received BETWEEN 0 AND size),
                    ready INTEGER NOT NULL CHECK(ready IN(0,1) AND (ready=0 OR received=size)),
                    expires INTEGER NOT NULL CHECK(expires>0),
                    UNIQUE(namespace,client,grant_key,operation));
                CREATE INDEX stage_expiry ON stages(expires);
                CREATE TABLE chunks(
                    stage_id TEXT NOT NULL REFERENCES stages(stage_id) ON DELETE CASCADE,
                    offset INTEGER NOT NULL CHECK(offset>=0 AND offset%{STAGE_CHUNK_BYTES}=0),
                    sha TEXT NOT NULL CHECK(length(sha)=64),
                    data BLOB NOT NULL CHECK(length(data) BETWEEN 1 AND {STAGE_CHUNK_BYTES}),
                    PRIMARY KEY(stage_id,offset));"))?;
        }else{ensure!(app==APPLICATION_ID&&version==1,"unsupported staging database schema");}
        let removed=sweep(&tx,now())?;
        verify_quota(&tx)?;
        tx.commit()?;
        if removed>0{conn.execute_batch("PRAGMA incremental_vacuum(4096)")?;}
        check_disk(&store.path)?;
        #[cfg(unix)] fs::File::open(&store.base)?.sync_all()?;
        Ok(store)
    }
    fn connect_unchecked(&self)->Result<Connection>{
        validate_private(&self.base,true)?;validate_local_filesystem(&self.base)?;check_disk(&self.path)?;
        let conn=Connection::open_with_flags(&self.path,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        let journal:String=conn.query_row("PRAGMA journal_mode",[],|r|r.get(0))?;
        ensure!(journal.eq_ignore_ascii_case("delete"),"staging store requires bounded rollback journal");
        conn.execute_batch("PRAGMA synchronous=FULL;PRAGMA foreign_keys=ON;PRAGMA secure_delete=ON;PRAGMA temp_store=MEMORY;PRAGMA trusted_schema=OFF;")?;
        let sync:i64=conn.query_row("PRAGMA synchronous",[],|r|r.get(0))?;
        let fk:i64=conn.query_row("PRAGMA foreign_keys",[],|r|r.get(0))?;
        ensure!(sync==2&&fk==1,"staging durability or integrity settings unavailable");
        let page:u64=conn.query_row("PRAGMA page_size",[],|r|r.get(0))?;
        ensure!((512..=65536).contains(&page)&&page.is_power_of_two(),"invalid staging page size");
        let max=MAX_DB_BYTES/page;
        let count:u64=conn.query_row(&format!("PRAGMA max_page_count={max}"),[],|r|r.get(0))?;
        ensure!(count<=max,"staging database cannot enforce physical limit");
        check_disk(&self.path)?;
        Ok(conn)
    }
    fn connect(&self)->Result<Connection>{
        let conn=self.connect_unchecked()?;
        let app:i64=conn.query_row("PRAGMA application_id",[],|r|r.get(0))?;
        let version:i64=conn.query_row("PRAGMA user_version",[],|r|r.get(0))?;
        ensure!(app==APPLICATION_ID&&version==1,"staging database changed");
        Ok(conn)
    }
    fn write<T>(&self,f:impl FnOnce(&Transaction<'_>)->Result<T>)->Result<T>{
        let mut conn=self.connect()?;
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        sweep(&tx,now())?;verify_quota(&tx)?;
        // Preserve clock/expiry cleanup even for a failed request while
        // rolling the request's write set back atomically.
        tx.execute_batch("SAVEPOINT stage_request")?;
        match f(&tx){
            Ok(result)=>{tx.execute_batch("RELEASE stage_request")?;tx.commit()?;check_disk(&self.path)?;Ok(result)}
            Err(e)=>{tx.execute_batch("ROLLBACK TO stage_request; RELEASE stage_request")?;tx.commit()?;Err(e)}
        }
    }
    pub(crate) fn begin(&self,b:&StageBinding,spec:&StageSpec)->Result<StageStatus>{
        validate_binding(b)?;validate_spec(spec)?;
        self.write(|tx|{
            let prior:Option<String>=tx.query_row("SELECT stage_id FROM stages WHERE namespace=?1 AND client=?2 AND grant_key=?3 AND operation=?4",params![self.namespace,b.client_id,b.grant_id,spec.operation_id],|r|r.get(0)).optional()?;
            if let Some(id)=prior{
                let existing=self.lookup(tx,b,&id)?;
                ensure!(&existing.spec==spec,"stage operation ID conflicts with immutable request");
                return Ok(existing)
            }
            let(total,count):(u64,u64)=tx.query_row("SELECT coalesce(sum(size),0),count(*) FROM stages",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let(client_size,client_count):(u64,u64)=tx.query_row("SELECT coalesce(sum(size),0),count(*) FROM stages WHERE client=?1",[&b.client_id],|r|Ok((r.get(0)?,r.get(1)?)))?;
            ensure!(total.checked_add(spec.size).is_some_and(|s|s<=TOTAL_QUOTA)&&count<MAX_ACTIVE,"device attachment staging quota exceeded");
            ensure!(client_size.checked_add(spec.size).is_some_and(|s|s<=CLIENT_QUOTA)&&client_count<MAX_CLIENT_ACTIVE,"client attachment staging quota exceeded");
            let clock=last_seen(tx)?;
            let expires=clock.checked_add(TTL).context("staging expiry overflow")?;
            let id=secret();
            tx.execute("INSERT INTO stages(stage_id,namespace,client,grant_key,operation,spec,size,received,ready,expires) VALUES(?1,?2,?3,?4,?5,?6,?7,0,0,?8)",
                params![id,self.namespace,b.client_id,b.grant_id,spec.operation_id,serde_json::to_string(spec)?,spec.size,expires])?;
            self.lookup(tx,b,&id)
        })
    }
    /// Reacquire only the exact existing stage for an operation retry, without
    /// reserving storage. The caller still rechecks live scoped membership.
    pub(crate) fn resume_existing(&self,b:&StageBinding,spec:&StageSpec)->Result<Option<StageStatus>>{
        validate_binding(b)?;validate_spec(spec)?;
        self.write(|tx|{
            let prior:Option<String>=tx.query_row("SELECT stage_id FROM stages WHERE namespace=?1 AND client=?2 AND grant_key=?3 AND operation=?4",params![self.namespace,b.client_id,b.grant_id,spec.operation_id],|r|r.get(0)).optional()?;
            let Some(id)=prior else{return Ok(None)};
            let old=self.lookup(tx,b,&id)?;
            ensure!(&old.spec==spec,"stage operation ID conflicts with immutable request");
            Ok(Some(old))
        })
    }
    pub(crate) fn status(&self,b:&StageBinding,id:&str)->Result<StageStatus>{
        validate_binding(b)?;validate_id(id)?;
        self.write(|tx|self.lookup(tx,b,id))
    }
    pub(crate) fn append(&self,b:&StageBinding,id:&str,offset:u64,bytes:&[u8],chunk_sha:&str)->Result<StageStatus>{
        validate_binding(b)?;validate_id(id)?;
        ensure!(!bytes.is_empty()&&bytes.len()<=STAGE_CHUNK_BYTES&&lower_hex(chunk_sha,64)&&digest(bytes)==chunk_sha,"invalid staged chunk or SHA-256");
        self.write(|tx|{
            let status=self.lookup(tx,b,id)?;
            let len=chunk_len(status.spec.size,offset)?;
            ensure!(bytes.len()==len,"staged chunk has wrong exact length");
            ensure!(offset<=status.received,"staged upload is sequential; resume at received offset");
            if offset<status.received{
                let old=read_chunk(tx,id,offset,len)?;
                ensure!(old==bytes,"staged chunk retry conflicts");
                return Ok(status)
            }
            ensure!(!status.ready,"stage is already ready");
            tx.execute("INSERT INTO chunks(stage_id,offset,sha,data) VALUES(?1,?2,?3,?4)",params![id,offset,chunk_sha,bytes])?;
            let received=offset+len as u64;
            let updated=tx.execute("UPDATE stages SET received=?1 WHERE stage_id=?2 AND received=?3 AND ready=0",params![received,id,offset])?;
            ensure!(updated==1,"staged cursor changed");
            stage_checkpoint("chunk_before_commit")?;
            self.lookup(tx,b,id)
        })
    }
    pub(crate) fn finalize(&self,b:&StageBinding,id:&str)->Result<StageStatus>{
        validate_binding(b)?;validate_id(id)?;
        self.write(|tx|{
            let status=self.lookup(tx,b,id)?;
            ensure!(status.received==status.spec.size,"staged upload incomplete");
            verify_full(tx,&status)?;
            if !status.ready{
                let n=tx.execute("UPDATE stages SET ready=1 WHERE stage_id=?1 AND received=size AND ready=0",[id])?;
                ensure!(n==1,"staged finalization changed");
                stage_checkpoint("finalize_before_commit")?;
            }
            self.lookup(tx,b,id)
        })
    }
    /// Native reviewed commit gets an owned read snapshot. It does not keep a
    /// SQLite reader open while awaiting native confirmation. The snapshot
    /// is time/identity-bound, verifies all bounded chunks and the final digest
    /// as they are copied into Core; Core then verifies again before rename.
    pub(crate) fn verified_reader(&self,b:&StageBinding,review:&StageStatus)->Result<StageReader>{
        validate_binding(b)?;validate_id(&review.stage_id)?;
        let conn=self.connect()?;
        conn.execute_batch("BEGIN DEFERRED")?;
        let clock=last_seen(&conn)?;
        let actual=now();
        ensure!(actual.saturating_add(ROLLBACK_GRACE)>=clock,"staging clock moved backwards");
        let current=self.lookup(&conn,b,&review.stage_id)?;
        ensure!(current==*review&&current.ready&&actual.max(clock)<current.expires_at,"staged review expired or differs");
        let count:u64=conn.query_row("SELECT count(*) FROM chunks WHERE stage_id=?1",[&current.stage_id],|r|r.get(0))?;
        ensure!(count==current.spec.size.div_ceil(STAGE_CHUNK_BYTES as u64),"staged chunk count differs");
        Ok(StageReader{conn,status:current,offset:0,chunk:Vec::new(),position:0,hash:Sha256::new(),failed:false})
    }
    pub(crate) fn discard(&self,b:&StageBinding,id:&str)->Result<()>{
        validate_binding(b)?;validate_id(id)?;
        self.write(|tx|{
            self.lookup(tx,b,id)?;
            tx.execute("DELETE FROM stages WHERE stage_id=?1 AND namespace=?2 AND client=?3 AND grant_key=?4",params![id,self.namespace,b.client_id,b.grant_id])?;
            Ok(())
        })
    }
    /// Trusted internal expiry can remove stages even after revocation.
    pub(crate) fn cleanup(&self)->Result<usize>{
        let mut conn=self.connect()?;
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed=sweep(&tx,now())?;
        verify_quota(&tx)?;tx.commit()?;
        // Bounded physical reclaim; unvacuumed private freelist pages are
        // securely zeroed and available for reuse. Never full-VACUUM copies.
        conn.execute_batch("PRAGMA incremental_vacuum(4096)")?;
        check_disk(&self.path)?;
        Ok(removed)
    }
    fn lookup(&self,conn:&Connection,b:&StageBinding,id:&str)->Result<StageStatus>{
        let raw:Option<(String,u64,u64,bool,u64,String)>=conn.query_row(
            "SELECT spec,size,received,ready,expires,operation FROM stages WHERE stage_id=?1 AND namespace=?2 AND client=?3 AND grant_key=?4 AND length(spec)<=2048",
            params![id,self.namespace,b.client_id,b.grant_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        let(raw,size,received,ready,expires,op)=raw.context("stage not found or expired")?;
        let spec:StageSpec=serde_json::from_str(&raw)?;validate_spec(&spec)?;
        ensure!(spec.size==size&&spec.operation_id==op&&received<=size&&(!ready||received==size)&&expires>last_seen(conn)?,"staged metadata differs or expired");
        ensure!(received==size||received%(STAGE_CHUNK_BYTES as u64)==0,"staged cursor is not canonical");
        let core_operation_id=core_operation(&self.namespace,b,&spec.operation_id);
        Ok(StageStatus{stage_id:id.into(),spec,core_operation_id,category:"original".into(),received,ready,expires_at:expires})
    }
}
fn last_seen(conn:&Connection)->Result<u64>{Ok(conn.query_row("SELECT last_seen FROM stage_clock WHERE id=1",[],|r|r.get(0))?)}
fn sweep(tx:&Transaction<'_>,wall:u64)->Result<usize>{
    let last=last_seen(tx)?;
    // Absolute deadline, never extended by retries. A substantial backwards
    // wall-clock change invalidates all uncommitted stages rather than letting
    // expired storage or authorization linger indefinitely. Already committed
    // literature units are entirely outside this database.
    let(removed,next)=if wall.saturating_add(ROLLBACK_GRACE)<last{
        (tx.execute("DELETE FROM stages",[])?,wall)
    }else{
        let next=wall.max(last);(tx.execute("DELETE FROM stages WHERE expires<=?1",[next])?,next)
    };
    tx.execute("UPDATE stage_clock SET last_seen=?1 WHERE id=1",[next])?;
    Ok(removed)
}
fn verify_quota(conn:&Connection)->Result<()>{
    let(total,count):(u64,u64)=conn.query_row("SELECT coalesce(sum(size),0),count(*) FROM stages",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    ensure!(total<=TOTAL_QUOTA&&count<=MAX_ACTIVE,"staging device quota integrity violated");
    let over:u64=conn.query_row("SELECT count(*) FROM (SELECT client FROM stages GROUP BY client HAVING sum(size)>?1 OR count(*)>?2)",params![CLIENT_QUOTA,MAX_CLIENT_ACTIVE],|r|r.get(0))?;
    ensure!(over==0,"staging client quota integrity violated");
    Ok(())
}
fn chunk_len(size:u64,offset:u64)->Result<usize>{
    ensure!(offset<size&&offset%(STAGE_CHUNK_BYTES as u64)==0,"invalid staged offset");
    Ok((size-offset).min(STAGE_CHUNK_BYTES as u64) as usize)
}
fn read_chunk(conn:&Connection,id:&str,offset:u64,len:usize)->Result<Vec<u8>>{
    let(sha,data):(String,Vec<u8>)=conn.query_row("SELECT sha,data FROM chunks WHERE stage_id=?1 AND offset=?2 AND length(data)=?3",
        params![id,offset,len],|r|Ok((r.get(0)?,r.get(1)?)))?;
    ensure!(data.len()==len&&lower_hex(&sha,64)&&digest(&data)==sha,"staged chunk data integrity failed");
    Ok(data)
}
fn verify_full(conn:&Connection,status:&StageStatus)->Result<()>{
    let count:u64=conn.query_row("SELECT count(*) FROM chunks WHERE stage_id=?1",[&status.stage_id],|r|r.get(0))?;
    ensure!(count==status.spec.size.div_ceil(STAGE_CHUNK_BYTES as u64),"staged chunk count differs");
    let mut sha=Sha256::new();let mut off=0;
    while off<status.spec.size{
        let len=chunk_len(status.spec.size,off)?;
        let bytes=read_chunk(conn,&status.stage_id,off,len)?;
        sha.update(&bytes);off+=len as u64;
    }
    ensure!(hex(&sha.finalize())==status.spec.sha256,"staged complete SHA-256 differs");
    Ok(())
}
pub(crate) struct StageReader{
    conn:Connection,
    status:StageStatus,
    offset:u64,
    chunk:Vec<u8>,
    position:usize,
    hash:Sha256,
    failed:bool,
}
impl Read for StageReader{
    fn read(&mut self,out:&mut[u8])->io::Result<usize>{
        if self.failed{return Err(io::Error::new(io::ErrorKind::InvalidData,"staged stream failed integrity verification"))}
        if out.is_empty(){return Ok(0)}
        if self.position==self.chunk.len(){
            if self.offset==self.status.spec.size{return Ok(0)}
            let next=(||->Result<Vec<u8>>{
                let len=chunk_len(self.status.spec.size,self.offset)?;
                let data=read_chunk(&self.conn,&self.status.stage_id,self.offset,len)?;
                self.hash.update(&data);self.offset+=len as u64;
                if self.offset==self.status.spec.size{
                    ensure!(hex(&self.hash.clone().finalize())==self.status.spec.sha256,"staged full digest changed");
                }
                Ok(data)
            })();
            match next{
                Ok(data)=>{self.chunk=data;self.position=0;},
                Err(_)=>{self.failed=true;return Err(io::Error::new(io::ErrorKind::InvalidData,"staged stream failed integrity verification"));},
            }
        }
        let n=out.len().min(self.chunk.len()-self.position);
        out[..n].copy_from_slice(&self.chunk[self.position..self.position+n]);self.position+=n;
        Ok(n)
    }
}
#[cfg(not(test))]
fn stage_checkpoint(_: &str)->Result<()>{Ok(())}
#[cfg(test)]
fn stage_checkpoint(at:&str)->Result<()>{
    if std::env::var("LIT_TEST_STAGE_POINT").ok().as_deref()==Some(at){
        let ready=std::env::var("LIT_TEST_STAGE_READY")?;
        let f=fs::OpenOptions::new().create_new(true).write(true).open(ready)?;f.sync_all()?;
        loop{std::thread::sleep(Duration::from_secs(1));}
    }
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{process::{Command,Stdio},time::Instant};
    const NS:&str="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OP:&str="00000000-1111-4222-8333-444444444444";
    const UNIT:&str="11111111-2222-4333-8444-555555555555";
    fn binding(client:&str,grant:&str)->StageBinding{StageBinding{client_id:client.into(),grant_id:grant.into()}}
    fn own()->StageBinding{binding("owned-client","approved-family")}
    fn spec(bytes:&[u8])->StageSpec{
        StageSpec{operation_id:OP.into(),unit_id:UNIT.into(),expected_revision:1,file_name:"original.pdf".into(),
            media_type:litshop_core::original_attachment_media_type("original.pdf").unwrap(),size:bytes.len() as u64,sha256:digest(bytes)}
    }
    fn fill(store:&StageStore,b:&StageBinding,s:&StageStatus,bytes:&[u8])->Result<StageStatus>{
        let mut cursor=s.clone();
        for(off,chunk)in bytes.chunks(STAGE_CHUNK_BYTES).enumerate(){
            cursor=store.append(b,&s.stage_id,(off*STAGE_CHUNK_BYTES) as u64,chunk,&digest(chunk))?;
        }
        Ok(cursor)
    }
    fn test_bytes()->Vec<u8>{(0..(2*STAGE_CHUNK_BYTES+913)).map(|i|((i*17+i/256)%251) as u8).collect()}
    #[test]
    fn stage_scope_integrity_and_exact_retry()->Result<()>{
        let td=tempfile::tempdir()?;let base=td.path().join("private");let store=StageStore::open(&base,NS)?;
        let data=test_bytes();let b=own();let s=store.begin(&b,&spec(&data))?;
        assert_eq!(s.received,0);assert!(!s.ready);assert_eq!(s.category,"original");
        assert!(canonical_uuid(&s.core_operation_id));assert_ne!(s.core_operation_id,s.spec.operation_id);
        assert_eq!(store.begin(&b,&s.spec)?,s);
        assert_eq!(store.resume_existing(&b,&s.spec)?,Some(s.clone()));
        assert_eq!(store.resume_existing(&binding("other-client","family"),&s.spec)?,None);
        let mut changed=s.spec.clone();changed.file_name="another.pdf".into();assert!(store.begin(&b,&changed).is_err());assert!(store.resume_existing(&b,&changed).is_err());
        changed=s.spec.clone();changed.media_type="text/plain".into();assert!(store.begin(&b,&changed).is_err());
        let mut wrongfile=s.spec.clone();wrongfile.file_name="../outside".into();assert!(store.begin(&b,&wrongfile).is_err());
        let other=binding("other-client","approved-family");assert!(store.status(&other,&s.stage_id).is_err());
        let wrong_grant=binding("owned-client","different-family");
        assert!(store.append(&wrong_grant,&s.stage_id,0,&data[..STAGE_CHUNK_BYTES],&digest(&data[..STAGE_CHUNK_BYTES])).is_err());
        assert!(store.discard(&other,&s.stage_id).is_err());
        assert!(store.status(&b,"../../outside").is_err());
        let other_ns=StageStore::open(&base,&"b".repeat(64))?;assert!(other_ns.status(&b,&s.stage_id).is_err());
        let first=&data[..STAGE_CHUNK_BYTES];let not_first=&data[STAGE_CHUNK_BYTES..2*STAGE_CHUNK_BYTES];
        assert!(store.finalize(&b,&s.stage_id).is_err());
        assert!(store.verified_reader(&b,&s).is_err());
        assert!(store.append(&b,&s.stage_id,STAGE_CHUNK_BYTES as u64,not_first,&digest(not_first)).is_err());
        assert!(store.append(&b,&s.stage_id,0,&first[..17],&digest(&first[..17])).is_err());
        assert!(store.append(&b,&s.stage_id,0,first,&"0".repeat(64)).is_err());
        let one=store.append(&b,&s.stage_id,0,first,&digest(first))?;
        assert_eq!(one.received,STAGE_CHUNK_BYTES as u64);
        assert_eq!(store.append(&b,&s.stage_id,0,first,&digest(first))?,one);
        assert!(store.append(&b,&s.stage_id,0,not_first,&digest(not_first)).is_err());
        drop(store);
        let store=StageStore::open(&base,NS)?;
        assert_eq!(store.status(&b,&s.stage_id)?,one);
        let all=fill(&store,&b,&s,&data)?;assert_eq!(all.received,data.len() as u64);assert!(!all.ready);
        let ready=store.finalize(&b,&s.stage_id)?;assert!(ready.ready);
        assert_eq!(store.finalize(&b,&s.stage_id)?,ready);
        assert_eq!(store.append(&b,&s.stage_id,0,first,&digest(first))?,ready);
        let mut altered=ready.clone();altered.spec.sha256="0".repeat(64);
        assert!(store.verified_reader(&b,&altered).is_err());
        let mut restored=Vec::new();
        {let mut reader=store.verified_reader(&b,&ready)?;reader.read_to_end(&mut restored)?;}
        assert_eq!(restored,data);store.discard(&b,&s.stage_id)?;
        assert!(store.status(&b,&s.stage_id).is_err());Ok(())
    }
    #[test]
    fn stage_full_digest_reserved_quota_expiry_and_clock_rollback()->Result<()>{
        let td=tempfile::tempdir()?;let store=StageStore::open(&td.path().join("private"),NS)?;
        let b=own();let mut wrong=spec(b"actual");wrong.sha256="0".repeat(64);
        let s=store.begin(&b,&wrong)?;
        fill(&store,&b,&s,b"actual")?;
        assert!(store.finalize(&b,&s.stage_id).is_err());assert!(!store.status(&b,&s.stage_id)?.ready);
        store.discard(&b,&s.stage_id)?;
        let mut huge=spec(b"x");huge.size=MAX_STAGED_BYTES;
        let one=store.begin(&b,&huge)?;
        let mut different=huge.clone();different.operation_id="00000000-1111-4222-8333-444444444445".into();
        assert!(store.begin(&b,&different).is_err());
        let other=binding("another-client","family-2");let two=store.begin(&other,&huge)?;
        let third=binding("third-client","family-3");assert!(store.begin(&third,&spec(b"third")).is_err());
        assert!(store.status(&other,&one.stage_id).is_err());
        {let c=store.connect()?;c.execute("UPDATE stages SET expires=?1 WHERE stage_id=?2",params![now()-1,two.stage_id])?;}
        assert_eq!(store.cleanup()?,1);assert!(store.status(&other,&two.stage_id).is_err());
        assert!(store.begin(&third,&spec(b"third")).is_ok());
        {let c=store.connect()?;c.execute("UPDATE stage_clock SET last_seen=?1 WHERE id=1",[now()+3600])?;}
        assert!(store.status(&b,&one.stage_id).is_err());
        assert_eq!(store.connect()?.query_row("SELECT count(*) FROM stages",[],|r|r.get::<_,u64>(0))?,0);
        Ok(())
    }
    #[test]
    fn concurrent_same_chunk_is_idempotent_and_tamper_detected()->Result<()>{
        let td=tempfile::tempdir()?;let store=StageStore::open(&td.path().join("private"),NS)?;
        let b=own();let data=test_bytes();let s=store.begin(&b,&spec(&data))?;
        let first=data[..STAGE_CHUNK_BYTES].to_vec();let gate=std::sync::Arc::new(std::sync::Barrier::new(2));
        let calls=(0..2).map(|_|{
            let f=first.clone();let gate=gate.clone();let b=b.clone();let st=store.clone();let sid=s.stage_id.clone();
            std::thread::spawn(move||{gate.wait();st.append(&b,&sid,0,&f,&digest(&f))})
        }).collect::<Vec<_>>();
        for t in calls{assert_eq!(t.join().unwrap()?.received,STAGE_CHUNK_BYTES as u64);}
        fill(&store,&b,&s,&data)?;
        let ready=store.finalize(&b,&s.stage_id)?;
        {let c=store.connect()?;let bad=vec![0u8;STAGE_CHUNK_BYTES];
            // Even an attacker who modifies both chunk bytes and the per-chunk
            // digest cannot satisfy the independently reviewed complete SHA.
            c.execute("UPDATE chunks SET data=?1,sha=?2 WHERE stage_id=?3 AND offset=0",params![bad,digest(&bad),s.stage_id])?;}
        assert!(store.finalize(&b,&s.stage_id).is_err());
        let mut reader=store.verified_reader(&b,&ready)?;let mut out=Vec::new();
        assert!(reader.read_to_end(&mut out).is_err());drop(reader);Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn unsafe_private_store_links_and_permissions_fail_closed()->Result<()>{
        use std::os::unix::fs::{symlink,PermissionsExt};
        let td=tempfile::tempdir()?;let base=td.path().join("private");let store=StageStore::open(&base,NS)?;
        let old=base.join("outside-test");fs::hard_link(&store.path,&old)?;
        assert!(store.status(&own(),&"A".repeat(43)).is_err());fs::remove_file(&old)?;
        fs::set_permissions(&store.path,fs::Permissions::from_mode(0o644))?;
        assert!(StageStore::open(&base,NS).is_err());
        fs::set_permissions(&store.path,fs::Permissions::from_mode(0o600))?;
        symlink(&store.path,base.join(format!("{DB_NAME}-journal")))?;
        assert!(StageStore::open(&base,NS).is_err());Ok(())
    }
    #[test]
    fn stage_crash_child()->Result<()>{
        let Ok(base)=std::env::var("LIT_TEST_STAGE_BASE")else{return Ok(())};
        let id=std::env::var("LIT_TEST_STAGE_ID")?;let store=StageStore::open(Path::new(&base),NS)?;
        let data=test_bytes();let b=own();
        match std::env::var("LIT_TEST_STAGE_POINT")?.as_str(){
            "chunk_before_commit"=>{let f=&data[..STAGE_CHUNK_BYTES];store.append(&b,&id,0,f,&digest(f))?;},
            "finalize_before_commit"=>{store.finalize(&b,&id)?;},
            _=>bail!("unexpected crash phase"),
        }
        bail!("stage checkpoint not reached")
    }
    #[test]
    fn real_process_kill_preserves_cursor_and_ready_atomicity()->Result<()>{
        let td=tempfile::tempdir()?;let base=td.path().join("private");
        let store=StageStore::open(&base,NS)?;let b=own();let data=test_bytes();let s=store.begin(&b,&spec(&data))?;
        for phase in ["chunk_before_commit","finalize_before_commit"]{
            let ready=td.path().join(phase);
            let mut child=Command::new(std::env::current_exe()?).args(["--exact","staged_upload::tests::stage_crash_child","--nocapture"])
                .env("LIT_TEST_STAGE_BASE",&base).env("LIT_TEST_STAGE_ID",&s.stage_id)
                .env("LIT_TEST_STAGE_POINT",phase).env("LIT_TEST_STAGE_READY",&ready)
                .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            let start=Instant::now();
            while !ready.exists(){
                if let Some(status)=child.try_wait()?{bail!("child exited before checkpoint: {status}")}
                if start.elapsed()>Duration::from_secs(30){let _=child.kill();let _=child.wait();bail!("stage kill checkpoint timeout")}
                std::thread::sleep(Duration::from_millis(10));
            }
            child.kill()?;child.wait()?;
            let reopened=StageStore::open(&base,NS)?;
            let resumed=reopened.status(&b,&s.stage_id)?;
            assert!(!resumed.ready);
            if phase=="chunk_before_commit"{assert_eq!(resumed.received,0);fill(&reopened,&b,&s,&data)?;}
            else{assert_eq!(resumed.received,data.len() as u64);}
        }
        let ready=store.finalize(&b,&s.stage_id)?;
        let mut out=Vec::new();store.verified_reader(&b,&ready)?.read_to_end(&mut out)?;assert_eq!(out,data);
        Ok(())
    }
}
