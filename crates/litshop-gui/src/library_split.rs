//! Native literature view split geometry, in GPUI logical pixels.
//! Requested widths belong to the workbench, not to the selected record or tab.
pub const NAV_RAIL: f32 = 64.;
pub const INSPECTOR_RAIL: f32 = 36.;
const MIN_LEFT: f32 = 128.;
const MIN_RIGHT: f32 = 184.;
const MIN_CENTER: f32 = 280.;

#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Edge { Left, Right }

#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Widths { pub left: f32, pub right: f32 }

impl Widths {
    pub fn visible(self, total: f32, left: bool, right: bool) -> Self {
        let total = total.max(0.);
        let (a,b) = (if left {MIN_LEFT} else {0.}, if right {MIN_RIGHT} else {0.});
        let (want_a,want_b) = (if left {self.left.max(a)} else {0.}, if right {self.right.max(b)} else {0.});
        let budget = total - MIN_CENTER.min(total * 0.5);
        if want_a + want_b <= budget { return Self {left:want_a,right:want_b}; }
        if budget < a+b {
            let scale=budget/(a+b);
            return Self {left:a*scale,right:b*scale};
        }
        let spare = budget-a-b;
        let scale = spare/((want_a-a)+(want_b-b));
        Self {left:a+(want_a-a)*scale,right:b+(want_b-b)*scale}
    }

    pub fn dragged(self, edge: Edge, layout: Self, total: f32, delta: f32) -> Self {
        let budget=total - MIN_CENTER.min(total*0.5);
        let (start,other,min,direction) = match edge {
            Edge::Left => (layout.left, layout.right, MIN_LEFT, 1.),
            Edge::Right => (layout.right, layout.left, MIN_RIGHT, -1.),
        };
        let max=(budget-other).max(0.);
        let width=(start+direction*delta).clamp(min.min(max),max);
        if (width-start).abs()<0.01 {return self;}
        // Preserve a hidden sibling's requested width. If geometry is already
        // constrained, freeze the visible sibling so it never "chases" the drag.
        match edge {
            Edge::Left => Self {left:width, right: if other>0. {other} else {self.right}},
            Edge::Right => Self {right:width, left: if other>0. {other} else {self.left}},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const D:Widths=Widths{left:200.,right:320.};
    #[test] fn clamp_and_restore_on_window_size_change(){
        assert_eq!(D.visible(1100.,true,true),D);
        for n in 0..1300 { for l in [false,true]{ for r in [false,true]{
            let t=n as f32; let v=D.visible(t,l,r);
            assert!(v.left>=0. && v.right>=0. && t-v.left-v.right+0.01>=MIN_CENTER.min(t*0.5));
            if !l { assert_eq!(v.left,0.); } if !r {assert_eq!(v.right,0.);}
        }}}
        assert_eq!(D.visible(1100.,true,true),D);
    }
    #[test] fn drag_is_directional_clamped_and_keeps_opposite_edge(){
        let l=D.dragged(Edge::Left,D,1050.,75.);
        assert_eq!(l,Widths{left:275.,right:320.});
        assert_eq!(l.dragged(Edge::Right,l,1050.,-1000.),Widths{left:275.,right:495.});
        assert_eq!(D.dragged(Edge::Right,D,1050.,1000.).right,MIN_RIGHT);
        assert_eq!(D.dragged(Edge::Left,D,1050.,-1000.).left,MIN_LEFT);
    }
    #[test] fn hidden_pane_never_loses_its_width(){
        let v=D.visible(620.,true,false);
        let after=D.dragged(Edge::Left,v,620.,100.);
        assert_eq!(after.visible(1200.,true,true),Widths{left:300.,right:320.});
        let v=after.visible(900.,false,true);
        assert_eq!(after.dragged(Edge::Right,v,900.,-55.).left,300.);
    }
    #[test] fn constrained_drag_uses_visible_geometry_not_requested_width(){
        let v=D.visible(700.,true,true);
        let changed=D.dragged(Edge::Left,v,700.,-5.);
        let now=changed.visible(700.,true,true);
        assert!((now.right-v.right).abs()<0.01 && (v.left-now.left-5.).abs()<0.01);
        assert_eq!(D.dragged(Edge::Left,v,700.,0.),D);
    }
}
