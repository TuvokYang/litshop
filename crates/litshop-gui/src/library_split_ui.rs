use super::*;
use crate::library_split::{Edge, Widths, INSPECTOR_RAIL, NAV_RAIL};

pub(super) struct SplitDrag {
    edge: Edge,
    visible: Widths,
    requested: Widths,
    total: f32,
}
struct DragGhost;
impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() }
}

impl Workbench {
    pub(super) fn library_split_metrics(&self, window: &Window) -> (Widths, f32, f32) {
        let reading = self.reader.is_some() || self.publication.is_some() || self.media.is_some();
        let left = self.note_citation_picker || (self.reader.is_none() && (!reading || self.desktop.reader_sidebar));
        let right = self.reader.as_ref().map_or(self.desktop.inspector_visible, |r|r.right_open);
        let rail = if !self.trash.open && (self.reader.is_none() || right) { INSPECTOR_RAIL } else { 0. };
        let total = (f32::from(window.viewport_size().width) - NAV_RAIL - rail).max(0.);
        (self.desktop.panel_widths.visible(total, left, right), total, rail)
    }

    pub(super) fn library_split_handle(&self, edge: Edge, visible: Widths, total: f32, rail: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let id = match edge {Edge::Left => "collections-width-handle", Edge::Right => "inspector-width-handle"};
        let handle=div().id(id).group(id).flex().justify_center()
            .absolute().top_0().h_full().w(px(8.)).cursor(gpui::CursorStyle::ResizeLeftRight)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                this.desktop.split_pointer_x = f32::from(event.position.x);
            }))
            .on_drag(SplitDrag{edge,visible,total,requested:self.desktop.panel_widths}, |_,_,_,cx|cx.new(|_|DragGhost))
            .child(div().w(px(1.)).h_full().group_hover(id,|s|s.bg(rgb(design_system::MUTED))));
        match edge {
            Edge::Left => handle.left(px((visible.left-4.).max(0.))),
            Edge::Right => handle.right(px((rail+visible.right-4.).max(0.))),
        }
    }

    pub(super) fn library_drag_move(&mut self, e: &gpui::DragMoveEvent<SplitDrag>, _: &mut Window, cx: &mut Context<Self>){
        let drag=e.drag(cx);
        let next=drag.requested.dragged(drag.edge,drag.visible,drag.total,f32::from(e.event.position.x)-self.desktop.split_pointer_x);
        if self.desktop.panel_widths!=next {
            self.desktop.panel_widths=next;
            if let Some(r)=self.reader.as_mut(){r.fit_pending=r.auto_fit;}
            cx.notify();
        }
    }
}
