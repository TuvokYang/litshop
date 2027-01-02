//! Native literature navigation: collection definitions are nested groups; a
//! displayed unit leaf is a reference to an existing unit, not a copy.
//! SQLite pages are loaded on explicit expansion/pagination, never on render.
use super::*;
use litshop_core::{DesktopCursor,DesktopSort,ItemSummary};
use std::sync::Arc;
use gpui_component::menu::{ContextMenuExt,PopupMenuItem};
use crate::desktop_ui::{TreeChild,TreeKind,tree_children};

const PAGE:usize=64;
const REFRESH_VISIBLE_LIMIT:usize=16;
#[derive(Clone,Debug)]
struct ReferencePage{
    leaves:Vec<ItemSummary>,
    next:Option<DesktopCursor>,
}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
struct UnitKey{collection:Option<String>,unit:String,revision:u64}
impl UnitKey{
    fn new(collection:Option<String>,leaf:&ItemSummary)->Self{Self{collection,unit:leaf.id.clone(),revision:leaf.revision}}
}
#[derive(Clone,Debug)]
struct UnitExpansion{request:u64,children:Option<Vec<TreeChild>>}
pub(super) struct ReferenceTree{
    root_open:bool,
    epoch:Option<Arc<()>>,
    stamp:u64,
    unclassified_count:Option<u64>,
    expanded:BTreeSet<Option<String>>,
    pages:BTreeMap<Option<String>,ReferencePage>,
    // Presentation only: one explicitly chosen reference within its collection.
    selected_leaf:Option<(Option<String>,String)>,
    selected_child:Option<(UnitKey,TreeChild)>,
    unit_expansions:BTreeMap<UnitKey,UnitExpansion>,
    child_request:u64,
}
impl Default for ReferenceTree{
    fn default()->Self{Self{root_open:true,epoch:None,stamp:0,unclassified_count:None,expanded:BTreeSet::new(),pages:BTreeMap::new(),selected_leaf:None,selected_child:None,unit_expansions:BTreeMap::new(),child_request:0}}
}
impl ReferenceTree{
    fn bound(&self,epoch:&Arc<()>)->bool{self.epoch.as_ref().is_some_and(|e|Arc::ptr_eq(e,epoch))}
    fn current(&self,epoch:&Arc<()>,stamp:u64)->bool{self.bound(epoch)&&self.stamp==stamp}
    fn advance(&mut self){self.stamp=self.stamp.wrapping_add(1);}
    /// A committed refresh invalidates EVERY member cursor, even if the
    /// organization revision is unchanged (unit metadata may have changed).
    /// Keep valid folder expansion, refresh a bounded previous working set.
    pub(super) fn rebind(&mut self,epoch:&Arc<()>,org:&LibraryOrganization,unclassified_count:u64)->Vec<Option<String>>{
        if !self.bound(epoch){
            self.root_open=true;self.expanded.clear();self.pages.clear();self.selected_leaf=None;self.selected_child=None;self.unit_expansions.clear();
            self.epoch=Some(epoch.clone());
        }
        let live=org.collections.iter().filter(|c|!c.deleted).map(|c|c.id.as_str()).collect::<BTreeSet<_>>();
        self.unclassified_count=Some(unclassified_count);
        self.expanded.retain(|id|id.as_deref().is_none_or(|id|live.contains(id)));
        self.unit_expansions.retain(|k,v|k.collection.as_deref().is_none_or(|id|live.contains(id))&&v.children.is_some());
        let refresh=if self.root_open{self.pages.keys().filter(|id|self.expanded.contains(*id)).take(REFRESH_VISIBLE_LIMIT).cloned().collect()}else{vec![]};
        self.pages.clear();self.advance();refresh
    }
    fn install(&mut self,id:Option<&str>,append:bool,leaves:Vec<ItemSummary>,next:Option<DesktopCursor>)->Result<()>{
        let id=id.map(str::to_owned);
        let mut seen=BTreeSet::new();
        if append{
            let prior=self.pages.get(&id).context("Literature reference page unavailable")?;
            anyhow::ensure!(prior.next.is_some(),"Literature reference page already complete");
            seen.extend(prior.leaves.iter().map(|r|r.id.clone()));
        }
        // A unit can appear in many collections, but never twice under one.
        anyhow::ensure!(leaves.iter().all(|r|seen.insert(r.id.clone())),"Literature reference page repeated a unit");
        for leaf in &leaves{
            self.unit_expansions.retain(|key,_|key.collection!=id||key.unit!=leaf.id||key.revision==leaf.revision);
        }
        if append{
            let prior=self.pages.get_mut(&id).expect("checked page");
            prior.leaves.extend(leaves);prior.next=next;
        }else{self.pages.insert(id,ReferencePage{leaves,next});}
        self.advance();Ok(())
    }
}
#[derive(Clone,Debug)]
enum Row{
    Folder{row:TreeRow,open:bool},
    Unclassified{count:u64,open:bool},
    Leaf{collection:Option<String>,unit:ItemSummary,depth:usize},
    More{collection:Option<String>,depth:usize,append:bool},
    Child{collection:Option<String>,unit:ItemSummary,depth:usize,child:TreeChild},
    Loading{depth:usize},
}
fn append_leaves(out:&mut Vec<Row>,tree:&ReferenceTree,collection:Option<String>,page:&ReferencePage,depth:usize){
    for unit in &page.leaves{
        out.push(Row::Leaf{collection:collection.clone(),unit:unit.clone(),depth});
        let key=UnitKey::new(collection.clone(),unit);
        if let Some(expansion)=tree.unit_expansions.get(&key){
            if let Some(children)=expansion.children.as_ref(){
                out.extend(children.iter().cloned().map(|child|Row::Child{collection:collection.clone(),unit:unit.clone(),depth:depth+1,child}));
            }else{out.push(Row::Loading{depth:depth+1});}
        }
    }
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
            let open=has_children&&tree.expanded.contains(&Some(c.id.clone()));
            out.push(Row::Folder{row:TreeRow{id:c.id.clone(),name:c.name.clone(),depth,has_children,count},open});
            if open{
                // Actual subfolders before directly linked literature leaves.
                if count>0||tree.pages.contains_key(&Some(c.id.clone())){stack.push(Pending::Members(&c.id,depth+1));}
                if let Some(group)=group{stack.extend(group.iter().rev().map(|&child|Pending::Folder(child,depth+1)));}
            }
        },
        Pending::Members(id,depth)=>{
            if let Some(page)=tree.pages.get(&Some(id.into())){
                append_leaves(&mut out,tree,Some(id.into()),page,depth);
                if page.next.is_some(){out.push(Row::More{collection:Some(id.into()),depth,append:true});}
            }else{out.push(Row::More{collection:Some(id.into()),depth,append:false});}
        },
    }}
    if let Some(count)=tree.unclassified_count.filter(|count|*count>0){
        let open=tree.expanded.contains(&None);
        out.push(Row::Unclassified{count,open});
        if open{
            if let Some(page)=tree.pages.get(&None){
                append_leaves(&mut out,tree,None,page,2);
                if page.next.is_some(){out.push(Row::More{collection:None,depth:2,append:true});}
            }else{out.push(Row::More{collection:None,depth:2,append:false});}
        }
    }
    out
}
fn direct_member(item:&litshop_core::UnitManifest,collection:&str,leaf:&ItemSummary)->Result<()>{
    let key=collection_membership_key(collection)?;
    anyhow::ensure!(!item.deleted&&item.id==leaf.id&&item.revision==leaf.revision&&item.metadata.collections.contains(&key),
        "Literature reference changed");
    Ok(())
}
impl Workbench{
    pub(crate) fn reference_collection_add_scope(&self,parent:Option<String>)->Option<CollectionAddScope>{
        let tree=&self.stable_org.reference_tree;
        if !tree.bound(&self.library_open_epoch)||parent.is_some()&&!tree.root_open{return None}
        let org=self.stable_org.state.as_ref()?;
        validate_add_parent(org,org.revision,parent.as_deref()).ok()?;
        let label=parent.as_ref().map(|id|definition_path(org,id))
            .unwrap_or_else(||crate::i18n::text("library.collection.root").to_owned());
        Some(CollectionAddScope{root:self.lib().ok()?.root().to_owned(),epoch:self.library_open_epoch.clone(),
            stamp:tree.stamp,revision:org.revision,parent,label})
    }
    pub(super) fn reference_add_scope_current(&self,scope:&CollectionAddScope)->bool{
        let tree=&self.stable_org.reference_tree;
        Arc::ptr_eq(&scope.epoch,&self.library_open_epoch)&&tree.current(&scope.epoch,scope.stamp)
            &&(scope.parent.is_none()||tree.root_open)
    }
    pub(crate) fn library_reference_root_open(&self)->bool{self.stable_org.reference_tree.root_open}
    pub(crate) fn clear_library_reference_selection(&mut self){let tree=&mut self.stable_org.reference_tree;tree.selected_leaf=None;tree.selected_child=None;}
    pub(crate) fn library_reference_leaf_selected(&self)->bool{
        let tree=&self.stable_org.reference_tree;
        tree.bound(&self.library_open_epoch)&&tree.root_open&&tree.selected_leaf.as_ref()
            .is_some_and(|(_,id)|self.selected.as_deref()==Some(id.as_str()))
    }
    pub(crate) fn toggle_library_reference_root(&mut self,cx:&mut Context<Self>){
        let tree=&mut self.stable_org.reference_tree;
        tree.root_open=!tree.root_open;tree.advance();cx.notify();
    }
    fn reference_tree_snapshot(&self,stamp:u64,id:Option<&str>)->Result<u64>{
        let tree=&self.stable_org.reference_tree;
        anyhow::ensure!(tree.current(&self.library_open_epoch,stamp)&&tree.root_open,"Literature tree changed");
        let org=self.stable_org.state.as_ref().context("Literature organization unavailable")?;
        anyhow::ensure!(id.is_none_or(|id|org.collections.iter().any(|c|c.id==id&&!c.deleted)),"Literature collection no longer exists");
        Ok(org.revision)
    }
    fn reference_tree_scope(&self,stamp:u64,id:Option<&str>)->Result<u64>{
        let revision=self.reference_tree_snapshot(stamp,id)?;
        let live=self.lib()?.organization()?;
        anyhow::ensure!(live.revision==revision&&id.is_none_or(|id|live.collections.iter().any(|c|c.id==id&&!c.deleted)),"Literature organization changed");
        Ok(revision)
    }
    pub(super) fn load_reference_page(&mut self,id:Option<&str>,append:bool)->Result<()>{
        let stamp=self.stable_org.reference_tree.stamp;
        let revision=self.reference_tree_scope(stamp,id)?;
        let tree=&self.stable_org.reference_tree;
        anyhow::ensure!(tree.expanded.contains(&id.map(str::to_owned)),"Literature collection is not expanded");
        let after=if append{Some(tree.pages.get(&id.map(str::to_owned)).and_then(|p|p.next.clone()).context("Literature reference cursor unavailable")?)}else{None};
        let page=if let Some(id)=id{
            self.lib()?.desktop_page(DesktopSort::default(),Some(id),after.as_ref(),PAGE)?
        }else{
            self.lib()?.desktop_unclassified_page(DesktopSort::default(),after.as_ref(),PAGE)?
        };
        anyhow::ensure!(self.lib()?.organization()?.revision==revision,"Literature organization changed during reference page");
        let leaves=page.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect();
        self.stable_org.reference_tree.install(id,append,leaves,page.next)
    }
    fn toggle_reference_folder(&mut self,stamp:u64,id:Option<&str>)->Result<()>{
        self.reference_tree_snapshot(stamp,id)?;
        let tree=&mut self.stable_org.reference_tree;
        if tree.expanded.remove(&id.map(str::to_owned)){
            // Only this branch folds. Its descendant expansions/cache stay
            // attached to their exact reference identities for reopening.
            tree.advance();return Ok(())
        }
        let key=id.map(str::to_owned);
        tree.expanded.insert(key.clone());tree.advance();
        if tree.pages.contains_key(&key){return Ok(());}
        let result=self.load_reference_page(id,false);
        if result.is_err(){
            let tree=&mut self.stable_org.reference_tree;
            tree.expanded.remove(&key);tree.advance();
        }
        result
    }
    fn toggle_reference_unit(&mut self,stamp:u64,collection:Option<String>,leaf:ItemSummary,cx:&mut Context<Self>)->Result<()>{
        self.reference_tree_snapshot(stamp,collection.as_deref())?;
        let tree=&mut self.stable_org.reference_tree;
        anyhow::ensure!(tree.pages.get(&collection).is_some_and(|p|p.leaves.iter().any(|r|r==&leaf)),"Literature reference no longer displayed");
        let key=UnitKey::new(collection,&leaf);
        if tree.unit_expansions.remove(&key).is_some(){tree.advance();cx.notify();return Ok(());}
        // Bounded, independent lazy loads. A stale worker cannot resurrect a
        // folded row or another occurrence of the same literature.
        if tree.unit_expansions.len()>=64{
            anyhow::bail!("Close a literature branch before expanding more");
        }
        tree.child_request=tree.child_request.wrapping_add(1);
        let request=tree.child_request;
        tree.unit_expansions.insert(key.clone(),UnitExpansion{request,children:None});tree.advance();
        let root=self.root.clone();let epoch=self.library_open_epoch.clone();
        let id=leaf.id;let revision=leaf.revision;
        let task=cx.background_executor().spawn(async move{
            let lib=litshop_core::LibraryReader::open(root)?;
            let m=lib.load(&id)?;
            anyhow::ensure!(!m.deleted&&m.id==id&&m.revision==revision,"Literature revision changed");
            Ok::<_,anyhow::Error>(tree_children(&m))
        });
        cx.spawn(async move|weak,cx|{
            let result=task.await;
            let _=weak.update(cx,|this,cx|{
                if !Arc::ptr_eq(&epoch,&this.library_open_epoch){return;}
                let tree=&mut this.stable_org.reference_tree;
                if tree.unit_expansions.get(&key).is_none_or(|e|e.request!=request){return;}
                match result{
                    Ok(children)=>{tree.unit_expansions.get_mut(&key).expect("checked expansion").children=Some(children);}
                    Err(error)=>{tree.unit_expansions.remove(&key);tree.advance();this.report(Err(error),"");cx.notify();return;}
                }
                tree.advance();cx.notify();
            });
        }).detach();
        cx.notify();Ok(())
    }
    fn choose_reference_folder(&mut self,stamp:u64,id:String,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.choose_reference_group(stamp,Some(id),window,cx)
    }
    fn choose_reference_group(&mut self,stamp:u64,id:Option<String>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.reference_tree_snapshot(stamp,id.as_deref())?;
        if self.queue_reference_group(stamp,id.clone(),window.window_handle(),cx)?{return Ok(());}
        self.execute_reference_group(id,window,cx)
    }
    pub(crate) fn execute_reference_group(&mut self,id:Option<String>,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        // A queued group can only apply if its authoritative definition is
        // still live. The virtual unclassified group is computed, not saved.
        let org=self.lib()?.organization()?;
        anyhow::ensure!(id.as_deref().is_none_or(|id|org.collections.iter().any(|c|c.id==id&&!c.deleted)),"Literature collection no longer exists");
        if let Some(id)=id{
            self.desktop_show_library(cx)?;
            self.select_stable_collection(id,window,cx)?;
        }else{self.desktop_show_unclassified(window,cx)?;}
        self.clear_library_reference_selection();
        self.desktop.details=false;self.services.open=false;Ok(())
    }
    pub(super) fn choose_reference_leaf(&mut self,stamp:u64,collection:Option<String>,leaf:ItemSummary,cx:&mut Context<Self>)->Result<()>{
        // During a library writer job the live library handle is unavailable.
        // Validate exact mounted rows first, then hand off the latest intent.
        self.reference_tree_snapshot(stamp,collection.as_deref())?;
        anyhow::ensure!(self.stable_org.reference_tree.pages.get(&collection).is_some_and(|p|p.leaves.iter().any(|r|r==&leaf)),"Literature reference no longer displayed");
        if self.queue_reference_leaf(stamp,collection.clone(),leaf.clone(),cx)?{return Ok(())}
        self.execute_reference_leaf(collection,leaf,cx)
    }
    pub(crate) fn execute_reference_leaf(&mut self,collection:Option<String>,leaf:ItemSummary,cx:&mut Context<Self>)->Result<()>{
        let item=self.lib()?.load(&leaf.id)?;
        let org=self.lib()?.organization()?;
        if let Some(id)=collection.as_deref(){
            anyhow::ensure!(org.collections.iter().any(|c|c.id==id&&!c.deleted),"Literature collection no longer exists");
            direct_member(&item,id,&leaf)?;
        }else{
            anyhow::ensure!(!item.deleted&&item.id==leaf.id&&item.revision==leaf.revision,"Literature reference changed");
            for c in org.collections.iter().filter(|c|!c.deleted){
                anyhow::ensure!(!item.metadata.collections.contains(&collection_membership_key(&c.id)?),"Unclassified literature reference changed");
            }
        }
        anyhow::ensure!(self.guard_switch(cx),"Finish current reader draft or job");
        // Selecting a reference opens a document, not a new list scope.
        self.library_results=None;self.trash.close();
        self.open_literature_last_view(item,cx)?;
        self.stable_org.reference_tree.selected_leaf=Some((collection,leaf.id));
        self.stable_org.reference_tree.selected_child=None;
        Ok(())
    }
    fn reference_child_manifest(&self,collection:&Option<String>,leaf:&ItemSummary)->Result<UnitManifest>{
        let lib=self.lib()?;let item=lib.load(&leaf.id)?;let org=lib.organization()?;
        anyhow::ensure!(!item.deleted&&item.id==leaf.id&&item.revision==leaf.revision,"Literature reference changed");
        if let Some(id)=collection.as_deref(){
            anyhow::ensure!(org.collections.iter().any(|c|c.id==id&&!c.deleted),"Literature collection no longer exists");
            direct_member(&item,id,leaf)?;
        }else{
            for c in org.collections.iter().filter(|c|!c.deleted){
                anyhow::ensure!(!item.metadata.collections.contains(&collection_membership_key(&c.id)?),"Unclassified literature reference changed");
            }
        }
        Ok(item)
    }
    fn choose_reference_child(&mut self,stamp:u64,collection:Option<String>,leaf:ItemSummary,child:TreeChild,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.reference_tree_snapshot(stamp,collection.as_deref())?;
        let key=UnitKey::new(collection.clone(),&leaf);
        anyhow::ensure!(self.stable_org.reference_tree.unit_expansions.get(&key)
            .and_then(|e|e.children.as_ref()).is_some_and(|children|children.contains(&child)),"Literature child no longer displayed");
        match child.kind{
            TreeKind::Attachment=>{
                if self.queue_reference_child(stamp,collection.clone(),leaf.clone(),child.clone(),cx)?{return Ok(());}
                self.execute_reference_child(collection,leaf,child,cx)
            }
            TreeKind::Note=>self.execute_reference_note(collection,leaf,child,window,cx),
        }
    }
    pub(crate) fn execute_reference_child(&mut self,collection:Option<String>,leaf:ItemSummary,child:TreeChild,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.guard_switch(cx)&&child.kind==TreeKind::Attachment,"Finish current reader draft or job");
        let item=self.reference_child_manifest(&collection,&leaf)?;
        let attachment=item.attachments.iter().find(|a|a.id==child.id&&a.version==child.version&&a.sha256==child.sha).cloned().context("Literature attachment changed")?;
        self.library_results=None;self.trash.close();
        self.open_compact_attachment(item,attachment,cx)?;
        let key=UnitKey::new(collection.clone(),&leaf);
        self.stable_org.reference_tree.selected_leaf=Some((collection,leaf.id));
        self.stable_org.reference_tree.selected_child=Some((key,child));
        Ok(())
    }
    fn execute_reference_note(&mut self,collection:Option<String>,leaf:ItemSummary,child:TreeChild,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.guard_switch(cx)&&child.kind==TreeKind::Note,"Finish current reader draft or job");
        let item=self.reference_child_manifest(&collection,&leaf)?;
        let note=item.notes.iter().find(|n|n.id==child.id&&n.sha256==child.sha).cloned().context("Literature note changed")?;
        self.open_compact_note(item,note,window,cx)?;
        let key=UnitKey::new(collection.clone(),&leaf);
        self.stable_org.reference_tree.selected_leaf=Some((collection,leaf.id));
        self.stable_org.reference_tree.selected_child=Some((key,child));Ok(())
    }
}
// Keep visible guide centers on the parent's disclosure center even at
// compact reader widths. Capping visual depth preserves a usable label area;
// it never changes actual membership, traversal or expansion.
const GUIDE_STEP:f32=16.;
const GUIDE_WIDTH:f32=1.;
fn shown_depth(depth:usize,width:f32)->usize{
    let max=((width-84.).max(0.)/GUIDE_STEP).floor() as usize;
    depth.min(max.min(8))
}
fn guide_center(level:usize)->f32{
    level as f32*GUIDE_STEP+crate::design_system::TREE_CARET_WIDTH/2.
}
pub(super) fn guides(depth:usize,width:f32)->Div{
    use crate::design_system as ds;
    div().h_full().flex().flex_shrink_0()
        .children((0..shown_depth(depth,width)).map(|_|div().w(px(GUIDE_STEP)).h_full().flex_shrink_0()
            .pl(px(guide_center(0)-GUIDE_WIDTH/2.))
            .child(div().w(px(GUIDE_WIDTH)).h_full().bg(rgb(ds::LINE)).opacity(0.72))))
}
fn selected_row(items:&[Row],active:Option<&str>,chosen:Option<&(Option<String>,String)>,selected:Option<&str>)->Option<usize>{
    // The chosen reference wins even when the central list has a different
    // collection filter. A shared canonical unit highlights only its chosen leaf.
    if let Some((c,u))=chosen.filter(|(_,u)|Some(u.as_str())==selected){
        if let Some(i)=items.iter().position(|row|matches!(row,Row::Leaf{collection,unit,..} if collection==c&&unit.id==*u)){
            return Some(i);
        }
        return match c {
            None=>items.iter().position(|row|matches!(row,Row::Unclassified{..})),
            Some(id)=>items.iter().position(|row|matches!(row,Row::Folder{row,..} if &row.id==id)),
        };
    }
    items.iter().position(|row|matches!(row,Row::Folder{row,..} if Some(row.id.as_str())==active))
}
pub(super) fn render(this:&Workbench,width:f32,cx:&mut Context<Workbench>)->Div{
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
        let tree=&this.stable_org.reference_tree;
        let selection=if this.library_results.is_some()||this.trash.open{None}else{
            tree.selected_child.as_ref().and_then(|(key,chosen)|{
                if this.selected.as_deref()!=Some(key.unit.as_str()){return None;}
                items.iter().position(|row|matches!(row,Row::Child{collection,unit,child,..} if UnitKey::new(collection.clone(),unit)==*key&&child==chosen))
            }).or_else(||selected_row(&items,this.stable_org.active_collection.as_deref(),tree.selected_leaf.as_ref(),this.selected.as_deref()))
              .or_else(||this.stable_org.active_unclassified.then(||items.iter().position(|row|matches!(row,Row::Unclassified{..}))).flatten())
        };
        range.filter_map(|i|{
            let active=selection==Some(i);
            match items.get(i)?.clone(){
                Row::Folder{row,open}=>{
                    let id=row.id.clone();let collapse=id.clone();let indent=id.clone();let empty=id.clone();
                    // The shell paints one continuous row. Indent, caret and
                    // title are sibling hit targets (no nested click dispatch).
                    let caret=if row.has_children{
                        ds::tree_caret(("reference-folder-toggle",i),open,ds::MUTED,crate::i18n::action("stable-collapse").full)
                            .on_click(cx.listener(move|this,_,_,cx|{cx.stop_propagation();if let Err(e)=this.toggle_reference_folder(stamp,Some(&collapse)){this.report(Err(e),"");}cx.notify();})).into_any_element()
                    }else{
                        div().id(("reference-folder-spacer",i)).w(px(ds::TREE_CARET_WIDTH)).h_full().flex_shrink_0()
                            .on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.choose_reference_folder(stamp,empty.clone(),window,cx){this.report(Err(e),"");}cx.notify();})).into_any_element()
                    };
                    let title=display_untrusted(&row.name,220);
                    let add_scope=this.reference_collection_add_scope(Some(id.clone()));
                    let weak=cx.weak_entity();
                    Some(div().h(px(ds::TREE_ROW_HEIGHT)).w_full().child(ds::tree_row_shell(active).id(("reference-folder-context",i))
                        .child(guides(row.depth,width).id(("reference-folder-indent",i))
                            .on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.choose_reference_folder(stamp,indent.clone(),window,cx){this.report(Err(e),"");}cx.notify();})))
                        .child(caret)
                        // The row owns a native context menu. An independent
                        // delayed title tooltip can cover that menu on hover;
                        // the actual row label remains accessible without it.
                        .child(ds::tree_row_body(("reference-folder-select",i))
                            .child(ds::icon("literature-collection",ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(div().flex_shrink_0().text_xs().text_color(rgb(ds::MUTED)).child(row.count.to_string()))
                            .on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.choose_reference_folder(stamp,id.clone(),window,cx){this.report(Err(e),"");}cx.notify();})))
                        .context_menu(move|menu,_,_|{
                            let weak=weak.clone();let scope=add_scope.clone();
                            menu.item(PopupMenuItem::new(crate::i18n::text("library.collection.add")).on_click(move|_,window,cx|{
                                let _=weak.update(cx,|this,cx|{
                                    let r=scope.clone().context(crate::i18n::text("library.collection.add-stale"))
                                        .and_then(|scope|this.open_scoped_collection_add(scope,window,cx));
                                    if let Err(e)=r{this.report(Err(e),"");}cx.notify();
                                });
                            }))
                        })))
                },
                Row::Unclassified{count,open}=>Some(
                    ds::tree_row_shell(active)
                        .child(guides(1,width))
                        .child(div().id(("reference-unclassified-caret",i)).w(px(ds::TREE_CARET_WIDTH)).h_full().flex_shrink_0().flex().items_center().justify_center().cursor_pointer()
                            .child(ds::icon(if open{"chevron-down"}else{"chevron-right"},ds::MUTED,14.))
                            .on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.toggle_reference_folder(stamp,None){this.report(Err(e),"");}cx.notify();})))
                        .child(ds::tree_row_body(("reference-unclassified",i))
                            .child(ds::icon("literature-collection",ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().truncate().child(crate::i18n::text("library.unclassified")))
                            .child(div().flex_shrink_0().text_xs().text_color(rgb(ds::MUTED)).child(count.to_string()))
                            .on_click(cx.listener(move|this,_,window,cx|{if let Err(e)=this.choose_reference_group(stamp,None,window,cx){this.report(Err(e),"");}cx.notify();})))
                ),
                Row::Leaf{collection,unit,depth}=>{
                    let title=display_untrusted(&unit.title,220);
                    let expansion=tree.unit_expansions.get(&UnitKey::new(collection.clone(),&unit));
                    let open=expansion.is_some();
                    let expandable=expansion.and_then(|entry|entry.children.as_ref()).is_none_or(|children|!children.is_empty());
                    let caret_collection=collection.clone();let caret_unit=unit.clone();
                    Some(ds::tree_row_shell(active)
                        .child(guides(depth,width))
                        .child(div().id(("reference-unit-caret",i)).w(px(ds::TREE_CARET_WIDTH)).h_full().flex_shrink_0().flex().items_center().justify_center()
                            .when(expandable,|d|d.cursor_pointer().child(ds::icon(if open{"chevron-down"}else{"chevron-right"},ds::MUTED,14.))
                            .on_click(cx.listener(move|this,_,_,cx|{
                                if let Err(e)=this.toggle_reference_unit(stamp,caret_collection.clone(),caret_unit.clone(),cx){this.report(Err(e),"");}cx.notify();
                            }))))
                        .child(ds::tree_row_body(("reference-unit",i))
                            .tooltip({let tip=title.clone();move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)})
                            .child(ds::icon("document",ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .on_click(cx.listener(move|this,event:&gpui::ClickEvent,_,cx|{
                                if event.click_count()>1&&!matches!(event,gpui::ClickEvent::Keyboard(_)){return;}
                                if let Err(e)=this.choose_reference_leaf(stamp,collection.clone(),unit.clone(),cx){this.report(Err(e),"");}cx.notify();
                            }))))
                },
                Row::Child{collection,unit,depth,child}=>{
                    let title=if child.title.is_empty(){crate::i18n::text("text-notes").to_owned()}else{display_untrusted(&child.title,220)};
                    Some(ds::tree_row_shell(active)
                        .child(guides(depth,width))
                        .child(div().w(px(ds::TREE_CARET_WIDTH)).h_full().flex_shrink_0())
                        .child(ds::tree_row_body(("reference-child",i))
                            .tooltip({let title=title.clone();move|window,cx|gpui_component::tooltip::Tooltip::new(title.clone()).build(window,cx)})
                            .child(ds::icon(child.icon,ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .on_click(cx.listener(move|this,event:&gpui::ClickEvent,window,cx|{
                                if event.click_count()>1&&!matches!(event,gpui::ClickEvent::Keyboard(_)){return;}
                                if let Err(e)=this.choose_reference_child(stamp,collection.clone(),unit.clone(),child.clone(),window,cx){this.report(Err(e),"");}cx.notify();
                            }))))
                },
                Row::Loading{depth}=>Some(ds::tree_row_shell(false)
                    .child(guides(depth,width))
                    .child(div().w(px(ds::TREE_CARET_WIDTH)).h_full().flex_shrink_0())
                    .child(div().h_full().flex().items_center().text_xs().text_color(rgb(ds::MUTED)).child(crate::i18n::text("ui.desktop-ui.loading")))),
                Row::More{collection,depth,append}=>Some(ds::tree_row_shell(false)
                    .child(ds::tree_row_focus(div().id(("reference-page",i)).tab_index(0).h_full().flex_1().min_w_0().flex().items_center())
                        .tooltip({let tip=crate::i18n::action(if append{"desktop-load-more"}else{"library-reference-load"}).full;move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)})
                        .child(guides(depth,width))
                        .child(div().w(px(ds::TREE_CARET_WIDTH)).h_full().flex_shrink_0())
                        .child(div().flex_1().min_w_0().flex().items_center().gap_1().pr_1().text_sm()
                            .child(ds::icon("more",ds::MUTED,15.))
                            .child(div().flex_1().min_w_0().truncate().child(crate::i18n::action(if append{"desktop-load-more"}else{"library-reference-load"}).label)))
                        .on_click(cx.listener(move|this,_,_,cx|{let r=this.reference_tree_scope(stamp,collection.as_deref()).and_then(|_|this.load_reference_page(collection.as_deref(),append));if let Err(e)=r{this.report(Err(e),"");}cx.notify();}))))
            }
        }).collect::<Vec<_>>()
    })).h(px(n.min(14)as f32*ds::TREE_ROW_HEIGHT)))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn reference_children_are_real_manifest_members_and_occurrence_scoped()->Result<()>{
        let tmp=tempfile::tempdir()?;
        let mut lib=Library::open(tmp.path().join("library"))?;
        let left=lib.create_collection(lib.organization()?.revision,"Left",None)?;
        let right=lib.create_collection(lib.organization()?.revision,"Right",None)?;
        let id=lib.create("Same literature")?;
        lib.set_collection_membership(&id,lib.load(&id)?.revision,&left,true)?;
        lib.set_collection_membership(&id,lib.load(&id)?.revision,&right,true)?;
        for filename in ["source.pdf","source.html"]{
            let path=tmp.path().join(filename);std::fs::write(&path,b"fixture")?;lib.add_attachment(&id,&path)?;
        }
        lib.add_note(&id,"# Notes\nbody")?;
        let m=lib.load(&id)?;
        let leaf=ItemSummary{id:id.clone(),title:m.title.clone(),revision:m.revision};
        let epoch=Arc::new(());
        let mut tree=ReferenceTree::default();let org=lib.organization()?;
        tree.rebind(&epoch,&org,0);
        for group in [&left,&right]{
            tree.expanded.insert(Some(group.clone()));
            tree.install(Some(group),false,vec![leaf.clone()],None)?;
        }
        let counts=BTreeMap::from([(left.clone(),1),(right.clone(),1)]);
        let k1=UnitKey::new(Some(left.clone()),&leaf);let k2=UnitKey::new(Some(right.clone()),&leaf);
        // Merely listing the parent does not read or expose attachments.
        assert!(!projection(&org,&counts,&tree).iter().any(|r|matches!(r,Row::Child{..})));
        let children=tree_children(&m);
        assert_eq!(children.len(),3);
        assert!(children.iter().all(|child|match child.kind{
            TreeKind::Attachment=>m.attachments.iter().any(|a|a.id==child.id&&a.version==child.version&&a.sha256==child.sha),
            TreeKind::Note=>m.notes.iter().any(|n|n.id==child.id&&n.sha256==child.sha),
        }));
        tree.unit_expansions.insert(k1.clone(),UnitExpansion{request:1,children:Some(children.clone())});
        let rows=projection(&org,&counts,&tree);
        assert_eq!(rows.iter().filter(|r|matches!(r,Row::Child{collection:Some(c),..} if c==&left)).count(),3);
        assert_eq!(rows.iter().filter(|r|matches!(r,Row::Child{collection:Some(c),..} if c==&right)).count(),0);
        tree.unit_expansions.insert(k2,UnitExpansion{request:2,children:Some(children)});
        tree.unit_expansions.remove(&k1);
        let rows=projection(&org,&counts,&tree);
        assert_eq!(rows.iter().filter(|r|matches!(r,Row::Child{collection:Some(c),..} if c==&right)).count(),3);
        let mut changed=leaf.clone();changed.revision+=1;
        tree.install(Some(&right),false,vec![changed],None)?;
        assert!(!projection(&org,&counts,&tree).iter().any(|r|matches!(r,Row::Child{..})));
        Ok(())
    }
    #[test]
    fn tree_guides_align_with_ancestor_caret_and_preserve_label_width(){
        for width in [128.,200.,340.]{
            let effective=shown_depth(usize::MAX,width);
            assert!(effective as f32*GUIDE_STEP+84.<=width);
            assert_eq!(shown_depth(1,width),1);
            assert_eq!(guide_center(0),crate::design_system::TREE_CARET_WIDTH/2.);
            for level in 0..effective{
                assert_eq!(guide_center(level),level as f32*GUIDE_STEP+guide_center(0));
                assert!(guide_center(level)+GUIDE_WIDTH/2.<(level+1)as f32*GUIDE_STEP);
            }
            assert_eq!(shown_depth(usize::MAX,width),shown_depth(usize::MAX-1,width));
        }
        assert_eq!(shown_depth(3,200.),3);
        assert_eq!(shown_depth(3,128.),2);
        assert_eq!(shown_depth(3,0.),0);
    }
    #[test]
    fn one_selected_reference_or_collection_even_with_shared_unit(){
        let unit=ItemSummary{id:"one".into(),title:"Same literature".into(),revision:1};
        let rows=vec![
            Row::Folder{row:TreeRow{id:"a".into(),name:"A".into(),depth:1,has_children:true,count:1},open:true},
            Row::Leaf{collection:Some("a".into()),unit:unit.clone(),depth:2},
            Row::Folder{row:TreeRow{id:"b".into(),name:"B".into(),depth:1,has_children:true,count:1},open:true},
            Row::Leaf{collection:Some("b".into()),unit,depth:2},
        ];
        let chosen=(Some("a".into()),"one".into());
        assert_eq!(selected_row(&rows,Some("a"),Some(&chosen),Some("one")),Some(1));
        assert_eq!(selected_row(&rows,Some("b"),Some(&chosen),Some("one")),Some(1));
        assert_eq!(selected_row(&rows,Some("a"),None,Some("one")),Some(0));
        assert_eq!(selected_row(&rows,Some("a"),Some(&chosen),Some("other")),Some(0));
        assert_eq!(selected_row(&rows[..1],Some("a"),Some(&chosen),Some("one")),Some(0));
        assert_eq!(selected_row(&rows,None,Some(&chosen),Some("one")),Some(1));
    }
    #[test]
    fn actual_unclassified_tree_keeps_leaf_reference_and_canonical_identity()->Result<()>{
        let tmp=tempfile::tempdir()?;
        let mut lib=litshop_core::Library::open(tmp.path().join("library"))?;
        let group=lib.create_collection(lib.organization()?.revision,"Filed",None)?;
        let a=lib.create("A")?;
        let b=lib.create("B")?;
        let c=lib.create("C")?;
        lib.set_collection_membership(&c,lib.load(&c)?.revision,&group,true)?;
        let org=lib.organization()?;
        let counts=BTreeMap::from([(group.clone(),1)]);
        let epoch=Arc::new(());
        let mut tree=ReferenceTree::default();
        tree.rebind(&epoch,&org,lib.desktop_unclassified_count()?);
        let rows=projection(&org,&counts,&tree);
        assert_eq!(rows.len(),2);
        assert!(matches!(rows[1],Row::Unclassified{count:2,open:false}));
        tree.expanded.insert(None);
        let first=lib.desktop_unclassified_page(DesktopSort::default(),None,1)?;
        tree.install(None,false,first.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect(),first.next)?;
        let rows=projection(&org,&counts,&tree);
        assert!(matches!(&rows[2],Row::Leaf{collection:None,unit,..} if unit.id==a));
        assert!(matches!(rows[3],Row::More{collection:None,append:true,..}));
        let cursor=tree.pages[&None].next.as_ref().unwrap();
        let last=lib.desktop_unclassified_page(DesktopSort::default(),Some(cursor),1)?;
        tree.install(None,true,last.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect(),last.next)?;
        let rows=projection(&org,&counts,&tree);
        assert!(matches!(&rows[3],Row::Leaf{collection:None,unit,..} if unit.id==b));
        assert_eq!(selected_row(&rows,Some(&group),Some(&(None,b.clone())),Some(&b)),Some(3));
        assert_eq!(lib.summary_count()?,3);
        assert_eq!(lib.organization()?,org); // No synthetic collection stored.
        Ok(())
    }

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
        let mut tree=ReferenceTree::default();tree.rebind(&epoch,&org,lib.desktop_unclassified_count()?);
        assert_eq!(projection(&org,&counts,&tree).len(),2);
        tree.expanded.extend([Some(a.clone()),Some(b.clone()),Some(c.clone())]);
        for id in [&b,&c]{
            let page=lib.desktop_page(DesktopSort::default(),Some(id),None,PAGE)?;
            let leaves=page.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect();
            tree.install(Some(id),false,leaves,page.next)?;
        }
        let rows=projection(&org,&counts,&tree);
        let refs=rows.iter().filter_map(|row|if let Row::Leaf{collection,unit,depth}=row{Some((collection,unit,*depth))}else{None}).collect::<Vec<_>>();
        assert_eq!(refs.len(),2);assert_eq!(refs[0].0,&Some(b.clone()));assert_eq!(refs[0].2,3);assert_eq!(refs[1].0,&Some(c.clone()));assert_eq!(refs[1].2,2);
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
        tree.install(Some(&c),false,first,page.next)?;
        let counts=BTreeMap::from([(c.clone(),2)]);
        assert!(projection(&org,&counts,&tree).iter().any(|r|matches!(r,Row::More{collection,append:true,..} if collection.as_deref()==Some(c.as_str()))));
        let page=lib.desktop_page(DesktopSort::default(),Some(&c),Some(&cursor),1)?;
        let last=page.items.into_iter().map(|r|ItemSummary{id:r.id,title:r.title,revision:r.revision}).collect();
        tree.install(Some(&c),true,last,page.next)?;
        assert_eq!(tree.pages[&Some(c.clone())].leaves.len(),2);assert!(tree.pages[&Some(c.clone())].next.is_none());
        assert!(tree.install(Some(&c),true,vec![],None).is_err());
        let stamp=tree.stamp;let org=lib.organization()?;tree.rebind(&epoch,&org,lib.desktop_unclassified_count()?);assert!(!tree.current(&epoch,stamp));assert!(tree.pages.is_empty());
        let new_epoch=Arc::new(());tree.rebind(&new_epoch,&org,lib.desktop_unclassified_count()?);assert!(!tree.bound(&epoch));assert!(tree.expanded.is_empty());
        tree.root_open=false;assert!(projection(&org,&counts,&tree).is_empty());Ok(())
    }
}
