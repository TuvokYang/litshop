use litshop_rpc::{serve, ReadScope};
use std::{ffi::OsStr, io, path::PathBuf};
fn run() -> anyhow::Result<()> {
    // Exact internal peer command. Never accepts a user program or extra
    // arguments. Dedicated synthetic daemon startup is mutually exclusive
    // with all ordinary library, owner, mutation and MCP flags.
    let all=std::env::args_os().skip(1).collect::<Vec<_>>();
    if all.len()==1&&all[0]==OsStr::new("--synthetic-acp-peer-v1"){
        return litshop_rpc::run_synthetic_acp_peer();
    }
    if all.len()==1&&all[0]==OsStr::new("--synthetic-acp-auth-peer-v1"){
        return litshop_rpc::run_synthetic_acp_auth_peer();
    }
    if all.len()==4&&all[0]==OsStr::new("--synthetic-agent-owner")&&all[1]==OsStr::new("allow")&&all[2]==OsStr::new("--synthetic-agent-rpc-root"){
        return litshop_rpc::serve_synthetic_agent_fixture(&PathBuf::from(&all[3]),io::stdin().lock(),io::stdout().lock());
    }

    if all.len()==4&&all[0]==OsStr::new("--independent-agent-owner")&&all[1]==OsStr::new("allow")&&all[2]==OsStr::new("--independent-agent-rpc-root"){
        return litshop_rpc::serve_independent_agent_fixture(&PathBuf::from(&all[3]),io::stdin().lock(),io::stdout().lock());
    }

    let mut library = None;
    let mut research = None;
    let mut archive = None;
    let mut research_archive = None;
    let mut research_history = None;
    let mut agent_settings_root=None;
    let mut independent_chat_root=None;let mut independent_workspace_base=None;
    let mut native_independent_agent_root=None;let mut native_research_root=None;let mut native_research_config_root=None;let mut native_research_project_id=None;let mut native_research_project_generation=None;
    let mut agent_role_writes=false;
    let mut native_owner_rules_writes=false;
    let mut write_metadata = false;
    let mut mcp_store=None;
    let mut mcp_port=None;
    let mut args = std::env::args_os().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("Missing startup path"))?;
        if flag == OsStr::new("--metadata-writes") {
            anyhow::ensure!(
                !write_metadata && value == OsStr::new("allow"),
                "Explicit metadata writer option required"
            );
            write_metadata = true;
            continue;
        }
        if flag == OsStr::new("--native-owner-rules-writes"){
            anyhow::ensure!(!native_owner_rules_writes&&value==OsStr::new("allow"),"Explicit native Rules authoring startup required");
            native_owner_rules_writes=true;continue;
        }
        if flag == OsStr::new("--agent-role-writes") {
            anyhow::ensure!(!agent_role_writes&&value==OsStr::new("allow"),"Explicit agent role review option required");
            agent_role_writes=true;continue;
        }
        if flag==OsStr::new("--inbound-mcp-owner-port"){
            anyhow::ensure!(mcp_port.is_none(),"Duplicate native MCP port");
            mcp_port=Some(value.to_str().ok_or_else(||anyhow::anyhow!("Invalid native MCP port"))?.parse::<u16>()?);
            continue;
        }
        if flag==OsStr::new("--native-research-project-id"){
            anyhow::ensure!(native_research_project_id.is_none(),"Duplicate selected research identity");
            native_research_project_id=Some(value.into_string().map_err(|_|anyhow::anyhow!("Invalid selected research identity"))?);continue;
        }
        if flag==OsStr::new("--native-research-project-generation"){
            anyhow::ensure!(native_research_project_generation.is_none(),"Duplicate selected research generation");
            let v=value.to_str().ok_or_else(||anyhow::anyhow!("Invalid selected research generation"))?;
            let generation=v.parse::<u64>()?;anyhow::ensure!(generation>0&&generation.to_string()==v,"Invalid selected research generation");native_research_project_generation=Some(generation);continue;
        }
        let field = match flag.as_os_str() {
            v if v == OsStr::new("--library") => &mut library,
            v if v == OsStr::new("--research-base") => &mut research,
            v if v == OsStr::new("--research-progress-archive-base") => &mut archive,
            v if v == OsStr::new("--research-archive-base") => &mut research_archive,
            v if v == OsStr::new("--research-history-root") => &mut research_history,
            v if v == OsStr::new("--agent-settings-root") => &mut agent_settings_root,
            v if v == OsStr::new("--native-independent-agent-root") => &mut native_independent_agent_root,
            v if v == OsStr::new("--native-research-root") => &mut native_research_root,
            v if v == OsStr::new("--native-research-config-root") => &mut native_research_config_root,
            v if v == OsStr::new("--independent-chat-root") => &mut independent_chat_root,
            v if v == OsStr::new("--independent-chat-workspace-base") => &mut independent_workspace_base,
            v if v == OsStr::new("--inbound-mcp-owner-store") => &mut mcp_store,
            _ => anyhow::bail!("Unknown startup argument"),
        };
        anyhow::ensure!(field.is_none(), "Duplicate startup path");
        *field = Some(PathBuf::from(value));
    }
    let library = library.ok_or_else(|| anyhow::anyhow!("Explicit --library is required"))?;
    anyhow::ensure!(mcp_store.is_some()==mcp_port.is_some(),"Native MCP owner requires both startup parameters");
    anyhow::ensure!(mcp_store.is_none()||(!write_metadata&&research.is_none()&&archive.is_none()&&agent_settings_root.is_none()&&!agent_role_writes),
        "Native MCP owner requires a separate restricted daemon");
    anyhow::ensure!(native_independent_agent_root.is_none()||(!write_metadata&&research.is_none()&&archive.is_none()
        &&research_archive.is_none()&&research_history.is_none()&&agent_settings_root.is_none()&&!agent_role_writes
        &&mcp_store.is_none()&&independent_chat_root.is_none()),"Native independent Agent requires a separate private owner daemon");
    anyhow::ensure!([native_research_config_root.is_some(),native_research_project_id.is_some(),native_research_project_generation.is_some()].into_iter().all(|v|v==native_research_root.is_some()),"Native research requires explicit project/config roots and exact selected project identity");
    anyhow::ensure!(native_research_root.is_none()||(!write_metadata&&research.is_none()&&archive.is_none()&&research_archive.is_none()&&research_history.is_none()&&agent_settings_root.is_none()&&!agent_role_writes&&mcp_store.is_none()&&independent_chat_root.is_none()&&native_independent_agent_root.is_none()&&independent_workspace_base.is_none()),"Native Research requires separate private owner daemon");
    anyhow::ensure!(!native_owner_rules_writes||((agent_settings_root.is_some()!=native_research_root.is_some())
        &&!write_metadata&&research.is_none()&&archive.is_none()&&research_archive.is_none()&&research_history.is_none()
        &&mcp_store.is_none()&&independent_chat_root.is_none()&&native_independent_agent_root.is_none()
        &&independent_workspace_base.is_none()),"Native Rules require a separately selected local native owner daemon");
    let scope = if write_metadata {
        ReadScope::open_metadata_writer(&library, research.as_deref())?
    } else {
        ReadScope::open(&library, research.as_deref())?
    };
    let scope=if let Some(base)=archive{scope.with_reviewed_progress_archive_base(&base)?}else{scope};
    anyhow::ensure!(!agent_role_writes||agent_settings_root.is_some(),"Reviewed settings root required");
    let scope=if let Some(root)=agent_settings_root{scope.with_reviewed_agent_settings_root(&root,agent_role_writes)?}else{scope};
    anyhow::ensure!(research_archive.is_none()||(!write_metadata&&mcp_store.is_none()),"Research archive mode requires a separate owner daemon");
    anyhow::ensure!(research_archive.is_some()==research_history.is_some(),"Research archive owner requires an explicit history root");
    let scope=if let (Some(base),Some(history))=(research_archive,research_history){scope.with_reviewed_research_archive_base(&base,&history)?}else{scope};
    let scope=if let (Some(store),Some(port))=(mcp_store,mcp_port){scope.with_reviewed_inbound_mcp(&store,port)?}else{scope};
    anyhow::ensure!(independent_workspace_base.is_none()||independent_chat_root.is_some()||native_independent_agent_root.is_some(),"Standalone catalog root required");
    let scope=if let Some(root)=independent_chat_root{scope.with_reviewed_independent_chat_root(&root,independent_workspace_base.as_deref())?}else{scope};
    let scope=if let Some(root)=native_independent_agent_root{scope.with_reviewed_native_independent_agent_root(&root,independent_workspace_base.as_deref())?}else{scope};
    let scope=if let (Some(project),Some(config),Some(id),Some(generation))=(native_research_root,native_research_config_root,native_research_project_id,native_research_project_generation){scope.with_reviewed_native_research_root(&project,&config,&id,generation)?}else{scope};
    if native_owner_rules_writes{
        // Do not lock stdin here: exactly one dedicated input reader owns it.
        litshop_rpc::serve_native_rules_stdio(scope)
    }else{serve(scope, io::stdin().lock(), io::stdout().lock())}
}
fn main() {
    if run().is_err() {
        // Never emit library paths, raw backend errors or credentials on
        // stdout/stderr. Stdout is the RPC wire only.
        eprintln!("litshopd: startup scope or RPC transport unavailable");
        std::process::exit(1);
    }
}
