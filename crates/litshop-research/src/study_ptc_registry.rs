//! Owner-reviewed, inert declarative PTC version registry.
//! Saving a registration NEVER grants a tool, loads a schema, starts an
//! interpreter, executes a recipe, or changes a current/pinned session.
//! No model-facing RPC/tool is registered by this module.
use crate::{ResearchSessionLease,lifecycle_tools::LifecycleBinding,study_project::{StudyProject,existing_directory_identity_chain},
    study_scheduler::path_identity,study_ptc::check_registry_source};
use anyhow::{ensure,Context,Result};
use litshop_plugins::execution_result_guard::ResultGuard;
use rusqlite::{params,Connection,OpenFlags,OptionalExtension,TransactionBehavior};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{fs,path::{Path,PathBuf},sync::{Arc,Weak},time::Duration};
use uuid::Uuid;

const DB_NAME:&str="ptc-registrations.sqlite3";
const APP_ID:i64=0x4c505443; // LPTC
const SCHEMA:&str="CREATE TABLE ptc_registration(scope TEXT NOT NULL,name TEXT NOT NULL,revision INTEGER NOT NULL CHECK(revision>0),digest TEXT NOT NULL,source BLOB NOT NULL,origin TEXT NOT NULL,PRIMARY KEY(scope,name,revision)) WITHOUT ROWID";
const MAX_FILE:u64=32*1024*1024;
const MAX_ROWS:i64=1024;
const MAX_SOURCE:usize=32768;
fn hash(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
fn uuid(id:&str)->bool{Uuid::parse_str(id).is_ok_and(|v|!v.is_nil()&&v.to_string()==id)}
fn digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}

/// This is a requested save destination label only. Scope identifiers are
/// always derived from the actual host-held actor, not supplied by a model.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PtcRegistrationScope{Global,Research,Task}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegistrationOrigin{
    project:String,generation:u64,physical:String,binding:LifecycleBinding,
}
impl RegistrationOrigin{
    pub(crate) fn capture(project:&StudyProject,generation:u64,binding:LifecycleBinding)->Result<Self>{
        project.revalidate()?;let snapshot=project.snapshot()?;
        // Bind device-local research/task registry scopes to the real
        // project, workspace and library identities, not a copied UUID.
        let chains=[existing_directory_identity_chain(project.root())?,
            existing_directory_identity_chain(project.workspace())?,
            existing_directory_identity_chain(project.bound_library())?];
        let physical=hash(&serde_json::to_vec(&chains)?);
        let origin=Self{project:snapshot.id.clone(),generation,physical,binding};
        ensure!(origin.valid()&&snapshot.generation==generation,"Invalid PTC registration actor scope");
        project.revalidate()?;ensure!(project.snapshot()?==snapshot,"PTC registration project changed");
        Ok(origin)
    }
    fn valid(&self)->bool{
        uuid(&self.project)&&self.generation>0&&digest(&self.physical)&&self.binding.valid()
            &&self.binding.project.as_deref()==Some(self.project.as_str())
            &&self.binding.task.as_deref().is_none_or(|task|uuid(task)&&self.binding.attempt==self.binding.conversation)
    }
    fn key(&self,scope:PtcRegistrationScope)->Result<String>{
        ensure!(self.valid(),"Invalid PTC registration scope");
        Ok(match scope{
            PtcRegistrationScope::Global=>"global".into(),
            PtcRegistrationScope::Research=>format!("research:{}:{}",self.project,self.physical),
            PtcRegistrationScope::Task=>format!("task:{}:{}:{}",self.project,self.physical,
                self.binding.task.as_deref().context("Actual task registration scope unavailable")?),
        })
    }
}
#[derive(Clone,PartialEq,Eq)]
pub(crate) struct RegistrationMaterial{
    pub(crate) origin:RegistrationOrigin,pub(crate) name:String,
    pub(crate) digest:String,pub(crate) source:Vec<u8>,
    // Host-private held roots, never serialized into the registration row.
    pub(crate) roots:[PathBuf;3],
}
impl RegistrationMaterial{
    fn verify_content(&self,guard:&ResultGuard)->Result<()>{
        ensure!(self.origin.valid()&&litshop_plugins::ptc_wire::is_name(&self.name)
            &&self.source.len()<=MAX_SOURCE&&digest(&self.digest)&&hash(&self.source)==self.digest,
            "PTC registration material changed");
        check_registry_source(&self.name,&self.source,guard)
    }
}
/// One untrusted name request resolved against the actual same live reviewed
/// recipe lease. No serde or path/scope/revision input is accepted from the
/// requesting actor; the host retains a weak exact lease identity.
pub struct PtcSaveRequest{lease:Weak<ResearchSessionLease>,material:RegistrationMaterial}
impl PtcSaveRequest{
    pub fn from_reviewed_lease(lease:&Arc<ResearchSessionLease>,name:&str,guard:&ResultGuard)->Result<Self>{
        let material=lease.ptc_registration_material(name)?;
        material.verify_content(guard)?;
        Ok(Self{lease:Arc::downgrade(lease),material})
    }
    fn verify(&self,guard:&ResultGuard)->Result<()>{
        let lease=self.lease.upgrade().context("PTC registration source lease retired")?;
        ensure!(lease.ptc_registration_material(&self.material.name)?==self.material,"PTC registration source changed");
        self.material.verify_content(guard)
    }
    /// Actual owner preview, not a model-facing tool schema or authorization.
    pub fn name(&self)->&str{&self.material.name}
    pub fn source_sha256(&self)->&str{&self.material.digest}
    pub fn reviewed_source(&self)->&[u8]{&self.material.source}
    pub fn may_choose_task_scope(&self)->bool{self.material.origin.binding.task.is_some()}
    /// Real owner/control-surface entrance only. No renderer-supplied path,
    /// author-supplied scope UUID, or approval bit on the model request.
    pub fn prepare_owner(self,scope:PtcRegistrationScope,guard:&ResultGuard)->Result<PtcRegistrationReview>{
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        self.prepare_at(&registry,scope,guard)
    }
    fn prepare_at(self,registry:&Path,scope:PtcRegistrationScope,guard:&ResultGuard)->Result<PtcRegistrationReview>{
        self.verify(guard)?;
        let key=self.material.origin.key(scope)?;
        let root=RegistryRoot::capture(registry)?;
        root.disjoint(&self.material.roots)?;
        let identity=root.identity()?;
        let expected=read_current(&root,identity,&key,&self.material.name)?;
        self.verify(guard)?;
        ensure!(root.identity()?==identity,"PTC registration catalog changed");
        Ok(PtcRegistrationReview{root,identity,scope,key,expected,request:self})
    }
}

/// Same existing study-storage physical directory identity witness used by
/// device owner settings. Registry is separate from the execution-pin DB:
/// writing this catalog cannot alter profile/workspace tool grants.
struct RegistryRoot{path:PathBuf,parent:PathBuf,canonical:PathBuf,chain:Vec<(u64,u64)>,canonical_chain:Vec<(u64,u64)>}
impl RegistryRoot{
    fn capture(registry:&Path)->Result<Self>{
        let parent=registry.parent().context("PTC device settings directory missing")?.to_owned();
        ensure!(parent.is_absolute()&&!parent.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::CurDir)),"Invalid PTC device settings directory");
        let chain=existing_directory_identity_chain(&parent)?;
        let canonical=parent.canonicalize()?;let canonical_chain=existing_directory_identity_chain(&canonical)?;
        ensure!(chain.last().is_some()&&chain.last()==canonical_chain.last(),"PTC device settings directory changed");
        let root=Self{path:parent.join(DB_NAME),parent,canonical,chain,canonical_chain};
        root.verify()?;Ok(root)
    }
    fn verify(&self)->Result<()>{
        ensure!(self.path.parent()==Some(self.parent.as_path())&&existing_directory_identity_chain(&self.parent)?==self.chain
            &&self.parent.canonicalize()?==self.canonical&&existing_directory_identity_chain(&self.canonical)?==self.canonical_chain
            &&existing_directory_identity_chain(&self.parent)?==self.chain,"PTC device settings directory changed");
        Ok(())
    }
    fn disjoint(&self,roots:&[PathBuf;3])->Result<()>{
        self.verify()?;
        for path in roots{let path=path.canonicalize()?;
            ensure!(!self.canonical.starts_with(&path)&&!path.starts_with(&self.canonical),"PTC registration settings must be outside the research/library/workspace");}
        self.verify()
    }
    fn files(&self)->Result<()>{
        for suffix in ["","-journal","-wal","-shm"]{
            let mut p=self.path.as_os_str().to_owned();p.push(suffix);let path=Path::new(&p);
            crate::agent_chat_catalog::regular(path)?;
            if path.try_exists()?{
                let m=fs::symlink_metadata(path)?;ensure!(m.len()<=MAX_FILE,"Oversized PTC registration catalog");
                #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.mode()&0o077==0,"PTC registration catalog must be private");}
            }
        }Ok(())
    }
    fn identity(&self)->Result<Option<(u64,u64)>>{
        self.verify()?;self.files()?;
        let found=if self.path.try_exists()?{Some(path_identity(&self.path)?)}else{
            for suffix in ["-journal","-wal","-shm"]{
                let mut p=self.path.as_os_str().to_owned();p.push(suffix);
                ensure!(!Path::new(&p).try_exists()?,"PTC catalog absent with recovery files");
            }None};
        self.verify()?;Ok(found)
    }
    fn require(&self,expected:Option<(u64,u64)>)->Result<()>{
        ensure!(self.identity()?==expected,"PTC registration catalog changed");Ok(())
    }
}
fn connection(path:&Path,write:bool)->Result<Connection>{
    let flags=if write{OpenFlags::SQLITE_OPEN_READ_WRITE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    let db=Connection::open_with_flags(path,flags|OpenFlags::SQLITE_OPEN_NOFOLLOW|OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;Ok(db)
}
fn configure_writer(db:&Connection)->Result<()>{
    db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;")?;
    let page:i64=db.pragma_query_value(None,"page_size",|r|r.get(0))?;
    ensure!((512..=65536).contains(&page),"Invalid PTC catalog page size");
    db.pragma_update(None,"max_page_count",MAX_FILE as i64/page)?;
    Ok(())
}
fn validate_catalog(db:&Connection)->Result<()>{
    ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==APP_ID
        &&db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1
        &&db.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0))?==1,
        "Invalid PTC registration catalog");
    let sql:String=db.query_row("SELECT sql FROM sqlite_schema WHERE type='table' AND name='ptc_registration' AND tbl_name='ptc_registration'",[],|r|r.get(0))?;
    ensure!(sql==SCHEMA&&db.query_row("SELECT count(*) FROM ptc_registration",[],|r|r.get::<_,i64>(0))?<=MAX_ROWS,"Invalid PTC registration schema or size");Ok(())
}
#[derive(Clone,PartialEq,Eq)]
struct Head{revision:i64,digest:String,source:Vec<u8>,origin:String}
fn read_head(db:&Connection,scope:&str,name:&str)->Result<Option<Head>>{
    let head=db.query_row("SELECT revision,digest,source,origin FROM ptc_registration WHERE scope=?1 AND name=?2 ORDER BY revision DESC LIMIT 1",
        params![scope,name],|r|Ok(Head{revision:r.get(0)?,digest:r.get(1)?,source:r.get(2)?,origin:r.get(3)?})).optional()?;
    if let Some(h)=&head{
        ensure!(h.revision>0&&h.revision<=MAX_ROWS&&h.source.len()<=MAX_SOURCE&&digest(&h.digest)&&hash(&h.source)==h.digest&&h.origin.len()<=4096,"Invalid saved PTC version");
        let count:i64=db.query_row("SELECT count(*) FROM ptc_registration WHERE scope=?1 AND name=?2",params![scope,name],|r|r.get(0))?;
        ensure!(count==h.revision,"Incomplete PTC registration version history");
        let origin:RegistrationOrigin=serde_json::from_str(&h.origin)?;
        ensure!(origin.valid()&&[PtcRegistrationScope::Global,PtcRegistrationScope::Research,PtcRegistrationScope::Task]
            .into_iter().any(|s|origin.key(s).is_ok_and(|k|k==scope)),"Invalid saved PTC scope");
    }
    Ok(head)
}
fn read_current(root:&RegistryRoot,identity:Option<(u64,u64)>,scope:&str,name:&str)->Result<Option<Head>>{
    root.require(identity)?;
    let head=if identity.is_some(){let db=connection(&root.path,false)?;root.require(identity)?;
        validate_catalog(&db)?;read_head(&db,scope,name)?}else{None};
    root.require(identity)?;Ok(head)
}

/// Move-only exact owner review. The prior version, source, scope and
/// physical catalog incarnation are all frozen. Not a launch review.
pub struct PtcRegistrationReview{
    root:RegistryRoot,identity:Option<(u64,u64)>,scope:PtcRegistrationScope,key:String,expected:Option<Head>,request:PtcSaveRequest,
}
/// Host-visible storage receipt only. Contains no executable, schema, lease,
/// tool alias, approval grant, or method for loading the stored recipe.
#[derive(Debug,PartialEq,Eq)]
pub struct PtcRegistrationReceipt{
    pub scope:PtcRegistrationScope,pub name:String,pub version:u64,pub sha256:String,pub changed:bool,
}
impl PtcRegistrationReview{
    pub fn request(&self)->&PtcSaveRequest{&self.request}
    pub fn scope(&self)->PtcRegistrationScope{self.scope}
    pub fn previous_version(&self)->Option<u64>{self.expected.as_ref().map(|h|h.revision as u64)}
    fn receipt(&self,revision:i64,changed:bool)->PtcRegistrationReceipt{
        PtcRegistrationReceipt{scope:self.scope,name:self.request.material.name.clone(),version:revision as u64,
            sha256:self.request.material.digest.clone(),changed}
    }
    /// Called only with the native owner's actual decision. Decline performs
    /// no file creation, migration or mutation. Source/actor changes and
    /// competing saved heads require a new exact review, never a retry.
    pub fn approve(self,approved:bool,guard:&ResultGuard)->Result<Option<PtcRegistrationReceipt>>{
        if !approved{return Ok(None)}
        self.request.verify(guard)?;
        let m=&self.request.material;self.root.disjoint(&m.roots)?;
        ensure!(read_current(&self.root,self.identity,&self.key,&m.name)?==self.expected,"PTC registration revision changed");
        if let Some(h)=self.expected.as_ref().filter(|h|h.digest==m.digest&&h.source==m.source){
            self.request.verify(guard)?;self.root.require(self.identity)?;
            ensure!(read_current(&self.root,self.identity,&self.key,&m.name)?==self.expected,"PTC registration revision changed");
            return Ok(Some(self.receipt(h.revision,false)))
        }
        let revision=self.expected.as_ref().map_or(0,|h|h.revision).checked_add(1).context("PTC registration revision exhausted")?;
        // New catalog creation only after the positive decision and source
        // admission. A competing create is never silently taken over.
        self.root.require(self.identity)?;
        self.request.verify(guard)?;
        let first=self.identity.is_none();
        let identity=if first{
            let mut opts=fs::OpenOptions::new();opts.create_new(true).write(true);
            #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
            drop(opts.open(&self.root.path)?);
            self.root.identity()?.context("New PTC registration catalog missing")?
        }else{self.identity.context("PTC registration catalog missing")?};
        self.root.require(Some(identity))?;
        let mut db=connection(&self.root.path,true)?;self.root.require(Some(identity))?;
        if first{
            ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==0
                &&db.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0))?==0,"Foreign PTC registration catalog");
        }else{validate_catalog(&db)?;}
        configure_writer(&db)?;self.root.require(Some(identity))?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if first{
            ensure!(tx.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==0
                &&tx.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0))?==0,"Foreign PTC registration catalog");
            tx.execute_batch(&format!("{SCHEMA}; PRAGMA application_id={APP_ID}; PRAGMA user_version=1;"))?;
        }
        validate_catalog(&tx)?;
        ensure!(read_head(&tx,&self.key,&m.name)?==self.expected,"PTC registration revision changed");
        let total:i64=tx.query_row("SELECT count(*) FROM ptc_registration",[],|r|r.get(0))?;
        ensure!(total<MAX_ROWS,"PTC registration catalog limit exceeded");
        let origin=serde_json::to_string(&m.origin)?;ensure!(origin.len()<=4096,"PTC registration origin too large");
        self.request.verify(guard)?;self.root.disjoint(&m.roots)?;self.root.require(Some(identity))?;
        tx.execute("INSERT INTO ptc_registration(scope,name,revision,digest,source,origin) VALUES(?1,?2,?3,?4,?5,?6)",
            params![self.key,m.name,revision,m.digest,m.source,origin])?;
        self.request.verify(guard)?;self.root.disjoint(&m.roots)?;self.root.require(Some(identity))?;
        // A failed final observation is not a positive durable receipt.
        // Never delete a possibly committed version or auto-retry approval.
        tx.commit().context("PTC registration commit outcome uncertain; inspect saved catalog")?;
        self.root.require(Some(identity)).context("PTC registration outcome uncertain; inspect saved catalog")?;
        let saved=read_current(&self.root,Some(identity),&self.key,&m.name)?
            .context("PTC registration outcome uncertain; saved row unavailable")?;
        ensure!(saved.revision==revision&&saved.digest==m.digest&&saved.source==m.source&&saved.origin==origin,
            "PTC registration outcome uncertain; inspect saved catalog");
        Ok(Some(self.receipt(revision,true)))
    }
}

#[cfg(all(test,any(target_os="linux",windows)))]
mod tests{
    use super::*;
    use crate::{study_workspace_tools::StudyWorkspaceToolReview,study_tools::StudyToolReview,study_ptc::PtcReview,
        lifecycle_tools::LifecycleLease};
    use std::collections::{BTreeMap,BTreeSet};
    use serde_json::json;
    const NAME:&str="ptc_registry_fixture";
    fn recipe(value:&str)->Vec<u8>{serde_json::to_vec(&json!({"version":1,"name":NAME,"description":"Reviewed project helper","inputs":[],
        "steps":[{"bind":"p","call":"get_study_project","args":{}}],"result":{"literal":value}})).unwrap()}
    fn source_path(p:&StudyProject)->PathBuf{p.workspace().join(".agents/tools").join(format!("{NAME}.json"))}
    fn fixture()->Result<(tempfile::TempDir,StudyProject,PathBuf,String)>{
        let tmp=tempfile::tempdir()?;let library=tmp.path().join("library");litshop_core::Library::open(&library)?;
        let project=StudyProject::create(&tmp.path().join("projects"),&library,"Registry fixture","")?;
        fs::create_dir_all(project.workspace().join(".agents/tools"))?;
        fs::write(source_path(&project),recipe("first"))?;
        let config=tmp.path().join("device");fs::create_dir(&config)?;
        Ok((tmp,project,config.join("agent-profiles.json"),Uuid::new_v4().to_string()))
    }
    fn live(project:&StudyProject,task:Option<&str>)->Result<Arc<ResearchSessionLease>>{
        let review=PtcReview::discover(project)?;
        let descriptors=review.descriptors();let digest=descriptors[0]["sha256"].as_str().unwrap().to_owned();
        let pins=review.approve(&BTreeMap::from([(NAME.into(),digest)]))?;
        let project_lease=StudyToolReview::prepare(project,"owner fixture",&BTreeSet::from(["get_study_project".into()]))?.approve(true)?;
        let ws=StudyWorkspaceToolReview::prepare(project,"owner fixture",&BTreeSet::from(["read_workspace_file".into(),"list_workspace".into()]))?.approve(true,|_|Ok(false))?;
        let attempt=Uuid::new_v4().to_string();
        let binding=LifecycleBinding{project:Some(project.snapshot()?.id),task:task.map(str::to_owned),conversation:attempt.clone(),attempt};
        let lifecycle=LifecycleLease::new(binding,&BTreeSet::from(["complete".into()]),|_,_|Ok(None))?;
        Ok(Arc::new(ResearchSessionLease::with_workspace(None,Some(project_lease),Some(ws))?.with_ptc_tools(pins)?.with_lifecycle(lifecycle)?))
    }
    fn prepare(lease:&Arc<ResearchSessionLease>,registry:&Path,scope:PtcRegistrationScope,guard:&ResultGuard)->Result<PtcRegistrationReview>{
        PtcSaveRequest::from_reviewed_lease(lease,NAME,guard)?.prepare_at(registry,scope,guard)
    }
    #[test]
    fn actual_pinned_lease_owner_save_is_inert_versioned_and_scope_exact()->Result<()>{
        let (_tmp,p,registry,task)=fixture()?;let guard=ResultGuard::default();let lease=live(&p,Some(&task))?;
        let names=lease.tool_names().to_vec();let path=registry.with_file_name(DB_NAME);
        assert!(PtcSaveRequest::from_reviewed_lease(&lease,"ptc_unknown",&guard).is_err());
        let outside=p.workspace().join("agent-profiles.json");
        assert!(prepare(&lease,&outside,PtcRegistrationScope::Global,&guard).is_err());
        let denied=prepare(&lease,&registry,PtcRegistrationScope::Global,&guard)?;
        assert!(!path.exists());assert!(denied.approve(false,&guard)?.is_none());assert!(!path.exists());
        let a=prepare(&lease,&registry,PtcRegistrationScope::Task,&guard)?.approve(true,&guard)?.unwrap();
        assert_eq!(a.version,1);assert!(a.changed);
        let repeated=prepare(&lease,&registry,PtcRegistrationScope::Task,&guard)?.approve(true,&guard)?.unwrap();
        assert_eq!(repeated.version,1);assert!(!repeated.changed);
        let other_task=Uuid::new_v4().to_string();let sibling=live(&p,Some(&other_task))?;
        assert!(prepare(&sibling,&registry,PtcRegistrationScope::Task,&guard)?.previous_version().is_none());
        assert_eq!(prepare(&lease,&registry,PtcRegistrationScope::Research,&guard)?.approve(true,&guard)?.unwrap().version,1);
        assert_eq!(prepare(&lease,&registry,PtcRegistrationScope::Global,&guard)?.approve(true,&guard)?.unwrap().version,1);
        assert_eq!(lease.tool_names(),names);
        // Saving does not change any actor's actual immutable execution tools.
        assert!(lease.call_tool("ptc_unregistered",&json!({})).is_err());
        fs::write(source_path(&p),recipe("second"))?;
        assert!(prepare(&lease,&registry,PtcRegistrationScope::Task,&guard).is_err());
        let fresh=live(&p,Some(&task))?;
        let first=prepare(&fresh,&registry,PtcRegistrationScope::Task,&guard)?;
        let stale=prepare(&fresh,&registry,PtcRegistrationScope::Task,&guard)?;
        assert_eq!(first.previous_version(),Some(1));
        assert_eq!(first.approve(true,&guard)?.unwrap().version,2);
        assert!(stale.approve(true,&guard).is_err());
        let current=prepare(&fresh,&registry,PtcRegistrationScope::Task,&guard)?;
        assert_eq!(current.previous_version(),Some(2));
        let db=connection(&path,false)?;validate_catalog(&db)?;
        assert_eq!(db.query_row("SELECT count(*) FROM ptc_registration",[],|r|r.get::<_,i64>(0))?,4);
        Ok(())
    }
    #[test]
    fn revoked_edited_foreign_scope_or_replaced_catalog_parent_denies_before_save()->Result<()>{
        let (_tmp,p,registry,task)=fixture()?;let guard=ResultGuard::default();
        let main=live(&p,None)?;
        assert!(prepare(&main,&registry,PtcRegistrationScope::Task,&guard).is_err());
        let lease=live(&p,Some(&task))?;
        let edited=prepare(&lease,&registry,PtcRegistrationScope::Global,&guard)?;
        fs::write(source_path(&p),recipe("edited"))?;
        assert!(edited.approve(true,&guard).is_err());assert!(!registry.with_file_name(DB_NAME).exists());
        let fresh=live(&p,Some(&task))?;let revoked=prepare(&fresh,&registry,PtcRegistrationScope::Global,&guard)?;
        fresh.revoke()?;assert!(revoked.approve(true,&guard).is_err());
        let current=live(&p,Some(&task))?;
        let moved=prepare(&current,&registry,PtcRegistrationScope::Global,&guard)?;
        let dir=registry.parent().unwrap();let backup=dir.with_extension("old");fs::rename(dir,&backup)?;fs::create_dir(dir)?;
        assert!(moved.approve(true,&guard).is_err());assert!(!registry.with_file_name(DB_NAME).exists());
        Ok(())
    }
    #[test]
    fn current_managed_guard_revokes_save_before_catalog_creation()->Result<()>{
        let (_tmp,p,registry,task)=fixture()?;let guard=ResultGuard::default();
        fs::write(source_path(&p),recipe("synthetic-private-registry-fixture"))?;
        let lease=live(&p,Some(&task))?;
        let review=prepare(&lease,&registry,PtcRegistrationScope::Global,&guard)?;
        let marker=b"synthetic-private-registry-fixture";
        guard.replace_matcher(Arc::new(move|bytes|bytes.windows(marker.len()).any(|v|v==marker)));
        assert!(review.approve(true,&guard).is_err());assert!(!registry.with_file_name(DB_NAME).exists());
        Ok(())
    }
    #[test]
    fn original_literal_path_is_not_a_portable_registration()->Result<()>{
        let (_tmp,p,_registry,task)=fixture()?;let guard=ResultGuard::default();
        fs::write(source_path(&p),recipe("/home/private/credentials"))?;
        let lease=live(&p,Some(&task))?;
        assert!(PtcSaveRequest::from_reviewed_lease(&lease,NAME,&guard).is_err());
        Ok(())
    }
}
