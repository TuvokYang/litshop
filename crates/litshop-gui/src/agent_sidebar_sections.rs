//! Presentation-only vertical split for the real Research and Chats trees.
//! Use the same measured/clipped raw capture and minimum-body geometry as
//! the native library: a gesture never selects a task or authorizes a call.
use super::*;
use crate::desktop_ui::library_section_layout::{Layout,HANDLE};
use std::path::Path;
use std::sync::Arc;

struct SectionDrag{
    root:PathBuf,embedded:bool,floating:bool,epoch:Option<Arc<()>>,
    open:[bool;2],layout:Layout,bounds:[f32;4],initial_y:f32,
}
pub(super) struct SectionResize{
    weights:[f32;2],drag:Option<SectionDrag>,
}
impl Default for SectionResize{
    fn default()->Self{Self{weights:[0.5,0.5],drag:None}}
}
impl SectionResize{
    pub(super) fn cancel(&mut self)->bool{self.drag.take().is_some()}
}
fn same_epoch(a:Option<&Arc<()>>,b:Option<&Arc<()>>)->bool{
    match (a,b){(None,None)=>true,(Some(a),Some(b))=>Arc::ptr_eq(a,b),_=>false}
}
fn same_bounds(a:[f32;4],b:[f32;4])->bool{
    a.into_iter().zip(b).all(|(a,b)|a.is_finite()&&b.is_finite()&&(a-b).abs()<=1.)
}
/// Standalone AgentWindow has its own native window. Embedded research
/// instead proves the same actual Workbench, library epoch and active child,
/// and never captures a press through the floating assistant or inbox.
fn surface_epoch(embedded:bool,outer:Option<&gpui::WeakEntity<crate::Workbench>>,agent:&gpui::WeakEntity<AgentWindow>,root:&Path,point:[f32;2],window:&Window,app:&App)->Option<Option<Arc<()>>>{
    if !window.is_window_active()||app.has_active_drag()||crate::owned_dialog::active(window,app)||crate::file_picker::active(window){return None;}
    if !embedded{return Some(None);}
    let id=agent.upgrade()?.entity_id();
    outer?.read_with(app,|owner,_|{
        (owner.mode==crate::WorkbenchMode::Chat&&owner.root==root
            &&owner.embedded_agent.as_ref().is_some_and(|a|a.entity_id()==id)
            &&!owner.notifications.open&&owner.profiles.superseded_target().is_none()
            &&!owner.quick_assistant_blocks_divider(point)).then(||owner.library_open_epoch.clone())
    }).ok().flatten().map(Some)
}
impl AgentWindow{
    fn sidebar_section_open(&self)->[bool;2]{[!self.research_section_collapsed,!self.chats_section_collapsed]}
    fn sidebar_section_interactive(&self)->bool{
        !self.sidebar_collapsed&&!self.config_open&&!self.project_navigation_blocked()
            &&!self.scheduler_ui.navigation_blocked()&&self.sidebar_section_open()==[true,true]
    }
    fn sidebar_section_motion(&mut self,point:[f32;2],bounds:[f32;4],epoch:Option<&Arc<()>>)->bool{
        let Some(press)=self.sidebar_section_resize.drag.as_ref()else{return false;};
        if press.root!=self.library_root||press.embedded!=self.embedded||press.floating!=self.floating
            ||press.open!=self.sidebar_section_open()||!self.sidebar_section_interactive()
            ||!same_bounds(press.bounds,bounds)||!same_epoch(press.epoch.as_ref(),epoch){
            self.sidebar_section_resize.cancel();return false;
        }
        if let Some(weights)=press.layout.resized(0,point[1]-press.initial_y){
            self.sidebar_section_resize.weights=[weights[0],weights[1]];true
        }else{self.sidebar_section_resize.cancel();false}
    }
    fn sidebar_section_capture(&self,cx:&mut Context<Self>)->impl IntoElement{
        let weak=cx.weak_entity();let root=self.library_root.clone();
        let outer=self.project_ui.rules_notice_owner();let embedded=self.embedded;let floating=self.floating;
        let open=self.sidebar_section_open();let weights=self.sidebar_section_resize.weights;
        let pressed=self.sidebar_section_resize.drag.is_some();
        gpui::canvas(|_,_,_|(),move|bounds,(),window,_|{
            if pressed{window.set_window_cursor_style(gpui::CursorStyle::ResizeUpDown);}
            let rect=|b:gpui::Bounds<gpui::Pixels>|[f32::from(b.left()),f32::from(b.top()),f32::from(b.right()),f32::from(b.bottom())];
            let bounds=rect(bounds);let clip=rect(window.content_mask().bounds);
            let layout=Layout::research(open,weights,bounds[3]-bounds[1]);
            let down=weak.clone();let down_outer=outer.clone();let down_root=root.clone();
            window.on_mouse_event(move|e:&gpui::MouseDownEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left{return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let hit=layout.free>0.&&layout.hit(bounds,clip,point)==Some(0);
                if !hit&&!down.read_with(app,|this,_|this.sidebar_section_resize.drag.is_some()).unwrap_or(false){return;}
                let epoch=hit.then(||surface_epoch(embedded,down_outer.as_ref(),&down,&down_root,point,window,app)).flatten();
                let _=down.update(app,|this,cx|{
                    let retired=this.sidebar_section_resize.cancel();let mut armed=false;
                    if let Some(epoch)=epoch{
                        if this.library_root==down_root&&this.embedded==embedded&&this.floating==floating
                            &&this.sidebar_section_interactive()&&this.sidebar_section_open()==open
                            &&this.sidebar_section_resize.weights==weights{
                            this.sidebar_section_resize.drag=Some(SectionDrag{root:down_root.clone(),embedded,floating,epoch,open,layout,bounds,initial_y:point[1]});
                            armed=true;
                        }
                    }
                    if armed{window.prevent_default();cx.stop_propagation();}
                    if armed||retired{cx.notify();}
                });
            });
            let motion=weak.clone();let motion_outer=outer.clone();let motion_root=root.clone();
            window.on_mouse_event(move|e:&gpui::MouseMoveEvent,phase,window,app|{
                if !phase.capture()||!motion.read_with(app,|this,_|this.sidebar_section_resize.drag.is_some()).unwrap_or(false){return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let epoch=surface_epoch(embedded,motion_outer.as_ref(),&motion,&motion_root,point,window,app);
                let _=motion.update(app,|this,cx|{
                    if let Some(epoch)=epoch.filter(|_|e.dragging()){
                        this.sidebar_section_motion(point,bounds,epoch.as_ref());
                    }else{this.sidebar_section_resize.cancel();}
                    cx.stop_propagation();cx.notify();
                });
            });
            let up=weak.clone();let up_outer=outer.clone();let up_root=root.clone();
            window.on_mouse_event(move|e:&gpui::MouseUpEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left||!up.read_with(app,|this,_|this.sidebar_section_resize.drag.is_some()).unwrap_or(false){return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let epoch=surface_epoch(embedded,up_outer.as_ref(),&up,&up_root,point,window,app);
                let _=up.update(app,|this,cx|{
                    if let Some(epoch)=epoch{this.sidebar_section_motion(point,bounds,epoch.as_ref());}
                    this.sidebar_section_resize.cancel();cx.stop_propagation();cx.notify();
                });
            });
        }).absolute().top_0().left_0().size_full()
    }
    pub(super) fn render_sidebar_sections(&self,project_visible:bool,navigation_enabled:bool,cx:&mut Context<Self>)->impl IntoElement{
        let open=self.sidebar_section_open();
        let layout=Layout::research(open,self.sidebar_section_resize.weights,0.);
        let research=div().min_w_0().h_full().flex().flex_col().overflow_hidden()
          .child(study_project_ui::research_sidebar_heading()
              .child(ds::section_title("agent-research-section",i18n::action("workspace.research"),open[0],false)
                .font_family(RESEARCH_SIDEBAR_FONT).font_weight(gpui::FontWeight::NORMAL)
                .on_click(cx.listener(|this,_,_,cx|{this.sidebar_section_resize.cancel();this.research_section_collapsed=!this.research_section_collapsed;cx.notify();})))
              .child(self.render_research_create_menu(navigation_enabled,cx))
              .children((!project_visible).then(||ds::chat_action("agent-sidebar-collapse","sidebar",i18n::action("agent.collapse-sidebar"),true)
                .size(px(study_project_ui::RESEARCH_HEADER_HEIGHT))
                .on_click(cx.listener(|this,_,_,cx|{this.sidebar_section_resize.cancel();this.sidebar_collapsed=true;cx.notify();})))))
          .children(open[0].then(||div().id("agent-research-tree").flex_1().min_h_0().overflow_y_scroll().flex().flex_col()
            .child(self.render_project_sidebar(cx))));
        let chats=div().min_w_0().h_full().flex().flex_col().overflow_hidden()
          .child(study_project_ui::research_sidebar_heading()
            .child(ds::section_title("agent-chats-section",i18n::action("agent.chats"),open[1],false)
                .font_family(RESEARCH_SIDEBAR_FONT).font_weight(gpui::FontWeight::NORMAL)
                .on_click(cx.listener(|this,_,_,cx|{this.sidebar_section_resize.cancel();this.chats_section_collapsed=!this.chats_section_collapsed;cx.notify();})))
            .child(ds::chat_action("agent-independent-new","add",i18n::action("agent.independent.new"),navigation_enabled)
                .size(px(study_project_ui::RESEARCH_HEADER_HEIGHT))
                .on_click(cx.listener(|this,_,window,cx|{let r=this.new_independent_conversation(window,cx);this.report(r,cx);}))))
          .children(open[1].then(||div().id("agent-independent-tree").flex_1().min_h_0().overflow_y_scroll().flex().flex_col()
            .child(self.render_conversation_rows(None,cx)).child(self.render_independent_history(cx))));
        let width=(if self.floating{142.}else{228.})-1.; // existing sidebar's right border
        let mut stack=crate::desktop_ui::measured_width(div().relative(),width).min_h(px(layout.minimum)).flex_1().flex_shrink_0()
            .flex().flex_col().child(self.sidebar_section_capture(cx));
        for (i,content) in [research,chats].into_iter().enumerate(){
            let mut panel=crate::desktop_ui::measured_width(div(),width).min_h(px(layout.basis(i))).flex_basis(px(layout.basis(i))).flex_shrink_0()
                .flex().flex_col().overflow_hidden().child(content);
            panel.style().flex_grow=Some(layout.grow(i));
            stack=stack.child(panel);
            if layout.handles[i].is_some(){
                let id="agent-sidebar-section-divider";
                stack=stack.child(div().id(id).group(id).h(px(HANDLE)).w_full().flex_shrink_0().flex().items_center()
                    .cursor(gpui::CursorStyle::ResizeUpDown).block_mouse_except_scroll()
                    .child(div().w_full().h(px(1.)).bg(rgb(ds::LINE)).group_hover(id,|s|s.bg(rgb(ds::MUTED)))));
            }
        }
        crate::desktop_ui::measured_width(div().id("agent-sidebar-section-scroll"),width).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().child(stack)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn section_press_rejects_stale_window_epoch_and_changed_measured_bounds(){
        let epoch=Arc::new(());let cloned=epoch.clone();let replacement=Arc::new(());
        assert!(same_epoch(Some(&epoch),Some(&cloned)));assert!(!same_epoch(Some(&epoch),Some(&replacement)));
        assert!(!same_epoch(None,Some(&epoch)));assert!(same_epoch(None,None));
        assert!(same_bounds([0.,0.,228.,500.],[0.,0.5,228.,500.]));
        assert!(!same_bounds([0.,0.,228.,500.],[0.,3.,228.,500.]));
        assert!(!same_bounds([0.,0.,228.,500.],[0.,0.,228.,503.]));
        assert!(!same_bounds([0.,0.,228.,500.],[0.,0.,f32::NAN,500.]));
        let mut state=SectionResize::default();state.weights=[0.7,0.3];
        assert!(!state.cancel());assert_eq!(state.weights,[0.7,0.3]);
    }
}
