//! Independent compaction owner binding only; no summary, staging, send,
//! queue, session switch or user-facing tool is enabled by this module.
//! The actual runtime and durable one-use journal must consume a fresh exact
//! proof later. Retain the owner-held chat presence, never infer authority
//! from an independent UUID or empty project scope.
use crate::agent_chat_catalog::{ChatCatalog,ChatHeader,ChatPresence};
use anyhow::{ensure,Context,Result};
use litshop_plugins::acp_sessions::{IndependentCompactionSource,SessionManager};
use std::{path::{Path,PathBuf},sync::Arc};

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
    fn check(&self,catalog:&ChatCatalog,library:&Path)->Result<()> {
        ensure!(library==self.library,"Independent library binding changed");
        let root=catalog.review_independent_workspace_held(&self.presence,library)?;
        ensure!(root.path()==self.workspace&&root.literature_root()==self.library,"Independent workspace binding changed");
        self.presence.verify_independent_workspace(&self.workspace)?;
        ensure!(catalog.get_header(self.presence.id())?.as_ref()==Some(&self.header),"Independent chat revision or history changed");
        Ok(())
    }
}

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
    pub fn title(&self)->&str{&self.chat.header.title}
    pub fn revision(&self)->u64{self.chat.header.revision}
    pub fn message_count(&self)->usize{self.chat.header.message_count}
    pub fn through_turn(&self)->u64{self.actor.through_turn()}
}

#[cfg(all(test,target_os="linux"))]
mod tests{
    use super::*;
    use crate::agent_chat_catalog::ChatBody;
    use std::fs;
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
