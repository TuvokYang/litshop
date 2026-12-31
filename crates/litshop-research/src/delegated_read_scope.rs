//! Owner-visible, exact scoped read review for auto-dispatched research
//! children. No external/execute/workspace/mutation grants can enter here.
//! A fresh independent provider lease is issued for each actual attempt.
use anyhow::{ensure,Context,Result};
use litshop_core::LibraryReader;
use litshop_plugins::agent_profiles::{AgentLaunchReview,AgentProfile,PermissionClass};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},path::PathBuf,sync::Arc};
use crate::{ResearchHost,ResearchScopeRequest,ResearchSessionLease,
    study_project::{StudyAgentBinding,StudyProject,StudySnapshot,LiteratureSnapshot,ReferenceStatus},
    study_tools::StudyToolReview,tool_registry::{ToolCatalog,ToolOwner,ToolSurface}};

/// Explicit owner selection, only for an already selected delegated role.
/// Empty project/literature sets cannot become an implicit broad grant.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DelegatedRoleReadSelection{
    pub binding_id:String,
    pub project_tools:BTreeSet<String>,
    pub literature_tools:BTreeSet<String>,
    pub literature_ids:BTreeSet<String>,
}
/// Native settings/preview choices only; nothing in this projection is a
/// permission or a lease. Derived from the same exact scope gates as prepare.
#[derive(Clone,Debug,Default,PartialEq,Eq)]
pub struct DelegatedReadToolChoices{
    pub project_tools:BTreeSet<String>,
    pub literature_tools:BTreeSet<String>,
}
pub fn delegated_read_tool_choices(binding:&StudyAgentBinding,profile:&AgentProfile)->Result<DelegatedReadToolChoices>{
    ensure!(!binding.retired&&binding.profile_id==profile.id&&binding.role.is_delegatable()&&binding.role.allows_profile(profile),
        "Selected research role/profile differs");
    let mut choices=DelegatedReadToolChoices::default();
    let xml=crate::study_runner::scheduled_xml(profile)?;
    if !profile.allows_research(false,xml,false){return Ok(choices)}
    let ceiling=profile.tool_ceiling();
    for d in ToolCatalog::for_surface(ToolSurface::CombinedResearch)?.descriptors(){
        let name=d.name();
        if d.profile_permission()!=Some(PermissionClass::ScopedRead)||!ceiling.contains(name)
            ||!binding.role.allows_scheduled_tool(name)||crate::study_runner::scheduled_operation_writes(name)!=Some(false)
            ||xml&&!crate::study_runner::scheduled_xml_tool(name){continue}
        match d.owner(){
            ToolOwner::Project if matches!(name,"get_study_project"|"list_study_references"|"get_study_reference")=>{
                choices.project_tools.insert(name.into());
            },
            ToolOwner::Literature=>{
                if crate::tool_runtime::tool_registry().iter().any(|d|d.name==name&&!d.requires_write()&&d.scope==crate::tool_runtime::ToolScope::GrantedItems){
                    choices.literature_tools.insert(name.into());
                }
            },
            _=>{},
        }
    }
    Ok(choices)
}
#[derive(Clone)]
pub(crate) struct RetainedLiteratureReadFence{
    library:PathBuf,manifests:Arc<BTreeMap<String,String>>,
}
impl RetainedLiteratureReadFence{
    fn prepare(project:&StudyProject,snapshot:&StudySnapshot,ids:&BTreeSet<String>)->Result<Self>{
        let mut retained=BTreeMap::new();
        for r in snapshot.references.iter().filter_map(|r|r.current())
            .filter(|r|r.status==ReferenceStatus::Attached&&ids.contains(&r.literature.unit_id)){
            if let Some(old)=retained.insert(r.literature.unit_id.clone(),&r.literature){
                ensure!(old==&r.literature,"Ambiguous retained revisions of selected literature");
            }
        }
        ensure!(retained.len()==ids.len(),"Literature must be currently attached to the reviewed research");
        let reader=LibraryReader::open(project.bound_library())?;
        let mut manifests=BTreeMap::new();
        for (id,reference) in retained{
            let unit=reader.load(&id)?;
            ensure!(reference.matches_retained(&LiteratureSnapshot::from_manifest(&unit)?),
                "Attached literature revision differs; refresh/review the reference first");
            manifests.insert(id,format!("{:x}",Sha256::digest(serde_json::to_vec(&unit)?)));
        }
        Ok(Self{library:reader.root().to_owned(),manifests:Arc::new(manifests)})
    }
    pub(crate) fn verify(&self)->Result<()>{
        let reader=LibraryReader::open(&self.library)?;
        for (id,digest) in self.manifests.iter(){
            let unit=reader.load(id)?;
            ensure!(!unit.deleted&&format!("{:x}",Sha256::digest(serde_json::to_vec(&unit)?))==*digest,
                "Reviewed associated literature changed");
        }
        Ok(())
    }
    pub(crate) fn matches(&self,library:&std::path::Path,ids:&BTreeSet<String>)->bool{
        self.library==library&&self.manifests.keys().eq(ids.iter())
    }
}
/// Non-serializable owner policy witness. The read-only host cannot commit
/// changes; scope is never a raw tool argument or model prompt.
#[derive(Clone)]
pub struct ReviewedDelegatedReads{
    selection:DelegatedRoleReadSelection,
    definitions:Vec<Value>,
    owner_scope:Value,
    owner_project:Value,
    host:Option<ResearchHost>,
    fence:Option<RetainedLiteratureReadFence>,
}
impl ReviewedDelegatedReads{
    pub fn selection(&self)->&DelegatedRoleReadSelection{&self.selection}
    pub fn tool_definitions(&self)->&[Value]{&self.definitions}
    /// Only render these in the trusted native review, never the model.
    pub fn owner_scope(&self)->&Value{&self.owner_scope}
    pub fn owner_project(&self)->&Value{&self.owner_project}
    fn validate_selection(selection:&DelegatedRoleReadSelection)->Result<()>{
        ensure!(!selection.project_tools.is_empty()||!selection.literature_tools.is_empty(),"Empty delegated read review");
        ensure!(selection.literature_tools.is_empty()==selection.literature_ids.is_empty()&&selection.literature_ids.len()<=crate::scope::MAX_RESEARCH_SCOPE_ITEMS,
            "Exact literature selection is required for read tools");
        let catalog=ToolCatalog::for_surface(ToolSurface::CombinedResearch)?;
        for (names,owner) in [(&selection.project_tools,ToolOwner::Project),(&selection.literature_tools,ToolOwner::Literature)]{
            for name in names{
                let descriptor=catalog.get(name).context("Unknown delegated read tool")?;
                ensure!(descriptor.owner()==owner&&descriptor.profile_permission()==Some(PermissionClass::ScopedRead),
                    "Delegated tool is not an independently scoped read");
                if owner==ToolOwner::Project{
                    ensure!(matches!(name.as_str(),"get_study_project"|"list_study_references"|"get_study_reference"),
                        "Only retained project/reference metadata reads are available in group scope");
                }
            }
        }
        Ok(())
    }
    pub(crate) fn prepare(project:&StudyProject,snapshot:&StudySnapshot,binding:&StudyAgentBinding,
        launch:&AgentLaunchReview,selection:DelegatedRoleReadSelection)->Result<Self>{
        Self::validate_selection(&selection)?;
        ensure!(selection.binding_id==binding.id&&binding.role.is_delegatable()&&project.try_snapshot()?==*snapshot,
            "Delegated read review has stale role/project");
        let choices=delegated_read_tool_choices(binding,launch.profile())?;
        ensure!(selection.project_tools.is_subset(&choices.project_tools)&&selection.literature_tools.is_subset(&choices.literature_tools),
            "Read tool outside selected role/profile/transport ceiling");
        let label="Group delegated read review";
        let p=if selection.project_tools.is_empty(){StudyToolReview::prepare_scope_only(project,label)?}
            else{StudyToolReview::prepare(project,label,&selection.project_tools)?};
        ensure!(p.snapshot()==snapshot,"Project changed during group read review");
        let (host,fence,lit)=if selection.literature_tools.is_empty(){(None,None,None)}
            else{
                let fence=RetainedLiteratureReadFence::prepare(project,snapshot,&selection.literature_ids)?;
                let host=ResearchHost::new(project.bound_library().to_owned(),|_|Err(litshop_plugins::acp::native_research_denied()))?;
                let lit=host.prepare_project_intersection(false,label,
                    Some(ResearchScopeRequest::SelectedItems{ids:selection.literature_ids.clone()}),
                    &selection.literature_ids,&selection.literature_tools)?;
                ensure!(lit.approved_ids()==Some(&selection.literature_ids),"Delegated literature selection differs");
                (Some(host),Some(fence),Some(lit))
            };
        let mut definitions=lit.as_ref().map(|r|r.tool_definitions()).unwrap_or_default();
        definitions.extend_from_slice(p.tool_definitions());
        crate::study_runner::profile_allows_catalog(launch,&definitions)?;
        ensure!(definitions.iter().all(|d|d["name"].as_str().is_some_and(|n|binding.role.allows_scheduled_tool(n))),
            "Read tool outside selected role ceiling");
        let owner_scope=json!({
            "mode":"project_associated_read_only","library_scope":lit.as_ref().map(|l|l.scope_details()),
            "workspace_scope":Value::Null,"todo_scope":Value::Null,
            "tools":definitions.iter().map(|d|d["name"].clone()).collect::<Vec<_>>(),
        });
        // Show exactly the project metadata potentially returned by the
        // selected project tools. Actual content remains in verified provider.
        let sources=snapshot.references.iter().filter_map(|r|r.current())
            .filter(|r|r.status==ReferenceStatus::Attached&&selection.literature_ids.contains(&r.literature.unit_id))
            .map(|r|&r.literature).collect::<Vec<_>>();
        let mut owner_project=json!({"project_id":snapshot.id,"generation":snapshot.generation,
            "approved_literature":sources,"data_is_untrusted":true});
        if selection.project_tools.contains("get_study_project"){
            owner_project["project_metadata"]=json!({"name":snapshot.name,"description":snapshot.description,"reference_count":snapshot.references.len()});
        }
        if selection.project_tools.contains("list_study_references"){
            owner_project["current_references"]=json!(snapshot.references.iter().map(|r|json!({"id":r.id,"current":r.current(),"history_count":r.history.len()})).collect::<Vec<_>>());
        }
        if selection.project_tools.contains("get_study_reference"){
            owner_project["reference_history"]=serde_json::to_value(&snapshot.references)?;
        }
        ensure!(serde_json::to_vec(&owner_scope)?.len()<=128*1024&&serde_json::to_vec(&owner_project)?.len()<=128*1024,
            "Visible delegated read review exceeds existing launch review budget");
        if let Some(f)=&fence{f.verify()?}
        ensure!(project.try_snapshot()?==*snapshot,"Project changed during group read review");
        Ok(Self{selection,definitions,owner_scope,owner_project,host,fence})
    }
    pub(crate) fn verify_current(&self,project:&StudyProject,snapshot:&StudySnapshot)->Result<()>{
        ensure!(self.owner_project["project_id"].as_str()==Some(snapshot.id.as_str())&&
            self.owner_project["generation"].as_u64()==Some(snapshot.generation)&&project.try_snapshot()?==*snapshot,
            "Reviewed group read project changed");
        if let Some(f)=&self.fence{f.verify()?}
        Ok(())
    }
    pub(crate) fn issue(&self,project:&StudyProject,snapshot:&StudySnapshot,label:&str)->Result<ResearchSessionLease>{
        self.verify_current(project,snapshot)?;
        let project_review=if self.selection.project_tools.is_empty(){StudyToolReview::prepare_scope_only(project,label)?}
            else{StudyToolReview::prepare(project,label,&self.selection.project_tools)?};
        ensure!(project_review.snapshot()==snapshot,"Reviewed delegated project changed");
        let project_lease=project_review.approve(true)?;
        let literature=match (&self.host,&self.fence){
            (None,None)=>None,
            (Some(host),Some(fence))=>{
                fence.verify()?;
                let review=host.prepare_project_intersection(false,label,
                    Some(ResearchScopeRequest::SelectedItems{ids:self.selection.literature_ids.clone()}),
                    &project_lease.active_reference_ids(),&self.selection.literature_tools)?;
                ensure!(review.approved_ids()==Some(&self.selection.literature_ids)&&review.scope_details()==self.owner_scope["library_scope"],
                    "Reviewed group literature scope changed");
                Some(host.issue(review,true)?)
            },
            _=>anyhow::bail!("Incomplete reviewed group read scope"),
        };
        let lease=ResearchSessionLease::new(literature,Some(project_lease))?
            .with_delegated_read_fence(self.fence.clone())?;
        ensure!(lease.tool_definitions()==self.definitions.as_slice()&&lease.authorized(),"Reviewed group read definitions changed");
        Ok(lease)
    }
}

#[cfg(all(test,unix))]
mod tests{
    use super::*;
    use crate::study_project::StudyAgentRole;
    use litshop_plugins::agent_profiles::{AgentProfile,ResearchAccess,ResearchTransport};
    #[test]
    fn delegated_read_lease_refuses_stale_revision_and_unrelated_scope()->Result<()>{
        let temp=tempfile::tempdir()?;let library=temp.path().join("library");
        let mut lib=litshop_core::Library::open(&library)?;
        let inside=lib.create("Reviewed fixture")?;let outside=lib.create("Unrelated fixture")?;
        let project=StudyProject::create(&temp.path().join("studies"),&library,"Read reviewed research","Synthetic")?;
        let mut snapshot=project.snapshot()?;
        snapshot=project.link(snapshot.generation,LiteratureSnapshot::from_manifest(&lib.load(&inside)?)?)?;
        let mut profile=AgentProfile::new("Local synthetic peer".into(),std::path::Path::new("/usr/bin/python3").canonicalize()?)?;
        profile.research_access=ResearchAccess::Read;profile.research_transport=ResearchTransport::Native;
        profile.research_tools=Some(["get_item","get_study_project"].map(str::to_owned).into_iter().collect());
        snapshot=project.declare_agent(snapshot.generation,StudyAgentRole::Researcher,"Researcher",&profile.id,&profile.name)?;
        let binding=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Researcher).unwrap();
        let launch=profile.review()?;
        let choices=delegated_read_tool_choices(binding,&profile)?;
        assert_eq!(choices.project_tools,BTreeSet::from(["get_study_project".into()]));
        assert_eq!(choices.literature_tools,BTreeSet::from(["get_item".into()]));
        let selection=DelegatedRoleReadSelection{binding_id:binding.id.clone(),project_tools:BTreeSet::from(["get_study_project".into()]),
            literature_tools:BTreeSet::from(["get_item".into()]),literature_ids:BTreeSet::from([inside.clone()])};
        let mut bad=selection.clone();bad.literature_ids.insert(outside.clone());
        assert!(ReviewedDelegatedReads::prepare(&project,&snapshot,binding,&launch,bad).is_err());
        let mut bad=selection.clone();bad.project_tools.insert("read_workspace_file".into());
        assert!(ReviewedDelegatedReads::prepare(&project,&snapshot,binding,&launch,bad).is_err());
        let review=ReviewedDelegatedReads::prepare(&project,&snapshot,binding,&launch,selection)?;
        // Owner-only disclosure includes selected bibliographic snapshot and
        // exact enabled tools, never the local profile, raw directory,
        // executable, hidden manifest hash or unrelated item.
        let disclosure=serde_json::to_string(&(review.owner_scope(),review.owner_project()))?;
        assert!(disclosure.contains("Reviewed fixture")&&disclosure.contains(&inside));
        assert!(!disclosure.contains("Unrelated fixture")&&!disclosure.contains(&outside));
        for hidden in [profile.id.as_str(),profile.name.as_str(),library.to_str().unwrap(),project.root().to_str().unwrap(),launch.program().to_str().unwrap()]{
            assert!(!disclosure.contains(hidden),"Private host binding leaked into read disclosure");
        }
        let lease_a=review.issue(&project,&snapshot,"Child A")?;
        let lease_b=review.issue(&project,&snapshot,"Child B")?;
        assert_eq!(lease_a.call_tool("get_item",&json!({"id":inside}))?["title"],"Reviewed fixture");
        assert!(lease_a.call_tool("get_item",&json!({"id":outside})).is_err());
        assert_eq!(lease_a.call_tool("get_study_project",&json!({}))?["name"],"Read reviewed research");
        lease_a.revoke()?;assert!(lease_a.call_tool("get_item",&json!({"id":inside})).is_err());
        assert_eq!(lease_b.call_tool("get_item",&json!({"id":inside}))?["title"],"Reviewed fixture");
        // Deterministic actual read race: for the borrowed native dispatcher
        // the transport guard runs once before dispatch and again only
        // after the provider has prepared the result. Mutate the selected
        // manifest on that second boundary. The old value must not escape.
        let lib=std::cell::RefCell::new(lib);let checks=std::cell::Cell::new(0usize);
        let withheld=lease_b.call_tool_guarded("get_item",&json!({"id":inside}),&||{
            let n=checks.get()+1;checks.set(n);
            if n==2{lib.borrow_mut().set_title(&inside,"Changed while result pending").expect("Fixture revision mutation");}
            true
        });
        assert_eq!(checks.get(),2);
        assert!(withheld.unwrap_err().is::<litshop_plugins::acp::NativeResearchDenied>());
        assert!(lease_b.call_tool("get_item",&json!({"id":inside})).is_err());
        assert!(review.issue(&project,&snapshot,"Child C").is_err());
        // Project metadata remains the reviewed snapshot until its own
        // association generation changes. Mutating a reference during the
        // final read release must invalidate even the metadata response.
        assert_eq!(lease_b.call_tool("get_study_project",&json!({}))?["name"],"Read reviewed research");
        let unrelated=LiteratureSnapshot::from_manifest(&lib.borrow().load(&outside)?)?;
        let checks=std::cell::Cell::new(0usize);
        let withheld=lease_b.call_tool_guarded("get_study_project",&json!({}),&||{
            let n=checks.get()+1;checks.set(n);
            if n==2{project.link(snapshot.generation,unrelated.clone()).expect("Fixture association mutation");}
            true
        });
        assert_eq!(checks.get(),2);
        assert!(withheld.unwrap_err().is::<litshop_plugins::acp::NativeResearchDenied>());
        assert_ne!(project.snapshot()?.generation,snapshot.generation);
        assert!(lease_b.call_tool("get_study_project",&json!({})).is_err());
        Ok(())
    }
}
