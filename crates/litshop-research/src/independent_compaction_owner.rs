//! Independent compaction owner binding only; no summary, staging, send,
//! queue, session switch or user-facing tool is enabled by this module.
//! The actual runtime and durable one-use journal must consume a fresh exact
//! proof later. Retain the owner-held chat presence, never infer authority
//! from an independent UUID or empty project scope.
use crate::agent_chat_catalog::{ChatCatalog,ChatHeader,ChatPresence};
use anyhow::{ensure,Context,Result};
use litshop_plugins::{acp_sessions::{IndependentCompactionSource,SessionManager},
    turn_transcript::{FrozenIndependentEpoch,TurnTranscriptStore},execution_result_guard::ResultGuard};
use sha2::{Digest,Sha256};
use std::{path::{Path,PathBuf},sync::Arc};
#[path="independent_compaction_summary.rs"]
mod summary_plan;
pub use summary_plan::{IndependentSummaryPlan,PreparedIndependentSummaryBatch};

struct IndependentChatBinding{
    presence:Arc<ChatPresence>,header:ChatHeader,workspace:PathBuf,library:PathBuf,
}
impl IndependentChatBinding{
    fn freeze(catalog:&ChatCatalog,presence:Arc<ChatPresence>,library:&Path,expected_revision:u64)->Result<Self>{
        let header=catalog.get_header(presence.id())?.context("Independent chat missing")?;
        ensure!(header.is_independent()&&header.revision==expected_revision,"Independent chat revision or classification changed");
        // This is a nonauthorizing review of the already persisted workspace,
        // not creation/approval of a new filesystem lease.
        let root=catalog.review_independent_workspace_held(&presence,library)?;
        let workspace=root.path().to_owned();let library=root.literature_root().to_owned();
        presence.verify_independent_workspace(&workspace)?;
        ensure!(catalog.get_header(presence.id())?.as_ref()==Some(&header),"Independent chat changed during review");
        Ok(Self{presence,header,workspace,library})
    }
    /// Stream the transaction-pinned normalized prefix once. The existing
    /// catalog visitor verifies row order and the complete stored hash chain;
    /// this additional capture digest binds the exact revision/count and
    /// guarded text to the independently captured provider epoch. No rows
    /// are retained in the compaction receipt or rewritten.
    fn prefix(&self,catalog:&ChatCatalog,guard:&ResultGuard,current:&dyn Fn()->bool)->Result<NormalizedPrefix>{
        self.visit_prefix(catalog,guard,current,&mut |_,_,_|Ok(()))
    }
    fn visit_prefix(&self,catalog:&ChatCatalog,guard:&ResultGuard,current:&dyn Fn()->bool,
        visitor:&mut dyn FnMut(usize,bool,&str)->Result<()>)->Result<NormalizedPrefix>{
        ensure!(current(),"Independent history capture cancelled");
        let mut next=0usize;let mut has_owner_message=false;
        let mut h=Sha256::new();h.update(b"litshop.independent.compaction.chat-prefix.v1\0");
        h.update(self.header.id.as_bytes());h.update(self.header.revision.to_le_bytes());h.update((self.header.message_count as u64).to_le_bytes());
        let header=catalog.visit_messages(&self.header.id,self.header.revision,current,&mut |seq,human,text|{
            ensure!(seq==next&&current(),"Independent history cursor changed or cancelled");
            guard.check_bytes(text.as_bytes())?;
            h.update((seq as u64).to_le_bytes());h.update([u8::from(human)]);
            h.update((text.len() as u64).to_le_bytes());h.update(text.as_bytes());
            visitor(seq,human,text)?;next+=1;has_owner_message|=human;Ok(())
        })?.context("Independent history revision changed")?;
        ensure!(header==self.header&&next==header.message_count&&next>0&&has_owner_message&&current(),"Independent normalized prefix unavailable or changed");
        Ok(NormalizedPrefix{revision:header.revision,count:next,sha256:format!("{:x}",h.finalize())})
    }
    fn check(&self,catalog:&ChatCatalog,library:&Path)->Result<()> {
        ensure!(library==self.library,"Independent library binding changed");
        let root=catalog.review_independent_workspace_held(&self.presence,library)?;
        ensure!(root.path()==self.workspace&&root.literature_root()==self.library,"Independent workspace binding changed");
        self.presence.verify_independent_workspace(&self.workspace)?;
        ensure!(catalog.get_header(self.presence.id())?.as_ref()==Some(&self.header),"Independent chat revision or history changed");
        Ok(())
    }
}

#[derive(PartialEq,Eq)]
struct NormalizedPrefix{revision:u64,count:usize,sha256:String}

/// A nonserializable, inert host preview of the two independent owner
/// identities. Only the holder of the existing independent chat presence
/// and exact active SessionManager can construct it. Future compaction
/// capture/commit must also exclude unresolved attachment/temporary helper
/// work and consume a durable one-use handoff; these are NOT provided here.
pub struct IndependentCompactionOwnerReview{
    chat:IndependentChatBinding,actor:IndependentCompactionSource,
}
impl IndependentCompactionOwnerReview{
    pub fn prepare(catalog:&ChatCatalog,presence:Arc<ChatPresence>,library:&Path,expected_revision:u64,
        sessions:&SessionManager,expected_epoch:&str)->Result<Self>{
        let actor=sessions.independent_compaction_source(presence.id(),expected_epoch)?;
        let chat=IndependentChatBinding::freeze(catalog,presence,library,expected_revision)?;
        let out=Self{chat,actor};out.revalidate(catalog,library,sessions)?;Ok(out)
    }
    pub fn revalidate(&self,catalog:&ChatCatalog,library:&Path,sessions:&SessionManager)->Result<()> {
        self.chat.check(catalog,library)?;
        let current=sessions.independent_compaction_source(self.chat.presence.id(),self.actor.epoch())?;
        ensure!(current==self.actor,"Independent conversation source epoch/cursor changed");
        // Owner presence may be reused by a local save, so recheck the
        // authoritative revision after the actor observation as well.
        self.chat.check(catalog,library)
    }
    /// Read-only historical capture at the exact observed independent owner
    /// boundary. The normalized visible message cursor is not the physical
    /// ACP turn count: XML continuation cards or earlier epochs may differ.
    /// Bind both identities explicitly; do not infer/reconstruct missing
    /// conversational or tool payloads from one another. The eventual owner
    /// entry must flush any pending visible history and verify its live
    /// normalized cursor before requesting capture; no UI entry exists yet.
    ///
    /// current must be a cheap cancellation/liveness predicate, never a
    /// writer or a nested read of the catalog transaction.
    pub fn capture_history(self,catalog:&ChatCatalog,library:&Path,sessions:&SessionManager,
        current:&dyn Fn()->bool)->Result<IndependentCompactionHistoryCapture>{
        ensure!(current(),"Independent history capture cancelled");
        self.revalidate(catalog,library,sessions)?;
        let guard=sessions.result_guard();
        let prefix=self.chat.prefix(catalog,&guard,current)?;
        let store=TurnTranscriptStore::device_existing()?.context("Independent transcript archive unavailable")?;
        let transcript=store.capture_independent_epoch(&self.actor,&guard,current)?;
        self.revalidate(catalog,library,sessions)?;
        ensure!(current(),"Independent history capture cancelled");
        Ok(IndependentCompactionHistoryCapture{owner:self,prefix,transcript})
    }
    pub fn title(&self)->&str{&self.chat.header.title}
    pub fn revision(&self)->u64{self.chat.header.revision}
    pub fn message_count(&self)->usize{self.chat.header.message_count}
    pub fn through_turn(&self)->u64{self.actor.through_turn()}
}

/// Move-only capture receipt retaining the owner review, bounded archive
/// identities and exact normalized cursor. No prompt/context string or
/// provider command is constructed here. To consume later the future
/// owner-reviewed compaction controller must independently verify all
/// pending work, recheck this capture and then obtain its one-use receipt.
pub struct IndependentCompactionHistoryCapture{
    owner:IndependentCompactionOwnerReview,prefix:NormalizedPrefix,transcript:FrozenIndependentEpoch,
}
impl IndependentCompactionHistoryCapture{
    pub fn title(&self)->&str{self.owner.title()}
    pub fn revision(&self)->u64{self.prefix.revision}
    pub fn message_count(&self)->usize{self.prefix.count}
    pub fn through_turn(&self)->u64{self.transcript.through_turn()}
    pub fn normalized_prefix_sha256(&self)->&str{&self.prefix.sha256}
    pub fn transcript_sha256(&self)->&str{self.transcript.sha256()}
    /// Re-read only the exact same catalog revision and epoch identities.
    /// A changed/blocked archive cannot turn a prior preview into permission.
    pub fn revalidate(&self,catalog:&ChatCatalog,library:&Path,sessions:&SessionManager,current:&dyn Fn()->bool)->Result<()>{
        self.owner.revalidate(catalog,library,sessions)?;
        let guard=sessions.result_guard();
        ensure!(self.owner.chat.prefix(catalog,&guard,current)?==self.prefix,"Independent normalized prefix changed");
        let store=TurnTranscriptStore::device_existing()?.context("Independent transcript archive unavailable")?;
        ensure!(store.capture_independent_epoch(&self.owner.actor,&guard,current)?==self.transcript,"Independent transcript epoch changed");
        self.owner.revalidate(catalog,library,sessions)?;
        ensure!(current(),"Independent history capture cancelled");Ok(())
    }
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use crate::agent_chat_catalog::ChatBody;
    use std::fs;
    #[test]
    fn independent_compaction_prefix_binds_normalized_order_revision_and_guard()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;let root=temp.path();
        let library=root.join("library");fs::create_dir(&library)?;
        let mut catalog=ChatCatalog::open(&root.join("chats.sqlite3"))?;
        let id=ChatCatalog::new_id();
        let body=ChatBody{messages:vec![(true,"研究目标".into()),(false,"Visible answer".into())],..ChatBody::default()};
        let row=catalog.insert_independent_at(&id,&body,&root.join("chats"),&library,true)?;
        let presence=Arc::new(catalog.hold(&id)?);
        let bound=IndependentChatBinding::freeze(&catalog,presence.clone(),&library,row.revision)?;
        let guard=ResultGuard::default();let first=bound.prefix(&catalog,&guard,&||true)?;
        assert_eq!(first.count,2);assert!(first==bound.prefix(&catalog,&guard,&||true)?);
        assert!(bound.prefix(&catalog,&guard,&||false).is_err());
        guard.block();assert!(bound.prefix(&catalog,&guard,&||true).is_err());
        let prior=catalog.get(&id)?.unwrap();assert_eq!(prior.body.messages,body.messages);
        let advanced=catalog.append_held(&presence,row.revision,2,"","",None,&[(true,"Next owner message".into())])?;
        assert!(bound.prefix(&catalog,&ResultGuard::default(),&||true).is_err());
        let next=IndependentChatBinding::freeze(&catalog,presence,&library,advanced.revision)?;
        let second=next.prefix(&catalog,&ResultGuard::default(),&||true)?;
        assert_ne!(first.sha256,second.sha256);assert_eq!(second.count,3);
        assert_eq!(catalog.get(&id)?.unwrap().body.messages[..2],body.messages[..]);
        Ok(())
    }
    #[test]
    fn independent_compaction_chat_binding_rejects_foreign_catalog_and_revision()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;let root=temp.path();
        let library=root.join("library");fs::create_dir(&library)?;
        let mut catalog=ChatCatalog::open(&root.join("chats.sqlite3"))?;
        let id=ChatCatalog::new_id();
        let original=catalog.insert_independent_at(&id,&ChatBody::default(),&root.join("chats"),&library,true)?;
        let presence=Arc::new(catalog.hold(&id)?);
        let bound=IndependentChatBinding::freeze(&catalog,presence.clone(),&library,original.revision)?;
        assert_eq!(bound.header.message_count,0);bound.check(&catalog,&library)?;
        assert!(bound.prefix(&catalog,&ResultGuard::default(),&||true).is_err(),"Unsaved empty visible history cannot be captured");
        let wrong=ChatCatalog::open(&root.join("foreign.sqlite3"))?;
        assert!(bound.check(&wrong,&library).is_err());
        assert!(IndependentChatBinding::freeze(&wrong,presence.clone(),&library,original.revision).is_err());
        let other_library=root.join("other-library");fs::create_dir(&other_library)?;
        assert!(bound.check(&catalog,&other_library).is_err());
        let changed=catalog.save_held(&presence,original.revision,&ChatBody{title:"Changed title".into(),..ChatBody::default()})?;
        assert!(bound.check(&catalog,&library).is_err());
        assert!(IndependentChatBinding::freeze(&catalog,presence.clone(),&library,original.revision).is_err());
        IndependentChatBinding::freeze(&catalog,presence,&library,changed.revision)?.check(&catalog,&library)?;
        let readonly=ChatCatalog::new_id();let row=catalog.import_legacy(&readonly,&ChatBody::default())?;
        let p=Arc::new(catalog.hold(&readonly)?);
        assert!(IndependentChatBinding::freeze(&catalog,p,&library,row.revision).is_err());
        Ok(())
    }
}
