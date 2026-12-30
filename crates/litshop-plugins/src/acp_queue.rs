//! Device-local, bounded conversation queue. This is not remote history or
//! authority: a reviewed live actor is the only sender. Persist a claim before
//! the first possible send; on reopening never retry uncertain dispatches.
use crate::acp_sessions::SessionBinding;
use crate::prompt_content::{PromptAttachment,PromptAttachmentSummary,PromptCapabilities};
use anyhow::{ensure,Context,Result};
use fs2::FileExt;
use serde::{Deserialize,Serialize};
use std::{fs::{self,File,OpenOptions},io::{Read,Write},path::{Path,PathBuf}};
const MAX_QUEUE_BYTES:usize=12*1024*1024;
const MAX_PENDING:usize=8;
const MAX_ENTRIES:usize=128;
const MAX_TEXT:usize=512*1024;

#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueScope{
    pub project_id:Option<String>,pub project_revision:Option<u64>,
    pub task_id:Option<String>,pub task_revision:Option<u64>,
}
impl QueueScope{
    pub(crate) fn validate(&self)->Result<()>{
        fn id(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-')}
        ensure!(self.project_id.is_some()==self.project_revision.is_some()&&self.task_id.is_some()==self.task_revision.is_some(),"incomplete queue scope");
        ensure!(self.project_id.as_deref().is_none_or(id)&&self.task_id.as_deref().is_none_or(id),"invalid queue scope");
        ensure!(self.project_revision.is_none_or(|v|v>0)&&self.task_revision.is_none_or(|v|v>0)&&(!self.task_id.is_some()||self.project_id.is_some()),"invalid queue revision");
        Ok(())
    }
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueueOwner{
    pub local_id:String,pub session_epoch:String,pub remote_sha256:String,
    pub binding:SessionBinding,pub scope:QueueScope,pub config_revision:u64,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum QueueEntryState{
    Pending,Dispatching{turn:u64},Completed{turn:u64},Stopped{turn:u64},Uncertain{turn:u64},Retained,Removed,
}
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredEntry{
    id:String,display:String,state:QueueEntryState,after_turn:u64,queued_during_turn:u64,
    prompt:String,owner:QueueOwner,
    #[serde(default,skip_serializing_if="Vec::is_empty")] attachments:Vec<PromptAttachment>,
    #[serde(default,skip_serializing_if="Vec::is_empty")] summaries:Vec<PromptAttachmentSummary>,
}
/// Owner-facing projection. Exact wire content never enters UI snapshots.
#[derive(Clone)]
pub struct QueueEntry{
    pub id:String,pub display:String,pub state:QueueEntryState,pub after_turn:u64,pub queued_during_turn:u64,pub attachments:Vec<PromptAttachmentSummary>,
}
impl StoredEntry{
    fn view(&self)->QueueEntry{
        // The list is a bounded preview; actual dispatch uses the complete
        // persisted display and wire payload, not this projection.
        let mut end=self.display.len().min(4096);while !self.display.is_char_boundary(end){end-=1;}
        let mut display=self.display[..end].to_owned();if end<self.display.len(){display.push('…');}
        QueueEntry{id:self.id.clone(),display,state:self.state,after_turn:self.after_turn,queued_during_turn:self.queued_during_turn,attachments:self.summaries.clone()}
    }
}
impl std::fmt::Debug for QueueEntry{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("QueueEntry").field("id",&self.id).field("state",&self.state).field("after_turn",&self.after_turn).finish_non_exhaustive()}
}
#[derive(Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueDiskSnapshot{
    entries:Vec<StoredEntry>,paused:bool,revision:u64,paused_reason:Option<String>,
    format:u32,owner:QueueOwner,
}
#[derive(Clone,Debug)]
pub struct QueueSnapshot{
    pub entries:Vec<QueueEntry>,pub paused:bool,pub revision:u64,pub paused_reason:Option<String>,
}
#[derive(Clone)]
pub struct QueueDispatch{pub entry_id:String,pub turn:u64,pub display:String,pub attachments:Vec<PromptAttachmentSummary>}
pub(crate) struct QueueStore{snapshot:QueueDiskSnapshot,path:PathBuf,_lock:File,faulted:bool}
fn valid_uuid(s:&str)->bool{uuid::Uuid::parse_str(s).is_ok_and(|v|v.get_version_num()==4&&v.to_string()==s)}
fn valid_sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn check_owner(o:&QueueOwner)->Result<()>{
    ensure!(!o.local_id.is_empty()&&o.local_id.len()<=128&&o.local_id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-')&&valid_uuid(&o.session_epoch)&&valid_sha(&o.remote_sha256)&&o.config_revision>0,"invalid queue owner");
    o.scope.validate()?;o.binding.validate()?;
    Ok(())
}
fn check(snapshot:&QueueDiskSnapshot)->Result<()>{
    ensure!(snapshot.format==1&&snapshot.revision>0&&snapshot.entries.len()<=MAX_ENTRIES,"invalid queue snapshot");
    check_owner(&snapshot.owner)?;
    let mut ids=std::collections::BTreeSet::new();
    let mut claimed=0;
    let mut pending=0;
    for e in &snapshot.entries{
        check_owner(&e.owner)?;
        ensure!(valid_uuid(&e.id)&&ids.insert(e.id.as_str())&&e.owner.local_id==snapshot.owner.local_id&&e.after_turn>0&&e.queued_during_turn>0,"invalid queue identity");
        ensure!((!e.prompt.trim().is_empty()||!e.attachments.is_empty())&&e.prompt.len()<=MAX_TEXT&&!e.display.trim().is_empty()&&e.display.len()<=MAX_TEXT,"invalid queued prompt");
        if !e.attachments.is_empty(){crate::prompt_content::blocks(&e.prompt,&e.attachments,PromptCapabilities{text:true,image:true,embedded_resource:true,audio:true})?;}
        ensure!(e.summaries==e.attachments.iter().map(PromptAttachment::summary).collect::<Result<Vec<_>>>()?,"Queue attachment summary differs from immutable payload");
        match e.state{
            QueueEntryState::Pending=>{pending+=1;ensure!(e.owner.session_epoch==snapshot.owner.session_epoch,"stale pending queue owner");}
            QueueEntryState::Dispatching{turn}=>{claimed+=1;ensure!(turn>e.after_turn&&e.owner.session_epoch==snapshot.owner.session_epoch,"invalid queue claim");}
            QueueEntryState::Completed{turn}|QueueEntryState::Stopped{turn}|QueueEntryState::Uncertain{turn}=>ensure!(turn>e.after_turn,"invalid queue receipt"),
            _=>{}
        }
    }
    ensure!(pending<=MAX_PENDING&&claimed<=1&&serde_json::to_vec(snapshot)?.len()<=MAX_QUEUE_BYTES,"queue budget exceeded");
    Ok(())
}
fn private_dir(path:&Path)->Result<()>{
    if !path.exists(){
        #[cfg(unix)]{
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(path)?;
        }
        #[cfg(not(unix))]fs::create_dir(path)?;
        #[cfg(unix)]File::open(path.parent().context("queue directory parent missing")?)?.sync_all()?;
    }
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"queue directory is not an ordinary directory");
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"queue directory reparse point denied");}
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.mode()&0o077==0,"queue directory must be private");}
    Ok(())
}
fn ordinary_file(path:&Path)->Result<()>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_file()&&!m.file_type().is_symlink(),"invalid queue file");
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"queue file reparse point denied");}
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.nlink()==1&&m.mode()&0o077==0,"queue file is not private");}
    Ok(())
}
fn persist(path:&Path,s:&QueueDiskSnapshot)->Result<()>{
    check(s)?;
    let parent=path.parent().context("queue parent missing")?;
    let mut f=tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(f.as_file_mut(),s)?;f.as_file_mut().flush()?;f.as_file_mut().sync_all()?;
    match fs::symlink_metadata(path){
        Ok(_)=>{ordinary_file(path)?;f.persist(path).map_err(|_|anyhow::anyhow!("queue publication failed"))?;},
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{f.persist_noclobber(path).map_err(|_|anyhow::anyhow!("queue publication collision"))?;},
        Err(e)=>return Err(e.into()),
    }
    #[cfg(unix)]File::open(parent)?.sync_all()?;
    Ok(())
}
impl QueueStore{
    pub(crate) fn open(root:&Path,owner:QueueOwner)->Result<Self>{
        check_owner(&owner)?;ensure!(root.is_absolute(),"queue root must be absolute");
        private_dir(root)?;let dir=root.join(&owner.local_id);private_dir(&dir)?;
        let lock_path=dir.join("queue.lock");
        let mut opts=OpenOptions::new();opts.read(true).write(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);}
        let mut create=OpenOptions::new();create.read(true).write(true).create_new(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;create.mode(0o600).custom_flags(libc::O_NOFOLLOW);}
        let lock=match create.open(&lock_path){
            Ok(f)=>f,
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{ordinary_file(&lock_path)?;opts.open(&lock_path)?},
            Err(e)=>return Err(e.into()),
        };
        ordinary_file(&lock_path)?;lock.try_lock_exclusive().context("conversation queue already owned")?;
        let path=dir.join("queue.json");
        let snapshot=match fs::symlink_metadata(&path){
            Ok(m)=>{
                ordinary_file(&path)?;ensure!(m.len()<=MAX_QUEUE_BYTES as u64,"queue file too large");
                let mut bytes=Vec::new();File::open(&path)?.take(MAX_QUEUE_BYTES as u64+1).read_to_end(&mut bytes)?;
                ensure!(bytes.len()<=MAX_QUEUE_BYTES,"queue file too large");
                let mut s:QueueDiskSnapshot=serde_json::from_slice(&bytes)?;check(&s)?;
                ensure!(s.owner.local_id==owner.local_id,"queue conversation identity changed");
                for entry in &mut s.entries{
                    entry.state=match entry.state{
                        QueueEntryState::Pending=>QueueEntryState::Retained,
                        QueueEntryState::Dispatching{turn}=>QueueEntryState::Uncertain{turn},
                        other=>other,
                    };
                }
                s.owner=owner;s.paused=true;s.paused_reason=Some("Previous session queue retained; review or remove entries before continuing".into());
                s.revision=s.revision.checked_add(1).context("queue revision exhausted")?;s
            }
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>QueueDiskSnapshot{entries:vec![],paused:false,revision:1,paused_reason:None,format:1,owner},
            Err(e)=>return Err(e.into()),
        };
        persist(&path,&snapshot)?;
        Ok(Self{snapshot,path,_lock:lock,faulted:false})
    }
    pub(crate) fn snapshot(&self)->QueueSnapshot{
        QueueSnapshot{entries:self.snapshot.entries.iter().filter(|e|matches!(e.state,QueueEntryState::Pending|QueueEntryState::Retained|QueueEntryState::Uncertain{..}|QueueEntryState::Dispatching{..})).map(StoredEntry::view).collect(),
            paused:self.snapshot.paused,revision:self.snapshot.revision,paused_reason:self.snapshot.paused_reason.clone()}
    }
    pub(crate) fn scope(&self)->&QueueScope{&self.snapshot.owner.scope}
    pub(crate) fn current_owner(&self,o:&QueueOwner)->bool{
        self.snapshot.owner.local_id==o.local_id&&self.snapshot.owner.session_epoch==o.session_epoch&&self.snapshot.owner.remote_sha256==o.remote_sha256&&self.snapshot.owner.binding==o.binding&&self.snapshot.owner.scope==o.scope
    }
    fn mutate(&mut self,f:impl FnOnce(&mut QueueDiskSnapshot)->Result<()>)->Result<()>{
        ensure!(!self.faulted,"queue persistence unavailable; reopen explicitly");
        let mut next=self.snapshot.clone();
        f(&mut next)?;next.revision=next.revision.checked_add(1).context("queue revision exhausted")?;
        if let Err(e)=persist(&self.path,&next){self.faulted=true;self.snapshot.paused=true;self.snapshot.paused_reason=Some("Queue persistence failed; no automatic dispatch".into());return Err(e);}
        self.snapshot=next;Ok(())
    }
    #[cfg(test)]
    pub(crate) fn enqueue(&mut self,o:QueueOwner,turn:u64,prompt:String,display:String)->Result<QueueEntry>{
        self.enqueue_with_attachments(o,turn,prompt,display,vec![])
    }
    pub(crate) fn enqueue_with_attachments(&mut self,o:QueueOwner,turn:u64,prompt:String,display:String,attachments:Vec<PromptAttachment>)->Result<QueueEntry>{
        ensure!(self.current_owner(&o)&&turn>0,"queue owner changed");
        ensure!((!prompt.trim().is_empty()||!attachments.is_empty())&&prompt.len()<=MAX_TEXT&&!display.trim().is_empty()&&display.len()<=MAX_TEXT,"invalid queued input");
        let summaries=attachments.iter().map(PromptAttachment::summary).collect::<Result<Vec<_>>>()?;
        let entry=StoredEntry{id:uuid::Uuid::new_v4().to_string(),display,state:QueueEntryState::Pending,after_turn:turn,queued_during_turn:turn,prompt,owner:o,attachments,summaries};
        self.mutate(|s|{
            ensure!(s.entries.iter().filter(|e|e.state==QueueEntryState::Pending).count()<MAX_PENDING,"queue is full");
            // Completed/removed receipts need not consume all future slots.
            // Never prune retained or uncertain work automatically.
            if s.entries.len()>=MAX_ENTRIES||serde_json::to_vec(s)?.len().saturating_add(serde_json::to_vec(&entry)?.len()+4096)>MAX_QUEUE_BYTES{s.entries.retain(|e|!matches!(e.state,QueueEntryState::Completed{..}|QueueEntryState::Stopped{..}|QueueEntryState::Removed));}
            ensure!(s.entries.len()<MAX_ENTRIES,"queue history limit; remove retained entries");
            s.entries.push(entry.clone());Ok(())
        })?;Ok(entry.view())
    }
    pub(crate) fn remove(&mut self,id:&str)->Result<()>{
        self.mutate(|s|{let e=s.entries.iter_mut().find(|e|e.id==id).context("queue entry missing")?;ensure!(matches!(e.state,QueueEntryState::Pending|QueueEntryState::Retained|QueueEntryState::Uncertain{..}),"queue entry cannot be removed while dispatched");e.state=QueueEntryState::Removed;Ok(())})
    }
    pub(crate) fn pause(&mut self,reason:&str)->Result<()>{
        if self.snapshot.paused{return Ok(());}
        self.mutate(|s|{s.paused=true;s.paused_reason=Some(reason.into());Ok(())})
    }
    pub(crate) fn may_resume(&self,o:&QueueOwner)->bool{
        !self.faulted&&self.current_owner(o)&&self.snapshot.entries.iter().filter(|e|e.state==QueueEntryState::Pending).all(|e|e.owner==*o)
    }
    pub(crate) fn resume(&mut self,o:&QueueOwner,boundary:u64)->Result<()>{
        ensure!(self.may_resume(o)&&boundary>0,"Queue owner, configuration or persistence changed; review pending work");
        self.mutate(|s|{
            ensure!(s.entries.iter().filter(|e|e.state==QueueEntryState::Pending).all(|e|e.owner==*o),"queued configuration changed; remove or review a new entry");
            for e in &mut s.entries{if e.state==QueueEntryState::Pending{e.after_turn=boundary;}}
            s.paused=false;s.paused_reason=None;Ok(())
        })
    }
    #[cfg(test)]
    pub(crate) fn claim(&mut self,o:&QueueOwner,boundary:u64,turn:u64)->Result<Option<(QueueDispatch,String)>>{
        let claim=self.claim_with_attachments(o,boundary,turn)?;
        match claim {Some((d,p,a))=>{ensure!(a.is_empty(),"Typed queue requires attachment-aware dispatcher");Ok(Some((d,p)))},None=>Ok(None)}
    }
    pub(crate) fn claim_with_attachments(&mut self,o:&QueueOwner,boundary:u64,turn:u64)->Result<Option<(QueueDispatch,String,Vec<PromptAttachment>)>>{
        if self.faulted||self.snapshot.paused{return Ok(None);}
        ensure!(turn>boundary&&self.current_owner(o),"queue owner changed");
        let Some(e)=self.snapshot.entries.iter().find(|e|e.state==QueueEntryState::Pending)else{return Ok(None);};
        if e.owner!=*o||e.after_turn!=boundary{
            self.pause("Queue session, configuration or completion boundary changed")?;return Ok(None);
        }
        let result=QueueDispatch{entry_id:e.id.clone(),turn,display:e.display.clone(),attachments:e.summaries.clone()};let prompt=e.prompt.clone();let attachments=e.attachments.clone();let id=e.id.clone();
        self.mutate(|s|{
            ensure!(!s.entries.iter().any(|e|matches!(e.state,QueueEntryState::Dispatching{..})),"queued dispatch already in progress");
            for e in &mut s.entries{
                if e.id==id{e.state=QueueEntryState::Dispatching{turn};}
                else if e.state==QueueEntryState::Pending{e.after_turn=turn;}
            }
            Ok(())
        })?;
        Ok(Some((result,prompt,attachments)))
    }
    pub(crate) fn has_pending(&self)->bool{self.snapshot.entries.iter().any(|e|e.state==QueueEntryState::Pending)}
    pub(crate) fn permits_manual(&self)->bool{self.snapshot.paused||!self.has_pending()}
    pub(crate) fn valid_claim(&self,id:&str,turn:u64,o:&QueueOwner)->bool{
        !self.faulted&&!self.snapshot.paused&&self.current_owner(o)&&self.snapshot.entries.iter().any(|e|e.id==id&&e.owner==*o&&e.state==(QueueEntryState::Dispatching{turn}))
    }
    pub(crate) fn finish(&mut self,turn:u64,outcome:QueueEntryState,normal:bool)->Result<()>{
        self.finish_logical(turn,turn,outcome,normal)
    }
    /// One owner input may span multiple XML provider turns. Keep the
    /// original claim in Dispatching throughout, atomically publish its
    /// terminal receipt AND rebase remaining same-attempt queue boundaries.
    pub(crate) fn finish_logical(&mut self,initial:u64,last:u64,outcome:QueueEntryState,normal:bool)->Result<()>{
        ensure!(initial>0&&last>=initial,"invalid logical queue boundary");
        ensure!(matches!(outcome,QueueEntryState::Completed{turn}|QueueEntryState::Stopped{turn}|QueueEntryState::Uncertain{turn} if turn==last),"invalid logical queue receipt");
        let claimed=self.snapshot.entries.iter().any(|e|e.state==(QueueEntryState::Dispatching{turn:initial}));
        let moved=normal&&last!=initial&&self.snapshot.entries.iter().any(|e|e.state==QueueEntryState::Pending&&e.after_turn>=initial&&e.after_turn<last);
        if !claimed&&!moved&&normal{return Ok(());}
        self.mutate(|s|{
            for e in &mut s.entries{
                if e.state==(QueueEntryState::Dispatching{turn:initial}){e.state=outcome;}
                else if normal&&e.state==QueueEntryState::Pending&&(initial..last).contains(&e.after_turn){e.after_turn=last;}
            }
            if !normal{s.paused=true;s.paused_reason=Some("Previous turn did not complete normally".into());}
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn owner()->QueueOwner{QueueOwner{local_id:"test-conversation".into(),session_epoch:uuid::Uuid::new_v4().to_string(),remote_sha256:"a".repeat(64),
        binding:SessionBinding{profile_id:"profile".into(),profile_revision:1,executable_sha256:"b".repeat(64),auxiliary_fingerprint:None,cwd_fingerprint:None,managed:None},
        scope:QueueScope::default(),config_revision:1}}
    #[test]fn durable_queue_order_claim_terminal_pause_and_no_retry()->Result<()>{
        let root=tempfile::tempdir()?;let owner=owner();let mut q=QueueStore::open(&root.path().join("queues"),owner.clone())?;
        let a=q.enqueue(owner.clone(),1,"first".into(),"first visible".into())?;
        let b=q.enqueue(owner.clone(),1,"second".into(),"second visible".into())?;
        assert!(!q.permits_manual());
        let (sent,wire)=q.claim(&owner,1,2)?.unwrap();assert_eq!(sent.entry_id,a.id);assert_eq!(wire,"first");
        assert!(q.valid_claim(&a.id,2,&owner));
        assert!(q.claim(&owner,1,3)?.is_none()); // stale completion pauses rather than sending
        q.finish(2,QueueEntryState::Completed{turn:2},true)?;
        assert!(q.snapshot().paused);
        q.resume(&owner,2)?;
        let (sent,wire)=q.claim(&owner,2,3)?.unwrap();assert_eq!(sent.entry_id,b.id);assert_eq!(wire,"second");
        q.pause("owner stop")?;assert!(!q.valid_claim(&b.id,3,&owner));
        q.finish(3,QueueEntryState::Stopped{turn:3},false)?;
        assert!(q.snapshot().paused);assert!(q.claim(&owner,3,4)?.is_none());
        Ok(())
    }
    #[test]fn recovery_retains_pending_and_uncertain_claims_without_redispatch()->Result<()>{
        let root=tempfile::tempdir()?;let owner=owner();
        let mut q=QueueStore::open(&root.path().join("queues"),owner.clone())?;
        let a=q.enqueue(owner.clone(),1,"first".into(),"visible".into())?;
        let b=q.enqueue(owner.clone(),1,"second".into(),"visible".into())?;
        q.claim(&owner,1,2)?.unwrap();
        assert!(QueueStore::open(&root.path().join("queues"),owner.clone()).is_err());
        drop(q);
        let mut new=owner.clone();new.session_epoch=uuid::Uuid::new_v4().to_string();
        let mut reopened=QueueStore::open(&root.path().join("queues"),new.clone())?;
        let snapshot=reopened.snapshot();assert!(snapshot.paused);
        assert_eq!(snapshot.entries[0].id,a.id);assert_eq!(snapshot.entries[0].state,QueueEntryState::Uncertain{turn:2});
        assert_eq!(snapshot.entries[1].id,b.id);assert_eq!(snapshot.entries[1].state,QueueEntryState::Retained);
        reopened.resume(&new,1)?;assert!(reopened.claim(&new,1,2)?.is_none());
        reopened.remove(&a.id)?;reopened.remove(&b.id)?;
        let new_entry=reopened.enqueue(new.clone(),4,"fresh".into(),"fresh".into())?;
        let (sent,_)=reopened.claim(&new,4,5)?.unwrap();assert_eq!(sent.entry_id,new_entry.id);
        Ok(())
    }
    #[test]fn changed_config_scope_and_removed_head_do_not_substitute()->Result<()>{
        let root=tempfile::tempdir()?;let owner=owner();let mut q=QueueStore::open(&root.path().join("queues"),owner.clone())?;
        let a=q.enqueue(owner.clone(),1,"remove".into(),"remove".into())?;
        let b=q.enqueue(owner.clone(),1,"keep".into(),"keep".into())?;
        q.remove(&a.id)?;
        let mut drift=owner.clone();drift.config_revision+=1;
        assert!(q.claim(&drift,1,2)?.is_none());assert!(q.snapshot().paused);
        assert!(q.resume(&drift,1).is_err());q.resume(&owner,1)?;
        let (sent,_)=q.claim(&owner,1,2)?.unwrap();assert_eq!(sent.entry_id,b.id);
        Ok(())
    }
}
