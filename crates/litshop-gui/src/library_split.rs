//! Native literature view split geometry, in GPUI logical pixels.
//! Requested widths belong to the workbench, not to the selected record or tab.
pub const NAV_RAIL: f32 = 64.;
pub const INSPECTOR_RAIL: f32 = 36.;
const MIN_LEFT: f32 = 128.;
const MIN_RIGHT: f32 = 184.;
const MIN_CENTER: f32 = 280.;
pub const HANDLE_WIDTH:f32=8.;

/// Offset from the corresponding physical edge for both the visual divider
/// and its real capture band. A half-band straddles the pane boundary.
pub fn handle_inset(edge:Edge,visible:Widths,rail:f32)->f32{
    match edge{Edge::Left=>(visible.left-HANDLE_WIDTH/2.).max(0.),Edge::Right=>(rail+visible.right-HANDLE_WIDTH/2.).max(0.)}
}
pub fn handle_offset(edge:Edge,visible:Widths,rail:f32,measured_width:f32)->f32{
    let inset=handle_inset(edge,visible,rail);
    match edge{Edge::Left=>inset,Edge::Right=>measured_width-inset-HANDLE_WIDTH}
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Edge { Left, Right }

#[derive(Debug,Copy,Clone,PartialEq,Eq)]
pub enum LeftPane{Hidden,Collections}

/// The outer panes belong to the library workbench. The PDF page-navigation
/// column is a separate child of the actual reader, never the literature slot.
#[derive(Debug,Copy,Clone,PartialEq,Eq)]
pub struct PaneVisibility{pub left:LeftPane,pub right:bool,pub rail:bool}
#[derive(Debug,Copy,Clone,PartialEq,Eq)]
pub struct PaneInputs{
    pub reading:bool,
    pub pdf:Option<(bool,bool)>, // (navigation, inspector) exact viewer flags
    pub citation_picker:bool,
    pub desktop_reader_left:bool,
    pub desktop_right:bool,
    pub results:bool,
    pub trash:bool,
}
impl PaneVisibility{
    pub fn from_state(s:PaneInputs)->Self{
        let left=if s.citation_picker||!s.reading{LeftPane::Collections}
            else if !s.desktop_reader_left{LeftPane::Hidden}
            else{LeftPane::Collections};
        let right=!s.results&&s.pdf.map_or(s.desktop_right,|(_,open)|open);
        // The tool rail remains available to reopen an explicitly closed
        // inspector. Its fixed width is independent of the panel width.
        let rail=!s.results&&!s.trash;
        Self{left,right,rail}
    }
    pub fn has_edge(self,edge:Edge)->bool{match edge{
        Edge::Left=>self.left!=LeftPane::Hidden,Edge::Right=>self.right,
    }}
    pub fn rail_width(self)->f32{if self.rail{INSPECTOR_RAIL}else{0.}}
    pub fn widths(self,requested:Widths,total:f32)->Widths{
        requested.visible(total,self.has_edge(Edge::Left),self.right)
    }
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Widths { pub left: f32, pub right: f32 }

/// Responsive page-navigation column within the PDF reader only. Preserve
/// at least 120 logical pixels for the horizontally scrollable document, use
/// the same exact width for native layout and auto-fit calculations.
pub fn pdf_navigation_width(center:f32,open:bool)->f32{
    if !open||!center.is_finite(){return 0.;}
    (center*0.30).clamp(104.,220.).min((center-120.).max(0.))
}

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

    /// Available document width after the single shared left/right
    /// projection. Keep the existing page surround and minimum zoom basis.
    pub fn reader_fit_width(self,total:f32)->f32{
        (total-self.left-self.right-40.).max(220.)
    }
    pub fn pdf_document_fit_width(self,total:f32,nav_open:bool)->f32{
        let center=(total-self.left-self.right).max(0.);
        (center-pdf_navigation_width(center,nav_open)-40.).max(220.)
    }

    pub fn dragged(self, edge: Edge, layout: Self, total: f32, delta: f32) -> Self {
        let budget=total - MIN_CENTER.min(total*0.5);
        let (start,other,min,direction) = match edge {
            Edge::Left => (layout.left, layout.right, MIN_LEFT, 1.),
            Edge::Right => (layout.right, layout.left, MIN_RIGHT, -1.),
        };
        if start<=0.||!delta.is_finite()||!total.is_finite(){return self;}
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

/// Physical gesture captures the visible geometry and requested widths
/// once. Redraws never make motion incremental or transfer it to a sibling.
#[derive(Debug,Copy,Clone)]
pub struct PointerPress{
    edge:Edge, start_x:f32,total:f32,visible:Widths,requested:Widths,panes:PaneVisibility,reading:bool,
}
impl PointerPress{
    pub fn begin(edge:Edge,start_x:f32,total:f32,visible:Widths,requested:Widths,panes:PaneVisibility,reading:bool)->Option<Self>{
        (start_x.is_finite()&&total.is_finite()&&total>0.&&panes.has_edge(edge)
            &&match edge{Edge::Left=>visible.left>0.,Edge::Right=>visible.right>0.})
            .then_some(Self{edge,start_x,total,visible,requested,panes,reading})
    }
    pub fn update(self,x:f32,total:f32,panes:PaneVisibility,reading:bool)->Option<Widths>{
        if !x.is_finite()||!total.is_finite()||self.panes!=panes||self.reading!=reading
            ||!panes.has_edge(self.edge)||(total-self.total).abs()>0.01{return None;}
        Some(self.requested.dragged(self.edge,self.visible,self.total,x-self.start_x))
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
    fn input(pdf:Option<(bool,bool)>,reader_left:bool,right:bool)->PaneInputs{
        PaneInputs{reading:true,pdf,citation_picker:false,desktop_reader_left:reader_left,
            desktop_right:right,results:false,trash:false}
    }
    #[test]fn pdf_navigation_keeps_outer_width_and_independent_panes(){
        let both=PaneVisibility::from_state(input(Some((true,true)),true,false));
        assert_eq!(both.left,LeftPane::Collections);assert!(both.right&&both.rail);
        let total=1300.-NAV_RAIL-both.rail_width();
        let visible=both.widths(D,total);assert_eq!(visible,D);
        let dragged=D.dragged(Edge::Left,visible,total,77.);
        assert_eq!(dragged.left,277.);assert_eq!(dragged.right,320.);
        let left_hidden=PaneVisibility::from_state(input(Some((true,true)),false,false));
        assert_eq!(left_hidden.left,LeftPane::Hidden);assert!(left_hidden.right);
        let collapsed=left_hidden.widths(dragged,total);assert_eq!(collapsed.left,0.);
        assert_eq!(collapsed.reader_fit_width(total)-both.widths(dragged,total).reader_fit_width(total),277.);
        assert_eq!(dragged.dragged(Edge::Left,collapsed,total,45.),dragged);
        let right_hidden=PaneVisibility::from_state(input(Some((true,false)),true,true));
        assert!(!right_hidden.right&&right_hidden.rail);
        assert_eq!(right_hidden.widths(dragged,1300.-NAV_RAIL-right_hidden.rail_width()).right,0.);
        assert_eq!(right_hidden.widths(dragged,1300.-NAV_RAIL-right_hidden.rail_width()).left,277.);
        assert_eq!(both.widths(dragged,total),dragged);
    }
    #[test]fn outer_measured_bands_use_the_same_offsets_as_visible_handles(){
        let w=Widths{left:280.,right:320.};let width=1177.;let rail=36.;
        assert_eq!(handle_inset(Edge::Left,w,rail),276.);
        assert_eq!(handle_offset(Edge::Left,w,rail,width),276.);
        assert_eq!(handle_inset(Edge::Right,w,rail),352.);
        assert_eq!(handle_offset(Edge::Right,w,rail,width),817.);
        // At actual bounds x63 the outer bands are x339..347 and x880..888.
        let box_=[63.,70.,1240.,750.];
        let hit=|edge,x|crate::reader_comparison::pointer_hits_horizontal_band(box_,box_,handle_offset(edge,w,rail,width),HANDLE_WIDTH,[x,300.]);
        assert!(hit(Edge::Left,343.));assert!(!hit(Edge::Right,343.));
        assert!(hit(Edge::Right,884.));assert!(!hit(Edge::Left,884.));
        assert!(!hit(Edge::Left,600.)&&!hit(Edge::Right,600.));
        assert!(!hit(Edge::Left,347.)&&!hit(Edge::Right,888.));
    }
    #[test]fn page_navigation_never_changes_outer_literature_visibility(){
        let ordinary_pdf=PaneVisibility::from_state(input(Some((false,true)),true,false));
        let nav=PaneVisibility::from_state(input(Some((true,true)),true,false));
        assert_eq!(ordinary_pdf.left,LeftPane::Collections);assert_eq!(nav.left,LeftPane::Collections);
        assert_eq!(ordinary_pdf.widths(D,1100.),nav.widths(D,1100.));
        let hidden=PaneVisibility::from_state(input(Some((false,true)),false,false));
        assert_eq!(hidden.left,LeftPane::Hidden);assert!(hidden.right);
        let right_hidden=PaneVisibility::from_state(input(Some((false,false)),true,true));
        assert_eq!(right_hidden.left,LeftPane::Collections);assert!(!right_hidden.right);
        let mut library=input(None,false,false);library.reading=false;
        assert_eq!(PaneVisibility::from_state(library).left,LeftPane::Collections);
        let visible=ordinary_pdf.widths(D,1100.);
        let left=PointerPress::begin(Edge::Left,400.,1100.,visible,D,ordinary_pdf,true).unwrap();
        assert_eq!(left.update(450.,1100.,ordinary_pdf,true),Some(Widths{left:250.,right:320.}));
        assert_eq!(left.update(480.,1100.,ordinary_pdf,true),Some(Widths{left:280.,right:320.}));
        assert_eq!(left.update(480.,1100.,ordinary_pdf,true),Some(Widths{left:280.,right:320.}));
        assert!(left.update(450.,1100.,hidden,true).is_none());
        assert!(left.update(450.,1200.,ordinary_pdf,true).is_none());
        assert!(left.update(450.,1100.,ordinary_pdf,false).is_none());
        let right=PointerPress::begin(Edge::Right,780.,1100.,visible,D,ordinary_pdf,true).unwrap();
        assert_eq!(right.update(730.,1100.,ordinary_pdf,true),Some(Widths{left:200.,right:370.}));
        assert!(right.update(730.,1100.,right_hidden,true).is_none());
        assert!(PointerPress::begin(Edge::Left,400.,1100.,hidden.widths(D,1100.),D,hidden,true).is_none());
    }
    #[test]fn publication_and_pdf_switch_keep_requested_width_and_never_double_count_navigation(){
        let publication=PaneVisibility::from_state(input(None,true,true));
        assert_eq!(publication.left,LeftPane::Collections);assert!(publication.right&&publication.rail);
        let total=1000.-NAV_RAIL-publication.rail_width();
        let first=publication.widths(D,total);let resized=D.dragged(Edge::Right,first,total,-55.);
        let pdf=PaneVisibility::from_state(input(Some((true,true)),true,false));
        let projected=pdf.widths(resized,total);assert_eq!(pdf.left,LeftPane::Collections);
        assert_eq!(projected,publication.widths(resized,total));
        assert_eq!(projected.reader_fit_width(total),(total-projected.left-projected.right-40.).max(220.));
        let center=total-projected.left-projected.right;
        let nav=pdf_navigation_width(center,true);
        assert_eq!(projected.pdf_document_fit_width(total,false),projected.reader_fit_width(total));
        assert_eq!(projected.pdf_document_fit_width(total,true),(center-nav-40.).max(220.));
        for center in [0.,120.,180.,280.,600.,1400.]{
            assert_eq!(pdf_navigation_width(center,false),0.);
            let width=pdf_navigation_width(center,true);
            assert!(width>=0.&&width<=220.&&width<=(center-120.).max(0.));
        }
        let mut picker=input(Some((true,true)),false,true);picker.citation_picker=true;
        assert_eq!(PaneVisibility::from_state(picker).left,LeftPane::Collections);
        let mut results=input(None,false,true);results.results=true;
        let p=PaneVisibility::from_state(results);assert!(!p.right&&!p.rail);
        assert_eq!(p.widths(resized,1000.-NAV_RAIL).right,0.);
        let mut library=input(None,false,true);library.reading=false;
        assert_eq!(PaneVisibility::from_state(library).left,LeftPane::Collections);
    }

}
