//! Read-only global outbound MCP preset labels on the already reviewed
//! native settings root. A saved preset is NOT enabled, connected, or an
//! authorization. Do not inspect inbound auth stores or live connections.
use crate::roots::RootBinding;
use anyhow::{ensure,Result};
use litshop_plugins::{execution_result_guard::ResultGuard,mcp_presets::McpPresetStore};
use serde_json::{json,Value};

const FILE:&str="outbound-mcp-presets.json";

fn verify(root:&RootBinding)->Result<()> {
    root.verify_optional_plain_file(FILE)?;
    root.verify_optional_plain_file("outbound-mcp-presets.json.lock")?;
    Ok(())
}
fn present(path:&std::path::Path)->Result<bool>{
    match std::fs::symlink_metadata(path){Ok(_)=>Ok(true),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())}
}
fn safe_label(name:&str)->bool{
    !name.is_empty()&&name==name.trim()&&name.len()<=128&&!name.contains(['/', '\\'])
        &&!name.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
}
/// Reuse actual validated local nonsecret preset storage (no DNS, lock
/// acquisition, initialization or writes). Two semantic reads and physical
/// root/control checks bracket projection; malformed or changing optional
/// data is unavailable rather than fabricated empty or "disabled".
/// No full saved record, ID, transport locator, route or credential is
/// serialized. The nickname is also checked by the current ResultGuard.
pub(super) fn read(root:&RootBinding,guard:&ResultGuard)->Result<Value>{
    verify(root)?;
    let path=root.path().join(FILE);
    let existed=present(&path)?;
    let first=McpPresetStore::load(&path)?;
    verify(root)?;
    ensure!(present(&path)?==existed,"Saved MCP presets changed");
    ensure!(first.presets().len()<=64,"Saved MCP preset count exceeds limit");
    let mut rows=Vec::with_capacity(first.presets().len());
    for preset in first.presets(){
        ensure!(safe_label(preset.name()),"Saved MCP display unavailable");
        let row=json!({"name":preset.name(),"kind":"outbound","state":"saved"});
        guard.check_json(&row)?;
        rows.push(row);
    }
    let value=Value::Array(rows);
    guard.check_json(&value)?;guard.check_bytes(&serde_json::to_vec(&value)?)?;
    let latest=McpPresetStore::load(&path)?;
    ensure!(first.presets()==latest.presets(),"Saved MCP presets changed");
    verify(root)?;
    ensure!(present(&path)?==existed,"Saved MCP presets changed");
    Ok(value)
}
