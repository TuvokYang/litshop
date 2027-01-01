//! Exact move-only actor selection from an already authorized native read.
//! No runtime authority or arbitrary browser coordinates are admitted here.
use super::{E,Result};
use crate::{ReadScope,roots::RootBinding,server::NativeWebviewPhysicalRoots};
use serde_json::{json,Value};
use std::{path::{Path,PathBuf},fs::File,sync::{Arc,atomic::{AtomicBool,Ordering}}};

/// Host-private selected actor. The project root or exact catalog database
/// path is derived from the actual reviewed read owner, never the renderer.
/// This value alone is NOT authority; consume the corresponding receipt and
/// separately claim the physical top-frame native job, then re-observe the
/// actual Workbench AgentWindow actor/epoch/config/revision before action.
#[derive(PartialEq,Eq)]
pub enum NativeWebviewTaskSelection{
    Task{root:PathBuf,project_id:String,generation:u64,view_revision:u64,task_id:String,task_revision:u64},
    Coordinator{root:PathBuf,project_id:String,generation:u64,view_revision:u64,conversation_id:String,main_revision:u64},
    Independent{catalog:PathBuf,chat_id:String,catalog_revision:u64},
}
impl NativeWebviewTaskSelection{
    /// Closed path-free canonical WebView selection coordinate object.
    pub fn public_selection(&self)->Value{
        match self{
            Self::Task{project_id,generation,view_revision,task_id,task_revision,..}=>json!({"kind":"task","projectId":project_id,"generation":generation.to_string(),"viewRevision":view_revision,"taskId":task_id,"taskRevision":task_revision.to_string()}),
            Self::Coordinator{project_id,generation,view_revision,conversation_id,main_revision,..}=>json!({"kind":"coordinator","projectId":project_id,"generation":generation.to_string(),"viewRevision":view_revision,"conversationId":conversation_id,"mainRevision":main_revision.to_string()}),
            Self::Independent{chat_id,catalog_revision,..}=>json!({"kind":"independent","chatId":chat_id,"catalogRevision":catalog_revision.to_string()}),
        }
    }
}
const CATALOG_FILE:&str="research-chats.sqlite3";
// Must be acquired before actual history read and verified after it; the
// catalog path is fixed and already owner-reviewed. No DB initialization.
pub(super) struct CatalogPin{root:RootBinding,file:File}
impl CatalogPin{
    pub(super) fn prepare(scope:&ReadScope)->Result<Self>{
        let root=scope.native_webview_selected_chat_root().map_err(|_|E::Unavailable)?;
        root.verify_optional_plain_file(CATALOG_FILE).map_err(|_|E::Stale)?;
        let file=File::open(root.path().join(CATALOG_FILE)).map_err(|_|E::Unavailable)?;
        root.verify_plain_handle(CATALOG_FILE,&file).map_err(|_|E::Stale)?;
        Ok(Self{root,file})
    }
    pub(super) fn capture(self,scope:&ReadScope,row:&crate::IndependentChatSummary,current:&dyn Fn()->bool)->Result<NativeWebviewTaskSelectionReceipt>{
        if !current()||scope.native_webview_selected_chat_root().map_err(|_|E::Stale)?!=self.root{return Err(E::Stale)}
        self.root.verify_plain_handle(CATALOG_FILE,&self.file).map_err(|_|E::Stale)?;
        let target=NativeWebviewTaskSelection::Independent{catalog:self.root.path().join(CATALOG_FILE),chat_id:row.chat_id.clone(),catalog_revision:row.revision};
        NativeWebviewTaskSelectionReceipt::capture(scope,target,ActorBinding::Chat(self),current)
    }
}
enum ActorBinding{Project{root:RootBinding,_pin:File},Chat(CatalogPin)}
impl ActorBinding{
    fn verify(&self)->Result<()>{match self{
        Self::Project{root,..}=>root.verify().map_err(|_|E::Stale),
        Self::Chat(p)=>p.root.verify_plain_handle(CATALOG_FILE,&p.file).map_err(|_|E::Stale),
    }}
}
struct Selected{
    target:NativeWebviewTaskSelection,roots:NativeWebviewPhysicalRoots,
    _pins:Vec<File>,actor:ActorBinding,live:Arc<AtomicBool>,
}
impl Selected{
    fn revoke(&self){self.live.store(false,Ordering::Release);}
    fn verify(&self,library:&Path)->Result<()>{
        if !self.live.load(Ordering::Acquire){return Err(E::Stale)}
        let check=self.roots.verify_library_path(library).map_err(|_|E::Stale)
            .and_then(|()|self.roots.verify().map_err(|_|E::Stale)).and_then(|()|self.actor.verify());
        if check.is_err(){self.revoke();return Err(E::Stale)}
        if !self.live.load(Ordering::Acquire){return Err(E::Stale)}
        Ok(())
    }
}
/// Move-only, nonserializable, one-use actual held actor selection.
pub struct NativeWebviewTaskSelectionReceipt{selected:Option<Selected>}
impl NativeWebviewTaskSelectionReceipt{
    fn capture(scope:&ReadScope,target:NativeWebviewTaskSelection,actor:ActorBinding,current:&dyn Fn()->bool)->Result<Self>{
        if !current(){return Err(E::Stale)}
        let roots=scope.native_webview_physical_roots().map_err(|_|E::Stale)?;
        let pins=roots.hold_directories().map_err(|_|E::Stale)?;
        actor.verify()?;
        if !current(){return Err(E::Stale)}
        Ok(Self{selected:Some(Selected{target,roots,_pins:pins,actor,live:Arc::new(AtomicBool::new(true))})})
    }
    pub(super) fn capture_project(scope:&ReadScope,target:NativeWebviewTaskSelection,root:RootBinding,current:&dyn Fn()->bool)->Result<Self>{
        let pin=root.hold_directory_identity().map_err(|_|E::Stale)?;
        Self::capture(scope,target,ActorBinding::Project{root,_pin:pin},current)
    }
    pub fn target(&self)->&NativeWebviewTaskSelection{&self.selected.as_ref().expect("unconsumed receipt").target}
    pub fn public_selection(&self)->Value{self.target().public_selection()}
    pub fn verify_current(&self,library:&Path)->Result<()>{self.selected.as_ref().ok_or(E::Stale)?.verify(library)}
    fn live(&self)->&Arc<AtomicBool>{&self.selected.as_ref().expect("unconsumed receipt").live}
    /// Consume at the matching explicit native owner admission, never from
    /// a read request. The supplied callback is the actual native physical
    /// route/Workbench epoch guard. The admitted route remains revocable.
    pub fn claim(mut self,library:&Path,current:&dyn Fn()->bool)->Result<AdmittedNativeWebviewTaskSelection>{
        if !current(){return Err(E::Stale)}
        self.verify_current(library)?;
        let admitted=AdmittedNativeWebviewTaskSelection(self.selected.take().ok_or(E::Stale)?);
        if !current(){return Err(E::Stale)}
        admitted.verify_current(library)?;
        if !current(){return Err(E::Stale)}
        Ok(admitted)
    }
}
impl Drop for NativeWebviewTaskSelectionReceipt{fn drop(&mut self){if let Some(s)=&self.selected{s.revoke()}}}
/// Consumed target, not an admission to send/stop/start or mutate. The
/// physical native owner still needs matching actual live actor rights.
pub struct AdmittedNativeWebviewTaskSelection(Selected);
impl AdmittedNativeWebviewTaskSelection{
    pub fn target(&self)->&NativeWebviewTaskSelection{&self.0.target}
    pub fn public_selection(&self)->Value{self.target().public_selection()}
    pub fn verify_current(&self,library:&Path)->Result<()>{self.0.verify(library)}
}
impl Drop for AdmittedNativeWebviewTaskSelection{fn drop(&mut self){self.0.revoke();}}

#[derive(Default)]
pub(super) struct TaskSelections{pub(super) enabled:bool,live:Option<Arc<AtomicBool>>,pending:Option<NativeWebviewTaskSelectionReceipt>}
impl TaskSelections{
    pub(super) fn revoke(&mut self){if let Some(live)=self.live.take(){live.store(false,Ordering::Release)}self.pending.take();}
    pub(super) fn offer(&mut self,receipt:NativeWebviewTaskSelectionReceipt){self.revoke();self.live=Some(receipt.live().clone());self.pending=Some(receipt)}
    pub(super) fn take(&mut self,current:&dyn Fn()->bool)->Option<NativeWebviewTaskSelectionReceipt>{
        if !current(){self.revoke();return None}
        self.pending.take().filter(|r|r.live().load(Ordering::Acquire))
    }
}
impl Drop for TaskSelections{fn drop(&mut self){self.revoke();}}
