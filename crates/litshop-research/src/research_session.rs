//! Exact composition of independently reviewed literature and project grants.
//! This is the only dispatcher used by a combined native ACP / XML session;
//! no MCP server, token, global registry or external path is registered.
use crate::{
    study_tools::StudyToolLease, study_workspace_tools::StudyWorkspaceToolLease, study_todo_tools::StudyTodoLease, study_reference_tools::StudyReferenceLease,
    NativeResearchLease, public_search::PublicSearchLease, outbound_mcp::OutboundMcpLease, browser_tools::BrowserToolLease,
};
use anyhow::{bail, ensure, Result};
use serde_json::Value;
use std::collections::BTreeSet;

pub struct ResearchSessionLease {
    literature: Option<NativeResearchLease>,
    project: Option<StudyToolLease>,
    workspace: Option<StudyWorkspaceToolLease>,
    public_search: Option<PublicSearchLease>,
    outbound_mcp: Option<OutboundMcpLease>,
    browser: Option<BrowserToolLease>,
    todo: Option<StudyTodoLease>,
    references: Option<StudyReferenceLease>,
    definitions: Vec<Value>,
    names: Vec<String>,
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
            literature,
            project,
            workspace,
            public_search,
            outbound_mcp,browser,todo,references,
            definitions,
            names,
        };
        ensure!(result.authorized(), "research consent no longer current");
        Ok(result)
    }

    /// Local owner-only scope used to bind an approved scheduled TODO
    /// grant to the exact reviewed scope and starting journal revision.
    pub fn todo_scope_details(&self)->Option<Value>{
        self.todo.as_ref().map(|todo|todo.scope_details().clone())
    }
    pub fn tool_definitions(&self) -> &[Value] {
        &self.definitions
    }
    pub fn tool_names(&self) -> &[String] {
        &self.names
    }
    pub fn has_project(&self) -> bool {
        self.project.is_some()
    }
    pub fn project_binding(&self) -> Option<(&str, u64)> {
        self.project
            .as_ref()
            .map(|p| (p.project_id(), p.generation()))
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
    pub fn workspace_scope_details(&self) -> Option<Value> {
        self.workspace
            .as_ref()
            .map(StudyWorkspaceToolLease::scope_details)
    }
    pub fn has_references(&self)->bool{self.references.is_some()}
    pub fn has_todo(&self)->bool{self.todo.is_some()}
    pub fn has_outbound_mcp(&self)->bool{self.outbound_mcp.is_some()}
    pub fn has_browser(&self)->bool{self.browser.is_some()}
    pub fn has_public_search(&self) -> bool { self.public_search.is_some() }
    pub fn has_workspace(&self) -> bool {
        self.workspace.is_some()
    }

    /// Cheap presentation state; never use as the sole authorization for a
    /// tool invocation, ACP send, or result release. Exact project validation
    /// is intentionally disk-backed and must occur at each action boundary.
    pub fn is_live(&self) -> bool {
        self.literature.as_ref().is_none_or(|l| l.is_live())
            && self.project.as_ref().is_none_or(|p| p.is_locally_live())
            && self.workspace.as_ref().is_none_or(|w| w.is_locally_live())
            && self.public_search.as_ref().is_none_or(PublicSearchLease::is_live)
            && self.outbound_mcp.as_ref().is_none_or(OutboundMcpLease::is_live)
            && self.browser.as_ref().is_none_or(BrowserToolLease::is_live)
            && self.todo.as_ref().is_none_or(StudyTodoLease::is_live)
            && self.references.as_ref().is_none_or(StudyReferenceLease::is_live)
    }
    /// Exact current grant guard used both before and after each dispatch;
    /// the transports must also check this before sending data.
    pub fn authorized(&self) -> bool {
        self.is_live()
            && self.project.as_ref().is_none_or(|p| p.is_live())
            && self.workspace.as_ref().is_none_or(|w| w.is_live())
            && self.outbound_mcp.as_ref().is_none_or(OutboundMcpLease::authorized)
            && self.todo.as_ref().is_none_or(StudyTodoLease::authorized)
            && self.references.as_ref().is_none_or(StudyReferenceLease::authorized)
            && self.is_live()
    }

    pub fn revoke(&self) -> Result<()> {
        // Revoke workspace first: its pending owner callback must not
        // race a potentially blocking literature audit write.
        if let Some(search) = &self.public_search { search.revoke(); }
        if let Some(mcp)=&self.outbound_mcp{mcp.revoke();}
        if let Some(browser)=&self.browser{browser.revoke();}
        if let Some(todo)=&self.todo{todo.revoke();}
        if let Some(references)=&self.references{references.revoke();}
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
        workspace.and(lit).and(proj)
    }

    pub fn call_tool(&self, name: &str, args: &Value) -> Result<Value> {
        self.call_tool_guarded(name, args, &|| true)
    }

    /// Transport guard must be a non-blocking cancellation/turn check;
    /// workspace uses it again directly before the durable target mutation.
    pub fn call_tool_guarded(
        &self,
        name: &str,
        args: &Value,
        grant_current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        if !grant_current() || !self.names.iter().any(|n|n==name) || !self.authorized(){
            return Err(litshop_plugins::acp::native_research_denied());
        }
        let result = if let Some(lit) = self
            .literature
            .as_ref()
            .filter(|l| l.tool_names().iter().any(|n| n == name))
        {
            lit.call_tool(name, args)?
        } else if let Some(project) = self
            .project
            .as_ref()
            .filter(|p| p.tool_names().iter().any(|n| n == name))
        {
            project.call_tool(name, args)?
        } else if let Some(workspace) = self
            .workspace
            .as_ref()
            .filter(|w| w.tool_names().iter().any(|n| n == name))
        {
            workspace.call_with_guards(name, args, grant_current, &|| self.authorized())?
        } else if let Some(search) = self.public_search.as_ref().filter(|s|s.tool_names().iter().any(|n|n==name)) {
            search.call(name,args,&|| grant_current() && self.authorized())?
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
            todo.call_with_guards(name,args,grant_current,&||self.authorized())?
        } else if let Some(browser)=self.browser.as_ref().filter(|b|b.tool_names().iter().any(|n|n==name)){
            browser.call(name,args,&||grant_current()&&self.authorized())?
        } else {
            bail!("tool is not authorized")
        };
        ensure!(
            grant_current() && self.authorized(),
            "research authority changed before result release"
        );
        Ok(result)
    }
}
