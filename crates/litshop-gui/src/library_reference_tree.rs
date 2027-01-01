//! Native literature navigation: collection definitions are folders; a
//! displayed unit leaf is a reference to an existing unit, not a copy.
//! SQLite pages are loaded on explicit expansion/pagination, never on render.
use super::*;
use litshop_core::{DesktopCursor,DesktopSort,ItemSummary};
use std::sync::Arc;

const PAGE:usize=64;
const REFRESH_VISIBLE_LIMIT:usize=16;
#[derive(Clone,Debug)]
struct ReferencePage{
    leaves:Vec<ItemSummary>,
    next:Option<DesktopCursor>,
}
pub(super) struct ReferenceTree{
    root_open:bool,
    epoch:Option<Arc<()>>,
    stamp:u64,
    expanded:BTreeSet<String>,
    pages:BTreeMap<String,ReferencePage>,
}
impl Default for ReferenceTree{
    fn default()->Self{Self{root_open:true,epoch:None,stamp:0,expanded:BTreeSet::new(),pages:BTreeMap::new()}}
}
impl ReferenceTree{
    fn bound(&self,epoch:&Arc<()>)->bool{self.epoch.as_ref().is_some_and(|e|Arc::ptr_eq(e,epoch))}
    fn current(&self,epoch:&Arc<()>,stamp:u64)->bool{self.bound(epoch)&&self.stamp==stamp}
    fn advance(&mut self){self.stamp=self.stamp.wrapping_add(1);}
    /// A committed refresh invalidates EVERY member cursor, even if the
    /// organization revision is unchanged (unit metadata may have changed).
    /// Keep valid folder expansion, refresh a bounded previous working set.
    pub(super) fn rebind(&mut self,epoch:&Arc<()>,org:&LibraryOrganization)->Vec<String>{
        if !self.bound(epoch){
            self.root_open=true;self.expanded.clear();self.pages.clear();
            self.epoch=Some(epoch.clone());
        }
        let live=org.collections.iter().filter(|c|!c.deleted).map(|c|c.id.as_str()).collect::<BTreeSet<_>>();
        self.expanded.retain(|id|live.contains(id.as_str()));
        let refresh=if self.root_open{self.pages.keys().filter(|id|self.expanded.contains(*id)).take(REFRESH_VISIBLE_LIMIT).cloned().collect()}else{vec![]};
        self.pages.clear();self.advance();refresh
    }
    fn install(&mut self,id:&str,append:bool,leaves:Vec<ItemSummary>,next:Option<DesktopCursor>)->Result<()>{
        let mut seen=BTreeSet::new();
        if append{
            let prior=self.pages.get(id).context("Literature reference page unavailable")?;
            anyhow::ensure!(prior.next.is_some(),"Literature reference page already complete");
            seen.extend(prior.leaves.iter().map(|r|r.id.clone()));
        }
        // A unit can appear in many collections, but never twice under one.
        anyhow::ensure!(leaves.iter().all(|r|seen.insert(r.id.clone())),"Literature reference page repeated a unit");
        if append{
            let prior=self.pages.get_mut(id).expect("checked page");
            prior.leaves.extend(leaves);prior.next=next;
        }else{self.pages.insert(id.into(),ReferencePage{leaves,next});}
        self.advance();Ok(())
    }
}
#[derive(Clone,Debug)]
enum Row{
    Folder{row:TreeRow,open:bool},
    Leaf{collection:String,unit:ItemSummary,depth:usize},
    More{collection:String,depth:usize,append:bool},
}
fn projection(org:&LibraryOrganization,counts:&BTreeMap<String,u64>,tree:&ReferenceTree)->Vec<Row>{
    if !tree.root_open{return vec![]}
    let mut children:BTreeMap<Option<&str>,Vec<&CollectionDefinition>>=BTreeMap::new();
    for c in org.collections.iter().filter(|c|!c.deleted){children.entry(c.parent_id.as_deref()).or_default().push(c);}
    for siblings in children.values_mut(){siblings.sort_by(|a,b|a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));}
    enum Pending<'a>{Folder(&'a CollectionDefinition,usize),Members(&'a str,usize)}
    let mut stack=children.get(&None).into_iter().flatten().rev().map(|&c|Pending::Folder(c,1)).collect::<Vec<_>>();
    let mut visited=BTreeSet::new();let mut out=vec![];
    while let Some(p)=stack.pop(){match p{
        Pending::Folder(c,depth)=>{
            if !visited.insert(c.id.as_str()){continue;}
            let group=children.get(&Some(c.id.as_str()));
            let count=counts.get(&c.id).copied().unwrap_or(0);
            let has_children=count>0||group.is_some_and(|g|!g.is_empty());
            let open=has_children&&tree.expanded.contains(&c.id);
            out.push(Row::Folder{row:TreeRow{id:c.id.clone(),name:c.name.clone(),depth,has_children,count},open});
            if open{
                // Actual subfolders before directly linked literature leaves.
                if count>0||tree.pages.contains_key(&c.id){stack.push(Pending::Members(&c.id,depth+1));}
                if let Some(group)=group{stack.extend(group.iter().rev().map(|&child|Pending::Folder(child,depth+1)));}
            }
        },
        Pending::Members(id,depth)=>{
            if let Some(page)=tree.pages.get(id){
                out.extend(page.leaves.iter().cloned().map(|unit|Row::Leaf{collection:id.into(),unit,depth}));
                if page.next.is_some(){out.push(Row::More{collection:id.into(),depth,append:true});}
            }else{out.push(Row::More{collection:id.into(),depth,append:false});}
        },
    }}
    out
}
fn direct_member(item:&litshop_core::UnitManifest,collection:&str,leaf:&ItemSummary)->Result<()>{
    let key=collection_membership_key(collection)?;
    anyhow::ensure!(!item.deleted&&item.id==leaf.id&&item.revision==leaf.revision&&item.metadata.collections.contains(&key),
        "Literature reference changed");
    Ok(())
}
impl Workbench{
    pub(crate) fn library_reference_root_open(&self)->bool{self.stable_org.reference_tree.root_open}
    pub(crate) fn toggle_library_reference_root(&mut self,cx:&mut Context<Self>){
        let tree=&mut self.stable_org.reference_tree;
        tree.root_open=!tree.root_open;tree.advance();cx.notify();
    }
    fn reference_tree_scope(&self,stamp:u64,id:&str)->Result<u64>{
        let tree=&self.stable_org.reference_tree;
        anyhow::ensure!(tree.current(&self.library_open_epoch,stamp)&&tree.root_open,"Literature tree changed");
        let org=self.stable_org.state.as_ref().context("Literature organization unavailable")?;
        anyhow::ensure!(org.collections.iter().any(|c|c.id==id&&!c.deleted),"Literature collection no longer exists");
        let live=self.lib()?.organization()?;
        anyhow::ensure!(live.revision==org.revision&&live.collections.iter().any(|c|c.id==id&&!c.deleted),"Literature organization changed");
        Ok(org.revision)
    }
    pub(super) fn load_reference_page(&mut self,id:&str,append:bool)->Result<()>{
        let stamp=self.stable_org.reference_tree.stamp;
        let revision=self.reference_tree_scope(stamp,id)?;
        let tree=&self.stable_org.reference_tree;
        anyhow::ensure!(tree.expanded.contains(id),"Literature collection is not expanded");
        let after=if append{Some(tree.pages.get(id).and_then(|p|p.next.clone()).context("Literature reference cursor unavailable")?)}else{None};
        let page=self.lib()?.desktop_page(DesktopSort::default(),Some(id),after.as_ref(),PAGE)?;
        anyhow::ensure!(self.lib()?.organization()?.revision==revision,"Literature organization changed during reference page");
        let leaves=page.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect();
        self.stable_org.reference_tree.install(id,append,leaves,page.next)
    }
    fn toggle_reference_folder(&mut self,stamp:u64,id:&str)->Result<()>{
        self.reference_tree_scope(stamp,id)?;
        let tree=&mut self.stable_org.reference_tree;
        if tree.expanded.remove(id){
            // Release descendant cached references; no data or definitions
            // deleted, and descendants may be expanded again on demand.
            let org=self.stable_org.state.as_ref().expect("checked organization");
            for child in forbidden_move_targets(org,id){
                tree.expanded.remove(&child);tree.pages.remove(&child);
            }
            tree.advance();return Ok(())
        }
        tree.expanded.insert(id.to_owned());tree.advance();
        self.load_reference_page(id,false)
    }
    fn choose_reference_folder(&mut self,stamp:u64,id:String,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.reference_tree_scope(stamp,&id)?;
        self.select_stable_collection(id,window,cx)?;
        self.desktop.details=false;self.services.open=false;Ok(())
    }
    fn choose_reference_leaf(&mut self,stamp:u64,collection:String,leaf:ItemSummary,open:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.reference_tree_scope(stamp,&collection)?;
        anyhow::ensure!(self.stable_org.reference_tree.pages.get(&collection).is_some_and(|p|p.leaves.iter().any(|r|r==&leaf)),"Literature reference no longer displayed");
        let item=self.lib()?.load(&leaf.id)?;
        direct_member(&item,&collection,&leaf)?;
        anyhow::ensure!(self.guard_switch(cx),"Finish current reader draft or job");
        // Exact folder filter remains the central list, even for a leaf
        // outside its initial viewport page. No search result is fabricated.
        self.select_stable_collection(collection,window,cx)?;
        if open{
            if let Some(attachment)=item.attachments.first().cloned(){return self.open_compact_attachment(item,attachment,cx)}
            self.select_loaded(item)?;self.desktop.details=true;
        }else if self.selected.as_deref()!=Some(item.id.as_str())||self.trash.open{
            self.select_loaded(item)?;
        }
        self.desktop.inspector_visible=true;Ok(())
    }
}
pub(super) fn render(this:&Workbench,cx:&mut Context<Workbench>)->Div{
    use crate::design_system as ds;
    let tree=&this.stable_org.reference_tree;
    let out=div().flex().flex_col().min_w_0();
    if !tree.bound(&this.library_open_epoch){return out}
    let Some(org)=this.stable_org.state.as_ref()else{return out};
    let counts=this.facets_collections.iter().filter_map(|v|litshop_core::collection_id_from_membership(&v.value).map(|id|(id.to_owned(),v.count))).collect::<BTreeMap<_,_>>();
    let items=projection(org,&counts,tree);let n=items.len();
    if n==0{return out;}
    let stamp=tree.stamp;let epoch=this.library_open_epoch.clone();
    out.child(uniform_list("library-reference-tree",n,cx.processor(move|this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
        if !this.stable_org.reference_tree.current(&epoch,stamp){return Vec::<Div>::new()}
        range.filter_map(|i|{
            match items.get(i)?.clone(){
                Row::Folder{row,open}=>{
                    let id=row.id.clone();let collapse=id.clone();
                    let active=this.stable_org.active_collection.as_ref()==Some(&id);
                    Some(div().h(px(30.)).flex().items_center().min_w_0().pl(px((row.depth.min(8)*10)as f32)).gap_1()
                        .child(if row.has_children{
                            ds::action(("reference-folder-toggle",i),if open{"chevron-down"}else{"chevron-right"},crate::i18n::action("stable-collapse"),false).w(px(20.)).min_w(px(20.)).px_1().on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.toggle_reference_folder(stamp,&collapse){this.report(Err(e),"");}cx.notify();})).into_any_element()
                        }else{div().w(px(20.)).flex_shrink_0().into_any_element()})
                        .child(div().id(("reference-folder-select",i)).tab_index(0).flex_1().min_w_0().h(px(28.)).px_1().rounded_md().flex().items_center().gap_2().cursor_pointer().bg(rgb(if active{ds::SELECTED}else{ds::SIDEBAR})).hover(|s|s.bg(rgb(ds::HOVER)))
                            .child(ds::icon("folder",ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_sm().child(display_untrusted(&row.name,220)))
                            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(row.count.to_string()))
                            .on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.choose_reference_folder(stamp,id.clone(),window,cx){this.report(Err(e),"");}cx.notify();}))))
                },
                Row::Leaf{collection,unit,depth}=>{
                    let active=this.stable_org.active_collection.as_ref()==Some(&collection)&&this.selected.as_ref()==Some(&unit.id);
                    let title=display_untrusted(&unit.title,220);
                    Some(div().h(px(30.)).min_w_0().flex().items_center().pl(px((depth.min(9)*10+24)as f32))
                        .child(div().id(("reference-unit",i)).tab_index(0).h(px(28.)).flex_1().min_w_0().rounded_md().px_1().gap_2().flex().items_center().cursor_pointer().bg(rgb(if active{ds::SELECTED}else{ds::SIDEBAR})).hover(|s|s.bg(rgb(ds::HOVER)))
                            .tooltip({let tip=title.clone();move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)})
                            .child(ds::icon("document",ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_sm().child(title))
                            .on_click(cx.listener(move|this,event:&gpui::ClickEvent,window,cx|{
                                let open=event.click_count()>=2||matches!(event,gpui::ClickEvent::Keyboard(_));
                                if let Err(e)=this.choose_reference_leaf(stamp,collection.clone(),unit.clone(),open,window,cx){this.report(Err(e),"");}cx.notify();
                            }))))
                },
                Row::More{collection,depth,append}=>Some(div().h(px(30.)).min_w_0().flex().items_center().pl(px((depth.min(9)*10+24)as f32))
                    .child(ds::action(("reference-page",i),"more",crate::i18n::action(if append{"desktop-load-more"}else{"library-reference-load"}),true).justify_start()
                        .on_click(cx.listener(move|this,_,_,cx|{let r=this.reference_tree_scope(stamp,&collection).and_then(|_|this.load_reference_page(&collection,append));if let Err(e)=r{this.report(Err(e),"");}cx.notify();}))))
            }
        }).collect::<Vec<_>>()
    })).h(px((n.min(14)*30)as f32)))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    #[ignore="actual library fixture on canonical isolated ext4 temporary root"]
    fn actual_library_reference_tree_nested_memberships_single_unit_and_stale_leaf()->Result<()>{
        let tmp=tempfile::tempdir()?;let mut lib=litshop_core::Library::open(tmp.path().join("library"))?;
        let rev=lib.organization()?.revision;let a=lib.create_collection(rev,"A",None)?;
        let rev=lib.organization()?.revision;let b=lib.create_collection(rev,"Nested",Some(&a))?;
        let rev=lib.organization()?.revision;let c=lib.create_collection(rev,"C",None)?;
        let unit=lib.create("One canonical literature unit")?;
        let source=tmp.path().join("original.txt");std::fs::write(&source,b"original fixture bytes")?;
        lib.add_attachment(&unit,&source)?;
        let before=lib.load(&unit)?.attachments[0].clone();
        for collection in [&b,&c]{
            let rev=lib.load(&unit)?.revision;lib.set_collection_membership(&unit,rev,collection,true)?;
        }
        let epoch=Arc::new(());let org=lib.organization()?;let counts=BTreeMap::from([(b.clone(),1),(c.clone(),1)]);
        let mut tree=ReferenceTree::default();tree.rebind(&epoch,&org);
        assert_eq!(projection(&org,&counts,&tree).len(),2);
        tree.expanded.extend([a.clone(),b.clone(),c.clone()]);
        for id in [&b,&c]{
            let page=lib.desktop_page(DesktopSort::default(),Some(id),None,PAGE)?;
            let leaves=page.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect();
            tree.install(id,false,leaves,page.next)?;
        }
        let rows=projection(&org,&counts,&tree);
        let refs=rows.iter().filter_map(|row|if let Row::Leaf{collection,unit,depth}=row{Some((collection,unit,*depth))}else{None}).collect::<Vec<_>>();
        assert_eq!(refs.len(),2);assert_eq!(refs[0].0,&b);assert_eq!(refs[0].2,3);assert_eq!(refs[1].0,&c);assert_eq!(refs[1].2,2);
        assert_eq!(refs[0].1.id,unit);assert_eq!(refs[0].1,refs[1].1);assert_eq!(lib.list_unit_ids()?,vec![unit.clone()]);
        let actual=lib.load(&unit)?;assert_eq!(actual.attachments.len(),1);
        let a=&actual.attachments[0];assert_eq!((&a.id,&a.sha256,&a.relative_path),(&before.id,&before.sha256,&before.relative_path));
        assert_eq!(std::fs::read(lib.unit_path(&unit)?.join(&a.relative_path))?,b"original fixture bytes");
        assert_eq!(std::fs::read(&source)?,b"original fixture bytes");
        let old=refs[0].1.clone();
        direct_member(&lib.load(&unit)?,&b,&old)?;
        let rev=lib.load(&unit)?.revision;lib.set_collection_membership(&unit,rev,&b,false)?;
        assert!(direct_member(&lib.load(&unit)?,&b,&old).is_err());
        assert!(lib.desktop_page(DesktopSort::default(),Some(&b),None,PAGE)?.items.is_empty());
        let retained=lib.desktop_page(DesktopSort::default(),Some(&c),None,PAGE)?;assert_eq!(retained.items.len(),1);assert_eq!(retained.items[0].id,unit);
        // Actual keyset pagination: next cursor remains tied to this
        // collection/index generation and appends distinct reference IDs.
        let second=lib.create("Second canonical unit")?;
        let rev=lib.load(&second)?.revision;lib.set_collection_membership(&second,rev,&c,true)?;
        let page=lib.desktop_page(DesktopSort::default(),Some(&c),None,1)?;
        let first=page.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect();
        let cursor=page.next.clone().context("Expected actual second page")?;
        tree.install(&c,false,first,page.next)?;
        let counts=BTreeMap::from([(c.clone(),2)]);
        assert!(projection(&org,&counts,&tree).iter().any(|r|matches!(r,Row::More{collection,append:true,..} if collection==&c)));
        let page=lib.desktop_page(DesktopSort::default(),Some(&c),Some(&cursor),1)?;
        let last=page.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect();
        tree.install(&c,true,last,page.next)?;
        assert_eq!(tree.pages[&c].leaves.len(),2);assert!(tree.pages[&c].next.is_none());
        assert!(tree.install(&c,true,vec![],None).is_err());
        let stamp=tree.stamp;let org=lib.organization()?;tree.rebind(&epoch,&org);assert!(!tree.current(&epoch,stamp));assert!(tree.pages.is_empty());
        let new_epoch=Arc::new(());tree.rebind(&new_epoch,&org);assert!(!tree.bound(&epoch));assert!(tree.expanded.is_empty());
        tree.root_open=false;assert!(projection(&org,&counts,&tree).is_empty());Ok(())
    }
}
