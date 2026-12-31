//! Trusted local host presentation of the *actual* existing Agent registry and
//! a reviewed workspace preference. Does not read a filesystem path or
//! mutate a profile, create a permission grant, invoke ACP or probe a provider.
//! No ordinary progress RPC should expose this owner-only metadata.
use crate::{
    agent_catalog::builtin_agent_catalog,
    agent_profiles::{AgentProfile,AgentRegistry,AgentRoleKind,ConfigValue,ResearchTemplate,ResearchTransport},
    approval_policy::{ApprovalMode,ApprovalPolicies,WorkspaceAccessPolicy},
};
use serde::Serialize;

#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct AgentProfileRow {
    pub id:String,
    pub revision:u64,
    pub name:String,
    pub enabled:bool,
    pub roles:Vec<AgentRoleKind>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub provider:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub context_budget:Option<u32>,
    pub transport:ResearchTransport,
    pub tool_count:usize,
    pub policies:ApprovalPolicies,
    pub require_os_isolation:bool,
    pub os_isolation_available:bool,
    #[serde(skip_serializing_if="Option::is_none")]
    pub model:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub thinking:Option<String>,
    pub model_configured:bool,
    pub thinking_configured:bool,
    pub connection:ConnectionSummary,
    pub prompt:PromptSummary,
}
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ConnectionSummary{
    pub kind:&'static str,pub timeout_seconds:u64,pub working_directory:&'static str,
    pub environment_ref_count:usize,pub persistent_auth:bool,pub require_os_isolation:bool,pub os_isolation_available:bool,
}
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct PromptSummary{pub template:&'static str,pub custom_configured:bool}
#[derive(Debug,Serialize)]
pub struct NetworkSummary{pub mode:&'static str,pub source:&'static str}
/// Only exact public model-name grammar. A vendor may use arbitrary opaque
/// option values (including account or credential references); suppress
/// those rather than treating an arbitrary ConfigValue as display metadata.
pub fn public_model_label(value:&str)->bool{
    if value.len()>64||!value.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'.')){return false}
    let mut tokens=value.split('-');
    let Some(family)=tokens.next() else{return false};
    if !matches!(family,"gpt"|"claude"|"gemini"|"deepseek"|"grok"|"qwen"|"mistral"|"llama"|"o1"|"o3"|"o4"){return false}
    let mut suffix=false;
    for token in tokens{
        suffix=true;
        let version=token.strip_prefix('v').or_else(||token.strip_prefix('r')).unwrap_or(token);
        let number=!version.is_empty()&&version.len()<=10&&version.split('.').all(|p|!p.is_empty()&&p.len()<=4&&p.bytes().all(|b|b.is_ascii_digit()));
        if !number&&!matches!(token,"mini"|"nano"|"codex"|"pro"|"astra"|"preview"|"turbo"|"chat"|"latest"|"max"|"medium"|"low"|"high"|"sonnet"|"haiku"|"opus"|"flash"|"lite"|"thinking"|"reasoner"|"large"|"small"|"instruct"){return false}
    }
    suffix||matches!(family,"o1"|"o3"|"o4")
}
pub fn public_thinking_label(value:&str)->bool{
    matches!(value,"none"|"off"|"minimal"|"low"|"medium"|"high"|"xhigh"|"max"|"auto"|"default"|"extra-high")
}
fn selected(profile:&AgentProfile,ids:&[&str],public:fn(&str)->bool)->(bool,Option<String>){
    let mut choices=profile.config_choices.iter().filter(|c|ids.contains(&c.id.as_str()));
    let first=choices.next();
    let configured=first.is_some();
    // Multiple aliases may conflict; never pick an arbitrary winner.
    let value=if choices.next().is_none(){
        first.and_then(|c|match &c.value{ConfigValue::Select(value) if public(value)=>Some(value.clone()),_=>None})
    }else{None};
    (configured,value)
}
/// Saved choices only; never imply that a provider has negotiated them.
pub fn saved_model_choice(profile:&AgentProfile)->(bool,Option<String>){
    selected(profile,&["model","model_id","modelId"],public_model_label)
}
pub fn saved_thinking_choice(profile:&AgentProfile)->(bool,Option<String>){
    selected(profile,&["thinking","thinking_level","thinkingLevel","thought_level","thoughtLevel","reasoning","reasoning_effort","reasoningEffort","effort"],public_thinking_label)
}
fn template(value:ResearchTemplate)->&'static str{match value{
    ResearchTemplate::None=>"none",ResearchTemplate::DeepRead=>"deep_read",ResearchTemplate::Review=>"review",
    ResearchTemplate::Evidence=>"evidence",ResearchTemplate::Methods=>"methods",ResearchTemplate::Gaps=>"gaps",
    ResearchTemplate::Verify=>"verify",ResearchTemplate::Synthesis=>"synthesis",ResearchTemplate::Reproduce=>"reproduce",
}}
/// Load only the caller-reviewed fixed device settings path. Project route
/// mode and assignment precedence; never resolve/probe a route, expose an
/// endpoint, bypass list, environment value or proxy credential.
pub fn network_rows(registry:&AgentRegistry,path:&std::path::Path)->anyhow::Result<std::collections::BTreeMap<String,NetworkSummary>>{
    use litshop_network::{ProxyManager,ProxyRoute,ProxyTarget};
    let routes=ProxyManager::load(path)?;
    Ok(registry.profiles.iter().map(|p|{
        let target=ProxyTarget::Agent(p.id.clone());
        let source=if routes.routes().contains_key(&target){"profile"}
            else if routes.routes().contains_key(&ProxyTarget::AgentDefault){"agent_default"}
            else if routes.routes().contains_key(&ProxyTarget::Default){"application_default"}else{"default"};
        let mode=match routes.route(&target){ProxyRoute::Direct=>"direct",ProxyRoute::System=>"system",ProxyRoute::Explicit{..}=>"explicit"};
        (p.id.clone(),NetworkSummary{mode,source})
    }).collect())
}

/// Keeps provider/model observations distinct from declared configuration.
/// A managed pin identifies the declared provider; an arbitrary executable
/// basename does not. This projection neither reads nor returns its path.
/// The caller may separately present actual negotiated model/thinking/caps
/// only with an independently held session receipt.
pub fn profile_rows(registry:&AgentRegistry)->anyhow::Result<Vec<AgentProfileRow>>{
    registry.validate()?;
    Ok(registry.profiles.iter().map(|profile|{
        let (model_configured,model)=saved_model_choice(profile);
        let (thinking_configured,thinking)=saved_thinking_choice(profile);
        AgentProfileRow{
        id:profile.id.clone(),revision:profile.revision,name:profile.name.clone(),
        enabled:profile.enabled,
        // Eligibility remains a configured preference even for a disabled
        // profile. Do not silently rewrite saved role selections.
        roles:crate::agent_profiles::AgentRoles::ALL.into_iter().filter(|role|profile.roles.allows(*role)).collect(),
        provider:profile.managed_pin.as_ref().and_then(|pin|builtin_agent_catalog().into_iter().find(|entry|entry.kind==pin.kind).map(|entry|entry.id.to_owned())),
        context_budget:profile.context_budget.0.map(|n|n.get()),
        transport:profile.research_transport,
        tool_count:profile.tool_ceiling().len(),
        policies:profile.approval_policies,
        require_os_isolation:profile.require_os_isolation,
        os_isolation_available:crate::agent_profiles::AgentProfile::os_isolation_available(),
        model,thinking,model_configured,thinking_configured,
        connection:ConnectionSummary{
            kind:if profile.managed_pin.is_some(){"managed"}else{"custom"},timeout_seconds:profile.timeout_seconds,
            working_directory:if profile.cwd.is_some(){"configured"}else{"temporary"},environment_ref_count:profile.environment_refs.len(),
            persistent_auth:profile.persistent_auth_home,require_os_isolation:profile.require_os_isolation,
            os_isolation_available:AgentProfile::os_isolation_available(),
        },
        prompt:PromptSummary{template:template(profile.research_template),custom_configured:!profile.custom_prompt.trim().is_empty()},
    }}).collect())
}

// Preferences and grants are never merged. This is a read-only projection
// for the owner settings view. Only the actual host may attach edit controls
// after separately verifying the exact current session/workspace lease. In
// particular, a requested Execute checkbox does not claim an MXC backend.
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct WorkspacePolicyRow {
    pub operation:&'static str,
    pub inside:bool,
    pub outside:bool,
    pub inside_editable:bool,
    pub outside_editable:bool,
    #[serde(skip_serializing_if="Option::is_none")]
    pub effective_inside:Option<bool>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub mode:Option<ApprovalMode>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub reviewer_available:Option<bool>,
}
/// When no actual saved/selected session policy is present, return None.
/// Legacy restored sessions must supply legacy(), not new_session().
pub fn workspace_policy_rows(policy:Option<WorkspaceAccessPolicy>,profile:Option<ApprovalPolicies>)->Option<Vec<WorkspacePolicyRow>>{
    let policy=policy?;
    let row=|operation,inside,outside,mode,effective_inside|WorkspacePolicyRow{
        operation,inside,outside,inside_editable:false,outside_editable:false,
        effective_inside,mode,reviewer_available:mode.map(|_|false),
    };
    Some(vec![
        row("read",policy.inside.read,policy.outside.read,None,None),
        row("edit",policy.inside.write,policy.outside.write,profile.map(|p|p.for_reviewed_workspace(Some(policy)).edit),None),
        // At this source revision, no native isolated program-run backend
        // is admitted by the runtime. Keep the preference but no false grant.
        row("execute",policy.inside.execute,policy.outside.execute,profile.map(|p|p.execute),Some(false)),
    ])
}

/// Exact owner-reviewed role preference mutation using the existing registry,
/// not a second profile/settings persistence store. The local owner host
/// creates this from its trusted registry path; the webview must never supply
/// that path. A role is routing eligibility only, not an active tool grant.
pub struct PreparedRoleChange {
    path:std::path::PathBuf,
    before:AgentRegistry,
    profile_id:String,
    profile_revision:u64,
    role:AgentRoleKind,
    enabled:bool,
}
impl PreparedRoleChange {
    pub fn prepare(path:&std::path::Path,profile_id:&str,expected_revision:u64,role:AgentRoleKind,enabled:bool)->anyhow::Result<Self>{
        use anyhow::{Context,ensure};
        let before=AgentRegistry::load(path)?;
        let current=before.profiles.iter().find(|p|p.id==profile_id).context("Agent profile is unavailable")?;
        ensure!(current.revision==expected_revision&&current.roles.allows(role)!=enabled,"Stale or unchanged role preference");
        Ok(Self{path:path.to_owned(),before,profile_id:profile_id.into(),profile_revision:expected_revision,role,enabled})
    }
    pub fn role(&self)->AgentRoleKind{self.role}
    pub fn enabled(&self)->bool{self.enabled}
    pub fn matches_registry(&self,registry:&AgentRegistry)->bool{self.before.profiles==registry.profiles&&self.before.default_id==registry.default_id}
    pub fn profile_id(&self)->&str{&self.profile_id}
    pub fn profile_revision(&self)->u64{self.profile_revision}
    pub fn profile_name(&self)->&str{
        &self.before.profiles.iter().find(|p|p.id==self.profile_id).expect("prepared exact profile").name
    }
    /// Consumes the reviewed request. A denial writes nothing. A profile in
    /// use, expired snapshot, or changed catalog is never silently rebound.
    /// Active/other project roles and ceilings are not rewritten.
    pub fn confirm(self,owner_confirmed:bool)->anyhow::Result<Option<AgentRegistry>>{
        use anyhow::{Context,ensure};
        if !owner_confirmed{return Ok(None)}
        let _lease=crate::agent_profiles::ProfileUseLease::exclusive(&self.path,&self.profile_id)?;
        let mut current=AgentRegistry::load(&self.path)?;
        ensure!(current.profiles==self.before.profiles&&current.default_id==self.before.default_id,"Agent registry changed; review again");
        let mut profile=current.profiles.iter().find(|p|p.id==self.profile_id).cloned().context("Agent profile removed")?;
        ensure!(profile.revision==self.profile_revision,"Stale agent profile revision");
        profile.roles.set(self.role,self.enabled);
        profile.revision=profile.revision.checked_add(1).context("Agent profile revision overflow")?;
        current.update(profile,self.profile_revision)?;
        current.save(&self.path)?;
        Ok(Some(current))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::agent_profiles::{AgentProfile,AgentRoles};
    use std::path::PathBuf;
    #[test]
    fn actual_registry_projection_only_contains_preference_metadata()->anyhow::Result<()>{
        let program=if cfg!(windows){PathBuf::from(r"C:\private\agent.exe")}else{PathBuf::from("/private/agent")};
        let mut profile=AgentProfile::new("Owner agent".into(),program)?;
        profile.roles=AgentRoles::legacy();
        profile.context_budget=crate::agent_runtime_options::ContextBudget::parse("128k")?;
        profile.custom_prompt="PRIVATE_SYSTEM_PROMPT".into();
        let mut registry=AgentRegistry::default();registry.insert(profile)?;
        let row=serde_json::to_value(profile_rows(&registry)?)?;
        let data=row.to_string();
        assert!(!data.contains("private")&&!data.contains("PRIVATE_SYSTEM_PROMPT")&&!data.contains("program")&&!data.contains("configChoices")&&!data.contains("provider")&&!data.contains("\"model\""));
        assert_eq!(row[0]["contextBudget"],128000);
        assert_eq!(row[0]["roles"],serde_json::json!(["coordinator","executor","reviewer","translator","assistant"]));
        Ok(())
    }
    #[test]
    fn saved_categories_redact_opaque_options_and_route_endpoints()->anyhow::Result<()>{
        use crate::agent_profiles::ProfileChoice;
        use litshop_network::{ProxyManager,ProxyRoute,ProxyTarget};
        let temp=tempfile::tempdir()?;
        let mut p=AgentProfile::new("Owner agent".into(),std::env::current_exe()?)?;
        p.cwd=Some(temp.path().join("PRIVATE_WORKSPACE"));
        p.environment_refs=vec!["PRIVATE_TOKEN_NAME".into()];p.persistent_auth_home=true;p.require_os_isolation=true;
        p.research_template=ResearchTemplate::Verify;p.custom_prompt="PRIVATE_PROMPT_BODY".into();
        p.config_choices=vec![
            ProfileChoice{id:"model".into(),value:ConfigValue::Select("gpt-5.2-codex".into())},
            ProfileChoice{id:"reasoning_effort".into(),value:ConfigValue::Select("high".into())},
            ProfileChoice{id:"custom".into(),value:ConfigValue::Select("PRIVATE_OPTION".into())},
        ];
        let mut registry=AgentRegistry::default();registry.insert(p.clone())?;
        let rows=profile_rows(&registry)?;
        let json=serde_json::to_value(&rows)?;
        assert_eq!(json[0]["model"],"gpt-5.2-codex");assert_eq!(json[0]["thinking"],"high");
        assert_eq!(json[0]["connection"]["workingDirectory"],"configured");
        assert_eq!(json[0]["connection"]["environmentRefCount"],1);
        assert_eq!(json[0]["prompt"]["template"],"verify");
        assert_eq!(json[0]["prompt"]["customConfigured"],true);
        assert!(!json.to_string().contains("PRIVATE_"));
        registry.profiles[0].config_choices[0].value=ConfigValue::Select("/private/opaque-model".into());
        registry.profiles[0].config_choices[1].value=ConfigValue::Select("custom-secret-effort".into());
        let row=profile_rows(&registry)?.pop().unwrap();
        assert!(row.model_configured&&row.thinking_configured&&row.model.is_none()&&row.thinking.is_none());
        assert!(!public_model_label("gpt-sk-private-token")&&!public_model_label("gpt-00000000000000"));
        let path=temp.path().join("network-routes.json");
        let mut proxy=ProxyManager::default();
        proxy.set_route(ProxyTarget::Default,ProxyRoute::System)?;
        proxy.set_route(ProxyTarget::Agent(p.id.clone()),ProxyRoute::Explicit{endpoint:"http://private-proxy.example:8080".into(),bypass:vec![]})?;
        proxy.save(&path)?;
        let routes=network_rows(&registry,&path)?;
        assert_eq!(routes[&p.id].mode,"explicit");assert_eq!(routes[&p.id].source,"profile");
        assert!(!serde_json::to_string(&routes)?.contains("private-proxy"));
        std::fs::write(&path,"invalid PRIVATE_ROUTE")?;
        assert!(network_rows(&registry,&path).is_err());
        Ok(())
    }
    #[test]
    fn policy_projection_does_not_invent_grants_or_legacy_defaults(){
        assert!(workspace_policy_rows(None,None).is_none());
        let old=workspace_policy_rows(Some(WorkspaceAccessPolicy::legacy()),None).unwrap();
        assert!(old.iter().all(|r|!r.inside&&!r.outside&&!r.inside_editable&&!r.outside_editable));
        let new=workspace_policy_rows(Some(WorkspaceAccessPolicy::new_session()),Some(ApprovalPolicies::default())).unwrap();
        assert!(new.iter().all(|r|r.inside&&!r.outside&&!r.inside_editable&&!r.outside_editable));
        assert_eq!(new[2].effective_inside,Some(false));
        assert_eq!(new[0].effective_inside,None);
    }
    #[test]
    fn role_edit_exact_owner_confirmation_and_stale_registry()->anyhow::Result<()>{
        let temp=tempfile::tempdir()?;let path=temp.path().join("profiles.json");
        let mut registry=AgentRegistry::load(&path)?;
        let profile=AgentProfile::new("First".into(),std::env::current_exe()?)?;
        registry.insert(profile.clone())?;registry.save(&path)?;
        let prepare=||PreparedRoleChange::prepare(&path,&profile.id,1,AgentRoleKind::Writer,false);
        let bytes=std::fs::read(&path)?;
        assert!(prepare()?.confirm(false)?.is_none());assert_eq!(std::fs::read(&path)?,bytes);
        let stale=prepare()?;
        let saved=prepare()?.confirm(true)?.unwrap();
        assert_eq!(saved.profiles[0].revision,2);assert!(!saved.profiles[0].roles.writer);
        assert!(saved.profiles[0].roles.reviewer);
        assert_eq!(saved.profiles[0].research_tools,profile.research_tools);
        let after=std::fs::read(&path)?;
        assert!(stale.confirm(true).is_err());assert_eq!(std::fs::read(&path)?,after);
        assert_eq!(AgentRegistry::load(&path)?.profiles,saved.profiles);
        Ok(())
    }

}
