//! Host-only capability seam for a Quick Assistant's transient workspace.
//! No backend can accept a root-bearing process today. This module does not
//! implement a sandbox, a generic launcher, or a process-tree reaper.
use super::QuickAssistantState;
use super::QuickAssistantPhase;
use anyhow::{ensure,Result};
use std::path::Path;
use uuid::Uuid;

pub(super) const fn execution_available()->bool{false}
/// Bound once to the actual host's private root ownership, not a model path,
/// arbitrary caller report, provider status, or worker-exit observation.
pub(super) struct TransientExecutionPort{
    lease:Uuid,
    chat:Uuid,
    root_reserved:bool,
    // Set before any native text-only launch is attempted. A launch error
    // is not a reason to grant a second launch or root cleanup.
    text_only_claimed:bool,
}
/// No external writer has ever been admitted to the held transient root.
/// This is not a process-tree exit receipt. The exact held directory and
/// archive still require independent verification at every cleanup step.
/// There is deliberately no 'Reaped' variant until an accepted sandbox
/// broker can issue a genuine process-container + stdio drain witness.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum DisposeBasis{NoTransientRoot,NeverExposed}
impl TransientExecutionPort{
    pub(super) fn new(state:&QuickAssistantState,root_reserved:bool)->Self{
        Self{lease:state.lease_id,chat:state.chat_id,root_reserved,text_only_claimed:false}
    }
    fn exact(&self,state:&QuickAssistantState,root_present:bool)->Result<()>{
        ensure!(state.lease_id==self.lease&&state.chat_id==self.chat&&root_present==self.root_reserved,
            "Quick Assistant transient execution owner changed");
        Ok(())
    }
    /// A trusted ACP process may only be launched with NO provisioned
    /// assistant root and NO owner/project working directory. Its own
    /// internal ACP temporary state and OS behavior are not isolated.
    pub(super) fn review_text_only(&self,state:&QuickAssistantState,root_present:bool,cwd:Option<&Path>)->Result<()>{
        self.exact(state,root_present)?;
        ensure!(state.phase==QuickAssistantPhase::Created&&!self.text_only_claimed,
            "Quick Assistant native launch already claimed");
        ensure!(!root_present&&cwd.is_none(),
            "Quick Assistant temporary-root execution requires a verified sandbox transport; currently unavailable");
        Ok(())
    }
    /// Claim only this existing trusted-text route. This is NOT an isolation
    /// permit and does not replace the owner's exact reviewed ACP launch.
    pub(super) fn claim_text_only(&mut self,state:&QuickAssistantState,root_present:bool,cwd:Option<&Path>)->Result<()>{
        self.review_text_only(state,root_present,cwd)?;
        self.text_only_claimed=true;
        Ok(())
    }
    /// The current production root may be retired because it has never
    /// been offered to any external actor, NOT because a worker joined.
    /// Physical root identity is held/revalidated by PrivateRoot; no
    /// path, caller-supplied reaped bool, PID, or serialized receipt can
    /// manufacture this disposition. No transient root is a distinct
    /// outcome (ordinary trusted ACP process containment remains unproven).
    pub(super) fn dispose_basis(&self,state:&QuickAssistantState,root_present:bool)->Result<DisposeBasis>{
        self.exact(state,root_present)?;
        if !root_present{return Ok(DisposeBasis::NoTransientRoot)}
        ensure!(!self.text_only_claimed&&state.epoch.is_none(),
            "Quick Assistant transient root has no verified writer-retirement receipt");
        Ok(DisposeBasis::NeverExposed)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn root_bearing_or_cross_owner_claim_is_denied_before_launch_and_worker_exit_is_irrelevant(){
        let s=QuickAssistantState::new(Uuid::new_v4());
        let mut other=s.clone();other.chat_id=Uuid::new_v4();
        let mut root=TransientExecutionPort::new(&s,true);
        assert!(!execution_available());
        assert!(root.claim_text_only(&s,true,None).is_err());
        assert!(root.claim_text_only(&s,false,None).is_err());
        assert!(root.dispose_basis(&other,true).is_err());
        let mut actor=s.clone();actor.epoch=Some(Uuid::new_v4().to_string());
        assert!(root.dispose_basis(&actor,true).is_err());
        assert_eq!(root.dispose_basis(&s,true).unwrap(),DisposeBasis::NeverExposed);
        let mut text=TransientExecutionPort::new(&s,false);
        assert!(text.claim_text_only(&other,false,None).is_err());
        assert!(text.claim_text_only(&s,false,Some(Path::new("workspace"))).is_err());
        text.claim_text_only(&s,false,None).unwrap();
        assert!(text.claim_text_only(&s,false,None).is_err());
        assert!(text.dispose_basis(&s,true).is_err());
        assert_eq!(text.dispose_basis(&actor,false).unwrap(),DisposeBasis::NoTransientRoot);
    }
}
