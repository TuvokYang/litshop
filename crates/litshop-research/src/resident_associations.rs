//! Exact association set revision and durable local-only validation wake.
//! Current project-wide authority generation remains a separate *strict*
//! fence; this module cannot renew a role, workspace or ACP transcript.
use super::*;
use crate::study_project::{StudyProject,StudySnapshot,ReferenceStatus,LiteratureSnapshot};
use litshop_core::literature_validation::{ValidationKey,research_validation_key,enqueue_research_validation};
use std::sync::{OnceLock,mpsc};
const CHUNK:usize=256;
/// Safe owner projection; association revision is independent of unrelated
/// metadata/role edits. The source key includes immutable manifest hash.
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
pub struct ReviewedAssociation {pub reference_id:String,pub key:ValidationKey}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct AssociationRevision{pub project_id:String,pub authority_generation:u64,pub association_revision:String,pub references:Vec<ReviewedAssociation>}
/// Non-serializable local approval, not a tool authorization. No route/Agent
/// token is disclosed; `current` strictly checks both generations today.
#[derive(Clone)]
pub struct ResidentAssociationLease{project:StudyProject,snapshot:StudySnapshot,revision:AssociationRevision,revoked:Arc<AtomicBool>}
impl ResidentAssociationLease{
    pub fn prepare(project:&StudyProject,snapshot:&StudySnapshot,reference_ids:&[String],approved:bool)->Result<Self>{
        ensure!(approved&&reference_ids.len()<=CHUNK&&project.try_snapshot()?==*snapshot,"Unapproved reference scope");
        let reader=LibraryReader::open(project.bound_library())?;let mut seen=BTreeSet::new();let mut refs=vec![];
        for id in reference_ids{ensure!(seen.insert(id),"Duplicate reference");let r=snapshot.references.iter().find(|r|r.id==*id).and_then(|r|r.current()).context("Reference not in project")?;
            ensure!(r.status==ReferenceStatus::Attached&&r.literature.result_seal_sha256.is_none(),"Reference unavailable or research result");
            let m=reader.load(&r.literature.unit_id)?;ensure!(r.literature.matches_retained(&LiteratureSnapshot::from_manifest(&m)?),"Linked revision changed; refresh explicitly");
            refs.push(ReviewedAssociation{reference_id:id.clone(),key:research_validation_key(reader.root(),&m.id,m.revision)?});}
        refs.sort_by(|a,b|a.reference_id.cmp(&b.reference_id));let revision=AssociationRevision{project_id:snapshot.id.clone(),authority_generation:snapshot.generation,association_revision:format!("{:x}",Sha256::digest(serde_json::to_vec(&(&snapshot.id,&refs))?)),references:refs};
        let lease=Self{project:project.clone(),snapshot:snapshot.clone(),revision,revoked:Arc::new(AtomicBool::new(false))};ensure!(lease.current(),"Association scope changed");Ok(lease)
    }
    pub fn revision(&self)->&AssociationRevision{&self.revision}
    pub fn approved_keys(&self)->Vec<ValidationKey>{let mut out=self.revision.references.iter().map(|r|r.key.clone()).collect::<Vec<_>>();out.sort_by(|a,b|a.unit_id.cmp(&b.unit_id));out.dedup();out}
    pub(crate) fn not_revoked(&self)->bool{!self.revoked.load(Ordering::Acquire)}
    pub(crate) fn scope_current(&self)->bool{self.not_revoked()&&self.project.try_snapshot().is_ok_and(|s|s==self.snapshot)}
    pub(crate) fn belongs_to(&self,project:&StudyProject,snapshot:&StudySnapshot)->bool{self.project.root()==project.root()&&self.project.bound_library()==project.bound_library()&&self.snapshot==*snapshot}
    pub(crate) fn sources_current(&self)->bool{!self.revoked.load(Ordering::Acquire)&&self.revision.references.iter().all(|r|research_validation_key(self.project.bound_library(),&r.key.unit_id,r.key.revision).is_ok_and(|k|k==r.key))}
    pub fn current(&self)->bool{self.scope_current()&&self.sources_current()}
    pub fn revoke(&self){self.revoked.store(true,Ordering::Release);}
    pub fn enqueue_pending(&self)->Result<usize>{enqueue_research_validation(self.project.bound_library(),&self.revision.project_id,&self.approved_keys(),&||self.scope_current())}
}
/// Reconstruct all currently committed attached associations, even while
/// waiting for a renewed Coordinator/Verifier. This is local metadata work,
/// not owner permission to send a provider anything. Current project state
/// is authoritative; missing, detached, seal, superseded or stale references
/// are never claimed. No external API/connector/Agent is called.
pub fn reconcile_committed_associations(project:&StudyProject)->Result<usize>{
    let snapshot=project.try_snapshot()?;let reader=LibraryReader::open(project.bound_library())?;let mut keys=vec![];
    for r in snapshot.references.iter().filter_map(|r|r.current()).filter(|r|r.status==ReferenceStatus::Attached&&r.literature.result_seal_sha256.is_none()){
        if let Ok(m)=reader.load(&r.literature.unit_id){if LiteratureSnapshot::from_manifest(&m).is_ok_and(|v|r.literature.matches_retained(&v)){if let Ok(k)=research_validation_key(reader.root(),&m.id,m.revision){keys.push(k)}}}
    }
    keys.sort_by(|a,b|a.unit_id.cmp(&b.unit_id));keys.dedup();let mut total=0;
    // Keep each local transaction small. Scope changes can leave only inert
    // pending rows; no old row can be disclosed without a later exact lease.
    for chunk in keys.chunks(16){ensure!(project.try_snapshot()?==snapshot,"Association scope changed during reconciliation");total+=enqueue_research_validation(reader.root(),&snapshot.id,chunk,&||project.revalidate().is_ok())?;}
    Ok(total)
}
/// Single process-local bounded watcher for authoritative **committed**
/// association changes. Nonblocking notification only; the project record
/// is durable and `reconcile_committed_associations` repairs lost or overflowed
/// notices at owner-open/review/pump. No resident agent is launched here.
pub(crate) fn note_committed_association(project:&StudyProject){
    static WATCHER:OnceLock<Option<mpsc::SyncSender<StudyProject>>>=OnceLock::new();
    let sender=WATCHER.get_or_init(||{
        let (tx,rx)=mpsc::sync_channel::<StudyProject>(64);
        std::thread::Builder::new().name("research-association-events".into()).spawn(move||while let Ok(p)=rx.recv(){let _=reconcile_committed_associations(&p);}).ok().map(|_|tx)
    });if let Some(tx)=sender{let _=tx.try_send(project.clone());}
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::literature_validation::{research_validation_status,ValidationState};
    #[test]
    fn committed_association_revision_is_distinct_and_durable_without_live_verifier()->Result<()> {
        let td=tempfile::tempdir()?;let mut library=Library::open(td.path().join("library"))?;
        let project=StudyProject::create(&td.path().join("studies"),library.root(),"Association fixture","")?;
        let id=library.create_with_metadata("Fixture A",Metadata{doi:Some("10.1234/a".into()),..Default::default()})?;
        let p=project.link(project.snapshot()?.generation,LiteratureSnapshot::from_manifest(&library.load(&id)?)?)?;
        let refs=vec![p.references[0].id.clone()];let lease=ResidentAssociationLease::prepare(&project,&p,&refs,true)?;let hash=lease.revision().association_revision.clone();let key=lease.approved_keys().remove(0);
        let deadline=Instant::now()+Duration::from_secs(10);loop{if research_validation_status(library.root(),&p.id,&key).is_ok_and(|s|s.is_some_and(|v|v.state==ValidationState::Pending)){break;}ensure!(Instant::now()<deadline,"Committed association hook did not enqueue");std::thread::sleep(Duration::from_millis(20));}
        let p2=project.update_metadata(p.generation,"Renamed fixture","")?;assert!(!lease.current());
        let renewed=ResidentAssociationLease::prepare(&project,&p2,&refs,true)?;assert_eq!(renewed.revision().association_revision,hash,"Non-association edit must not change association digest");assert_ne!(renewed.revision().authority_generation,lease.revision().authority_generation);renewed.revoke();assert!(!renewed.current());assert!(renewed.enqueue_pending().is_err());
        let id2=library.create_with_metadata("Fixture B",Metadata::default())?;let p3=project.link(p2.generation,LiteratureSnapshot::from_manifest(&library.load(&id2)?)?)?;
        let all=p3.references.iter().map(|r|r.id.clone()).collect::<Vec<_>>();let newer=ResidentAssociationLease::prepare(&project,&p3,&all,true)?;assert_ne!(newer.revision().association_revision,hash);reconcile_committed_associations(&project)?;assert_eq!(newer.enqueue_pending()?,0);
        Ok(())
    }
}
