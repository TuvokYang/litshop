//! Private V3 outer-tools portable section. This is not a research ZIP
//! version switch or a loader. Only an explicitly reviewed Linux capture is
//! admitted; parsing portable bytes conveys no local execution authority.
use super::{snapshot_from_members,outer_migration_preview::{guard_source,sha}};
use anyhow::{ensure,Result};
use base64::{engine::general_purpose::STANDARD,Engine};
use litshop_plugins::{execution_result_guard::ResultGuard,ptc_wire::is_name};
use serde::{Deserialize,Serialize};
use uuid::Uuid;
use crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES;
pub(crate) const MAX_SECTION:usize=8*1024*1024;

#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Member{
    relative:String,bytes:u64,sha256:String,base64:String,
}
impl Member{
    #[cfg(target_os="linux")]
    fn new(relative:String,data:&[u8])->Self{
        Self{relative,bytes:data.len() as u64,sha256:sha(data),base64:STANDARD.encode(data)}
    }
    fn decode(&self,expected:&str,limit:usize)->Result<Vec<u8>>{
        ensure!(self.relative==expected&&self.bytes>0&&self.bytes<=limit as u64
            &&self.base64.len()<=4*((limit+2)/3),"Invalid portable outer member");
        let bytes=STANDARD.decode(&self.base64)?;
        ensure!(bytes.len() as u64==self.bytes&&STANDARD.encode(&bytes)==self.base64&&sha(&bytes)==self.sha256,
            "Portable outer member checksum mismatch");Ok(bytes)
    }
}
#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Package{tool:String,members:[Member;2]}
#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Section{version:u8,project_id:String,generation:u64,packages:Vec<Package>}

#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub(crate) struct PortableOuterMemberView{
    pub relative:String,pub bytes:u64,pub sha256:String,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct PortableOuterToolsView{
    pub project_id:String,pub generation:u64,pub members:Vec<PortableOuterMemberView>,
    pub section_sha256:String,
}
/// Valid data only; never a new approval, destination grant, stage writer,
/// loader registration, or evidence that an artifact was compiled.
pub(crate) struct ValidatedOuterTools{section:Section,view:PortableOuterToolsView}
impl ValidatedOuterTools{
    pub(crate) fn view(&self)->&PortableOuterToolsView{&self.view}
    /// Only the checked new research restore stage may select a destination.
    /// No existing project or generic workspace can receive these bytes.
    #[cfg(target_os="linux")]
    pub(crate) fn restore_into(self,stage:&crate::research_archive::OuterRestoreStage<'_>,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<RestoredOuterTools>{
        use crate::study_workspace::ptc_outer_transaction::{PortableRestoreMembers,restore_outer_into_new_stage};
        ensure!(current()&&self.section.project_id==stage.project_id()&&self.section.generation==stage.generation(),"Outer tools restored project differs");
        let bytes=serde_json::to_vec(&self.section)?;
        let validated=validate_section(&bytes,stage.project_id(),stage.generation(),guard,current)?;
        ensure!(validated.view==self.view,"Outer tools section changed");
        let mut packages=Vec::new();
        for package in validated.section.packages{
            let prefix=format!("outer-tools/{}",package.tool);
            let entry=package.members[1].relative.strip_prefix(&format!("{prefix}/")).ok_or_else(||anyhow::anyhow!("Invalid outer restored entry"))?.to_owned();
            let manifest=package.members[0].decode(&format!("{prefix}/manifest.json"),16384)?;
            let source=package.members[1].decode(&format!("{prefix}/{entry}"),65536)?;
            packages.push(PortableRestoreMembers{tool:package.tool,entry,manifest,source});
        }
        let held=restore_outer_into_new_stage(stage,&packages,current)?;
        Ok(RestoredOuterTools{held,view:self.view})
    }
}
/// Retained only by the original new-project restore transaction. The
/// physical outer lock remains held until the actual project rename.
#[cfg(target_os="linux")]
pub(crate) struct RestoredOuterTools{
    held:crate::study_workspace::ptc_outer_transaction::HeldOuterArchive,
    view:PortableOuterToolsView,
}
#[cfg(target_os="linux")]
impl RestoredOuterTools{
    pub(crate) fn check_before_project_publish(&self,scope:&crate::study_project::StudySnapshot,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<()>{
        let (_,view)=linux::make_section(scope,&self.held,guard,current)?;
        ensure!(view==self.view&&current(),"Restored outer tools changed before research publication");Ok(())
    }
}
fn validate_document(doc:Section,bytes:&[u8],project:&str,generation:u64,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<ValidatedOuterTools>{
    let parsed=Uuid::parse_str(project)?;
    ensure!(current()&&!parsed.is_nil()&&parsed.to_string()==project&&generation>0
        &&doc.version==3&&doc.project_id==project&&doc.generation==generation
        &&!doc.packages.is_empty()&&doc.packages.len()<=MAX_TOOL_DIRECTORY_ENTRIES,"Invalid outer tools portable scope");
    let mut last:Option<&str>=None;let mut views=Vec::with_capacity(doc.packages.len()*2);
    for pkg in &doc.packages{
        ensure!(current()&&is_name(&pkg.tool)&&last.is_none_or(|old|old<pkg.tool.as_str()),"Invalid or duplicate outer tool identity");
        last=Some(&pkg.tool);
        let prefix=format!("outer-tools/{}",pkg.tool);
        let manifest=pkg.members[0].decode(&format!("{prefix}/manifest.json"),16384)?;
        let entry=&pkg.members[1].relative;
        let leaf=entry.strip_prefix(&format!("{prefix}/")).filter(|n|matches!(*n,"index.ts"|"main.py"))
            .ok_or_else(||anyhow::anyhow!("Invalid portable outer entry"))?;
        let source=pkg.members[1].decode(entry,65536)?;
        let snap=snapshot_from_members(&pkg.tool,|name,limit|{
            let bytes=if name=="manifest.json"{&manifest}else{
                ensure!(name==leaf,"Manifest entry differs from portable member");&source
            };
            ensure!(bytes.len()<=limit,"Outer member exceeds limit");Ok(bytes.clone())
        })?;
        guard_source(&snap,guard)?;
        for m in &pkg.members{
            views.push(PortableOuterMemberView{relative:m.relative.clone(),bytes:m.bytes,sha256:m.sha256.clone()});
        }
    }
    // Exact portable view only, not the original bytes or local identity stamp.
    guard.check_json(&serde_json::to_value(&views)?)?;guard.check_bytes(bytes)?;
    ensure!(current(),"Outer portable review unavailable");
    let view=PortableOuterToolsView{project_id:project.into(),generation,members:views,section_sha256:sha(bytes)};
    Ok(ValidatedOuterTools{section:doc,view})
}
/// Parse bounded canonical V3 section data. Not used by V1/V2 parser today;
/// a future archive envelope must bind this exact section SHA and verified
/// project identity, fail any unsupported member, and request explicit owner
/// consent before writing a new staged research root.
pub(crate) fn validate_section(bytes:&[u8],project:&str,generation:u64,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<ValidatedOuterTools>{
    ensure!(current()&&!bytes.is_empty()&&bytes.len()<=MAX_SECTION,"Outer tools section exceeds limit");
    let doc:Section=serde_json::from_slice(bytes)?;
    ensure!(serde_json::to_vec(&doc)?==bytes,"Noncanonical outer tools section");
    validate_document(doc,bytes,project,generation,guard,current)
}

#[cfg(target_os="linux")]
mod linux{
    use super::*;
    use crate::{study_project::{StudyProject,StudySnapshot},study_workspace::ptc_outer_transaction::HeldOuterArchive};
    use std::{sync::Arc,time::{Duration,Instant}};
    type Current=Arc<dyn Fn()->bool+Send+Sync+'static>;
    pub(super) fn make_section(scope:&StudySnapshot,capture:&HeldOuterArchive,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<(Vec<u8>,PortableOuterToolsView)>{
        capture.revalidate(current)?;
        let packages=capture.packages().iter().map(|p|{
            let prefix=format!("outer-tools/{}",p.tool);
            Package{tool:p.tool.clone(),members:[Member::new(format!("{prefix}/manifest.json"),&p.manifest),
                Member::new(format!("{prefix}/{}",p.entry),&p.source)]}
        }).collect();
        let bytes=serde_json::to_vec(&Section{version:3,project_id:scope.id.clone(),generation:scope.generation,packages})?;
        let view=validate_section(&bytes,&scope.id,scope.generation,guard,current)?.view;
        capture.revalidate(current)?;Ok((bytes,view))
    }
    /// No held platform lock across owner consent. Exact physical source
    /// and logical member view must be re-observed on acceptance.
    pub(crate) struct PreparedOuterTools{
        project:StudyProject,scope:StudySnapshot,guard:ResultGuard,current:Current,
        expires:Instant,identity:String,view:PortableOuterToolsView,
    }
    impl PreparedOuterTools{
        pub(crate) fn prepare(project:&StudyProject,guard:&ResultGuard,current:Current)->Result<Self>{
            let expires=Instant::now()+Duration::from_secs(120);
            let scope=project.snapshot()?;
            let live=||current()&&Instant::now()<expires;
            let (identity,view)=project.try_with_reviewed_snapshot(&scope,||{
                let capture=HeldOuterArchive::capture(project.root(),project.bound_library(),&live)?;
                let (_,view)=make_section(&scope,&capture,guard,&live)?;
                Ok((capture.identity_stamp()?,view))
            })?;
            Ok(Self{project:project.clone(),scope,guard:guard.clone(),current,expires,identity,view})
        }
        pub(crate) fn view(&self)->&PortableOuterToolsView{&self.view}
        /// Review the exact displayed ordered members/hashes; no automatic
        /// reprepare, no new source grant. Retain physical parent lock until
        /// the actual envelope transaction releases the approved capture.
        pub(crate) fn approve(self,approved:bool,expected:&PortableOuterToolsView)->Result<ApprovedOuterTools>{
            ensure!(approved&&expected==&self.view,"Exact outer tools approval required");
            let live=||(self.current)()&&Instant::now()<self.expires;
            let (held,bytes)=self.project.try_with_reviewed_snapshot(&self.scope,||{
                let held=HeldOuterArchive::capture(self.project.root(),self.project.bound_library(),&live)?;
                let (bytes,view)=make_section(&self.scope,&held,&self.guard,&live)?;
                ensure!(held.identity_stamp()?==self.identity&&view==self.view,"Outer tools source changed; review again");
                ensure!(live(),"Outer tools approval expired");Ok((held,bytes))
            })?;
            Ok(ApprovedOuterTools{project:self.project,scope:self.scope,guard:self.guard,current:self.current,
                held,bytes,view:self.view})
        }
    }
    /// Private move-only evidence. No current production caller. A future
    /// ZIP writer must retain this lock and the exact project snapshot
    /// through final no-replace archive publication; this is not that writer.
    pub(crate) struct ApprovedOuterTools{
        project:StudyProject,scope:StudySnapshot,guard:ResultGuard,current:Current,
        held:HeldOuterArchive,bytes:Vec<u8>,view:PortableOuterToolsView,
    }
    impl ApprovedOuterTools{
        /// Actual archive caller already holds the full project snapshot lock.
        /// Do not take a nested project lock. Bind the same physical roots
        /// and exact logical project, then recheck both owner and archive guard.
        pub(crate) fn section_in_project_fence<'a>(&'a self,project:&StudyProject,scope:&StudySnapshot,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<&'a[u8]>{
            ensure!(&self.scope==scope&&self.project.root()==project.root()&&self.project.bound_library()==project.bound_library()
                &&current()&&(self.current)(),"Approved outer archive scope changed");
            self.project.revalidate()?;project.revalidate()?;
            let live=||current()&&(self.current)();
            let (bytes,view)=make_section(scope,&self.held,&self.guard,&live)?;
            ensure!(bytes==self.bytes&&view==self.view,"Approved outer tools changed");
            ensure!(validate_section(&bytes,&scope.id,scope.generation,guard,&live)?.view()==&self.view,"Archive approval guard changed");
            Ok(&self.bytes)
        }
        pub(crate) fn checked_section(&self)->Result<&[u8]>{
            self.project.try_with_reviewed_snapshot(&self.scope,||{
                let (bytes,view)=make_section(&self.scope,&self.held,&self.guard,&*self.current)?;
                ensure!(bytes==self.bytes&&view==self.view,"Approved outer tools changed");
                Ok(())
            })?;Ok(&self.bytes)
        }
    }

    #[cfg(test)]
    mod tests{
        use super::*;
        use std::{fs,path::{Path,PathBuf},os::unix::fs::{DirBuilderExt,symlink}};
        const TOOL:&str="ptc_portable";
        const MANIFEST:&[u8]=br#"{"schema":1,"id":"ptc_portable","version":"1.0","language":"python","entry":"main.py","allowed_tools":[]}"#;
        const SOURCE:&[u8]=b"def run(input,ctx): return input\n";
        fn private(p:&Path)->Result<()>{fs::DirBuilder::new().recursive(true).mode(0o700).create(p)?;Ok(())}
        struct F{_temp:tempfile::TempDir,project:StudyProject,tools:PathBuf,package:PathBuf}
        impl F{
            fn new()->Result<Self>{
                let t=tempfile::tempdir_in(std::env::current_dir()?)?;
                let library=t.path().join("library");litshop_core::Library::open(&library)?;
                let project=StudyProject::create(&t.path().join("studies"),&library,"V3 outer portable","")?;
                let tools=project.root().join(".agents/tools");let package=tools.join(TOOL);private(&package)?;
                fs::write(package.join("manifest.json"),MANIFEST)?;fs::write(package.join("main.py"),SOURCE)?;
                let inner=project.workspace().join(".agents/tools").join(TOOL);private(&inner)?;fs::write(inner.join("main.py"),b"distinct legacy bytes")?;
                Ok(Self{_temp:t,project,tools,package})
            }
            fn prepare(&self)->Result<PreparedOuterTools>{PreparedOuterTools::prepare(&self.project,&ResultGuard::default(),Arc::new(||true))}
        }
        #[test]fn outer_portable_v3_exact_review_and_canonical_inert_section()->Result<()>{
            let f=F::new()?;let prep=f.prepare()?;let view=prep.view().clone();
            assert_eq!(view.members.len(),2);assert_eq!(view.members[0].relative,"outer-tools/ptc_portable/manifest.json");
            assert_eq!(view.members[1].sha256,sha(SOURCE));
            assert!(f.prepare()?.approve(false,&view).is_err());
            let approved=prep.approve(true,&view)?;
            assert!(f.prepare().is_err(),"actual cooperating tools lock held");
            let bytes=approved.checked_section()?;
            let verified=validate_section(bytes,&view.project_id,view.generation,&ResultGuard::default(),&||true)?;
            assert_eq!(verified.view(),&view);assert_eq!(verified.section.packages[0].members[1].decode("outer-tools/ptc_portable/main.py",65536)?,SOURCE);
            assert!(validate_section(bytes,&view.project_id,view.generation+1,&ResultGuard::default(),&||true).is_err());
            let mut malformed:Section=serde_json::from_slice(bytes)?;
            malformed.packages[0].members[1].relative="outer-tools/ptc_portable/../main.py".into();
            assert!(validate_section(&serde_json::to_vec(&malformed)?,&view.project_id,view.generation,&ResultGuard::default(),&||true).is_err());
            let mut malformed:Section=serde_json::from_slice(bytes)?;
            malformed.packages[0].members[1].sha256="0".repeat(64);
            assert!(validate_section(&serde_json::to_vec(&malformed)?,&view.project_id,view.generation,&ResultGuard::default(),&||true).is_err());
            assert_eq!(fs::read(f.package.join("main.py"))?,SOURCE);
            assert_eq!(fs::read(f.project.workspace().join(".agents/tools/ptc_portable/main.py"))?,b"distinct legacy bytes");Ok(())
        }
        #[test]fn outer_portable_v3_unresolved_unknown_extra_or_link_blocks_without_mutation()->Result<()>{
            let f=F::new()?;
            for name in [".litshop-ptc-copy-ptc_other",".LITSHOP-PTC-STAGE-unknown","unexpected"]{
                let p=f.tools.join(name);private(&p)?;fs::write(p.join("canary"),b"retained")?;
                assert!(f.prepare().is_err());assert_eq!(fs::read(p.join("canary"))?,b"retained");
                fs::rename(p,f.project.root().join(format!("fixture-retained-{}",Uuid::new_v4())))?;
            }
            let log=f.package.join("log");private(&log)?;fs::write(log.join("compile.log"),b"retained diagnostics")?;
            assert!(f.prepare().is_err());assert_eq!(fs::read(log.join("compile.log"))?,b"retained diagnostics");
            fs::rename(log,f.project.root().join("fixture-retained-log"))?;
            let source=f.package.join("main.py");let retained=f.project.root().join("fixture-retained-source");
            fs::rename(&source,&retained)?;symlink(&retained,&source)?;assert!(f.prepare().is_err());
            assert_eq!(fs::read(&retained)?,SOURCE);Ok(())
        }
        #[test]fn outer_portable_v3_rejects_stale_source_and_live_revocation()->Result<()>{
            let f=F::new()?;let prep=f.prepare()?;let view=prep.view().clone();
            fs::write(f.package.join("main.py"),b"def run(input,ctx): return 1\n")?;
            assert!(prep.approve(true,&view).is_err());
            let live=Arc::new(std::sync::atomic::AtomicBool::new(true));let shared=live.clone();
            let prep=PreparedOuterTools::prepare(&f.project,&ResultGuard::default(),Arc::new(move||shared.load(std::sync::atomic::Ordering::Acquire)))?;
            let view=prep.view().clone();let approved=prep.approve(true,&view)?;
            live.store(false,std::sync::atomic::Ordering::Release);assert!(approved.checked_section().is_err());
            Ok(())
        }
    }
}
#[cfg(target_os="linux")]
pub(crate) use linux::{ApprovedOuterTools,PreparedOuterTools};
