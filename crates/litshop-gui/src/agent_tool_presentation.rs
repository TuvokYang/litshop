//! UI-only semantic registry shared by transcript receipts and settings.
//! It never grants authority; the exact Rust tool catalog and profile
//! permission boundaries remain authoritative.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum ToolGroup { Literature, Source, Research, Workspace, Network, External }
impl ToolGroup{
    pub(super) const ALL:[Self;6]=[Self::Literature,Self::Source,Self::Research,Self::Workspace,Self::Network,Self::External];
    pub(super) fn key(self)->&'static str{match self{
        Self::Literature=>"agent.tools.group.literature",Self::Source=>"agent.tools.group.source",
        Self::Research=>"agent.tools.group.research",Self::Workspace=>"agent.tools.group.workspace",
        Self::Network=>"agent.tools.group.network",Self::External=>"agent.tools.group.external",
    }}
    pub(super) fn icon(self)->&'static str{match self{Self::Literature=>"lit-unit",Self::Source=>"quote",Self::Research=>"research",Self::Workspace=>"folder",Self::Network=>"search",Self::External=>"plug"}}
}
#[derive(Clone,Copy)]
pub(super) struct ToolPresentation {pub name:&'static str,pub group:ToolGroup,pub label:&'static str,pub icon:&'static str}
macro_rules! tool{($name:literal,$group:ident,$label:literal,$icon:literal)=>{ToolPresentation{name:$name,group:ToolGroup::$group,label:$label,icon:$icon}}}
pub(super) const TOOLS:&[ToolPresentation]=&[
    tool!("search_library",Literature,"agent.tool.search","search"),
    tool!("get_item",Literature,"agent.tool.item","lit-unit"),
    tool!("add_item",Literature,"agent.tool.create","add"),
    tool!("update_item",Literature,"agent.tool.metadata","compose"),
    tool!("delete_item",Literature,"agent.tool.delete-item","trash"),
    tool!("update_tags",Literature,"agent.tool.tags","bookmark"),
    tool!("add_note",Literature,"agent.tool.note","note"),
    tool!("list_item_children",Literature,"agent.tool.children","list"),
    tool!("update_note_text",Literature,"agent.tool.edit-note","compose"),
    tool!("update_annotation_comment",Literature,"agent.tool.edit-annotation","highlight"),
    tool!("get_citation_metadata",Source,"agent.tool.citation-metadata","quote"),
    tool!("export_bibliography",Source,"agent.tool.bibliography","export"),
    tool!("get_verified_excerpt",Source,"agent.tool.excerpt","quote"),
    tool!("get_attachment_info",Source,"agent.tool.attachment","attachment"),
    tool!("get_attachment_excerpt",Source,"agent.tool.attachment-text","document"),
    tool!("read_pdf_region",Source,"agent.tool.pdf-region","search"),
    tool!("add_evidence_note",Literature,"agent.tool.evidence-add","note"),
    tool!("read_evidence_receipt_quote",Source,"agent.tool.evidence-quote","quote"),
    tool!("verify_evidence_note",Source,"agent.tool.evidence-verify","check"),
    tool!("find_attachment_text",Source,"agent.tool.attachment-find","search"),
    tool!("complete",Research,"lifecycle.complete","check"),
    tool!("ask_question",Research,"lifecycle.question","chat"),
    tool!("phase_report",Research,"lifecycle.phase","note"),
    tool!("get_study_project",Research,"agent.tool.study-project","research"),
    tool!("list_study_references",Research,"agent.tool.study-list","list"),
    tool!("get_study_reference",Research,"agent.tool.study-reference","link"),
    tool!("list_study_reference_candidates",Research,"agent.tool.reference-candidates","list"),
    tool!("link_study_reference",Research,"agent.tool.reference-link","link"),
    tool!("search_research_results",Research,"agent.tool.result-search","search"),
    tool!("read_research_result",Research,"agent.tool.result-read","document"),
    tool!("prepare_research_result",Research,"agent.tool.result-prepare","note"),
    tool!("link_research_result",Research,"agent.tool.result-link","link"),
    tool!("replace_study_reference",Research,"agent.tool.reference-replace","sync"),
    tool!("inspect_study_task_dependencies",Research,"agent.tool.dependencies","list"),
    tool!("list_study_task_checkpoints",Research,"agent.tool.checkpoints","history"),
    tool!("delegate_study_task",Research,"study.task.delegate","agent"),
    tool!("append_study_task_checkpoint",Research,"agent.tool.checkpoint-add","note"),
    tool!("list_study_tasks",Research,"agent.tool.todo-list","list"),
    tool!("get_study_task",Research,"agent.tool.todo-task","note"),
    tool!("list_study_task_history",Research,"agent.tool.todo-history","history"),
    tool!("add_study_task",Research,"agent.tool.todo-add","add"),
    tool!("update_study_task",Research,"agent.tool.todo-update","compose"),
    tool!("invalidate_study_task",Research,"agent.tool.todo-invalidate","close"),
    tool!("list_workspace",Workspace,"agent.tool.workspace-list","folder"),
    tool!("read_workspace_file",Workspace,"agent.tool.workspace-read","document"),
    tool!("create_workspace_directory",Workspace,"agent.tool.workspace-mkdir","folder-add"),
    tool!("write_workspace_file",Workspace,"agent.tool.workspace-write","compose"),
    tool!("delete_workspace_file",Workspace,"agent.tool.workspace-delete","trash"),
    tool!("inspect_workspace_cleanup_candidate",Workspace,"agent.tool.workspace-cleanup-inspect","search"),
    tool!("verify_workspace_artifact",Workspace,"agent.tool.workspace-verify","check"),
    tool!("list_workspace_transactions",Workspace,"agent.tool.workspace-history","history"),
    tool!("restore_workspace_file",Workspace,"agent.tool.workspace-restore","undo"),
    tool!("search_public_literature",Network,"research.public.scope","search"),
    tool!("search_missing_reference",Network,"research.acquisition.search","search"),
    tool!("stage_reference_pdf",Network,"research.acquisition.stage","download"),
    tool!("commit_reference_acquisition",Research,"research.acquisition.commit","link"),
    tool!("list_selected_browser_page",External,"research.browser.list","browser"),
    tool!("read_selected_browser_page",External,"research.browser.read","document"),
    tool!("find_selected_browser_identifiers",External,"research.browser.identifiers","link"),
    tool!("list_selected_browser_links",External,"research.browser.links","link"),
    tool!("request_selected_browser_navigation",External,"research.browser.navigate","popout"),
    tool!("call_reviewed_mcp_tool",External,"research.mcp.call","plug"),
    tool!("read_reviewed_mcp_resource",External,"research.mcp.read","link"),
];
pub(super) fn presentation(name:&str)->Option<&'static ToolPresentation>{TOOLS.iter().find(|t|t.name==name)}
#[cfg(test)]
mod tests{
    use super::*;
    use litshop_plugins::agent_profiles::*;
    use std::collections::BTreeSet;
    #[test]fn exact_supported_tool_registry_has_one_group_per_name(){
        let backend: BTreeSet<&str>=LEGACY_READ_TOOLS.iter().chain(LEGACY_WRITE_TOOLS).chain(CHILD_READ_TOOLS).chain(CHILD_WRITE_TOOLS).chain(RECOVERABLE_DELETE_TOOLS).chain(CITATION_READ_TOOLS).chain(EVIDENCE_READ_TOOLS).chain(EVIDENCE_WRITE_TOOLS).chain(TODO_READ_TOOLS).chain(TODO_WRITE_TOOLS).chain(REFERENCE_READ_TOOLS).chain(REFERENCE_WRITE_TOOLS).chain(RESULT_PROPOSAL_TOOLS).chain(PROJECT_READ_TOOLS).chain(WORKSPACE_READ_TOOLS).chain(WORKSPACE_WRITE_TOOLS).chain(PUBLIC_NETWORK_TOOLS).chain(ACQUISITION_TOOLS).chain(BROWSER_TOOLS).chain(OUTBOUND_MCP_TOOLS).chain(LIFECYCLE_TOOLS).copied().collect();
        let ui=TOOLS.iter().map(|t|t.name).collect::<BTreeSet<_>>();
        assert_eq!(ui,backend);assert_eq!(TOOLS.len(),ui.len());
        for group in ToolGroup::ALL{assert!(TOOLS.iter().any(|t|t.group==group));}
    }
}
