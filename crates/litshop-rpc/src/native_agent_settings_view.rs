//! Host-local Agent settings read projection for the actual native settings
//! owner. Reuses the existing RPC owner physical config-root/display checks;
//! no daemon, provider probe, file initialization, write capability, mutable
//! form, raw AgentProfile, authentication secret or arbitrary path crosses
//! this boundary.
use crate::{agent_settings_owner::{AgentSettingsDisplay,AgentSettingsOwner},MAX_SAFE_ID};
use anyhow::{ensure,Context,Result};
use litshop_plugins::{agent_profiles::{default_registry_path,AgentRegistry,AgentRoleKind},
    execution_result_guard::ResultGuard};
use serde_json::{json,Value};
use std::{collections::BTreeSet,path::Path};

pub struct NativeAgentSettingsRead {
    owner:AgentSettingsOwner,
}
/// Private, exact registry witness retained by the local owner, never
/// serialized. The only outgoing value is the closed SettingsSnapshot.
pub struct NativeAgentSettingsSnapshot {
    registry:AgentRegistry,
    value:Value,
}
impl NativeAgentSettingsSnapshot {
    pub fn value(&self)->&Value{&self.value}
    /// Host-only exact registry recheck for existing native editor reload.
    pub fn matches_registry(&self,current:&AgentRegistry)->bool{same_registry(&self.registry,current)}
    /// For a later exact native form takeover; no profile configuration
    /// escapes to the caller. Re-read/verify the witness before use.
    pub fn matches_selection(&self,id:&str,revision:u64,role:Option<(AgentRoleKind,bool)>)->bool{
        self.registry.profiles.iter().any(|profile|profile.id==id&&profile.revision==revision&&
            role.is_none_or(|(kind,enabled)|profile.roles.allows(kind)!=enabled))
    }
}
fn same_registry(a:&AgentRegistry,b:&AgentRegistry)->bool{a.profiles==b.profiles&&a.default_id==b.default_id}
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
        ensure!(default_registry_path()?==self.owner.registry_path(),"Device settings owner changed");
        self.owner.verify_controls(None)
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
        // Global device Rules only. Research/Task rules require their own
        // independently bound research owner and never leak into this view.
        // A corrupt/unavailable optional layer remains absent, not invented.
        if let Ok((saved_revision,rules))=self.owner.read_global_rules_display(guard){
            value["ownerRules"]=json!([{"level":"global","savedRevision":saved_revision.to_string(),"rules":rules}]);
        }
        ensure!(safe_numbers(&value),"Agent settings numeric bound");
        guard.check_json(&value)?;
        let bytes=serde_json::to_vec(&value)?;
        ensure!(bytes.len()<=crate::MAX_FRAME_BYTES,"Agent settings projection bound");
        guard.check_bytes(&bytes)?;
        let actual=self.owner.read_registry()?;
        ensure!(same_registry(&registry,&actual),"Device settings changed");
        self.owner.verify_controls(None)?;
        Ok(NativeAgentSettingsSnapshot{registry,value})
    }
    /// Re-check exact held config identity + registry semantics immediately
    /// before an existing native form handoff. Does not grant save authority.
    pub fn verify_current(&self,snapshot:&NativeAgentSettingsSnapshot,guard:&ResultGuard)->Result<()>{
        self.verify_device_path()?;
        self.verify_snapshot(snapshot,guard)
    }
    fn verify_snapshot(&self,snapshot:&NativeAgentSettingsSnapshot,guard:&ResultGuard)->Result<()>{
        let actual=self.owner.read_registry()?;
        ensure!(same_registry(&snapshot.registry,&actual),"Device settings changed");
        guard.check_json(&snapshot.value)?;
        guard.check_bytes(&serde_json::to_vec(&snapshot.value)?)?;
        self.owner.verify_controls(None)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use litshop_plugins::agent_profiles::AgentProfile;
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
}
