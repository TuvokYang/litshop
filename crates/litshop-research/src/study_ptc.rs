//! Owner-reviewed, declarative, bounded workspace tools. No process, script engine,
//! filesystem primitive, loop or network client exists inside a recipe.
use crate::{study_project::StudyProject,study_workspace::{RelativePath, WorkspaceRights, EntryKind}};
use anyhow::{ensure, Context, Result};
use litshop_plugins::ptc_wire::{decode_manifest,identifier,is_name,validate_args};
use serde::Deserialize;
use serde_json::{json,Map,Value};
use std::collections::{BTreeMap,BTreeSet};

const DIR:&str=".agents/tools";
const MAX_FILES:usize=16;
// The same directory can contain declarative files and executable package
// directories. A package is not a recipe, but discovery remains bounded.
pub(crate) const MAX_TOOL_DIRECTORY_ENTRIES:usize=64;
const MAX_STEPS:usize=8;
const BYTES:usize=65536;
/// Intentionally explicit local read-only subset. Never resolve call targets from input.
const CALLS:&[&str]=&["get_study_project","list_study_references","get_study_reference",
    "get_item","search_library","get_citation_metadata","list_item_children",
    "get_verified_excerpt","get_study_task","list_study_tasks"];

#[derive(Clone,Deserialize,serde::Serialize)]
#[serde(untagged,deny_unknown_fields)]
enum Expr {
    Literal { literal: Value },
    Reference { #[serde(rename="ref")] source:String, pointer:String },
}
impl Expr {
    fn check(&self, names:&BTreeSet<String>)->Result<()>{
        match self {
            Self::Literal{literal}=>ensure!(serde_json::to_vec(literal)?.len()<=4096,"literal too large"),
            Self::Reference{source,pointer}=>ensure!(names.contains(source)&&pointer.len()<=256
                && (pointer.is_empty()||pointer.starts_with('/'))
                && pointer.split('~').skip(1).all(|p|p.starts_with(['0','1'])), "invalid PTC reference"),
        }
        Ok(())
    }
    fn value<'a>(&'a self,env:&'a BTreeMap<String,Value>)->Result<&'a Value>{
        match self{Self::Literal{literal}=>Ok(literal),Self::Reference{source,pointer}=>env.get(source)
            .and_then(|v|v.pointer(pointer)).context("PTC reference not present")}
    }
}

#[derive(Clone,Deserialize,serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    bind:String, call:String, args:BTreeMap<String,Expr>,
    #[serde(default)] when:Option<Expr>,
}
#[derive(Clone,Deserialize,serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    version:u8,name:String,description:String,inputs:Vec<String>,steps:Vec<Step>,result:Expr,
}
impl Recipe {
    fn parse(bytes:&[u8],file_stem:&str)->Result<Self>{
        let x:Self=serde_json::from_value(decode_manifest(bytes)?)?;
        ensure!(x.version==1 && x.name==file_stem && is_name(&x.name),"unsupported PTC version or identity");
        ensure!(!x.description.trim().is_empty()&&x.description.len()<=512&&!x.description.chars().any(char::is_control),"invalid PTC description");
        ensure!(x.inputs.len()<=12&&x.inputs.iter().all(|s|identifier(s))&&x.inputs.iter().collect::<BTreeSet<_>>().len()==x.inputs.len(),"invalid PTC inputs");
        ensure!((1..=MAX_STEPS).contains(&x.steps.len()),"invalid number of PTC steps");
        let mut env=BTreeSet::from(["input".into()]);
        for s in &x.steps{
            ensure!(identifier(&s.bind)&&CALLS.contains(&s.call.as_str())&&!env.contains(&s.bind)&&s.args.len()<=12,"invalid PTC step");
            for(k,v) in &s.args{ensure!(identifier(k),"invalid PTC argument");v.check(&env)?;}
            if let Some(c)=&s.when { c.check(&env)?; } env.insert(s.bind.clone());
        }
        x.result.check(&env)?;Ok(x)
    }
    fn run(&self,input:&Value,mut dispatch:impl FnMut(&str,&Value)->Result<Value>)->Result<Value>{
        validate_args(input)?;
        let args=input.as_object().unwrap();
        ensure!(args.len()==self.inputs.len()&&self.inputs.iter().all(|k|args.contains_key(k)),"PTC input schema mismatch");
        let mut env=BTreeMap::from([("input".into(),input.clone())]);
        let mut budget=0;
        for s in &self.steps{
            if let Some(c)=&s.when { if !c.value(&env)?.as_bool().context("PTC condition is not boolean")? {
                env.insert(s.bind.clone(),Value::Null); continue;
            }}
            let mut args=Map::new();let mut bytes=0;
            for(k,v) in &s.args{let v=v.value(&env)?;bytes+=serde_json::to_vec(v)?.len()+k.len()+4;
                ensure!(bytes<=8192,"PTC child argument budget exceeded");args.insert(k.clone(),v.clone());}
            let output=dispatch(&s.call,&Value::Object(args))?;
            let size=serde_json::to_vec(&output)?.len();budget+=size;
            ensure!(size<=BYTES&&budget<=BYTES*2,"PTC result budget exceeded");
            env.insert(s.bind.clone(),output);
        }
        let data=self.result.value(&env)?;
        ensure!(serde_json::to_vec(data)?.len()<=BYTES,"PTC result budget exceeded");
        Ok(json!({"data_is_untrusted":true,"data":data}))
    }
    fn definition(&self)->Value{
        let props:Map<String,Value>=self.inputs.iter().map(|i|(i.clone(),json!({"type":"string","maxLength":4096}))).collect();
        json!({"name":self.name,"description":self.description,"inputSchema":{"type":"object","additionalProperties":false,"properties":props,"required":self.inputs}})
    }
}
#[derive(Clone)]
struct Entry { recipe:Recipe, digest:String, definition:Value, source:Vec<u8> }
/// Actual project & library witnesses and generation reviewed (never supplied by model).
pub struct PtcReview { project:StudyProject,generation:u64,entries:BTreeMap<String,Entry> }
impl PtcReview {
    pub fn discover(project:&StudyProject)->Result<Self>{
        let generation=project.snapshot()?.generation;
        let mut result=Self{project:project.clone(),generation,entries:BTreeMap::new()};
        let ws=project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
        // Only the owner initiates this discovery; no workspace lease escapes to a tool.
        // Probe specific directory, including real case, rather than scanning project data.
        let checked=|path:&str|->Result<bool>{
            let meta=std::fs::symlink_metadata(project.workspace().join(path));
            match meta {Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),
                Err(e)=>Err(e.into()),Ok(m)=>{ensure!(m.is_dir()&&!m.is_symlink(),"invalid PTC directory");Ok(true)}}
        };
        if checked(".agents")? && checked(DIR)?{
            let ls=ws.list(Some(&RelativePath::new(DIR)?),MAX_TOOL_DIRECTORY_ENTRIES)?;
            ensure!(!ls.truncated&&ls.skipped_unsafe==0&&ls.entries.len()<=MAX_TOOL_DIRECTORY_ENTRIES,"invalid or oversized PTC directory");
            for entry in ls.entries{
                let Some(stem)=entry.path.strip_prefix(".agents/tools/").and_then(|s|s.strip_suffix(".json")) else {continue};
                ensure!(result.entries.len()<MAX_FILES,"too many declarative PTC recipes");
                ensure!(matches!(entry.kind,EntryKind::File)&&entry.size.is_some_and(|n|n<=32768)&&is_name(stem),"invalid PTC file");
                let read=ws.read(&RelativePath::new(&entry.path)?,0,32768)?;
                ensure!(read.bytes.len() as u64==read.total_bytes,"truncated PTC manifest");
                let recipe=Recipe::parse(&read.bytes,stem)?;
                let definition=recipe.definition();
                ensure!(result.entries.insert(stem.into(),Entry{recipe,definition,digest:read.sha256,source:read.bytes}).is_none(),"duplicate PTC name");
            }
        }
        project.revalidate()?;ensure!(project.snapshot()?.generation==generation,"project changed during discovery");Ok(result)
    }
    /// Review the complete dataflow as inert JSON, not just the advertised text.
    pub fn descriptors(&self)->Vec<Value>{self.entries.values().map(|e|json!({
        "name":e.recipe.name,"sha256":e.digest,"definition":e.definition,"manifest":e.recipe
    })).collect()}
    pub fn approve(self, selected:&BTreeMap<String,String>)->Result<PtcSnapshot>{
        self.project.revalidate()?;
        ensure!(self.project.snapshot()?.generation==self.generation&&!selected.is_empty()&&selected.len()<=MAX_FILES,"empty or stale PTC approval");
        let mut entries=vec![];
        for (name,digest) in selected{
            let e=self.entries.get(name).filter(|e|e.digest==*digest).context("unreviewed PTC identity or digest")?;
            entries.push(e.clone());
        }
        Ok(PtcSnapshot{entries,project:self.project,generation:self.generation})
    }
}
/// Pinned bytes. A later scan creates a distinct snapshot; it cannot mutate a live session.
pub struct PtcSnapshot { entries:Vec<Entry>,pub(crate) project:StudyProject,pub(crate) generation:u64 }
impl PtcSnapshot {
    // The original owner-reviewed bytes, not reserialized JSON or a new
    // file read. The caller must recheck the live held source before use.
    pub(crate) fn registration_source(&self,name:&str)->Result<(&str,&[u8])>{
        let entry=self.entries.iter().find(|e|e.recipe.name==name).context("Reviewed PTC recipe unavailable")?;
        Ok((&entry.digest,&entry.source))
    }
    pub fn definitions(&self)->impl Iterator<Item=&Value>{self.entries.iter().map(|e|&e.definition)}
    /// Host-only exact immutable recipe disclosure. Never add this manifest
    /// to the model's capability directory or accept it as a grant by itself.
    pub(crate) fn descriptors(&self)->Vec<Value>{self.entries.iter().map(|e|json!({
        "name":e.recipe.name,"sha256":e.digest,"definition":e.definition,"manifest":e.recipe
    })).collect()}
    /// Select only recipes whose complete concrete local-read dependency
    /// set is included in the exact already reviewed task grant. The
    /// original recipe parser has already rejected scripts, network,
    /// writes, recursion and dynamic names.
    pub(crate) fn retain_reviewed_dependencies(mut self,available:&BTreeSet<String>)->Option<Self>{
        self.entries.retain(|e|e.recipe.steps.iter().all(|step|available.contains(&step.call)));
        (!self.entries.is_empty()).then_some(self)
    }
    /// Private exact implementation witnesses. Do not put recipe hashes in
    /// the model-facing tool definition or extension directory.
    pub(crate) fn preload_revisions(&self)->BTreeMap<String,String>{
        self.entries.iter().map(|e|(e.recipe.name.clone(),e.digest.clone())).collect()
    }
    /// A fresh context may restore a frequently used recipe only if the
    /// already-held workspace read boundary can verify the exact source.
    /// The old actor still runs its original immutable recipe snapshot.
    pub(crate) fn preload_source_current(&self,name:&str,digest:&str,workspace:&crate::study_workspace_tools::StudyWorkspaceToolLease)->bool{
        if !self.entries.iter().any(|e|e.recipe.name==name&&e.digest==digest){return false}
        workspace.verify_reviewed_recipe_source(&self.project,self.generation,name,digest).is_ok()
    }
    pub(crate) fn dependencies(&self)->impl Iterator<Item=&str>{self.entries.iter().flat_map(|e|e.recipe.steps.iter().map(|s|s.call.as_str()))}
    pub(crate) fn run(&self,name:&str,input:&Value,dispatch:impl FnMut(&str,&Value)->Result<Value>)->Result<Value>{
        self.entries.iter().find(|e|e.recipe.name==name).context("PTC tool not registered")?.recipe.run(input,dispatch)
    }
}

/// Saving an inert declarative recipe uses exactly the existing parser;
/// this is not code compilation, execution, tool activation or permission.
/// Check individual fields before serialization, not only quoted JSON.
pub(crate) fn check_registry_source(name:&str,source:&[u8],guard:&litshop_plugins::execution_result_guard::ResultGuard)->Result<()>{
    use crate::prompt_framework::portable_text_has_local_path;
    fn portable(text:&str,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Result<()>{
        ensure!(!portable_text_has_local_path(text),"PTC registration contains a local path");
        guard.check_bytes(text.as_bytes())?;Ok(())
    }
    fn value(v:&Value,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Result<()>{
        match v{
            Value::String(s)=>portable(s,guard)?,
            Value::Array(a)=>for item in a{value(item,guard)?;},
            Value::Object(o)=>for(k,v)in o{portable(k,guard)?;value(v,guard)?;},
            _=>{},
        }Ok(())
    }
    fn expr(e:&Expr,guard:&litshop_plugins::execution_result_guard::ResultGuard)->Result<()>{
        match e{Expr::Literal{literal}=>value(literal,guard)?,
            // JSON-pointer syntax is not a filesystem path; still run the
            // real result guard on its complete text.
            Expr::Reference{source,pointer}=>{guard.check_bytes(source.as_bytes())?;guard.check_bytes(pointer.as_bytes())?;}}
        Ok(())
    }
    guard.check_bytes(source)?;
    let recipe=Recipe::parse(source,name)?;
    portable(&recipe.description,guard)?;
    for step in &recipe.steps{
        for e in step.args.values(){expr(e,guard)?;}
        if let Some(e)=&step.when{expr(e,guard)?;}
    }
    expr(&recipe.result,guard)
}

#[cfg(all(test, any(target_os="linux",windows)))]
mod tests {
    use super::*;
    use crate::{study_tools::StudyToolReview,ResearchSessionLease};
    use litshop_core::Library;
    use std::fs;
    fn source()->Value{json!({"version":1,"name":"ptc_project_brief","description":"Project title","inputs":[],"steps":[{"bind":"p","call":"get_study_project","args":{}},{"bind":"q","when":{"ref":"p","pointer":"/data_is_untrusted"},"call":"get_study_project","args":{}}],"result":{"ref":"q","pointer":"/name"}})}
    fn setup()->Result<(tempfile::TempDir,StudyProject)>{
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;let lib=t.path().join("lib");Library::open(&lib)?;
        let p=StudyProject::create(&t.path().join("projects"),&lib,"Study literature","")?;
        fs::create_dir_all(p.workspace().join(DIR))?;
        fs::write(p.workspace().join(DIR).join("ptc_project_brief.json"),serde_json::to_vec(&source())?)?;
        Ok((t,p))
    }
    fn session(p:&StudyProject,name:&str)->Result<ResearchSessionLease>{
        ResearchSessionLease::new(None,Some(StudyToolReview::prepare(p,"test",&BTreeSet::from([name.to_owned()]))?.approve(true)?))
    }
    fn recipe_hashes(r:&PtcReview)->BTreeMap<String,String>{
        r.entries.iter().map(|(k,v)|(k.clone(),v.digest.clone())).collect()
    }
    #[test]
    fn real_project_dispatch_same_under_reviewed_native_and_xml_after_file_change()->Result<()>{
        let (_t,p)=setup()?;let r=PtcReview::discover(&p)?;let selected=recipe_hashes(&r);let s=session(&p,"get_study_project")?.with_ptc_tools(r.approve(&selected)?)?;
        assert_eq!(s.tool_registrations()?.last().unwrap().name,"ptc_project_brief");
        let name="ptc_project_brief";let xml=format!("<tool_call name=\"{name}\" id=\"q\"><arguments>{{}}</arguments></tool_call>");
        let names=s.tool_names().iter().map(String::as_str).collect::<Vec<_>>();
        let frame=litshop_plugins::research_xml::parse_tool_call(&xml,&names)?.unwrap();
        assert!(litshop_plugins::research_xml::parse_tool_call(&xml,&["get_study_project"]).is_err());
        let mut changed=source();changed["result"]=json!({"literal":"unapproved"});fs::write(p.workspace().join(DIR).join("ptc_project_brief.json"),serde_json::to_vec(&changed)?)?;
        assert!(PtcReview::discover(&p)?.approve(&selected).is_err());
        let native=s.call_tool(name,&json!({}))?;
        let from_xml=s.call_tool_guarded(&frame.name,&frame.arguments,&||true)?;
        assert_eq!(native,from_xml);assert_eq!(native["data"],"Study literature");
        assert!(litshop_plugins::research_xml::encode_tool_result(&frame,&from_xml)?.contains("Study literature"));
        assert!(s.call_tool(name,&json!({"unexpected":"value"})).is_err());assert!(s.call_tool_guarded(name,&json!({}),&||false).is_err());
        s.revoke()?;assert!(s.call_tool(name,&json!({})).is_err());Ok(())
    }
    fn held_recipe_session(p:&StudyProject,with_workspace:bool)->Result<std::sync::Arc<ResearchSessionLease>>{
        use crate::study_workspace_tools::StudyWorkspaceToolReview;
        use std::sync::Arc;
        // Discovery/review happens before acquiring the existing
        // research workspace control lock; restore never reacquires it.
        let review=PtcReview::discover(p)?;
        let pins=recipe_hashes(&review);
        let pins=review.approve(&pins)?;
        if with_workspace{
            let workspace=StudyWorkspaceToolReview::prepare(p,"fixture",&BTreeSet::from(["read_workspace_file".into(),"list_workspace".into()]))?
                .approve(true,|_|Ok(false))?;
            let project=StudyToolReview::prepare(p,"fixture",&BTreeSet::from(["get_study_project".into()]))?.approve(true)?;
            Ok(Arc::new(ResearchSessionLease::with_workspace(None,Some(project),Some(workspace))?.with_ptc_tools(pins)?))
        }else{Ok(Arc::new(session(p,"get_study_project")?.with_ptc_tools(pins)?))}
    }

    #[test]
    fn scheduled_recipe_source_rechecks_under_the_already_held_workspace()->Result<()>{
        use crate::study_workspace_tools::StudyWorkspaceToolReview;
        let (_t,p)=setup()?;
        let review=PtcReview::discover(&p)?;let selected=recipe_hashes(&review);let pins=review.approve(&selected)?;
        let workspace=StudyWorkspaceToolReview::prepare(&p,"scheduled owner recipe",&BTreeSet::from(["read_workspace_file".into(),"list_workspace".into()]))?
            .approve(true,|_|Ok(false))?;
        let project=StudyToolReview::prepare(&p,"scheduled owner recipe",&BTreeSet::from(["get_study_project".into()]))?.approve(true)?;
        let lease=ResearchSessionLease::with_workspace(None,Some(project),Some(workspace))?;
        lease.verify_scheduled_recipe_snapshot(&pins)?;
        let path=p.workspace().join(DIR).join("ptc_project_brief.json");
        let mut changed=source();changed["result"]=json!({"literal":"edited"});
        fs::write(&path,serde_json::to_vec(&changed)?)?;
        assert!(lease.verify_scheduled_recipe_snapshot(&pins).is_err());
        fs::write(&path,serde_json::to_vec(&source())?)?;
        lease.verify_scheduled_recipe_snapshot(&pins)?;
        let lease=lease.with_ptc_tools(pins)?;
        assert_eq!(lease.call_tool("ptc_project_brief",&json!({}))?["data"],"Study literature");
        Ok(())
    }

    #[test]
    fn real_pinned_recipe_preload_requires_same_task_implementation_and_held_source()->Result<()>{
        use crate::lazy_transport::LazyTransport;
        use litshop_plugins::acp::LazyNativeView;
        let (_t,p)=setup()?;
        let name="ptc_project_brief";
        let project=uuid::Uuid::parse_str(&p.snapshot()?.id)?;
        let task=Some(uuid::Uuid::new_v4());
        let lease=held_recipe_session(&p,true)?;
        let source_surface=LazyTransport::for_research_lease(project,task,&lease,None)?;
        let private=lease.pinned_recipe_revisions()[name].clone();
        assert!(source_surface.is_active(crate::lazy_capabilities::READER));
        assert!(!source_surface.is_active(name));
        let schema=source_surface.load(&json!({"name":name}))?;
        assert!(!schema.to_string().contains(&private)&&!schema.to_string().contains("litshop-reviewed-recipe"));
        // A successfully loaded schema or one result is not frequent use.
        let cold=LazyTransport::for_research_lease(project,task,&lease,None)?;
        assert!(cold.restore_preload(source_surface.make_preload()?)?.is_empty());
        let execute=|surface:&LazyTransport,lease:&ResearchSessionLease|surface.xml_call(name,&json!({}),||lease.authorized(),
            ||lease.call_tool_guarded(name,&json!({}),&||true));
        assert_eq!(execute(&source_surface,&lease)?["data"],"Study literature");
        assert_eq!(execute(&source_surface,&lease)?["data"],"Study literature");
        let destination=LazyTransport::for_research_lease(project,task,&lease,None)?;
        assert_eq!(destination.restore_preload(source_surface.make_preload()?)?,[name]);
        assert!(destination.is_active(name));
        let visible=destination.preloaded_definitions(&[name.into()])?;
        assert_eq!(visible.len(),1);assert!(!visible[0].to_string().contains(&private));
        assert!(destination.restore_preload(source_surface.make_preload()?).is_err());
        let wrong_task=LazyTransport::for_research_lease(project,Some(uuid::Uuid::new_v4()),&lease,None)?;
        assert!(wrong_task.restore_preload(source_surface.make_preload()?).is_err());

        // Raw schemas, even identical ones and successful read receipts, do
        // not prove an implementation or receive the pinned preload.
        let raw=LazyTransport::new(project,task,lease.tool_definitions(),None)?;
        raw.load(&json!({"name":name}))?;
        for _ in 0..2{execute(&raw,&lease)?;}
        let unpinned_target=LazyTransport::new(project,task,lease.tool_definitions(),None)?;
        assert!(unpinned_target.restore_preload(raw.make_preload()?)?.is_empty());
        let unpinned_target=LazyTransport::new(project,task,lease.tool_definitions(),None)?;
        assert!(unpinned_target.restore_preload(source_surface.make_preload()?)?.is_empty());

        // A temporarily absent exact source cannot be auto-restored, even
        // though the old actor still holds its immutable recipe.
        let source_file=p.workspace().join(DIR).join(format!("{name}.json"));
        let held_file=p.workspace().join(DIR).join("held.fixture");
        fs::rename(&source_file,&held_file)?;
        let removed=LazyTransport::for_research_lease(project,task,&lease,None)?;
        assert!(removed.restore_preload(source_surface.make_preload()?)?.is_empty());
        fs::rename(&held_file,&source_file)?;
        let returned=LazyTransport::for_research_lease(project,task,&lease,None)?;
        assert_eq!(returned.restore_preload(source_surface.make_preload()?)?,[name]);
        // Same public definition, different actual recipe body. Old active
        // execution remains its pinned approved behavior, but a new context
        // must not automatically restore the now-changed source.
        let mut changed=source();
        changed["result"]=json!({"literal":"new reviewed implementation"});
        fs::write(p.workspace().join(DIR).join(format!("{name}.json")),serde_json::to_vec(&changed)?)?;
        assert_eq!(execute(&source_surface,&lease)?["data"],"Study literature");
        let stale=LazyTransport::for_research_lease(project,task,&lease,None)?;
        assert!(stale.restore_preload(source_surface.make_preload()?)?.is_empty());
        let old_ticket=source_surface.make_preload()?;
        let old_defs=lease.tool_definitions().to_vec();
        lease.revoke()?;
        drop(lease);
        // Surfaces hold only a Weak reference: a new independently reviewed
        // workspace can now acquire the actual project lock.
        let new_lease=held_recipe_session(&p,true)?;
        assert_eq!(new_lease.tool_definitions(),old_defs.as_slice());
        let new=LazyTransport::for_research_lease(project,task,&new_lease,None)?;
        assert!(new.restore_preload(old_ticket)?.is_empty());
        new.load(&json!({"name":name}))?;
        assert_eq!(execute(&new,&new_lease)?["data"],"new reviewed implementation");
        assert_eq!(execute(&new,&new_lease)?["data"],"new reviewed implementation");
        let revoked_target=LazyTransport::for_research_lease(project,task,&new_lease,None)?;
        let ticket=new.make_preload()?;
        let old_generation_ticket=new.make_preload()?;
        new_lease.revoke()?;
        assert!(revoked_target.restore_preload(ticket)?.is_empty());
        drop(new_lease);
        // Same byte-for-byte recipe in a changed project generation must
        // not inherit an old generation's implementation receipt.
        let generation=p.snapshot()?.generation;
        p.update_metadata(generation,"Updated study","New exact review scope")?;
        let changed_generation=held_recipe_session(&p,true)?;
        let target=LazyTransport::for_research_lease(project,task,&changed_generation,None)?;
        assert!(target.restore_preload(old_generation_ticket)?.is_empty());
        changed_generation.revoke()?;
        drop(changed_generation);

        // No live workspace read/list capability: recipe execution remains
        // approved, but the automatic source proof is unavailable.
        let recipe_only=held_recipe_session(&p,false)?;
        let surface=LazyTransport::for_research_lease(project,task,&recipe_only,None)?;
        surface.load(&json!({"name":name}))?;
        for _ in 0..2{execute(&surface,&recipe_only)?;}
        let no_read=LazyTransport::for_research_lease(project,task,&recipe_only,None)?;
        assert!(no_read.restore_preload(surface.make_preload()?)?.is_empty());
        Ok(())
    }
    #[test]
    fn real_pinned_recipe_ticket_cannot_transfer_across_physical_roots_or_new_approval()->Result<()>{
        use crate::lazy_transport::LazyTransport;
        use litshop_plugins::acp::LazyNativeView;
        let (t,p)=setup()?;
        let snapshot=p.snapshot()?;
        let project=uuid::Uuid::parse_str(&snapshot.id)?;
        let task=Some(uuid::Uuid::new_v4());
        let name="ptc_project_brief";
        let lease=held_recipe_session(&p,true)?;
        let surface=LazyTransport::for_research_lease(project,task,&lease,None)?;
        surface.load(&json!({"name":name}))?;
        for _ in 0..2{
            assert_eq!(surface.xml_call(name,&json!({}),||lease.authorized(),
                ||lease.call_tool_guarded(name,&json!({}),&||true))?["data"],"Study literature");
        }
        let exact=LazyTransport::for_research_lease(project,task,&lease,None)?;
        assert_eq!(exact.restore_preload(surface.make_preload()?)?,[name]);
        // Construct the same immutable study state at a distinct physical
        // root, as a portable restore would, with its own control lock and
        // exact independent approved workspace (no live file hard links).
        let new_base=crate::study_project::archive_create_base(&t.path().join("restored"),p.bound_library())?;
        let new_root=new_base.join(&snapshot.id);
        let new_workspace=new_root.join("workspace");
        for path in [&new_root,&new_workspace,&new_workspace.join("tmp")]{
            let mut builder=fs::DirBuilder::new();
            #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;builder.mode(0o700);}
            builder.create(path)?;
        }
        fs::copy(p.root().join("study.json"),new_root.join("study.json"))?;
        fs::create_dir_all(new_workspace.join(DIR))?;
        let relative=format!("{DIR}/{name}.json");
        fs::copy(p.workspace().join(&relative),new_workspace.join(&relative))?;
        let restored=StudyProject::archive_bind(&new_root,p.bound_library())?;
        assert_eq!(restored.snapshot()?,snapshot);
        assert_ne!(restored.root(),p.root());
        let clone_lease=held_recipe_session(&restored,true)?;
        assert_eq!(clone_lease.pinned_recipe_revisions(),lease.pinned_recipe_revisions());
        assert_eq!(clone_lease.tool_definitions(),lease.tool_definitions());
        let cloned=LazyTransport::for_research_lease(project,task,&clone_lease,None)?;
        assert!(cloned.restore_preload(surface.make_preload()?)?.is_empty());
        assert!(!cloned.is_active(name));
        // Revocation does not permit another identical same-root approval
        // to use the old ticket. Neither ticket nor surface retains the old
        // workspace lock/authority.
        let ticket=surface.make_preload()?;
        let old_pins=lease.pinned_recipe_revisions();
        let old_defs=lease.tool_definitions().to_vec();
        lease.revoke()?;
        drop(lease);
        let renewed=held_recipe_session(&p,true)?;
        assert_eq!(renewed.pinned_recipe_revisions(),old_pins);
        assert_eq!(renewed.tool_definitions(),old_defs.as_slice());
        let new=LazyTransport::for_research_lease(project,task,&renewed,None)?;
        assert!(new.restore_preload(ticket)?.is_empty());
        assert!(!new.is_active(name));
        Ok(())
    }
    #[test]
    fn executable_package_directories_do_not_displace_reviewed_recipes()->Result<()>{
        let (_t,p)=setup()?;
        let folder=p.workspace().join(DIR);
        for i in 0..17 {
            let id=format!("ptc_python_{i}");
            let package=folder.join(&id);
            fs::create_dir(&package)?;
            fs::write(package.join("manifest.json"),serde_json::to_vec(&json!({
                "schema":1,"id":id,"version":"1.0","language":"python",
                "entry":"main.py","allowed_tools":[]
            }))?)?;
            fs::write(package.join("main.py"),"def run(input,ctx): return input\n")?;
        }
        let review=PtcReview::discover(&p)?;
        let selection=recipe_hashes(&review);
        assert_eq!(selection.len(),1);
        let active=session(&p,"get_study_project")?.with_ptc_tools(review.approve(&selection)?)?;
        assert_eq!(active.call_tool("ptc_project_brief",&json!({}))?["data"],"Study literature");
        assert!(!active.tool_names().iter().any(|name|name.starts_with("ptc_python_")));
        assert!(active.call_tool("ptc_python_0",&json!({})).is_err());
        assert_eq!(crate::study_ptc_runtime::admission(),crate::study_ptc_runtime::Admission::Unavailable);

        for i in 1..MAX_FILES {
            let name=format!("ptc_recipe_{i}");
            let mut recipe=source();recipe["name"]=json!(name);
            fs::write(folder.join(format!("{name}.json")),serde_json::to_vec(&recipe)?)?;
        }
        assert_eq!(PtcReview::discover(&p)?.entries.len(),MAX_FILES);
        let name="ptc_recipe_overflow";let mut recipe=source();recipe["name"]=json!(name);
        fs::write(folder.join(format!("{name}.json")),serde_json::to_vec(&recipe)?)?;
        assert!(PtcReview::discover(&p).is_err());
        Ok(())
    }
    #[test]
    fn mixed_ptc_directory_discovery_remains_bounded()->Result<()>{
        let (_t,p)=setup()?;
        let folder=p.workspace().join(DIR);
        for i in 0..MAX_TOOL_DIRECTORY_ENTRIES-1 {fs::create_dir(folder.join(format!("ptc_package_{i}")))?;}
        assert_eq!(PtcReview::discover(&p)?.entries.len(),1);
        fs::create_dir(folder.join("ptc_overflow"))?;
        assert!(PtcReview::discover(&p).is_err());
        Ok(())
    }
    #[test]
    fn foreign_project_or_ungranted_dependency_not_executable()->Result<()>{
        let (_t,p)=setup()?;let (_t2,p2)=setup()?;
        let r=PtcReview::discover(&p)?;let selected=recipe_hashes(&r);
        assert!(session(&p2,"get_study_project")?.with_ptc_tools(r.approve(&selected)?).is_err());
        let r=PtcReview::discover(&p)?;
        assert!(session(&p,"list_study_references")?.with_ptc_tools(r.approve(&selected)?).is_err());Ok(())
    }
    #[test]
    fn no_recursion_external_shell_unbounded_or_ambiguous_recipes(){
        for call in ["ptc_project_brief","call_reviewed_mcp_tool","delete_item","write_workspace_file","shell","run_program"]{
            let mut v=source();v["steps"][0]["call"]=json!(call);assert!(Recipe::parse(&serde_json::to_vec(&v).unwrap(),"ptc_project_brief").is_err());
        }
        let bytes=source().to_string().replace("\"version\":1","\"version\":1,\"version\":1");
        assert!(Recipe::parse(bytes.as_bytes(),"ptc_project_brief").is_err());
        let mut v=source();v["result"]=json!({"literal":"x","ref":"input","pointer":""});assert!(Recipe::parse(&serde_json::to_vec(&v).unwrap(),"ptc_project_brief").is_err());
    }
    #[test]
    fn device_pin_toggles_do_not_change_active_snapshot_or_profile_revision()->Result<()>{
        use crate::study_ptc_pins as pins;
        let (tmp,p)=setup()?;let (_tmp2,p2)=setup()?;
        let path=tmp.path().join("owner.sqlite3");
        let profile=litshop_plugins::agent_profiles::AgentProfile::new("Test".into(),tmp.path().join("mock_agent"))?;
        let initial=serde_json::to_vec(&profile)?;
        let r=PtcReview::discover(&p)?;let selection=recipe_hashes(&r);
        let name="ptc_project_brief";let hash=&selection[name];
        assert!(pins::review(&path,&p,&profile.id)?.is_none());
        assert!(pins::set(&path,&p,&profile.id,name,Some(&"0".repeat(64))).is_err());
        pins::set(&path,&p,&profile.id,name,Some(hash))?;
        let active=session(&p,"get_study_project")?.with_ptc_tools(pins::review(&path,&p,&profile.id)?.unwrap())?;
        assert!(pins::review(&path,&p2,&profile.id)?.is_none());
        assert!(pins::review(&path,&p,"other")?.is_none());
        pins::set(&path,&p,&profile.id,name,None)?;
        assert!(pins::review(&path,&p,&profile.id)?.is_none());
        assert_eq!(active.call_tool(name,&json!({}))?["data"],"Study literature");
        let mut changed=source();changed["result"]=json!({"literal":"next version"});
        fs::write(p.workspace().join(DIR).join("ptc_project_brief.json"),serde_json::to_vec(&changed)?)?;
        assert!(pins::set(&path,&p,&profile.id,name,Some(hash)).is_err());
        let next_review=PtcReview::discover(&p)?;
        let next_hash=recipe_hashes(&next_review).remove(name).unwrap();
        pins::set(&path,&p,&profile.id,name,Some(&next_hash))?;
        let next=session(&p,"get_study_project")?.with_ptc_tools(pins::review(&path,&p,&profile.id)?.unwrap())?;
        assert_eq!(next.call_tool(name,&json!({}))?["data"],"next version");
        assert_eq!(active.call_tool(name,&json!({}))?["data"],"Study literature");
        assert_eq!(serde_json::to_vec(&profile)?,initial);
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    fn local_acp_peer_negotiates_and_invokes_pinned_recipe()->Result<()>{
        use litshop_plugins::acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup};
        use std::{path::PathBuf,sync::Arc,time::Duration};
        let (_t,p)=setup()?;let r=PtcReview::discover(&p)?;let selected=recipe_hashes(&r);
        let s=Arc::new(session(&p,"get_study_project")?.with_ptc_tools(r.approve(&selected)?)?);
        let dispatcher=s.clone();let guard=s.clone();
        let native=AcpNativeTools::new_guarded(s.tool_definitions().to_vec(),move|n,a,g|dispatcher.call_tool_guarded(n,a,g))?;
        let peer=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_ptc_agent.py");
        let py=std::env::var_os("LIT_ACP_REFERENCE_PYTHON").map(PathBuf::from).unwrap_or_else(||PathBuf::from("/usr/bin/python3"));
        let mut cfg=AcpConfig::new(py,vec!["-B".into(),peer.to_string_lossy().into_owned()]);cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(20);
        let mut c=AcpClient::spawn(cfg)?;c.initialize()?;
        c.set_session_setup(AcpSessionSetup::new(Some(native),Some("Use reviewed project tools".into()))?.with_session_authority_guard(move||guard.authorized()))?;
        let id=c.new_session()?;assert!(c.prompt(&id,"Return the project title")?.text.contains("PTC_NATIVE_VERIFIED"));Ok(())
    }
}
