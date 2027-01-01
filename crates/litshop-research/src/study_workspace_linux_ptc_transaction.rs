// Private Linux boundary for reviewed outer PTC intent and exact publication.
// Neither the journal nor a publication result authorizes execution, source
// cleanup, archive export, or automatic recovery. No public caller.
use super::*;

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemberProof {
    pub name:String,
    pub len:u64,
    pub sha256:String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct IntentRecord {
    pub schema:u8,
    pub transaction:Uuid,
    pub project:Uuid,
    pub generation:u64,
    pub tool:String,
    pub workspace_stamp:String,
    pub parent_stamp:String,
    pub package_sha256:String,
    pub members:[MemberProof;2],
}
impl IntentRecord{
    fn validate(&self)->Result<()>{
        ensure!(self.schema==1&&!self.project.is_nil()&&!self.transaction.is_nil()
            &&litshop_plugins::ptc_wire::is_name(&self.tool),"Invalid private PTC intent");
        for s in [&self.workspace_stamp,&self.parent_stamp,&self.package_sha256]{valid_sha(s)?;}
        ensure!(self.members[0].name=="manifest.json"&&self.members[0].len>0&&self.members[0].len<=16384
            &&matches!(self.members[1].name.as_str(),"index.ts"|"main.py")
            &&self.members[1].len<=65536,"Invalid private PTC member proof");
        for m in &self.members{valid_sha(&m.sha256)?;}
        Ok(())
    }
    fn journal(&self)->String{format!(".litshop-ptc-copy-{}",self.tool)}
    fn stage(&self)->String{format!(".litshop-ptc-stage-{}",self.transaction)}
}
/// Internal response only; a torn/occupied journal is never a new approval.
#[derive(Debug,PartialEq,Eq)]
pub(crate) enum IntentWrite{NotAttempted,RecordedAndSynced,Unknown}
#[derive(Debug,PartialEq,Eq)]
pub(crate) enum IntentObservation{NotObserved,IntactIntentObserved,Unknown}
#[derive(Debug,PartialEq,Eq)]
pub(crate) enum PublicationBoundary{NotPublished,PublishedAndSynced,PublicationUnknown}

struct Parent {
    project_path:PathBuf,library_path:PathBuf,project:File,library:File,
    agents:File,tools:File,mounts:(u64,u64),
}
impl Parent{
    fn open(project_path:&Path,library_path:&Path)->Result<Self>{
        let project=absolute_dir(project_path)?;private_dir(&project)?;local_fs(&project)?;
        let library=absolute_dir(library_path)?;
        let mounts=verify_volume_separation(&project,&library,library_path)?;
        let agents=dir_at(&project,".agents")?;private_dir(&agents)?;
        let tools=dir_at(&agents,"tools")?;private_dir(&tools)?;
        ensure!(unsafe{libc::flock(tools.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}==0,"Outer PTC parent busy");
        let p=Self{project_path:project_path.into(),library_path:library_path.into(),project,library,agents,tools,mounts};
        p.verify()?;Ok(p)
    }
    fn verify(&self)->Result<()>{
        let p=absolute_dir(&self.project_path)?;let l=absolute_dir(&self.library_path)?;
        ensure!(id(&private_dir(&p)?)==id(&private_dir(&self.project)?)
            &&id(&l.metadata()?)==id(&self.library.metadata()?)
            &&verify_volume_separation(&p,&l,&self.library_path)?==self.mounts,"Outer PTC root changed");
        let a=dir_at(&p,".agents")?;let t=dir_at(&a,"tools")?;
        ensure!(id(&private_dir(&a)?)==id(&private_dir(&self.agents)?)
            &&id(&private_dir(&t)?)==id(&private_dir(&self.tools)?),"Outer PTC parent changed");Ok(())
    }
    fn stamp(&self)->Result<String>{
        self.verify()?;
        Ok(hash(&serde_json::to_vec(&("litshop-outer-ptc-tools-linux-v1",
            self.project_path.as_os_str().as_encoded_bytes(),self.library_path.as_os_str().as_encoded_bytes(),
            self.mounts,id(&private_dir(&self.project)?),id(&self.library.metadata()?),
            id(&private_dir(&self.agents)?),id(&private_dir(&self.tools)?)))?))
    }
    fn exists(&self,name:&str)->Result<bool>{
        match entry_at(&self.tools,name){Ok(_)=>Ok(true),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(_)=>bail!("Outer PTC lookup unavailable")}
    }
    fn vacant(&self,r:&IntentRecord,allow_journal:bool,allow_stage:bool)->Result<()>{
        self.verify()?;ensure!(self.stamp()?==r.parent_stamp,"Outer PTC parent changed");
        let n=names(&self.tools,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?;
        ensure!(ptc_destination_presence(&n,&r.tool,|s|self.exists(s))?==OuterPtcDestinationPresence::Vacant,"Outer PTC destination occupied");
        let j=r.journal();let s=r.stage();
        for name in &n{
            let folded=name.to_ascii_lowercase();
            if folded.starts_with(".litshop-ptc-copy-"){
                ensure!(allow_journal&&name==&j,"Unresolved PTC intent blocks publication");
            }
            if folded.starts_with(".litshop-ptc-stage-"){
                ensure!(allow_stage&&name==&s,"Unresolved PTC stage blocks publication");
            }
        }
        ensure!(allow_journal==self.exists(&j)?&&allow_stage==self.exists(&s)?,"PTC private namespace changed");
        Ok(())
    }
    fn read_intent(&self,r:&IntentRecord)->Result<IntentRecord>{self.read_selected_intent(&r.tool)}
    fn read_selected_intent(&self,tool:&str)->Result<IntentRecord>{
        ensure!(litshop_plugins::ptc_wire::is_name(tool),"Invalid PTC package ID");
        let journal=format!(".litshop-ptc-copy-{tool}");
        let j=dir_at(&self.tools,&journal)?;private_dir(&j)?;
        ensure!(names(&j,2)?==["intent.json"],"Unexpected private intent contents");
        let mut f=file_at(&j,"intent.json")?;let before=ordinary_file(&f)?;
        ensure!(before.mode()&0o777==0o600&&before.len()<=MAX_RECORD as u64,"Invalid intent file");
        let mut bytes=Vec::new();(&mut f).take(MAX_RECORD as u64+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64==before.len()&&unchanged(&before,&ordinary_file(&f)?)
            &&unchanged(&before,&ordinary_file(&file_at(&j,"intent.json")?)?)
            &&id(&private_dir(&j)?)==id(&private_dir(&dir_at(&self.tools,&journal)?)?),"Intent changed");
        let parsed:IntentRecord=serde_json::from_slice(&bytes)?;parsed.validate()?;
        ensure!(parsed.tool==tool&&serde_json::to_vec(&parsed)?==bytes,"Noncanonical private intent");
        Ok(parsed)
    }
}

/// Only called by private owner lane with a consumed exact current review.
/// Set attempted before mkdir so every possible effect is conservatively Unknown.
/// The callback must only revalidate separate held source and owner state; no
/// recursive project lock or external wait is permitted.
pub(crate) fn record_intent(root:&Path,library:&Path,token:crate::study_ptc_compiler::outer_copy_intent::ApprovedIntent,current:&dyn Fn()->bool)->IntentWrite{
    let r=token.record();
    let mut attempted=false;
    let result=(||->Result<()>{
        r.validate()?;ensure!(current(),"Owner review unavailable");
        let p=Parent::open(root,library)?;p.vacant(r,false,false)?;
        let bytes=serde_json::to_vec(r)?;ensure!(bytes.len()<=MAX_RECORD,"PTC intent exceeds budget");
        ensure!(current(),"Owner review unavailable");
        attempted=true;mkdir(&p.tools,&r.journal())?;
        p.tools.sync_all()?;
        p.vacant(r,true,false)?;ensure!(current(),"Owner review unavailable");
        let j=dir_at(&p.tools,&r.journal())?;private_dir(&j)?;
        let mut f=new_file(&j,"intent.json")?;
        f.write_all(&bytes)?;f.sync_all()?;j.sync_all()?;p.tools.sync_all()?;
        p.vacant(r,true,false)?;
        let named_j=dir_at(&p.tools,&r.journal())?;
        ensure!(id(&private_dir(&j)?)==id(&private_dir(&named_j)?)
            &&unchanged(&ordinary_file(&f)?,&ordinary_file(&file_at(&named_j,"intent.json")?)?)
            &&p.read_intent(r)?==*r&&current(),"Private intent changed");
        p.verify()?;Ok(())
    })();
    if result.is_ok(){IntentWrite::RecordedAndSynced}else if attempted{IntentWrite::Unknown}else{IntentWrite::NotAttempted}
}
/// Read-only inspection of an exact expected record. Never reconstructs an
/// approval token or claims historical fsync was successful.
pub(crate) fn inspect_intent(root:&Path,library:&Path,r:&IntentRecord,current:&dyn Fn()->bool)->IntentObservation{
    (||->Result<IntentObservation>{
        r.validate()?;ensure!(current(),"Owner inspection unavailable");
        let p=Parent::open(root,library)?;
        if !p.exists(&r.journal())?{
            p.vacant(r,false,false)?;ensure!(current(),"Owner inspection unavailable");return Ok(IntentObservation::NotObserved)
        }
        p.vacant(r,true,false)?;
        ensure!(p.read_intent(r)?==*r&&current(),"Private intent changed");p.verify()?;
        Ok(IntentObservation::IntactIntentObserved)
    })().unwrap_or(IntentObservation::Unknown)
}
/// Inspect a selected fixed namespace after restart. Decoding a record does
/// not reconstruct a consumed approval. Compare current authority/source in
/// the caller predicate while the physical outer parent remains held.
pub(crate) fn inspect_selected(root:&Path,library:&Path,tool:&str,current:&dyn Fn()->bool,accept:&dyn Fn(&IntentRecord)->bool)->IntentObservation{
    (||->Result<IntentObservation>{
        ensure!(litshop_plugins::ptc_wire::is_name(tool)&&current(),"Owner inspection unavailable");
        let p=Parent::open(root,library)?;
        let journal=format!(".litshop-ptc-copy-{tool}");
        if !p.exists(&journal)?{
            let names=names(&p.tools,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?;
            ensure!(ptc_destination_presence(&names,tool,|s|p.exists(s))?==OuterPtcDestinationPresence::Vacant
                &&!names.iter().any(|s|{let k=s.to_ascii_lowercase();k.starts_with(".litshop-ptc-copy-")||k.starts_with(".litshop-ptc-stage-")}),
                "Unresolved outer PTC namespace");
            p.verify()?;ensure!(current(),"Owner inspection unavailable");return Ok(IntentObservation::NotObserved)
        }
        let r=p.read_selected_intent(tool)?;
        p.vacant(&r,true,false)?;
        ensure!(accept(&r)&&p.read_selected_intent(tool)?==r&&current(),"Private intent changed");
        p.verify()?;Ok(IntentObservation::IntactIntentObserved)
    })().unwrap_or(IntentObservation::Unknown)
}
struct Stage {dir:File,files:[File;2],ids:[(u64,u64);2]}
impl Stage{
    fn open(p:&Parent,r:&IntentRecord)->Result<Self>{
        let dir=dir_at(&p.tools,&r.stage())?;private_dir(&dir)?;
        let files=[file_at(&dir,&r.members[0].name)?,file_at(&dir,&r.members[1].name)?];
        let ids=[id(&ordinary_file(&files[0])?),id(&ordinary_file(&files[1])?)];
        let stage=Self{dir,files,ids};stage.verify(p,r,&r.stage())?;Ok(stage)
    }
    fn verify(&self,p:&Parent,r:&IntentRecord,name:&str)->Result<()>{
        p.verify()?;
        let current=dir_at(&p.tools,name)?;
        ensure!(id(&private_dir(&current)?)==id(&private_dir(&self.dir)?),"Stage identity changed");
        let mut expected=r.members.iter().map(|m|m.name.clone()).collect::<Vec<_>>();expected.sort();
        ensure!(names(&self.dir,3)?==expected,"Unexpected staging contents");
        for (i,m) in r.members.iter().enumerate(){
            use std::os::unix::fs::FileExt;
            let f=&self.files[i];let before=ordinary_file(f)?;
            ensure!(id(&before)==self.ids[i]&&before.len()==m.len,"Stage member changed");
            let mut bytes=vec![0u8;m.len as usize];f.read_exact_at(&mut bytes,0)?;
            let after=ordinary_file(f)?;let named=file_at(&current,&m.name)?;
            ensure!(unchanged(&before,&after)&&unchanged(&after,&ordinary_file(&named)?)
                &&hash(&bytes)==m.sha256,"Stage member changed");
        }
        ensure!(names(&current,3)?==expected,"Stage membership changed");p.verify()
    }
}
/// No-replace filesystem publication of an already prepared stage. NOT a
/// migration transaction commit. No caller may make a package loadable based
/// on this alone; durable settlement/repair/archive gating are separate.
fn publish_stage(root:&Path,library:&Path,r:&IntentRecord,current:&dyn Fn()->bool)->PublicationBoundary{
    let mut attempted=false;
    let result=(||->Result<()>{
        r.validate()?;ensure!(current(),"Outer PTC review unavailable");
        let p=Parent::open(root,library)?;p.vacant(r,true,true)?;
        ensure!(p.read_intent(r)?==*r,"Exact private intent unavailable");
        let stage=Stage::open(&p,r)?;
        for f in &stage.files{f.sync_all()?;}stage.dir.sync_all()?;p.tools.sync_all()?;
        p.vacant(r,true,true)?;stage.verify(&p,r,&r.stage())?;
        ensure!(p.read_intent(r)?==*r&&current(),"Outer PTC review unavailable");
        attempted=true;
        rename(&p.tools,&r.stage(),&p.tools,&r.tool,libc::RENAME_NOREPLACE)?;
        p.tools.sync_all()?;
        stage.verify(&p,r,&r.tool)?;
        let n=names(&p.tools,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?;
        ensure!(!p.exists(&r.stage())?&&ptc_destination_presence(&n,&r.tool,|s|p.exists(s))?==OuterPtcDestinationPresence::ExactPackageName
            &&n.iter().all(|name|{
                let k=name.to_ascii_lowercase();
                (!k.starts_with(".litshop-ptc-copy-")||name==&r.journal())&&!k.starts_with(".litshop-ptc-stage-")
            })&&p.read_intent(r)?==*r&&p.stamp()?==r.parent_stamp&&current(),"Outer PTC publication uncertain");
        Ok(())
    })();
    if result.is_ok(){PublicationBoundary::PublishedAndSynced}else if attempted{PublicationBoundary::PublicationUnknown}else{PublicationBoundary::NotPublished}
}

// Separate owner-only archive capture. Hold the existing physical metadata
// parent and cooperative writer lock; never acquire generic outer authority.
#[derive(PartialEq,Eq)]
pub(crate) struct RawOuterPackage{
    pub tool:String,pub entry:String,pub manifest:Vec<u8>,pub source:Vec<u8>,
    package_id:(u64,u64),manifest_id:(u64,u64),entry_id:(u64,u64),
}
pub(crate) struct HeldOuterArchive{
    parent:Parent,
    stamp:String,
    packages:Vec<RawOuterPackage>,
}
fn archive_member(package:&File,name:&str,limit:usize)->Result<(Vec<u8>,(u64,u64))>{
    let mut f=file_at(package,name)?;let before=ordinary_file(&f)?;
    ensure!(before.len()<=limit as u64,"Outer package exceeds portable limit");
    let mut bytes=Vec::new();(&mut f).take(limit as u64+1).read_to_end(&mut bytes)?;
    let after=ordinary_file(&f)?;let named=file_at(package,name)?;
    ensure!(bytes.len() as u64==before.len()&&unchanged(&before,&after)&&unchanged(&after,&ordinary_file(&named)?),
        "Outer package member changed");Ok((bytes,id(&before)))
}
fn archive_packages(parent:&Parent,current:&dyn Fn()->bool)->Result<Vec<RawOuterPackage>>{
    ensure!(current(),"Outer tools archive review unavailable");parent.verify()?;
    // Scope is intentionally only outer tools. Do not label an archive of an
    // unreviewed broader extension namespace as complete.
    ensure!(names(&parent.agents,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?==["tools"],"Outer extension namespace requires separate portable review");
    let selected=names(&parent.tools,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?;
    ensure!(!selected.is_empty()&&selected.iter().all(|tool|litshop_plugins::ptc_wire::is_name(tool)),
        "Outer tools contain unresolved transactions or unsupported authored entries");
    let mut packages=Vec::with_capacity(selected.len());
    for tool in &selected{
        ensure!(current(),"Outer tools archive review unavailable");
        let package=dir_at(&parent.tools,tool)?;let package_id=id(&private_dir(&package)?);
        let members=names(&package,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?;
        ensure!(members.len()==2&&members.iter().any(|n|n=="manifest.json"),"Outer package has extra or missing members");
        let entry=members.iter().find(|n|n.as_str()!="manifest.json").context("Outer package entry missing")?;
        ensure!(matches!(entry.as_str(),"index.ts"|"main.py"),"Unsupported outer package entry");
        let (manifest,manifest_id)=archive_member(&package,"manifest.json",16384)?;
        let (source,entry_id)=archive_member(&package,entry,65536)?;
        let named=dir_at(&parent.tools,tool)?;
        ensure!(id(&private_dir(&named)?)==package_id&&names(&named,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?==members,
            "Outer package membership changed");
        packages.push(RawOuterPackage{tool:tool.clone(),entry:entry.clone(),manifest,source,package_id,manifest_id,entry_id});
    }
    parent.verify()?;
    ensure!(names(&parent.agents,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?==["tools"]
        &&names(&parent.tools,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?==selected&&current(),"Outer tools inventory changed");
    Ok(packages)
}
impl HeldOuterArchive{
    pub(crate) fn capture(root:&Path,library:&Path,current:&dyn Fn()->bool)->Result<Self>{
        let parent=Parent::open(root,library)?;let stamp=parent.stamp()?;
        let packages=archive_packages(&parent,current)?;
        let result=Self{parent,stamp,packages};result.revalidate(current)?;Ok(result)
    }
    /// Device-local identity only. The portable section must never serialize
    /// any physical IDs or reuse this observation as source authority.
    pub(crate) fn identity_stamp(&self)->Result<String>{
        Ok(hash(&serde_json::to_vec(&(&self.stamp,self.packages.iter().map(|p|
            (&p.tool,p.package_id,p.manifest_id,p.entry_id)).collect::<Vec<_>>()))?))
    }
    pub(crate) fn packages(&self)->&[RawOuterPackage]{&self.packages}
    pub(crate) fn revalidate(&self,current:&dyn Fn()->bool)->Result<()>{
        ensure!(self.parent.stamp()?==self.stamp&&archive_packages(&self.parent,current)?==self.packages&&current(),
            "Reviewed outer tools source changed");Ok(())
    }
}

/// Validated portable bytes only; actual creation also requires the
/// archive module's private new-stage token. No ordinary filesystem API.
pub(crate) struct PortableRestoreMembers{
    pub tool:String,pub entry:String,pub manifest:Vec<u8>,pub source:Vec<u8>,
}
pub(crate) fn restore_outer_into_new_stage(stage:&crate::research_archive::OuterRestoreStage<'_>,packages:&[PortableRestoreMembers],current:&dyn Fn()->bool)->Result<HeldOuterArchive>{
    ensure!(current()&&!packages.is_empty()&&packages.len()<=crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES,"Outer tools restore unavailable");
    let root_path=stage.root();let library_path=stage.library();let parent_path=stage.parent();
    ensure!(root_path.parent()==Some(parent_path)&&root_path.file_name().and_then(|n|n.to_str())==Some(stage.project_id()),"Invalid private outer restore stage");
    let parent=absolute_dir(parent_path)?;private_dir(&parent)?;
    let root=dir_at(&parent,stage.project_id())?;private_dir(&root)?;local_fs(&root)?;
    let library=absolute_dir(library_path)?;let mounts=verify_volume_separation(&root,&library,library_path)?;
    let verify=||->Result<()>{
        ensure!(current(),"Outer tools restore cancelled");
        let p=absolute_dir(parent_path)?;let r=dir_at(&p,stage.project_id())?;let l=absolute_dir(library_path)?;
        ensure!(id(&private_dir(&p)?)==id(&private_dir(&parent)?)&&id(&private_dir(&r)?)==id(&private_dir(&root)?)
            &&id(&l.metadata()?)==id(&library.metadata()?)&&verify_volume_separation(&r,&l,library_path)?==mounts,"Outer restore stage changed");
        Ok(())
    };
    verify()?;
    // Preflight the complete canonical name list before *any* member write.
    let mut last:Option<&str>=None;
    for package in packages{
        ensure!(litshop_plugins::ptc_wire::is_name(&package.tool)&&last.is_none_or(|name|name<package.tool.as_str())
            &&matches!(package.entry.as_str(),"index.ts"|"main.py")
            &&!package.manifest.is_empty()&&package.manifest.len()<=16384
            &&!package.source.is_empty()&&package.source.len()<=65536,"Invalid outer restore members");
        last=Some(&package.tool);
    }
    // This is only the fresh private root already created by the ordinary
    // research restore transaction. No collision is accepted or overwritten.
    mkdir(&root,".agents")?;
    let agents=dir_at(&root,".agents")?;private_dir(&agents)?;root.sync_all()?;verify()?;
    mkdir(&agents,"tools")?;
    let tools=dir_at(&agents,"tools")?;private_dir(&tools)?;agents.sync_all()?;
    for package in packages{
        verify()?;
        ensure!(id(&private_dir(&dir_at(&root,".agents")?)?)==id(&private_dir(&agents)?)
            &&id(&private_dir(&dir_at(&agents,"tools")?)?)==id(&private_dir(&tools)?),"Outer restore parent changed");
        mkdir(&tools,&package.tool)?;
        let folder=dir_at(&tools,&package.tool)?;private_dir(&folder)?;
        for (name,bytes) in [("manifest.json",package.manifest.as_slice()),(package.entry.as_str(),package.source.as_slice())]{
            verify()?;let mut file=new_file(&folder,name)?;file.write_all(bytes)?;file.sync_all()?;
            let (observed,_)=archive_member(&folder,name,bytes.len())?;
            ensure!(observed==bytes,"Outer restore member changed");
        }
        folder.sync_all()?;tools.sync_all()?;
    }
    agents.sync_all()?;root.sync_all()?;parent.sync_all()?;verify()?;
    // Reuse exact private capture including complete names, ordinary member
    // identities, no hidden logs/journals/stages and parent/root checks.
    let captured=HeldOuterArchive::capture(root_path,library_path,current)?;
    ensure!(captured.packages().len()==packages.len()&&captured.packages().iter().zip(packages).all(|(a,b)|
        a.tool==b.tool&&a.entry==b.entry&&a.manifest==b.manifest&&a.source==b.source),"Outer restore inventory changed");
    captured.revalidate(current)?;verify()?;Ok(captured)
}
#[cfg(test)]
mod tests{
    use super::*;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt,PermissionsExt};
    const TOOL:&str="ptc_publish";
    const MANIFEST:&[u8]=b"synthetic manifest";
    const ENTRY:&[u8]=b"synthetic source";
    fn private(p:&Path)->Result<()>{fs::DirBuilder::new().recursive(true).mode(0o700).create(p)?;Ok(())}
    struct F{_temp:tempfile::TempDir,root:PathBuf,library:PathBuf,record:IntentRecord,tools:PathBuf}
    impl F{
        fn new()->Result<Self>{
            let t=tempfile::tempdir_in(std::env::current_dir()?)?;
            let root=t.path().join("study");let library=t.path().join("library");private(&root)?;private(&library)?;
            let tools=root.join(".agents/tools");private(&tools)?;
            let stamp=Parent::open(&root,&library)?.stamp()?;
            let record=IntentRecord{schema:1,transaction:Uuid::new_v4(),project:Uuid::new_v4(),generation:1,tool:TOOL.into(),
                workspace_stamp:hash(b"workspace"),parent_stamp:stamp,package_sha256:hash(b"package"),
                members:[MemberProof{name:"manifest.json".into(),len:MANIFEST.len() as u64,sha256:hash(MANIFEST)},
                    MemberProof{name:"main.py".into(),len:ENTRY.len() as u64,sha256:hash(ENTRY)}]};
            // Solely fixture setup, no real owner token or public action.
            let j=tools.join(record.journal());private(&j)?;
            let i=j.join("intent.json");fs::write(&i,serde_json::to_vec(&record)?)?;fs::set_permissions(&i,fs::Permissions::from_mode(0o600))?;
            let stage=tools.join(record.stage());private(&stage)?;
            fs::write(stage.join("manifest.json"),MANIFEST)?;fs::write(stage.join("main.py"),ENTRY)?;
            Ok(Self{_temp:t,root,library,record,tools})
        }
        fn stage(&self)->PathBuf{self.tools.join(self.record.stage())}
        fn target(&self)->PathBuf{self.tools.join(TOOL)}
        fn publish(&self,current:&dyn Fn()->bool)->PublicationBoundary{publish_stage(&self.root,&self.library,&self.record,current)}
    }
    #[test]fn outer_ptc_atomic_publication_holds_exact_stage_and_never_overwrites()->Result<()>{
        let f=F::new()?;assert_eq!(f.publish(&||true),PublicationBoundary::PublishedAndSynced);
        assert!(!f.stage().exists());assert_eq!(fs::read(f.target().join("main.py"))?,ENTRY);
        assert_eq!(f.publish(&||true),PublicationBoundary::NotPublished);
        assert_eq!(fs::read(f.target().join("manifest.json"))?,MANIFEST);Ok(())
    }
    #[test]fn outer_ptc_atomic_publication_rejects_collisions_and_unsafe_stage_members()->Result<()>{
        let f=F::new()?;private(&f.tools.join("PTC_PUBLISH"))?;
        assert_eq!(f.publish(&||true),PublicationBoundary::NotPublished);
        fs::rename(f.tools.join("PTC_PUBLISH"),f.tools.join("retained_case"))?;
        fs::write(f.tools.join("ptc_publish.json"),b"existing recipe")?;
        assert_eq!(f.publish(&||true),PublicationBoundary::NotPublished);
        fs::rename(f.tools.join("ptc_publish.json"),f.tools.join("retained_recipe.json"))?;
        fs::hard_link(f.stage().join("main.py"),f.tools.join("retained_link"))?;
        assert_eq!(f.publish(&||true),PublicationBoundary::NotPublished);
        fs::remove_file(f.tools.join("retained_link"))?;
        fs::write(f.stage().join("main.py"),b"changed bytes")?;
        assert_eq!(f.publish(&||true),PublicationBoundary::NotPublished);
        assert!(f.stage().exists()&&!f.target().exists());Ok(())
    }
    #[test]fn outer_ptc_atomic_publication_real_rename_collision_is_unknown_and_preserves_both()->Result<()>{
        let f=F::new()?;let calls=std::cell::Cell::new(0);
        let result=f.publish(&||{let n=calls.get()+1;calls.set(n);if n==2{
            private(&f.target()).unwrap();fs::write(f.target().join("canary"),b"retained").unwrap();
        }true});
        assert_eq!(result,PublicationBoundary::PublicationUnknown);
        assert_eq!(fs::read(f.target().join("canary"))?,b"retained");assert!(f.stage().exists());Ok(())
    }
    #[test]fn outer_ptc_atomic_publication_post_rename_authority_loss_is_unknown()->Result<()>{
        let f=F::new()?;assert_eq!(f.publish(&||!f.target().exists()),PublicationBoundary::PublicationUnknown);
        assert_eq!(fs::read(f.target().join("main.py"))?,ENTRY);assert!(!f.stage().exists());Ok(())
    }
    #[test]fn outer_ptc_atomic_publication_refuses_changed_parent_and_lock_contention()->Result<()>{
        let f=F::new()?;let parent=Parent::open(&f.root,&f.library)?;
        assert_eq!(f.publish(&||true),PublicationBoundary::NotPublished);drop(parent);
        let retained=f.tools.with_file_name("retained-tools");fs::rename(&f.tools,&retained)?;private(&f.tools)?;
        assert_eq!(f.publish(&||true),PublicationBoundary::NotPublished);
        assert!(retained.join(f.record.stage()).exists()&&!f.target().exists());Ok(())
    }
}
