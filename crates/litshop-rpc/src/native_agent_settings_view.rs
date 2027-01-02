//! Host-local Agent settings read projection for the actual native settings
//! owner. Reuses the existing RPC owner physical config-root/display checks;
//! no daemon, provider probe, generic write capability, raw AgentProfile,
//! authentication secret or arbitrary path crosses its renderer boundary.
//! The dedicated native Apply may call only the bound local defaults CAS.
use crate::{agent_settings_owner::{AgentSettingsDisplay,AgentSettingsOwner},roots::RootBinding,MAX_SAFE_ID};
use anyhow::{ensure,Context,Result};
use litshop_plugins::{agent_profiles::{default_registry_path,AgentRegistry,AgentRoleKind,AgentRoles},
    agent_runtime_options::ContextBudget,
    execution_result_guard::ResultGuard};
use serde_json::{json,Value};
use std::{collections::BTreeSet,path::Path};
#[path="native_profile_defaults.rs"]
mod defaults_apply;
pub use defaults_apply::{NativeDefaultsPublication,NativeProfileConfiguration,safe_configuration_name};
#[path="native_profile_probe.rs"]
mod probe_choices;
pub use probe_choices::NativeProbeChoices;
#[path="native_global_builtin.rs"]
mod global_builtin;
pub use global_builtin::NativeGlobalBuiltinPublication;
use litshop_research::owner_rule_policy::{OwnerRuleEditReview,OwnerRuleEditFailure};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum NativeGlobalRulesPublication{Applied,Rejected,Uncertain}

pub struct NativeAgentSettingsRead {
    owner:AgentSettingsOwner,
}
/// Private, exact registry witness retained by the local owner, never
/// serialized. The only outgoing value is the closed SettingsSnapshot.
pub struct NativeAgentSettingsSnapshot {
    registry:AgentRegistry,
    value:Value,
    global_builtins:Option<global_builtin::GlobalBuiltinWitness>,
    global_rules:Option<OwnerRuleEditReview>,
}
impl NativeAgentSettingsSnapshot {
    pub fn value(&self)->&Value{&self.value}
    /// Read-only snapshot carries no write authority. Only the dedicated
    /// verified physical native owner may turn this into an Apply control.
    pub fn has_global_builtin_choices(&self)->bool{self.global_builtins.is_some()}
    pub fn matches_global_builtin(&self,id:&str,revision:u64,enabled:bool)->bool{
        self.global_builtins.as_ref().and_then(|w|w.change(id,revision,enabled)).is_some()
    }
    pub fn has_global_rules_review(&self)->bool{self.global_rules.is_some()}
    pub fn matches_global_rules(&self,revision:u64,rules:&[String])->bool{
        self.global_rules.as_ref().is_some_and(|r|r.expected_revision()==revision&&r.current_rules()!=rules&&
            rules.len()<=8&&rules.iter().all(|s|!s.trim().is_empty()&&s.len()<=1024&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))))
    }
    /// Only the actual GUI owner passes a current exact negotiated probe.
    /// No provider/raw option ID is serialized or accepted here.
    pub fn probe_choices(&self,id:&str,revision:u64,caps:&litshop_plugins::acp_sessions::NegotiatedCapabilities,guard:&ResultGuard)->Option<NativeProbeChoices>{
        let profile=self.registry.profiles.iter().find(|p|p.id==id&&p.revision==revision)?;
        let choices=NativeProbeChoices::from_probe(profile,caps,guard);choices.display()?;Some(choices)
    }
    /// Host-only exact registry recheck for existing native editor reload.
    pub fn matches_registry(&self,current:&AgentRegistry)->bool{same_registry(&self.registry,current)}
    /// For a later exact native form takeover; no profile configuration
    /// escapes to the caller. Re-read/verify the witness before use.
    pub fn matches_selection(&self,id:&str,revision:u64,role:Option<(AgentRoleKind,bool)>)->bool{
        self.registry.profiles.iter().any(|profile|profile.id==id&&profile.revision==revision&&
            role.is_none_or(|(kind,enabled)|profile.roles.allows(kind)!=enabled))
    }
}
fn same_registry(a:&AgentRegistry,b:&AgentRegistry)->bool{
    a.profiles==b.profiles&&a.default_id==b.default_id&&
        [AgentRoleKind::Translator,AgentRoleKind::Assistant].into_iter().all(|role|
            a.reader_default(role).map(|p|p.id.as_str())==b.reader_default(role).map(|p|p.id.as_str()))
}
fn safe_profile_label(s:&str)->bool{
    // User profile labels are not source locators. Withhold the entire
    // projection rather than invent a name or truncate across a known secret.
    !s.trim().is_empty()&&s.len()<=256&&!s.chars().any(char::is_control)&&!s.contains(['/', '\\'])
}
fn safe_id(s:&str)->bool{
    !s.is_empty()&&s.len()<=64&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_'))
}
fn omit_null(value:&mut Value){
    match value{
        Value::Object(map)=>{map.retain(|_,v|!v.is_null());for v in map.values_mut(){omit_null(v);}},
        Value::Array(values)=>{for v in values{omit_null(v);}},
        _=>{},
    }
}
fn safe_numbers(value:&Value)->bool{
    match value{
        Value::Number(n)=>n.as_u64().is_some_and(|v|v<=MAX_SAFE_ID),
        Value::Object(m)=>m.values().all(safe_numbers),
        Value::Array(v)=>v.iter().all(safe_numbers),
        _=>true,
    }
}
fn capabilities()->Value{json!({
    "editRoles":false,"editWorkspacePolicy":false,"editResource":false,"reviewPending":false,
    "addProfile":false,"editProfile":false,"deleteProfile":false
})}

impl NativeAgentSettingsRead{
    /// The native host cannot choose a renderer-supplied settings path. It
    /// binds only the established device config directory; a missing or
    /// physically changed root is unavailable, not implicitly created.
    pub fn open_device()->Result<Self>{
        let registry=default_registry_path()?;
        let owner=Self::at_existing_root(registry.parent().context("Device settings unavailable")?)?;
        owner.verify_device_path()?;
        Ok(owner)
    }
    fn at_existing_root(root:&Path)->Result<Self>{Ok(Self{owner:AgentSettingsOwner::open(root,false)?})}
    pub fn verify_device_path(&self)->Result<()>{
        self.verify_expected_registry(&default_registry_path()?)
    }
    fn verify_expected_registry(&self,expected:&Path)->Result<()>{
        // Compare physically validated canonical root, not the lexical
        // default path (Windows may return a verbatim drive prefix).
        // Both the expected root and the retained owner independently
        // validate their current physical identity without path fallback.
        let root=expected_config_root(expected)?;
        ensure!(root.path().join("agent-profiles.json")==self.owner.registry_path(),"Device settings owner changed");
        self.owner.verify_controls(None)?;
        root.verify()
    }
    pub fn read(&self,locale:&str,view_id:&str,revision:u64,guard:&ResultGuard)->Result<NativeAgentSettingsSnapshot>{
        self.verify_device_path()?;
        let result=self.read_current(locale,view_id,revision,guard)?;
        self.verify_device_path()?;
        Ok(result)
    }
    fn read_current(&self,locale:&str,view_id:&str,revision:u64,guard:&ResultGuard)->Result<NativeAgentSettingsSnapshot>{
        ensure!(matches!(locale,"zh-CN"|"en-US")&&safe_id(view_id)&&revision>0&&revision<=MAX_SAFE_ID,"Invalid owner settings view");
        let AgentSettingsDisplay{registry,rows,routes,resources}=self.owner.read_display()?;
        ensure!(rows.len()<=64&&rows.len()==registry.profiles.len(),"Invalid settings profile count");
        let mut profiles=Vec::with_capacity(rows.len());let mut ids=BTreeSet::new();
        for row in rows{
            ensure!(safe_id(&row.id)&&safe_profile_label(&row.name)&&row.revision>0&&row.revision<=MAX_SAFE_ID&&ids.insert(row.id.clone()),"Agent display unavailable");
            // Explicit allowlist is the existing AgentSettingsView contract.
            // Source objects are the already scrubbed plugin display DTOs,
            // not AgentProfile/config values or resolved route credentials.
            let network=routes.as_ref().and_then(|r|r.get(&row.id));
            let mut value=json!({
                "id":row.id,"revision":row.revision,"name":row.name,"enabled":row.enabled,
                "roles":row.roles,"provider":row.provider,"contextBudget":row.context_budget,
                "transport":row.transport,"toolCount":row.tool_count,"policies":row.policies,
                "model":row.model,"thinking":row.thinking,"modelConfigured":row.model_configured,
                "thinkingConfigured":row.thinking_configured,"modelOverview":row.model_overview,
                "connection":row.connection,"prompt":row.prompt,"network":network
            });
            omit_null(&mut value);
            ensure!(safe_numbers(&value),"Agent display numeric bound");
            guard.check_json(&value)?;
            profiles.push(value);
        }
        let mut value=json!({"version":1,"viewId":view_id,"revision":revision,"locale":locale,"profiles":profiles,"capabilities":capabilities()});
        if let Some(rows)=resources{
            ensure!(rows.len()<=16,"Invalid global resource rows");
            let mut seen=BTreeSet::new();let mut display=vec![];
            for row in rows{
                let prefix=format!("builtin/{}/",row.module);
                let suffix=row.id.strip_prefix(prefix.as_str()).context("Invalid global resource identity")?;
                ensure!(matches!(row.module.as_str(),"skills"|"workflows")&&!suffix.is_empty()&&suffix.len()<=64&&
                    suffix.as_bytes()[0].is_ascii_lowercase()&&suffix.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'-')&&
                    seen.insert(row.id.clone())&&safe_profile_label(&row.name),"Invalid global resource display");
                display.push(json!({"id":row.id.replace('/',"."),"revision":revision,"name":row.name,"level":"global","module":row.module,
                    "selected":row.selected,"effective":row.selected,"editable":false}));
            }
            // Selected is actual saved built-in preference, effective is
            // configured availability only; no applied/active prompt claim.
            value["resources"]=Value::Array(display);
        }
        // Device-local saved outbound presets only: not live connections,
        // inbound authorization, selected/effective resources, or a grant.
        // Empty verified store is an empty array; unavailable optional data
        // stays absent and never disables unrelated settings projection.
        if let Ok(saved)=self.owner.read_saved_mcp_display(guard){value["mcpPresets"]=saved;}
        // Global device Rules only. Research/Task rules require their own
        // independently bound research owner and never leak into this view.
        // A corrupt/unavailable optional layer remains absent, not invented.
        let global_rules=if let Ok((saved_revision,rules,review))=self.owner.read_global_rules_display(guard){
            value["ownerRules"]=json!([{"level":"global","savedRevision":saved_revision.to_string(),"rules":rules}]);Some(review)
        }else{None};
        ensure!(safe_numbers(&value),"Agent settings numeric bound");
        guard.check_json(&value)?;
        let bytes=serde_json::to_vec(&value)?;
        ensure!(bytes.len()<=crate::MAX_FRAME_BYTES,"Agent settings projection bound");
        guard.check_bytes(&bytes)?;
        let actual=self.owner.read_registry()?;
        ensure!(same_registry(&registry,&actual),"Device settings changed");
        self.owner.verify_controls(None)?;
        let global_builtins=global_builtin::GlobalBuiltinWitness::capture(&value,revision);
        Ok(NativeAgentSettingsSnapshot{registry,value,global_builtins,global_rules})
    }
    /// Re-check exact held config identity + registry semantics immediately
    /// before an existing native form handoff. Does not grant save authority.
    pub fn verify_current(&self,snapshot:&NativeAgentSettingsSnapshot,guard:&ResultGuard)->Result<()>{
        self.verify_device_path()?;
        self.verify_snapshot(snapshot,guard)
    }
    /// Called only by the trusted dedicated physical AgentWindow after
    /// consuming the exact user's Apply receipt. No renderer path, no generic
    /// owner RPC, no launch or review grant. Verify the actual current owner,
    /// retained device-root identity, exact snapshot and all lock controls
    /// before the existing registry publication with its original full digest.
    pub fn apply_profile_defaults(&self,snapshot:&NativeAgentSettingsSnapshot,profile_id:&str,expected_revision:u64,budget:ContextBudget,roles:AgentRoles,guard:&ResultGuard,current:impl Fn()->bool)->NativeDefaultsPublication{
        let Ok(expected)=default_registry_path()else{return NativeDefaultsPublication::Rejected};
        self.apply_profile_defaults_expected(&expected,snapshot,profile_id,expected_revision,budget,roles,guard,current)
    }
    fn apply_profile_defaults_expected(&self,expected:&Path,snapshot:&NativeAgentSettingsSnapshot,profile_id:&str,expected_revision:u64,budget:ContextBudget,roles:AgentRoles,guard:&ResultGuard,current:impl Fn()->bool)->NativeDefaultsPublication{
        if !safe_id(profile_id)||!snapshot.matches_selection(profile_id,expected_revision,None){return NativeDefaultsPublication::Rejected}
        let verify=||current()&&self.verify_expected_registry(expected).is_ok()&&
            self.verify_snapshot(snapshot,guard).is_ok()&&self.owner.verify_controls(Some(profile_id)).is_ok()&&current();
        if !verify(){return NativeDefaultsPublication::Rejected}
        // Owner path, never a caller/renderer-supplied file. The test helper
        // can verify an isolated expected registry; production uses default.
        defaults_apply::publish_defaults(&self.owner.registry_path(),&snapshot.registry,profile_id,expected_revision,budget,roles,verify)
    }
    /// Dedicated saved-metadata Apply, not an ACP provider configuration writer.
    /// Optional changed display name is validated/guarded as clear text;
    /// omitted name preserves the exact private registry value.
    pub fn apply_profile_configuration(&self,snapshot:&NativeAgentSettingsSnapshot,profile_id:&str,expected_revision:u64,config:NativeProfileConfiguration,guard:&ResultGuard,current:impl Fn()->bool)->NativeDefaultsPublication{
        let Ok(expected)=default_registry_path()else{return NativeDefaultsPublication::Rejected};
        if !safe_id(profile_id)||!snapshot.matches_selection(profile_id,expected_revision,None)||
            config.name.as_deref().is_some_and(|name|!safe_configuration_name(name)||guard.check_bytes(name.as_bytes()).is_err()||guard.check_json(&json!(name)).is_err()){
            return NativeDefaultsPublication::Rejected
        }
        let verify=||current()&&self.verify_expected_registry(&expected).is_ok()&&
            self.verify_snapshot(snapshot,guard).is_ok()&&self.owner.verify_controls(Some(profile_id)).is_ok()&&current();
        if !verify(){return NativeDefaultsPublication::Rejected}
        defaults_apply::publish_configuration(&self.owner.registry_path(),&snapshot.registry,profile_id,expected_revision,config,verify)
    }
    /// Same exact native user Apply, with a host-only held Ready probe.
    /// Ordinals are meaningful only in that immutable view and never raw
    /// provider values. The GUI must keep its actual probe Arc current.
    pub fn apply_profile_configuration_with_probe(&self,snapshot:&NativeAgentSettingsSnapshot,profile_id:&str,expected_revision:u64,config:NativeProfileConfiguration,
        caps:&litshop_plugins::acp_sessions::NegotiatedCapabilities,patch:&std::collections::BTreeMap<String,u8>,guard:&ResultGuard,current:impl Fn()->bool)->NativeDefaultsPublication{
        let Ok(expected)=default_registry_path()else{return NativeDefaultsPublication::Rejected};
        let Some(profile)=snapshot.registry.profiles.iter().find(|p|p.id==profile_id&&p.revision==expected_revision)else{return NativeDefaultsPublication::Rejected};
        if !safe_id(profile_id)||config.name.as_deref().is_some_and(|name|!safe_configuration_name(name)||guard.check_bytes(name.as_bytes()).is_err()||guard.check_json(&json!(name)).is_err()){
            return NativeDefaultsPublication::Rejected
        }
        let Some(choices)=NativeProbeChoices::from_probe(profile,caps,guard).resolve(profile,patch)else{return NativeDefaultsPublication::Rejected};
        // Guard resolved cleartext privately too; saved options have passed
        // existing profile validation but never leave the native owner.
        if guard.check_json(&json!(choices)).is_err(){return NativeDefaultsPublication::Rejected}
        let verify=||current()&&self.verify_expected_registry(&expected).is_ok()&&
            self.verify_snapshot(snapshot,guard).is_ok()&&self.owner.verify_controls(Some(profile_id)).is_ok()&&current();
        if !verify(){return NativeDefaultsPublication::Rejected}
        defaults_apply::publish_configuration_choices(&self.owner.registry_path(),&snapshot.registry,profile_id,expected_revision,config,Some(choices),verify)
    }
    /// Dedicated native owner's explicit single packaged Global Apply.
    /// This is NOT a general RPC action, workspace grant, or prompt update.
    /// The actual physical caller must retain/recheck its one-use owner
    /// receipt; this method only handles the local storage effect.
    pub fn apply_global_builtin(&self,snapshot:&NativeAgentSettingsSnapshot,id:&str,revision:u64,enabled:bool,
        guard:&ResultGuard,current:impl Fn()->bool)->NativeGlobalBuiltinPublication{
        let Ok(expected)=default_registry_path()else{return NativeGlobalBuiltinPublication::Rejected};
        self.apply_global_builtin_expected(&expected,snapshot,id,revision,enabled,guard,current)
    }
    fn apply_global_builtin_expected(&self,expected:&Path,snapshot:&NativeAgentSettingsSnapshot,id:&str,revision:u64,enabled:bool,
        guard:&ResultGuard,current:impl Fn()->bool)->NativeGlobalBuiltinPublication{
        let Some(change)=snapshot.global_builtins.as_ref().and_then(|w|w.change(id,revision,enabled))else{return NativeGlobalBuiltinPublication::Rejected};
        let verify=||current()&&self.verify_expected_registry(expected).is_ok()&&self.verify_snapshot(snapshot,guard).is_ok()&&
            self.owner.verify_global_extension_controls().is_ok()&&current();
        if !verify(){return NativeGlobalBuiltinPublication::Rejected}
        global_builtin::publish(&self.owner.registry_path(),change,verify)
    }
    /// Exact device-owned global Rules Apply, moves the original catalog/root
    /// revision witness captured at presentation. Never re-prepares a
    /// successor review or changes an active prompt / research task.
    pub fn apply_global_rules(&self,snapshot:NativeAgentSettingsSnapshot,revision:u64,rules:Vec<String>,guard:&ResultGuard,current:impl Fn()->bool)->NativeGlobalRulesPublication{
        let Ok(expected)=default_registry_path()else{return NativeGlobalRulesPublication::Rejected};
        self.apply_global_rules_expected(&expected,snapshot,revision,rules,guard,current)
    }
    fn apply_global_rules_expected(&self,expected:&Path,mut snapshot:NativeAgentSettingsSnapshot,revision:u64,rules:Vec<String>,guard:&ResultGuard,current:impl Fn()->bool)->NativeGlobalRulesPublication{
        use NativeGlobalRulesPublication::*;
        if !snapshot.matches_global_rules(revision,&rules)||!current()||self.verify_expected_registry(expected).is_err()||
            self.verify_snapshot(&snapshot,guard).is_err(){return Rejected}
        let Some(review)=snapshot.global_rules.take()else{return Rejected};
        let Ok(review)=review.with_proposed_rules(rules,guard)else{return Rejected};
        // Existing review verifies the pinned physical catalog in the SQL
        // transaction. Also retain the original config owner/view throughout
        // admission, including after a SQLite busy wait. No re-preparation
        // against a newer profile/root or Rules revision.
        let verify=||current()&&self.verify_expected_registry(expected).is_ok()&&
            self.verify_snapshot(&snapshot,guard).is_ok()&&current();
        match review.approve_global_guarded_if(true,guard,&verify){
            Ok(receipt) if receipt.changed&&revision.checked_add(1)==Some(receipt.revision)=>{
                if self.verify_expected_registry(expected).is_ok(){Applied}else{Uncertain}
            },
            Err(OwnerRuleEditFailure::BeforeCommit{..})=>Rejected,
            _=>Uncertain,
        }
    }
    fn verify_snapshot(&self,snapshot:&NativeAgentSettingsSnapshot,guard:&ResultGuard)->Result<()>{
        let actual=self.owner.read_registry()?;
        ensure!(same_registry(&snapshot.registry,&actual),"Device settings changed");
        guard.check_json(&snapshot.value)?;
        guard.check_bytes(&serde_json::to_vec(&snapshot.value)?)?;
        self.owner.verify_controls(None)
    }
}

/// Device-global configuration only; the request never supplies an arbitrary
/// file or path. This checks ordinary physical identity, not a hostile OS
/// filesystem sandbox.
fn expected_config_root(expected_registry:&Path)->Result<RootBinding>{
    ensure!(expected_registry.file_name().and_then(|n|n.to_str())==Some("agent-profiles.json"),"Device configuration unavailable");
    RootBinding::open(expected_registry.parent().context("Device configuration unavailable")?)
}

/// Actual host-owned read-only serial lane for the canonical SettingsView.
/// It deliberately has no command, approval, profile update, provider or
/// launch methods. The foreground/physical owner must opt in with its
/// already reviewed device root and current owner/job epoch callback; hold
/// the existing lifetime witness when rebuilding the lane after retirement.
/// No renderer-supplied path or implicit config initialization.
pub struct NativeAgentSettingsReadLane{
    reader:NativeAgentSettingsRead,
    reviewed:RootBinding,
    guard:ResultGuard,
    revision:u64,
    retired:bool,
    #[cfg(test)] fixture_registry:Option<std::path::PathBuf>,
}
impl NativeAgentSettingsReadLane{
    pub fn open_reviewed_device(reviewed_config:&Path,guard:ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        Self::bind(reviewed_config,&default_registry_path()?,guard,current)
    }
    fn bind(reviewed_config:&Path,expected_registry:&Path,guard:ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        ensure!(current(),"Native settings owner changed");
        let reviewed=RootBinding::open(reviewed_config)?;
        let expected=expected_config_root(expected_registry)?;
        ensure!(reviewed.path()==expected.path(),"Device settings root differs from reviewed configuration");
        reviewed.verify()?;expected.verify()?;
        let reader=NativeAgentSettingsRead::at_existing_root(reviewed.path())?;
        reader.verify_expected_registry(expected_registry)?;
        reviewed.verify()?;
        ensure!(current(),"Native settings owner changed");
        Ok(Self{reader,reviewed,guard,revision:0,retired:false,#[cfg(test)] fixture_registry:None})
    }
    fn verify(&mut self,expected_registry:&Path,current:&dyn Fn()->bool)->Result<()>{
        ensure!(!self.retired,"Native settings owner retired");
        let result=(||{
            ensure!(current(),"Native settings owner changed");
            self.reviewed.verify()?;
            self.reader.verify_expected_registry(expected_registry)?;
            ensure!(current(),"Native settings owner changed");
            Ok(())
        })();
        if result.is_err(){self.retired=true;}
        result
    }
    pub(crate) fn matches_reviewed_root(&self,root:&RootBinding)->bool{&self.reviewed==root}
    fn expected_registry_path(&self)->Result<std::path::PathBuf>{
        #[cfg(test)]
        if let Some(path)=&self.fixture_registry{return Ok(path.clone())}
        default_registry_path()
    }
    /// Same physical device-root/lifetime check for the trusted native
    /// dispatcher capability observation. Never reads a renderer path.
    pub(crate) fn verify_current(&mut self,current:&dyn Fn()->bool)->Result<()>{
        let expected=self.expected_registry_path().inspect_err(|_|self.retire())?;
        self.verify(&expected,current)
    }
    // Only tests may inject the exact isolated fixture registry instead of
    // the device-default path. The same actual read/verify/lane runs; no
    // global environment mutation or simulated settings callback.
    #[cfg(test)]
    pub(crate) fn open_fixture(reviewed:&Path,registry:&Path,guard:ResultGuard,current:&dyn Fn()->bool)->Result<Self>{
        let mut lane=Self::bind(reviewed,registry,guard,current)?;lane.fixture_registry=Some(registry.to_owned());Ok(lane)
    }
    pub fn retired(&self)->bool{self.retired}
    pub fn retire(&mut self){self.retired=true;}
    /// Only a fresh explicit GET agent/settings on the real owner lane
    /// should call this. Host supplies locale; renderer selects no scope.
    /// Fresh registry edits can be observed on later explicit reads, not
    /// used as grants. A revoked owner/root cannot be resurrected here.
    pub fn read(&mut self,locale:&str,current:&dyn Fn()->bool)->Result<Value>{
        let expected=self.expected_registry_path().inspect_err(|_|self.retire())?;
        self.read_expected(locale,&expected,current)
    }
    fn read_expected(&mut self,locale:&str,expected_registry:&Path,current:&dyn Fn()->bool)->Result<Value>{
        self.verify(expected_registry,current)?;
        ensure!(matches!(locale,"zh-CN"|"en-US"),"Invalid owner settings locale");
        let revision=self.revision.checked_add(1).filter(|n|*n<=MAX_SAFE_ID).context("Native settings view limit")?;
        self.revision=revision;
        let snapshot=self.reader.read_current(locale,&uuid::Uuid::new_v4().to_string(),revision,&self.guard);
        // Even error results recheck owner/root so that a failed old view
        // cannot allow later reuse of a revoked or replaced owner.
        self.verify(expected_registry,current)?;
        let snapshot=snapshot?;
        let value=snapshot.value().clone();
        ensure!(value["capabilities"].as_object().is_some_and(|caps|caps.len()==7&&caps.values().all(|v|v.as_bool()==Some(false))),"Read-only settings capability changed");
        self.guard.check_json(&value)?;
        let bytes=serde_json::to_vec(&value)?;
        ensure!(bytes.len()<=crate::MAX_FRAME_BYTES,"Agent settings projection bound");
        self.guard.check_bytes(&bytes)?;
        self.verify(expected_registry,current)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_plugins::agent_profiles::AgentProfile;

    #[test]
    fn actual_native_settings_saved_mcp_presets_only_labels_no_enable_or_write()->Result<()>{
        use litshop_plugins::{mcp_presets::{McpPreset,McpPresetStore},mcp_client::McpProtocol};
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let read=NativeAgentSettingsRead::at_existing_root(&root)?;let guard=ResultGuard::default();
        let empty=read.read_current("zh-CN","saved-mcp",1,&guard)?;
        assert_eq!(empty.value()["mcpPresets"],json!([]));assert_eq!(std::fs::read_dir(&root)?.count(),0);
        let path=root.join("outbound-mcp-presets.json");
        let mut store=McpPresetStore::load(&path)?;
        store.insert(McpPreset::new("private-preset-a","Research connector","https://example.com/mcp",McpProtocol::V2025_11_25)?)?;
        store.insert(McpPreset::new("private-preset-b","Research connector","https://example.org/service",McpProtocol::V2026_07_28)?)?;
        store.save()?;
        let before=std::fs::read(&path)?;let count=std::fs::read_dir(&root)?.count();
        let view=read.read_current("zh-CN","saved-mcp",2,&guard)?;
        let expected=json!([{"name":"Research connector","kind":"outbound","state":"saved"},{"name":"Research connector","kind":"outbound","state":"saved"}]);
        assert_eq!(view.value()["mcpPresets"],expected,"Distinct saved IDs may have the same human nickname");
        let wire=serde_json::to_string(view.value())?;
        for hidden in ["private-preset-a","private-preset-b","example.com","example.org","outbound-mcp-presets.json"]{assert!(!wire.contains(hidden),"{hidden}");}
        assert!(view.value()["capabilities"].as_object().unwrap().values().all(|v|v==false));
        assert_eq!(std::fs::read(&path)?,before);assert_eq!(std::fs::read_dir(&root)?.count(),count);
        // A managed-secret matcher applies to displayed names only. The
        // optional category is omitted, other genuine settings still read.
        let guarded=ResultGuard::default();guarded.replace_matcher(std::sync::Arc::new(|bytes|bytes.windows(b"Research connector".len()).any(|v|v==b"Research connector")));
        let denied=read.read_current("en-US","saved-mcp",3,&guarded)?;
        assert!(denied.value().get("mcpPresets").is_none());assert_eq!(denied.value()["profiles"],json!([]));
        let mut update=McpPresetStore::load(&path)?;
        update.update("private-preset-a",1,"/private/location","https://example.com/mcp",McpProtocol::V2025_11_25)?;update.save()?;
        let denied=read.read_current("en-US","saved-mcp",4,&guard)?;
        assert!(denied.value().get("mcpPresets").is_none(),"Path-like nickname never escapes");
        let raw=b"{malformed saved data";std::fs::write(&path,raw)?;
        let unavailable=read.read_current("en-US","saved-mcp",5,&guard)?;
        assert!(unavailable.value().get("mcpPresets").is_none(),"Corrupt data cannot be shown as empty saved list");
        assert_eq!(std::fs::read(&path)?,raw);assert_eq!(unavailable.value()["profiles"],json!([]));
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn actual_native_settings_saved_mcp_presets_reject_aliases_without_read_or_recovery()->Result<()>{
        use std::os::unix::fs::symlink;
        let temp=tempfile::tempdir()?;let base=temp.path().canonicalize()?;
        let root=base.join("device");std::fs::create_dir(&root)?;
        let outside=base.join("outside-data");std::fs::write(&outside,b"private external bytes")?;
        let fixed=root.join("outbound-mcp-presets.json");symlink(&outside,&fixed)?;
        let read=NativeAgentSettingsRead::at_existing_root(&root)?;
        let view=read.read_current("en-US","saved-mcp",1,&ResultGuard::default())?;
        assert!(view.value().get("mcpPresets").is_none());assert_eq!(view.value()["profiles"],json!([]));
        assert_eq!(std::fs::read(&outside)?,b"private external bytes");assert!(std::fs::symlink_metadata(&fixed)?.file_type().is_symlink());
        assert_eq!(std::fs::read_dir(&root)?.count(),1);
        Ok(())
    }

    #[test]
    fn actual_native_settings_read_lane_exact_root_owner_and_empty_read_only()->Result<()>{
        let tmp=tempfile::tempdir()?;let base=tmp.path().canonicalize()?;
        let root=base.join("litshop");std::fs::create_dir(&root)?;
        let other=base.join("other");std::fs::create_dir(&other)?;
        let registry=root.join("agent-profiles.json");
        let guard=ResultGuard::default();
        assert!(NativeAgentSettingsReadLane::bind(&other,&registry,guard.clone(),&||true).is_err());
        assert!(NativeAgentSettingsReadLane::bind(&root,&registry,guard.clone(),&||false).is_err());
        let mut lane=NativeAgentSettingsReadLane::bind(&root,&registry,guard,&||true)?;
        let first=lane.read_expected("zh-CN",&registry,&||true)?;
        assert_eq!(first["revision"],1);assert_eq!(first["profiles"],json!([]));
        assert_eq!(first["ownerRules"],json!([{"level":"global","savedRevision":"0","rules":[]}]));
        assert!(first["capabilities"].as_object().unwrap().values().all(|b|b==false));
        let second=lane.read_expected("en-US",&registry,&||true)?;
        assert_eq!(second["revision"],2);assert_ne!(first["viewId"],second["viewId"]);
        assert_eq!(second["locale"],"en-US");assert_eq!(std::fs::read_dir(&root)?.count(),0);
        assert_eq!(std::fs::read_dir(&other)?.count(),0);
        assert!(lane.read_expected("zh-CN",&registry,&||false).is_err()&&lane.retired());
        assert!(lane.read_expected("zh-CN",&registry,&||true).is_err());
        Ok(())
    }
    #[test]
    fn actual_native_settings_read_lane_rechecks_registry_and_retires_replaced_root()->Result<()>{
        let tmp=tempfile::tempdir()?;let base=tmp.path().canonicalize()?;
        let root=base.join("litshop");std::fs::create_dir(&root)?;
        let registry=root.join("agent-profiles.json");
        let mut stored=AgentRegistry::default();
        let profile=AgentProfile::new("Saved fixture".into(),root.join("private-program"))?;
        let revision=profile.revision;stored.insert(profile)?;stored.save(&registry)?;
        let guard=ResultGuard::default();
        let mut lane=NativeAgentSettingsReadLane::bind(&root,&registry,guard.clone(),&||true)?;
        let before=lane.read_expected("en-US",&registry,&||true)?;
        assert_eq!(before["profiles"][0]["name"],"Saved fixture");
        assert!(!serde_json::to_string(&before)?.contains("private-program"));
        let mut changed=AgentRegistry::load(&registry)?;
        let mut p=changed.profiles[0].clone();p.name="Changed fixture".into();p.revision+=1;
        changed.update(p,revision)?;changed.save(&registry)?;
        let after=lane.read_expected("en-US",&registry,&||true)?;
        assert_eq!(after["profiles"][0]["name"],"Changed fixture");
        guard.replace_matcher(std::sync::Arc::new(|bytes|bytes.windows(b"Changed fixture".len()).any(|part|part==b"Changed fixture")));
        assert!(lane.read_expected("en-US",&registry,&||true).is_err());
        assert!(!lane.retired(),"data disclosure failure isn't a root replacement");
        let old=base.join("held");std::fs::rename(&root,&old)?;std::fs::create_dir(&root)?;
        assert!(lane.read_expected("en-US",&registry,&||true).is_err()&&lane.retired());
        assert_eq!(std::fs::read_dir(&root)?.count(),0);
        std::fs::remove_dir(&root)?;std::fs::rename(&old,&root)?;
        assert!(lane.read_expected("en-US",&registry,&||true).is_err(),"old retired lane cannot resurrect even after root restored");
        Ok(())
    }
    #[test]
    fn actual_native_settings_snapshot_absent_registry_is_read_only()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let read=NativeAgentSettingsRead::at_existing_root(&root)?;
        let view=read.read_current("zh-CN","fixture-view",1,&ResultGuard::default())?;
        assert_eq!(view.value()["profiles"],json!([]));
        assert_eq!(view.value()["ownerRules"],json!([{"level":"global","savedRevision":"0","rules":[]}]));
        assert_eq!(view.value()["resources"].as_array().unwrap().len(),5);
        assert!(view.value()["capabilities"].as_object().unwrap().values().all(|b|b==false));
        assert_eq!(std::fs::read_dir(&root)?.count(),0);
        Ok(())
    }
    #[test]
    fn actual_native_settings_snapshot_uses_safe_saved_fields_and_stale_refusal()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let registry=root.join("agent-profiles.json");
        let mut stored=AgentRegistry::default();
        let profile=AgentProfile::new("Fixture".into(),root.join("private-program"))?;
        let id=profile.id.clone();let revision=profile.revision;stored.insert(profile)?;stored.save(&registry)?;
        let read=NativeAgentSettingsRead::at_existing_root(&root)?;
        let guard=ResultGuard::default();
        let view=read.read_current("en-US","fixture-view",2,&guard)?;
        let p=&view.value()["profiles"][0];
        assert_eq!(p["name"],"Fixture");assert_eq!(p["id"],id);assert_eq!(p["revision"],revision);
        assert!(p.get("program").is_none()&&p.get("cwd").is_none()&&p.get("environmentRefs").is_none());
        assert!(!serde_json::to_string(view.value())?.contains("private-program"));
        assert!(view.matches_selection(&id,revision,None));assert!(!view.matches_selection(&id,revision+1,None));
        read.verify_snapshot(&view,&guard)?;
        let guarded=ResultGuard::default();
        guarded.replace_matcher(std::sync::Arc::new(|bytes|bytes.windows(b"Fixture".len()).any(|part|part==b"Fixture")));
        assert!(read.verify_snapshot(&view,&guarded).is_err());
        assert!(read.read_current("en-US","guarded",3,&guarded).is_err());
        assert!(!safe_profile_label("/home/private")&&!safe_profile_label("C:\\private"));
        let mut latest=AgentRegistry::load(&registry)?;
        let mut changed=latest.profiles[0].clone();changed.name="Changed".into();changed.revision+=1;
        latest.update(changed,revision)?;latest.save(&registry)?;
        assert!(read.verify_snapshot(&view,&guard).is_err());
        let fresh=read.read_current("en-US","fresh",3,&guard)?;
        assert_eq!(fresh.value()["profiles"][0]["name"],"Changed");
        Ok(())
    }
    #[test]
    fn dedicated_native_defaults_apply_requires_same_physical_device_scope_guard_and_snapshot()->Result<()>{
        let temp=tempfile::tempdir()?;let base=temp.path().canonicalize()?;
        let root=base.join("device");std::fs::create_dir(&root)?;
        let registry=root.join("agent-profiles.json");
        let profile=AgentProfile::new("Exact fixture profile".into(),root.join("private-program"))?;
        let id=profile.id.clone();let roles=profile.roles;let mut stored=AgentRegistry::default();stored.insert(profile)?;stored.save(&registry)?;
        let original=std::fs::read(&registry)?;
        let reader=NativeAgentSettingsRead::at_existing_root(&root)?;let guard=ResultGuard::default();
        let view=reader.read_current("zh-CN","fixture-view",1,&guard)?;let budget=ContextBudget::parse("12k")?;
        let other=base.join("foreign");std::fs::create_dir(&other)?;let foreign=other.join("agent-profiles.json");std::fs::write(&foreign,&original)?;
        assert!(matches!(reader.apply_profile_defaults_expected(&foreign,&view,&id,1,budget,roles,&guard,||true),NativeDefaultsPublication::Rejected));
        assert!(matches!(reader.apply_profile_defaults_expected(&registry,&view,&id,1,budget,roles,&guard,||false),NativeDefaultsPublication::Rejected));
        let guarded=ResultGuard::default();
        guarded.replace_matcher(std::sync::Arc::new(|bytes|bytes.windows(b"Exact fixture profile".len()).any(|p|p==b"Exact fixture profile")));
        assert!(matches!(reader.apply_profile_defaults_expected(&registry,&view,&id,1,budget,roles,&guarded,||true),NativeDefaultsPublication::Rejected));
        assert_eq!(std::fs::read(&registry)?,original);assert_eq!(std::fs::read(&foreign)?,original);
        assert!(matches!(reader.apply_profile_defaults_expected(&registry,&view,&id,1,budget,roles,&guard,||true),NativeDefaultsPublication::Applied{profile_revision:2,..}));
        let fresh=reader.read_current("zh-CN","fresh-view",2,&guard)?;
        assert_eq!(fresh.value()["profiles"][0]["contextBudget"],12000);
        assert_eq!(fresh.value()["profiles"][0]["revision"],2);
        assert!(matches!(reader.apply_profile_defaults_expected(&registry,&view,&id,1,ContextBudget::parse("16k")?,roles,&guard,||true),NativeDefaultsPublication::Rejected));
        assert_eq!(AgentRegistry::load(&registry)?.profiles[0].context_budget,budget);
        Ok(())
    }

    #[test]
    fn actual_global_builtin_apply_cas_one_saved_row_and_no_initial_read_write()->Result<()>{
        use litshop_research::study_extensions::{global_catalog,global_builtin_selections,Policy,Scope};
        use NativeGlobalBuiltinPublication::*;
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let registry=root.join("agent-profiles.json");let db=root.join("study-extensions.sqlite3");
        let reader=NativeAgentSettingsRead::at_existing_root(&root)?;let guard=ResultGuard::default();
        let catalog=global_catalog();let entry=&catalog.entries[0];let id=entry.id.replace('/',".");
        let view=reader.read_current("zh-CN","global-view",1,&guard)?;
        assert!(view.has_global_builtin_choices());assert!(view.matches_global_builtin(&id,1,false));
        assert_eq!(view.value()["capabilities"]["editResource"],false);
        assert!(!db.exists()&&!registry.exists());
        for (bad,revision,enabled) in [("workspace.skills.author-skill",1,false),("builtin.skills.unknown",1,false),(id.as_str(),2,false),(id.as_str(),1,true)]{
            assert!(!view.matches_global_builtin(bad,revision,enabled));
            assert_eq!(reader.apply_global_builtin_expected(&registry,&view,bad,revision,enabled,&guard,||true),Rejected);
            assert!(!db.exists());
        }
        assert_eq!(reader.apply_global_builtin_expected(&registry,&view,&id,1,false,&guard,||false),Rejected);
        assert!(!db.exists());
        let foreign=tempfile::tempdir()?;let foreign_registry=foreign.path().canonicalize()?.join("agent-profiles.json");
        assert_eq!(reader.apply_global_builtin_expected(&foreign_registry,&view,&id,1,false,&guard,||true),Rejected);
        assert!(!foreign_registry.parent().unwrap().join("study-extensions.sqlite3").exists());
        // Existing actual Policy transaction is the sole write; global
        // policy only, no registry, workspace, session or launch change.
        assert_eq!(reader.apply_global_builtin_expected(&registry,&view,&id,1,false,&guard,||true),Applied);
        let rows=global_builtin_selections(&registry)?;
        assert_eq!(rows.iter().filter(|row|!row.selected).count(),1);
        assert!(!rows.iter().find(|row|row.id==entry.id).unwrap().selected);
        assert!(!registry.exists());
        let bytes=std::fs::read(&db)?;
        assert_eq!(reader.apply_global_builtin_expected(&registry,&view,&id,1,false,&guard,||true),Rejected);
        assert_eq!(std::fs::read(&db)?,bytes);
        let fresh=reader.read_current("zh-CN","global-new",2,&guard)?;
        assert!(fresh.matches_global_builtin(&id,2,true));
        // Another actual owner changes the viewed bool before this request.
        let policy=Policy::open(&registry)?;policy.set(&catalog,&entry.id,Scope::Global,true,&entry.digest)?;drop(policy);
        let external=std::fs::read(&db)?;
        assert_eq!(reader.apply_global_builtin_expected(&registry,&fresh,&id,2,true,&guard,||true),Rejected);
        assert_eq!(std::fs::read(&db)?,external);
        let latest=reader.read_current("zh-CN","global-latest",3,&guard)?;
        assert!(latest.matches_global_builtin(&id,3,false));
        let changed_guard=ResultGuard::default();let blocked=entry.title.as_bytes().to_vec();
        changed_guard.replace_matcher(std::sync::Arc::new(move|bytes|bytes.windows(blocked.len()).any(|x|x==blocked.as_slice())));
        assert_eq!(reader.apply_global_builtin_expected(&registry,&latest,&id,3,false,&changed_guard,||true),Rejected);
        assert_eq!(std::fs::read(&db)?,external);
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn actual_global_builtin_apply_rejects_replaced_root_and_untrusted_sidecar()->Result<()>{
        use std::os::unix::fs::symlink;
        use NativeGlobalBuiltinPublication::*;
        let temp=tempfile::tempdir()?;let base=temp.path().canonicalize()?;
        let root=base.join("device");std::fs::create_dir(&root)?;
        let registry=root.join("agent-profiles.json");
        let reader=NativeAgentSettingsRead::at_existing_root(&root)?;let guard=ResultGuard::default();
        let id=litshop_research::study_extensions::global_catalog().entries[0].id.replace('/',".");
        let view=reader.read_current("en-US","builtin-view",1,&guard)?;
        let outside=base.join("unrelated");std::fs::write(&outside,b"external data")?;
        let alias=root.join("study-extensions.sqlite3-wal");symlink(&outside,&alias)?;
        assert_eq!(reader.apply_global_builtin_expected(&registry,&view,&id,1,false,&guard,||true),Rejected);
        assert_eq!(std::fs::read(&outside)?,b"external data");
        assert!(!root.join("study-extensions.sqlite3").exists());
        assert!(reader.read_current("en-US","unavailable",2,&guard)?.value().get("resources").is_none());
        std::fs::remove_file(&alias)?;
        std::fs::write(&alias,b"orphan journal fixture")?;
        assert!(reader.read_current("en-US","orphan",3,&guard)?.value().get("resources").is_none());
        assert_eq!(reader.apply_global_builtin_expected(&registry,&view,&id,1,false,&guard,||true),Rejected);
        assert_eq!(std::fs::read(&alias)?,b"orphan journal fixture");
        assert!(!root.join("study-extensions.sqlite3").exists());
        std::fs::remove_file(alias)?;
        let held=base.join("held");std::fs::rename(&root,&held)?;std::fs::create_dir(&root)?;
        assert_eq!(reader.apply_global_builtin_expected(&registry,&view,&id,1,false,&guard,||true),Rejected);
        assert!(!root.join("study-extensions.sqlite3").exists()&&!held.join("study-extensions.sqlite3").exists());
        Ok(())
    }


    #[test]
    fn actual_global_rules_same_held_view_cas_and_no_new_registry()->Result<()>{
        use NativeGlobalRulesPublication::*;
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;let registry=root.join("agent-profiles.json");
        let read=NativeAgentSettingsRead::at_existing_root(&root)?;let guard=ResultGuard::default();
        let held=read.read_current("en-US","original",1,&guard)?;
        assert!(held.has_global_rules_review());assert_eq!(std::fs::read_dir(&root)?.count(),0);
        let stale=read.read_current("en-US","other",2,&guard)?;
        assert_eq!(read.apply_global_rules_expected(&registry,held,0,vec!["Exact first rule".into()],&guard,||true),Applied);
        assert_eq!(read.apply_global_rules_expected(&registry,stale,0,vec!["Stale overwrite".into()],&guard,||true),Rejected);
        let fresh=read.read_current("en-US","fresh",3,&guard)?;
        assert_eq!(fresh.value()["ownerRules"],json!([{"level":"global","savedRevision":"1","rules":["Exact first rule"]}]));
        assert!(!registry.exists());
        assert_eq!(read.apply_global_rules_expected(&registry,fresh,1,vec!["Revoked".into()],&guard,||false),Rejected);
        let fresh=read.read_current("en-US","fresh2",4,&guard)?;
        assert_eq!(read.apply_global_rules_expected(&registry,fresh,1,vec![],&guard,||true),Applied);
        let fresh=read.read_current("en-US","cleared",5,&guard)?;
        assert_eq!(fresh.value()["ownerRules"],json!([{"level":"global","savedRevision":"2","rules":[]}]));
        Ok(())
    }
}
