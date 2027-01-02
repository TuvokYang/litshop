//! Sole actual Workbench task bridge. It consumes only the matched native
//! read receipt and physical task job; it never opens a second owner/runner
//! or launches a provider. UI STA only. Keep native owner review visible.
use super::*;
use crate::native_webview_task_owner::{NativeWebviewTaskOwner,NativeTaskOwnerState,PreparedNativeTaskAction,AdmittedNativeTaskAction,same_actor_selection,TaskSelectionPresentation};
use crate::agent_ui::webview_actions::{NativeWebviewOwnerSelection,NativeTaskArtifactKey};
use litshop_rpc::native_webview_read::{NativeWebviewTaskSelectionReceipt,NativeWebviewTaskSelection,AdmittedNativeWebviewTaskSelection};

struct OfferedTask{
    receipt:Option<NativeWebviewTaskSelectionReceipt>,
    proof:Option<Rc<AdmittedNativeWebviewTaskSelection>>,
    target:NativeWebviewOwnerSelection,
    public:serde_json::Value,
    epoch:u64,
    bound:bool,
}
struct PendingNavigation{started:bool}
#[derive(Default)]
pub(super) struct NativeTaskLane{
    owner:Option<NativeWebviewTaskOwner>,
    offered:Option<OfferedTask>,
    explicit_target:Option<NativeWebviewOwnerSelection>,
    pending:Option<PendingNavigation>,
    presentation:TaskSelectionPresentation,
}
pub(super) enum TaskPresentation{Unavailable,Selecting,Attention,Ready(Vec<u8>),Failed}
fn convert(target:&NativeWebviewTaskSelection)->NativeWebviewOwnerSelection{
    match target{
        NativeWebviewTaskSelection::Coordinator{root,project_id,generation,conversation_id,main_revision,..}=>NativeWebviewOwnerSelection::Coordinator{
            root:root.clone(),project_id:project_id.clone(),generation:*generation,conversation_id:Some(conversation_id.clone()),main_revision:Some(*main_revision)},
        NativeWebviewTaskSelection::Task{root,project_id,generation,task_id,task_revision,..}=>NativeWebviewOwnerSelection::Task{
            root:root.clone(),project_id:project_id.clone(),generation:*generation,task_id:task_id.clone(),task_revision:*task_revision},
        NativeWebviewTaskSelection::Independent{catalog,chat_id,catalog_revision}=>NativeWebviewOwnerSelection::Independent{
            catalog:catalog.clone(),chat_id:chat_id.clone(),catalog_revision:*catalog_revision},
    }
}
fn owner_scope(w:&Workbench,window:&Window,cx:&App,control:&Control)->bool{
    w.actual_menu_available(window,cx)&&cx.active_window().is_some_and(|owner|owner.window_id()==window.window_handle().window_id())&&control.bound_epoch.borrow().as_ref().is_some_and(|epoch|Arc::ptr_eq(epoch,&w.library_open_epoch))
}
fn lifetime(control:&Rc<Control>,epoch:&Arc<()>)->Rc<dyn Fn()->bool>{
    let weak=Rc::downgrade(control);let epoch=Arc::downgrade(epoch);
    Rc::new(move||weak.upgrade().is_some_and(|c|!c.retiring.get()&&c.binding.owner_window_live()
        &&c.scope_live.borrow().as_ref().is_some_and(|live|live.load(Ordering::Acquire))
        &&epoch.upgrade().is_some_and(|expected|c.bound_epoch.borrow().as_ref().is_some_and(|v|Arc::ptr_eq(v,&expected)))))
}
fn route_guard(control:&Rc<Control>,root:PathBuf,offered:&OfferedTask)->Option<Rc<dyn Fn()->bool>>{
    let proof=offered.proof.as_ref()?.clone();let weak=Rc::downgrade(control);let epoch=offered.epoch;
    Some(Rc::new(move||weak.upgrade().is_some_and(|c|!c.retiring.get()&&c.visible.get()&&c.binding.owner_window_live()&&c.task_epoch.get()==epoch)
        &&proof.verify_current(&root).is_ok()))
}
impl OfferedTask{
    fn claim(&mut self,w:&Workbench,control:&Rc<Control>,extra:&dyn Fn()->bool)->bool{
        let epoch=self.epoch;
        let current=||extra()&&!control.retiring.get()&&control.visible.get()&&control.task_epoch.get()==epoch
            &&control.binding.owner_window_live()&&control.bound_epoch.borrow().as_ref().is_some_and(|e|Arc::ptr_eq(e,&w.library_open_epoch));
        if !current(){return false}
        if self.proof.is_none(){
            let Some(receipt)=self.receipt.take()else{return false};
            let Ok(proof)=receipt.claim(&w.root,&current)else{return false};
            self.proof=Some(Rc::new(proof));
        }
        current()&&self.proof.as_ref().is_some_and(|proof|proof.verify_current(&w.root).is_ok())
    }
}
impl NativeTaskLane{
    pub(super) fn canonical_present(&self,w:&Workbench,window:&Window)->bool{
        self.presentation.canonical(self.owner.as_ref().is_some_and(|o|o.owner_present(w,window)))
    }
    fn may_refresh(&self,w:&Workbench,window:&Window)->bool{
        self.presentation.may_refresh(self.owner.as_ref().is_some_and(|o|o.owner_present(w,window)))
    }
    pub(super) fn attention_required(&self,w:&Workbench,window:&Window,cx:&App)->bool{
        self.owner.as_ref().is_some_and(|o|o.attention_required(w,window,cx))
    }
    pub(super) fn lose_read(&mut self){self.offered=None;self.pending=None;}
    pub(super) fn retire(&mut self){
        self.lose_read();self.presentation.retire();self.explicit_target=None;
        if let Some(mut o)=self.owner.take(){o.retire()}
    }
    // The physical POC accepted the actual corresponding successful read
    // response and its public offer before this host-only install.
    pub(super) fn install_read(&mut self,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,
        control:&Rc<Control>,receipt:NativeWebviewTaskSelectionReceipt)->bool{
        if !owner_scope(w,window,cx,control)||receipt.verify_current(&w.root).is_err(){return false}
        let target=convert(receipt.target());let public=receipt.public_selection();
        let mut offered=OfferedTask{receipt:Some(receipt),proof:None,target,public,epoch:control.task_epoch.get(),bound:false};
        // Passive reads never navigate or start the AgentWindow. Only an
        // already explicitly selected actor may refresh this exact route.
        if self.explicit_target.as_ref().is_some_and(|old|same_actor_selection(old,&offered.target))
            &&self.may_refresh(w,window)&&offered.claim(w,control,&||true){
            if let (Some(owner),Some(guard))=(&mut self.owner,route_guard(control,w.root.clone(),&offered)){
                offered.bound=owner.select(w,window,cx,offered.target.clone(),guard,false);
            }
        }
        self.offered=Some(offered);true
    }
    pub(super) fn matches_select(&self,w:&Workbench,window:&Window,cx:&App,control:&Control,job:&TaskJob)->bool{
        job.current()&&owner_scope(w,window,cx,control)&&self.offered.as_ref().is_some_and(|offered|
            offered.epoch==control.task_epoch.get()&&serde_json::from_slice::<serde_json::Value>(job.body()).ok()
                .and_then(|v|v.get("selection").cloned()).as_ref()==Some(&offered.public))
    }
    /// AFTER physical task select admission only. No provider launch. The
    /// user explicitly picked an exact read row, so initialize the one
    /// original embedded Workbench owner if absent through its original
    /// native navigation; no duplicate SessionManager or scheduler.
    pub(super) fn begin_select(&mut self,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,
        control:&Rc<Control>,job:&TaskJob)->bool{
        if !self.matches_select(w,window,cx,control,job){return false}
        let Some(offered)=self.offered.as_mut()else{return false};
        if !offered.claim(w,control,&||job.current()){return false}
        offered.bound=false;
        control.retire_artifact_route();
        // Actual explicit selection replaces the previous actor route. No
        // late failure can revive the prior conversation's action sheet.
        self.explicit_target=None;
        if let Some(owner)=self.owner.as_mut(){owner.withdraw_selection();}
        if w.embedded_agent.is_none(){w.show_workspace(WorkbenchMode::Chat,window,cx);}
        else{w.show_existing_agent_presentation(window,cx);}
        if self.owner.as_ref().is_none_or(|o|!o.owner_present(w,window)){
            if let Some(mut old)=self.owner.take(){old.retire()}
            self.presentation.retire();
            self.owner=NativeWebviewTaskOwner::bind(w,window,uuid::Uuid::new_v4(),&w.root,&w.library_open_epoch,lifetime(control,&w.library_open_epoch));
        }
        if self.owner.as_ref().is_none_or(|o|!o.owner_present(w,window)){
            self.presentation.retire();self.fail_selection();return false
        }
        // The selected physical owner is now genuinely initialized/bound.
        // Even if the action job became stale during native initialization,
        // retain the canonical read shell without any actor route.
        self.presentation.begin();
        self.pending=Some(PendingNavigation{started:false});
        if !job.current(){control.fence_task_route();self.fail_selection();return false}
        true
    }
    /// Same original embedded owner, explicitly admitted sidebar create.
    /// No actor route, profile or provider startup is implied by this draft.
    pub(super) fn create_independent(&mut self,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,
        control:&Rc<Control>,guard:Arc<dyn Fn()->bool+Send+Sync>)->Result<(gpui::WeakEntity<crate::agent_ui::AgentWindow>,String)>{
        anyhow::ensure!(guard(),"Native independent chat root changed");
        control.fence_task_route();self.fail_selection();
        if w.embedded_agent.is_none(){w.show_workspace(WorkbenchMode::Chat,window,cx);}
        else{w.show_existing_agent_presentation(window,cx);}
        if self.owner.as_ref().is_none_or(|o|!o.owner_present(w,window)){
            if let Some(mut old)=self.owner.take(){old.retire();}
            self.presentation.retire();
            self.owner=NativeWebviewTaskOwner::bind(w,window,uuid::Uuid::new_v4(),&w.root,&w.library_open_epoch,lifetime(control,&w.library_open_epoch));
        }
        anyhow::ensure!(self.owner.as_ref().is_some_and(|o|o.owner_present(w,window)),"Native independent chat owner unavailable");
        self.presentation.begin();self.presentation.fail();
        let agent=w.embedded_agent.clone().context("Native independent owner unavailable")?;
        let id=agent.update(cx,|agent,cx|agent.webview_create_independent(window,cx,guard))?;
        Ok((agent.downgrade(),id))
    }
    fn fail_selection(&mut self){
        self.presentation.fail();self.pending=None;self.explicit_target=None;self.offered=None;
        if let Some(owner)=self.owner.as_mut(){owner.withdraw_selection();}
    }
    pub(super) fn cancel_pending(&mut self,w:&Workbench,window:&Window,cx:&App){
        if self.pending.is_some()&&!self.attention_required(w,window,cx){
            self.fail_selection();return
        }
        // A true actual native review may require a later fresh same-actor
        // read after it closes. Do not destroy that review settlement.
        self.pending=None;self.offered=None;
    }
    pub(super) fn artifact_basis(&self,w:&Workbench,window:&Window,cx:&App,control:&Control)->Option<(NativeTaskArtifactKey,serde_json::Value)>{
        if !owner_scope(w,window,cx,control)||self.pending.is_some(){return None}
        let offered=self.offered.as_ref().filter(|o|o.bound&&o.proof.is_some()&&o.epoch==control.task_epoch.get())?;
        let key=self.owner.as_ref()?.artifact_key(w,window,cx)?;
        Some((key,offered.public.clone()))
    }
    pub(super) fn prepare_artifact_scope(&self,w:&Workbench,window:&Window,cx:&App,control:&Control,key:&NativeTaskArtifactKey,revision:u64)
        ->Option<litshop_research::study_runner::PreparedActiveTaskArtifactPreview>{
        if self.artifact_basis(w,window,cx,control).as_ref().map(|(k,_)|k)!=Some(key){return None}
        self.owner.as_ref()?.prepare_artifact_scope(w,window,cx,key,revision)
    }
    pub(super) fn prepare_action(&self,w:&Workbench,window:&Window,cx:&App,control:&Control,job:&TaskJob)->Option<PreparedNativeTaskAction>{
        if !job.current()||!owner_scope(w,window,cx,control)||self.pending.is_some()||self.offered.as_ref().is_none_or(|o|!o.bound||o.proof.is_none()){return None}
        self.owner.as_ref()?.prepare(w,window,cx,job.body())
    }
    pub(super) fn dispatch_action(&mut self,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,
        control:&Control,admitted:AdmittedNativeTaskAction,job:&TaskJob)->TaskReply{
        if !job.current()||!owner_scope(w,window,cx,control){return TaskReply::Unavailable}
        let Some(owner)=self.owner.as_mut()else{return TaskReply::Unavailable};
        owner.dispatch(w,window,cx,admitted,control.chat_root_guard()).and_then(|receipt|serde_json::to_vec(&receipt).ok())
            .map(TaskReply::Receipt).unwrap_or(TaskReply::Unavailable)
    }
    pub(super) fn poll(&mut self,w:&mut Workbench,window:&mut Window,cx:&mut Context<Workbench>,control:&Rc<Control>,pending_current:&dyn Fn()->bool)->TaskPresentation{
        if self.attention_required(w,window,cx){return TaskPresentation::Attention}
        if !owner_scope(w,window,cx,control){return TaskPresentation::Unavailable}
        let Some(owner)=self.owner.as_mut()else{return TaskPresentation::Unavailable};
        let Some(offered)=self.offered.as_mut()else{return TaskPresentation::Unavailable};
        if self.pending.as_ref().is_some_and(|p|!p.started){
            // A genuine first-use owner may need its normal async catalog
            // warm-up. Never repeat an already invoked native navigation.
            let Some(guard)=route_guard(control,w.root.clone(),offered)else{return TaskPresentation::Failed};
            if !guard()||!pending_current(){return TaskPresentation::Failed}
            owner.prime(w,window,cx);
            if !owner.selection_ready(w,window,cx,&offered.target){return TaskPresentation::Selecting}
            if !pending_current(){return TaskPresentation::Failed}
            if !owner.select(w,window,cx,offered.target.clone(),guard,true){return TaskPresentation::Failed}
            offered.bound=true;self.explicit_target=Some(offered.target.clone());if let Some(p)=self.pending.as_mut(){p.started=true;}
        }
        if !offered.bound{return TaskPresentation::Unavailable}
        match owner.projection(w,window,cx,control.chat_root_guard()){
            NativeTaskOwnerState::Ready(projection)=>{
                self.pending=None;
                let mut snapshot=serde_json::json!({"version":1,"type":"nativeOwner.snapshot","selection":offered.public,"projection":projection});
                if let Some(display)=projection.display.as_ref(){snapshot["display"]=serde_json::json!(display);}
                if let Some(directory)=projection.capability_directory.as_ref(){snapshot["capabilityDirectory"]=serde_json::json!(directory);}
                if let Some(configuration)=projection.configuration.as_ref(){snapshot["configuration"]=serde_json::json!(configuration);}
                serde_json::to_vec(&snapshot).map(TaskPresentation::Ready).unwrap_or(TaskPresentation::Unavailable)
            },
            NativeTaskOwnerState::NativeReviewRequired=>TaskPresentation::Attention,
            NativeTaskOwnerState::Unavailable=>if self.pending.is_some(){TaskPresentation::Selecting}else{TaskPresentation::Unavailable},
        }
    }
}
