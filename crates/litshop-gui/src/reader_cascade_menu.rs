//! Owner-local two-level context menu for reader tabs. Unlike the generic
//! third-party popup, hover selection is based on measured pointer trajectory
//! between a parent row and its actually placed submenu. Other menus remain
//! on gpui-component unchanged.
use super::*;
use crate::submenu_aim::{self as aim,Decision,MenuAim,OpenSubmenu};
use gpui::{anchored,canvas,deferred,AnyElement,App,Bounds,Corner,FocusHandle,KeyDownEvent,
    MouseDownEvent,MouseMoveEvent,Pixels,Point,SharedString};
use gpui_component::{ActiveTheme,Icon,IconName,Sizable as _,StyledExt};
use std::{cell::RefCell,rc::Rc,time::{Duration,Instant}};

type Handler=Rc<dyn Fn(&mut Window,&mut App)>;
pub(super) enum MenuItem{
    Action{label:SharedString,disabled:bool,handler:Handler},
    Submenu{label:SharedString,disabled:bool,items:Vec<MenuItem>},
    Separator,
}
impl MenuItem{
    pub(super) fn action(label:impl Into<SharedString>,disabled:bool,handler:impl Fn(&mut Window,&mut App)+'static)->Self{
        Self::Action{label:label.into(),disabled,handler:Rc::new(handler)}
    }
    pub(super) fn submenu(label:impl Into<SharedString>,disabled:bool,items:Vec<MenuItem>)->Self{
        Self::Submenu{label:label.into(),disabled,items}
    }
    pub(super) fn separator()->Self{Self::Separator}
    fn selectable(&self)->bool{match self{
        Self::Action{disabled,..}=>!*disabled,
        Self::Submenu{disabled,items,..}=>!*disabled&&items.iter().any(MenuItem::selectable),
        Self::Separator=>false,
    }}
}
fn point(p:Point<Pixels>)->aim::Point{aim::Point{x:f32::from(p.x),y:f32::from(p.y)}}
fn rect(b:Bounds<Pixels>)->aim::Rect{
    aim::Rect{left:f32::from(b.left()),top:f32::from(b.top()),right:f32::from(b.right()),bottom:f32::from(b.bottom())}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Level{Parent,Child(usize)}
#[derive(Clone,Default)]
struct Geometry{
    parent:Option<aim::Rect>,parent_rows:Vec<Option<aim::Rect>>,
    child_owner:Option<usize>,child:Option<aim::Rect>,child_rows:Vec<Option<aim::Rect>>,
}
impl Geometry{
    fn row(&self,level:Level,index:usize)->Option<aim::Rect>{
        match level{Level::Parent=>self.parent_rows.get(index).copied().flatten(),
            Level::Child(owner) if self.child_owner==Some(owner)=>self.child_rows.get(index).copied().flatten(),_=>None}
    }
    fn panel(&self,level:Level)->Option<aim::Rect>{
        match level{Level::Parent=>self.parent,Level::Child(owner) if self.child_owner==Some(owner)=>self.child,_=>None}
    }
    fn row_under(&self,level:Level,p:aim::Point,items:&[MenuItem])->Option<usize>{
        if !self.panel(level)?.contains(p){return None;}
        items.iter().enumerate().find_map(|(i,item)|(item.selectable()&&self.row(level,i).is_some_and(|r|r.contains(p))).then_some(i))
    }
    fn open_submenu(&self,owner:usize)->Option<OpenSubmenu>{
        Some(OpenSubmenu{row:owner,parent:self.row(Level::Parent,owner)?,child:self.panel(Level::Child(owner))?})
    }
}

pub(super) struct CascadeMenu{
    root:PathBuf,tab_key:String,tab_order:Vec<String>,items:Vec<MenuItem>,origin:Point<Pixels>,started:Instant,open:bool,
    focus:FocusHandle,previous_focus:Option<FocusHandle>,
    parent_selected:Option<usize>,child_selected:Option<usize>,keyboard_child:bool,
    parent_scroll:gpui::ScrollHandle,child_scroll:gpui::ScrollHandle,
    geometry:Rc<RefCell<Geometry>>,aim:MenuAim,
}
impl CascadeMenu{
    pub(super) fn open(root:PathBuf,tab_key:String,tab_order:Vec<String>,items:Vec<MenuItem>,origin:Point<Pixels>,window:&mut Window,cx:&mut App)->Entity<Self>{
        let previous_focus=window.focused(cx);
        let entity=cx.new(|cx|Self{root,tab_key,tab_order,items,origin,started:Instant::now(),open:true,
            focus:cx.focus_handle(),previous_focus,parent_selected:None,child_selected:None,keyboard_child:false,
            parent_scroll:Default::default(),child_scroll:Default::default(),geometry:Default::default(),aim:Default::default()});
        entity.read(cx).focus.focus(window);
        entity
    }
    pub(super) fn is_open(&self)->bool{self.open}
    pub(super) fn matches(&self,root:&std::path::Path,tab_order:&[String])->bool{
        self.root==root&&self.tab_order==tab_order&&tab_order.contains(&self.tab_key)
    }
    pub(super) fn dismiss(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if !self.open{return;}
        self.open=false;self.aim.reset();self.parent_selected=None;self.child_selected=None;
        // Do not steal focus from a different owner dialog already opened.
        if self.focus.contains_focused(window,cx){
            if let Some(previous)=self.previous_focus.as_ref(){previous.focus(window);}
        }
        cx.notify();
    }
    fn now(&self)->u64{self.started.elapsed().as_millis().min(u64::MAX as u128) as u64}
    fn child_items(&self,owner:usize)->Option<&[MenuItem]>{
        match self.items.get(owner)?{MenuItem::Submenu{items,disabled:false,..}=>Some(items),_=>None}
    }
    fn selected_child_owner(&self)->Option<usize>{self.parent_selected.filter(|owner|self.child_items(*owner).is_some())}
    fn select_parent(&mut self,index:usize,cx:&mut Context<Self>){
        if !self.items.get(index).is_some_and(MenuItem::selectable){return;}
        if self.parent_selected!=Some(index){
            self.parent_selected=Some(index);self.child_selected=None;self.keyboard_child=false;
            self.child_scroll=Default::default();cx.notify();
        }
    }
    fn apply_motion(&mut self,decision:Decision,window:&Window,cx:&mut Context<Self>){
        match decision{
            Decision::Keep=>{}
            Decision::Select(index)=>{self.select_parent(index,cx);}
            Decision::Hold{ticket,deadline_ms}=>{
                let delay=deadline_ms.saturating_sub(self.now()).saturating_add(2);
                let executor=cx.background_executor().clone();
                cx.spawn_in(window,async move|weak,cx|{
                    executor.timer(Duration::from_millis(delay)).await;
                    let _=cx.update(|window,app|weak.update(app,|this,cx|{
                        if !this.open||!window.is_window_active()||!this.focus.contains_focused(window,cx){return;}
                        let p=point(window.mouse_position());let g=this.geometry.borrow().clone();
                        let candidate=g.row_under(Level::Parent,p,&this.items);
                        let open=this.selected_child_owner().and_then(|owner|g.open_submenu(owner));
                        let now=this.now();let decision=this.aim.expire(ticket,now,p,candidate,open);
                        if let Decision::Select(index)=decision{this.select_parent(index,cx);}
                    }));
                }).detach();
            }
        }
    }
    fn mouse_move(&mut self,p:Point<Pixels>,window:&Window,cx:&mut Context<Self>){
        if !self.open{return;}
        let p=point(p);let g=self.geometry.borrow().clone();
        let child_owner=self.selected_child_owner();
        let open=child_owner.and_then(|owner|g.open_submenu(owner));
        let child_hit=child_owner.is_some_and(|owner|g.panel(Level::Child(owner)).is_some_and(|r|r.contains(p)));
        if child_hit{
            let owner=child_owner.expect("child hit");
            let index=self.child_items(owner).and_then(|items|g.row_under(Level::Child(owner),p,items));
            let now=self.now();let _=self.aim.motion(p,now,None,open);
            if self.child_selected!=index||!self.keyboard_child{
                self.child_selected=index;self.keyboard_child=true;cx.notify();
            }
            return;
        }
        if self.keyboard_child||self.child_selected.is_some(){self.keyboard_child=false;self.child_selected=None;cx.notify();}
        let candidate=g.row_under(Level::Parent,p,&self.items);
        let now=self.now();let decision=self.aim.motion(p,now,candidate,open);
        self.apply_motion(decision,window,cx);
    }
    fn click_outside(&mut self,p:Point<Pixels>,window:&mut Window,cx:&mut Context<Self>){
        if !self.open{return;}
        let p=point(p);
        let inside={let g=self.geometry.borrow();g.parent.is_some_and(|r|r.contains(p))
            ||self.selected_child_owner().is_some_and(|owner|g.panel(Level::Child(owner)).is_some_and(|r|r.contains(p)))};
        if !inside{self.dismiss(window,cx);cx.stop_propagation();}
    }
    fn activate(&mut self,level:Level,index:usize,window:&mut Window,cx:&mut Context<Self>){
        if !self.open{return;}
        self.aim.reset(); // a click never waits behind hover aim
        let item=match level{
            Level::Parent=>self.items.get(index),
            Level::Child(owner) if self.parent_selected==Some(owner)=>self.child_items(owner).and_then(|items|items.get(index)),
            _=>None,
        };
        let handler=match item{
            Some(MenuItem::Action{disabled:false,handler,..})=>Some(handler.clone()),
            Some(MenuItem::Submenu{disabled:false,..}) if level==Level::Parent=>{
                self.select_parent(index,cx);
                let now=self.now();let _=self.aim.motion(point(window.mouse_position()),now,Some(index),None);None
            }
            _=>None,
        };
        if let Some(handler)=handler{self.dismiss(window,cx);handler(window,cx);}
    }
    fn next_index(items:&[MenuItem],current:Option<usize>,backward:bool)->Option<usize>{
        let n=items.len();if n==0{return None;}
        let start=current.unwrap_or(if backward{0}else{n-1});
        (1..=n).map(|step|if backward{(start+n-step%n)%n}else{(start+step)%n})
            .find(|i|items[*i].selectable())
    }
    fn keyboard(&mut self,key:&KeyDownEvent,window:&mut Window,cx:&mut Context<Self>){
        if !self.open{return;}
        let name=key.keystroke.key.as_str();
        match name{
            "escape"=>self.dismiss(window,cx),
            "up"|"down"=>{
                self.aim.reset();
                if self.keyboard_child{
                    if let Some(owner)=self.selected_child_owner(){
                        let next=self.child_items(owner).and_then(|items|Self::next_index(items,self.child_selected,name=="up"));
                        self.child_selected=next;if let Some(i)=next{self.child_scroll.scroll_to_item(i);}cx.notify();
                    }
                }else if let Some(index)=Self::next_index(&self.items,self.parent_selected,name=="up"){
                    self.select_parent(index,cx);self.parent_scroll.scroll_to_item(index);cx.notify();
                }
            }
            "right"=>{
                self.aim.reset();
                if let Some(owner)=self.selected_child_owner(){
                    self.keyboard_child=true;self.child_selected=self.child_items(owner).and_then(|items|Self::next_index(items,None,false));
                    if let Some(i)=self.child_selected{self.child_scroll.scroll_to_item(i);}cx.notify();
                }
            }
            "left"=>{
                self.aim.reset();
                if self.keyboard_child{self.keyboard_child=false;self.child_selected=None;cx.notify();}
            }
            "enter"=>{
                self.aim.reset();
                if self.keyboard_child{
                    if let (Some(owner),Some(index))=(self.selected_child_owner(),self.child_selected){self.activate(Level::Child(owner),index,window,cx);}
                }else if let Some(index)=self.parent_selected{
                    if self.child_items(index).is_some(){
                        self.keyboard_child=true;self.child_selected=self.child_items(index).and_then(|items|Self::next_index(items,None,false));cx.notify();
                    }else{self.activate(Level::Parent,index,window,cx);}
                }
            }
            _=>return,
        }
        cx.stop_propagation();
    }
    fn row(&self,item:&MenuItem,level:Level,index:usize,active:bool,geometry:Rc<RefCell<Geometry>>,cx:&mut Context<Self>)->Div{
        if matches!(item,MenuItem::Separator){
            return div().h(px(1.)).my_1().bg(cx.theme().border);
        }
        let (label,submenu)=match item{
            MenuItem::Action{label,..}=>(label.clone(),false),
            MenuItem::Submenu{label,..}=>(label.clone(),true),
            MenuItem::Separator=>unreachable!(),
        };
        let enabled=item.selectable();
        let active=enabled&&active;
        let color=if !enabled{cx.theme().muted_foreground}else if active{cx.theme().accent_foreground}else{cx.theme().popover_foreground};
        let highlight=cx.theme().accent;
        let measure=canvas(|_,_,_|(),move|bounds,_,_,_|{
            let mut g=geometry.borrow_mut();
            let rows=match level{Level::Parent=>&mut g.parent_rows,Level::Child(owner) if g.child_owner==Some(owner)=>&mut g.child_rows,_=>return};
            if let Some(slot)=rows.get_mut(index){*slot=Some(rect(bounds));}
        }).absolute().inset_0();
        // Only the selected state paints hover. An intervening candidate
        // inside the safe cone must not flash a second active row.
        div().relative().w_full().h(px(26.)).flex_shrink_0().child(
            div().id((match level{Level::Parent=>"reader-menu-parent",Level::Child(_)=>"reader-menu-child"},index))
                .size_full().flex().items_center().gap_2().px_2().rounded(cx.theme().radius.min(px(8.)))
                .text_sm().text_color(color).when(active,|d|d.bg(highlight))
                .when(enabled,|d|d.cursor_pointer()
                    .on_click(cx.listener(move|this,_,window,cx|this.activate(level,index,window,cx))))
                .child(div().id("reader-menu-label").flex_1().min_w_0().truncate().child(label.clone())
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(label.clone()).build(window,cx)))
                .children(submenu.then(||Icon::new(IconName::ChevronRight).xsmall())))
            .child(measure)
    }
    fn panel(&self,items:&[MenuItem],level:Level,selected:Option<usize>,width:f32,max_height:f32,geometry:Rc<RefCell<Geometry>>,cx:&mut Context<Self>)->Div{
        let bounds=geometry.clone();
        let measure=canvas(|_,_,_|(),move|b,_,_,_|{
            let mut g=bounds.borrow_mut();
            match level{Level::Parent=>g.parent=Some(rect(b)),Level::Child(owner) if g.child_owner==Some(owner)=>g.child=Some(rect(b)),_=>{}}
        }).absolute().inset_0();
        let scroll=match level{Level::Parent=>&self.parent_scroll,Level::Child(_)=>&self.child_scroll};
        div().relative().w(px(width)).max_h(px(max_height)).popover_style(cx).occlude().flex().flex_col().p_1()
            .child(div().id(match level{Level::Parent=>"reader-menu-parent-list",Level::Child(_)=>"reader-menu-child-list"})
                .min_h_0().min_w_0().flex().flex_col().gap_0p5().overflow_y_scroll().track_scroll(scroll)
                .children(items.iter().enumerate().map(|(index,item)|self.row(item,level,index,selected==Some(index),geometry.clone(),cx))))
            .child(measure)
    }
}
impl Render for CascadeMenu{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        if !self.open{return div().into_any_element();}
        let viewport=window.viewport_size();
        let width=f32::from(viewport.width);let height=f32::from(viewport.height);
        let parent_width=(width-16.).clamp(1.,220.);
        let child_width=(width-16.).clamp(1.,260.);
        let max_height=(height-16.).max(1.);
        let child_owner=self.selected_child_owner();
        let previous=self.geometry.borrow().clone();
        let child_len=child_owner.and_then(|owner|self.child_items(owner)).map_or(0,|items|items.len());
        let geometry=Rc::new(RefCell::new(Geometry{parent_rows:vec![None;self.items.len()],child_owner,
            child_rows:vec![None;child_len],..Default::default()}));
        self.geometry=geometry.clone();
        let parent=anchored().position(self.origin).snap_to_window_with_margin(px(8.))
            .child(self.panel(&self.items,Level::Parent,self.parent_selected,parent_width,max_height,geometry.clone(),cx));
        // Use the previously measured anchor row to place the next child;
        // snapping supplies actual geometry to the pointer reducer. An
        // active layout change schedules one new paint when needed.
        let child=child_owner.and_then(|owner|{
            let row=previous.row(Level::Parent,owner)?;
            let right_space=width-8.-row.right;let left_space=row.left-8.;
            let right=right_space>=child_width||right_space>=left_space;
            let x=if right{row.right}else{row.left};
            Some(anchored().position(gpui::point(px(x),px(row.top))).anchor(if right{Corner::TopLeft}else{Corner::TopRight})
                .snap_to_window_with_margin(px(8.)).child(self.panel(self.child_items(owner)?,Level::Child(owner),
                    self.child_selected,child_width,max_height,geometry.clone(),cx)))
        });
        let weak=cx.weak_entity();let resize_weak=weak.clone();let move_weak=weak.clone();
        let previous_anchor=child_owner.and_then(|owner|previous.row(Level::Parent,owner));
        let capture=canvas(|_,_,_|(),move|_,_,window,app|{
            if child_owner.is_some()&&previous_anchor!=child_owner.and_then(|owner|geometry.borrow().row(Level::Parent,owner)){
                let _=resize_weak.update(app,|_,cx|cx.notify());
            }
            window.on_mouse_event(move|event:&MouseMoveEvent,phase,window,app|{
                if phase.capture(){let _=move_weak.update(app,|this,cx|this.mouse_move(event.position,window,cx));}
            });
            window.on_mouse_event(move|event:&MouseDownEvent,phase,window,app|{
                if phase.capture(){let _=weak.update(app,|this,cx|this.click_outside(event.position,window,cx));}
            });
        }).absolute().inset_0();
        deferred(anchored().position(gpui::point(px(0.),px(0.))).child(
            div().id("reader-cascade-menu").w(viewport.width).h(viewport.height).occlude().relative()
                .track_focus(&self.focus).on_key_down(cx.listener(Self::keyboard))
                .child(parent).children(child).child(capture)))
            .with_priority(1).into_any_element()
    }
}


// The ordinary editor is a real last tab, not a literature attachment.
pub(super) fn editable_menu_key(tab:uuid::Uuid)->String{format!("ordinary-editor:{tab}")}
fn context_tab_order(mut readers:Vec<String>,editor:Option<uuid::Uuid>)->Vec<String>{
    readers.extend(editor.map(editable_menu_key));readers
}
impl Workbench{
    pub(super) fn reader_cascade_order(&self)->Vec<String>{
        context_tab_order(self.tabs.items.iter().map(reader_tabs::Location::key).collect(),self.editable_text.stamp())
    }
    fn reader_cascade_current(&self,menu:&CascadeMenu)->bool{
        self.mode==WorkbenchMode::Library&&self.profiles.superseded_target().is_none()&&!self.pending_native_review()
            &&menu.is_open()&&menu.matches(&self.root,&self.reader_cascade_order())
    }
    pub(super) fn reader_cascade_menu_view(&self,cx:&App)->Option<Entity<CascadeMenu>>{
        self.reader_cascade_menu.as_ref().filter(|view|self.reader_cascade_current(view.read(cx))).cloned()
    }
    pub(super) fn retire_reader_cascade_menu(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.reader_cascade_menu.as_ref().is_some_and(|view|!self.reader_cascade_current(view.read(cx))){
            if let Some(view)=self.reader_cascade_menu.take(){view.update(cx,|menu,cx|menu.dismiss(window,cx));}
        }
    }
}

#[cfg(test)]
mod tests{
    #[test]fn context_order_includes_exact_ordinary_editor_and_rejects_replacement(){
        let readers=vec!["unit:attachment:1:publication:false".to_owned(),"other:attachment:1:pdf:original".to_owned()];
        let tab=uuid::Uuid::new_v4();let replacement=uuid::Uuid::new_v4();
        let order=super::context_tab_order(readers.clone(),Some(tab));
        assert_eq!(&order[..2],readers.as_slice());
        assert_eq!(order.last(),Some(&super::editable_menu_key(tab)));
        assert_ne!(order,super::context_tab_order(readers.clone(),Some(replacement)));
        assert_ne!(order,super::context_tab_order(readers.clone(),None));
        let mut reversed=readers;reversed.reverse();
        assert_ne!(order,super::context_tab_order(reversed,Some(tab)));
        assert_eq!(super::context_tab_order(vec![],Some(tab)),vec![super::editable_menu_key(tab)]);
    }
    use super::*;
    fn rectangle(left:f32,top:f32,right:f32,bottom:f32)->aim::Rect{aim::Rect{left,top,right,bottom}}
    #[test]fn actual_row_geometry_ignores_disabled_separator_clipped_and_wrong_child(){
        let items=vec![MenuItem::action("first",false,|_,_|{}),MenuItem::separator(),
            MenuItem::action("disabled",true,|_,_|{}),MenuItem::action("last",false,|_,_|{})];
        let g=Geometry{parent:Some(rectangle(10.,10.,110.,80.)),parent_rows:vec![
            Some(rectangle(10.,10.,110.,30.)),Some(rectangle(10.,30.,110.,40.)),
            Some(rectangle(10.,40.,110.,60.)),Some(rectangle(10.,60.,110.,90.))],
            child_owner:Some(3),child:Some(rectangle(110.,40.,230.,100.)),child_rows:vec![Some(rectangle(110.,40.,230.,60.))]};
        assert_eq!(g.row_under(Level::Parent,aim::Point{x:40.,y:20.},&items),Some(0));
        assert_eq!(g.row_under(Level::Parent,aim::Point{x:40.,y:35.},&items),None);
        assert_eq!(g.row_under(Level::Parent,aim::Point{x:40.,y:50.},&items),None);
        assert_eq!(g.row_under(Level::Parent,aim::Point{x:40.,y:70.},&items),Some(3));
        assert_eq!(g.row_under(Level::Parent,aim::Point{x:40.,y:85.},&items),None);
        assert!(g.open_submenu(0).is_none());
        assert_eq!(g.open_submenu(3).unwrap().child,rectangle(110.,40.,230.,100.));
        assert_eq!(CascadeMenu::next_index(&items,None,false),Some(0));
        assert_eq!(CascadeMenu::next_index(&items,Some(0),false),Some(3));
        assert_eq!(CascadeMenu::next_index(&items,Some(0),true),Some(3));
    }
}
