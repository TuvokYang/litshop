//! Owner-only, bounded background .research operations. This is deliberately
//! a separately opted-in local daemon mode, not metadata writer or agent access.
use crate::{roots::RootBinding, *};
use litshop_core::Library;
use prost::Message;
use litshop_research::{study_project::{StudyProject, validate_disjoint}, research_archive::{ArchiveProgress, ArchiveReview, export_research_from_device, review_research_guarded_with_progress, restore_research_into_device}};
use std::{path::Path, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, thread::JoinHandle};
use uuid::Uuid;

type Wire<T> = Result<T, RpcError>;
fn denied()->RpcError{RpcError::new(-32110,"Research archive owner mode unavailable")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid research archive parameters")}
fn valid_id(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|id|id.to_string()==s)}
fn valid_filename(s:&str)->bool {
    // Portable single component; avoid Windows names and ADS semantics.
    s.ends_with(".research") && s.len()<=240 && s.len()>9 &&
        !s.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'|':'|'*'|'?'|'<'|'>'|'|'|'"')) &&
        !s.starts_with(['.',' ']) && !s[..s.len()-9].ends_with(['.',' ']) &&
        !matches!(s.split('.').next().unwrap_or_default().to_ascii_uppercase().as_str(),
            "CON"|"PRN"|"AUX"|"NUL"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|"LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9")
}
fn valid_digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn wire_review(r:ArchiveReview)->ResearchArchiveReview{
    ResearchArchiveReview{project_id:r.project_id,name:r.name,sha256:r.sha256,files:r.files,bytes:r.bytes,
        linked_literature:r.linked_literature,excluded:r.excluded,limitations:r.limitations}
}
struct Job {
    status:Arc<Mutex<ResearchArchiveStatus>>,
    cancel:Arc<AtomicBool>,
    worker:Option<JoinHandle<()>>,
    filename:String,
}
impl Job {
    fn ready(&self)->bool {self.status.lock().is_ok_and(|s|s.state!=ResearchArchiveState::Running as i32)}
    fn status(&self)->Wire<ResearchArchiveStatus>{
        let s=self.status.lock().map_err(|_|denied())?.clone();
        if s.encoded_len()>MAX_FRAME_BYTES-64{return Err(RpcError::new(-32012,"Reviewed archive exceeds RPC display capacity"))}
        Ok(s)
    }
}
impl Drop for Job {
    fn drop(&mut self){self.cancel.store(true,Ordering::Release);if let Some(w)=self.worker.take(){let _=w.join();}}
}

fn verify_history(root:&RootBinding)->anyhow::Result<()>{
    root.verify()?;
    for name in ["research-chats.sqlite3","research-chats.sqlite3-wal","research-chats.sqlite3-shm","research-chats.sqlite3-journal"]{root.verify_optional_plain_file(name)?;}
    // Existing store implementations verify individual records and sidecars.
    // Fence their top-level directory names too; no unchecked aliases.
    for name in ["turn-transcripts-v1","turn-telemetry-v1","prompt-attachments"]{
        let dir=root.path().join(name);
        match std::fs::symlink_metadata(&dir){
            Ok(_)=>{RootBinding::open(&dir)?.verify()?;}
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
    }
    Ok(())
}
pub(crate) struct Owner {
    archive:RootBinding,
    history:RootBinding,
    session:String,
    job:Option<Job>,
}
impl Owner {
    pub(crate) fn new(base:&Path,history_root:&Path,library:&RootBinding,studies:&RootBinding)->anyhow::Result<Self>{
        let archive=RootBinding::open(base)?;let history=RootBinding::open(history_root)?;
        validate_disjoint(archive.path(),library.path())?;
        validate_disjoint(archive.path(),studies.path())?;
        validate_disjoint(history.path(),archive.path())?;
        validate_disjoint(history.path(),library.path())?;
        validate_disjoint(history.path(),studies.path())?;
        archive.verify()?;verify_history(&history)?;
        Ok(Self{archive,history,session:Uuid::new_v4().to_string(),job:None})
    }
    pub(crate) fn session(&self)->&str{&self.session}
    pub(crate) fn start(&mut self,library:&RootBinding,studies:&RootBinding,req:StartResearchArchive)->Wire<ResearchArchiveStatus>{
        if req.owner_session!=self.session{return Err(denied())}
        let kind=ResearchArchiveOperation::try_from(req.operation).map_err(|_|invalid())?;
        if !valid_filename(&req.filename)||matches!(kind,ResearchArchiveOperation::Unspecified){return Err(invalid())}
        if self.job.as_ref().is_some_and(|job|!job.ready()){return Err(RpcError::new(-32111,"An archive operation is already in progress"))}
        match kind {
            ResearchArchiveOperation::Export if valid_id(&req.project_id)&&req.reviewed_sha256.is_empty()=>{},
            ResearchArchiveOperation::Review if req.project_id.is_empty()&&req.reviewed_sha256.is_empty()=>{},
            ResearchArchiveOperation::Restore if req.project_id.is_empty()&&valid_digest(&req.reviewed_sha256)=>{
                let job=self.job.as_ref().ok_or_else(invalid)?;
                let status=job.status()?;
                if job.filename!=req.filename || status.operation!=ResearchArchiveOperation::Review as i32 ||
                    status.state!=ResearchArchiveState::Succeeded as i32 || status.review.as_ref().is_none_or(|r|r.sha256!=req.reviewed_sha256){return Err(invalid())}
            },
            _=>return Err(invalid()),
        }
        self.archive.verify_optional_plain_file(&req.filename).map_err(|_|denied())?;
        library.verify_write().map_err(|_|denied())?;
        studies.verify().map_err(|_|denied())?;
        verify_history(&self.history).map_err(|_|denied())?;
        let history=self.history.clone();let archive=self.archive.clone();let library=library.clone();let studies=studies.clone();
        let filename=req.filename.clone();
        let path=archive.path().join(&filename);
        let initial=ResearchArchiveStatus{job_id:Uuid::new_v4().to_string(),operation:req.operation,
            state:ResearchArchiveState::Running as i32,phase:"starting".into(),..Default::default()};
        let status=Arc::new(Mutex::new(initial.clone()));
        let cancel=Arc::new(AtomicBool::new(false));
        let state=status.clone();let stop=cancel.clone();
        let worker=std::thread::Builder::new().name("research-archive".into()).spawn(move||{
            let verify=||!stop.load(Ordering::Acquire)&&archive.verify().is_ok()&&library.verify_write().is_ok()&&studies.verify().is_ok()&&verify_history(&history).is_ok();
            let mut progress=|p:ArchiveProgress|{if let Ok(mut s)=state.lock(){s.phase=p.phase.into();s.files_done=p.files_done;s.bytes_done=p.bytes_done;s.files_total=p.files_total;s.bytes_total=p.bytes_total;}};
            let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->anyhow::Result<(Option<ResearchArchiveReview>,String,u64)>{
                anyhow::ensure!(verify(),"Archive owner roots unavailable");
                match kind {
                    ResearchArchiveOperation::Review=>{
                        let r=review_research_guarded_with_progress(&path,&verify,&mut progress)?;
                        anyhow::ensure!(verify(),"Archive review interrupted");
                        Ok((Some(wire_review(r)),String::new(),0))
                    }
                    ResearchArchiveOperation::Export=>{
                        let lib=Library::open_metadata_ready(library.path())?;
                        let p=StudyProject::open(&studies.path().join(&req.project_id),library.path())?;
                        anyhow::ensure!(p.snapshot()?.id.to_string()==req.project_id,"Study identity changed");
                        let r=export_research_from_device(&lib,&p,&path,history.path(),&verify,&mut progress)?;
                        Ok((Some(wire_review(r)),String::new(),0))
                    }
                    ResearchArchiveOperation::Restore=>{
                        let mut lib=Library::open_metadata_ready(library.path())?;
                        let p=restore_research_into_device(&mut lib,&path,studies.path(),&req.reviewed_sha256,history.path(),&verify,&mut progress)?;
                        Ok((None,p.snapshot()?.id.to_string(),litshop_research::research_archive::restore_warnings(&p)?.len() as u64))
                    }
                    _=>anyhow::bail!("Invalid archive operation"),
                }
            }));
            if let Ok(mut s)=state.lock(){
                s.cancellation_requested=stop.load(Ordering::Acquire);
                match result {
                    Ok(Ok((review,id,warnings)))=>{
                        s.review=review;s.restored_project_id=id;s.collection_conflicts=warnings;s.state=ResearchArchiveState::Succeeded as i32;
                    }
                    _=>{
                        // Do not send the host path or untrusted archive strings as raw error text.
                        s.error="Archive operation failed. Check integrity, destination conflicts, available space and active writers before retrying.".into();
                        s.state=ResearchArchiveState::Failed as i32;
                    }
                }
            }
        }).map_err(|_|denied())?;
        self.job=Some(Job{status,cancel,worker:Some(worker),filename});
        Ok(initial)
    }
    pub(crate) fn poll(&self,req:ResearchArchiveJob,cancel:bool)->Wire<ResearchArchiveStatus>{
        if req.owner_session!=self.session{return Err(denied())}
        let job=self.job.as_ref().ok_or_else(invalid)?;
        let mut status=job.status()?;
        status.cancellation_requested=job.cancel.load(Ordering::Acquire)||status.cancellation_requested;
        if status.job_id!=req.job_id{return Err(invalid())}
        if cancel&&status.state==ResearchArchiveState::Running as i32 {
            job.cancel.store(true,Ordering::Release);status.cancellation_requested=true;
        }
        Ok(status)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn archive_path_is_one_portable_component(){
        for name in ["a.research","研究.research","a b.research"]{assert!(valid_filename(name),"{name}")}
        for name in ["../a.research","/a.research","C:a.research","a\\b.research","a.pdf",".research","NUL.research","a .research"]{assert!(!valid_filename(name),"{name}")}
    }
}
