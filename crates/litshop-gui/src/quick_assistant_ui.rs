//! Owner-local quick assistant overlay. This module renders only an admitted
//! host projection. Opening the avatar never starts an Agent, creates a
//! conversation, reads a file, or grants a tool. The bridge is attached by
//! the actual reviewed assistant-session owner, not by the UI itself.
use super::*;
use crate::{design_system as ds,i18n};
use gpui::{AnyElement,ScrollHandle};
use gpui_component::{ActiveTheme,Disableable,Sizable};
use gpui_component::button::{Button,ButtonVariants};
use std::{cell::Cell,rc::Rc,sync::{Arc,Weak,atomic::{AtomicBool,Ordering}}};
use uuid::Uuid;

const INSET:f32=16.;
const MAX_WIDTH:f32=366.;
const MAX_HEIGHT:f32=474.;
const MAX_MESSAGES:usize=256;
const MAX_BYTES:usize=1024*1024;

/// Window/logical geometry. The absolute overlay consumes no main-column
/// space and is additionally clipped by the actual owner container.
#[derive(Debug,Clone,Copy,PartialEq)]
struct PanelSize{width:f32,height:f32}
impl PanelSize{
    fn fit(owner_width:f32,owner_height:f32)->Self{
        let fit=|v:f32,max:f32|if v.is_finite(){(v-2.*INSET).max(0.).min(max)}else{0.};
        Self{width:fit(owner_width,MAX_WIDTH),height:fit(owner_height,MAX_HEIGHT)}
    }
}

// All geometry is owner-window logical pixels, never provider/session state.
// Right/bottom anchor preserves the same visible corner when the panel is
// folded into its avatar; it also remains useful on owner resize.
#[derive(Clone,Copy,Debug,PartialEq)]
struct OwnerRect{left:f32,top:f32,right:f32,bottom:f32}
impl OwnerRect{
    fn actual(b:gpui::Bounds<gpui::Pixels>)->Option<Self>{
        let r=Self{left:f32::from(b.left()),top:f32::from(b.top()),right:f32::from(b.right()),bottom:f32::from(b.bottom())};
        (r.left.is_finite()&&r.top.is_finite()&&r.right.is_finite()&&r.bottom.is_finite()
            &&r.right>=r.left&&r.bottom>=r.top).then_some(r)
    }
    fn width(self)->f32{self.right-self.left}
    fn height(self)->f32{self.bottom-self.top}
    fn contains(self,p:[f32;2])->bool{self.left<=p[0]&&p[0]<self.right&&self.top<=p[1]&&p[1]<self.bottom}
}
#[derive(Clone,Copy,Debug,PartialEq)]
struct OwnerViewport{bounds:OwnerRect,clip:OwnerRect}
impl OwnerViewport{
    fn contains(self,p:[f32;2])->bool{self.bounds.contains(p)&&self.clip.contains(p)}
    fn visible(self)->OwnerRect{
        let left=self.bounds.left.max(self.clip.left).min(self.bounds.right);
        let top=self.bounds.top.max(self.clip.top).min(self.bounds.bottom);
        OwnerRect{left,top,right:self.bounds.right.min(self.clip.right).max(left),bottom:self.bounds.bottom.min(self.clip.bottom).max(top)}
    }
    fn panel_size(self)->PanelSize{let r=self.visible();PanelSize::fit(r.width(),r.height())}
    fn avatar_size(self)->f32{let r=self.visible();54_f32.min((r.width()-2.*INSET).max(0.)).min((r.height()-2.*INSET).max(0.))}

}
#[derive(Clone,Copy,Debug,PartialEq)]
struct OverlayAnchor{right:f32,bottom:f32}
impl Default for OverlayAnchor{fn default()->Self{Self{right:INSET,bottom:INSET}}}
impl OverlayAnchor{
    fn clamp_axis(requested:f32,extent:f32,size:f32)->f32{
        let available=(extent-size).max(0.);
        let margin=INSET.min(available/2.);
        let requested=if requested.is_finite(){requested}else{INSET};
        requested.clamp(margin,available-margin)
    }
    fn clamp(self,viewport:OwnerViewport,size:PanelSize)->Self{
        let visible=viewport.visible();
        let right_inset=viewport.bounds.right-visible.right;let bottom_inset=viewport.bounds.bottom-visible.bottom;
        Self{right:right_inset+Self::clamp_axis(self.right-right_inset,visible.width(),size.width),
            bottom:bottom_inset+Self::clamp_axis(self.bottom-bottom_inset,visible.height(),size.height)}

    }
    fn panel(self,v:OwnerViewport)->Self{self.clamp(v,v.panel_size())}
    fn avatar(self,v:OwnerViewport)->Self{
        let side=v.avatar_size();
        self.clamp(v,PanelSize{width:side,height:side})
    }
}
#[derive(Clone,Copy,Debug,PartialEq)]
struct TitleHit{panel:Uuid,bounds:OwnerRect,clip:OwnerRect}
impl TitleHit{fn contains(self,p:[f32;2])->bool{self.bounds.contains(p)&&self.clip.contains(p)}}
#[derive(Clone,Copy,Debug,PartialEq)]
struct OverlayHit{panel:Option<Uuid>,expanded:bool,bounds:OwnerRect,clip:OwnerRect}
impl OverlayHit{fn contains(self,p:[f32;2])->bool{self.bounds.contains(p)&&self.clip.contains(p)}}
#[derive(Clone,Copy,Debug,PartialEq)]
struct OverlayDrag{panel:Uuid,viewport:OwnerViewport,origin:[f32;2],anchor:OverlayAnchor,avatar:bool,moved_far:bool}
impl OverlayDrag{
    fn begin(panel:Uuid,viewport:OwnerViewport,hit:TitleHit,point:[f32;2],anchor:OverlayAnchor)->Option<Self>{
        (hit.panel==panel&&hit.contains(point)&&viewport.contains(point)).then_some(Self{panel,viewport,origin:point,anchor:anchor.panel(viewport),avatar:false,moved_far:false})
    }
    fn begin_avatar(panel:Uuid,viewport:OwnerViewport,hit:OverlayHit,point:[f32;2],anchor:OverlayAnchor)->Option<Self>{
        (!hit.expanded&&hit.panel.unwrap_or(Uuid::nil())==panel&&hit.contains(point)&&viewport.contains(point))
            .then_some(Self{panel,viewport,origin:point,anchor:anchor.avatar(viewport),avatar:true,moved_far:false})
    }
    fn crosses_threshold(self,p:[f32;2])->bool{p.iter().all(|v|v.is_finite())&&((p[0]-self.origin[0]).powi(2)+(p[1]-self.origin[1]).powi(2))>=16.}
    fn moved(self,panel:Uuid,viewport:OwnerViewport,p:[f32;2])->Option<OverlayAnchor>{
        if self.panel!=panel||self.viewport!=viewport||!p.iter().all(|v|v.is_finite()){return None;}
        let anchor=OverlayAnchor{right:self.anchor.right-(p[0]-self.origin[0]),bottom:self.anchor.bottom-(p[1]-self.origin[1])};
        Some(if self.avatar{anchor.avatar(viewport)}else{anchor.panel(viewport)})
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAssistantPhase{Idle,AwaitingReview,Opening,Ready,Responding,Closing,Closed}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickAssistantMessage{pub human:bool,pub text:String}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickProfileChoice{pub id:Uuid,pub label:String}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct QuickLiteratureChoice{pub unit:String,pub revision:u64,pub title:String}
#[derive(Clone)]
pub(super) enum QuickExcerptSelection{
    Managed{unit:String,revision:u64,attachment:String,version:u64,sha256:String,range:std::ops::Range<usize>,quote:String},
    Local{source:Arc<litshop_core::editable_text::EditableTextSource>,encoding:litshop_publication::text_encoding::TextEncoding,range:std::ops::Range<usize>,quote:String},
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct QuickMaterialReviewProjection{pub id:Uuid,pub question:String,pub visible:String}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickLaunchProjection{pub id:Uuid,pub details:QuickLaunchDetails}
/// Plain typed review only. No arbitrary serialized internal object is
/// rendered and no real environment values are part of the projection.
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) enum QuickLaunchChoiceValue{Select(String),Boolean(bool)}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickLaunchDetails{
    pub configuration:String,pub program_name:String,pub program_path:String,pub sha256:String,
    pub arguments:Vec<String>,pub auxiliary:Vec<(String,String)>,pub environment_refs:Vec<String>,
    pub choices:Vec<(String,QuickLaunchChoiceValue)>,pub route:String,pub persistent_auth:bool,
}
impl QuickLaunchDetails{
    pub(super) fn guard_value(&self)->serde_json::Value{
        let choices=self.choices.iter().map(|(id,value)|serde_json::json!([id,match value{QuickLaunchChoiceValue::Select(v)=>serde_json::json!({"Select":v}),QuickLaunchChoiceValue::Boolean(v)=>serde_json::json!({"Boolean":v})}])).collect::<Vec<_>>();
        serde_json::json!({"configuration":self.configuration,"program_name":self.program_name,"program_path":self.program_path,"sha256":self.sha256,"arguments":self.arguments,"auxiliary":self.auxiliary,"environment_refs":self.environment_refs,"choices":choices,"route":self.route,"persistent_auth":self.persistent_auth})
    }
    pub(super) fn bounded(&self)->bool{
        !self.configuration.is_empty()&&!self.program_name.is_empty()&&!self.program_path.is_empty()
            &&self.sha256.len()==64&&self.sha256.bytes().all(|b|b.is_ascii_hexdigit())
            &&serde_json::to_vec(&self.guard_value()).is_ok_and(|bytes|bytes.len()<=32*1024)
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct QuickArchiveStamp{pub chat:Uuid,pub revision:u64}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAckOutcome{Accepted,Rejected,Unconfirmed}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct QuickAck{pub request:Uuid,pub outcome:QuickAckOutcome}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickHostNotice{ChooseProfile,NoProfiles,ProfileChanged,ReviewFailed,Opening,AuthenticationNeeded,Failed,ArchiveUncertain,CleanupPending,Stopped,Withheld,Pausing,LaunchNotAdmitted,MaterialReviewChanged,MaterialQuestionRejected}
impl QuickHostNotice{
    fn key(self)->&'static str{match self{
        Self::ChooseProfile=>"quick-assistant.choose-profile",Self::NoProfiles=>"quick-assistant.no-profiles",
        Self::ProfileChanged=>"quick-assistant.profile-changed",Self::ReviewFailed=>"quick-assistant.review-failed",Self::Opening=>"quick-assistant.opening",
        Self::AuthenticationNeeded=>"quick-assistant.authentication",Self::Failed=>"quick-assistant.failed",
        Self::ArchiveUncertain=>"quick-assistant.archive-uncertain",Self::CleanupPending=>"quick-assistant.cleanup-pending",
        Self::Stopped=>"quick-assistant.stopped",Self::Withheld=>"quick-assistant.withheld",Self::Pausing=>"quick-assistant.pausing",
        Self::LaunchNotAdmitted=>"quick-assistant.launch-not-admitted",Self::MaterialReviewChanged=>"quick-assistant.material-changed",
        Self::MaterialQuestionRejected=>"quick-assistant.material-question-rejected",
    }}
}
/// All IDs are host-local binding witnesses; no model/provider or user
/// supplied text can choose them. Revisions must advance on changed data.
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickAssistantSnapshot{
    pub panel:Uuid,pub revision:u64,pub phase:QuickAssistantPhase,
    pub messages:Vec<QuickAssistantMessage>,pub active_response:String,
    pub model_label:Option<String>,pub context_used:Option<u64>,pub context_size:Option<u64>,
    pub can_edit:bool,pub can_new:bool,pub can_send:bool,pub can_pause:bool,
    pub profiles:Vec<QuickProfileChoice>,pub launch_review:Option<QuickLaunchProjection>,pub ack:Option<QuickAck>,
    pub archive:Option<QuickArchiveStamp>,pub notice:Option<QuickHostNotice>,
    pub history_truncated:bool,pub live_incomplete:bool,
    pub can_material:bool,pub materials:Vec<litshop_research::quick_assistant_materials::QuickMaterialPreview>,
    pub material_review:Option<QuickMaterialReviewProjection>,
}
impl QuickAssistantSnapshot{
    pub(super) fn valid(&self,panel:Uuid)->bool{
        self.panel==panel&&self.revision>0&&self.messages.len()<=MAX_MESSAGES
            &&self.messages.iter().try_fold(self.active_response.len(),|n,m|n.checked_add(m.text.len())).is_some_and(|n|n<=MAX_BYTES)
            &&self.model_label.as_ref().is_none_or(|v|v.len()<=1024)
            &&self.context_size.is_none_or(|n|n>0)
            &&self.profiles.len()<=64&&self.profiles.iter().all(|p|p.label.len()<=1024)
            &&self.profiles.iter().map(|p|p.id).collect::<std::collections::BTreeSet<_>>().len()==self.profiles.len()
            &&(self.profiles.is_empty()||self.phase==QuickAssistantPhase::Idle)
            &&self.launch_review.as_ref().is_none_or(|r|r.details.bounded()&&self.phase==QuickAssistantPhase::AwaitingReview)
            &&self.archive.is_none_or(|v|v.revision>0)
            &&self.materials.len()<=litshop_research::quick_assistant_materials::MAX_MATERIAL_ITEMS
            &&serde_json::to_vec(&self.materials).is_ok_and(|v|v.len()<=litshop_research::quick_assistant_materials::MAX_MATERIAL_PROMPT_BYTES)
            &&(!self.can_material||self.can_edit&&self.phase==QuickAssistantPhase::Ready)
            &&self.material_review.as_ref().is_none_or(|r|self.phase==QuickAssistantPhase::Ready&&!self.can_send&&!self.can_edit&&!self.can_material&&!self.materials.is_empty()&&r.question.len()<=litshop_research::quick_assistant_materials::MAX_MATERIAL_QUESTION_BYTES&&r.visible.len()<=litshop_research::quick_assistant_materials::MAX_MATERIAL_PROMPT_BYTES)
            &&(!self.can_send||self.can_edit&&self.phase==QuickAssistantPhase::Ready)
            &&(!self.can_pause||self.phase==QuickAssistantPhase::Responding)
            &&(!self.can_new||matches!(self.phase,QuickAssistantPhase::Idle|QuickAssistantPhase::Ready|QuickAssistantPhase::Closed))
            &&(!self.can_edit||matches!(self.phase,QuickAssistantPhase::Idle|QuickAssistantPhase::Ready))
            &&(self.active_response.is_empty()||matches!(self.phase,QuickAssistantPhase::Responding|QuickAssistantPhase::Closing))
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct QuickAssistantViewKey{pub panel:Uuid,pub revision:u64}
pub(super) enum QuickAssistantAction{NewConversation,SelectProfile(Uuid),ApproveLaunch(Uuid),DenyLaunch(Uuid),Send(String),Pause,
    AddLiterature{unit:String,revision:u64},AddExcerpt(QuickExcerptSelection),RemoveMaterial(usize),PrepareMaterial(String),ApproveMaterial(Uuid),DenyMaterial(Uuid)}
/// Queued is a bounded host mailbox receipt, never model admission. The
/// correlated QuickAck comes only from the actual owner worker.
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAssistantReceipt{Queued,Rejected,Unconfirmed}
pub(super) struct QuickWorkerRetirement{pub done:AtomicBool,pub unresolved:AtomicBool}
impl Default for QuickWorkerRetirement{
    fn default()->Self{Self{done:AtomicBool::new(false),unresolved:AtomicBool::new(false)}}
}
struct PendingAction{request:Uuid,text:Option<String>}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAssistantRetire{ExplicitClose,OwnerChanged,OwnerReleased}
/// Native view-only port. Implementations must use the actual reviewed
/// session owner and exact view/actor revision. Snapshot is a bounded
/// nonblocking observation, never a model call. On retirement the owner
/// must keep the real actor/lease until joined and the archive verified;
/// dropping the view is not a successful cleanup receipt.
pub(super) trait QuickAssistantUiPort{
    fn snapshot(&mut self)->Result<QuickAssistantSnapshot>;
    fn request(&mut self,view:QuickAssistantViewKey,request:Uuid,action:QuickAssistantAction)->QuickAssistantReceipt;
    fn retire(&mut self,panel:Uuid,reason:QuickAssistantRetire)->Result<()>;
    fn retirement_watch(&self)->Arc<QuickWorkerRetirement>;
}

/// Reading-only presentation gate; an already-open exact native owner
/// review can remain actionable during native fallback. No new avatar or
/// conversation is created by the safety takeover.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(super) enum QuickReaderPresentation{
    #[default] Hidden,Reader,OwnerReview,
}
impl QuickReaderPresentation{
    pub(super) fn visible(self)->bool{self!=Self::Hidden}
    fn allows(self,action:&QuickAssistantAction)->bool{
        self==Self::Reader||self==Self::OwnerReview&&matches!(action,
            QuickAssistantAction::ApproveLaunch(_)|QuickAssistantAction::DenyLaunch(_)
            |QuickAssistantAction::ApproveMaterial(_)|QuickAssistantAction::DenyMaterial(_))
    }
}
fn actual_reader_surface(library_mode:bool,in_center:bool,editable:bool,media:bool,document:bool,superseded:bool)->bool{
    library_mode&&in_center&&!editable&&!media&&document&&!superseded
}
fn reader_presentation(reader:bool,current_owner:bool,expanded:bool,review:bool)->QuickReaderPresentation{
    if reader{QuickReaderPresentation::Reader}
    else if current_owner&&expanded&&review{QuickReaderPresentation::OwnerReview}
    else{QuickReaderPresentation::Hidden}
}

struct OwnerStamp{root:PathBuf,epoch:Weak<()>,panel:Uuid}
impl OwnerStamp{
    fn current(&self,root:&std::path::Path,epoch:&Arc<()>)->bool{
        self.root==root&&self.epoch.upgrade().is_some_and(|e|Arc::ptr_eq(&e,epoch))
    }
}
#[derive(Default)]
pub(super) struct QuickAssistantUi{
    owner:Option<OwnerStamp>,panel:Option<Entity<QuickAssistantView>>,expanded:bool,retiring:Option<Arc<QuickWorkerRetirement>>,
    presentation:QuickReaderPresentation,
    anchor:OverlayAnchor,drag:Option<OverlayDrag>,viewport:Rc<Cell<Option<OwnerViewport>>>,title_hit:Rc<Cell<Option<TitleHit>>>,overlay_hit:Rc<Cell<Option<OverlayHit>>>,
}
impl QuickAssistantUi{
    fn current(&self,root:&std::path::Path,epoch:&Arc<()>)->bool{
        self.owner.as_ref().is_some_and(|s|s.current(root,epoch))&&self.panel.is_some()
    }
    fn presentation(&self,reader:bool,root:&std::path::Path,epoch:&Arc<()>,cx:&App)->QuickReaderPresentation{
        let current=self.current(root,epoch);
        let review=current&&self.panel.as_ref().is_some_and(|panel|panel.read(cx).owner_review_pending());
        reader_presentation(reader,current,self.expanded,review)
    }
    /// Geometry is local presentation only. Leaving a reader or restoring
    /// the canonical child must not retire the same actual actor, erase its
    /// pending review/history or lose the user's expansion choice.
    pub(super) fn reflect_presentation(&mut self,presentation:QuickReaderPresentation){
        let changed=self.presentation!=presentation;
        self.presentation=presentation;
        if changed||!presentation.visible(){
            self.drag=None;self.viewport.set(None);self.title_hit.set(None);self.overlay_hit.set(None);
        }
    }
    /// Owner/root changes retire the exact old view even if it is collapsed.
    /// The port/lease retains the actual worker until physical reap.
    pub(super) fn reconcile(&mut self,root:&std::path::Path,epoch:&Arc<()>,cx:&mut Context<Workbench>){
        if self.panel.is_some()&&!self.current(root,epoch){self.release_owner(cx);}
    }
    pub(super) fn release_owner(&mut self,cx:&mut Context<Workbench>){
        if let Some(panel)=self.panel.take(){
            let watch=panel.update(cx,|view,_|{let _=view.retire(QuickAssistantRetire::OwnerChanged);view.retirement_watch()});
            if let Some(watch)=watch{self.monitor(watch,cx);}
        }
        self.owner=None;self.expanded=false;self.anchor=OverlayAnchor::default();self.drag=None;self.presentation=QuickReaderPresentation::Hidden;
        self.viewport.set(None);self.title_hit.set(None);self.overlay_hit.set(None);
    }
    fn monitor(&mut self,watch:Arc<QuickWorkerRetirement>,cx:&mut Context<Workbench>){
        self.retiring=Some(watch.clone());
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|{
            while !watch.done.load(Ordering::Acquire){if weak.upgrade().is_none(){return;}executor.timer(std::time::Duration::from_millis(100)).await;}
            let _=weak.update(cx,|this,cx|{
                if this.quick_assistant.retiring.as_ref().is_some_and(|v|Arc::ptr_eq(v,&watch)){
                    this.quick_assistant.retiring=None;
                    if watch.unresolved.load(Ordering::Acquire){this.report(Err(anyhow::anyhow!(i18n::text("quick-assistant.archive-uncertain"))),"");}
                    cx.notify();
                }
            });
        }).detach();
    }
    fn show(&mut self,root:PathBuf,epoch:&Arc<()>,window:&mut Window,cx:&mut Context<Workbench>){
        if self.retiring.is_some(){return;}
        if self.current(&root,epoch){self.expanded=true;cx.notify();return;}
        self.reconcile(&root,epoch,cx);
        if self.retiring.is_some(){return;}
        let id=Uuid::new_v4();let weak=cx.weak_entity();
        let guard=crate::agent_ui::shared_reader_result_guard(cx);
        let title_hit=self.title_hit.clone();
        let panel=cx.new(|cx|QuickAssistantView::new(weak,id,title_hit,window,cx));
        // Initial avatar click starts only the local owner/registry worker.
        // It neither creates a chat nor contacts a provider.
        match crate::quick_assistant_bridge_ui::NativeQuickAssistantPort::spawn_with_library(id,guard,root.clone()){
            Ok(port)=>{let _=panel.update(cx,|view,cx|view.attach(Box::new(port),window,cx));}
            Err(_)=>{}
        }
        self.panel=Some(panel);
        self.owner=Some(OwnerStamp{root,epoch:Arc::downgrade(epoch),panel:id});
        self.expanded=true;cx.notify();
    }
    fn close_view(&mut self,id:Uuid,closed:bool,watch:Option<Arc<QuickWorkerRetirement>>,cx:&mut Context<Workbench>){
        if self.owner.as_ref().is_none_or(|s|s.panel!=id){return;}
        self.expanded=false;self.drag=None;self.title_hit.set(None);self.overlay_hit.set(None);
        if closed{self.anchor=OverlayAnchor::default();self.owner=None;self.panel=None;if let Some(watch)=watch{self.monitor(watch,cx);}}
    }
    pub(super) fn cancel_drag(&mut self){self.drag=None;}
    fn move_drag(&mut self,panel:Uuid,point:[f32;2])->bool{
        if let Some(drag)=self.drag.as_mut(){
            if drag.avatar&&!drag.moved_far&&!drag.crosses_threshold(point){return true;}
            drag.moved_far=true;
        }
        let next=self.drag.and_then(|drag|self.viewport.get().and_then(|v|drag.moved(panel,v,point)));
        match next{Some(anchor)=>{self.anchor=anchor;true},None=>{self.drag=None;false}}
    }
    /// Register before the underlying workbench panes. The passive canvas
    /// measures the exact overlay parent and captures only a left press in
    /// the actual title-area canvas. Collapse/close controls are siblings,
    /// never members of the gesture hitbox.
    pub(super) fn capture(&self,root:&std::path::Path,epoch:&Arc<()>,cx:&mut Context<Workbench>)->impl IntoElement{
        let weak=cx.weak_entity();let root=root.to_owned();let epoch=Arc::downgrade(epoch);
        let viewport=self.viewport.clone();let title_hit=self.title_hit.clone();let overlay_hit=self.overlay_hit.clone();let dragging=self.drag.is_some();
        gpui::canvas(|_,_,_|(),move|bounds,(),window,app|{
            let (Some(bounds),Some(clip))=(OwnerRect::actual(bounds),OwnerRect::actual(window.content_mask().bounds))else{return;};
            let measured=OwnerViewport{bounds,clip};
            if viewport.replace(Some(measured))!=Some(measured){
                let weak=weak.clone();let root=root.clone();let epoch=epoch.clone();
                app.defer(move|app|{let _=weak.update(app,|this,cx|{
                    if this.root==root&&epoch.upgrade().is_some_and(|e|Arc::ptr_eq(&e,&this.library_open_epoch)){
                        // Resize/owner-layout changes end a pressed gesture;
                        // the anchor itself is preserved and re-clamped.
                        if this.quick_assistant.drag.is_some_and(|d|d.viewport!=measured){this.quick_assistant.drag=None;}
                        cx.notify();
                    }
                });});
            }
            if dragging{window.set_window_cursor_style(gpui::CursorStyle::ClosedHand);}
            let down=weak.clone();let down_hit=title_hit.clone();let down_root=root.clone();let down_epoch=epoch.clone();
            window.on_mouse_event(move|e:&gpui::MouseDownEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left{return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let hit=down_hit.get().filter(|hit|hit.contains(point)&&measured.contains(point));
                let avatar_hit=overlay_hit.get().filter(|hit|!hit.expanded&&hit.contains(point)&&measured.contains(point));
                if hit.is_none()&&avatar_hit.is_none()&&!down.read_with(app,|this,_|this.quick_assistant.drag.is_some()).unwrap_or(false){return;}
                let blocked=!window.is_window_active()||app.has_active_drag()||crate::owned_dialog::active(window,app);
                let _=down.update(app,|this,cx|{
                    let retired=this.quick_assistant.drag.take().is_some();
                    let valid=!blocked&&!this.notifications.open&&this.quick_assistant_presentation(cx).visible()&&this.profiles.superseded_target().is_none()
                        &&this.root==down_root&&down_epoch.upgrade().is_some_and(|e|Arc::ptr_eq(&e,&this.library_open_epoch))
                        &&this.quick_assistant.viewport.get()==Some(measured);
                    if valid{
                        if this.quick_assistant.expanded&&this.quick_assistant.current(&this.root,&this.library_open_epoch){
                            if let (Some(hit),Some(owner))=(hit,this.quick_assistant.owner.as_ref()){
                                this.quick_assistant.drag=OverlayDrag::begin(owner.panel,measured,hit,point,this.quick_assistant.anchor);
                            }
                        }else if !this.quick_assistant.expanded{
                            if let Some(hit)=avatar_hit{
                                let panel=this.quick_assistant.owner.as_ref().map(|o|o.panel).unwrap_or(Uuid::nil());
                                this.quick_assistant.drag=OverlayDrag::begin_avatar(panel,measured,hit,point,this.quick_assistant.anchor);
                            }
                        }
                    }
                    let armed=this.quick_assistant.drag.is_some();
                    if armed{
                        // Retire a stale lower divider press from an earlier
                        // lost release; the fresh title press is sole owner.
                        this.desktop.split_drag=None;
                        if let Some(id)=this.comparison.divider_press_id(){this.comparison.finish_divider_press(id);}
                        window.prevent_default();cx.stop_propagation();
                    }
                    if retired||armed{cx.notify();}
                });
            });
            let motion=weak.clone();let move_root=root.clone();let move_epoch=epoch.clone();
            window.on_mouse_event(move|e:&gpui::MouseMoveEvent,phase,window,app|{
                if !phase.capture()||!motion.read_with(app,|this,_|this.quick_assistant.drag.is_some()).unwrap_or(false){return;}
                let blocked=!window.is_window_active()||app.has_active_drag()||crate::owned_dialog::active(window,app);
                let _=motion.update(app,|this,cx|{
                    let valid=!blocked&&!this.notifications.open&&this.quick_assistant_presentation(cx).visible()&&this.profiles.superseded_target().is_none()
                        &&this.root==move_root&&move_epoch.upgrade().is_some_and(|e|Arc::ptr_eq(&e,&this.library_open_epoch))
                        &&this.quick_assistant.drag.is_some_and(|d| d.avatar==!this.quick_assistant.expanded)
                        &&(!this.quick_assistant.expanded||this.quick_assistant.current(&this.root,&this.library_open_epoch));
                    if valid&&e.dragging(){
                        let panel=this.quick_assistant.owner.as_ref().map(|o|o.panel).unwrap_or(Uuid::nil());
                        let _=this.quick_assistant.move_drag(panel,[f32::from(e.position.x),f32::from(e.position.y)]);
                    }else{this.quick_assistant.cancel_drag();}
                    cx.stop_propagation();cx.notify();
                });
            });
            let up=weak.clone();let up_root=root.clone();let up_epoch=epoch.clone();
            window.on_mouse_event(move|e:&gpui::MouseUpEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left||!up.read_with(app,|this,_|this.quick_assistant.drag.is_some()).unwrap_or(false){return;}
                let blocked=!window.is_window_active()||app.has_active_drag()||crate::owned_dialog::active(window,app);
                let _=up.update(app,|this,cx|{
                    let valid=!blocked&&!this.notifications.open&&this.quick_assistant_presentation(cx).visible()&&this.profiles.superseded_target().is_none()
                        &&this.root==up_root&&up_epoch.upgrade().is_some_and(|e|Arc::ptr_eq(&e,&this.library_open_epoch))
                        &&this.quick_assistant.drag.is_some_and(|d| d.avatar==!this.quick_assistant.expanded)
                        &&(!this.quick_assistant.expanded||this.quick_assistant.current(&this.root,&this.library_open_epoch));
                    let mut click=false;
                    if valid{
                        let panel=this.quick_assistant.owner.as_ref().map(|o|o.panel).unwrap_or(Uuid::nil());
                        let point=[f32::from(e.position.x),f32::from(e.position.y)];
                        let _=this.quick_assistant.move_drag(panel,point);
                        click=this.quick_assistant.drag.is_some_and(|d|d.avatar&&!d.moved_far)
                            &&this.quick_assistant.contains_overlay(&this.root,&this.library_open_epoch,point);
                    }
                    this.quick_assistant.cancel_drag();
                    if click&&this.quick_assistant_reader_active(){this.quick_assistant.show(this.root.clone(),&this.library_open_epoch,window,cx);}window.prevent_default();cx.stop_propagation();cx.notify();
                });
            });
        }).absolute().top_0().left_0().size_full()
    }
    fn contains_overlay(&self,root:&std::path::Path,epoch:&Arc<()>,point:[f32;2])->bool{
        let panel=self.owner.as_ref().filter(|o|o.current(root,epoch)).map(|o|o.panel);
        let expanded=self.expanded&&self.current(root,epoch);
        self.presentation.visible()&&self.overlay_hit.get().is_some_and(|hit|hit.panel==panel&&hit.expanded==expanded&&hit.contains(point))
    }
    fn measure_overlay(&self,panel:Option<Uuid>,expanded:bool)->impl IntoElement{
        let hit=self.overlay_hit.clone();
        gpui::canvas(|_,_,_|(),move|bounds,(),window,_|{
            hit.set(OwnerRect::actual(bounds).zip(OwnerRect::actual(window.content_mask().bounds)).map(|(bounds,clip)|OverlayHit{panel,expanded,bounds,clip}));
        }).absolute().top_0().left_0().size_full()
    }
    pub(super) fn overlay(&self,root:&std::path::Path,epoch:&Arc<()>,presentation:QuickReaderPresentation,window:&Window,cx:&mut Context<Workbench>)->AnyElement{
        let fallback=window.viewport_size();
        let fw=(f32::from(fallback.width)-crate::library_split::NAV_RAIL).max(0.);
        let fh=(f32::from(fallback.height)-f32::from(crate::window_chrome::header_height())-30.).max(0.);
        let rect=OwnerRect{left:0.,top:0.,right:fw,bottom:fh};
        let measured=self.viewport.get().unwrap_or(OwnerViewport{bounds:rect,clip:rect});
        let size=measured.panel_size();let anchor=self.anchor.panel(measured);
        // During the one layout frame before a measured resize notification
        // the passive full-owner wrapper clips any old-size panel.
        let layer=|child:AnyElement|div().absolute().top_0().left_0().size_full().overflow_hidden().child(child).into_any_element();
        if self.expanded&&self.current(root,epoch){
            if let Some(panel)=self.panel.as_ref(){
                return layer(div().id("quick-assistant-overlay").absolute().bottom(px(anchor.bottom)).right(px(anchor.right))
                    .w(px(size.width)).h(px(size.height)).max_w(gpui::relative(1.)).max_h(gpui::relative(1.))
                    .overflow_hidden().rounded(px(14.)).shadow_lg().occlude()
                    .child(panel.clone()).child(self.measure_overlay(self.owner.as_ref().map(|o|o.panel),true)).into_any_element());
            }
        }
        // Only the actual reader may show the avatar. A fallback review
        // may render its exact existing expanded panel, never a new entry.
        if presentation!=QuickReaderPresentation::Reader{return div().into_any_element();}
        let retiring=self.retiring.is_some();
        let anchor=self.anchor.avatar(measured);
        let click_root=root.to_owned();let click_epoch=Arc::downgrade(epoch);
        layer(div().id("quick-assistant-avatar").absolute().right(px(anchor.right)).bottom(px(anchor.bottom))
            .size(px(measured.avatar_size())).rounded_full().shadow_lg().bg(rgb(ds::SURFACE)).border_1().border_color(rgb(ds::LINE))
            .occlude().tab_index(0).flex().items_center().justify_center().cursor_pointer()
            .hover(|d|d.bg(rgb(ds::HOVER))).focus(|d|d.border_color(rgb(ds::MUTED)))
            .child(ds::icon("quick-assistant",ds::INK,34.))
            .child(self.measure_overlay(self.owner.as_ref().filter(|o|o.current(root,epoch)).map(|o|o.panel),false))
            .when(retiring,|d|d.opacity(0.55))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text(if retiring{"quick-assistant.retiring"}else{"quick-assistant.open"})).build(window,cx))
            .on_click(cx.listener(move|this,event:&gpui::ClickEvent,window,cx|{
                // Mouse gestures are exclusively owned by the measured raw
                // avatar capture. Keyboard activation must still be in the
                // real, foreground reader, not a stale native fallback.
                if !matches!(event,gpui::ClickEvent::Keyboard(_))||!window.is_window_active()
                    ||crate::owned_dialog::active(window,cx)||this.notifications.open
                    ||this.root!=click_root||click_epoch.upgrade().is_none_or(|e|!Arc::ptr_eq(&e,&this.library_open_epoch))
                    ||this.profiles.superseded_target().is_some()||!this.quick_assistant_reader_active(){return;}
                this.quick_assistant.show(this.root.clone(),&this.library_open_epoch,window,cx);
            })).into_any_element())
    }
}

impl Workbench{
    /// Exactly the real document reader, including the existing comparison
    /// reading surface. An ordinary table/research/editor/media view is
    /// not a reading context, even if an old viewer object is retained.
    pub(super) fn quick_assistant_reader_active(&self)->bool{
        actual_reader_surface(self.mode==WorkbenchMode::Library,self.reader_in_center(),self.editable_text.active(),self.media.is_some(),
            self.comparison_open()||self.reader.is_some()||self.publication.is_some(),self.profiles.superseded_target().is_some())
    }
    pub(super) fn quick_assistant_presentation(&self,cx:&App)->QuickReaderPresentation{
        if self.profiles.superseded_target().is_some(){return QuickReaderPresentation::Hidden;}
        self.quick_assistant.presentation(self.quick_assistant_reader_active(),&self.root,&self.library_open_epoch,cx)
    }
    /// The private child owner must include this exact safety exception in
    /// its native-content predicate. It is an already-visible native review
    /// from an explicit owner action, not a global Quick Assistant entrance.
    pub(super) fn quick_assistant_requires_review_takeover(&self,cx:&App)->bool{
        self.quick_assistant_presentation(cx)==QuickReaderPresentation::OwnerReview
    }
    /// These two pre-existing raw divider captures are outside normal
    /// element hit testing. An overlaid panel/close/collapse click must not
    /// become a divider press in the library or comparison beneath it.
    pub(super) fn quick_assistant_blocks_divider(&self,point:[f32;2])->bool{
        !self.notifications.open&&self.profiles.superseded_target().is_none()
            &&self.quick_assistant.contains_overlay(&self.root,&self.library_open_epoch,point)
    }
}

struct QuickAssistantView{
    owner:gpui::WeakEntity<Workbench>,id:Uuid,draft:Entity<InputState>,title_hit:Rc<Cell<Option<TitleHit>>>,
    _draft_subscription:gpui::Subscription,scroll:ScrollHandle,
    port:Option<Box<dyn QuickAssistantUiPort>>,projection:Option<QuickAssistantSnapshot>,
    pending:Option<PendingAction>,automatic_profile_revision:Option<u64>,queued_first_send:Option<String>,clear_draft:Option<String>,notice:Option<&'static str>,retired:bool,read_fault:bool,last_archive:Option<QuickArchiveStamp>,expanded_review:Option<Uuid>,material_picker:bool,material_filter:Entity<InputState>,_filter_subscription:gpui::Subscription,excerpt_available:bool,
}
impl QuickAssistantView{
    fn new(owner:gpui::WeakEntity<Workbench>,id:Uuid,title_hit:Rc<Cell<Option<TitleHit>>>,window:&mut Window,cx:&mut Context<Self>)->Self{
        let draft=cx.new(|cx|InputState::new(window,cx).multi_line(true).rows(2).placeholder(i18n::text("quick-assistant.placeholder")));
        let sub=cx.subscribe(&draft,|_:&mut Self,_,event:&gpui_component::input::InputEvent,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change){cx.notify();}
        });
        let material_filter=cx.new(|cx|InputState::new(window,cx).placeholder(i18n::text("quick-assistant.material-filter")));
        let filter_subscription=cx.subscribe(&material_filter,|_:&mut Self,_,event:&gpui_component::input::InputEvent,cx|{if matches!(event,gpui_component::input::InputEvent::Change){cx.notify();}});
        Self{owner,id,draft,title_hit,_draft_subscription:sub,scroll:ScrollHandle::default(),port:None,projection:None,pending:None,automatic_profile_revision:None,queued_first_send:None,clear_draft:None,notice:None,retired:false,read_fault:false,last_archive:None,expanded_review:None,material_picker:false,material_filter,_filter_subscription:filter_subscription,excerpt_available:false}
    }
    fn attach(&mut self,port:Box<dyn QuickAssistantUiPort>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.port.is_none()&&!self.retired,"Assistant view already bound");
        self.port=Some(port);
        // This synchronous snapshot read is inside the Workbench creation
        // borrow. The first deferred poll drives guarded actions only after
        // the actual owner stamp was installed and the borrow returned.
        self.poll(window,cx,false);
        // Deferred first-send/profile selection uses the original physical
        // owner window, not whichever Workbench happens to be active later.
        let handle=window.window_handle();
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(std::time::Duration::from_millis(120)).await;
            let alive=handle.update(cx,|_,window,app|{
                weak.update(app,|this,cx|{if this.retired{return false;}this.poll(window,cx,true);true}).unwrap_or(false)
            }).unwrap_or(false);
            if !alive{break;}
        }).detach();
        Ok(())
    }
    fn poll(&mut self,window:&mut Window,cx:&mut Context<Self>,drive:bool){
        // Local in-memory selection availability is independent of provider
        // projection revisions. Notify only when it actually changes.
        let excerpt_available=self.projection.is_some()&&self.owner.read_with(cx,|owner,_|{
            owner.quick_assistant.owner.as_ref().is_some_and(|o|o.panel==self.id&&o.current(&owner.root,&owner.library_open_epoch))
                &&(owner.quick_managed_excerpt().is_some()||owner.quick_local_excerpt_possible())
        }).unwrap_or(false);
        if excerpt_available!=self.excerpt_available{self.excerpt_available=excerpt_available;cx.notify();}
        let Some(port)=self.port.as_mut()else{return;};
        let Ok(next)=port.snapshot()else{
            if !self.read_fault{
                self.read_fault=true;self.notice=Some("quick-assistant.unavailable");cx.notify();
            }
            return;
        };
        if !next.valid(self.id)||self.projection.as_ref().is_some_and(|old|next.revision<old.revision||(next.revision==old.revision&& &next!=old)){
            if !self.read_fault||self.notice!=Some("quick-assistant.stale"){
                self.read_fault=true;self.notice=Some("quick-assistant.stale");cx.notify();
            }
            return;
        }
        if self.projection.as_ref()==Some(&next){
            if self.read_fault{self.read_fault=false;self.notice=self.pending.as_ref().map(|_|"quick-assistant.awaiting-receipt");cx.notify();}
            // A prior attempt may have been suppressed before dispatch (for
            // example initial attachment before the owner stamp existed).
            // Recheck the exact foreground owner; never replay a dispatched
            // uncertain or pending request.
            if drive{self.drive_initial(window,cx);}
            return;
        }
        let recovered=self.read_fault;self.read_fault=false;
        if recovered&&self.pending.is_none(){self.notice=None;}
        if self.pending.as_ref().is_some_and(|p|next.ack.is_some_and(|a|a.request==p.request)){
            let pending=self.pending.take().unwrap();
            self.notice=match next.ack.unwrap().outcome{
                QuickAckOutcome::Accepted=>{self.clear_draft=pending.text;None},
                QuickAckOutcome::Rejected=>{self.queued_first_send=None;Some("quick-assistant.rejected")},
                QuickAckOutcome::Unconfirmed=>{self.queued_first_send=None;Some("quick-assistant.unconfirmed")},
            };
        }
        if next.archive!=self.last_archive&&next.archive.is_some(){
            self.last_archive=next.archive;
            let owner=self.owner.clone();
            cx.defer(move|app|{let _=owner.update(app,|this,cx|{
                if let Some(agent)=this.embedded_agent.as_ref(){crate::agent_ui::refresh_quick_assistant_history(agent,cx);}
            });});
        }
        let follow=self.projection.is_none()||f32::from(self.scroll.max_offset().height+self.scroll.offset().y)<=24.;
        if next.launch_review.as_ref().map(|r|r.id)!=self.expanded_review{self.expanded_review=None;}
        if !next.can_material{self.material_picker=false;}
        self.projection=Some(next);
        if drive{self.drive_initial(window,cx);}
        if follow{self.scroll.scroll_to_bottom();}
        cx.notify();
    }
    fn drive_initial(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.pending.is_some()||self.notice.is_some(){return;}
        let Some(s)=self.projection.as_ref()else{return;};
        if s.profiles.len()==1&&s.phase==QuickAssistantPhase::Idle{
            let profile=s.profiles[0].id;let revision=s.revision;
            if self.automatic_profile_revision!=Some(revision)
                &&self.act_inner(QuickAssistantAction::SelectProfile(profile),window,cx){
                // Never implicitly replay a dispatched profile choice when
                // a read fault later clears the visible notice.
                self.automatic_profile_revision=Some(revision);
            }
        }else if s.can_send&&s.materials.is_empty(){
            if let Some(queued)=self.queued_first_send.clone(){
                if self.draft.read(cx).value().as_ref()!=queued.as_str(){
                    self.queued_first_send=None;
                }else if self.act_inner(QuickAssistantAction::Send(queued),window,cx){
                    // Consume exactly once on dispatch. If unavailable
                    // before dispatch, keep only this original draft.
                    self.queued_first_send=None;
                }
            }
        }else if s.phase==QuickAssistantPhase::Closed||matches!(s.notice,Some(QuickHostNotice::NoProfiles|QuickHostNotice::Failed|QuickHostNotice::ReviewFailed|QuickHostNotice::ProfileChanged|QuickHostNotice::AuthenticationNeeded)){
            self.queued_first_send=None;
        }
    }
    fn retire(&mut self,reason:QuickAssistantRetire)->Result<()>{
        if self.retired{return Ok(());}
        if let Some(port)=self.port.as_mut(){port.retire(self.id,reason)?;}
        self.retired=true;self.projection=None;Ok(())
    }
    fn retirement_watch(&self)->Option<Arc<QuickWorkerRetirement>>{self.port.as_ref().map(|p|p.retirement_watch())}
    fn hide(&mut self,close:bool,cx:&mut Context<Self>){
        if close&&self.retire(QuickAssistantRetire::ExplicitClose).is_err(){
            self.notice=Some("quick-assistant.close-unconfirmed");cx.notify();return;
        }
        let owner=self.owner.clone();let id=self.id;let watch=if close{self.retirement_watch()}else{None};
        cx.defer(move|app|{let _=owner.update(app,|this,cx|{this.quick_assistant.close_view(id,close,watch,cx);cx.notify();});});
    }
    fn capture_quick_excerpt(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let selection=self.owner.update(cx,|owner,ocx|{
            if owner.quick_assistant.owner.as_ref().is_none_or(|o|o.panel!=self.id||!o.current(&owner.root,&owner.library_open_epoch)){return None;}
            if owner.editable_text.active(){owner.quick_capture_local_excerpt(window,ocx)}else{owner.quick_managed_excerpt()}
        }).ok().flatten();
        match selection{
            Some(selection)=>self.act(QuickAssistantAction::AddExcerpt(selection),window,cx),
            None=>{self.notice=Some("quick-assistant.material-select-excerpt");cx.notify();}
        }
    }
    fn owner_review_pending(&self)->bool{
        !self.retired&&self.projection.as_ref().is_some_and(|s|s.launch_review.is_some()||s.material_review.is_some())
    }
    fn act(&mut self,action:QuickAssistantAction,window:&mut Window,cx:&mut Context<Self>){
        let _=self.act_inner(action,window,cx);
    }
    fn act_inner(&mut self,action:QuickAssistantAction,window:&mut Window,cx:&mut Context<Self>)->bool{
        let Some(s)=self.projection.as_ref()else{return false;};
        if self.retired||self.read_fault||self.pending.is_some(){return false;}
        // Recheck actual reader/review presentation for every action,
        // including stale native clicks after the reader or child changed.
        // Use this view's own already-held review witness: do not re-borrow
        // its Entity through the Workbench while this callback owns it.
        let review=self.owner_review_pending();
        if !window.is_window_active()||crate::owned_dialog::active(window,cx)
            ||!self.owner.read_with(cx,|owner,_|{
                let current=owner.quick_assistant.current(&owner.root,&owner.library_open_epoch)
                    &&owner.quick_assistant.owner.as_ref().is_some_and(|o|o.panel==self.id);
                current&&!owner.notifications.open&&owner.profiles.superseded_target().is_none()
                    &&reader_presentation(owner.quick_assistant_reader_active(),current,owner.quick_assistant.expanded,review).allows(&action)
            }).unwrap_or(false){return false;}
        if matches!(&action,QuickAssistantAction::DenyLaunch(_)){self.queued_first_send=None;}
        let allowed=match &action{
            QuickAssistantAction::NewConversation=>s.can_new,
            QuickAssistantAction::SelectProfile(id)=>s.profiles.iter().any(|p|p.id==*id),
            QuickAssistantAction::ApproveLaunch(id)|QuickAssistantAction::DenyLaunch(id)=>s.launch_review.as_ref().is_some_and(|r|r.id==*id),
            QuickAssistantAction::Send(text)=>s.can_send&&s.materials.is_empty()&&!text.trim().is_empty(),QuickAssistantAction::Pause=>s.can_pause,
            QuickAssistantAction::AddLiterature{..}|QuickAssistantAction::AddExcerpt(_)=>s.can_material&&s.materials.len()<litshop_research::quick_assistant_materials::MAX_MATERIAL_ITEMS,
            QuickAssistantAction::RemoveMaterial(index)=>s.can_material&&*index<s.materials.len(),
            QuickAssistantAction::PrepareMaterial(text)=>s.can_material&&!s.materials.is_empty()&&!text.trim().is_empty(),
            QuickAssistantAction::ApproveMaterial(id)=>s.material_review.as_ref().is_some_and(|r|r.id==*id&&self.draft.read(cx).value().as_ref()==r.question.as_str()),
            QuickAssistantAction::DenyMaterial(id)=>s.material_review.as_ref().is_some_and(|r|r.id==*id),
        };
        if !allowed{return false;}
        let sent=match &action{
            QuickAssistantAction::Send(text)=>Some(text.clone()),
            QuickAssistantAction::ApproveMaterial(_)=>s.material_review.as_ref().map(|r|r.question.clone()),
            _=>None
        };
        let key=QuickAssistantViewKey{panel:self.id,revision:s.revision};
        let Some(port)=self.port.as_mut()else{return false;};
        let request=Uuid::new_v4();
        self.material_picker=false;
        self.notice=match port.request(key,request,action){
            QuickAssistantReceipt::Queued=>{self.pending=Some(PendingAction{request,text:sent});Some("quick-assistant.awaiting-receipt")},
            QuickAssistantReceipt::Rejected=>Some("quick-assistant.rejected"),
            QuickAssistantReceipt::Unconfirmed=>{self.pending=Some(PendingAction{request,text:sent});Some("quick-assistant.unconfirmed")},
        };
        cx.notify();
        true
    }
}
impl Drop for QuickAssistantView{
    fn drop(&mut self){let _=self.retire(QuickAssistantRetire::OwnerReleased);}
}
fn quick_material_chip(material:&litshop_research::quick_assistant_materials::QuickMaterialPreview)->String{
    use litshop_research::quick_assistant_materials::QuickMaterialPreview::*;
    match material{
        Literature{citation}=>display_untrusted(&citation.title,90),
        LiteratureExcerpt{excerpt,..}|SelectedTextExcerpt{excerpt}=>display_untrusted(excerpt,90),
    }
}
fn quick_review_overview(label:&'static str,value:&str)->Div{
    div().min_w_0().flex().items_center().gap_2().text_xs()
        .child(div().flex_shrink_0().text_color(rgb(ds::MUTED)).child(label))
        .child(div().min_w_0().flex_1().truncate().child(approval_visible(value)))
}
fn quick_review_value(value:&str)->Div{
    let lines=if value.is_empty(){vec![i18n::text("quick-assistant.review-empty").into()]}else{approval_chunks(value)};
    div().min_w_0().flex().flex_col().children(lines.into_iter().map(|line|div().min_w_0().text_xs().child(line)))
}
fn quick_review_field(label:impl Into<SharedString>,value:&str)->Div{
    div().min_w_0().flex().flex_col().gap_1()
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(label.into()))
        .child(quick_review_value(value))
}
fn quick_review_details(d:&QuickLaunchDetails)->impl IntoElement{
    let t=i18n::text;
    // Existing approval escaping/chunking preserves complete content and
    // distinguishes invisible characters without truncating an authority
    // suffix. Only this one opt-in scroller expands the technical evidence.
    div().id("quick-assistant-launch-details").min_w_0().max_h(px(154.)).overflow_y_scroll().flex().flex_col().gap_2()
        .child(quick_review_field(t("quick-assistant.review-configuration"),&d.configuration))
        .child(quick_review_field(t("quick-assistant.review-full-program"),&d.program_path))
        .child(quick_review_field(t("quick-assistant.review-digest"),&d.sha256))
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(t("quick-assistant.review-arguments")))
        .children(d.arguments.is_empty().then(||quick_review_value(t("quick-assistant.review-none"))))
        .children(d.arguments.iter().enumerate().map(|(i,v)|quick_review_field(format!("#{}",i+1),v)))
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(t("quick-assistant.review-auxiliary")))
        .children(d.auxiliary.is_empty().then(||quick_review_value(t("quick-assistant.review-none"))))
        .children(d.auxiliary.iter().map(|(path,digest)|div().flex().flex_col().gap_1().child(quick_review_value(path)).child(quick_review_field(t("quick-assistant.review-digest"),digest))))
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(t("quick-assistant.review-environment")))
        .children(d.environment_refs.is_empty().then(||quick_review_value(t("quick-assistant.review-none"))))
        .children(d.environment_refs.iter().map(|name|quick_review_value(name)))
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(t("quick-assistant.review-choices")))
        .children(d.choices.is_empty().then(||quick_review_value(t("quick-assistant.review-none"))))
        .children(d.choices.iter().map(|(id,value)|{
            let v=match value{QuickLaunchChoiceValue::Select(s)=>s.as_str(),QuickLaunchChoiceValue::Boolean(true)=>"true",QuickLaunchChoiceValue::Boolean(false)=>"false"};
            div().flex().flex_col().gap_1().child(quick_review_value(id)).child(quick_review_value(v))
        }))
        .child(quick_review_field(t("quick-assistant.review-route"),&d.route))
        .child(quick_review_field(t("quick-assistant.review-auth"),t(if d.persistent_auth{"quick-assistant.review-yes"}else{"quick-assistant.review-no"})))
}

impl Render for QuickAssistantView{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        // GPUI does not offer an in-window backdrop filter. Use a neutral
        // translucent gradient and soft outer shadow as frosted simulation;
        // do not capture/read any underlying document pixels.
        let dark=cx.theme().mode.is_dark();
        let frosted=gpui::linear_gradient(135.,
            gpui::linear_color_stop(gpui::rgba(if dark{0x2B2C30F4}else{0xFCFCFCF4}),0.),
            gpui::linear_color_stop(gpui::rgba(if dark{0x36373BF8}else{0xEEEEF0F8}),1.));
        if let Some(text)=self.clear_draft.take(){if self.draft.read(cx).value().as_ref()==text.as_str(){
            self.draft.update(cx,|d,cx|d.set_value("",window,cx));
        }}
        let s=self.projection.as_ref().filter(|_|!self.read_fault);
        let idle=self.pending.is_none()&&!self.retired;
        let can_new=idle&&s.is_some_and(|v|v.can_new);
        let can_pause=idle&&s.is_some_and(|v|v.can_pause);
        let editable=!self.retired&&!self.read_fault&&s.is_some_and(|v|v.material_review.is_none());
        let can_start=idle&&s.is_some_and(|v|v.can_new&&matches!(v.phase,QuickAssistantPhase::Idle|QuickAssistantPhase::Closed)&&v.profiles.is_empty());
        let can_send=idle&&s.is_some_and(|v|(v.can_send&&(v.materials.is_empty()||v.can_material))||can_start)&&!self.draft.read(cx).value().trim().is_empty();
        let responding=s.is_some_and(|v|matches!(v.phase,QuickAssistantPhase::Responding|QuickAssistantPhase::Closing));
        let can_material=idle&&s.is_some_and(|v|v.can_material);
        let can_add=can_material&&s.is_some_and(|v|v.materials.len()<litshop_research::quick_assistant_materials::MAX_MATERIAL_ITEMS);
        let can_excerpt=can_add&&self.excerpt_available;
        let material_choices=if can_add&&self.material_picker{
            let query=self.material_filter.read(cx).value().to_string();
            self.owner.read_with(cx,|owner,_|{
                if owner.quick_assistant.owner.as_ref().is_some_and(|o|o.panel==self.id&&o.current(&owner.root,&owner.library_open_epoch)){
                    owner.quick_literature_choices(&query)
                }else{vec![]}
            }).unwrap_or_default()
        }else{vec![]};
        let title_hit=self.title_hit.clone();let panel=self.id;
        let title_measure=gpui::canvas(|_,_,_|(),move|bounds,(),window,_|{
            let hit=OwnerRect::actual(bounds).zip(OwnerRect::actual(window.content_mask().bounds)).map(|(bounds,clip)|TitleHit{panel,bounds,clip});
            title_hit.set(hit);
        }).absolute().top_0().left_0().size_full();
        let header=div().h(px(36.)).flex_shrink_0().flex().items_center().gap_1().px_2()
            .child(div().id("quick-assistant-collapse").tab_index(0).cursor_pointer().rounded_full().p_1().hover(|d|d.bg(rgb(ds::HOVER)))
                .tooltip(|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text("quick-assistant.collapse")).build(window,cx))
                .child(ds::icon("quick-assistant",ds::INK,22.))
                .on_click(cx.listener(|this,_,_,cx|this.hide(false,cx))))
            .child(div().relative().min_w_0().h_full().flex_1().flex().items_center().cursor(gpui::CursorStyle::OpenHand)
                .child(div().min_w_0().truncate().text_sm().child(i18n::text("quick-assistant.title"))).child(title_measure))
            .child(ds::action("quick-assistant-close","close",i18n::action("quick-assistant.close"),false)
                .on_click(cx.listener(|this,_,_,cx|this.hide(true,cx))));
        let mut transcript=div().id("quick-assistant-transcript").flex_1().min_w_0().min_h_0().overflow_y_scroll().track_scroll(&self.scroll)
            .flex().flex_col().gap_2().px_2().py_2();
        if let Some(s)=s{
            transcript=transcript
                .children(s.history_truncated.then(||div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.history-truncated"))))
                .children(s.messages.iter().map(|m|crate::agent_ui::quick_assistant_text(window,m.human,&m.text)))
                .children((!s.active_response.is_empty()).then(||crate::agent_ui::quick_assistant_text(window,false,&s.active_response)))
                .children(s.live_incomplete.then(||div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.live-incomplete"))))
                .children(s.notice.map(|n|div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text(n.key()))))
                .children((s.notice==Some(QuickHostNotice::NoProfiles)).then(||Button::new("quick-assistant-settings").small().ghost()
                    .label(i18n::text("reader.settings.open")).on_click(cx.listener(|this,_,window,cx|{
                        let owner=this.owner.clone();let _=owner.update(cx,|owner,cx|{
                            if let Err(error)=owner.open_service_dialog(crate::desktop_ui::ServiceTab::Agent,window,cx){owner.report(Err(error),"");cx.notify();}
                        });
                    }))))
                .children(s.launch_review.as_ref().map(|review|{
                    let id=review.id;
                    div().min_w_0().flex().flex_col().gap_2().p_2().rounded(px(8.)).bg(rgb(ds::SURFACE))
                        .child(div().text_sm().child(i18n::text("quick-assistant.launch-review")))
                        .child(quick_review_overview(i18n::text("quick-assistant.review-configuration"),&review.details.configuration))
                        .child(quick_review_overview(i18n::text("quick-assistant.review-program"),&review.details.program_name))
                        .child(div().min_w_0().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.text-only-review")))
                        .child(Button::new("quick-assistant-review-details-toggle").small().ghost()
                            .label(i18n::compact(if self.expanded_review==Some(id){"quick-assistant.review-hide-details"}else{"quick-assistant.review-show-details"}))
                            .on_click(cx.listener(move|this,_,_,cx|{
                                if this.projection.as_ref().and_then(|s|s.launch_review.as_ref()).is_some_and(|r|r.id==id)&&!this.read_fault{
                                    this.expanded_review=if this.expanded_review==Some(id){None}else{Some(id)};cx.notify();
                                }
                            })))
                        .children((self.expanded_review==Some(id)).then(||quick_review_details(&review.details)))
                        .child(div().flex().justify_end().gap_2()
                            .child(Button::new("quick-assistant-launch-deny").small().ghost().disabled(!idle)
                                .label(i18n::compact("quick-assistant.launch-deny"))
                                .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::DenyLaunch(id),w,cx))))
                            .child(Button::new("quick-assistant-launch-approve").small().disabled(!idle)
                                .label(i18n::compact("quick-assistant.launch-approve"))
                                .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::ApproveLaunch(id),w,cx)))))
                }))
                .children(s.material_review.as_ref().map(|review|{
                    let id=review.id;
                    div().min_w_0().flex().flex_col().gap_2().p_2().rounded(px(8.)).bg(rgb(ds::SURFACE))
                        .child(div().text_sm().child(i18n::text("quick-assistant.material-review")))
                        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.material-review-limit")))
                        // This is the exact persisted approved presentation.
                        // Full wrapped value, not a title-only or raw JSON review.
                        .child(div().id("quick-assistant-material-review-text").max_h(px(156.)).overflow_y_scroll()
                            .min_w_0().flex().flex_col().children(review.visible.split('\n').map(|line|{
                                if line.is_empty(){div().h(px(8.))}else{quick_review_value(line)}
                            })))
                        .child(div().flex().justify_end().gap_2()
                            .child(Button::new("quick-assistant-material-deny").small().ghost().disabled(!idle)
                                .label(i18n::compact("quick-assistant.material-cancel"))
                                .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::DenyMaterial(id),w,cx))))
                            .child(Button::new("quick-assistant-material-approve").small().disabled(!idle)
                                .label(i18n::compact("quick-assistant.material-approve"))
                                .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::ApproveMaterial(id),w,cx)))))
                }))
                .children((can_add&&self.material_picker).then(||{
                    div().min_w_0().flex().flex_col().gap_1().p_2().rounded(px(8.)).bg(rgb(ds::SURFACE))
                        .child(div().flex().items_center().justify_between().child(div().text_sm().child(i18n::text("quick-assistant.material-picker")))
                            .child(Button::new("quick-assistant-material-picker-hide").small().ghost().child(ds::icon("close",ds::MUTED,14.))
                                .on_click(cx.listener(|this,_,_,cx|{this.material_picker=false;cx.notify();}))))
                        .child(Input::new(&self.material_filter))
                        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.material-picker-scope")))
                        .child(div().id("quick-assistant-material-picker-list").max_h(px(126.)).overflow_y_scroll().flex().flex_col()
                            .children(material_choices.is_empty().then(||div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.material-no-matches"))))
                            .children(material_choices.into_iter().enumerate().map(|(i,choice)|{
                                let unit=choice.unit;let revision=choice.revision;
                                div().id(("quick-assistant-material-choice",i)).min_w_0().flex().items_center().px_2().py_1().rounded_sm().cursor_pointer()
                                    .hover(|s|s.bg(rgb(ds::HOVER))).child(div().min_w_0().truncate().text_sm().child(choice.title))
                                    .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::AddLiterature{unit:unit.clone(),revision},w,cx)))
                            })))
                }));
        }else{
            transcript=transcript.child(div().flex_1().flex().items_center().justify_center().px_3()
                .child(div().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.unavailable"))));
        }
        let composer=div().flex_shrink_0().min_w_0().px_2().pb_2().flex().flex_col().gap_1()
            .children(self.notice.map(|key|div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text(key))))
            .children(s.filter(|v|!v.materials.is_empty()&&v.material_review.is_none()).map(|v|{
                div().id("quick-assistant-material-chips").max_h(px(74.)).overflow_y_scroll().min_w_0().flex().flex_wrap().gap_1()
                    .children(v.materials.iter().enumerate().map(|(index,material)|{
                        div().min_w_0().max_w(gpui::relative(1.)).rounded_sm().px_1().bg(rgb(ds::SELECTED)).flex().items_center().gap_1()
                            .child(div().min_w_0().truncate().text_xs().child(quick_material_chip(material)))
                            .child(Button::new(("quick-assistant-remove-material",index)).small().ghost().disabled(!can_material)
                                .tooltip(i18n::text("quick-assistant.material-remove")).child(ds::icon("close",ds::MUTED,12.))
                                .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::RemoveMaterial(index),w,cx))))
                    }))
            }))
            .child(div().min_w_0().child(Input::new(&self.draft).disabled(!editable).suffix(Button::new("quick-assistant-send-or-pause").small().ghost().disabled(if responding{!can_pause}else{!can_send})
                    .tooltip(i18n::text(if responding{"quick-assistant.pause"}else{"quick-assistant.send"}))
                    .child(ds::icon(if responding{"pause"}else{"send"},ds::INK,17.))
                    .on_click(cx.listener(move|this,_,window,cx|{
                        if responding{this.act(QuickAssistantAction::Pause,window,cx);}
                        else{let text=this.draft.read(cx).value().to_string();
                            if can_start{
                                // Latch the first message only after an
                                // exact reviewed NewConversation request was
                                // queued. A suppressed/rejected/uncertain
                                // owner action must not arm a future send.
                                this.queued_first_send=None;
                                if this.act_inner(QuickAssistantAction::NewConversation,window,cx)
                                    &&this.notice==Some("quick-assistant.awaiting-receipt"){
                                    this.queued_first_send=Some(text);
                                }
                            }else if this.projection.as_ref().is_some_and(|s|!s.materials.is_empty()){
                                this.act(QuickAssistantAction::PrepareMaterial(text),window,cx);
                            }else{this.act(QuickAssistantAction::Send(text),window,cx);}
                        }
                    })))))
            .child(div().h(px(30.)).min_w_0().flex().items_center().gap_1()
                .child(Button::new("quick-assistant-mention").small().ghost().disabled(!can_add)
                    .tooltip(i18n::text("quick-assistant.material-mention")).child(ds::icon("at-sign",ds::MUTED,16.))
                    .on_click(cx.listener(|this,_,_,cx|{this.material_picker=!this.material_picker;cx.notify();})))
                .child(Button::new("quick-assistant-add").small().ghost().disabled(!can_excerpt)
                    .tooltip(i18n::text("quick-assistant.material-select-excerpt")).child(ds::icon("add",ds::MUTED,16.))
                    .on_click(cx.listener(|this,_,w,cx|this.capture_quick_excerpt(w,cx))))
                .child(Button::new("quick-assistant-new").small().ghost().disabled(!can_new)
                    .tooltip(i18n::text("quick-assistant.new")).child(ds::icon("compose",ds::MUTED,16.))
                    .on_click(cx.listener(|this,_,window,cx|{this.queued_first_send=None;this.act(QuickAssistantAction::NewConversation,window,cx);})))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(ds::MUTED))
                    .children(s.and_then(|v|v.model_label.as_ref()).map(|title|display_untrusted(title,80))))
                .child(crate::agent_ui::quick_assistant_ring(s.and_then(|v|v.context_used),s.and_then(|v|v.context_size),cx)));
        div().size_full().min_w_0().min_h_0().rounded(px(14.)).overflow_hidden().border_1().border_color(rgb(ds::LINE))
            .bg(frosted).flex().flex_col().child(header).child(transcript).child(composer)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn reader_scope_hides_global_avatar_but_keeps_only_explicit_existing_owner_review_actionable(){
        use QuickReaderPresentation as P;
        assert!(actual_reader_surface(true,true,false,false,true,false));
        for wrong in [(false,true,false,false,true,false),(true,false,false,false,true,false),
            (true,true,true,false,true,false),(true,true,false,true,true,false),
            (true,true,false,false,false,false),(true,true,false,false,true,true)]{
            assert!(!actual_reader_surface(wrong.0,wrong.1,wrong.2,wrong.3,wrong.4,wrong.5));
        }
        assert_eq!(reader_presentation(true,false,false,false),P::Reader);
        assert_eq!(reader_presentation(false,true,true,false),P::Hidden);
        assert_eq!(reader_presentation(false,false,true,true),P::Hidden);
        assert_eq!(reader_presentation(false,true,false,true),P::Hidden);
        assert_eq!(reader_presentation(false,true,true,true),P::OwnerReview);
        let id=Uuid::new_v4();
        for action in [QuickAssistantAction::Send("owner".into()),QuickAssistantAction::Pause,QuickAssistantAction::NewConversation,
            QuickAssistantAction::SelectProfile(id),QuickAssistantAction::AddLiterature{unit:"fixture".into(),revision:1},
            QuickAssistantAction::PrepareMaterial("owner".into())]{
            assert!(!P::Hidden.allows(&action)&&!P::OwnerReview.allows(&action));
        }
        for action in [QuickAssistantAction::ApproveLaunch(id),QuickAssistantAction::DenyLaunch(id),
            QuickAssistantAction::ApproveMaterial(id),QuickAssistantAction::DenyMaterial(id)]{
            assert!(!P::Hidden.allows(&action)&&P::OwnerReview.allows(&action));
        }
    }
    #[test]fn reader_conceal_retires_geometry_only_preserving_same_expansion_and_owner_stamp(){
        // Pure UI state model; actual actor/review/reap remain covered by
        // the existing native port's controlled ACP fixtures.
        let mut ui=QuickAssistantUi::default();let epoch=Arc::new(());let panel=Uuid::new_v4();
        let root=PathBuf::from("fixture-reader-root");
        let rect=OwnerRect{left:0.,top:0.,right:800.,bottom:600.};
        let viewport=OwnerViewport{bounds:rect,clip:rect};
        let hit=TitleHit{panel,bounds:rect,clip:rect};
        ui.owner=Some(OwnerStamp{root:root.clone(),epoch:Arc::downgrade(&epoch),panel});ui.expanded=true;
        ui.anchor=OverlayAnchor{right:40.,bottom:32.};let anchor=ui.anchor;
        ui.reflect_presentation(QuickReaderPresentation::Reader);
        ui.viewport.set(Some(viewport));ui.title_hit.set(Some(hit));
        ui.overlay_hit.set(Some(OverlayHit{panel:Some(panel),expanded:true,bounds:rect,clip:rect}));
        ui.drag=OverlayDrag::begin(panel,viewport,hit,[200.,200.],anchor);
        assert!(ui.drag.is_some());
        ui.reflect_presentation(QuickReaderPresentation::Hidden);
        assert!(ui.expanded&&ui.anchor==anchor&&ui.drag.is_none()&&ui.viewport.get().is_none()
            &&ui.title_hit.get().is_none()&&ui.overlay_hit.get().is_none());
        assert_eq!(ui.owner.as_ref().unwrap().panel,panel);
        assert!(ui.owner.as_ref().unwrap().current(&root,&epoch));
        assert!(!ui.owner.as_ref().unwrap().current(&root,&Arc::new(())));
        ui.reflect_presentation(QuickReaderPresentation::Reader);
        assert!(ui.expanded&&ui.anchor==anchor&&ui.owner.as_ref().unwrap().panel==panel);
    }
    #[test]fn material_chip_distinguishes_bibliography_from_selected_excerpt(){
        use litshop_research::quick_assistant_materials::{QuickMaterialCitation,QuickMaterialPreview::*};
        let citation=QuickMaterialCitation{title:"Selected paper".into(),creators:vec![],date:None,publication:None,doi:None};
        let excerpt="Selected result 中文".to_owned();
        assert_eq!(quick_material_chip(&Literature{citation:citation.clone()}),"Selected paper");
        assert_eq!(quick_material_chip(&LiteratureExcerpt{citation,excerpt:excerpt.clone()}),excerpt);
        assert_eq!(quick_material_chip(&SelectedTextExcerpt{excerpt:excerpt.clone()}),excerpt);
    }
    #[test]fn typed_launch_review_retains_complete_evidence_and_rejects_oversize(){
        let mut d=QuickLaunchDetails{configuration:"Configured model".into(),program_name:"agent.exe".into(),
            program_path:r"C:\Program Files\agent.exe".into(),sha256:"a".repeat(64),arguments:vec!["a b".into(),"".into()],
            auxiliary:vec![("exact file".into(),"b".repeat(64))],environment_refs:vec!["API_KEY".into()],
            choices:vec![("bool".into(),QuickLaunchChoiceValue::Boolean(false))],route:"Direct".into(),persistent_auth:false};
        assert!(d.bounded());assert_eq!(approval_chunks(&d.program_path).concat(),approval_visible(&d.program_path));
        assert_eq!(d.arguments[1],"");d.arguments.push("x".repeat(32*1024));assert!(!d.bounded());
    }
    #[test]fn overlay_size_is_clamped_without_a_fixed_main_column(){
        for (w,h) in [(220.,260.),(380.,500.),(1240.,820.)]{
            let p=PanelSize::fit(w,h);assert!(p.width+2.*INSET<=w&&p.height+2.*INSET<=h);
            assert!(p.width<=MAX_WIDTH&&p.height<=MAX_HEIGHT);
        }
        assert_eq!(PanelSize::fit(f32::NAN,0.),PanelSize{width:0.,height:0.});
    }
    #[test]fn owner_binding_and_controls_do_not_transfer_between_views(){
        let epoch=Arc::new(());let id=Uuid::new_v4();
        let owner=OwnerStamp{root:PathBuf::from("library-one"),epoch:Arc::downgrade(&epoch),panel:id};
        assert!(owner.current(std::path::Path::new("library-one"),&epoch));
        assert!(!owner.current(std::path::Path::new("library-two"),&epoch));
        assert!(!owner.current(std::path::Path::new("library-one"),&Arc::new(())));
        let mut s=QuickAssistantSnapshot{panel:id,revision:1,phase:QuickAssistantPhase::Ready,messages:vec![],active_response:String::new(),
            model_label:None,context_used:None,context_size:None,can_edit:true,can_new:true,can_send:true,can_pause:false,
            profiles:vec![],launch_review:None,ack:None,archive:None,notice:None,history_truncated:false,live_incomplete:false,can_material:false,materials:vec![],material_review:None};
        assert!(s.valid(id));assert!(!s.valid(Uuid::new_v4()));s.phase=QuickAssistantPhase::Responding;assert!(!s.valid(id));
        s.can_edit=false;s.can_send=false;s.can_new=false;s.can_pause=true;assert!(s.valid(id));
        s.active_response="x".repeat(MAX_BYTES+1);assert!(!s.valid(id));
    }
}

#[cfg(test)]
mod overlay_drag_tests{
    use super::*;
    fn rect(left:f32,top:f32,width:f32,height:f32)->OwnerRect{OwnerRect{left,top,right:left+width,bottom:top+height}}
    fn viewport(w:f32,h:f32)->OwnerViewport{let bounds=rect(60.,81.,w,h);OwnerViewport{bounds,clip:bounds}}
    fn actual_panel_bounds(view:OwnerViewport,anchor:OverlayAnchor,size:PanelSize)->OwnerRect{
        rect(view.bounds.right-anchor.right-size.width,view.bounds.bottom-anchor.bottom-size.height,size.width,size.height)
    }
    fn within(view:OwnerViewport,b:OwnerRect)->bool{b.left>=view.bounds.left&&b.top>=view.bounds.top&&b.right<=view.bounds.right&&b.bottom<=view.bounds.bottom}
    #[test]
    fn real_title_hit_only_owns_one_panel_drag_and_release_clamps() {
        let v=viewport(900.,700.);let id=Uuid::new_v4();let p=actual_panel_bounds(v,OverlayAnchor::default().panel(v),v.panel_size());
        // The measured central title region excludes both button siblings.
        let hit=TitleHit{panel:id,bounds:rect(p.left+42.,p.top,280.,36.),clip:p};
        assert!(OverlayDrag::begin(id,v,hit,[p.left+18.,p.top+17.],OverlayAnchor::default()).is_none());
        assert!(OverlayDrag::begin(id,v,hit,[p.right-18.,p.top+17.],OverlayAnchor::default()).is_none());
        let overlay=OverlayHit{panel:Some(id),expanded:true,bounds:p,clip:v.clip};
        assert!(overlay.contains([p.left+18.,p.top+17.]));assert!(overlay.contains([p.right-18.,p.top+17.]));
        assert!(!overlay.contains([p.left-1.,p.top+17.]));
        assert!(OverlayDrag::begin(Uuid::new_v4(),v,hit,[p.left+60.,p.top+17.],OverlayAnchor::default()).is_none());
        let start=[p.left+60.,p.top+17.];
        let drag=OverlayDrag::begin(id,v,hit,start,OverlayAnchor::default()).unwrap();
        let moved=drag.moved(id,v,[start[0]-123.,start[1]-58.]).unwrap();
        assert_eq!(moved,OverlayAnchor{right:INSET+123.,bottom:INSET+58.});
        for point in [[-5000.,-5000.],[5000.,5000.],[start[0]+20.,-9000.],[f32::NAN,0.]]{
            if let Some(anchor)=drag.moved(id,v,point){assert!(within(v,actual_panel_bounds(v,anchor,v.panel_size())));}
            else{assert!(point[0].is_nan());}
        }
        assert!(drag.moved(Uuid::new_v4(),v,start).is_none());
        assert!(drag.moved(id,viewport(500.,420.),start).is_none());
        let mut clipped=hit;clipped.clip=rect(p.left+100.,p.top,40.,36.);
        assert!(OverlayDrag::begin(id,v,clipped,start,OverlayAnchor::default()).is_none());
    }
    #[test]
    fn folded_avatar_can_reach_upper_left_and_click_is_not_drag(){
        let v=viewport(900.,700.);let side=v.avatar_size();
        let start=OverlayAnchor::default().avatar(v);
        let b=actual_panel_bounds(v,start,PanelSize{width:side,height:side});
        let point=[b.left+side/2.,b.top+side/2.];
        let hit=OverlayHit{panel:None,expanded:false,bounds:b,clip:v.clip};
        let drag=OverlayDrag::begin_avatar(Uuid::nil(),v,hit,point,start).unwrap();
        assert!(!drag.crosses_threshold([point[0]+1.,point[1]+1.]));
        assert!(drag.crosses_threshold([point[0]-150.,point[1]-120.]));
        let target=drag.moved(Uuid::nil(),v,[-900.,-800.]).unwrap();
        let moved=actual_panel_bounds(v,target,PanelSize{width:side,height:side});
        assert!((moved.left-v.bounds.left-INSET).abs()<0.01&&(moved.top-v.bounds.top-INSET).abs()<0.01);
        assert!(target.right>target.panel(v).right&&target.bottom>target.panel(v).bottom);
    }
    #[test]
    fn folded_avatar_keeps_panel_corner_and_resize_does_not_escape_owner(){
        let v=viewport(900.,700.);let anchor=OverlayAnchor{right:168.,bottom:74.};
        let panel=actual_panel_bounds(v,anchor.panel(v),v.panel_size());
        let avatar=actual_panel_bounds(v,anchor.avatar(v),PanelSize{width:v.avatar_size(),height:v.avatar_size()});
        assert_eq!((avatar.right,avatar.bottom),(panel.right,panel.bottom));
        assert_eq!(anchor.avatar(v).panel(v),anchor.panel(v)); // same corner after fold/reopen
        let clipped=OwnerViewport{bounds:v.bounds,clip:rect(v.bounds.left+35.,v.bounds.top+65.,800.,550.)};
        let actual=actual_panel_bounds(clipped,anchor.panel(clipped),clipped.panel_size());
        assert!(actual.left>=clipped.clip.left&&actual.top>=clipped.clip.top&&actual.right<=clipped.clip.right&&actual.bottom<=clipped.clip.bottom);
        for (w,h) in [(500.,400.),(220.,260.),(80.,75.),(31.,25.),(1.,1.)]{
            let v=viewport(w,h);let s=v.avatar_size();
            assert!(within(v,actual_panel_bounds(v,anchor.panel(v),v.panel_size())));
            assert!(within(v,actual_panel_bounds(v,anchor.avatar(v),PanelSize{width:s,height:s})));
        }
    }
}
