//! Native owner-only original source display. No model tool or arbitrary path.
//! One held source list and one disposable, verified, readonly local copy.
use crate::{roots::RootBinding,*};
use anyhow::{ensure,Context,Result};
use litshop_core::{LibraryReader,UnitManifest,Attachment,literature_validation::research_validation_key};
use litshop_plugins::execution_result_guard::ResultGuard;
use litshop_research::{study_project::StudyProject,study_runner::{StudyRunner,NativeResidentOwnerPhase,NativeResidentReferenceChoice}};
use sha2::{Digest,Sha256};
use std::{collections::BTreeSet,fs::{self,DirBuilder,File,OpenOptions},io::{Read,Seek,Write},path::Path};
use uuid::Uuid;
type Wire<T>=std::result::Result<T,RpcError>;
const MAX_BYTES:u64=16*1024*1024;
const MAX_CHOICES:usize=4096;
fn unavailable()->RpcError{RpcError::new(-32164,"Native original source unavailable")}
fn stale()->RpcError{RpcError::new(-32165,"Native original source changed; reopen")}
fn denied()->RpcError{RpcError::new(-32166,"Native original source withheld")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid native original source request")}
fn id()->String{Uuid::new_v4().to_string()}
fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s)}
fn sha(s:&str)->bool{s.len()==64&&s.bytes().all(|c|c.is_ascii_digit()||matches!(c,b'a'..=b'f'))}
fn hash(b:&[u8])->String{format!("{:x}",Sha256::digest(b))}
fn valid_scope(s:&NativeResidentOriginalScope)->bool{
    let Some(scope)=s.scope.as_ref()else{return false};let Some(actor)=s.actor.as_ref()else{return false};let Some(a)=actor.actor.as_ref()else{return false};
    scope.target==NativeResearchTarget::Main as i32&&scope.task_id.is_none()&&scope.task_revision.is_none()&&uuid(&scope.owner_session)&&uuid(&scope.project_id)&&scope.project_generation>0
        &&a.project_id==scope.project_id&&a.project_generation==scope.project_generation&&[&a.task_id,&a.attempt_id,&a.session_epoch,&a.coordinator_epoch].into_iter().all(|s|uuid(s))
        &&sha(&actor.association_revision)&&uuid(&s.reference_id)&&sha(&s.manifest_sha256)
}
fn actor_reference(project:&StudyProject,runner:&StudyRunner,scope:&NativeResidentOriginalScope)->Wire<NativeResidentReferenceChoice>{
    if !valid_scope(scope){return Err(invalid())}if runner.faulted(){return Err(unavailable())}
    let wire=scope.actor.as_ref().unwrap();let a=wire.actor.as_ref().unwrap();let v=runner.native_resident_owner_view(project).map_err(|_|stale())?.ok_or_else(stale)?;
    let Some(actual)=v.actor.as_ref()else{return Err(stale())};
    if !matches!(v.phase,NativeResidentOwnerPhase::Idle|NativeResidentOwnerPhase::Working|NativeResidentOwnerPhase::NeedsSourceReview)||
        v.association_revision.as_deref()!=Some(wire.association_revision.as_str())||actual.project_id!=a.project_id||actual.project_generation!=a.project_generation||actual.task_id!=a.task_id||
        actual.attempt_id!=a.attempt_id||actual.session_epoch!=a.session_epoch||actual.coordinator_epoch!=a.coordinator_epoch{return Err(stale())}
    v.references.into_iter().find(|r|r.reference_id==scope.reference_id&&r.manifest_sha256.as_deref()==Some(scope.manifest_sha256.as_str())).ok_or_else(stale)
}
// The native owner alone retains this reviewed library binding from startup.
// Never accept a caller/model path or expose Research's private library root.
fn exact_reader(library:&RootBinding)->Wire<LibraryReader>{
    library.verify().map_err(|_|stale())?;
    let reader=LibraryReader::open(library.path()).map_err(|_|stale())?;
    if reader.root()!=library.path()||library.verify().is_err(){return Err(stale())}
    Ok(reader)
}
fn manifest(reader:&LibraryReader,reference:&NativeResidentReferenceChoice)->Wire<UnitManifest>{
    let key=research_validation_key(reader.root(),&reference.unit_id,reference.revision).map_err(|_|stale())?;
    if reference.manifest_sha256.as_deref()!=Some(key.manifest_sha256.as_str()){return Err(stale())}
    let m=reader.load(&reference.unit_id).map_err(|_|stale())?;
    if m.deleted||m.id!=reference.unit_id||m.revision!=reference.revision{return Err(stale())}
    Ok(m)
}
fn kind(a:&Attachment)->Option<NativeResidentOriginalKind>{
    if a.size==0||a.size>MAX_BYTES||a.version==0||!uuid(&a.id)||!sha(&a.sha256)||!a.resources.is_empty(){return None}
    let name=a.file_name.to_ascii_lowercase();match a.media_type.to_ascii_lowercase().as_str(){
        "text/plain" if !name.ends_with(".srt")&&!name.ends_with(".vtt")=>Some(if name.ends_with(".md")||name.ends_with(".markdown"){NativeResidentOriginalKind::Markdown}else{NativeResidentOriginalKind::Plaintext}),
        "text/markdown"|"text/x-markdown"=>Some(NativeResidentOriginalKind::Markdown),_=>None
    }
}
fn name(a:&Attachment,k:NativeResidentOriginalKind,g:&ResultGuard)->String{
    if !a.file_name.trim().is_empty()&&a.file_name.len()<=256&&!a.file_name.contains(['/', '\\', ':'])&&!a.file_name.chars().any(char::is_control)&&!matches!(a.file_name.as_str(),"."|"..")&&g.check_bytes(a.file_name.as_bytes()).is_ok(){a.file_name.clone()}else{match k{NativeResidentOriginalKind::Markdown=>"source.md",_=>"source.txt"}.into()}
}
fn choice(a:&Attachment,k:NativeResidentOriginalKind,g:&ResultGuard)->NativeResidentOriginalChoice{
    NativeResidentOriginalChoice{selection_id:id(),attachment_id:a.id.clone(),attachment_version:a.version,attachment_sha256:a.sha256.clone(),byte_length:a.size,display_name:name(a,k,g),kind:k as i32}
}
fn valid_choice(c:&NativeResidentOriginalChoice,guard:&ResultGuard)->bool{
    uuid(&c.selection_id)&&uuid(&c.attachment_id)&&c.attachment_version>0&&sha(&c.attachment_sha256)&&(1..=MAX_BYTES).contains(&c.byte_length)
        &&!c.display_name.trim().is_empty()&&c.display_name.len()<=256&&!c.display_name.contains(['/', '\\', ':'])&&!c.display_name.chars().any(char::is_control)&&!matches!(c.display_name.as_str(),"."|"..")&&guard.check_bytes(c.display_name.as_bytes()).is_ok()
        &&matches!(NativeResidentOriginalKind::try_from(c.kind),Ok(NativeResidentOriginalKind::Plaintext|NativeResidentOriginalKind::Markdown))
}
pub(crate) fn valid_list(req:&NativeResidentOriginalListRequest,v:&NativeResidentOriginalList)->bool{
    let g=ResultGuard::default();let Some(source)=req.source.as_ref().filter(|s|valid_scope(s))else{return false};
    if !(1..=16).contains(&req.limit)||v.source.as_ref()!=Some(source)||!uuid(&v.list_id)||!uuid(&v.unit_id)||v.unit_revision==0||v.offset!=req.offset||v.total as usize>MAX_CHOICES||v.offset>v.total{return false}
    let count=(v.total-v.offset).min(req.limit);let end=v.offset+count;v.choices.len()==count as usize&&v.next_offset==(end<v.total).then_some(end)&&v.choices.iter().all(|c|valid_choice(c,&g))&&
        v.choices.iter().map(|c|&c.selection_id).collect::<BTreeSet<_>>().len()==v.choices.len()&&v.choices.iter().map(|c|&c.attachment_id).collect::<BTreeSet<_>>().len()==v.choices.len()
}
pub(crate) fn valid_display(req:&NativeResidentOriginalOpenRequest,v:&NativeResidentOriginalDisplay)->bool{
    let g=ResultGuard::default();let Some(s)=req.source.as_ref().filter(|s|valid_scope(s))else{return false};
    let Some(c)=v.choice.as_ref().filter(|c|valid_choice(c,&g))else{return false};
    let path=Path::new(&v.display_file);v.source.as_ref()==Some(s)&&v.list_id==req.list_id&&uuid(&v.list_id)&&v.selection_id==req.selection_id&&c.selection_id==v.selection_id&&uuid(&v.display_receipt_id)&&uuid(&v.unit_id)&&v.unit_revision>0
        &&matches!(v.utf8_bom_bytes,0|3)&&u64::from(v.utf8_bom_bytes)<=c.byte_length&&v.display_file.len()<=4096&&!v.display_file.chars().any(char::is_control)&&path.is_absolute()
        &&path.file_name().is_some_and(|name|name==if c.kind==NativeResidentOriginalKind::Markdown as i32{"source.md"}else{"source.txt"})
}
pub(crate) fn valid_copy_path(v:&NativeResidentOriginalDisplay,config:&Path)->bool{
    let path=Path::new(&v.display_file);let Ok(relative)=path.strip_prefix(config)else{return false};
    let mut parts=relative.components();let Some(std::path::Component::Normal(dir))=parts.next()else{return false};let Some(dir)=dir.to_str().and_then(|s|s.strip_prefix("resident-display-"))else{return false};
    uuid(dir)&&matches!(parts.next(),Some(std::path::Component::Normal(_)))&&parts.next().is_none()
}
pub(crate) fn valid_display_for_list(req:&NativeResidentOriginalOpenRequest,v:&NativeResidentOriginalDisplay,list:&NativeResidentOriginalList,config:&Path)->bool{
    valid_display(req,v)&&valid_copy_path(v,config)&&list.source==req.source&&list.list_id==req.list_id&&v.unit_id==list.unit_id&&v.unit_revision==list.unit_revision&&list.choices.iter().any(|c|c.selection_id==req.selection_id&&Some(c)==v.choice.as_ref())
}
struct DisplayArtifact{root:RootBinding,name:&'static str,file:Option<File>}
// On drop remove only the exact generated file in the held private directory;
// never recursively delete arbitrary contents. A changed identity is left
// alone. This is not a sandbox against a hostile same-user filesystem.
impl Drop for DisplayArtifact{
    fn drop(&mut self){
        let Some(file)=self.file.take()else{return};
        if self.root.verify_plain_handle(self.name,&file).is_err(){return}
        #[cfg(windows)]
        {let Ok(md)=file.metadata()else{return};let mut perms=md.permissions();perms.set_readonly(false);if file.set_permissions(perms).is_err(){return}}
        drop(file);
        if self.root.verify().is_ok()&&fs::remove_file(self.root.path().join(self.name)).is_ok(){let _=fs::remove_dir(self.root.path());}
    }
}
impl DisplayArtifact{
    fn stage(config:&RootBinding,k:NativeResidentOriginalKind,bytes:&[u8])->Result<Self>{
        config.verify()?;let path=config.path().join(format!("resident-display-{}",id()));let mut builder=DirBuilder::new();
        #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;builder.mode(0o700);}
        builder.create(&path)?;let root=RootBinding::open(&path)?;config.verify()?;
        let name=if k==NativeResidentOriginalKind::Markdown{"source.md"}else{"source.txt"};
        let mut options=OpenOptions::new();options.read(true).write(true).create_new(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
        let mut artifact=Self{root,name,file:Some(options.open(path.join(name))?)};
        let file=artifact.file.as_mut().context("Display copy unavailable")?;
        artifact.root.verify_plain_handle(name,file)?;file.write_all(bytes)?;file.sync_all()?;file.seek(std::io::SeekFrom::Start(0))?;
        let mut checked=Vec::with_capacity(bytes.len());(&mut *file).take(MAX_BYTES+1).read_to_end(&mut checked)?;ensure!(checked==bytes,"Display copy differs");
        let mut perms=file.metadata()?.permissions();perms.set_readonly(true);file.set_permissions(perms)?;
        artifact.root.verify_plain_handle(name,file)?;config.verify()?;Ok(artifact)
    }
    fn verify_digest(&mut self,expected:&NativeResidentOriginalChoice)->Result<()>{
        let file=self.file.as_mut().context("Display copy unavailable")?;self.root.verify_plain_handle(self.name,file)?;
        ensure!(file.metadata()?.len()==expected.byte_length&&file.metadata()?.permissions().readonly(),"Display copy changed");
        file.seek(std::io::SeekFrom::Start(0))?;let mut bytes=Vec::with_capacity(expected.byte_length as usize);(&mut *file).take(MAX_BYTES+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64==expected.byte_length&&hash(&bytes)==expected.attachment_sha256,"Display copy checksum differs");
        self.root.verify_plain_handle(self.name,file)
    }
    fn path(&self)->Result<String>{self.root.verify_plain_handle(self.name,self.file.as_ref().context("Display copy unavailable")?)?;Ok(self.root.path().join(self.name).to_str().context("Display path unavailable")?.into())}
}
struct ListWitness{response:NativeResidentOriginalList,manifest:UnitManifest}
struct HeldDisplay{response:NativeResidentOriginalDisplay,_artifact:DisplayArtifact}
pub(crate) struct PreparedDisplay{response:NativeResidentOriginalDisplay,artifact:DisplayArtifact,manifest:UnitManifest}
#[derive(Default)]
pub(crate) struct OriginalLane{enabled:bool,list:Option<ListWitness>,display:Option<HeldDisplay>}
impl OriginalLane{
    pub(crate) fn enable(&mut self,enabled:bool){self.enabled=enabled;self.clear();}
    pub(crate) fn enabled(&self)->bool{self.enabled}
    pub(crate) fn clear(&mut self){self.list=None;self.display=None}
    pub(crate) fn reconcile(&mut self,project:&StudyProject,runner:&StudyRunner,library:&RootBinding){
        if library.verify().is_err(){self.clear();return}
        // The live association's project snapshot can remain current even
        // when an individual linked library manifest receives a new revision.
        // Recheck only the held reference keys, never scan the library or
        // reread full attachment bytes in a status poll.
        let current=|s:Option<&NativeResidentOriginalScope>|s.is_some_and(|s|
            actor_reference(project,runner,s).is_ok_and(|r|
                research_validation_key(library.path(),&r.unit_id,r.revision).is_ok_and(|k|
                    k.unit_id==r.unit_id&&k.revision==r.revision&&k.manifest_sha256==s.manifest_sha256)));
        let list_scope=self.list.as_ref().and_then(|w|w.response.source.as_ref());
        let display_scope=self.display.as_ref().and_then(|w|w.response.source.as_ref());
        let list_current=current(list_scope);
        let display_current=if display_scope.is_some()&&display_scope==list_scope{list_current}else{current(display_scope)};
        if !list_current{self.list=None}
        if !display_current{self.display=None}
        if library.verify().is_err(){self.clear();}
    }
    pub(crate) fn list(&mut self,project:&StudyProject,runner:&StudyRunner,library:&RootBinding,req:NativeResidentOriginalListRequest,g:&ResultGuard)->Wire<NativeResidentOriginalList>{
        self.list=None;if !self.enabled{return Err(unavailable())}if !(1..=16).contains(&req.limit){return Err(invalid())}
        let source=req.source.as_ref().filter(|s|valid_scope(s)).ok_or_else(invalid)?;let r=actor_reference(project,runner,source)?;
        let reader=exact_reader(library)?;let m=manifest(&reader,&r)?;
        let rows=m.attachments.iter().filter_map(|a|kind(a).map(|k|(a,k))).collect::<Vec<_>>();if rows.len()>MAX_CHOICES||req.offset as usize>rows.len(){return Err(invalid())}
        let end=(req.offset as usize+req.limit as usize).min(rows.len());
        let response=NativeResidentOriginalList{source:Some(source.clone()),list_id:id(),unit_id:r.unit_id.clone(),unit_revision:r.revision,offset:req.offset,total:rows.len() as u32,
            choices:rows[req.offset as usize..end].iter().map(|(a,k)|choice(a,*k,g)).collect(),next_offset:(end<rows.len()).then_some(end as u32)};
        if actor_reference(project,runner,source)?!=r||manifest(&reader,&r)?!=m||!valid_list(&req,&response)||library.verify().is_err(){return Err(stale())}
        self.list=Some(ListWitness{response:response.clone(),manifest:m});Ok(response)
    }
    pub(crate) fn prepare(&mut self,project:&StudyProject,runner:&StudyRunner,library:&RootBinding,config:&RootBinding,req:NativeResidentOriginalOpenRequest,g:&ResultGuard)->Wire<PreparedDisplay>{
        let witness=self.list.take();if !self.enabled{return Err(unavailable())}
        let source=req.source.as_ref().filter(|s|valid_scope(s)).ok_or_else(invalid)?;if !uuid(&req.list_id)||!uuid(&req.selection_id){return Err(invalid())}
        let witness=witness.filter(|w|w.response.source.as_ref()==Some(source)&&w.response.list_id==req.list_id).ok_or_else(stale)?;
        let c=witness.response.choices.iter().find(|c|c.selection_id==req.selection_id).filter(|c|valid_choice(c,g)).cloned().ok_or_else(stale)?;
        let r=actor_reference(project,runner,source)?;if r.unit_id!=witness.response.unit_id||r.revision!=witness.response.unit_revision{return Err(stale())}
        let reader=exact_reader(library)?;let m=manifest(&reader,&r)?;if m!=witness.manifest{return Err(stale())}
        let a=m.attachments.iter().find(|a|a.id==c.attachment_id&&a.version==c.attachment_version&&a.sha256==c.attachment_sha256&&a.size==c.byte_length).ok_or_else(stale)?;
        let k=kind(a).filter(|k|*k as i32==c.kind).ok_or_else(stale)?;
        // Exact bounded existing Core original verification. There is no caller path.
        let (actual,_,bytes,correction)=reader.capture_agent_attachment_original_exact(&r.unit_id,r.revision,&c.attachment_id,c.attachment_version,&c.attachment_sha256,None,None,None).map_err(|_|stale())?;
        if actual!=m||correction.is_some()||bytes.len() as u64!=c.byte_length||hash(&bytes)!=c.attachment_sha256||std::str::from_utf8(&bytes).is_err()||bytes.contains(&0){return Err(denied())}
        if actor_reference(project,runner,source)?!=r||manifest(&reader,&r)?!=m||library.verify().is_err(){return Err(stale())}
        let artifact=DisplayArtifact::stage(config,k,&bytes).map_err(|_|unavailable())?;
        let response=NativeResidentOriginalDisplay{source:Some(source.clone()),list_id:req.list_id.clone(),selection_id:req.selection_id.clone(),unit_id:r.unit_id.clone(),unit_revision:r.revision,
            choice:Some(c),display_receipt_id:id(),display_file:artifact.path().map_err(|_|unavailable())?,utf8_bom_bytes:if bytes.starts_with(&[0xef,0xbb,0xbf]){3}else{0}};
        if !valid_display(&req,&response)||!valid_copy_path(&response,config.path()){return Err(denied())}
        library.verify().map_err(|_|stale())?;
        Ok(PreparedDisplay{response,artifact,manifest:m})
    }
    pub(crate) fn finish(&mut self,project:&StudyProject,runner:&StudyRunner,library:&RootBinding,mut display:PreparedDisplay)->Wire<NativeResidentOriginalDisplay>{
        if !self.enabled{return Err(unavailable())}
        let r=actor_reference(project,runner,display.response.source.as_ref().ok_or_else(invalid)?)?;
        let reader=exact_reader(library)?;
        if manifest(&reader,&r)?!=display.manifest||display.artifact.path().map_err(|_|stale())?!=display.response.display_file{return Err(stale())}
        display.artifact.verify_digest(display.response.choice.as_ref().ok_or_else(invalid)?).map_err(|_|stale())?;
        if actor_reference(project,runner,display.response.source.as_ref().ok_or_else(invalid)?)?!=r||manifest(&reader,&r)?!=display.manifest||library.verify().is_err(){return Err(stale())}
        let response=display.response.clone();self.display=Some(HeldDisplay{response:response.clone(),_artifact:display.artifact});Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owned_display_has_exact_readonly_bytes_and_never_deletes_replaced_path()->Result<()>{
        let parent=tempfile::tempdir()?;let root=RootBinding::open(&parent.path().canonicalize()?)?;
        let bytes=b"exact\r\nretained\ntext";
        let a=DisplayArtifact::stage(&root,NativeResidentOriginalKind::Markdown,bytes)?;
        let path=std::path::PathBuf::from(a.path()?);assert_eq!(fs::read(&path)?,bytes);assert!(fs::metadata(&path)?.permissions().readonly());assert!(path.ends_with("source.md"));
        let copy_dir=path.parent().unwrap().to_owned();drop(a);assert!(!path.exists()&&!copy_dir.exists());
        // A same-user path change is not current authority. Drop leaves the
        // replacement untouched rather than recursively deleting the directory.
        let a=DisplayArtifact::stage(&root,NativeResidentOriginalKind::Plaintext,bytes)?;
        let path=std::path::PathBuf::from(a.path()?);let moved=parent.path().join("owned-moved.txt");fs::rename(&path,&moved)?;
        fs::write(&path,b"replacement fixture, not our copy")?;drop(a);assert_eq!(fs::read(&path)?,b"replacement fixture, not our copy");
        #[cfg(windows)]{let mut p=fs::metadata(&moved)?.permissions();p.set_readonly(false);fs::set_permissions(&moved,p)?;}
        Ok(())
    }
    #[test]
    fn original_reader_rejects_replaced_reviewed_library_root()->Result<()>{
        let parent=tempfile::tempdir()?;let root=parent.path().canonicalize()?.join("library");
        drop(litshop_core::Library::open(&root)?);
        let bound=RootBinding::open(&root)?;assert!(exact_reader(&bound).is_ok());
        fs::rename(&root,parent.path().join("old-library"))?;
        drop(litshop_core::Library::open(&root)?);
        assert!(exact_reader(&bound).is_err(),"Replacement library must not inherit the reviewed source path");
        Ok(())
    }
    #[test]
    fn original_scope_rejects_other_task_and_forged_manifest(){
        let a=NativeResidentActor{project_id:id(),project_generation:2,task_id:id(),attempt_id:id(),session_epoch:id(),coordinator_epoch:id()};
        let source=NativeResidentOriginalScope{scope:Some(NativeResearchScope{owner_session:id(),project_id:a.project_id.clone(),project_generation:2,target:NativeResearchTarget::Main as i32,..Default::default()}),actor:Some(NativeResidentActorScope{actor:Some(a),association_revision:"a".repeat(64)}),reference_id:id(),manifest_sha256:"b".repeat(64)};
        assert!(valid_scope(&source));let mut wrong=source.clone();wrong.scope.as_mut().unwrap().target=NativeResearchTarget::Manual as i32;assert!(!valid_scope(&wrong));
        let mut wrong=source.clone();wrong.actor.as_mut().unwrap().actor.as_mut().unwrap().project_generation=3;assert!(!valid_scope(&wrong));let mut wrong=source;wrong.manifest_sha256="raw path".into();assert!(!valid_scope(&wrong));
    }
}
