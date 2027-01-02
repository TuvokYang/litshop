//! Native settings WebView adapter for the EXISTING physical AgentWindow.
 //! The default browser stays unauthenticated/read-only; this host never
 //! accepts a path, model configuration payload or permission approval. The
 //! dedicated explicit Apply is restricted to two named local defaults.
 //! A future physical owner must bind the same Window/Workbench, take a
 //! bounded read job off the UI lane, and conceal its WebView before native
 //! form handoff. No new platform IPC route is registered here.
use super::*;
use crate::mcp_manager_ui::{McpStart,NativeMcpPresentation};
use litshop_rpc::native_agent_settings_view::{NativeAgentSettingsRead,NativeAgentSettingsSnapshot,NativeProbeChoices,NativeGlobalBuiltinPublication,NativeGlobalRulesPublication};
use litshop_plugins::execution_result_guard::ResultGuard;
use serde::Deserialize;
use serde_json::{json,Value};
use std::{collections::{BTreeSet,BTreeMap},path::PathBuf,sync::{Arc,atomic::Ordering}};
use uuid::Uuid;

#[derive(Clone)]
struct OwnerScope{
    window:u64,
    library:PathBuf,
    library_epoch:Arc<()>,
    library_live:Arc<std::sync::atomic::AtomicBool>,
    actor:Arc<std::sync::atomic::AtomicBool>,
}
impl OwnerScope{
    fn capture(owner:&AgentWindow,window:&Window,cx:&App)->Option<Self>{
        if !owner.config_open||owner.add_profile_dialog||owner.closing.load(Ordering::Acquire){return None;}
        let workbench=owner.settings_owner.as_ref()?.upgrade()?;
        let wb=workbench.read(cx);
        if wb.root!=owner.library_root||wb.profiles.superseded_target().is_some()||!wb.native_settings_epoch_live.load(Ordering::Acquire){return None;}
        Some(Self{window:window.window_handle().window_id().as_u64(),library:wb.root.clone(),
            library_epoch:wb.library_open_epoch.clone(),library_live:wb.native_settings_epoch_live.clone(),actor:owner.closing.clone()})
    }
    fn same(&self,other:&Self)->bool{
        self.window==other.window&&self.library==other.library&&Arc::ptr_eq(&self.library_epoch,&other.library_epoch)&&
            Arc::ptr_eq(&self.library_live,&other.library_live)&&Arc::ptr_eq(&self.actor,&other.actor)&&self.worker_current()
    }
    fn worker_current(&self)->bool{
        self.library_live.load(Ordering::Acquire)&&!self.actor.load(Ordering::Acquire)
    }
}
fn can_handoff(owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>)->bool{
    owner.config_open&&!owner.add_profile_dialog&&!owner.closing.load(Ordering::Acquire)&&window.is_window_active()&&
        !crate::owned_dialog::active(window,cx)&&owner.pending_delete.is_none()&&owner.launch_review_job.is_none()&&owner.review.is_none()&&
        owner.test_return.is_none()&&!owner.global_extensions.busy()&&!owner.global_extensions.dirty()&&!owner.settings_dirty(cx)
}

/// A trusted physical host chooses whether it can reveal the existing native
/// forms before dispatch. This is NOT a renderer capability request and does
/// not authorize a profile edit, deletion, launch, resource change or grant.
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum NativeSettingsPresentation{ReadOnly,NativeFormHandoff}
pub(crate) struct NativeSettingsReadJob{
    ticket:Arc<()>,reader:Option<Arc<NativeAgentSettingsRead>>,guard:ResultGuard,view_id:String,revision:u64,locale:String,
    mcp:Option<litshop_plugins::mcp_runtime::McpConnectionManager>,
}
pub(crate) struct NativeSettingsReadCompletion{
    ticket:Arc<()>,result:Result<(Arc<NativeAgentSettingsRead>,NativeAgentSettingsSnapshot,Option<NativeMcpPresentation>)>,
}
impl NativeSettingsReadJob{
    /// Called on a background lane, not during GPUI render/borrow or WebView
    /// callback. Root identity and registry rechecks are inside the real RPC
    /// owner projection, with no additional writer or provider.
    pub(crate) fn run(self)->NativeSettingsReadCompletion{
        let result=(||{
            let read=match self.reader{Some(r)=>r,None=>Arc::new(NativeAgentSettingsRead::open_device()?)};
            let snapshot=read.read(&self.locale,&self.view_id,self.revision,&self.guard)?;
            let mcp=self.mcp.as_ref().and_then(|manager|NativeMcpPresentation::capture(manager,snapshot.value().get("mcpPresets"),&self.locale,&self.guard));
            read.verify_device_path()?;
            Ok((read,snapshot,mcp))
        })();
        NativeSettingsReadCompletion{ticket:self.ticket,result}
    }
}

#[derive(Debug,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct NativeSettingsIntent{
    version:u8,
    #[serde(rename="type")]
    kind:IntentKind,
    view_id:String,
    expected_revision:u64,
    request_id:String,
    command:NativeSettingsCommand,
}
#[derive(Debug,Deserialize,PartialEq,Eq)]
enum IntentKind{#[serde(rename="agent.settings.review")] Review}
/// Native-only restricted defaults draft. Every role bit is explicit;
/// unlike legacy stored profiles, missing role values cannot imply default
/// eligibility. This never contains provider options, credentials or paths.
#[derive(Debug,Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeDefaultsRoles{
    coordinator:bool,executor:bool,verifier:bool,writer:bool,reviewer:bool,translator:bool,assistant:bool,researcher:bool,
}
impl NativeDefaultsRoles{
    fn value(&self)->AgentRoles{AgentRoles{coordinator:self.coordinator,executor:self.executor,verifier:self.verifier,writer:self.writer,reviewer:self.reviewer,translator:self.translator,assistant:self.assistant,researcher:self.researcher}}
}
fn native_defaults_budget(value:&str)->Option<litshop_plugins::agent_runtime_options::ContextBudget>{
    use litshop_plugins::agent_runtime_options::ContextBudget;
    if value=="default"{return Some(ContextBudget::default())}
    let n=value.parse::<u32>().ok()?;if n==0||n.to_string()!=value{return None}
    ContextBudget::parse(value).ok()
}
fn defaults_changed(snapshot:&NativeAgentSettingsSnapshot,id:&str,revision:u64,budget:litshop_plugins::agent_runtime_options::ContextBudget,roles:AgentRoles)->bool{
    if !snapshot.matches_selection(id,revision,None){return false}
    let Some(row)=snapshot.value().get("profiles").and_then(Value::as_array).and_then(|rows|rows.iter().find(|r|
        r.get("id").and_then(Value::as_str)==Some(id)&&r.get("revision").and_then(Value::as_u64)==Some(revision)))else{return false};
    let previous=match row.get("contextBudget"){
        Some(v)=>match v.as_u64().and_then(|n|u32::try_from(n).ok()).and_then(std::num::NonZeroU32::new){Some(n)=>Some(n),None=>return false},
        None=>None,
    };
    let Some(previous_roles)=row.get("roles").and_then(Value::as_array)else{return false};
    if previous_roles.len()>AgentRoles::ALL.len(){return false}
    previous!=budget.0||AgentRoles::ALL.into_iter().any(|kind|previous_roles.contains(&json!(kind))!=roles.allows(kind))
}
fn native_configuration_changed(snapshot:&NativeAgentSettingsSnapshot,id:&str,revision:u64,config:&litshop_rpc::native_agent_settings_view::NativeProfileConfiguration)->bool{
    if !(1..=3600).contains(&config.timeout_seconds)||config.name.as_deref().is_some_and(|name|!litshop_rpc::native_agent_settings_view::safe_configuration_name(name))||
        !snapshot.matches_selection(id,revision,None){return false}
    let Some(row)=snapshot.value().get("profiles").and_then(Value::as_array).and_then(|rows|rows.iter().find(|r|
        r.get("id").and_then(Value::as_str)==Some(id)&&r.get("revision").and_then(Value::as_u64)==Some(revision)))else{return false};
    let (Some(name),Some(enabled),Some(timeout))=(row.get("name").and_then(Value::as_str),row.get("enabled").and_then(Value::as_bool),
        row.get("connection").and_then(|c|c.get("timeoutSeconds")).and_then(Value::as_u64))else{return false};
    config.name.as_deref().is_some_and(|n|n!=name)||config.enabled!=enabled||config.timeout_seconds!=timeout||
        defaults_changed(snapshot,id,revision,config.context_budget,config.roles)
}
fn optional_profile_name<'de,D:serde::Deserializer<'de>>(d:D)->std::result::Result<Option<String>,D::Error>{String::deserialize(d).map(Some)}
fn canonical_rule_revision<'de,D:serde::Deserializer<'de>>(d:D)->std::result::Result<u64,D::Error>{
    let text=String::deserialize(d)?;
    let n=text.parse::<u64>().map_err(serde::de::Error::custom)?;
    if n.to_string()!=text{return Err(serde::de::Error::custom("noncanonical rule revision"))}Ok(n)
}
#[derive(Debug,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
enum NativeSettingsCommand{
    AddProfile{},
    AddProfilePreset{preset:String},
    OpenMcpManager{},
    OpenMcpNew{},
    OpenMcpRow{row:String,action:String},
    ApplyGlobalRules{#[serde(rename="savedRevision",deserialize_with="canonical_rule_revision")] saved_revision:u64,rules:Vec<String>},
    ApplyGlobalBuiltin{#[serde(rename="resourceId")] resource_id:String,#[serde(rename="resourceRevision")] resource_revision:u64,enabled:bool},
    EditProfile{#[serde(rename="profileId")] profile_id:String,#[serde(rename="profileRevision")] profile_revision:u64},
    ReviewProfileProbe{#[serde(rename="profileId")] profile_id:String,#[serde(rename="profileRevision")] profile_revision:u64},
    DeleteProfile{#[serde(rename="profileId")] profile_id:String,#[serde(rename="profileRevision")] profile_revision:u64},
    SetRole{#[serde(rename="profileId")] profile_id:String,#[serde(rename="profileRevision")] profile_revision:u64,role:AgentRoleKind,enabled:bool},
    ReviewProfileDefaults{#[serde(rename="profileId")] profile_id:String,#[serde(rename="profileRevision")] profile_revision:u64,#[serde(rename="contextBudget")] context_budget:String,roles:NativeDefaultsRoles},
    ApplyProfileDefaults{#[serde(rename="profileId")] profile_id:String,#[serde(rename="profileRevision")] profile_revision:u64,#[serde(rename="contextBudget")] context_budget:String,roles:NativeDefaultsRoles},
    ApplyProfileConfiguration{#[serde(rename="profileId")] profile_id:String,#[serde(rename="profileRevision")] profile_revision:u64,
        #[serde(default,deserialize_with="optional_profile_name")] name:Option<String>,enabled:bool,#[serde(rename="timeoutSeconds")] timeout_seconds:u64,
        #[serde(rename="contextBudget")] context_budget:String,roles:NativeDefaultsRoles,
        #[serde(default)] choices:BTreeMap<String,u8>},
}
impl NativeSettingsCommand{
    fn matches(&self,snapshot:&NativeAgentSettingsSnapshot,probes:&BTreeMap<String,PresentedProbe>,mcp_manager:bool,mcp:Option<&NativeMcpPresentation>)->bool{
        match self{
            Self::OpenMcpManager{}=>mcp_manager,
            Self::OpenMcpNew{}=>mcp_manager&&mcp.is_some(),
            Self::OpenMcpRow{row,action}=>mcp_manager&&mcp.and_then(|m|m.select(row,action)).is_some(),
            Self::ApplyGlobalRules{saved_revision,rules}=>snapshot.matches_global_rules(*saved_revision,rules),
            Self::ApplyGlobalBuiltin{resource_id,resource_revision,enabled}=>snapshot.matches_global_builtin(resource_id,*resource_revision,*enabled),
            Self::AddProfile{}|Self::AddProfilePreset{..}=>snapshot.value()["profiles"].as_array().is_some_and(|p|p.len()<64),
            Self::EditProfile{profile_id,profile_revision}|Self::DeleteProfile{profile_id,profile_revision}=>
                snapshot.matches_selection(profile_id,*profile_revision,None),
            Self::ReviewProfileProbe{profile_id,profile_revision}=>snapshot.matches_selection(profile_id,*profile_revision,None)&&
                snapshot.value()["profiles"].as_array().is_some_and(|rows|rows.iter().any(|row|row["id"].as_str()==Some(profile_id.as_str())&&row["enabled"].as_bool()==Some(true))),
            Self::SetRole{profile_id,profile_revision,role,enabled}=>
                snapshot.matches_selection(profile_id,*profile_revision,Some((*role,*enabled))),
            Self::ReviewProfileDefaults{profile_id,profile_revision,context_budget,roles}|Self::ApplyProfileDefaults{profile_id,profile_revision,context_budget,roles}=>
                native_defaults_budget(context_budget).is_some_and(|budget|defaults_changed(snapshot,profile_id,*profile_revision,budget,roles.value())),
            Self::ApplyProfileConfiguration{profile_id,profile_revision,name,enabled,timeout_seconds,context_budget,roles,choices}=>
                (1..=3600).contains(timeout_seconds)&&name.as_deref().is_none_or(litshop_rpc::native_agent_settings_view::safe_configuration_name)&&
                native_defaults_budget(context_budget).is_some_and(|budget|native_configuration_changed(snapshot,profile_id,*profile_revision,&litshop_rpc::native_agent_settings_view::NativeProfileConfiguration{
                    name:name.clone(),enabled:*enabled,timeout_seconds:*timeout_seconds,context_budget:budget,roles:roles.value()
                })||(snapshot.matches_selection(profile_id,*profile_revision,None)&&!choices.is_empty()&&probes.get(profile_id).is_some_and(|p|p.revision==*profile_revision&&p.choices.matches(choices))))&&
                (choices.is_empty()||probes.get(profile_id).is_some_and(|p|p.revision==*profile_revision&&p.choices.matches(choices))),
        }
    }
}
fn valid_add_preset(value:&str)->bool{
    value=="custom"||litshop_plugins::agent_catalog::builtin_agent_catalog().iter().any(|entry|entry.id==value)
}
fn request_uuid(s:&str)->Option<Uuid>{
    let id=Uuid::parse_str(s).ok()?;
    (id.get_version_num()==4&&id.to_string()==s).then_some(id)
}
struct PresentedProbe{revision:u64,caps:Arc<NegotiatedCapabilities>,choices:NativeProbeChoices}
impl PresentedProbe{
 fn current(&self,owner:&AgentWindow,id:&str)->bool{
    owner.profile_probes.get(id).is_some_and(|p|p.revision==self.revision&&p.phase==SessionPhase::Ready&&p.capabilities.as_ref().is_some_and(|c|Arc::ptr_eq(c,&self.caps)))
 }
}
struct Presented{
    snapshot:NativeAgentSettingsSnapshot,
    view_id:String,
    revision:u64,
    handoff:bool,
    probes:BTreeMap<String,PresentedProbe>,
    add_presets:BTreeSet<String>,
    mcp_manager:bool,
    mcp_panel:Option<NativeMcpPresentation>,
}
struct Pending{ticket:Arc<()>,view_id:String,revision:u64,mode:NativeSettingsPresentation}
pub(crate) struct NativeAgentSettingsBridge{
    scope:OwnerScope,
    guard:ResultGuard,
    reader:Option<Arc<NativeAgentSettingsRead>>,
    revision:u64,
    pending:Option<Pending>,
    presented:Option<Presented>,
    seen:BTreeSet<Uuid>,
    issued_handoff:Option<Arc<std::sync::atomic::AtomicBool>>,
    retired:bool,
}
impl NativeAgentSettingsBridge{
    pub(crate) fn new(owner:&AgentWindow,window:&Window,cx:&mut Context<AgentWindow>)->Option<Self>{
        let scope=OwnerScope::capture(owner,window,cx)?;
        let guard=super::shared_reader_result_guard(cx);
        Some(Self{scope,guard,reader:None,revision:0,pending:None,presented:None,seen:BTreeSet::new(),issued_handoff:None,retired:false})
    }
    fn revoke_handoff(&mut self){if let Some(token)=self.issued_handoff.take(){token.store(false,Ordering::Release);}}
    pub(crate) fn retire(&mut self){
        self.revoke_handoff();self.retired=true;self.pending=None;self.presented=None;self.reader=None;
    }
    pub(super) fn current(&mut self,owner:&AgentWindow,window:&Window,cx:&App)->bool{
        if self.retired||!OwnerScope::capture(owner,window,cx).is_some_and(|s|self.scope.same(&s)){
            self.retire();return false;
        }
        true
    }
    pub(crate) fn begin_read(&mut self,owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>,locale:&str,mode:NativeSettingsPresentation)->Option<NativeSettingsReadJob>{
        if !self.current(owner,window,cx)||!matches!(locale,"zh-CN"|"en-US")||self.pending.is_some()||self.revision>=litshop_rpc::MAX_SAFE_ID{return None;}
        self.revoke_handoff();self.presented=None;self.revision+=1;
        let view_id=Uuid::new_v4().to_string();let ticket=Arc::new(());
        self.pending=Some(Pending{ticket:ticket.clone(),view_id:view_id.clone(),revision:self.revision,mode});
        Some(NativeSettingsReadJob{ticket,reader:self.reader.clone(),guard:self.guard.clone(),view_id,revision:self.revision,locale:locale.into(),
            mcp:(mode==NativeSettingsPresentation::NativeFormHandoff).then(||owner.outbound_mcp_manager.clone())})
    }
    /// Return only sanitized closed settings display. An unavailable/stale
    /// result clears authority; never expose raw exception/paths or pretend
    /// an empty registry was read. Capability flags mean native FORM request
    /// availability, not immediate mutation or reviewer authority.
    pub(crate) fn complete_read(&mut self,owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>,completion:NativeSettingsReadCompletion)->Option<Value>{
        if !self.current(owner,window,cx)||!self.pending.as_ref().is_some_and(|p|Arc::ptr_eq(&p.ticket,&completion.ticket)){return None;}
        let pending=self.pending.take()?;
        let (reader,snapshot,mcp)=completion.result.ok()?;
        reader.verify_device_path().ok()?;
        let mut value=snapshot.value().clone();
        let handoff=pending.mode==NativeSettingsPresentation::NativeFormHandoff&&can_handoff(owner,window,cx)&&self.seen.len()<256;
        if handoff{
            value["capabilities"]["addProfile"]=json!(value["profiles"].as_array().is_some_and(|p|p.len()<64));
            value["capabilities"]["editProfile"]=json!(true);
            value["capabilities"]["deleteProfile"]=json!(true);
            value["capabilities"]["editRoles"]=json!(true);
        }
        let mcp_manager=handoff;
        if mcp_manager{value["nativeMcpManager"]=json!(true);}
        let mcp_panel=if handoff{mcp}else{None};
        if let Some(panel)=&mcp_panel{value["nativeMcpPanel"]=panel.display();}
        // Separate capability of the actual dedicated physical settings
        // actor; generic editResource remains false and every row inert
        // on all other renderer/owner channels.
        if handoff&&snapshot.has_global_builtin_choices(){value["nativeGlobalBuiltin"]=json!(true);}
        if handoff&&snapshot.has_global_rules_review(){value["nativeGlobalRules"]=json!(true);}
        let mut add_presets=BTreeSet::new();
        if handoff&&value["capabilities"]["addProfile"].as_bool()==Some(true){
            let choices=owner.catalog.add_agent_choices();
            for row in choices.as_array()?{add_presets.insert(row["preset"].as_str()?.to_owned());}
            value["addAgentChoices"]=choices;
        }
        let mut probes=BTreeMap::new();
        if handoff{if let Some(rows)=value.get_mut("profiles").and_then(Value::as_array_mut){
            for row in rows{
                let (Some(id),Some(revision))=(row["id"].as_str().map(str::to_owned),row["revision"].as_u64())else{continue};
                let probe=owner.profile_probes.get(&id).filter(|p|p.revision==revision);
                if let Some(probe)=probe{if let Some(status)=match probe.phase{
                    SessionPhase::Ready=>Some("ready"),SessionPhase::Failed=>Some("failed"),SessionPhase::Closed=>Some("closed"),_=>None
                }{row["probeStatus"]=json!(status);}}
                if let Some(caps)=probe.filter(|p|p.phase==SessionPhase::Ready).and_then(|p|p.capabilities.clone()){
                    if let Some(choices)=snapshot.probe_choices(&id,revision,&caps,&self.guard){
                        if let Some(display)=choices.display(){row["probeChoices"]=display;probes.insert(id,PresentedProbe{revision,caps,choices});}
                    }
                }
            }
        }}
        // Keep live credential guard through final UI-side release. No
        // native form data or profile secrets are on this lane.
        self.guard.check_json(&value).ok()?;
        self.guard.check_bytes(&serde_json::to_vec(&value).ok()?).ok()?;
        self.reader=Some(reader);
        self.presented=Some(Presented{snapshot,view_id:pending.view_id,revision:pending.revision,handoff,probes,add_presets,mcp_manager,mcp_panel});
        Some(value)
    }
    /// Consume exactly one matching current view before taking over the
    /// actual native form. No action in the physical WebView callback; the
    /// host must conceal that surface and return the move-only handoff to
    /// the same actual native settings owner on its UI lane.
    pub(crate) fn prepare(&mut self,owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>,intent:NativeSettingsIntent)->Option<NativeSettingsFormHandoff>{
        if !self.current(owner,window,cx)||!can_handoff(owner,window,cx)||self.seen.len()>=256{return None;}
        let id=request_uuid(&intent.request_id)?;
        let view=self.presented.as_ref()?;
        if intent.version!=1||intent.kind!=IntentKind::Review||intent.view_id!=view.view_id||intent.expected_revision!=view.revision||
            !view.handoff||self.seen.contains(&id)||!intent.command.matches(&view.snapshot,&view.probes,view.mcp_manager,view.mcp_panel.as_ref()){return None;}
        if let NativeSettingsCommand::AddProfilePreset{preset}=&intent.command{
            if !view.add_presets.contains(preset)||!valid_add_preset(preset){return None;}
        }
        let reader=self.reader.clone()?;
        let view=self.presented.take()?;
        let mcp_start=match &intent.command{
            NativeSettingsCommand::OpenMcpNew{}=>Some(McpStart::New),
            NativeSettingsCommand::OpenMcpRow{row,action}=>Some(view.mcp_panel.as_ref()?.select(row,action)?),
            _=>None
        };
        self.revoke_handoff();self.seen.insert(id);
        // Bounded existing registry read and exact guard recheck. No catalog
        // scan, provider launch, or modal side effect is done here.
        // Global preference publication may wait for a SQLite lock. Keep
        // its full registry/root/guard verifications on the owned worker.
        // The exact physical view + current owner admission above is still
        // mandatory, and the worker checks all storage before writing.
        if !matches!(&intent.command,NativeSettingsCommand::ApplyGlobalBuiltin{..}|NativeSettingsCommand::ApplyGlobalRules{..}){
            reader.verify_current(&view.snapshot,&self.guard).ok()?;
        }
        let token=Arc::new(std::sync::atomic::AtomicBool::new(true));self.issued_handoff=Some(token.clone());
        Some(NativeSettingsFormHandoff{scope:self.scope.clone(),reader,snapshot:view.snapshot,guard:self.guard.clone(),command:intent.command,token,probes:view.probes,mcp_start})
    }
}

impl Drop for NativeAgentSettingsBridge{fn drop(&mut self){self.retire();}}
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(crate) enum NativeSettingsHandoffOutcome{Rejected,FormOpened,NativeHandlerFailed}
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(crate) enum NativeSettingsDefaultsOutcome{Applied{profile_revision:u64},Rejected,Uncertain}
/// Host-only move-only receipt from prepare. Not a save approval, and
/// never embedded in a renderer reply. The physical adapter calls dispatch
/// only after actually making the existing GPUI settings form visible.
pub(crate) struct NativeSettingsFormHandoff{
    scope:OwnerScope,
    reader:Arc<NativeAgentSettingsRead>,
    snapshot:NativeAgentSettingsSnapshot,
    guard:ResultGuard,
    command:NativeSettingsCommand,
    token:Arc<std::sync::atomic::AtomicBool>,
    probes:BTreeMap<String,PresentedProbe>,
    mcp_start:Option<McpStart>,
}
/// A single actual owner-reviewed Global preference request, moved to a
/// background worker. The original bridge, physical job permit and exact
/// Workbench epoch may independently revoke it. No generic worker writer.
pub(crate) struct NativeGlobalBuiltinJob{
    scope:OwnerScope,reader:Arc<NativeAgentSettingsRead>,snapshot:NativeAgentSettingsSnapshot,
    guard:ResultGuard,token:Arc<std::sync::atomic::AtomicBool>,id:String,revision:u64,enabled:bool,
}
impl NativeGlobalBuiltinJob{
    pub(crate) fn run(self,physical_current:impl Fn()->bool)->NativeGlobalBuiltinPublication{
        let current=||self.token.load(Ordering::Acquire)&&self.scope.worker_current()&&physical_current();
        let result=if current(){self.reader.apply_global_builtin(&self.snapshot,&self.id,self.revision,self.enabled,&self.guard,current)}
            else{NativeGlobalBuiltinPublication::Rejected};
        self.token.store(false,Ordering::Release);result
    }
}
pub(crate) struct NativeGlobalRulesJob{
    scope:OwnerScope,reader:Arc<NativeAgentSettingsRead>,snapshot:NativeAgentSettingsSnapshot,
    guard:ResultGuard,token:Arc<std::sync::atomic::AtomicBool>,revision:u64,rules:Vec<String>,
}
impl NativeGlobalRulesJob{
    pub(crate) fn run(self,physical_current:impl Fn()->bool)->NativeGlobalRulesPublication{
        let current=||self.token.load(Ordering::Acquire)&&self.scope.worker_current()&&physical_current();
        let result=if current(){self.reader.apply_global_rules(self.snapshot,self.revision,self.rules,&self.guard,current)}
            else{NativeGlobalRulesPublication::Rejected};
        self.token.store(false,Ordering::Release);result
    }
}
impl NativeSettingsFormHandoff{
    pub(crate) fn global_rules_job(self,owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>)->Option<NativeGlobalRulesJob>{
        if !self.token.load(Ordering::Acquire)||!OwnerScope::capture(owner,window,cx).is_some_and(|s|self.scope.same(&s))||!can_handoff(owner,window,cx){return None}
        let NativeSettingsCommand::ApplyGlobalRules{saved_revision,rules}=self.command else{return None};
        if !self.snapshot.matches_global_rules(saved_revision,&rules){return None}
        Some(NativeGlobalRulesJob{scope:self.scope,reader:self.reader,snapshot:self.snapshot,guard:self.guard,token:self.token,revision:saved_revision,rules})
    }

    /// Check the actual borrowed native actor one final time before
    /// moving the exact receipt to its owned worker. No blocking I/O here.
    pub(crate) fn global_builtin_job(self,owner:&AgentWindow,window:&Window,cx:&Context<AgentWindow>)->Option<NativeGlobalBuiltinJob>{
        if !self.token.load(Ordering::Acquire)||!OwnerScope::capture(owner,window,cx).is_some_and(|s|self.scope.same(&s))||!can_handoff(owner,window,cx){return None}
        let NativeSettingsCommand::ApplyGlobalBuiltin{resource_id,resource_revision,enabled}=self.command else{return None};
        if !self.snapshot.matches_global_builtin(&resource_id,resource_revision,enabled){return None}
        Some(NativeGlobalBuiltinJob{scope:self.scope,reader:self.reader,snapshot:self.snapshot,guard:self.guard,token:self.token,id:resource_id,revision:resource_revision,enabled})
    }

    /// Explicit, trusted, one-use Angular Apply is distinct from legacy form
    /// review. Commit only the two named local defaults with the original
    /// physical/root/profile witness and native registry CAS. No second
    /// confirmation is required for this exact user operation.
    pub(crate) fn apply_defaults(self,owner:&mut AgentWindow,window:&mut Window,cx:&mut Context<AgentWindow>)->NativeSettingsDefaultsOutcome{
        use NativeSettingsDefaultsOutcome::*;
        use litshop_rpc::native_agent_settings_view::{NativeDefaultsPublication,NativeProfileConfiguration};
        if !self.token.swap(false,Ordering::AcqRel){return Rejected}
        // Here the exact GPUI owner is actually borrowed on its UI lane, not
        // a background arbitrary writer or a renderer callback. This bounded
        // nonblocking-lease local save cannot pump a native modal or provider.
        let current=||OwnerScope::capture(owner,window,cx).is_some_and(|s|self.scope.same(&s))&&can_handoff(owner,window,cx);
        let (profile_id,result)=match self.command{
            NativeSettingsCommand::ApplyProfileDefaults{profile_id,profile_revision,context_budget,roles}=>{
                let Some(budget)=native_defaults_budget(&context_budget)else{return Rejected};let role_values=roles.value();
                if !defaults_changed(&self.snapshot,&profile_id,profile_revision,budget,role_values){return Rejected}
                let result=self.reader.apply_profile_defaults(&self.snapshot,&profile_id,profile_revision,budget,role_values,&self.guard,current);
                (profile_id,result)
            },
            NativeSettingsCommand::ApplyProfileConfiguration{profile_id,profile_revision,name,enabled,timeout_seconds,context_budget,roles,choices}=>{
                let Some(budget)=native_defaults_budget(&context_budget)else{return Rejected};
                let config=NativeProfileConfiguration{name,enabled,timeout_seconds,context_budget:budget,roles:roles.value()};
                let result=if choices.is_empty(){
                    if !native_configuration_changed(&self.snapshot,&profile_id,profile_revision,&config){return Rejected}
                    self.reader.apply_profile_configuration(&self.snapshot,&profile_id,profile_revision,config,&self.guard,current)
                }else{
                    let Some(probe)=self.probes.get(&profile_id).filter(|p|p.revision==profile_revision&&p.choices.matches(&choices)&&p.current(owner,&profile_id))else{return Rejected};
                    self.reader.apply_profile_configuration_with_probe(&self.snapshot,&profile_id,profile_revision,config,&probe.caps,&choices,&self.guard,||current()&&probe.current(owner,&profile_id))
                };
                (profile_id,result)
            },
            _=>return Rejected,
        };
        match result{
            NativeDefaultsPublication::Applied{registry,profile_revision}=>{
                owner.registry=registry;owner.registry_error=None;
                if owner.form.edit.as_ref().is_some_and(|(id,_)|id==&profile_id){owner.reset_profile_form(Some(&profile_id),window,cx);}
                cx.set_global(ProfileRegistryChanged);owner.settings_notice=Some(i18n::text("agent.settings.saved").into());cx.notify();
                Applied{profile_revision}
            },
            NativeDefaultsPublication::Rejected=>{owner.settings_notice=Some(i18n::text("agent.settings.stale").into());cx.notify();Rejected},
            NativeDefaultsPublication::Uncertain=>{
                // A save failure may have occurred AFTER atomic persistence.
                // Display actual current state only; never retry/claim rollback.
                let _=owner.reload();owner.settings_notice=Some(match i18n::locale(){i18n::Locale::ZhCn=>"无法确认配置是否保存，请核对。",i18n::Locale::EnUs=>"Could not confirm whether settings were saved; check the current values."}.into());cx.notify();Uncertain
            },
        }
    }
    pub(crate) fn dispatch(self,owner:&mut AgentWindow,window:&mut Window,cx:&mut Context<AgentWindow>)->NativeSettingsHandoffOutcome{
        if !self.token.swap(false,Ordering::AcqRel)||!OwnerScope::capture(owner,window,cx).is_some_and(|s|self.scope.same(&s))||!can_handoff(owner,window,cx)||
            self.reader.verify_current(&self.snapshot,&self.guard).is_err(){return NativeSettingsHandoffOutcome::Rejected;}
        let run=(||->Result<bool>{
            use NativeSettingsCommand::*;
            match self.command{
                AddProfile{}=>{
                    open_agent_add_owned(owner.library_root.clone(),window,cx)?;
                },
                OpenMcpManager{}=>{crate::mcp_manager_ui::open_for(window,cx)?;},
                OpenMcpNew{}|OpenMcpRow{..}=>{
                    let Some(start)=self.mcp_start else{return Ok(false)};
                    crate::mcp_manager_ui::open_for_start(owner.outbound_mcp_manager.clone(),start,window,cx)?;
                },
                AddProfilePreset{preset}=>{
                    let preset=if preset=="custom"{None}else{
                        Some(litshop_plugins::agent_catalog::builtin_agent_catalog().into_iter()
                            .find(|entry|entry.id==preset).ok_or_else(||anyhow!("Agent type unavailable"))?.kind)
                    };
                    open_agent_add_owned_preset(owner.library_root.clone(),preset,window,cx)?;
                },
                EditProfile{profile_id,profile_revision}=>{
                    if !owner.open_settings_profile_exact(profile_id,profile_revision,&self.snapshot,window,cx)?{return Ok(false);}
                },
                ReviewProfileProbe{profile_id,profile_revision}=>{
                    if !owner.open_settings_profile_exact(profile_id.clone(),profile_revision,&self.snapshot,window,cx)?{return Ok(false);}
                    anyhow::ensure!(owner.registry.profiles.iter().any(|p|p.id==profile_id&&p.revision==profile_revision&&p.enabled),"Profile unavailable");
                    // Existing native review is the sole permission to start
                    // the test's temporary process. No launch/approval here.
                    owner.settings_page=SettingsPage::Capabilities;
                    owner.test_connection(&profile_id,window,cx)?;
                    // Let the actual test review/session settle, then return
                    // to a fresh Angular physical document with real probe.
                    owner.profile_expanded=false;
                },
                DeleteProfile{profile_id,profile_revision}=>{
                    if !owner.open_settings_profile_exact(profile_id,profile_revision,&self.snapshot,window,cx)?{return Ok(false);}
                    // Existing delete confirmation; do NOT call confirm_profile_delete.
                    owner.remove_profile(window,cx)?;
                },
                SetRole{profile_id,profile_revision,role,enabled}=>{
                    if !owner.open_settings_profile_exact(profile_id,profile_revision,&self.snapshot,window,cx)?{return Ok(false);}
                    anyhow::ensure!(owner.form.roles.allows(role)!=enabled,"Saved role changed");
                    // Only the existing visible native draft. The user's
                    // actual Save in this form and its existing registry CAS
                    // are the sole persistence path.
                    owner.form.roles.set(role,enabled);
                    owner.settings_notice=None;
                }
                ReviewProfileDefaults{profile_id,profile_revision,context_budget,roles}=>{
                    let Some(budget)=native_defaults_budget(&context_budget)else{return Ok(false)};
                    let role_values=roles.value();
                    if !defaults_changed(&self.snapshot,&profile_id,profile_revision,budget,role_values)||
                        !owner.open_settings_profile_exact(profile_id,profile_revision,&self.snapshot,window,cx)?{return Ok(false)}
                    // Existing exact native profile form loaded from its private
                    // verified registry witness. Apply only a local draft of
                    // the two allowlisted fields. Native user's Save (with
                    // existing CAS/validation) is sole persistence; no launch.
                    owner.form.context_budget.update(cx,|input,cx|input.set_value(budget.display(),window,cx));
                    owner.form.roles=role_values;
                    owner.settings_notice=None;
                }
                // A commit command cannot be reinterpreted as a form review.
                ApplyProfileDefaults{..}|ApplyProfileConfiguration{..}|ApplyGlobalBuiltin{..}|ApplyGlobalRules{..}=>return Ok(false),
            }
            cx.notify();Ok(true)
        })();
        match run{
            Ok(true)=>NativeSettingsHandoffOutcome::FormOpened,
            Ok(false)=>NativeSettingsHandoffOutcome::Rejected,
            Err(error)=>{owner.report(Err(error),cx);NativeSettingsHandoffOutcome::NativeHandlerFailed},
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn settings_handoff_wire_rejects_generic_permission_or_scope_and_profile_payload(){
        let base=json!({"version":1,"type":"agent.settings.review","viewId":"fixture-view","expectedRevision":1,
            "requestId":"11111111-1111-4111-8111-111111111111","command":{"kind":"set_role","profileId":"profile-1","profileRevision":2,"role":"researcher","enabled":false}});
        let good:NativeSettingsIntent=serde_json::from_value(base.clone()).unwrap();
        assert!(request_uuid(&good.request_id).is_some());
        for command in [
            json!({"kind":"add_profile","program":"/private"}),
            json!({"kind":"set_role","profileId":"profile-1","profileRevision":2,"role":"researcher","enabled":false,"approved":true}),
            json!({"kind":"edit_profile","profileId":"profile-1","profileRevision":2,"program":"/private"}),
            json!({"kind":"answer_permission","reviewId":"a","reviewRevision":1,"optionId":"approve"}),
            json!({"kind":"set_workspace_policy","operation":"execute","scope":"outside","enabled":true}),
            json!({"kind":"set_resource","resourceId":"a","resourceRevision":1,"level":"global","enabled":true}),
        ]{
            let mut invalid=base.clone();invalid["command"]=command;
            assert!(serde_json::from_value::<NativeSettingsIntent>(invalid).is_err());
        }
        for (key,value) in [("scope",json!({"projectId":"p","generation":1})),("approved",json!(true)),("path",json!("/private")),("type",json!("agent.settings.commit"))]{
            let mut invalid=base.clone();invalid[key]=value;
            assert!(serde_json::from_value::<NativeSettingsIntent>(invalid).is_err());
        }
        assert!(request_uuid("not-an-id").is_none());
    }
    #[test]
    fn exact_settings_owner_scope_does_not_rebind_a_reopened_library_or_actor(){
        let a=OwnerScope{window:3,library:PathBuf::from("fixture"),library_epoch:Arc::new(()),library_live:Arc::new(std::sync::atomic::AtomicBool::new(true)),actor:Arc::new(std::sync::atomic::AtomicBool::new(false))};
        assert!(a.same(&a.clone()));
        assert!(!a.same(&OwnerScope{library_epoch:Arc::new(()),..a.clone()}));
        assert!(!a.same(&OwnerScope{actor:Arc::new(std::sync::atomic::AtomicBool::new(false)),..a.clone()}));
        assert!(!a.same(&OwnerScope{library:PathBuf::from("different"),..a.clone()}));
        assert!(!a.same(&OwnerScope{window:4,..a.clone()}));
        a.actor.store(true,Ordering::Release);assert!(!a.same(&a));
    }
    #[test]
    fn native_defaults_draft_wire_does_not_grant_save_or_model_override(){
        let roles=json!({"coordinator":false,"executor":false,"verifier":false,"writer":true,"reviewer":false,"translator":false,"assistant":false,"researcher":true});
        let command=json!({"kind":"review_profile_defaults","profileId":"profile-1","profileRevision":2,"contextBudget":"8192","roles":roles});
        let default:NativeSettingsCommand=serde_json::from_value(command.clone()).unwrap();
        let NativeSettingsCommand::ReviewProfileDefaults{context_budget,roles,..}=default else{unreachable!()};
        assert_eq!(native_defaults_budget(&context_budget).unwrap().display(),"8192");
        assert!(roles.value().allows(AgentRoleKind::Writer));assert!(!roles.value().allows(AgentRoleKind::Reviewer));
        assert_eq!(native_defaults_budget("default").unwrap().display(),"");
        for budget in ["0","08192","8k","4294967296"," 8192","true"]{assert!(native_defaults_budget(budget).is_none())}
        for key in ["maxOutput","contextWindow","program","model","apiKey","save","approved","configChoices"]{
            let mut invalid=command.clone();invalid[key]=json!(true);assert!(serde_json::from_value::<NativeSettingsCommand>(invalid).is_err());
        }
        let mut invalid=command.clone();invalid["roles"].as_object_mut().unwrap().remove("assistant");assert!(serde_json::from_value::<NativeSettingsCommand>(invalid).is_err());
        let mut apply=command.clone();apply["kind"]=json!("apply_profile_defaults");
        assert!(matches!(serde_json::from_value::<NativeSettingsCommand>(apply.clone()).unwrap(),NativeSettingsCommand::ApplyProfileDefaults{..}));
        apply["save"]=json!(true);assert!(serde_json::from_value::<NativeSettingsCommand>(apply).is_err());

    }

    #[test]
    fn typed_safe_metadata_apply_is_not_raw_profile_configuration(){
        let roles=json!({"coordinator":false,"executor":false,"verifier":false,"writer":true,"reviewer":false,"translator":false,"assistant":false,"researcher":true});
        let command=json!({"kind":"apply_profile_configuration","profileId":"p-1","profileRevision":2,"name":"实验模型","enabled":true,"timeoutSeconds":240,"contextBudget":"8192","roles":roles});
        assert!(matches!(serde_json::from_value::<NativeSettingsCommand>(command.clone()).unwrap(),NativeSettingsCommand::ApplyProfileConfiguration{name:Some(_),timeout_seconds:240,..}));
        for field in ["program","args","cwd","env","apiKey","configChoices","customPrompt","maxOutput","approved"]{
            let mut invalid=command.clone();invalid[field]=json!("private");assert!(serde_json::from_value::<NativeSettingsCommand>(invalid).is_err());
        }
        let mut bad=command.clone();bad["name"]=Value::Null;assert!(serde_json::from_value::<NativeSettingsCommand>(bad).is_err());
        let mut omitted=command;omitted.as_object_mut().unwrap().remove("name");
        assert!(matches!(serde_json::from_value::<NativeSettingsCommand>(omitted).unwrap(),NativeSettingsCommand::ApplyProfileConfiguration{name:None,..}));
    }

    #[test]fn mcp_manager_command_contains_no_connection_or_preset_authority(){
        assert!(matches!(serde_json::from_value::<NativeSettingsCommand>(json!({"kind":"open_mcp_manager"})).unwrap(),NativeSettingsCommand::OpenMcpManager{}));
        for field in ["endpoint","presetId","connectionId","approved","profileId","auth","path"]{let mut raw=json!({"kind":"open_mcp_manager"});raw[field]=json!("private");assert!(serde_json::from_value::<NativeSettingsCommand>(raw).is_err());}
    }

    #[test]
    fn global_builtin_worker_scope_old_library_token_never_revives(){
        let live=Arc::new(std::sync::atomic::AtomicBool::new(true));
        let scope=OwnerScope{window:7,library:PathBuf::from("fixture"),library_epoch:Arc::new(()),library_live:live.clone(),
            actor:Arc::new(std::sync::atomic::AtomicBool::new(false))};
        assert!(scope.worker_current());assert!(scope.same(&scope.clone()));
        live.store(false,Ordering::Release);
        let next=OwnerScope{library_epoch:Arc::new(()),library_live:Arc::new(std::sync::atomic::AtomicBool::new(true)),..scope.clone()};
        assert!(!scope.worker_current());assert!(!scope.same(&next));assert!(next.worker_current());
        next.actor.store(true,Ordering::Release);assert!(!next.worker_current());
    }

}
