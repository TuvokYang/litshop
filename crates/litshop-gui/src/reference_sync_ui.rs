//! Existing study reference cards consume owner-only reconciliation receipts.
//! No disk IO in render or agent poll. Explicit project navigation, refresh and
//! host library publications coalesce into at most one worker per window.
//! A quiet periodic background witness detects physical folder moves that
//! did not publish a library index event; unchanged results do not flicker.
use litshop_core::{LibraryReader,UnitManifest,collection_id_from_membership};
use litshop_research::{
    literature_identity::{IdentityStatus,LibraryIdentityGeneration,probe_reference_generation},
    reference_reconciliation::{observe_reference_sync,ReferenceSyncAvailability,ReferenceSyncReceipt,ReferenceSyncRow},
    study_project::{ReferenceStatus,StudyProject},
};
use std::{collections::{BTreeMap,BTreeSet},path::{Path,PathBuf},sync::{
    Arc,Weak,OnceLock,Mutex,mpsc,atomic::{AtomicBool,AtomicU64,Ordering},
},time::{Duration,Instant}};

const PHYSICAL_RECHECK_INTERVAL:Duration=Duration::from_secs(30);
type Pulse=Arc<AtomicU64>;
static LIBRARY_PULSES:OnceLock<Mutex<BTreeMap<PathBuf,Weak<AtomicU64>>>>=OnceLock::new();

fn subscribe(library:&Path)->Pulse{
    let mut pulses=LIBRARY_PULSES.get_or_init(Default::default).lock().unwrap_or_else(|e|e.into_inner());
    pulses.retain(|_,v|v.strong_count()>0);
    if let Some(pulse)=pulses.get(library).and_then(Weak::upgrade){return pulse}
    let pulse=Arc::new(AtomicU64::new(0));
    pulses.insert(library.to_owned(),Arc::downgrade(&pulse));pulse
}

/// Host publication notification. No paths from Agent arguments, no filesystem
/// or library calls. The real index generation is checked by the worker.
pub(super) fn library_changed(library:&Path){
    let Some(pulses)=LIBRARY_PULSES.get()else{return};
    let Ok(pulses)=pulses.lock()else{return};
    if let Some(pulse)=pulses.get(library).and_then(Weak::upgrade){
        pulse.fetch_add(1,Ordering::AcqRel);
    }
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct Owner{
    root:PathBuf,library:PathBuf,project_id:String,generation:u64,
    /// Classification names are looked up only for the currently visible
    /// page; the observer's cached relation rows remain available for all refs.
    visible:BTreeSet<String>,
}
impl Owner{
    pub(super) fn new(root:&Path,library:&Path,id:&str,generation:u64,visible:BTreeSet<String>)->Self{
        Self{root:root.into(),library:library.into(),project_id:id.into(),generation,visible}
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
struct Projection{rows:BTreeMap<String,ReferenceSyncRow>,paths:BTreeMap<String,String>}

fn organization_path(by_id:&BTreeMap<&str,&litshop_core::CollectionDefinition>,id:&str)->Option<String>{
    let mut parts=Vec::new();
    let mut seen=BTreeSet::new();
    let mut current=Some(id);
    while let Some(id)=current{
        if seen.len()>=128||!seen.insert(id){return None}
        let row=by_id.get(id)?;
        if row.deleted{return None}
        parts.push(row.name.as_str());current=row.parent_id.as_deref();
    }
    parts.reverse();
    let path=parts.join("/");
    (path.len()<=8192&&!path.is_empty()).then_some(path)
}

fn current_paths(by_id:&BTreeMap<&str,&litshop_core::CollectionDefinition>,manifest:&UnitManifest)->String{
    // Do not present a historical collection hint as a live path. Legacy
    // literal collection labels remain current manifest metadata.
    let mut paths=BTreeSet::new();
    let mut size=0usize;
    for key in &manifest.metadata.collections{
        let path=match collection_id_from_membership(key){
            Some(id)=>organization_path(by_id,id),
            None if !key.is_empty()&&key.len()<=8192=>Some(key.clone()),
            None=>None,
        };
        if let Some(path)=path{
            size=size.saturating_add(path.len()+2);
            if size>8192{break}
            paths.insert(path);
        }
    }
    paths.into_iter().collect::<Vec<_>>().join("; ")
}

fn paths_for(owner:&Owner,receipt:&ReferenceSyncReceipt,guard:&dyn Fn()->bool)->BTreeMap<String,String>{
    let mut paths=BTreeMap::new();
    if receipt.availability!=ReferenceSyncAvailability::Ready||!guard(){return paths}
    let Some(generation)=receipt.index_generation.as_ref()else{return paths};
    let Ok(library)=LibraryReader::open(&owner.library)else{return paths};
    let Ok(org)=library.organization()else{return paths};
    let by_id:BTreeMap<_,_>=org.collections.iter().map(|c|(c.id.as_str(),c)).collect();
    for row in &receipt.rows{
        if !guard(){return BTreeMap::new()}
        if !owner.visible.contains(&row.reference_id)||row.reference_status!=ReferenceStatus::Attached{continue}
        let Some(resolution)=row.resolution.as_ref()else{continue};
        if !matches!(resolution.status,IdentityStatus::ExactVersion|IdentityStatus::SameUuidNewer)
            ||resolution.local_id.as_deref()!=Some(row.original_unit_id.as_str()){continue}
        let Ok(Some(manifest))=library.reference_unit(&row.original_unit_id)else{continue};
        if manifest.deleted||Some(manifest.revision)!=resolution.local_revision{continue}
        let path=current_paths(&by_id,&manifest);
        if !path.is_empty(){paths.insert(row.reference_id.clone(),path);}
    }
    if !guard()||probe_reference_generation(&owner.library)!=LibraryIdentityGeneration::Ready(generation.clone())
        ||library.organization().map_or(true,|now|now.revision!=org.revision){return BTreeMap::new()}
    paths
}

fn load(owner:&Owner,guard:&dyn Fn()->bool)->Option<Projection>{
    if !guard(){return None}
    // The optional bound handle pins the actual library and workspace when
    // available. The recovery DTO deliberately also works for an offline lib.
    let binding=StudyProject::open(&owner.root,&owner.library).ok();
    let receipt=observe_reference_sync(&owner.root,&owner.library,guard).ok()?;
    if !guard()||receipt.project_id!=owner.project_id||receipt.project_generation!=owner.generation{return None}
    let paths=paths_for(owner,&receipt,guard);
    let current=StudyProject::recover_snapshot(&owner.root).ok()?;
    if current.id!=owner.project_id||current.generation!=owner.generation||!guard(){return None}
    if receipt.availability!=ReferenceSyncAvailability::LibraryUnavailable{
        if let Some(binding)=binding{if binding.revalidate().is_err(){return None}}
    }
    let source=match receipt.availability{
        ReferenceSyncAvailability::Ready=>LibraryIdentityGeneration::Ready(receipt.index_generation.clone()?),
        ReferenceSyncAvailability::LibraryUnavailable=>LibraryIdentityGeneration::LibraryUnavailable,
        ReferenceSyncAvailability::IndexUnavailable=>LibraryIdentityGeneration::IndexUnavailable,
    };
    if probe_reference_generation(&owner.library)!=source||!guard(){return None}
    Some(Projection{rows:receipt.rows.into_iter().map(|row|(row.reference_id.clone(),row)).collect(),paths})
}

struct Pending{owner:Owner,epoch:Arc<AtomicBool>,rx:mpsc::Receiver<Option<Projection>>}
struct Published{owner:Owner,projection:Projection}
#[derive(Default)]
pub(super) struct ReferenceUi{
    library:Option<(PathBuf,Pulse)>,
    pulse_seen:u64,
    wanted:Option<Owner>,
    pending:Option<Pending>,
    published:Option<Published>,
    dirty:bool,
    recheck_at:Option<Instant>,
}
impl Drop for ReferenceUi{
    fn drop(&mut self){if let Some(pending)=&self.pending{pending.epoch.store(false,Ordering::Release);}}
}
impl ReferenceUi{
    pub(super) fn invalidate(&mut self){
        if let Some(pending)=&self.pending{pending.epoch.store(false,Ordering::Release);}
        self.published=None;
        self.recheck_at=None;
        self.dirty=true;
    }
    pub(super) fn poll(&mut self,wanted:Option<Owner>)->bool{
        self.poll_with(wanted,load)
    }
    fn poll_with(&mut self,wanted:Option<Owner>,
        loader:impl FnOnce(&Owner,&dyn Fn()->bool)->Option<Projection>+Send+'static)->bool{
        let mut changed=false;
        if self.wanted!=wanted{
            self.invalidate();
            self.wanted=wanted;
            changed=true;
        }
        if let Some(owner)=&self.wanted{
            if self.library.as_ref().is_none_or(|(path,_)|path!=&owner.library){
                let signal=subscribe(&owner.library);
                self.pulse_seen=signal.load(Ordering::Acquire);
                self.library=Some((owner.library.clone(),signal));
            }
        }else{
            self.library=None;
        }
        if let Some((_,pulse))=&self.library{
            let stamp=pulse.load(Ordering::Acquire);
            if stamp!=self.pulse_seen{
                self.pulse_seen=stamp;
                self.invalidate();
                changed=true;
            }
        }
        if let Some(pending)=&self.pending{
            let result=match pending.rx.try_recv(){
                Ok(v)=>Some(v),Err(mpsc::TryRecvError::Disconnected)=>Some(None),Err(mpsc::TryRecvError::Empty)=>None,
            };
            if let Some(result)=result{
                let pending=self.pending.take().expect("known reference worker");
                if pending.epoch.load(Ordering::Acquire)&&self.wanted.as_ref()==Some(&pending.owner){
                    self.recheck_at=Some(Instant::now()+PHYSICAL_RECHECK_INTERVAL);
                    // Same owner and unchanged current receipt: leave the
                    // visible cards intact, without a per-interval redraw.
                    let same=match (&self.published,&result){
                        (Some(old),Some(new))=>old.owner==pending.owner&&old.projection==*new,
                        (None,None)=>true,
                        _=>false,
                    };
                    if !same{
                        self.published=result.map(|projection|Published{owner:pending.owner,projection});
                        changed=true;
                    }
                }
            }
        }
        if self.pending.is_none()&&!self.dirty&&self.wanted.is_some()&&self.recheck_at.is_some_and(|at|Instant::now()>=at){
            // Only an already bound visible reference view is polled. Keep
            // the previous cards until this worker returns; exact scope or
            // publication changes still invalidate them immediately.
            self.recheck_at=None;
            self.dirty=true;
        }
        if self.pending.is_none()&&self.dirty{
            if let (Some(owner),Some((_,pulse)))=(&self.wanted,&self.library){
                let owner=owner.clone();
                let target=owner.clone();
                let pulse=pulse.clone();
                let stamp=self.pulse_seen;
                let epoch=Arc::new(AtomicBool::new(true));let live=epoch.clone();
                let(tx,rx)=mpsc::sync_channel(1);
                self.dirty=false;
                if std::thread::Builder::new().name("study-reference-observer".into()).spawn(move||{
                    let guard=||live.load(Ordering::Acquire)&&pulse.load(Ordering::Acquire)==stamp;
                    let result=loader(&target,&guard);
                    let _=tx.send(if guard(){result}else{None});
                }).is_ok(){self.pending=Some(Pending{owner,epoch,rx});}
                else{self.recheck_at=Some(Instant::now()+PHYSICAL_RECHECK_INTERVAL);}
                // A quiet recheck has no loading indication. The initial or
                // newly invalidated view already notified its state change.
                changed|=self.published.is_none();
            }
        }
        changed
    }
    fn matching(&self,root:&Path,library:&Path,project:&str,generation:u64)->Option<&Projection>{
        let published=self.published.as_ref()?;
        let (signal_root,signal)=self.library.as_ref()?;
        (signal_root==library&&signal.load(Ordering::Acquire)==self.pulse_seen
            &&published.owner.root==root&&published.owner.library==library
            &&published.owner.project_id==project&&published.owner.generation==generation)
            .then_some(&published.projection)
    }
    pub(super) fn row(&self,root:&Path,library:&Path,project:&str,generation:u64,reference:&str)->Option<&ReferenceSyncRow>{
        self.matching(root,library,project,generation)?.rows.get(reference)
    }
    pub(super) fn path(&self,root:&Path,library:&Path,project:&str,generation:u64,reference:&str)->Option<&str>{
        self.matching(root,library,project,generation)?.paths.get(reference).map(String::as_str)
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Badge{Linked,NewVersion,Candidate,Ambiguous,Missing,Deleted,DeletedCandidate,Detached,Offline,IndexUnavailable,Unverified}
impl Badge{
    pub(super) fn for_ref(status:ReferenceStatus,row:Option<&ReferenceSyncRow>)->Self{
        if status==ReferenceStatus::Detached{return Self::Detached}
        let Some(resolution)=row.filter(|r|r.reference_status==status).and_then(|r|r.resolution.as_ref())else{
            return if status==ReferenceStatus::Missing{Self::Missing}else{Self::Unverified};
        };
        match resolution.status{
            IdentityStatus::ExactVersion if status==ReferenceStatus::Attached=>Self::Linked,
            IdentityStatus::SameUuidNewer if status==ReferenceStatus::Attached=>Self::NewVersion,
            IdentityStatus::ExactVersion|IdentityStatus::SameUuidNewer|IdentityStatus::RelocatedIdentity|IdentityStatus::CandidateOnly=>Self::Candidate,
            IdentityStatus::Ambiguous=>Self::Ambiguous,
            IdentityStatus::Missing=>Self::Missing,
            IdentityStatus::Deleted if !resolution.candidates.is_empty()=>Self::DeletedCandidate,
            IdentityStatus::Deleted=>Self::Deleted,
            IdentityStatus::LibraryUnavailable=>Self::Offline,
            IdentityStatus::IndexUnavailable=>Self::IndexUnavailable,
            IdentityStatus::UnitUnavailable=>Self::Unverified,
        }
    }
    pub(super) fn key(self)->&'static str{
        match self{
            Self::Linked=>"study.ref.attached",
            Self::NewVersion=>"study.ref.new-version",
            Self::Candidate=>"study.ref.candidate",
            Self::Ambiguous=>"study.ref.ambiguous",
            Self::Missing=>"study.ref.missing",
            Self::Deleted=>"study.ref.deleted",
            Self::DeletedCandidate=>"study.ref.deleted-candidate",
            Self::Detached=>"study.ref.detached",
            Self::Offline=>"study.ref.offline",
            Self::IndexUnavailable=>"study.ref.index-unavailable",
            Self::Unverified=>"study.ref.unverified",
        }
    }
    pub(super) fn color(self)->u32{
        match self{
            Self::Linked=>0x247A55,
            Self::NewVersion|Self::Candidate|Self::Ambiguous|Self::Missing|Self::Deleted|Self::DeletedCandidate=>crate::design_system::WARN,
            _=>crate::design_system::MUTED,
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use anyhow::Result;
    use litshop_research::literature_identity::{IdentityBasis,IdentityResolution,resolve_reference_identity};
    use litshop_research::study_project::LiteratureSnapshot;

    fn projection()->Projection{Projection{rows:BTreeMap::new(),paths:BTreeMap::new()}}
    fn wait_until(mut f:impl FnMut()->bool){
        let end=Instant::now()+Duration::from_secs(5);
        while !f(){assert!(Instant::now()<end,"reference worker timed out");std::thread::sleep(Duration::from_millis(5));}
    }
    #[test]
    fn reference_ui_coalesces_host_publications_and_rejects_obsolete_worker(){
        let dir=tempfile::tempdir().unwrap();
        let library=dir.path().join("library");
        let other_library=dir.path().join("different-library");
        let id=uuid::Uuid::new_v4().to_string();
        let a=Owner::new(&dir.path().join("a"),&library,&id,1,BTreeSet::from(["ref".into()]));
        let b=Owner::new(&dir.path().join("b"),&library,&id,1,BTreeSet::from(["ref".into()]));
        let mut ui=ReferenceUi::default();
        let(start_tx,start_rx)=mpsc::sync_channel(1);
        let(release_tx,release_rx)=mpsc::channel();
        ui.poll_with(Some(a.clone()),move|_,guard|{
            start_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            assert!(!guard(),"obsolete worker is canceled");
            let mut stale=projection();stale.paths.insert("ref".into(),"stale".into());Some(stale)
        });
        start_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(ui.poll_with(Some(b.clone()),|_,_|panic!("only one worker may run")));
        assert!(ui.poll_with(Some(a.clone()),|_,_|panic!("only one worker may run")));
        release_tx.send(()).unwrap();
        wait_until(||{
            ui.poll_with(Some(a.clone()),|_,_|{let mut p=projection();p.paths.insert("ref".into(),"current".into());Some(p)});
            ui.path(&a.root,&library,&id,1,"ref")==Some("current")
        });
        assert!(ui.path(&b.root,&library,&id,1,"ref").is_none());
        assert!(ui.path(&a.root,&other_library,&id,1,"ref").is_none());
        library_changed(&other_library);
        assert!(!ui.poll_with(Some(a.clone()),|_,_|panic!("unrelated library cannot trigger read")));
        library_changed(&library);
        library_changed(&library);
        assert!(ui.path(&a.root,&library,&id,1,"ref").is_none(),"hide stale view immediately");
        wait_until(||{
            ui.poll_with(Some(a.clone()),|_,_|{let mut p=projection();p.paths.insert("ref".into(),"renamed".into());Some(p)});
            ui.path(&a.root,&library,&id,1,"ref")==Some("renamed")
        });
        assert!(!ui.poll_with(Some(a),|_,_|panic!("no periodic scanning when idle")));
    }

    #[test]
    fn periodic_reference_witness_keeps_unchanged_projection_without_flicker(){
        let dir=tempfile::tempdir().unwrap();let library=dir.path().join("library");
        let id=uuid::Uuid::new_v4().to_string();
        let owner=Owner::new(&dir.path().join("study"),&library,&id,1,BTreeSet::from(["ref".into()]));
        let mut ui=ReferenceUi::default();
        let mut current=projection();current.paths.insert("ref".into(),"Science".into());
        let initial=current.clone();
        ui.poll_with(Some(owner.clone()),move|_,_|Some(initial));
        wait_until(||{
            ui.poll_with(Some(owner.clone()),|_,_|panic!("unexpected worker"));
            ui.path(&owner.root,&library,&id,1,"ref")==Some("Science")
        });
        ui.recheck_at=Some(Instant::now());
        assert!(!ui.poll_with(Some(owner.clone()),move|_,_|Some(current)));
        assert_eq!(ui.path(&owner.root,&library,&id,1,"ref"),Some("Science"));
        assert!(ui.pending.is_some());
        wait_until(||{
            assert!(!ui.poll_with(Some(owner.clone()),|_,_|panic!("unexpected worker")));
            ui.pending.is_none()
        });
        assert_eq!(ui.path(&owner.root,&library,&id,1,"ref"),Some("Science"));
        // The scoped physical observation can withhold a changed source.
        ui.recheck_at=Some(Instant::now());
        ui.poll_with(Some(owner.clone()),|_,_|Some(projection()));
        wait_until(||{ui.poll_with(Some(owner.clone()),|_,_|panic!("unexpected worker"));ui.pending.is_none()});
        assert_eq!(ui.path(&owner.root,&library,&id,1,"ref"),None);
    }
    #[test]
    fn reference_ui_classification_uses_current_manifest_and_organization_not_candidate()->Result<()>{
        let dir=tempfile::tempdir()?;
        let root=dir.path().canonicalize()?.join("library");
        let mut lib=litshop_core::Library::open(&root)?;
        let id=lib.create("paper")?;
        let a=lib.create_collection(0,"Science",None)?;
        let b=lib.create_collection(1,"Old",Some(&a))?;
        let original=LiteratureSnapshot::from_manifest(&lib.load(&id)?)?;
        lib.set_collection_membership(&id,original.revision,&b,true)?;
        let ref_id=uuid::Uuid::new_v4().to_string();
        let owner=Owner::new(dir.path(),&root,"research",1,BTreeSet::from([ref_id.clone()]));
        let live=resolve_reference_identity(&root,&original,&||true)?;
        let index_generation=live.index_generation.clone();
        let mut row=ReferenceSyncRow{reference_id:ref_id.clone(),original_unit_id:id.clone(),
            original_revision:original.revision,reference_status:ReferenceStatus::Attached,resolution:Some(live)};
        assert_eq!(Badge::for_ref(ReferenceStatus::Attached,Some(&row)),Badge::NewVersion);
        let mut receipt=ReferenceSyncReceipt{project_id:"research".into(),project_generation:1,
            refreshed:true,sequence:1,availability:ReferenceSyncAvailability::Ready,index_generation,
            rows:vec![row.clone()],changes:vec![]};
        assert_eq!(paths_for(&owner,&receipt,&||true).get(&ref_id).map(String::as_str),Some("Science/Old"));
        lib.rename_collection(2,&b,"New")?;
        assert_eq!(paths_for(&owner,&receipt,&||true).get(&ref_id).map(String::as_str),Some("Science/New"));
        row.resolution=Some(IdentityResolution{status:IdentityStatus::RelocatedIdentity,local_id:Some(id),
            local_revision:Some(original.revision+1),candidates:vec![],basis:Some(IdentityBasis::NormalizedDoi),
            index_generation:receipt.index_generation.clone()});
        assert_eq!(Badge::for_ref(ReferenceStatus::Attached,Some(&row)),Badge::Candidate);
        receipt.rows=vec![row];
        assert!(paths_for(&owner,&receipt,&||true).is_empty());
        Ok(())
    }
    #[test]
    fn reference_ui_not_verified_or_missing_never_looks_restored(){
        assert_eq!(Badge::for_ref(ReferenceStatus::Attached,None),Badge::Unverified);
        assert_eq!(Badge::for_ref(ReferenceStatus::Detached,None),Badge::Detached);
        let row=ReferenceSyncRow{reference_id:"ref".into(),original_unit_id:"unit".into(),original_revision:7,
            reference_status:ReferenceStatus::Missing,resolution:Some(IdentityResolution{
            status:IdentityStatus::ExactVersion,local_id:Some("unit".into()),local_revision:Some(7),
            basis:Some(IdentityBasis::OriginalUuid),candidates:vec![],index_generation:None})};
        assert_eq!(Badge::for_ref(ReferenceStatus::Missing,Some(&row)),Badge::Candidate);
        let mut deleted=row.clone();
        deleted.reference_status=ReferenceStatus::Attached;
        deleted.resolution=Some(IdentityResolution{status:IdentityStatus::Deleted,local_id:None,local_revision:None,
            basis:Some(IdentityBasis::NormalizedDoi),candidates:vec!["replacement".into()],index_generation:None});
        assert_eq!(Badge::for_ref(ReferenceStatus::Attached,Some(&deleted)),Badge::DeletedCandidate);
    }
}
