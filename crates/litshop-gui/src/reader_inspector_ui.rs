//! Native reader-only inspector split. Layout preferences are local; the
//! original inspectors and saved Reader Assistant records stay authoritative.
use super::*;
use crate::{desktop_ui::Inspector, design_system as ds};
use std::sync::Arc;

const SEAM: f32 = 8.;
const MIN_RATIO: f32 = 0.22;
const MAX_RATIO: f32 = 0.78;

#[path="reader_inspector_rail.rs"]
mod rail;
use rail::{LowerTab,RailAction,RailTool};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct InspectorScope {
    root: PathBuf,
    unit: String,
    location: String,
    revision: u64,
}
#[derive(Clone)]
struct Press {
    scope: InspectorScope,
    library_epoch: Arc<()>,
    bounds: [f32;4],
    start_y: f32,
    ratio: f32,
}
pub(super) struct ReaderInspectorState {
    top_open: bool,
    bottom_open: bool,
    ratio: f32,
    upper: Inspector,
    lower: LowerTab,
    press: Option<Press>,
    last_request: Option<Inspector>,
    last_section:bool,
}
impl Default for ReaderInspectorState {
    fn default()->Self {
        Self {top_open:true,bottom_open:true,ratio:0.48,upper:Inspector::Info,lower:LowerTab::Summary,press:None,last_request:None,last_section:true}
    }
}
impl ReaderInspectorState {
    pub(super) fn cancel_press(&mut self){self.press=None;}
    pub(super) fn reveal_history(&mut self){
        self.lower=LowerTab::History;
        self.open_section(false);
    }
    fn both(&self)->bool{self.top_open&&self.bottom_open}
    fn any(&self)->bool{self.top_open||self.bottom_open}
    pub(super) fn ensure_section_open(&mut self){
        if !self.any(){self.open_section(self.last_section);}
    }
    fn open_section(&mut self,upper:bool){
        self.press=None;self.last_section=upper;
        if upper{self.top_open=true;}else{self.bottom_open=true;}
    }
    fn toggle(&mut self,upper:bool){
        self.press=None;self.last_section=upper;
        if upper{self.top_open=!self.top_open;}else{self.bottom_open=!self.bottom_open;}
    }
}

fn ratio_after_drag(initial:f32,start_y:f32,y:f32,height:f32)->Option<f32>{
    if !initial.is_finite()||!start_y.is_finite()||!y.is_finite()||!height.is_finite()||height<2.*SEAM{return None;}
    Some((initial+(y-start_y)/height).clamp(MIN_RATIO,MAX_RATIO))
}
fn seam_hit(bounds:[f32;4],clip:[f32;4],ratio:f32,point:[f32;2])->bool{
    let height=bounds[3]-bounds[1];
    // The existing outer vertical divider owns the first horizontal 8px;
    // leave it an exclusive hit band at the crossing.
    if height<2.*SEAM||!ratio.is_finite()||point[0]<bounds[0]+SEAM{return false;}
    let transpose=|b:[f32;4]|[b[1],b[0],b[3],b[2]];
    crate::reader_comparison::pointer_hits_horizontal_band(transpose(bounds),transpose(clip),height*ratio-SEAM/2.,SEAM,[point[1],point[0]])
}
fn tab(id:impl Into<gpui::ElementId>,label:&'static str,selected:bool)->gpui::Stateful<Div>{
    div().id(id).tab_index(0).min_w_0().flex_shrink_0().px_2().h(px(28.)).flex().items_center().text_xs().whitespace_nowrap()
        .rounded_sm().cursor_pointer().bg(rgb(if selected{ds::SELECTED}else{ds::SIDEBAR})).hover(|s|s.bg(rgb(ds::HOVER))).child(label)
}

impl Workbench {
    /// Do not attach the retained ordinary reader/assistant to a comparison
    /// or management view. Require the actually open location and selected
    /// manifest together, not a library table single-click.
    pub(super) fn reader_inspector_scope(&self)->Option<InspectorScope>{
        if !self.reader_in_center()||self.comparison_open()||self.editable_text.active(){return None;}
        let location=self.current_location()?;
        let item=self.item.as_ref().filter(|m|!m.deleted&&m.id==location.unit&&self.selected.as_deref()==Some(m.id.as_str()))?;
        if !item.attachments.iter().any(|a|a.id==location.attachment&&a.version==location.version){return None;}
        Some(InspectorScope{root:self.root.clone(),unit:item.id.clone(),location:location.key(),revision:item.revision})
    }
    fn reader_inspector_upper(&self)->Inspector{
        if self.desktop.inspector==Inspector::Notes{self.reader_inspector.upper}else{self.desktop.inspector}
    }
    fn reader_inspector_lower(&self)->LowerTab{
        if self.reader_assistant.history_visible&&self.reader_assistant_current_source().is_some(){LowerTab::History}
        else if self.desktop.inspector==Inspector::Notes||self.reader_inspector.lower==LowerTab::Notes{LowerTab::Notes}
        else if self.reader_inspector.lower==LowerTab::History&&self.reader_assistant_current_source().is_none(){LowerTab::History}
        else{LowerTab::Summary}
    }
    pub(super) fn reconcile_reader_inspector(&mut self,cx:&mut Context<Self>){
        let scope=self.reader_inspector_scope();
        let visible=self.library_pane_visibility().right;
        if self.reader_inspector.press.as_ref().is_some_and(|p|!visible||scope.as_ref()!=Some(&p.scope)||!Arc::ptr_eq(&self.library_open_epoch,&p.library_epoch)){
            self.reader_inspector.press=None;
        }
        if scope.is_none(){self.reader_inspector.last_request=None;self.reader_assistant.hide_summary_if_visible();return;}
        let requested=self.desktop.inspector;
        if self.reader_inspector.last_request!=Some(requested)||(visible&&!self.reader_inspector.any()){
            self.reader_inspector.last_request=Some(requested);
            if requested==Inspector::Notes{
                self.reader_inspector.open_section(false);
                self.reader_inspector.lower=LowerTab::Notes;
            }else{
                self.reader_inspector.open_section(true);
                self.reader_inspector.upper=requested;
            }
        }
        if visible&&self.reader_inspector.bottom_open&&self.reader_inspector_lower()==LowerTab::Summary{
            self.ensure_reader_assistant_summary(cx);
        }else{self.reader_assistant.hide_summary_if_visible();}
    }
    pub(super) fn reveal_reader_assistant_summary(&mut self,cx:&mut Context<Self>){
        self.choose_reader_inspector_lower(LowerTab::Summary,cx);
        self.ensure_reader_assistant_summary(cx);
    }
    fn choose_reader_inspector_lower(&mut self,choice:LowerTab,cx:&mut Context<Self>){
        if self.reader_inspector_scope().is_none(){return;}
        let upper=self.reader_inspector_upper();
        self.reader_inspector.upper=upper;
        self.reader_inspector.lower=choice;
        self.reader_inspector.open_section(false);
        self.desktop.inspector=if choice==LowerTab::Notes{Inspector::Notes}else{upper};
        self.reader_inspector.last_request=Some(self.desktop.inspector);
        if choice==LowerTab::History {
            if self.reader_assistant_current_source().is_some()&&!self.reader_assistant.history_visible {
                self.toggle_reader_assistant_history(cx);
            }
        }else{self.reader_assistant.hide_history();}
        cx.notify();
    }

    /// The original direct shortcuts select their own section. Selecting an
    /// already-visible shortcut closes only that section; the other keeps its
    /// tab and ratio. The activity shortcut retains summary/history behavior.
    fn use_reader_rail(&mut self,tool:RailTool,cx:&mut Context<Self>){
        if self.reader_inspector_scope().is_none(){return;}
        let action=rail::action(tool,self.library_pane_visibility().right,
            self.reader_inspector.top_open,self.reader_inspector.bottom_open,
            self.reader_inspector_upper(),self.reader_inspector_lower(),self.reader_inspector.lower);
        match action{
            RailAction::Collapse{upper}=>{
                self.reader_inspector.toggle(upper);
                if !self.reader_inspector.any(){self.set_inspector_visibility(false);}
                else if !upper{self.reader_assistant.hide_history();}
            },
            RailAction::OpenUpper(kind)=>{
                self.reader_inspector.upper=kind;
                self.reader_inspector.open_section(true);
                if self.desktop.inspector!=Inspector::Notes{
                    self.desktop.inspector=kind;
                    self.reader_inspector.last_request=Some(kind);
                }
                self.set_inspector_visibility(true);
            },
            RailAction::OpenLower(kind)=>{
                self.reader_inspector.open_section(false);
                self.set_inspector_visibility(true);
                self.choose_reader_inspector_lower(kind,cx);
            },
        }
        cx.notify();
    }
    pub(super) fn reader_inspector_rail(&self,cx:&mut Context<Self>)->Div{
        let visible=self.library_pane_visibility().right;
        let upper=self.reader_inspector_upper();
        let lower=self.reader_inspector_lower();
        div().w(px(crate::library_split::INSPECTOR_RAIL)).flex_shrink_0().h_full().bg(rgb(ds::SIDEBAR))
            .border_l_1().border_color(rgb(ds::LINE)).flex().flex_col().items_center().gap_1().py_1()
            .child(ds::action("inspector-visibility","layout",crate::i18n::action("inspector-visibility"),false)
                .on_click(cx.listener(|this,_,_,cx|{this.toggle_inspector_visibility();this.reader_inspector.press=None;cx.notify();})))
            .children(crate::desktop_ui::INSPECTOR_RAIL_TOOLS.into_iter().enumerate()
                .map(|(i,(tool,icon,label))|(i,RailTool::Metadata(tool),icon,label))
                .chain(std::iter::once((7,RailTool::Activity,"chat","reader.inspector.activity")))
                .map(|(i,tool,icon,label)|{
                    let active=rail::selected(tool,visible,self.reader_inspector.top_open,self.reader_inspector.bottom_open,upper,lower);
                    div().id(("reader-inspector-rail",i)).tab_index(0).size(px(30.)).flex().items_center().justify_center().rounded_sm().cursor_pointer()
                        .bg(rgb(if active{ds::SELECTED}else{ds::SIDEBAR})).hover(|s|s.bg(rgb(ds::HOVER)))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(crate::i18n::text(label)).build(window,cx))
                        .child(ds::icon(icon,ds::MUTED,18.))
                        .on_click(cx.listener(move|this,_,_,cx|this.use_reader_rail(tool,cx)))
                }))
    }

    pub(super) fn render_split_reader_inspector(&self,width:f32,render_notes:impl FnOnce(&mut Context<Self>)->Div,cx:&mut Context<Self>)->Div{
        let upper=self.reader_inspector_upper();
        let lower=self.reader_inspector_lower();
        let state=&self.reader_inspector;
        let text_width=(width-24.).max(1.);
        let both=state.both();
        let ratio=state.ratio;
        let mut out=div().w(px(width)).min_w(px(width)).max_w(px(width)).h_full().min_h_0().relative().flex().flex_col().overflow_hidden()
            .bg(rgb(ds::SIDEBAR));
        if both{out=out.child(self.reader_inspector_capture(cx));}
        if state.top_open{
            let mut top=div().w(px(width)).min_w(px(width)).max_w(px(width)).min_h_0().flex().flex_col().overflow_hidden();
            top=if both{top.h(gpui::relative(ratio)).flex_shrink_0()}else{top.flex_1()};
            top=top.child(div().id("reader-inspector-upper-tabs").w(px(width)).min_w(px(width)).max_w(px(width)).flex_shrink_0().overflow_x_scroll().flex().items_center().gap_1().px_1()
                .children([
                    (Inspector::Info,"reader.inspector.info"),
                    (Inspector::Abstract,"reader.inspector.abstract"),
                    (Inspector::Attachments,"text.attachments"),
                    (Inspector::Annotations,"text-annotations"),
                    (Inspector::Tags,"text.tags"),
                    (Inspector::Related,"text-related"),
                ].into_iter().enumerate().map(|(i,(kind,label))|{
                    tab(("reader-inspector-upper-tab",i),crate::i18n::text(label),upper==kind)
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.reader_inspector_scope().is_none(){return;}
                            this.reader_inspector.upper=kind;
                            if this.desktop.inspector!=Inspector::Notes{this.desktop.inspector=kind;this.reader_inspector.last_request=Some(kind);}
                            cx.notify();
                        }))
                })))
                .child(self.render_desktop_inspector_tab(upper,width,cx).flex_1().min_h_0().overflow_hidden());
            out=out.child(top);
        }
        if state.bottom_open{
            let mut bottom=div().w(px(width)).min_w(px(width)).max_w(px(width)).min_h_0().flex_1().flex().flex_col().overflow_hidden()
                .child(div().id("reader-inspector-lower-tabs").w(px(width)).min_w(px(width)).max_w(px(width)).flex_shrink_0().overflow_x_scroll().flex().items_center().gap_1().px_1()
                    .children([
                        (LowerTab::Summary,"reader.inspector.ai-summary"),
                        (LowerTab::History,"reader.inspector.assistant"),
                        (LowerTab::Notes,"text-notes"),
                    ].into_iter().enumerate().map(|(i,(kind,label))|{
                        tab(("reader-inspector-lower-tab",i),crate::i18n::text(label),lower==kind)
                            .on_click(cx.listener(move|this,_,_,cx|this.choose_reader_inspector_lower(kind,cx)))
                    })));
            bottom=bottom.child(match lower{
                LowerTab::Summary if self.reader_assistant_current_source().is_none()=>div().w(px(width)).min_w(px(width)).max_w(px(width)).flex_1().min_h_0().p_3().child(div().w(px(text_width)).min_w(px(text_width)).max_w(px(text_width)).flex_shrink_0().text_sm().text_color(rgb(ds::MUTED)).child(crate::i18n::text("reader.assistant.unavailable"))),
                LowerTab::Summary=>self.render_reader_assistant_history(width,cx).flex_1().min_h_0().overflow_hidden(),
                LowerTab::History if self.reader_assistant_current_source().is_none()=>div().w(px(width)).min_w(px(width)).max_w(px(width)).flex_1().min_h_0().p_3().child(div().w(px(text_width)).min_w(px(text_width)).max_w(px(text_width)).flex_shrink_0().text_sm().text_color(rgb(ds::MUTED)).child(crate::i18n::text("reader.assistant.unavailable"))),
                LowerTab::History=>self.render_reader_assistant_history(width,cx).flex_1().min_h_0().overflow_hidden(),
                LowerTab::Notes=>render_notes(cx).w(px(width)).flex_1().min_h_0().overflow_hidden(),
            });
            out=out.child(bottom);
        }
        if both{
            out=out.child(div().id("reader-inspector-height-handle").group("reader-inspector-height-handle")
                .absolute().left_0().right_0().top(gpui::relative(ratio)).mt(px(-SEAM/2.)).h(px(SEAM))
                .flex().items_center().cursor(gpui::CursorStyle::ResizeUpDown).block_mouse_except_scroll()
                .child(div().w_full().h(px(1.)).bg(rgb(ds::LINE)).group_hover("reader-inspector-height-handle",|s|s.bg(rgb(ds::MUTED)))));
        }
        out
    }

    fn move_reader_inspector_pointer(&mut self,y:f32,bounds:[f32;4],window:&Window,app:&App)->bool{
        let Some(press)=self.reader_inspector.press.as_ref()else{return false;};
        let valid=self.reader_inspector.both()&&self.library_pane_visibility().right
            &&self.mode==WorkbenchMode::Library&&!self.notifications.open&&!crate::owned_dialog::active(window,app)
            &&self.reader_inspector_scope().as_ref()==Some(&press.scope)
            &&Arc::ptr_eq(&self.library_open_epoch,&press.library_epoch)&&press.bounds==bounds
            &&self.desktop.split_drag.is_none();
        let next=valid.then(||ratio_after_drag(press.ratio,press.start_y,y,bounds[3]-bounds[1])).flatten();
        let Some(next)=next else{self.reader_inspector.press=None;return false;};
        self.reader_inspector.ratio=next;true
    }

    // Raw measured physical canvas. Register before descendants and never
    // require a hover hitbox: GPUI's hitbox dispatch previously missed real
    // divider presses. Only the exclusive 8px seam arms a drag.
    fn reader_inspector_capture(&self,cx:&mut Context<Self>)->impl IntoElement{
        let weak=cx.weak_entity();
        let scope=self.reader_inspector_scope();
        let epoch=self.library_open_epoch.clone();
        let ratio=self.reader_inspector.ratio;
        let pressed=self.reader_inspector.press.is_some();
        gpui::canvas(|_,_,_|(),move|bounds,(),window,_|{
            if pressed{window.set_window_cursor_style(gpui::CursorStyle::ResizeUpDown);}
            let rectangle=|b:gpui::Bounds<gpui::Pixels>|[f32::from(b.left()),f32::from(b.top()),f32::from(b.right()),f32::from(b.bottom())];
            let measured=rectangle(bounds);
            let clip=rectangle(window.content_mask().bounds);
            let down=weak.clone();let current_epoch=epoch.clone();let current_scope=scope.clone();
            window.on_mouse_event(move|e:&gpui::MouseDownEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left{return;}
                let point=[f32::from(e.position.x),f32::from(e.position.y)];
                let hit=seam_hit(measured,clip,ratio,point);
                if !hit&&!down.read_with(app,|this,_|this.reader_inspector.press.is_some()).unwrap_or(false){return;}
                let covered=down.read_with(app,|this,_|this.quick_assistant_blocks_divider(point)).unwrap_or(false);
                let blocked=covered||app.has_active_drag()||crate::owned_dialog::active(window,app);
                let _=down.update(app,|this,cx|{
                    let retired=this.reader_inspector.press.take().is_some();
                    let valid=hit&&!blocked&&!this.notifications.open&&this.mode==WorkbenchMode::Library
                        &&this.reader_inspector.both()&&this.library_pane_visibility().right
                        &&this.reader_inspector.ratio==ratio&&this.reader_inspector_scope()==current_scope
                        &&Arc::ptr_eq(&this.library_open_epoch,&current_epoch)&&this.desktop.split_drag.is_none();
                    let armed=valid&&current_scope.is_some();
                    if armed{
                        this.reader_inspector.press=Some(Press{scope:current_scope.clone().unwrap(),library_epoch:current_epoch.clone(),bounds:measured,start_y:point[1],ratio});
                        window.prevent_default();cx.stop_propagation();
                    }
                    if armed||retired{cx.notify();}
                });
            });
            let motion=weak.clone();
            window.on_mouse_event(move|e:&gpui::MouseMoveEvent,phase,window,app|{
                if !phase.capture()||!motion.read_with(app,|this,_|this.reader_inspector.press.is_some()).unwrap_or(false){return;}
                let _=motion.update(app,|this,cx|{
                    if e.dragging(){
                        // Context dereferences App, as the actual modal fence
                        // requires the same window owner on every motion.
                        if this.move_reader_inspector_pointer(f32::from(e.position.y),measured,window,cx){cx.stop_propagation();}
                    }else{this.reader_inspector.press=None;}
                    cx.notify();
                });
            });
            window.on_mouse_event(move|e:&gpui::MouseUpEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left||!weak.read_with(app,|this,_|this.reader_inspector.press.is_some()).unwrap_or(false){return;}
                let _=weak.update(app,|this,cx|{
                    if this.move_reader_inspector_pointer(f32::from(e.position.y),measured,window,cx){cx.stop_propagation();}
                    this.reader_inspector.press=None;cx.notify();
                });
            });
        }).absolute().top_0().left_0().size_full()
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn reader_inspector_drag_measured_seam_and_outer_divider_exclusion(){
        let bounds=[500.,80.,800.,680.];let clip=[0.,0.,1000.,900.];let ratio=0.48;
        assert!(seam_hit(bounds,clip,ratio,[650.,368.]));
        assert!(!seam_hit(bounds,clip,ratio,[505.,368.]));
        assert!(!seam_hit(bounds,clip,ratio,[650.,372.]));
        assert!(!seam_hit(bounds,[0.,0.,640.,900.],ratio,[650.,368.]));
        assert!((ratio_after_drag(ratio,368.,428.,600.).unwrap()-0.58).abs()<0.0001);
        assert_eq!(ratio_after_drag(ratio,368.,900.,600.),Some(MAX_RATIO));
        assert_eq!(ratio_after_drag(ratio,368.,-900.,600.),Some(MIN_RATIO));
        assert_eq!(ratio_after_drag(ratio,0.,0.,0.),None);
    }
    #[test] fn reader_inspector_independent_folds_keep_retained_ratio(){
        let mut state=ReaderInspectorState::default();state.ratio=0.63;
        assert!(state.both());state.toggle(true);assert!(!state.top_open&&state.bottom_open);
        state.toggle(true);assert!(state.both());state.toggle(false);assert!(state.top_open&&!state.bottom_open);
        state.toggle(true);assert!(!state.any(),"last open section may really close");
        state.ensure_section_open();assert!(state.top_open&&!state.bottom_open);
        state.toggle(true);assert!(!state.any());
        state.reveal_history();assert_eq!(state.lower,LowerTab::History);assert!(state.bottom_open&&!state.top_open);
        state.toggle(false);assert!(!state.any());
        state.ensure_section_open();assert!(state.bottom_open&&!state.top_open);
        state.toggle(true);assert!(state.both());assert_eq!(state.ratio,0.63);
    }
}
