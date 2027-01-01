//! Single native editor launch reservation. No process factory, executable
//! search, installation, network, model tool, or approval bypass. A host
//! must still obtain a supported platform/backend permission and separately
//! approve the exact LaunchSpec. This only fences duplicate/stale prepares.
use anyhow::{ensure,Context,Result};
use crate::{editor_host::{checked,EditorPort,EditorRetirementWatch},language_registry::{language_for_path,DocumentBinding,FileLanguage,LanguageId,LanguageServerRegistry,LaunchSpec},service::{LspService,OwnedLspStdio}};
use std::{path::{Path,PathBuf},sync::{Arc,Mutex}};
use uuid::Uuid;

// Only an exact actual bound worker or terminal service retirement may
// release a possibly-started actor. A stale/abandoned start without a
// physical receipt is conservatively unresolved, not an empty owner slot.
enum Phase{Pending,Starting,Invalidated,Bound(EditorRetirementWatch),Released,Uncertain}
fn available(state:&Phase)->bool{match state{Phase::Released=>true,Phase::Bound(w)=>w.confirmed(),_=>false}}
#[derive(Default)]
pub struct EditorLaunchSlot{current:Option<Arc<Mutex<Phase>>>}
impl EditorLaunchSlot{
    /// Only absence of a reservation/actual retiring actor. This is NOT
    /// language-server support, a spawn grant, or a ready backend.
    pub fn clear_to_review(&self)->bool{self.current.as_ref().is_none_or(|r|r.try_lock().is_ok_and(|s|available(&s)))}
    pub fn reserve(&mut self,document:Uuid,path:&Path,language:LanguageId,text:&str)->Result<EditorLaunchReservation>{
        ensure!(self.clear_to_review(),"Another editor language-service review or worker is unresolved");
        ensure!(!document.is_nil()&&path.is_absolute(),"Exact ordinary editor identity required");
        ensure!(match language_for_path(path){FileLanguage::Known(id)=>id==language,FileLanguage::Ambiguous(ids)=>ids.contains(&language),FileLanguage::Unknown=>false},"Selected editor language is unresolved or differs from file type");
        let hash=checked(text)?;
        let phase=Arc::new(Mutex::new(Phase::Pending));self.current=Some(phase.clone());
        Ok(EditorLaunchReservation{phase,document,path:path.to_owned(),language,hash,approval:None,file:None})
    }
    /// The owner invalidates reviews on an actual edit, source generation
    /// or tab/context change. A start that might already have spawned is
    /// not released, even if the new editor happens to have the same text.
    pub fn invalidate(&mut self){if let Some(r)=&self.current{if let Ok(mut phase)=r.lock(){match &*phase{
        Phase::Pending=>*phase=Phase::Released,Phase::Starting=>*phase=Phase::Invalidated,_=>{}
    }}}}
    pub fn current(&self,token:&EditorLaunchReservation)->bool{
        self.current.as_ref().is_some_and(|r|Arc::ptr_eq(r,&token.phase))
            &&token.phase.try_lock().is_ok_and(|s|matches!(&*s,Phase::Pending|Phase::Starting))
    }
}
/// Move-only, owner-private reservation. No Clone/serialization, no raw
/// path exposure to protocol, and no way to acknowledge a start as retired
/// using a local boolean or a timeout.
pub struct EditorLaunchReservation{
    phase:Arc<Mutex<Phase>>,document:Uuid,path:PathBuf,language:LanguageId,hash:[u8;32],
    approval:Option<Uuid>,file:Option<Arc<DocumentBinding>>,
}
impl EditorLaunchReservation{
    pub(crate) fn starting(&self)->bool{self.phase.try_lock().is_ok_and(|s|matches!(&*s,Phase::Starting))}
    /// Call immediately before a separately authorized actual backend start,
    /// never merely on opening the editor/menu. Checks the actual approved
    /// spec and holds a physical document witness. No lock during file IO.
    /// Unsupported backends must leave this token pending and drop it;
    /// this method itself cannot establish process permission/availability.
    pub fn begin_start(&mut self,spec:&LaunchSpec,registry:&LanguageServerRegistry)->Result<()>{
        ensure!(self.phase.try_lock().is_ok_and(|s|matches!(&*s,Phase::Pending)),"Editor launch review no longer pending");
        ensure!(spec.language()==self.language&&spec.workspace().len()==1,"Reviewed language or single workspace differs from editor");
        spec.verify_current(registry)?;
        let file=DocumentBinding::open(spec.workspace(),&self.path)?;
        spec.verify_current(registry)?;
        let mut phase=self.phase.lock().map_err(|_|anyhow::anyhow!("Editor launch reservation unavailable"))?;
        ensure!(matches!(&*phase,Phase::Pending),"Editor launch review changed while checking source");
        self.approval=Some(spec.approval_id());self.file=Some(Arc::new(file));*phase=Phase::Starting;Ok(())
    }
    /// The future native backend rechecks this at the physical start
    /// boundary; a successful check is not a grant. The same move-only
    /// LaunchSpec must be consumed by the actual LspService::start.
    pub fn start_current(&self,spec:&LaunchSpec,registry:&LanguageServerRegistry)->Result<()>{
        ensure!(self.starting()&&self.approval==Some(spec.approval_id())&&spec.language()==self.language,"Editor launch reservation or exact approval changed");
        spec.verify_current(registry)?;self.file.as_ref().context("Missing reviewed source witness")?.check(spec.workspace())?;
        ensure!(self.starting(),"Editor launch invalidated before actual start");Ok(())
    }
    pub(crate) fn matches_service<T:OwnedLspStdio>(&self,service:&LspService<T>)->bool{
        self.approval==Some(service.launch_id())&&self.language==service.language()
    }
    pub(crate) fn document_for_service<T:OwnedLspStdio>(&self,service:&LspService<T>,text:&str)->Result<(Uuid,Arc<DocumentBinding>,[u8;32])>{
        ensure!(self.starting()&&self.matches_service(service)&&checked(text)?==self.hash,"Editor reservation or reviewed buffer changed before didOpen");
        Ok((self.document,self.file.as_ref().context("Missing reviewed source witness")?.clone(),self.hash))
    }
    /// Bind only the actual returned worker of this unique launch approval
    /// and physical source. Even an invalidated matching actor contributes
    /// its real watch to the slot; false means reject attachment and close
    /// the returned port, not release the slot or replay the launch.
    pub fn bind_actual_port(&mut self,port:&EditorPort)->Result<bool>{
        let approval=self.approval.context("Editor start was not reserved")?;
        let physical=self.file.as_ref().context("Missing reviewed source witness")?.identity();
        ensure!(port.matches_launch_identity(approval,self.document,&self.path,self.language,physical),"Actual editor worker differs from reserved launch");
        let mut phase=self.phase.lock().map_err(|_|anyhow::anyhow!("Editor launch reservation unavailable"))?;
        ensure!(matches!(&*phase,Phase::Starting|Phase::Invalidated),"Editor launch already consumed or not starting");
        let current=matches!(&*phase,Phase::Starting)&&port.matches_launch_text(self.hash);
        *phase=Phase::Bound(port.retirement_watch());Ok(current)
    }
    /// A real service that failed before yielding its EditorPort can only
    /// settle using that exact service's actual transport retirement. If
    /// LspService::start itself vanished without a terminal receipt, there
    /// is intentionally no synthetic "no process" escape hatch here.
    pub fn retire_unattached<T:OwnedLspStdio>(&mut self,service:&mut LspService<T>)->Result<()>{
        ensure!(self.approval==Some(service.launch_id())&&self.phase.try_lock().is_ok_and(|s|matches!(&*s,Phase::Starting|Phase::Invalidated)),"Cannot retire an unrelated or already-bound editor launch");
        let retired=service.retire();
        let mut phase=self.phase.lock().map_err(|_|anyhow::anyhow!("Editor launch retirement unavailable"))?;
        ensure!(matches!(&*phase,Phase::Starting|Phase::Invalidated),"Editor launch retirement generation changed");
        *phase=if retired.is_ok(){Phase::Released}else{Phase::Uncertain};retired
    }
}
impl Drop for EditorLaunchReservation{
    fn drop(&mut self){if let Ok(mut phase)=self.phase.lock(){match &*phase{
        Phase::Pending=>*phase=Phase::Released,Phase::Starting|Phase::Invalidated=>*phase=Phase::Uncertain,_=>{}
    }}}
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::language_registry::{ServerProfile,ServerKind};
    use serde_json::json;
    use std::fs;
    #[test]
    fn one_pending_editor_review_releases_only_its_own_slot_and_rejects_stale_token()->Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().canonicalize()?.join("test.h");fs::write(&path,"int x;\n")?;
        let mut slot=EditorLaunchSlot::default();let id=Uuid::new_v4();
        let old=slot.reserve(id,&path,LanguageId::C,"int x;\n")?;
        assert!(slot.current(&old)&&!slot.clear_to_review());
        assert!(slot.reserve(id,&path,LanguageId::Cpp,"int x;\n").is_err());
        assert!(slot.reserve(Uuid::new_v4(),&path,LanguageId::C,"int x;\n").is_err());
        slot.invalidate();assert!(!slot.current(&old)&&slot.clear_to_review());
        let current=slot.reserve(id,&path,LanguageId::Cpp,"int x;\n")?;drop(old);
        assert!(slot.current(&current)&&!slot.clear_to_review());drop(current);
        assert!(slot.clear_to_review());Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn started_editor_review_must_match_exact_approval_and_abandoned_start_remains_unresolved()->Result<()>{
        use std::os::unix::fs::PermissionsExt;
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let program=root.join("never-executed");fs::write(&program,b"controlled metadata fixture")?;fs::set_permissions(&program,fs::Permissions::from_mode(0o700))?;
        let source=root.join("test.h");fs::write(&source,"int x;\n")?;
        let mut registry=LanguageServerRegistry::default();registry.put(ServerProfile{id:"fixture".into(),label:"Fixture".into(),kind:ServerKind::Custom,enabled:true,
            languages:vec![LanguageId::C,LanguageId::Cpp],program,args:vec![],initialization_options:json!({}),settings:json!({})})?;
        let approve=|language|registry.review_launch("fixture",language,&[root.clone()])?.approve(&registry,true,true);
        let mut slot=EditorLaunchSlot::default();let id=Uuid::new_v4();let mut token=slot.reserve(id,&source,LanguageId::Cpp,"int x;\n")?;
        let wrong=approve(LanguageId::C)?;assert!(token.begin_start(&wrong,&registry).is_err()&&slot.current(&token));
        let spec=approve(LanguageId::Cpp)?;let other=approve(LanguageId::Cpp)?;
        token.begin_start(&spec,&registry)?;assert!(token.begin_start(&spec,&registry).is_err());
        token.start_current(&spec,&registry)?;assert!(token.start_current(&other,&registry).is_err());
        fs::rename(&source,root.join("old.h"))?;fs::write(&source,"int x;\n")?;
        assert!(token.start_current(&spec,&registry).is_err(),"same text but replaced file is not the reserved physical source");
        slot.invalidate();assert!(!slot.current(&token)&&!slot.clear_to_review());assert!(token.start_current(&spec,&registry).is_err());
        drop(token);assert!(!slot.clear_to_review()&&slot.reserve(id,&source,LanguageId::Cpp,"int x;\n").is_err());
        Ok(())
    }
}
