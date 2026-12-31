//! UI recents, not research authority. Only UUIDs and an opaque library key are
//! persisted in private device settings; callers must resolve and validate each study.
use anyhow::{ensure,Context,Result};
use rusqlite::{params,Connection,OpenFlags,TransactionBehavior};
use sha2::{Digest,Sha256};
use std::{fs,path::{Path,PathBuf},time::Duration};
use uuid::Uuid;
use crate::prompt_attachments::{private_dir,regular};

fn root()->Result<PathBuf>{
    Ok(litshop_plugins::agent_profiles::default_registry_path()?.parent().context("device settings unavailable")?.join("study-recents"))
}
fn key(library:&Path)->Result<String>{
    Ok(format!("{:x}",Sha256::digest(fs::canonicalize(library)?.as_os_str().as_encoded_bytes())))
}
fn db(dir:&Path,create:bool)->Result<Option<Connection>> {
    if !create&&!dir.try_exists()?{return Ok(None);}
    let dir=private_dir(dir)?;
    let path=dir.join("recent.sqlite3");
    if regular(&path,false)?.is_none() {
        if !create{return Ok(None);}
        let mut options=fs::OpenOptions::new(); options.write(true).create_new(true);
        #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        match options.open(&path){Ok(f)=>f.sync_all()?,Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{regular(&path,true)?;},Err(e)=>return Err(e.into())}
    }
    for ext in ["-journal","-wal","-shm"]{let mut side=path.as_os_str().to_os_string();side.push(ext);regular(Path::new(&side),false)?;}
    let mut conn=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NO_MUTEX|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    conn.busy_timeout(Duration::from_millis(600))?;
    let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let app:i64=tx.pragma_query_value(None,"application_id",|r|r.get(0))?;
    if app==0 && create {
        ensure!(tx.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,u64>(0))?==0,"unrelated settings database");
        tx.execute_batch("CREATE TABLE recent(seq INTEGER PRIMARY KEY,library TEXT NOT NULL,study TEXT NOT NULL,UNIQUE(library,study)); PRAGMA application_id=1280528978; PRAGMA user_version=1;")?;
    }else{ensure!(app==1280528978 && tx.pragma_query_value(None,"user_version",|r|r.get::<_,u32>(0))?==1,"invalid recents database");}
    tx.commit()?;Ok(Some(conn))
}
fn record_at(dir:&Path,lib:&Path,id:&str)->Result<()> {
    ensure!(Uuid::parse_str(id)?.hyphenated().to_string()==id,"invalid study");
    let scope=key(lib)?;
    let mut db=db(dir,true)?.context("settings unavailable")?;
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM recent WHERE library=?1 AND study=?2",params![scope,id])?;
    tx.execute("INSERT INTO recent(library,study) VALUES(?1,?2)",params![scope,id])?;
    tx.execute("DELETE FROM recent WHERE library=?1 AND seq NOT IN (SELECT seq FROM recent WHERE library=?1 ORDER BY seq DESC LIMIT 16)",[&scope])?;
    tx.execute("DELETE FROM recent WHERE seq NOT IN (SELECT seq FROM recent ORDER BY seq DESC LIMIT 512)",[])?;
    tx.commit()?;Ok(())
}
fn read_at(dir:&Path,lib:&Path)->Result<Vec<String>>{
    let Some(db)=db(dir,false)? else{return Ok(Vec::new());};
    let mut q=db.prepare("SELECT study FROM recent WHERE library=?1 ORDER BY seq DESC LIMIT 16")?;
    let rows=q.query_map([key(lib)?],|r|r.get::<_,String>(0))?;
    let mut ids=vec![];
    for id in rows{let id=id?;if Uuid::parse_str(&id).is_ok_and(|v|v.hyphenated().to_string()==id){ids.push(id);}}
    Ok(ids)
}
pub fn record(lib:&Path,id:&str)->Result<()>{record_at(&root()?,lib,id)}
pub fn ids(lib:&Path)->Result<Vec<String>>{read_at(&root()?,lib)}

#[cfg(test)] mod tests{
    use super::*;
    #[test] fn reopened_recents_are_bounded_ordered_and_library_scoped()->Result<()> {
        let tmp=tempfile::tempdir()?;let dir=tmp.path().join("device");let a=tmp.path().join("library A");let b=tmp.path().join("library B");
        fs::create_dir(&a)?;fs::create_dir(&b)?;
        assert!(read_at(&dir,&a)?.is_empty());assert!(!dir.exists());
        let mut ids=vec![];for _ in 0..18{let id=Uuid::new_v4().to_string();record_at(&dir,&a,&id)?;ids.push(id);}
        record_at(&dir,&a,&ids[8])?;record_at(&dir,&b,&ids[1])?;
        let rows=read_at(&dir,&a)?;assert_eq!(rows.len(),16);assert_eq!(rows[0],ids[8]);assert_eq!(rows[1],ids[17]);
        assert_eq!(read_at(&dir,&b)?,vec![ids[1].clone()]);
        let db=db(&dir,false)?.unwrap();let scope:String=db.query_row("SELECT library FROM recent LIMIT 1",[],|r|r.get(0))?;
        assert_eq!(scope.len(),64);assert!(scope.bytes().all(|b|b.is_ascii_hexdigit()));Ok(())
    }
}
