//! Policy preference is not a grant. Auto/reviewer routes can only be used
//! by the trusted host after the owner approved the exact live session scope.
use crate::agent_profiles::{PermissionClass,permission_class};
use serde::{Deserialize,Serialize};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ApprovalMode{#[default] Manual, ScopedAuto, Reviewer}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct ApprovalPolicies{
    pub edit:ApprovalMode,pub delete:ApprovalMode,pub execute:ApprovalMode,pub external:ApprovalMode,
}
impl ApprovalPolicies{
    pub fn mode(self,class:PermissionClass)->ApprovalMode{match class{
        PermissionClass::ScopedRead=>ApprovalMode::Manual,
        PermissionClass::Edit=>self.edit,PermissionClass::Delete=>self.delete,
        PermissionClass::Execute=>self.execute,PermissionClass::External=>self.external,
    }}
    pub fn set(&mut self,class:PermissionClass,mode:ApprovalMode){match class{
        PermissionClass::ScopedRead=>{},PermissionClass::Edit=>self.edit=mode,PermissionClass::Delete=>self.delete=mode,
        PermissionClass::Execute=>self.execute=mode,PermissionClass::External=>self.external=mode,
    }}
    pub fn is_default(&self)->bool{*self==Self::default()}
}
/// Only an owner-visible preference. The serde/default value is LEGACY,
/// never a new automatic grant. A new draft explicitly calls new_session().
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct WorkspaceAccessFlags {pub read:bool,pub write:bool,pub execute:bool}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct WorkspaceAccessPolicy {pub inside:WorkspaceAccessFlags,pub outside:WorkspaceAccessFlags}
impl WorkspaceAccessPolicy{
    pub const fn legacy()->Self{Self{inside:WorkspaceAccessFlags{read:false,write:false,execute:false},outside:WorkspaceAccessFlags{read:false,write:false,execute:false}}}
    pub const fn new_session()->Self{Self{inside:WorkspaceAccessFlags{read:true,write:true,execute:true},outside:WorkspaceAccessFlags{read:false,write:false,execute:false}}}
    pub fn permits_inside_tool(self,name:&str)->bool{
        // This is a presentation/route selector only. No authority, no
        // filesystem path/prefix matching, no wildcard and no delete.
        match name{
            "list_workspace"|"read_workspace_file"|"list_workspace_transactions"|"verify_workspace_artifact"=>self.inside.read,
            "write_workspace_file"=>self.inside.write,
            _=>false,
        }
    }
    pub fn may_auto_execute_inside(self,exact_live_scope:bool,mxc_isolation_verified:bool,network_required:bool,network_separately_authorized:bool)->bool{
        self.inside.execute&&exact_live_scope&&mxc_isolation_verified&&(!network_required||network_separately_authorized)
    }
}
impl ApprovalPolicies{
    /// Compute the workspace edit preference from an *already reviewed*
    /// conversation policy without changing the saved profile. Turning auto
    /// off retains an explicitly selected reviewer; an unavailable reviewer
    /// still routes to the owner. Never inherit auto from an older profile
    /// when this exact conversation disabled it, or change other classes.
    pub fn for_reviewed_workspace(self,session:Option<WorkspaceAccessPolicy>)->Self{
        let Some(session)=session else{return self};
        let mut effective=self;
        effective.edit=if session.inside.write{ApprovalMode::ScopedAuto}
            else if self.edit==ApprovalMode::Reviewer{ApprovalMode::Reviewer}
            else{ApprovalMode::Manual};
        effective
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ApprovalBinding{
    pub profile_id:String,pub profile_revision:u64,pub session_id:String,
    pub project_id:Option<String>,pub attempt_id:String,pub scope_fingerprint:String,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ApprovalDecision{AskOwner,AskReviewer,AllowScoped,Denied}
/// Evidence from the trusted capability handler, NOT from agent arguments.
/// Only reversible workspace mutations currently supply a real auto proof.
/// Execution/external variants are reserved observations, not enabled
/// routes. Other modules must implement their actual isolation and exact
/// target/disclosure admission before becoming eligible for ScopedAuto.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ActionProof{None,RecoverableLocal,IsolatedExecution{network_separately_authorized:bool},ReviewedExternal{exact_target_and_disclosure:bool}}
pub fn route(policies:ApprovalPolicies,tool:&str,reviewed:&ApprovalBinding,current:&ApprovalBinding,live:bool,inside_scope:bool,exact_ceiling:bool,explicit_session_consent:bool,proof:ActionProof,independent_reviewer_ready:bool)->ApprovalDecision{
    use ApprovalDecision::*;
    let Some(class)=permission_class(tool) else{return Denied};
    // Never ask a reviewer to enlarge a missing grant, either.
    if !live||reviewed!=current||!inside_scope||!exact_ceiling{return Denied;}
    if !explicit_session_consent{return AskOwner;}
    match policies.mode(class){
        ApprovalMode::Manual=>AskOwner,
        ApprovalMode::Reviewer=>if independent_reviewer_ready{AskReviewer}else{AskOwner},
        ApprovalMode::ScopedAuto=>match(tool,class,proof){
            // Closed, exact implementations whose real host callback has a
            // recoverable write/delete receipt. A generic class is not proof
            // for e.g. delete_item, invalidate_study_task, restore, or a future
            // tool. Keep the independent delete preference.
            ("write_workspace_file",PermissionClass::Edit,ActionProof::RecoverableLocal)
            |("delete_workspace_file",PermissionClass::Delete,ActionProof::RecoverableLocal)=>AllowScoped,
            // No production native execution or external-auto admission proof
            // exists in this build. A caller-supplied boolean is insufficient.
            // Such a backend must add its own exact reviewed effect and
            // enforcement before adding another explicit route here.
            _=>AskOwner,
        }
    }
}
#[cfg(test)] mod tests{
    use super::*;
    fn binding()->ApprovalBinding{ApprovalBinding{profile_id:"p".into(),profile_revision:1,session_id:"s".into(),project_id:Some("project".into()),attempt_id:"attempt".into(),scope_fingerprint:"exact".into()}}
    #[test] fn defaults_manual_and_stale_or_outside_scope_denied(){
        let b=binding();let default=ApprovalPolicies::default();
        let a=|p,tool,current:&ApprovalBinding,live,scope,ceiling,consent,proof,reviewer|route(p,tool,&b,current,live,scope,ceiling,consent,proof,reviewer);
        assert_eq!(a(default,"write_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::AskOwner);
        let mut p=default;p.edit=ApprovalMode::ScopedAuto;
        assert_eq!(a(p,"write_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::AllowScoped);
        assert_eq!(a(p,"delete_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::AskOwner);
        assert_eq!(a(p,"write_workspace_file",&b,true,true,true,false,ActionProof::RecoverableLocal,false),ApprovalDecision::AskOwner);
        assert_eq!(a(p,"write_workspace_file",&b,false,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::Denied);
        assert_eq!(a(p,"write_workspace_file",&b,true,false,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::Denied);
        let mut stale=b.clone();stale.attempt_id="next".into();
        assert_eq!(a(p,"write_workspace_file",&stale,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::Denied);
        p.external=ApprovalMode::ScopedAuto;
        assert_eq!(a(p,"search_public_literature",&b,true,true,true,true,ActionProof::None,false),ApprovalDecision::AskOwner);
        p.edit=ApprovalMode::Reviewer;
        assert_eq!(a(p,"write_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,false),ApprovalDecision::AskOwner);
        assert_eq!(a(p,"write_workspace_file",&b,true,true,true,true,ActionProof::RecoverableLocal,true),ApprovalDecision::AskReviewer);
        assert_eq!(a(p,"complete",&b,true,true,true,true,ActionProof::None,true),ApprovalDecision::Denied);
    }
}
