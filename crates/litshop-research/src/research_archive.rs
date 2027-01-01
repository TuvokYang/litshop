//! Portable research ZIP64 envelope. A separate archive, never a workspace
//! synchronization or an implicit grant. All writes are under private staging.
use anyhow::{bail,ensure,Context,Result};
use serde::{Deserialize,Serialize};
use std::{collections::{BTreeMap,BTreeSet},fs::{self,File},io::{Read,Write,Seek,SeekFrom},path::{Path,PathBuf}};
use sha2::{Digest,Sha256};
use uuid::Uuid;
use zip::{ZipArchive,ZipWriter,write::SimpleFileOptions,CompressionMethod};
use litshop_core::Library;
use litshop_plugins::execution_result_guard::ResultGuard;
use crate::agent_chat_catalog::{ManualArchiveLease,export_manual_history,restore_manual_history,MAX_PORTABLE_MANUAL_BYTES};
use crate::prompt_framework::{PromptGraphRegistry,MAX_PORTABLE_PROMPT_GRAPH_BYTES};
use crate::study_ptc_compiler::portable_outer_tools::{self,MAX_SECTION as MAX_OUTER_TOOLS};
use crate::{study_project::{StudyProject,StudySnapshot,LiteratureSnapshot},study_scheduler::StudyStore,study_workspace::{RelativePath,WorkspaceLease,WorkspaceRights,EntryKind,MAX_LIST_ENTRIES}};

const MAX_ENTRIES:usize=50_000;
const MAX_TOTAL:u64=100*1024*1024*1024;
const MAX_MANIFEST:u64=32*1024*1024;
const STATE:&str="study.json";
const SCHED:&str="schedule/study-scheduler.sqlite3";
const HISTORY:&str="history.sqlite3";
const MANUAL_HISTORY:&str="control/manual-history.sqlite3";
const PROMPT_GRAPHS:&str="control/prompt-graphs.json";
const OUTER_TOOLS:&str="control/outer-tools-v3.json";
const HISTORY_PENDING:&str=".history-restore-pending.json";
const RESTORE_WARNINGS:&str="archive-restore-warnings.json";
const DEPENDENCY_LINK_REPORT:&str="archive-dependency-links.json";
const MANIFEST:&str="research-manifest.json";

#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct ArchiveReview{
    pub project_id:String,pub name:String,pub sha256:String,pub files:u64,pub bytes:u64,
    pub linked_literature:Vec<String>,pub excluded:Vec<String>,pub limitations:Vec<String>,
}
#[derive(Clone,Debug,Serialize)]
pub struct ArchiveProgress{
    pub phase:&'static str,pub files_done:u64,pub bytes_done:u64,
    pub files_total:Option<u64>,pub bytes_total:Option<u64>,
}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Item{bytes:u64,sha256:String}
#[derive(Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest{
    version:u32,project_id:String,name:String,generation:u64,
    items:BTreeMap<String,Item>,directories:BTreeSet<String>,
    excluded:Vec<String>,missing_literature:Vec<String>,limitations:Vec<String>,
    results:Vec<LiteratureSnapshot>, result_references:Vec<LiteratureSnapshot>,
    #[serde(default)] collections:Vec<litshop_core::CollectionDefinition>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    dependency_links:Vec<litshop_sync::workspace_webdav::WorkspaceDependencyLink>,
}
fn uuid(s:&str)->Result<()>{
    ensure!(Uuid::parse_str(s)?.to_string()==s && !Uuid::parse_str(s)?.is_nil(),"invalid research identity");Ok(())
}
fn current(g:&dyn Fn()->bool)->Result<()>{ensure!(g(),"research archive cancelled or stale");Ok(())}
fn plain_dir(path:&Path)->Result<PathBuf>{
    ensure!(path.is_absolute(),"absolute reviewed directory required");
    let mut p=Some(path);
    while let Some(v)=p{let m=fs::symlink_metadata(v)?;ensure!(m.is_dir()&&!m.file_type().is_symlink(),"invalid archive directory");#[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"reparse directory");}p=v.parent();}
    Ok(path.canonicalize()?)
}
fn allow_workspace(rel:&str)->bool{
    if RelativePath::new(rel).is_err(){return false}
    if rel==".agents"{return true}
    let rest=if let Some(r)=rel.strip_prefix(".agents/"){
        if !["tools","skills","workflows","rules"].iter().any(|scope|r==*scope||r.starts_with(&format!("{scope}/"))){return false}r
    }else{rel};
    litshop_sync::workspace_webdav::validate_workspace_snapshot_path(rest).is_ok()
}
fn legacy_tmp_payload(name:&str)->bool{
    name.strip_prefix("workspace/").is_some_and(|p|
        litshop_sync::workspace_webdav::is_root_temporary_path(p)
        &&RelativePath::new(p).is_ok()
        &&litshop_sync::workspace_webdav::validate_workspace_snapshot_path_for_read(p).is_ok())
}
fn valid_payload_read(name:&str)->Result<()>{
    if legacy_tmp_payload(name){return Ok(())}
    valid_payload(name)
}
fn valid_payload(name:&str)->Result<()>{
    if [STATE,SCHED,HISTORY,MANUAL_HISTORY,PROMPT_GRAPHS,OUTER_TOOLS].contains(&name){return Ok(())}
    if let Some(path)=name.strip_prefix("workspace/"){
        ensure!(allow_workspace(path),"invalid workspace archive path");return Ok(())
    }
    if let Some(id)=name.strip_prefix("literature/").and_then(|s|s.strip_suffix(".lit")){return uuid(id)}
    bail!("unknown archive entry")
}
fn pulse(p:&mut dyn FnMut(ArchiveProgress),phase:&'static str,n:usize,b:u64,tot:Option<(u64,u64)>){
    p(ArchiveProgress{phase,files_done:n as u64,bytes_done:b,files_total:tot.map(|x|x.0),bytes_total:tot.map(|x|x.1)});
}
fn digest_copy(input:&mut dyn Read,output:&mut dyn Write,limit:u64,guard:&dyn Fn()->bool)->Result<Item>{
    let mut hash=Sha256::new();let mut bytes=0u64;let mut buf=vec![0;128*1024];
    loop{current(guard)?;let n=input.read(&mut buf)?;if n==0{break}bytes=bytes.checked_add(n as u64).context("archive size overflow")?;ensure!(bytes<=limit,"archive item oversized");hash.update(&buf[..n]);output.write_all(&buf[..n])?;}
    Ok(Item{bytes,sha256:format!("{:x}",hash.finalize())})
}
fn open_archive(path:&Path)->Result<File>{
    crate::agent_chat_catalog::regular(path)?;
    let mut opts=fs::OpenOptions::new();opts.read(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.custom_flags(libc::O_NOFOLLOW);}
    #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);}
    let file=opts.open(path)?;let meta=file.metadata()?;
    ensure!(meta.is_file()&&!meta.file_type().is_symlink(),"invalid archive source");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(meta.nlink()==1,"linked archive source");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(meta.file_attributes()&0x400==0,"reparse archive source");}
    Ok(file)
}

struct Builder<'a>{zip:ZipWriter<File>,manifest:Manifest,dependency_captures:BTreeMap<String,litshop_sync::workspace_webdav::WorkspaceDependencyLink>,bytes:u64,guard:&'a dyn Fn()->bool,progress:&'a mut dyn FnMut(ArchiveProgress)}
impl Builder<'_>{
    fn add(&mut self,name:&str,input:&mut dyn Read,limit:u64)->Result<()>{
        current(self.guard)?;valid_payload(name)?;
        ensure!(self.manifest.items.len()+self.manifest.directories.len()<MAX_ENTRIES,"too many research archive entries");
        ensure!(!self.manifest.items.contains_key(name),"duplicate research archive entry");
        let method=if name.ends_with(".lit"){CompressionMethod::Stored}else{CompressionMethod::Deflated};
        self.zip.start_file(name,SimpleFileOptions::default().compression_method(method).large_file(true))?;
        let row=digest_copy(input,&mut self.zip,limit.min(MAX_TOTAL-self.bytes),self.guard)?;
        self.bytes+=row.bytes;self.manifest.items.insert(name.into(),row);
        pulse(self.progress,"export",self.manifest.items.len(),self.bytes,None);Ok(())
    }
    fn walk(&mut self,lease:&WorkspaceLease,dir:Option<&RelativePath>,capture:bool)->Result<()>{
        let mut after=None;
        loop{
            current(self.guard)?;
            let page=lease.portable_list_after(dir,after.as_ref(),MAX_LIST_ENTRIES)?;
            ensure!(page.skipped_unsafe==0,"workspace contains unsafe or unreadable entries");
            if capture&&page.skipped_sensitive>0{
                let notice="敏感位置已排除，须通过授权凭据别名访问。";
                if !self.manifest.limitations.iter().any(|v|v==notice){self.manifest.limitations.push(notice.into());}
            }
            for link in page.dependency_links{
                if !allow_workspace(&link.relative_path){continue}
                if capture{
                    ensure!(self.dependency_captures.len()+self.manifest.items.len()+self.manifest.directories.len()<MAX_ENTRIES,
                        "too many workspace entries including dependency links");
                    ensure!(self.dependency_captures.insert(link.relative_path.clone(),link).is_none(),"duplicate dependency link");
                }else{
                    ensure!(self.dependency_captures.remove(&link.relative_path).as_ref()==Some(&link),"dependency link changed");
                }
            }
            let more=page.truncated;
            ensure!(!more||!page.entries.is_empty(),"workspace listing did not advance");
            for e in page.entries {
                if capture{ensure!(self.manifest.items.len()+self.manifest.directories.len()+self.manifest.excluded.len()+self.dependency_captures.len()<MAX_ENTRIES,"too many workspace archive entries");}
                after=Some(RelativePath::new(&e.path)?);
                if !allow_workspace(&e.path){if capture{self.manifest.excluded.push(e.path);}continue}
                let name=format!("workspace/{}",e.path);
                match e.kind{
                    EntryKind::Directory=>{
                        if capture{ensure!(self.manifest.directories.insert(name),"duplicate workspace directory");}
                        else{ensure!(self.manifest.directories.remove(&name),"workspace layout changed");}
                        self.walk(lease,after.as_ref(),capture)?;
                    }
                    EntryKind::File=>{
                        let rel=after.as_ref().unwrap();
                        if capture{
                            ensure!(self.manifest.items.len()+self.manifest.directories.len()<MAX_ENTRIES,"too many archive entries");
                            ensure!(!self.manifest.items.contains_key(&name),"duplicate workspace entry");
                            let expected=e.size.context("workspace size unavailable")?;
                            ensure!(expected<=MAX_TOTAL-self.bytes,"archive byte limit exceeded");
                            self.zip.start_file(&name,SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).large_file(true))?;
                            let read=lease.archive_stream(rel,&mut self.zip,self.guard)?;
                            ensure!(read.total_bytes==expected,"workspace file size changed");
                            self.bytes+=read.total_bytes;
                            self.manifest.items.insert(name,Item{bytes:read.total_bytes,sha256:read.sha256});
                            pulse(self.progress,"export",self.manifest.items.len(),self.bytes,None);
                        }else{
                            let row=self.manifest.items.remove(&name).context("workspace file added during archive")?;
                            let read=lease.archive_stream(rel,&mut std::io::sink(),self.guard)?;
                            ensure!(row.bytes==read.total_bytes&&row.sha256==read.sha256,"workspace file changed");
                        }
                    }
                }
            }
            if !more{break}
        }
        Ok(())
    }
}
fn review_from(m:&Manifest,sha:String)->ArchiveReview{
    let mut limitations=m.limitations.clone();
    let unresolved=m.dependency_links.iter().filter(|l|l.target_path.is_none()).count();
    if !m.dependency_links.is_empty(){
        limitations.push(format!("依赖链接 {} 个，{} 个需在恢复后处理。外部目标不随包复制。",m.dependency_links.len(),unresolved));
    }
    if m.excluded.iter().any(|p|litshop_plugins::sensitive_locator::is_sensitive_locator(p)){
        limitations.push("旧包中的敏感位置标记已隐藏。".into());
    }
    if m.items.keys().chain(m.directories.iter()).any(|name|legacy_tmp_payload(name)){
        limitations.push("旧包中的临时工作目录将被校验但不恢复。".into());
    }
    if !m.missing_literature.is_empty(){limitations.push(format!("{} 篇关联文献缺少原件，仍保留文献索引以供定位。",m.missing_literature.len()));}
    ArchiveReview{project_id:m.project_id.clone(),name:m.name.clone(),sha256:sha,files:m.items.len() as u64,bytes:m.items.values().map(|r|r.bytes).sum(),
        linked_literature:m.items.keys().filter_map(|n|n.strip_prefix("literature/")?.strip_suffix(".lit").map(str::to_owned)).collect(),
        excluded:m.excluded.iter().filter(|p|!litshop_plugins::sensitive_locator::is_sensitive_locator(p)).cloned().collect(),limitations}
}
// Explicit native owner path only. Legacy callers remain V1/V2; no wire
// method or implicit outer source capture accompanies a legacy export.
enum OuterArchiveExport {
    Legacy,
    #[cfg(target_os="linux")]
    Reviewed(portable_outer_tools::ApprovedOuterTools),
}
impl OuterArchiveExport{
    fn section<'a>(&'a self,project:&StudyProject,snapshot:&StudySnapshot,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<Option<&'a[u8]>>{
        match self{
            Self::Legacy=>Ok(None),
            #[cfg(target_os="linux")]
            Self::Reviewed(approved)=>Ok(Some(approved.section_in_project_fence(project,snapshot,guard,current)?)),
        }
    }
}
/// New archive restore root, minted only by the original exact archive
/// restore after the owner-approved whole archive digest and logical
/// research identity have been validated. The members writer accepts this
/// type, never an arbitrary user or renderer pathname.
#[cfg(target_os="linux")]
pub(crate) struct OuterRestoreStage<'a>{root:&'a Path,parent:&'a Path,library:&'a Path,snapshot:&'a StudySnapshot}
#[cfg(target_os="linux")]
impl OuterRestoreStage<'_>{
    pub(crate) fn root(&self)->&Path{self.root}
    pub(crate) fn parent(&self)->&Path{self.parent}
    pub(crate) fn library(&self)->&Path{self.library}
    pub(crate) fn project_id(&self)->&str{&self.snapshot.id}
    pub(crate) fn generation(&self)->u64{self.snapshot.generation}
}
/// Consume the exact explicit outer owner review and use the same original
/// private ZIP assembly/publication transaction. No automatic migration,
/// activation or authorization follows from the portable bytes.
#[cfg(target_os="linux")]
pub(crate) fn export_research_reviewed_outer_tools(library:&Library,project:&StudyProject,destination:&Path,history_base:Option<&Path>,
    prepared:portable_outer_tools::PreparedOuterTools,expected:&portable_outer_tools::PortableOuterToolsView,approved:bool,
    result_guard:&ResultGuard,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<ArchiveReview>{
    current(guard)?;
    let outer=prepared.approve(approved,expected)?;
    let base=history_base.map(plain_dir).transpose()?;
    if let Some(base)=&base{
        crate::study_project::validate_disjoint(base,library.root())?;
        crate::study_project::validate_disjoint(base,project.root())?;
        crate::study_project::validate_disjoint(base,project.workspace())?;
    }
    export_research_inner(library,project,destination,base.as_deref(),result_guard,guard,progress,OuterArchiveExport::Reviewed(outer))
}
pub fn export_research(library:&Library,project:&StudyProject,destination:&Path,guard:&dyn Fn()->bool)->Result<ArchiveReview>{
    export_research_with_progress(library,project,destination,guard,&mut |_|{})
}
pub fn export_research_with_progress(library:&Library,project:&StudyProject,destination:&Path,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<ArchiveReview>{
    export_research_with_result_guard(library,project,destination,&ResultGuard::default(),guard,progress)
}
pub fn export_research_with_result_guard(library:&Library,project:&StudyProject,destination:&Path,result_guard:&ResultGuard,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<ArchiveReview>{
    export_research_inner(library,project,destination,None,result_guard,guard,progress,OuterArchiveExport::Legacy)
}
/// The host chooses and retains the explicit history root. The default GUI
/// wrapper continues to resolve its own device configuration locally.
pub fn export_research_from_device(library:&Library,project:&StudyProject,destination:&Path,history_base:&Path,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<ArchiveReview>{
    let base=plain_dir(history_base)?;
    crate::study_project::validate_disjoint(&base,library.root())?;
    crate::study_project::validate_disjoint(&base,project.root())?;
    crate::study_project::validate_disjoint(&base,project.workspace())?;
    export_research_inner(library,project,destination,Some(&base),&ResultGuard::default(),guard,progress,OuterArchiveExport::Legacy)
}
fn export_research_inner(library:&Library,project:&StudyProject,destination:&Path,history_base:Option<&Path>,result_guard:&ResultGuard,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress),outer:OuterArchiveExport)->Result<ArchiveReview>{
    ensure!(destination.extension().is_some_and(|e|e=="research"),".research suffix required");
    let parent=plain_dir(destination.parent().context("missing destination")?)?;
    ensure!(![project.root(),project.workspace(),library.root()].iter().any(|p|parent.starts_with(p)),"destination inside source data");
    ensure!(!destination.exists(),"archive already exists");
    let stage=tempfile::tempdir_in(&parent)?;
    let tmp=stage.path().join("package");
    let snapshot=project.snapshot()?;
    let lease=project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
    let scheduler=if project.root().join("schedule").exists(){Some(StudyStore::archive_quiescent(&project.root().join("schedule"))?)}else{None};
    let manual_lease=ManualArchiveLease::take(project,&snapshot)?;
    project.with_reviewed_snapshot(&snapshot,||{
        current(guard)?;
        let mut b=Builder{zip:ZipWriter::new(File::create_new(&tmp)?),dependency_captures:BTreeMap::new(),bytes:0,guard,progress,
            manifest:Manifest{version:1,project_id:snapshot.id.clone(),name:snapshot.name.clone(),generation:snapshot.generation,items:BTreeMap::new(),directories:BTreeSet::new(),excluded:vec![],missing_literature:vec![],limitations:vec!["本机角色与模型配置不迁移；同一文献 UUID 的不同内容拒绝覆盖。".to_owned()],results:vec![],result_references:vec![],collections:vec![],dependency_links:vec![]}};
        b.add(STATE,&mut crate::study_project::archive_metadata(&snapshot)?.as_slice(),MAX_MANIFEST)?;
        if let Some(store)=&scheduler{store.archive_sqlite(|file|b.add(SCHED,file,MAX_TOTAL))?;}
        let history=stage.path().join(HISTORY);
        match history_base{Some(base)=>crate::archive_history::export_history_from_device(project,&history,base,guard)?,None=>crate::archive_history::export_history(project,&history,guard)?}
        b.add(HISTORY,&mut File::open(&history)?,MAX_TOTAL)?;
        let manual=stage.path().join("manual-history.sqlite3");
        if export_manual_history(project,&snapshot,&manual,&history,&manual_lease,result_guard,guard)?{
            b.add(MANUAL_HISTORY,&mut File::open(&manual)?,MAX_PORTABLE_MANUAL_BYTES)?;
            b.manifest.version=2;
            b.manifest.limitations.push("手工历史保持原会话及任务来源；本机执行权限和凭据不迁移。".into());
        }
        if let Some(graphs)=PromptGraphRegistry::export_portable(project,&snapshot,result_guard,guard)?{
            b.add(PROMPT_GRAPHS,&mut graphs.as_slice(),MAX_PORTABLE_PROMPT_GRAPH_BYTES as u64)?;
            b.manifest.version=2;
            b.manifest.limitations.push("拓扑提示词历史保留；恢复后需要重新绑定本机角色才能运行。".into());
        }
        if let Some(section)=outer.section(project,&snapshot,result_guard,guard)?{
            b.add(OUTER_TOOLS,&mut &section[..],MAX_OUTER_TOOLS as u64)?;
            b.manifest.version=3;
            b.manifest.limitations.push("外层工具源文件按独立清单归档；恢复不启用插件、迁移旧工具或本机授权。".into());
        }
        b.walk(&lease,None,true)?;
        let mut ids=referenced_ids(&snapshot);
        // Results are separately sealed literature units, not files in the
        // workspace. Keep their provenance and reference snapshots.
        for id in library.list_unit_ids()?{
            current(guard)?;
            let unit=library.load(&id)?;
            if unit.deleted||unit.metadata.item_type.as_deref()!=Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE){continue}
            let result=crate::research_result::ResearchResultManifest::from_unit(&unit)?;
            if result.contents.project_id!=snapshot.id {continue}
            b.manifest.results.push(LiteratureSnapshot::from_manifest(&unit)?);
            ids.insert(id);
            for r in result.contents.references{
                for v in r.history{ids.insert(v.literature.unit_id.clone());b.manifest.result_references.push(v.literature);}
            }
            ensure!(ids.len()<=crate::study_project::MAX_PROJECT_REFERENCES,"too many archived references/results");
        }
        let mut packaged_ids=BTreeSet::new();
        for id in ids {
            current(guard)?;
            let path=library.root().join("units").join(&id);
            if !path.exists(){b.manifest.missing_literature.push(id);continue}
            let package=stage.path().join(format!("{id}.lit"));
            library.export_lit(&id,&package)?;
            b.add(&format!("literature/{id}.lit"),&mut File::open(&package)?,MAX_TOTAL)?;
            fs::remove_file(package)?;
            packaged_ids.insert(id);
        }
        b.manifest.collections=crate::archive_collections::capture(library,&packaged_ids)?;
        let (dirs,files)=portable_inventory(&b.manifest);
        b.manifest.dependency_links=litshop_sync::workspace_webdav::finalize_dependency_links(
            b.dependency_captures.values().cloned().collect(),&dirs,&files)?;
        ensure!(b.manifest.items.len()+b.manifest.directories.len()+b.manifest.dependency_links.len()<=MAX_ENTRIES,
            "too many archive entries including dependency links");
        // Re-read selected sources and layout before publishing the already
        // complete snapshot. Changes cause failure, not partial archives.
        let manifest=serde_json::to_vec(&b.manifest)?;
        ensure!(manifest.len() as u64<=MAX_MANIFEST,"archive metadata too large");
        b.walk(&lease,None,false)?;
        ensure!(!b.manifest.items.keys().any(|p|p.starts_with("workspace/"))&&b.manifest.directories.is_empty()&&b.dependency_captures.is_empty(),"workspace files or links removed during archive");
        let m:Manifest=serde_json::from_slice(&manifest)?;
        b.zip.start_file(MANIFEST,SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
        b.zip.write_all(&manifest)?;b.zip.finish()?.sync_all()?;current(guard)?;
        let (_,review)=inspect(&tmp,None,guard,&mut |_|{})?;
        let sha=review.sha256;
        if let Some(section)=outer.section(project,&snapshot,result_guard,guard)?{
            let expected=m.items.get(OUTER_TOOLS).context("Outer tools archive inventory missing")?;
            ensure!(expected.bytes==section.len() as u64&&expected.sha256==format!("{:x}",Sha256::digest(section)),"Outer archive source changed before publication");
        }
        current(guard)?;
        rename_new(&tmp,destination).context("destination already exists or atomic publication unavailable")?;
        sync_dir(&parent).context("Research archive destination was published; directory durability acknowledgement unavailable; inspect before retry")?;
        Ok(review_from(&m,sha))
    })
}
fn referenced_ids(snapshot:&StudySnapshot)->BTreeSet<String>{
    snapshot.references.iter().flat_map(|r|r.history.iter().map(|v|v.literature.unit_id.clone())).collect()
}
fn private_dir(p:&Path)->Result<()>{
    let mut b=fs::DirBuilder::new();#[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;b.mode(0o700);}
    b.create(p)?;Ok(())
}
fn sync_dir(p:&Path)->Result<()>{
    #[cfg(unix)] File::open(p)?.sync_all()?;
    #[cfg(not(unix))] let _=p;
    Ok(())
}
fn portable_inventory(m:&Manifest)->(Vec<String>,Vec<String>){
    let extract=|name:&String|name.strip_prefix("workspace/").filter(|p|!litshop_sync::workspace_webdav::is_root_temporary_path(p)).map(str::to_owned);
    (m.directories.iter().filter_map(extract).collect(),m.items.keys().filter_map(extract).collect())
}
fn inspect(source:&Path,stage:Option<&Path>,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<(Manifest,ArchiveReview)>{
    crate::agent_chat_catalog::regular(source)?;
    current(guard)?;
    let mut file=open_archive(source)?;
    let sha=digest_copy(&mut file,&mut std::io::sink(),MAX_TOTAL,guard)?.sha256;
    file.seek(SeekFrom::Start(0))?;
    let mut z=ZipArchive::new(file)?;
    ensure!(z.len()<=MAX_ENTRIES+1,"too many archive entries");
    let m:Manifest={
        let f=z.by_name(MANIFEST)?;
        ensure!(f.size()<=MAX_MANIFEST,"archive metadata oversized");
        let mut bytes=vec![];f.take(MAX_MANIFEST+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64<=MAX_MANIFEST,"archive metadata oversized");serde_json::from_slice(&bytes)?
    };
    uuid(&m.project_id)?;
    let has_control=m.items.contains_key(MANUAL_HISTORY)||m.items.contains_key(PROMPT_GRAPHS);
    let has_outer=m.items.contains_key(OUTER_TOOLS);
    ensure!(((m.version==1&&!has_control&&!has_outer)||(m.version==2&&has_control&&!has_outer)||(m.version==3&&has_outer))&&m.generation>0&&m.name.len()<=4096&&m.items.len()+m.directories.len()+m.dependency_links.len()<=MAX_ENTRIES,"unsupported research archive");
    ensure!(m.items.get(MANUAL_HISTORY).is_none_or(|x|x.bytes<=MAX_PORTABLE_MANUAL_BYTES) && m.items.get(PROMPT_GRAPHS).is_none_or(|x|x.bytes<=MAX_PORTABLE_PROMPT_GRAPH_BYTES as u64),"Control history exceeds portable bounds");
    ensure!(m.items.get(OUTER_TOOLS).is_none_or(|x|x.bytes>0&&x.bytes<=MAX_OUTER_TOOLS as u64),"Outer tools section exceeds portable bounds");
    let (dirs,files)=portable_inventory(&m);
    litshop_sync::workspace_webdav::validate_dependency_links(&m.dependency_links,&dirs,&files)?;
    ensure!(m.results.len()+m.result_references.len()<=crate::study_project::MAX_REFERENCE_VERSIONS,"result inventory too large");
    for snap in m.results.iter().chain(&m.result_references){snap.validate()?;}
    crate::archive_collections::validate(&m.collections)?;
    ensure!(m.items.contains_key(STATE)&&m.items.contains_key(HISTORY),"incomplete research archive");
    ensure!(m.excluded.len()<=MAX_ENTRIES&&m.excluded.iter().all(|p|litshop_plugins::validate_workspace_path_shape(p).is_ok()&&!allow_workspace(p))&&m.missing_literature.iter().all(|s|uuid(s).is_ok())&&m.limitations.len()<=20&&m.limitations.iter().all(|s|s.len()<=2048),"invalid archive metadata");
    let total=m.items.values().try_fold(0u64,|a,b|a.checked_add(b.bytes)).context("archive size overflow")?;
    ensure!(total<=MAX_TOTAL&&m.items.len()+1==z.len(),"archive inventory mismatch");
    for name in m.items.keys().chain(m.directories.iter()){
        if let Some(rel)=name.strip_prefix("workspace/"){
            if let Some((dir,_))=rel.rsplit_once('/'){
                ensure!(m.directories.contains(&format!("workspace/{dir}")),"missing workspace directory record");
            }
        }
    }
    let mut folded=BTreeSet::new();let mut done=0u64;let mut files=0usize;
    for dir in &m.directories{
        let path=dir.strip_prefix("workspace/").context("invalid directory")?;
        let legacy_tmp=legacy_tmp_payload(dir);
        ensure!((allow_workspace(path)||legacy_tmp)&&folded.insert(dir.to_lowercase()),"invalid or duplicate archive directory");
        if let Some(base)=stage.filter(|_|!legacy_tmp){fs::create_dir_all(base.join(dir))?;}
    }
    for i in 0..z.len(){
        current(guard)?;let mut input=z.by_index(i)?;let name=input.name().to_owned();
        ensure!(folded.insert(name.to_lowercase())&&!input.is_dir()&&input.unix_mode().is_none_or(|v|v&0o170000==0||v&0o170000==0o100000),"unsafe archive member");
        if name==MANIFEST{continue}
        valid_payload_read(&name)?;let expected=m.items.get(&name).context("undeclared archive member")?;
        ensure!(input.size()==expected.bytes,"archive file size mismatch");
        let actual=if name==OUTER_TOOLS{
            let mut bytes=Vec::new();let got=digest_copy(&mut input,&mut bytes,expected.bytes,guard)?;
            ensure!(got.bytes==expected.bytes&&got.sha256==expected.sha256,"Outer tools section checksum mismatch");
            portable_outer_tools::validate_section(&bytes,&m.project_id,m.generation,&ResultGuard::default(),guard)?;
            if let Some(base)=stage{
                let dest=base.join(OUTER_TOOLS);fs::create_dir_all(dest.parent().unwrap())?;
                let mut opts=fs::OpenOptions::new();opts.create_new(true).write(true);
                #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
                let mut out=opts.open(dest)?;out.write_all(&bytes)?;out.sync_all()?;
            }
            got
        }else if let Some(base)=stage.filter(|_|!legacy_tmp_payload(&name)){
            let dest=base.join(&name);fs::create_dir_all(dest.parent().unwrap())?;let mut opts=fs::OpenOptions::new();opts.create_new(true).write(true);#[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}let mut out=opts.open(dest)?;
            let got=digest_copy(&mut input,&mut out,expected.bytes,guard)?;out.sync_all()?;got
        }else{digest_copy(&mut input,&mut std::io::sink(),expected.bytes,guard)?};
        ensure!(actual.bytes==expected.bytes&&actual.sha256==expected.sha256,"archive content checksum mismatch");
        done+=actual.bytes;files+=1;pulse(progress,"verify",files,done,Some((m.items.len() as u64,total)));
    }
    let mut file=z.into_inner();file.seek(SeekFrom::Start(0))?;
    ensure!(files==m.items.len()&&sha==digest_copy(&mut file,&mut std::io::sink(),MAX_TOTAL,guard)?.sha256,"archive changed during review");
    let r=review_from(&m,sha);Ok((m,r))
}
pub fn review_research(source:&Path)->Result<ArchiveReview>{review_research_with_progress(source,&mut |_|{})}
pub fn review_research_with_progress(source:&Path,p:&mut dyn FnMut(ArchiveProgress))->Result<ArchiveReview>{review_research_guarded_with_progress(source,&||true,p)}
pub fn review_research_guarded_with_progress(source:&Path,guard:&dyn Fn()->bool,p:&mut dyn FnMut(ArchiveProgress))->Result<ArchiveReview>{Ok(inspect(source,None,guard,p)?.1)}
pub fn restore_research(library:&mut Library,source:&Path,studies_base:&Path,expected_sha256:&str,guard:&dyn Fn()->bool)->Result<StudyProject>{
    restore_research_with_progress(library,source,studies_base,expected_sha256,guard,&mut |_|{})
}
pub fn restore_research_with_progress(library:&mut Library,source:&Path,studies_base:&Path,expected_sha256:&str,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<StudyProject>{
    restore_research_with_result_guard(library,source,studies_base,expected_sha256,&ResultGuard::default(),guard,progress)
}
pub fn restore_research_with_result_guard(library:&mut Library,source:&Path,studies_base:&Path,expected_sha256:&str,result_guard:&ResultGuard,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<StudyProject>{
    restore_research_inner(library,source,studies_base,expected_sha256,None,result_guard,guard,progress)
}
pub fn restore_research_into_device(library:&mut Library,source:&Path,studies_base:&Path,expected_sha256:&str,history_base:&Path,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<StudyProject>{
    let base=plain_dir(history_base)?;
    crate::study_project::validate_disjoint(&base,library.root())?;
    crate::study_project::validate_disjoint(studies_base,&base)?;
    restore_research_inner(library,source,studies_base,expected_sha256,Some(&base),&ResultGuard::default(),guard,progress)
}
fn restore_research_inner(library:&mut Library,source:&Path,studies_base:&Path,expected_sha256:&str,history_base:Option<&Path>,result_guard:&ResultGuard,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<StudyProject>{
    let base=crate::study_project::archive_create_base(studies_base,library.root())?;
    let stage=tempfile::tempdir_in(&base)?;
    let extracted=stage.path().join("extracted");private_dir(&extracted)?;
    let (m,r)=inspect(source,Some(&extracted),guard,progress)?;
    ensure!(r.sha256==expected_sha256,"archive review changed");let target=base.join(&m.project_id);
    ensure!(!target.exists(),"research ID already exists");
    let root=stage.path().join(&m.project_id);private_dir(&root)?;
    fs::rename(extracted.join(STATE),root.join(STATE))?;
    if extracted.join(SCHED).exists(){private_dir(&root.join("schedule"))?;fs::rename(extracted.join(SCHED),root.join(SCHED))?;File::create_new(root.join("schedule/.study-scheduler.lock"))?.sync_all()?;}
    if extracted.join("workspace").exists(){fs::rename(extracted.join("workspace"),root.join("workspace"))?;#[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(root.join("workspace"),fs::Permissions::from_mode(0o700))?;}}else{private_dir(&root.join("workspace"))?;}
    private_dir(&root.join("workspace/tmp"))?;
    let (dirs,files)=portable_inventory(&m);
    let unresolved_links=litshop_sync::workspace_webdav::restore_dependency_links(
        &root.join("workspace"),&m.dependency_links,&dirs,&files)?;
    if !m.dependency_links.is_empty(){
        // Portable metadata/restore outcome independent of scientific data.
        // Only relative paths; unresolved external targets never recorded.
        let mut report=File::create_new(root.join(DEPENDENCY_LINK_REPORT))?;
        serde_json::to_writer(&mut report,&serde_json::json!({
            "links":m.dependency_links,"unresolved":unresolved_links
        }))?;report.sync_all()?;
    }
    let project=StudyProject::archive_bind(&root,library.root())?;
    let s=project.snapshot()?;
    ensure!(s.id==m.project_id&&s.name==m.name&&s.generation==m.generation,"archive project metadata mismatch");
    #[cfg(not(target_os="linux"))]
    if m.items.contains_key(OUTER_TOOLS){bail!("V3 outer tools restoration requires the verified Linux private stage writer");}
    #[cfg(target_os="linux")]
    let restored_outer=if m.items.contains_key(OUTER_TOOLS){
        {
            let expected=&m.items[OUTER_TOOLS];
            let mut file=open_archive(&extracted.join(OUTER_TOOLS))?;
            let mut bytes=Vec::new();let got=digest_copy(&mut file,&mut bytes,MAX_OUTER_TOOLS as u64,guard)?;
            ensure!(got.bytes==expected.bytes&&got.sha256==expected.sha256,"Outer tools staged section changed");
            let validated=portable_outer_tools::validate_section(&bytes,&s.id,s.generation,result_guard,guard)?;
            let token=OuterRestoreStage{root:&root,parent:stage.path(),library:library.root(),snapshot:&s};
            Some(project.try_with_reviewed_snapshot(&s,||validated.restore_into(&token,result_guard,guard))?)
        }
    }else{None};
    if root.join(SCHED).exists(){drop(StudyStore::archive_quiescent(&root.join("schedule"))?);}
    let mut packages=BTreeMap::new();
    for id in &r.linked_literature{packages.insert(id.clone(),extracted.join("literature").join(format!("{id}.lit")));}
    let mut ids=referenced_ids(&s);
    ids.extend(m.results.iter().chain(&m.result_references).map(|r|r.unit_id.clone()));
    let missing=m.missing_literature.iter().cloned().collect::<BTreeSet<_>>();
    ensure!(packages.keys().all(|k|ids.contains(k)&&!missing.contains(k))&&missing.iter().all(|x|ids.contains(x))&& packages.len()+missing.len()==ids.len(),"archive literature closure mismatch");
    let mut expected:BTreeMap<String,Vec<LiteratureSnapshot>>=BTreeMap::new();
    for v in s.references.iter().flat_map(|r|r.history.iter().map(|v|&v.literature)).chain(&m.results).chain(&m.result_references){
        if packages.contains_key(&v.unit_id){
            let rows=expected.entry(v.unit_id.clone()).or_default();
            if !rows.contains(v){rows.push(v.clone());}
        }
    }
    let result_ids=m.results.iter().map(|r|r.unit_id.clone()).collect::<BTreeSet<_>>();
    ensure!(result_ids.iter().all(|id|packages.contains_key(id)),"archived research result missing");
    let history=extracted.join(HISTORY);
    crate::archive_history::validate_history(&s.id,&history)?;
    match history_base{Some(base)=>crate::archive_history::preflight_history_from_device(&s.id,&target,s.generation,&history,base,guard)?,None=>crate::archive_history::preflight_history(&s.id,&target,s.generation,&history,guard)?}
    // Import private control histories only inside the uncommitted project.
    // No library mutation or target publication on invalid control data.
    if m.items.contains_key(MANUAL_HISTORY){
        restore_manual_history(&project,&s,&target,&extracted.join(MANUAL_HISTORY),&history,result_guard,guard)?;
    }
    if m.items.contains_key(PROMPT_GRAPHS){
        let graphs=fs::read(extracted.join(PROMPT_GRAPHS))?;
        let validated=PromptGraphRegistry::validate_portable(&graphs,&s.id,s.generation,result_guard,guard)?;
        PromptGraphRegistry::import_portable(&project,&s,&validated,true,result_guard,guard)?;
    }
    let collection_plan=crate::archive_collections::prepare(library,&m.collections)?;
    let mut warnings=collection_plan.warnings().to_vec();
    if !unresolved_links.is_empty(){warnings.push(format!("{} 个依赖链接未恢复；详见研究的依赖链接恢复记录。",unresolved_links.len()));}
    current(guard)?;
    let mapping=crate::literature_restore::restore_literature_checked_for_project_closure(library,&packages,&expected,&result_ids,&s.id,&referenced_ids(&s),guard)?;
    ensure!(mapping.iter().all(|(a,b)|a==b),"literature identity differs from original study");
    current(guard)?;
    collection_plan.commit(library)?;
    if !warnings.is_empty(){
        let mut f=File::create_new(root.join(RESTORE_WARNINGS))?;
        serde_json::to_writer(&mut f,&warnings)?;f.sync_all()?;
    }
    // Retain the original project-scoped history in the recovered root so
    // the only validated copy remains recoverable if device import fails.
    fs::rename(history,root.join(HISTORY))?;
    // Commit the retry receipt with the root itself. A process interruption
    // after the rename can never lose the only pointer to unfinished work.
    write_history_pending_bound(&root,&s,&m.items[HISTORY].sha256,history_base)?;
    for d in ["workspace",&m.project_id]{let p=if d=="workspace"{root.join(d)}else{root.clone()};sync_dir(&p)?;}
    #[cfg(target_os="linux")]
    if let Some(outer)=&restored_outer{
        ensure!(project.snapshot()?==s,"Staged research identity changed");
        outer.check_before_project_publish(&s,result_guard,guard)?;
    }
    current(guard)?;rename_new(&root,&target)?;
    sync_dir(&base).context("Research root was published; directory durability acknowledgement unavailable; inspect before retry")?;
    // The old staging pathname is no longer current; release held outer
    // descriptors only after actual no-replace publication and parent flush.
    #[cfg(target_os="linux")]
    drop(restored_outer);
    let result=StudyProject::open(&target,library.root())?;
    retry_history_inner(&result,history_base,guard)
        .context("研究根已安全恢复。历史索引恢复未完成，可在研究菜单中恢复历史。")?;
    Ok(result)
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryPending{version:u32,project_id:String,generation:u64,sha256:String,#[serde(default)] device_root_sha256:Option<String>}
#[cfg(test)]
fn write_history_pending(root:&Path,state:&StudySnapshot,sha256:&str)->Result<()>{write_history_pending_bound(root,state,sha256,None)}
fn history_base_digest(base:&Path)->String{format!("{:x}",Sha256::digest(base.as_os_str().as_encoded_bytes()))}
fn write_history_pending_bound(root:&Path,state:&StudySnapshot,sha256:&str,history_base:Option<&Path>)->Result<()>{
    let row=HistoryPending{version:1,project_id:state.id.clone(),generation:state.generation,sha256:sha256.to_owned(),device_root_sha256:history_base.map(history_base_digest)};
    let path=root.join(HISTORY_PENDING);
    let mut opts=fs::OpenOptions::new();opts.create_new(true).write(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
    let mut file=opts.open(path)?;serde_json::to_writer(&mut file,&row)?;file.sync_all()?;sync_dir(root)
}
/// UI-only presence projection. It does not read any transcript or infer
/// authorization. Corrupt pending receipts remain visible for explicit repair.
pub fn history_retry_pending_at(root:&Path)->bool{
    fs::symlink_metadata(root.join(HISTORY_PENDING)).is_ok()
}
/// Retry ONLY a project root committed by research archive restoration. The
/// fixed marker and history file cannot be model-controlled paths. Hold the
/// exclusive scheduler lease and shared project-generation fence throughout;
/// immutable transcript/device-index insertions retain their own no-clobber
/// and per-conversation presence checks.
pub fn retry_history(project:&StudyProject,guard:&dyn Fn()->bool)->Result<()>{retry_history_inner(project,None,guard)}
pub fn retry_history_into_device(project:&StudyProject,history_base:&Path,guard:&dyn Fn()->bool)->Result<()>{
    let base=plain_dir(history_base)?;
    crate::study_project::validate_disjoint(&base,project.root())?;
    crate::study_project::validate_disjoint(&base,project.workspace())?;
    crate::study_project::validate_disjoint(&base,project.bound_library())?;
    retry_history_inner(project,Some(&base),guard)
}
fn retry_history_inner(project:&StudyProject,history_base:Option<&Path>,guard:&dyn Fn()->bool)->Result<()>{
    current(guard)?;let s=project.snapshot()?;let root=project.root();
    let marker=root.join(HISTORY_PENDING);
    let mut f=open_archive(&marker)?;
    f.try_lock().map_err(|_|anyhow::anyhow!("History restoration is already in progress"))?;
    let mut bytes=Vec::new();(&mut f).take(8193).read_to_end(&mut bytes)?;
    ensure!(bytes.len()<=8192,"Invalid history retry receipt");
    let pending:HistoryPending=serde_json::from_slice(&bytes)?;
    let resolved_default=if history_base.is_none()&&pending.device_root_sha256.is_some(){
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        Some(plain_dir(registry.parent().context("History device root unavailable")?)?)
    }else{None};
    let history_base=history_base.or(resolved_default.as_deref());
    ensure!(pending.device_root_sha256==history_base.map(history_base_digest),"History retry belongs to a different reviewed device");
    ensure!(pending.version==1&&pending.project_id==s.id&&pending.generation==s.generation
        &&pending.sha256.len()==64&&pending.sha256.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),
        "Research changed or history restoration receipt is invalid");
    let schedule=root.join("schedule");
    let _scheduler=if schedule.try_exists()?{Some(StudyStore::archive_quiescent(&schedule)?)}else{None};
    project.with_reviewed_snapshot(&s,||{
        current(guard)?;
        let history=root.join(HISTORY);
        let mut archive=open_archive(&history)?;
        // SQLite reopens its path internally. Import from a private exact
        // capture, never let a concurrent pathname swap change what the
        // checked digest authorizes between validation and database reads.
        let stage=tempfile::tempdir_in(root)?;
        let staged=stage.path().join(HISTORY);
        let mut file=tempfile::NamedTempFile::new_in(stage.path())?;
        ensure!(digest_copy(&mut archive,file.as_file_mut(),512*1024*1024,guard)?.sha256==pending.sha256,
            "History recovery file changed");
        file.as_file().sync_all()?;
        file.persist_noclobber(&staged).map_err(|e|e.error)?;
        match history_base {Some(base)=>crate::archive_history::restore_history_into_device(project,&staged,base,guard)?,None=>crate::archive_history::restore_history(project,&staged,guard)?}
        current(guard)?;
        ensure!(digest_copy(&mut open_archive(&history)?,&mut std::io::sink(),512*1024*1024,guard)?.sha256==pending.sha256,
            "History recovery file changed during restoration");
        // The exact immutable history is retained even on success, for the
        // portable renderer and future re-export. Only retire the pending flag.
        let mut present=open_archive(&marker)?;let mut verified=Vec::new();(&mut present).take(8193).read_to_end(&mut verified)?;
        ensure!(verified==bytes,"History retry receipt changed");
        drop(present);
        fs::remove_file(&marker)?;sync_dir(root)?;
        Ok(())
    })
}
/// Local receipt, not model-facing context. Existing research remains usable
/// even when a collection name collision could not be safely reconstructed.
pub fn restore_warnings(project:&StudyProject)->Result<Vec<String>>{
    let path=project.root().join(RESTORE_WARNINGS);
    if !path.exists(){return Ok(vec![])}
    crate::agent_chat_catalog::regular(&path)?;
    let file=File::open(&path)?;
    ensure!(file.metadata()?.len()<=4*1024*1024,"restore warnings oversized");
    let warnings:Vec<String>=serde_json::from_reader(file.take(4*1024*1024+1))?;
    ensure!(warnings.len()<=4096&&warnings.iter().all(|s|s.len()<=1024),"invalid restoration receipt");
    Ok(warnings)
}
#[cfg(target_os="linux")]
fn rename_new(src:&Path,dst:&Path)->Result<()>{
    use std::{ffi::CString,os::unix::ffi::OsStrExt};
    let a=CString::new(src.as_os_str().as_bytes())?;let b=CString::new(dst.as_os_str().as_bytes())?;
    ensure!(unsafe{libc::renameat2(libc::AT_FDCWD,a.as_ptr(),libc::AT_FDCWD,b.as_ptr(),libc::RENAME_NOREPLACE)}==0,"research destination conflict or unavailable: {}",std::io::Error::last_os_error());Ok(())
}
#[cfg(windows)]
fn rename_new(src:&Path,dst:&Path)->Result<()>{
    use std::os::windows::ffi::OsStrExt;use windows_sys::Win32::Storage::FileSystem::{MoveFileExW,MOVEFILE_WRITE_THROUGH};
    let a:Vec<u16>=src.as_os_str().encode_wide().chain(Some(0)).collect();let b:Vec<u16>=dst.as_os_str().encode_wide().chain(Some(0)).collect();
    ensure!(unsafe{MoveFileExW(a.as_ptr(),b.as_ptr(),MOVEFILE_WRITE_THROUGH)}!=0,"research destination conflict or unavailable");Ok(())
}
#[cfg(not(any(windows,target_os="linux")))]
fn rename_new(_: &Path,_:&Path)->Result<()>{bail!("atomic no-replace research publication unavailable")}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    #[test]
    fn reviewed_v3_outer_tools_real_zip_roundtrip_and_private_namespace_refusal()->Result<()>{
        use std::{os::unix::fs::DirBuilderExt,sync::Arc};
        use crate::study_ptc_compiler::portable_outer_tools::PreparedOuterTools;
        const TOOL:&str="ptc_archive";
        const MANIFEST_BYTES:&[u8]=br#"{"schema":1,"id":"ptc_archive","version":"1.0","language":"python","entry":"main.py","allowed_tools":[]}"#;
        const SOURCE_BYTES:&[u8]=b"def run(input,ctx): return input\n";
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;
        let libroot=t.path().join("library");let lib=Library::open(&libroot)?;
        let project=StudyProject::create(&t.path().join("studies"),&libroot,"Reviewed V3 outer tools","")?;
        let outer=project.root().join(".agents/tools");let package=outer.join(TOOL);
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&package)?;
        fs::write(package.join("manifest.json"),MANIFEST_BYTES)?;fs::write(package.join("main.py"),SOURCE_BYTES)?;
        let inner=project.workspace().join(".agents/tools").join(TOOL);fs::create_dir_all(&inner)?;
        fs::write(inner.join("main.py"),b"separate legacy source")?;
        let history=t.path().join("history");private_dir(&history)?;
        let guard=ResultGuard::default();let prepare=||PreparedOuterTools::prepare(&project,&guard,Arc::new(||true));
        let archive=t.path().join("v3.research");
        let review=prepare()?;let view=review.view().clone();
        assert!(export_research_reviewed_outer_tools(&lib,&project,&archive,Some(&history),review,&view,false,&guard,&||true,&mut |_|{}).is_err());
        assert!(!archive.exists());
        let review=prepare()?;let view=review.view().clone();
        fs::write(package.join("main.py"),b"def run(input,ctx): return 1\n")?;
        assert!(export_research_reviewed_outer_tools(&lib,&project,&archive,Some(&history),review,&view,true,&guard,&||true,&mut |_|{}).is_err());
        assert!(!archive.exists());fs::write(package.join("main.py"),SOURCE_BYTES)?;
        let journal=outer.join(".litshop-ptc-copy-ptc_other");private_dir(&journal)?;
        fs::write(journal.join("intent.json"),b"unresolved state")?;assert!(prepare().is_err());
        assert_eq!(fs::read(journal.join("intent.json"))?,b"unresolved state");
        fs::rename(journal,project.root().join("fixture-retained-intent"))?;
        let review=prepare()?;let view=review.view().clone();
        // Actual archive progress runs after adding the reviewed section.
        // Change the disposable source in the gap before final publication.
        let mut changed=false;
        let raced=export_research_reviewed_outer_tools(&lib,&project,&archive,Some(&history),review,&view,true,&guard,&||true,&mut |event|{
            if !changed&&event.phase=="export"&&event.files_done>=3{
                fs::write(package.join("main.py"),b"def run(input,ctx): return 9\n").unwrap();changed=true;
            }
        });
        assert!(changed&&raced.is_err()&&!archive.exists(),"changed approved source must block ZIP publication");
        assert_eq!(fs::read(package.join("main.py"))?,b"def run(input,ctx): return 9\n");
        fs::write(package.join("main.py"),SOURCE_BYTES)?;
        let review=prepare()?;let view=review.view().clone();
        let receipt=export_research_reviewed_outer_tools(&lib,&project,&archive,Some(&history),review,&view,true,&guard,&||true,&mut |_|{})?;
        let (manifest,observed)=inspect(&archive,None,&||true,&mut |_|{})?;
        assert_eq!(manifest.version,3);assert_eq!(receipt.sha256,observed.sha256);
        assert_eq!(manifest.items[OUTER_TOOLS].sha256,view.section_sha256);
        assert!(manifest.items.contains_key("workspace/.agents/tools/ptc_archive/main.py"));
        assert!(!manifest.items.keys().any(|n|n.starts_with(".agents/")||n.contains(".litshop-ptc-copy-")||n.contains(".litshop-ptc-stage-")));
        let otherroot=t.path().join("other-library");let mut other=Library::open(&otherroot)?;
        let otherhistory=t.path().join("other-history");private_dir(&otherhistory)?;
        let target=t.path().join("restored");private_dir(&target)?;
        let restored=restore_research_into_device(&mut other,&archive,&target,&receipt.sha256,&otherhistory,&||true,&mut |_|{})?;
        let restored_package=restored.root().join(".agents/tools").join(TOOL);
        assert_eq!(fs::read(restored_package.join("manifest.json"))?,MANIFEST_BYTES);
        assert_eq!(fs::read(restored_package.join("main.py"))?,SOURCE_BYTES);
        assert_eq!(fs::read(restored.workspace().join(".agents/tools/ptc_archive/main.py"))?,b"separate legacy source");
        assert_eq!(fs::read_dir(restored.root().join(".agents/tools"))?.count(),1);
        assert_eq!(fs::read_dir(restored_package)?.count(),2);
        assert!(restore_research_into_device(&mut other,&archive,&target,&receipt.sha256,&otherhistory,&||true,&mut |_|{}).is_err());
        assert_eq!(fs::read(package.join("main.py"))?,SOURCE_BYTES);
        assert_eq!(fs::read(project.root().join("fixture-retained-intent/intent.json"))?,b"unresolved state");
        // Actual crafted ZIPs with correctly recalculated file hashes and
        // lengths must still fail version and typed member validation.
        for wrong_version in [true,false]{
            let mut z=ZipArchive::new(File::open(&archive)?)?;
            let mut m:Manifest=serde_json::from_reader(z.by_name(MANIFEST)?)?;
            let bad=t.path().join(format!("invalid-{}.research",Uuid::new_v4()));
            let mut writer=ZipWriter::new(File::create_new(&bad)?);
            if wrong_version{m.version=1;}
            for i in 0..z.len(){
                let mut item=z.by_index(i)?;let name=item.name().to_owned();if name==MANIFEST{continue}
                writer.start_file(&name,SimpleFileOptions::default())?;
                if name==OUTER_TOOLS&&!wrong_version{
                    let mut original=String::new();item.read_to_string(&mut original)?;
                    // Replace only the exact canonical locator, preserving
                    // typed JSON field order and all other hashes/lengths.
                    let changed=original.replacen("outer-tools/ptc_archive/main.py","outer-tools/ptc_archive/../outside.py",1);
                    assert_ne!(changed,original);
                    let bytes=changed.into_bytes();
                    m.items.insert(name,Item{bytes:bytes.len() as u64,sha256:format!("{:x}",Sha256::digest(&bytes))});
                    writer.write_all(&bytes)?;
                }else{std::io::copy(&mut item,&mut writer)?;}
            }
            writer.start_file(MANIFEST,SimpleFileOptions::default())?;serde_json::to_writer(&mut writer,&m)?;writer.finish()?.sync_all()?;
            assert!(review_research(&bad).is_err());
            let bad_target=t.path().join(format!("refused-{}",Uuid::new_v4()));private_dir(&bad_target)?;
            let digest=format!("{:x}",Sha256::digest(fs::read(&bad)?));
            assert!(restore_research_into_device(&mut other,&bad,&bad_target,&digest,&otherhistory,&||true,&mut |_|{}).is_err());
            assert!(!bad_target.join(&m.project_id).exists());
        }
        Ok(())
    }
    #[test]
    fn current_archive_excludes_outer_ptc_and_refuses_crafted_namespace()->Result<()>{
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;
        let libroot=t.path().join("library");let lib=Library::open(&libroot)?;
        let project=StudyProject::create(&t.path().join("studies"),&libroot,"Outer PTC archive","")?;
        let outer=project.root().join(".agents/tools");
        let inner=project.workspace().join(".agents/tools");
        for dir in [&outer,&inner]{fs::create_dir_all(dir.join("ptc_demo"))?;}
        fs::write(outer.join("ptc_demo/main.py"),b"outer-only source")?;
        fs::write(inner.join("ptc_demo/main.py"),b"legacy source")?;
        let hidden=outer.join(".litshop-ptc-copy-ptc_demo");fs::create_dir(&hidden)?;fs::write(hidden.join("intent.json"),b"retained intent")?;
        let stage=outer.join(format!(".litshop-ptc-stage-{}",Uuid::new_v4()));fs::create_dir(&stage)?;fs::write(stage.join("main.py"),b"retained staged source")?;
        let history=t.path().join("source-history");private_dir(&history)?;
        let archive=t.path().join("original.research");
        let receipt=export_research_from_device(&lib,&project,&archive,&history,&||true,&mut |_|{})?;
        let (manifest,verified)=inspect(&archive,None,&||true,&mut |_|{})?;
        assert_eq!(receipt.sha256,verified.sha256);
        assert!(manifest.items.contains_key("workspace/.agents/tools/ptc_demo/main.py"));
        assert!(!manifest.items.keys().any(|n|n.starts_with(".agents/")||n.contains(".litshop-ptc-copy-")||n.contains(".litshop-ptc-stage-")));
        let otherroot=t.path().join("other-library");let mut other=Library::open(&otherroot)?;
        let otherhistory=t.path().join("other-history");private_dir(&otherhistory)?;
        let target=t.path().join("restored");private_dir(&target)?;
        let restored=restore_research_into_device(&mut other,&archive,&target,&receipt.sha256,&otherhistory,&||true,&mut |_|{})?;
        assert_eq!(fs::read(restored.workspace().join(".agents/tools/ptc_demo/main.py"))?,b"legacy source");
        assert!(!restored.root().join(".agents").exists());
        // Real ZIP inventory with valid byte lengths and digests, but unsupported
        // outer authored/journal/stage prefixes. Must fail before publication.
        for path in [".agents/tools/ptc_demo/main.py",".agents/tools/.litshop-ptc-copy-ptc_demo/intent.json",".agents/tools/.litshop-ptc-stage-test/main.py"]{
            let mut z=ZipArchive::new(File::open(&archive)?)?;
            let mut m:Manifest=serde_json::from_reader(z.by_name(MANIFEST)?)?;
            let bad=t.path().join(format!("bad-{}.research",Uuid::new_v4()));
            let mut writer=ZipWriter::new(File::create_new(&bad)?);
            for i in 0..z.len(){let mut file=z.by_index(i)?;let name=file.name().to_owned();if name==MANIFEST{continue}
                writer.start_file(name,SimpleFileOptions::default())?;std::io::copy(&mut file,&mut writer)?;
            }
            let bytes=b"synthetic forbidden payload";m.items.insert(path.to_owned(),Item{bytes:bytes.len() as u64,sha256:format!("{:x}",Sha256::digest(bytes))});
            writer.start_file(path,SimpleFileOptions::default())?;writer.write_all(bytes)?;
            writer.start_file(MANIFEST,SimpleFileOptions::default())?;serde_json::to_writer(&mut writer,&m)?;writer.finish()?.sync_all()?;
            let err=review_research(&bad).err().expect("outer namespace must be refused");
            assert!(err.to_string().contains("unknown archive entry"),"{err}");
            let newtarget=t.path().join(format!("rejected-{}",Uuid::new_v4()));private_dir(&newtarget)?;
            let sha=format!("{:x}",Sha256::digest(fs::read(&bad)?));
            assert!(restore_research_into_device(&mut other,&bad,&newtarget,&sha,&otherhistory,&||true,&mut |_|{}).is_err());
            assert!(!newtarget.join(&m.project_id).exists());
        }
        assert!(valid_payload("workspace/.agents/tools/.litshop-ptc-copy-ptc_demo/intent.json").is_err());
        assert!(valid_payload("workspace/.agents/tools/.litshop-ptc-stage-test/main.py").is_err());
        assert_eq!(fs::read(outer.join("ptc_demo/main.py"))?,b"outer-only source");
        assert_eq!(fs::read(hidden.join("intent.json"))?,b"retained intent");
        assert_eq!(fs::read(stage.join("main.py"))?,b"retained staged source");Ok(())
    }
    #[test]
    fn refuse_incomplete_archive_before_touching_manual_or_graph_history()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library_root=temp.path().join("library");let library=Library::open(&library_root)?;
        let project=StudyProject::create(&temp.path().join("studies"),&library_root,"Archive", "Evidence")?;
        let target=temp.path().join("incomplete.research");
        for name in ["task-manual-chats.sqlite3","prompt-graphs.sqlite3"]{
            let file=project.root().join(name);fs::write(&file,b"retained history witness")?;
            assert!(export_research(&library,&project,&target,&||true).is_err());
            assert!(!target.exists());assert_eq!(fs::read(&file)?,b"retained history witness");
            fs::remove_file(file)?;
        }
        Ok(())
    }
    #[test]
    fn old_research_archive_tmp_is_verified_then_discarded()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let source=temp.path().join("old.research");
        let bytes=b"old temporary data";
        let final_bytes=b"keep nested tmp";
        let mut manifest=Manifest{version:1,project_id:Uuid::new_v4().to_string(),name:"Legacy".into(),
            generation:1,items:BTreeMap::new(),directories:BTreeSet::from(["workspace/tmp".into(),"workspace/results".into(),"workspace/results/tmp".into()]),
            excluded:vec![],missing_literature:vec![],limitations:vec![],results:vec![],result_references:vec![],collections:vec![],dependency_links:vec![]};
        let mut zip=ZipWriter::new(File::create_new(&source)?);
        for (name,data) in [(STATE,b"state".as_slice()),(HISTORY,b"history".as_slice()),
            ("workspace/tmp/cache.bin",bytes.as_slice()),("workspace/results/tmp/final.txt",final_bytes.as_slice())]{
            zip.start_file(name,SimpleFileOptions::default())?;zip.write_all(data)?;
            manifest.items.insert(name.into(),Item{bytes:data.len()as u64,sha256:format!("{:x}",Sha256::digest(data))});
        }
        zip.start_file(MANIFEST,SimpleFileOptions::default())?;serde_json::to_writer(&mut zip,&manifest)?;zip.finish()?.sync_all()?;
        let review=review_research(&source)?;
        assert!(review.limitations.iter().any(|v|v.contains("不恢复")));
        let extraction=temp.path().join("extraction");private_dir(&extraction)?;
        inspect(&source,Some(&extraction),&||true,&mut |_|{})?;
        assert!(!extraction.join("workspace/tmp").exists());
        assert_eq!(fs::read(extraction.join("workspace/results/tmp/final.txt"))?,final_bytes);
        Ok(())
    }
    #[test]
    fn export_restore_external_workspace_preserves_identity_and_refuses_overwrite()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let source=temp.path().join("source-lib");let mut lib=Library::open(&source)?;
        let workspace=temp.path().join("custom");private_dir(&workspace)?;
        fs::write(workspace.join("code.py"),b"print(42)")?;
        fs::write(workspace.join(".env"),b"SECRET_SHOULD_NOT_BE_EXPORTED")?;
        fs::create_dir(workspace.join("empty"))?;
        private_dir(&workspace.join("tmp"))?;
        fs::write(workspace.join("tmp/ephemeral.txt"),b"temporary")?;
        private_dir(&workspace.join("results"))?;
        private_dir(&workspace.join("results/tmp"))?;
        fs::write(workspace.join("results/tmp/final.txt"),b"keep this result")?;
        fs::create_dir_all(workspace.join(".venv/lib/empty"))?;
        fs::write(workspace.join(".venv/pyvenv.cfg"),b"version=3.13")?;
        fs::create_dir_all(workspace.join("project/node_modules/.bin"))?;
        fs::write(workspace.join("project/node_modules/.bin/tool.cmd"),b"script fixture")?;
        fs::write(workspace.join("uv.lock"),b"lock fixture")?;
        #[cfg(target_os="linux")]{
            use std::os::unix::fs::symlink;
            fs::write(workspace.join("project/node_modules/real-tool"),b"local dependency")?;
            symlink("../real-tool",workspace.join("project/node_modules/.bin/local-tool"))?;
            let outside=temp.path().join("external-python");
            fs::write(&outside,b"external bytes must never be copied")?;
            fs::create_dir_all(workspace.join(".venv/bin"))?;
            symlink(&outside,workspace.join(".venv/bin/python"))?;
            // A same-user hard link still must not bypass the reviewed read.
            fs::hard_link(&outside,workspace.join(".venv/bin/hard"))?;
        }
        let source_studies=temp.path().join("studies");let project=StudyProject::create_with_workspace(&source_studies,&source,"Test archive","Stable metadata",Some(&workspace))?;
        let parent=lib.create_collection(lib.organization()?.revision,"Source",None)?;
        let subgroup=lib.create_collection(lib.organization()?.revision,"Papers",Some(&parent))?;
        let id=lib.create_with_metadata("Original linked paper",litshop_core::Metadata{
            collections:vec![litshop_core::collection_membership_key(&subgroup)?],..Default::default()
        })?;
        let p=project.link(project.snapshot()?.generation,LiteratureSnapshot::from_manifest(&lib.load(&id)?)?)?;
        private_dir(&project.root().join("schedule"))?;
        let mut store=StudyStore::create(&project.root().join("schedule"),"Test archive","Stable metadata")?;
        let task=store.add_task(crate::study_scheduler::TaskSpec{prompt_config:None, title:"Read paper".into(),prompt:"Study source".into(),dependencies:vec![],parent_id:None})?;
        let schedule=store.snapshot()?;
        drop(store);
        let target=temp.path().join("export.research");
        let expected=export_research(&lib,&project,&target,&||true)?;
        assert_eq!(expected.project_id,p.id);assert!(!expected.excluded.contains(&".env".into()));assert!(expected.limitations.iter().any(|v|v.contains("敏感位置已排除")));assert!(expected.excluded.contains(&"tmp".into()));assert_eq!(expected.linked_literature,[id.clone()]);
        assert!(export_research(&lib,&project,&target,&||true).is_err());
        let read=review_research(&target)?;assert_eq!(read.sha256,expected.sha256);
        let target_lib=temp.path().join("target-lib");let mut other=Library::open(&target_lib)?;
        let destination=temp.path().join("restored");private_dir(&destination)?;
        assert!(restore_research(&mut other,&target,&destination,"invalid",&||true).is_err());
        assert!(!destination.join(&p.id).exists());
        let restored=restore_research(&mut other,&target,&destination,&read.sha256,&||true)?;
        assert_eq!(restored.snapshot()?,p);assert_eq!(restored.root(),destination.join(&p.id));
        assert_eq!(fs::read(restored.workspace().join("code.py"))?,b"print(42)");
        assert!(!restored.workspace().join(".env").exists());assert!(restored.workspace().join("empty").is_dir());
        assert!(restored.workspace().join("tmp").is_dir());assert!(!restored.workspace().join("tmp/ephemeral.txt").exists());
        assert_eq!(fs::read(restored.workspace().join("results/tmp/final.txt"))?,b"keep this result");
        assert_eq!(fs::read(restored.workspace().join(".venv/pyvenv.cfg"))?,b"version=3.13");
        assert!(restored.workspace().join(".venv/lib/empty").is_dir());
        assert_eq!(fs::read(restored.workspace().join("project/node_modules/.bin/tool.cmd"))?,b"script fixture");
        assert_eq!(fs::read(restored.workspace().join("uv.lock"))?,b"lock fixture");
        #[cfg(target_os="linux")]{
            assert_eq!(fs::read_link(restored.workspace().join("project/node_modules/.bin/local-tool"))?,PathBuf::from("../real-tool"));
            assert_eq!(fs::read(restored.workspace().join("project/node_modules/real-tool"))?,b"local dependency");
            assert!(fs::symlink_metadata(restored.workspace().join(".venv/bin/python")).is_err());
            assert!(!restored.workspace().join(".venv/bin/hard").exists());
            let report:serde_json::Value=serde_json::from_slice(&fs::read(restored.root().join(DEPENDENCY_LINK_REPORT))?)?;
            assert_eq!(report["unresolved"].as_array().unwrap().len(),2);
            assert!(!report.to_string().contains("external-python"));
            assert_eq!(fs::read(temp.path().join("external-python"))?,b"external bytes must never be copied");
        }
        assert_eq!(fs::read(workspace.join("tmp/ephemeral.txt"))?,b"temporary");
        assert!(restored.root().join(HISTORY).is_file());assert!(restored.root().join(SCHED).is_file());assert!(!history_retry_pending_at(restored.root()));assert!(retry_history(&restored,&||true).is_err());
        let saved=StudyStore::open(&restored.root().join("schedule"))?.snapshot()?;
        assert_eq!(saved,schedule);assert!(saved.tasks.iter().any(|t|t.id==task));
        assert_eq!(other.load(&id)?.title,"Original linked paper");assert_eq!(other.load(&id)?,lib.load(&id)?);
        assert_eq!(other.collection_path(&subgroup)?,"Source/Papers");
        #[cfg(target_os="linux")]
        assert!(restore_warnings(&restored)?.iter().any(|v|v.contains("依赖链接未恢复")));
        #[cfg(not(target_os="linux"))]
        assert!(restore_warnings(&restored)?.is_empty());
        assert!(restore_research(&mut other,&target,&destination,&read.sha256,&||true).is_err());
        assert_eq!(fs::read(workspace.join("code.py"))?,b"print(42)");
        Ok(())
    }
    #[test]
    fn retry_pending_history_survives_cancel_busy_and_changed_archive()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library=temp.path().join("library");let _lib=Library::open(&library)?;
        let project=StudyProject::create(&temp.path().join("studies"),&library,"Retry history","Recovery")?;
        private_dir(&project.root().join("schedule"))?;
        let store=StudyStore::create(&project.root().join("schedule"),"Retry history","Recovery")?;
        let history=project.root().join(HISTORY);
        crate::archive_history::export_history(&project,&history,&||true)?;
        let hash=digest_copy(&mut open_archive(&history)?,&mut std::io::sink(),MAX_TOTAL,&||true)?.sha256;
        write_history_pending(project.root(),&project.snapshot()?,&hash)?;
        assert!(history_retry_pending_at(project.root()));
        assert!(retry_history(&project,&||false).is_err());
        assert!(retry_history(&project,&||true).is_err()); // live scheduler lease
        assert!(history_retry_pending_at(project.root()));
        drop(store);
        let saved=fs::read(&history)?;
        fs::write(&history,b"tampered")?;
        assert!(retry_history(&project,&||true).is_err());
        assert!(history_retry_pending_at(project.root()));
        fs::write(&history,&saved)?;
        retry_history(&project,&||true)?;
        assert!(!history_retry_pending_at(project.root()));
        assert_eq!(fs::read(&history)?,saved);
        assert!(retry_history(&project,&||true).is_err());
        Ok(())
    }
    #[test]
    fn payload_paths_and_tampered_archive_denied()->Result<()>{
        for path in ["workspace/../x","workspace/.agents/config.json","workspace/.ssh/id_rsa","workspace/credentials.json","workspace/c:\\x","literature/../x.lit","agent-profile.json"]{assert!(valid_payload(path).is_err(),"{path}");}
        assert!(valid_payload("workspace/.agents/skills/test/SKILL.md").is_ok());
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let p=temp.path().join("bad.research");
        let mut z=ZipWriter::new(File::create_new(&p)?);z.start_file("../bad",SimpleFileOptions::default())?;z.write_all(b"evil")?;z.finish()?;
        assert!(review_research(&p).is_err());assert!(!temp.path().join("bad").exists());Ok(())
    }
}
