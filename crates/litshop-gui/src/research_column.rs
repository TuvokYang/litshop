//! Width and horizontal-edge observations come from the real native layout,
//! not the window or a control's intrinsic width.
use super::*;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ColumnGeometry {
    pub(super) left: f32,
    pub(super) width: f32,
}
impl ColumnGeometry {
    pub(super) fn is_current(self) -> bool {
        self.left.is_finite() && self.width.is_finite() && self.width > 0.
    }
    fn differs(self, other: Self) -> bool {
        (self.left - other.left).abs() > 0.1 || (self.width - other.width).abs() > 0.1
    }
}
#[derive(Clone, Default)]
pub(super) struct ColumnMeasure(Rc<Cell<ColumnGeometry>>);
impl ColumnMeasure {
    pub(super) fn width(&self) -> f32 {
        self.0.get().width
    }
    pub(super) fn geometry(&self) -> ColumnGeometry {
        self.0.get()
    }
    /// The canvas observes the actual relative parent; a second frame is
    /// requested only on a new width/edge (resize, sidebar, artifact dock).
    pub(super) fn observe(&self, cx: &Context<AgentWindow>) -> impl IntoElement + use<> {
        let geometry = self.0.clone();
        let weak = cx.weak_entity();
        gpui::canvas(
            move |bounds, _, app| {
                let measured = ColumnGeometry {
                    left: f32::from(bounds.origin.x),
                    width: f32::from(bounds.size.width),
                };
                if measured.is_current() && geometry.get().differs(measured) {
                    geometry.set(measured);
                    let weak = weak.clone();
                    app.defer(move |app| {
                        let _ = weak.update(app, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}
// The composer frame has one border pixel and four padding pixels on each side.
// Both anchoring and observed width use this same token.
pub(super) const FRAME_PADDING: f32 = 4.;
pub(super) const FRAME_BORDER: f32 = 1.;
pub(super) const FRAME_INSET: f32 = FRAME_PADDING + FRAME_BORDER;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observes_left_edge_even_when_width_does_not_change() {
        let wide = ColumnGeometry {
            left: 476.,
            width: 780.,
        };
        let moved = ColumnGeometry {
            left: 362.,
            width: 780.,
        };
        let narrow = ColumnGeometry {
            left: 304.,
            width: 624.,
        };
        assert!(wide.differs(moved));
        assert!(wide.differs(narrow));
        assert_eq!((wide.left, wide.left + wide.width), (476., 1256.));
        assert_eq!((narrow.left, narrow.left + narrow.width), (304., 928.));
        assert!(wide.is_current() && narrow.is_current());
        assert!(!ColumnGeometry::default().is_current());
        assert!(!wide.differs(ColumnGeometry {
            left: 476.05,
            width: 780.05
        }));
    }
}
