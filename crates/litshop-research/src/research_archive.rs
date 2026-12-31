//! Portable research ZIP64 envelope. A separate archive, never a workspace
//! synchronization or an implicit grant. All writes are under private staging.
use anyhow::{bail,ensure,Context,Result};
use serde::{Deserialize,Serialize};
use std::{collections::{BTreeMap,BTreeSet},fs::{self,File},io::{Read,Write,Seek,SeekFrom},path::{Path,PathBuf}};
use sha2::{Digest,Sha256};
use uuid::Uuid;
use zip::{ZipArchive,ZipWriter,write::SimpleFileOptions,CompressionMethod};
use litshop_core::Library;
use crate::{study_project::{StudyProject,StudySnapshot,LiteratureSnapshot},study_scheduler::StudyStore,study_workspace::{RelativePath,WorkspaceLease,WorkspaceRights,EntryKind,MAX_LIST_ENTRIES}};

const MAX_ENTRIES:usize=50_000;
const MAX_TOTAL:u64=100*1024*1024*1024;
const MAX_MANIFEST:u64=32*1024*1024;
const STATE:&str="study.json";
const SCHED:&str="schedule/study-scheduler.sqlite3";
const HISTORY:&str="history.sqlite3";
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
fn valid_payload(name:&str)->Result<()>{
    if [STATE,SCHED,HISTORY].contains(&name){return Ok(())}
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

struct Builder<'a>{zip:ZipWriter<File>,manifest:Manifest,bytes:u64,guard:&'a dyn Fn()->bool,progress:&'a mut dyn FnMut(ArchiveProgress)}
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
            let page=lease.list_after(dir,after.as_ref(),MAX_LIST_ENTRIES)?;
            ensure!(page.skipped_unsafe==0,"workspace contains unsafe or unreadable entries");
            let more=page.truncated;
            ensure!(!more||!page.entries.is_empty(),"workspace listing did not advance");
            for e in page.entries {
                if capture{ensure!(self.manifest.items.len()+self.manifest.directories.len()+self.manifest.excluded.len()<MAX_ENTRIES,"too many workspace archive entries");}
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
    if !m.missing_literature.is_empty(){limitations.push(format!("{} 篇关联文献缺少原件，仍保留文献索引以供定位。",m.missing_literature.len()));}
    ArchiveReview{project_id:m.project_id.clone(),name:m.name.clone(),sha256:sha,files:m.items.len() as u64,bytes:m.items.values().map(|r|r.bytes).sum(),
        linked_literature:m.items.keys().filter_map(|n|n.strip_prefix("literature/")?.strip_suffix(".lit").map(str::to_owned)).collect(),
        excluded:m.excluded.clone(),limitations}
}
pub fn export_research(library:&Library,project:&StudyProject,destination:&Path,guard:&dyn Fn()->bool)->Result<ArchiveReview>{
    export_research_with_progress(library,project,destination,guard,&mut |_|{})
}
pub fn export_research_with_progress(library:&Library,project:&StudyProject,destination:&Path,guard:&dyn Fn()->bool,progress:&mut dyn FnMut(ArchiveProgress))->Result<ArchiveReview>{
    ensure!(destination.extension().is_some_and(|e|e=="research"),".research suffix required");
    let parent=plain_dir(destination.parent().context("missing destination")?)?;
    ensure!(![project.root(),project.workspace(),library.root()].iter().any(|p|parent.starts_with(p)),"destination inside source data");
    ensure!(!destination.exists(),"archive already exists");
    let stage=tempfile::tempdir_in(&parent)?;
    let tmp=stage.path().join("package");
    let snapshot=project.snapshot()?;
    let lease=project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
    let scheduler=if project.root().join("schedule").exists(){Some(StudyStore::archive_quiescent(&project.root().join("schedule"))?)}else{None};
    project.with_reviewed_snapshot(&snapshot,||{
        current(guard)?;
        let mut b=Builder{zip:ZipWriter::new(File::create_new(&tmp)?),bytes:0,guard,progress,
            manifest:Manifest{version:1,project_id:snapshot.id.clone(),name:snapshot.name.clone(),generation:snapshot.generation,items:BTreeMap::new(),directories:BTreeSet::new(),excluded:vec![],missing_literature:vec![],limitations:vec!["本机角色与模型配置不迁移；同一文献 UUID 的不同内容拒绝覆盖。".to_owned(),"暂未恢复文献库虚拟分类目录层级；请核对导入后的分类。".to_owned()],results:vec![],result_references:vec![]}};
        b.add(STATE,&mut crate::study_project::archive_metadata(&snapshot)?.as_slice(),MAX_MANIFEST)?;
        if let Some(store)=&scheduler{store.archive_sqlite(|file|b.add(SCHED,file,MAX_TOTAL))?;}
        let history=stage.path().join(HISTORY);
        crate::archive_history::export_history(project,&history,guard)?;
        b.add(HISTORY,&mut File::open(&history)?,MAX_TOTAL)?;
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
        for id in ids {
            current(guard)?;
            let path=library.root().join("units").join(&id);
            if !path.exists(){b.manifest.missing_literature.push(id);continue}
            let package=stage.path().join(format!("{id}.lit"));
            library.export_lit(&id,&package)?;
            b.add(&format!("literature/{id}.lit"),&mut File::open(&package)?,MAX_TOTAL)?;
            fs::remove_file(package)?;
        }
        // Re-read selected sources and layout before publishing the already
        // complete snapshot. Changes cause failure, not partial archives.
        let manifest=serde_json::to_vec(&b.manifest)?;
        ensure!(manifest.len() as u64<=MAX_MANIFEST,"archive metadata too large");
        b.walk(&lease,None,false)?;
        ensure!(!b.manifest.items.keys().any(|p|p.starts_with("workspace/"))&&b.manifest.directories.is_empty(),"workspace files removed during archive");
        let m:Manifest=serde_json::from_slice(&manifest)?;
        b.zip.start_file(MANIFEST,SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
        b.zip.write_all(&manifest)?;b.zip.finish()?.sync_all()?;current(guard)?;
        let (_,review)=inspect(&tmp,None,guard,&mut |_|{})?;
        let sha=review.sha256;
        rename_new(&tmp,destination).context("destination already exists or atomic publication unavailable")?;
        sync_dir(&parent)?;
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
    ensure!(m.version==1&&m.generation>0&&m.name.len()<=4096&&m.items.len()+m.directories.len()<=MAX_ENTRIES,"unsupported research archive");
    ensure!(m.results.len()+m.result_references.len()<=crate::study_project::MAX_REFERENCE_VERSIONS,"result inventory too large");
    for snap in m.results.iter().chain(&m.result_references){snap.validate()?;}
    ensure!(m.items.contains_key(STATE)&&m.items.contains_key(HISTORY),"incomplete research archive");
    ensure!(m.excluded.len()<=MAX_ENTRIES&&m.excluded.iter().all(|p|RelativePath::new(p).is_ok()&&!allow_workspace(p))&&m.missing_literature.iter().all(|s|uuid(s).is_ok())&&m.limitations.len()<=20&&m.limitations.iter().all(|s|s.len()<=2048),"invalid archive metadata");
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
        ensure!(allow_workspace(path)&&folded.insert(dir.to_lowercase()),"invalid or duplicate archive directory");
        if let Some(base)=stage{fs::create_dir_all(base.join(dir))?;}
    }
    for i in 0..z.len(){
        current(guard)?;let mut input=z.by_index(i)?;let name=input.name().to_owned();
        ensure!(folded.insert(name.to_lowercase())&&!input.is_dir()&&input.unix_mode().is_none_or(|v|v&0o170000==0||v&0o170000==0o100000),"unsafe archive member");
        if name==MANIFEST{continue}
        valid_payload(&name)?;let expected=m.items.get(&name).context("undeclared archive member")?;
        ensure!(input.size()==expected.bytes,"archive file size mismatch");
        let actual=if let Some(base)=stage{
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
    let project=StudyProject::archive_bind(&root,library.root())?;
    let s=project.snapshot()?;
    ensure!(s.id==m.project_id&&s.name==m.name&&s.generation==m.generation,"archive project metadata mismatch");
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
    crate::archive_history::preflight_history(&s.id,&target,s.generation,&history,guard)?;
    current(guard)?;
    let mapping=crate::literature_restore::restore_literature_checked_for_project_closure(library,&packages,&expected,&result_ids,&s.id,&referenced_ids(&s),guard)?;
    ensure!(mapping.iter().all(|(a,b)|a==b),"literature identity differs from original study");
    // Retain the original project-scoped history in the recovered root so
    // the only validated copy remains recoverable if device import fails.
    fs::rename(history,root.join(HISTORY))?;
    for d in ["workspace",&m.project_id]{let p=if d=="workspace"{root.join(d)}else{root.clone()};sync_dir(&p)?;}
    current(guard)?;rename_new(&root,&target)?;sync_dir(&base)?;
    let result=StudyProject::open(&target,library.root())?;
    crate::archive_history::restore_history(&result,&target.join(HISTORY),guard)
        .context("研究根已安全恢复。历史索引恢复未完成，原始 history.sqlite3 已保留，可单独重试。")?;
    Ok(result)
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
    fn export_restore_external_workspace_preserves_identity_and_refuses_overwrite()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let source=temp.path().join("source-lib");let mut lib=Library::open(&source)?;
        let workspace=temp.path().join("custom");private_dir(&workspace)?;
        fs::write(workspace.join("code.py"),b"print(42)")?;
        fs::write(workspace.join(".env"),b"SECRET_SHOULD_NOT_BE_EXPORTED")?;
        fs::create_dir(workspace.join("empty"))?;
        let source_studies=temp.path().join("studies");let project=StudyProject::create_with_workspace(&source_studies,&source,"Test archive","Stable metadata",Some(&workspace))?;
        let id=lib.create("Original linked paper")?;
        let p=project.link(project.snapshot()?.generation,LiteratureSnapshot::from_manifest(&lib.load(&id)?)?)?;
        private_dir(&project.root().join("schedule"))?;
        let mut store=StudyStore::create(&project.root().join("schedule"),"Test archive","Stable metadata")?;
        let task=store.add_task(crate::study_scheduler::TaskSpec{title:"Read paper".into(),prompt:"Study source".into(),dependencies:vec![],parent_id:None})?;
        let schedule=store.snapshot()?;
        drop(store);
        let target=temp.path().join("export.research");
        let expected=export_research(&lib,&project,&target,&||true)?;
        assert_eq!(expected.project_id,p.id);assert!(expected.excluded.contains(&".env".into()));assert_eq!(expected.linked_literature,[id.clone()]);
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
        assert!(restored.root().join(HISTORY).is_file());assert!(restored.root().join(SCHED).is_file());
        let saved=StudyStore::open(&restored.root().join("schedule"))?.snapshot()?;
        assert_eq!(saved,schedule);assert!(saved.tasks.iter().any(|t|t.id==task));
        assert_eq!(other.load(&id)?.title,"Original linked paper");assert_eq!(other.load(&id)?,lib.load(&id)?);
        assert!(restore_research(&mut other,&target,&destination,&read.sha256,&||true).is_err());
        assert_eq!(fs::read(workspace.join("code.py"))?,b"print(42)");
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
