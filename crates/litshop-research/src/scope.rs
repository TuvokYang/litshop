//! Native-only research consent. An approved scope is an immutable snapshot of
//! exact IDs, not a query which can silently gain more members over time.
use anyhow::{ensure, Context, Result};
use litshop_core::{LibraryReader, UnitManifest};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};

/// Exact UUID selection or exact raw membership keys (stable native collection
/// keys from `litshop_core::collection_membership_key`, or legacy literal keys).
/// The request is a local UI input, never an argument accepted from an Agent.
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ResearchScopeRequest {
    SelectedItems { ids: BTreeSet<String> },
    Collections { keys: BTreeSet<String> },
}
pub const MAX_RESEARCH_SCOPE_ITEMS: usize = 512;
pub const MAX_RESEARCH_SCOPE_COLLECTIONS: usize = 32;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct CollectionDetail {
    key: String,
    display_path: Option<String>,
}

#[derive(Clone,Debug)]
pub(crate) enum GrantedScope {
    Library,
    Selected { ids:BTreeSet<String> },
    Collections { ids:BTreeSet<String>, keys:BTreeSet<String>, details:Vec<CollectionDetail>, project_bound:Option<BTreeSet<String>> },
}
impl GrantedScope {
    pub(crate) fn is_library(&self)->bool { matches!(self,Self::Library) }
    pub(crate) fn ids(&self)->Option<&BTreeSet<String>> {
        match self {Self::Library=>None,Self::Selected{ids}|Self::Collections{ids,..}=>Some(ids)}
    }
    pub(crate) fn keys(&self)->Option<&BTreeSet<String>> {
        match self {Self::Collections{keys,..}=>Some(keys),_=>None}
    }
    pub(crate) fn scope_name(&self,write:bool)->&'static str {
        match (self,write) {
            (Self::Library,true)=>"library:read library:write:notes library:write:metadata library:write:create",
            (Self::Library,false)=>"library:read",
            (Self::Selected{..},true)=>"selected_items:read selected_items:write:notes selected_items:write:metadata",
            (Self::Selected{..},false)=>"selected_items:read",
            (Self::Collections{..},true)=>"reviewed_collections:read reviewed_collections:write:notes reviewed_collections:write:metadata",
            (Self::Collections{..},false)=>"reviewed_collections:read",
        }
    }
    /// Complete, bounded native review data. Display it in full, not a
    /// truncated preview. Agent tool settings never carry these private IDs.
    pub(crate) fn details(&self)->Value {
        match self {
            Self::Library=>json!({"kind":"whole_library"}),
            Self::Selected{ids}=>json!({"kind":"selected_items","approved_ids":ids}),
            Self::Collections{ids,details,project_bound,..}=>{
                let mut value=json!({"kind":"reviewed_collections","approved_ids":ids,
                    "collections":details.iter().map(|d|json!({"key":d.key,"display_path":d.display_path})).collect::<Vec<_>>()});
                if project_bound.is_some(){value["project_intersection"]=json!(true);}
                value
            },
        }
    }
    pub(crate) fn prepare(reader:&LibraryReader,request:ResearchScopeRequest)->Result<Self> {
        match request {
            ResearchScopeRequest::SelectedItems{ids}=>{
                ensure!(!ids.is_empty()&&ids.len()<=MAX_RESEARCH_SCOPE_ITEMS,"selected item count exceeds review budget");
                verify_selected(reader,&ids)?;
                Ok(Self::Selected{ids})
            }
            ResearchScopeRequest::Collections{keys}=>{
                validate_keys(&keys)?;
                let details=collection_details(reader,&keys)?;
                ensure!(details.iter().all(|d|d.display_path.is_some()),"requested collection is not active");
                let ids=reader.collection_approval_ids(&keys,MAX_RESEARCH_SCOPE_ITEMS)?;
                ensure!(collection_details(reader,&keys)?==details,"collection definitions changed during review preparation");
                Ok(Self::Collections{ids,keys,details,project_bound:None})
            }
        }
    }
    /// Restrict the caller's original scope to currently attached IDs from
    /// the reviewed project snapshot, without giving collection membership
    /// precedence over that bound. A broad collection is never enumerated.
    pub(crate) fn prepare_project_intersection(reader:&LibraryReader,request:Option<ResearchScopeRequest>,project_ids:&BTreeSet<String>)->Result<Self>{
        ensure!(!project_ids.is_empty() && project_ids.len() <= crate::study_project::MAX_PROJECT_REFERENCES,
            "invalid project reference scope");
        for id in project_ids { validate_id(id)?; }
        match request {
            None=>Self::prepare(reader,ResearchScopeRequest::SelectedItems{ids:project_ids.clone()}),
            Some(ResearchScopeRequest::SelectedItems{ids})=>{
                ensure!(!ids.is_empty() && ids.len()<=MAX_RESEARCH_SCOPE_ITEMS,"invalid selected review scope");
                Self::prepare(reader,ResearchScopeRequest::SelectedItems{ids:ids.intersection(project_ids).cloned().collect()})
            },
            Some(ResearchScopeRequest::Collections{keys})=>{
                validate_keys(&keys)?;
                let details=collection_details(reader,&keys)?;
                ensure!(details.iter().all(|d|d.display_path.is_some()),"requested collection is not active");
                let ids=project_collection_ids(reader,project_ids,&keys)?;
                ensure!(!ids.is_empty(),"no attached project references in requested collection");
                ensure!(collection_details(reader,&keys)?==details,"collection definitions changed during review preparation");
                Ok(Self::Collections{ids,keys,details,project_bound:Some(project_ids.clone())})
            }
        }
    }
    pub(crate) fn verify_review_current(&self,reader:&LibraryReader)->Result<()> {
        match self {
            Self::Library=>Ok(()),
            Self::Selected{ids}=>verify_selected(reader,ids),
            Self::Collections{ids,keys,details,project_bound}=>{
                ensure!(&collection_details(reader,keys)?==details,"collection definitions changed; review again");
                let current=match project_bound {Some(bound)=>project_collection_ids(reader,bound,keys)?,None=>reader.collection_approval_ids(keys,MAX_RESEARCH_SCOPE_ITEMS)?};
                ensure!(&current==ids,"collection membership changed; review again");
                ensure!(&collection_details(reader,keys)?==details,"collection definitions changed; review again");
                Ok(())
            }
        }
    }
    /// Compute live key intersection on every invocation. Stable collection
    /// renames retain identity; deleting a collection/parent disables its key.
    pub(crate) fn effective<'a>(&'a self,reader:&LibraryReader)->Result<EffectiveScope<'a>> {
        let live_keys=match self {
            Self::Collections{keys,..}=>Some(collection_details(reader,keys)?.into_iter()
                .filter(|d|d.display_path.is_some()).map(|d|d.key).collect()),
            _=>None,
        };
        Ok(EffectiveScope{ids:self.ids(),live_keys})
    }
}

pub(crate) struct EffectiveScope<'a> {
    pub(crate) ids:Option<&'a BTreeSet<String>>,
    pub(crate) live_keys:Option<BTreeSet<String>>,
}
impl EffectiveScope<'_> {
    pub(crate) fn is_empty(&self)->bool {
        self.ids.is_some_and(BTreeSet::is_empty)||self.live_keys.as_ref().is_some_and(BTreeSet::is_empty)
    }
    pub(crate) fn ensure_id(&self,id:&str)->Result<()> {
        validate_id(id)?;
        ensure!(!self.is_empty()&&self.ids.is_none_or(|ids|ids.contains(id)),"item outside reviewed native research scope");
        Ok(())
    }
    pub(crate) fn permit_manifest(&self,m:&UnitManifest)->Result<()> {
        self.ensure_id(&m.id)?;
        ensure!(!m.deleted&&self.live_keys.as_ref().is_none_or(|keys|m.metadata.collections.iter().any(|k|keys.contains(k))),
            "item outside current native research scope");
        Ok(())
    }
    /// Core exact authoritative reads currently require *both* approval IDs
    /// and live collection keys, or neither. For selected-only grants the
    /// engine **always** prechecks every requested ID before this targeted
    /// exact read and verifies each resulting manifest afterward. No query of
    /// a non-selected ID or whole-library fallback is made.
    pub(crate) fn exact_params(&self)->(Option<&BTreeSet<String>>,Option<&BTreeSet<String>>) {
        if self.live_keys.is_some() {(self.ids,self.live_keys.as_ref())} else {(None,None)}
    }
    pub(crate) fn load_exact(&self,reader:&LibraryReader,expected:&[(String,u64)])->Result<Vec<UnitManifest>> {
        for (id,_) in expected {self.ensure_id(id)?;}
        let (approved,keys)=self.exact_params();
        let manifests=reader.load_many_exact(expected,approved,keys)?;
        ensure!(manifests.len()==expected.len(),"native exact scope result differs");
        for (m,(id,revision)) in manifests.iter().zip(expected) {
            ensure!(&m.id==id&&m.revision==*revision,"native exact scope manifest differs");
            self.permit_manifest(m)?;
        }
        Ok(manifests)
    }
}
fn validate_id(id:&str)->Result<()> {
    ensure!(uuid::Uuid::parse_str(id)?.to_string()==id,"invalid canonical unit ID");
    Ok(())
}
fn validate_keys(keys:&BTreeSet<String>)->Result<()> {
    ensure!(!keys.is_empty()&&keys.len()<=MAX_RESEARCH_SCOPE_COLLECTIONS,"collection key count exceeds review budget");
    for key in keys {
        ensure!(!key.is_empty()&&key.len()<=1024&&!key.chars().any(char::is_control),"invalid collection membership key");
        if key.starts_with("lit-collection:") {
            ensure!(litshop_core::collection_id_from_membership(key).is_some(),"invalid stable native collection key");
        }
    }
    Ok(())
}
fn verify_selected(reader:&LibraryReader,ids:&BTreeSet<String>)->Result<()> {
    // Never enumerate a private library merely to check selected items.
    for id in ids {
        validate_id(id)?;
        let current=reader.load(id)?;
        ensure!(!current.deleted&&current.id==*id,"selected item unavailable");
        let exact=reader.load_many_exact(&[(id.clone(),current.revision)],None,None)?;
        ensure!(exact.len()==1&&exact[0]==current,"selected item changed while preparing review");
    }
    Ok(())
}
fn project_collection_ids(reader:&LibraryReader,bound:&BTreeSet<String>,keys:&BTreeSet<String>)->Result<BTreeSet<String>> {
    // The explicit native review budget also limits target witness reads.
    // Do not enumerate an arbitrary collection just to compute an intersection.
    ensure!(bound.len()<=MAX_RESEARCH_SCOPE_ITEMS,"project collection candidate count exceeds review budget");
    let mut matched=BTreeSet::new();
    for id in bound {
        let current=reader.load(id)?;
        ensure!(!current.deleted && current.id==*id,"attached project item unavailable");
        let exact=reader.load_many_exact(&[(id.clone(),current.revision)],None,None)?;
        ensure!(exact.len()==1 && exact[0]==current,"project item changed while preparing review");
        if current.metadata.collections.iter().any(|key|keys.contains(key)) {
            matched.insert(id.clone());
        }
    }
    Ok(matched)
}
fn collection_details(reader:&LibraryReader,keys:&BTreeSet<String>)->Result<Vec<CollectionDetail>> {
    let org=if keys.iter().any(|k|k.starts_with("lit-collection:")) {Some(reader.organization()?)} else {None};
    let definitions=org.as_ref().map(|o|o.collections.iter().map(|d|(d.id.as_str(),d)).collect::<BTreeMap<_,_>>()).unwrap_or_default();
    keys.iter().map(|key|{
        if !key.starts_with("lit-collection:") {
            return Ok(CollectionDetail{key:key.clone(),display_path:Some(key.clone())});
        }
        let id=litshop_core::collection_id_from_membership(key).context("invalid stable native collection key")?;
        let mut current=Some(id);
        let mut seen=BTreeSet::new();
        let mut parts=Vec::new();
        while let Some(next)=current {
            let Some(d)=definitions.get(next) else {return Ok(CollectionDetail{key:key.clone(),display_path:None});};
            if d.deleted||!seen.insert(next) {return Ok(CollectionDetail{key:key.clone(),display_path:None});}
            parts.push(d.name.as_str());
            current=d.parent_id.as_deref();
        }
        parts.reverse();
        let path=parts.join("/");
        ensure!(path.len()<=8192,"collection display path exceeds review budget");
        Ok(CollectionDetail{key:key.clone(),display_path:Some(path)})
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ResearchHost,NativeResearchLease};
    use litshop_core::{Library,Metadata,collection_membership_key};
    use std::sync::{Arc,Mutex};

    fn ids(values:&[&str])->BTreeSet<String>{values.iter().map(|s|s.to_string()).collect()}
    fn search(lease:&NativeResearchLease,query:&str)->Result<BTreeSet<String>> {
        let result=lease.call_tool("search_library",&json!({"query":query}))?;
        Ok(result["items"].as_array().unwrap().iter()
            .map(|v|v["id"].as_str().unwrap().to_owned()).collect())
    }

    #[test]
    fn selected_ids_scope_metadata_source_writes_and_review()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("lib");
        let mut lib=Library::open(&root)?;
        let private=lib.create("A private shared needle")?;
        let allowed=lib.create_with_metadata("Z reviewed shared needle",Metadata{abstract_text:Some("汉字材料".into()),..Default::default()})?;
        lib.add_note(&private,"Source-only confidential target")?;
        lib.add_note(&allowed,"Source-only approved target")?;
        let lib=Arc::new(Mutex::new(lib));
        let writer=lib.clone();
        let host=ResearchHost::new(root.clone(),move |r|r.apply(&mut writer.lock().unwrap()))?;
        let review=host.prepare_scoped(true,"Selected native review",ResearchScopeRequest::SelectedItems{ids:ids(&[&allowed])})?;
        assert_eq!(review.approved_ids(),Some(&ids(&[&allowed])));
        assert!(review.collection_keys().is_none());
        assert_eq!(review.scope(),"selected_items:read selected_items:write:notes selected_items:write:metadata");
        assert_eq!(review.scope_details(),json!({"kind":"selected_items","approved_ids":[allowed]}));
        assert!(!review.scope_description().contains(&private));
        let lease=host.issue(review,true)?;
        assert_eq!(search(&lease,"shared needle")?,ids(&[&allowed]));
        assert_eq!(search(&lease,"Source-only")?,ids(&[&allowed]));
        assert!(search(&lease,"confidential target")?.is_empty());
        assert!(lease.call_tool("get_item",&json!({"id":private})).is_err());
        assert!(lease.call_tool("get_verified_excerpt",&json!({"id":private,"expected_revision":2,"kind":"title","offset":0,"length":1})).is_err());
        let text=lease.call_tool("get_verified_excerpt",&json!({"id":allowed,"expected_revision":2,"kind":"abstract","offset":0,"length":6}))?;
        assert_eq!(text["text"],"汉字");
        let bogus=json!({"id":private,"expected_revision":2,"attachment_id":uuid::Uuid::new_v4().to_string(),"version":1,"sha256":"a".repeat(64)});
        assert!(lease.call_tool("get_attachment_info",&bogus).is_err());
        assert!(!lease.tool_names().iter().any(|t|t=="add_item"));
        assert!(lease.call_tool("add_item",&json!({"title":"No bypass"})).is_err());
        assert!(lease.call_tool("add_note",&json!({"id":private,"expected_revision":2,"text":"No bypass"})).is_err());
        assert_eq!(lease.call_tool("add_note",&json!({"id":allowed,"expected_revision":2,"text":"Scoped note"}))?["revision"],3);
        let l=lib.lock().unwrap();
        assert_eq!(l.load(&private)?.notes.len(),1);
        assert_eq!(l.load(&allowed)?.notes.len(),2);
        drop(l);
        lease.revoke()?;
        assert!(lease.call_tool("get_item",&json!({"id":allowed})).is_err());
        Ok(())
    }

    #[test]
    fn direct_attachment_tools_respect_selected_scope_and_exact_version()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("lib");
        let mut lib=Library::open(&root)?;
        let a=lib.create("Approved attachment")?;
        let b=lib.create("Private attachment")?;
        let source_a=tmp.path().join("public.txt");
        let source_b=tmp.path().join("private.txt");
        std::fs::write(&source_a,"科学证据
verified")?;
        std::fs::write(&source_b,"outside scope")?;
        lib.add_attachment(&a,&source_a)?;
        lib.add_attachment(&b,&source_b)?;
        let host=ResearchHost::new(root.clone(), |_|anyhow::bail!("unexpected write"))?;
        let lease=host.issue(host.prepare_scoped(false,"Attachment review",ResearchScopeRequest::SelectedItems{ids:ids(&[&a])})?,true)?;
        let ma=lib.load(&a)?;
        let mb=lib.load(&b)?;
        let actual=&ma.attachments[0];
        let hidden=&mb.attachments[0];
        let mut args=json!({"id":a,"expected_revision":ma.revision,"attachment_id":actual.id,"version":actual.version,"sha256":actual.sha256});
        let item=lease.call_tool("get_item",&json!({"id":a}))?;
        assert_eq!(item["attachments"][0]["sha256"],actual.sha256);
        assert_eq!(item["attachments"][0]["size"],actual.size);
        let info=lease.call_tool("get_attachment_info",&args)?;
        assert_eq!(info["verified_original"],true);
        args["offset"]=json!(0);
        args["length"]=json!(6);
        let result=lease.call_tool("get_attachment_excerpt",&args)?;
        assert_eq!(result["text"],"科学");
        assert_eq!(result["verified_original"],true);
        assert!(!result.to_string().contains("relative_path"));
        assert!(!result.to_string().contains(root.to_str().unwrap()));
        let private=json!({"id":b,"expected_revision":mb.revision,"attachment_id":hidden.id,"version":hidden.version,"sha256":hidden.sha256});
        assert!(lease.call_tool("get_attachment_info",&private).is_err());
        let mut wrong=args.clone();
        wrong["sha256"]=json!("0".repeat(64));
        assert!(lease.call_tool("get_attachment_excerpt",&wrong).is_err());
        lib.add_note(&a,"Revision changes source witness")?;
        assert!(lease.call_tool("get_attachment_excerpt",&args).is_err());
        Ok(())
    }

    #[test]
    fn collection_snapshot_never_expands_and_checks_live_membership()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("lib");
        let mut lib=Library::open(&root)?;
        let parent=lib.create_collection(0,"Parent",None)?;
        let collection=lib.create_collection(1,"Child",Some(&parent))?;
        let key=collection_membership_key(&collection)?;
        let allowed=lib.create_with_metadata("Reviewed needle",Metadata{collections:vec![key.clone()],..Default::default()})?;
        let private=lib.create("Unreviewed needle")?;
        let host=ResearchHost::new(root.clone(), |_|anyhow::bail!("unexpected write"))?;
        let review=host.prepare_scoped(false,"Collection review",ResearchScopeRequest::Collections{keys:ids(&[&key])})?;
        assert_eq!(review.approved_ids(),Some(&ids(&[&allowed])));
        assert_eq!(review.collection_keys(),Some(&ids(&[&key])));
        assert_eq!(review.scope_details()["collections"][0]["display_path"],"Parent/Child");
        let lease=host.issue(review,true)?;
        assert_eq!(search(&lease,"needle")?,ids(&[&allowed]));
        // A later member is never automatically within the consent snapshot.
        lib.set_collection_membership(&private,1,&collection,true)?;
        assert_eq!(search(&lease,"needle")?,ids(&[&allowed]));
        assert!(lease.call_tool("get_item",&json!({"id":private})).is_err());
        lib.rename_collection(2,&collection,"Renamed")?;
        assert_eq!(search(&lease,"needle")?,ids(&[&allowed]));
        lib.set_collection_membership(&allowed,1,&collection,false)?;
        assert!(search(&lease,"needle")?.is_empty());
        assert!(lease.call_tool("get_item",&json!({"id":allowed})).is_err());
        // A deleted stable collection key ceases to authorize even original
        // member IDs whose native manifests still carry historical membership.
        lib.set_collection_membership(&allowed,2,&collection,true)?;
        let revision=lib.load(&allowed)?.revision;
        assert_eq!(search(&lease,"needle")?,ids(&[&allowed]));
        lib.delete_collection(3,&collection)?;
        assert_eq!(lib.load(&allowed)?.revision,revision);
        assert!(search(&lease,"needle")?.is_empty());
        assert!(lease.call_tool("get_item",&json!({"id":allowed})).is_err());
        assert!(lease.call_tool("get_verified_excerpt",&json!({"id":allowed,"expected_revision":revision,"kind":"title","offset":0,"length":1})).is_err());
        Ok(())
    }

    #[test]
    fn prepared_read_witness_fails_late_after_membership_definition_change()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("lib");
        let mut lib=Library::open(&root)?;
        let collection=lib.create_collection(0,"Reviewed evidence",None)?;
        let key=collection_membership_key(&collection)?;
        let id=lib.create_with_metadata("Reviewed exact source",Metadata{collections:vec![key.clone()],..Default::default()})?;
        let host=ResearchHost::new(root.clone(), |_|anyhow::bail!("unexpected write"))?;
        let lease=host.issue(host.prepare_scoped(false,"Late read scope",ResearchScopeRequest::Collections{keys:ids(&[&key])})?,true)?;
        // Prepare a real read, then change only the stable collection
        // definition before the exact late-release verification step.
        let (_,manifests,_)=lease.run(lease.authority.selection.validate(
            crate::tool_runtime::ToolId::GetItem,&json!({"id":id}))?,Arc::new(||true),None)?;
        let (_,_,source)=lease.run(lease.authority.selection.validate(
            crate::tool_runtime::ToolId::GetVerifiedExcerpt,&json!({"id":id,"expected_revision":1,"kind":"title","offset":0,"length":1}))?,Arc::new(||true),None)?;
        assert_eq!(manifests[0].revision,1);
        lib.delete_collection(1,&collection)?;
        assert_eq!(lib.load(&id)?.revision,1);
        let reader=LibraryReader::open(&root)?;
        let live=lease.authority.scope.effective(&reader)?;
        assert!(crate::verify_current(&reader,&live,&manifests).is_err());
        let Some(crate::ReadWitness::Source(snapshot))=source else {panic!("expected exact source witness")};
        let (approved,keys)=live.exact_params();
        assert!(reader.revalidate_agent_source_exact(&snapshot,approved,keys).is_err());
        Ok(())
    }

    #[test]
    fn membership_or_definition_change_invalidates_consent_before_issue()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("lib");
        let mut lib=Library::open(&root)?;
        let collection=lib.create_collection(0,"Review",None)?;
        let key=collection_membership_key(&collection)?;
        let allowed=lib.create_with_metadata("Reviewed",Metadata{collections:vec![key.clone()],..Default::default()})?;
        let host=ResearchHost::new(root, |_|anyhow::bail!("unexpected write"))?;
        let request=ResearchScopeRequest::Collections{keys:ids(&[&key])};
        let review=host.prepare_scoped(false,"Pending review",request.clone())?;
        lib.create_with_metadata("New member",Metadata{collections:vec![key.clone()],..Default::default()})?;
        assert!(host.issue(review,true).is_err());
        let review=host.prepare_scoped(false,"Pending review",request.clone())?;
        lib.rename_collection(1,&collection,"Different path")?;
        assert!(host.issue(review,true).is_err());
        let selected=host.prepare_scoped(false,"Pending selection",ResearchScopeRequest::SelectedItems{ids:ids(&[&allowed])})?;
        lib.delete(&allowed)?;
        assert!(host.issue(selected,true).is_err());
        assert!(host.prepare_scoped(false,"Invalid",ResearchScopeRequest::SelectedItems{ids:ids(&["../bad"])}).is_err());
        Ok(())
    }

    #[test]
    fn definition_deleted_during_review_blocks_scoped_write_even_same_item_revision()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("lib");
        let mut lib=Library::open(&root)?;
        let collection=lib.create_collection(0,"Review writable",None)?;
        let key=collection_membership_key(&collection)?;
        let allowed=lib.create_with_metadata("Reviewed",Metadata{collections:vec![key.clone()],..Default::default()})?;
        let lib=Arc::new(Mutex::new(lib));
        let writer=lib.clone();
        let host=ResearchHost::new(root,move |request|{
            let mut w=writer.lock().unwrap();
            // The item itself remains exactly revision 1; only the
            // collection definition has been deleted after plan review.
            w.delete_collection(1,&collection)?;
            request.apply(&mut w)
        })?;
        let lease=host.issue(host.prepare_scoped(true,"Collection write",ResearchScopeRequest::Collections{keys:ids(&[&key])})?,true)?;
        assert!(lease.call_tool("add_note",&json!({"id":allowed,"expected_revision":1,"text":"Invalidated write"})).is_err());
        assert_eq!(lib.lock().unwrap().load(&allowed)?.revision,1);
        assert!(lib.lock().unwrap().load(&allowed)?.notes.is_empty());
        Ok(())
    }

    #[test]
    fn legacy_collection_exact_case_and_member_bound()->Result<()> {
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("lib");
        let mut lib=Library::open(&root)?;
        let a=lib.create_with_metadata("A common",Metadata{collections:vec!["Review".into()],..Default::default()})?;
        let b=lib.create_with_metadata("B common",Metadata{collections:vec!["review".into()],..Default::default()})?;
        let host=ResearchHost::new(root, |_|anyhow::bail!("unexpected write"))?;
        let lease=host.issue(host.prepare_scoped(false,"Literal review",ResearchScopeRequest::Collections{keys:ids(&["Review"])})?,true)?;
        assert_eq!(search(&lease,"common")?,ids(&[&a]));
        assert!(lease.call_tool("get_item",&json!({"id":b})).is_err());
        let too_many=(0..=MAX_RESEARCH_SCOPE_ITEMS).map(|_|uuid::Uuid::new_v4().to_string()).collect();
        assert!(host.prepare_scoped(false,"Oversized",ResearchScopeRequest::SelectedItems{ids:too_many}).is_err());
        Ok(())
    }
}
