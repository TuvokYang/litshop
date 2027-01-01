//! Shared native research shell geometry. Side requests survive independent
//! collapse/window narrowing; middle stays flexible and never changes the
//! existing 780px conversation content cap.
pub(super) const LEFT_DEFAULT:f32=228.;
pub(super) const LEFT_FLOATING:f32=142.;
pub(super) const RIGHT_DEFAULT:f32=420.;
const LEFT_MIN:f32=128.;
const LEFT_MAX:f32=480.;
const RIGHT_MIN:f32=300.;
const RIGHT_MAX:f32=680.;
const CENTER_MIN:f32=340.;
const RAIL:f32=28.;
#[derive(Debug,Clone,Copy,PartialEq)]
pub(super) enum Edge{Left,Right}
#[derive(Debug,Clone,Copy,PartialEq)]
pub(super) struct Requested{pub left:f32,pub right:f32}
impl Default for Requested{fn default()->Self{Self{left:LEFT_DEFAULT,right:RIGHT_DEFAULT}}}
#[derive(Debug,Clone,Copy,PartialEq)]
pub(super) struct Layout{
    pub total:f32,pub left:f32,pub right:f32,pub left_rail:f32,pub right_rail:f32,pub center:f32,
}
fn finite(v:f32,fallback:f32)->f32{if v.is_finite(){v.max(0.)}else{fallback}}
impl Layout{
    pub fn new(viewport:f32,embedded:bool,floating:bool,requested:Requested,left_open:bool,left_reopen:bool,right_available:bool,right_folded:bool)->Self{
        let total=(finite(viewport,0.)-if embedded{64.}else{0.}).max(0.);
        let left_rail=if left_reopen&&!left_open{RAIL.min(total)}else{0.};
        let right_rail=if right_available&&right_folded&&!floating{RAIL.min((total-left_rail).max(0.))}else{0.};
        let available=(total-left_rail-right_rail).max(0.);
        let budget=(available-CENTER_MIN.min(available*0.5)).max(0.);
        let left_min=if left_open{LEFT_MIN}else{0.};
        let want_left=if !left_open{0.}else if floating{LEFT_FLOATING}else{finite(requested.left,LEFT_DEFAULT).clamp(LEFT_MIN,LEFT_MAX)};
        let want_right=if right_available&&!right_folded&&!floating{finite(requested.right,RIGHT_DEFAULT).clamp(RIGHT_MIN,RIGHT_MAX)}else{0.};
        // The viewer is optional. If both minima cannot fit, hide it by
        // geometry only, retaining tabs, collapse choice and requested width.
        let (left,right)=if want_right==0.||budget<left_min+RIGHT_MIN{
            (want_left.min(budget),0.)
        }else if want_left+want_right<=budget{(want_left,want_right)}
        else{
            let extra=(want_left-left_min)+(want_right-RIGHT_MIN);
            let factor=if extra>0.{(budget-left_min-RIGHT_MIN).max(0.)/extra}else{0.};
            (left_min+(want_left-left_min)*factor,RIGHT_MIN+(want_right-RIGHT_MIN)*factor)
        };
        Self{total,left,right,left_rail,right_rail,center:(available-left-right).max(0.)}
    }
    /// Use actual visible widths at the beginning of the drag. Preserve the
    /// opposite visible width (or its saved request if hidden), so separators
    /// don't jump or chase a constrained neighbor.
    pub fn dragged(self,request:Requested,edge:Edge,delta:f32)->Requested{
        if !delta.is_finite(){return request;}
        let available=self.total-self.left_rail-self.right_rail;
        let budget=(available-CENTER_MIN.min(available*0.5)).max(0.);
        let (start,other,min,max,sign)=match edge{
            Edge::Left=>(self.left,self.right,LEFT_MIN,LEFT_MAX,1.),
            Edge::Right=>(self.right,self.left,RIGHT_MIN,RIGHT_MAX,-1.),
        };
        if start<=0.{return request;}
        let max=(budget-other).max(0.).min(max);
        let next=(start+sign*delta).clamp(min.min(max),max);
        if (next-start).abs()<0.01{return request;}
        match edge{
            Edge::Left=>Requested{left:next,right:if other>0.{other}else{request.right}},
            Edge::Right=>Requested{right:next,left:if other>0.{other}else{request.left}},
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    const D:Requested=Requested{left:228.,right:420.};
    fn both(viewport:f32,request:Requested)->Layout{Layout::new(viewport,false,false,request,true,false,true,false)}
    #[test]fn native_research_three_panes_keep_center_and_restore_requests(){
        let wide=both(1500.,D);assert_eq!((wide.left,wide.right,wide.center),(228.,420.,852.));
        for viewport in 0..2000{
            let l=both(viewport as f32,D);
            assert!(l.left>=0.&&l.right>=0.&&l.center>=0.);
            assert!((l.left+l.right+l.center-viewport as f32).abs()<0.02);
            assert!(l.center+0.02>=CENTER_MIN.min(viewport as f32*0.5));
            assert!(l.right==0.||l.right>=RIGHT_MIN);
        }
        assert_eq!(both(1500.,D),wide);
    }
    #[test]fn independent_collapse_keeps_opposite_and_saved_width(){
        let left=Layout::new(1500.,false,false,D,false,true,true,false);
        assert_eq!((left.left,left.left_rail,left.right),(0.,RAIL,420.));
        let right=Layout::new(1500.,false,false,D,true,false,true,true);
        assert_eq!((right.left,right.right,right.right_rail),(228.,0.,RAIL));
        let none=Layout::new(1500.,false,false,D,false,true,true,true);
        assert_eq!((none.left,none.right,none.center),(0.,0.,1500.-2.*RAIL));
        assert_eq!(both(1500.,D).right,420.);
        assert_eq!(Layout::new(1500.,false,true,D,true,false,true,false).right,0.);
    }
    #[test]fn native_research_drag_is_directional_and_clamps_without_chasing(){
        let l=both(1100.,D);
        let left=l.dragged(D,Edge::Left,70.);assert_eq!(left,Requested{left:298.,right:420.});
        let r=both(1100.,left).dragged(left,Edge::Right,-500.);
        assert_eq!(r.left,298.);assert_eq!(r.right,462.);
        let constrained=both(820.,D);
        assert!(constrained.right>=RIGHT_MIN);
        let small=constrained.dragged(D,Edge::Left,-5.);
        let actual=both(820.,small);
        assert!((actual.right-constrained.right).abs()<0.02);
        assert!((actual.left-constrained.left+5.).abs()<0.02);
        assert_eq!(constrained.dragged(D,Edge::Left,0.),D);
        let hidden=both(640.,D);assert_eq!(hidden.right,0.);
        assert_eq!(hidden.dragged(D,Edge::Left,-20.).right,D.right);
    }
}
