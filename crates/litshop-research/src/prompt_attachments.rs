//! Immutable device-local bytes expressly selected or pasted by the owner.
//! No source path is stored or exported. One SQLite database belongs to one
//! stable conversation UUID; each payload and metadata are committed together.
//! Draft removal never removes an attempted/sent payload or its history.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::{Path,PathBuf}, time::Duration};
use uuid::Uuid;
use litshop_plugins::execution_result_guard::{ResultGuard,Withheld};
use zeroize::Zeroizing;

pub const MAX_FILE_BYTES:u64 = 16 * 1024 * 1024;
pub const MAX_TEXT_BYTES:u64 = 2 * 1024 * 1024;
pub const MAX_DRAFT_BYTES:u64 = 48 * 1024 * 1024;
pub const MAX_DRAFT_ITEMS:usize = 16;
const MAX_CONVERSATION_BYTES:u64 = 512 * 1024 * 1024;
const MAX_RECORDS:usize = 4096;
const RECORD_LIMIT:usize = 8192;
const APP_ID:i64 = 0x4C534150; // LSAP
const SCHEMA:i64 = 1;

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum AttachmentKind { Image, Pdf, Text, Audio }

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftAttachment {
    pub id:String,
    pub conversation_id:String,
    pub kind:AttachmentKind,
    pub display_name:String,
    pub media_type:String,
    pub size:u64,
    pub sha256:String,
}

pub struct VerifiedAttachment {
    pub meta:DraftAttachment,
    pub bytes:Vec<u8>,
}

/// An attempted dispatch is retained even if provider execution fails or its
/// outcome is unknown. Link a local message index only when it actually exists.
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SentAttachment {
    pub turn_id:String,
    pub message_index:Option<u64>,
    pub queue_id:Option<String>,
    pub attachment:DraftAttachment,
}

fn id(s:&str)->Result<()>{
    ensure!(Uuid::parse_str(s)?.hyphenated().to_string()==s, "Invalid attachment identity");
    Ok(())
}
fn name(s:&str)->Result<()>{
    ensure!(!s.trim().is_empty() && s.len()<=255 && !matches!(s,"."|"..")
        && !s.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'|':'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "Invalid attachment display name");
    Ok(())
}
fn extension(n:&str)->String{
    Path::new(n).extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase()
}
fn identify(n:&str,b:&[u8])->Result<(AttachmentKind,&'static str)>{
    use AttachmentKind::*;
    name(n)?;
    ensure!(!b.is_empty() && b.len() as u64<=MAX_FILE_BYTES, "Empty or oversized attachment");
    let ext=extension(n);
    let kind = if b.starts_with(b"\x89PNG\r\n\x1a\n") && ext=="png" {(Image,"image/png")}
    else if b.starts_with(&[0xff,0xd8,0xff]) && matches!(ext.as_str(),"jpg"|"jpeg") {(Image,"image/jpeg")}
    else if (b.starts_with(b"GIF87a")||b.starts_with(b"GIF89a")) && ext=="gif" {(Image,"image/gif")}
    else if b.get(..4)==Some(b"RIFF") && b.get(8..12)==Some(b"WEBP") && ext=="webp" {(Image,"image/webp")}
    else if b.starts_with(b"%PDF-") && ext=="pdf" {(Pdf,"application/pdf")}
    else if ext=="wav" {
        // Use the exact shared transport validator: never change the MIME,
        // truncate, normalize or transcode selected/pasted/captured bytes.
        litshop_plugins::prompt_content::validate_pcm_wave(b)?;
        (Audio,"audio/wav")
    }
    else if ext=="txt" {
        ensure!(b.len() as u64<=MAX_TEXT_BYTES,"Text attachment exceeds limit");
        let text=std::str::from_utf8(b).context("Only UTF-8 text is supported")?;
        ensure!(!text.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t')), "Text contains unsupported control characters");
        (Text,"text/plain")
    }else {anyhow::bail!("Unsupported attachment type; select PNG, JPEG, GIF, WebP, PDF, PCM16 WAV or UTF-8 TXT")};
    Ok(kind)
}
/// Truthful local audio metadata extracted solely from a verified canonical
/// PCM16 WAV. Preview waveform buckets summarize actual PCM peak amplitudes;
/// there is no transcription, placeholder or network operation.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct AudioInfo {
    pub channels:u16,
    pub sample_rate:u32,
    pub frame_count:u32,
    pub duration_ms:u64,
    pub peaks:[u16;32],
}
pub fn inspect_pcm_audio(bytes:&[u8])->Result<AudioInfo>{
    litshop_plugins::prompt_content::validate_pcm_wave(bytes)?;
    // The shared validator proves the fixed header/chunk layout, nonzero
    // complete frame count, rates, bit depth, alignment and enclosing lengths.
    let channels=u16::from_le_bytes(bytes[22..24].try_into()?);
    let sample_rate=u32::from_le_bytes(bytes[24..28].try_into()?);
    let stride=usize::from(channels)*2;
    let frames=(bytes.len()-44)/stride;
    ensure!(frames>0,"Audio has no PCM frames");
    let frame_count=u32::try_from(frames)?;
    let mut peaks=[0u16;32];
    for (i,frame) in bytes[44..].chunks_exact(stride).enumerate(){
        let bucket=(i*peaks.len()/frames).min(peaks.len()-1);
        for sample in frame.chunks_exact(2){
            let value=i16::from_le_bytes([sample[0],sample[1]]).unsigned_abs();
            peaks[bucket]=peaks[bucket].max(value);
        }
    }
    let duration_ms=u64::from(frame_count)*1000/u64::from(sample_rate);
    Ok(AudioInfo{channels,sample_rate,frame_count,duration_ms,peaks})
}
fn digest(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn decode_meta(raw:&[u8],conversation:&str,attachment:&str)->Result<DraftAttachment>{
    ensure!(raw.len()<=RECORD_LIMIT,"Attachment metadata exceeds limit");
    let m:DraftAttachment=serde_json::from_slice(raw)?;
    id(&m.id)?;id(&m.conversation_id)?;name(&m.display_name)?;
    ensure!(m.conversation_id==conversation && m.id==attachment,"Attachment record identity mismatch");
    ensure!(m.size>0 && m.size<=MAX_FILE_BYTES && m.sha256.len()==64 && m.sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),"Invalid attachment digest or size");
    ensure!(match m.kind{
        AttachmentKind::Image=>matches!(m.media_type.as_str(),"image/png"|"image/jpeg"|"image/gif"|"image/webp"),
        AttachmentKind::Pdf=>m.media_type=="application/pdf",
        AttachmentKind::Text=>m.media_type=="text/plain" && m.size<=MAX_TEXT_BYTES,
        AttachmentKind::Audio=>m.media_type=="audio/wav" && extension(&m.display_name)=="wav"
            && m.size<=litshop_plugins::prompt_content::MAX_ATTACHMENT_BYTES as u64,
    },"Invalid attachment media type");
    Ok(m)
}
fn validate_bytes(meta:&DraftAttachment,bytes:&[u8])->Result<()>{
    let (kind,media)=identify(&meta.display_name,bytes)?;
    ensure!(bytes.len() as u64==meta.size && digest(bytes)==meta.sha256 && kind==meta.kind && media==meta.media_type,
        "Attachment content changed or is corrupt");
    Ok(())
}

pub(crate) fn regular(path:&Path,existing:bool)->Result<Option<fs::Metadata>>{
    match fs::symlink_metadata(path){
        Ok(m)=>{
            ensure!(m.is_file()&&!m.file_type().is_symlink(),"Attachment path is not a regular file");
            #[cfg(unix)] {use std::os::unix::fs::MetadataExt; ensure!(m.nlink()==1,"Linked attachment files are not supported");}
            #[cfg(windows)] {use std::os::windows::fs::MetadataExt; ensure!(m.file_attributes()&0x400==0,"Reparse-point attachment files are not supported");}
            Ok(Some(m))
        }
        Err(e) if !existing && e.kind()==std::io::ErrorKind::NotFound=>Ok(None),
        Err(e)=>Err(e.into())
    }
}
pub(crate) fn private_dir(path:&Path)->Result<PathBuf>{
    ensure!(path.is_absolute(),"Attachment directory must be absolute");
    let mut b=fs::DirBuilder::new();b.recursive(true);
    #[cfg(unix)] {use std::os::unix::fs::DirBuilderExt;b.mode(0o700);}
    b.create(path)?;
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Invalid attachment storage");
    #[cfg(unix)] {use std::os::unix::fs::MetadataExt;ensure!(m.mode()&0o077==0,"Attachment directory must be private");}
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"Invalid attachment storage reparse point");}
    Ok(fs::canonicalize(path)?)
}

/// Preserve selected bytes, with mutation/link checks. Only called with
/// an owner-selected path; never accepted as a model/native tool argument.
fn read_selected(path:&Path)->Result<Vec<u8>>{
    let before=regular(path,true)?.context("Attachment missing")?;
    ensure!(before.len()>0 && before.len()<=MAX_FILE_BYTES,"Empty or oversized attachment");
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(target_os="linux")] {use std::os::unix::fs::OpenOptionsExt;options.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK);}
    #[cfg(windows)] {use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}// FILE_FLAG_OPEN_REPARSE_POINT
    let file=options.open(path)?;
    let opened=file.metadata()?;
    ensure!(opened.is_file()&&opened.len()==before.len(),"Attachment changed during open");
    #[cfg(unix)] {use std::os::unix::fs::MetadataExt;ensure!(opened.dev()==before.dev()&&opened.ino()==before.ino()&&opened.nlink()==1,"Attachment identity changed during open");}
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;ensure!(opened.file_attributes()&0x400==0,"Attachment is a reparse point");}
    let mut bytes=Vec::with_capacity(before.len() as usize);
    (&file).take(MAX_FILE_BYTES+1).read_to_end(&mut bytes)?;
    let after=regular(path,true)?.context("Attachment vanished")?;
    let current=file.metadata()?;
    ensure!(before.len()==bytes.len() as u64 && current.len()==before.len() && after.len()==before.len()
        && before.modified().ok()==current.modified().ok() && before.modified().ok()==after.modified().ok(),
        "Attachment changed during read");
    #[cfg(unix)] {use std::os::unix::fs::MetadataExt;ensure!(before.dev()==after.dev()&&before.ino()==after.ino()&&before.ctime()==current.ctime()&&before.ctime_nsec()==current.ctime_nsec(),"Attachment identity changed during read");}
    Ok(bytes)
}

fn check_attachment_locator(path:&Path,guard:&ResultGuard)->Result<()>{
    let path=path.to_str().ok_or(Withheld)?;
    litshop_plugins::sensitive_locator::reject_sensitive_locator(path).map_err(|_|Withheld)?;
    guard.check_bytes(path.as_bytes())
}

#[derive(Clone,Debug)]
pub struct AttachmentStore { root:PathBuf }
impl AttachmentStore {
    pub fn device()->Result<Self>{
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        Self::open(&registry.parent().context("Missing device configuration")?.join("prompt-attachments"))
    }
    pub fn open(root:&Path)->Result<Self>{Ok(Self{root:private_dir(root)?})}
    fn connect(&self,conversation:&str)->Result<Connection>{
        id(conversation)?;
        ensure!(private_dir(&self.root)?==self.root,"Attachment store changed");
        let path=self.root.join(format!("{conversation}.sqlite3"));
        regular(&path,false)?;
        for ext in ["-journal","-wal","-shm"]{let mut side=path.as_os_str().to_os_string();side.push(ext);regular(Path::new(&side),false)?;}
        let mut options=fs::OpenOptions::new();options.write(true).create_new(true);
        #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        match options.open(&path){Ok(f)=>f.sync_all()?,Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{regular(&path,true)?;},Err(e)=>return Err(e.into())}
        let mut db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NO_MUTEX|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(Duration::from_millis(750))?;
        db.pragma_update(None,"synchronous","FULL")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let schema:i64=tx.pragma_query_value(None,"user_version",|r|r.get(0))?;
        if schema==0 {
            ensure!(tx.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get::<_,u64>(0))?==0,"Not a prompt attachment database");
            tx.execute_batch("CREATE TABLE attachment(
                    seq INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, metadata BLOB NOT NULL,
                    payload BLOB, state INTEGER NOT NULL CHECK(state IN (0,1,2)),
                    turn_id TEXT, message_index INTEGER, queue_id TEXT,
                    CHECK((state=0 AND payload IS NOT NULL AND turn_id IS NULL AND message_index IS NULL AND queue_id IS NULL)
                       OR (state=1 AND payload IS NOT NULL AND turn_id IS NOT NULL)
                       OR (state=2 AND payload IS NULL AND turn_id IS NULL AND message_index IS NULL AND queue_id IS NULL)));
                CREATE INDEX attachment_by_state ON attachment(state,seq);
                CREATE INDEX attachment_by_attempt ON attachment(turn_id);
                CREATE INDEX attachment_by_queue ON attachment(queue_id);
                CREATE TABLE owner(id TEXT PRIMARY KEY NOT NULL);")?;
            tx.execute("INSERT INTO owner(id) VALUES(?1)",[conversation])?;
            tx.pragma_update(None,"application_id",APP_ID)?;
            tx.pragma_update(None,"user_version",SCHEMA)?;
        }else{
            ensure!(schema==SCHEMA&&tx.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==APP_ID,"Unsupported attachment database");
            ensure!(tx.query_row("SELECT id FROM owner",[],|r|r.get::<_,String>(0))?==conversation,"Wrong conversation attachment store");
        }
        tx.commit()?;Ok(db)
    }
    /// The host supplies its live disclosure guard. A sensitive selection is
    /// not a prompt attachment or implicit credential registration. Check the
    /// selected and resolved locators (including credential directories) before
    /// reading; then persist only the exact admitted buffer, never reopen it.
    pub fn import_file(&self,conversation_id:&str,selected:&Path,guard:&ResultGuard)->Result<DraftAttachment>{
        id(conversation_id)?;
        check_attachment_locator(selected,guard)?;
        let name=selected.file_name().and_then(|s|s.to_str()).context("Attachment must have UTF-8 file name")?;
        name_validate(name)?;
        regular(selected,true)?;
        let resolved=fs::canonicalize(selected)?;
        check_attachment_locator(&resolved,guard)?;
        let bytes=Zeroizing::new(read_selected(&resolved)?);
        ensure!(fs::canonicalize(selected)?==resolved,"Selected attachment changed during read");
        regular(selected,true)?;
        self.import_bytes(conversation_id,name,&bytes,guard)
    }
    /// Every composer ingress (file, long paste, voice) must use the caller's
    /// guard before any SQLite row or payload is created. A refusal never
    /// rewrites, truncates or removes original selected content.
    pub fn import_bytes(&self,conversation_id:&str,display_name:&str,bytes:&[u8],guard:&ResultGuard)->Result<DraftAttachment>{
        id(conversation_id)?;
        let (kind,media)=identify(display_name,bytes)?;
        check_attachment_locator(Path::new(display_name),guard)?;
        guard.check_bytes(bytes)?;
        let meta=DraftAttachment{id:Uuid::new_v4().to_string(),conversation_id:conversation_id.into(),kind,display_name:display_name.into(),media_type:media.into(),size:bytes.len() as u64,sha256:digest(bytes)};
        let mut db=self.connect(conversation_id)?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (count,active,stored,draft):(u64,u64,u64,u64)=tx.query_row(
            "SELECT count(*),coalesce(sum(CASE WHEN state=0 THEN length(payload) ELSE 0 END),0),coalesce(sum(length(payload)),0),coalesce(sum(CASE WHEN state=0 THEN 1 ELSE 0 END),0) FROM attachment",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        ensure!(count<MAX_RECORDS as u64 && draft<MAX_DRAFT_ITEMS as u64 && active.saturating_add(meta.size)<=MAX_DRAFT_BYTES
            && stored.saturating_add(meta.size)<=MAX_CONVERSATION_BYTES,"Attachment storage limit reached");
        // Recheck after storage setup against the same live guard; never
        // validate a separate copy of a mutable file or just its hash.
        guard.check_bytes(display_name.as_bytes())?;
        guard.check_bytes(bytes)?;
        tx.execute("INSERT INTO attachment(id,metadata,payload,state) VALUES(?1,?2,?3,0)",params![meta.id,serde_json::to_vec(&meta)?,bytes])?;
        tx.commit()?;Ok(meta)
    }
    fn drafts(db:&Connection,conversation:&str)->Result<Vec<DraftAttachment>>{
        let mut stmt=db.prepare("SELECT id,metadata FROM attachment WHERE state=0 ORDER BY seq LIMIT ?1")?;
        let mut rows=stmt.query([MAX_DRAFT_ITEMS as u64+1])?;
        let mut out=Vec::new();
        while let Some(r)=rows.next()?{
            let aid:String=r.get(0)?;let bytes=r.get_ref(1)?.as_blob()?;
            out.push(decode_meta(bytes,conversation,&aid)?);
        }
        ensure!(out.len()<=MAX_DRAFT_ITEMS && out.iter().map(|m|m.size).sum::<u64>()<=MAX_DRAFT_BYTES,"Draft attachment list exceeds limits");
        Ok(out)
    }
    pub fn list_draft(&self,conversation_id:&str)->Result<Vec<DraftAttachment>>{
        Self::drafts(&self.connect(conversation_id)?,conversation_id)
    }
    fn verified(db:&Connection,conversation_id:&str,attachment_id:&str)->Result<VerifiedAttachment>{
        id(attachment_id)?;
        let mut stmt=db.prepare("SELECT metadata,payload FROM attachment WHERE id=?1 AND state IN (0,1) AND length(payload)<=?2")?;
        let mut rows=stmt.query(params![attachment_id,MAX_FILE_BYTES])?;
        let r=rows.next()?.context("Attachment missing, removed, or oversized")?;
        let meta=decode_meta(r.get_ref(0)?.as_blob()?,conversation_id,attachment_id)?;
        let bytes=r.get_ref(1)?.as_blob()?;
        validate_bytes(&meta,bytes)?;
        Ok(VerifiedAttachment{meta,bytes:bytes.to_vec()})
    }
    pub fn read_verified(&self,conversation_id:&str,id:&str)->Result<VerifiedAttachment>{
        Self::verified(&self.connect(conversation_id)?,conversation_id,id)
    }
    pub fn remove_draft(&self,conversation_id:&str,attachment_id:&str)->Result<()>{
        id(attachment_id)?;
        let mut db=self.connect(conversation_id)?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(tx.execute("UPDATE attachment SET state=2,payload=NULL WHERE id=?1 AND state=0",[attachment_id])?==1,
            "Only an existing draft attachment can be removed");
        tx.commit()?;Ok(())
    }

    /// Consume exactly the reviewed draft set and retain all bytes before
    /// dispatch. A later failed/unknown transport never erases this attempt.
    /// Another window's added/removed draft makes the reviewed snapshot stale.
    pub fn mark_sent(&self,conversation_id:&str,expected:&[DraftAttachment],turn_id:&str)->Result<Vec<SentAttachment>>{
        id(turn_id)?;ensure!(!expected.is_empty()&&expected.len()<=MAX_DRAFT_ITEMS,"No bounded attachment set");
        let mut db=self.connect(conversation_id)?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actual=Self::drafts(&tx,conversation_id)?;
        ensure!(actual==expected,"Attachment draft changed; review it again");
        ensure!(tx.query_row("SELECT count(*) FROM attachment WHERE turn_id=?1",[turn_id],|r|r.get::<_,u64>(0))?==0,"Attachment attempt already exists");
        for a in &actual{
            ensure!(Self::verified(&tx,conversation_id,&a.id)?.meta==*a,"Attachment changed");
        }
        ensure!(tx.execute("UPDATE attachment SET state=1,turn_id=?1 WHERE state=0",[turn_id])?==actual.len(),"Attachment draft changed");
        tx.commit()?;
        Ok(actual.into_iter().map(|attachment|SentAttachment{turn_id:turn_id.into(),message_index:None,queue_id:None,attachment}).collect())
    }
    pub fn bind_attempt_message(&self,conversation_id:&str,turn_id:&str,index:u64)->Result<()>{
        id(turn_id)?;ensure!(index<=i64::MAX as u64,"Message index out of range");
        let mut db=self.connect(conversation_id)?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing:Option<Option<u64>>=tx.query_row("SELECT message_index FROM attachment WHERE turn_id=?1 LIMIT 1",[turn_id],|r|r.get(0)).optional()?;
        match existing{
            None=>anyhow::bail!("Attachment attempt missing"),
            Some(Some(i))=>{ensure!(i==index,"Attempt already linked to a different message");return Ok(());}
            Some(None)=>{}
        }
        ensure!(tx.query_row("SELECT count(*) FROM attachment WHERE state=1 AND message_index=?1 AND turn_id<>?2",params![index,turn_id],|r|r.get::<_,u64>(0))?==0,"Message already has a different attachment attempt");
        ensure!(tx.execute("UPDATE attachment SET message_index=?1 WHERE state=1 AND turn_id=?2 AND message_index IS NULL",params![index,turn_id])?>0,"Attachment attempt disappeared");
        tx.commit()?;Ok(())
    }
    /// Bind accepted local queue receipt only; cancelled/failed queue attempts
    /// remain evidence and must not acquire a message index until dispatch.
    pub fn bind_attempt_queue(&self,conversation_id:&str,turn_id:&str,queue_id:&str)->Result<()>{
        id(turn_id)?;id(queue_id)?;
        let mut db=self.connect(conversation_id)?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing:Option<(Option<u64>,Option<String>)>=tx.query_row("SELECT message_index,queue_id FROM attachment WHERE state=1 AND turn_id=?1 LIMIT 1",[turn_id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        match existing{
            None=>anyhow::bail!("Attachment attempt missing"),
            Some((_,Some(q)))=>{ensure!(q==queue_id,"Attempt already linked to another queue entry");return Ok(());}
            Some((Some(_),None))=>anyhow::bail!("Attempt already linked to a direct message"),
            Some((None,None))=>{}
        }
        ensure!(tx.query_row("SELECT count(*) FROM attachment WHERE state=1 AND queue_id=?1 AND turn_id<>?2",params![queue_id,turn_id],|r|r.get::<_,u64>(0))?==0,"Queue entry already has an attachment attempt");
        ensure!(tx.execute("UPDATE attachment SET queue_id=?1 WHERE state=1 AND turn_id=?2 AND queue_id IS NULL",params![queue_id,turn_id])?>0,"Attachment attempt missing");
        tx.commit()?;Ok(())
    }
    pub fn bind_queue_message(&self,conversation_id:&str,queue_id:&str,index:u64)->Result<()>{
        id(queue_id)?;
        let db=self.connect(conversation_id)?;
        let attempt:String=db.query_row("SELECT turn_id FROM attachment WHERE state=1 AND queue_id=?1 LIMIT 1",[queue_id],|r|r.get(0)).optional()?.context("Queue attachment attempt missing")?;
        drop(db);
        self.bind_attempt_message(conversation_id,&attempt,index)
    }
    fn history(&self,conversation_id:&str,turn:Option<&str>)->Result<Vec<SentAttachment>>{
        if let Some(t)=turn{id(t)?;}
        let db=self.connect(conversation_id)?;
        let mut stmt=db.prepare("SELECT id,metadata,turn_id,message_index,queue_id FROM attachment WHERE state=1 AND (?1 IS NULL OR turn_id=?1) ORDER BY seq LIMIT ?2")?;
        let mut rows=stmt.query(params![turn,MAX_RECORDS as u64+1])?;
        let mut out=Vec::new();
        while let Some(row)=rows.next()?{
            let aid:String=row.get(0)?;let attachment=decode_meta(row.get_ref(1)?.as_blob()?,conversation_id,&aid)?;
            let turn_id:String=row.get(2)?;id(&turn_id)?;
            let queue_id:Option<String>=row.get(4)?;if let Some(q)=&queue_id{id(q)?;}
            out.push(SentAttachment{turn_id,message_index:row.get(3)?,queue_id,attachment});
        }
        ensure!(out.len()<=MAX_RECORDS,"Attachment history exceeds limit");
        Ok(out)
    }
    pub fn list_turn(&self,conversation_id:&str,turn_id:&str)->Result<Vec<SentAttachment>>{self.history(conversation_id,Some(turn_id))}
    pub fn list_history(&self,conversation_id:&str)->Result<Vec<SentAttachment>>{self.history(conversation_id,None)}
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArchivedAttachment {
    pub meta:DraftAttachment,pub bytes:Option<Vec<u8>>,pub state:i64,
    pub turn:Option<String>,pub message:Option<u64>,pub queue:Option<String>
}
impl ArchivedAttachment {
    pub fn validate(&self,conversation:&str)->Result<()>{
        let m=decode_meta(&serde_json::to_vec(&self.meta)?,conversation,&self.meta.id)?;
        ensure!(m==self.meta,"Attachment metadata mismatch");
        match self.state{
            0=>ensure!(self.bytes.is_some()&&self.turn.is_none()&&self.message.is_none()&&self.queue.is_none(),"Invalid draft attachment"),
            1=>ensure!(self.bytes.is_some()&&self.turn.is_some(),"Invalid sent attachment"),
            2=>ensure!(self.bytes.is_none()&&self.turn.is_none()&&self.message.is_none()&&self.queue.is_none(),"Invalid removed attachment"),
            _=>anyhow::bail!("Unknown attachment state"),
        }
        if let Some(t)=&self.turn{id(t)?;}if let Some(q)=&self.queue{id(q)?;}
        if let Some(b)=&self.bytes{validate_bytes(&m,b)?;}
        Ok(())
    }
}
impl AttachmentStore {
    pub(crate) fn export_conversation(root:&Path,conversation:&str)->Result<Vec<ArchivedAttachment>>{
        id(conversation)?;
        if !root.try_exists()?{return Ok(vec![])}
        let meta=fs::symlink_metadata(root)?;
        ensure!(meta.is_dir()&&!meta.file_type().is_symlink(),"Invalid attachment source root");
        let p=root.join(format!("{conversation}.sqlite3"));
        if !p.try_exists()?{return Ok(vec![])}
        regular(&p,true)?;
        for ext in ["-journal","-wal","-shm"]{let mut side=p.as_os_str().to_os_string();side.push(ext);regular(Path::new(&side),false)?;}
        let db=Connection::open_with_flags(p,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.pragma_update(None,"trusted_schema","OFF")?;
        ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==APP_ID
            &&db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==SCHEMA
            &&db.query_row("SELECT id FROM owner",[],|r|r.get::<_,String>(0))?==conversation,"Invalid attachment archive");
        Self::archive_rows(&db,conversation)
    }
    fn archive_rows(db:&Connection,conversation:&str)->Result<Vec<ArchivedAttachment>>{
        let mut q=db.prepare("SELECT id,metadata,payload,state,turn_id,message_index,queue_id FROM attachment ORDER BY seq LIMIT ?1")?;
        let mut rows=q.query([MAX_RECORDS+1])?;let mut out=vec![];let mut total=0u64;
        while let Some(r)=rows.next()?{
            let aid:String=r.get(0)?;
            let meta=decode_meta(r.get_ref(1)?.as_blob()?,conversation,&aid)?;
            let bytes=match r.get_ref(2)?{rusqlite::types::ValueRef::Null=>None,v=>{
                let b=v.as_blob()?;ensure!(b.len() as u64<=MAX_FILE_BYTES,"Attachment oversized");
                total+=b.len() as u64;ensure!(total<=MAX_CONVERSATION_BYTES,"Attachment export budget");Some(b.to_vec())
            }};
            let item=ArchivedAttachment{meta,bytes,state:r.get(3)?,turn:r.get(4)?,message:r.get(5)?,queue:r.get(6)?};
            item.validate(conversation)?;out.push(item);
        }
        ensure!(out.len()<=MAX_RECORDS,"Attachment export count budget");Ok(out)
    }
    pub(crate) fn restore_conversation(&self,conversation:&str,rows:&[ArchivedAttachment],apply:bool)->Result<()>{
        id(conversation)?;let mut seen=std::collections::BTreeSet::new();let mut total=0u64;
        ensure!(rows.len()<=MAX_RECORDS,"Attachment archive budget");
        for a in rows{a.validate(conversation)?;ensure!(seen.insert(&a.meta.id),"Duplicate attachment");total+=a.meta.size;}
        ensure!(total<=MAX_CONVERSATION_BYTES,"Attachment byte budget");
        if rows.is_empty(){return Ok(())}
        let path=self.root.join(format!("{conversation}.sqlite3"));
        if !apply&&!path.try_exists()?{return Ok(())}
        let mut db=self.connect(conversation)?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actual=Self::archive_rows(&tx,conversation)?;
        if !actual.is_empty(){ensure!(actual==rows,"Existing attachment history conflicts");return Ok(())}
        if apply{for a in rows{tx.execute("INSERT INTO attachment(id,metadata,payload,state,turn_id,message_index,queue_id) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![a.meta.id,serde_json::to_vec(&a.meta)?,a.bytes,a.state,a.turn,a.message,a.queue])?;}}
        tx.commit()?;Ok(())
    }
}

// Avoid accidentally using caller-supplied file names as paths.
fn name_validate(s:&str)->Result<()>{name(s)}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture()->Result<(tempfile::TempDir,AttachmentStore,String)>{
        let parent=tempfile::tempdir()?;
        let s=AttachmentStore::open(&parent.path().join("attachments"))?;
        Ok((parent,s,Uuid::new_v4().to_string()))
    }
    #[test]
    fn credential_ingress_never_creates_a_payload_or_mutates_selected_source()->Result<()>{
        let (tmp,s,c)=fixture()?;
        let db_path=s.root.join(format!("{c}.sqlite3"));
        let token="sk-test0123456789abcdefghijklmnopqrstuvwxyz";
        let long=format!("{}\n{token}\n","科研原文 ".repeat(4096));
        let baseline=ResultGuard::default();
        // The large paste uses precisely this import entry before any send.
        assert!(long.len()>16*1024);
        assert!(s.import_bytes(&c,"pasted.txt",long.as_bytes(),&baseline).is_err());
        assert!(!db_path.exists());
        let source=tmp.path().join("selected.txt");
        fs::write(&source,token)?;
        assert!(s.import_file(&c,&source,&baseline).is_err());
        assert_eq!(fs::read_to_string(&source)?,token);
        assert!(!db_path.exists());
        let sensitive=tmp.path().join(".ssh");
        fs::create_dir(&sensitive)?;
        let stored=sensitive.join("notes.txt");
        fs::write(&stored,b"ordinary-looking bytes")?;
        assert!(s.import_file(&c,&stored,&baseline).is_err());
        assert!(s.import_bytes(&c,"credentials.txt",b"opaque",&baseline).is_err());
        #[cfg(unix)] {
            let alias=tmp.path().join("public-alias");
            std::os::unix::fs::symlink(&sensitive,&alias)?;
            assert!(s.import_file(&c,&alias.join("notes.txt"),&baseline).is_err());
        }
        assert!(!db_path.exists());
        let guard=ResultGuard::default();
        let known=b"private-fixture-value";
        guard.replace_matcher(std::sync::Arc::new(move|bytes|bytes.windows(known.len()).any(|w|w==known)));
        let mut binary=b"%PDF-1.7\n\xff".to_vec();binary.extend_from_slice(known);
        assert!(s.import_bytes(&c,"normal.pdf",&binary,&guard).is_err());
        assert!(!db_path.exists());
        let clean="研究正文\n 末尾换行\n".as_bytes();
        let permitted=s.import_bytes(&c,"safe.txt",clean,&guard)?;
        assert_eq!(permitted.sha256,digest(clean));
        assert_eq!(s.read_verified(&c,&permitted.id)?.bytes,clean);
        assert_eq!(s.list_draft(&c)?,vec![permitted]);
        guard.block();
        assert!(s.import_bytes(&c,"blocked.txt",b"plain text",&guard).is_err());
        assert_eq!(s.list_draft(&c)?.len(),1);
        Ok(())
    }
    #[test]
    fn exact_copied_bytes_survive_source_changes_and_reopen()->Result<()>{
        let (tmp,s,c)=fixture()?;
        let source=tmp.path().join("long text.txt");
        fs::write(&source,"Unicode 原始正文")?;
        let d=s.import_file(&c,&source, &ResultGuard::default())?;
        fs::write(&source,"changed")?;
        let reopen=AttachmentStore::open(&s.root)?;
        assert_eq!(reopen.list_draft(&c)?,vec![d.clone()]);
        assert_eq!(reopen.read_verified(&c,&d.id)?.bytes,"Unicode 原始正文".as_bytes());
        assert!(reopen.read_verified(&Uuid::new_v4().to_string(),&d.id).is_err());
        let db=reopen.connect(&c)?;
        let data:Vec<u8>=db.query_row("SELECT metadata FROM attachment",[],|r|r.get(0))?;
        assert!(!String::from_utf8(data)?.contains(tmp.path().to_str().unwrap()));
        Ok(())
    }
    #[test]
    fn stale_snapshot_remove_and_retained_history_are_distinct()->Result<()>{
        let (_tmp,s,c)=fixture()?;
        let first=s.import_bytes(&c,"request.txt",b"evidence", &ResultGuard::default())?;
        let second=s.import_bytes(&c,"data.txt",b"another", &ResultGuard::default())?;
        let attempt=Uuid::new_v4().to_string();
        assert!(s.mark_sent(&c,&[first.clone()],&attempt).is_err());
        s.remove_draft(&c,&second.id)?;
        assert!(s.read_verified(&c,&second.id).is_err());
        let history=s.mark_sent(&c,&[first.clone()],&attempt)?;
        assert_eq!(history[0].message_index,None);
        assert!(s.list_draft(&c)?.is_empty());
        assert!(s.remove_draft(&c,&first.id).is_err());
        assert_eq!(s.read_verified(&c,&first.id)?.bytes,b"evidence");
        assert!(s.mark_sent(&c,&[first.clone()],&attempt).is_err());
        s.bind_attempt_message(&c,&attempt,3)?;
        s.bind_attempt_message(&c,&attempt,3)?;
        assert!(s.bind_attempt_message(&c,&attempt,4).is_err());
        let reopen=AttachmentStore::open(&s.root)?;
        assert_eq!(reopen.list_turn(&c,&attempt)?[0].message_index,Some(3));
        assert_eq!(reopen.list_history(&c)?.len(),1);
        let other=s.import_bytes(&c,"more.txt",b"other", &ResultGuard::default())?;
        let other_id=Uuid::new_v4().to_string();
        s.mark_sent(&c,&[other],&other_id)?;
        assert!(s.bind_attempt_message(&c,&other_id,3).is_err());
        Ok(())
    }
    #[test]
    fn fail_closed_on_forged_metadata_corruption_or_media()->Result<()>{
        let (_tmp,s,c)=fixture()?;
        for (n,b) in [("../bad.txt",b"secret".as_slice()),("not.pdf",b"random".as_slice()),("code.svg",b"<svg>".as_slice()),("bad.txt",b"\0binary".as_slice()),("bad.txt",&[0xff])]{assert!(s.import_bytes(&c,n,b, &ResultGuard::default()).is_err());}
        let d=s.import_bytes(&c,"valid.pdf",b"%PDF-1.7\nfixture", &ResultGuard::default())?;
        let mut forged=d.clone();forged.sha256="0".repeat(64);
        assert!(s.mark_sent(&c,&[forged],&Uuid::new_v4().to_string()).is_err());
        let db=s.connect(&c)?;db.execute("UPDATE attachment SET payload=?1 WHERE id=?2",params![b"%PDF-1.7\nchanged".as_slice(),d.id])?;
        assert!(s.read_verified(&c,&d.id).is_err());
        assert!(s.mark_sent(&c,&[d],&Uuid::new_v4().to_string()).is_err());
        Ok(())
    }
    #[test]
    fn draft_limit_and_concurrent_attempt_are_fenced()->Result<()>{
        let (_tmp,s,c)=fixture()?;
        for i in 0..MAX_DRAFT_ITEMS {s.import_bytes(&c,&format!("p{i}.txt"),b"text", &ResultGuard::default())?;}
        assert!(s.import_bytes(&c,"one-more.txt",b"text", &ResultGuard::default()).is_err());
        let draft=s.list_draft(&c)?;
        let s2=s.clone();let c2=c.clone();let d2=draft.clone();
        let join=std::thread::spawn(move||s2.mark_sent(&c2,&d2,&Uuid::new_v4().to_string()).is_ok());
        let winner=s.mark_sent(&c,&draft,&Uuid::new_v4().to_string()).is_ok();
        assert_ne!(winner,join.join().unwrap());
        assert_eq!(s.list_history(&c)?.len(),MAX_DRAFT_ITEMS);
        assert!(s.import_bytes(&c,"huge.txt",&vec![b'x';MAX_TEXT_BYTES as usize+1], &ResultGuard::default()).is_err());
        Ok(())
    }
    #[test]
    fn queue_binding_retains_pending_and_links_exact_dispatched_message()->Result<()>{
        let (_tmp,s,c)=fixture()?;
        let a=s.import_bytes(&c,"queue.txt",b"retained pending queue", &ResultGuard::default())?;
        let attempt=Uuid::new_v4().to_string();let queue=Uuid::new_v4().to_string();
        s.mark_sent(&c,&[a],&attempt)?;
        s.bind_attempt_queue(&c,&attempt,&queue)?;
        let history=s.list_history(&c)?;
        assert_eq!(history[0].queue_id.as_deref(),Some(queue.as_str()));
        assert_eq!(history[0].message_index,None);
        assert!(s.bind_attempt_queue(&c,&attempt,&Uuid::new_v4().to_string()).is_err());
        s.bind_queue_message(&c,&queue,7)?;
        assert_eq!(s.list_turn(&c,&attempt)?[0].message_index,Some(7));
        assert!(s.bind_queue_message(&c,&queue,8).is_err());
        Ok(())
    }
    fn pcm_fixture(channels:u16,rate:u32,frames:u32)->Vec<u8>{
        let n=frames*2*u32::from(channels);
        let mut b=b"RIFF".to_vec();b.extend_from_slice(&(36+n).to_le_bytes());b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());b.extend_from_slice(&1u16.to_le_bytes());b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());b.extend_from_slice(&(rate*2*u32::from(channels)).to_le_bytes());
        b.extend_from_slice(&(channels*2).to_le_bytes());b.extend_from_slice(&16u16.to_le_bytes());b.extend_from_slice(b"data");b.extend_from_slice(&n.to_le_bytes());
        for i in 0..frames {for _ in 0..channels {b.extend_from_slice(&(if i<frames/2{0i16}else{i16::MIN}).to_le_bytes());}}
        b
    }
    #[test]
    fn audio_verified_metadata_actual_waveform_and_history_reopen()->Result<()>{
        let (_tmp,s,c)=fixture()?;
        let bytes=pcm_fixture(2,16_000,16_000);
        let info=inspect_pcm_audio(&bytes)?;
        assert_eq!((info.channels,info.sample_rate,info.frame_count,info.duration_ms),(2,16_000,16_000,1000));
        assert_eq!(&info.peaks[..16],&[0;16]);assert_eq!(&info.peaks[16..],&[32768;16]);
        let a=s.import_bytes(&c,"voice.wav",&bytes, &ResultGuard::default())?;
        assert_eq!((a.kind,a.media_type.as_str()),(AttachmentKind::Audio,"audio/wav"));
        assert_eq!(s.read_verified(&c,&a.id)?.bytes,bytes);
        let turn=Uuid::new_v4().to_string();
        s.mark_sent(&c,&[a.clone()],&turn)?;
        s.bind_attempt_message(&c,&turn,1)?;
        let reopened=AttachmentStore::open(&s.root)?;
        assert_eq!(reopened.list_turn(&c,&turn)?[0].attachment,a);
        assert_eq!(inspect_pcm_audio(&reopened.read_verified(&c,&a.id)?.bytes)?,info);
        assert!(reopened.remove_draft(&c,&a.id).is_err());
        Ok(())
    }
    #[test]
    fn malformed_or_misnamed_audio_is_never_imported()->Result<()>{
        let (_tmp,s,c)=fixture()?;
        let data=pcm_fixture(1,16_000,2000);
        for bad_name in ["voice.mp3","voice.pdf","voice.txt","voice.png"]{assert!(s.import_bytes(&c,bad_name,&data, &ResultGuard::default()).is_err());}
        let mut bad=data.clone();bad[20]=3;assert!(s.import_bytes(&c,"voice.wav",&bad, &ResultGuard::default()).is_err());
        let mut trailing=data.clone();trailing.push(0);assert!(s.import_bytes(&c,"voice.wav",&trailing, &ResultGuard::default()).is_err());
        let mut truncated=data.clone();truncated.pop();assert!(s.import_bytes(&c,"voice.wav",&truncated, &ResultGuard::default()).is_err());
        assert!(s.import_bytes(&c,"huge.wav",&vec![0;litshop_plugins::prompt_content::MAX_ATTACHMENT_BYTES+1], &ResultGuard::default()).is_err());
        assert!(s.list_draft(&c)?.is_empty());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn refuse_source_or_store_symbolic_links()->Result<()>{
        let (tmp,s,c)=fixture()?;
        let path=tmp.path().join("link.txt");let data=tmp.path().join("data.txt");
        fs::write(&data,b"secret")?;
        std::os::unix::fs::symlink(&data,&path)?;
        assert!(s.import_file(&c,&path, &ResultGuard::default()).is_err());
        let alias=tmp.path().join("other-store");
        std::os::unix::fs::symlink(&s.root,&alias)?;
        assert!(AttachmentStore::open(&alias).is_err());
        let db_name=s.root.join(format!("{c}.sqlite3"));std::os::unix::fs::symlink(&data,db_name)?;
        assert!(s.list_draft(&c).is_err());
        assert_eq!(fs::read(data)?,b"secret");
        Ok(())
    }
}
