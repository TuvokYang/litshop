//! Owner-reviewed research result packages. The only publication is an ordinary
//! fully verified .lit unit on the Core writer, sealed as a new immutable ID.
//! Not an agent tool, arbitrary workspace export, scientific certification, or
//! workspace/server synchronization operation.
use crate::{
    study_project::{StudyProject, StudyReference, StudySnapshot},
    study_scheduler::{ResidentResultWitness,ResultCompletion,StudyStore,TaskStatus,TodoStatus},
    study_workspace::{RelativePath, WorkspaceLease, WorkspaceRights, MAX_READ_BYTES},
};
use anyhow::{ensure, Context, Result};
use litshop_core::{ImportUnitStage, Library, Metadata, UnitManifest,
    RESEARCH_RESULT_ITEM_TYPE, RESEARCH_RESULT_MANIFEST_KEY, RESEARCH_RESULT_DIGEST_KEY,
    MAX_RESEARCH_RESULT_MANIFEST_BYTES};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{collections::BTreeSet,fs,io::{Read,Write},time::{SystemTime,UNIX_EPOCH}};
use uuid::Uuid;

pub const MAX_RESULT_FILES:usize=128;
pub const MAX_RESULT_FILE_BYTES:usize=8*1024*1024;
pub const MAX_RESULT_TOTAL_BYTES:usize=128*1024*1024;

fn hash(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn is_hash(s:&str)->bool{s.len()==64&&s.bytes().all(|v|v.is_ascii_digit()||(b'a'..=b'f').contains(&v))}
fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s)}
fn text(s:&str,cap:usize)->bool{!s.trim().is_empty()&&s.len()<=cap&&!s.chars().any(char::is_control)}
fn ms()->Result<u64>{Ok(u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?)}

/// Explicit selections only; no recursive directory export. Known sensitive
/// and transient names are denied; the owner must also review file contents
/// for secrets (no filename rule can prove arbitrary source is secret-free).
pub(crate) fn reviewed_path(path:&str)->Result<RelativePath>{
    let p=RelativePath::new(path)?;
    for part in path.split('/'){
        let x=part.to_ascii_lowercase();
        ensure!(!x.starts_with('.')&&!matches!(x.as_str(),"tmp"|"temp"|"cache"|"node_modules"|"target"|"credentials"|"secrets"|"id_rsa"|"id_ed25519")
            &&![".pem",".key",".p12",".pfx",".kdbx",".env",".tmp",".bak"].iter().any(|suffix|x.ends_with(suffix))
            &&!["credential","secret","password","apikey","api_key","access_token","refresh_token"].iter().any(|word|x.contains(word)),
            "Sensitive or transient workspace path excluded from research archive");
    }
    Ok(p)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ResultFileRole{FinalReport,Source,Script,DependencyManifest,Input,Output,Evidence}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ResultFileSelection{pub path:String,pub role:ResultFileRole}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedFile{
    pub path:String,pub role:ResultFileRole,pub attachment_id:String,pub size:u64,pub sha256:String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedTask{
    pub id:String,pub title:String,pub revision:u64,pub dependencies:Vec<String>,
    pub status:TaskStatus,pub run_id:Option<String>,pub ended_ms:Option<u64>,
    pub result_sha256:Option<String>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedTodo{pub id:String,pub task_id:String,pub title:String,pub revision:u64,pub status:TodoStatus,pub ended_ms:Option<u64>}
/// All portable identity is logical, not host filesystem or process identity.
/// The present project model has exactly one managed workspace per project,
/// so the stable workspace ID equals the project UUID.
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSnapshotRef{pub workspace_id:String,pub revision_id:String,pub manifest_sha256:String}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveContents{
    pub title:String,pub project_id:String,pub workspace_id:String,pub project_generation:u64,
    pub schedule_revision:u64,pub references:Vec<StudyReference>,pub tasks:Vec<ArchivedTask>,pub todos:Vec<ArchivedTodo>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub remote_workspace_snapshot:Option<WorkspaceSnapshotRef>,
    pub files:Vec<ArchivedFile>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub proposal_id:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub resident_service:Option<ResidentResultWitness>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivePreview{
    pub schema:u32,pub unit_id:String,pub unit_revision:u64,pub contents:ArchiveContents,
}
impl ArchivePreview{
    pub fn review_sha256(&self)->Result<String>{Ok(hash(&serde_json::to_vec(self)?))}
    fn validate(&self)->Result<()>{
        let c=&self.contents;
        ensure!(self.schema==1&&uuid(&self.unit_id)&&self.unit_revision>1&&uuid(&c.project_id)&&c.workspace_id==c.project_id&&
            c.project_generation>0&&c.schedule_revision>0&&text(&c.title,512)&&c.title.trim()==c.title,"Invalid result package identity");
        if let Some(id)=&c.proposal_id{ensure!(uuid(id),"Invalid result proposal identity");}
        if let Some(remote)=&c.remote_workspace_snapshot{
            ensure!(remote.workspace_id==c.workspace_id&&uuid(&remote.revision_id)&&is_hash(&remote.manifest_sha256),"Invalid remote workspace snapshot pointer");
        }
        ensure!(!c.files.is_empty()&&c.files.len()<=MAX_RESULT_FILES&&c.files.iter().filter(|x|x.role==ResultFileRole::FinalReport).count()==1,
            "Exactly one final report and explicitly selected evidence required");
        let mut paths=BTreeSet::new();let mut attachments=BTreeSet::new();let mut size=0u64;
        for f in &c.files{
            reviewed_path(&f.path)?;
            ensure!(paths.insert(f.path.to_lowercase())&&uuid(&f.attachment_id)&&attachments.insert(f.attachment_id.as_str())
                &&is_hash(&f.sha256)&&f.size>0&&f.size<=MAX_RESULT_FILE_BYTES as u64,"Invalid or colliding result evidence");
            size=size.checked_add(f.size).context("Result archive size overflow")?;
        }
        ensure!(size<=MAX_RESULT_TOTAL_BYTES as u64,"Result archive exceeds total evidence budget");
        ensure!(!c.tasks.is_empty()&&c.tasks.len()<=crate::study_scheduler::MAX_STUDY_TASKS
            &&c.tasks.iter().any(|t|t.status==TaskStatus::Succeeded),"Research has no completed active task");
        if let Some(service)=&c.resident_service{
            ensure!(service.project_id==c.project_id&&uuid(&service.task_id)&&uuid(&service.coordinator_epoch)
                &&is_hash(&service.schedule_sha256)&&service.authority_generation>0&&service.authority_generation<=c.project_generation
                &&service.delegation_sequence>0&&service.delegation_sequence<=service.task_revision
                &&service.task_revision<=c.schedule_revision
                &&service.reservation_sequence.is_none_or(|s|s>=service.delegation_sequence&&s<=service.task_revision)
                &&service.assignment_sequence.is_none_or(|s|s>service.reservation_sequence.unwrap_or(service.delegation_sequence)&&s<=c.schedule_revision)
                &&(service.assignment_sequence.is_some()||service.reservation_sequence==Some(service.task_revision)&&service.status==TaskStatus::Pending&&service.attempt_count==0)
                &&matches!(service.status,TaskStatus::Pending|TaskStatus::Cancelled|TaskStatus::Interrupted|TaskStatus::Failed),
                "Invalid quiescent resident proof");
            let task=c.tasks.iter().find(|t|t.id==service.task_id).context("Missing archived resident task")?;
            ensure!(task.revision==service.task_revision&&task.status==service.status&&task.dependencies.is_empty()
                &&task.run_id.as_ref().is_none_or(|id|uuid(id))
                &&task.result_sha256.as_ref().is_none_or(|s|is_hash(s))
                &&task.ended_ms.is_none_or(|m|m>0)
                &&(task.status!=TaskStatus::Pending||task.run_id.is_none()&&task.ended_ms.is_none()&&task.result_sha256.is_none())
                &&(task.run_id.is_none()||service.attempt_count>0&&task.ended_ms.is_some())
                &&(!matches!(task.status,TaskStatus::Interrupted|TaskStatus::Failed)||task.run_id.is_some()&&task.ended_ms.is_some()&&service.attempt_count>0)
                &&(task.status!=TaskStatus::Cancelled||task.run_id.is_some()||service.reservation_sequence.is_none()&&task.ended_ms.is_none())
                &&!c.tasks.iter().any(|t|t.status!=TaskStatus::Invalidated&&t.dependencies.contains(&service.task_id)),
                "Archived resident state or dependency differs");
        }
        let is_service=|id:&str|c.resident_service.as_ref().is_some_and(|r|r.task_id==id);
        let mut ids=BTreeSet::new();
        for t in &c.tasks{
            ensure!(uuid(&t.id)&&ids.insert(t.id.as_str())&&text(&t.title,512)&&t.revision>0&&
                (is_service(&t.id)||t.status==TaskStatus::Invalidated||t.status==TaskStatus::Succeeded&&t.run_id.as_deref().is_some_and(uuid)
                    &&t.ended_ms.is_some_and(|v|v>0)&&t.result_sha256.as_deref().is_some_and(is_hash)),
                "Research task is not completed or lacks exact attempt evidence");
        }
        let active=c.tasks.iter().filter(|t|t.status==TaskStatus::Succeeded).map(|t|t.id.as_str()).collect::<BTreeSet<_>>();
        for t in &c.tasks{
            let mut deps=BTreeSet::new();
            ensure!(t.dependencies.len()<=crate::study_scheduler::MAX_STUDY_DEPENDENCIES&&t.dependencies.iter().all(|d|
                d!=&t.id&&ids.contains(d.as_str())&&deps.insert(d.as_str())&&(t.status==TaskStatus::Invalidated||active.contains(d.as_str()))),
                "Invalid archive task dependency");
        }
        // Verify success DAG independently, including adversarial imported metadata.
        let mut done=BTreeSet::new();
        loop{
            let before=done.len();
            for t in c.tasks.iter().filter(|t|t.status==TaskStatus::Succeeded){
                if t.dependencies.iter().all(|d|done.contains(d.as_str())){done.insert(t.id.as_str());}
            }
            if done.len()==before{break;}
        }
        ensure!(done.len()==active.len(),"Cyclic completed task graph");
        ensure!(c.todos.len()<=crate::study_scheduler::MAX_STUDY_TODOS,"Too many archive TODOs");
        let mut todo_ids=BTreeSet::new();
        for t in &c.todos{
            ensure!(uuid(&t.id)&&todo_ids.insert(t.id.as_str())&&ids.contains(t.task_id.as_str())&&text(&t.title,512)&&t.revision>0&&
                (!active.contains(t.task_id.as_str())&&!is_service(&t.task_id)||matches!(t.status,TodoStatus::Done|TodoStatus::Invalidated)),
                "Active task has unresolved checklist");
        }
        ensure!(c.references.len()<=crate::study_project::MAX_PROJECT_REFERENCES,"Too many references");
        let mut references=BTreeSet::new();let mut n=0usize;
        for r in &c.references{
            ensure!(uuid(&r.id)&&references.insert(r.id.as_str())&&!r.history.is_empty(),"Invalid result reference");
            n=n.checked_add(r.history.len()).context("Reference history overflow")?;
            ensure!(n<=crate::study_project::MAX_REFERENCE_VERSIONS,"Too many reference versions");
            let mut prev=0u64;
            for v in &r.history{
                ensure!(prev<v.generation&&v.generation<=c.project_generation,"Reference generation differs");
                prev=v.generation;v.literature.validate()?;
                if let Some(url)=&v.literature.url{
                    let u=url::Url::parse(url)?;
                    // Retain original DOI/URL exactly; refuse known signed or
                    // credential-bearing URLs, rather than leaking or editing.
                    ensure!(u.username().is_empty()&&u.password().is_none()&&!u.query_pairs().any(|(k,_)|{
                        let k=k.to_ascii_lowercase();
                        matches!(k.as_str(),"token"|"access_token"|"refresh_token"|"api_key"|"apikey"|"key"|"password"|"auth"|"session"|"sid"|"signature"|"credential")
                            ||k.starts_with("x-amz-")||k.starts_with("x-goog-")
                    }),"Reference URL contains a credential-like query");
                }
            }
        }
        ensure!(serde_json::to_vec(self)?.len()<=MAX_RESEARCH_RESULT_MANIFEST_BYTES-2048,"Result review exceeds manifest budget");
        Ok(())
    }
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResearchResultManifest{
    // Flat seal fields are deliberately validated by Core too.
    pub schema:u32,pub unit_id:String,pub unit_revision:u64,
    pub contents:ArchiveContents,pub reviewed_sha256:String,pub owner_confirmed_ms:u64,
}
impl ResearchResultManifest{
    fn preview(&self)->ArchivePreview{ArchivePreview{schema:self.schema,unit_id:self.unit_id.clone(),unit_revision:self.unit_revision,contents:self.contents.clone()}}
    pub fn from_unit(m:&UnitManifest)->Result<Self>{
        ensure!(!m.deleted&&m.metadata.item_type.as_deref()==Some(RESEARCH_RESULT_ITEM_TYPE),"Not a live archived research result");
        let raw=m.metadata.extra.get(RESEARCH_RESULT_MANIFEST_KEY).context("Missing research result manifest")?;
        let sha=m.metadata.extra.get(RESEARCH_RESULT_DIGEST_KEY).context("Missing result seal")?;
        ensure!(raw.len()<=MAX_RESEARCH_RESULT_MANIFEST_BYTES&&hash(raw.as_bytes())==*sha,"Result seal checksum mismatch");
        let result:Self=serde_json::from_str(raw)?;
        ensure!(serde_json::to_string(&result)?==*raw,"Noncanonical archive manifest");
        let review=result.preview();review.validate()?;
        ensure!(review.review_sha256()?==result.reviewed_sha256&&result.owner_confirmed_ms>0&&result.unit_id==m.id&&result.unit_revision==m.revision&&
            result.contents.title==m.title&&result.contents.files.len()==m.attachments.len()&&m.notes.is_empty()&&m.annotations.is_empty()&&m.deltas.is_empty()&&m.merge_branches.is_empty()&&m.ocr_corrections.is_empty(),
            "Result archive closure differs from sealed review");
        for f in &result.contents.files{
            let a=m.attachments.iter().find(|a|a.id==f.attachment_id).context("Archived attachment missing")?;
            ensure!(a.version==1&&a.resources.is_empty()&&a.size==f.size&&a.sha256==f.sha256&&a.file_name==f.path.rsplit('/').next().unwrap_or(""),
                "Archived attachment differs from reviewed bytes");
        }
        Ok(result)
    }
    /// No provider paths, automatic execution, or authority to restore. The
    /// archive contains exact selected files; other working state is unknown.
    /// Restoration of verified archived bytes and generation of extra state
    /// are distinct operations on a new independently reviewed workspace.
    pub fn recovery_plan(&self)->ArchiveRecoveryPlan{
        ArchiveRecoveryPlan{project_id:self.contents.project_id.clone(),workspace_id:self.contents.workspace_id.clone(),
            result_unit_id:self.unit_id.clone(),preferred_remote_snapshot:self.contents.remote_workspace_snapshot.clone(),exact_archived_files:self.contents.files.clone(),unknown_unarchived_workspace_state:true}
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ArchiveRecoveryPlan{
    pub project_id:String,pub workspace_id:String,pub result_unit_id:String,
    /// Preferred exact snapshot only after the sync service independently verifies its manifest and payload hashes.
    pub preferred_remote_snapshot:Option<WorkspaceSnapshotRef>,pub exact_archived_files:Vec<ArchivedFile>,
    /// A subsequent explicit owner-approved generative task may reconstruct
    /// missing unarchived state beside the restored files; it never modifies
    /// the original result nor claims byte equality without evidence.
    pub unknown_unarchived_workspace_state:bool,
}

/// Opaque owner review. Holding it never makes a canonical unit visible.
/// Drop/deny destroys only the private disposable import stage.
pub struct ResearchArchiveReview{
    origin:StudyProject,project:StudySnapshot,completion:ResultCompletion,workspace:WorkspaceLease,
    stage:ImportUnitStage,preview:ArchivePreview,
}
fn completed_review(store:&StudyStore,project:&StudyProject,snapshot:&StudySnapshot)->Result<ResultCompletion>{
    ensure!(store.root()==project.root().join("schedule"),"Scheduler belongs to another project");
    store.result_completion(&snapshot.id,snapshot.generation)
}
fn read_exact(lease:&WorkspaceLease,path:&RelativePath,current:&dyn Fn()->bool)->Result<(Vec<u8>,String)>{
    ensure!(current(),"Archive evidence read cancelled");
    let first=lease.read(path,0,MAX_READ_BYTES)?;
    let total=usize::try_from(first.total_bytes)?;
    ensure!(total>0&&total<=MAX_RESULT_FILE_BYTES&&first.path==path.as_str()&&first.offset==0&&is_hash(&first.sha256),"Result file exceeds archive budget or is empty");
    let digest=first.sha256;let mut bytes=first.bytes;
    ensure!(bytes.len()==total.min(MAX_READ_BYTES),"Incomplete archive read");
    while bytes.len()<total{
        ensure!(current(),"Archive evidence read cancelled");
        let offset=bytes.len();let remaining=(total-offset).min(MAX_READ_BYTES);
        let part=lease.read(path,offset as u64,remaining)?;
        ensure!(part.path==path.as_str()&&part.offset==offset as u64&&part.total_bytes==total as u64&&part.sha256==digest&&part.bytes.len()==remaining,
            "Workspace file changed during review");
        bytes.extend(part.bytes);
    }
    ensure!(current()&&hash(&bytes)==digest,"Result evidence read cancelled or digest differs");
    Ok((bytes,digest))
}
impl ResearchArchiveReview{
    /// Requires owner approval for exact selection reads, separately from
    /// publication. A native UI/host shows the full review before archive.
    pub fn prepare(library:&Library,project:&StudyProject,store:&StudyStore,title:&str,selected:Vec<ResultFileSelection>,read_approved:bool,current:&dyn Fn()->bool)->Result<Self>{
        Self::prepare_with_snapshot(library,project,store,title,selected,None,read_approved,current)
    }
    /// The optional pointer is merely a reviewed stable reference. No network
    /// call or existence assertion is made by this local archiving module.
    pub fn prepare_with_snapshot(library:&Library,project:&StudyProject,store:&StudyStore,title:&str,selected:Vec<ResultFileSelection>,remote_workspace_snapshot:Option<WorkspaceSnapshotRef>,read_approved:bool,current:&dyn Fn()->bool)->Result<Self>{
        ensure!(read_approved&&current()&&text(title,512)&&title.trim()==title&&library.root()==project.bound_library(),"Explicit selected evidence read and current project/library required");
        ensure!(!selected.is_empty()&&selected.len()<=MAX_RESULT_FILES&&selected.iter().filter(|f|f.role==ResultFileRole::FinalReport).count()==1,"Select exactly one final report");
        let mut selected_paths=BTreeSet::new();
        for f in &selected{reviewed_path(&f.path)?;ensure!(selected_paths.insert(f.path.to_lowercase()),"Duplicate result path");}
        let p=project.snapshot()?;let completion=completed_review(store,project,&p)?;let dashboard=&completion.dashboard;
        let workspace=project.review_workspace()?.approve(read_approved,WorkspaceRights::READ_ONLY)?;
        ensure!(workspace.project_id().to_string()==p.id,"Workspace belongs to another project");
        let mut stage=library.begin_import_unit(title)?;
        let mut files=Vec::with_capacity(selected.len());let mut total=0usize;
        for selection in selected{
            ensure!(current(),"Archive review cancelled");
            let path=reviewed_path(&selection.path)?;
            let (bytes,digest)=read_exact(&workspace,&path,current)?;
            total=total.checked_add(bytes.len()).context("Archive size overflow")?;
            ensure!(total<=MAX_RESULT_TOTAL_BYTES,"Archive exceeds total file budget");
            let local=tempfile::tempdir()?;
            let path=local.path().join(path.as_str().rsplit('/').next().unwrap_or(""));
            let mut f=fs::OpenOptions::new().create_new(true).write(true).open(&path)?;
            f.write_all(&bytes)?;f.sync_all()?;drop(f);
            stage.add_attachment_checked(&path,&||{ensure!(current(),"Archive review cancelled");workspace.check_current()})?;
            let m=stage.load()?;let a=m.attachments.last().context("Private stage lost attachment")?;
            ensure!(a.sha256==digest&&a.size==bytes.len() as u64,"Staged evidence changed");
            files.push(ArchivedFile{path:selection.path,role:selection.role,attachment_id:a.id.clone(),size:a.size,sha256:digest});
        }
        let tasks=dashboard.schedule.tasks.iter().map(|t|{
            let timeline=dashboard.timelines.get(&t.id);
            ArchivedTask{id:t.id.clone(),title:t.title.clone(),revision:t.revision,dependencies:t.dependencies.clone(),status:t.status,
                run_id:timeline.and_then(|t|t.last_run.clone()),ended_ms:timeline.and_then(|t|t.ended_ms),
                result_sha256:t.last_output.as_ref().map(|v|hash(v.as_bytes()))}
        }).collect();
        let todos=dashboard.todos.iter().map(|t|ArchivedTodo{id:t.id.clone(),task_id:t.task_id.clone(),title:t.title.clone(),revision:t.revision,status:t.status,ended_ms:t.ended_ms.or(t.invalidated_ms)}).collect();
        let preview=ArchivePreview{schema:1,unit_id:stage.id().into(),unit_revision:stage.load()?.revision.checked_add(1).context("Archive revision overflow")?,
            contents:ArchiveContents{title:title.into(),project_id:p.id.clone(),workspace_id:p.id.clone(),project_generation:p.generation,schedule_revision:dashboard.schedule.revision,
                references:p.references.clone(),tasks,todos,files,remote_workspace_snapshot,proposal_id:None,resident_service:completion.resident_service.clone()}};
        preview.validate()?;
        ensure!(current()&&project.snapshot()?==p&&completed_review(store,project,&p)?==completion,"Research changed during review");
        Ok(Self{origin:project.clone(),project:p,completion,workspace,stage,preview})
    }
    pub fn preview(&self)->&ArchivePreview{&self.preview}
    /// Only the reviewed owner-proposal service can attach this ID. It is
    /// committed into the preview digest and immutable canonical seal.
    pub(crate) fn bind_proposal(mut self,id:&str)->Result<Self>{
        ensure!(self.preview.contents.proposal_id.is_none()&&uuid(id),"Invalid result proposal binding");
        self.preview.contents.proposal_id=Some(id.into());self.preview.validate()?;Ok(self)
    }
    /// Owner-local preview of an exact selected file in the staged review.
    /// Revalidate the same handle-relative bytes against the original hash.
    /// No arbitrary workspace path or unselected sibling is disclosed.
    pub(crate) fn review_selected_file(&self,relative:&str,approved:bool,current:&dyn Fn()->bool)->Result<Vec<u8>>{
        ensure!(approved&&current(),"Explicit selected evidence review required");
        let path=reviewed_path(relative)?;
        let selected=self.preview.contents.files.iter().find(|f|f.path==path.as_str()).context("File was not selected for this archive review")?;
        self.workspace.check_current()?;
        let (bytes,digest)=read_exact(&self.workspace,&path,current)?;
        ensure!(digest==selected.sha256&&bytes.len() as u64==selected.size&&current(),"Selected evidence changed; review again");
        self.workspace.check_current()?;
        Ok(bytes)
    }
    /// Consumes the private reviewed stage. A failed or denied publication is
    /// not silently retried; caller retains the preview unit ID and inspects
    /// Core recovery if the canonical rename may already have committed.
    pub fn archive(self,library:&mut Library,project:&StudyProject,store:&StudyStore,expected_review_sha256:&str,approved:bool,current:&dyn Fn()->bool)->Result<String>{
        ensure!(approved&&current()&&self.preview.review_sha256()?==expected_review_sha256&&library.root()==project.bound_library()&&self.origin.root()==project.root(),"Explicit exact reviewed archive approval required");
        ensure!(completed_review(store,project,&self.project)?==self.completion,"Research scheduler changed after review");
        if let Some(id)=&self.preview.contents.proposal_id{
            let p=crate::research_result_tools::proposal_current(project,store,id)?;
            ensure!(crate::research_result_tools::proposal_matches(&p,&self.preview),"Result proposal changed after review");
            // Same sole writer is held continuously through canonical
            // publication. A prior successful rename cannot be overlooked.
            crate::research_result_tools::ensure_proposal_unpublished(library,&self.project.id,id,current)?;
        }
        self.origin.try_with_reviewed_snapshot(&self.project,||{
            self.workspace.check_current()?;
            for evidence in &self.preview.contents.files{
                ensure!(current(),"Archive cancelled");
                let (bytes,digest)=read_exact(&self.workspace,&reviewed_path(&evidence.path)?,current)?;
                ensure!(digest==evidence.sha256&&bytes.len() as u64==evidence.size,"Selected workspace evidence changed; review again");
            }
            let manifest=ResearchResultManifest{schema:1,unit_id:self.preview.unit_id.clone(),unit_revision:self.preview.unit_revision,
                contents:self.preview.contents.clone(),reviewed_sha256:expected_review_sha256.into(),owner_confirmed_ms:ms()?};
            let raw=serde_json::to_string(&manifest)?;
            ensure!(raw.len()<=MAX_RESEARCH_RESULT_MANIFEST_BYTES,"Result manifest exceeds budget");
            let metadata=Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),extra:std::collections::BTreeMap::from([
                (RESEARCH_RESULT_MANIFEST_KEY.into(),raw.clone()),(RESEARCH_RESULT_DIGEST_KEY.into(),hash(raw.as_bytes()))]),..Metadata::default()};
            let id=library.publish_reviewed_research_result_checked(self.stage,metadata,expected_review_sha256,approved,&||{ensure!(current(),"Archive cancelled");self.workspace.check_current()})?;
            let published=ResearchResultManifest::from_unit(&library.load(&id)?)?;
            ensure!(published==manifest,"Canonical published result differs; inspect Core recovery");
            Ok(id)
        })
    }
}
/// Owner-reviewed read only; the return value may be used by a separate
/// reviewed workspace restoration transaction. Never emits unknown paths or
/// reads arbitrary files. Does not create or modify any workspace.
pub fn read_archived_file(library:&Library,id:&str,relative:&str,approved:bool)->Result<Vec<u8>>{
    ensure!(approved,"Explicit archive evidence read required");
    let m=library.load(id)?;let manifest=ResearchResultManifest::from_unit(&m)?;
    let path=reviewed_path(relative)?;
    let evidence=manifest.contents.files.iter().find(|f|f.path==path.as_str()).context("File was not archived; it cannot be exactly restored from this .lit")?;
    let file=library.verified_attachment_path(id,&evidence.attachment_id)?;
    let mut bytes=Vec::new();fs::File::open(file)?.take(evidence.size+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64==evidence.size&&hash(&bytes)==evidence.sha256,"Archived evidence changed");
    Ok(bytes)
}

#[cfg(all(test,target_os="linux"))]
mod archive_tests{
    use super::*;
    use crate::{study_project::LiteratureSnapshot,study_scheduler::TaskSpec};
    use std::collections::BTreeMap;
    fn spec(title:&str)->TaskSpec{TaskSpec{prompt_config:None, title:title.into(),prompt:"Do not archive prompts or private paths".into(),dependencies:vec![],parent_id:None}}
    fn setup()->Result<(tempfile::TempDir,Library,StudyProject,StudyStore,String)>{
        let root=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").context("Set LITSHOP_TEST_ARCHIVE_EXT_ROOT to a test-only ext/XFS/Btrfs directory")?;
        let dir=tempfile::tempdir_in(root)?;let lib=Library::open(dir.path().join("library"))?;
        let project=StudyProject::create(&dir.path().join("projects"),lib.root(),"Research","private description")?;
        fs::create_dir(project.root().join("schedule"))?;
        let schedule=StudyStore::create(&project.root().join("schedule"),"Research","private schedule goal")?;
        fs::write(project.workspace().join("report.md"),b"# Final verified results\nEvidence")?;
        fs::write(project.workspace().join("proof.py"),b"assert 2+2==4\n")?;
        fs::write(project.workspace().join(".env"),b"secret=NEVER_ARCHIVE")?;
        fs::write(project.workspace().join("unselected.tmp"),b"Never include this file")?;
        let p=project.snapshot()?;
        let linked=LiteratureSnapshot{unit_id:Uuid::new_v4().to_string(),revision:7,title:"Primary evidence".into(),
            doi:Some("10.1234/fixture".into()),url:Some("https://example.org/paper".into()),creators:vec!["Research Author".into()],date:Some("2026".into()),publication:Some("Journal".into()),item_type:Some("journalArticle".into()),result_seal_sha256:None};
        project.link(p.generation,linked.clone())?;
        Ok((dir,lib,project,schedule,linked.unit_id))
    }
    fn selected()->Vec<ResultFileSelection>{vec![ResultFileSelection{path:"report.md".into(),role:ResultFileRole::FinalReport},
        ResultFileSelection{path:"proof.py".into(),role:ResultFileRole::Script}]}
    fn complete(store:&mut StudyStore)->Result<()>{
        let t=store.add_task(spec("Verify result"))?;let task=store.snapshot()?.tasks.into_iter().find(|v|v.id==t).unwrap();
        let run=store.claim_ready(1,&BTreeMap::from([(t.clone(),task.revision)]))?.remove(0).run_id;
        store.mark_running(&t,&run)?;store.finish(&t,&run,TaskStatus::Succeeded,"Owner-reviewed test receipt")
    }
    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn actual_result_tools_search_read_and_link_exact_seal()->Result<()>{
        use crate::study_reference_tools::StudyReferenceReview;
        use crate::study_tools::StudyToolReview;
        use crate::ResearchSessionLease;
        use serde_json::json;
        use base64::{engine::general_purpose::STANDARD,Engine};
        use std::sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}};
        use litshop_plugins::acp::is_definite_precommit_denial;
        let(dir,mut lib,project,mut store,_)=setup()?;
        complete(&mut store)?;
        let stage=ResearchArchiveReview::prepare(&lib,&project,&store,"Sealed fixture",selected(),true,&||true)?;
        let digest=stage.preview().review_sha256()?;
        let id=stage.archive(&mut lib,&project,&store,&digest,true,&||true)?;
        let unit=lib.load(&id)?;let seal=unit.metadata.extra[RESEARCH_RESULT_DIGEST_KEY].clone();
        let attached=ResearchResultManifest::from_unit(&unit)?.contents.files[0].attachment_id.clone();
        let other=lib.create("UNSELECTED literature")?;
        let target=StudyProject::create(&dir.path().join("projects"),lib.root(),"Evidence consumer","")?;
        let names=BTreeSet::from(["search_research_results".into(),"read_research_result".into(),"link_research_result".into()]);
        let review=StudyReferenceReview::prepare(&target,"Fixture",&BTreeSet::from([id.clone()]),&names)?;
        let calls=Arc::new(AtomicUsize::new(0));let count=calls.clone();let expected=seal.clone();
        let approved=Arc::new(AtomicBool::new(false));let gate=approved.clone();
        let refs=review.approve(true,move|r|{assert_eq!(r.payload()["project_reference"]["new"]["literature"]["result_seal_sha256"],expected);count.fetch_add(1,Ordering::SeqCst);Ok(gate.load(Ordering::Acquire))},|_|{})?;
        let project_read=StudyToolReview::prepare(&target,"Fixture",&BTreeSet::from(["get_study_project".into()]))?.approve(true)?;
        let lease=ResearchSessionLease::with_references(None,Some(project_read),None,None,None,None,None,Some(refs))?;
        let page=lease.call_tool("search_research_results",&json!({"query":"fixture","offset":0,"limit":16}))?;
        assert_eq!(page["items"][0]["unit_id"],id);assert_eq!(page["items"][0]["seal_sha256"],seal);
        assert!(!page.to_string().contains("UNSELECTED"));assert_eq!(calls.load(Ordering::SeqCst),0);
        let read=json!({"unit_id":id,"expected_literature_revision":unit.revision,"seal_sha256":seal,"section":"manifest","attachment_id":null,"offset":0,"limit":8});
        let manifest=lease.call_tool("read_research_result",&read)?;assert_eq!(manifest["data"]["items"].as_array().unwrap().len(),2);
        let mut file=read.clone();file["section"]=json!("file");file["attachment_id"]=json!(attached);file["limit"]=json!(8);
        let data=lease.call_tool("read_research_result",&file)?;
        let bytes=STANDARD.decode(data["data"]["data"].as_str().unwrap())?;
        assert_eq!(bytes.len(),8);assert_eq!(data["data"]["selected_file_sha256_verified"],true);
        let mut foreign=read.clone();foreign["unit_id"]=json!(other);assert!(is_definite_precommit_denial(&lease.call_tool("read_research_result",&foreign).unwrap_err()));
        let mut bad=read.clone();bad["seal_sha256"]=json!("0".repeat(64));assert!(is_definite_precommit_denial(&lease.call_tool("read_research_result",&bad).unwrap_err()));
        assert!(is_definite_precommit_denial(&lease.call_tool("search_research_results",&json!({"query":"fixture","offset":16,"limit":16})).unwrap_err()));
        let link=json!({"expected_project_generation":target.snapshot()?.generation,"unit_id":id,"expected_literature_revision":unit.revision,"seal_sha256":seal});
        let mut stale=link.clone();stale["expected_literature_revision"]=json!(unit.revision+1);
        assert!(is_definite_precommit_denial(&lease.call_tool("link_research_result",&stale).unwrap_err()));
        assert_eq!(calls.load(Ordering::SeqCst),0);
        assert!(is_definite_precommit_denial(&lease.call_tool("link_research_result",&link).unwrap_err()));
        assert!(target.snapshot()?.references.is_empty()&&lease.authorized());
        approved.store(true,Ordering::Release);
        let receipt=lease.call_tool("link_research_result",&link)?;
        assert_eq!(receipt["committed"],true);assert!(!lease.authorized());assert_eq!(calls.load(Ordering::SeqCst),2);
        let snapshot=target.snapshot()?;assert_eq!(snapshot.references.len(),1);
        let retained=&snapshot.references[0].current().unwrap().literature;
        assert_eq!(retained.result_seal_sha256.as_deref(),Some(seal.as_str()));
        let mut legacy=retained.clone();legacy.result_seal_sha256=None;
        assert!(legacy.matches_retained(retained));assert!(!retained.matches_retained(&legacy));
        assert_eq!(StudyProject::open(target.root(),lib.root())?.snapshot()?,snapshot);
        assert_eq!(lib.list()?.len(),2); // no file copy or result modification
        Ok(())
    }
    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn archived_unit_roundtrip_index_rebuild_exact_references_and_immutable_evidence()->Result<()>{
        let(dir,mut lib,project,mut store,reference)=setup()?;
        complete(&mut store)?;
        let project_id=project.snapshot()?.id;
        let remote=WorkspaceSnapshotRef{workspace_id:project_id.clone(),revision_id:Uuid::new_v4().to_string(),manifest_sha256:"a".repeat(64)};
        let review=ResearchArchiveReview::prepare_with_snapshot(&lib,&project,&store,"Result V1",selected(),Some(remote.clone()),true,&||true)?;
        assert!(lib.list()?.is_empty(),"Unconfirmed stage entered the library");
        let review_sha=review.preview().review_sha256()?;let id=review.preview().unit_id.clone();
        assert_eq!(review.archive(&mut lib,&project,&store,&review_sha,true,&||true)?,id);
        let manifest=ResearchResultManifest::from_unit(&lib.load(&id)?)?;
        assert_eq!(manifest.contents.workspace_id,project_id);assert_eq!(manifest.contents.files.len(),2);
        assert_eq!(manifest.contents.references[0].history[0].literature.unit_id,reference);
        assert_eq!(manifest.contents.references[0].history[0].literature.doi.as_deref(),Some("10.1234/fixture"));
        assert_eq!(manifest.contents.references[0].history[0].literature.url.as_deref(),Some("https://example.org/paper"));
        let plan=manifest.recovery_plan();assert_eq!(plan.preferred_remote_snapshot,Some(remote));assert!(plan.unknown_unarchived_workspace_state);
        let raw=serde_json::to_string(&manifest)?;
        assert!(!raw.contains(project.workspace().to_str().unwrap())&&!raw.contains("NEVER_ARCHIVE")&&!raw.contains("unselected.tmp")&&!raw.contains("private schedule goal"));
        assert!(lib.set_title(&id,"mutated").is_err());assert!(lib.delete(&id).is_err());assert!(lib.add_note(&id,"forbidden").is_err());
        assert!(lib.restore_revision(&id,1).is_err());
        fs::write(project.workspace().join("report.md"),b"externally edited source")?;
        let package=dir.path().join("result.lit");lib.export_lit(&id,&package)?;
        let mut restored=Library::open(dir.path().join("restored"))?;
        assert_eq!(restored.import_lit(&package)?,id);restored.rebuild_index()?;
        assert_eq!(restored.search("Result V1")?[0].id,id);restored.verify_unit(&id)?;
        assert_eq!(ResearchResultManifest::from_unit(&restored.load(&id)?)?,manifest);
        assert_eq!(read_archived_file(&restored,&id,"report.md",true)?,b"# Final verified results\nEvidence");
        assert_eq!(read_archived_file(&restored,&id,"proof.py",true)?,b"assert 2+2==4\n");
        assert!(read_archived_file(&restored,&id,"report.md",false).is_err());
        assert!(read_archived_file(&restored,&id,"unselected.tmp",true).is_err());
        let mut forged=restored.load(&id)?;forged.metadata.extra.insert(RESEARCH_RESULT_DIGEST_KEY.into(),"0".repeat(64));
        assert!(ResearchResultManifest::from_unit(&forged).is_err());
        let mut forged=restored.load(&id)?;forged.attachments[0].size+=1;assert!(ResearchResultManifest::from_unit(&forged).is_err());
        Ok(())
    }
    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn incomplete_denied_stale_or_sensitive_selection_never_publishes()->Result<()>{
        let(_dir,mut lib,project,mut store,_)=setup()?;
        assert!(ResearchArchiveReview::prepare(&lib,&project,&store,"Result",selected(),true,&||true).is_err());
        complete(&mut store)?;
        assert!(ResearchArchiveReview::prepare(&lib,&project,&store,"Result",selected(),false,&||true).is_err());
        for bad in [".env","unselected.tmp","../outside","/absolute"]{
            let mut files=selected();files.push(ResultFileSelection{path:bad.into(),role:ResultFileRole::Input});
            assert!(ResearchArchiveReview::prepare(&lib,&project,&store,"Result",files,true,&||true).is_err());
        }
        std::os::unix::fs::symlink(project.workspace().join(".env"),project.workspace().join("hidden.txt"))?;
        let mut files=selected();files.push(ResultFileSelection{path:"hidden.txt".into(),role:ResultFileRole::Input});
        assert!(ResearchArchiveReview::prepare(&lib,&project,&store,"Result",files,true,&||true).is_err());
        let review=ResearchArchiveReview::prepare(&lib,&project,&store,"Result",selected(),true,&||true)?;
        let hash=review.preview().review_sha256()?;
        assert!(review.archive(&mut lib,&project,&store,&hash,false,&||true).is_err());
        let review=ResearchArchiveReview::prepare(&lib,&project,&store,"Result",selected(),true,&||true)?;
        assert!(review.archive(&mut lib,&project,&store,&"0".repeat(64),true,&||true).is_err());
        let review=ResearchArchiveReview::prepare(&lib,&project,&store,"Result",selected(),true,&||true)?;
        let hash=review.preview().review_sha256()?;
        fs::write(project.workspace().join("report.md"),b"Changed after approval")?;
        assert!(review.archive(&mut lib,&project,&store,&hash,true,&||true).is_err());
        let review=ResearchArchiveReview::prepare(&lib,&project,&store,"Result",selected(),true,&||true)?;
        let hash=review.preview().review_sha256()?;
        store.add_task(spec("New incomplete step"))?;
        assert!(review.archive(&mut lib,&project,&store,&hash,true,&||true).is_err());
        assert!(lib.list()?.is_empty());
        Ok(())
    }
}
