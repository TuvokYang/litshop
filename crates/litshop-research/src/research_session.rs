//! Exact composition of independently reviewed literature and project grants.
//! This is the only dispatcher used by a combined native ACP / XML session;
//! no MCP server, token, global registry or external path is registered.
use crate::{study_tools::StudyToolLease, NativeResearchLease};
use anyhow::{bail, ensure, Result};
use serde_json::Value;
use std::collections::BTreeSet;

pub struct ResearchSessionLease {
    literature: Option<NativeResearchLease>,
    project: Option<StudyToolLease>,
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
        ensure!(literature.is_some() || project.is_some(), "research consent required");
        if let (Some(literature), Some(project)) = (&literature, &project) {
            ensure!(literature.authority.host.root.as_path() == project.bound_library(),
                "project and literature grants bind different libraries");
            let attached = project.active_reference_ids();
            let ids = literature.authority.scope.ids()
                .ok_or_else(|| anyhow::anyhow!("whole-library scope cannot accompany a project grant"))?;
            ensure!(ids.is_subset(&attached), "literature scope contains unrelated project items");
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
        ensure!(!names.is_empty() && names.len() <= 64 && names.len() == definitions.len(),
            "empty or oversized research session catalog");
        ensure!(names.iter().collect::<BTreeSet<_>>().len() == names.len(),
            "duplicate research session tool identity");
        ensure!(definitions.iter().zip(&names).all(|(d,n)| d["name"].as_str() == Some(n.as_str())),
            "research definition identity mismatch");
        ensure!(serde_json::to_vec(&definitions)?.len() <= 128 * 1024, "research catalog exceeds transport budget");
        let result = Self { literature, project, definitions, names };
        ensure!(result.authorized(), "research consent no longer current");
        Ok(result)
    }

    pub fn tool_definitions(&self) -> &[Value] { &self.definitions }
    pub fn tool_names(&self) -> &[String] { &self.names }
    pub fn has_project(&self) -> bool { self.project.is_some() }
    pub fn project_binding(&self) -> Option<(&str,u64)> {
        self.project.as_ref().map(|p| (p.project_id(),p.generation()))
    }

    /// Cheap presentation state; never use as the sole authorization for a
    /// tool invocation, ACP send, or result release. Exact project validation
    /// is intentionally disk-backed and must occur at each action boundary.
    pub fn is_live(&self) -> bool {
        self.literature.as_ref().is_none_or(|l| l.is_live())
            && self.project.as_ref().is_none_or(|p| p.is_locally_live())
    }
    /// Exact current grant guard used both before and after each dispatch;
    /// the transports must also check this before sending data.
    pub fn authorized(&self) -> bool {
        self.is_live()
            && self.project.as_ref().is_none_or(|p| p.is_live())
            && self.is_live()
    }

    pub fn revoke(&self) -> Result<()> {
        // Attempt both regardless of failure in an individual audit write.
        let lit = self.literature.as_ref().map(NativeResearchLease::revoke).unwrap_or(Ok(()));
        let proj = self.project.as_ref().map(StudyToolLease::revoke).unwrap_or(Ok(()));
        lit.and(proj)
    }

    pub fn call_tool(&self,name:&str,args:&Value)->Result<Value>{
        ensure!(self.names.iter().any(|n|n==name) && self.authorized(), "session tool authorization unavailable");
        let result = if let Some(lit) = self.literature.as_ref().filter(|l| l.tool_names().iter().any(|n|n==name)) {
            lit.call_tool(name,args)?
        } else if let Some(project) = self.project.as_ref().filter(|p| p.tool_names().iter().any(|n|n==name)) {
            project.call_tool(name,args)?
        } else {
            bail!("tool is not authorized")
        };
        ensure!(self.authorized(),"research authority changed before result release");
        Ok(result)
    }
}
