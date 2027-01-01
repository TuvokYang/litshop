//! Measured, host-local vertical layout for the library sidebar.
//! Closed sections retain their preferred weights, never their body height.
pub(crate) const HEADER:f32=28.;
pub(super) const HANDLE:f32=6.;
const MIN_BODY:[f32;3]=[96.,114.,88.];
pub(super) const TREE:usize=0;
pub(crate) const TAGS:usize=1;
pub(super) const ITEMS:usize=2;
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct SectionState{
    pub tags_open:bool,pub items_open:bool,
    pub wide:[f32;3],pub compact:[f32;3],
}
impl Default for SectionState{
    fn default()->Self{Self{tags_open:true,items_open:true,wide:[0.72,0.28,0.],compact:[0.43,0.19,0.38]}}
}
impl SectionState{
    pub fn open(self,tree:bool,compact:bool)->[bool;3]{[tree,self.tags_open,compact&&self.items_open]}
    pub fn weights(self,compact:bool)->[f32;3]{if compact{self.compact}else{self.wide}}
    pub fn update(&mut self,compact:bool,weights:[f32;3]){if compact{self.compact=weights}else{self.wide=weights}}
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct Layout{
    pub present:[bool;3],pub open:[bool;3],pub weights:[f32;3],
    pub minimum:f32,pub free:f32,pub height:f32,
    pub section_heights:[f32;3],pub handles:[Option<(usize,f32)>;3],
}
impl Layout{
    pub fn new(compact:bool,open:[bool;3],mut weights:[f32;3],height:f32)->Self{
        let present=[true,true,compact];
        let open=std::array::from_fn(|i|present[i]&&open[i]);
        for w in &mut weights{if !w.is_finite()||*w<0.{*w=0.;}}
        if (0..3).filter(|&i|open[i]).map(|i|weights[i]).sum::<f32>()<=f32::EPSILON{
            for i in 0..3{if open[i]{weights[i]=1.;}}
        }
        let count=open.iter().filter(|&&on|on).count();
        let minimum=(0..3).map(|i|if present[i]{HEADER+if open[i]{MIN_BODY[i]}else{0.}}else{0.}).sum::<f32>()
            +count.saturating_sub(1)as f32*HANDLE;
        let height=if height.is_finite(){height.max(minimum)}else{minimum};
        let free=(height-minimum).max(0.);
        let sum=(0..3).filter(|&i|open[i]).map(|i|weights[i]).sum::<f32>();
        let section_heights=std::array::from_fn(|i|if !present[i]{0.}else if open[i]{HEADER+MIN_BODY[i]+free*weights[i]/sum}else{HEADER});
        let mut handles=[None;3];let mut top=0.;
        for i in 0..3{
            top+=section_heights[i];
            if open[i]{if let Some(next)=((i+1)..3).find(|&j|open[j]){handles[i]=Some((next,top));top+=HANDLE;}}
        }
        Self{present,open,weights,minimum,free,height,section_heights,handles}
    }
    pub fn basis(&self,i:usize)->f32{if self.present[i]{HEADER+if self.open[i]{MIN_BODY[i]}else{0.}}else{0.}}
    /// Match the pure geometry exactly with CSS/Taffy flex allocation. The
    /// factor sum exceeds one (CSS otherwise may leave free space unfilled).
    pub fn grow(&self,i:usize)->f32{
        if !self.open[i]{return 0.;}
        let sum=(0..3).filter(|&j|self.open[j]).map(|j|self.weights[j]).sum::<f32>();
        10.*self.weights[i]/sum
    }
    pub fn hit(&self,bounds:[f32;4],clip:[f32;4],point:[f32;2])->Option<usize>{
        let [x,y]=point;
        if !bounds.into_iter().chain(clip).chain(point).all(f32::is_finite){return None;}
        if x<bounds[0].max(clip[0])||x>=bounds[2].min(clip[2])||y<bounds[1].max(clip[1])||y>=bounds[3].min(clip[3]){return None;}
        let local=y-bounds[1];
        (0..3).find(|&i|self.handles[i].is_some_and(|(_,top)|local>=top&&local<top+HANDLE))
    }
    pub fn resized(&self,i:usize,delta:f32)->Option<[f32;3]>{
        let (next,_)=self.handles.get(i).copied().flatten()?;
        if self.free<=0.||!delta.is_finite(){return None;}
        let sum=(0..3).filter(|&j|self.open[j]).map(|j|self.weights[j]).sum::<f32>();
        let mut weights=self.weights;
        let change=(delta*sum/self.free).clamp(-weights[i],weights[next]);
        weights[i]+=change;weights[next]-=change;
        Some(weights)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn assert_layout(layout:Layout){
        let handles=layout.handles.iter().flatten().count()as f32*HANDLE;
        if layout.open.iter().any(|&v|v){
            assert!((layout.section_heights.iter().sum::<f32>()+handles-layout.height).abs()<0.01);
        }
        for i in 0..3{assert!(layout.section_heights[i]+0.001>=layout.basis(i));}
    }
    #[test]
    fn compact_wide_and_collapsed_sections_do_not_overlap_or_lose_weights(){
        let state=SectionState::default();
        for compact in [false,true]{for mask in 0..8{
            let open=std::array::from_fn(|i|mask&(1<<i)!=0);
            for height in [160.,480.,850.]{
                let layout=Layout::new(compact,open,state.weights(compact),height);
                assert_layout(layout);
                assert_eq!(layout.present[ITEMS],compact);
                assert_eq!(layout.handles.iter().flatten().count(),layout.open.iter().filter(|&&v|v).count().saturating_sub(1));
                if !compact{assert_eq!(layout.section_heights[ITEMS],0.);}
                assert!(layout.height>=layout.minimum);
            }
        }}
        assert_eq!(state.weights(true),[0.43,0.19,0.38]);
    }
    #[test]
    fn independent_separator_moves_only_adjacent_open_sections_and_clamps(){
        let state=SectionState::default();let layout=Layout::new(true,[true;3],state.compact,800.);
        let moved=Layout::new(true,[true;3],layout.resized(TREE,40.).unwrap(),800.);
        assert!((moved.section_heights[TREE]-layout.section_heights[TREE]-40.).abs()<0.01);
        assert!((moved.section_heights[TAGS]-layout.section_heights[TAGS]+40.).abs()<0.01);
        assert!((moved.section_heights[ITEMS]-layout.section_heights[ITEMS]).abs()<0.01);
        let end=Layout::new(true,[true;3],layout.resized(TAGS,-10000.).unwrap(),800.);
        assert!((end.section_heights[TAGS]-end.basis(TAGS)).abs()<0.01);
        let closed=Layout::new(true,[true,false,true],state.compact,800.);
        assert_eq!(closed.handles[TREE].unwrap().0,ITEMS);
        let updated=Layout::new(true,[true,false,true],closed.resized(TREE,40.).unwrap(),800.);
        assert_eq!(updated.section_heights[TAGS],HEADER);
        assert_eq!(updated.weights[TAGS],state.compact[TAGS]);
        let reopened=Layout::new(true,[true;3],updated.weights,800.);
        assert_layout(reopened);
        assert_eq!(state.wide,[0.72,0.28,0.]);
    }
    #[test]
    fn measured_hit_is_clipped_and_no_room_cannot_move(){
        let layout=Layout::new(true,[true;3],SectionState::default().compact,800.);
        let bounds=[25.,100.,225.,900.];let y=100.+layout.handles[TREE].unwrap().1+2.;
        assert_eq!(layout.hit(bounds,bounds,[50.,y]),Some(TREE));
        assert_eq!(layout.hit(bounds,[25.,100.,225.,y-1.],[50.,y]),None);
        assert_eq!(layout.hit(bounds,bounds,[0.,y]),None);
        assert_eq!(layout.hit(bounds,bounds,[50.,y+HANDLE]),None);
        let tight=Layout::new(true,[true;3],SectionState::default().compact,10.);
        assert_eq!(tight.free,0.);assert!(tight.resized(TREE,30.).is_none());
        assert_layout(tight);
    }
}
