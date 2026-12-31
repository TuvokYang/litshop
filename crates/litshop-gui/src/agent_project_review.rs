//! Owner-side project consent. The selected project is a draft binding, never
//! process data. Only explicitly allowed native tool calls can disclose the
//! immutable reviewed retained citation snapshot; live literature is a separate
//! grant and is always intersected with currently active reference identities.
use super::*;
use litshop_research::{
    study_project::{ReferenceStatus, StudyProject, StudySnapshot},
    study_tools::StudyToolReview,
    study_todo_tools::StudyTodoReview,
    study_reference_tools::{StudyReferenceReview,StudyReferenceCommitNotice},
    study_workspace_tools::StudyWorkspaceToolReview,
    ResearchGrantReview, ResearchHost, ResearchSessionLease,
};
use serde_json::{json, Value};
use std::path::Path;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct ProjectBinding {
    pub(super) root: PathBuf,
    pub(super) id: String,
    pub(super) generation: u64,
    pub(super) name: String,
}
impl ProjectBinding {
    pub(super) fn from_snapshot(root:&Path,snapshot:&StudySnapshot)->Self{
        Self{root:root.to_owned(),id:snapshot.id.clone(),generation:snapshot.generation,name:snapshot.name.clone()}
    }
}

pub(super) struct SessionReview{
    pub(super) mode:ResearchMode,
    pub(super) binding:Option<ProjectBinding>,
    pub(super) public_context:Option<ProjectBinding>,
    pub(super) mcp_selections:Vec<litshop_research::outbound_mcp::McpSelection>,
    pub(super) mcp_context:Option<ProjectBinding>,
    pub(super) browser_share:Option<litshop_capture::browser_session::BrowserSelection>,
    pub(super) browser_context:Option<ProjectBinding>,
    ptc:Option<litshop_research::study_ptc::PtcSnapshot>,
    literature:Option<ResearchGrantReview>,
    project:Option<StudyToolReview>,
    workspace:Option<StudyWorkspaceToolReview>,
    todo:Option<StudyTodoReview>,
    references:Option<StudyReferenceReview>,
    acquisition:Option<(litshop_research::study_acquisition::AcquisitionReview,String)>,
    public:Option<litshop_research::public_search::PublicSearchReview>,
    mcp:Option<litshop_research::outbound_mcp::OutboundMcpReview>,
    browser:Option<litshop_research::browser_tools::BrowserToolReview>,
    pub(super) prompt:String,
    project_disclosure:Option<Value>,
    workspace_disclosure:Option<Value>,
}
impl SessionReview{
    pub(super) fn definitions(&self)->Vec<Value>{
        let mut defs=self.literature.as_ref().map(ResearchGrantReview::tool_definitions).unwrap_or_default();
        if let Some(project)=&self.project {defs.extend_from_slice(project.tool_definitions());}
        if let Some(workspace)=&self.workspace {defs.extend_from_slice(workspace.tool_definitions());}
        if self.public.is_some(){defs.push(litshop_research::public_search::definition());}
        if let Some(g)=&self.mcp{defs.extend_from_slice(g.tool_definitions());}
        if let Some(g)=&self.browser{defs.extend_from_slice(g.tool_definitions());}
        if let Some(todo)=&self.todo {defs.extend_from_slice(todo.tool_definitions());}
        if let Some(references)=&self.references{defs.extend_from_slice(references.tool_definitions());}
        if let Some((review,_))=&self.acquisition{defs.extend(review.tool_definitions());}
        if let Some(s)=&self.ptc {defs.extend(s.definitions().cloned());}
        defs
    }
    pub(super) fn owner_scope(&self,mode:ResearchMode)->Result<Value>{
        Ok(json!({
            "mode":i18n::text(mode.key()),
            "session":self.literature.as_ref().map(|g|g.session_label()).or_else(||self.project.as_ref().map(|g|g.session_label())),
            "scopes":self.literature.as_ref().map(|g|g.scope()),
            "library_scope":self.literature.as_ref().map(|g|g.scope_details()),
            "tools":self.definitions().iter().map(|d|d["name"].clone()).collect::<Vec<_>>()
        }))
    }
    pub(super) fn owner_project(&self)->Result<Option<Value>>{
        Ok(self.project_disclosure.clone())
    }
    pub(super) fn owner_workspace(&self)->Result<Option<Value>>{
        Ok(self.workspace_disclosure.clone())
    }
    pub(super) fn workspace_scope_details(&self)->Option<Value>{
        self.workspace.as_ref().map(|g|json!({
            "project_id":g.snapshot().id,
            "generation":g.snapshot().generation,
            "workspace_root":g.workspace_root().to_str().expect("validated UTF-8 root"),
            "rights":g.rights(),
            "tools":g.tool_names()
        }))
    }
    pub(super) fn public_provider(&self)->Option<litshop_capture::literature_search::SearchProvider>{self.public.as_ref().map(|p|p.provider()).or_else(||self.acquisition.as_ref().map(|(g,_)|g.provider()))}
    pub(super) fn owner_public(&self)->Option<Value>{
        let mut value=if let Some(p)=&self.public{
            json!({"provider":p.provider().label(),"endpoint":p.endpoint(),"network_route":p.route_summary(),"max_calls":p.max_calls(),"per_query_confirmation":true,"lease_minutes":30,"query_limit":512,"result_limit":10})
        }else if let Some((g,_))=&self.acquisition{
            json!({"provider":g.provider().label(),"endpoint":g.provider().endpoint(),"network_route":g.route_summary(),"missing_reference_queries_only":true})
        }else{return None};
        if let Some((g,_))=&self.acquisition{value["missing_reference_recovery"]=json!({"reviewed_reference_ids":g.reviewed_reference_ids(),"provider":g.provider().label(),"route":g.route_summary(),"public_pdf_provider":g.tool_names().iter().any(|n|n==litshop_plugins::acquisition_wire::STAGE).then_some("arXiv"),"other_sources":"manual browser capture","explicit_public_pdf_review":g.tool_names().iter().any(|n|n==litshop_plugins::acquisition_wire::STAGE),"explicit_library_commit":g.tool_names().iter().any(|n|n==litshop_plugins::acquisition_wire::COMMIT),"tools":g.tool_names()});}
        Some(value)
    }
    pub(super) fn has_acquisition(&self)->bool{self.acquisition.is_some()}
    pub(super) fn has_mcp(&self)->bool{self.mcp.is_some()}
    pub(super) fn owner_mcp(&self)->Option<Value>{self.mcp.as_ref().map(|g|g.owner_scope().clone())}
    pub(super) fn has_browser(&self)->bool{self.browser.is_some()}
    pub(super) fn owner_browser(&self)->Result<Option<Value>>{self.browser.as_ref().map(browser_review::owner_scope).transpose()}
    pub(super) fn has_references(&self)->bool{self.references.is_some()}
    pub(super) fn owner_references(&self)->Option<Value>{self.references.as_ref().map(|g|g.owner_scope().clone())}
    pub(super) fn has_todo(&self)->bool{self.todo.is_some()}
    pub(super) fn owner_todo(&self)->Option<Value>{self.todo.as_ref().map(|g|g.owner_scope().clone())}
    pub(super) fn has_workspace(&self)->bool{self.workspace.is_some()}
    pub(super) fn approve(self,host:Option<&ResearchHost>)->Result<ResearchSessionLease>{
        anyhow::ensure!(self.workspace.is_none(),i18n::text("workspace.review.required"));
        self.approve_with_reviewers(host,None,None)
    }
    pub(super) fn approve_with_workspace(self,host:Option<&ResearchHost>,reviewer:workspace_review_ui::WorkspaceReviewer)->Result<ResearchSessionLease>{
        self.approve_with_reviewers(host,Some(reviewer),None)
    }
    pub(super) fn approve_with_reviewers(self,host:Option<&ResearchHost>,reviewer:Option<workspace_review_ui::WorkspaceReviewer>,public_reviewer:Option<workspace_review_ui::PublicReviewer>)->Result<ResearchSessionLease>{
        self.approve_with_external_reviewers(host,reviewer,public_reviewer,None)
    }
    pub(super) fn approve_with_external_reviewers(self,host:Option<&ResearchHost>,reviewer:Option<workspace_review_ui::WorkspaceReviewer>,public_reviewer:Option<workspace_review_ui::PublicReviewer>,mcp_reviewer:Option<workspace_review_ui::McpReviewer>)->Result<ResearchSessionLease>{
        self.approve_with_capability_reviewers(host,reviewer,public_reviewer,mcp_reviewer,None)
    }
    pub(super) fn approve_with_capability_reviewers(self,host:Option<&ResearchHost>,reviewer:Option<workspace_review_ui::WorkspaceReviewer>,public_reviewer:Option<workspace_review_ui::PublicReviewer>,mcp_reviewer:Option<workspace_review_ui::McpReviewer>,browser_reviewer:Option<browser_review::BrowserReviewer>)->Result<ResearchSessionLease>{
        self.approve_with_todo_reviewer(host,reviewer,public_reviewer,mcp_reviewer,browser_reviewer,None)
    }
    pub(super) fn approve_with_todo_reviewer(self,host:Option<&ResearchHost>,reviewer:Option<workspace_review_ui::WorkspaceReviewer>,public_reviewer:Option<workspace_review_ui::PublicReviewer>,mcp_reviewer:Option<workspace_review_ui::McpReviewer>,browser_reviewer:Option<browser_review::BrowserReviewer>,todo_reviewer:Option<workspace_review_ui::ExternalReviewer>)->Result<ResearchSessionLease>{
        self.approve_with_reference_reviewers(host,reviewer,public_reviewer,mcp_reviewer,browser_reviewer,todo_reviewer,None,None)
    }
    pub(super) fn approve_with_reference_reviewers(self,host:Option<&ResearchHost>,reviewer:Option<workspace_review_ui::WorkspaceReviewer>,public_reviewer:Option<workspace_review_ui::PublicReviewer>,mcp_reviewer:Option<workspace_review_ui::McpReviewer>,browser_reviewer:Option<browser_review::BrowserReviewer>,todo_reviewer:Option<workspace_review_ui::ExternalReviewer>,reference_reviewer:Option<workspace_review_ui::ExternalReviewer>,commit_observer:Option<mpsc::Sender<StudyReferenceCommitNotice>>)->Result<ResearchSessionLease>{
        self.approve_with_acquisition_reviewers(host,reviewer,public_reviewer,mcp_reviewer,browser_reviewer,todo_reviewer,reference_reviewer,commit_observer,None)
    }
    pub(super) fn approve_with_acquisition_reviewers(self,host:Option<&ResearchHost>,reviewer:Option<workspace_review_ui::WorkspaceReviewer>,public_reviewer:Option<workspace_review_ui::PublicReviewer>,mcp_reviewer:Option<workspace_review_ui::McpReviewer>,browser_reviewer:Option<browser_review::BrowserReviewer>,todo_reviewer:Option<workspace_review_ui::ExternalReviewer>,reference_reviewer:Option<workspace_review_ui::ExternalReviewer>,commit_observer:Option<mpsc::Sender<StudyReferenceCommitNotice>>,acquisition_reviewer:Option<workspace_review_ui::ExternalReviewer>)->Result<ResearchSessionLease>{


        // Consume each exact review before constructing one dispatch
        // authority. A failed later approval leaves no externally usable
        // lease. Workspace root lock is retained by the provider, never
        // weakened or shared to avoid a busy refusal.
        let project=self.project.map(|g|g.approve(true)).transpose()?;
        let literature=self.literature.map(|g|host.context(i18n::text("research.service-required"))?.issue(g,true)).transpose()?;
        let workspace=self.workspace.map(|g|{
            let callback=reviewer.context(i18n::text("workspace.review.required"))?;
            g.approve(true,move |review|callback(review))
        }).transpose()?;
        let public=self.public.map(|g|{let callback=public_reviewer.context(i18n::text("research.public.required"))?;g.approve(true,move|r|callback(r))}).transpose()?;
        let mcp=self.mcp.map(|g|{let callback=mcp_reviewer.context(i18n::text("research.mcp.required"))?;g.approve(true,move|r|callback(r))}).transpose()?;
        let browser=self.browser.map(|g|{let callback=browser_reviewer.context(i18n::text("research.browser.required"))?;g.approve(true,move|r|callback(r))}).transpose()?;
        let todo=self.todo.map(|g|{
            let writes=g.tool_names().iter().any(|n|litshop_plugins::agent_profiles::TODO_WRITE_TOOLS.contains(&n.as_str()));
            anyhow::ensure!(!writes||todo_reviewer.is_some(),"TODO write review unavailable");
            g.approve(true,move|r|match &todo_reviewer{Some(callback)=>callback(r.session_label(),r.payload().clone(),r.deadline()),None=>Ok(false)})
        }).transpose()?;
        let acquisition=self.acquisition.map(|(review,label)|{
            let callback=acquisition_reviewer.context("Acquisition review unavailable")?;
            let writer=host.filter(|host|host.can_commit_acquisition()).cloned();
            if review.tool_names().iter().any(|n|n==litshop_plugins::acquisition_wire::COMMIT){anyhow::ensure!(writer.is_some(),"Acquisition writer unavailable");}
            let project_id=self.binding.as_ref().context("Acquisition project unavailable")?.id.clone();
            let notice=commit_observer.as_ref().context("Acquisition commit observer unavailable")?.clone();
            let review_label=label.clone();
            review.approve(true,move|tool,payload,deadline|{
                if !litshop_plugins::acquisition_wire::is_tool(tool){return Ok(false)}
                callback(&review_label,payload,deadline)
            },move|request|{
                let project_id=project_id.clone();let label=label.clone();let notice=notice.clone();
                writer.as_ref().context("Acquisition publication unavailable")?.commit_acquisition(request,move|value|{
                    if let Ok(receipt)=serde_json::from_value::<litshop_plugins::reference_wire::ReferenceCommitReceipt>(value.clone()){
                        if receipt.committed&&receipt.terminal&&receipt.requires_fresh_scope{
                            let _=notice.send(StudyReferenceCommitNotice{session_label:label.clone(),project_id:project_id.clone(),operation:litshop_plugins::acquisition_wire::COMMIT.into(),receipt});
                        }
                    }
                })
            })
        }).transpose()?;
        let references=self.references.map(|g|{
            let writes=g.tool_names().iter().any(|n|litshop_plugins::agent_profiles::REFERENCE_WRITE_TOOLS.contains(&n.as_str()));
            anyhow::ensure!(!writes||(reference_reviewer.is_some()&&commit_observer.is_some()),"Reference write review unavailable");
            g.approve(true,move|r|match &reference_reviewer{Some(callback)=>callback(r.session_label(),r.payload().clone(),r.deadline()),None=>Ok(false)},
                move|notice|{if let Some(tx)=&commit_observer{let _=tx.send(notice);}})
        }).transpose()?;
        let session=if let Some(a)=acquisition{
            if project.as_ref().is_some_and(|p|p.tool_names().is_empty())&&literature.is_none()&&workspace.is_none()
                &&public.is_none()&&mcp.is_none()&&browser.is_none()&&todo.is_none()&&references.is_none(){
                ResearchSessionLease::acquisition_only(project.context("Missing project")?,a)?
            }else{
                ResearchSessionLease::with_references(literature,project,workspace,public,mcp,browser,todo,references)?.with_acquisition(a)?
            }
        }else{ResearchSessionLease::with_references(literature,project,workspace,public,mcp,browser,todo,references)?};
        if let Some(pins)=self.ptc{session.with_ptc_tools(pins)}else{Ok(session)}
    }
}

fn attached_ids(snapshot:&StudySnapshot)->BTreeSet<String>{
    snapshot.references.iter().filter_map(|r|r.current())
        .filter(|version|version.status==ReferenceStatus::Attached)
        .map(|version|version.literature.unit_id.clone()).collect()
}

fn project_tool_names(profile:&AgentProfile,mode:ResearchMode)->BTreeSet<String>{
    if mode==ResearchMode::None{return BTreeSet::new();}
    let ceiling=profile.tool_ceiling();
    litshop_research::study_tools::study_tool_registry().iter().map(|d|d.name)
        .filter(|name|ceiling.contains(*name)&&(!mode.xml()||litshop_plugins::research_xml::XML_RESEARCH_TOOLS.contains(name)))
        .map(str::to_owned).collect()
}

fn workspace_tool_names(profile:&AgentProfile,mode:ResearchMode)->BTreeSet<String>{
    if mode==ResearchMode::None{return BTreeSet::new();}
    let ceiling=profile.tool_ceiling();
    litshop_plugins::agent_profiles::WORKSPACE_READ_TOOLS.iter().copied()
        .chain(litshop_plugins::agent_profiles::WORKSPACE_WRITE_TOOLS.iter().copied().filter(|_|mode.write()))
        .filter(|name|ceiling.contains(*name)&&(!mode.xml()||litshop_plugins::research_xml::XML_RESEARCH_TOOLS.contains(name)))
        .map(str::to_owned).collect()
}

/// The exact owner-visible projection of what the enabled project tools may
/// return (including every retained historical citation, when that tool is
/// enabled). A library path or workspace path is never part of this document
/// or the agent prompt. No silent truncation: outer launch-review byte limit
/// denies an oversized preview rather than authorizing invisible data.
fn project_disclosure(snapshot:&StudySnapshot,names:&[String],definitions:&[Value])->Result<Value>{
    let has=|name:&str|names.iter().any(|n|n==name);
    let mut value=json!({
        "project_id":snapshot.id,"generation":snapshot.generation,
        "active_literature_reference_ids":attached_ids(snapshot),
        "tools":definitions,
        "scope":"retained_reviewed_snapshot",
        "data_is_untrusted":true
    });
    if has("get_study_project"){
        value["project_metadata"]=json!({"name":snapshot.name,"description":snapshot.description,"reference_count":snapshot.references.len()});
    }
    if has("list_study_references"){
        value["current_references"]=Value::Array(snapshot.references.iter().map(|r|
            Ok(json!({"id":r.id,"history_count":r.history.len(),"current":r.current().context("invalid retained reference")?}))
        ).collect::<Result<Vec<_>>>()?);
    }
    if has("get_study_reference"){
        value["retained_history"]=serde_json::to_value(&snapshot.references)?;
    }
    Ok(value)
}

/// Immutable local request cloned once for the background launch review.
pub(super) struct GrantPreparation {
    pub(super) binding:LaunchReviewBinding,
    pub(super) project_snapshot:Option<StudySnapshot>,
    pub(super) library_root:PathBuf,
    pub(super) host:Option<ResearchHost>,
    pub(super) mcp_manager:Option<litshop_plugins::mcp_runtime::McpConnectionManager>,
}
impl GrantPreparation {
    /// Scheduler attempts may select an exact subset of the saved ceiling.
    /// Never allow the preparation to omit a selected name or add another.
    pub(super) fn prepare_exact(mut self,names:BTreeSet<String>)->Result<SessionReview>{
        anyhow::ensure!(!names.is_empty()&&names.is_subset(&self.binding.profile.tool_ceiling()),i18n::text("agent.settings.policy-denied"));
        // Scheduler attempts get exactly the requested base tools, not interactive profile pins.
        self.binding.profile.research_tools=Some(names.clone());
        let grant=self.prepare_inner(false)?;
        let actual=grant.definitions().iter().filter_map(|v|v["name"].as_str().map(str::to_owned)).collect::<BTreeSet<_>>();
        anyhow::ensure!(actual==names,i18n::text("agent.settings.policy-denied"));
        Ok(grant)
    }
    pub(super) fn prepare(self)->Result<SessionReview>{self.prepare_inner(true)}
    fn prepare_inner(self,interactive_ptc:bool)->Result<SessionReview>{
        let profile=&self.binding.profile;
        let mode=self.binding.mode;
        let scope=self.binding.scope;
        let context=&self.binding.context;
        let label=format!("Research {}",self.binding.local_id);
        let mut availability_disclosure=None;
        let mut combined=SessionReview{mode,binding:self.binding.project.clone(),public_context:self.binding.public_context.clone(),mcp_selections:self.binding.mcp_selections.clone(),mcp_context:self.binding.mcp_context.clone(),browser_share:self.binding.browser_share.clone(),browser_context:self.binding.browser_context.clone(),ptc:None,literature:None,project:None,workspace:None,todo:None,references:None,acquisition:None,public:None,mcp:None,browser:None,prompt:String::new(),project_disclosure:None,workspace_disclosure:None};
        if let Some(provider)=self.binding.public_search{
            anyhow::ensure!(profile.allows_research(mode.write(),mode.xml(),false),i18n::text("agent.settings.policy-denied"));
            let ceiling=profile.tool_ceiling();
            if ceiling.contains(litshop_research::public_search::TOOL_NAME){
                combined.public=Some(litshop_research::public_search::PublicSearchReview::prepare(provider,&label)?);
            }else{
                anyhow::ensure!(interactive_ptc&&mode.write()&&self.binding.project.is_some()&&ceiling.contains(litshop_plugins::acquisition_wire::SEARCH),
                    i18n::text("agent.settings.policy-denied"));
            }
        }
        if !self.binding.mcp_selections.is_empty(){
            use litshop_research::outbound_mcp::{CALL_TOOL,READ_RESOURCE,OutboundMcpReview};
            let ceiling=profile.tool_ceiling();
            anyhow::ensure!(profile.allows_research(mode.write(),mode.xml(),false)&&self.binding.mcp_selections.iter().all(|s|if s.is_tool(){mode.write()&&ceiling.contains(CALL_TOOL)}else{ceiling.contains(READ_RESOURCE)}),i18n::text("agent.settings.policy-denied"));
            let manager=self.mcp_manager.context(i18n::text("research.mcp.required"))?;
            combined.mcp=Some(OutboundMcpReview::prepare(manager,&label,self.binding.mcp_selections.clone())?);
        }
        if let Some(selection)=self.binding.browser_share.clone(){combined.browser=Some(browser_review::prepare(selection,profile,mode,&label)?);}
        if let Some(binding)=&self.binding.project{
            // A project intersection is never a whole-library permission,
            // even when the user chooses all currently attached references.
            anyhow::ensure!(profile.allows_research(mode.write(),mode.xml(),false),i18n::text("agent.settings.policy-denied"));
            let snapshot=self.project_snapshot.as_ref().context(i18n::text("research.project.required"))?;
            anyhow::ensure!(ProjectBinding::from_snapshot(&binding.root,snapshot)==*binding,i18n::text("research.project.stale"));
            let project=StudyProject::open(&binding.root,&self.library_root)?;
            let names=project_tool_names(profile,mode);
            let review=if names.is_empty(){StudyToolReview::prepare_scope_only(&project,&label)?}
                else{StudyToolReview::prepare(&project,&label,&names)?};
            anyhow::ensure!(review.snapshot()==snapshot,i18n::text("research.project.stale"));
            anyhow::ensure!(scope!=ResearchScopeChoice::PublicOnly&&scope!=ResearchScopeChoice::ExternalOnly,i18n::text("research.public.required"));
            // Only a selected, actually available provider and explicit
            // profile ceiling can advertise acquisition. Outside arXiv the
            // session obtains metadata search only, never download/commit.
            let availability=litshop_research::study_acquisition::probe_reference_availability(&project,snapshot)?;
            if interactive_ptc && mode.write()
                && let Some(provider)=self.binding.public_search
                && !availability.recoverable_reference_ids.is_empty()
            {
                use litshop_plugins::acquisition_wire::{SEARCH,STAGE,COMMIT};
                let ceiling=profile.tool_ceiling();let mut selected=BTreeSet::new();
                if ceiling.contains(SEARCH){
                    selected.insert(SEARCH.to_owned());
                    if provider==litshop_capture::literature_search::SearchProvider::Arxiv
                        &&ceiling.contains(STAGE)&&ceiling.contains(COMMIT)&&self.host.as_ref().is_some_and(ResearchHost::can_commit_acquisition){
                        selected.insert(STAGE.to_owned());selected.insert(COMMIT.to_owned());
                    }
                    combined.acquisition=Some((litshop_research::study_acquisition::AcquisitionReview::prepare(&project,snapshot,provider,&label)?.restrict(&selected)?,label.clone()));
                }
            }
            if scope!=ResearchScopeChoice::ProjectOnly{
                let literature_names=allowed_literature_tools(profile,mode,false)?;
                if !literature_names.is_empty(){
                    let ids=availability.live_attached_unit_ids.clone();
                    let selected_absent_only=scope==ResearchScopeChoice::Selected
                        &&!context.selected_ids.is_empty()
                        &&context.selected_ids.is_subset(&availability.absent_attached_unit_ids);
                    if ids.is_empty()||selected_absent_only{
                        // A missing-only project has no attached literature
                        // grant. Recovery is still available, separately
                        // reviewed and visible in this exact launch catalog.
                        anyhow::ensure!(combined.acquisition.is_some(),i18n::text("research.project.no-active"));
                    }else{
                        let host=self.host.as_ref().context(i18n::text("research.service-required"))?;
                        combined.literature=Some(host.prepare_project_intersection(mode.write(),&label,scope.request(context)?,&ids,&literature_names)?);
                    }
                }
            }
            if self.binding.workspace{
                let names=workspace_tool_names(profile,mode);
                anyhow::ensure!(!names.is_empty(),i18n::text("workspace.review.no-tools"));
                let workspace=StudyWorkspaceToolReview::prepare(&project,&label,&names)?;
                anyhow::ensure!(workspace.snapshot()==review.snapshot(),i18n::text("research.project.stale"));
                let root=workspace.workspace_root().to_str().context("workspace path cannot be represented exactly")?;
                combined.workspace_disclosure=Some(json!({
                    "project_id":snapshot.id,
                    "generation":snapshot.generation,
                    "workspace_root":root,
                    "rights":workspace.rights(),
                    "tools":workspace.tool_definitions(),
                    "mutations_require_separate_review":true
                }));
                combined.workspace=Some(workspace);
            }
            let todo_names=litshop_research::study_todo_tools::study_todo_tool_registry().iter()
                .filter(|d|(!d.requires_write||mode.write())&&profile.tool_ceiling().contains(d.name)&&(!mode.xml()||litshop_plugins::research_xml::XML_RESEARCH_TOOLS.contains(&d.name)))
                .map(|d|d.name.to_owned()).collect::<BTreeSet<_>>();
            if !todo_names.is_empty(){
                let todo=StudyTodoReview::prepare(&project,&label,&todo_names)?;
                anyhow::ensure!(todo.project_snapshot()==review.snapshot(),i18n::text("research.project.stale"));
                combined.todo=Some(todo);
            }
            let reference_names=litshop_research::study_reference_tools::study_reference_tool_registry().iter()
                .filter(|d|(!d.requires_write||mode.write())&&profile.tool_ceiling().contains(d.name)&&(!mode.xml()||litshop_plugins::research_xml::XML_RESEARCH_TOOLS.contains(&d.name)))
                .map(|d|d.name.to_owned()).collect::<BTreeSet<_>>();
            let candidates_selected=if combined.acquisition.is_some(){
                context.selected_ids.difference(&availability.absent_attached_unit_ids).cloned().collect::<BTreeSet<_>>()
            }else{context.selected_ids.clone()};
            if !reference_names.is_empty()&&!(combined.acquisition.is_some()&&candidates_selected.is_empty()){
                // Physical-old-UUID absence never becomes a live candidate;
                // unrelated selected candidates still require independent exact review.
                let candidates=StudyReferenceReview::prepare(&project,&label,&candidates_selected,&reference_names)?;
                anyhow::ensure!(candidates.project_snapshot()==review.snapshot(),i18n::text("research.project.stale"));
                combined.references=Some(candidates);
            }
            if interactive_ptc{
                use litshop_research::study_ptc_pins as pins;
                combined.ptc=pins::review(&pins::default_path()?,&project,&profile.id)?;
            }
            availability_disclosure=Some(availability);
            combined.project=Some(review);
        }else{
            anyhow::ensure!(!self.binding.workspace,i18n::text("research.project.required"));
            anyhow::ensure!(scope!=ResearchScopeChoice::ProjectOnly,i18n::text("research.project.required"));
            if scope==ResearchScopeChoice::PublicOnly{anyhow::ensure!(combined.public.is_some(),i18n::text("research.public.required"));}
            else if scope==ResearchScopeChoice::ExternalOnly{anyhow::ensure!(combined.mcp.is_some()||combined.browser.is_some(),i18n::text("research.browser.required"));}
            else{
                let names=effective_tool_names(profile,mode,scope==ResearchScopeChoice::Library)?;
                let host=self.host.as_ref().context(i18n::text("research.service-required"))?;
                combined.literature=Some(host.prepare_restricted(mode.write(),&label,scope.request(context)?,&names)?);
            }
        }
        if self.binding.public_search.is_some(){anyhow::ensure!(combined.public_provider()==self.binding.public_search,i18n::text("agent.settings.policy-denied"));}
        anyhow::ensure!(!combined.definitions().is_empty(),i18n::text("agent.settings.tool-empty"));
        // Reject excessively large disclosures before the foreground begins
        // constructing a native review. Keep the exact document cached.
        if let Some(project)=combined.project.as_ref(){
            let mut visible=project_disclosure(project.snapshot(),project.tool_names(),project.tool_definitions())?;
            if let Some(a)=availability_disclosure{
                visible["active_literature_reference_ids"]=json!(a.live_attached_unit_ids);
                visible["original_uuid_absent_unit_ids"]=json!(a.absent_attached_unit_ids);
                visible["unverified_literature_unit_ids"]=json!(a.unavailable_attached_unit_ids);
            }
            anyhow::ensure!(serde_json::to_vec(&visible)?.len()<=112*1024,i18n::text("research.project.review-limit"));
            combined.project_disclosure=Some(visible);
        }
        Ok(combined)
    }
}

impl AgentWindow {
    pub(super) fn toggle_project_grant(&mut self)->Result<()>{
        let current=self.project_ui.current_binding();
        let c=self.conversations.get_mut(&self.active).context("conversation missing")?;
        anyhow::ensure!(!c.connected&&!c.busy&&c.messages.is_empty()&&c.local_history.is_none()&&c.research_mode!=ResearchMode::None,
            i18n::text("research.new-only"));
        match (&c.project_binding,&current){
            (Some(old),Some(now)) if old!=now=>{
                // Explicit stale-project button rebinds the current project,
                // then requires a completely new launch review.
                c.project_binding=current;
                c.research_scope=ResearchScopeChoice::ProjectOnly;
            }
            (Some(_),_)=>{
                c.project_binding=None;
                c.research_scope=if !c.mcp_selections.is_empty()||c.browser_share.is_some(){ResearchScopeChoice::ExternalOnly}else if c.public_search.is_some(){ResearchScopeChoice::PublicOnly}else{ResearchScopeChoice::ProjectOnly};
                // Do not silently broaden a project-only scope to whole
                // library. An owner must explicitly select a literature scope.
            }
            (None,Some(_))=>{
                c.project_binding=current;
                c.research_scope=ResearchScopeChoice::ProjectOnly;
            }
            (None,None)=>anyhow::bail!(i18n::text("research.project.select-first")),
        }
        // A newly selected or removed project starts with workspace off.
        c.workspace_grant=false;
        self.clear_review();
        self.reveal_active_conversation();
        Ok(())
    }
    pub(super) fn toggle_workspace_grant(&mut self)->Result<()>{
        let current=self.project_ui.current_binding();
        let c=self.conversations.get_mut(&self.active).context("conversation missing")?;
        anyhow::ensure!(!c.connected&&!c.busy&&c.messages.is_empty()&&c.local_history.is_none()&&c.research_mode!=ResearchMode::None,
            i18n::text("research.new-only"));
        anyhow::ensure!(current.is_some()&&c.project_binding==current,i18n::text("research.project.required"));
        c.workspace_grant=!c.workspace_grant;
        self.clear_review();
        Ok(())
    }

    pub(super) fn invalidate_project_bindings(&mut self)->bool{
        let current=self.project_ui.current_binding();
        // A stale draft keeps the old identity visible and cannot approve
        // another project on its behalf. Invalidate a pending preparation
        // only when it actually carries that draft, not unrelated reviews.
        let pending=self.launch_review_job.as_ref().is_some_and(|j|!j.invalidated()&&(j.binding.project.as_ref().is_some_and(|p|current.as_ref()!=Some(p))||(j.binding.public_search.is_some()&&j.binding.public_context!=current)||(!j.binding.mcp_selections.is_empty()&&j.binding.mcp_context!=current)||(j.binding.browser_share.as_ref().is_some_and(|s|!s.current()||j.binding.browser_context!=current))))
            || self.grant_review.as_ref().is_some_and(|g|g.binding.as_ref().is_some_and(|p|current.as_ref()!=Some(p))||(g.public_provider().is_some()&&g.public_context!=current)||(g.has_mcp()&&g.mcp_context!=current)||(g.browser_share.as_ref().is_some_and(|s|!s.current()||g.browser_context!=current)));
        if pending{self.clear_review();self.error=Some(i18n::text("research.project.stale").into());}
        let mut changed=pending;
        for c in self.conversations.values_mut(){
            if c.research_lease.as_ref().is_some_and(|l| (l.has_project()&&c.project_binding.as_ref().is_some_and(|p|current.as_ref()!=Some(p)))||(l.has_public_search()&&c.public_context!=current)||(l.has_outbound_mcp()&&c.mcp_context!=current)||(l.has_browser()&&(c.browser_context!=current||c.browser_share.as_ref().is_none_or(|s|!s.current())))){
                self.workspace_reviews.deny_session(&format!("Research {}",c.id));
                c.revoke_research();changed=true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_research::study_project::{LiteratureSnapshot,ReferenceEvent,ReferenceVersion,StudyReference};
    #[test]
    fn public_only_profile_grant_never_implies_local_access()->Result<()>{
        use litshop_capture::literature_search::SearchProvider;
        let dir=tempfile::tempdir()?;
        let mut profile=AgentProfile::new("Fixture".into(),dir.path().join("agent"))?;
        profile.research_access=ResearchAccess::Read;
        let mut binding=LaunchReviewBinding{independent_workspace:None,independent_context:None,local_id:"public".into(),profile,mode:ResearchMode::NativeRead,
            scope:ResearchScopeChoice::PublicOnly,project:None,workspace:false,workspace_policy:litshop_plugins::approval_policy::WorkspaceAccessPolicy::legacy(),public_search:Some(SearchProvider::Crossref),public_context:None,mcp_selections:vec![],mcp_context:None,browser_share:None,browser_context:None,
            context:ResearchContext::default(),test:false,history:None};
        let prepare=|binding:LaunchReviewBinding|GrantPreparation{binding,project_snapshot:None,library_root:dir.path().into(),host:None,mcp_manager:None}.prepare();
        assert!(prepare(binding.clone()).is_err());
        binding.profile.research_tools=Some(BTreeSet::from([litshop_research::public_search::TOOL_NAME.to_owned()]));
        let review=prepare(binding.clone())?;
        assert_eq!(review.definitions().len(),1);
        assert_eq!(review.owner_public().unwrap()["endpoint"],"https://api.crossref.org/works");
        assert!(review.owner_scope(ResearchMode::NativeRead)?["library_scope"].is_null());
        assert!(review.approve(None).is_err());
        let grant=prepare(binding)?.approve_with_reviewers(None,None,Some(Arc::new(|_|Ok(false))))?;
        assert!(grant.has_public_search()&&!grant.has_project()&&!grant.has_workspace());
        assert!(grant.call_tool("search_public_literature",&json!({"query":"owner denies","limit":1})).is_err());
        Ok(())
    }
    fn snapshot()->StudySnapshot {
        let reference=|id:&str,status:ReferenceStatus,title:&str|StudyReference{
            id:id.into(),history:vec![ReferenceVersion{generation:1,status,event:ReferenceEvent::Link,literature:LiteratureSnapshot{
                unit_id:id.into(),revision:2,title:title.into(),doi:Some("10.1234/evidence".into()),url:Some("https://example.test/retained".into()),
                creators:vec!["Author".into()],date:None,publication:None,item_type:None,result_seal_sha256:None
            }}]
        };
        StudySnapshot{id:"study".into(),name:"exact owner project".into(),description:"confidential metadata".into(),generation:3,
            references:vec![reference("live",ReferenceStatus::Attached,"attached"),reference("gone",ReferenceStatus::Missing,"retained"),reference("detached",ReferenceStatus::Detached,"historical")],agent_bindings:vec![],summary_settings:None}
    }
    #[test]
    fn exact_project_disclosure_distinguishes_metadata_current_history_and_live_scope(){
        let s=snapshot();
        assert_eq!(attached_ids(&s),BTreeSet::from(["live".into()]));
        let plain=project_disclosure(&s,&["get_study_project".into()],&[]).unwrap();
        assert_eq!(plain["project_metadata"]["description"],"confidential metadata");
        assert!(plain.get("current_references").is_none()&&plain.get("retained_history").is_none());
        let list=project_disclosure(&s,&["list_study_references".into()],&[]).unwrap();
        assert_eq!(list["current_references"][1]["current"]["literature"]["title"],"retained");
        assert_eq!(list["current_references"][2]["current"]["status"],"detached");
        assert!(list.get("project_metadata").is_none()&&list.get("retained_history").is_none());
        let detail=project_disclosure(&s,&["get_study_reference".into()],&[]).unwrap();
        assert_eq!(detail["retained_history"],serde_json::to_value(&s.references).unwrap());
        assert!(detail.get("project_metadata").is_none());
        assert_eq!(detail["active_literature_reference_ids"],json!(["live"]));
        let scope_only=project_disclosure(&s,&[],&[]).unwrap();
        assert!(scope_only.get("project_metadata").is_none()&&scope_only.get("retained_history").is_none());
        assert!(scope_only.get("root").is_none()&&scope_only.get("workspace").is_none());
    }
    #[test]
    fn project_review_native_and_xml_scope_are_exact_and_stale_state_is_denied()->Result<()>{
        use litshop_core::Library;
        let td=tempfile::tempdir()?;
        let library_path=td.path().join("library");
        let mut library=Library::open(&library_path)?;
        let live=library.create("Live associated")?;
        let gone=library.create_with_metadata("Missing associated",litshop_core::Metadata{
            doi:Some("10.1234/missing".into()),url:Some("https://example.test/missing".into()),..Default::default()
        })?;
        let unrelated=library.create("Unrelated private")?;
        let project=StudyProject::create(&td.path().join("projects"),&library_path,"Reviewed fixture","Independent study")?;
        let initial=project.snapshot()?;
        let linked=project.link(initial.generation,LiteratureSnapshot::from_manifest(&library.load(&live)?)?)?;
        let linked=project.link(linked.generation,LiteratureSnapshot::from_manifest(&library.load(&gone)?)?)?;
        let reference=linked.references.iter().find(|r|r.current().unwrap().literature.unit_id==gone).unwrap().id.clone();
        let current=project.mark_missing(linked.generation,&reference)?;
        let mut profile=AgentProfile::new("fixture".into(),td.path().join("agent.exe"))?;
        profile.research_access=ResearchAccess::ReadWrite;
        profile.research_tools=Some(BTreeSet::from(["get_study_project".into(),"list_study_references".into(),"get_study_reference".into(),"get_item".into(),"add_item".into()]));
        // No library-host access for metadata-only; no whole-library permission.
        assert!(!profile.allow_library_scope);
        let binding=LaunchReviewBinding{independent_workspace:None,independent_context:None,local_id:"1".into(),profile:profile.clone(),mode:ResearchMode::XmlRead,scope:ResearchScopeChoice::ProjectOnly,
            project:Some(ProjectBinding::from_snapshot(project.root(),&current)),workspace:false,workspace_policy:litshop_plugins::approval_policy::WorkspaceAccessPolicy::legacy(),public_search:None,public_context:None,mcp_selections:vec![],mcp_context:None,browser_share:None,browser_context:None,context:ResearchContext::default(),test:false,history:None};
        let meta=GrantPreparation{binding:binding.clone(),project_snapshot:Some(current.clone()),library_root:library_path.clone(),host:None,mcp_manager:None}.prepare()?;
        let owner=meta.owner_project()?.unwrap();
        assert_eq!(owner["generation"],current.generation);
        assert!(owner.to_string().contains("10.1234/missing"));
        let defs=meta.definitions();
        assert_eq!(defs.len(),3);
        let prompt=compose_research_prompt(ResearchMode::XmlRead,&defs,None)?;
        assert!(prompt.contains("get_study_reference")&&!prompt.contains("10.1234/missing"));
        let lease=meta.approve(None)?;
        assert!(lease.has_project());
        assert!(lease.call_tool("get_item",&json!({"id":live})).is_err());
        assert!(lease.call_tool("get_study_reference",&json!({"id":reference})).unwrap().to_string().contains("10.1234/missing"));
        let host=ResearchHost::new(library_path.clone(),|_|anyhow::bail!("unexpected write"))?;
        let mut native=binding.clone();
        native.mode=ResearchMode::NativeRead;
        native.scope=ResearchScopeChoice::Selected;
        native.context.selected_ids=BTreeSet::from([live.clone(),gone.clone(),unrelated.clone()]);
        let review=GrantPreparation{binding:native,project_snapshot:Some(current.clone()),library_root:library_path.clone(),host:Some(host.clone()),mcp_manager:None}.prepare()?;
        assert_eq!(review.owner_scope(ResearchMode::NativeRead)?["library_scope"]["approved_ids"],json!([live.clone()]));
        let combined=review.approve(Some(&host))?;
        assert!(combined.call_tool("get_item",&json!({"id":unrelated})).is_err());
        assert!(combined.call_tool("get_item",&json!({"id":gone})).is_err());
        assert!(combined.call_tool("get_item",&json!({"id":live})).is_ok());
        assert!(combined.call_tool("add_item",&json!({})).is_err());
        project.update_metadata(current.generation,"Changed title","No longer reviewed")?;
        assert!(!combined.authorized());
        assert!(lease.call_tool("get_study_project",&json!({})).is_err());
        assert!(GrantPreparation{binding,project_snapshot:Some(current),library_root:library_path,host:None,mcp_manager:None}.prepare().is_err());
        Ok(())
    }
    #[test]
    fn launch_review_allows_reference_search_when_selected_attached_uuid_is_physically_absent()->Result<()>{
        use litshop_capture::literature_search::SearchProvider;
        use litshop_core::Library;
        let td=tempfile::tempdir()?;
        let library_path=td.path().join("library");
        let mut library=Library::open(&library_path)?;
        let id=library.create_with_metadata("Detached volume citation",litshop_core::Metadata{doi:Some("10.1234/physical".into()),..Default::default()})?;
        let project=StudyProject::create(&td.path().join("projects"),&library_path,"Fixture","")?;
        let state=project.link(1,LiteratureSnapshot::from_manifest(&library.load(&id)?)?)?;
        let p=ProjectBinding::from_snapshot(project.root(),&state);
        std::fs::rename(library.root().join("units").join(&id),td.path().join("parked"))?;
        let mut profile=AgentProfile::new("fixture".into(),td.path().join("agent.exe"))?;
        profile.research_access=ResearchAccess::ReadWrite;
        profile.research_tools=Some(BTreeSet::from(["get_item".into(),litshop_plugins::acquisition_wire::SEARCH.into()]));
        let binding=LaunchReviewBinding{independent_workspace:None,independent_context:None,local_id:"absent-fixture".into(),profile,mode:ResearchMode::NativeWrite,
            scope:ResearchScopeChoice::Selected,project:Some(p.clone()),workspace:false,
            workspace_policy:litshop_plugins::approval_policy::WorkspaceAccessPolicy::legacy(),
            public_search:Some(SearchProvider::Crossref),public_context:Some(p),mcp_selections:vec![],mcp_context:None,browser_share:None,browser_context:None,
            context:ResearchContext{selected_ids:BTreeSet::from([id.clone()]),..Default::default()},test:false,history:None};
        // No live library grant or arbitrary public search tool is available.
        let review=GrantPreparation{binding,project_snapshot:Some(state.clone()),library_root:library_path,host:None,mcp_manager:None}.prepare()?;
        assert!(review.has_acquisition());
        assert_eq!(review.definitions().iter().map(|v|v["name"].as_str().unwrap()).collect::<Vec<_>>(),vec![litshop_plugins::acquisition_wire::SEARCH]);
        assert!(review.owner_scope(ResearchMode::NativeWrite)?["library_scope"].is_null());
        assert_eq!(review.owner_public().unwrap()["missing_reference_recovery"]["reviewed_reference_ids"],json!([state.references[0].id]));
        let doc=review.owner_project()?.unwrap();
        assert_eq!(doc["active_literature_reference_ids"],json!([]));
        assert_eq!(doc["original_uuid_absent_unit_ids"],json!([id]));
        assert_eq!(project.snapshot()?,state);
        Ok(())
    }
    #[test]
    fn project_names_explicit_default_off_and_never_broaden_literature(){
        let p=AgentProfile::new("fixture".into(),std::env::current_dir().unwrap().join("agent.exe")).unwrap();
        assert!(project_tool_names(&p,ResearchMode::NativeRead).is_empty());
        let mut p=p;
        p.research_access=ResearchAccess::ReadWrite;
        p.research_tools=Some(BTreeSet::from(["get_study_reference".into(),"get_item".into(),"add_item".into()]));
        assert_eq!(project_tool_names(&p,ResearchMode::NativeRead),BTreeSet::from(["get_study_reference".into()]));
        assert_eq!(project_tool_names(&p,ResearchMode::XmlRead),BTreeSet::from(["get_study_reference".into()]));
        assert_eq!(allowed_literature_tools(&p,ResearchMode::NativeWrite,false).unwrap(),BTreeSet::from(["get_item".into()]));
    }
}
