//! A two-level native menu's pointer-aim policy, independent of GPUI.
//! Inputs are actual measured row/submenu rectangles in window coordinates.
//! It delays only a hover switch, never a click or a keyboard operation.
const HOLD_MS:u64=280;
const EDGE_SLOP:f32=5.;
const FORWARD_EPSILON:f32=0.15;

#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct Point{pub x:f32,pub y:f32}
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct Rect{pub left:f32,pub top:f32,pub right:f32,pub bottom:f32}
impl Rect{
    pub(super) fn contains(self,p:Point)->bool{
        self.valid()&&p.x.is_finite()&&p.y.is_finite()&&p.x>=self.left&&p.x<=self.right&&p.y>=self.top&&p.y<=self.bottom
    }
    fn valid(self)->bool{
        [self.left,self.top,self.right,self.bottom].iter().all(|v|v.is_finite())&&self.left<self.right&&self.top<self.bottom
    }
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct OpenSubmenu{pub row:usize,pub parent:Rect,pub child:Rect}
impl OpenSubmenu{
    fn approaching(self,anchor:Point,previous:Point,current:Point)->bool{
        if !self.parent.contains(anchor)||!self.child.valid(){return false;}
        // Use the ACTUAL visible submenu side, not the requested anchor:
        // window-edge placement can flip left or move upward/downward.
        let (edge,dir)=if self.child.left>=self.parent.right-1.{(self.child.left,1.)}
            else if self.child.right<=self.parent.left+1.{(self.child.right,-1.)}
            else{return false;}; // overlapped/narrow window: no aim hold
        let distance=(edge-anchor.x)*dir;
        if distance<=FORWARD_EPSILON||(current.x-previous.x)*dir<=FORWARD_EPSILON{return false;}
        let t=(current.x-anchor.x)*dir/distance;
        if !t.is_finite()||!(0.0..=1.0).contains(&t){return false;}
        let top=anchor.y+(self.child.top-EDGE_SLOP-anchor.y)*t;
        let bottom=anchor.y+(self.child.bottom+EDGE_SLOP-anchor.y)*t;
        current.y>=top&&current.y<=bottom
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Decision{Keep,Select(usize),Hold{ticket:u64,deadline_ms:u64}}
#[derive(Clone,Copy,Debug)]
struct Pending{ticket:u64,deadline_ms:u64,submenu:OpenSubmenu,candidate:usize}
#[derive(Debug,Default)]
pub(super) struct MenuAim{
    last:Option<Point>,anchor:Option<(usize,Point)>,pending:Option<Pending>,approach:Option<(OpenSubmenu,u64)>,next:u64,
}
impl MenuAim{
    pub(super) fn reset(&mut self){self.last=None;self.anchor=None;self.pending=None;self.approach=None;}
    fn select(&mut self,row:usize,p:Point)->Decision{
        self.anchor=Some((row,p));self.pending=None;self.approach=None;Decision::Select(row)
    }
    /// candidate is the currently hit, enabled parent row, or None. Child
    /// hits take precedence: an actual submenu may occlude a parent edge.
    pub(super) fn motion(&mut self,p:Point,now:u64,candidate:Option<usize>,open:Option<OpenSubmenu>)->Decision{
        let previous=self.last.replace(p);
        let Some(open)=open else{
            self.pending=None;self.approach=None;
            return candidate.map_or(Decision::Keep,|row|self.select(row,p));
        };
        if open.child.contains(p){
            self.anchor=None;self.pending=None;self.approach=None;return Decision::Keep;
        }
        if candidate==Some(open.row)&&open.parent.contains(p){
            self.anchor=Some((open.row,p));self.pending=None;self.approach=None;return Decision::Keep;
        }
        let Some(candidate)=candidate else{
            // No competing row, but a pending row no longer under the
            // pointer must not be selected by its old timer.
            self.pending=None;return Decision::Keep;
        };
        if self.approach.is_some_and(|(submenu,deadline)|submenu!=open||now>=deadline){
            return self.select(candidate,p);
        }
        let anchor=self.anchor.filter(|(row,_)|*row==open.row).map(|(_,point)|point);
        if anchor.zip(previous).is_none_or(|(anchor,previous)|!open.approaching(anchor,previous,p)){
            return self.select(candidate,p);
        }
        if let Some(pending)=self.pending.as_mut(){
            pending.candidate=candidate;return Decision::Keep;
        }
        let Some(ticket)=self.next.checked_add(1)else{return self.select(candidate,p);};
        self.next=ticket;
        let deadline_ms=self.approach.map_or(now.saturating_add(HOLD_MS),|(_,deadline)|deadline);
        self.approach=Some((open,deadline_ms));
        self.pending=Some(Pending{ticket,deadline_ms,submenu:open,candidate});
        Decision::Hold{ticket,deadline_ms}
    }
    /// A timer can only select the *currently hovered* exact candidate for
    /// the same measured open submenu. Moving/reversing, expiry of an old
    /// ticket, a layout change or entering the submenu cannot steal it.
    pub(super) fn expire(&mut self,ticket:u64,now:u64,p:Point,candidate:Option<usize>,open:Option<OpenSubmenu>)->Decision{
        let Some(pending)=self.pending.filter(|pending|pending.ticket==ticket&&now>=pending.deadline_ms)else{return Decision::Keep;};
        self.pending=None;
        if open==Some(pending.submenu)&&candidate==Some(pending.candidate)&&!pending.submenu.child.contains(p){
            return self.select(pending.candidate,p)
        }
        Decision::Keep
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn p(x:f32,y:f32)->Point{Point{x,y}}
    fn r(left:f32,top:f32,right:f32,bottom:f32)->Rect{Rect{left,top,right,bottom}}
    fn right()->OpenSubmenu{OpenSubmenu{row:0,parent:r(0.,30.,120.,56.),child:r(120.,35.,260.,170.)}}
    #[test]fn right_diagonal_keeps_submenu_and_current_candidate_expires(){
        let open=right();let mut aim=MenuAim::default();
        assert_eq!(aim.motion(p(30.,43.),0,Some(0),Some(open)),Decision::Keep);
        let Decision::Hold{ticket,deadline_ms}=aim.motion(p(70.,75.),5,Some(1),Some(open))else{panic!("diagonal should hold")};
        assert_eq!(aim.motion(p(100.,110.),20,Some(2),Some(open)),Decision::Keep);
        assert_eq!(aim.expire(ticket,deadline_ms-1,p(100.,110.),Some(2),Some(open)),Decision::Keep);
        assert_eq!(aim.expire(ticket,deadline_ms,p(100.,110.),Some(2),Some(open)),Decision::Select(2));
        assert_eq!(aim.expire(ticket,deadline_ms+1,p(100.,110.),Some(2),Some(open)),Decision::Keep);
    }
    #[test]fn reverse_and_vertical_switch_immediately_child_entry_retires_timer(){
        let open=right();let mut aim=MenuAim::default();
        aim.motion(p(30.,43.),0,Some(0),Some(open));
        let Decision::Hold{ticket,deadline_ms}=aim.motion(p(70.,75.),1,Some(1),Some(open))else{panic!()};
        assert_eq!(aim.motion(p(65.,76.),2,Some(1),Some(open)),Decision::Select(1));
        assert_eq!(aim.expire(ticket,deadline_ms,p(65.,76.),Some(1),Some(open)),Decision::Keep);
        aim.reset();aim.motion(p(30.,43.),0,Some(0),Some(open));
        assert_eq!(aim.motion(p(30.,65.),1,Some(1),Some(open)),Decision::Select(1));
        aim.reset();aim.motion(p(30.,43.),0,Some(0),Some(open));
        let Decision::Hold{ticket,deadline_ms}=aim.motion(p(70.,75.),1,Some(1),Some(open))else{panic!()};
        assert_eq!(aim.motion(p(145.,110.),2,None,Some(open)),Decision::Keep);
        assert_eq!(aim.expire(ticket,deadline_ms,p(145.,110.),None,Some(open)),Decision::Keep);
    }
    #[test]fn actual_flipped_left_and_upward_cone_not_requested_side(){
        let open=OpenSubmenu{row:2,parent:r(200.,100.,330.,126.),child:r(40.,8.,200.,124.)};
        let mut aim=MenuAim::default();aim.motion(p(300.,114.),0,Some(2),Some(open));
        let Decision::Hold{ticket,deadline_ms}=aim.motion(p(250.,80.),3,Some(1),Some(open))else{panic!()};
        let changed=OpenSubmenu{child:r(45.,10.,200.,120.),..open};
        assert_eq!(aim.expire(ticket,deadline_ms,p(250.,80.),Some(1),Some(changed)),Decision::Keep);
        let overlap=OpenSubmenu{child:r(230.,8.,360.,124.),..open};
        aim.reset();aim.motion(p(300.,114.),0,Some(2),Some(overlap));
        assert_eq!(aim.motion(p(210.,80.),3,Some(1),Some(overlap)),Decision::Select(1));
    }
    #[test]fn timeout_not_rearmed_by_cross_row_motion_or_old_timer(){
        let open=right();let mut aim=MenuAim::default();
        aim.motion(p(30.,43.),0,Some(0),Some(open));
        let Decision::Hold{ticket,deadline_ms}=aim.motion(p(70.,75.),5,Some(1),Some(open))else{panic!()};
        assert_eq!(aim.motion(p(80.,85.),deadline_ms,Some(2),Some(open)),Decision::Select(2));
        assert_eq!(aim.expire(ticket,deadline_ms+1,p(80.,85.),Some(2),Some(open)),Decision::Keep);
        aim.reset();aim.motion(p(30.,43.),0,Some(0),Some(open));
        let Decision::Hold{ticket:old,deadline_ms}=aim.motion(p(70.,75.),5,Some(1),Some(open))else{panic!()};
        aim.motion(p(75.,80.),10,None,Some(open)); // separator/gap
        let Decision::Hold{ticket:new,deadline_ms:deadline}=aim.motion(p(80.,85.),20,Some(2),Some(open))else{panic!()};
        assert_ne!(new,old);assert_eq!(deadline,deadline_ms);
        assert_eq!(aim.expire(old,deadline,p(80.,85.),Some(2),Some(open)),Decision::Keep);
        assert_eq!(aim.expire(new,deadline,p(80.,85.),Some(2),Some(open)),Decision::Select(2));
    }
}
