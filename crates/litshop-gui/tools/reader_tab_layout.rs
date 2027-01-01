//! Native strip regression probe: run with rustc --test against the locked taffy 0.9 rlib.
//! Verifies the GPUI toolbar topology as well as the resolved flex geometry.
use taffy::prelude::*;

fn strip_width(width: f32, duplicate: bool) -> f32 {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let fixed = |w: f32| Style { size: Size { width: length(w), height: length(32.) }, flex_shrink: 0., ..Default::default() };
    let flex = Style { flex_grow: 1., flex_shrink: 1., flex_basis: length(0.), min_size: Size {width:length(0.), height:auto()}, ..Default::default() };
    let library = tree.new_leaf(fixed(200.)).unwrap();
    let content = tree.new_leaf(flex.clone()).unwrap();
    let service = tree.new_leaf(fixed(28.)).unwrap();
    let mut children = vec![library,content];
    if duplicate {children.push(tree.new_leaf(flex).unwrap());}
    children.push(service);
    let row=tree.new_with_children(Style {
        size: Size { width:length(width), height:length(36.) },
        gap: Size {width:length(4.), height:length(0.)},
        padding: Rect { left:length(8.),right:length(8.),top:length(0.),bottom:length(0.) },
        ..Default::default()
    }, &children).unwrap();
    tree.compute_layout(row,Size::MAX_CONTENT).unwrap();
    tree.layout(content).unwrap().size.width
}

#[test]
fn open_readers_consume_all_space_between_library_and_services() {
    let source=include_str!("../src/desktop_ui.rs");
    let row=source.split_once("self.render_reader_tabs(cx)").unwrap().1
        .split_once("desktop-services").unwrap().0;
    assert!(row.starts_with(".unwrap_or_else(||div().flex_1()))"), "toolbar must have one flexible strip or placeholder");
    assert_eq!(row.matches("flex_1").count(),1,"a competing spacer halves the visible strip");
    for w in [640.,1024.,1280.,1920.] {
        let free=w-200.-28.-16.-8.;
        assert_eq!(strip_width(w,false),free);
        assert_eq!(strip_width(w,true), (free-4.)/2.);
    }
}
