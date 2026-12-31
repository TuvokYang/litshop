//! One document/tab owns its history. Ordinary wheel scrolling never creates a checkpoint.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub page: u32,
    pub offset_millionths: u32,
    pub zoom: u32,
    pub fit: bool,
}
#[derive(Default)]
pub struct History {
    back: VecDeque<View>,
    forward: VecDeque<View>,
}
#[derive(Clone, Copy)]
pub enum Direction { Back, Forward }
const LIMIT: usize = 64;
fn push(stack: &mut VecDeque<View>, v: View) {
    if stack.back() == Some(&v) {return;}
    if stack.len() == LIMIT {stack.pop_front();}
    stack.push_back(v);
}
impl History {
    pub fn visit(&mut self, previous: View) {
        push(&mut self.back, previous);
        self.forward.clear();
    }
    pub fn target(&self, direction: Direction) -> Option<View> {
        match direction {Direction::Back => &self.back, Direction::Forward => &self.forward}.back().copied()
    }
    /// Commit only after the reader accepted the navigation.
    pub fn moved(&mut self, direction: Direction, previous: View) {
        let (src, dst) = match direction {
            Direction::Back => (&mut self.back, &mut self.forward),
            Direction::Forward => (&mut self.forward, &mut self.back),
        };
        if src.pop_back().is_some() {push(dst, previous);}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn view(page:u32, offset_millionths:u32, zoom:u32)->View{View{page,offset_millionths,zoom,fit:false}}
    #[test]
    fn returns_to_scroll_position_and_zoom_and_branches_on_new_jump(){
        let mut h=History::default();
        let a=view(3,785000,125);let b=view(17,1400,90);let c=view(2,0,90);
        h.visit(a);
        assert_eq!(h.target(Direction::Back),Some(a));
        h.moved(Direction::Back,b);
        assert_eq!(h.target(Direction::Forward),Some(b));
        h.moved(Direction::Forward,a);
        assert_eq!(h.target(Direction::Back),Some(a));
        h.moved(Direction::Back,b);h.visit(c);
        assert_eq!(h.target(Direction::Forward),None);
    }
    #[test]
    fn bounded_and_not_duplicated(){
        let mut h=History::default();
        for page in 1..=100 {h.visit(view(page,0,100));h.visit(view(page,0,100));}
        assert_eq!(h.back.len(),LIMIT);assert_eq!(h.back.front().unwrap().page,37);
    }
}
