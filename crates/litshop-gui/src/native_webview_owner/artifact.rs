//! Actual current selected scheduled task: no path/receipt from renderer;
//! staged publication and data read run outside GPUI/COM native borrows.
use super::*;
use crate::agent_ui::webview_actions::NativeTaskArtifactKey;
use litshop_research::{artifact_preview::{OwnerArtifactPreview,ArtifactRef,ArtifactAction,ArtifactPreviewRequest},study_runner::PreparedActiveTaskArtifactPreview};
use serde_json::{Value,json};
#[derive(Clone,Debug,PartialEq,Eq)]
struct Basis{key:NativeTaskArtifactKey,selection:NativeTaskSelection,public:Value,epoch:u64,cookie:u64}
fn basis(w:&Workbench,window:&Window,cx:&App,c:&Control,physical:&NativeTaskSelection)->Option<Basis>{
    let(key,public)=c.task.borrow().artifact_basis(w,window,cx,c)?;
    let parsed=parse_task_selection(&serde_json::to_vec(&public).ok()?)?;
    if &parsed!=physical{return None}
    Some(Basis{key,selection:parsed,public,epoch:c.task_epoch.get(),cookie:c.binding.current_native_cookie(window).ok()?})
}
#[derive(Clone)]
pub(super) struct Choice{id:String,reference:ArtifactRef,before:Option<String>}
pub(super) struct Held{basis:Basis,owner:String,revision:u64,preview:OwnerArtifactPreview,choices:Vec<Choice>}
impl Held{
    fn valid(&self,w:&Workbench,window:&Window,cx:&App,c:&Control)->bool{
        basis(w,window,cx,c,&self.basis.selection).as_ref()==Some(&self.basis)
    }
    fn matches(&self,j:&ArtifactJob)->Option<&Choice>{
        let i=j.intent();
        if !j.current()||j.selection()!=&self.basis.selection||i.owner!=self.owner||i.view_revision!=self.revision{return None}
        self.choices.iter().find(|v|v.id==i.choice&&match i.operation{
            ArtifactOperation::Open=>v.reference.actions.contains(&ArtifactAction::Open),
            ArtifactOperation::Preview=>v.reference.actions.contains(&ArtifactAction::Preview),
            ArtifactOperation::Diff=>v.before.is_some()})
    }
}
pub(super) struct Staged{held:Held,pub(super) wire:Vec<u8>}
pub(super) struct StageSource{basis:Basis,revision:u64,prepared:PreparedActiveTaskArtifactPreview,prior:Option<OwnerArtifactPreview>}
impl StageSource{
    pub(super) fn build(self,live:&AtomicBool)->Option<Staged>{
        let(preview,refs)=self.prepared.build_reusing_verified(self.prior,&||live.load(Ordering::Acquire)).ok()?;
        if refs.is_empty()||refs.len()>64||!live.load(Ordering::Acquire){return None}
        let owner=uuid::Uuid::new_v4().to_string();
        let choices=refs.into_iter().map(|reference|{let before=preview.diff_before_sha256(&reference).map(str::to_owned);Choice{id:uuid::Uuid::new_v4().to_string(),reference,before}}).collect::<Vec<_>>();
        let rows=choices.iter().map(|v|{let mut row=json!({"id":v.id,"artifact":v.reference});if let Some(before)=&v.before{row["beforeSha256"]=json!(before)}row}).collect::<Vec<_>>();
        let wire=serde_json::to_vec(&json!({"version":1,"type":"nativeArtifact.snapshot","owner":owner,"viewRevision":self.revision,"selection":self.basis.public,"choices":rows})).ok()?;
        if wire.len()>128*1024||!live.load(Ordering::Acquire){return None}
        let held=Held{basis:self.basis,owner,revision:self.revision,preview,choices};Some(Staged{held,wire})
    }
}
// Dormant cache is never a renderer permit. Only the exact same current
// task, active attempt, unchanged journal revision and fresh admitted read
// may create a NEW presentation. Short retention covers a multi-read poll.
struct Dormant{key:NativeTaskArtifactKey,preview:OwnerArtifactPreview,until:Instant}
#[derive(Default)]
pub(super) struct NativePresentedArtifactLane{revision:u64,last:Option<Basis>,held:Option<Held>,dormant:Option<Dormant>}
impl NativePresentedArtifactLane{
    pub(super) fn retire(&mut self){self.held.take();self.last.take();self.dormant.take();}
    pub(super) fn suspend_for_refresh(&mut self){
        if let Some(held)=self.held.take(){
            self.dormant=Some(Dormant{key:held.basis.key,preview:held.preview,until:Instant::now()+Duration::from_secs(3)});
        }
        self.last.take();
    }
    pub(super) fn withdraw(&mut self){self.held.take();}
    pub(super) fn withdraw_if_stale(&mut self,w:&Workbench,window:&Window,cx:&App,c:&Control,physical:Option<&NativeTaskSelection>)->bool{
        let latest=physical.and_then(|p|basis(w,window,cx,c,p));
        if self.dormant.as_ref().is_some_and(|d|d.until<=Instant::now()||latest.as_ref().is_some_and(|b|b.key!=d.key)){self.dormant.take();}
        if self.last.as_ref()!=latest.as_ref(){
            let had=self.last.is_some()||self.held.is_some();
            self.held.take();self.last.take();return had
        }false
    }
    pub(super) fn stage(&mut self,w:&Workbench,window:&Window,cx:&App,c:&Control,physical:&NativeTaskSelection)->Option<StageSource>{
        let b=basis(w,window,cx,c,physical)?;if self.last.as_ref()==Some(&b){return None}
        self.held.take();self.last=Some(b.clone());
        let revision=self.revision.checked_add(1).filter(|n|*n<=9_007_199_254_740_991)?;self.revision=revision;
        let prepared=c.task.borrow().prepare_artifact_scope(w,window,cx,c,&b.key,revision)?;
        let prior=self.dormant.take().filter(|d|d.key==b.key&&d.until>Instant::now()).map(|d|d.preview);
        Some(StageSource{basis:b,revision,prepared,prior})
    }
    pub(super) fn staged_current(&self,w:&Workbench,window:&Window,cx:&App,c:&Control,s:&Staged)->bool{
        self.last.as_ref()==Some(&s.held.basis)&&s.held.valid(w,window,cx,c)
    }
    pub(super) fn install(&mut self,w:&Workbench,window:&Window,cx:&App,c:&Control,s:Staged)->bool{
        if !self.staged_current(w,window,cx,c,&s){return false}self.held=Some(s.held);true
    }
    pub(super) fn can_admit(&self,w:&Workbench,window:&Window,cx:&App,c:&Control,j:&ArtifactJob)->bool{
        self.held.as_ref().is_some_and(|h|h.valid(w,window,cx,c)&&h.matches(j).is_some())
    }
    pub(super) fn take_work(&mut self,w:&Workbench,window:&Window,cx:&App,c:&Control,j:&ArtifactJob)->Option<(Held,Choice)>{
        if !j.admitted()||!self.can_admit(w,window,cx,c,j){return None}
        let held=self.held.take()?;let choice=held.matches(j)?.clone();Some((held,choice))
    }
    pub(super) fn done_current(&self,w:&Workbench,window:&Window,cx:&App,c:&Control,held:&Held)->bool{
        self.last.as_ref()==Some(&held.basis)&&held.valid(w,window,cx,c)
    }
    pub(super) fn restore(&mut self,w:&Workbench,window:&Window,cx:&App,c:&Control,held:Held)->bool{
        if !self.done_current(w,window,cx,c,&held){return false}self.held=Some(held);true
    }
}
pub(super) struct ReadDone{pub(super) held:Held,pub(super) reply:ArtifactReply}
pub(super) fn read(held:Held,choice:Choice,operation:ArtifactOperation,live:&AtomicBool)->Option<ReadDone>{
    if !live.load(Ordering::Acquire){return None}
    let view=&held.basis.key;
    let request=ArtifactPreviewRequest{project_id:view.project.clone(),task_id:view.task.clone(),view_revision:held.revision,artifact:choice.reference.clone(),
        action:if operation==ArtifactOperation::Preview{ArtifactAction::Preview}else{ArtifactAction::Open}};
    let reply=match operation{
        ArtifactOperation::Diff=>held.preview.read_diff(&request).ok().and_then(|d|serde_json::to_vec(&d).ok()).map(ArtifactReply::Diff).unwrap_or(ArtifactReply::Unavailable),
        _=>held.preview.read(&request).ok().and_then(|d|serde_json::to_vec(&d).ok()).map(ArtifactReply::Document).unwrap_or(ArtifactReply::Unavailable),
    };
    live.load(Ordering::Acquire).then_some(ReadDone{held,reply})
}
