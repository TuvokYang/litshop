//! Width observations come from the real native layout, not the window.
use super::*;
use std::{cell::Cell,rc::Rc};
#[derive(Clone,Default)]
pub(super) struct ColumnMeasure(Rc<Cell<f32>>);
impl ColumnMeasure{
    pub(super) fn width(&self)->f32{self.0.get()}
    /// The canvas measures the actual width available to its relative parent;
    /// a second frame is requested only on a new geometry, including resizing.
    pub(super) fn observe(&self,cx:&Context<AgentWindow>)->impl IntoElement+use<>{
        let width=self.0.clone();let weak=cx.weak_entity();
        gpui::canvas(move|bounds,_,app|{
            let measured=f32::from(bounds.size.width);
            if measured.is_finite()&&measured>0.&&(width.replace(measured)-measured).abs()>0.1{
                let weak=weak.clone();
                app.defer(move|app|{let _=weak.update(app,|_,cx|cx.notify());});
            }
        },|_,_,_,_|{}).absolute().size_full()
    }
}
// The composer frame has one border pixel and four padding pixels on each side.
// Both anchoring and observed width use this same token.
pub(super) const FRAME_PADDING:f32=4.;
pub(super) const FRAME_BORDER:f32=1.;
pub(super) const FRAME_INSET:f32=FRAME_PADDING+FRAME_BORDER;
