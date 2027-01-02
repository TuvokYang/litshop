//! Exact device owner MCP presentation, never a credential or grant.
use super::*;
use litshop_plugins::execution_result_guard::ResultGuard;

pub(crate) enum McpStart {
    Normal, New,
    Preset(McpPreset, String),
    Connection(ConnectionSnapshot, String),
}
enum Target { Preset(McpPreset), Connection(ConnectionSnapshot) }
struct Row { alias:String, name:String, status:&'static str, target:Target }
pub(crate) struct NativeMcpPresentation { presets_available:bool, rows:Vec<Row> }

fn allowed(kind:&str,status:&str,action:&str)->bool {
    match kind {
        "preset" => status=="saved" && matches!(action,"edit"|"reconnect"|"delete"),
        "connection" => matches!(status,"ready"|"busy"|"revoked") &&
            (action=="inspect" || action=="disconnect" && status!="busy"),
        _=>false,
    }
}
impl Row {
    fn kind(&self)->&'static str {match &self.target {Target::Preset(_)=>"preset",Target::Connection(_)=>"connection"}}
}
impl NativeMcpPresentation {
    // Only consume nicknames already authorized in the exact native settings
    // snapshot. Raw endpoint, server ID, credentials, remote metadata, routes,
    // and catalog contents never become part of this projection.
    pub(crate) fn capture(manager:&McpConnectionManager, saved:Option<&Value>, locale:&str, guard:&ResultGuard)->Option<Self>{
        let presets=saved.and_then(Value::as_array).and_then(|labels|{
            let first=McpPresetStore::load_device().ok()?;
            let second=McpPresetStore::load_device().ok()?;
            if first.presets()!=second.presets() || labels.len()!=first.presets().len() || labels.len()>64 ||
                !labels.iter().zip(first.presets()).all(|(row,p)|row.get("name").and_then(Value::as_str)==Some(p.name())){
                return None
            }
            Some(first.presets().to_vec())
        });
        let mut rows=Vec::new();
        if let Some(presets)=&presets{
            for p in presets{
                rows.push(Row{alias:uuid::Uuid::new_v4().to_string(),name:p.name().into(),status:"saved",target:Target::Preset(p.clone())});
            }
        }
        let connections=manager.connections();
        // No unbounded partial list or inferred connection state.
        if connections.len()>64{return None}
        for (index,c) in connections.into_iter().enumerate(){
            let status=match c.status {ConnectionStatus::Ready=>"ready",ConnectionStatus::Busy=>"busy",ConnectionStatus::Revoked=>"revoked"};
            let name=presets.as_ref().and_then(|ps|ps.iter().find(|p|p.server_id()==c.server_id.as_str()&&p.endpoint()==c.endpoint.as_str()&&p.protocol()==c.protocol)).map(|p|p.name().to_owned())
                .unwrap_or_else(||format!("{} {}",if locale=="en-US"{"Connection"}else{"连接"},index+1));
            rows.push(Row{alias:uuid::Uuid::new_v4().to_string(),name,status,target:Target::Connection(c)});
        }
        let value=Self{presets_available:presets.is_some(),rows};
        let wire=value.display();
        guard.check_json(&wire).ok()?;guard.check_bytes(&serde_json::to_vec(&wire).ok()?).ok()?;
        Some(value)
    }
    pub(crate) fn display(&self)->Value {
        json!({"presets":if self.presets_available{"available"}else{"unavailable"},"rows":self.rows.iter().map(|r|json!({"alias":r.alias,"name":r.name,"kind":r.kind(),"status":r.status})).collect::<Vec<_>>()})
    }
    pub(crate) fn select(&self,alias:&str,action:&str)->Option<McpStart>{
        let row=self.rows.iter().find(|r|r.alias==alias&&allowed(r.kind(),r.status,action))?;
        Some(match &row.target{
            Target::Preset(p)=>McpStart::Preset(p.clone(),action.into()),
            Target::Connection(c)=>McpStart::Connection(c.clone(),action.into())
        })
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_alias_and_action_never_release_private_preset_values(){
        let p=McpPreset::new("private-server","Saved name","http://127.0.0.1:8765/private",McpProtocol::V2025_11_25).unwrap();
        let prov=NativeMcpPresentation{presets_available:true,rows:vec![Row{alias:"11111111-1111-4111-8111-111111111111".into(),name:p.name().into(),status:"saved",target:Target::Preset(p)}]};
        let value=prov.display();let wire=value.to_string();
        assert!(!wire.contains("private-server"));assert!(!wire.contains("127.0.0.1"));assert!(!wire.contains("private"));
        assert!(matches!(prov.select("11111111-1111-4111-8111-111111111111","delete"),Some(McpStart::Preset(_,op)) if op=="delete"));
        assert!(prov.select("other","delete").is_none());assert!(prov.select("11111111-1111-4111-8111-111111111111","disconnect").is_none());
        assert!(!allowed("connection","busy","disconnect"));assert!(allowed("connection","revoked","disconnect"));
    }
}
