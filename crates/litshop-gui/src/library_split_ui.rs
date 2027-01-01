use super::*;
use crate::library_split::{Edge, Widths, PaneVisibility, PaneInputs, NAV_RAIL};

pub(super) struct SplitDrag {
    edge: Edge,
    visible: Widths,
    requested: Widths,
    total: f32,
    panes:PaneVisibility,
}
struct DragGhost;
impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() }
}

impl Workbench {
    /// Same precedence as the native main content selector. A retained
    /// reader behind a note/record/result view does not allocate a hidden
    /// internal PDF navigation column.
    pub(super) fn pdf_reader_in_center(&self)->bool{
        !self.editable_text.active()&&!self.comparison_open()&&self.reader.is_some()&&self.library_results.is_none()&&!self.trash.open
            &&self.item.as_ref().is_none_or(|m|!m.deleted)&&!self.records.active()
            &&self.note_source_view.is_none()&&self.note_backlink_view.is_none()
            &&!(self.note_citation_picker&&self.rich_note.is_some())
            &&!(self.rich_note.is_some()&&self.rich_visible)&&self.search_source.is_none()
            &&self.media.is_none()&&self.publication.is_none()
    }
    pub(super) fn library_pane_visibility(&self)->PaneVisibility{
        if self.editable_text.active(){return PaneVisibility{left:crate::library_split::LeftPane::Hidden,right:false,rail:false};}
        PaneVisibility::from_state(PaneInputs{
            reading:self.comparison_open()||self.reader.is_some()||self.publication.is_some()||self.media.is_some(),
            pdf:if self.comparison_open(){None}else{self.reader.as_ref().map(|r|(r.sidebar_open,r.right_open))},
            pdf_in_center:self.pdf_reader_in_center(),
            citation_picker:self.note_citation_picker,
            desktop_reader_left:self.desktop.reader_sidebar,
            desktop_right:self.desktop.inspector_visible,
            results:self.library_results.is_some(),trash:self.trash.open,
        })
    }
    pub(super) fn library_split_metrics(&self, window: &Window) -> (Widths, f32, f32) {
        let visibility=self.library_pane_visibility();
        let rail=visibility.rail_width();
        let total=(f32::from(window.viewport_size().width)-NAV_RAIL-rail).max(0.);
        (visibility.widths(self.desktop.panel_widths,total),total,rail)
    }

    pub(super) fn library_split_handle(&self, edge: Edge, visible: Widths, total: f32, rail: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let id = match edge {Edge::Left => "collections-width-handle", Edge::Right => "inspector-width-handle"};
        let handle=div().id(id).group(id).flex().justify_center()
            .absolute().top_0().h_full().w(px(8.)).cursor(gpui::CursorStyle::ResizeLeftRight)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                this.desktop.split_pointer_x = f32::from(event.position.x);
            }))
            .on_drag(SplitDrag{edge,visible,total,requested:self.desktop.panel_widths,panes:self.library_pane_visibility()}, |_,_,_,cx|cx.new(|_|DragGhost))
            .child(div().w(px(1.)).h_full().group_hover(id,|s|s.bg(rgb(design_system::MUTED))));
        match edge {
            Edge::Left => handle.left(px((visible.left-4.).max(0.))),
            Edge::Right => handle.right(px((rail+visible.right-4.).max(0.))),
        }
    }

    pub(super) fn library_drag_move(&mut self, e: &gpui::DragMoveEvent<SplitDrag>, window: &mut Window, cx: &mut Context<Self>){
        let drag=e.drag(cx);
        let panes=self.library_pane_visibility();
        let (_,total,_)=self.library_split_metrics(window);
        // A collapse, active layout switch or window resize retires the old
        // pointer geometry. Never let an obsolete drag mutate a hidden pane.
        if panes!=drag.panes||!panes.has_edge(drag.edge)||(total-drag.total).abs()>0.01{return;}
        let next=drag.requested.dragged(drag.edge,drag.visible,drag.total,f32::from(e.event.position.x)-self.desktop.split_pointer_x);
        if self.desktop.panel_widths!=next {
            self.desktop.panel_widths=next;
            if let Some(r)=self.reader.as_mut(){r.fit_pending=r.auto_fit;}
            cx.notify();
        }
    }
}
