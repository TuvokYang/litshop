//! Strict shared ACP/XML boundary for scoped outbound tool and browser reads.
use anyhow::{ensure,Context,Result};
use serde_json::Value;
pub(crate) fn is_external_tool(name:&str)->bool{
    crate::agent_profiles::OUTBOUND_MCP_TOOLS.contains(&name)||crate::agent_profiles::BROWSER_TOOLS.contains(&name)
}
pub(crate) fn validate(name:&str,args:&Value)->Result<()>{
    let obj=args.as_object().context("external tool argument object required")?;
    match name{
        "call_reviewed_mcp_tool"|"read_reviewed_mcp_resource"=>{
            let call=name=="call_reviewed_mcp_tool";
            ensure!(obj.len()==if call{2}else{1} && obj.keys().all(|k|k=="selection_id"||(call&&k=="arguments")),"exact reviewed MCP selection required");
            let id=args["selection_id"].as_str().context("MCP selection ID missing")?;
            ensure!(uuid::Uuid::parse_str(id).ok().is_some_and(|u|!u.is_nil()&&u.hyphenated().to_string()==id),"invalid selection ID");
            if call{ensure!(args["arguments"].is_object()&&serde_json::to_vec(&args["arguments"])?.len()<=32*1024,"MCP arguments exceed object budget");}
        }
        "list_selected_browser_page"|"list_selected_browser_links"|"find_selected_browser_identifiers"=>ensure!(obj.is_empty(),"selected browser page takes no arguments"),
        "read_selected_browser_page"=>ensure!(obj.len()==2&&args["offset"].as_u64().is_some_and(|n|n<=65536)&&args["max_bytes"].as_u64().is_some_and(|n|(1..=8192).contains(&n)),"invalid selected browser byte range"),
        "request_selected_browser_navigation"=>{let id=args["link_id"].as_str().and_then(|s|s.strip_prefix('L')).and_then(|s|s.parse::<u8>().ok().filter(|n|n.to_string()==s));ensure!(obj.len()==1&&id.is_some_and(|n|(1..=16).contains(&n)),"exact reviewed link ID required");},
        _=>anyhow::bail!("unknown external tool"),
    }
    Ok(())
}
