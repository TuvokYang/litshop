//! Exact composition of independently reviewed literature and project grants.
//! This is the only dispatcher used by a combined native ACP / XML session;
//! no MCP server, token, global registry or external path is registered.
use crate::{
    study_tools::StudyToolLease, study_workspace_tools::StudyWorkspaceToolLease, study_todo_tools::StudyTodoLease, study_reference_tools::StudyReferenceLease,
    NativeResearchLease, public_search::PublicSearchLease, outbound_mcp::OutboundMcpLease, browser_tools::BrowserToolLease,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{collections::{BTreeMap,BTreeSet},sync::{Arc,Mutex}};
use crate::effective_work::{self,WorkRecorder,WorkScope,ReviewedWorkItem,WorkKind};

struct DelegatedReadResultFence{
    names:BTreeSet<String>,
    literature:Option<crate::delegated_read_scope::RetainedLiteratureReadFence>,
}
pub struct ResearchSessionLease {
    literature: Option<NativeResearchLease>,
    delegated_read_fence:Option<DelegatedReadResultFence>,
    project: Option<StudyToolLease>,
    // Filing identity is not a grant to read project data or narrow a separately reviewed library grant.
    filing: Option<StudyToolLease>,
    workspace: Option<StudyWorkspaceToolLease>,
    public_search: Option<PublicSearchLease>,
    outbound_mcp: Option<OutboundMcpLease>,
    browser: Option<BrowserToolLease>,
    todo: Option<StudyTodoLease>,
    references: Option<StudyReferenceLease>,
    acquisition:Option<crate::study_acquisition::AcquisitionLease>,
    lifecycle: Option<crate::lifecycle_tools::LifecycleLease>,
    ptc: Option<crate::study_ptc::PtcSnapshot>,
    definitions: Vec<Value>,
    names: Vec<String>,
    work_item:Mutex<Option<ReviewedWorkItem>>,
    work_recorder:Mutex<Option<WorkRecorder>>,
}

impl ResearchSessionLease {
    /// Consumes both local authorities. No new permission can be acquired by
    /// composition. A project-linked literature scope must be explicitly
    /// constrained to the exact attached references of that reviewed project.
    pub fn new(
        literature: Option<NativeResearchLease>,
        project: Option<StudyToolLease>,
    ) -> Result<Self> {
        Self::with_workspace(literature, project, None)
    }

    /// Workspace authority never stands alone or widens a literature grant.
    /// A separately reviewed, scope-only project lease is sufficient, but it
    /// must describe the exact same project root/library/snapshot.
    pub fn with_workspace(
        literature: Option<NativeResearchLease>,
        project: Option<StudyToolLease>,
        workspace: Option<StudyWorkspaceToolLease>,
    ) -> Result<Self> {
        Self::with_public_search(literature,project,workspace,None)
    }

    /// Separate network approval never grants local literature, workspace or scheduler authority.
    pub fn with_public_search(
        literature: Option<NativeResearchLease>,
        project: Option<StudyToolLease>,
        workspace: Option<StudyWorkspaceToolLease>,
        public_search: Option<PublicSearchLease>,
    ) -> Result<Self> {
        Self::with_mcp(literature,project,workspace,public_search,None)
    }
    pub fn with_mcp(literature:Option<NativeResearchLease>,project:Option<StudyToolLease>,workspace:Option<StudyWorkspaceToolLease>,public_search:Option<PublicSearchLease>,outbound_mcp:Option<OutboundMcpLease>)->Result<Self>{
        Self::with_capabilities(literature,project,workspace,public_search,outbound_mcp,None)
    }
    pub fn with_capabilities(literature:Option<NativeResearchLease>,project:Option<StudyToolLease>,workspace:Option<StudyWorkspaceToolLease>,public_search:Option<PublicSearchLease>,outbound_mcp:Option<OutboundMcpLease>,browser:Option<BrowserToolLease>)->Result<Self>{
        Self::with_todo(literature,project,workspace,public_search,outbound_mcp,browser,None)
    }
    pub fn with_todo(literature:Option<NativeResearchLease>,project:Option<StudyToolLease>,workspace:Option<StudyWorkspaceToolLease>,public_search:Option<PublicSearchLease>,outbound_mcp:Option<OutboundMcpLease>,browser:Option<BrowserToolLease>,todo:Option<StudyTodoLease>)->Result<Self>{
        Self::with_references(literature,project,workspace,public_search,outbound_mcp,browser,todo,None)
    }
    pub fn with_references(literature:Option<NativeResearchLease>,project:Option<StudyToolLease>,workspace:Option<StudyWorkspaceToolLease>,public_search:Option<PublicSearchLease>,outbound_mcp:Option<OutboundMcpLease>,browser:Option<BrowserToolLease>,todo:Option<StudyTodoLease>,references:Option<StudyReferenceLease>)->Result<Self>{


        ensure!(
            literature.is_some() || project.is_some() || public_search.is_some() || outbound_mcp.is_some() || browser.is_some(),
            "research consent required"
        );
        if let Some(references)=&references{
            let p=project.as_ref().ok_or_else(||anyhow::anyhow!("reference mutation grant requires independently reviewed project scope"))?;
            ensure!(references.bound_project_root()==p.bound_project_root()&&references.bound_library()==p.bound_library()&&references.bound_snapshot()==p.bound_snapshot(),
                "reference candidates and project grants bind different reviewed scopes");
        }
        if let Some(todo)=&todo{
            let p=project.as_ref().ok_or_else(||anyhow::anyhow!("TODO grant requires independently reviewed project scope"))?;
            ensure!(todo.bound_project_root()==p.bound_project_root()&&todo.bound_library()==p.bound_library()&&todo.bound_snapshot()==p.bound_snapshot(),
                "TODO and project grants bind different reviewed scopes");
        }
        if let Some(workspace) = &workspace {
            let project = project.as_ref().ok_or_else(|| {
                anyhow::anyhow!("workspace grant requires independently reviewed project scope")
            })?;
            ensure!(
                workspace.bound_project_root() == project.bound_project_root()
                    && workspace.bound_library() == project.bound_library()
                    && workspace.bound_snapshot() == project.bound_snapshot(),
                "workspace and project grants bind different reviewed scopes"
            );
        }
        if let (Some(literature), Some(project)) = (&literature, &project) {
            ensure!(
                literature.authority.host.root.as_path() == project.bound_library(),
                "project and literature grants bind different libraries"
            );
            let attached = project.active_reference_ids();
            let ids = literature.authority.scope.ids().ok_or_else(|| {
                anyhow::anyhow!("whole-library scope cannot accompany a project grant")
            })?;
            ensure!(
                ids.is_subset(&attached),
                "literature scope contains unrelated project items"
            );
        }
        let mut definitions = Vec::new();
        let mut names = Vec::new();
        if let Some(literature) = &literature {
            definitions.extend_from_slice(literature.tool_definitions());
            names.extend_from_slice(literature.tool_names());
        }
        if let Some(project) = &project {
            definitions.extend_from_slice(project.tool_definitions());
            names.extend_from_slice(project.tool_names());
        }
        if let Some(workspace) = &workspace {
            definitions.extend_from_slice(workspace.tool_definitions());
            names.extend_from_slice(workspace.tool_names());
        }
        if let Some(search) = &public_search {
            definitions.extend_from_slice(search.tool_definitions());
            names.extend_from_slice(search.tool_names());
        }
        if let Some(mcp)=&outbound_mcp{definitions.extend_from_slice(mcp.tool_definitions());names.extend_from_slice(mcp.tool_names());}
        if let Some(browser)=&browser{definitions.extend_from_slice(browser.tool_definitions());names.extend_from_slice(browser.tool_names());}
        if let Some(todo)=&todo{definitions.extend_from_slice(todo.tool_definitions());names.extend_from_slice(todo.tool_names());}
        if let Some(references)=&references{definitions.extend_from_slice(references.tool_definitions());names.extend_from_slice(references.tool_names());}
        ensure!(
            !names.is_empty() && names.len() <= 64 && names.len() == definitions.len(),
            "empty or oversized research session catalog"
        );
        ensure!(
            names.iter().collect::<BTreeSet<_>>().len() == names.len(),
            "duplicate research session tool identity"
        );
        ensure!(
            definitions
                .iter()
                .zip(&names)
                .all(|(d, n)| d["name"].as_str() == Some(n.as_str())),
            "research definition identity mismatch"
        );
        ensure!(
            serde_json::to_vec(&definitions)?.len() <= 128 * 1024,
            "research catalog exceeds transport budget"
        );
        let result = Self {
            literature,delegated_read_fence:None,
            project,
            filing:None,
            workspace,
            public_search,
            outbound_mcp,browser,todo,references,acquisition:None,lifecycle:None,ptc:None,
            definitions,
            names,work_item:Mutex::new(None),work_recorder:Mutex::new(None),
        };
        result.tool_registrations()?;
        ensure!(result.authorized(), "research consent no longer current");
        Ok(result)
    }

    /// Mark only the exact independently scoped read providers of a
    /// native owner group. The immutable tool names allow the transport to
    /// fence their result release without treating lifecycle/write receipts
    /// as ordinary read denials.
    pub(crate) fn with_delegated_read_fence(mut self,fence:Option<crate::delegated_read_scope::RetainedLiteratureReadFence>)->Result<Self>{
        ensure!(self.delegated_read_fence.is_none()&&self.project.is_some()&&self.filing.is_none()&&self.workspace.is_none()
            &&self.public_search.is_none()&&self.outbound_mcp.is_none()&&self.browser.is_none()&&self.todo.is_none()
            &&self.references.is_none()&&self.acquisition.is_none()&&self.ptc.is_none()&&self.lifecycle.is_none()
            &&!self.names.is_empty()&&self.names.iter().all(|n|litshop_plugins::agent_profiles::permission_class(n)==Some(litshop_plugins::agent_profiles::PermissionClass::ScopedRead)),
            "Delegated scope is not independently reviewed project read-only");
        match (&self.literature,&fence){
            (None,None)=>{},
            (Some(lit),Some(fence))=>{
                ensure!(!lit.authority.write&&lit.authority.scope.ids().is_some_and(|ids|fence.matches(&lit.authority.host.root,ids)),
                    "Delegated literature fence differs from exact selected read lease");
                fence.verify()?;
            },
            _=>bail!("Incomplete delegated literature release fence"),
        }
        self.delegated_read_fence=Some(DelegatedReadResultFence{names:self.names.iter().cloned().collect(),literature:fence});
        Ok(self)
    }
    pub(crate) fn delegated_read_tool_names(&self)->Option<&BTreeSet<String>>{
        self.delegated_read_fence.as_ref().map(|f|&f.names)
    }
    pub(crate) fn delegated_read_result_current(&self,name:&str)->bool{
        let Some(f)=self.delegated_read_fence.as_ref().filter(|f|f.names.contains(name))else{return true};
        if !self.authorized(){return false}
        if self.literature.as_ref().is_some_and(|l|l.tool_names().iter().any(|n|n==name)){
            return f.literature.as_ref().is_some_and(|s|s.verify().is_ok())&&self.authorized();
        }
        true
    }
    /// All currently advertised acquisition tools are an additional exact
    /// project+provider lease, not a capability acquired from a staged ID.
    pub fn with_acquisition(mut self,lease:crate::study_acquisition::AcquisitionLease)->Result<Self>{
        let project=self.project.as_ref().context("Missing-reference acquisition requires a reviewed project")?;
        ensure!(self.acquisition.is_none()&&self.public_search.as_ref().is_none_or(|p|p.provider()==lease.provider())&&self.lifecycle.is_none()&&self.ptc.is_none()
            &&lease.bound_project_root()==project.bound_project_root()&&lease.bound_library()==project.bound_library()
            &&lease.bound_snapshot()==project.bound_snapshot()&&lease.authorized(),"Mismatched acquisition project or provider scope");
        self.names.extend_from_slice(lease.tool_names());self.definitions.extend_from_slice(lease.tool_definitions());
        ensure!(self.names.len()<=64&&self.names.iter().collect::<BTreeSet<_>>().len()==self.names.len()
            &&serde_json::to_vec(&self.definitions)?.len()<=128*1024,"Acquisition catalogue exceeds reviewed bounds");
        self.acquisition=Some(lease);self.tool_registrations()?;ensure!(self.authorized(),"Acquisition lease changed");Ok(self)
    }
    /// A scope-only project plus a separately reviewed acquisition provider
    /// is enough. Do not force a broader arbitrary public-query or literature
    /// grant simply because the exact missing-reference tool was requested.
    pub fn acquisition_only(project:StudyToolLease,lease:crate::study_acquisition::AcquisitionLease)->Result<Self>{
        ensure!(project.tool_names().is_empty()&&project.tool_definitions().is_empty(),"Acquisition-only project must be scope-only");
        Self{ptc:None,literature:None,delegated_read_fence:None,project:Some(project),filing:None,workspace:None,public_search:None,
            outbound_mcp:None,browser:None,todo:None,references:None,acquisition:None,names:vec![],definitions:vec![],lifecycle:None,
            work_item:Mutex::new(None),work_recorder:Mutex::new(None)}.with_acquisition(lease)
    }
    /// Add a separately approved attempt-local lifecycle grant; no expansion
    /// of the existing tool authority or project scope is possible.
    pub fn with_lifecycle(self, lease: crate::lifecycle_tools::LifecycleLease)->Result<Self>{
        ensure!(lease.binding().project.as_deref()==self.project_binding().map(|(id,_)|id),"lifecycle binding differs from reviewed project");
        self.attach_lifecycle(lease)
    }
    /// Ordinary conversations are filed in an exact research project, even
    /// when their independent data consent is Library or Off. The filing
    /// witness has no registered tools and is never used for data dispatch.
    pub fn with_filed_lifecycle(mut self, filing: StudyToolLease, lease: crate::lifecycle_tools::LifecycleLease)->Result<Self>{
        ensure!(self.filing.is_none()&&lease.binding().task.is_none()&&lease.binding().project.as_deref()==Some(filing.project_id())
            &&filing.tool_names().is_empty()&&filing.tool_definitions().is_empty()&&filing.is_live(),"invalid ordinary filing scope");
        if let Some(p)=&self.project{
            ensure!(p.bound_project_root()==filing.bound_project_root()&&p.bound_library()==filing.bound_library()
                &&p.bound_snapshot()==filing.bound_snapshot(),"project data and filing bind different reviewed scopes");
        }
        if let Some(l)=&self.literature{
            ensure!(l.authority.host.root.as_path()==filing.bound_library(),"filing and literature grant bind different libraries");
        }
        self.filing=Some(filing);
        self.attach_lifecycle(lease)
    }
    pub fn filed_lifecycle_only(filing:StudyToolLease,lease:crate::lifecycle_tools::LifecycleLease)->Result<Self>{
        Self{ptc:None,literature:None,delegated_read_fence:None,project:None,filing:None,workspace:None,public_search:None,outbound_mcp:None,browser:None,todo:None,references:None,acquisition:None,names:vec![],definitions:vec![],lifecycle:None,work_item:Mutex::new(None),work_recorder:Mutex::new(None)}
            .with_filed_lifecycle(filing,lease)
    }
    fn attach_lifecycle(mut self, lease: crate::lifecycle_tools::LifecycleLease)->Result<Self>{
        ensure!(self.lifecycle.is_none()&&lease.is_live(),"invalid lifecycle lease");
        let pos=self.names.iter().position(|name|litshop_plugins::ptc_wire::is_name(name)).unwrap_or(self.names.len());
        self.definitions.splice(pos..pos,lease.tool_definitions().iter().cloned());self.names.splice(pos..pos,lease.tool_names().iter().cloned());
        ensure!(self.names.len()<=64&&self.names.iter().collect::<BTreeSet<_>>().len()==self.names.len()&&serde_json::to_vec(&self.definitions)?.len()<=128*1024,"lifecycle catalog exceeds budget");
        self.lifecycle=Some(lease);
        self.tool_registrations()?;
        ensure!(self.authorized(),"research consent no longer current");Ok(self)
    }
    pub fn lifecycle_only(lease:crate::lifecycle_tools::LifecycleLease)->Result<Self>{
        ensure!(lease.binding().project.is_none()&&lease.is_live(),"project-bound lifecycle requires reviewed project scope");
        let result=Self{ptc:None,literature:None,delegated_read_fence:None,project:None,filing:None,workspace:None,public_search:None,outbound_mcp:None,browser:None,todo:None,references:None,acquisition:None,names:lease.tool_names().to_vec(),definitions:lease.tool_definitions().to_vec(),lifecycle:Some(lease),work_item:Mutex::new(None),work_recorder:Mutex::new(None)};
        result.tool_registrations()?;Ok(result)
    }
    pub fn project_lifecycle_only(project:StudyToolLease,lease:crate::lifecycle_tools::LifecycleLease)->Result<Self>{
        ensure!(lease.binding().project.as_deref()==Some(project.project_id())&&lease.is_live()&&project.is_live(),"lifecycle binding differs from reviewed project");
        let mut names=project.tool_names().to_vec();names.extend_from_slice(lease.tool_names());
        let mut definitions=project.tool_definitions().to_vec();definitions.extend_from_slice(lease.tool_definitions());
        ensure!(names.len()<=64&&names.iter().collect::<BTreeSet<_>>().len()==names.len()&&serde_json::to_vec(&definitions)?.len()<=128*1024,"lifecycle catalog exceeds budget");
        let result=Self{ptc:None,literature:None,delegated_read_fence:None,project:Some(project),filing:None,workspace:None,public_search:None,outbound_mcp:None,browser:None,todo:None,references:None,acquisition:None,names,definitions,lifecycle:Some(lease),work_item:Mutex::new(None),work_recorder:Mutex::new(None)};
        result.tool_registrations()?;Ok(result)
    }
    /// An item is attributed only by an explicit scheduler-owned review,
    /// never by the agent or by guessing among multiple running TODOs.
    pub fn bind_effective_work_item(&self,review:ReviewedWorkItem)->Result<()>{
        let scope=review.scope();
        let binding=self.lifecycle.as_ref().context("Scheduled lifecycle required")?.binding();
        ensure!(self.project_binding()==Some((scope.project_id.as_str(),scope.project_generation))
            &&binding.task.as_deref()==Some(scope.task_id.as_str())&&binding.attempt==scope.attempt_id&&binding.conversation==scope.attempt_id,
            "Effective-work item differs from exact task attempt");
        let mut recorder=self.work_recorder.lock().map_err(|_|anyhow::anyhow!("Work attribution unavailable"))?;
        *self.work_item.lock().map_err(|_|anyhow::anyhow!("Work attribution unavailable"))?=Some(review);
        *recorder=None;Ok(())
    }
    /// New calls are task-only. Already-started execution retains its exact
    /// reviewed binding; selecting another item never rewrites receipts.
    pub fn clear_effective_work_item(&self)->Result<()>{
        let mut recorder=self.work_recorder.lock().map_err(|_|anyhow::anyhow!("Work attribution unavailable"))?;
        *self.work_item.lock().map_err(|_|anyhow::anyhow!("Work attribution unavailable"))?=None;
        *recorder=None;Ok(())
    }
    fn effective_work_recorder(&self)->Option<WorkRecorder>{
        let binding=self.lifecycle.as_ref()?.binding();let task=binding.task.as_ref()?;
        let project=self.project.as_ref()?;
        if binding.project.as_deref()!=Some(project.project_id())||binding.attempt!=binding.conversation{return None;}
        let mut saved=self.work_recorder.try_lock().ok()?;
        if let Some(r)=saved.as_ref(){return Some(r.clone());}
        let root=crate::study_project::StudyProject::open(project.bound_project_root(),project.bound_library()).ok()?;
        let scope=if let Some(item)=self.work_item.try_lock().ok()?.as_ref(){item.scope().clone()}else{WorkScope{
            project_id:project.project_id().into(),project_generation:project.generation(),task_id:task.clone(),attempt_id:binding.attempt.clone(),item:None}};
        let recorder=WorkRecorder::for_session(&root,scope).ok()?;
        *saved=Some(recorder.clone());Some(recorder)
    }
    pub fn lifecycle(&self)->Option<&crate::lifecycle_tools::LifecycleLease>{self.lifecycle.as_ref()}
    pub fn lifecycle_terminal(&self)->bool{self.lifecycle.as_ref().is_some_and(crate::lifecycle_tools::LifecycleLease::is_terminal)}

    /// Local owner-only scope used to bind an approved scheduled TODO
    /// grant to the exact reviewed scope and starting journal revision.
    pub fn todo_scope_details(&self)->Option<Value>{
        self.todo.as_ref().map(|todo|todo.scope_details().clone())
    }
    pub fn tool_definitions(&self) -> &[Value] {
        &self.definitions
    }
    /// Actual pinned declarative registration material from this same live
    /// owner-selected lease. No tool is registered/activated by this read.
    pub(crate) fn ptc_registration_material(&self,name:&str)->Result<crate::study_ptc_registry::RegistrationMaterial>{
        use crate::study_ptc_registry::{RegistrationMaterial,RegistrationOrigin};
        let project=self.project.as_ref().context("Reviewed project unavailable")?;
        let lifecycle=self.lifecycle.as_ref().context("Reviewed actor unavailable")?;
        ensure!(self.authorized()&&!lifecycle.is_terminal(),"PTC registration actor unavailable");
        let binding=lifecycle.current_binding()?;
        ensure!(binding.project.as_deref()==Some(project.project_id()),"PTC registration actor scope changed");
        let pins=self.ptc.as_ref().context("Reviewed PTC recipe unavailable")?;
        let (digest,source)=pins.registration_source(name)?;
        ensure!(self.pinned_recipe_preload_current(name,digest),"PTC registration source no longer current");
        let origin=RegistrationOrigin::capture(&pins.project,project.generation(),binding.clone())?;
        ensure!(lifecycle.current_binding()?==binding&&!lifecycle.is_terminal()&&self.authorized()
            &&self.pinned_recipe_preload_current(name,digest),"PTC registration source changed");
        let roots=[pins.project.root().to_path_buf(),pins.project.bound_library().to_path_buf(),pins.project.workspace().to_path_buf()];
        Ok(RegistrationMaterial{origin,name:name.into(),digest:digest.into(),source:source.to_vec(),roots})
    }
    pub(crate) fn pinned_recipe_revisions(&self)->BTreeMap<String,String>{
        self.ptc.as_ref().map(|pins|pins.preload_revisions()).unwrap_or_default()
    }
    /// Owner launch fence: check selected immutable recipe source against
    /// this already-held physical workspace, never open a second lease.
    /// This is metadata proof only; no additional tool is registered.
    pub(crate) fn verify_scheduled_recipe_snapshot(&self,pins:&crate::study_ptc::PtcSnapshot)->Result<()>{
        let workspace=self.workspace.as_ref().context("Reviewed workspace unavailable")?;
        ensure!(self.authorized()&&pins.preload_revisions().iter().all(|(name,digest)|
            pins.preload_source_current(name,digest,workspace))&&self.authorized(),"Scheduled pinned recipe source changed");
        Ok(())
    }
    /// Require a still-authorized recipe AND already-held workspace scope;
    /// never acquire a new file capability or reopen a historical grant.
    pub(crate) fn pinned_recipe_preload_current(&self,name:&str,digest:&str)->bool{
        if !self.authorized(){return false}
        self.ptc.as_ref().zip(self.workspace.as_ref())
            .is_some_and(|(pins,workspace)|pins.preload_source_current(name,digest,workspace))&&self.authorized()
    }
    pub fn tool_names(&self) -> &[String] {
        &self.names
    }
    /// Host-facing metadata for the **already reviewed** tool names and
    /// unique provider ownership. This is not a grant, a callable handler or
    /// a disclosure of reviewed scope/schema values. The existing guarded
    /// dispatch below remains the only combined execution path.
    pub fn tool_registrations(&self)->Result<Vec<crate::tool_registry::RegisteredTool>>{
        use crate::tool_registry::{ToolCatalog,ToolOwner,ToolSurface};
        let c=ToolCatalog::for_surface(ToolSurface::CombinedResearch)?;
        let mut out=Vec::new();let mut definitions:Vec<&Value>=Vec::new();
        macro_rules! inspect{($field:ident,$owner:ident)=>{if let Some(l)=&self.$field{
            out.extend(c.inspect_registration(ToolOwner::$owner,l.tool_names(),l.tool_definitions())?);
            definitions.extend(l.tool_definitions());
        }}}
        inspect!(literature,Literature);inspect!(project,Project);inspect!(workspace,Workspace);inspect!(public_search,PublicSearch);
        inspect!(outbound_mcp,OutboundMcp);inspect!(browser,Browser);inspect!(todo,Scheduler);inspect!(references,References);inspect!(acquisition,Acquisition);inspect!(lifecycle,Lifecycle);
        if let Some(pins)=&self.ptc{for d in pins.definitions(){let name=d["name"].as_str().context("invalid PTC definition")?;
            ensure!(litshop_plugins::ptc_wire::is_name(name)&&c.get(name).is_none(),"PTC catalog collision");
            out.push(crate::tool_registry::RegisteredTool{surface:ToolSurface::CombinedResearch,owner:ToolOwner::WorkspacePtc,name:name.into(),profile_permission:None});
            definitions.push(d);
        }}
        ensure!(!out.is_empty()&&out.len()<=64&&out.iter().map(|d|d.name.as_str()).eq(self.names.iter().map(String::as_str))
            &&out.iter().map(|d|d.name.as_str()).collect::<BTreeSet<_>>().len()==out.len()
            &&definitions.into_iter().eq(self.definitions.iter()),"Combined tool catalogue ownership changed");
        Ok(out)
    }
    /// Consume an owner-pinned recipe catalog. No base tool or capability is added.
    pub fn with_ptc_tools(mut self,pins:crate::study_ptc::PtcSnapshot)->Result<Self>{
        let project=self.project.as_ref().context("PTC requires a reviewed project")?;
        pins.project.revalidate()?;
        ensure!(self.ptc.is_none() && project.bound_project_root()==pins.project.root() && project.bound_library()==pins.project.bound_library() && pins.project.snapshot()?.id==project.project_id()
            && project.generation()==pins.generation && self.authorized(),"invalid PTC project binding");
        ensure!(pins.dependencies().all(|dep|self.names.iter().any(|n|n==dep)),"PTC dependency not in reviewed session");
        for d in pins.definitions(){
            let n=d["name"].as_str().context("missing PTC identity")?;
            ensure!(!self.names.iter().any(|s|s==n),"PTC tool name collision");
            self.names.push(n.to_owned());self.definitions.push(d.clone());
        }
        ensure!(self.names.len()<=64 && serde_json::to_vec(&self.definitions)?.len()<=128*1024,"PTC catalog exceeds session limits");
        self.ptc=Some(pins);self.tool_registrations()?;Ok(self)
    }
    pub(crate) fn bind_environment_writer(&self,task:uuid::Uuid)->Result<()>{
        if let Some(w)=&self.workspace{w.bind_environment_writer(task)?;}Ok(())
    }
    pub(crate) fn missing_literature_context(&self,receipt:Option<&crate::reference_reconciliation::ReferenceSyncReceipt>)->Result<crate::missing_literature_context::MissingLiteratureContext>{
        ensure!(self.names.iter().any(|n|n=="list_study_references"||n=="get_study_reference")
            &&self.authorized(),"missing literature observation unavailable");
        let project=self.project.as_ref().context("missing reviewed research")?;
        let data=crate::missing_literature_context::collect_receipt(project.bound_snapshot(),project.bound_library(),&self.names,receipt)?;
        ensure!(self.authorized(),"research scope changed during literature observation");
        Ok(data)
    }
    /// Background-only refresh: the derived receipt writes a private device
    /// cache, never a library, study, permissions or transcript. Caller must
    /// be bounded/cancellable; do not run under the ACP session mutex.
    pub(crate) fn refresh_missing_literature_observation(&self,guard:&dyn Fn()->bool)->Result<crate::reference_reconciliation::ReferenceSyncReceipt>{
        ensure!(guard()&&self.names.iter().any(|n|n=="list_study_references"||n=="get_study_reference")
            &&self.authorized(),"missing literature observation unavailable");
        let project=self.project.as_ref().context("missing reviewed research")?;
        let receipt=crate::reference_reconciliation::observe_reference_sync(project.bound_project_root(),project.bound_library(),&||guard()&&self.is_live())?;
        ensure!(guard()&&self.authorized()&&receipt.project_id==project.project_id()&&receipt.project_generation==project.generation(),
            "research scope changed during reference reconciliation");
        Ok(receipt)
    }
    /// Host-only reviewed workspace root. A caller separately checks its
    /// automatic-read setting and never serializes the path into an Agent
    /// prompt. Workspace metadata does not inherit a library or filing grant.
    pub(crate) fn environment_workspace_root(&self)->Result<Option<&std::path::Path>>{
        let Some(w)=self.workspace.as_ref()else{return Ok(None)};
        if !w.rights().read||!self.names.iter().any(|n|n=="read_workspace_file"){return Ok(None)}
        ensure!(self.authorized()&&w.is_live(),"workspace environment authority unavailable");
        Ok(Some(w.workspace_root()))
    }
    pub fn has_project(&self) -> bool {
        self.project.is_some()
    }
    pub fn project_binding(&self) -> Option<(&str, u64)> {
        self.project
            .as_ref()
            .map(|p| (p.project_id(), p.generation()))
    }

    /// Owner-only frozen composer lineage. A scope-only filing lease does
    /// not confer project data permission; it identifies the actual ordinary
    /// session's reviewed filing destination. Compare both witnesses if they
    /// exist, and reject an expired/revoked or mismatched selected context.
    /// This is cheap presentation state, not live disk/dispatch authorization;
    /// existing `authorized` polling invalidates the exact physical lease.
    pub fn composer_scope_matches(&self,root:&std::path::Path,project:&str,generation:u64,conversation:&str)->bool{
        let matches=|p:&StudyToolLease|p.bound_project_root()==root&&p.project_id()==project&&p.generation()==generation&&p.is_locally_live();
        self.is_live()&&(self.project.is_some()||self.filing.is_some())
            &&self.project.as_ref().is_none_or(matches)&&self.filing.as_ref().is_none_or(matches)
            &&self.lifecycle.as_ref().is_none_or(|l|{let b=l.binding();b.project.as_deref()==Some(project)&&b.task.is_none()&&b.conversation==conversation})
            &&self.is_live()
    }

    /// Local owner review descriptors. Never include the host project or
    /// workspace paths as agent-visible arguments, context or results.
    pub fn project_root(&self) -> Option<&std::path::Path> {
        self.project
            .as_ref()
            .map(StudyToolLease::bound_project_root)
    }
    pub fn literature_scope_details(&self) -> Option<Value> {
        self.literature
            .as_ref()
            .map(|l| l.authority.scope.details())
    }
    /// Exact local UI scope of this independently reviewed workspace READ
    /// lease. Project-only/main views use project identity as task identity;
    /// a scheduled child must match its actual lifecycle task binding.
    pub(crate) fn artifact_preview_scope(&self) -> Option<(&str,&str,u64)> {
        if !self.authorized() || self.workspace.is_none() || !self.names.iter().any(|n|n=="read_workspace_file") { return None; }
        let (project,generation)=self.project_binding()?;
        let task=if let Some(lifecycle)=&self.lifecycle {
            let binding=lifecycle.binding();
            if binding.project.as_deref()!=Some(project) { return None; }
            binding.task.as_deref().unwrap_or(project)
        } else { project };
        Some((project,task,generation))
    }

    /// Reuse the exact reviewed session scope for low-disk advice. Without
    /// an admitted read lease the observer obtains no candidate details.
    pub(crate) fn cleanup_advice(&self,paths:&[String],guard:&dyn Fn()->bool)
        ->Result<Vec<crate::workspace_cleanup::CleanupCandidate>>{
        ensure!(self.authorized()&&guard(),"cleanup observation unavailable");
        let Some(workspace)=&self.workspace else{return Ok(Vec::new())};
        let result=workspace.cleanup_advice(paths,&||guard()&&self.authorized())?;
        ensure!(self.authorized()&&guard(),"cleanup observation authority changed");
        Ok(result)
    }

    /// Owner-only: no new registered tool or raw filesystem path. A stale
    /// receipt cannot select another revision or widen the reviewed scope.
    pub fn read_workspace_artifact(&self,receipt:litshop_plugins::acp::WorkspaceArtifactReceipt)
        ->Result<crate::workspace_artifact::ArtifactSnapshot>{
        self.workspace.as_ref().ok_or_else(||anyhow::anyhow!("workspace artifact unavailable"))?
            .read_artifact(receipt,&||self.authorized())
    }
    /// Bind a one-call owner reviewer to an already reviewed exact workspace
    /// scope when the session's automatic-read box is unchecked. Native
    /// and XML share the same guarded admission before file data is read.
    pub fn with_workspace_read_reviewer(mut self,reviewer:impl Fn(Value,std::time::Instant)->Result<bool>+Send+Sync+'static)->Result<Self>{
        let workspace=self.workspace.take().context("No reviewed workspace scope")?;
        self.workspace=Some(workspace.with_read_reviewer(reviewer)?);
        Ok(self)
    }
    /// Host observation through the session's already granted root. No
    /// caller-supplied path or process/environment authority is introduced.
    pub fn workspace_disk_sample(&self)->Option<crate::workspace_resources::DiskSample>{
        if !self.is_live(){return None}
        let value=self.workspace.as_ref()?.disk_sample()?;
        self.is_live().then_some(value)
    }
    pub fn workspace_scope_details(&self) -> Option<Value> {
        self.workspace
            .as_ref()
            .map(StudyWorkspaceToolLease::scope_details)
    }
    pub fn has_references(&self)->bool{self.references.is_some()}
    pub fn has_todo(&self)->bool{self.todo.is_some()}
    pub fn has_outbound_mcp(&self)->bool{self.outbound_mcp.is_some()}
    pub fn has_browser(&self)->bool{self.browser.is_some()}
    pub fn has_public_search(&self) -> bool { self.public_search.is_some()||self.acquisition.is_some() }
    pub fn has_workspace(&self) -> bool {
        self.workspace.is_some()
    }

    /// Cheap presentation state; never use as the sole authorization for a
    /// tool invocation, ACP send, or result release. Exact project validation
    /// is intentionally disk-backed and must occur at each action boundary.
    pub fn is_live(&self) -> bool {
        self.literature.as_ref().is_none_or(|l| l.is_live())
            && self.project.as_ref().is_none_or(|p| p.is_locally_live())
            && self.filing.as_ref().is_none_or(|p| p.is_locally_live())
            && self.workspace.as_ref().is_none_or(|w| w.is_locally_live())
            && self.public_search.as_ref().is_none_or(PublicSearchLease::is_live)
            && self.outbound_mcp.as_ref().is_none_or(OutboundMcpLease::is_live)
            && self.browser.as_ref().is_none_or(BrowserToolLease::is_live)
            && self.todo.as_ref().is_none_or(StudyTodoLease::is_live)
            && self.references.as_ref().is_none_or(StudyReferenceLease::is_live)
            && self.acquisition.as_ref().is_none_or(crate::study_acquisition::AcquisitionLease::is_live)
            && self.lifecycle.as_ref().is_none_or(crate::lifecycle_tools::LifecycleLease::is_live)
    }
    /// Exact current grant guard used both before and after each dispatch;
    /// the transports must also check this before sending data.
    pub fn authorized(&self) -> bool {
        self.is_live()
            && self.project.as_ref().is_none_or(|p| p.is_live())
            && self.filing.as_ref().is_none_or(|p| p.is_live())
            && self.workspace.as_ref().is_none_or(|w| w.is_live())
            && self.outbound_mcp.as_ref().is_none_or(OutboundMcpLease::authorized)
            && self.todo.as_ref().is_none_or(StudyTodoLease::authorized)
            && self.references.as_ref().is_none_or(StudyReferenceLease::authorized)
            && self.acquisition.as_ref().is_none_or(crate::study_acquisition::AcquisitionLease::authorized)
            && self.is_live()
    }

    pub fn revoke(&self) -> Result<()> {
        if let Some(lifecycle)=&self.lifecycle{lifecycle.revoke();}
        // Revoke workspace first: its pending owner callback must not
        // race a potentially blocking literature audit write.
        if let Some(search) = &self.public_search { search.revoke(); }
        if let Some(mcp)=&self.outbound_mcp{mcp.revoke();}
        if let Some(browser)=&self.browser{browser.revoke();}
        if let Some(todo)=&self.todo{todo.revoke();}
        if let Some(references)=&self.references{references.revoke();}
        if let Some(acquisition)=&self.acquisition{acquisition.revoke();}
        let workspace = self
            .workspace
            .as_ref()
            .map(StudyWorkspaceToolLease::revoke)
            .unwrap_or(Ok(()));
        // Attempt every independent authority regardless of failures.
        let lit = self
            .literature
            .as_ref()
            .map(NativeResearchLease::revoke)
            .unwrap_or(Ok(()));
        let proj = self
            .project
            .as_ref()
            .map(StudyToolLease::revoke)
            .unwrap_or(Ok(()));
        let filing=self.filing.as_ref().map(StudyToolLease::revoke).unwrap_or(Ok(()));
        workspace.and(lit).and(proj).and(filing)
    }

    pub fn call_tool(&self, name: &str, args: &Value) -> Result<Value> {
        self.call_tool_owned_guarded(name,args,Arc::new(||true))
    }

    /// Transport guard must be a non-blocking cancellation/turn check;
    /// workspace uses it again directly before the durable target mutation.
    pub fn call_tool_guarded(
        &self,
        name: &str,
        args: &Value,
        grant_current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        // Scope-only borrowed callers cannot transfer a guard into an owned
        // evidence write review. Use the explicit owned-turn entry point.
        if name==litshop_plugins::evidence_note_write_wire::TOOL||litshop_plugins::acquisition_wire::is_tool(name){return Err(litshop_plugins::acp::native_research_denied());}
        self.call_tool_inner(name,args,grant_current,None)
    }

    /// Host-only: the ACP adapter provides attempt identity and a previously
    /// reviewed candidate pool; these are never accepted from Agent input.
    pub fn delegate_scheduled(&self,args:&Value,task:&str,run:&str,candidates:&crate::study_project::RoleCandidatePool,
        registry:&std::path::Path,guard:&dyn Fn()->bool)->Result<Value>{
        let _dispatch=self.lifecycle.as_ref().map(|l|l.try_dispatch()).transpose()?;
        ensure!(guard() && self.lifecycle.as_ref().is_none_or(|l|l.may_dispatch()) && self.authorized(),"Delegation unavailable");
        self.todo.as_ref().context("No task delegation lease")?.delegate(args,task,run,candidates,registry,guard,&||self.authorized())
    }

    pub fn call_tool_owned_guarded(&self,name:&str,args:&Value,guard:litshop_plugins::acp::OwnedTurnGuard)->Result<Value>{
        self.call_tool_inner(name,args,guard.as_ref(),Some(guard.clone()))
    }

    fn call_tool_inner(&self,name:&str,args:&Value,grant_current:&dyn Fn()->bool,owned_guard:Option<litshop_plugins::acp::OwnedTurnGuard>)->Result<Value>{
        if litshop_plugins::ptc_wire::is_name(name) {
            // Child calls each acquire the genuine provider/lifecycle guard. Do not
            // hold a lifecycle dispatch lock while requesting a nested read.
            let live=||grant_current()&&self.authorized()&&self.lifecycle.as_ref().is_none_or(|l|l.may_dispatch());
            ensure!(live(),"inactive PTC session");
            let data=self.ptc.as_ref().context("PTC tool not enabled")?.run(name,args,|dep,argv|{
                self.call_tool_inner(dep,argv,grant_current,owned_guard.clone())
            })?;
            ensure!(live(),"PTC grant retired before result release");return Ok(data);
        }
        let _dispatch=self.lifecycle.as_ref().map(|l|l.try_dispatch()).transpose()?;
        if !grant_current() || self.lifecycle.as_ref().is_some_and(|l|!l.may_dispatch()) || !self.names.iter().any(|n|n==name) || !self.authorized(){
            return Err(litshop_plugins::acp::native_research_denied());
        }
        effective_work::with_recorder(self.effective_work_recorder(),||{
        let result = if let Some(lifecycle)=self.lifecycle.as_ref().filter(|l|l.tool_names().iter().any(|n|n==name)){
            if matches!(name,"phase_report"|"complete"){effective_work::measure(WorkKind::LifecycleControl,||lifecycle.call(name,args,&||grant_current()&&self.authorized()))?}
            else{lifecycle.call(name,args,&||grant_current()&&self.authorized())?}
        } else if let Some(lit) = self
            .literature
            .as_ref()
            .filter(|l| l.tool_names().iter().any(|n| n == name))
        {
            if !self.delegated_read_result_current(name){return Err(litshop_plugins::acp::native_research_denied());}
            if let Some(guard)=owned_guard{
                let project_guard=if name==litshop_plugins::evidence_note_write_wire::TOOL{
                    self.project.as_ref().map(StudyToolLease::evidence_commit_guard)
                }else{None};
                lit.call_tool_owned_guarded_in_project(name,args,guard,project_guard)?
            }else{lit.call_tool(name,args)?}
        } else if let Some(project) = self
            .project
            .as_ref()
            .filter(|p| p.tool_names().iter().any(|n| n == name))
        {
            effective_work::measure(WorkKind::ProjectRead,||project.call_tool(name,args))?
        } else if let Some(workspace) = self
            .workspace
            .as_ref()
            .filter(|w| w.tool_names().iter().any(|n| n == name))
        {
            workspace.call_with_guards(name, args, grant_current, &|| self.authorized())?
        } else if let Some(search) = self.public_search.as_ref().filter(|s|s.tool_names().iter().any(|n|n==name)) {
            search.call(name,args,&|| grant_current() && self.authorized())?
        } else if let Some(acquisition)=self.acquisition.as_ref().filter(|l|l.tool_names().iter().any(|n|n==name)){
            let guard=owned_guard.context("Acquisition requires an owned turn guard")?;
            let result=acquisition.call(name,args,guard)?;
            if litshop_plugins::reference_wire::terminal_receipt(name,args,&result).is_some(){
                let _=self.revoke();return Ok(result);
            }
            result
        } else if let Some(mcp)=self.outbound_mcp.as_ref().filter(|m|m.tool_names().iter().any(|n|n==name)){
            mcp.call(name,args,&||grant_current()&&self.project.as_ref().is_none_or(StudyToolLease::try_is_live),&||self.authorized())?
        } else if let Some(references)=self.references.as_ref().filter(|r|r.tool_names().iter().any(|n|n==name)){
            let result=references.call_with_guards(name,args,grant_current,&||self.authorized())?;
            // Exactly one tiny local receipt may survive retirement of this
            // generation's authority. All other results still require scope.
            if litshop_plugins::reference_wire::terminal_receipt(name,args,&result).is_some(){
                let _=self.revoke();
                return Ok(result);
            }
            result
        } else if let Some(todo)=self.todo.as_ref().filter(|t|t.tool_names().iter().any(|n|n==name)){
            if litshop_plugins::agent_profiles::permission_class(name)==Some(litshop_plugins::agent_profiles::PermissionClass::ScopedRead){
                effective_work::measure(WorkKind::SchedulerRead,||todo.call_with_guards(name,args,grant_current,&||self.authorized()))?
            }else{todo.call_with_guards(name,args,grant_current,&||self.authorized())?}
        } else if let Some(browser)=self.browser.as_ref().filter(|b|b.tool_names().iter().any(|n|n==name)){
            browser.call(name,args,&||grant_current()&&self.authorized())?
        } else {
            bail!("tool is not authorized")
        };
        if matches!(name,"search_research_results"|"read_research_result")&&(!grant_current()||!self.authorized()){
            return Err(litshop_plugins::acp::native_research_denied());
        }
        let current=grant_current()&&self.authorized();
        if self.delegated_read_tool_names().is_some_and(|names|names.contains(name)){
            // The final host turn/scope check may itself observe a change.
            // Revalidate the exact selected versions after it, not merely
            // immediately after the provider's own witness verification.
            if !current||!self.delegated_read_result_current(name){return Err(litshop_plugins::acp::native_research_denied());}
        }else{
            ensure!(current,"research authority changed before result release");
        }
        if !litshop_plugins::lifecycle_wire::is_tool(name){if let Some(lifecycle)=&self.lifecycle{lifecycle.note_activity();}}
        Ok(result)
        })
    }
}

#[cfg(test)]
mod filed_lifecycle_tests {
    use super::*;
    use crate::{ResearchHost,study_project::StudyProject,study_tools::StudyToolReview,lifecycle_tools::{LifecycleBinding,LifecycleLease}};
    use litshop_core::Library;
    fn scope(project:&StudyProject)->Result<StudyToolLease>{
        StudyToolReview::prepare_scope_only(project,"ordinary filing")?.approve(true)
    }
    fn lifecycle(project:&StudyProject,task:bool)->Result<LifecycleLease>{
        let mut binding=LifecycleBinding::ordinary("chat".into(),Some(project.snapshot()?.id));
        if task{binding.task=Some("task".into());}
        LifecycleLease::new(binding,&BTreeSet::from(["complete".into()]),|_,_|Ok(None))
    }
    fn fixture()->Result<(tempfile::TempDir,Library,StudyProject)>{
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("library");
        let mut library=Library::open(&root)?;
        library.create("Outside project but separately permitted")?;
        let p=StudyProject::create(&tmp.path().join("projects"),&root,"Research","")?;
        Ok((tmp,library,p))
    }
    #[test]
    fn filed_library_does_not_gain_project_tools_or_lose_library_access()->Result<()>{
        let (_tmp,library,p)=fixture()?;
        let host=ResearchHost::new(library.root().to_owned(), |_|bail!("unexpected write"))?;
        let grant=host.issue(host.prepare(false,"Reviewed library")?,true)?;
        let lease=ResearchSessionLease::new(Some(grant),None)?.with_filed_lifecycle(scope(&p)?,lifecycle(&p,false)?)?;
        assert!(!lease.has_project());
        let snapshot=p.snapshot()?;
        assert!(lease.project_binding().is_none());
        assert!(lease.composer_scope_matches(p.root(),&snapshot.id,snapshot.generation,"chat"));
        assert!(!lease.composer_scope_matches(p.root(),&snapshot.id,snapshot.generation,"other-chat"));
        assert!(!lease.composer_scope_matches(library.root(),&snapshot.id,snapshot.generation,"chat"));
        assert!(lease.tool_names().contains(&"search_library".to_owned()));
        assert!(!lease.tool_names().contains(&"get_study_project".to_owned()));
        let registrations=lease.tool_registrations()?;
        assert_eq!(registrations.iter().map(|d|d.name.as_str()).collect::<Vec<_>>(),lease.tool_names().iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(registrations.iter().find(|d|d.name=="search_library").unwrap().owner,crate::tool_registry::ToolOwner::Literature);
        assert_eq!(registrations.iter().find(|d|d.name=="complete").unwrap().owner,crate::tool_registry::ToolOwner::Lifecycle);
        assert!(registrations.iter().all(|d|matches!(d.owner,crate::tool_registry::ToolOwner::Literature|crate::tool_registry::ToolOwner::Lifecycle)));
        assert!(lease.call_tool("search_library",&serde_json::json!({"query":"Outside project"})).is_ok());
        assert!(lease.call_tool("get_study_project",&serde_json::json!({})).is_err());
        assert!(lease.authorized());
        lease.revoke()?;
        assert!(!lease.authorized());
        assert!(!lease.composer_scope_matches(p.root(),&snapshot.id,snapshot.generation,"chat"));
        // Metadata is unchanged after revocation. It must never become a
        // new source of authority or reactivate the verified tool handler.
        assert_eq!(lease.tool_registrations()?,registrations);
        assert!(lease.call_tool("search_library",&serde_json::json!({"query":"Outside project"})).is_err());Ok(())
    }
    #[test]
    fn filed_lifecycle_off_has_only_lifecycle_and_stale_fails_closed()->Result<()>{
        let (_tmp,_library,p)=fixture()?;
        let lease=ResearchSessionLease::filed_lifecycle_only(scope(&p)?,lifecycle(&p,false)?)?;
        assert_eq!(lease.tool_names(),&["complete"]);
        assert!(!lease.has_project()&&lease.authorized());
        let old=p.snapshot()?;
        assert!(lease.composer_scope_matches(p.root(),&old.id,old.generation,"chat"));
        let stale=scope(&p)?;
        p.update_metadata(p.snapshot()?.generation,"Renamed","")?;
        let current=p.snapshot()?;
        assert!(!lease.composer_scope_matches(p.root(),&current.id,current.generation,"chat"));
        assert!(!lease.authorized());
        // Existing exact grant verification marks the physical filing stale.
        assert!(!lease.composer_scope_matches(p.root(),&old.id,old.generation,"chat"));
        assert!(ResearchSessionLease::filed_lifecycle_only(stale,lifecycle(&p,false)?).is_err());
        Ok(())
    }
    #[test]
    fn explicit_project_data_grant_exact_match_only()->Result<()>{
        let (tmp,library,p)=fixture()?;
        let other=StudyProject::create(&tmp.path().join("projects"),library.root(),"Other","")?;
        let choices=BTreeSet::from(["get_study_project".to_string()]);
        let data=||StudyToolReview::prepare(&p,"Project read",&choices)?.approve(true);
        let lease=ResearchSessionLease::new(None,Some(data()?))?.with_filed_lifecycle(scope(&p)?,lifecycle(&p,false)?)?;
        assert!(lease.has_project());
        assert!(lease.tool_names().contains(&"get_study_project".to_owned()));
        assert!(ResearchSessionLease::new(None,Some(data()?))?.with_filed_lifecycle(scope(&other)?,lifecycle(&other,false)?).is_err());
        assert!(ResearchSessionLease::filed_lifecycle_only(scope(&p)?,lifecycle(&other,false)?).is_err());
        assert!(ResearchSessionLease::filed_lifecycle_only(scope(&p)?,lifecycle(&p,true)?).is_err());
        assert!(ResearchSessionLease::filed_lifecycle_only(data()?,lifecycle(&p,false)?).is_err());
        Ok(())
    }
}
