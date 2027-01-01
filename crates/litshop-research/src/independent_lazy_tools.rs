//! Lazy capabilities for an exact independent chat, not a StudyProject.
//! Native and XML share the same reviewed workspace/helper handlers and
//! load ledger. Visibility is not authorization. No research DAG, extension
//! policy, new grant, or independent compaction is enabled here.
use crate::{independent_subagents::IndependentSubagents,lazy_transport::{LazyTransport,tool_directory},
    study_workspace_tools::IndependentWorkspaceToolLease};
use anyhow::{ensure,Context,Result};
use litshop_plugins::{acp::{AcpNativeTools,AcpSessionSetup,native_research_denied},
    transport_probe::EffectiveToolTransport,subagent_wire};
use serde_json::Value;
use std::sync::Arc;

pub fn definitions(workspace:&[Value],children:Option<&IndependentSubagents>)->Vec<Value>{
    let mut defs=workspace.to_vec();if let Some(child)=children{defs.push(child.definition());}defs
}
/// Logical helper aliases and public descriptions only, not the raw child
/// profile, path, credentials or reviewed authority. Full schema is loaded.
pub fn capability_directory(workspace:&[Value],children:Option<&IndependentSubagents>)->Result<String>{
    let mut out=tool_directory(&definitions(workspace,children))?;
    if let Some(children)=children{
        out.push_str("\nCapabilities / subagents (temporary text helpers, no workspace tools): ");
        out.push_str(&serde_json::to_string(&children.directory())?);
    }
    Ok(out)
}

pub struct IndependentLazyTools{
    workspace:Arc<IndependentWorkspaceToolLease>,children:Option<Arc<IndependentSubagents>>,
    surface:Arc<LazyTransport>,defs:Vec<Value>,
}
impl IndependentLazyTools{
    pub fn new(workspace:Arc<IndependentWorkspaceToolLease>,children:Option<Arc<IndependentSubagents>>)->Result<Arc<Self>>{
        let chat=uuid::Uuid::parse_str(workspace.chat_id())?;
        ensure!(chat.to_string()==workspace.chat_id()&&workspace.is_live(),"Independent chat workspace unavailable");
        ensure!(children.as_ref().is_none_or(|c|c.chat_id()==chat&&c.is_live()),"Independent helper belongs to another chat");
        let defs=definitions(workspace.tool_definitions(),children.as_deref());
        let surface=LazyTransport::independent(chat,&defs)?;
        Ok(Arc::new(Self{workspace,children,surface,defs}))
    }
    pub fn chat_id(&self)->&str{self.workspace.chat_id()}
    pub fn setup(self:&Arc<Self>,transport:EffectiveToolTransport,prompt:String)->Result<AcpSessionSetup>{
        let setup=if transport.uses_xml(){
            AcpSessionSetup::new(None,Some(prompt))?.with_xml_loop(&self.surface.xml_names(),false)?.with_xml_lazy(self.surface.clone())?
        }else{
            let dispatch=self.clone();
            let native=AcpNativeTools::new_guarded(self.defs.clone(),move|name,args,guard|dispatch.dispatch(name,args,guard))?;
            AcpSessionSetup::new(Some(self.surface.native(native)?),Some(prompt))?
        };
        let live=self.clone();
        setup.for_independent_chat(self.chat_id())?.with_effective_tool_transport(transport).map(|s|
            s.with_session_authority_guard(move||live.workspace.is_live()))
    }
    fn dispatch(&self,name:&str,args:&Value,guard:&dyn Fn()->bool)->Result<Value>{
        if !guard()||!self.workspace.is_live(){return Err(native_research_denied())}
        if name==subagent_wire::TOOL{
            let child=self.children.as_ref().context("Temporary helpers unavailable")?;
            child.call_tool_guarded(name,args,&||guard()&&self.workspace.is_locally_live())
        }else{self.workspace.call_tool_guarded(name,args,guard)}
    }
    /// Caller owns the exact XML LoopPermit and verifies the resulting
    /// independent receipt through SessionManager. Only load is handled
    /// locally; the same dispatcher runs already-activated tool calls.
    pub fn xml_call(&self,name:&str,args:&Value,guard:&dyn Fn()->bool)->Result<Value>{
        self.surface.xml_call(name,args,||guard()&&self.workspace.is_live(),||self.dispatch(name,args,guard))
    }
}
