//! Owner-local quick assistant overlay. This module renders only an admitted
//! host projection. Opening the avatar never starts an Agent, creates a
//! conversation, reads a file, or grants a tool. The bridge is attached by
//! the actual reviewed assistant-session owner, not by the UI itself.
use super::*;
use crate::{design_system as ds,i18n};
use gpui::{AnyElement,ScrollHandle};
use gpui_component::{ActiveTheme,Disableable,Sizable};
use gpui_component::button::{Button,ButtonVariants};
use std::sync::{Arc,Weak,atomic::{AtomicBool,Ordering}};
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
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAssistantPhase{Idle,AwaitingReview,Opening,Ready,Responding,Closing,Closed}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickAssistantMessage{pub human:bool,pub text:String}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickProfileChoice{pub id:Uuid,pub label:String}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickLaunchProjection{pub id:Uuid,pub details:String}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct QuickArchiveStamp{pub chat:Uuid,pub revision:u64}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAckOutcome{Accepted,Rejected,Unconfirmed}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct QuickAck{pub request:Uuid,pub outcome:QuickAckOutcome}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickHostNotice{ChooseProfile,NoProfiles,ProfileChanged,ReviewFailed,Opening,AuthenticationNeeded,Failed,ArchiveUncertain,CleanupPending,Stopped,Withheld,Pausing}
impl QuickHostNotice{
    fn key(self)->&'static str{match self{
        Self::ChooseProfile=>"quick-assistant.choose-profile",Self::NoProfiles=>"quick-assistant.no-profiles",
        Self::ProfileChanged=>"quick-assistant.profile-changed",Self::ReviewFailed=>"quick-assistant.review-failed",Self::Opening=>"quick-assistant.opening",
        Self::AuthenticationNeeded=>"quick-assistant.authentication",Self::Failed=>"quick-assistant.failed",
        Self::ArchiveUncertain=>"quick-assistant.archive-uncertain",Self::CleanupPending=>"quick-assistant.cleanup-pending",
        Self::Stopped=>"quick-assistant.stopped",Self::Withheld=>"quick-assistant.withheld",Self::Pausing=>"quick-assistant.pausing",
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
}
impl QuickAssistantSnapshot{
    fn valid(&self,panel:Uuid)->bool{
        self.panel==panel&&self.revision>0&&self.messages.len()<=MAX_MESSAGES
            &&self.messages.iter().try_fold(self.active_response.len(),|n,m|n.checked_add(m.text.len())).is_some_and(|n|n<=MAX_BYTES)
            &&self.model_label.as_ref().is_none_or(|v|v.len()<=1024)
            &&self.context_size.is_none_or(|n|n>0)
            &&self.profiles.len()<=64&&self.profiles.iter().all(|p|p.label.len()<=1024)
            &&self.profiles.iter().map(|p|p.id).collect::<std::collections::BTreeSet<_>>().len()==self.profiles.len()
            &&(self.profiles.is_empty()||self.phase==QuickAssistantPhase::Idle)
            &&self.launch_review.as_ref().is_none_or(|r|r.details.len()<=32*1024&&self.phase==QuickAssistantPhase::AwaitingReview)
            &&self.archive.is_none_or(|v|v.revision>0)
            &&(!self.can_send||self.can_edit&&self.phase==QuickAssistantPhase::Ready)
            &&(!self.can_pause||self.phase==QuickAssistantPhase::Responding)
            &&(!self.can_new||matches!(self.phase,QuickAssistantPhase::Idle|QuickAssistantPhase::Ready|QuickAssistantPhase::Closed))
            &&(!self.can_edit||matches!(self.phase,QuickAssistantPhase::Idle|QuickAssistantPhase::Ready))
            &&(self.active_response.is_empty()||matches!(self.phase,QuickAssistantPhase::Responding|QuickAssistantPhase::Closing))
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct QuickAssistantViewKey{pub panel:Uuid,pub revision:u64}
pub(super) enum QuickAssistantAction{NewConversation,SelectProfile(Uuid),ApproveLaunch(Uuid),DenyLaunch(Uuid),Send(String),Pause}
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

struct OwnerStamp{root:PathBuf,epoch:Weak<()>,panel:Uuid}
impl OwnerStamp{
    fn current(&self,root:&std::path::Path,epoch:&Arc<()>)->bool{
        self.root==root&&self.epoch.upgrade().is_some_and(|e|Arc::ptr_eq(&e,epoch))
    }
}
#[derive(Default)]
pub(super) struct QuickAssistantUi{
    owner:Option<OwnerStamp>,panel:Option<Entity<QuickAssistantView>>,expanded:bool,retiring:Option<Arc<QuickWorkerRetirement>>,
}
impl QuickAssistantUi{
    fn current(&self,root:&std::path::Path,epoch:&Arc<()>)->bool{
        self.owner.as_ref().is_some_and(|s|s.current(root,epoch))&&self.panel.is_some()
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
        self.owner=None;self.expanded=false;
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
        let panel=cx.new(|cx|QuickAssistantView::new(weak,id,window,cx));
        // Initial avatar click starts only the local owner/registry worker.
        // It neither creates a chat nor contacts a provider.
        match crate::quick_assistant_bridge_ui::NativeQuickAssistantPort::spawn(id,guard){
            Ok(port)=>{let _=panel.update(cx,|view,cx|view.attach(Box::new(port),cx));}
            Err(_)=>{}
        }
        self.panel=Some(panel);
        self.owner=Some(OwnerStamp{root,epoch:Arc::downgrade(epoch),panel:id});
        self.expanded=true;cx.notify();
    }
    fn close_view(&mut self,id:Uuid,closed:bool,watch:Option<Arc<QuickWorkerRetirement>>,cx:&mut Context<Workbench>){
        if self.owner.as_ref().is_none_or(|s|s.panel!=id){return;}
        self.expanded=false;
        if closed{self.owner=None;self.panel=None;if let Some(watch)=watch{self.monitor(watch,cx);}}
    }
    pub(super) fn overlay(&self,root:&std::path::Path,epoch:&Arc<()>,window:&Window,cx:&mut Context<Workbench>)->AnyElement{
        let viewport=window.viewport_size();
        let size=PanelSize::fit((f32::from(viewport.width)-crate::library_split::NAV_RAIL).max(0.),
            (f32::from(viewport.height)-f32::from(crate::window_chrome::header_height())-30.).max(0.));
        if self.expanded&&self.current(root,epoch){
            if let Some(panel)=self.panel.as_ref(){
                return div().id("quick-assistant-overlay").absolute().bottom(px(INSET)).right(px(INSET))
                    .w(px(size.width)).h(px(size.height)).max_w(gpui::relative(0.96)).max_h(gpui::relative(0.96))
                    .overflow_hidden().rounded(px(14.)).shadow_lg().occlude()
                    .child(panel.clone()).into_any_element();
            }
        }
        let retiring=self.retiring.is_some();
        div().id("quick-assistant-avatar").absolute().right(px(INSET)).bottom(px(INSET))
            .size(px(54.)).rounded_full().shadow_lg().bg(rgb(ds::SURFACE)).border_1().border_color(rgb(ds::LINE))
            .occlude().tab_index(0).flex().items_center().justify_center().cursor_pointer()
            .hover(|d|d.bg(rgb(ds::HOVER))).focus(|d|d.border_color(rgb(ds::MUTED)))
            .child(ds::icon("quick-assistant",ds::INK,34.))
            .when(retiring,|d|d.opacity(0.55))
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text(if retiring{"quick-assistant.retiring"}else{"quick-assistant.open"})).build(window,cx))
            .on_click(cx.listener(|this,_,window,cx|{
                if this.profiles.superseded_target().is_some(){return;}
                this.quick_assistant.show(this.root.clone(),&this.library_open_epoch,window,cx);
            })).into_any_element()
    }
}

struct QuickAssistantView{
    owner:gpui::WeakEntity<Workbench>,id:Uuid,draft:Entity<InputState>,
    _draft_subscription:gpui::Subscription,scroll:ScrollHandle,
    port:Option<Box<dyn QuickAssistantUiPort>>,projection:Option<QuickAssistantSnapshot>,
    pending:Option<PendingAction>,clear_draft:Option<String>,notice:Option<&'static str>,retired:bool,read_fault:bool,last_archive:Option<QuickArchiveStamp>,
}
impl QuickAssistantView{
    fn new(owner:gpui::WeakEntity<Workbench>,id:Uuid,window:&mut Window,cx:&mut Context<Self>)->Self{
        let draft=cx.new(|cx|InputState::new(window,cx).multi_line(true).rows(2).placeholder(i18n::text("quick-assistant.placeholder")));
        let sub=cx.subscribe(&draft,|_:&mut Self,_,event:&gpui_component::input::InputEvent,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change){cx.notify();}
        });
        Self{owner,id,draft,_draft_subscription:sub,scroll:ScrollHandle::default(),port:None,projection:None,pending:None,clear_draft:None,notice:None,retired:false,read_fault:false,last_archive:None}
    }
    fn attach(&mut self,port:Box<dyn QuickAssistantUiPort>,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.port.is_none()&&!self.retired,"Assistant view already bound");
        self.port=Some(port);self.poll(cx);
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(std::time::Duration::from_millis(120)).await;
            if !weak.update(cx,|this,cx|{if this.retired{return false;}this.poll(cx);true}).unwrap_or(false){break;}
        }).detach();
        Ok(())
    }
    fn poll(&mut self,cx:&mut Context<Self>){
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
            return;
        }
        let recovered=self.read_fault;self.read_fault=false;
        if recovered&&self.pending.is_none(){self.notice=None;}
        if self.pending.as_ref().is_some_and(|p|next.ack.is_some_and(|a|a.request==p.request)){
            let pending=self.pending.take().unwrap();
            self.notice=match next.ack.unwrap().outcome{
                QuickAckOutcome::Accepted=>{self.clear_draft=pending.text;None},
                QuickAckOutcome::Rejected=>Some("quick-assistant.rejected"),
                QuickAckOutcome::Unconfirmed=>Some("quick-assistant.unconfirmed"),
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
        self.projection=Some(next);
        if follow{self.scroll.scroll_to_bottom();}
        cx.notify();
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
    fn act(&mut self,action:QuickAssistantAction,_window:&mut Window,cx:&mut Context<Self>){
        let Some(s)=self.projection.as_ref()else{return;};
        if self.retired||self.read_fault||self.pending.is_some(){return;}
        let allowed=match &action{
            QuickAssistantAction::NewConversation=>s.can_new,
            QuickAssistantAction::SelectProfile(id)=>s.profiles.iter().any(|p|p.id==*id),
            QuickAssistantAction::ApproveLaunch(id)|QuickAssistantAction::DenyLaunch(id)=>s.launch_review.as_ref().is_some_and(|r|r.id==*id),
            QuickAssistantAction::Send(text)=>s.can_send&&!text.trim().is_empty(),QuickAssistantAction::Pause=>s.can_pause,
        };
        if !allowed{return;}
        let sent=match &action{QuickAssistantAction::Send(text)=>Some(text.clone()),_=>None};
        let key=QuickAssistantViewKey{panel:self.id,revision:s.revision};
        let Some(port)=self.port.as_mut()else{return;};
        let request=Uuid::new_v4();
        self.notice=match port.request(key,request,action){
            QuickAssistantReceipt::Queued=>{self.pending=Some(PendingAction{request,text:sent});Some("quick-assistant.awaiting-receipt")},
            QuickAssistantReceipt::Rejected=>Some("quick-assistant.rejected"),
            QuickAssistantReceipt::Unconfirmed=>{self.pending=Some(PendingAction{request,text:sent});Some("quick-assistant.unconfirmed")},
        };
        cx.notify();
    }
}
impl Drop for QuickAssistantView{
    fn drop(&mut self){let _=self.retire(QuickAssistantRetire::OwnerReleased);}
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
        let editable=idle&&s.is_some_and(|v|v.can_edit);
        let can_send=idle&&s.is_some_and(|v|v.can_send)&&!self.draft.read(cx).value().trim().is_empty();
        let responding=s.is_some_and(|v|matches!(v.phase,QuickAssistantPhase::Responding|QuickAssistantPhase::Closing));
        let header=div().h(px(36.)).flex_shrink_0().flex().items_center().gap_1().px_2()
            .child(div().id("quick-assistant-collapse").tab_index(0).cursor_pointer().rounded_full().p_1().hover(|d|d.bg(rgb(ds::HOVER)))
                .tooltip(|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text("quick-assistant.collapse")).build(window,cx))
                .child(ds::icon("quick-assistant",ds::INK,22.))
                .on_click(cx.listener(|this,_,_,cx|this.hide(false,cx))))
            .child(div().min_w_0().flex_1().truncate().text_sm().child(i18n::text("quick-assistant.title")))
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
                .children(s.profiles.iter().map(|profile|{
                    let id=profile.id;
                    Button::new(gpui::SharedString::from(format!("quick-assistant-profile-{id}"))).small().ghost().disabled(!idle).label(profile.label.clone())
                        .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::SelectProfile(id),w,cx)))
                }))
                .children(s.launch_review.as_ref().map(|review|{
                    let id=review.id;
                    div().min_w_0().flex().flex_col().gap_2().p_2().rounded(px(8.)).bg(rgb(ds::SURFACE))
                        .child(div().text_sm().child(i18n::text("quick-assistant.launch-review")))
                        .child(div().min_w_0().text_xs().child(review.details.clone()))
                        .child(div().flex().justify_end().gap_2()
                            .child(Button::new("quick-assistant-launch-deny").small().ghost().disabled(!idle)
                                .label(i18n::compact("quick-assistant.launch-deny"))
                                .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::DenyLaunch(id),w,cx))))
                            .child(Button::new("quick-assistant-launch-approve").small().disabled(!idle)
                                .label(i18n::compact("quick-assistant.launch-approve"))
                                .on_click(cx.listener(move|this,_,w,cx|this.act(QuickAssistantAction::ApproveLaunch(id),w,cx)))))
                }));
        }else{
            transcript=transcript.child(div().flex_1().flex().items_center().justify_center().px_3()
                .child(div().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("quick-assistant.unavailable"))));
        }
        let material=|id,icon|Button::new(id).small().ghost().disabled(true)
            .tooltip(i18n::text("quick-assistant.material-unavailable")).child(ds::icon(icon,ds::MUTED,16.));
        let composer=div().flex_shrink_0().min_w_0().px_2().pb_2().flex().flex_col().gap_1()
            .children(self.notice.map(|key|div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text(key))))
            .child(div().min_w_0().child(Input::new(&self.draft).disabled(!editable)))
            .child(div().h(px(30.)).min_w_0().flex().items_center().gap_1()
                .child(material("quick-assistant-mention","at-sign"))
                .child(material("quick-assistant-add","add"))
                .child(Button::new("quick-assistant-new").small().ghost().disabled(!can_new)
                    .tooltip(i18n::text("quick-assistant.new")).child(ds::icon("compose",ds::MUTED,16.))
                    .on_click(cx.listener(|this,_,window,cx|this.act(QuickAssistantAction::NewConversation,window,cx))))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(ds::MUTED))
                    .children(s.and_then(|v|v.model_label.as_ref()).map(|title|display_untrusted(title,80))))
                .child(crate::agent_ui::quick_assistant_ring(s.and_then(|v|v.context_used),s.and_then(|v|v.context_size),cx))
                .child(Button::new("quick-assistant-send-or-pause").small().ghost().disabled(if responding{!can_pause}else{!can_send})
                    .tooltip(i18n::text(if responding{"quick-assistant.pause"}else{"quick-assistant.send"}))
                    .child(ds::icon(if responding{"pause"}else{"send"},ds::INK,17.))
                    .on_click(cx.listener(move|this,_,window,cx|{
                        if responding{this.act(QuickAssistantAction::Pause,window,cx);}
                        else{let text=this.draft.read(cx).value().to_string();this.act(QuickAssistantAction::Send(text),window,cx);}
                    }))));
        div().size_full().min_w_0().min_h_0().rounded(px(14.)).overflow_hidden().border_1().border_color(rgb(ds::LINE))
            .bg(frosted).flex().flex_col().child(header).child(transcript).child(composer)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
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
            profiles:vec![],launch_review:None,ack:None,archive:None,notice:None,history_truncated:false,live_incomplete:false};
        assert!(s.valid(id));assert!(!s.valid(Uuid::new_v4()));s.phase=QuickAssistantPhase::Responding;assert!(!s.valid(id));
        s.can_edit=false;s.can_send=false;s.can_new=false;s.can_pause=true;assert!(s.valid(id));
        s.active_response="x".repeat(MAX_BYTES+1);assert!(!s.valid(id));
    }
}
