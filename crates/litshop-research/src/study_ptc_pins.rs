//! Device-owned PTC selection. Separate from the Agent registry: changing this
//! database affects future snapshots, not running sessions or profile revisions.
use crate::{study_project::StudyProject, study_ptc::{PtcReview,PtcSnapshot}};
use anyhow::{ensure,Context,Result};
use rusqlite::{params,Connection,OpenFlags,TransactionBehavior};
use std::{collections::BTreeMap,fs,path::{Path,PathBuf},time::Duration};

const MAX_ROWS:i64=8192;
const MAX_PAIR:i64=16;
const MAX_FILE:u64=32*1024*1024;
const SCHEMA:&str="CREATE TABLE IF NOT EXISTS ptc_pin (
    project TEXT NOT NULL, project_root TEXT NOT NULL, library_root TEXT NOT NULL,
    workspace TEXT NOT NULL, profile TEXT NOT NULL, name TEXT NOT NULL, digest TEXT NOT NULL,
    PRIMARY KEY (project,project_root,library_root,workspace,profile,name)
) WITHOUT ROWID";
struct Binding<'a>{project:String,root:&'a str,library:&'a str,workspace:&'a str,profile:&'a str}
impl<'a> Binding<'a>{
    fn new(p:&'a StudyProject,profile:&'a str)->Result<Self>{
        p.revalidate()?;
        ensure!(!profile.is_empty() && profile.len()<=64 && profile.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_')),"invalid PTC profile");
        fn path(p:&Path)->Result<&str>{let s=p.to_str().context("PTC binding requires UTF-8 paths")?;ensure!(s.len()<=4096,"oversized PTC binding");Ok(s)}
        Ok(Self{project:p.snapshot()?.id,root:path(p.root())?,library:path(p.bound_library())?,workspace:path(p.workspace())?,profile})
    }
}
pub fn default_path()->Result<PathBuf>{
    Ok(litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("workspace-ptc-pins.sqlite3"))
}
fn check_file(path:&Path)->Result<bool>{
    let m=match fs::symlink_metadata(path){Ok(m)=>m,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(false),Err(e)=>return Err(e.into())};
    ensure!(m.file_type().is_file() && !m.is_symlink() && m.len()<=MAX_FILE,"invalid PTC trust database");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.nlink()==1 && m.mode()&0o077==0,"PTC trust database must be private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"PTC trust database is a reparse point");}
    Ok(true)
}
fn open(path:&Path,write:bool)->Result<Option<Connection>>{
    if !check_file(path)?{
        if !write{return Ok(None);}
        fs::create_dir_all(path.parent().context("PTC database directory unavailable")?)?;
        let mut opts=fs::OpenOptions::new();opts.create_new(true).write(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
        match opts.open(path){Ok(_)=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())};
        ensure!(check_file(path)?,"PTC trust database missing");
    }
    let mode=if write{OpenFlags::SQLITE_OPEN_READ_WRITE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    let db=Connection::open_with_flags(path,mode|OpenFlags::SQLITE_OPEN_NOFOLLOW|OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_millis(2000))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;
    if write{
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;")?;
        let page:i64=db.query_row("PRAGMA page_size",[],|r|r.get(0))?;
        ensure!((512..=65536).contains(&page),"invalid PTC database page size");
        db.pragma_update(None,"max_page_count",MAX_FILE as i64/page)?;
        db.execute(SCHEMA,[])?;
    }
    Ok(Some(db))
}
fn valid_hash(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
pub fn load(path:&Path,project:&StudyProject,profile:&str)->Result<BTreeMap<String,String>>{
    let b=Binding::new(project,profile)?;
    let Some(c)=open(path,false)? else{return Ok(BTreeMap::new())};
    let mut q=c.prepare("SELECT name,digest FROM ptc_pin WHERE project=?1 AND project_root=?2 AND library_root=?3 AND workspace=?4 AND profile=?5 ORDER BY name LIMIT 17")?;
    let mut rows=q.query(params![b.project,b.root,b.library,b.workspace,b.profile])?;
    let mut out=BTreeMap::new();
    while let Some(row)=rows.next()?{
        let name:String=row.get(0)?;let hash:String=row.get(1)?;
        ensure!(litshop_plugins::ptc_wire::is_name(&name)&&valid_hash(&hash)&&out.insert(name,hash).is_none()&&out.len()<=MAX_PAIR as usize,"invalid stored PTC pin");
    }
    project.revalidate()?;
    Ok(out)
}
/// Only host/owner callers may change trusted pins. Confirm exact current bytes
/// before saving the digest. A racing subsequent edit fails closed at launch.
pub fn set(path:&Path,project:&StudyProject,profile:&str,name:&str,digest:Option<&str>)->Result<()>{
    ensure!(litshop_plugins::ptc_wire::is_name(name),"invalid PTC identity");
    let b=Binding::new(project,profile)?;
    if let Some(hash)=digest{
        ensure!(valid_hash(hash),"invalid PTC digest");
        PtcReview::discover(project)?.approve(&BTreeMap::from([(name.to_owned(),hash.to_owned())]))?;
    }
    if digest.is_none()&&!check_file(path)?{return Ok(());}
    let mut db=open(path,true)?.context("PTC pin database missing")?;
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(hash)=digest{
        tx.execute("INSERT INTO ptc_pin(project,project_root,library_root,workspace,profile,name,digest) VALUES(?1,?2,?3,?4,?5,?6,?7)
                    ON CONFLICT DO UPDATE SET digest=excluded.digest",params![b.project,b.root,b.library,b.workspace,b.profile,name,hash])?;
        let total:i64=tx.query_row("SELECT COUNT(*) FROM ptc_pin",[],|r|r.get(0))?;
        let pair:i64=tx.query_row("SELECT COUNT(*) FROM ptc_pin WHERE project=?1 AND project_root=?2 AND library_root=?3 AND workspace=?4 AND profile=?5",
            params![b.project,b.root,b.library,b.workspace,b.profile],|r|r.get(0))?;
        ensure!(total<=MAX_ROWS && pair<=MAX_PAIR,"PTC pin store limit exceeded");
    }else{
        tx.execute("DELETE FROM ptc_pin WHERE project=?1 AND project_root=?2 AND library_root=?3 AND workspace=?4 AND profile=?5 AND name=?6",
            params![b.project,b.root,b.library,b.workspace,b.profile,name])?;
    }
    project.revalidate()?;
    tx.commit()?;Ok(())
}
/// Read the selected set exactly once, verify current recipe bytes, and produce
/// an immutable lease attachment. No further database reads in dispatch.
pub fn review(path:&Path,project:&StudyProject,profile:&str)->Result<Option<PtcSnapshot>>{
    let pins=load(path,project,profile)?;
    if pins.is_empty(){return Ok(None);}
    Ok(Some(PtcReview::discover(project)?.approve(&pins)?))
}
