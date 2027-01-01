use super::*;
use crate::library_split::{Edge, Widths, PaneVisibility, PaneInputs, PointerPress, NAV_RAIL};

/// Host-local pointer gesture; widths are workbench preferences, never
/// document/attachment operations. A different library or layout retires it.
pub(super) struct SplitDrag {
    root:std::path::PathBuf,
    press:PointerPress,
}

impl Workbench {
    /// Mirrors the central content selector. A retained reader under a
    /// management/source/record view must not reserve the compact left pane.
    pub(super) fn reader_in_center(&self)->bool{
        (self.comparison_open()||self.reader.is_some()||self.publication.is_some()||self.media.is_some())
            &&self.library_results.is_none()&&!self.trash.open
            &&self.item.as_ref().is_none_or(|m|!m.deleted)&&!self.records.active()
            &&self.note_source_view.is_none()&&self.note_backlink_view.is_none()
            &&!(self.note_citation_picker&&self.rich_note.is_some())
            &&!(self.rich_note.is_some()&&self.rich_visible)&&self.search_source.is_none()
    }
    pub(super) fn pdf_reader_in_center(&self)->bool{
        self.reader_in_center()&&!self.comparison_open()&&self.reader.is_some()
            &&self.media.is_none()&&self.publication.is_none()
    }
    pub(super) fn library_pane_visibility(&self)->PaneVisibility{
        PaneVisibility::from_state(PaneInputs{
            reading:self.reader_in_center(),
            pdf:if self.pdf_reader_in_center(){self.reader.as_ref().map(|r|(r.sidebar_open,r.right_open))}else{None},
            pdf_in_center:self.pdf_reader_in_center(),
            citation_picker:self.note_citation_picker,
            desktop_reader_left:self.desktop.reader_sidebar,
            desktop_right:self.desktop.inspector_visible,
            results:self.library_results.is_some(),trash:self.trash.open,
        })
    }
    fn library_requested_widths(&self)->Widths{
        Widths{left:if self.reader_in_center(){self.desktop.reader_library_width}else{self.desktop.panel_widths.left},right:self.desktop.panel_widths.right}
    }
    pub(super) fn library_split_metrics(&self, window: &Window) -> (Widths, f32, f32) {
        let visibility=self.library_pane_visibility();
        let rail=visibility.rail_width();
        let total=(f32::from(window.viewport_size().width)-NAV_RAIL-rail).max(0.);
        (visibility.widths(self.library_requested_widths(),total),total,rail)
    }

    pub(super) fn toggle_library_pane(&mut self,cx:&mut Context<Self>){
        if !self.reader_in_center(){return;}
        self.desktop.reader_sidebar=!self.desktop.reader_sidebar;
        self.desktop.split_drag=None;
        let page=if let Some(r)=self.reader.as_mut(){
            r.fit_pending=r.auto_fit;
            if !self.desktop.reader_sidebar{r.cancel_outline();}
            self.desktop.reader_sidebar.then_some(r.visible_page)
        }else{None};
        if self.pdf_reader_in_center(){
            if let Some(page)=page{
                let _=self.request_reader_thumbnails(page,cx);let _=self.request_reader_outline(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn library_split_handle(&self, edge: Edge, visible: Widths, total: f32, rail: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let id = match edge {Edge::Left => "collections-width-handle", Edge::Right => "inspector-width-handle"};
        let panes=self.library_pane_visibility();
        let reading=self.reader_in_center();
        let requested=self.library_requested_widths();
        let handle=div().id(id).group(id).flex().justify_center()
            .absolute().top_0().h_full().w(px(8.)).cursor(gpui::CursorStyle::ResizeLeftRight).block_mouse_except_scroll()
            .capture_any_mouse_down(cx.listener(move|this,event:&gpui::MouseDownEvent,window,cx|{
                if event.button!=gpui::MouseButton::Left||cx.has_active_drag()
                    ||this.library_pane_visibility()!=panes||this.reader_in_center()!=reading{return;}
                let (_,actual_total,_)=this.library_split_metrics(window);
                if (actual_total-total).abs()>0.01{return;}
                if let Some(press)=PointerPress::begin(edge,f32::from(event.position.x),total,visible,requested,panes,reading){
                    this.desktop.split_drag=Some(SplitDrag{root:this.root.clone(),press});
                    window.prevent_default();cx.stop_propagation();cx.notify();
                }
            }))
            .child(div().w(px(1.)).h_full().bg(rgb(design_system::LINE)).group_hover(id,|s|s.bg(rgb(design_system::MUTED))));
        match edge {
            Edge::Left => handle.left(px((visible.left-4.).max(0.))),
            Edge::Right => handle.right(px((rail+visible.right-4.).max(0.))),
        }
    }

    fn move_library_pointer(&mut self,x:f32,window:&Window)->bool{
        let Some(drag)=self.desktop.split_drag.as_ref()else{return false;};
        let reading=self.reader_in_center();
        let (_,total,_)=self.library_split_metrics(window);
        let next=(drag.root==self.root).then(||drag.press.update(x,total,self.library_pane_visibility(),reading)).flatten();
        let Some(next)=next else{self.desktop.split_drag=None;return false;};
        if reading {self.desktop.reader_library_width=next.left;self.desktop.panel_widths.right=next.right;}
        else{self.desktop.panel_widths=next;}
        if let Some(r)=self.reader.as_mut(){r.fit_pending=r.auto_fit;}
        true
    }

    /// Register the window capture before all three panes. Only a genuine
    /// earlier press on one outer divider owns the subsequent move/release.
    pub(super) fn library_split_capture(&self,cx:&mut Context<Self>)->impl IntoElement{
        let weak=cx.weak_entity();let pressed=self.desktop.split_drag.is_some();
        gpui::canvas(|_,_,_|(),move|_,(),window,_|{
            if pressed{window.set_window_cursor_style(gpui::CursorStyle::ResizeLeftRight);}
            let down=weak.clone();
            window.on_mouse_event(move|e:&gpui::MouseDownEvent,phase,_,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left||!down.read_with(app,|this,_|this.desktop.split_drag.is_some()).unwrap_or(false){return;}
                let _=down.update(app,|this,cx|{this.desktop.split_drag=None;cx.notify();});
            });
            let motion=weak.clone();
            window.on_mouse_event(move|e:&gpui::MouseMoveEvent,phase,window,app|{
                if !phase.capture()||!motion.read_with(app,|this,_|this.desktop.split_drag.is_some()).unwrap_or(false){return;}
                let _=motion.update(app,|this,cx|{
                    if this.desktop.split_drag.is_some(){
                        if e.dragging(){this.move_library_pointer(f32::from(e.position.x),window);}
                        else{this.desktop.split_drag=None;}
                        cx.stop_propagation();cx.notify();
                    }
                });
            });
            window.on_mouse_event(move|e:&gpui::MouseUpEvent,phase,window,app|{
                if !phase.capture()||e.button!=gpui::MouseButton::Left||!weak.read_with(app,|this,_|this.desktop.split_drag.is_some()).unwrap_or(false){return;}
                let _=weak.update(app,|this,cx|{
                    if this.desktop.split_drag.is_some(){
                        this.move_library_pointer(f32::from(e.position.x),window);
                        this.desktop.split_drag=None;cx.stop_propagation();cx.notify();
                    }
                });
            });
        }).absolute().top_0().left_0().size_full()
    }
}
