//! Trusted local authoring resources and owner-reviewed workspace Markdown.
//! Discovery uses the same confined workspace lease as literature tools; no
//! plugin code runs and no text from a newly discovered file is auto-injected.
use crate::lazy_capabilities::{CapabilityKind, Entry};
use crate::study_workspace::{EntryKind, RelativePath, WorkspaceLease, MAX_LIST_ENTRIES};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path, time::Duration};
use uuid::Uuid;

const MAX_DOC: usize = 12 * 1024;
const MAX_FILES: usize = 48;
const MAX_TOTAL: usize = 64 * 1024;
const MAX_PROMPT: usize = 64 * 1024;
fn digest(text: &str) -> String { format!("{:x}", Sha256::digest(text.as_bytes())) }
#[derive(Clone, Debug, Serialize)]
pub struct Resource {
    pub id: String, pub title: String, pub module: &'static str,
    /// Never an absolute path. None for shipped resources.
    pub source: Option<String>, pub digest: String,
    #[serde(skip)] body: String,
}
impl Resource {
    pub fn content(&self) -> &str { &self.body }
    fn parse(id: String, module: &'static str, source: Option<String>, text: &str) -> Result<Self> {
        ensure!(text.len() <= MAX_DOC && !text.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t')), "invalid extension text");
        let title=text.lines().find_map(|line|line.strip_prefix("# ").map(str::trim)).context("missing extension title")?;
        ensure!(!title.is_empty() && title.chars().count()<=96,"invalid extension title");
        Ok(Self{id,module,source,title:title.to_owned(),digest:digest(text),body:text.to_owned()})
    }
}
pub fn builtins() -> Vec<Resource> {
    [("skills","author-skill",include_str!("../resources/skills/author-skill.md")),
     ("skills","author-workflow",include_str!("../resources/skills/author-workflow.md")),
     ("skills","author-ptc",include_str!("../resources/skills/author-ptc.md")),
     ("workflows","verify-extension",include_str!("../resources/workflows/verify-extension.md")),
     ("workflows","publish-extension",include_str!("../resources/workflows/publish-extension.md"))]
    .into_iter().map(|(m,id,body)| Resource::parse(format!("builtin/{m}/{id}"),m,None,body).expect("invalid packaged extension")).collect()
}
/// Owner-side read-only summary of actual packaged global resources. A
/// missing policy file has the runtime's enabled default. An unreadable,
/// corrupt or replaced policy is an error, not "all enabled". No body,
/// local plugin path, workspace content or task authority is returned.
pub struct GlobalResourceSummary {
    pub id:String,pub name:String,pub module:&'static str,pub selected:bool,
}
pub fn global_builtin_selections(registry:&Path)->Result<Vec<GlobalResourceSummary>>{
    let dir=registry.parent().context("missing device settings")?;
    let path=dir.join("study-extensions.sqlite3");
    crate::agent_chat_catalog::regular(&path)?;
    let exists=path.try_exists()?;
    let policy=if exists{Some(Policy::open_for_load(registry)?)}else{None};
    let project=||->Result<Vec<GlobalResourceSummary>>{
        builtins().into_iter().map(|r|{
            let selected=policy.as_ref().map(|p|p.selected(&r,Scope::Global)).transpose()?.unwrap_or(true);
            Ok(GlobalResourceSummary{id:r.id,name:r.title,module:r.module,selected})
        }).collect()
    };
    let result=if let Some(p)=&policy{let tx=p.db.unchecked_transaction()?;let rows=project()?;tx.commit()?;rows}else{project()?};
    crate::agent_chat_catalog::regular(&path)?;
    ensure!(path.try_exists()?==exists,"global extension settings changed");Ok(result)
}
#[cfg(test)]
#[test]
fn owned_global_builtin_summary_reads_saved_switch_without_creating_policy()->Result<()>{
    let d=tempfile::tempdir()?;let registry=d.path().join("agent-profiles.json");let path=d.path().join("study-extensions.sqlite3");
    let before=global_builtin_selections(&registry)?;
    assert_eq!(before.len(),builtins().len());assert!(before.iter().all(|r|r.selected));assert!(!path.exists());
    let policy=Policy::open(&registry)?;
    let catalog=Catalog{entries:builtins(),..Default::default()};
    let first=&catalog.entries[0];
    policy.set(&catalog,&first.id,Scope::Global,false,&first.digest)?;
    drop(policy);let saved=fs::read(&path)?;
    let projected=global_builtin_selections(&registry)?;
    assert!(!projected.iter().find(|r|r.id==first.id).unwrap().selected);
    assert_eq!(projected.iter().filter(|r|r.selected).count(),projected.len()-1);
    assert_eq!(fs::read(&path)?,saved);
    fs::write(&path,"corrupt policy")?;
    assert!(global_builtin_selections(&registry).is_err());
    assert_eq!(fs::read(&path)?,b"corrupt policy");
    Ok(())
}
fn slug(s:&str)->bool{(1..=64).contains(&s.len())&&s.starts_with(|c:char|c.is_ascii_lowercase())&&s.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'-')}
#[derive(Default,Serialize)]
pub struct Catalog { workspace:Option<Uuid>, pub entries: Vec<Resource>, pub skipped: usize }
/// Device-global settings show the actual packaged capabilities without
/// requiring a selected research project or granting access to local files.
/// Only owner-side Policy::apply can change the global switches.
pub fn global_catalog()->Catalog{Catalog{workspace:None,entries:builtins(),skipped:0}}
pub fn discover(ws:&WorkspaceLease)->Result<Catalog> {
    let mut out=Catalog{workspace:Some(ws.project_id()),entries:builtins(),skipped:0};
    // Look up the exact two directories, without walking unrelated project files.
    let agents=RelativePath::new(".agents")?;
    let ls=match ws.list(Some(&agents),MAX_LIST_ENTRIES) {
        Ok(v)=>v, Err(e) if not_found(&e)=>return Ok(out), Err(_)=>bail!("cannot inspect .agents"),
    };
    ensure!(!ls.truncated,".agents directory exceeds discovery limit");
    let mut total=0;
    for module in ["skills","workflows"] {
        let base=format!(".agents/{module}");
        if !ls.entries.iter().any(|e|e.path==base && e.kind==EntryKind::Directory){continue}
        let rows=ws.list(Some(&RelativePath::new(base)?), MAX_FILES).map_err(|_|anyhow::anyhow!("cannot inspect extension directory"))?;
        ensure!(!rows.truncated,"too many workspace extensions");
        out.skipped+=rows.skipped_unsafe;
        for row in rows.entries {
            let name=row.path.rsplit('/').next().unwrap_or("");
            let (id,path,size)=match (module,row.kind) {
                ("skills",EntryKind::Directory) if slug(name)=>{
                    let path=format!("{}/SKILL.md",row.path);
                    let files=ws.list(Some(&RelativePath::new(&row.path)?),MAX_LIST_ENTRIES).map_err(|_|anyhow::anyhow!("cannot inspect skill directory"))?;
                    let Some(f)=files.entries.iter().find(|f|f.path==path&&f.kind==EntryKind::File) else {out.skipped+=1;continue};
                    (name.to_owned(),path,f.size.unwrap_or(u64::MAX))
                }
                ("workflows",EntryKind::File) if name.strip_suffix(".md").is_some_and(slug)=>
                    (name.trim_end_matches(".md").to_owned(),row.path.clone(),row.size.unwrap_or(u64::MAX)),
                _=>{out.skipped+=1; continue}
            };
            if size==0||size>MAX_DOC as u64 {out.skipped+=1; continue}
            total+=size as usize;
            ensure!(total<=MAX_TOTAL,"workspace extension catalog exceeds byte budget");
            // Review and pin only the content at this relative path. Check
            // size again on the confined read, in case it has just changed.
            let raw=ws.read(&RelativePath::new(&path)?,0,MAX_DOC).map_err(|_|anyhow::anyhow!("workspace document changed or unavailable"))?;
            if raw.total_bytes!=size || raw.bytes.len()!=size as usize {bail!("workspace extension changed during discovery")}
            match std::str::from_utf8(&raw.bytes).ok().and_then(|t|Resource::parse(format!("workspace/{module}/{id}"),module,Some(path),t).ok()) {
                Some(doc)=>out.entries.push(doc),None=>out.skipped+=1,
            }
        }
    }
    out.entries.sort_by(|a,b|a.id.cmp(&b.id)); Ok(out)
}
fn not_found(e:&anyhow::Error)->bool{
    e.chain().any(|e|e.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound))
}
#[derive(Debug,Copy,Clone,PartialEq,Eq)]
pub enum Scope { Global, Workspace(Uuid), Task(Uuid,Uuid) }
impl Scope { fn key(self)->String{match self{Self::Global=>"g".into(),Self::Workspace(w)=>format!("w:{w}"),Self::Task(w,t)=>format!("t:{w}:{t}")}} }
/// Only a trusted host opens this database, adjacent to its saved registry;
/// the project and Agent cannot modify their own policy by changing Markdown.
pub struct Policy { db:Connection }
impl Policy {
    /// Owner-side default only; create the private device config directory on first use.
    pub fn device()->Result<Self>{
        let registry=litshop_plugins::agent_profiles::default_registry_path()?;
        let dir=registry.parent().context("missing device configuration directory")?;
        let mut make=fs::DirBuilder::new();make.recursive(true);
        #[cfg(unix)] {use std::os::unix::fs::DirBuilderExt;make.mode(0o700);}
        make.create(dir)?;
        Self::open(&registry)
    }
    pub fn open(registry:&Path)->Result<Self>{
        let dir=registry.parent().context("missing agent configuration directory")?;
        ensure!(dir.is_absolute()&&fs::symlink_metadata(dir)?.is_dir(),"invalid agent configuration directory");
        let path=dir.join("study-extensions.sqlite3");
        for suffix in ["","-journal","-wal","-shm"]{
            let mut name=path.as_os_str().to_owned();name.push(suffix);
            crate::agent_chat_catalog::regular(Path::new(&name))?;
        }
        let mut options=fs::OpenOptions::new();options.create_new(true).write(true);
        #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt; options.mode(0o600);}
        match options.open(&path){Ok(f)=>f.sync_all()?,Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(e.into())}
        let mut db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.pragma_update(None,"trusted_schema","OFF")?;
        db.pragma_update(None,"synchronous","FULL")?;
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let app:i64=tx.pragma_query_value(None,"application_id",|r|r.get(0))?;
        if app==0 {
            ensure!(tx.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0))?==0,"foreign extension catalog");
            tx.execute_batch("CREATE TABLE selection(scope TEXT NOT NULL,id TEXT NOT NULL,onoff INTEGER NOT NULL,digest TEXT NOT NULL,reviewed TEXT,PRIMARY KEY(scope,id)); PRAGMA application_id=1280525656; PRAGMA user_version=1;")?;
        }else{ensure!(app==1280525656&&tx.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1,"unsupported extension catalog")}
        tx.commit()?;Ok(Self{db})
    }
    /// Existing-only lookup for untrusted load requests: never create, migrate
    /// or repair a missing owner database as a side effect of model activity.
    fn open_for_load(registry:&Path)->Result<Self>{
        let dir=registry.parent().context("missing device settings")?;
        ensure!(dir.is_absolute() && fs::symlink_metadata(dir)?.is_dir(),"invalid settings directory");
        let path=dir.join("study-extensions.sqlite3");
        for suffix in ["","-journal","-wal","-shm"]{
            let mut name=path.as_os_str().to_owned(); name.push(suffix);
            crate::agent_chat_catalog::regular(Path::new(&name))?;
        }
        let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.pragma_update(None,"trusted_schema","OFF")?;
        ensure!(db.pragma_query_value(None,"application_id",|r|r.get::<_,i64>(0))?==1280525656 &&
            db.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0))?==1,"invalid extension database");
        Ok(Self{db})
    }
    /// Caller is a human owner/control surface, never an Agent tool. For
    /// workspace files the explicit fingerprint binds the selected contents.
    pub fn set(&self,catalog:&Catalog,id:&str,scope:Scope,enabled:bool,expected:&str)->Result<()> {
        let r=catalog.entries.iter().find(|r|r.id==id).context("unknown extension")?;
        ensure!(r.digest==expected,"extension revision changed; review again");
        let local=r.source.is_some();
        if let Scope::Workspace(w)|Scope::Task(w,_)=scope{ensure!(Some(w)==catalog.workspace,"resource catalog belongs to a different workspace");}

        ensure!(!local||scope!=Scope::Global,"workspace resource cannot be published globally");
        let content=(local&&enabled&&matches!(scope,Scope::Workspace(_))).then_some(r.content());
        self.db.execute("INSERT INTO selection(scope,id,onoff,digest,reviewed) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(scope,id) DO UPDATE SET onoff=excluded.onoff,digest=excluded.digest,reviewed=excluded.reviewed",params![scope.key(),r.id,enabled,expected,content])?;
        Ok(())
    }
    pub fn selected(&self,r:&Resource,scope:Scope)->Result<bool>{
        let selection=self.switch(&r.id,scope)?;
        Ok(match scope {
            Scope::Global if r.source.is_some()=>false,
            Scope::Workspace(_) if r.source.is_some()=>selection.is_some_and(|(on,v)|on&&v==r.digest),
            _=>selection.is_none_or(|(on,v)|on&&(r.source.is_none()||v==r.digest)),
        })
    }
    /// All changes in one owner Apply. Reject stale displayed selections,
    /// changed document content and cross-workspace candidate substitution.
    pub fn apply(&mut self,catalog:&Catalog,changes:&[(Scope,String,String,bool,bool)])->Result<()>{
        ensure!(changes.len()<=256,"too many extension changes");
        let tx=self.db.unchecked_transaction()?;
        for (scope,id,sha,old,new) in changes{
            let r=catalog.entries.iter().find(|r|&r.id==id).context("extension removed")?;
            ensure!(r.digest==*sha&&self.selected(r,*scope)?==*old,"extension selection changed; reopen");
            self.set(catalog,id,*scope,*new,sha)?;
        }
        tx.commit()?;Ok(())
    }
    pub fn apply_for_project(&mut self,project:&crate::study_project::StudyProject,expected:&crate::study_project::StudySnapshot,catalog:&Catalog,edits:&[(Scope,String,String,bool,bool)])->Result<()>{
        ensure!(catalog.workspace==Some(Uuid::parse_str(&expected.id)?),"workspace selection no longer matches this study");
        project.try_with_reviewed_snapshot(expected,||self.apply(catalog,edits))
    }
    fn switch(&self,id:&str,scope:Scope)->Result<Option<(bool,String)>> {
        Ok(self.db.query_row("SELECT onoff,digest FROM selection WHERE scope=? AND id=?",params![scope.key(),id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }
    pub fn enabled(&self,r:&Resource,workspace:Uuid,task:Option<Uuid>)->Result<bool>{
        self.enabled_revision(&r.id,&r.digest,r.source.is_some(),workspace,task)
    }
    fn enabled_revision(&self,id:&str,revision:&str,local:bool,workspace:Uuid,task:Option<Uuid>)->Result<bool>{
        let workspace_choice=self.switch(id,Scope::Workspace(workspace))?;
        let global=self.switch(id,Scope::Global)?.is_none_or(|(on,_)|on);
        let project=if local{workspace_choice.is_some_and(|(on,v)|on&&v==revision)}else{workspace_choice.is_none_or(|(on,_)|on)};
        let task=match task{Some(t)=>self.switch(id,Scope::Task(workspace,t))?.is_none_or(|(on,v)|on&&(!local||v==revision)),None=>true};
        Ok(global&&project&&task)
    }
    /// On a real new session, never resurrect removed or edited local files.
    /// A running session keeps its existing immutable snapshot until an
    /// authorized handoff. No file is read when no workspace material is enabled.
    pub fn for_launch(registry:&Path,project:&crate::study_project::StudyProject,workspace:Uuid,task:Option<Uuid>)->Result<FrozenExtensions>{
        let mut policy=Self::open(registry)?;
        let has_local:bool=policy.db.query_row("SELECT EXISTS(SELECT 1 FROM selection WHERE scope=? AND reviewed IS NOT NULL AND onoff=1)",[Scope::Workspace(workspace).key()],|r|r.get(0))?;
        let current=if has_local{
            let lease=project.review_workspace()?.approve(true,crate::study_workspace::WorkspaceRights::READ_ONLY)?;
            ensure!(workspace==lease.project_id(),"workspace binding changed");
            discover(&lease)?.entries.into_iter().filter(|r|r.source.is_some()).map(|r|(r.id,r.digest)).collect::<BTreeMap<_,_>>()
        }else{BTreeMap::new()};
        let mut snapshot=policy.freeze_matching(workspace,task,Some(&current))?;
        snapshot.binding=Some(LaunchBinding{registry:registry.to_owned(),project:project.clone(),workspace,task});
        Ok(snapshot)
    }
    /// Returns one immutable snapshot assembled from packaged authoring text
    /// and *pinned reviewed copies*. Does not read the research filesystem.
    /// Editing a workspace file only creates a candidate revision.
    pub fn freeze(&mut self,workspace:Uuid,task:Option<Uuid>)->Result<FrozenExtensions>{
        self.freeze_matching(workspace,task,None)
    }
    fn freeze_matching(&mut self,workspace:Uuid,task:Option<Uuid>,current:Option<&BTreeMap<String,String>>)->Result<FrozenExtensions>{
        let tx=self.db.unchecked_transaction()?;
        let mut docs=builtins();
        {
            let mut stmt=self.db.prepare("SELECT id,digest,reviewed FROM selection WHERE scope=? AND onoff=1 AND reviewed IS NOT NULL ORDER BY id LIMIT 49")?;
            let mut rows=stmt.query([Scope::Workspace(workspace).key()])?;
            let mut n=0;
            while let Some(row)=rows.next()?{
                n+=1; ensure!(n<=MAX_FILES,"too many enabled extensions");
                let id:String=row.get(0)?;
                let mut parts=id.split('/');ensure!(parts.next()==Some("workspace"),"invalid stored resource");
                let module=match parts.next(){Some("skills")=>"skills",Some("workflows")=>"workflows",_=>bail!("invalid resource class")};
                ensure!(parts.next().is_some_and(slug)&&parts.next().is_none(),"invalid stored resource id");
                let text:String=row.get(2)?;
                let r=Resource::parse(id,module,Some(String::new()),&text)?;
                ensure!(r.digest==row.get::<_,String>(1)?,"corrupt reviewed extension");
                if current.is_none_or(|map|map.get(&r.id)==Some(&r.digest)){docs.push(r);}
            }
        }
        let mut revisions=BTreeMap::new();
        let mut resources=BTreeMap::new();
        let mut groups:BTreeMap<&str,Vec<String>>=BTreeMap::new();
        for r in docs{
            if !self.enabled(&r,workspace,task)?{ continue }
            let kind=if r.module=="skills"{CapabilityKind::Skill}else{CapabilityKind::Workflow};
            // Older workspace Markdown has only a title. Never substitute a paragraph
            // of instructions, paths, configuration or an excerpt of the full body.
            let description=r.body.lines().skip_while(|line|!line.starts_with("# ")).nth(1)
                .and_then(|line|line.strip_prefix("Description: ")).unwrap_or(&r.title);
            let entry=Entry::new(kind,&r.id,description,&r.digest)?;
            let public=entry.public();
            groups.entry(r.module).or_default().push(format!("[{}] {}",public.name,serde_json::to_string(public.description)?));
            revisions.insert(r.id.clone(),r.digest);
            resources.insert(r.id,(entry,r.body));
        }
        let mut text=String::new();
        for (heading,rows) in groups{
            text.push_str(&format!("\n\n{}:\n{}\n",heading,rows.join("\n")));
        }
        ensure!(text.len()<=MAX_PROMPT,"selected extension catalog exceeds prompt budget");
        let sha256=digest(&serde_json::to_string(&(&text,&revisions))?);
        tx.commit()?;
        Ok(FrozenExtensions{sha256,revisions,text,resources,binding:None})
    }
}
#[derive(Clone)]
struct LaunchBinding{ registry:std::path::PathBuf, project:crate::study_project::StudyProject, workspace:Uuid, task:Option<Uuid> }
#[derive(Clone,Serialize)]
pub struct FrozenExtensions{
    pub sha256:String,pub revisions:BTreeMap<String,String>,pub text:String,
    #[serde(skip)]resources:BTreeMap<String,(Entry,String)>,
    #[serde(skip)]binding:Option<LaunchBinding>
}
impl std::fmt::Debug for FrozenExtensions {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.debug_struct("FrozenExtensions").field("sha256",&self.sha256)
            .field("entries",&self.revisions.len()).finish()
    }
}
impl FrozenExtensions {
    pub fn entries(&self)->Vec<Entry>{self.resources.values().map(|(e,_)|e.clone()).collect()}
    fn pinned_body(&self,name:&str,revision:&str)->Result<&str>{
        self.resources.get(name).filter(|(e,_)|e.revision()==revision).map(|(_,s)|s.as_str()).context("extension unavailable")
    }
    /// The immutable catalog never rewrites a prompt. Before serving the body,
    /// independently check the live project, the effective three scopes, and the
    /// exact source revision. A removed/edited document cannot be reopened.
    pub fn load_body(&self,name:&str,revision:&str)->Result<&str>{
        let body=self.pinned_body(name,revision)?;
        let check=||->Result<()>{
            let binding=self.binding.as_ref().context("no live project binding")?;
            binding.project.revalidate()?;
            let local=name.starts_with("workspace/");
            if local{
                let (_,module,slug)=name.split_once('/').and_then(|(a,b)|b.split_once('/').map(|(m,s)|(a,m,s))).context("invalid document name")?;
                let path=match module{"skills"=>format!(".agents/skills/{slug}/SKILL.md"),"workflows"=>format!(".agents/workflows/{slug}.md"),_=>bail!("unknown document kind")};
                let lease=binding.project.review_workspace()?.approve(true,crate::study_workspace::WorkspaceRights::READ_ONLY)?;
                ensure!(lease.project_id()==binding.workspace,"workspace changed");
                let read=lease.read(&RelativePath::new(&path)?,0,MAX_DOC)?;
                ensure!(read.total_bytes==body.len() as u64 && read.bytes.as_slice()==body.as_bytes(),"revision changed");
            }
            let db=Policy::open_for_load(&binding.registry)?;
            let tx=db.db.unchecked_transaction()?;
            ensure!(db.enabled_revision(name,revision,local,binding.workspace,binding.task)?,"selection changed");
            tx.commit()?;
            Ok(())
        };
        check().map_err(|_|anyhow::anyhow!("extension unavailable"))?;
        Ok(body)
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests {
 use super::*;
 use crate::study_workspace::{WorkspaceRootReview,WorkspaceRights};
 use std::os::unix::fs::{symlink,DirBuilderExt};
 fn private(path:&Path){fs::DirBuilder::new().mode(0o700).create(path).unwrap();}
 #[test]
 fn owner_global_catalog_toggles_same_runtime_policy_without_workspace()->Result<()>{
    let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
    let registry=temp.path().join("agent-profiles.json");
    let catalog=global_catalog();
    assert!(catalog.entries.iter().all(|r|r.source.is_none()));
    let item=catalog.entries.iter().find(|r|r.module=="skills").unwrap();
    let mut policy=Policy::open(&registry)?;
    assert!(policy.selected(item,Scope::Global)?);
    let edit=(Scope::Global,item.id.clone(),item.digest.clone(),true,false);
    policy.apply(&catalog,&[edit.clone()])?;
    assert!(!policy.selected(item,Scope::Global)?);
    assert!(policy.apply(&catalog,&[edit]).is_err());
    assert!(!policy.freeze(Uuid::new_v4(),None)?.revisions.contains_key(&item.id));
    drop(policy);
    assert!(!Policy::open(&registry)?.selected(item,Scope::Global)?);
    Ok(())
 }
 #[test]
 fn catalog_and_new_session_snapshot_apply_only_reviewed_content()->Result<()>{
    let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
    let ws=temp.path().join("research");private(&ws);
    let library=temp.path().join("library");private(&library);
    let registry=temp.path().join("agent-profiles.json");
    let w=Uuid::new_v4();let t=Uuid::new_v4();
    let lease=WorkspaceRootReview::new(w,&ws,&library)?.approve(true,WorkspaceRights::READ_ONLY)?;
    assert_eq!(discover(&lease)?.entries.len(),5);
    let mut policy=Policy::open(&registry)?;
    let initial=policy.freeze(w,Some(t))?;
    assert_eq!(initial.revisions.len(),5);
    let skills=ws.join(".agents/skills");let workflows=ws.join(".agents/workflows");
    fs::create_dir_all(skills.join("paper-check"))?;fs::create_dir_all(&workflows)?;
    let file=skills.join("paper-check/SKILL.md");fs::write(&file,"# Paper check\nReviewed v1")?;
    fs::write(workflows.join("draft.md"),"# Draft\nUse two checks")?;
    fs::write(workflows.join("invalid.md"),"no title")?;
    fs::write(workflows.join("big.md"),vec![b'!';MAX_DOC+1])?;
    symlink(&registry,workflows.join("linked.md"))?;
    let catalog=discover(&lease)?;
    assert_eq!(catalog.entries.len(),7);assert!(catalog.skipped>=3);
    assert!(!serde_json::to_string(&catalog)?.contains(temp.path().to_str().unwrap()));
    let d=catalog.entries.iter().find(|r|r.id=="workspace/skills/paper-check").unwrap();
    assert!(!policy.enabled(d,w,Some(t))?);
    assert!(policy.set(&catalog,&d.id,Scope::Workspace(Uuid::new_v4()),true,&d.digest).is_err());
    assert!(policy.set(&catalog,&d.id,Scope::Workspace(w),true,"stale").is_err());
    policy.set(&catalog,&d.id,Scope::Workspace(w),true,&d.digest)?;
    let active=policy.freeze(w,Some(t))?;
    assert!(!active.text.contains("Reviewed v1"));assert!(active.text.contains("Paper check"));assert!(active.pinned_body(&d.id,&d.digest)?.contains("Reviewed v1"));assert!(active.pinned_body(&d.id,"stale").is_err());assert!(!serde_json::to_string(&active)?.contains("Reviewed v1"));assert!(!active.text.contains("Use two checks"));
    fs::write(&file,"# Paper check\nUnreviewed v2")?;
    let candidate=discover(&lease)?;
    let next=candidate.entries.iter().find(|r|r.id==d.id).unwrap();
    assert!(!policy.enabled(next,w,Some(t))?);
    let graph=candidate.entries.iter().map(|r|(r.id.clone(),r.digest.clone())).collect::<BTreeMap<_,_>>();
    assert!(!policy.freeze_matching(w,Some(t),Some(&graph))?.revisions.contains_key(&d.id));
    assert_eq!(policy.freeze(w,Some(t))?.sha256,active.sha256);
    policy.set(&candidate,&next.id,Scope::Workspace(w),true,&next.digest)?;
    assert!(!active.text.contains("Unreviewed v2"));
    let refreshed=policy.freeze(w,Some(t))?;assert!(refreshed.pinned_body(&next.id,&next.digest)?.contains("Unreviewed v2"));assert_ne!(refreshed.sha256,active.sha256);
    policy.set(&candidate,&next.id,Scope::Task(w,t),false,&next.digest)?;
    assert!(policy.freeze(w,Some(t))?.pinned_body(&next.id,&next.digest).is_err());
    assert!(policy.freeze(w,None)?.pinned_body(&next.id,&next.digest)?.contains("Unreviewed v2"));
    assert!(policy.freeze(Uuid::new_v4(),None)?.pinned_body(&next.id,&next.digest).is_err());
    let b=catalog.entries.iter().find(|r|r.id=="builtin/skills/author-ptc").unwrap();
    policy.set(&catalog,&b.id,Scope::Global,false,&b.digest)?;
    policy.set(&catalog,&b.id,Scope::Task(w,t),true,&b.digest)?;
    assert!(!policy.freeze(w,Some(t))?.revisions.contains_key(&b.id));
    drop(policy);
    assert!(!Policy::open(&registry)?.freeze(w,Some(t))?.revisions.contains_key(&b.id));
    Ok(())
 }
 #[test]
 fn new_session_rechecks_workspace_revision_and_skips_removed_documents()->Result<()>{
    let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
    let library=temp.path().join("library");private(&library);
    let project=crate::study_project::StudyProject::create(&temp.path().join("studies"),&library,"Example","")?;
    let w=Uuid::parse_str(&project.snapshot()?.id)?;
    let folder=project.workspace().join(".agents/workflows");
    fs::create_dir_all(&folder)?;let f=folder.join("validate.md");fs::write(&f,"# Validate\nfirst")?;
    let registry=temp.path().join("agent-profiles.json");
    let lease=project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
    let catalog=discover(&lease)?;let d=catalog.entries.iter().find(|r|r.id=="workspace/workflows/validate").unwrap();
    let mut policy=Policy::open(&registry)?;
    let wrong=(Scope::Workspace(w),d.id.clone(),"stale".into(),false,true);
    let ok=(Scope::Workspace(w),d.id.clone(),d.digest.clone(),false,true);
    assert!(policy.apply_for_project(&project,&project.snapshot()?,&catalog,&[ok.clone(),wrong]).is_err());
    assert!(!policy.selected(d,Scope::Workspace(w))?);
    policy.apply_for_project(&project,&project.snapshot()?,&catalog,&[ok])?;
    drop(lease);
    let first=Policy::for_launch(&registry,&project,w,None)?;
    assert!(first.revisions.contains_key(&d.id));
    assert!(first.load_body(&d.id,&d.digest)?.contains("first"));
    policy.set(&catalog,&d.id,Scope::Workspace(w),false,&d.digest)?;
    assert!(first.load_body(&d.id,&d.digest).is_err());
    policy.set(&catalog,&d.id,Scope::Workspace(w),true,&d.digest)?;
    fs::write(&f,"# Validate\nreplacement")?;assert!(first.load_body(&d.id,&d.digest).is_err());
    assert!(!Policy::for_launch(&registry,&project,w,None)?.revisions.contains_key(&d.id));
    fs::remove_file(&f)?;
    assert!(!Policy::for_launch(&registry,&project,w,None)?.revisions.contains_key(&d.id));
    let builtin="builtin/skills/author-ptc";
    assert!(first.load_body(builtin,&first.revisions[builtin]).is_ok());
    drop(policy);
    let db_path=temp.path().join("study-extensions.sqlite3");
    fs::rename(&db_path,temp.path().join("offline.sqlite3"))?;
    assert!(first.load_body(builtin,&first.revisions[builtin]).is_err());assert!(!db_path.exists());
    assert!(first.load_body(&d.id,&d.digest).is_err());assert!(!first.text.contains("first"));assert!(first.pinned_body(&d.id,&d.digest)?.contains("first"));
    Ok(())
 }

}
