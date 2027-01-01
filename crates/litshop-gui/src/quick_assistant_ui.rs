//! Owner-local quick assistant overlay. This module renders only an admitted
//! host projection. Opening the avatar never starts an Agent, creates a
//! conversation, reads a file, or grants a tool. The bridge is attached by
//! the actual reviewed assistant-session owner, not by the UI itself.
use super::*;
use crate::{design_system as ds,i18n};
use gpui::{AnyElement,ScrollHandle};
use gpui_component::{ActiveTheme,Disableable,Sizable};
use gpui_component::button::{Button,ButtonVariants};
use std::sync::{Arc,Weak};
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
pub(super) enum QuickAssistantPhase{Idle,AwaitingReview,Ready,Responding,Closing,Closed}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickAssistantMessage{pub human:bool,pub text:String}
/// All IDs are host-local binding witnesses; no model/provider or user
/// supplied text can choose them. Revisions must advance on changed data.
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct QuickAssistantSnapshot{
    pub panel:Uuid,pub revision:u64,pub phase:QuickAssistantPhase,
    pub messages:Vec<QuickAssistantMessage>,pub active_response:String,
    pub model_label:Option<String>,pub context_used:Option<u64>,pub context_size:Option<u64>,
    pub can_edit:bool,pub can_new:bool,pub can_send:bool,pub can_pause:bool,
}
impl QuickAssistantSnapshot{
    fn valid(&self,panel:Uuid)->bool{
        self.panel==panel&&self.revision>0&&self.messages.len()<=MAX_MESSAGES
            &&self.messages.iter().try_fold(self.active_response.len(),|n,m|n.checked_add(m.text.len())).is_some_and(|n|n<=MAX_BYTES)
            &&self.model_label.as_ref().is_none_or(|v|v.len()<=1024)
            &&(!self.can_send||self.can_edit&&self.phase==QuickAssistantPhase::Ready)
            &&(!self.can_pause||self.phase==QuickAssistantPhase::Responding)
            &&(!self.can_new||matches!(self.phase,QuickAssistantPhase::Idle|QuickAssistantPhase::Ready|QuickAssistantPhase::Closed))
            &&(!self.can_edit||matches!(self.phase,QuickAssistantPhase::Idle|QuickAssistantPhase::Ready))
            &&(self.active_response.is_empty()||matches!(self.phase,QuickAssistantPhase::Responding|QuickAssistantPhase::Closing))
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct QuickAssistantViewKey{pub panel:Uuid,pub revision:u64}
pub(super) enum QuickAssistantAction{NewConversation,Send(String),Pause}
/// Accepted is an actual host admission receipt, not provider completion.
/// ReviewRequired and Unconfirmed both preserve the local draft and do not
/// automatically replay. The actual owner publishes a fresh projection.
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAssistantReceipt{Accepted,ReviewRequired,Rejected,Unconfirmed}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum QuickAssistantRetire{ExplicitClose,OwnerChanged,OwnerReleased}
/// Native view-only port. Implementations must use the actual reviewed
/// session owner and exact view/actor revision. Snapshot is a bounded
/// nonblocking observation, never a model call. On retirement the owner
/// must keep the real actor/lease until joined and the archive verified;
/// dropping the view is not a successful cleanup receipt.
pub(super) trait QuickAssistantUiPort{
    fn snapshot(&mut self)->Result<QuickAssistantSnapshot>;
    fn request(&mut self,view:QuickAssistantViewKey,action:QuickAssistantAction,window:&mut Window,app:&mut App)->QuickAssistantReceipt;
    fn retire(&mut self,panel:Uuid,reason:QuickAssistantRetire)->Result<()>;
}

struct OwnerStamp{root:PathBuf,epoch:Weak<()>,panel:Uuid}
impl OwnerStamp{
    fn current(&self,root:&std::path::Path,epoch:&Arc<()>)->bool{
        self.root==root&&self.epoch.upgrade().is_some_and(|e|Arc::ptr_eq(&e,epoch))
    }
}
#[derive(Default)]
pub(super) struct QuickAssistantUi{
    owner:Option<OwnerStamp>,panel:Option<Entity<QuickAssistantView>>,expanded:bool,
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
        if let Some(panel)=self.panel.take(){panel.update(cx,|view,_|{let _=view.retire(QuickAssistantRetire::OwnerChanged);});}
        self.owner=None;self.expanded=false;
    }
    fn show(&mut self,root:PathBuf,epoch:&Arc<()>,window:&mut Window,cx:&mut Context<Workbench>){
        if self.current(&root,epoch){self.expanded=true;cx.notify();return;}
        self.reconcile(&root,epoch,cx);
        let id=Uuid::new_v4();let weak=cx.weak_entity();
        self.panel=Some(cx.new(|cx|QuickAssistantView::new(weak,id,window,cx)));
        self.owner=Some(OwnerStamp{root,epoch:Arc::downgrade(epoch),panel:id});
        self.expanded=true;cx.notify();
    }
    fn close_view(&mut self,id:Uuid,closed:bool){
        if self.owner.as_ref().is_none_or(|s|s.panel!=id){return;}
        self.expanded=false;
        if closed{self.owner=None;self.panel=None;}
    }
    /// Called only by the real native bridge for an explicitly selected
    /// assistant panel. No production fallback port is constructed here.
    pub(super) fn attach(&mut self,id:Uuid,root:&std::path::Path,epoch:&Arc<()>,port:Box<dyn QuickAssistantUiPort>,cx:&mut Context<Workbench>)->Result<()>{
        anyhow::ensure!(self.current(root,epoch)&&self.owner.as_ref().is_some_and(|s|s.panel==id),"Assistant owner changed");
        self.panel.as_ref().unwrap().update(cx,|view,cx|view.attach(port,cx))
    }
    pub(super) fn visible_panel_id(&self)->Option<Uuid>{self.owner.as_ref().filter(|_|self.expanded).map(|s|s.panel)}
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
        div().id("quick-assistant-avatar").absolute().right(px(INSET)).bottom(px(INSET))
            .size(px(54.)).rounded_full().shadow_lg().bg(rgb(ds::SURFACE)).border_1().border_color(rgb(ds::LINE))
            .occlude().tab_index(0).flex().items_center().justify_center().cursor_pointer()
            .hover(|d|d.bg(rgb(ds::HOVER))).focus(|d|d.border_color(rgb(ds::MUTED)))
            .child(ds::icon("quick-assistant",ds::INK,34.))
            .tooltip(|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text("quick-assistant.open")).build(window,cx))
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
    pending:Option<u64>,notice:Option<&'static str>,retired:bool,read_fault:bool,
}
impl QuickAssistantView{
    fn new(owner:gpui::WeakEntity<Workbench>,id:Uuid,window:&mut Window,cx:&mut Context<Self>)->Self{
        let draft=cx.new(|cx|InputState::new(window,cx).multi_line(true).rows(3).placeholder(i18n::text("quick-assistant.placeholder")));
        let sub=cx.subscribe(&draft,|_:&mut Self,_,event:&gpui_component::input::InputEvent,cx|{
            if matches!(event,gpui_component::input::InputEvent::Change){cx.notify();}
        });
        Self{owner,id,draft,_draft_subscription:sub,scroll:ScrollHandle::default(),port:None,projection:None,pending:None,notice:None,retired:false,read_fault:false}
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
            if self.read_fault{self.read_fault=false;self.notice=self.pending.map(|_|"quick-assistant.awaiting-receipt");cx.notify();}
            return;
        }
        self.read_fault=false;
        if self.pending.is_some_and(|rev|next.revision>rev){self.pending=None;self.notice=None;}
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
    fn hide(&mut self,close:bool,cx:&mut Context<Self>){
        if close&&self.retire(QuickAssistantRetire::ExplicitClose).is_err(){
            self.notice=Some("quick-assistant.close-unconfirmed");cx.notify();return;
        }
        let owner=self.owner.clone();let id=self.id;
        cx.defer(move|app|{let _=owner.update(app,|this,cx|{this.quick_assistant.close_view(id,close);cx.notify();});});
    }
    fn act(&mut self,action:QuickAssistantAction,window:&mut Window,cx:&mut Context<Self>){
        let Some(s)=self.projection.as_ref()else{return;};
        if self.retired||self.read_fault||self.pending.is_some(){return;}
        let allowed=match &action{QuickAssistantAction::NewConversation=>s.can_new,QuickAssistantAction::Send(text)=>s.can_send&&!text.trim().is_empty(),QuickAssistantAction::Pause=>s.can_pause};
        if !allowed{return;}
        let sent=match &action{QuickAssistantAction::Send(text)=>Some(text.clone()),_=>None};
        let key=QuickAssistantViewKey{panel:self.id,revision:s.revision};
        let Some(port)=self.port.as_mut()else{return;};
        let receipt=port.request(key,action,window,cx);
        self.notice=match receipt{
            QuickAssistantReceipt::Accepted=>{
                self.pending=Some(key.revision);
                if sent.as_deref().is_some_and(|text|self.draft.read(cx).value().as_ref()==text){
                    self.draft.update(cx,|d,cx|d.set_value("",window,cx));
                }
                Some("quick-assistant.awaiting-receipt")
            },
            QuickAssistantReceipt::ReviewRequired=>{self.pending=Some(key.revision);Some("quick-assistant.review")},
            QuickAssistantReceipt::Rejected=>Some("quick-assistant.rejected"),
            QuickAssistantReceipt::Unconfirmed=>{self.pending=Some(key.revision);Some("quick-assistant.unconfirmed")},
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
        let s=self.projection.as_ref().filter(|_|!self.read_fault);
        let idle=self.pending.is_none()&&!self.retired;
        let can_new=idle&&s.is_some_and(|v|v.can_new);
        let can_pause=idle&&s.is_some_and(|v|v.can_pause);
        let editable=idle&&s.is_some_and(|v|v.can_edit);
        let can_send=idle&&s.is_some_and(|v|v.can_send)&&!self.draft.read(cx).value().trim().is_empty();
        let header=div().h(px(36.)).flex_shrink_0().flex().items_center().gap_1().px_2()
            .child(div().id("quick-assistant-collapse").tab_index(0).cursor_pointer().rounded_full().p_1().hover(|d|d.bg(rgb(ds::HOVER)))
                .tooltip(|window,cx|gpui_component::tooltip::Tooltip::new(i18n::text("quick-assistant.collapse")).build(window,cx))
                .child(ds::icon("quick-assistant",ds::INK,22.))
                .on_click(cx.listener(|this,_,_,cx|this.hide(false,cx))))
            .child(div().min_w_0().flex_1().truncate().text_sm().child(i18n::text("quick-assistant.title")))
            .child(Button::new("quick-assistant-new").small().ghost().disabled(!can_new)
                .tooltip(i18n::text("quick-assistant.new")).child(ds::icon("compose",ds::MUTED,16.))
                .on_click(cx.listener(|this,_,window,cx|this.act(QuickAssistantAction::NewConversation,window,cx))))
            .child(ds::action("quick-assistant-close","close",i18n::action("quick-assistant.close"),false)
                .on_click(cx.listener(|this,_,_,cx|this.hide(true,cx))));
        let mut transcript=div().id("quick-assistant-transcript").flex_1().min_w_0().min_h_0().overflow_y_scroll().track_scroll(&self.scroll)
            .flex().flex_col().gap_2().px_2().py_2();
        if let Some(s)=s{
            transcript=transcript.children(s.messages.iter().map(|m|crate::agent_ui::quick_assistant_text(window,m.human,&m.text)))
                .children((!s.active_response.is_empty()).then(||crate::agent_ui::quick_assistant_text(window,false,&s.active_response)));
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
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(ds::MUTED))
                    .children(s.and_then(|v|v.model_label.as_ref()).map(|title|display_untrusted(title,80))))
                .child(crate::agent_ui::quick_assistant_ring(s.and_then(|v|v.context_used),s.and_then(|v|v.context_size),cx))
                .child(Button::new("quick-assistant-pause").small().ghost().disabled(!can_pause)
                    .tooltip(i18n::text("quick-assistant.pause")).child(ds::icon("pause",ds::MUTED,16.))
                    .on_click(cx.listener(|this,_,window,cx|this.act(QuickAssistantAction::Pause,window,cx))))
                .child(Button::new("quick-assistant-send").small().ghost().disabled(!can_send)
                    .tooltip(i18n::text("quick-assistant.send")).child(ds::icon("send",ds::INK,17.))
                    .on_click(cx.listener(|this,_,window,cx|{
                        let text=this.draft.read(cx).value().to_string();this.act(QuickAssistantAction::Send(text),window,cx);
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
            model_label:None,context_used:None,context_size:None,can_edit:true,can_new:true,can_send:true,can_pause:false};
        assert!(s.valid(id));assert!(!s.valid(Uuid::new_v4()));s.phase=QuickAssistantPhase::Responding;assert!(!s.valid(id));
        s.can_edit=false;s.can_send=false;s.can_new=false;s.can_pause=true;assert!(s.valid(id));
        s.active_response="x".repeat(MAX_BYTES+1);assert!(!s.valid(id));
    }
}
