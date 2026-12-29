//! The native browser share grant is a draft-only binding to one immutable
//! owner-selected snapshot. It carries no extension credential or navigation
//! authority; the content is never inserted into the agent's initial prompt.
use super::*;
use litshop_capture::browser_session::BrowserSelection;
use litshop_research::browser_tools::{BrowserCallReview, BrowserToolReview};
use serde_json::{json, Value};

pub(super) type BrowserReviewer = Arc<dyn Fn(BrowserCallReview) -> Result<bool> + Send + Sync>;

pub(super) fn prepare(
    selection: BrowserSelection,
    profile: &AgentProfile,
    mode: ResearchMode,
    label: &str,
) -> Result<BrowserToolReview> {
    let ceiling = profile.tool_ceiling();
    anyhow::ensure!(
        profile.allows_research(mode.write(), mode.xml(), false),
        i18n::text("agent.settings.policy-denied")
    );
    let names = [
        litshop_research::browser_tools::LIST_TOOL,
        litshop_research::browser_tools::READ_TOOL,
        litshop_research::browser_tools::IDENTIFIERS_TOOL,
        litshop_research::browser_tools::LINKS_TOOL,
        litshop_research::browser_tools::NAVIGATION_TOOL,
    ]
    .into_iter()
    .filter(|name| ceiling.contains(*name)
        && (!matches!(*name,litshop_research::browser_tools::LINKS_TOOL|litshop_research::browser_tools::NAVIGATION_TOOL)||selection.page().navigation_supported())
        && (*name!=litshop_research::browser_tools::NAVIGATION_TOOL||mode.write())
        && (!mode.xml() || litshop_plugins::research_xml::XML_RESEARCH_TOOLS.contains(name)))
    .map(str::to_owned)
    .collect::<Vec<_>>();
    anyhow::ensure!(!names.is_empty(), i18n::text("agent.settings.tool-empty"));
    BrowserToolReview::prepare(selection, &names, label)
}

/// This projection is owner-local, includes every scalar exactly, and is not
/// a tool result or setup prompt. Raw pairing and tab IDs are never presented
/// to the model. If the display budget cannot represent all content, refuse.
pub(super) fn owner_scope(review: &BrowserToolReview) -> Result<Value> {
    let page = review.page();
    let value = json!({
        "origin":page.origin(), "title":page.title(),
        "sha256":review.sha256(), "text":page.text(),
        "tools":review.tool_definitions(), "data_is_untrusted":true,
        "snapshot_only":!review.tool_definitions().iter().any(|d|d["name"]==litshop_research::browser_tools::NAVIGATION_TOOL), "navigation_source":page.navigation_source(),"reviewed_links":page.navigation_links(), "each_disclosure_requires_confirmation":true, "navigation_requires_extension_owner_confirmation":true,
    });
    anyhow::ensure!(
        agent_review_view::exact_json(&value).len() <= 100 * 1024,
        i18n::text("research.project.review-limit")
    );
    Ok(value)
}
pub(super) fn action_document(review: &BrowserCallReview) -> Value {
    let mut value=json!({
        "session":review.session_label(), "tool":review.tool(),
        "page_sha256":review.page_sha256(), "page_title":review.page_title(),
        "page_origin":review.page_origin(),
    });
    value[if review.tool()==litshop_research::browser_tools::NAVIGATION_TOOL{"proposed_navigation"}else{"exact_result"}]=review.payload().clone();value
}

pub(super) fn reviewer(callback: workspace_review_ui::ExternalReviewer) -> BrowserReviewer {
    Arc::new(move |review| callback(review.session_label(), action_document(&review), review.deadline()))
}
impl AgentWindow {
    pub(super) fn render_browser_selection(&self,c:&Conversation,cx:&mut Context<Self>)->impl IntoElement {
        let selected=crate::browser_connector_ui::selected_browser_page(&self.library_root,cx);
        let stale=c.browser_share.as_ref().is_some_and(|s|!s.current());
        let bound=c.browser_share.is_some();
        let id=c.id.clone();
        let icon="browser";
        let label=i18n::selected(i18n::action(if stale{"research.browser.stale"}else{"research.browser.scope"}),bound&&!stale);
        ds::action("agent-browser-share",icon,label,true)
            .when(!bound&&selected.is_none(),|d|d.opacity(0.45))
            .on_click(cx.listener(move|this,_,_,cx|{
                let r=(||->Result<()>{
                    let currently_shared=crate::browser_connector_ui::selected_browser_page(&this.library_root,cx);
                    anyhow::ensure!(this.active==id,i18n::text("agent.review-expired"));
                    let c=this.conversations.get_mut(&id).context(i18n::text("agent.review-expired"))?;
                    anyhow::ensure!(!c.connected&&!c.busy&&c.messages.is_empty()&&c.local_history.is_none()&&c.research_mode!=ResearchMode::None,i18n::text("research.new-only"));
                    match &c.browser_share {
                        Some(bound) if bound.current()||currently_shared.is_none()=>{c.browser_share=None;c.browser_context=None;}
                        _=>{c.browser_share=Some(currently_shared.context(i18n::text("research.browser.required"))?);}
                    }
                    if c.browser_share.is_some()&&c.project_binding.is_none(){c.research_scope=ResearchScopeChoice::ExternalOnly;}
                    else if c.browser_share.is_none()&&c.mcp_selections.is_empty()&&c.research_scope==ResearchScopeChoice::ExternalOnly{
                        c.research_scope=if c.public_search.is_some(){ResearchScopeChoice::PublicOnly}else{ResearchScopeChoice::Selected};
                    }
                    this.clear_review();Ok(())
                })();
                this.report(r,cx);
            }))
    }
}
