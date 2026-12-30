//! Type-safe, capability constrained Zotero data compatibility adapter.
use super::*;
use std::collections::{BTreeMap, HashMap};
use litshop_citations::{BibliographicField,apply_bibliographic_field_overrides,bibliographic_field_values};
const MAX_RESULTS: usize = 1000;
const MAX_SCAN: usize = 100000;
const MAX_RESOURCE: usize = 256 * 1024;
const MAX_RESOURCES: usize = 32;
const CREATOR_DETAIL: &str = "lit.compat.creators.v1";
const TAG_DETAIL: &str = "lit.compat.tags.v1";
const RELATION_DETAIL: &str = "lit.compat.relations.v1";
use super::schema;

/// A user-authorized resource payload, not a filesystem path supplied by plugin.
#[derive(Debug, Clone)]
pub struct ResourceGrant {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
    pub attachment: Option<(String, String)>,
}
impl ResourceGrant {
    pub fn from_selected_file(id: &str, path: &Path, mime: &str) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow!("invalid selected resource name"))?;
        Ok(Self {
            id: id.into(),
            name: name.into(),
            mime: mime.into(),
            bytes: read_bounded(path, MAX_RESOURCE as u64)?,
            attachment: None,
        })
    }
    pub fn uri(&self) -> String {
        format!("lit-resource://{}", self.id)
    }
}
/// Native caller approves a named *proposal*, never an arbitrary local path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginOutputGrant {
    pub id: String,
    pub name: String,
    pub max_bytes: usize,
}
impl PluginOutputGrant {
    pub fn uri(&self) -> String { format!("lit-output://{}",self.id) }
}
/// Returned only after successful shutdown. Native caller reviews and writes to
/// the user's selected destination; the worker cannot open or overwrite it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginOutput {
    pub grant_id: String,
    pub name: String,
    pub text: String,
    pub sha256: String,
}
/// Already acquired response provided by an explicitly authorized native caller.
/// No network is performed by this grant or by the plugin bridge.
#[derive(Debug, Clone)]
pub struct HttpResponseGrant {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub body: String,
}
fn canonical_grant_url(input:&str)->Result<String>{
    Ok(checked_offline_url(input,true,false,true)?.to_string())
}

#[derive(Clone, Debug)]
enum ObjectRef {
    Unit(String),
    Note(String, String),
    Attachment(String, String),
    Annotation(String,String),
}
impl ObjectRef {
    fn native(&self) -> &str {
        match self {
            Self::Unit(u) => u,
            Self::Note(_, n) => n,
            Self::Attachment(_, a) => a,
            Self::Annotation(_,a)=>a,
        }
    }
    fn unit(&self) -> &str {
        match self {
            Self::Unit(u) | Self::Note(u, _) | Self::Attachment(u, _) | Self::Annotation(u,_) => u,
        }
    }
    fn kind(&self) -> &str {
        match self {
            Self::Unit(_) => "item",
            Self::Note(..) => "note",
            Self::Attachment(..) => "attachment",
            Self::Annotation(..)=>"annotation",
        }
    }
    fn seed(&self) -> String {
        match self {
            Self::Unit(u) => format!("item:{u}"),
            Self::Note(u, n) => format!("note:{u}:{n}"),
            Self::Attachment(u, a) => format!("attachment:{u}:{a}"),
            Self::Annotation(u,a)=>format!("annotation:{u}:{a}"),
        }
    }
}
/// Only the locally generated opaque Litshop URI vocabulary. No URL
/// decoding, imported aliases, foreign libraries, query or fragment syntax.
fn local_item_uri(raw:&str)->Option<ObjectRef>{
    fn uuid(s:&str)->bool{
        s.len()==36&&s.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_digit()||matches!(b,b'a'..=b'f')})
    }
    if raw.len()>128{return None;}
    let mut parts=raw.strip_prefix("lit://items/")?.split('/');
    let unit=parts.next()?.to_owned();
    if !uuid(&unit){return None;}
    let Some(kind)=parts.next()else{return Some(ObjectRef::Unit(unit));};
    let child=parts.next()?.to_owned();
    if !uuid(&child)||child==unit||parts.next().is_some(){return None;}
    match kind{
        "note"=>Some(ObjectRef::Note(unit,child)),
        "attachment"=>Some(ObjectRef::Attachment(unit,child)),
        "annotation"=>Some(ObjectRef::Annotation(unit,child)),
        _=>None
    }
}
pub(crate) fn numeric_alias(seed: &str) -> u64 {
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    (u64::from_be_bytes(bytes) & ((1u64 << 53) - 1)).max(1)
}
pub(crate) fn key_alias(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let alphabet = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    // 32 distinct human-friendly symbols, 40-bit deterministic 8-character key.
    let mut result = String::with_capacity(8);
    let mut n = u64::from_be_bytes([
        0, 0, 0, digest[0], digest[1], digest[2], digest[3], digest[4],
    ]);
    for _ in 0..8 {
        result.push(alphabet[(n & 31) as usize] as char);
        n >>= 5;
    }
    result
}
fn typed_bibliographic_field(name:&str)->Option<BibliographicField>{
    use BibliographicField::*;
    Some(match name{
        "volume"=>Volume,"issue"=>Issue,"pages"=>Page,"edition"=>Edition,
        "publisher"=>Publisher,"place"=>PublisherPlace,"ISBN"=>Isbn,"ISSN"=>Issn,
        "language"=>Language,"PMID"=>Pmid,"arXiv"=>Arxiv,"shortTitle"=>ShortTitle,
        "journalAbbreviation"=>JournalAbbreviation,"citationKey"=>CitationKey,
        _=>return None,
    })
}
fn effective_citation_key(m:&UnitManifest,values:&BTreeMap<BibliographicField,String>)->String{
    values.get(&BibliographicField::CitationKey)
        .filter(|s|litshop_plugins::citation::valid_citation_key(s)).cloned()
        .unwrap_or_else(||format!("lit-{}",m.id))
}
/// Bibliographic URL/relationship projection. Credentials and local paths
/// are not plugin metadata capabilities, even when the item itself is visible.
fn public_metadata_url(raw:&str)->bool{
    litshop_core::public_item_url(raw)
}
fn visible_metadata_url(raw:Option<&str>)->Option<&str>{
    raw.filter(|u|public_metadata_url(u))
}
fn supported_relation(predicate:&str)->bool{
    matches!(predicate,"dc:relation"|"owl:sameAs"|"dc:replaces"|"dcterms:isPartOf")
}
/// Project the same visible current bibliographic values as typed Item getters.
/// Never forward raw source CSL, opaque extra fields, notes, paths, relations,
/// or converter-provided URLs to the shared native format renderer.
fn citation_projection(m:&UnitManifest)->Value{
    let md=&m.metadata;
    let fields=bibliographic_field_values(m);
    let raw=md.item_type.as_deref().unwrap_or("document");
    let kind=schema::type_name(raw).filter(|t|schema::regular(t)).unwrap_or("document");
    let key=effective_citation_key(m,&fields);
    // Preserve the prior plugin CSL id contract (effective citation key),
    // distinct from native document CSL identity. Explicit key also drives BibTeX.
    let mut v=json!({"id":key,"citation-key":key,"title":m.title,"type":litshop_citations::visible_csl_type(kind)});
    if let Some(date)=md.date.as_deref().filter(|s|!s.trim().is_empty()){
        v["issued"]=litshop_citations::visible_csl_date(date);
    }
    if let Some(doi)=md.doi.as_deref().and_then(litshop_core::identifier::normalize_doi){v["DOI"]=json!(doi);}
    if let Some(url)=visible_metadata_url(md.url.as_deref()){v["URL"]=json!(url);}
    if let Some(text)=&md.abstract_text{v["abstract"]=json!(text);}
    if !md.tags.is_empty(){v["keyword"]=json!(md.tags.join("; "));}
    // Native publicationTitle is a container only for schema-valid item types;
    // publisher/institution/university instead uses the effective typed base,
    // which honours an explicit native clear.
    if schema::storage_field(kind,"publicationTitle").is_some(){
        if let Some(publication)=&md.publication{v["container-title"]=json!(publication);}
    }
    use BibliographicField::*;
    for (field,name,dst) in [
        (Volume,"volume","volume"),(Issue,"issue","issue"),(Page,"pages","page"),
        (Edition,"edition","edition"),(Publisher,"publisher","publisher"),(PublisherPlace,"place","publisher-place"),
        (Isbn,"ISBN","ISBN"),(Issn,"ISSN","ISSN"),(Language,"language","language"),
        (Pmid,"PMID","PMID"),(ShortTitle,"shortTitle","title-short"),(JournalAbbreviation,"journalAbbreviation","container-title-short"),
    ]{
        if schema::storage_field(kind,name).is_some(){
            if let Some(value)=fields.get(&field){v[dst]=json!(value);}
        }
    }
    if let Some(arxiv)=fields.get(&Arxiv){
        v["archive"]=json!("arXiv");v["archive_location"]=json!(arxiv);
    }
    for role in ["author","editor","translator"]{
        let people=creator_details(md).into_iter().filter(|c|c.role==role).map(|c|{
            if c.mode==1{json!({"literal":c.last})}else{json!({"given":c.first,"family":c.last})}
        }).collect::<Vec<_>>();
        if !people.is_empty(){v[role]=json!(people);}
    }
    v
}
const QUICK_COPY_STYLES:[&str;2]=["apa","ieee"];
const QUICK_COPY_MAX_ITEMS:usize=32;
const QUICK_COPY_SYNC_ITEMS:usize=8;
const QUICK_COPY_INPUT_BYTES:usize=128*1024;
const QUICK_COPY_OUTPUT_BYTES:usize=128*1024;
fn quick_copy_style_catalog()->Vec<Value>{
    QUICK_COPY_STYLES.into_iter().filter_map(|name|{
        litshop_citations::bundled_bibliography_style(name).map(|(id,title)|json!({"styleID":id,"title":title,"hasBibliography":true}))
    }).collect()
}
fn quick_copy_style_name(id:&str)->Result<&'static str>{
    QUICK_COPY_STYLES.into_iter().find(|name|
        litshop_citations::bundled_bibliography_style(name).is_some_and(|(style_id,_)|style_id==id)
    ).context("Unsupported bundled Quick Copy style")
}
fn object_identity(r: &ObjectRef) -> Value {
    let seed = r.seed();
    json!({"id":r.native(),"nativeID":r.native(),"numericId":numeric_alias(&seed),"key":key_alias(&seed),"libraryID":1,"kind":r.kind()})
}
fn collection_identity(name: &str) -> Value {
    let seed = format!("collection:{name}");
    json!({"id":name,"membership":name,"path":name,"name":name.rsplit(" / ").next().unwrap_or(name),"numericId":numeric_alias(&seed),"key":key_alias(&seed),"libraryID":1})
}
#[derive(Default)]
struct IdentityIndex {
    by_native: HashMap<String, ObjectRef>,
    by_numeric: HashMap<u64, Vec<String>>,
    by_key: HashMap<String, Vec<String>>,
}
impl IdentityIndex {
    fn insert(&mut self, r: ObjectRef) {
        let native = r.native().to_owned();
        if self.by_native.contains_key(&native) {
            return;
        }
        let seed = r.seed();
        self.by_numeric
            .entry(numeric_alias(&seed))
            .or_default()
            .push(native.clone());
        self.by_key
            .entry(key_alias(&seed))
            .or_default()
            .push(native.clone());
        self.by_native.insert(native, r);
    }
    fn unique(&self, ids: Option<&Vec<String>>) -> Result<Option<ObjectRef>> {
        match ids {
            None => Ok(None),
            Some(ids) if ids.len() == 1 => Ok(self.by_native.get(&ids[0]).cloned()),
            _ => bail!("ambiguous compatibility alias; use stable native UUID"),
        }
    }
    fn find(&self, value: &Value) -> Result<Option<ObjectRef>> {
        if let Some(n) = value.as_u64() {
            return self.unique(self.by_numeric.get(&n));
        }
        let s = value
            .as_str()
            .ok_or_else(|| anyhow!("item identity must be UUID, key or numeric alias"))?;
        if let Some(r) = self.by_native.get(s) {
            return Ok(Some(r.clone()));
        }
        if let Ok(n) = s.parse::<u64>() {
            if let Some(r) = self.unique(self.by_numeric.get(&n))? {
                return Ok(Some(r));
            }
        }
        self.unique(self.by_key.get(s))
    }
}
/// Explicit native UI context snapshot. No Gecko objects, DOM or file paths.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginUiTab {
    pub id: String,
    pub unit_id: String,
    pub target: PluginUiTarget,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginUiTarget {
    Reader { attachment_id: String, version: u64, page: u32 },
    Note { note_id: String },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginUiEvent {
    pub tab_id: String,
    pub action: PluginUiAction,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PluginUiAction { Open, Select, Close, Change }
pub struct LibraryBridge<'a> {
    reader: LibraryReader,
    writer: Option<&'a mut Library>,
    identities: IdentityIndex,
    selection: Vec<String>,
    selected_collection: Option<String>,
    resources: BTreeMap<String, ResourceGrant>,
    resource_bindings: BTreeMap<String,(u64,String)>,
    output_grants: BTreeMap<String, PluginOutputGrant>,
    output_staging: BTreeMap<String, PluginOutput>,
    http_responses: BTreeMap<String, HttpResponseGrant>,
    read_scope: Option<BTreeSet<String>>,
    write_scope: Option<BTreeSet<String>>,
    allow_create: bool,
    ui_tabs: Vec<PluginUiTab>,
    ui_selected: Option<String>,
    ui_events: Vec<PluginUiEvent>,
    organization_sha256: [u8;32],
    organization_collections: BTreeMap<String, Value>,
    deleted_collections: BTreeSet<String>,
}
impl<'a> LibraryBridge<'a> {
    pub fn readonly(root: &Path) -> Result<Self> {
        Self::build(LibraryReader::open(root)?, None,None)
    }
    pub fn with_writer(library: &'a mut Library) -> Result<Self> {
        let reader = LibraryReader::open(library.root())?;
        Self::build(reader, Some(library),None)
    }
    /// Scope is known before discovery. No disposable global summary or
    /// unrelated manifest is opened to populate an invocation's alias table.
    pub fn readonly_scoped(root:&Path,ids:Vec<String>)->Result<Self>{
        Self::build(LibraryReader::open(root)?,None,Some(ids))
    }
    pub fn with_writer_scoped(library:&'a mut Library,ids:Vec<String>)->Result<Self>{
        let reader=LibraryReader::open(library.root())?;
        Self::build(reader,Some(library),Some(ids))
    }
    fn scoped_identities(reader:&LibraryReader,ids:Vec<String>)->Result<(BTreeSet<String>,IdentityIndex)>{
        ensure!(ids.len()<=MAX_SCAN,"read scope exceeds compatibility budget");
        let scope=ids.into_iter().collect::<BTreeSet<_>>();
        let mut identities=IdentityIndex::default();
        for id in &scope{
            let m=reader.load(id)?;
            if m.deleted{continue;}
            identities.insert(ObjectRef::Unit(m.id.clone()));
            for n in &m.notes{identities.insert(ObjectRef::Note(m.id.clone(),n.id.clone()));}
            for a in &m.attachments{identities.insert(ObjectRef::Attachment(m.id.clone(),a.id.clone()));}
            for a in &m.annotations{identities.insert(ObjectRef::Annotation(m.id.clone(),a.id.clone()));}
        }
        Ok((scope,identities))
    }
    fn build(reader: LibraryReader, writer: Option<&'a mut Library>,ids:Option<Vec<String>>) -> Result<Self> {
        let (read_scope,identities)=if let Some(ids)=ids{
            let (scope,identities)=Self::scoped_identities(&reader,ids)?;
            (Some(scope),identities)
        }else{
            let mut identities=IdentityIndex::default();
            for i in reader.list()?{identities.insert(ObjectRef::Unit(i.id));}
            (None,identities)
        };
        let allow_create = writer.is_some()&&read_scope.is_none();
        let organization = reader.organization()?;
        let definitions = organization.collections.iter().map(|d| (d.id.as_str(), d)).collect::<BTreeMap<_,_>>();
        let deleted_collections=organization.collections.iter().filter(|d|d.deleted).map(|d|d.id.clone()).collect();
        let mut organization_collections = BTreeMap::new();
        for d in organization.collections.iter().filter(|d| !d.deleted) {
            let key = litshop_core::collection_membership_key(&d.id)?;
            let mut parts = vec![d.name.clone()];
            let mut parent = d.parent_id.as_deref();
            // Core validates acyclic hierarchy; cap traversal at the definition count.
            for _ in 0..definitions.len() {
                let Some(id) = parent else { break };
                let Some(p) = definitions.get(id) else { break };
                parts.push(p.name.clone()); parent = p.parent_id.as_deref();
            }
            parts.reverse();
            let seed = format!("collection:{key}");
            organization_collections.insert(key.clone(), json!({"id":d.id,"membership":key,"path":parts.join("/"),"name":d.name,
                "parentID":d.parent_id,"parentNumericId":d.parent_id.as_ref().and_then(|id|litshop_core::collection_membership_key(id).ok()).map(|k|numeric_alias(&format!("collection:{k}"))),
                "numericId":numeric_alias(&seed),"key":key_alias(&seed),"libraryID":1}));
        }
        Ok(Self {
            reader,
            writer,
            identities,
            selection: vec![],
            selected_collection: None,
            resources: BTreeMap::new(),
            resource_bindings: BTreeMap::new(),
            output_grants:BTreeMap::new(),
            output_staging:BTreeMap::new(),
            http_responses:BTreeMap::new(),
            read_scope,
            write_scope: None,
            allow_create,
            ui_tabs: vec![],
            ui_selected: None,
            ui_events: vec![],
            organization_sha256: Sha256::digest(serde_json::to_vec(&organization)?).into(),
            organization_collections,
            deleted_collections,
        })
    }
    pub(crate) fn root(&self) -> &Path {
        self.reader.root()
    }
    /// Explicit native UI selection snapshot; does not fake browser/GPUI DOM.
    pub fn with_selection(mut self, ids: Vec<String>, collection: Option<String>) -> Result<Self> {
        ensure!(ids.len() <= 100, "too many selected items");
        for id in &ids {
            if self.check_read(id).is_ok(){self.reader.load(id)?;}
        }
        self.selection = ids;
        self.selected_collection = collection;
        Ok(self)
    }
    /// Caller passes real native tab state and a bounded event batch. Only tabs
    /// visible under this run's read scope are serialized to the worker.
    pub fn with_ui_tabs(mut self, tabs: Vec<PluginUiTab>, selected: Option<String>, events: Vec<PluginUiEvent>) -> Result<Self> {
        ensure!(tabs.len() <= 32 && events.len() <= 64, "plugin UI context budget exceeded");
        let mut tab_ids = BTreeSet::new();
        for t in &tabs {
            ensure!(valid_component(&t.id, 128) && tab_ids.insert(t.id.clone()), "invalid/duplicate tab ID");
            // Native caller may provide a mixed workspace snapshot; keep
            // private tab IDs only for validating event references, never
            // hydrate their manifests under this invocation's read scope.
            if self.check_read(&t.unit_id).is_err(){continue;}
            let m = self.reader.load(&t.unit_id)?;
            ensure!(!m.deleted, "tab item deleted");
            match &t.target {
                PluginUiTarget::Reader { attachment_id, version, page } => {
                    ensure!(*page > 0 && *version > 0 && m.attachments.iter().any(|a| a.id == *attachment_id && a.version == *version), "unknown reader attachment/version/page");
                }
                PluginUiTarget::Note { note_id } => {
                    ensure!(m.notes.iter().any(|n| n.id == *note_id), "unknown note tab");
                }
            }
        }
        ensure!(selected.as_ref().map(|s| tab_ids.contains(s)).unwrap_or(true)
            && events.iter().all(|e| tab_ids.contains(&e.tab_id)), "unknown selected/event tab");
        self.ui_tabs = tabs; self.ui_selected = selected; self.ui_events = events;
        Ok(self)
    }
    /// Restrict this invocation to known native parent unit UUIDs.
    pub fn with_read_scope(mut self, ids: Vec<String>) -> Result<Self> {
        let (scope,identities)=Self::scoped_identities(&self.reader,ids)?;
        // A legacy unscoped constructor may have seeded private aliases.
        // Reset completely so a private synthetic collision cannot suppress
        // an approved alias or disclose membership through an ambiguity.
        self.read_scope=Some(scope);
        self.identities=identities;
        if self.write_scope.is_none(){self.allow_create=false;}
        Ok(self)
    }
    /// Explicit native write boundary. New items are forbidden unless allowed.
    pub fn with_write_scope(mut self, ids: Vec<String>, allow_create: bool) -> Result<Self> {
        for id in &ids {
            self.reader.load(id)?;
        }
        self.write_scope = Some(ids.into_iter().collect());
        self.allow_create = allow_create;
        Ok(self)
    }
    /// Resource data is supplied by the native caller, never by plugin path.
    pub fn grant_resource(&mut self, r: ResourceGrant) -> Result<()> {
        ensure!(
            valid_component(&r.id, 128)
                && r.name.len() <= 256
                && r.mime.len() <= 128
                && !r.name.chars().any(char::is_control),
            "invalid resource descriptor"
        );
        ensure!(
            r.bytes.len() <= MAX_RESOURCE && self.resources.len() < MAX_RESOURCES,
            "resource budget exceeded"
        );
        ensure!(!self.resources.contains_key(&r.id), "duplicate resource ID");
        if let Some((unit, attachment)) = &r.attachment {
            self.check_read(unit)?;
            let m=self.reader.load(unit)?;
            ensure!(!m.deleted,"attachment parent deleted");
            let a=m.attachments.iter().find(|a|a.id==*attachment).ok_or_else(||anyhow!("unknown attachment resource"))?;
            // Caller supplied bytes are an explicit projection, not necessarily
            // byte-identical to the PDF (e.g. extracted text). Bind the grant
            // to the exact committed attachment identity, version and hash.
            self.resource_bindings.insert(r.id.clone(),(a.version,a.sha256.clone()));
        }
        self.resources.insert(r.id.clone(), r);
        Ok(())
    }
    fn resource_live(&self,r:&ResourceGrant)->bool {
        let Some((unit,attachment))=&r.attachment else{return true;};
        if self.check_read(unit).is_err(){return false;}
        let Some((version,sha))=self.resource_bindings.get(&r.id) else{return false;};
        self.reader.load(unit).ok().is_some_and(|m|!m.deleted&&m.attachments.iter().any(|a|a.id==*attachment&&a.version==*version&&a.sha256==*sha))
    }
    pub fn grant_output(&mut self, grant: PluginOutputGrant) -> Result<()> {
        ensure!(valid_component(&grant.id,128) && !grant.name.contains('/') && !grant.name.contains('\\')
            && grant.name.len() <= 256 && safe_relative(&grant.name).is_ok()
            && grant.max_bytes>0 && grant.max_bytes<=MAX_RESOURCE
            && self.output_grants.len()<16 && !self.output_grants.contains_key(&grant.id),
            "invalid or duplicate output proposal grant");
        self.output_grants.insert(grant.id.clone(),grant);
        Ok(())
    }
    pub fn grant_http_response(&mut self, mut grant: HttpResponseGrant) -> Result<()> {
        grant.url=canonical_grant_url(&grant.url)?;
        ensure!((200..=599).contains(&grant.status) && grant.content_type.len() <= 256
            && !grant.content_type.chars().any(char::is_control) && grant.body.len() <= MAX_RESOURCE
            && self.http_responses.len()<16 && !self.http_responses.contains_key(&grant.url),
            "invalid or duplicate HTTP response grant");
        let total=self.http_responses.values().map(|r|r.body.len()).sum::<usize>();
        ensure!(total.saturating_add(grant.body.len())<=1024*1024,"HTTP response grant aggregate budget exceeded");
        self.http_responses.insert(grant.url.clone(),grant);
        Ok(())
    }
    /// Render only the exact known scoped bibliographic revisions. Unlike
    /// document rendering from the whole library, this uses the existing
    /// credential-filtered public citation projection, not raw native CSL.
    fn quick_copy_bundle(&self,items:&[Value],style_id:&str)->Result<Value>{
        use litshop_citations::{API_VERSION,CitationRequest,CitationCluster,CitationItemRequest,render_projected};
        let style=quick_copy_style_name(style_id)?;
        ensure!(!items.is_empty()&&items.len()<=QUICK_COPY_MAX_ITEMS,"Quick Copy item limit");
        let mut requested=Vec::with_capacity(items.len());let mut seen=BTreeSet::new();
        for input in items{
            let args=input.as_object().context("Quick Copy expected item revision")?;
            ensure!(args.len()==2&&args.contains_key("id")&&args.contains_key("revision"),"Invalid Quick Copy item identity");
            let id=input["id"].as_str().filter(|s|!s.is_empty()&&s.len()<=128).context("Canonical Quick Copy item ID required")?;
            let revision=input["revision"].as_u64().filter(|v|*v>0&&*v<=9_007_199_254_740_991).context("Exact Quick Copy revision required")?;
            ensure!(matches!(self.identities.by_native.get(id),Some(ObjectRef::Unit(unit)) if unit==id),"Known bibliographic item required");
            self.check_read(id)?;
            ensure!(seen.insert(id),"Duplicate Quick Copy item");
            requested.push((id.to_owned(),revision));
        }
        let mut projected=BTreeMap::new();let mut digests=BTreeMap::new();let mut budget=0usize;
        for (id,expected) in &requested{
            let m=self.reader.load(id)?;
            ensure!(!m.deleted&&m.id==*id&&m.revision==*expected,"Quick Copy item changed; reload");
            let mut record=citation_projection(&m);
            record["id"]=json!(id);
            // APA/IEEE render the bibliography fields; do not include note,
            // abstract or tag text in a citation-only request.
            if let Some(obj)=record.as_object_mut(){obj.remove("abstract");obj.remove("keyword");}
            budget=budget.checked_add(serde_json::to_vec(&record)?.len()).context("Quick Copy input budget")?;
            ensure!(budget<=QUICK_COPY_INPUT_BYTES,"Quick Copy input too large");
            digests.insert(id.clone(),Sha256::digest(serde_json::to_vec(&m)?));
            projected.insert(id.clone(),(*expected,record));
        }
        let request=CitationRequest{
            api_version:API_VERSION,document_id:"native-plugin-quick-copy".into(),document_revision:1,style:style.into(),
            clusters:vec![CitationCluster{id:"quickcopy".into(),items:requested.iter().map(|(id,_)|CitationItemRequest{unit_id:id.clone(),..Default::default()}).collect(),..Default::default()}],
            ..Default::default()
        };
        let output=render_projected(&projected,&request)?;
        ensure!(output.clusters.len()==1&&output.bibliography.len()==requested.len(),"Incomplete native Quick Copy output");
        let entries=output.bibliography.iter().map(|entry|entry.unit_id.as_str()).collect::<BTreeSet<_>>();
        ensure!(entries.len()==requested.len()&&requested.iter().all(|(id,_)|entries.contains(id.as_str())),"Unexpected Quick Copy bibliography identity");
        for (id,revision) in &requested{
            self.check_read(id)?;
            let current=self.reader.load(id)?;
            ensure!(!current.deleted&&current.revision==*revision&&digests.get(id)==Some(&Sha256::digest(serde_json::to_vec(&current)?)),
                "Quick Copy item changed during rendering; reload");
        }
        let bib_text=output.bibliography.iter().map(|entry|entry.text.plain.as_str()).collect::<Vec<_>>().join("
");
        let bib_html=format!(r#"<div class="csl-bib-body">{}</div>"#,output.bibliography.iter().map(|entry|format!(r#"<div class="csl-entry">{}</div>"#,entry.text.html)).collect::<String>());
        let cite=&output.clusters[0].text;
        let result=json!({"bibliography":{"text":bib_text,"html":bib_html},"citation":{"text":cite.plain,"html":cite.html}});
        ensure!(serde_json::to_vec(&result)?.len()<=QUICK_COPY_OUTPUT_BYTES,"Quick Copy output too large");
        Ok(result)
    }
    fn check_read(&self, id: &str) -> Result<()> {
        ensure!(
            self.read_scope
                .as_ref()
                .map(|scope| scope.contains(id))
                .unwrap_or(true),
            "item outside authorized read scope"
        );
        Ok(())
    }
    fn check_write(&self, id: &str) -> Result<()> {
        self.check_read(id)?;
        ensure!(
            self.writer.is_some()
                && self
                    .write_scope
                    .as_ref()
                    .map(|scope| scope.contains(id))
                    .unwrap_or(true),
            "item outside authorized write scope"
        );
        Ok(())
    }
    fn insert_children(&mut self, m: &UnitManifest) {
        self.identities.insert(ObjectRef::Unit(m.id.clone()));
        for n in &m.notes {
            self.identities
                .insert(ObjectRef::Note(m.id.clone(), n.id.clone()));
        }
        for a in &m.attachments {
            self.identities
                .insert(ObjectRef::Attachment(m.id.clone(), a.id.clone()));
        }
        for a in &m.annotations{
            self.identities.insert(ObjectRef::Annotation(m.id.clone(),a.id.clone()));
        }
    }
    fn resolve(&mut self, value: &Value) -> Result<ObjectRef> {
        if let Some(r) = self.identities.find(value)? {
            self.check_read(r.unit())?;
            return Ok(r);
        }
        // Imported old source key lookup only if unique; never guess a collision.
        let key = value.as_str().unwrap_or("");
        let mut legacy = Vec::new();
        let ids=if let Some(scope)=&self.read_scope{scope.iter().cloned().collect::<Vec<_>>()}
            else{self.reader.list()?.into_iter().map(|i|i.id).collect()};
        ensure!(ids.len()<=MAX_SCAN,"identity lookup exceeds scan budget");
        for id in ids{
            self.check_read(&id)?;
            let m=self.reader.load(&id)?;
            self.insert_children(&m);
            if !key.is_empty() && source_key(&m).as_deref() == Some(key) {
                legacy.push(ObjectRef::Unit(m.id.clone()));
            }
        }
        if let Some(r) = self.identities.find(value)? {
            self.check_read(r.unit())?;
            return Ok(r);
        }
        if legacy.len() == 1 {
            return Ok(legacy.remove(0));
        }
        if legacy.len() > 1 {
            bail!("ambiguous imported Zotero key; use native UUID")
        }
        bail!("item identity was not found")
    }
    fn unit_ref(&mut self, value: &Value) -> Result<String> {
        match self.resolve(value)? {
            ObjectRef::Unit(id) => Ok(id),
            _ => bail!("operation requires a bibliographic parent item"),
        }
    }
    fn resolved_parent(&mut self, p: &Value) -> Result<String> {
        self.unit_ref(p.get("id").ok_or_else(|| anyhow!("item ID required"))?)
    }
    fn load_ref(&mut self, r: ObjectRef) -> Result<Value> {
        self.check_read(r.unit())?;
        let m = self.reader.load(r.unit())?;
        ensure!(!m.deleted, "item deleted");
        self.insert_children(&m);
        match r {
            ObjectRef::Unit(_) => Ok(self.manifest_value(&m)),
            ObjectRef::Note(_, id) => {
                let n = m
                    .notes
                    .iter()
                    .find(|n| n.id == id)
                    .ok_or_else(|| anyhow!("note missing"))?;
                Ok(self.note_value(&m, n))
            }
            ObjectRef::Attachment(_, id) => {
                let a = m
                    .attachments
                    .iter()
                    .find(|a| a.id == id)
                    .ok_or_else(|| anyhow!("attachment missing"))?;
                Ok(self.attachment_value(&m, a))
            }
            ObjectRef::Annotation(_,id)=>{
                let a=m.annotations.iter().find(|a|a.id==id).ok_or_else(||anyhow!("annotation missing"))?;
                Ok(self.annotation_value(&m,a))
            }
        }
    }
    fn annotation_value(&self,m:&UnitManifest,a:&litshop_core::Annotation)->Value{
        let mut v=object_identity(&ObjectRef::Annotation(m.id.clone(),a.id.clone()));
        let truncated=a.text.len().saturating_add(a.comment.len())>MAX_RESOURCE;
        let page=a.page.filter(|p|*p>0);
        v["itemType"]=json!("annotation");
        v["parentNativeID"]=json!(a.attachment_id);
        v["parentNumericId"]=json!(numeric_alias(&format!("attachment:{}:{}",m.id,a.attachment_id)));
        v["unitNativeID"]=json!(m.id);
        v["revision"]=json!(m.revision);
        v["attachmentVersion"]=json!(a.attachment_version);
        v["annotationStale"]=json!(!m.attachments.iter().any(|att|att.id==a.attachment_id&&att.version==a.attachment_version));
        v["annotationType"]=json!(if a.kind.len()<=128{a.kind.as_str()}else{"unknown"});
        v["annotationText"]=if truncated{Value::Null}else{json!(a.text)};
        v["annotationComment"]=if truncated{Value::Null}else{json!(a.comment)};
        v["annotationTruncated"]=json!(truncated);
        v["annotationColor"]=json!(a.color.as_deref().filter(|s|s.len()<=64).unwrap_or(""));
        v["annotationPageLabel"]=json!(page.map(|p|p.to_string()).unwrap_or_default());
        // Native PDF geometry is normalized top-left, not Zotero PDF points.
        // Do not relabel rectangles without a validated page transform.
        v["annotationPosition"]=json!(page.map(|p|json!({"pageIndex":p-1}).to_string()).unwrap_or_default());
        v["annotationPositionPrecision"]=json!("page_only");
        v
    }
    fn note_value(&self, m: &UnitManifest, n: &litshop_core::Note) -> Value {
        let mut v = object_identity(&ObjectRef::Note(m.id.clone(), n.id.clone()));
        let truncated = n.text.len() > MAX_RESOURCE;
        v["itemType"] = json!("note");
        v["parentNativeID"] = json!(m.id);
        v["parentNumericId"] = json!(numeric_alias(&format!("item:{}", m.id)));
        v["revision"] = json!(m.revision);
        v["note"] = if truncated {
            Value::Null
        } else {
            json!(n.text)
        };
        v["noteTruncated"] = json!(truncated);
        v["structuredNote"]=json!(n.document.is_some());
        v["noteResources"]=json!(n.resources.iter().take(128).map(|r|json!({"resourceID":r.resource_id,"fileName":r.file_name,"size":r.size})).collect::<Vec<_>>());
        v["noteResourceCount"]=json!(n.resources.len());
        v
    }
    fn attachment_value(&self, m: &UnitManifest, a: &litshop_core::Attachment) -> Value {
        let count=m.annotations.iter().filter(|n|n.attachment_id==a.id&&n.attachment_version==a.version).count();
        self.attachment_value_with_count(m,a,count)
    }
    fn attachment_value_with_count(&self, m: &UnitManifest, a: &litshop_core::Attachment, annotation_count:usize) -> Value {
        let mut v = object_identity(&ObjectRef::Attachment(m.id.clone(), a.id.clone()));
        v["itemType"] = json!("attachment");
        v["parentNativeID"] = json!(m.id);
        v["parentNumericId"] = json!(numeric_alias(&format!("item:{}", m.id)));
        v["title"] = json!(a.file_name);
        v["attachmentContentType"] = json!(a.media_type);
        v["attachmentFilename"] = json!(a.file_name);
        v["revision"] = json!(m.revision);
        v["attachmentVersion"] = json!(a.version);
        v["annotationCount"]=json!(annotation_count);
        // Resource descriptor is not emitted here; grants are separately permission-gated.
        v
    }
    fn note_source_projection(&self,v:&Value)->Value{
        let label=v.get("label").and_then(Value::as_str).unwrap_or("");
        let Some(unit)=v.get("unit_id").and_then(Value::as_str) else{return json!({"label":label,"unavailable":true})};
        if !valid_component(unit,128)||self.check_read(unit).is_err(){
            return json!({"label":label,"unavailable":true});
        }
        let mut out=json!({"unit_id":unit,"label":label});
        for k in ["attachment_id","delta_id","annotation_id","block_id"]{
            if let Some(s)=v.get(k).and_then(Value::as_str).filter(|s|valid_component(s,128)){out[k]=json!(s);}
        }
        for k in ["attachment_version","page","timestamp_ms","end_timestamp_ms","chapter"]{
            if let Some(n)=v.get(k).and_then(Value::as_u64){out[k]=json!(n);}
        }
        // No arbitrary anchor/import fields, physical paths or unchecked fragment.
        out
    }
    fn note_inline_projection(&self,v:&Value)->Result<Value>{
        let kind=v.get("kind").and_then(Value::as_str).ok_or_else(||anyhow!("invalid inline"))?;
        let text=||v.get("text").and_then(Value::as_str).ok_or_else(||anyhow!("invalid note text"));
        match kind{
            "text"|"bold"|"italic"|"code"=>Ok(json!({"kind":kind,"text":text()?})),
            "link"=>{
                let mut out=json!({"kind":kind,"text":text()?});
                if let Some(raw)=v.get("url").and_then(Value::as_str){
                    if checked_offline_url(raw,false,true,false).is_ok(){out["url"]=json!(raw);}
                }
                if out.get("url").is_none(){out["linkUnavailable"]=json!(true);}
                Ok(out)
            },
            "citation"=>Ok(json!({"kind":kind,"source":self.note_source_projection(&v["source"])})),
            _=>bail!("unsupported native inline projection"),
        }
    }
    fn note_inline_list(&self,v:&Value)->Result<Vec<Value>>{
        let arr=v.as_array().ok_or_else(||anyhow!("invalid note inline list"))?;
        ensure!(arr.len()<=2000,"note inline count exceeded");
        arr.iter().map(|x|self.note_inline_projection(x)).collect()
    }
    fn note_document_projection(&self,d:&Value)->Result<Value>{
        let blocks=d.get("blocks").and_then(Value::as_array).ok_or_else(||anyhow!("invalid note document"))?;
        ensure!(blocks.len()<=1000,"note projection block bound exceeded");
        let mut out=Vec::with_capacity(blocks.len());
        for b in blocks{
            let id=b.get("id").and_then(Value::as_str).filter(|s|valid_component(s,128)).ok_or_else(||anyhow!("invalid block ID"))?;
            let v=&b["content"];
            let kind=v.get("kind").and_then(Value::as_str).ok_or_else(||anyhow!("invalid block kind"))?;
            let mut c=json!({"kind":kind});
            let str_field=|name:&str|v.get(name).and_then(Value::as_str).ok_or_else(||anyhow!("invalid note {name}"));
            match kind{
                "paragraph"|"heading"|"quote"|"task"=>{
                    c["content"]=json!(self.note_inline_list(&v["content"])?);
                    if kind=="heading"{let level=v["level"].as_u64().filter(|n|(1..=6).contains(n)).ok_or_else(||anyhow!("invalid heading"))?;c["level"]=json!(level);}
                    if kind=="task"{c["done"]=json!(v["done"].as_bool().ok_or_else(||anyhow!("invalid task"))?);}
                    if kind=="quote"&&!v["source"].is_null(){c["source"]=self.note_source_projection(&v["source"]);}
                },
                "bulleted"|"numbered"=>{
                    let arr=v["items"].as_array().ok_or_else(||anyhow!("invalid note list"))?;
                    ensure!(arr.len()<=1000,"note list bound");
                    c["items"]=json!(arr.iter().map(|x|self.note_inline_list(x)).collect::<Result<Vec<_>>>()?);
                },
                "code"=>{c["text"]=json!(str_field("text")?);c["language"]=json!(v["language"].as_str().filter(|s|s.len()<=128));},
                "formula"=>c["latex"]=json!(str_field("latex")?),
                "image"=>{let r=str_field("resource_id")?;ensure!(valid_component(r,256),"invalid image resource");c["resource_id"]=json!(r);c["alt"]=json!(str_field("alt")?);},
                "reference"=>c["source"]=self.note_source_projection(&v["source"]),
                "divider"=>{},
                "imported_markup"=>{c["format"]=json!(str_field("format")?);c["source"]=json!(str_field("source")?);},
                "table"=>{
                    fn strings(v:&Value)->Result<Vec<String>>{let a=v.as_array().ok_or_else(||anyhow!("invalid table cells"))?;ensure!(a.len()<=1000,"too many cells");a.iter().map(|c|c.as_str().map(str::to_owned).ok_or_else(||anyhow!("invalid table cell"))).collect()}
                    c["headers"]=json!(strings(&v["headers"])?);
                    let rows=v["rows"].as_array().ok_or_else(||anyhow!("invalid table rows"))?;ensure!(rows.len()<=1000,"too many rows");c["rows"]=json!(rows.iter().map(strings).collect::<Result<Vec<_>>>()?);
                },
                _=>bail!("unsupported native note block projection"),
            }
            out.push(json!({"id":id,"content":c}));
        }
        let result=json!({"format_version":1,"note_id":d["note_id"],"revision":d["revision"],"title":d["title"],"blocks":out,"projection":true});
        ensure!(serde_json::to_vec(&result)?.len()<=384*1024,"note projection output budget exceeded");
        Ok(result)
    }
    /// Resolve the exact known child and its parent at one native revision.
    /// Never search unrelated manifests or accept a caller-supplied parent
    /// as an authority. Return only the same scoped public parent DTO.
    /// Native local URI resolution; no generic key/numeric alias lookup.
    /// A typed child URI binds parent unit and exact child kind. Missing or
    /// ungranted identities are indistinguishable, including tombstones.
    fn exact_uri(&mut self,p:&Value)->Result<Value>{
        let args=p.as_object().context("URI arguments must be an object")?;
        ensure!(args.len()==1&&args.contains_key("uri"),"invalid URI arguments");
        let Some(r)=p["uri"].as_str().and_then(local_item_uri)else{return Ok(Value::Null);};
        let unit=r.unit().to_owned();
        if self.check_read(&unit).is_err(){return Ok(Value::Null);}
        let Ok(m)=self.reader.load(&unit)else{return Ok(Value::Null);};
        if m.deleted{return Ok(Value::Null);}
        ensure!(m.id==unit&&m.revision>0&&m.revision<=9_007_199_254_740_991,"URI snapshot unavailable");
        // The worker caches by native ID: never allow a same-ID object in a
        // different parent or kind to replace one already known.
        if let Some(existing)=self.identities.by_native.get(r.native()){
            if existing.seed()!=r.seed(){return Ok(Value::Null);}
        }
        let count=usize::from(m.id==r.native())
            +m.notes.iter().filter(|n|n.id==r.native()).count()
            +m.attachments.iter().filter(|a|a.id==r.native()).count()
            +m.annotations.iter().filter(|a|a.id==r.native()).count();
        if count==0{return Ok(Value::Null);}
        ensure!(count==1,"ambiguous compatibility URI identity");
        let dto=match &r{
            ObjectRef::Unit(_)=>self.manifest_value(&m),
            ObjectRef::Note(_,id)=>{let Some(n)=m.notes.iter().find(|n|n.id==*id)else{return Ok(Value::Null);};self.note_value(&m,n)},
            ObjectRef::Attachment(_,id)=>{let Some(a)=m.attachments.iter().find(|a|a.id==*id)else{return Ok(Value::Null);};self.attachment_value(&m,a)},
            ObjectRef::Annotation(_,id)=>{
                let Some(a)=m.annotations.iter().find(|a|a.id==*id)else{return Ok(Value::Null);};
                if !m.attachments.iter().any(|att|att.id==a.attachment_id&&att.version==a.attachment_version){return Ok(Value::Null);}
                self.annotation_value(&m,a)
            }
        };
        ensure!(dto["nativeID"]==r.native()&&dto["key"]==key_alias(&r.seed())&&dto["revision"]==m.revision,"invalid URI projection");
        ensure!(serde_json::to_vec(&dto)?.len()<=512*1024,"URI result exceeds compatibility budget");
        self.check_read(&unit)?;
        let current=self.reader.load(&unit)?;
        ensure!(Sha256::digest(serde_json::to_vec(&m)?)==Sha256::digest(serde_json::to_vec(&current)?),"URI item changed during read");
        self.insert_children(&m);
        ensure!(self.identities.by_native.get(r.native()).is_some_and(|found|found.seed()==r.seed()),"ambiguous compatibility URI identity");
        ensure!(self.identities.unique(self.identities.by_key.get(&key_alias(&r.seed())))?.is_some_and(|found|found.seed()==r.seed()),"ambiguous compatibility URI key");
        Ok(dto)
    }
    /// Canonical key lookup only: authorised known identities, no imported
    /// alias fallback or scan. Load a fresh snapshot and bind optional version.
    fn exact_key(&mut self,p:&Value)->Result<Value>{
        let args=p.as_object().context("key arguments must be an object")?;
        ensure!(args.len()==3&&args.contains_key("libraryID")&&args.contains_key("key")&&args.contains_key("expectedRevision"),"invalid key arguments");
        ensure!(p["libraryID"].as_u64()==Some(1),"only native user library is available");
        let key=p["key"].as_str().filter(|k|k.len()==8&&k.bytes().all(|b|b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ".contains(&b))).context("canonical item key required")?;
        let expected=if p["expectedRevision"].is_null(){None}else{Some(p["expectedRevision"].as_u64().filter(|r|*r>0&&*r<=9_007_199_254_740_991).context("invalid expected revision")?)};
        let r=self.identities.unique(self.identities.by_key.get(key))?.context("item key unavailable")?;
        ensure!(key_alias(&r.seed())==key,"item key unavailable");
        let unit=r.unit().to_owned();
        self.check_read(&unit)?;
        let m=self.reader.load(&unit)?;
        ensure!(!m.deleted&&m.id==unit&&m.revision>0&&m.revision<=9_007_199_254_740_991,"item snapshot unavailable");
        ensure!(expected.is_none_or(|v|v==m.revision),"item revision changed");
        let dto=match &r{
            ObjectRef::Unit(_)=>self.manifest_value(&m),
            ObjectRef::Note(_,id)=>self.note_value(&m,m.notes.iter().find(|n|n.id==*id).context("item unavailable")?),
            ObjectRef::Attachment(_,id)=>self.attachment_value(&m,m.attachments.iter().find(|a|a.id==*id).context("item unavailable")?),
            ObjectRef::Annotation(_,id)=>{
                let a=m.annotations.iter().find(|a|a.id==*id).context("item unavailable")?;
                ensure!(m.attachments.iter().any(|att|att.id==a.attachment_id&&att.version==a.attachment_version),"annotation attachment version unavailable");
                self.annotation_value(&m,a)
            }
        };
        ensure!(dto["nativeID"]==r.native()&&dto["key"]==key&&dto["revision"]==m.revision,"invalid item key projection");
        ensure!(serde_json::to_vec(&dto)?.len()<=512*1024,"item key response exceeds compatibility budget");
        self.check_read(&unit)?;
        let current=self.reader.load(&unit)?;
        ensure!(Sha256::digest(serde_json::to_vec(&m)?)==Sha256::digest(serde_json::to_vec(&current)?),"item changed during key read");
        self.insert_children(&m);
        ensure!(self.identities.unique(self.identities.by_key.get(key))?.is_some_and(|found|found.seed()==r.seed()),"ambiguous compatibility key");
        Ok(dto)
    }
    fn exact_parent(&mut self,p:&Value)->Result<Value>{
        let args=p.as_object().context("parent arguments must be an object")?;
        ensure!(args.len()==3&&args.contains_key("id")&&args.contains_key("expectedRevision")&&args.contains_key("expectedParent"),"invalid parent arguments");
        let input=p["id"].as_str().filter(|v|!v.is_empty()&&v.len()<=128).context("canonical child ID required")?;
        let expected=p["expectedRevision"].as_u64().filter(|r|*r>0&&*r<=9_007_199_254_740_991).context("exact child revision required")?;
        let expected_parent=p["expectedParent"].as_str().filter(|v|!v.is_empty()&&v.len()<=128).context("canonical expected parent required")?;
        let child=self.identities.by_native.get(input).cloned().context("known child required")?;
        let unit=child.unit().to_owned();
        self.check_read(&unit)?;
        let m=self.reader.load(&unit)?;
        ensure!(!m.deleted&&m.id==unit&&m.revision==expected,"child parent revision changed");
        let parent=match child {
            ObjectRef::Note(_,id)=>{ensure!(m.notes.iter().any(|n|n.id==id),"note missing");ObjectRef::Unit(unit.clone())},
            ObjectRef::Attachment(_,id)=>{ensure!(m.attachments.iter().any(|a|a.id==id),"attachment missing");ObjectRef::Unit(unit.clone())},
            ObjectRef::Annotation(_,id)=>{
                let a=m.annotations.iter().find(|a|a.id==id).context("annotation missing")?;
                ensure!(m.attachments.iter().any(|att|att.id==a.attachment_id&&att.version==a.attachment_version),"annotation attachment version unavailable");
                ObjectRef::Attachment(unit.clone(),a.attachment_id.clone())
            },
            ObjectRef::Unit(_)=>bail!("child item required"),
        };
        ensure!(parent.native()==expected_parent,"child parent identity changed");
        if let Some(existing)=self.identities.by_native.get(parent.native()){
            ensure!(existing.seed()==parent.seed(),"ambiguous parent identity");
        }
        let dto=match &parent{
            ObjectRef::Unit(_)=>self.manifest_value(&m),
            ObjectRef::Attachment(_,id)=>self.attachment_value(&m,m.attachments.iter().find(|a|a.id==*id).context("attachment missing")?),
            _=>bail!("unsupported parent kind"),
        };
        ensure!(serde_json::to_vec(&dto)?.len()<=512*1024,"parent response exceeds compatibility budget");
        self.check_read(&unit)?;
        let current=self.reader.load(&unit)?;
        ensure!(Sha256::digest(serde_json::to_vec(&m)?)==Sha256::digest(serde_json::to_vec(&current)?),"child parent changed during read");
        self.identities.insert(parent);
        Ok(dto)
    }
    /// Resolve the exact top-level literature for a known item or child.
    /// Annotation ancestry is attachment-version bound, not inferred from IDs.
    fn exact_top_level(&mut self,p:&Value)->Result<Value>{
        let args=p.as_object().context("top-level arguments must be an object")?;
        ensure!(args.len()==5&&["id","expectedRevision","expectedRoot","expectedParent","attachmentVersion"].iter().all(|k|args.contains_key(*k)),"invalid top-level arguments");
        let input=p["id"].as_str().filter(|v|!v.is_empty()&&v.len()<=128).context("canonical item ID required")?;
        let expected=p["expectedRevision"].as_u64().filter(|r|*r>0&&*r<=9_007_199_254_740_991).context("exact item revision required")?;
        let root=p["expectedRoot"].as_str().context("canonical root required")?;
        let r=self.identities.by_native.get(input).cloned().context("known item required")?;
        let unit=r.unit().to_owned();
        self.check_read(&unit)?;
        ensure!(root==unit,"item root identity changed");
        let m=self.reader.load(&unit)?;
        ensure!(!m.deleted&&m.id==unit&&m.revision==expected,"item root revision changed");
        let raw=m.metadata.item_type.as_deref().unwrap_or("document");
        ensure!(!matches!(schema::type_name(raw).unwrap_or(raw),"attachment"|"annotation"|"note"),"bibliographic root required");
        // Do not choose an object from a colliding ID or synthetic alias.
        let occurrences=usize::from(m.id==input)+m.notes.iter().filter(|n|n.id==input).count()
            +m.attachments.iter().filter(|a|a.id==input).count()+m.annotations.iter().filter(|a|a.id==input).count();
        ensure!(occurrences==1&&!m.notes.iter().any(|n|n.id==unit)&&!m.attachments.iter().any(|a|a.id==unit)&&!m.annotations.iter().any(|a|a.id==unit),"ambiguous or missing item");
        match &r{
            ObjectRef::Unit(_)=>ensure!(p["expectedParent"].is_null()&&p["attachmentVersion"].is_null(),"unexpected root parent"),
            ObjectRef::Note(_,id)=>{
                ensure!(m.notes.iter().any(|n|n.id==*id)&&p["expectedParent"]==unit&&p["attachmentVersion"].is_null(),"note parent changed");
            }
            ObjectRef::Attachment(_,id)=>{
                let a=m.attachments.iter().find(|a|a.id==*id).context("attachment missing")?;
                ensure!(p["expectedParent"]==unit&&p["attachmentVersion"].as_u64()==Some(a.version)&&a.version>0,"attachment version changed");
            }
            ObjectRef::Annotation(_,id)=>{
                let a=m.annotations.iter().find(|a|a.id==*id).context("annotation missing")?;
                ensure!(p["expectedParent"]==a.attachment_id&&p["attachmentVersion"].as_u64()==Some(a.attachment_version)&&a.attachment_version>0,"annotation parent version changed");
                ensure!(m.attachments.iter().filter(|att|att.id==a.attachment_id).count()==1&&m.attachments.iter().any(|att|att.id==a.attachment_id&&att.version==a.attachment_version)&&!m.notes.iter().any(|n|n.id==a.attachment_id)&&!m.annotations.iter().any(|n|n.id==a.attachment_id),"annotation attachment version unavailable");
            }
        }
        let root_ref=ObjectRef::Unit(unit.clone());
        let dto=self.manifest_value(&m);
        ensure!(serde_json::to_vec(&dto)?.len()<=512*1024,"root response exceeds compatibility budget");
        self.check_read(&unit)?;
        let current=self.reader.load(&unit)?;
        ensure!(Sha256::digest(serde_json::to_vec(&m)?)==Sha256::digest(serde_json::to_vec(&current)?),"item root changed during read");
        self.insert_children(&m);
        for identity in [&r,&root_ref]{
            let seed=identity.seed();
            ensure!(self.identities.by_native.get(identity.native()).is_some_and(|found|found.seed()==seed)
                &&self.identities.unique(self.identities.by_key.get(&key_alias(&seed)))?.is_some_and(|found|found.seed()==seed)
                &&self.identities.unique(self.identities.by_numeric.get(&numeric_alias(&seed)))?.is_some_and(|found|found.seed()==seed),"ambiguous compatibility ancestry");
        }
        Ok(dto)
    }
    /// Exact current direct child identifiers in native manifest order.
    /// No body, path, resource grant, or recursive traversal is exposed.
    fn direct_children(&mut self,p:&Value)->Result<Value>{
        let args=p.as_object().context("child arguments must be an object")?;
        ensure!(args.len()==3&&args.contains_key("id")&&args.contains_key("expectedRevision")&&args.contains_key("kind"),"invalid child arguments");
        let input=p["id"].as_str().filter(|v|!v.is_empty()&&v.len()<=128).context("canonical parent ID required")?;
        let Some(ObjectRef::Unit(id))=self.identities.by_native.get(input).cloned()else{bail!("known bibliographic parent ID required");};
        self.check_read(&id)?;
        let expected=p["expectedRevision"].as_u64().filter(|r|*r>0&&*r<=9_007_199_254_740_991).context("exact parent revision required")?;
        let kind=p["kind"].as_str().filter(|k|matches!(*k,"note"|"attachment")).context("invalid child kind")?;
        let m=self.reader.load(&id)?;
        ensure!(!m.deleted&&m.id==id&&m.revision==expected,"parent deleted or revision changed");
        let raw=m.metadata.item_type.as_deref().unwrap_or("document");
        ensure!(!matches!(schema::type_name(raw).unwrap_or(raw),"attachment"|"annotation"|"note"),"bibliographic parent required");
        let mut refs=Vec::new();
        if kind=="note"{
            ensure!(m.notes.len()<=MAX_RESULTS,"child count exceeds compatibility budget");
            refs.extend(m.notes.iter().map(|n|ObjectRef::Note(id.clone(),n.id.clone())));
        }else{
            ensure!(m.attachments.len()<=MAX_RESULTS,"child count exceeds compatibility budget");
            refs.extend(m.attachments.iter().map(|a|ObjectRef::Attachment(id.clone(),a.id.clone())));
        }
        let mut seen=BTreeSet::new();let mut items=Vec::new();
        for r in &refs{
            let dto=object_identity(r);
            let native=dto["nativeID"].as_str().context("invalid child identity")?;
            ensure!(seen.insert(native.to_owned()),"duplicate child identity");
            if let Some(existing)=self.identities.by_native.get(native){ensure!(existing.seed()==r.seed(),"ambiguous child identity");}
            items.push(dto);
        }
        let result=json!({"revision":expected,"items":items});
        ensure!(serde_json::to_vec(&result)?.len()<=512*1024,"child response exceeds compatibility budget");
        self.check_read(&id)?;
        let current=self.reader.load(&id)?;
        ensure!(Sha256::digest(serde_json::to_vec(&m)?)==Sha256::digest(serde_json::to_vec(&current)?),"parent changed during child read");
        for r in refs{self.identities.insert(r);}
        Ok(result)
    }
    /// Current managed attachment metadata for a known, exact saved parent.
    /// No filesystem/path or original content is opened; this is not a grant.
    fn best_attachments(&mut self,p:&Value)->Result<Value>{
        let args=p.as_object().context("best attachment arguments must be an object")?;
        ensure!(args.len()==2&&args.contains_key("id")&&args.contains_key("expectedRevision"),"invalid best attachment arguments");
        let input=p["id"].as_str().filter(|id|id.len()<=128).context("canonical parent ID required")?;
        // Unlike generic key lookup, this exact read never discovers candidate
        // parents or opens unrelated manifests to resolve an unknown identity.
        let Some(ObjectRef::Unit(id))=self.identities.by_native.get(input).cloned()else{bail!("known bibliographic parent ID required");};
        self.check_read(&id)?;
        let expected=p["expectedRevision"].as_u64().filter(|r|*r>0&&*r<=9_007_199_254_740_991).context("exact parent revision required")?;
        let m=self.reader.load(&id).map_err(|_|anyhow!("parent unavailable"))?;
        ensure!(!m.deleted&&m.id==id&&m.revision==expected,"parent deleted or revision changed");
        let raw=m.metadata.item_type.as_deref().unwrap_or("document");
        ensure!(!matches!(schema::type_name(raw).unwrap_or(raw),"attachment"|"annotation"|"note"),"bibliographic parent required");
        ensure!(m.attachments.len()<=MAX_RESULTS,"best attachment count exceeds compatibility budget");
        // Native annotations record an exact attachment version. Count in one
        // pass rather than scanning all annotations for every attachment.
        let current=m.attachments.iter().map(|a|(a.id.as_str(),a.version)).collect::<BTreeMap<_,_>>();
        let mut counts=BTreeMap::<&str,usize>::new();
        for a in &m.annotations{
            if current.get(a.attachment_id.as_str())==Some(&a.attachment_version){*counts.entry(a.attachment_id.as_str()).or_default()+=1;}
        }
        let mut items=Vec::with_capacity(m.attachments.len());
        let mut identities=Vec::with_capacity(m.attachments.len());
        let mut bytes=2usize;
        // Native records have no Zotero attached URL/dateAdded columns.
        // Prefer declared PDF media type, retain stored order within each
        // group. Do not guess URLs, chronology or file availability.
        let pdf=|a:&&litshop_core::Attachment|a.media_type.eq_ignore_ascii_case("application/pdf");
        for a in m.attachments.iter().filter(pdf).chain(m.attachments.iter().filter(|a|!pdf(a))){
            ensure!(!a.file_name.contains('/')&&safe_relative(&a.file_name).is_ok(),"attachment name is not a portable basename");
            let mime_part=|s:&str|!s.is_empty()&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'!'|b'#'|b'$'|b'&'|b'^'|b'_'|b'.'|b'+'|b'-'));
            ensure!(a.media_type.len()<=128&&a.media_type.split_once('/').is_some_and(|(ty,sub)|mime_part(ty)&&mime_part(sub)),"invalid attachment media type");
            ensure!(a.version>0&&a.version<=9_007_199_254_740_991,"attachment version exceeds compatibility integer range");
            let r=ObjectRef::Attachment(id.clone(),a.id.clone());
            if let Some(existing)=self.identities.by_native.get(&a.id){
                ensure!(existing.seed()==r.seed(),"ambiguous compatibility attachment identity");
            }
            let dto=self.attachment_value_with_count(&m,a,counts.get(a.id.as_str()).copied().unwrap_or(0));
            bytes=bytes.checked_add(serde_json::to_vec(&dto)?.len().saturating_add(1)).context("best attachment response size overflow")?;
            ensure!(bytes<=512*1024,"best attachment response exceeds compatibility budget");
            items.push(dto);identities.push(r);
        }
        for r in identities{self.identities.insert(r);}
        Ok(json!({"revision":m.revision,"items":items}))
    }
    fn manifest_value(&self, m: &UnitManifest) -> Value {
        let mut v = object_identity(&ObjectRef::Unit(m.id.clone()));
        v["title"] = json!(m.title);
        let raw_type=m.metadata.item_type.as_deref().unwrap_or("document");
        let kind=schema::type_name(raw_type).unwrap_or(raw_type);
        v["itemType"] = json!(kind);
        v["revision"] = json!(m.revision);
        v["legacyKey"] = json!(source_key(m));
        v["creators"] = json!(creator_details(&m.metadata));
        v["tags"] = json!(tag_details(&m.metadata));
        let collection_objects = m.metadata.collections.iter().filter_map(|s| self.collection_dto(s, Some(&m.metadata))).collect::<Vec<_>>();
        v["collections"] = json!(collection_objects.iter().map(|c|c["id"].clone()).collect::<Vec<_>>());
        v["collectionObjects"] = json!(collection_objects);
        let bibliographic=bibliographic_field_values(m);
        v["citationKey"] = json!(effective_citation_key(m,&bibliographic));
        v["citationKeyExplicit"]=json!(bibliographic.get(&BibliographicField::CitationKey).is_some_and(|s|litshop_plugins::citation::valid_citation_key(s)));
        v["DOI"] = json!(m.metadata.doi);
        v["date"] = json!(m.metadata.date);
        v["publicationTitle"] = json!(m.metadata.publication);
        let url=visible_metadata_url(m.metadata.url.as_deref());
        v["url"] = json!(url);
        v["urlRedacted"]=json!(m.metadata.url.as_deref().is_some_and(|u|!u.is_empty())&&url.is_none());
        v["abstractNote"] = json!(m.metadata.abstract_text);
        // The public structural schema bounds the visible field set. For
        // shared typed aliases, canonical native authority wins even when
        // cleared; never resurrect a preserved raw imported alias.
        for k in schema::known_fields(){
            if v.get(k).is_some(){continue;}
            let Some(storage)=schema::storage_field(kind,k)else{continue;};
            if let Some(existing)=v.get(storage).cloned(){v[k]=existing;continue;}
            if let Some(field)=typed_bibliographic_field(storage){
                if let Some(value)=bibliographic.get(&field){v[storage]=json!(value);if k!=storage{v[k]=json!(value);}}
            }else if let Some(value)=m.metadata.extra.get(storage){
                v[storage]=json!(value);if k!=storage{v[k]=json!(value);}
            }
        }
        let relations = metadata_relations(&m.metadata)
            .into_iter()
            .filter(|(key,_)|supported_relation(key))
            .map(|(key, targets)| {
                let targets = targets
                    .into_iter()
                    .filter(|uri|self.relation_visible(uri))
                    .collect::<Vec<_>>();
                (key, targets)
            })
            .collect::<BTreeMap<_, _>>();
        v["relations"] = json!(relations);
        let related=relations.get("dc:relation").into_iter().flatten().filter_map(|uri|uri.strip_prefix("lit://items/")).map(|id|json!({"nativeID":id,"key":key_alias(&format!("item:{id}")),"numericId":numeric_alias(&format!("item:{id}"))})).collect::<Vec<_>>();
        v["related"] = json!(related);
        // Include descriptors, not all child note bodies; actual notes load via typed API.
        v["notes"] = json!(m
            .notes
            .iter()
            .map(|n| {let mut dto=object_identity(&ObjectRef::Note(m.id.clone(), n.id.clone()));dto["revisionHint"]=json!(m.revision);dto["parentNativeID"]=json!(m.id);dto["parentNumericId"]=json!(numeric_alias(&format!("item:{}",m.id)));dto})
            .collect::<Vec<_>>());
        v["attachments"] = json!(m
            .attachments
            .iter()
            .map(|a| self.attachment_value(m, a))
            .collect::<Vec<_>>());
        v
    }
    fn collection_dto(&self, membership: &str, meta: Option<&Metadata>) -> Option<Value> {
        if let Some(id) = litshop_core::collection_id_from_membership(membership) {
            if let Some(dto)=self.organization_collections.get(membership) { return Some(dto.clone()); }
            if self.deleted_collections.contains(id) { return None; }
            let path=litshop_core::collection_path_hint(meta?,id)?;
            let seed=format!("collection:{membership}");
            return Some(json!({"id":id,"membership":membership,"path":path,"name":path.rsplit('/').next().unwrap_or(path),
                "historical":true,"numericId":numeric_alias(&seed),"key":key_alias(&seed),"libraryID":1}));
        }
        if membership.starts_with("lit-collection:") { return None; }
        Some(collection_identity(membership))
    }
    /// Bounded local-revision projection, not Zotero server sync versions.
    /// Requested missing and unauthorized keys are indistinguishably omitted.
    /// Read scope is checked before each manifest load; no arbitrary SQL.
    fn object_versions(&self,p:&Value)->Result<Value>{
        let requested=match p.get("keys"){
            None|Some(Value::Null)=>None,
            Some(v)=>{
                let keys=v.as_array().context("version keys must be an array")?;
                ensure!(keys.len()<=1000,"version key budget exceeded");
                let mut out=BTreeSet::new();
                for key in keys{
                    let k=key.as_str().context("version key must be string")?;
                    ensure!(k.len()==8&&k.bytes().all(|b|b.is_ascii_uppercase()||b.is_ascii_digit()),"invalid item key");
                    out.insert(k.to_owned());
                }
                Some(out)
            }
        };
        if requested.as_ref().is_some_and(BTreeSet::is_empty){return Ok(json!({}));}
        let mut out=BTreeMap::<String,u64>::new();
        let mut scanned=0usize;
        let mut add_unit=|id:&str|->Result<()>{
            self.check_read(id)?;
            scanned+=1;ensure!(scanned<=MAX_SCAN,"version scan exceeds budget");
            let m=self.reader.load(id)?;
            if m.deleted{return Ok(());}
            ensure!(m.revision<=9_007_199_254_740_991,"native revision exceeds safe JS integer");
            let mut add=|r:ObjectRef|->Result<()>{
                let key=key_alias(&r.seed());
                if requested.as_ref().is_some_and(|keys|!keys.contains(&key)){return Ok(());}
                ensure!(out.insert(key,m.revision).is_none(),"ambiguous item key in authorized scope");
                ensure!(out.len()<=1000,"version result exceeds compatibility budget");
                Ok(())
            };
            add(ObjectRef::Unit(m.id.clone()))?;
            for x in &m.notes{add(ObjectRef::Note(m.id.clone(),x.id.clone()))?;}
            for x in &m.attachments{add(ObjectRef::Attachment(m.id.clone(),x.id.clone()))?;}
            for x in &m.annotations{add(ObjectRef::Annotation(m.id.clone(),x.id.clone()))?;}
            Ok(())
        };
        if let Some(scope)=&self.read_scope{
            for id in scope{add_unit(id)?;}
        }else{
            let mut cursor=None;
            loop{
                let page=self.reader.list_page(cursor.as_ref(),256)?;
                for i in page.items{add_unit(&i.id)?;}
                cursor=match page.next{Some(c)=>Some(c),None=>break};
            }
        }
        Ok(json!(out))
    }
    /// Bounded scan of live, authorized bibliographic units. The callback
    /// never sees a private manifest even for a guessed synthetic tag ID.
    fn visit_scoped_units(&self,mut visit:impl FnMut(&UnitManifest)->Result<()>)->Result<()>{
        let mut scanned=0usize;
        let mut add=|id:&str|->Result<()>{
            self.check_read(id)?;
            scanned+=1;ensure!(scanned<=MAX_SCAN,"tag scan exceeds budget");
            let m=self.reader.load(id)?;
            if !m.deleted{visit(&m)?;}
            Ok(())
        };
        if let Some(scope)=&self.read_scope{
            ensure!(scope.len()<=MAX_SCAN,"tag scope exceeds scan budget");
            for id in scope{add(id)?;}
        }else{
            let mut cursor=None;
            loop{
                let page=self.reader.list_page(cursor.as_ref(),256)?;
                for row in page.items{add(&row.id)?;}
                cursor=match page.next{Some(c)=>Some(c),None=>break};
            }
        }
        Ok(())
    }
    /// Native exact tag names; synthetic numeric IDs are not Zotero database
    /// tag IDs. No temporary table or arbitrary SQL is accepted.
    fn tag_catalog(&self,p:&Value)->Result<Value>{
        ensure!(p.as_object().is_some_and(|v|v.keys().all(|k|matches!(k.as_str(),"types"|"tagIDs"|"query"))),"unsupported tag catalog option");
        let types=match p.get("types"){
            None|Some(Value::Null)=>BTreeSet::new(),
            Some(v)=>{
                let arr=v.as_array().context("tag types must be array")?;
                ensure!(arr.len()<=2,"tag type filter exceeds budget");
                let mut out=BTreeSet::new();for t in arr{
                    let n=t.as_u64().filter(|n|*n<=1).context("unsupported tag type")?;
                    out.insert(n as u8);
                }out
            }
        };
        let ids=match p.get("tagIDs"){
            None|Some(Value::Null)=>None,
            Some(v)=>{
                let arr=v.as_array().context("tagIDs must be array")?;
                ensure!(arr.len()<=MAX_RESULTS,"tag ID filter exceeds budget");
                let mut out=BTreeSet::new();for id in arr{
                    let n=id.as_u64().filter(|n|*n>0&&*n<=9_007_199_254_740_991).context("invalid synthetic tag ID")?;
                    out.insert(n);
                }Some(out)
            }
        };
        let query=bounded_field(p,"query",1024)?.unwrap_or_default().to_lowercase();
        let mut rows=BTreeMap::<(String,u8),u64>::new();
        let mut aliases=BTreeMap::<u64,String>::new();
        self.visit_scoped_units(|m|{
            for t in tag_details(&m.metadata){
                ensure!(!t.tag.is_empty()&&t.tag.len()<=4096&&t.kind<=1,"invalid native tag projection");
                if !types.is_empty()&&!types.contains(&t.kind){continue;}
                let id=numeric_alias(&format!("tag:{}",t.tag));
                if ids.as_ref().is_some_and(|ids|!ids.contains(&id)){continue;}
                if !query.is_empty()&&!t.tag.to_lowercase().contains(&query){continue;}
                if let Some(previous)=aliases.get(&id){ensure!(previous==&t.tag,"ambiguous synthetic tag ID");}
                else{aliases.insert(id,t.tag.clone());}
                rows.insert((t.tag,t.kind),id);
                ensure!(rows.len()<=MAX_RESULTS,"tag result exceeds compatibility budget");
            }
            Ok(())
        })?;
        let mut rows=rows.into_iter().collect::<Vec<_>>();
        rows.sort_by(|a,b|a.0.0.to_lowercase().cmp(&b.0.0.to_lowercase()).then(a.0.cmp(&b.0)));
        let result=json!(rows.into_iter().map(|((tag,kind),id)|json!({"tag":tag,"type":kind,"tagID":id})).collect::<Vec<_>>());
        ensure!(serde_json::to_vec(&result)?.len()<=512*1024,"tag catalog response exceeds byte budget");
        Ok(result)
    }
    fn tag_items(&self,p:&Value)->Result<Value>{
        ensure!(p.as_object().is_some_and(|v|v.len()==1&&v.contains_key("tagID")),"invalid tag item query");
        let id=p["tagID"].as_u64().filter(|n|*n>0&&*n<=9_007_199_254_740_991).context("invalid synthetic tag ID")?;
        let mut matched_name:Option<String>=None;
        let mut out=BTreeMap::<String,Value>::new();
        self.visit_scoped_units(|m|{
            for t in tag_details(&m.metadata){
                ensure!(!t.tag.is_empty()&&t.tag.len()<=4096&&t.kind<=1,"invalid native tag projection");
                if numeric_alias(&format!("tag:{}",t.tag))!=id{continue;}
                if let Some(name)=&matched_name{ensure!(name==&t.tag,"ambiguous synthetic tag ID");}
                else{matched_name=Some(t.tag);}
                out.insert(m.id.clone(),object_identity(&ObjectRef::Unit(m.id.clone())));
                ensure!(out.len()<=MAX_RESULTS,"tag item result exceeds compatibility budget");
            }
            Ok(())
        })?;
        Ok(json!(out.into_values().collect::<Vec<_>>()))
    }
    /// The synchronous collection contract is complete for the granted scope,
    /// never a partial selected-item or search-result approximation.
    fn collection_scope_ids(&self, max: usize) -> Result<Vec<String>> {
        if let Some(scope) = &self.read_scope {
            ensure!(scope.len() <= max, "collection snapshot scope exceeds budget");
            return Ok(scope.iter().cloned().collect());
        }
        let mut ids = BTreeSet::new();
        let mut cursor = None;
        loop {
            let page = self.reader.list_page_indexed_only(cursor.as_ref(), 256)?;
            for row in page.items {
                ensure!(ids.insert(row.id), "ambiguous collection scope listing");
                ensure!(ids.len() <= max, "collection snapshot scope exceeds budget");
            }
            cursor = match page.next { Some(next) => Some(next), None => break };
        }
        Ok(ids.into_iter().collect())
    }
    fn collection_items_exact(&mut self, collection_id: &str, max_scope: usize, max_bytes: usize) -> Result<Value> {
        ensure!(!collection_id.is_empty() && collection_id.len() <= 4096, "canonical collection required");
        let ids = self.collection_scope_ids(max_scope)?;
        let check_org = |reader: &LibraryReader, expected: [u8;32]| -> Result<()> {
            ensure!(<[u8;32]>::from(Sha256::digest(serde_json::to_vec(&reader.organization()?)?)) == expected,
                "native collection hierarchy changed; reopen plugin invocation");
            Ok(())
        };
        check_org(&self.reader, self.organization_sha256)?;
        // Match the collection identity from the same bounded manifest set,
        // rather than calling the general catalog (which can rebuild a
        // missing global projection). Whole-library grants can also see
        // explicit empty organization definitions.
        let mut memberships = BTreeSet::new();
        if self.read_scope.is_none() {
            memberships.extend(self.organization_collections.iter().filter(|(_, dto)| dto["id"] == collection_id).map(|(key, _)| key.clone()));
        }
        let mut digests = BTreeMap::new();
        let mut rows = Vec::new();
        let mut bytes = 0usize;
        for id in &ids {
            self.check_read(id)?;
            let m = self.reader.load(id)?;
            ensure!(m.id == *id, "collection manifest identity changed");
            let digest = Sha256::digest(serde_json::to_vec(&m)?);
            digests.insert(id.clone(), digest);
            if m.deleted { continue; }
            let direct = m.metadata.collections.iter().filter(|key|
                self.collection_dto(key,Some(&m.metadata)).is_some_and(|dto|dto["id"] == collection_id))
                .cloned().collect::<Vec<_>>();
            if direct.is_empty() { continue; }
            memberships.extend(direct);
            ensure!(memberships.len() == 1,"collection unavailable or ambiguous");
            ensure!(m.revision > 0 && m.revision <= 9_007_199_254_740_991, "collection item revision exceeds compatibility range");
            let dto = self.manifest_value(&m);
            ensure!(dto["kind"] == "item" && !matches!(dto["itemType"].as_str(), Some("note" | "attachment" | "annotation")),
                "Direct nonbibliographic collection member is unsupported by this facade");
            ensure!(dto["collections"].as_array().is_some_and(|cs| cs.iter().any(|c| c == collection_id)), "collection projection changed");
            bytes = bytes.checked_add(serde_json::to_vec(&dto)?.len() + 1).context("collection projection size overflow")?;
            ensure!(bytes <= max_bytes && rows.len() < MAX_RESULTS, "collection response exceeds compatibility budget");
            rows.push(dto);
        }
        ensure!(memberships.len() == 1,"collection unavailable or ambiguous");
        let membership = memberships.into_iter().next().context("collection unavailable or ambiguous")?;
        // Include nonmembers in the exact check; a concurrent membership
        // addition must not become a misleading complete result.
        for id in &ids {
            self.check_read(id)?;
            let m = self.reader.load(id)?;
            let digest = Sha256::digest(serde_json::to_vec(&m)?);
            ensure!(digests.get(id) == Some(&digest),
                "collection membership or metadata changed during query");
            if !m.deleted && m.metadata.collections.contains(&membership) { self.insert_children(&m); }
        }
        ensure!(ids == self.collection_scope_ids(max_scope)?, "collection read scope changed during query");
        check_org(&self.reader, self.organization_sha256)?;
        let result = json!({"collectionID":collection_id,"items":rows});
        ensure!(serde_json::to_vec(&result)?.len() <= max_bytes, "collection response exceeds compatibility budget");
        Ok(result)
    }
    /// Reverse direct membership: collections containing every explicitly
    /// requested regular item at the caller's exact hydrated revision.
    /// Never scan the surrounding catalog or infer ancestral membership.
    fn collections_containing_items(&self,p:&Value)->Result<Value>{
        ensure!(p.as_object().is_some_and(|a|a.len()==1&&a.contains_key("items")),"invalid collection membership query");
        let input=p["items"].as_array().context("collection membership items required")?;
        ensure!(input.len()<=128,"collection membership item limit");
        if input.is_empty(){return Ok(json!([]));}
        let mut requested=BTreeMap::new();
        // Validate the complete explicit item set and its scope before the
        // first authority load. No alias, parent or partial-result fallback.
        for row in input{
            ensure!(row.as_object().is_some_and(|o|o.len()==2&&o.contains_key("id")&&o.contains_key("revision")),"invalid collection membership item");
            let id=row["id"].as_str().filter(|s|s.len()<=128).context("collection item unavailable or changed")?;
            let revision=row["revision"].as_u64().filter(|r|*r>0&&*r<=9_007_199_254_740_991).context("collection item unavailable or changed")?;
            self.check_read(id).map_err(|_|anyhow!("collection item unavailable or changed"))?;
            ensure!(matches!(self.identities.by_native.get(id),Some(ObjectRef::Unit(unit)) if unit==id),"collection item unavailable or changed");
            if let Some(prior)=requested.insert(id.to_owned(),revision){ensure!(prior==revision,"collection item unavailable or changed");}
        }
        let check_org=||->Result<()>{
            ensure!(<[u8;32]>::from(Sha256::digest(serde_json::to_vec(&self.reader.organization()?)?))==self.organization_sha256,
                "native collection hierarchy changed; reopen plugin invocation");
            Ok(())
        };
        check_org()?;
        let mut proofs=BTreeMap::new();
        let mut common:Option<BTreeMap<String,Value>>=None;
        for (id,revision) in &requested{
            self.check_read(id)?;
            let m=self.reader.load(id).map_err(|_|anyhow!("collection item unavailable or changed"))?;
            ensure!(!m.deleted&&m.id==*id&&m.revision==*revision,"collection item unavailable or changed");
            let item_type=m.metadata.item_type.as_deref().unwrap_or("document");
            ensure!(!matches!(schema::type_name(item_type).unwrap_or(item_type),"note"|"attachment"|"annotation"),"collection item unavailable or changed");
            ensure!(m.metadata.collections.len()<=MAX_RESULTS,"collection membership exceeds budget");
            let mut direct=BTreeMap::new();
            for membership in &m.metadata.collections{
                let Some(dto)=self.collection_dto(membership,Some(&m.metadata))else{continue;};
                // Missing historical definitions and tombstones are not
                // current collections, even if a manifest retains the hint.
                if dto["historical"]==true{continue;}
                if let Some(old)=direct.insert(membership.clone(),dto.clone()){ensure!(old==dto,"ambiguous collection membership");}
            }
            common=Some(match common{
                None=>direct,
                Some(mut prior)=>{
                    for (key,value) in &prior{
                        if let Some(current)=direct.get(key){ensure!(value==current,"ambiguous collection membership");}
                    }
                    prior.retain(|key,_|direct.contains_key(key));prior
                }
            });
            proofs.insert(id.clone(),Sha256::digest(serde_json::to_vec(&m)?));
        }
        // No skipped members even when intersection becomes empty: each
        // supplied item's identity and revision must still be authorized.
        let rows=common.unwrap_or_default().into_values().collect::<Vec<_>>();
        ensure!(rows.len()<=MAX_RESULTS&&serde_json::to_vec(&rows)?.len()<=128*1024,"collection membership response exceeds budget");
        let mut ids=BTreeSet::new();let mut keys=BTreeSet::new();let mut numeric=BTreeSet::new();
        for row in &rows{
            ensure!(ids.insert(row["id"].as_str().context("invalid collection identity")?)
                &&keys.insert(row["key"].as_str().context("invalid collection identity")?)
                &&numeric.insert(row["numericId"].as_u64().context("invalid collection identity")?),"ambiguous collection identity");
        }
        for (id,revision) in &requested{
            self.check_read(id)?;
            let m=self.reader.load(id).map_err(|_|anyhow!("collection item unavailable or changed"))?;
            ensure!(!m.deleted&&m.id==*id&&m.revision==*revision&&proofs.get(id)==Some(&Sha256::digest(serde_json::to_vec(&m)?)),
                "collection item unavailable or changed");
        }
        check_org()?;
        Ok(json!(rows))
    }
    /// Boolean-only membership predicate over one exact scoped item.
    /// Reuse the direct-membership proof, not a collection or library scan.
    fn collection_has_item(&self,p:&Value)->Result<Value>{
        ensure!(p.as_object().is_some_and(|v|v.len()==2&&v.contains_key("item")&&v.contains_key("collection")),"invalid direct membership query");
        let collection=&p["collection"];
        ensure!(collection.as_object().is_some_and(|v|v.len()==3&&["id","key","numericId"].iter().all(|k|v.contains_key(*k))),"invalid collection identity");
        let id=collection["id"].as_str().filter(|v|!v.is_empty()&&v.len()<=4096).context("canonical collection ID required")?;
        let key=collection["key"].as_str().filter(|k|k.len()==8&&k.bytes().all(|b|b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ".contains(&b))).context("canonical collection key required")?;
        let numeric=collection["numericId"].as_u64().filter(|n|*n>0&&*n<=9_007_199_254_740_991).context("canonical collection numeric ID required")?;
        let rows=self.collections_containing_items(&json!({"items":[p["item"].clone()]}))?;
        // A collection outside this item's current exact direct membership
        // never triggers a target lookup. Unknown, private, deleted, foreign
        // and otherwise unavailable nonmembers all produce the same false.
        Ok(json!(rows.as_array().context("invalid membership projection")?.iter().any(|row|row["id"]==id&&row["key"]==key&&row["numericId"]==numeric)))
    }
    /// Resolve a canonical collection key, never a name/path/numeric alias.
    /// Only the explicitly granted manifests (or bounded committed index for
    /// whole-library access) contribute authority to the current result.
    fn exact_collection_key(&self, p: &Value) -> Result<Value> {
        ensure!(p.as_object().is_some_and(|v|v.len()==2&&v.contains_key("libraryID")&&v.contains_key("key")),
            "invalid collection key query");
        ensure!(p["libraryID"].as_u64()==Some(1), "only native user library is available");
        let key=p["key"].as_str().filter(|s|s.len()==8&&s.bytes().all(|b|b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ".contains(&b)))
            .context("canonical collection key required")?;
        let check_org=||->Result<()> {
            ensure!(<[u8;32]>::from(Sha256::digest(serde_json::to_vec(&self.reader.organization()?)?))==self.organization_sha256,
                "native collection hierarchy changed; reopen plugin invocation");
            Ok(())
        };
        check_org()?;
        let ids=self.collection_scope_ids(MAX_RESULTS)?;
        let mut found:Option<Value>=None;
        let mut consider=|dto:Value|->Result<()> {
            if dto["key"]==key {
                if let Some(previous)=&found {
                    ensure!(previous==&dto,"collection unavailable or ambiguous");
                } else {found=Some(dto);}
            }
            Ok(())
        };
        if self.read_scope.is_none() {
            for dto in self.organization_collections.values() {consider(dto.clone())?;}
        }
        let mut digests=BTreeMap::new();
        for id in &ids {
            self.check_read(id)?;
            let m=self.reader.load(id)?;
            ensure!(m.id==*id,"collection manifest identity changed");
            digests.insert(id.clone(),Sha256::digest(serde_json::to_vec(&m)?));
            if m.deleted {continue;}
            for membership in &m.metadata.collections {
                if let Some(dto)=self.collection_dto(membership,Some(&m.metadata)) {consider(dto)?;}
            }
        }
        let dto=found.unwrap_or(Value::Bool(false));
        ensure!(serde_json::to_vec(&dto)?.len()<=64*1024,"collection key response exceeds byte budget");
        for id in &ids {
            self.check_read(id)?;
            let m=self.reader.load(id)?;
            ensure!(digests.get(id)==Some(&Sha256::digest(serde_json::to_vec(&m)?)),
                "collection membership or metadata changed during query");
        }
        ensure!(ids==self.collection_scope_ids(MAX_RESULTS)?,"collection read scope changed during query");
        check_org()?;
        Ok(dto)
    }
    fn collection_catalog(&self) -> Result<BTreeMap<String, Value>> {
        let mut names = if self.read_scope.is_none() { self.organization_collections.clone() } else { BTreeMap::new() };
        let mut add_unit = |id: &str| -> Result<()> {
            let m=self.reader.load(id)?;
            if m.deleted {return Ok(());}
            for member in &m.metadata.collections {
                if let Some(dto)=self.collection_dto(member,Some(&m.metadata)) {
                    names.entry(member.clone()).or_insert(dto);
                }
            }
            Ok(())
        };
        if let Some(scope)=&self.read_scope {
            ensure!(scope.len()<=MAX_SCAN,"collection scope exceeds scan budget");
            for id in scope { add_unit(id)?; }
        } else {
            let mut cursor=None; let mut count=0usize;
            loop {
                let page=self.reader.list_page(cursor.as_ref(),256)?;
                for i in page.items { count+=1; ensure!(count<=MAX_SCAN,"collection scan exceeds budget");add_unit(&i.id)?; }
                cursor=match page.next {Some(c)=>Some(c),None=>break};
            }
        }
        Ok(names)
    }
    fn normalize_collections(&self, values: &Value) -> Result<Vec<String>> {
        let values = values.as_array().ok_or_else(|| anyhow!("collections must be array"))?;
        ensure!(values.len() <= 1000, "too many collections");
        let names = self.collection_catalog()?;
        let mut out = BTreeSet::new();
        for value in values {
            if let Some(s) = value.as_str() {
                if names.contains_key(s) { out.insert(s.to_owned()); continue; }
            }
            let matches = names.iter().filter(|(_, id)| {
                value == &id["numericId"] || value == &id["key"] || value == &id["id"]
                    || (id["historical"] != true && value == &id["path"])
            }).map(|(key,_)| key).collect::<Vec<_>>();
            ensure!(matches.len() == 1, "collection alias missing or ambiguous");
            out.insert(matches[0].to_owned());
        }
        Ok(out.into_iter().collect())
    }
    /// Hidden or no longer live relation targets are not part of the
    /// worker's projection and must survive typed replacement of visible links.
    fn relation_visible(&self, target:&str)->bool{
        if let Some(id)=target.strip_prefix("lit://items/"){
            return self.check_read(id).is_ok()&&self.reader.load(id).is_ok_and(|m|!m.deleted);
        }
        public_metadata_url(target)
    }
    fn validate_relations(&mut self, v: &Value) -> Result<BTreeMap<String, Vec<String>>> {
        let obj = v
            .as_object()
            .ok_or_else(|| anyhow!("relations must be object"))?;
        ensure!(obj.len() <= 32, "too many relation predicates");
        let mut out = BTreeMap::new();
        for (predicate, values) in obj {
            ensure!(
                matches!(
                    predicate.as_str(),
                    "dc:relation" | "owl:sameAs" | "dc:replaces" | "dcterms:isPartOf"
                ),
                "unsupported relation predicate"
            );
            let values = values
                .as_array()
                .ok_or_else(|| anyhow!("relation values must be array"))?;
            ensure!(values.len() <= 1000, "too many relation targets");
            let mut targets = BTreeSet::new();
            for value in values {
                let s = value
                    .as_str()
                    .ok_or_else(|| anyhow!("invalid relation target"))?;
                ensure!(
                    s.len() <= 4096 && !s.chars().any(char::is_control),
                    "invalid relation target"
                );
                if let Some(native) = s.strip_prefix("lit://items/") {
                    let id = self.unit_ref(&json!(native))?;
                    ensure!(self.reader.load(&id).is_ok_and(|m|!m.deleted),"relation target not live");
                    targets.insert(format!("lit://items/{id}"));
                } else if s.starts_with("https://") || s.starts_with("http://") {
                    ensure!(
                        public_metadata_url(s),
                        "unsafe external relation"
                    );
                    targets.insert(s.to_owned());
                } else {
                    let id = self.unit_ref(value)?;
                    ensure!(self.reader.load(&id).is_ok_and(|m|!m.deleted),"relation target not live");
                    targets.insert(format!("lit://items/{id}"));
                }
            }
            out.insert(predicate.clone(), targets.into_iter().collect());
        }
        Ok(out)
    }
    fn update_metadata(&mut self, base: &mut Metadata, v: &Value) -> Result<()> {
        let input=v.as_object().ok_or_else(||anyhow!("metadata must be object"))?;
        ensure!(input.len()<=256,"metadata field budget");
        let requested_type=if input.contains_key("itemType"){
            Some(bounded_field(v,"itemType",128)?.context("item type required")?)
        }else{None};
        let kind=if let Some(requested)=requested_type.as_deref(){
            ensure!(schema::regular(requested),"unsupported bibliographic item type");
            schema::type_name(requested)
        }else{schema::type_name(base.item_type.as_deref().unwrap_or("document"))};
        let mut normalized=serde_json::Map::new();
        for (name,value) in input{
            let key=match name.as_str(){
                "itemType"|"creators"|"tags"|"collections"|"relations"|"dateAdded"|"dateModified"=>name.as_str(),
                _=>{
                    let k=kind.context("unsupported native item type; convert explicitly first")?;
                    let storage=schema::storage_field(k,name).context("field not valid for bibliographic item type")?;
                    ensure!(storage!="title","native title must be submitted as the title argument");
                    storage
                }
            };
            let value=if name=="itemType"{json!(kind.context("unsupported bibliographic item type")?)}else{value.clone()};
            ensure!(normalized.insert(key.to_owned(),value).is_none(),"ambiguous duplicate base/actual field update");
        }
        // Validate all explicitly edited creator roles before any mutation of
        // the staged metadata. Existing unrelated legacy provenance survives.
        let normalized_value=Value::Object(normalized);let v=&normalized_value;
        let obj=v.as_object().unwrap();
        if let Some(value)=obj.get("creators"){
            let kind=kind.context("unsupported creator item type")?;
            let creators=normalize_creators(value)?;
            ensure!(creators.iter().all(|c|schema::creator_allowed(kind,&c.role)),"creator role not valid for item type");
        }else if requested_type.is_some()&&kind!=schema::type_name(base.item_type.as_deref().unwrap_or("document")){
            let kind=kind.context("unsupported creator item type")?;
            ensure!(creator_details(base).iter().all(|c|schema::creator_allowed(kind,&c.role)),"type conversion requires explicit valid creator roles");
        }
        let mut typed=BTreeMap::new();
        for (k, value) in obj {
            if let Some(field)=typed_bibliographic_field(k){
                typed.insert(field,bounded_field(v,k,if field==BibliographicField::CitationKey{128}else{4096})?);
                continue;
            }
            match k.as_str() {
                "itemType" => base.item_type = bounded_field(v, k, 128)?,
                "DOI" => base.doi = bounded_field(v, k, 4096)?,
                "date" => base.date = bounded_field(v, k, 256)?,
                "publicationTitle" => base.publication = bounded_field(v, k, 4096)?,
                "url" => {
                    // A plugin cannot overwrite/clear a value it was not
                    // authorized to see. Native editing is the recovery path.
                    ensure!(!base.url.as_deref().is_some_and(|u|!u.is_empty()&&!public_metadata_url(u)),"hidden native URL requires explicit native editing");
                    let next=bounded_field(v,k,8192)?.filter(|u|!u.is_empty());
                    ensure!(next.as_deref().is_none_or(public_metadata_url),"unsafe bibliographic URL");
                    base.url=next;
                },
                "abstractNote" => base.abstract_text = bounded_field(v, k, 256 * 1024)?,
                "creators" => {
                    let cs = normalize_creators(value)?;
                    base.creators = flatten_creators(&cs);
                    base.extra
                        .insert(CREATOR_DETAIL.into(), serde_json::to_string(&cs)?);
                }
                "tags" => {
                    let tags = normalize_tags(value)?;
                    base.tags = tags.iter().map(|t| t.tag.clone()).collect();
                    base.extra
                        .insert(TAG_DETAIL.into(), serde_json::to_string(&tags)?);
                }
                "collections" => {
                    let mut memberships = self.normalize_collections(value)?;
                    // Keep unresolvable portable memberships invisible, not silently
                    // discarded; a historical path is never a grant or new membership.
                    for old in &base.collections {
                        if old.starts_with("lit-collection:") && self.collection_dto(old,Some(base)).is_none()
                            && !memberships.contains(old) {
                            memberships.push(old.clone());
                        }
                    }
                    for member in &memberships {
                        let Some(id)=litshop_core::collection_id_from_membership(member) else { continue };
                        if let Some(dto)=self.organization_collections.get(member) {
                            if let Some(path)=dto["path"].as_str() {
                                base.extra.insert(format!("lit.collection.path/{id}"),path.to_owned());
                            }
                        } else {
                            ensure!(base.collections.contains(member), "missing collection definition cannot create membership");
                        }
                    }
                    for old in &base.collections {
                        if !memberships.contains(old) {
                            if let Some(id)=litshop_core::collection_id_from_membership(old) {
                                base.extra.remove(&format!("lit.collection.path/{id}"));
                            }
                        }
                    }
                    base.collections=memberships;
                },
                "relations" => {
                    let mut r = self.validate_relations(value)?;
                    // The worker sees only scoped native targets. Replacing
                    // that visible projection must not delete a relationship
                    // it was never authorized to read, or imported predicates
                    // outside this adapter's typed write contract.
                    for (predicate,targets) in metadata_relations(base){
                        if !supported_relation(&predicate){
                            r.entry(predicate).or_insert(targets);
                            continue;
                        }
                        for target in targets{
                            if !self.relation_visible(&target){
                                let list=r.entry(predicate.clone()).or_default();
                                if !list.contains(&target){list.push(target);}
                            }
                        }
                    }
                    base.extra
                        .insert(RELATION_DETAIL.into(), serde_json::to_string(&r)?);
                }
                "dateAdded" | "dateModified" => {
                    bail!("native revision times cannot be changed by plugin")
                }
                k if schema::known_field(k) => {
                    if let Some(text) =
                        bounded_field(v, k, if k == "extra" { 64 * 1024 } else { 8192 })?
                    {
                        base.extra.insert(k.into(), text);
                    } else {
                        base.extra.remove(k);
                    }
                }
                _ => bail!("unsupported metadata field {k}"),
            }
        }
        // All typed field edits share the native citations authority and
        // its provenance-preserving explicit clear markers. Worker input
        // never supplies marker keys or arbitrary source data.
        apply_bibliographic_field_overrides(base,&typed)?;
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Creator {
    #[serde(rename = "firstName", default)]
    first: String,
    #[serde(rename = "lastName", default)]
    last: String,
    #[serde(rename = "creatorType", default = "author")]
    role: String,
    #[serde(rename = "fieldMode", default)]
    mode: u8,
}
fn author() -> String {
    "author".into()
}
fn normalize_creators(value: &Value) -> Result<Vec<Creator>> {
    let values = value
        .as_array()
        .ok_or_else(|| anyhow!("creators must be array"))?;
    ensure!(values.len() <= 1000, "too many creators");
    values
        .iter()
        .map(|x| {
            let mut c = if let Some(s) = x.as_str() {
                Creator {
                    first: String::new(),
                    last: s.into(),
                    role: author(),
                    mode: 1,
                }
            } else {
                ensure!(x.as_object().is_some_and(|o|o.keys().all(|k|matches!(k.as_str(),"firstName"|"lastName"|"creatorType"|"fieldMode"|"name"))),"unsupported creator properties");
                let mut c: Creator = serde_json::from_value(x.clone())?;
                if let Some(name) = x.get("name").and_then(Value::as_str) {
                    c.first.clear();
                    c.last = name.into();
                    c.mode = 1;
                }
                c
            };
            ensure!(
                c.first.len() + c.last.len() <= 4096
                    && c.role.len() <= 128
                    && c.mode <= 1
                    && !c.role.is_empty()
                    && c.role
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "invalid creator"
            );
            if c.mode == 1 {
                c.first.clear();
            }
            Ok(c)
        })
        .collect()
}
fn flatten_creators(values: &[Creator]) -> Vec<String> {
    values
        .iter()
        .map(|c| {
            if c.mode == 1 {
                c.last.clone()
            } else {
                format!("{} {}", c.first, c.last).trim().to_owned()
            }
        })
        .collect()
}
fn source_metadata(meta: &Metadata) -> Option<Value> {
    meta.extra
        .get("zotero_metadata")
        .and_then(|s| serde_json::from_str(s).ok())
}
fn source_key(m: &UnitManifest) -> Option<String> {
    m.metadata
        .extra
        .get("zotero_source")
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.get("key").and_then(Value::as_str).map(str::to_owned))
        .filter(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
}
fn creator_details(meta: &Metadata) -> Vec<Creator> {
    if let Some(cs) = meta
        .extra
        .get(CREATOR_DETAIL)
        .and_then(|s| serde_json::from_str::<Vec<Creator>>(s).ok())
    {
        if flatten_creators(&cs) == meta.creators {
            return cs;
        }
    }
    if let Some(v) = source_metadata(meta) {
        if let Some(old) = v.get("creators").and_then(Value::as_array) {
            let cs = old
                .iter()
                .map(|c| Creator {
                    first: c["given"].as_str().unwrap_or("").into(),
                    last: c["family"].as_str().unwrap_or("").into(),
                    role: c["role"].as_str().unwrap_or("author").into(),
                    mode: if c["literal_name"].as_bool().unwrap_or(false) {
                        1
                    } else {
                        0
                    },
                })
                .collect::<Vec<_>>();
            if flatten_creators(&cs) == meta.creators {
                return cs;
            }
        }
    }
    meta.creators
        .iter()
        .map(|name| Creator {
            first: String::new(),
            last: name.clone(),
            role: author(),
            mode: 1,
        })
        .collect()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Tag {
    tag: String,
    #[serde(rename = "type", default)]
    kind: u8,
}
fn normalize_tags(value: &Value) -> Result<Vec<Tag>> {
    let arr = value
        .as_array()
        .ok_or_else(|| anyhow!("tags must be array"))?;
    ensure!(arr.len() <= 1000, "too many tags");
    let mut seen = BTreeSet::new();
    let mut tags = Vec::new();
    for x in arr {
        let t = if let Some(s) = x.as_str() {
            Tag {
                tag: s.into(),
                kind: 0,
            }
        } else {
            serde_json::from_value::<Tag>(x.clone())?
        };
        ensure!(
            !t.tag.is_empty() && t.tag.len() <= 4096 && t.kind <= 1,
            "invalid tag"
        );
        if seen.insert(t.tag.clone()) {
            tags.push(t);
        }
    }
    Ok(tags)
}
fn tag_details(meta: &Metadata) -> Vec<Tag> {
    if let Some(tags) = meta
        .extra
        .get(TAG_DETAIL)
        .and_then(|s| serde_json::from_str::<Vec<Tag>>(s).ok())
    {
        if tags.iter().map(|t| &t.tag).eq(meta.tags.iter()) {
            return tags;
        }
    }
    if let Some(v) = source_metadata(meta) {
        if let Some(old) = v.get("tags").and_then(Value::as_array) {
            let tags = old
                .iter()
                .filter_map(|t| {
                    Some(Tag {
                        tag: t["name"].as_str()?.into(),
                        kind: if t["automatic"].as_bool().unwrap_or(false) {
                            1
                        } else {
                            0
                        },
                    })
                })
                .collect::<Vec<_>>();
            if tags.iter().map(|t| &t.tag).eq(meta.tags.iter()) {
                return tags;
            }
        }
    }
    meta.tags
        .iter()
        .map(|t| Tag {
            tag: t.clone(),
            kind: 0,
        })
        .collect()
}
fn metadata_relations(meta: &Metadata) -> BTreeMap<String, Vec<String>> {
    // Imported relation resolution comes from lit-import's explicit mapping,
    // not guesses from legacy URLs. An explicit compatibility write overrides
    // this view without deleting the original migration provenance.
    if let Some(raw) = meta.extra.get(RELATION_DETAIL) {
        return serde_json::from_str(raw).unwrap_or_default();
    }
    let mut out = BTreeMap::<String, Vec<String>>::new();
    if let Some(source) = source_metadata(meta) {
        for r in source["relations"].as_array().into_iter().flatten() {
            let Some(predicate) = r["predicate"].as_str() else {
                continue;
            };
            let target = &r["native_target"];
            if target["status"] == "resolved" && target["kind"] == "literature_unit" {
                if let Some(id) = target["unit_id"].as_str() {
                    out.entry(predicate.into())
                        .or_default()
                        .push(format!("lit://items/{id}"));
                }
            } else if target["status"] == "external_link" {
                if let Some(uri) = r["unresolved_legacy_target"]["external_uri"]
                    .as_str()
                    .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
                {
                    out.entry(predicate.into()).or_default().push(uri.into());
                }
            }
        }
    }
    out
}
fn request_id(p: &Value) -> Result<&Value> {
    p.get("id").ok_or_else(|| anyhow!("item ID required"))
}
fn event(action: &str, r: &ObjectRef) -> Value {
    let seed = r.seed();
    json!({"type":r.kind(),"action":action,"ids":[r.native()],"numericIds":[numeric_alias(&seed)]})
}

impl Bridge for LibraryBridge<'_> {
    fn begin_run(&mut self){self.output_staging.clear();}
    fn finish_run(&mut self, success: bool)->Vec<PluginOutput>{
        let staged=std::mem::take(&mut self.output_staging);
        if success { staged.into_values().collect() } else {vec![]}
    }
    fn project_notification(&mut self,event_type:&str,ids:&[String])->Result<Vec<(String,u64)>>{
        let requested=ids.iter().cloned().collect::<BTreeSet<_>>();
        let mut matches=BTreeMap::<String,BTreeSet<u64>>::new();
        {
            let mut add=|id:&str,n:u64|{
                if requested.contains(id){matches.entry(id.to_owned()).or_default().insert(n);}
            };
            match event_type{
                "item"|"note"|"attachment"|"annotation"=>{
                    // Check read authority before reading each manifest.
                    self.visit_scoped_units(|m|{
                        let mut object=|r:ObjectRef|{if event_type=="item"||event_type==r.kind(){add(r.native(),numeric_alias(&r.seed()));}};
                        object(ObjectRef::Unit(m.id.clone()));
                        for n in &m.notes{object(ObjectRef::Note(m.id.clone(),n.id.clone()));}
                        for a in &m.attachments{object(ObjectRef::Attachment(m.id.clone(),a.id.clone()));}
                        for a in &m.annotations{object(ObjectRef::Annotation(m.id.clone(),a.id.clone()));}
                        Ok(())
                    })?;
                },
                "collection"=>{
                    for dto in self.collection_catalog()?.into_values(){
                        if dto["historical"]==true{continue;}
                        if let (Some(id),Some(n))=(dto["id"].as_str(),dto["numericId"].as_u64()){add(id,n);}
                    }
                },
                "tag"=>{
                    self.visit_scoped_units(|m|{
                        for t in tag_details(&m.metadata){add(&t.tag,numeric_alias(&format!("tag:{}",t.tag)));}
                        Ok(())
                    })?;
                },
                _=>bail!("unsupported native notification type"),
            }
        }
        // Keep caller order for permitted events; duplicate or ambiguous
        // identities cannot silently become a second event.
        let mut out=Vec::new();let mut seen=BTreeSet::new();
        for id in ids{
            if !seen.insert(id){continue;}
            if let Some(n)=matches.get(id){
                ensure!(n.len()==1,"ambiguous native notification identity");
                out.push((id.clone(),*n.iter().next().unwrap()));
            }
        }
        Ok(out)
    }
    fn bootstrap_context(&mut self, permissions: &BTreeSet<String>) -> Result<Value> {
        let mut selected = Vec::new();
        let mut child_notes = Vec::new();
        let mut note_bytes = 0usize;
        let mut collection_objects = Vec::new();
        let mut visible_selected_collection=None;
        if permissions.contains(READ) {
            for id in self.selection.clone() {
                if self.check_read(&id).is_ok() {
                    let m = self.reader.load(&id)?;
                    for n in &m.notes {
                        if child_notes.len() >= 32 || note_bytes + n.text.len() > 256 * 1024 {
                            break;
                        }
                        note_bytes += n.text.len();
                        child_notes.push(self.note_value(&m, n));
                    }
                    selected.push(self.load_ref(ObjectRef::Unit(id))?);
                }
            }
            if let Some(name) = &self.selected_collection {
                if let Ok(mut keys) = self.normalize_collections(&json!([name])) {
                    if let Some(key)=keys.pop() {
                        if let Some(dto)=self.collection_catalog()?.remove(&key) {
                            visible_selected_collection=dto["id"].as_str().map(str::to_owned);
                            collection_objects.push(dto);
                        }
                    }
                }
            }
        }
        let collection_snapshot = if permissions.contains(READ) {
            visible_selected_collection.as_deref().and_then(|id| {
                self.collection_items_exact(id, 64, 128 * 1024).ok()
            }).filter(|snapshot| {
                // Do not silently replace a selected object's older startup
                // snapshot with a different revision or projection.
                snapshot["items"].as_array().is_some_and(|rows| rows.iter().all(|row|
                    selected.iter().find(|item| item["nativeID"] == row["nativeID"])
                        .is_none_or(|item| item == row)))
            })
        } else { None };
        let mut ui_tabs = Vec::new();
        let mut ui_allowed = BTreeSet::new();
        if permissions.contains(READ) && permissions.contains(UI_CONTEXT) {
            for t in self.ui_tabs.clone() {
                if self.check_read(&t.unit_id).is_err() { continue; }
                let m = self.reader.load(&t.unit_id)?;
                if m.deleted { continue; }
                let dto = match &t.target {
                    PluginUiTarget::Reader { attachment_id, version, page } => {
                        let Some(a) = m.attachments.iter().find(|a| a.id == *attachment_id && a.version == *version) else { continue };
                        let r = ObjectRef::Attachment(m.id.clone(), a.id.clone());
                        json!({"id":t.id,"type":"reader","item":object_identity(&r),"page":page,"attachmentVersion":version})
                    }
                    PluginUiTarget::Note { note_id } => {
                        let Some(n) = m.notes.iter().find(|n| n.id == *note_id) else { continue };
                        // Note bodies never implicitly enter the UI snapshot; typed Items.getAsync
                        // enforces the existing note body budget and scope.
                        let r = ObjectRef::Note(m.id.clone(), n.id.clone());
                        json!({"id":t.id,"type":"note","item":object_identity(&r)})
                    }
                };
                self.insert_children(&m);
                ui_allowed.insert(t.id);
                ui_tabs.push(dto);
            }
        }
        let ui_events = self.ui_events.iter().filter(|e| ui_allowed.contains(&e.tab_id)).collect::<Vec<_>>();
        let ui_selected = self.ui_selected.as_ref().filter(|id| ui_allowed.contains(*id));
        let resources = if permissions.contains(RESOURCE) {
            self.resources.values().filter(|r|self.resource_live(r)).map(|r|json!({"id":r.id,"uri":r.uri(),"name":r.name,"mime":r.mime,"attachment":if permissions.contains(READ){r.attachment.clone()}else{None},"attachmentVersion":if permissions.contains(READ){self.resource_bindings.get(&r.id).map(|(v,_)|*v)}else{None}})).collect::<Vec<_>>()
        } else {
            vec![]
        };
        let outputs=if permissions.contains(OUTPUT_PROPOSE){self.output_grants.values().map(|g|json!({"id":g.id,"name":g.name,"uri":g.uri(),"maxBytes":g.max_bytes})).collect::<Vec<_>>()}else{vec![]};
        let mut citation_styles=Vec::new();
        let mut quick_copy_snapshot=Vec::new();
        if permissions.contains(READ)&&permissions.contains(CITATION_EXPORT){
            citation_styles=quick_copy_style_catalog();
            // The synchronous documented Quick Copy API can only describe
            // an already authorized startup snapshot; it must never block
            // the JS event loop on native IPC or silently adapt a stale draft.
            if !selected.is_empty()&&selected.len()<=QUICK_COPY_SYNC_ITEMS
                &&selected.iter().all(|v|v["nativeID"].is_string()&&v["revision"].as_u64().is_some_and(|r|r>0)){
                let exact=selected.iter().map(|v|json!({"id":v["nativeID"],"revision":v["revision"]})).collect::<Vec<_>>();
                for style in &citation_styles{
                    let Some(id)=style["styleID"].as_str()else{continue;};
                    // If native data cannot render, keep the style listed;
                    // explicit asynchronous rendering reports the real error.
                    if let Ok(bundle)=self.quick_copy_bundle(&exact,id){
                        let record=json!({"styleID":id,"items":exact,"output":bundle});
                        let size=serde_json::to_vec(&record)?.len();
                        let used=serde_json::to_vec(&quick_copy_snapshot)?.len();
                        if used+size<=64*1024{quick_copy_snapshot.push(record);}
                    }
                }
            }
        }
        let mut output=json!({"outputs":outputs,"selection":selected,"childNotes":child_notes,"collections":collection_objects,"selectedCollection":visible_selected_collection,"resources":resources,"permissions":permissions,"uiTabs":ui_tabs,"uiSelectedTab":ui_selected,"uiEvents":ui_events,"citationStyles":citation_styles});
        if let Some(snapshot) = collection_snapshot {
            if serde_json::to_vec(&output)?.len() + serde_json::to_vec(&snapshot)?.len() <= MAX_LINE - 64 * 1024 {
                output["collectionItemsSnapshot"] = snapshot;
            }
        }
        // Optional cached formatting must not overflow the existing host line
        // budget or make unrelated plugin startup fail.
        if serde_json::to_vec(&output)?.len()+serde_json::to_vec(&quick_copy_snapshot)?.len()<=MAX_LINE-64*1024{
            output["quickCopySnapshot"]=json!(quick_copy_snapshot);
        }
        Ok(output)
    }
    fn invoke(&mut self, method: &str, p: Value) -> Result<Value> {
        match method {
            "citation.quickCopy"=>{
                let args=p.as_object().context("Quick Copy arguments required")?;
                ensure!(args.len()==3&&["items","styleID","asCitation"].iter().all(|k|args.contains_key(*k)),"Invalid Quick Copy arguments");
                let items=p["items"].as_array().context("Quick Copy items required")?;
                let style=p["styleID"].as_str().context("Bundled style required")?;
                let as_citation=p["asCitation"].as_bool().context("Quick Copy mode required")?;
                let bundle=self.quick_copy_bundle(items,style)?;
                Ok(bundle[if as_citation{"citation"}else{"bibliography"}].clone())
            }
            "citation.export" => {
                use litshop_citations::BibliographyFormat;
                let format=match p.get("format").and_then(Value::as_str){
                    Some("bibtex")=>BibliographyFormat::BibTex,
                    Some("ris")=>BibliographyFormat::Ris,
                    Some("csl-json")=>BibliographyFormat::CslJson,
                    Some("csv")=>BibliographyFormat::Csv,
                    _=>bail!("unsupported native citation format"),
                };
                let ids=p.get("ids").and_then(Value::as_array).context("item ids required")?;
                ensure!(!ids.is_empty()&&ids.len()<=100,"citation export item bound");
                // Validate every canonical/loaded alias and its scope before
                // any candidate file reads. No legacy-key scan or private read
                // to resolve an unknown identity in a batch.
                let mut selected=Vec::with_capacity(ids.len());let mut seen=BTreeSet::new();
                for input in ids{
                    let Some(ObjectRef::Unit(id))=self.identities.find(input)? else{bail!("citation requires known parent identity");};
                    self.check_read(&id)?;
                    ensure!(seen.insert(id.clone()),"duplicate citation item");
                    selected.push(id);
                }
                let mut records=Vec::with_capacity(selected.len());
                let mut budget=0usize;
                let mut keys=BTreeSet::new();
                for id in selected{
                    let m=self.reader.load(&id)?;
                    ensure!(!m.deleted&&m.id==id,"item deleted or changed identity");
                    let record=citation_projection(&m);
                    let key=record["citation-key"].as_str().context("missing citation key")?;
                    ensure!(keys.insert(key.to_owned()),"duplicate citation key");
                    budget=budget.checked_add(serde_json::to_vec(&record)?.len()).context("citation input budget overflow")?;
                    ensure!(budget<=256*1024,"citation input budget exceeded");
                    records.push(record);
                }
                let text=litshop_citations::export_projected_bibliography(&records,format,384*1024)?;
                Ok(json!({"text":text}))
            }
            "notes.document"=>{
                let r=self.resolve(request_id(&p)?)?;
                let ObjectRef::Note(unit,id)=r else{bail!("note identity required")};
                let m=self.reader.load(&unit)?;
                ensure!(!m.deleted,"item deleted");
                let note=m.notes.iter().find(|n|n.id==id).ok_or_else(||anyhow!("note not found"))?;
                let Some(doc)=&note.document else{return Ok(Value::Null)};
                ensure!(doc.size<=MAX_RESOURCE as u64,"structured note exceeds compatibility read budget");
                let value=self.reader.load_note_document(&unit,&id)?.ok_or_else(||anyhow!("note document missing"))?;
                self.note_document_projection(&value)
            }
            "annotations.count"=>{
                let args=p.as_object().context("annotation arguments must be object")?;
                ensure!(args.len()==3&&["id","version","expectedRevision"].iter().all(|k|args.contains_key(*k)),"invalid annotation count arguments");
                let input=p["id"].as_str().filter(|v|!v.is_empty()&&v.len()<=128).context("canonical attachment ID required")?;
                let Some(ObjectRef::Attachment(unit,id))=self.identities.by_native.get(input).cloned()else{bail!("known attachment required")};
                self.check_read(&unit)?;
                let m=self.reader.load(&unit)?;
                ensure!(!m.deleted&&m.id==unit&&p["expectedRevision"].as_u64()==Some(m.revision)&&m.revision>0&&m.revision<=9_007_199_254_740_991,"stale attachment revision");
                let attachment=m.attachments.iter().find(|a|a.id==id).context("attachment missing")?;
                ensure!(p["version"].as_u64()==Some(attachment.version),"stale attachment version");
                let count=m.annotations.iter().filter(|a|a.attachment_id==id&&a.attachment_version==attachment.version).count();
                self.check_read(&unit)?;
                let current=self.reader.load(&unit)?;
                ensure!(Sha256::digest(serde_json::to_vec(&m)?)==Sha256::digest(serde_json::to_vec(&current)?),"annotation count changed during read");
                Ok(json!({"revision":m.revision,"count":count}))
            }
            "annotations.list"=>{
                let args=p.as_object().context("annotation arguments must be object")?;
                ensure!(args.len()==6&&["id","version","expectedRevision","after","snapshot","limit"].iter().all(|k|args.contains_key(*k)),"invalid annotation arguments");
                let input=p["id"].as_str().filter(|v|!v.is_empty()&&v.len()<=128).context("canonical attachment ID required")?;
                let Some(ObjectRef::Attachment(unit,id))=self.identities.by_native.get(input).cloned()else{bail!("known attachment required")};
                self.check_read(&unit)?;
                let m=self.reader.load(&unit)?;
                ensure!(!m.deleted&&m.id==unit&&p["expectedRevision"].as_u64()==Some(m.revision)&&m.revision>0&&m.revision<=9_007_199_254_740_991,"stale attachment revision");
                let attachment=m.attachments.iter().find(|a|a.id==id).context("attachment missing")?;
                ensure!(p["version"].as_u64()==Some(attachment.version),"stale attachment version");
                let digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&m)?));
                let after=bounded_field(&p,"after",128)?;
                if let Some(a)=&after{
                    ensure!(valid_component(a,128)&&p["snapshot"].as_str()==Some(digest.as_str()),"invalid or stale annotation cursor");
                    ensure!(m.annotations.iter().any(|n|n.id==*a&&n.attachment_id==id&&n.attachment_version==attachment.version),"annotation cursor unavailable");
                }else{ensure!(p["snapshot"].is_null(),"unexpected annotation snapshot");}
                let limit=p["limit"].as_u64().filter(|n|(1..=100).contains(n)).context("annotation page limit")?;
                let mut rows=m.annotations.iter().filter(|a|a.attachment_id==id&&a.attachment_version==attachment.version&&after.as_ref().map(|s|a.id.as_str()>s.as_str()).unwrap_or(true)).collect::<Vec<_>>();
                rows.sort_by(|a,b|a.id.cmp(&b.id));
                ensure!(!rows.windows(2).any(|w|w[0].id==w[1].id),"duplicate annotation identities");
                let total=rows.len();
                let mut items=Vec::new();let mut bytes=0usize;let mut cursor=None;
                for a in rows.into_iter().take(limit as usize){
                    let dto=self.annotation_value(&m,a);
                    let size=serde_json::to_vec(&dto)?.len().saturating_add(1);
                    if !items.is_empty()&&bytes.saturating_add(size)>500*1024{break;}
                    ensure!(size<=500*1024,"annotation exceeds bridge budget");
                    bytes+=size;cursor=Some(a.id.clone());items.push(dto);
                }
                let result=json!({"revision":m.revision,"snapshot":digest,"next":if items.len()<total{cursor}else{None},"items":items});
                ensure!(serde_json::to_vec(&result)?.len()<=512*1024,"annotation response exceeds bridge budget");
                self.check_read(&unit)?;
                let current=self.reader.load(&unit)?;
                ensure!(format!("{:x}",Sha256::digest(serde_json::to_vec(&current)?))==digest,"annotation snapshot changed during read");
                self.insert_children(&m);
                Ok(result)
            }
            "items.children"=>self.direct_children(&p),
            "items.parent"=>self.exact_parent(&p),
            "items.topLevel"=>self.exact_top_level(&p),
            "items.key"=>self.exact_key(&p),
            "items.uri"=>self.exact_uri(&p),
            "attachments.best"=>self.best_attachments(&p),
            "items.versions"=>self.object_versions(&p),
            "tags.list"=>self.tag_catalog(&p),
            "tags.items"=>self.tag_items(&p),
            "items.get" => {
                let r = self.resolve(request_id(&p)?)?;
                self.load_ref(r)
            }
            "items.search" => {
                let q=bounded_field(&p,"query",1024)?.unwrap_or_default();
                let limit=p.get("limit").and_then(Value::as_u64).unwrap_or(100);
                ensure!((1..=100).contains(&limit),"search result budget");
                let terms=q.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
                ensure!(terms.len()<=32,"search term budget");
                if let Some(scope)=&self.read_scope{
                    // Exact native scope is already known: no global list
                    // scan or index fallback. Retain only bounded matching
                    // identities, preserving SQLite NOCASE title/UUID order.
                    let mut matches=BTreeMap::<((String,usize),String),u64>::new();
                    ensure!(scope.len()<=MAX_SCAN,"visible compatibility search scan budget");
                    for id in scope{
                        let m=self.reader.load(id)?;
                        if m.deleted{continue;}
                        let dto=self.manifest_value(&m);
                        if !terms.is_empty()&&!visible_search_matches(&m,&dto,&terms){continue;}
                        ensure!(serde_json::to_vec(&dto)?.len()<=512*1024,"item projection exceeds search response budget");
                        let title_key=(m.title.split('\0').next().unwrap_or("").to_ascii_lowercase(),m.title.len());
                        matches.insert((title_key,m.id.clone()),m.revision);
                        if matches.len()>limit as usize{matches.pop_last();}
                    }
                    let mut out=Vec::new();let mut bytes=0usize;
                    for ((_,id),revision) in matches{
                        self.check_read(&id)?;
                        let m=self.reader.load(&id)?;
                        ensure!(!m.deleted&&m.revision==revision,"scoped item changed during search");
                        let dto=self.manifest_value(&m);
                        ensure!(terms.is_empty()||visible_search_matches(&m,&dto,&terms),"scoped item projection changed during search");
                        let size=serde_json::to_vec(&dto)?.len();
                        ensure!(size<=512*1024,"item projection exceeds search response budget");
                        if bytes.saturating_add(size)>512*1024{break;}
                        self.insert_children(&m);bytes+=size;out.push(dto);
                    }
                    return Ok(json!(out));
                }
                let mut out=Vec::new();let mut cursor=None;let mut scanned=0usize;let mut bytes=0usize;
                loop{
                    // Raw Core metadata index contains fields the worker is
                    // deliberately denied. Even returning only matched IDs
                    // from it would disclose redacted values by membership.
                    let page=self.reader.list_page(cursor.as_ref(),256)?;
                    for i in page.items{
                        scanned+=1;ensure!(scanned<=MAX_SCAN,"visible compatibility search scan budget");
                        if self.check_read(&i.id).is_err(){continue;}
                        let m=self.reader.load(&i.id)?;
                        if m.deleted{continue;}
                        let dto=self.manifest_value(&m);
                        if !terms.is_empty()&&!visible_search_matches(&m,&dto,&terms){continue;}
                        self.insert_children(&m);
                        let size=serde_json::to_vec(&dto)?.len();
                        ensure!(size<=512*1024,"item projection exceeds search response budget");
                        if bytes.saturating_add(size)>512*1024{return Ok(json!(out));}
                        bytes+=size;out.push(dto);
                        if out.len()>=limit as usize{return Ok(json!(out));}
                    }
                    cursor=match page.next{Some(next)=>Some(next),None=>break};
                }
                Ok(json!(out))
            }
            "items.page" => {
                ensure!(p.as_object().is_some_and(|m|m.keys().all(|k|matches!(k.as_str(),"offset"|"onlyTopLevel"|"asIDs"))),"unsupported item enumeration option");
                let offset=p.get("offset").and_then(Value::as_u64).unwrap_or(0);
                ensure!(offset<=MAX_RESULTS as u64,"item enumeration offset exceeds budget");
                let flag=|k:&str,default:bool|->Result<bool>{match p.get(k){None=>Ok(default),Some(v)=>v.as_bool().ok_or_else(||anyhow!("invalid item enumeration flag"))}};
                let top=flag("onlyTopLevel",true)?;let ids=flag("asIDs",false)?;
                // Enumerate only authorized live manifests, stopping at the
                // compatibility cap rather than retaining global results.
                // Child enumeration explicitly includes notes, attachments
                // and annotations, not implicit deleted/tombstone data.
                let mut refs=Vec::<(String,ObjectRef)>::new();
                self.visit_scoped_units(|m|{
                    let mut add=|r:ObjectRef|->Result<()>{
                        ensure!(refs.len()<MAX_RESULTS,"getAll exceeds compatibility budget; use Search");
                        refs.push((m.title.to_lowercase(),r));Ok(())
                    };
                    add(ObjectRef::Unit(m.id.clone()))?;
                    if !top{
                        for n in &m.notes{add(ObjectRef::Note(m.id.clone(),n.id.clone()))?;}
                        for a in &m.attachments{add(ObjectRef::Attachment(m.id.clone(),a.id.clone()))?;}
                        for a in &m.annotations{add(ObjectRef::Annotation(m.id.clone(),a.id.clone()))?;}
                    }
                    Ok(())
                })?;
                refs.sort_by(|a,b|a.0.cmp(&b.0).then(a.1.unit().cmp(b.1.unit())).then(a.1.kind().cmp(b.1.kind())).then(a.1.native().cmp(b.1.native())));
                let total=refs.len();let mut page=Vec::new();let mut bytes=0usize;
                for (_,r) in refs.into_iter().skip(offset as usize).take(if ids{MAX_RESULTS}else{50}){
                    let dto=if ids{object_identity(&r)}else{self.load_ref(r)?};
                    let size=serde_json::to_vec(&dto)?.len();
                    ensure!(size<=512*1024,"item projection exceeds bridge response budget");
                    if !page.is_empty()&&bytes.saturating_add(size)>512*1024{break;}
                    bytes+=size;page.push(dto);
                }
                let next=offset as usize+page.len();
                Ok(json!({"items":page,"next":if next<total{Some(next)}else{None},"total":total}))
            }
            "items.searchConditions" => self.search_conditions(&p),
            "collections.list"=>{
                let catalog=self.collection_catalog()?;
                ensure!(catalog.len()<=MAX_RESULTS,"collection list exceeds compatibility budget");
                Ok(json!(catalog.into_values().collect::<Vec<_>>()))
            },
            "collections.key" => self.exact_collection_key(&p),
            "collections.containingItems" => self.collections_containing_items(&p),
            "collections.hasItem" => self.collection_has_item(&p),
            "collections.children" => {
                ensure!(p.as_object().is_some_and(|v|v.len()==1&&v.contains_key("parentID")),"invalid child collection query");
                let id=p["parentID"].as_str().filter(|s|!s.is_empty()&&s.len()<=4096).context("invalid native collection identity")?;
                // Collection definitions are a per-invocation snapshot. Do
                // not use stale parent pointers after native organization edits.
                ensure!(<[u8;32]>::from(Sha256::digest(serde_json::to_vec(&self.reader.organization()?)?))==self.organization_sha256,"native collection hierarchy changed; reopen plugin invocation");
                let catalog=self.collection_catalog()?;
                ensure!(catalog.len()<=MAX_RESULTS,"collection list exceeds compatibility budget");
                let mut parent=catalog.values().filter(|v|v["id"]==id);
                ensure!(parent.next().is_some()&&parent.next().is_none(),"collection unavailable or ambiguous");
                let children=catalog.values().filter(|v|v["parentID"]==id).cloned().collect::<Vec<_>>();
                let result=json!(children);
                ensure!(serde_json::to_vec(&result)?.len()<=512*1024,"child collection response exceeds bridge budget");
                ensure!(<[u8;32]>::from(Sha256::digest(serde_json::to_vec(&self.reader.organization()?)?))==self.organization_sha256,"native collection hierarchy changed; reopen plugin invocation");
                Ok(result)
            }
            "collections.itemsExact" => {
                ensure!(p.as_object().is_some_and(|v| v.len() == 1 && v.contains_key("collectionID")), "invalid exact collection query");
                let id = p["collectionID"].as_str().context("canonical collection required")?;
                self.collection_items_exact(id, MAX_RESULTS, 512 * 1024)
            }
            "collections.items" => {
                let value = p
                    .get("collection")
                    .ok_or_else(|| anyhow!("collection required"))?;
                let name = self.normalize_collections(&json!([value]))?.remove(0);
                let mut out = Vec::new();
                let ids=if let Some(scope)=&self.read_scope{scope.iter().cloned().collect::<Vec<_>>()}
                    else{self.reader.list()?.into_iter().map(|i|i.id).collect()};
                ensure!(ids.len()<=MAX_SCAN,"collection scope scan bound");
                for id in ids{
                    self.check_read(&id)?;
                    let m=self.reader.load(&id)?;
                    if m.deleted{continue;}
                    if m.metadata.collections.contains(&name) {
                        self.insert_children(&m);
                        out.push(object_identity(&ObjectRef::Unit(m.id)));
                        ensure!(out.len() <= MAX_RESULTS, "collection exceeds result budget");
                    }
                }
                Ok(json!(out))
            }
            "items.create" => {
                ensure!(
                    self.allow_create && self.writer.is_some(),
                    "new items not authorized"
                );
                let title =
                    bounded_field(&p, "title", 8192)?.ok_or_else(|| anyhow!("title required"))?;
                ensure!(!title.trim().is_empty(), "title required");
                let mut meta = Metadata::default();
                if let Some(v) = p.get("metadata") {
                    self.update_metadata(&mut meta, v)?;
                }
                let id = self
                    .writer
                    .as_deref_mut()
                    .unwrap()
                    .create_with_metadata(&title, meta)?;
                if let Some(scope) = self.read_scope.as_mut() {
                    scope.insert(id.clone());
                }
                if let Some(scope) = self.write_scope.as_mut() {
                    scope.insert(id.clone());
                }
                let m = self.reader.load(&id)?;
                self.insert_children(&m);
                Ok(
                    json!({"item":self.manifest_value(&m),"event":event("add",&ObjectRef::Unit(id))}),
                )
            }
            "items.updateMetadata" => {
                let id = self.resolved_parent(&p)?;
                self.check_write(&id)?;
                let mut m = self.reader.load(&id)?;
                let revision = p
                    .get("revision")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow!("revision required"))?;
                ensure!(
                    !m.deleted && m.revision == revision,
                    "stale or deleted item"
                );
                if let Some(meta) = p.get("metadata") {
                    self.update_metadata(&mut m.metadata, meta)?;
                }
                let title = bounded_field(&p, "title", 8192)?;
                self.writer.as_deref_mut().unwrap().set_item_fields(
                    &id,
                    revision,
                    title.as_deref(),
                    m.metadata,
                )?;
                let m = self.reader.load(&id)?;
                self.insert_children(&m);
                Ok(
                    json!({"item":self.manifest_value(&m),"event":event("modify",&ObjectRef::Unit(id))}),
                )
            }
            "items.addNote" => {
                let id = self.resolved_parent(&p)?;
                self.check_write(&id)?;
                let revision=p.get("revision").and_then(Value::as_u64).ok_or_else(||anyhow!("parent revision required"))?;
                let current=self.reader.load(&id)?;
                ensure!(!current.deleted&&current.revision==revision,"stale or deleted note parent");
                let text = bounded_field(&p, "text", MAX_RESOURCE)?
                    .ok_or_else(|| anyhow!("note required"))?;
                self.writer.as_deref_mut().unwrap().add_note(&id, &text)?;
                let m = self.reader.load(&id)?;
                self.insert_children(&m);
                let note=m.notes.last().ok_or_else(||anyhow!("new note missing"))?;
                // Bounded child receipt: a successful append need not
                // serialize the entire parent catalog after commit.
                Ok(json!({"note":self.note_value(&m,note),"event":event("modify",&ObjectRef::Unit(id))}))
            }
            "notes.create" => {
                let id = self.resolved_parent(&p)?;
                self.check_write(&id)?;
                let revision=p.get("revision").and_then(Value::as_u64).ok_or_else(||anyhow!("parent revision required"))?;
                let current=self.reader.load(&id)?;
                ensure!(!current.deleted&&current.revision==revision,"stale or deleted note parent");
                let text = bounded_field(&p, "text", MAX_RESOURCE)?
                    .ok_or_else(|| anyhow!("note required"))?;
                self.writer.as_deref_mut().unwrap().add_note(&id, &text)?;
                let m = self.reader.load(&id)?;
                self.insert_children(&m);
                let n = m.notes.last().ok_or_else(|| anyhow!("new note missing"))?;
                let r = ObjectRef::Note(id, n.id.clone());
                Ok(json!({"item":self.note_value(&m,n),"event":event("add",&r)}))
            }
            "notes.update" => {
                let r = self.resolve(request_id(&p)?)?;
                let ObjectRef::Note(unit, id) = r else {
                    bail!("note ID required")
                };
                self.check_write(&unit)?;
                let revision = p
                    .get("revision")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow!("revision required"))?;
                let current=self.reader.load(&unit)?;
                ensure!(!current.deleted&&current.revision==revision,"stale or deleted note revision");
                let text = bounded_field(&p, "text", MAX_RESOURCE)?
                    .ok_or_else(|| anyhow!("note text required"))?;
                self.writer
                    .as_deref_mut()
                    .unwrap()
                    .update_note(&unit, &id, &text)?;
                let r = ObjectRef::Note(unit, id);
                let v = self.load_ref(r.clone())?;
                Ok(json!({"item":v,"event":event("modify",&r)}))
            }
            "outputs.stage" | "outputs.read" => {
                let uri=bounded_field(&p,"uri",160)?.ok_or_else(||anyhow!("output URI required"))?;
                let id=uri.strip_prefix("lit-output://").ok_or_else(||anyhow!("arbitrary output path denied"))?;
                let grant=self.output_grants.get(id).ok_or_else(||anyhow!("output proposal not granted"))?;
                if method=="outputs.read" {
                    let output=self.output_staging.get(id).ok_or_else(||anyhow!("no staged output"))?;
                    return Ok(json!({"text":output.text}));
                }
                let text=bounded_field(&p,"text",grant.max_bytes)?.ok_or_else(||anyhow!("output text required"))?;
                let total=self.output_staging.iter().filter(|(key,_)|key.as_str()!=id).map(|(_,v)|v.text.len()).sum::<usize>();
                ensure!(total.saturating_add(text.len())<=512*1024,"output proposal aggregate budget exceeded");
                let sha256: String=Sha256::digest(text.as_bytes()).iter().map(|b|format!("{b:02x}")).collect();
                self.output_staging.insert(id.into(),PluginOutput{grant_id:id.into(),name:grant.name.clone(),text,sha256:sha256.clone()});
                Ok(json!({"sha256":sha256}))
            }
            "http.response" => {
                ensure!(p.get("method").and_then(Value::as_str)==Some("GET"),"only approved captured GET responses are available");
                let url=bounded_field(&p,"url",8192)?.ok_or_else(||anyhow!("response URL required"))?;
                let key=canonical_grant_url(&url)?;
                let response=self.http_responses.get(&key).ok_or_else(||anyhow!("no approved response; network access denied"))?;
                Ok(json!({"url":response.url,"status":response.status,"contentType":response.content_type,"body":response.body}))
            }
            "resources.available" => {
                let uri=p.get("uri").and_then(Value::as_str).ok_or_else(||anyhow!("resource URI required"))?;
                let id=uri.strip_prefix("lit-resource://").ok_or_else(||anyhow!("arbitrary file path denied"))?;
                Ok(json!(self.resources.get(id).is_some_and(|r|self.resource_live(r))))
            }
            "resources.read" => {
                let uri = p
                    .get("uri")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("resource URI required"))?;
                let id = uri.strip_prefix("lit-resource://").ok_or_else(|| {
                    anyhow!("arbitrary file path denied; use explicit resource grant")
                })?;
                let r = self
                    .resources
                    .get(id)
                    .ok_or_else(|| anyhow!("resource not granted"))?;
                ensure!(self.resource_live(r),"resource not available under current attachment authority");
                let bytes = r
                    .bytes
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>();
                Ok(json!({"encoding":"hex","data":bytes,"mime":r.mime,"name":r.name}))
            }
            _ => bail!("unsupported bridge method"),
        }
    }
}
#[derive(Deserialize)]
struct Condition {
    field: String,
    operator: String,
    #[serde(default)]
    value: Value,
}
impl LibraryBridge<'_> {
    fn search_conditions(&mut self, p: &Value) -> Result<Value> {
        ensure!(
            p.get("libraryID").and_then(Value::as_u64).unwrap_or(1) == 1,
            "only local user library supported"
        );
        let conditions: Vec<Condition> =
            serde_json::from_value(p.get("conditions").cloned().unwrap_or(json!([])))?;
        ensure!(conditions.len() <= 32, "too many search conditions");
        let mut any = false;
        let mut recursive = false;
        let mut actual = Vec::new();
        for mut c in conditions {
            match c.field.as_str() {
                "joinMode" => {
                    ensure!(
                        matches!(c.operator.as_str(), "any" | "all"),
                        "unsupported join mode"
                    );
                    any = c.operator == "any";
                    continue;
                }
                "recursive" => {
                    ensure!(
                        matches!(c.operator.as_str(), "true" | "false"),
                        "invalid recursive flag"
                    );
                    recursive = c.operator == "true";
                    continue;
                }
                "noChildren" => continue,
                "deleted" | "includeParentsAndChildren" | "savedSearch" | "savedSearchID" => {
                    bail!("unsupported search control {}", c.field)
                }
                "collectionID" | "collection" => {
                    c.value = json!(self.normalize_collections(&json!([c.value]))?.remove(0));
                    c.field = "collection".into();
                }
                "tag"
                | "creator"
                | "quicksearch-fields"
                | "quicksearch-everything"
                | "itemType"
                | "title" => {}
                f if schema::known_field(f) => {}
                _ => bail!("unsupported search condition {}", c.field),
            }
            ensure!(
                matches!(
                    c.operator.as_str(),
                    "is" | "isNot"
                        | "contains"
                        | "doesNotContain"
                        | "beginsWith"
                        | "isBefore"
                        | "isAfter"
                ),
                "unsupported search operator"
            );
            ensure!(
                c.value.as_str().map(|s| s.len() <= 1024).unwrap_or(false),
                "invalid condition value"
            );
            actual.push(c);
        }
        // Scope-first direct IDs avoid reconstructing any private manifests
        // when a disposable global index is unavailable.
        let ids=if let Some(scope)=&self.read_scope{scope.iter().cloned().collect::<Vec<_>>()}
            else{self.reader.list()?.into_iter().map(|i|i.id).collect()};
        ensure!(ids.len()<=MAX_SCAN,"search scan budget exceeded; use native search for larger libraries");
        let mut out=Vec::new();
        for id in ids{
            self.check_read(&id)?;
            let m=self.reader.load(&id)?;
            if m.deleted{continue;}
            let dto=self.manifest_value(&m);
            let hits = actual
                .iter()
                .map(|c| condition_matches(&m,&dto,c, recursive))
                .collect::<Vec<_>>();
            let matches = actual.is_empty()
                || if any {
                    hits.iter().any(|x| *x)
                } else {
                    hits.iter().all(|x| *x)
                };
            if matches {
                self.insert_children(&m);
                out.push(object_identity(&ObjectRef::Unit(m.id)));
                ensure!(
                    out.len() <= MAX_RESULTS,
                    "search result budget exceeded; refine your conditions"
                );
            }
        }
        Ok(json!(out))
    }
}
fn visible_metadata_values(dto:&Value)->Vec<String>{
    let mut out=Vec::new();
    for key in schema::known_fields(){
        if let Some(s)=dto[key].as_str(){out.push(s.to_owned());}
    }
    for creator in dto["creators"].as_array().into_iter().flatten(){
        let first=creator["firstName"].as_str().unwrap_or("");
        let last=creator["lastName"].as_str().unwrap_or("");
        if !first.is_empty(){out.push(first.into());}
        if !last.is_empty(){out.push(last.into());}
        if !first.is_empty()&&!last.is_empty(){out.push(format!("{first} {last}"));}
    }
    for tag in dto["tags"].as_array().into_iter().flatten(){if let Some(t)=tag["tag"].as_str(){out.push(t.into());}}
    for collection in dto["collectionObjects"].as_array().into_iter().flatten(){
        for key in ["name","path"]{if let Some(value)=collection[key].as_str(){out.push(value.into());}}
    }
    if let Some(relations)=dto["relations"].as_object(){
        for targets in relations.values(){for t in targets.as_array().into_iter().flatten(){if let Some(s)=t.as_str(){out.push(s.into());}}}
    }
    out
}
fn visible_note_annotation_values(m:&UnitManifest)->impl Iterator<Item=&str>{
    m.notes.iter().filter(|n|n.text.len()<=MAX_RESOURCE).map(|n|n.text.as_str())
        .chain(m.annotations.iter().filter(|a|a.text.len().saturating_add(a.comment.len())<=MAX_RESOURCE)
            .flat_map(|a|[a.text.as_str(),a.comment.as_str()]))
}
fn visible_search_matches(m:&UnitManifest,dto:&Value,terms:&[String])->bool{
    let meta=visible_metadata_values(dto).into_iter().map(|s|s.to_lowercase()).collect::<Vec<_>>();
    // Match AND terms within one exposed metadata projection or one visible
    // note/annotation field. Attachment text requires explicit resource
    // capability, not a generic READ-only plugin query.
    if terms.iter().all(|t|meta.iter().any(|v|v.contains(t))){return true;}
    visible_note_annotation_values(m).any(|s|{let s=s.to_lowercase();terms.iter().all(|t|s.contains(t))})
}
fn condition_matches(m: &UnitManifest,dto:&Value, c: &Condition, recursive: bool) -> bool {
    let needle = c.value.as_str().unwrap_or("").to_lowercase();
    let values: Vec<String> = match c.field.as_str() {
        "title" => vec![m.title.clone()],
        "tag" => m.metadata.tags.clone(),
        "creator" => m.metadata.creators.clone(),
        "collection" => m.metadata.collections.clone(),
        "itemType" => vec![m.metadata.item_type.clone().unwrap_or_default()],
        "DOI" => vec![m.metadata.doi.clone().unwrap_or_default()],
        "date" => vec![m.metadata.date.clone().unwrap_or_default()],
        "publicationTitle" => vec![m.metadata.publication.clone().unwrap_or_default()],
        "url" => vec![visible_metadata_url(m.metadata.url.as_deref()).unwrap_or_default().to_owned()],
        "abstractNote" => vec![m.metadata.abstract_text.clone().unwrap_or_default()],
        "quicksearch-fields" | "quicksearch-everything" => {
            let mut v=visible_metadata_values(dto);
            if c.field=="quicksearch-everything"{v.extend(visible_note_annotation_values(m).map(str::to_owned));}
            v
        }
        f => {
            let kind=m.metadata.item_type.as_deref().unwrap_or("document");
            let value=schema::storage_field(kind,f).and_then(|k|dto[k].as_str()).unwrap_or_default();
            vec![value.to_owned()]
        },
    };
    let matches = values.iter().any(|v| {
        let v = v.to_lowercase();
        match c.operator.as_str() {
            "is" | "isNot" => {
                v == needle
                    || (recursive
                        && c.field == "collection"
                        && v.starts_with(&(needle.clone() + " / ")))
            }
            "contains" | "doesNotContain" => v.contains(&needle),
            "beginsWith" => v.starts_with(&needle),
            "isBefore" => v < needle,
            "isAfter" => v > needle,
            _ => false,
        }
    });
    if matches!(c.operator.as_str(), "isNot" | "doesNotContain") {
        !matches
    } else {
        matches
    }
}
