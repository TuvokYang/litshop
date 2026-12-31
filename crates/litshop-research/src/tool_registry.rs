//! Unified, **non-authoritative** native tool descriptions. Provider modules
//! remain the sole schema and invocation owners. This catalogue neither opens
//! a lease nor accepts an execution request. In particular, ACP registration
//! is an existing negotiated transport, not a generic native-tool injection
//! protocol. A future Dline adapter may consume these descriptions; it must
//! still use the independently reviewed provider and actual host dispatch.
use anyhow::{anyhow,ensure,Context,Result};
use litshop_plugins::{agent_profiles::{permission_class,PermissionClass},lifecycle_wire};
use serde_json::Value;
use std::{collections::{BTreeMap,BTreeSet},sync::OnceLock};

/// A wire name is unique within one actual execution surface. Main and child
/// delegation intentionally share a name but have different schemas/owners.
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Hash)]
pub enum ToolSurface { CombinedResearch, MainCoordinator }
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Hash)]
pub enum ToolOwner { WorkspacePtc, Literature, Project, Workspace, Scheduler, References, Acquisition, PublicSearch, OutboundMcp, Browser, Lifecycle, MainCoordinator }
#[derive(Clone,Debug)]
pub struct PublicToolDescriptor {
    surface:ToolSurface,
    owner:ToolOwner,
    definition:Value,
    permission:Option<PermissionClass>,
}
impl PublicToolDescriptor {
    pub fn name(&self)->&str{self.definition["name"].as_str().expect("validated descriptor")}
    pub fn surface(&self)->ToolSurface{self.surface}
    pub fn owner(&self)->ToolOwner{self.owner}
    /// Profile ceiling classification only. None denotes host-specific
    /// workflow/control, never an automatically granted operation.
    pub fn profile_permission(&self)->Option<PermissionClass>{self.permission}
    /// Possible, ungranted schema. No project, file, selected MCP target,
    /// connection, opaque selection ID, credential or authorization data.
    pub fn definition(&self)->&Value{&self.definition}
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct RegisteredTool {
    pub surface:ToolSurface,
    pub owner:ToolOwner,
    pub name:String,
    pub profile_permission:Option<PermissionClass>,
}
/// The full static catalog is cached once per execution surface. It describes
/// possible tools, NOT executability under any particular profile/session.
pub struct ToolCatalog { surface:ToolSurface, ordered:Vec<PublicToolDescriptor>, positions:BTreeMap<String,usize> }
impl ToolCatalog {
    pub fn for_surface(surface:ToolSurface)->Result<&'static Self>{
        static COMBINED:OnceLock<std::result::Result<ToolCatalog,String>>=OnceLock::new();
        static MAIN:OnceLock<std::result::Result<ToolCatalog,String>>=OnceLock::new();
        let cell=match surface{ToolSurface::CombinedResearch=>&COMBINED,ToolSurface::MainCoordinator=>&MAIN};
        cell.get_or_init(||Self::build(surface).map_err(|e|e.to_string())).as_ref().map_err(|e|anyhow!("Tool catalogue unavailable: {e}"))
    }
    pub fn surface(&self)->ToolSurface{self.surface}
    pub fn descriptors(&self)->&[PublicToolDescriptor]{&self.ordered}
    pub fn get(&self,name:&str)->Option<&PublicToolDescriptor>{self.positions.get(name).map(|&i|&self.ordered[i])}
    fn build(surface:ToolSurface)->Result<Self>{
        use ToolOwner::*;
        let mut this=Self{surface,ordered:vec![],positions:BTreeMap::new()};
        match surface{
            ToolSurface::CombinedResearch=>{
                this.add(Literature,crate::tool_runtime::tool_registry().iter().map(|d|d.definition()))?;
                this.add(Project,crate::study_tools::study_tool_registry().iter().map(|d|d.definition()))?;
                this.add(Workspace,crate::study_workspace_tools::study_workspace_tool_registry().iter().map(|d|d.definition()))?;
                this.add(PublicSearch,[crate::public_search::definition()])?;
                this.add(Acquisition,litshop_plugins::acquisition_wire::TOOLS.iter().filter_map(|name|litshop_plugins::acquisition_wire::definition(name)))?;
                this.add(OutboundMcp,[crate::outbound_mcp::base_definition(crate::outbound_mcp::CALL_TOOL),crate::outbound_mcp::base_definition(crate::outbound_mcp::READ_RESOURCE)])?;
                this.add(Browser,crate::browser_tools::definitions())?;
                this.add(Scheduler,crate::study_todo_tools::study_todo_tool_registry().iter().map(|d|d.definition()))?;
                this.add(References,crate::study_reference_tools::study_reference_tool_registry().iter().map(|d|d.definition()))?;
                this.add(Lifecycle,[litshop_plugins::execution_secret_wire::definition()])?;
                for name in lifecycle_wire::TOOLS.iter().copied().chain([lifecycle_wire::TASK_DESCRIPTOR]){
                    this.add(Lifecycle,[lifecycle_wire::definition(name).context("Missing canonical lifecycle schema")?])?;
                }
            },
            ToolSurface::MainCoordinator=>this.add(MainCoordinator,crate::study_scheduler::MainWorkflowSelection{metadata:true,checklist:true,delegate:true,result_proposal:true}.definitions())?,
        }
        Ok(this)
    }
    fn add(&mut self,owner:ToolOwner,defs:impl IntoIterator<Item=Value>)->Result<()>{
        for definition in defs{
            let name=definition_name(&definition)?;
            ensure!(!self.positions.contains_key(name),"Duplicate tool name in one execution surface: {name}");
            let permission=permission_class(name);
            // Every data provider must have an explicit profile ceiling
            // classification. Unknown tools never inherit access by default.
            ensure!(permission.is_some()||matches!(owner,ToolOwner::Lifecycle|ToolOwner::MainCoordinator),"Missing explicit profile classification: {name}");
            self.positions.insert(name.to_owned(),self.ordered.len());
            self.ordered.push(PublicToolDescriptor{surface:self.surface,owner,definition,permission});
        }
        Ok(())
    }
    /// Verify the exact already-reviewed advertisement's source, not the
    /// full public schema equality: individual leases can narrow fields,
    /// describe selected targets or use different immutable grant state.
    /// Return only owner/name/class metadata; do NOT copy reviewed values.
    pub(crate) fn inspect_registration(&self,owner:ToolOwner,names:&[String],definitions:&[Value])->Result<Vec<RegisteredTool>>{
        ensure!(names.len()==definitions.len()&&names.len()<=64,"Tool registration length mismatch");
        let mut seen=BTreeSet::new();let mut out=Vec::with_capacity(names.len());
        for (name,definition) in names.iter().zip(definitions){
            ensure!(definition_name(definition)?==name&&seen.insert(name.as_str()),"Invalid or duplicate reviewed tool advertisement");
            let d=self.get(name).context("Unknown tool advertisement")?;
            ensure!(d.owner==owner,"Tool advertisement from the wrong provider");
            out.push(RegisteredTool{surface:self.surface,owner,name:name.clone(),profile_permission:d.profile_permission()});
        }
        Ok(out)
    }
}
fn definition_name(definition:&Value)->Result<&str>{
    let name=definition["name"].as_str().context("Missing tool identity")?;
    ensure!(!name.is_empty()&&name.len()<=64&&name.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_')
        &&definition["description"].is_string()&&definition["inputSchema"].is_object(),"Invalid tool description");
    Ok(name)
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_provider_descriptions_unique_by_surface_and_no_schema_collapsing()->Result<()>{
        let combined=ToolCatalog::for_surface(ToolSurface::CombinedResearch)?;let main=ToolCatalog::for_surface(ToolSurface::MainCoordinator)?;
        assert_eq!(combined.descriptors().len(),crate::tool_runtime::tool_registry().len()+crate::study_tools::study_tool_registry().len()+crate::study_workspace_tools::study_workspace_tool_registry().len()+1+litshop_plugins::acquisition_wire::TOOLS.len()+2+crate::browser_tools::definitions().len()+crate::study_todo_tools::study_todo_tool_registry().len()+crate::study_reference_tools::study_reference_tool_registry().len()+lifecycle_wire::TOOLS.len()+2);
        let expected_main=BTreeSet::from(["read_coordinator_progress","set_coordinator_title","report_coordinator_progress",
            "add_coordinator_todo","set_coordinator_todo","inspect_prompt_graph","propose_prompt_graph",
            "list_task_reclaims","decide_task_reclaim",litshop_plugins::todo_wire::DELEGATE,crate::research_result_tools::PROPOSE_TOOL]);
        let actual_main=main.descriptors().iter().map(PublicToolDescriptor::name).collect::<BTreeSet<_>>();
        assert_eq!(actual_main,expected_main);
        for name in expected_main.into_iter().filter(|name|*name!=litshop_plugins::todo_wire::DELEGATE){
            assert!(combined.get(name).is_none(),"Main-only control must not enter the ordinary project/child catalogue: {name}");
        }
        let reclaim=vec![main.get("decide_task_reclaim").unwrap().definition().clone()];
        assert!(litshop_plugins::acp::AcpNativeTools::new_owned_guarded(reclaim,|_,_,_|Ok(json!({}))).is_err());
        for d in combined.descriptors(){assert_eq!(combined.get(d.name()).unwrap().owner(),d.owner());assert_eq!(d.profile_permission(),permission_class(d.name()));assert!(!d.definition().to_string().contains("reviewed_catalog\":"));}
        let delegation=litshop_plugins::todo_wire::DELEGATE;let old=combined.get(delegation).unwrap();let new=main.get(delegation).unwrap();
        assert_eq!(old.owner(),ToolOwner::Scheduler);assert_eq!(new.owner(),ToolOwner::MainCoordinator);assert_ne!(old.definition(),new.definition());
        assert_eq!(old.definition()["inputSchema"]["properties"]["title"]["maxLength"],512);assert_eq!(new.definition()["inputSchema"]["properties"]["title"]["maxLength"],128);
        let overlap=main.descriptors().iter().filter(|d|combined.get(d.name()).is_some()).map(PublicToolDescriptor::name).collect::<Vec<_>>();assert_eq!(overlap,vec![delegation]);
        assert_eq!(combined.get(lifecycle_wire::TASK_DESCRIPTOR).unwrap().profile_permission(),None);assert!(main.get("search_library").is_none());
        assert!(std::ptr::eq(combined,ToolCatalog::for_surface(ToolSurface::CombinedResearch)?));Ok(())
    }
    #[test]
    fn registration_metadata_fails_closed_on_wrong_owner_duplicates_and_unknown_and_never_exports_reviewed_values()->Result<()>{
        let c=ToolCatalog::for_surface(ToolSurface::CombinedResearch)?;let name=crate::outbound_mcp::CALL_TOOL.to_owned();let mut selected=c.get(&name).unwrap().definition().clone();
        selected["reviewed_catalog"]=json!([{"selection_id":"sentinel-private-selection-test"}]);
        let registered=c.inspect_registration(ToolOwner::OutboundMcp,std::slice::from_ref(&name),std::slice::from_ref(&selected))?;
        assert_eq!(registered[0].name,name);assert!(!format!("{registered:?}").contains("sentinel-private-selection-test"));
        assert!(c.inspect_registration(ToolOwner::Literature,std::slice::from_ref(&name),std::slice::from_ref(&selected)).is_err());
        assert!(c.inspect_registration(ToolOwner::OutboundMcp,&[name.clone(),name.clone()],&[selected.clone(),selected.clone()]).is_err());
        assert!(c.inspect_registration(ToolOwner::OutboundMcp,&[],&[selected.clone()]).is_err());
        selected["name"]=json!("unknown_tool");assert!(c.inspect_registration(ToolOwner::OutboundMcp,&["unknown_tool".into()],&[selected]).is_err());
        let mut duplicate=ToolCatalog{surface:ToolSurface::CombinedResearch,ordered:vec![],positions:BTreeMap::new()};let d=c.get(&name).unwrap().definition().clone();duplicate.add(ToolOwner::OutboundMcp,[d.clone()])?;assert!(duplicate.add(ToolOwner::Literature,[d]).is_err());Ok(())
    }
}
