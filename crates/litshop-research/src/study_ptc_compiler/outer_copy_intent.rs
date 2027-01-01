//! One-use host-only owner preparation for the legacy-to-outer PTC intent.
//! The public migration preview stays read-only. There is no production
//! caller, no stage creation, copy, loader registration, or cleanup.
use super::{outer_migration_preview::{guard_source,legacy_snapshot,sha},package_sha256};
use crate::{study_project::{StudyProject,StudySnapshot},study_workspace::{WorkspaceLease,probe_outer_ptc_destination,OuterPtcDestinationPresence,
    ptc_outer_transaction::{IntentRecord,MemberProof,IntentWrite,IntentObservation,record_intent,inspect_intent,inspect_selected}}};
use anyhow::{ensure,Result};
use litshop_plugins::{execution_result_guard::ResultGuard,ptc_wire::is_name};
use std::{sync::Arc,time::{Duration,Instant}};
use uuid::Uuid;

type Current=Arc<dyn Fn()->bool+Send+Sync+'static>;
/// Only an actual reviewed owner preparation below can construct one.
pub(crate) struct ApprovedIntent(IntentRecord);
impl ApprovedIntent{
    pub(crate) fn record(&self)->&IntentRecord{&self.0}
}
struct Basis{
    scope:StudySnapshot,
    record:IntentRecord,
}
/// The owner may display the exact relative paths and byte digests. Device
/// identity stamps are private evidence and must not enter an Agent prompt.
pub(crate) struct CopyPreparation{
    project:StudyProject,ws:Arc<WorkspaceLease>,tool:String,guard:ResultGuard,
    current:Current,expires:Instant,basis:Basis,
}
impl CopyPreparation{
    pub(crate) fn prepare(project:&StudyProject,ws:Arc<WorkspaceLease>,tool:&str,guard:&ResultGuard,current:Current)->Result<Self>{
        let expires=Instant::now()+Duration::from_secs(120);
        let basis=capture(project,&ws,tool,guard,Uuid::new_v4(),&||current()&&Instant::now()<expires)?;
        Ok(Self{project:project.clone(),ws,tool:tool.into(),guard:guard.clone(),current,expires,basis})
    }
    fn live(&self)->bool{Instant::now()<self.expires&&(self.current)()&&!self.ws.is_revoked()}
    /// Revalidate selected source and physical scope before any owner action.
    pub(crate) fn preview(&self)->Result<&[MemberProof;2]>{
        ensure!(self.live(),"PTC copy review unavailable");
        let now=capture(&self.project,&self.ws,&self.tool,&self.guard,self.basis.record.transaction,&||self.live())?;
        ensure!(now.scope==self.basis.scope&&now.record==self.basis.record,"PTC copy review changed");
        Ok(&self.basis.record.members)
    }
    /// Re-observe the whole reviewed state, then hold the exact project
    /// snapshot and independently held source lease through the intent write.
    /// This records only intent; it cannot authorize a subsequent publication.
    pub(crate) fn record_private_intent(self,approved:bool)->IntentWrite{
        if !approved||self.preview().is_err(){return IntentWrite::NotAttempted}
        let token=ApprovedIntent(self.basis.record.clone());
        let mut outcome=IntentWrite::NotAttempted;
        let result=self.project.try_with_reviewed_snapshot(&self.basis.scope,||{
            // No nested project snapshot lock. Revalidate held source bytes,
            // physical workspace identity and live owner guard at each step.
            let current=||self.live()&&source_current(&self.ws,&self.guard,&self.basis.record);
            outcome=record_intent(self.project.root(),self.project.bound_library(),token,&current);
            Ok(())
        });
        match (result,outcome){
            (Ok(()),o)=>o,
            (Err(_),IntentWrite::NotAttempted)=>IntentWrite::NotAttempted,
            (Err(_),_)=>IntentWrite::Unknown,
        }
    }
}
fn source_current(ws:&WorkspaceLease,guard:&ResultGuard,record:&IntentRecord)->bool{
    (||->Result<()>{
        ensure!(ws.project_id()==record.project&&ws.ptc_workspace_stamp()?==record.workspace_stamp,"PTC source scope changed");
        let (s,extra)=legacy_snapshot(ws,&record.tool)?;guard_source(&s,guard)?;
        ensure!(extra==0&&package_sha256(record.project,&record.workspace_stamp,&s)==record.package_sha256
            &&member_proofs(&s)==record.members,"PTC source changed");Ok(())
    })().is_ok()
}
fn member_proofs(s:&super::Snapshot)->[MemberProof;2]{
    [MemberProof{name:"manifest.json".into(),len:s.metadata.len() as u64,sha256:sha(&s.metadata)},
     MemberProof{name:s.manifest.entry.clone(),len:s.src.len() as u64,sha256:sha(&s.src)}]
}
fn capture(project:&StudyProject,ws:&WorkspaceLease,tool:&str,guard:&ResultGuard,transaction:Uuid,current:&dyn Fn()->bool)->Result<Basis>{
    ensure!(is_name(tool)&&current(),"PTC copy review unavailable");
    project.revalidate()?;let scope=project.snapshot()?;let id=Uuid::parse_str(&scope.id)?;
    ws.verify_ptc_root_review(&project.review_workspace()?)?;
    let workspace_stamp=ws.ptc_workspace_stamp()?;
    let (source,extra)=legacy_snapshot(ws,tool)?;guard_source(&source,guard)?;
    ensure!(extra==0,"Extra legacy PTC members require an explicit full-package migration");
    let parent=probe_outer_ptc_destination(project,tool)?;
    ensure!(parent.presence==OuterPtcDestinationPresence::Vacant,"Outer destination occupied");
    let record=IntentRecord{schema:1,transaction,project:id,generation:scope.generation,tool:tool.into(),
        package_sha256:package_sha256(id,&workspace_stamp,&source),workspace_stamp,parent_stamp:parent.stamp.clone(),members:member_proofs(&source)};
    ensure!(source_current(ws,guard,&record)&&project.snapshot()?==scope&&
        probe_outer_ptc_destination(project,tool)?==parent&&current(),"PTC copy review changed");
    let display=serde_json::json!({"tool":record.tool,"members":record.members});
    guard.check_json(&display)?;guard.check_bytes(&serde_json::to_vec(&display)?)?;
    Ok(Basis{scope,record})
}
/// Owner inspection of an already held expected record. Any changed source,
/// generation, target or unresolved stage is Unknown, never a retry token.
fn inspect_expected(project:&StudyProject,ws:&WorkspaceLease,record:&IntentRecord,guard:&ResultGuard,current:&dyn Fn()->bool)->IntentObservation{
    (||->Result<IntentObservation>{
        let scope=project.snapshot()?;ensure!(Uuid::parse_str(&scope.id)?==record.project&&scope.generation==record.generation,"PTC scope changed");
        ws.verify_ptc_root_review(&project.review_workspace()?)?;
        project.try_with_reviewed_snapshot(&scope,||Ok(inspect_intent(project.root(),project.bound_library(),record,&||current()&&source_current(ws,guard,record))))
    })().unwrap_or(IntentObservation::Unknown)
}

/// Fixed selected owner inspection with no in-memory original transaction.
/// The parsed record is never exposed or promoted to a publication token.
pub(crate) fn inspect_private_intent(project:&StudyProject,ws:&WorkspaceLease,tool:&str,guard:&ResultGuard,current:&dyn Fn()->bool)->IntentObservation{
    (||->Result<IntentObservation>{
        let scope=project.snapshot()?;
        let id=Uuid::parse_str(&scope.id)?;
        ws.verify_ptc_root_review(&project.review_workspace()?)?;
        project.try_with_reviewed_snapshot(&scope,||Ok(inspect_selected(project.root(),project.bound_library(),tool,
            &||current()&&!ws.is_revoked(),&|record|record.project==id&&record.generation==scope.generation&&source_current(ws,guard,record))))
    })().unwrap_or(IntentObservation::Unknown)
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::study_workspace::WorkspaceRights;
    use std::{fs,path::{Path,PathBuf},os::unix::fs::DirBuilderExt};
    const ID:&str="ptc_copy";
    const MANIFEST:&[u8]=br#"{"schema":1,"id":"ptc_copy","version":"1.0","language":"python","entry":"main.py","allowed_tools":[]}"#;
    const SOURCE:&[u8]=b"def run(input,ctx): return input\n";
    fn private(p:&Path)->Result<()>{fs::DirBuilder::new().recursive(true).mode(0o700).create(p)?;Ok(())}
    struct Fixture{_temp:tempfile::TempDir,project:StudyProject,ws:Arc<WorkspaceLease>,source:PathBuf,tools:PathBuf}
    impl Fixture{
        fn new()->Result<Self>{
            let t=tempfile::tempdir_in(std::env::current_dir()?)?;let library=t.path().join("library");litshop_core::Library::open(&library)?;
            let project=StudyProject::create(&t.path().join("projects"),&library,"Private PTC intent","")?;
            let source=project.workspace().join(".agents/tools").join(ID);private(&source)?;
            fs::write(source.join("manifest.json"),MANIFEST)?;fs::write(source.join("main.py"),SOURCE)?;
            let tools=project.root().join(".agents/tools");private(&tools)?;
            let ws=Arc::new(project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?);
            Ok(Self{_temp:t,project,ws,source,tools})
        }
        fn prepare(&self)->Result<CopyPreparation>{CopyPreparation::prepare(&self.project,self.ws.clone(),ID,&ResultGuard::default(),Arc::new(||true))}
    }
    #[test]fn private_outer_intent_created_once_and_source_untouched()->Result<()>{
        let f=Fixture::new()?;let p=f.prepare()?;let duplicate=f.prepare()?;let expected=p.basis.record.clone();
        assert_eq!(p.preview()?[0].sha256,sha(MANIFEST));
        assert_eq!(p.record_private_intent(true),IntentWrite::RecordedAndSynced);
        assert_eq!(inspect_expected(&f.project,&f.ws,&expected,&ResultGuard::default(),&||true),IntentObservation::IntactIntentObserved);
        let reopened=StudyProject::open(f.project.root(),f.project.bound_library())?;
        assert_eq!(inspect_private_intent(&reopened,&f.ws,ID,&ResultGuard::default(),&||true),IntentObservation::IntactIntentObserved);
        assert!(f.prepare().is_err());assert_eq!(duplicate.record_private_intent(true),IntentWrite::NotAttempted);
        assert_eq!(fs::read(f.source.join("main.py"))?,SOURCE);
        assert!(!f.tools.join(ID).exists());Ok(())
    }
    #[test]fn private_outer_intent_torn_and_revoked_are_unknown_without_repair()->Result<()>{
        let f=Fixture::new()?;
        let inspect=||inspect_private_intent(&f.project,&f.ws,ID,&ResultGuard::default(),&||true);
        assert_eq!(inspect(),IntentObservation::NotObserved);
        let journal=f.tools.join(".litshop-ptc-copy-ptc_copy");private(&journal)?;
        assert_eq!(inspect(),IntentObservation::Unknown);
        fs::write(journal.join("intent.json"),b"torn")?;
        assert_eq!(inspect(),IntentObservation::Unknown);
        assert_eq!(fs::read(journal.join("intent.json"))?,b"torn");
        f.ws.revoke();assert_eq!(inspect(),IntentObservation::Unknown);Ok(())
    }
    #[test]fn private_outer_intent_rejects_extra_decline_and_stale_source()->Result<()>{
        let f=Fixture::new()?;assert_eq!(f.prepare()?.record_private_intent(false),IntentWrite::NotAttempted);
        private(&f.source.join(".litshop-workspace"))?;assert!(f.prepare().is_err());
        fs::remove_dir(f.source.join(".litshop-workspace"))?;
        let p=f.prepare()?;fs::write(f.source.join("main.py"),b"def run(input,ctx): return 2\n")?;
        assert_eq!(p.record_private_intent(true),IntentWrite::NotAttempted);
        assert!(fs::read_dir(&f.tools)?.next().is_none());Ok(())
    }
}
