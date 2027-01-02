//! Original WebView library read DTOs backed by the same reviewed ReadScope
//! as the local application RPC. One host-owned instance per scope; call on
//! the serialized background owner lane, never from paint. No HTTP, process,
//! arbitrary path, provider, attachment body, raw manifest or mutation.
use crate::{application_response::Result as Reply,server::NativeWebviewRead,*};
use anyhow::Result;
use serde_json::{json,Map,Value};
use std::{collections::{BTreeMap,BTreeSet,VecDeque},path::Path,sync::{Arc,atomic::{AtomicBool,Ordering}}};
use crate::{server::NativeWebviewPhysicalRoots,native_webview_read::NativeIndexCursor};
use uuid::Uuid;
use litshop_core::{CollectionDefinition,DesktopCursor,DesktopSort};
const TREE_PAGE:usize=128;

const RESULT_LIMIT:u32=12;
const MAX_JSON:usize=1024*1024;
const MAX_SNAPSHOT:usize=512*1024;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum NativeWebviewLibraryError{Invalid,Stale,Unavailable}
impl std::fmt::Display for NativeWebviewLibraryError{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.write_str(match self{Self::Invalid=>"Invalid library read selection",Self::Stale=>"Library view changed",Self::Unavailable=>"Library read unavailable"})
    }
}
impl std::error::Error for NativeWebviewLibraryError{}
use NativeWebviewLibraryError as Error;
fn invalid()->anyhow::Error{Error::Invalid.into()}
fn stale()->anyhow::Error{Error::Stale.into()}
fn unavailable()->anyhow::Error{Error::Unavailable.into()}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum NativeWebviewLocale{ZhCn,EnUs}
impl NativeWebviewLocale{
    fn wire(self)->&'static str{match self{Self::ZhCn=>"zh-CN",Self::EnUs=>"en-US"}}
}

/// Move-only receipt from a successful exact issued-row read. It never
/// crosses a JSON/protobuf boundary and cannot be constructed from a title,
/// attachment count, browser selection or a path. The physical scope and
/// read-view epoch remain private. A later admitted view retires the receipt.
pub struct NativeLibrarySelectionReceipt{
    item:ItemSummary,attachment_count:u32,view_revision:u64,
    roots:Option<NativeWebviewPhysicalRoots>,pins:Vec<std::fs::File>,live:Arc<AtomicBool>,
    collection_stamp:Option<(String,u64)>,
}
impl NativeLibrarySelectionReceipt{
    fn capture(scope:&ReadScope,item:ItemSummary,attachment_count:u32,view_revision:u64,collection_stamp:Option<(String,u64)>)->Result<Self>{
        let roots=scope.native_webview_physical_roots()?;
        let pins=roots.hold_directories()?;
        Ok(Self{item,attachment_count,view_revision,roots:Some(roots),pins,live:Arc::new(AtomicBool::new(true)),collection_stamp})
    }
    pub fn item_id(&self)->&str{&self.item.id}
    pub fn item_revision(&self)->u64{self.item.revision}
    pub fn attachment_count(&self)->u32{self.attachment_count}
    pub fn read_view_revision(&self)->u64{self.view_revision}
    /// The actual trusted native Workbench root, never a request path.
    pub fn verify_current(&self,root:&Path)->Result<()>{
        if !self.live.load(Ordering::Acquire){return Err(stale())}
        self.roots.as_ref().ok_or_else(stale)?.verify_library_path(root).map_err(|_|stale())?;
        if !self.live.load(Ordering::Acquire){return Err(stale())}Ok(())
    }
    /// One admission immediately before actual physical takeover, after the
    /// caller's independent current native surface/transport proof. A later
    /// read selection/dropped scope wins atomically if it revoked first.
    /// No file or native view is opened merely by taking this receipt.
    pub fn claim(mut self,root:&Path)->Result<AdmittedNativeLibrarySelection>{
        self.verify_current(root)?;
        if let Some(stamp)=&self.collection_stamp{
            let reader=litshop_core::LibraryReader::open(root).map_err(|_|stale())?;
            if reader.desktop_collection_tree_stamp().map_err(|_|stale())?!=*stamp{return Err(stale())}
        }
        if self.live.compare_exchange(true,false,Ordering::AcqRel,Ordering::Acquire).is_err(){return Err(stale())}
        let roots=self.roots.take().ok_or_else(stale)?;
        roots.verify_library_path(root).map_err(|_|stale())?;
        Ok(AdmittedNativeLibrarySelection{item:self.item.clone(),attachment_count:self.attachment_count,
            view_revision:self.view_revision,roots,_pins:std::mem::take(&mut self.pins),collection_stamp:self.collection_stamp.take()})
    }
}
impl Drop for NativeLibrarySelectionReceipt{
    fn drop(&mut self){self.live.store(false,Ordering::Release);}
}
/// Consumed exact selection only. Not a physical Wry permit or an attachment
/// payload proof: native owner must still conceal its real child and recheck
/// the exact retained attachment/version/SHA before opening.
pub struct AdmittedNativeLibrarySelection{
    item:ItemSummary,attachment_count:u32,view_revision:u64,
    roots:NativeWebviewPhysicalRoots,_pins:Vec<std::fs::File>,
    collection_stamp:Option<(String,u64)>,
}
impl AdmittedNativeLibrarySelection{
    pub fn item_id(&self)->&str{&self.item.id}
    pub fn item_revision(&self)->u64{self.item.revision}
    pub fn attachment_count(&self)->u32{self.attachment_count}
    pub fn read_view_revision(&self)->u64{self.view_revision}
    pub fn verify_library(&self,root:&Path)->Result<()>{
        self.roots.verify_library_path(root).map_err(|_|stale())?;
        if let Some(stamp)=&self.collection_stamp{
            let reader=litshop_core::LibraryReader::open(root).map_err(|_|stale())?;
            if reader.desktop_collection_tree_stamp().map_err(|_|stale())?!=*stamp{return Err(stale())}
        }
        self.roots.verify_library_path(root).map_err(|_|stale())
    }
}

/// One actual canonical organization snapshot, with the owner-issued
/// subset of collection IDs. No saved search/source receipts or paths.
struct CollectionTree {
    owner:Uuid, stamp:(String,u64), total:u64,unclassified:u64,
    rows:Vec<CollectionDefinition>,issued:BTreeSet<String>,next:Option<NativeIndexCursor<usize>>,
}
#[derive(Clone,PartialEq,Eq)]
enum CollectionScope {Unclassified,Collection(String)}
#[derive(Clone)]
struct CollectionListing {owner:Uuid,stamp:(String,u64),scope:CollectionScope}
impl CollectionTree {
    fn live_rows(org:litshop_core::LibraryOrganization)->Result<Vec<CollectionDefinition>> {
        // Core validates graph, unique IDs, parent reachability and depth.
        // Breadth-first output ensures a parent was issued before its child.
        let mut children=BTreeMap::<Option<String>,Vec<CollectionDefinition>>::new();
        let mut total=0usize;
        for c in org.collections.into_iter().filter(|c|!c.deleted) {
            if !id(&c.id)||c.parent_id.as_deref().is_some_and(|p|!id(p))||c.name.is_empty()||!valid_text(&c.name,512){return Err(unavailable())}
            total+=1;
            children.entry(c.parent_id.clone()).or_default().push(c);
        }
        for rows in children.values_mut(){rows.sort_by(|a,b|a.name.cmp(&b.name).then(a.id.cmp(&b.id)));}
        let mut queue=VecDeque::from(children.remove(&None).unwrap_or_default());
        let mut ordered=Vec::with_capacity(total);
        while let Some(c)=queue.pop_front() {
            if let Some(descendants)=children.remove(&Some(c.id.clone())){queue.extend(descendants)}
            ordered.push(c);
        }
        if ordered.len()!=total||!children.is_empty(){return Err(unavailable())}
        Ok(ordered)
    }
    fn page(&mut self,offset:usize)->Result<Value>{
        if offset>self.rows.len(){return Err(stale())}
        let end=offset.saturating_add(TREE_PAGE).min(self.rows.len());
        let rows=&self.rows[offset..end];
        let data:Vec<_>=rows.iter().map(|row|{
            let mut value=json!({"id":row.id,"name":row.name});
            if let Some(parent)=&row.parent_id{value["parentId"]=json!(parent);}
            value
        }).collect();
        let next=(end<self.rows.len()).then(||NativeIndexCursor::new(end));
        let mut payload=json!({"treeOwner":self.owner.to_string(),"organizationRevision":self.stamp.1.to_string(),
            "total":self.total,"unclassified":self.unclassified,"collections":data,"hasMore":next.is_some()});
        if let Some(cursor)=&next{payload["nextToken"]=json!(cursor.token());}
        let payload=bounded(payload,MAX_JSON)?;
        self.issued.extend(rows.iter().map(|row|row.id.clone()));self.next=next;
        Ok(payload)
    }
}
/// Two trusted host-bound state components: issued rows and the one-use
/// native sealed-result cursor. No browser-supplied cursor escapes this map.
/// The immutable private scope epoch prevents reusing states with another
/// ReadScope instance, even after reopening the same physical library.
pub struct NativeWebviewLibrary{
    scope:Uuid,locale:NativeWebviewLocale,view_revision:u64,
    issued:BTreeMap<String,ItemSummary>,sealed_listing:bool,
    cursor:Option<(String,SealedResultCursor)>,index_cursor:Option<NativeIndexCursor<ItemCursor>>,
    tree:Option<CollectionTree>,collection:Option<CollectionListing>,collection_cursor:Option<NativeIndexCursor<DesktopCursor>>,
    selection_receipts:bool,selection_live:Option<Arc<AtomicBool>>,pending_selection:Option<NativeLibrarySelectionReceipt>,
}
impl NativeWebviewLibrary{
    pub fn new(scope:&ReadScope,locale:NativeWebviewLocale)->Self{
        Self{scope:scope.native_webview_epoch(),locale,view_revision:0,issued:BTreeMap::new(),sealed_listing:false,cursor:None,index_cursor:None,
            tree:None,collection:None,collection_cursor:None,selection_receipts:false,selection_live:None,pending_selection:None}
    }
    fn check(&mut self,scope:&ReadScope,current:&dyn Fn()->bool)->Result<()>{
        if scope.native_webview_epoch()!=self.scope||!current(){self.clear_state();return Err(stale())}
        Ok(())
    }
    pub(crate) fn enable_reader_selection_receipts(&mut self,scope:&ReadScope,current:&dyn Fn()->bool)->Result<()>{
        self.check(scope,current)?;
        self.revoke_selection();
        self.selection_receipts=true;Ok(())
    }
    pub(crate) fn revoke_selection(&mut self){
        if let Some(live)=self.selection_live.take(){live.store(false,Ordering::Release);}
        self.pending_selection.take();
    }
    pub(crate) fn take_selection(&mut self,current:&dyn Fn()->bool)->Option<NativeLibrarySelectionReceipt>{
        if !current(){self.revoke_selection();return None}
        self.pending_selection.take().filter(|receipt|receipt.live.load(Ordering::Acquire))
    }
    fn clear_items(&mut self){
        self.revoke_selection();
        self.issued.clear();self.cursor=None;self.index_cursor=None;self.sealed_listing=false;
        self.collection=None;self.collection_cursor=None;
    }
    fn clear_state(&mut self){self.clear_items();self.tree=None;}
    fn tree_current(&self,scope:&ReadScope,expected:&(String,u64))->Result<()>{
        let actual=scope.native_library_tree_read(|reader|reader.desktop_collection_tree_stamp()).map_err(|_|stale())?;
        if &actual!=expected{return Err(stale())}Ok(())
    }
    fn tree_root(&mut self,scope:&ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        self.tree=None;
        if self.collection.is_some(){self.clear_items();}
        let (generation,org,total,unclassified)=scope.native_library_tree_read(|reader|reader.desktop_collection_tree_snapshot()).map_err(|_|unavailable())?;
        let revision=org.revision;
        if total>MAX_SAFE_ID||unclassified>total{return Err(unavailable())}
        let mut tree=CollectionTree{owner:Uuid::new_v4(),stamp:(generation,revision),total,unclassified,
            rows:CollectionTree::live_rows(org)?,issued:BTreeSet::new(),next:None};
        let page=tree.page(0)?;
        self.tree_current(scope,&tree.stamp)?;self.check(scope,current)?;
        self.tree=Some(tree);Ok(page)
    }
    fn tree_page(&mut self,scope:&ReadScope,current:&dyn Fn()->bool,token:&str)->Result<Value>{
        if !id(token){return Err(invalid())}
        let mut tree=self.tree.take().ok_or_else(stale)?;
        let offset=NativeIndexCursor::consume(&mut tree.next,token).ok_or_else(stale)?;
        self.tree_current(scope,&tree.stamp)?;
        let page=tree.page(offset)?;
        self.check(scope,current)?;self.tree_current(scope,&tree.stamp)?;
        self.tree=Some(tree);Ok(page)
    }
    fn collection_open(&mut self,scope:&ReadScope,current:&dyn Fn()->bool,owner:&str,revision:&str,name:&str)->Result<Value>{
        if !id(owner)||name!="unclassified"&&!id(name){return Err(invalid())}
        let revision=revision.parse::<u64>().ok().filter(|n|n.to_string()==revision).ok_or_else(invalid)?;
        let tree=self.tree.as_ref().filter(|t|t.owner.to_string()==owner&&t.stamp.1==revision).ok_or_else(stale)?;
        let chosen=if name=="unclassified"{CollectionScope::Unclassified}
            else {if !tree.issued.contains(name){return Err(stale())}CollectionScope::Collection(name.to_owned())};
        let listing=CollectionListing{owner:tree.owner,stamp:tree.stamp.clone(),scope:chosen};
        self.collection_page(scope,current,listing,None)
    }
    fn collection_next(&mut self,scope:&ReadScope,current:&dyn Fn()->bool,token:&str)->Result<Value>{
        if !id(token){return Err(invalid())}
        let listing=self.collection.clone().ok_or_else(stale)?;
        let cursor=NativeIndexCursor::consume(&mut self.collection_cursor,token).ok_or_else(stale)?;
        self.collection_page(scope,current,listing,Some(cursor))
    }
    fn collection_page(&mut self,scope:&ReadScope,current:&dyn Fn()->bool,
        listing:CollectionListing,after:Option<DesktopCursor>)->Result<Value>{
        self.clear_items();
        let tree=self.tree.as_ref().filter(|t|t.owner==listing.owner&&t.stamp==listing.stamp).ok_or_else(stale)?;
        self.tree_current(scope,&tree.stamp)?;
        let page=scope.native_library_tree_read(|reader|match &listing.scope{
            CollectionScope::Unclassified=>reader.desktop_unclassified_page(DesktopSort::default(),after.as_ref(),MAX_PAGE as usize),
            CollectionScope::Collection(id)=>reader.desktop_page(DesktopSort::default(),Some(id),after.as_ref(),MAX_PAGE as usize),
        }).map_err(|_|stale())?;
        if page.items.len()>MAX_PAGE as usize||page.next.as_ref().is_some_and(|c|c.generation!=listing.stamp.0||c.scope_revision!=Some(listing.stamp.1)
            ||c.unclassified!=(listing.scope==CollectionScope::Unclassified)||c.sort!=DesktopSort::default()||!c.tags.is_empty()
            ||c.collection.as_deref()!=match &listing.scope{CollectionScope::Unclassified=>None,CollectionScope::Collection(id)=>Some(id.as_str())}
            ||page.items.len()!=MAX_PAGE as usize||page.items.last().is_none_or(|row|row.id!=c.id)||after.as_ref()==Some(c)){return Err(stale())}
        let (issued,items)=issued_rows(page.items.into_iter().map(|row|ItemSummary{id:row.id,title:row.title,revision:row.revision}).collect(),false)?;
        let next=page.next.map(NativeIndexCursor::new);
        let mut result=json!({"items":items,"hasMore":next.is_some()});
        if let Some(c)=&next{result["nextToken"]=json!(c.token());}
        let result=bounded(result,MAX_JSON)?;
        self.tree_current(scope,&listing.stamp)?;self.check(scope,current)?;
        self.issued=issued;self.collection_cursor=next;self.collection=Some(listing);Ok(result)
    }
    /// Clears only this host's issued selection/cursor, not the library or
    /// domain records. The next successful snapshot still advances revision.
    pub fn clear(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        self.check(scope,current)?;self.clear_state();Ok(json!({"ok":true}))
    }
    /// Closed route/body schema matching the original BrowserReadHost.
    /// Only the enclosing native owner may choose scope, locale and epoch;
    /// no direct generic RPC method or browser path is admitted.
    pub fn dispatch(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,route:&str,body:Option<&Value>)->Result<Value>{
        self.check(scope,current)?;
        self.revoke_selection();
        match (route,body){
            ("library/tree",None)=>self.tree_root(scope,current),
            ("library/tree/page",Some(body))=>{
                let b=exact(body,&["token"])?;
                self.tree_page(scope,current,b["token"].as_str().ok_or_else(invalid)?)
            },
            ("library/collection",Some(body))=>{
                let b=exact(body,&["treeOwner","organizationRevision","collection"])?;
                self.collection_open(scope,current,b["treeOwner"].as_str().ok_or_else(invalid)?,
                    b["organizationRevision"].as_str().ok_or_else(invalid)?,b["collection"].as_str().ok_or_else(invalid)?)
            },
            ("library/collection/page",Some(body))=>{
                let b=exact(body,&["token"])?;
                self.collection_next(scope,current,b["token"].as_str().ok_or_else(invalid)?)
            },
            ("library",None)=>self.list(scope,current),
            ("library/page",Some(body))=>{
                let b=exact(body,&["token"])?;
                self.index_page(scope,Some(b["token"].as_str().ok_or_else(invalid)?),current)
            },
            ("library/results",None)=>self.results(scope,current),
            ("library/results/page",Some(body))=>{
                let b=exact(body,&["token"])?;
                self.results_page(scope,b["token"].as_str().ok_or_else(invalid)?,current)
            },
            ("library/select",Some(body))=>{
                let b=exact(body,&["itemId","revision"])?;
                self.select(scope,b["itemId"].as_str().ok_or_else(invalid)?,b["revision"].as_str().ok_or_else(invalid)?,current)
            },
            _=>Err(invalid()),
        }
    }
    pub fn list(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        self.index_page(scope,None,current)
    }
    fn index_page(&mut self,scope:&mut ReadScope,token:Option<&str>,current:&dyn Fn()->bool)->Result<Value>{
        self.check(scope,current)?;
        let after=match token{
            None=>None,
            Some(s) if id(s)&&!self.sealed_listing=>Some(NativeIndexCursor::consume(&mut self.index_cursor,s).ok_or_else(stale)?),
            Some(s) if !id(s)=>return Err(invalid()),
            _=>return Err(stale()),
        };
        self.clear_items();
        let reply=scope.dispatch_native_webview_read(NativeWebviewRead::ListLibrary(ListItems{after:after.clone(),limit:MAX_PAGE})).map_err(|_|if token.is_some(){stale()}else{unavailable()})?;
        let Reply::ItemPage(page)=reply else{return Err(unavailable())};
        if page.items.len()>MAX_PAGE as usize||page.next.as_ref().is_some_and(|next|page.items.len()!=MAX_PAGE as usize||!page.items.last().is_some_and(|last|next.id==last.id&&next.title==last.title)||after.as_ref()==Some(next)){
            return Err(unavailable())
        }
        let (issued,items)=issued_rows(page.items,false)?;
        let next=page.next.map(NativeIndexCursor::new);
        let mut result=json!({"items":items,"hasMore":next.is_some()});
        if let Some(cursor)=&next{result["nextToken"]=json!(cursor.token());}
        let result=bounded(result,MAX_JSON)?;
        self.check(scope,current)?;
        self.issued=issued;self.index_cursor=next;
        Ok(result)
    }
    pub fn results(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        self.result_page(scope,None,current)
    }
    pub fn results_page(&mut self,scope:&mut ReadScope,token:&str,current:&dyn Fn()->bool)->Result<Value>{
        if !id(token){return Err(invalid())}
        self.result_page(scope,Some(token),current)
    }
    fn result_page(&mut self,scope:&mut ReadScope,token:Option<&str>,current:&dyn Fn()->bool)->Result<Value>{
        self.check(scope,current)?;
        let after=match token{
            None=>None,
            Some(s) if self.sealed_listing&&self.cursor.as_ref().is_some_and(|(t,_)|t==s)=>self.cursor.take().map(|(_,c)|c),
            Some(_)=>return Err(stale()),
        };
        // Consume the opaque cursor and clear the previous page before I/O.
        // No partial or stale page remains selectable on any outcome failure.
        self.clear_items();
        let request=ListSealedResearchResults{after,candidate_limit:RESULT_LIMIT};
        let operation=NativeWebviewRead::ListSealedResearchResults(request.clone());
        let reply=scope.dispatch_native_webview_read(operation).map_err(|_|if token.is_some(){stale()}else{unavailable()})?;
        let Reply::SealedResearchResultsPage(page)=reply else{return Err(unavailable())};
        if !crate::result_wire::valid_list(&request,&page){return Err(unavailable())}
        let (issued,items)=issued_rows(page.items,true)?;
        let next=page.next.map(|cursor|(Uuid::new_v4().to_string(),cursor));
        let mut payload=json!({"items":items,"examined":page.examined,"unverified":page.unverified,"hasMore":next.is_some()});
        if let Some((ref token,_))=next{payload["nextToken"]=json!(token)}
        let result=bounded(payload,MAX_JSON)?;
        self.check(scope,current)?;
        self.issued=issued;self.cursor=next;self.sealed_listing=true;
        Ok(result)
    }
    pub fn select(&mut self,scope:&mut ReadScope,item_id:&str,revision:&str,current:&dyn Fn()->bool)->Result<Value>{
        self.check(scope,current)?;
        self.revoke_selection();
        let revision=parse_revision(revision)?;
        if !id(item_id){return Err(invalid())}
        let collection=self.collection.clone();
        if let Some(ref listing)=collection{
            if self.tree.as_ref().is_none_or(|t|t.owner!=listing.owner||t.stamp!=listing.stamp){return Err(stale())}
            self.tree_current(scope,&listing.stamp)?;
        }
        let expected=self.issued.get(item_id).filter(|s|s.revision==revision).cloned().ok_or_else(stale)?;
        let reply=scope.dispatch_native_webview_read(NativeWebviewRead::GetItem(GetItem{id:item_id.into()})).map_err(|_|stale())?;
        let Reply::ItemDetail(detail)=reply else{return Err(stale())};
        if detail.summary.as_ref()!=Some(&expected)||self.sealed_listing&&detail.research_result.is_none(){return Err(stale())}
        let next=self.view_revision.checked_add(1).filter(|v|*v<=MAX_SAFE_ID).ok_or_else(unavailable)?;
        let attachment_count=detail.attachments;
        let projection=project_detail(detail)?;
        let mut snapshot=bounded(json!({
            "viewRevision":next,"locale":self.locale.wire(),"mode":"detail","items":[],
            "selectedItemId":expected.id,"detail":projection,"canSelect":false,"canSearch":false,
            "hasMore":false,"canReviewMetadata":false
        }),MAX_SNAPSHOT)?;
        if let Some(ref listing)=collection{self.tree_current(scope,&listing.stamp)?;}
        self.check(scope,current)?;
        self.view_revision=next;
        // An ordinary read remains read-only and has no native selection
        // receipt by default. Explicit native host request may capture one;
        // inability to pin the scope omits the affordance, not the actual read.
        if self.selection_receipts{
            if let Ok(receipt)=NativeLibrarySelectionReceipt::capture(scope,expected,attachment_count,next,collection.as_ref().map(|x|x.stamp.clone())){
                self.check(scope,current)?;
                // Only this private native selected-row owner can receive saved
                // inspector content. The existing root fence wraps the entire
                // read, and no arbitrary item, attachment or record path is used.
                if let Ok(inspector)=scope.native_library_tree_read(|reader|
                    crate::native_library_inspector::project(reader,receipt.item_id(),receipt.item_revision(),next)){
                    snapshot["nativeInspector"]=inspector;
                    if serde_json::to_vec(&snapshot).map_or(true,|v|v.len()>MAX_SNAPSHOT){
                        if let Some(map)=snapshot.as_object_mut(){map.remove("nativeInspector");}
                    }
                }
                self.check(scope,current)?;
                if let Some(ref listing)=collection{self.tree_current(scope,&listing.stamp)?;}
                self.selection_live=Some(receipt.live.clone());
                self.pending_selection=Some(receipt);
            }
        }
        self.check(scope,current)?;
        Ok(json!({"version":1,"type":"library.snapshot","snapshot":snapshot}))
    }
}

impl Drop for NativeWebviewLibrary{fn drop(&mut self){self.revoke_selection();}}

fn id(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s)}
fn parse_revision(s:&str)->Result<u64>{
    s.parse::<u64>().ok().filter(|n|*n>0&&n.to_string()==s).ok_or_else(invalid)
}
fn exact<'a>(value:&'a Value,keys:&[&str])->Result<&'a Map<String,Value>>{
    value.as_object().filter(|m|m.len()==keys.len()&&keys.iter().all(|k|m.contains_key(*k))).ok_or_else(invalid)
}
fn bounded(value:Value,limit:usize)->Result<Value>{
    if serde_json::to_vec(&value).map_err(|_|unavailable())?.len()>limit{return Err(unavailable())}
    Ok(value)
}
fn valid_text(s:&str,max:usize)->bool{s.len()<=max&&!s.chars().any(char::is_control)}
fn summary(s:&ItemSummary)->Result<Value>{
    if !id(&s.id)||s.revision==0||!valid_text(&s.title,8192){return Err(unavailable())}
    Ok(json!({"id":s.id,"title":s.title,"revision":s.revision.to_string()}))
}
fn issued_rows(rows:Vec<ItemSummary>,sealed:bool)->Result<(BTreeMap<String,ItemSummary>,Vec<Value>)>{
    let mut issued=BTreeMap::new();let mut items=Vec::with_capacity(rows.len());let mut prev:Option<String>=None;
    for row in rows{
        if sealed&&(row.revision<=1||prev.as_ref().is_some_and(|p|p>=&row.id)){return Err(unavailable())}
        items.push(summary(&row)?);
        prev=Some(row.id.clone());
        if issued.insert(row.id.clone(),row).is_some(){return Err(unavailable())}
    }
    Ok((issued,items))
}
fn project_detail(d:ItemDetail)->Result<Value>{
    let s=d.summary.as_ref().ok_or_else(unavailable)?;
    if d.editable.is_some()||!d.manifest_sha256.is_empty()||!crate::result_wire::valid_detail(&d)
        ||d.creators.len()>128||d.creators.iter().any(|v|!valid_text(v,4096)){
        return Err(unavailable())
    }
    let mut payload=json!({"summary":summary(s)?,"creators":d.creators,
        "attachments":d.attachments,"notes":d.notes,"annotations":d.annotations});
    for (key,value) in [("doi",d.doi),("date",d.date),("publication",d.publication),("itemType",d.item_type)]{
        if let Some(value)=value{
            if !valid_text(&value.value,8192){return Err(unavailable())}
            payload[key]=json!(value.value);
        }
    }
    if let Some(v)=d.verification{payload["verification"]=project_verification(v,s.revision)?;}
    if let Some(r)=d.research_result{payload["researchResult"]=project_result(r)?;}
    Ok(payload)
}
fn project_verification(v:LiteratureVerificationSummary,revision:u64)->Result<Value>{
    if !crate::evidence_wire::valid_verification(&v,revision,true)||v.updated_ms.is_none_or(|ms|ms>8_640_000_000_000_000){return Err(unavailable())}
    use BibliographicEvidenceState as B;
    use OriginalEvidenceState as O;
    let bibliography=match B::try_from(v.bibliography){
        Ok(B::PendingRecord)=>"pending_record",Ok(B::ClaimedUnconfirmed)=>"claimed_unconfirmed",
        Ok(B::MetadataMatch)=>"metadata_match",Ok(B::Conflict)=>"conflict",
        Ok(B::InsufficientEvidence)=>"insufficient_evidence",_=>return Err(unavailable()),
    };
    let original=match O::try_from(v.original){
        Ok(O::NotEstablished)=>"not_established",Ok(O::LimitedHtmlIntegrity)=>"limited_html_integrity",
        Ok(O::IntegrityConflict)=>"integrity_conflict",_=>return Err(unavailable()),
    };
    Ok(json!({"unitRevision":v.unit_revision.to_string(),"bibliography":bibliography,"original":original,
        "officialReceipts":v.official_receipts,"htmlOriginals":v.html_originals,"updatedMs":v.updated_ms.ok_or_else(unavailable)?}))
}
fn project_result(r:ResearchResultSummary)->Result<Value>{
    let roles=["final_report","source","script","dependency_manifest","input","output","evidence"];
    let file_roles=r.file_roles.iter().map(|f|{
        let role=f.role.checked_sub(1).and_then(|i|usize::try_from(i).ok()).and_then(|i|roles.get(i)).ok_or_else(unavailable)?;
        Ok(json!({"role":role,"count":f.count}))
    }).collect::<Result<Vec<_>>>()?;
    let mut p=json!({"itemRevision":r.item_revision.to_string(),"completedTasks":r.completed_tasks,"invalidatedTasks":r.invalidated_tasks,
        "doneTodos":r.done_todos,"invalidatedTodos":r.invalidated_todos,"pendingTodos":r.pending_todos,"runningTodos":r.running_todos,
        "fileRoles":file_roles,"attachedRefs":r.attached_refs,"missingRefs":r.missing_refs,"detachedRefs":r.detached_refs,
        "referenceVersions":r.reference_versions,"remoteWorkspaceSnapshotRecorded":r.remote_workspace_snapshot_recorded});
    if let Some(s)=r.resident_service{
        let status=match ResearchTaskStatus::try_from(s.status){
            Ok(ResearchTaskStatus::Pending)=>"pending",Ok(ResearchTaskStatus::Cancelled)=>"cancelled",
            Ok(ResearchTaskStatus::Interrupted)=>"interrupted",Ok(ResearchTaskStatus::Failed)=>"failed",_=>return Err(unavailable()),
        };
        p["residentService"]=json!({"status":status,"attemptCount":s.attempt_count.to_string(),"reservedBeforeFirstLaunch":s.reserved_before_first_launch});
    }
    Ok(p)
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::{Library,Metadata};
    #[test]
    fn native_webview_library_exact_real_list_select_scope_and_revision()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");
        let mut writer=Library::open(&root)?;
        let a=writer.create_with_metadata("真实文献",Metadata{creators:vec!["张三".into(),"作者 B".into()],doi:Some("10.1234/fixture".into()),date:Some("2026".into()),publication:Some("真实出版物".into()),item_type:Some("article-journal".into()),abstract_text:Some("PRIVATE_ABSTRACT_BODY".into()),..Default::default()})?;
        let b=writer.create("Second item")?;
        let file=t.path().join("PRIVATE_ATTACHMENT_FILENAME.txt");std::fs::write(&file,b"PRIVATE_ATTACHMENT_BYTES")?;
        writer.add_attachment(&a,&file)?;writer.add_note(&a,"PRIVATE_NOTE_BODY")?;
        let rev=writer.load(&a)?.revision.to_string();
        let mut scope=ReadScope::open(&root,None)?;
        let mut host=NativeWebviewLibrary::new(&scope,NativeWebviewLocale::ZhCn);
        let q=json!({"itemId":a,"revision":rev});
        assert!(host.dispatch(&mut scope,&||true,"library/select",Some(&q)).is_err());
        let page=host.dispatch(&mut scope,&||true,"library",None)?;
        assert_eq!(page["items"].as_array().unwrap().len(),2);assert_eq!(page["hasMore"],false);
        let value=host.dispatch(&mut scope,&||true,"library/select",Some(&q))?;
        assert_eq!(value["type"],"library.snapshot");let snap=&value["snapshot"];
        assert_eq!(snap["locale"],"zh-CN");assert_eq!(snap["viewRevision"],1);assert_eq!(snap["selectedItemId"],a);
        assert_eq!(snap["detail"]["summary"]["revision"],rev);assert_eq!(snap["detail"]["creators"],json!(["张三","作者 B"]));
        assert_eq!(snap["detail"]["attachments"],1);assert_eq!(snap["detail"]["notes"],1);assert_eq!(snap["canReviewMetadata"],false);
        let raw=value.to_string();
        for forbidden in ["PRIVATE_","manifestSha256","editable",root.to_str().unwrap()]{assert!(!raw.contains(forbidden));}
        let wrong=json!({"itemId":a,"revision":rev,"path":"/outside"});
        assert!(host.dispatch(&mut scope,&||true,"library/select",Some(&wrong)).is_err());
        assert!(host.dispatch(&mut scope,&||true,"library/results/page",Some(&json!({"token":b}))).is_err());
        assert!(host.dispatch(&mut scope,&||true,"library",Some(&json!({}))).is_err());
        assert!(host.dispatch(&mut scope,&||true,"library/delete",Some(&q)).is_err());
        writer.add_note(&a,"Second note")?;
        assert!(host.dispatch(&mut scope,&||true,"library/select",Some(&q)).is_err());
        let newrev=writer.load(&a)?.revision.to_string();
        host.list(&mut scope,&||true)?;
        assert_eq!(host.select(&mut scope,&a,&newrev,&||true)?["snapshot"]["viewRevision"],2);
        host.clear(&mut scope,&||true)?;
        assert!(host.select(&mut scope,&a,&newrev,&||true).is_err());
        host.list(&mut scope,&||true)?;
        let mut reopened=ReadScope::open(&root,None)?;
        assert!(host.select(&mut reopened,&a,&newrev,&||true).is_err());
        assert!(host.select(&mut scope,&a,&newrev,&||true).is_err());
        assert_eq!(writer.load(&a)?.revision.to_string(),newrev);
        Ok(())
    }

    #[test]
    fn private_native_literature_saved_inspector_is_exactly_selected()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");
        let mut w=Library::open(&root)?;let a=w.create("Selected")?;let b=w.create("Unrelated")?;
        w.add_note(&a,"PRIVATE_NOTE_BODY")?;w.add_note(&b,"PRIVATE_OTHER_UNIT")?;
        let rev=w.load(&a)?.revision.to_string();let mut scope=ReadScope::open(&root,None)?;
        let mut host=NativeWebviewLibrary::new(&scope,NativeWebviewLocale::ZhCn);
        let q=json!({"itemId":a,"revision":rev});
        host.list(&mut scope,&||true)?;
        let ordinary=host.dispatch(&mut scope,&||true,"library/select",Some(&q))?;
        assert!(!ordinary.to_string().contains("PRIVATE_"));
        host.enable_reader_selection_receipts(&scope,&||true)?;
        let private=host.dispatch(&mut scope,&||true,"library/select",Some(&q))?;
        assert_eq!(private["snapshot"]["nativeInspector"]["notes"]["rows"][0]["text"],"PRIVATE_NOTE_BODY");
        assert_eq!(private["snapshot"]["nativeInspector"]["itemRevision"],rev);
        assert!(!private.to_string().contains("PRIVATE_OTHER_UNIT"));
        assert!(host.take_selection(&||true).is_some());
        w.add_note(&a,"changed")?;
        assert!(host.dispatch(&mut scope,&||true,"library/select",Some(&q)).is_err());
        Ok(())
    }

    #[test]
    fn native_webview_library_read_guard_and_writer_scope_fail_closed()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");
        let mut writer=Library::open(&root)?;let a=writer.create("Scoped item")?;
        let rev=writer.load(&a)?.revision.to_string();drop(writer);
        let mut scope=ReadScope::open(&root,None)?;let mut host=NativeWebviewLibrary::new(&scope,NativeWebviewLocale::EnUs);
        let calls=std::cell::Cell::new(0);
        let revoked=||{let n=calls.get();calls.set(n+1);n==0};
        assert!(host.list(&mut scope,&revoked).is_err());
        assert!(host.select(&mut scope,&a,&rev,&||true).is_err());
        let mut writer_scope=ReadScope::open_metadata_writer(&root,None)?;
        let mut wrong=NativeWebviewLibrary::new(&writer_scope,NativeWebviewLocale::EnUs);
        assert!(wrong.list(&mut writer_scope,&||true).is_err());
        assert!(writer_scope.dispatch_native_webview_read(NativeWebviewRead::Capabilities).is_err());
        Ok(())
    }

    #[test]
    fn native_webview_library_sealed_candidates_single_use_cursor_and_no_type_guess()->Result<()>{
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");let mut writer=Library::open(&root)?;
        let mut first=None;
        // Real Core candidate scan contains unsealed lookalikes. No title or
        // type-only row can become a fabricated sealed result.
        for i in 0..13{let a=writer.create_with_metadata(&format!("Lookalike {i}"),Metadata{item_type:Some("researchResult".into()),..Default::default()})?;if first.is_none(){first=Some(a);}}
        let ordinary=first.unwrap();let rev=writer.load(&ordinary)?.revision.to_string();
        let mut scope=ReadScope::open(&root,None)?;let mut host=NativeWebviewLibrary::new(&scope,NativeWebviewLocale::EnUs);
        let first=host.results(&mut scope,&||true)?;
        assert_eq!(first["examined"],12);assert_eq!(first["items"],json!([]));assert_eq!(first["hasMore"],true);
        let token=first["nextToken"].as_str().unwrap().to_owned();
        assert!(host.select(&mut scope,&ordinary,&rev,&||true).is_err());
        let next=host.results_page(&mut scope,&token,&||true)?;
        assert_eq!(next["examined"],1);assert_eq!(next["items"],json!([]));assert_eq!(next["hasMore"],false);
        assert!(host.results_page(&mut scope,&token,&||true).is_err());
        let another=host.results(&mut scope,&||true)?["nextToken"].as_str().unwrap().to_owned();
        host.list(&mut scope,&||true)?;assert!(host.results_page(&mut scope,&another,&||true).is_err());
        assert!(host.select(&mut scope,&ordinary,&rev,&||true)?["snapshot"]["detail"].get("researchResult").is_none());
        Ok(())
    }

    #[test]
    fn native_webview_library_actual_published_result_scalar_projection()->Result<()>{
        use litshop_core::{RESEARCH_RESULT_ITEM_TYPE,RESEARCH_RESULT_MANIFEST_KEY,RESEARCH_RESULT_DIGEST_KEY};
        use litshop_research::research_result::{ArchiveContents,ArchivePreview,ArchivedFile,ArchivedTask,ResearchResultManifest,ResultFileRole};
        use litshop_research::study_scheduler::TaskStatus;
        use sha2::{Digest,Sha256};
        let t=tempfile::tempdir()?;let root=t.path().canonicalize()?.join("library");let mut writer=Library::open(&root)?;
        // Publish a real Core-staged synthetic sealed result through the
        // existing domain seal. No provider, workspace exec or fake DTO.
        let title="Published result";let report=t.path().join("PRIVATE_RESULT_FILENAME.md");
        std::fs::write(&report,b"PRIVATE_RESULT_CONTENT")?;
        let mut stage=writer.begin_import_unit(title)?;stage.add_attachment(&report)?;let m=stage.load()?;
        let attachment=&m.attachments[0];let project=Uuid::new_v4().to_string();
        let preview=ArchivePreview{schema:1,unit_id:m.id.clone(),unit_revision:m.revision+1,contents:ArchiveContents{
            title:title.into(),project_id:project.clone(),workspace_id:project,project_generation:1,schedule_revision:3,
            references:vec![],tasks:vec![ArchivedTask{
                id:Uuid::new_v4().to_string(),title:"PRIVATE_ARCHIVED_TASK".into(),revision:2,dependencies:vec![],
                status:TaskStatus::Succeeded,run_id:Some(Uuid::new_v4().to_string()),ended_ms:Some(1),
                result_sha256:Some("a".repeat(64)),
            }],todos:vec![],remote_workspace_snapshot:None,files:vec![ArchivedFile{
                path:attachment.file_name.clone(),role:ResultFileRole::FinalReport,attachment_id:attachment.id.clone(),
                size:attachment.size,sha256:attachment.sha256.clone(),
            }],proposal_id:None,resident_service:None,
        }};
        let reviewed_sha256=preview.review_sha256()?;
        let sealed=ResearchResultManifest{schema:preview.schema,unit_id:preview.unit_id,unit_revision:preview.unit_revision,
            contents:preview.contents,reviewed_sha256:reviewed_sha256.clone(),owner_confirmed_ms:1};
        let raw=serde_json::to_string(&sealed)?;let digest=format!("{:x}",Sha256::digest(raw.as_bytes()));
        let metadata=Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),extra:BTreeMap::from([
            (RESEARCH_RESULT_MANIFEST_KEY.into(),raw),(RESEARCH_RESULT_DIGEST_KEY.into(),digest)
        ]),..Default::default()};
        let item=writer.publish_reviewed_research_result_checked(stage,metadata,&reviewed_sha256,true,&||Ok(()))?;
        let original=writer.load(&item)?;
        assert_eq!(ResearchResultManifest::from_unit(&original)?,sealed);
        let mut scope=ReadScope::open(&root,None)?;let mut host=NativeWebviewLibrary::new(&scope,NativeWebviewLocale::EnUs);
        let page=host.results(&mut scope,&||true)?;
        assert_eq!(page["items"],json!([{"id":item,"title":title,"revision":original.revision.to_string()}]));
        let snap=host.select(&mut scope,&item,&original.revision.to_string(),&||true)?;
        let result=&snap["snapshot"]["detail"]["researchResult"];
        assert_eq!(result["itemRevision"],original.revision.to_string());
        assert_eq!(result["completedTasks"],1);assert_eq!(result["fileRoles"],json!([{"role":"final_report","count":1}]));
        assert!(!snap.to_string().contains("PRIVATE_")&&!snap.to_string().contains(&reviewed_sha256));
        assert_eq!(writer.load(&item)?,original);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn native_webview_library_same_path_replacement_denies_existing_reader()->Result<()>{
        let t=tempfile::tempdir()?;let parent=t.path().canonicalize()?;let root=parent.join("library");
        let mut writer=Library::open(&root)?;let a=writer.create("Original")?;drop(writer);
        let mut scope=ReadScope::open(&root,None)?;let mut host=NativeWebviewLibrary::new(&scope,NativeWebviewLocale::EnUs);
        let page=host.list(&mut scope,&||true)?;
        let revision=page["items"][0]["revision"].as_str().unwrap().to_owned();
        std::fs::rename(&root,parent.join("old-library"))?;
        let mut replacement=Library::open(&root)?;replacement.create("Replacement")?;
        assert!(host.select(&mut scope,&a,&revision,&||true).is_err());
        assert!(host.list(&mut scope,&||true).is_err());
        Ok(())
    }

}
