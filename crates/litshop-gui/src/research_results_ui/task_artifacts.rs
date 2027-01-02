//! One trusted result-detail owner. The native dialog is a thin caller; a
//! future Angular private owner may project these same opaque offers and typed
//! intents after it holds the actual verified ResultSelection. No RPC route,
//! active task/workspace grant, path selector, or archive discovery is added.
use litshop_core::Library;
use litshop_research::{
    research_result::{ArchivedTask,ResultFileRole},
    research_result_service::{self,ArchivedAttemptIdentity,ArchivedAttemptEvidenceChoice,ArchivedEvidenceScope,ResultSelection,ResultSummary,SealedTaskArtifactOwner},
    study_project::{StudyProject,default_project_base},
    study_scheduler::TaskStatus,
};
use serde::Serialize;
use std::path::PathBuf;

pub(super) const TASK_PAGE:usize=24;
pub(super) const FILE_READ_LIMIT:u64=super::PUBLISHED_PREVIEW_BYTES;
const DISPLAY_TEXT_LIMIT:usize=8192;

#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) struct TaskOption{pub id:String,pub title:String,pub status:String,pub selectable:bool}
struct HeldTask{option:TaskOption,identity:Option<(String,String)>}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum Intent{
    Select{result_view:String,task_choice:String},
    Read{result_view:String,attempt_view:String,file_choice:String},
}
/// No source UUID, raw scheduler result, profile, local root, path selector or
/// permissions enter this view. Relative archive paths are display-only.
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) enum Availability{Preparing,Ready,Reading,Unavailable}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) struct FileOffer{pub id:String,pub relative_path:String,pub role:ResultFileRole,pub size:u64,pub can_read:bool}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum InertPreview{Text{text:String,truncated:bool},Binary{size:usize}}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) struct PreviewView{pub relative_path:String,pub content:InertPreview}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) struct AttemptView{
    pub id:String,pub task_choice:String,pub title:String,pub availability:Availability,
    pub capture_complete:Option<bool>,pub files:Vec<FileOffer>,pub preview:Option<PreviewView>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) struct Projection{
    pub result_view:String,pub page:usize,pub total:usize,pub tasks:Vec<TaskOption>,
    pub attempt:Option<AttemptView>,
}
struct Selected{
    view:AttemptView,attempt:ArchivedAttemptIdentity,owner:Option<SealedTaskArtifactOwner>,
    rows:Vec<ArchivedAttemptEvidenceChoice>,pending_choice:Option<String>,
}
impl Selected{
    fn retire(&mut self){
        if let Some(mut owner)=self.owner.take(){owner.retire();}
        self.rows.clear();self.pending_choice=None;self.view.files.clear();self.view.preview=None;
        self.view.capture_complete=None;self.view.availability=Availability::Unavailable;
    }
}
impl Drop for Selected{fn drop(&mut self){self.retire();}}
#[derive(Default)]
pub(super) struct Controller{
    result:Option<ResultSummary>,result_view:Option<String>,tasks:Vec<HeldTask>,selected:Option<Selected>,
}
fn alias()->String{uuid::Uuid::new_v4().to_string()}
fn status(task:&ArchivedTask)->String{
    match task.status{
        TaskStatus::Pending=>"pending",TaskStatus::Claimed=>"claimed",TaskStatus::Running=>"running",
        TaskStatus::Succeeded=>"completed",TaskStatus::Failed=>"failed",TaskStatus::Cancelled=>"cancelled",
        TaskStatus::Interrupted=>"interrupted",TaskStatus::Invalidated=>"invalidated",
    }.into()
}
fn same_result(result:&ResultSummary,selection:&ResultSelection)->bool{
    result==&selection.summary&&selection.selected_unit_id==result.unit_id
}
fn inert_preview(bytes:&[u8])->InertPreview{
    match std::str::from_utf8(bytes){
        Ok(text)=>{
            let mut end=text.len().min(DISPLAY_TEXT_LIMIT);while !text.is_char_boundary(end){end-=1;}
            InertPreview::Text{text:super::safe_multiline(&text[..end]),truncated:end<text.len()}
        },
        Err(_)=>InertPreview::Binary{size:bytes.len()},
    }
}
impl Controller{
    pub(super) fn clear(&mut self){self.selected.take();self.tasks.clear();self.result=None;self.result_view=None;}
    /// Only called by the actual verified result-detail reply/commit owner.
    /// Binding a new result (even the same ID/revision) retires old aliases.
    pub(super) fn bind(&mut self,selection:&ResultSelection){
        self.clear();
        if selection.selected_unit_id!=selection.summary.unit_id{return}
        self.result=Some(selection.summary.clone());self.result_view=Some(alias());
        self.tasks=selection.manifest.contents.tasks.iter().map(|t|{
            // A row is an explicit lookup affordance, not proof of files.
            // Avoid replaying/verifying every task at bind; actual identity
            // validation occurs on the selected opaque option only.
            let identity=(t.status==TaskStatus::Succeeded&&t.revision>0&&t.ended_ms.is_some_and(|ms|ms>0)
                &&t.result_sha256.as_ref().is_some_and(|sha|sha.len()==64&&sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))))
                .then(||t.run_id.as_ref().filter(|r|!r.is_empty()).map(|run|(t.id.clone(),run.clone()))).flatten();
            HeldTask{option:TaskOption{id:alias(),title:super::safe(&t.title),status:status(t),selectable:identity.is_some()},identity}
        }).collect();
        if self.tasks.iter().map(|t|&t.option.id).collect::<std::collections::BTreeSet<_>>().len()!=self.tasks.len(){
            self.clear();
        }
    }
    pub(super) fn projection(&self,detail:&ResultSelection,page:usize)->Option<Projection>{
        if !same_result(self.result.as_ref()?,detail){return None}
        let page=page.min(self.tasks.len().div_ceil(TASK_PAGE).saturating_sub(1));
        Some(Projection{result_view:self.result_view.clone()?,page,total:self.tasks.len(),
            tasks:self.tasks.iter().skip(page*TASK_PAGE).take(TASK_PAGE).map(|t|t.option.clone()).collect(),
            attempt:self.selected.as_ref().map(|s|s.view.clone())})
    }
    pub(super) fn witness(&self,detail:&ResultSelection,result_view:&str)->bool{
        self.result.as_ref().is_some_and(|r|same_result(r,detail))&&self.result_view.as_deref()==Some(result_view)
    }
    pub(super) fn select(&mut self,detail:&ResultSelection,intent:Intent)->Option<PrepareWork>{
        let Intent::Select{result_view,task_choice}=intent else{return None};
        if !self.witness(detail,&result_view)||self.selected.as_ref().is_some_and(|s|matches!(s.view.availability,Availability::Preparing|Availability::Reading)){return None}
        let held=self.tasks.iter().find(|t|t.option.id==task_choice&&t.option.selectable)?;
        let (task,run)=held.identity.as_ref()?;
        // Recheck actual successful task/run in the exact selected archive;
        // the renderer's choice is an opaque alias, not an attempt UUID.
        let attempt=ArchivedAttemptIdentity::from_selection(detail,task,run).ok()?;
        let title=held.option.title.clone();let attempt_view=alias();
        self.selected.take();
        self.selected=Some(Selected{view:AttemptView{id:attempt_view.clone(),task_choice,title,availability:Availability::Preparing,
            capture_complete:None,files:vec![],preview:None},attempt:attempt.clone(),owner:None,rows:vec![],pending_choice:None});
        Some(PrepareWork{result_view,attempt_view,expected:detail.summary.clone(),attempt})
    }
    pub(super) fn install(&mut self,detail:&ResultSelection,mut reply:PreparedReply)->bool{
        if !self.witness(detail,&reply.result_view){if let Some(mut o)=reply.owner.take(){o.retire();}return false}
        let Some(s)=self.selected.as_mut().filter(|s|s.view.id==reply.attempt_view&&s.view.availability==Availability::Preparing
            &&s.attempt==reply.attempt)else{if let Some(mut o)=reply.owner.take(){o.retire();}return false};
        let Some(mut owner)=reply.owner.take()else{s.retire();return true};
        if owner.attempt()!=&s.attempt||owner.choices().any(|row|row.scope!=ArchivedEvidenceScope::TaskAttempt){
            owner.retire();s.retire();return true
        }
        let rows=owner.choices().cloned().collect::<Vec<_>>();
        if rows.is_empty()||rows.len()>litshop_research::research_result::MAX_RESULT_FILES||
            rows.iter().map(|r|&r.choice_id).collect::<std::collections::BTreeSet<_>>().len()!=rows.len(){
            owner.retire();s.retire();return true
        }
        s.view.capture_complete=Some(owner.capture_complete());s.rows=rows;
        s.view.files=s.rows.iter().map(|r|FileOffer{id:r.choice_id.clone(),relative_path:super::safe(&r.display_path),role:r.role,size:r.size,can_read:r.size<=FILE_READ_LIMIT}).collect();
        s.owner=Some(owner);s.view.availability=Availability::Ready;true
    }
    pub(super) fn take_read(&mut self,detail:&ResultSelection,intent:Intent)->Option<ReadWork>{
        let Intent::Read{result_view,attempt_view,file_choice}=intent else{return None};
        if !self.witness(detail,&result_view){return None}
        let s=self.selected.as_mut().filter(|s|s.view.id==attempt_view&&s.view.availability==Availability::Ready)?;
        if !s.view.files.iter().any(|r|r.id==file_choice&&r.can_read){return None}
        let row=s.rows.iter().find(|r|r.choice_id==file_choice&&r.scope==ArchivedEvidenceScope::TaskAttempt&&r.size<=FILE_READ_LIMIT)?.clone();
        let Some(owner)=s.owner.take()else{s.retire();return None};
        if !owner.choices().any(|c|c==&row){let mut owner=owner;owner.retire();s.retire();return None}
        s.pending_choice=Some(file_choice.clone());s.view.availability=Availability::Reading; s.view.preview=None;
        Some(ReadWork{result_view,attempt_view,file_choice,expected:row,attempt:s.attempt.clone(),owner})
    }
    pub(super) fn install_read(&mut self,detail:&ResultSelection,mut reply:ReadReply)->bool{
        if !self.witness(detail,&reply.result_view){if let Some(mut o)=reply.owner.take(){o.retire();}return false}
        let Some(s)=self.selected.as_mut().filter(|s|s.view.id==reply.attempt_view&&s.view.availability==Availability::Reading
            &&s.pending_choice.as_deref()==Some(&reply.file_choice)&&s.attempt==reply.attempt)else{
            if let Some(mut o)=reply.owner.take(){o.retire();}return false
        };
        let Some(mut owner)=reply.owner.take()else{s.retire();return true};
        let Some(preview)=reply.preview.take()else{owner.retire();s.retire();return true};
        if owner.attempt()!=&s.attempt||owner.choices().any(|r|r.choice_id==reply.file_choice){
            owner.retire();s.retire();return true
        }
        if !s.rows.iter().any(|r|r.choice_id==reply.file_choice&&super::safe(&r.display_path)==preview.relative_path){
            owner.retire();s.retire();return true
        }
        if let Some(row)=s.view.files.iter_mut().find(|r|r.id==reply.file_choice){row.can_read=false;}
        s.pending_choice=None;s.owner=Some(owner);s.view.preview=Some(preview);s.view.availability=Availability::Ready;true
    }
    pub(super) fn fail_pending(&mut self){
        if let Some(s)=self.selected.as_mut().filter(|s|matches!(s.view.availability,Availability::Preparing|Availability::Reading)){s.retire();}
    }
}
pub(super) struct PrepareWork{result_view:String,attempt_view:String,expected:ResultSummary,attempt:ArchivedAttemptIdentity}
pub(super) struct PreparedReply{result_view:String,attempt_view:String,attempt:ArchivedAttemptIdentity,owner:Option<SealedTaskArtifactOwner>}
impl PrepareWork{
    /// Local project identity comes from the verified archive and the actual
    /// owner-controlled project base, never an archive/renderer path. A known
    /// publication target can supply its already held native root.
    pub(super) fn run(self,library:&Library,held_project_root:Option<PathBuf>,current:&dyn Fn()->bool)->PreparedReply{
        let owner=(||->anyhow::Result<Option<SealedTaskArtifactOwner>>{
            anyhow::ensure!(current()&&uuid::Uuid::parse_str(&self.attempt.project_id).is_ok_and(|id|!id.is_nil()&&id.to_string()==self.attempt.project_id),"Archived project unavailable");
            let root=match held_project_root{Some(root)=>root,None=>default_project_base()?.join(&self.attempt.project_id)};
            let project=StudyProject::open(&root,library.root())?;
            let snapshot=project.snapshot()?;
            anyhow::ensure!(snapshot.id==self.attempt.project_id&&current(),"Archived project unavailable");
            research_result_service::prepare_sealed_task_artifacts(library,&project,&snapshot,&self.expected,&self.attempt,true,current)
        })().ok().flatten();
        PreparedReply{result_view:self.result_view,attempt_view:self.attempt_view,attempt:self.attempt,owner}
    }
}
pub(super) struct ReadWork{result_view:String,attempt_view:String,file_choice:String,expected:ArchivedAttemptEvidenceChoice,attempt:ArchivedAttemptIdentity,owner:SealedTaskArtifactOwner}
pub(super) struct ReadReply{result_view:String,attempt_view:String,file_choice:String,attempt:ArchivedAttemptIdentity,owner:Option<SealedTaskArtifactOwner>,preview:Option<PreviewView>}
impl ReadWork{
    pub(super) fn run(mut self,library:&Library,current:&dyn Fn()->bool)->ReadReply{
        let preview=self.owner.read_choice(library,&self.file_choice,FILE_READ_LIMIT,true,current).ok()
            .filter(|r|current()&&r.attempt==self.attempt&&r.offer==self.expected&&r.offer.scope==ArchivedEvidenceScope::TaskAttempt)
            .map(|r|PreviewView{relative_path:super::safe(&r.offer.display_path),content:inert_preview(&r.bytes)});
        let owner=if preview.is_some(){Some(self.owner)}else{self.owner.retire();None};
        ReadReply{result_view:self.result_view,attempt_view:self.attempt_view,file_choice:self.file_choice,attempt:self.attempt,owner,preview}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn preview_is_inert_bounded_and_preserves_line_boundaries(){
        assert_eq!(inert_preview(b"abc\r\ndef"),InertPreview::Text{text:"abc\ndef".into(),truncated:false});
        assert_eq!(inert_preview(&[255]),InertPreview::Binary{size:1});
        let long="中".repeat(DISPLAY_TEXT_LIMIT);
        match inert_preview(long.as_bytes()){InertPreview::Text{text,truncated}=>{assert!(truncated&&text.len()<=DISPLAY_TEXT_LIMIT&&text.is_char_boundary(text.len()));},_=>panic!("text")}
        assert_eq!(inert_preview(b"<script>abc</script>"),InertPreview::Text{text:"<script>abc</script>".into(),truncated:false});
    }
    fn selection()->ResultSelection{
        use litshop_research::research_result::{ArchiveContents,ArchivedFile,ResearchResultManifest};
        let id=||uuid::Uuid::new_v4().to_string();
        let project=id();let unit=id();
        let tasks=vec![
            ArchivedTask{id:id(),title:"Verified fixture".into(),revision:4,dependencies:vec![],status:TaskStatus::Succeeded,run_id:Some(id()),ended_ms:Some(20),result_sha256:Some("a".repeat(64))},
            ArchivedTask{id:id(),title:"Incomplete fixture".into(),revision:4,dependencies:vec![],status:TaskStatus::Failed,run_id:Some(id()),ended_ms:Some(30),result_sha256:None},
        ];
        let files=vec![ArchivedFile{path:"report.md".into(),role:ResultFileRole::FinalReport,attachment_id:id(),size:1,sha256:"b".repeat(64)}];
        let contents=ArchiveContents{title:"Result".into(),project_id:project.clone(),workspace_id:project.clone(),project_generation:2,schedule_revision:4,
            references:vec![],tasks,todos:vec![],remote_workspace_snapshot:None,files,proposal_id:None,resident_service:None};
        let reviewed="c".repeat(64);
        let manifest=ResearchResultManifest{schema:1,unit_id:unit.clone(),unit_revision:2,contents,reviewed_sha256:reviewed.clone(),owner_confirmed_ms:40};
        let summary=ResultSummary{unit_id:unit.clone(),revision:2,title:"Result".into(),project_id:project,project_generation:2,schedule_revision:4,
            report_path:"report.md".into(),file_count:1,total_bytes:1,owner_confirmed_ms:40,review_sha256:reviewed};
        // A pure controller proof only: this intentionally does not claim an
        // existing verified library unit, or mint actual task-file receipts.
        ResultSelection{summary,manifest,selected_unit_id:unit}
    }
    #[test]fn opaque_current_result_and_attempt_selection_never_uses_group_file_fallback(){
        let detail=selection();
        let mut state=Controller::default();assert!(state.projection(&detail,0).is_none());
        state.bind(&detail);let p=state.projection(&detail,0).unwrap();
        assert_eq!(p.total,2);assert!(p.attempt.is_none());
        assert!(p.tasks[0].selectable);assert!(!p.tasks[1].selectable);
        let visible=serde_json::to_string(&p).unwrap();
        assert!(!visible.contains(&detail.summary.project_id));
        assert!(!visible.contains(&detail.manifest.contents.tasks[0].id));
        assert!(!visible.contains(detail.manifest.contents.tasks[0].run_id.as_ref().unwrap()));
        assert!(!visible.contains("report.md")); // group evidence is separate
        assert!(state.select(&detail,Intent::Select{result_view:p.result_view.clone(),task_choice:detail.manifest.contents.tasks[0].id.clone()}).is_none());
        assert!(state.select(&detail,Intent::Select{result_view:p.result_view.clone(),task_choice:p.tasks[1].id.clone()}).is_none());
        let intent=Intent::Select{result_view:p.result_view.clone(),task_choice:p.tasks[0].id.clone()};
        let work=state.select(&detail,intent.clone()).unwrap();
        assert!(state.select(&detail,intent.clone()).is_none()); // in-flight once
        let attempt=state.projection(&detail,0).unwrap().attempt.unwrap();
        assert_eq!(attempt.availability,Availability::Preparing);assert!(attempt.files.is_empty());
        assert!(state.take_read(&detail,Intent::Read{result_view:p.result_view.clone(),attempt_view:attempt.id.clone(),file_choice:"report.md".into()}).is_none());
        assert!(state.install(&detail,PreparedReply{result_view:work.result_view,attempt_view:work.attempt_view,attempt:work.attempt,owner:None}));
        let missing=state.projection(&detail,0).unwrap().attempt.unwrap();
        assert_eq!(missing.availability,Availability::Unavailable);assert!(missing.files.is_empty());assert!(missing.preview.is_none());
        let work=state.select(&detail,intent.clone()).unwrap(); // a fresh explicit owner choice
        state.bind(&detail); // re-open same exact result retires the old view
        assert!(!state.install(&detail,PreparedReply{result_view:work.result_view,attempt_view:work.attempt_view,attempt:work.attempt,owner:None}));
        assert!(state.select(&detail,intent).is_none());assert!(state.projection(&detail,0).unwrap().attempt.is_none());
        state.clear();assert!(state.projection(&detail,0).is_none());
    }

}
