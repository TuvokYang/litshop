//! Source-first native tool registry. A descriptor is public metadata, not a
//! capability. The literature provider accepts only calls constructed by its
//! private exact reviewed selection; wire transports cannot register tools or
//! bypass the lease. Future project/workspace/scheduler providers must use a
//! distinct reviewed project lease, rather than treating library consent as
//! project consent.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// Stable names are the existing public ACP/XML names. Preserve order for the
/// existing settings UI, legacy profile ceilings and consent/audit documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ToolId {
    SearchLibrary,
    GetItem,
    GetVerifiedExcerpt,
    GetAttachmentInfo,
    GetAttachmentExcerpt,
    FindAttachmentText,
    VerifyEvidenceNote,
    ReadEvidenceReceiptQuote,
    ReadPdfRegion,
    AddNote,
    AddEvidenceNote,
    UpdateTags,
    AddItem,
    UpdateItem,
    GetCitationMetadata,
    ExportBibliography,
    ListItemChildren,
    UpdateNoteText,
    UpdateAnnotationComment,
    DeleteItem,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolDomain {
    Literature,
    // Reserved domains, no callable descriptors or lease conversion today.
    ResearchProject,
    Workspace,
    Scheduler,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroup { Search, Metadata, Source, Notes }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPermission { LiteratureRead, LiteratureWrite }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolRisk { Read, VerifiedSource, ReviewedMutation, ReviewedCreation }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolScope { GrantedItems, WholeLibrary }

#[derive(Debug, Clone, Copy)]
pub struct ToolDescriptor {
    pub id: ToolId,
    pub name: &'static str,
    pub description: &'static str,
    pub domain: ToolDomain,
    pub group: ToolGroup,
    pub permission: ToolPermission,
    pub risk: ToolRisk,
    pub scope: ToolScope,
    fields: &'static [Field],
}
impl ToolId {
    pub fn from_name(name:&str)->Option<Self>{
        REGISTRY.iter().find(|d|d.name==name).map(|d|d.id)
    }
    pub fn descriptor(self)->&'static ToolDescriptor{
        REGISTRY.iter().find(|d|d.id==self).expect("all ToolIds have descriptors")
    }
    pub fn name(self)->&'static str{self.descriptor().name}
}
impl ToolDescriptor {
    pub fn requires_write(self)->bool{self.permission==ToolPermission::LiteratureWrite}
    fn available(self,write:bool,whole_library:bool)->bool {
        self.domain==ToolDomain::Literature && (!self.requires_write()||write)
            && (self.scope!=ToolScope::WholeLibrary||whole_library)
    }
    /// Full ungranted schema for settings/documentation. Actual tool discovery
    /// uses the immutable lease selection, including overlapping-field limits.
    pub fn definition(self)->Value{self.definition_with_tags(true)}
    fn definition_with_tags(self,allow_tags:bool)->Value{
        let mut properties=Map::new();
        let mut required=Vec::new();
        for field in self.fields {
            if !self.field_available(field,allow_tags){continue;}
            properties.insert(field.name.into(),field.kind.schema());
            if field.required{required.push(field.name);}
        }
        json!({"name":self.name,"description":self.description,"inputSchema":{
            "type":"object","properties":properties,"required":required,"additionalProperties":false
        }})
    }
    fn field_available(self,field:&Field,allow_tags:bool)->bool{
        field.name!="tags"||allow_tags||!matches!(self.id,ToolId::AddItem|ToolId::UpdateItem)
    }
    fn validate(self,args:&Value,allow_tags:bool)->Result<()>{
        let object=args.as_object().context("invalid tool object")?;
        ensure!(object.len()<=self.fields.len(),"too many tool argument fields");
        for (key,value) in object {
            let field=self.fields.iter().find(|f|f.name==key&&self.field_available(f,allow_tags))
                .context("unknown or unauthorized tool argument")?;
            field.kind.validate(value)?;
        }
        for field in self.fields{
            if field.required&&self.field_available(field,allow_tags){
                ensure!(object.contains_key(field.name),"missing required tool argument");
            }
        }
        // Cross-field restrictions are part of the same canonical admission,
        // before touching an index, source or invoking the native writer.
        match self.id {
            ToolId::GetVerifiedExcerpt=>{
                let kind=args["kind"].as_str().context("source kind")?;
                match kind {
                    "title"|"abstract"=>ensure!(args.get("source_id").is_none()&&args.get("comment").is_none(),"unneeded source selector"),
                    "note"=>ensure!(args.get("source_id").is_some()&&args.get("comment").is_none(),"invalid note selector"),
                    "annotation"=>ensure!(args.get("source_id").is_some(),"annotation selector required"),
                    _=>unreachable!("enum validated"),
                }
                validate_range(args)?;
            },
            ToolId::ReadPdfRegion=>{litshop_plugins::pdf_region_wire::parse(args)?;}
            ToolId::AddEvidenceNote=>{litshop_plugins::evidence_note_write_wire::parse(args)?;}
            ToolId::ReadEvidenceReceiptQuote=>{litshop_plugins::evidence_quote_wire::parse(args)?;}
            ToolId::VerifyEvidenceNote=>{litshop_plugins::evidence_receipt_wire::parse(args)?;}
            ToolId::FindAttachmentText=>{litshop_plugins::evidence_wire::parse(args)?;}
            ToolId::GetAttachmentInfo|ToolId::GetAttachmentExcerpt=>{
                let id=args["attachment_id"].as_str().context("attachment id")?;
                ensure!(uuid::Uuid::parse_str(id)?.to_string()==id,"invalid attachment UUID");
                if self.id==ToolId::GetAttachmentExcerpt{validate_range(args)?;}
            },
            ToolId::GetCitationMetadata|ToolId::ListItemChildren=>{canonical_unit_id(&args["id"])?;},
            ToolId::DeleteItem=>{let id=canonical_unit_id(&args["id"])?;ensure!(id!=uuid::Uuid::nil().to_string(),"nil deletion ID");},
            ToolId::UpdateNoteText=>{canonical_unit_id(&args["id"])?;canonical_unit_id(&args["note_id"])?;},
            ToolId::UpdateAnnotationComment=>{canonical_unit_id(&args["id"])?;canonical_unit_id(&args["annotation_id"])?;canonical_unit_id(&args["attachment_id"])?;},
            ToolId::UpdateItem=>ensure!(object.len()>2,"no metadata fields provided"),
            _=>{}
        }
        // Validate shape first, then size; invalid nested objects never need
        // serialization. Duplicate keys must be rejected at the transport
        // parser, before serde_json::Value erases that information.
        ensure!(serde_json::to_vec(args)?.len()<=super::CAP,"tool argument byte budget");
        Ok(())
    }
}
fn canonical_unit_id(v:&Value)->Result<String>{
    let s=v.as_str().context("unit ID required")?;
    ensure!(uuid::Uuid::parse_str(s)?.to_string()==s,"invalid canonical unit ID");
    Ok(s.to_owned())
}
fn validate_range(args:&Value)->Result<()>{
    let offset=args["offset"].as_u64().context("byte offset")?;
    let length=args["length"].as_u64().context("byte length")?;
    ensure!(offset.checked_add(length).is_some(),"excerpt byte range overflow");
    Ok(())
}

/// The only callable registry. Adding a capability is a deliberate source
/// change with a new typed handler and explicit authority domain.
pub fn tool_registry()->&'static [ToolDescriptor]{REGISTRY}
pub(super) fn catalogue(write:bool,whole_library:bool)->Vec<Value>{
    REGISTRY.iter().filter(|d|d.available(write,whole_library)).map(|d|d.definition()).collect()
}

#[derive(Debug,Clone,Copy)]
enum FieldKind {
    Text { max:usize, nullable:bool, nonblank:bool },
    Unsigned { min:u64, max:Option<u64> },
    Bool,
    Enum(&'static [&'static str]),
    Sha256,
    Tags,
    CitationItems,
    PdfRegionRect,
    EvidenceSources,
}
impl FieldKind{
    fn schema(self)->Value{
        match self {
            Self::Text{max,nullable,..}=>{
                if nullable{json!({"type":["string","null"],"maxLength":max})}
                else{json!({"type":"string","maxLength":max})}
            },
            Self::Unsigned{min,max}=>{
                let mut v=json!({"type":"integer","minimum":min});
                if let Some(max)=max{v["maximum"]=json!(max);}
                v
            },
            Self::Bool=>json!({"type":"boolean"}),
            Self::Enum(values)=>json!({"type":"string","enum":values}),
            Self::Sha256=>json!({"type":"string","pattern":"^[0-9a-f]{64}$"}),
            Self::Tags=>json!({"type":"array","maxItems":128,"items":{"type":"string","maxLength":256}}),
            Self::EvidenceSources=>litshop_plugins::evidence_note_write_wire::source_schema(),
            Self::PdfRegionRect=>json!({"type":"array","minItems":4,"maxItems":4,"items":{"type":"integer","minimum":0,"maximum":litshop_plugins::pdf_region_wire::PPM}}),
            Self::CitationItems=>json!({"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","additionalProperties":false,"required":["id","expected_revision"],"properties":{"id":{"type":"string","maxLength":36},"expected_revision":{"type":"integer","minimum":1}}}}),

        }
    }
    fn validate(self,v:&Value)->Result<()>{
        match self{
            Self::Text{max,nullable,nonblank}=>{
                if nullable&&v.is_null(){return Ok(());}
                let s=v.as_str().context("invalid text argument")?;
                // Legacy byte bounds are intentionally at least as strict as
                // JSON Schema's character length; do not broaden UTF-8 input.
                ensure!(s.len()<=max&&!s.contains('\0')&&(!nonblank||!s.trim().is_empty()),"invalid text argument");
            }
            Self::Unsigned{min,max}=>{
                let n=v.as_u64().context("invalid unsigned integer")?;
                ensure!(n>=min&&max.is_none_or(|m|n<=m),"integer outside bounds");
            }
            Self::Bool=>ensure!(v.is_boolean(),"invalid boolean"),
            Self::Enum(values)=>ensure!(v.as_str().is_some_and(|s|values.contains(&s)),"invalid enum argument"),
            Self::Sha256=>{
                let s=v.as_str().context("invalid SHA-256")?;
                ensure!(s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid SHA-256");
            }
            Self::EvidenceSources=>{litshop_plugins::evidence_note_write_wire::parse_sources(v)?;}
            Self::PdfRegionRect=>{litshop_plugins::pdf_region_wire::rectangle(v)?;}
            Self::CitationItems=>{
                let items=v.as_array().context("citation items required")?;
                ensure!((1..=16).contains(&items.len()),"citation item count");
                let mut seen=BTreeSet::new();
                for item in items{
                    let o=item.as_object().context("citation item object required")?;
                    ensure!(o.len()==2&&o.contains_key("id")&&o.contains_key("expected_revision"),"exact citation item identity required");
                    let id=canonical_unit_id(&o["id"])?;
                    ensure!(seen.insert(id)&&o["expected_revision"].as_u64().is_some_and(|r|r>0),"duplicate citation item or invalid revision");
                }
            },
            Self::Tags=>{
                let tags=v.as_array().context("invalid tags")?;
                ensure!(tags.len()<=128,"tag count");
                for tag in tags{
                    let s=tag.as_str().context("invalid tag")?;
                    ensure!(!s.trim().is_empty()&&s.len()<=256&&!s.chars().any(char::is_control),"invalid tag");
                }
            }
        }
        Ok(())
    }
}
#[derive(Debug,Clone,Copy)]
struct Field{name:&'static str,kind:FieldKind,required:bool}
const fn field(name:&'static str,kind:FieldKind,required:bool)->Field{Field{name,kind,required}}
const fn text(max:usize)->FieldKind{FieldKind::Text{max,nullable:false,nonblank:false}}
const fn nonblank(max:usize)->FieldKind{FieldKind::Text{max,nullable:false,nonblank:true}}
const fn nullable(max:usize)->FieldKind{FieldKind::Text{max,nullable:true,nonblank:false}}
const POSITIVE:FieldKind=FieldKind::Unsigned{min:1,max:None};
const ID:Field=field("id",text(128),true);
const REVISION:Field=field("expected_revision",POSITIVE,true);
const ATTACHMENT_ID:Field=field("attachment_id",text(128),true);
const ATTACHMENT_VERSION:Field=field("version",POSITIVE,true);
const SHA:Field=field("sha256",FieldKind::Sha256,true);
const OFFSET:Field=field("offset",FieldKind::Unsigned{min:0,max:None},true);
const LENGTH:Field=field("length",FieldKind::Unsigned{min:1,max:Some(65536)},true);
const DOI:Field=field("doi",nullable(8192),false);
const DATE:Field=field("date",nullable(8192),false);
const PUBLICATION:Field=field("publication",nullable(8192),false);
const ITEM_TYPE:Field=field("item_type",nullable(8192),false);
const ABSTRACT:Field=field("abstract_text",nullable(8192),false);
const OPTIONAL_TAGS:Field=field("tags",FieldKind::Tags,false);

const fn descriptor(id:ToolId,name:&'static str,description:&'static str,group:ToolGroup,
    permission:ToolPermission,risk:ToolRisk,scope:ToolScope,fields:&'static [Field])->ToolDescriptor{
    ToolDescriptor{id,name,description,domain:ToolDomain::Literature,group,permission,risk,scope,fields}
}
use ToolId::*;
use ToolGroup::*;
use ToolPermission::*;
use ToolRisk::*;
use ToolScope::*;
const REGISTRY:&[ToolDescriptor]=&[
    descriptor(SearchLibrary,"search_library","Search visible literature and sources; bounded 32 results.",
        Search,LiteratureRead,Read,GrantedItems,&[field("query",nonblank(1024),true)]),
    descriptor(GetItem,"get_item","Read verified current literature metadata, notes and annotations, without paths.",
        Metadata,LiteratureRead,Read,GrantedItems,&[ID]),
    descriptor(GetVerifiedExcerpt,"get_verified_excerpt","Read byte-exact bounded UTF-8 excerpt from title, abstract, note or annotation at current revision; no arbitrary paths. Use source_id for note/annotation, comment to select annotation comment.",
        Source,LiteratureRead,VerifiedSource,GrantedItems,&[ID,REVISION,field("kind",FieldKind::Enum(&["title","abstract","note","annotation"]),true),field("source_id",text(128),false),field("comment",FieldKind::Bool,false),OFFSET,LENGTH]),
    descriptor(GetAttachmentInfo,"get_attachment_info","Inspect exact attachment at current item revision, version and SHA-256. Verify source type, available segments and extraction coverage; no paths. A missing extractor or unsupported source is reported with explicit availability, never invented.",
        Source,LiteratureRead,VerifiedSource,GrantedItems,&[ID,REVISION,ATTACHMENT_ID,ATTACHMENT_VERSION,SHA]),
    descriptor(GetAttachmentExcerpt,"get_attachment_excerpt","Read verified bounded UTF-8 attachment text at exact current revision, attachment version and source SHA-256. Segment is one-based page/chapter/section/cue when required; byte offset and length refer to the extracted text, not the binary source. Report actual source kind and coverage; no invented quotes or arbitrary paths.",
        Source,LiteratureRead,VerifiedSource,GrantedItems,&[ID,REVISION,ATTACHMENT_ID,ATTACHMENT_VERSION,SHA,field("segment",POSITIVE,false),OFFSET,LENGTH]),
    descriptor(AddNote,"add_note","Propose exact note write; native confirmation required.",
        Notes,LiteratureWrite,ReviewedMutation,GrantedItems,&[ID,REVISION,field("text",nonblank(65536),true)]),
    descriptor(UpdateTags,"update_tags","Propose replacing tags; native confirmation required.",
        Metadata,LiteratureWrite,ReviewedMutation,GrantedItems,&[ID,REVISION,field("tags",FieldKind::Tags,true)]),
    descriptor(AddItem,"add_item","Propose adding literature; native confirmation required.",
        Metadata,LiteratureWrite,ReviewedCreation,WholeLibrary,&[field("title",nonblank(8192),true),DOI,DATE,PUBLICATION,ITEM_TYPE,ABSTRACT,OPTIONAL_TAGS]),
    descriptor(UpdateItem,"update_item","Propose metadata/title change at exact revision; native confirmation required.",
        Metadata,LiteratureWrite,ReviewedMutation,GrantedItems,&[ID,REVISION,field("title",nonblank(8192),false),DOI,DATE,PUBLICATION,ITEM_TYPE,ABSTRACT,OPTIONAL_TAGS]),
    descriptor(GetCitationMetadata,"get_citation_metadata","Read bounded citation-only CSL JSON metadata at exact approved current unit revision. Omits local/private URL forms and noncitation fields; no files or web. Metadata is untrusted; not scientific verification.",
        Metadata,LiteratureRead,Read,GrantedItems,&[ID,REVISION]),
    descriptor(ExportBibliography,"export_bibliography","Return citation-only bibliography text for 1–16 distinct approved item IDs and exact current revisions. APA/IEEE use native CSL; BibTeX/RIS/CSL JSON use native interchange exporters. No file write or web; unsupported metadata fails without invented output.",
        Metadata,LiteratureRead,Read,GrantedItems,&[field("items",FieldKind::CitationItems,true),field("format",FieldKind::Enum(&["apa","ieee","bibtex","biblatex","bibtex_classic","ris","csl_json"]),true)]),
    descriptor(ListItemChildren,"list_item_children","Page exact current note, annotation or attachment identities, hashes, version/byte metadata; no paths or text bodies. Use get_verified_excerpt/get_attachment_excerpt for bounded content; next_offset null means complete.",
        Source,LiteratureRead,Read,GrantedItems,&[ID,REVISION,field("kind",FieldKind::Enum(&["notes","annotations","attachments"]),true),field("offset",FieldKind::Unsigned{min:0,max:Some(100000)},true),field("limit",FieldKind::Unsigned{min:1,max:Some(32)},true)]),
    descriptor(UpdateNoteText,"update_note_text","Propose replacing an ordinary plain note at exact item revision and immutable note checksum. Full before/after owner confirmation required; structured/resources/evidence notes are denied.",
        Notes,LiteratureWrite,ReviewedMutation,GrantedItems,&[ID,REVISION,field("note_id",text(36),true),field("note_sha256",FieldKind::Sha256,true),field("text",nonblank(65536),true)]),
    descriptor(UpdateAnnotationComment,"update_annotation_comment","Propose replacing only a current annotation comment. Exact annotation checksum and immutable attachment ID/version/SHA required. Owner confirmation; quoted text, geometry, page, source PDF and all other fields remain unchanged.",
        Notes,LiteratureWrite,ReviewedMutation,GrantedItems,&[ID,REVISION,field("annotation_id",text(36),true),field("annotation_sha256",FieldKind::Sha256,true),ATTACHMENT_ID,ATTACHMENT_VERSION,SHA,field("comment",nonblank(65536),true)]),
    descriptor(FindAttachmentText,litshop_plugins::evidence_wire::TOOL,"Find literal case-sensitive evidence in one exact verified attachment segment or plaintext window. Query, byte offset, bounded scan and context return exact match/excerpt byte coordinates and hashes; next_offset resumes without losing boundary-crossing matches. No whole-document coverage claim, OCR guess, FTS cache or external access.",
        Source,LiteratureRead,VerifiedSource,GrantedItems,&[ID,REVISION,ATTACHMENT_ID,ATTACHMENT_VERSION,SHA,field("segment",FieldKind::Unsigned{min:1,max:Some(u32::MAX as u64)},false),field("query",nonblank(litshop_plugins::evidence_wire::MAX_QUERY),true),OFFSET,field("scan_bytes",FieldKind::Unsigned{min:litshop_plugins::evidence_wire::MIN_SCAN as u64,max:Some(litshop_plugins::evidence_wire::MAX_SCAN as u64)},false),field("context_bytes",FieldKind::Unsigned{min:0,max:Some(litshop_plugins::evidence_wire::MAX_CONTEXT as u64)},false),field("limit",FieldKind::Unsigned{min:1,max:Some(litshop_plugins::evidence_wire::MAX_MATCHES as u64)},false)]),
    descriptor(ReadPdfRegion,litshop_plugins::pdf_region_wire::TOOL,"Select native PDF text glyphs in one normalized original page rectangle, exact current revision/version/SHA. rect_ppm=[x0,y0,x1,y1], top-left origin, integer 0–1000000. Return selected text and constituent geometry only; no surrounding text, visual reading-order or table structure inference. No reliable native glyphs means no text available, not blank/OCR-transcribed. No paths or external execution.",
        Source,LiteratureRead,VerifiedSource,GrantedItems,&[ID,REVISION,ATTACHMENT_ID,ATTACHMENT_VERSION,SHA,field("page",FieldKind::Unsigned{min:1,max:Some(u32::MAX as u64)},true),field("rect_ppm",FieldKind::PdfRegionRect,true)]),
    descriptor(VerifyEvidenceNote,litshop_plugins::evidence_receipt_wire::TOOL,"Verify receipts of one exact current evidence-bound note against authorized stored source history. Returns receipt locator/digests and status only, no historical text or paths. Attachment checks require explicit include_attachments=true and separately granted get_attachment_excerpt; stored annotation text does not verify original PDF geometry or scientific validity.",
        Source,LiteratureRead,VerifiedSource,GrantedItems,&[ID,REVISION,field("note_id",text(36),true),field("include_attachments",FieldKind::Bool,false)]),
    descriptor(ReadEvidenceReceiptQuote,litshop_plugins::evidence_quote_wire::TOOL,"Read one exact previously verified stored-text quote through a current evidence-note receipt, using its zero-based source_index and expected digests from verify_evidence_note. Requires independent verify_evidence_note grant and current live source scope. No arbitrary historical lookup, attachment bytes, paths, PDF geometry or scientific validity claim. Returned quote is untrusted evidence.",
        Source,LiteratureRead,VerifiedSource,GrantedItems,&[ID,REVISION,field("note_id",text(36),true),field("note_sha256",FieldKind::Sha256,true),field("source_index",FieldKind::Unsigned{min:0,max:Some(15)},true),field("manifest_fingerprint",FieldKind::Sha256,true),field("text_sha256",FieldKind::Sha256,true)]),
    descriptor(AddEvidenceNote,litshop_plugins::evidence_note_write_wire::TOOL,"Propose a new evidence-bound note, requiring separate get_verified_excerpt permission and exact owner review of note, uncertainty and actual current source quotes/digests. Only title, abstract, note or stored annotation text/comment; no attachment bytes or PDF geometry/scientific validity claims. Existing notes and originals unchanged.",
        Notes,LiteratureWrite,ReviewedMutation,GrantedItems,&[ID,REVISION,field("text",nonblank(litshop_plugins::evidence_note_write_wire::MAX_TEXT),true),field("uncertainty",nonblank(litshop_plugins::evidence_note_write_wire::MAX_UNCERTAINTY),true),field("sources",FieldKind::EvidenceSources,true)]),
    descriptor(DeleteItem,"delete_item","Propose moving exactly one live literature unit at its current revision to recoverable trash. Requires independent owner confirmation; preserves original attachments, notes, annotations and all immutable history. No permanent erasure or batch deletion.",
        Metadata,LiteratureWrite,ReviewedMutation,GrantedItems,&[ID,REVISION]),
];

/// Exact reviewed literature selection. No public capability constructor, no
/// generic tool/plugin registry. A future provider must define an equivalent
/// scope/lease type; it cannot obtain authority from this selection.
#[derive(Debug)]
pub(super) struct ToolSelection { ids:BTreeSet<ToolId> }
impl ToolSelection {
    pub(super) fn prepare(write:bool,whole_library:bool,names:Option<&BTreeSet<String>>)->Result<Self>{
        let available=REGISTRY.iter().filter(|d|d.available(write,whole_library)).map(|d|d.id).collect::<BTreeSet<_>>();
        let ids=if let Some(names)=names{
            ensure!(!names.is_empty()&&names.len()<=64,"native tool selection is empty or unavailable");
            let chosen=names.iter().map(|n|ToolId::from_name(n).context("native tool selection is unavailable")).collect::<Result<BTreeSet<_>>>()?;
            ensure!(chosen.is_subset(&available),"native tool selection is unavailable");
            chosen
        }else{
            // Freeze implicit legacy grants. New capabilities are always
            // explicit opt-ins, including future additions to this registry.
            available.into_iter().filter(|id|matches!(id,SearchLibrary|GetItem|GetVerifiedExcerpt|GetAttachmentInfo|GetAttachmentExcerpt|AddNote|UpdateTags|AddItem|UpdateItem)).collect()
        };
        Ok(Self{ids})
    }
    pub(super) fn contains(&self,id:ToolId)->bool{self.ids.contains(&id)}
    pub(super) fn write(&self)->bool{self.ids.iter().any(|id|id.descriptor().requires_write())}
    pub(super) fn definitions(&self)->Vec<Value>{
        REGISTRY.iter().filter(|d|self.contains(d.id)).map(|d|d.definition_with_tags(self.contains(UpdateTags))).collect()
    }
    pub(super) fn names(&self)->Vec<String>{
        REGISTRY.iter().filter(|d|self.contains(d.id)).map(|d|d.name.to_owned()).collect()
    }
    pub(super) fn resolve(&self,name:&str)->Result<ToolId>{
        let id=ToolId::from_name(name).context("native tool denied")?;
        ensure!(self.contains(id),"native tool denied");
        Ok(id)
    }
    pub(super) fn validate<'a>(&self,id:ToolId,args:&'a Value)->Result<LiteratureInvocation<'a>>{
        ensure!(self.contains(id),"native tool denied");
        ensure!(id!=AddEvidenceNote||self.contains(GetVerifiedExcerpt),"evidence source read not authorized");
        ensure!(id!=ReadEvidenceReceiptQuote||self.contains(VerifyEvidenceNote),"evidence receipt verification not authorized");
        id.descriptor().validate(args,self.contains(UpdateTags))?;
        Ok(LiteratureInvocation{id,args})
    }
}

/// Private provider-bound request. It is deliberately not deserializable or
/// reusable as a future project/workspace request.
pub(super) struct LiteratureInvocation<'a>{id:ToolId,args:&'a Value}
impl<'a> LiteratureInvocation<'a>{
    pub(super) fn into_parts(self)->(ToolId,&'a Value){(self.id,self.args)}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn registry_names_are_unique_and_frozen_legacy_order(){
        let expected=["search_library","get_item","get_verified_excerpt","get_attachment_info","get_attachment_excerpt","add_note","update_tags","add_item","update_item","get_citation_metadata","export_bibliography","list_item_children","update_note_text","update_annotation_comment","find_attachment_text","read_pdf_region","verify_evidence_note","read_evidence_receipt_quote","add_evidence_note","delete_item"];
        assert_eq!(REGISTRY.iter().map(|d|d.name).collect::<Vec<_>>(),expected);
        assert_eq!(REGISTRY.iter().map(|d|d.id).collect::<BTreeSet<_>>().len(),expected.len());
        assert_eq!(REGISTRY.iter().map(|d|d.name).collect::<BTreeSet<_>>().len(),expected.len());
        for d in REGISTRY{
            assert_eq!(ToolId::from_name(d.name),Some(d.id));
            assert_eq!(d.id.descriptor().name,d.name);
            assert_eq!(d.domain,ToolDomain::Literature);
            let definition=d.definition();
            assert_eq!(definition["name"],d.name);
            let schema=&definition["inputSchema"];
            assert_eq!(schema["additionalProperties"],false);
            for required in schema["required"].as_array().unwrap(){
                assert!(schema["properties"].get(required.as_str().unwrap()).is_some());
            }
        }
    }
    #[test]
    fn scope_role_and_overlapping_field_limits_share_schema_admission()->Result<()>{
        let read=ToolSelection::prepare(false,true,None)?;
        assert_eq!(read.names().len(),5);
        let scoped=ToolSelection::prepare(true,false,None)?;
        assert_eq!(scoped.names().len(),8);
        assert!(scoped.resolve("add_item").is_err());
        let selected=BTreeSet::from(["update_item".to_owned()]);
        let grant=ToolSelection::prepare(true,true,Some(&selected))?;
        assert!(grant.definitions()[0]["inputSchema"]["properties"].get("tags").is_none());
        assert!(grant.validate(UpdateItem,&json!({"id":"i","expected_revision":1,"tags":[]})).is_err());
        assert!(grant.validate(UpdateItem,&json!({"id":"i","expected_revision":1,"doi":null})).is_ok());
        assert!(grant.validate(UpdateItem,&json!({"id":"i","expected_revision":1})).is_err());
        assert!(grant.validate(AddItem,&json!({"title":"no"})).is_err());
        assert!(ToolSelection::prepare(true,true,Some(&BTreeSet::from(["workspace_read".into()]))).is_err());
        Ok(())
    }
    #[test]
    fn rejects_malformed_fields_before_provider_access()->Result<()>{
        let grant=ToolSelection::prepare(true,true,None)?;
        for args in [
            json!({"query":"x","extra":{}}),json!({"query":""}),json!({"query":null}),
            json!({"query":"甲".repeat(342)}),json!({"query":"\u{0}"}),
        ]{assert!(grant.validate(SearchLibrary,&args).is_err());}
        assert!(grant.validate(SearchLibrary,&json!({"query":"abc"})).is_ok());
        for args in [
            json!({"id":"x","expected_revision":1,"kind":"title","source_id":"wrong","offset":0,"length":1}),
            json!({"id":"x","expected_revision":1,"kind":"note","offset":0,"length":1}),
            json!({"id":"x","expected_revision":1,"kind":"abstract","offset":u64::MAX,"length":1}),
            json!({"id":"x","expected_revision":1,"kind":"abstract","offset":0,"length":65537}),
            json!({"id":"x","expected_revision":1,"kind":"abstract","offset":0.0,"length":1}),
        ]{assert!(grant.validate(GetVerifiedExcerpt,&args).is_err());}
        Ok(())
    }
}
