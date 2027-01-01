//! Private Linux boundary for reviewed outer PTC intent and exact publication.
//! Neither the journal nor a publication result authorizes execution, source
//! cleanup, archive export, or automatic recovery. No public caller.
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
    fn read_intent(&self,r:&IntentRecord)->Result<IntentRecord>{
        let j=dir_at(&self.tools,&r.journal())?;private_dir(&j)?;
        ensure!(names(&j,2)?==["intent.json"],"Unexpected private intent contents");
        let mut f=file_at(&j,"intent.json")?;let before=ordinary_file(&f)?;
        ensure!(before.mode()&0o777==0o600&&before.len()<=MAX_RECORD as u64,"Invalid intent file");
        let mut bytes=Vec::new();(&mut f).take(MAX_RECORD as u64+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64==before.len()&&unchanged(&before,&ordinary_file(&f)?)
            &&unchanged(&before,&ordinary_file(&file_at(&j,"intent.json")?)?)
            &&id(&private_dir(&j)?)==id(&private_dir(&dir_at(&self.tools,&r.journal())?)?),"Intent changed");
        let parsed:IntentRecord=serde_json::from_slice(&bytes)?;parsed.validate()?;
        ensure!(serde_json::to_vec(&parsed)?==bytes,"Noncanonical private intent");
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
        ensure!(p.read_intent(r)?==*r&&current(),"Private intent changed");p.verify()?;Ok(())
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
            &&p.read_intent(r)?==*r&&p.stamp()?==r.parent_stamp&&current(),"Outer PTC publication uncertain");
        Ok(())
    })();
    if result.is_ok(){PublicationBoundary::PublishedAndSynced}else if attempted{PublicationBoundary::PublicationUnknown}else{PublicationBoundary::NotPublished}
}
