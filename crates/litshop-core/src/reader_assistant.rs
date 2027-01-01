//! Reading-assistant records are a dedicated structured-note subtype in the
//! literature unit itself. The immutable document sidecar carries the complete
//! selected text and messages; manifests carry only a bounded descriptor.
//! No device-global conversation/cache DB is authoritative for this feature.
use super::*;

const SCALE:u32=1_000_000;
const MAX_RECTS:usize=256;
const MAX_SELECTION:usize=64*1024;
// The native publication renderer is independently bounded. Cap the recorded
// block ordinal and offsets as well, without confusing raw markup and visible
// selection sizes. The raw end must also be inside the exact source below.
const MAX_RENDERED_BLOCK_BYTES:u64=8*1024*1024;
const MAX_RENDERED_BLOCKS:u64=50_000;
const MAX_MESSAGE:usize=256*1024;
const MAX_TRANSCRIPT:usize=2*1024*1024;
const MAX_MESSAGES:usize=512;
const MAX_MODEL_TRANSITIONS:usize=32;
const MAX_RECORD_BYTES:usize=4*1024*1024;
const PROJECTION:&str="阅读助手记录";
const DOCUMENT_KEY:&str="reader_assistant";
const MAX_CONTEXT_PARAGRAPH:usize=8*1024;

/// Bounded local candidate bibliographic fields for host review. Never
/// serialize a manifest, attachment locator, metadata.extra, URLs from links,
/// or a filesystem identity. These are retained metadata, not verified claims.
#[derive(Clone,Serialize,PartialEq,Eq)]
pub struct ReaderDocumentMetadata{
    #[serde(skip_serializing_if="Option::is_none")] pub title:Option<String>,
    #[serde(skip_serializing_if="Vec::is_empty")] pub authors:Vec<String>,
    #[serde(skip_serializing_if="Option::is_none")] pub date:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] pub doi:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] pub abstract_text:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] pub section:Option<String>,
}
#[derive(Clone,Serialize,PartialEq,Eq)]
pub struct ReaderAdjacentContext{
    #[serde(skip_serializing_if="Option::is_none")] pub before:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] pub selected_paragraph:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] pub after:Option<String>,
}
#[derive(Clone,Serialize,PartialEq,Eq)]
pub struct ReaderDocumentContext{
    pub document:ReaderDocumentMetadata,
    pub context:ReaderAdjacentContext,
}
/// Bound complete local candidate fields without transforming their text.
/// Do not apply a second prose/path classifier here. This is an untrusted
/// local projection; the Research reader host must check every complete
/// field against its shared path and credential boundary before review/egress.
fn bounded_context_text(text:&str,max:usize)->Option<String>{
    if text.trim().is_empty()||text.len()>max||text.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')){return None}
    Some(text.to_owned())
}
impl ReaderDocumentMetadata{
    /// Pure bounded projection; does not authorize a source read or egress.
    pub fn from_manifest(manifest:&UnitManifest)->Self{
        let m=&manifest.metadata;
        let authors=if m.creators.len()<=16{
            m.creators.iter().map(|v|bounded_context_text(v,256)).collect::<Option<Vec<_>>>().unwrap_or_default()
        }else{vec![]};
        Self{title:bounded_context_text(&manifest.title,1024),authors,
            date:m.date.as_deref().and_then(|v|bounded_context_text(v,128)),
            doi:m.doi.as_deref().and_then(|v|bounded_context_text(v,512)),
            abstract_text:m.abstract_text.as_deref().and_then(|v|bounded_context_text(v,MAX_CONTEXT_PARAGRAPH)),section:None}
    }
}


#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderAssistantSource {
    pub unit_id:String,
    pub attachment_id:String,
    pub attachment_version:u64,
    pub delta_id:Option<String>,
    /// SHA-256 of the exact displayed original or selected delta.
    pub sha256:String,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderAssistantRect {
    /// Normalized page coordinates in millionths (0..=1,000,000).
    pub x:u32,pub y:u32,pub width:u32,pub height:u32,
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum ReaderAssistantAnchor {
    /// PDF page number is 1-based; normalized text-selection rectangles.
    Pdf{page:u32,rects:Vec<ReaderAssistantRect>},
    /// Stable rendered block ID; offsets are UTF-8 bytes within that block.
    Html{block_id:String,start:u64,end:u64},
    /// Legacy literal Markdown source range. Raw byte length must match quote.
    Markdown{start:u64,end:u64},
    /// The exact native rendered block in an unmodified Markdown attachment.
    /// The source span contains markup; the selected span contains only visible
    /// UTF-8 bytes. These ranges are deliberately NOT required to have equal
    /// lengths. Include both the ordinal and full rendered block digest so
    /// repeated phrases cannot be relocated to whichever match occurs first.
    MarkdownRendered{
        block_ordinal:u64,source_start:u64,source_end:u64,
        rendered_start:u64,rendered_end:u64,rendered_block_sha256:String,
    },
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum ReaderAssistantKind {Translation,Conversation}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderAssistantKey {
    pub source:ReaderAssistantSource,
    pub anchor:ReaderAssistantAnchor,
    pub selection_sha256:String,
    pub target_language:Option<String>,
    /// Opaque host-derived digest of actual provider/model configuration;
    /// never the executable path, credential, or complete model profile.
    pub model_key:String,
    pub kind:ReaderAssistantKind,
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum ReaderAssistantRole {User,Assistant}
#[derive(Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderAssistantMessage {
    pub role:ReaderAssistantRole,
    pub text:String,
    pub created_at_ms:u64,
}
impl std::fmt::Debug for ReaderAssistantMessage {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.debug_struct("ReaderAssistantMessage").field("role",&self.role)
            .field("text_bytes",&self.text.len()).field("created_at_ms",&self.created_at_ms).finish()
    }
}
/// Immutable provenance of an explicitly created new model/configuration
/// generation. These digests identify content, not a signature or an
/// execution approval. No provider ID, path, raw configuration or credential.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderModelTransition {
    previous_record_id:String,
    previous_revision:u64,
    previous_record_sha256:String,
    previous_model_key:String,
    destination_record_id:String,
    destination_base_model_key:String,
    destination_configuration_sha256:String,
    destination_model_key:String,
    retained_message_count:u32,
    retained_messages_sha256:String,
}
impl ReaderModelTransition {
    pub fn previous_record_id(&self)->&str{&self.previous_record_id}
    pub fn previous_revision(&self)->u64{self.previous_revision}
    pub fn previous_model_key(&self)->&str{&self.previous_model_key}
    pub fn destination_model_key(&self)->&str{&self.destination_model_key}
    pub fn destination_base_model_key(&self)->&str{&self.destination_base_model_key}
    pub fn destination_configuration_sha256(&self)->&str{&self.destination_configuration_sha256}
    pub fn retained_message_count(&self)->u32{self.retained_message_count}
}
#[derive(Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderAssistantRecord {
    pub id:String,
    pub revision:u64,
    pub key:ReaderAssistantKey,
    pub selected_text:String,
    pub messages:Vec<ReaderAssistantMessage>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    model_transitions:Vec<ReaderModelTransition>,
}
impl std::fmt::Debug for ReaderAssistantRecord {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.debug_struct("ReaderAssistantRecord").field("id",&self.id)
            .field("revision",&self.revision).field("message_count",&self.messages.len()).finish()
    }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderAssistantDescriptor {
    pub id:String,
    pub revision:u64,
    pub key:ReaderAssistantKey,
    pub selection_preview:String,
    pub created_at_ms:u64,
    pub updated_at_ms:u64,
    pub message_count:u32,
    #[serde(default,skip_serializing_if="zero_transition_count")]
    pub model_transition_count:u32,
}
fn zero_transition_count(value:&u32)->bool{*value==0}

fn digest(text:&str)->String{hex::encode(Sha256::digest(text.as_bytes()))}
fn encoded_digest<T:Serialize+?Sized>(value:&T)->Result<String>{
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}
/// Distinguish the actually accepted configuration from the existing
/// prelaunch/cache identity. Never derive an old identity from model names.
pub fn reader_transition_model_key(base:&str,accepted_configuration:&str)->Result<String>{
    ensure!(valid_digest(base)&&valid_digest(accepted_configuration),"Invalid reader transition identity");
    encoded_digest(&("litshop-reader-model-transition-v1",base,accepted_configuration))
}
fn valid_digest(value:&str)->bool{
    value.len()==64&&value.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))
}
fn valid_short_token(value:&str,max:usize)->bool{
    !value.is_empty()&&value.len()<=max&&value.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b':'))
}
fn check_text(value:&str,max:usize)->Result<()>{
    ensure!(!value.trim().is_empty()&&value.len()<=max&&!value.contains('\0'),"Invalid reading-assistant text length");
    // The runtime must first use its shared credential/result guard. This
    // defense-in-depth rejects obvious token shapes without scanning any
    // device credential files. It is not a detector for arbitrary secrets.
    ensure!(!value.contains("-----BEGIN PRIVATE KEY-----")&&!value.contains("-----BEGIN RSA PRIVATE KEY-----")
        &&!value.contains("-----BEGIN OPENSSH PRIVATE KEY-----"),"Reading-assistant content requires credential filtering");
    for prefix in ["sk-","sk_live_","ghp_","github_pat_","xoxb-","AIza","AKIA","Bearer "]{
        for (offset,_) in value.match_indices(prefix){
            let suffix=&value[offset+prefix.len()..];
            if suffix.bytes().take_while(|b|b.is_ascii_alphanumeric()||matches!(*b,b'_'|b'-')).take(20).count()>=20{
                bail!("Reading-assistant content requires credential filtering")
            }
        }
    }
    Ok(())
}
impl ReaderAssistantSource {
    pub fn validate(&self)->Result<()>{
        validate_id(&self.unit_id)?;validate_id(&self.attachment_id)?;
        if let Some(id)=&self.delta_id{validate_id(id)?}
        ensure!(self.attachment_version>0&&valid_digest(&self.sha256),"Invalid reader source identity");
        Ok(())
    }
}
impl ReaderAssistantAnchor {
    pub fn validate(&self)->Result<()>{
        match self{
            Self::Pdf{page,rects}=>{
                ensure!(*page>0&&!rects.is_empty()&&rects.len()<=MAX_RECTS,"Invalid PDF selection page or rectangle count");
                for r in rects{
                    ensure!(r.width>0&&r.height>0&&r.x.checked_add(r.width).is_some_and(|n|n<=SCALE)
                        &&r.y.checked_add(r.height).is_some_and(|n|n<=SCALE),"Invalid normalized PDF rectangle");
                }
            }
            Self::Html{block_id,start,end}=>{
                ensure!(valid_short_token(block_id,128)&&end.checked_sub(*start).is_some_and(|n|n>0&&n<=MAX_SELECTION as u64),"Invalid HTML selection anchor");
            }
            Self::Markdown{start,end}=>{
                ensure!(end.checked_sub(*start).is_some_and(|n|n>0&&n<=MAX_SELECTION as u64),"Invalid Markdown selection anchor");
            }
            Self::MarkdownRendered{block_ordinal,source_start,source_end,rendered_start,rendered_end,rendered_block_sha256}=>{
                ensure!(*block_ordinal<MAX_RENDERED_BLOCKS&&*source_end<=litshop_publication::MAX_MARKDOWN_SOURCE_BYTES as u64
                    &&source_end.checked_sub(*source_start).is_some_and(|n|n>0)
                    &&*rendered_end<=MAX_RENDERED_BLOCK_BYTES
                    &&rendered_end.checked_sub(*rendered_start).is_some_and(|n|n>0&&n<=MAX_SELECTION as u64)
                    &&valid_digest(rendered_block_sha256),
                    "Invalid rendered Markdown selection anchor");
            }
        }
        Ok(())
    }
}
impl ReaderAssistantKey{
    pub fn new(source:ReaderAssistantSource,anchor:ReaderAssistantAnchor,selected_text:&str,
        target_language:Option<String>,model_key:String,kind:ReaderAssistantKind)->Result<Self>{
        let key=Self{source,anchor,selection_sha256:digest(selected_text),target_language,model_key,kind};
        key.validate_selection(selected_text)?;Ok(key)
    }
    pub fn validate(&self)->Result<()>{
        self.source.validate()?;self.anchor.validate()?;
        ensure!(valid_digest(&self.selection_sha256)&&valid_digest(&self.model_key),"Invalid reader cache digest");
        if let Some(language)=&self.target_language{
            ensure!(!language.is_empty()&&language.len()<=63&&language.split('-').all(|p|!p.is_empty()&&p.len()<=8&&p.bytes().all(|b|b.is_ascii_alphanumeric())),
                "Invalid translation language tag");
        }
        ensure!(self.kind!=ReaderAssistantKind::Translation||self.target_language.is_some(),"Translation requires a language");
        Ok(())
    }
    pub fn validate_selection(&self,selected_text:&str)->Result<()>{
        self.validate()?;check_text(selected_text,MAX_SELECTION)?;
        ensure!(digest(selected_text)==self.selection_sha256,"Reader selection digest changed");
        match &self.anchor{
            ReaderAssistantAnchor::Html{start,end,..}|ReaderAssistantAnchor::Markdown{start,end}=>{
                ensure!(end-start==selected_text.len() as u64,"Selection and UTF-8 offsets differ");
            }
            ReaderAssistantAnchor::MarkdownRendered{rendered_start,rendered_end,..}=>{
                ensure!(rendered_end-rendered_start==selected_text.len() as u64,
                    "Selection and rendered UTF-8 offsets differ");
            }
            _=>{}
        }
        Ok(())
    }
    /// Verify against the actual current native renderer output. Never search
    /// for the quote or infer a nearest occurrence. Callers must first verify
    /// the source attachment/version/SHA and pass the exact parser-provided
    /// source span and unabridged concatenation of the block's visible runs.
    pub fn verify_markdown_rendered_block<'a>(&self,block_ordinal:u64,source_start:u64,source_end:u64,
        rendered_block:&'a str)->Result<&'a str>{
        self.validate()?;
        let ReaderAssistantAnchor::MarkdownRendered{
            block_ordinal:expected_index,source_start:expected_start,source_end:expected_end,
            rendered_start,rendered_end,rendered_block_sha256,
        }=&self.anchor else{bail!("Not a rendered Markdown anchor")};
        ensure!(block_ordinal==*expected_index&&source_start==*expected_start&&source_end==*expected_end,
            "Rendered Markdown source block changed");
        ensure!(rendered_block.len() as u64<=MAX_RENDERED_BLOCK_BYTES&&digest(rendered_block)==*rendered_block_sha256,
            "Rendered Markdown block digest changed");
        let from=usize::try_from(*rendered_start)?;
        let to=usize::try_from(*rendered_end)?;
        let selection=rendered_block.get(from..to).context("Invalid rendered Markdown UTF-8 selection boundaries")?;
        self.validate_selection(selection)?;
        Ok(selection)
    }
}
impl ReaderAssistantRecord {
    pub fn new(key:ReaderAssistantKey,selected_text:String,messages:Vec<ReaderAssistantMessage>)->Result<Self>{
        let record=Self{id:Uuid::new_v4().to_string(),revision:1,key,selected_text,messages,model_transitions:vec![]};
        record.validate()?;Ok(record)
    }
    pub fn model_transitions(&self)->&[ReaderModelTransition]{&self.model_transitions}
    /// Create a new generation after a real completed pair. This is a data
    /// candidate only, not approval, provider execution, or a library write.
    /// The sole writer below compares the exact active predecessor again.
    pub fn successor_for_model_transition(&self,destination_id:String,mut destination_base:ReaderAssistantKey,
        accepted_configuration_sha256:String,new_pair:Vec<ReaderAssistantMessage>)->Result<Self>{
        self.validate()?;
        ensure!(self.key.kind==ReaderAssistantKind::Conversation&&self.model_transitions.len()<MAX_MODEL_TRANSITIONS
            &&self.messages.len()<=MAX_MESSAGES-2&&complete_pairs(&self.messages)&&new_pair.len()==2&&complete_pairs(&new_pair),
            "Only complete bounded reading conversations can change configuration");
        let base=destination_base.model_key.clone();
        let mut expected=self.key.clone();expected.model_key=base.clone();
        ensure!(destination_base==expected&&destination_id!=self.id,"Reader transition source or selection changed");
        destination_base.model_key=reader_transition_model_key(&base,&accepted_configuration_sha256)?;
        ensure!(destination_base.model_key!=self.key.model_key,"Reader configuration identity unchanged; append to the existing generation");
        let mut transitions=self.model_transitions.clone();
        transitions.push(ReaderModelTransition{
            previous_record_id:self.id.clone(),previous_revision:self.revision,previous_record_sha256:encoded_digest(self)?,
            previous_model_key:self.key.model_key.clone(),destination_record_id:destination_id.clone(),
            destination_base_model_key:base,destination_configuration_sha256:accepted_configuration_sha256,
            destination_model_key:destination_base.model_key.clone(),retained_message_count:self.messages.len() as u32,
            retained_messages_sha256:encoded_digest(&self.messages)?,
        });
        let mut messages=self.messages.clone();messages.extend(new_pair);
        let record=Self{id:destination_id,revision:1,key:destination_base,selected_text:self.selected_text.clone(),
            messages,model_transitions:transitions};
        record.validate()?;Ok(record)
    }
    fn transition_predecessor(&self,index:usize)->Result<Self>{
        let step=self.model_transitions.get(index).context("Unknown reader transition generation")?;
        let mut key=self.key.clone();key.model_key=step.previous_model_key.clone();
        let messages=self.messages.get(..step.retained_message_count as usize).context("Reader transition prefix missing")?.to_vec();
        Ok(Self{id:step.previous_record_id.clone(),revision:step.previous_revision,key,selected_text:self.selected_text.clone(),
            messages,model_transitions:self.model_transitions[..index].to_vec()})
    }
    fn validate_model_transitions(&self)->Result<()>{
        if self.model_transitions.is_empty(){return Ok(())}
        ensure!(self.key.kind==ReaderAssistantKind::Conversation&&self.model_transitions.len()<=MAX_MODEL_TRANSITIONS&&complete_pairs(&self.messages),
            "Invalid reader model transition chain");
        let mut seen=BTreeSet::new();let mut retained=0usize;
        for (index,step) in self.model_transitions.iter().enumerate(){
            validate_id(&step.previous_record_id)?;validate_id(&step.destination_record_id)?;
            let count=step.retained_message_count as usize;
            ensure!(seen.insert(step.previous_record_id.as_str())&&step.previous_record_id!=step.destination_record_id
                &&step.previous_revision>0&&count>=retained+2&&count%2==0&&count<=self.messages.len()-2
                &&valid_digest(&step.previous_record_sha256)&&valid_digest(&step.previous_model_key)
                &&valid_digest(&step.retained_messages_sha256)&&step.previous_model_key!=step.destination_model_key
                &&step.destination_model_key==reader_transition_model_key(&step.destination_base_model_key,&step.destination_configuration_sha256)?,
                "Invalid reader model transition proof");
            if index>0{
                let prior=&self.model_transitions[index-1];
                ensure!(prior.destination_record_id==step.previous_record_id&&prior.destination_model_key==step.previous_model_key,
                    "Reader transition lineage is disconnected");
            }
            let predecessor=self.transition_predecessor(index)?;
            ensure!(encoded_digest(&predecessor.messages)?==step.retained_messages_sha256
                &&encoded_digest(&predecessor)?==step.previous_record_sha256,"Retained reader transition prefix changed");
            retained=count;
        }
        let last=self.model_transitions.last().unwrap();
        ensure!(last.destination_record_id==self.id&&last.destination_model_key==self.key.model_key&&!seen.contains(self.id.as_str()),
            "Reader transition is not bound to this generation");
        Ok(())
    }
    pub fn validate(&self)->Result<()>{
        validate_id(&self.id)?;ensure!(self.revision>0,"Invalid reading-assistant revision");
        self.key.validate_selection(&self.selected_text)?;
        ensure!(!self.messages.is_empty()&&self.messages.len()<=MAX_MESSAGES,"Reading-assistant message count exceeded");
        let mut bytes=0usize;let mut previous=0u64;
        for message in &self.messages{
            check_text(&message.text,MAX_MESSAGE)?;
            ensure!(message.created_at_ms>0&&message.created_at_ms>=previous,"Invalid reading-assistant message time");
            previous=message.created_at_ms;
            bytes=bytes.checked_add(message.text.len()).context("Reading-assistant size overflow")?;
        }
        ensure!(bytes<=MAX_TRANSCRIPT,"Reading-assistant transcript limit exceeded");
        if self.key.kind==ReaderAssistantKind::Translation{
            ensure!(self.messages.len()==1&&self.messages[0].role==ReaderAssistantRole::Assistant,"Translation requires exactly one completed result");
        }
        self.validate_model_transitions()?;
        Ok(())
    }
    pub fn append_messages(&mut self,messages:Vec<ReaderAssistantMessage>)->Result<()>{
        ensure!(self.key.kind==ReaderAssistantKind::Conversation&&!messages.is_empty(),"Only a conversation accepts appended messages");
        let mut next=self.clone();
        next.revision=next.revision.checked_add(1).context("Record revision overflow")?;
        next.messages.extend(messages);
        next.validate()?;
        *self=next;Ok(())
    }
    pub fn descriptor(&self)->Result<ReaderAssistantDescriptor>{
        self.validate()?;
        Ok(ReaderAssistantDescriptor{id:self.id.clone(),revision:self.revision,key:self.key.clone(),
            selection_preview:self.selected_text.trim().chars().take(128).collect(),created_at_ms:self.messages[0].created_at_ms,
            updated_at_ms:self.messages.last().unwrap().created_at_ms,message_count:self.messages.len() as u32,
            model_transition_count:self.model_transitions.len() as u32})
    }
}
fn complete_pairs(messages:&[ReaderAssistantMessage])->bool{
    !messages.is_empty()&&messages.len()%2==0&&messages.chunks_exact(2).all(|pair|
        pair[0].role==ReaderAssistantRole::User&&pair[1].role==ReaderAssistantRole::Assistant)
}
impl ReaderAssistantDescriptor {
    fn validate(&self)->Result<()>{
        validate_id(&self.id)?;self.key.validate()?;
        ensure!(self.revision>0&&self.created_at_ms>0&&self.updated_at_ms>=self.created_at_ms
            &&self.message_count>0&&self.message_count as usize<=MAX_MESSAGES&&self.selection_preview.chars().count()<=128,
            "Invalid reading-assistant descriptor");
        ensure!(self.model_transition_count as usize<=MAX_MODEL_TRANSITIONS
            &&(self.model_transition_count==0||self.key.kind==ReaderAssistantKind::Conversation
                &&self.message_count>=2*(self.model_transition_count+1)),"Invalid reader transition descriptor");
        check_text(&self.selection_preview,512)?;
        Ok(())
    }
}
/// Source identity is exact, independent of a later unrelated unit revision.
fn source_attachment<'a>(manifest:&'a UnitManifest,source:&ReaderAssistantSource)->Option<&'a Attachment>{
    if manifest.deleted||manifest.id!=source.unit_id{return None}
    let a=manifest.attachments.iter().find(|a|a.id==source.attachment_id&&a.version==source.attachment_version)?;
    let matched=if let Some(delta_id)=&source.delta_id{
        manifest.deltas.iter().any(|d|d.id==*delta_id&&d.attachment_id==a.id&&d.attachment_version==a.version&&d.sha256==source.sha256)
    }else{a.sha256==source.sha256};
    matched.then_some(a)
}
fn check_current_source(manifest:&UnitManifest,key:&ReaderAssistantKey)->Result<()>{
    let a=source_attachment(manifest,&key.source).context("Reading source version has changed")?;
    let suffix=Path::new(&a.file_name).extension().and_then(|e|e.to_str()).unwrap_or("").to_ascii_lowercase();
    let supported=match &key.anchor{
        ReaderAssistantAnchor::Pdf{..}=>a.media_type=="application/pdf"||suffix=="pdf",
        ReaderAssistantAnchor::Html{..}=>a.media_type=="text/html"||matches!(suffix.as_str(),"html"|"htm"),
        ReaderAssistantAnchor::Markdown{..}|ReaderAssistantAnchor::MarkdownRendered{..}=>matches!(a.media_type.as_str(),"text/markdown"|"text/x-markdown")||matches!(suffix.as_str(),"md"|"markdown"),
    };
    ensure!(supported,"Reading anchor does not match the attachment type");
    if let ReaderAssistantAnchor::MarkdownRendered{source_end,..}=&key.anchor{
        let source_size=if let Some(delta)=&key.source.delta_id{
            manifest.deltas.iter().find(|d|d.id==*delta).context("Reading source delta missing")?.size
        }else{a.size};
        ensure!(*source_end<=source_size&&source_size<=litshop_publication::MAX_MARKDOWN_SOURCE_BYTES as u64,
            "Rendered Markdown source span exceeds exact attachment or reader budget");
    }
    Ok(())
}
/// For the new rendered Markdown form, independently parse the bounded exact
/// attachment bytes before committing or serving a cache entry. This does not
/// read referenced images/links or rely on untrusted UI-supplied source spans.
/// Legacy literal anchors are unchanged; PDF/HTML still use their dedicated
/// viewer selection proof, not a different text extractor.
fn load_rendered_source(unit:&Path,manifest:&UnitManifest,key:&ReaderAssistantKey,selected:Option<&str>)->Result<litshop_publication::MarkdownPublication>{
    let ReaderAssistantAnchor::MarkdownRendered{block_ordinal,..}=&key.anchor else{bail!("Rendered Markdown source required")};
    check_current_source(manifest,key)?;
    let attachment=source_attachment(manifest,&key.source).context("Rendered Markdown source changed")?;
    let (relative,size)=if let Some(delta_id)=&key.source.delta_id{
        let delta=manifest.deltas.iter().find(|d|d.id==*delta_id).context("Rendered Markdown delta missing")?;
        (delta.relative_path.as_str(),delta.size)
    }else{(attachment.relative_path.as_str(),attachment.size)};
    let bytes=read_unit_bytes(unit,relative,litshop_publication::MAX_MARKDOWN_SOURCE_BYTES as u64)?;
    ensure!(bytes.len() as u64==size&&hex::encode(Sha256::digest(&bytes))==key.source.sha256,
        "Rendered Markdown source bytes changed");
    // The native layout parser resolves relative locators without reading
    // their resources. A neutral base cannot change the visible run text.
    let publication=litshop_publication::parse_markdown_layout(&bytes,"document.md")?;
    ensure!(publication.source_sha256==key.source.sha256&&publication.source_bytes==bytes.len(),
        "Rendered Markdown source digest changed");
    let index=usize::try_from(*block_ordinal)?;
    let range=publication.source_range(index).context("Rendered Markdown source span unavailable")?;
    let block=publication.layout.blocks.get(index).context("Rendered Markdown block unavailable")?;
    let visible=block.runs.iter().map(|run|run.text.as_str()).collect::<String>();
    let exact=key.verify_markdown_rendered_block(*block_ordinal,range.start as u64,range.end as u64,&visible)?;
    if let Some(selected)=selected{ensure!(selected==exact,"Rendered Markdown selected bytes differ");}
    Ok(publication)
}
fn verify_rendered_source(unit:&Path,manifest:&UnitManifest,key:&ReaderAssistantKey,selected:Option<&str>)->Result<()>{
    if matches!(&key.anchor,ReaderAssistantAnchor::MarkdownRendered{..}){load_rendered_source(unit,manifest,key,selected)?;}
    Ok(())
}
fn markdown_document_context(manifest:&UnitManifest,publication:&litshop_publication::MarkdownPublication,index:usize)->Result<ReaderDocumentContext>{
    use litshop_publication::LayoutKind;
    let blocks=&publication.layout.blocks;
    let selected=blocks.get(index).context("Reader block unavailable")?;
    let heading=blocks[..=index].iter().rev().find(|b|matches!(&b.kind,LayoutKind::Heading{..}));
    let complete=|b:&litshop_publication::LayoutBlock|->Option<String>{
        let text=b.runs.iter().map(|run|run.text.as_str()).collect::<String>();
        bounded_context_text(&text,MAX_CONTEXT_PARAGRAPH)
    };
    // Only immediate paragraph neighbors, never skip a table/code/heading
    // across section boundaries or infer a chapter from a repeated phrase.
    let paragraph=|b:&litshop_publication::LayoutBlock|{
        if matches!(&b.kind,LayoutKind::Paragraph){complete(b)}else{None}
    };
    let mut document=ReaderDocumentMetadata::from_manifest(manifest);
    document.section=heading.and_then(|block|complete(block));
    let context=ReaderAdjacentContext{
        before:if matches!(&selected.kind,LayoutKind::Heading{..}){None}else{index.checked_sub(1).and_then(|i|blocks.get(i)).and_then(paragraph)},
        selected_paragraph:paragraph(selected),
        after:blocks.get(index+1).and_then(paragraph),
    };
    Ok(ReaderDocumentContext{document,context})
}
pub(crate) fn validate_note_manifest(note:&Note)->Result<()>{
    if let Some(desc)=&note.reader_assistant{
        desc.validate()?;
        ensure!(desc.id==note.id&&note.document.is_some()&&note.text==PROJECTION&&note.resources.is_empty()&&note.evidence.is_none(),
            "Invalid reading-assistant note projection");
        ensure!(note.document.as_ref().unwrap().size<=MAX_RECORD_BYTES as u64,"Reading-assistant record exceeds limit");
    }
    Ok(())
}
pub(crate) fn verify_document_value(document:&serde_json::Value,note:&Note)->Result<()>{
    let Some(desc)=&note.reader_assistant else{
        ensure!(document.get(DOCUMENT_KEY).is_none(),"Reading-assistant document lacks its descriptor");return Ok(())
    };
    ensure!(document.as_object().is_some_and(|object|object.len()==6)&&document["title"].as_str()==Some(PROJECTION),
        "Unexpected reading-assistant document fields");
    let record:ReaderAssistantRecord=serde_json::from_value(document.get(DOCUMENT_KEY).context("Missing reading-assistant record")?.clone())?;
    ensure!(&record.descriptor()?==desc&&document["revision"].as_u64()==Some(record.revision)
        &&document["note_id"].as_str()==Some(record.id.as_str())
        &&document["blocks"].as_array().is_some_and(|blocks|blocks.is_empty()),
        "Reading-assistant record and descriptor differ");
    Ok(())
}
fn read_record(unit:&Path,note:&Note)->Result<ReaderAssistantRecord>{
    let desc=note.reader_assistant.as_ref().context("Not a reading-assistant record")?;
    let doc=note.document.as_ref().context("Missing reading-assistant document")?;
    ensure!(doc.size<=MAX_RECORD_BYTES as u64&&hash_unit_file(unit,&doc.relative_path)?==*doc,"Reading-assistant document checksum mismatch");
    let value:serde_json::Value=read_unit_json(unit,&doc.relative_path)?;
    verify_document_value(&value,note)?;
    let record=serde_json::from_value::<ReaderAssistantRecord>(value[DOCUMENT_KEY].clone())?;
    ensure!(record.revision==desc.revision,"Reading-assistant revision differs");
    Ok(record)
}
fn write_record(unit:&Path,record:&ReaderAssistantRecord,old:Option<&Note>,guard:&dyn Fn()->bool)->Result<Note>{
    ensure!(guard(),"Reading-assistant write revoked");
    let desc=record.descriptor()?;
    let document=serde_json::json!({"format_version":1,"note_id":record.id,"revision":record.revision,
        "title":PROJECTION,"blocks":[],"reader_assistant":record});
    let bytes=serde_json::to_vec(&document)?;
    ensure!(bytes.len()<=MAX_RECORD_BYTES,"Reading-assistant document exceeds limit");
    let doc=store_bytes(unit,&format!("notes/{}-reader-{}.json",record.id,Uuid::new_v4()),&bytes)?;
    let projection=if let Some(old)=old{
        StoredFile{relative_path:old.relative_path.clone(),sha256:old.sha256.clone(),size:old.size}
    }else{
        match store_bytes(unit,&format!("notes/{}-reader.md",Uuid::new_v4()),PROJECTION.as_bytes()){
            Ok(stored)=>stored,Err(error)=>{
                discard_uncommitted_generated_record(unit,&doc.relative_path)?;
                return Err(error)
            }
        }
    };
    if !guard(){
        discard_uncommitted_generated_record(unit,&doc.relative_path)?;
        if old.is_none(){discard_uncommitted_generated_record(unit,&projection.relative_path)?;}
        bail!("Reading-assistant write revoked")
    }
    let note=Note{id:record.id.clone(),text:PROJECTION.into(),relative_path:projection.relative_path,
        sha256:projection.sha256,size:projection.size,document:Some(doc),resources:vec![],evidence:None,reader_assistant:Some(desc)};
    validate_note_manifest(&note)?;Ok(note)
}
fn list_records(manifest:&UnitManifest,source:&ReaderAssistantSource)->Result<Vec<ReaderAssistantDescriptor>>{
    source.validate()?;
    if source_attachment(manifest,source).is_none(){return Ok(vec![])}
    let mut result=manifest.notes.iter().filter_map(|note|note.reader_assistant.as_ref())
        .filter(|descriptor|descriptor.key.source==*source).cloned().collect::<Vec<_>>();
    result.sort_by(|a,b|b.updated_at_ms.cmp(&a.updated_at_ms).then_with(||a.id.cmp(&b.id)));
    Ok(result)
}
fn find_cached(manifest:&UnitManifest,unit:&Path,key:&ReaderAssistantKey)->Result<Option<ReaderAssistantRecord>>{
    key.validate()?;
    if key.kind!=ReaderAssistantKind::Translation||check_current_source(manifest,key).is_err(){return Ok(None)}
    let note=manifest.notes.iter().filter(|note|note.reader_assistant.as_ref().is_some_and(|d|d.key==*key))
        .max_by(|a,b| a.reader_assistant.as_ref().unwrap().updated_at_ms.cmp(&b.reader_assistant.as_ref().unwrap().updated_at_ms).then_with(||a.id.cmp(&b.id)));
    let Some(note)=note else{return Ok(None)};
    let record=read_record(unit,note)?;
    verify_rendered_source(unit,manifest,key,Some(&record.selected_text))?;
    Ok(Some(record))
}
fn find_record(manifest:&UnitManifest,unit:&Path,record_id:&str)->Result<ReaderAssistantRecord>{
    validate_id(record_id)?;
    ensure!(!manifest.deleted,"Literature unit deleted");
    let note=manifest.notes.iter().find(|note|note.id==record_id).context("Reading-assistant record not found")?;
    read_record(unit,note)
}
/// Bounded exact physical original proof, reused by retained history and
/// the new generation writer. The manifest alone is not proof of live bytes.
fn verify_conversation_source(unit:&Path,manifest:&UnitManifest,key:&ReaderAssistantKey,selected:&str)->Result<()>{
    const MAX_SOURCE:u64=64*1024*1024;
    check_current_source(manifest,key)?;
    let source=&key.source;
    let attachment=source_attachment(manifest,source).context("Reading source changed")?;
    let (relative,size)=if let Some(delta_id)=&source.delta_id{
        let delta=manifest.deltas.iter().find(|d|d.id==*delta_id).context("Reading source delta missing")?;(delta.relative_path.as_str(),delta.size)
    }else{(attachment.relative_path.as_str(),attachment.size)};
    ensure!(size<=MAX_SOURCE,"Reading history source exceeds 64 MiB continuation proof budget");
    let bytes=read_unit_bytes(unit,relative,MAX_SOURCE)?;
    ensure!(bytes.len() as u64==size&&hex::encode(Sha256::digest(&bytes))==source.sha256,"Reading source bytes changed");
    drop(bytes);verify_rendered_source(unit,manifest,key,Some(selected))?;
    Ok(())
}
impl LibraryReader {
    /// Read actual current rendered Markdown context from the same exact
    /// attachment/delta proof as the saved selection. No linked resource is
    /// loaded and no other attachment is read. Non-rendered anchors do not
    /// acquire fabricated surroundings.
    pub fn reader_markdown_document_context(&self,key:&ReaderAssistantKey,selected:&str)->Result<ReaderDocumentContext>{
        key.validate_selection(selected)?;
        let ReaderAssistantAnchor::MarkdownRendered{block_ordinal,..}=&key.anchor else{bail!("Verified rendered Markdown anchor required")};
        let manifest=self.load(&key.source.unit_id)?;
        let publication=load_rendered_source(&self.root().join("units").join(&key.source.unit_id),&manifest,key,Some(selected))?;
        let context=markdown_document_context(&manifest,&publication,usize::try_from(*block_ordinal)?)?;
        let current=self.load(&key.source.unit_id)?;
        check_current_source(&current,key)?;
        ensure!(ReaderDocumentMetadata::from_manifest(&current)==ReaderDocumentMetadata::from_manifest(&manifest),
            "Reader document metadata changed during proof");
        Ok(context)
    }
    pub fn list_reader_assistant(&self,source:&ReaderAssistantSource)->Result<Vec<ReaderAssistantDescriptor>>{
        list_records(&self.load(&source.unit_id)?,source)
    }
    pub fn load_reader_assistant(&self,unit_id:&str,record_id:&str)->Result<ReaderAssistantRecord>{
        let m=self.load(unit_id)?;
        find_record(&m,&self.root().join("units").join(unit_id),record_id)
    }
    pub fn cached_reader_translation(&self,key:&ReaderAssistantKey)->Result<Option<ReaderAssistantRecord>>{
        let m=self.load(&key.source.unit_id)?;
        find_cached(&m,&self.root().join("units").join(&key.source.unit_id),key)
    }
    /// Exact read for an explicit owner continuation, never an automatic
    /// history replay. Older retained versions remain viewable, but only the
    /// current record/source and bounded actual bytes may leave the device.
    pub fn load_current_reader_conversation(&self,source:&ReaderAssistantSource,id:&str,revision:u64)->Result<ReaderAssistantRecord>{
        let manifest=self.load(&source.unit_id)?;let unit=self.root().join("units").join(&source.unit_id);
        let record=find_record(&manifest,&unit,id)?;
        ensure!(record.revision==revision&&record.key.kind==ReaderAssistantKind::Conversation&&record.key.source==*source,"Reading conversation changed or is not continuable");
        verify_conversation_source(&unit,&manifest,&record.key,&record.selected_text)?;
        let current=self.load(&source.unit_id)?;
        ensure!(source_attachment(&current,source).is_some()&&current.notes.iter().find(|n|n.id==id)==manifest.notes.iter().find(|n|n.id==id),"Reading conversation changed during proof");
        Ok(record)
    }
}
impl Library {
    pub fn list_reader_assistant(&self,source:&ReaderAssistantSource)->Result<Vec<ReaderAssistantDescriptor>>{
        list_records(&self.load(&source.unit_id)?,source)
    }
    pub fn load_reader_assistant(&self,unit_id:&str,record_id:&str)->Result<ReaderAssistantRecord>{
        let m=self.load(unit_id)?;find_record(&m,&self.unit_path(unit_id)?,record_id)
    }
    pub fn cached_reader_translation(&self,key:&ReaderAssistantKey)->Result<Option<ReaderAssistantRecord>>{
        let m=self.load(&key.source.unit_id)?;find_cached(&m,&self.unit_path(&key.source.unit_id)?,key)
    }
    /// The writer owns the exact unit revision and verifies the current source
    /// again at commit. Existing messages and selected text cannot be edited.
    pub fn save_reader_assistant(&mut self,record:&ReaderAssistantRecord,expected_revision:Option<u64>,guard:&dyn Fn()->bool)->Result<()>{
        record.validate()?;
        ensure!(guard(),"Reading-assistant write revoked");
        let unit_id=&record.key.source.unit_id;
        let mut m=self.load_live_for_edit(unit_id)?;
        check_current_source(&m,&record.key)?;
        let unit=self.unit_path(unit_id)?;
        verify_rendered_source(&unit,&m,&record.key,Some(&record.selected_text))?;
        let at=m.notes.iter().position(|note|note.id==record.id);
        match (at,expected_revision){
            (None,None)=>{
                ensure!(record.revision==1,"New reading-assistant record must start at revision 1");
                if let Some(last)=record.model_transitions.last(){
                    ensure!(record.messages.len()==last.retained_message_count as usize+2,"A new reader generation must contain exactly its first completed pair");
                    let predecessor=find_record(&m,&unit,&last.previous_record_id)?;
                    ensure!(predecessor==record.transition_predecessor(record.model_transitions.len()-1)?,
                        "Reader transition predecessor changed; reopen and review the current dialogue");
                    verify_conversation_source(&unit,&m,&record.key,&record.selected_text)?;
                }
                m.notes.push(write_record(&unit,record,None,guard)?);
            }
            (Some(index),Some(expected))=>{
                let old=read_record(&unit,&m.notes[index])?;
                ensure!(old.revision==expected&&record.revision==expected.checked_add(1).context("Record revision overflow")?
                    &&record.key==old.key&&record.selected_text==old.selected_text
                    &&record.model_transitions==old.model_transitions
                    &&record.key.kind==ReaderAssistantKind::Conversation
                    &&record.messages.len()>old.messages.len()&&record.messages.starts_with(&old.messages),
                    "Stale or rewritten reading-assistant conversation");
                if !record.model_transitions.is_empty(){
                    verify_conversation_source(&unit,&m,&record.key,&record.selected_text)?;
                }
                m.notes[index]=write_record(&unit,record,Some(&m.notes[index]),guard)?;
            }
            _=>bail!("Stale reading-assistant write"),
        }
        if !guard(){
            let note=m.notes.iter().find(|note|note.id==record.id).context("Missing staged reading-assistant record")?;
            discard_uncommitted_generated_record(&unit,&note.document.as_ref().unwrap().relative_path)?;
            if at.is_none(){discard_uncommitted_generated_record(&unit,&note.relative_path)?;}
            bail!("Reading-assistant write revoked before commit")
        }
        self.commit(m)
    }
    /// Removes only the active record. Its immutable historical sidecar and
    /// previous unit revision remain available to normal .lit audit/restore.
    pub fn remove_reader_assistant(&mut self,unit_id:&str,record_id:&str,expected_revision:u64,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(guard(),"Reading-assistant removal revoked");
        let mut m=self.load_live_for_edit(unit_id)?;
        let at=m.notes.iter().position(|note|note.id==record_id).context("Reading-assistant record not found")?;
        ensure!(m.notes[at].reader_assistant.as_ref().is_some_and(|r|r.revision==expected_revision),"Stale or non-reader record");
        ensure!(guard(),"Reading-assistant removal revoked");
        m.notes.remove(at);self.commit(m)
    }
    pub fn load_reader_assistant_at(&self,unit_id:&str,record_id:&str,unit_revision:u64)->Result<ReaderAssistantRecord>{
        let m=self.load_revision(unit_id,unit_revision)?;
        find_record(&m,&self.unit_path(unit_id)?,record_id)
    }
}
/// Semantic conflict resolution chooses a whole record; if its note revision
/// advances, keep the typed body and descriptor tied to that exact revision.
pub(crate) fn update_merged_revision(note:&mut Note,document:&mut serde_json::Value,revision:u64)->Result<()>{
    if let Some(desc)=&mut note.reader_assistant{
        desc.revision=revision;
        document[DOCUMENT_KEY]["revision"]=serde_json::json!(revision);
    }
    Ok(())
}
/// In a user-requested duplicate-unit merge, IDs are remapped to the newly
/// copied equivalent source. Missing historical sources must not be silently
/// rebound to unrelated bytes.
pub(crate) fn check_merge_sources(manifest:&UnitManifest)->Result<()>{
    for note in &manifest.notes{
        if let Some(desc)=&note.reader_assistant{
            ensure!(desc.model_transition_count==0,"Reader model lineage must be preserved; duplicate-unit remap is not implemented for transitioned records");
            check_current_source(manifest,&desc.key).context("Reader record has a detached historical source; cannot merge this unit without preserving its original history")?;
        }
    }
    Ok(())
}
pub(crate) fn remap_for_duplicate_merge(src:&Path,unit:&Path,note:&Note,target:&UnitManifest,
    attachment_map:&BTreeMap<String,String>,delta_map:&BTreeMap<String,String>)->Result<Note>{
    let mut record=read_record(src,note)?;
    ensure!(record.model_transitions.is_empty(),"Reader model lineage cannot be remapped");
    record.id=Uuid::new_v4().to_string();record.revision=1;
    record.key.source.unit_id=target.id.clone();
    record.key.source.attachment_id=attachment_map.get(&record.key.source.attachment_id).context("Reader source attachment not copied")?.clone();
    if let Some(delta)=&mut record.key.source.delta_id{
        *delta=delta_map.get(delta).context("Reader source delta not copied")?.clone();
    }
    check_current_source(target,&record.key)?;
    verify_rendered_source(unit,target,&record.key,Some(&record.selected_text))?;
    write_record(unit,&record,None,&||true)
}

#[cfg(test)]
mod tests{
    use super::*;
    fn msg(role:ReaderAssistantRole,text:&str,time:u64)->ReaderAssistantMessage{
        ReaderAssistantMessage{role,text:text.into(),created_at_ms:time}
    }
    fn fixture(root:&Path)->Result<(Library,ReaderAssistantSource,String)>{
        let mut lib=Library::open(root.join("library"))?;
        let id=lib.create("Reader assistant fixture")?;
        let path=root.join("source.md");
        let text="研究原文 mixed UTF-8";
        fs::write(&path,text)?;
        lib.add_attachment(&id,&path)?;
        let manifest=lib.load(&id)?;
        let a=&manifest.attachments[0];
        let source=ReaderAssistantSource{unit_id:id,attachment_id:a.id.clone(),attachment_version:a.version,delta_id:None,sha256:a.sha256.clone()};
        Ok((lib,source,text.into()))
    }
    fn key(source:&ReaderAssistantSource,text:&str,kind:ReaderAssistantKind,model:&str)->Result<ReaderAssistantKey>{
        ReaderAssistantKey::new(source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:text.len() as u64},text,
            Some("en-US".into()),digest(model),kind)
    }
    #[test]
    fn reader_model_transition_exact_predecessor_append_reopen_and_archive()->Result<()>{
        let td=tempfile::tempdir()?;let (mut lib,source,text)=fixture(td.path())?;
        let initial=ReaderAssistantRecord::new(key(&source,&text,ReaderAssistantKind::Conversation,"profile revision 1")?,text.clone(),
            vec![msg(ReaderAssistantRole::User,"Question one",10),msg(ReaderAssistantRole::Assistant,"Answer one",20)])?;
        assert!(!serde_json::to_string(&initial)?.contains("model_transitions"));
        assert!(!serde_json::to_string(&initial.descriptor()?)?.contains("model_transition_count"));
        lib.save_reader_assistant(&initial,None,&||true)?;
        let base=key(&source,&text,ReaderAssistantKind::Conversation,"profile revision 2")?;
        let id=Uuid::new_v4().to_string();let fingerprint=digest("actual configuration 2");
        let successor=initial.successor_for_model_transition(id.clone(),base.clone(),fingerprint.clone(),
            vec![msg(ReaderAssistantRole::User,"Question two",30),msg(ReaderAssistantRole::Assistant,"Answer two",40)])?;
        assert_eq!(successor.id,id);assert_eq!(successor.revision,1);
        assert_eq!(successor.key.model_key,reader_transition_model_key(&base.model_key,&fingerprint)?);
        assert_ne!(successor.key,initial.key);assert_eq!(&successor.messages[..2],initial.messages.as_slice());
        assert_eq!(successor.model_transitions()[0].previous_record_id(),initial.id.as_str());
        let mut forged=successor.clone();forged.messages[0].text="Altered earlier question".into();
        assert!(lib.save_reader_assistant(&forged,None,&||true).is_err());
        let mut forged=successor.clone();forged.id=Uuid::new_v4().to_string();
        assert!(lib.save_reader_assistant(&forged,None,&||true).is_err());
        assert!(lib.save_reader_assistant(&successor,None,&||false).is_err());
        lib.save_reader_assistant(&successor,None,&||true)?;
        assert!(lib.save_reader_assistant(&successor,None,&||true).is_err());
        assert_eq!(lib.load_reader_assistant(&source.unit_id,&initial.id)?,initial);
        let mut appended=successor.clone();
        appended.append_messages(vec![msg(ReaderAssistantRole::User,"Question three",50),msg(ReaderAssistantRole::Assistant,"Answer three",60)])?;
        lib.save_reader_assistant(&appended,Some(1),&||true)?;
        assert_eq!(appended.model_transitions(),successor.model_transitions());
        let next_base=key(&source,&text,ReaderAssistantKind::Conversation,"profile revision 3")?;
        let third=appended.successor_for_model_transition(Uuid::new_v4().to_string(),next_base,digest("actual configuration 3"),
            vec![msg(ReaderAssistantRole::User,"Question four",70),msg(ReaderAssistantRole::Assistant,"Answer four",80)])?;
        lib.save_reader_assistant(&third,None,&||true)?;
        assert_eq!(third.model_transitions().len(),2);
        assert_eq!(third.descriptor()?.model_transition_count,2);
        lib.verify_unit(&source.unit_id)?;
        let archive=td.path().join("lineage.lit");lib.export_lit(&source.unit_id,&archive)?;
        let mut restored=Library::open(td.path().join("restored"))?;
        assert_eq!(restored.import_lit(&archive)?,source.unit_id);
        restored.verify_unit(&source.unit_id)?;
        for record in [&initial,&appended,&third]{
            assert_eq!(&restored.load_reader_assistant(&source.unit_id,&record.id)?,record);
        }
        let reader=LibraryReader::open(restored.root())?;
        assert_eq!(reader.load_current_reader_conversation(&source,&third.id,third.revision)?,third);
        Ok(())
    }
    #[test]
    fn reader_model_transition_refuses_changed_live_predecessor_and_selection()->Result<()>{
        let td=tempfile::tempdir()?;let (mut lib,source,text)=fixture(td.path())?;
        let original=ReaderAssistantRecord::new(key(&source,&text,ReaderAssistantKind::Conversation,"profile old")?,text.clone(),
            vec![msg(ReaderAssistantRole::User,"Question",10),msg(ReaderAssistantRole::Assistant,"Answer",20)])?;
        lib.save_reader_assistant(&original,None,&||true)?;
        let mut destination=key(&source,&text,ReaderAssistantKind::Conversation,"profile new")?;
        let pair=vec![msg(ReaderAssistantRole::User,"New question",30),msg(ReaderAssistantRole::Assistant,"New answer",40)];
        destination.anchor=ReaderAssistantAnchor::Markdown{start:1,end:1+text.len() as u64};
        assert!(original.successor_for_model_transition(Uuid::new_v4().to_string(),destination,digest("config"),pair.clone()).is_err());
        let proposed=original.successor_for_model_transition(Uuid::new_v4().to_string(),
            key(&source,&text,ReaderAssistantKind::Conversation,"profile new")?,digest("config"),pair.clone())?;
        let mut changed=original.clone();changed.append_messages(pair)?;
        lib.save_reader_assistant(&changed,Some(1),&||true)?;
        let before=lib.load(&source.unit_id)?;
        assert!(lib.save_reader_assistant(&proposed,None,&||true).is_err());
        assert_eq!(lib.load(&source.unit_id)?.revision,before.revision);
        assert_eq!(lib.load_reader_assistant(&source.unit_id,&original.id)?,changed);
        assert!(lib.load_reader_assistant(&source.unit_id,&proposed.id).is_err());
        Ok(())
    }
    #[test]
    fn translation_exact_cache_export_import_and_delete_history()->Result<()>{
        let td=tempfile::tempdir()?;
        let (mut lib,source,text)=fixture(td.path())?;
        let key=key(&source,&text,ReaderAssistantKind::Translation,"host provider model revision 1")?;
        let record=ReaderAssistantRecord::new(key.clone(),text.clone(),vec![msg(ReaderAssistantRole::Assistant,"Translated output",123)])?;
        let before=lib.load(&source.unit_id)?;
        lib.save_reader_assistant(&record,None,&||true)?;
        let after=lib.load(&source.unit_id)?;
        assert_eq!(after.attachments,before.attachments);
        assert_eq!(after.annotations,before.annotations);
        assert_eq!(after.notes[0].reader_assistant,Some(record.descriptor()?));
        assert!(!serde_json::to_string(&after)?.contains("Translated output"));
        lib.verify_unit(&source.unit_id)?;
        let reader=LibraryReader::open(lib.root())?;
        assert_eq!(reader.cached_reader_translation(&key)?,Some(record.clone()));
        assert_eq!(reader.list_reader_assistant(&source)?,vec![record.descriptor()?]);
        let mut stale=key.clone();stale.model_key=digest("host provider model revision 2");
        assert_eq!(reader.cached_reader_translation(&stale)?,None);
        stale=key.clone();stale.target_language=Some("fr".into());assert_eq!(reader.cached_reader_translation(&stale)?,None);
        stale=key.clone();stale.source.attachment_version+=1;assert_eq!(reader.cached_reader_translation(&stale)?,None);
        stale=key.clone();stale.source.sha256=digest("different source");assert_eq!(reader.cached_reader_translation(&stale)?,None);
        stale=key.clone();stale.selection_sha256=digest("different selection");assert_eq!(reader.cached_reader_translation(&stale)?,None);
        let file=td.path().join("unit.lit");
        lib.export_lit(&source.unit_id,&file)?;
        let mut restored=Library::open(td.path().join("restored-library"))?;
        assert_eq!(restored.import_lit(&file)?,source.unit_id);
        restored.verify_unit(&source.unit_id)?;
        assert_eq!(restored.cached_reader_translation(&key)?,Some(record.clone()));
        assert!(restored.remove_note(&source.unit_id,&record.id).is_err());
        assert!(restored.remove_reader_assistant(&source.unit_id,&record.id,2,&||true).is_err());
        assert!(restored.remove_reader_assistant(&source.unit_id,&record.id,1,&||false).is_err());
        restored.remove_reader_assistant(&source.unit_id,&record.id,1,&||true)?;
        assert!(restored.cached_reader_translation(&key)?.is_none());
        assert_eq!(restored.load_reader_assistant_at(&source.unit_id,&record.id,after.revision)?,record);
        assert_eq!(restored.load(&source.unit_id)?.attachments,before.attachments);
        restored.verify_unit(&source.unit_id)?;
        Ok(())
    }
    #[test]
    fn conversation_append_conflict_revocation_and_source_changes()->Result<()>{
        let td=tempfile::tempdir()?;
        let (mut lib,source,text)=fixture(td.path())?;
        let key=key(&source,&text,ReaderAssistantKind::Conversation,"host model")?;
        let original=ReaderAssistantRecord::new(key,text,vec![msg(ReaderAssistantRole::User,"What is the conclusion?",10),
            msg(ReaderAssistantRole::Assistant,"First answer",20)])?;
        lib.save_reader_assistant(&original,None,&||true)?;
        let mut next=original.clone();
        next.append_messages(vec![msg(ReaderAssistantRole::User,"Why?",30),msg(ReaderAssistantRole::Assistant,"Second answer",40)])?;
        let mut forged=next.clone();forged.messages[0].text="Changed history".into();
        assert!(lib.save_reader_assistant(&forged,Some(1),&||true).is_err());
        assert!(lib.save_reader_assistant(&next,Some(1),&||false).is_err());
        lib.save_reader_assistant(&next,Some(1),&||true)?;
        assert!(lib.save_reader_assistant(&next,Some(1),&||true).is_err());
        assert_eq!(lib.load_reader_assistant(&source.unit_id,&next.id)?,next);
        lib.verify_unit(&source.unit_id)?;
        let mut later=next.clone();later.append_messages(vec![msg(ReaderAssistantRole::User,"More",50)])?;
        lib.remove_attachment(&source.unit_id,&source.attachment_id,true)?;
        assert!(lib.save_reader_assistant(&later,Some(2),&||true).is_err());
        assert!(lib.list_reader_assistant(&source)?.is_empty());
        // Detached conversation remains in its literature history, not reused
        // as a cache against a different attachment.
        assert_eq!(lib.load_reader_assistant(&source.unit_id,&next.id)?,next);
        lib.verify_unit(&source.unit_id)?;
        Ok(())
    }
    #[test]
    fn anchor_and_document_identity_and_secret_validation()->Result<()>{
        let td=tempfile::tempdir()?;
        let (mut lib,source,text)=fixture(td.path())?;
        for anchor in [
            ReaderAssistantAnchor::Pdf{page:0,rects:vec![ReaderAssistantRect{x:0,y:0,width:10,height:10}]},
            ReaderAssistantAnchor::Pdf{page:1,rects:vec![ReaderAssistantRect{x:SCALE,y:0,width:10,height:10}]},
            ReaderAssistantAnchor::Html{block_id:"../invalid".into(),start:0,end:1},
            ReaderAssistantAnchor::Markdown{start:0,end:1},
        ]{
            assert!(ReaderAssistantKey::new(source.clone(),anchor,&text,Some("en".into()),digest("model"),ReaderAssistantKind::Translation).is_err());
        }
        let key=key(&source,&text,ReaderAssistantKind::Translation,"model")?;
        let raw=format!("sk-{}","A".repeat(30));
        assert!(ReaderAssistantRecord::new(key.clone(),text.clone(),vec![msg(ReaderAssistantRole::Assistant,&raw,100)]).is_err());
        let record=ReaderAssistantRecord::new(key,text,vec![msg(ReaderAssistantRole::Assistant,"Safe translation",100)])?;
        lib.save_reader_assistant(&record,None,&||true)?;
        let m=lib.load(&source.unit_id)?;
        let note=&m.notes[0];
        let mut document:serde_json::Value=read_unit_json(&lib.unit_path(&source.unit_id)?,&note.document.as_ref().unwrap().relative_path)?;
        document[DOCUMENT_KEY]["selected_text"]="Changed".into();
        assert!(verify_document_value(&document,note).is_err());
        Ok(())
    }
    #[test]
    fn reader_context_exact_rendered_markdown_neighbors_and_metadata()->Result<()>{
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        let meta=Metadata{creators:vec!["Ada Example".into()],date:Some("2024".into()),doi:Some("https://doi.org/10.1234/fixture".into()),
            abstract_text:Some("Actual abstract of retained document".into()),..Metadata::default()};
        let id=lib.create_with_metadata("Observed paper",meta.clone())?;
        let raw="# Earlier\n\nUnrelated previous section.\n\n# Methods\n\nImmediate preceding paragraph.\n\nWe measured **42 units**.\n\nImmediate following paragraph.\n\n# Later\n\nUnrelated next section.\n";
        let path=td.path().join("source.md");fs::write(&path,raw)?;lib.add_attachment(&id,&path)?;
        let manifest=lib.load(&id)?;let attachment=&manifest.attachments[0];
        let source=ReaderAssistantSource{unit_id:id.clone(),attachment_id:attachment.id.clone(),attachment_version:attachment.version,delta_id:None,sha256:attachment.sha256.clone()};
        let parsed=litshop_publication::parse_markdown_layout(raw.as_bytes(),"source.md")?;
        let visible=|i:usize|parsed.layout.blocks[i].runs.iter().map(|run|run.text.as_str()).collect::<String>();
        let selected="42 units";let (index,block)=parsed.layout.blocks.iter().enumerate().map(|(i,_)|(i,visible(i))).find(|(_,v)|v=="We measured 42 units.").unwrap();
        let start=block.find(selected).unwrap();let range=parsed.source_range(index).unwrap();
        let key=ReaderAssistantKey::new(source.clone(),ReaderAssistantAnchor::MarkdownRendered{block_ordinal:index as u64,
           source_start:range.start as u64,source_end:range.end as u64,rendered_start:start as u64,rendered_end:(start+selected.len()) as u64,rendered_block_sha256:digest(&block)},
           selected,Some("zh-CN".into()),digest("context fixture"),ReaderAssistantKind::Translation)?;
        let reader=LibraryReader::open(lib.root())?;let ctx=reader.reader_markdown_document_context(&key,selected)?;
        assert_eq!(ctx.document.section.as_deref(),Some("Methods"));assert_eq!(ctx.document.title.as_deref(),Some("Observed paper"));
        assert_eq!(ctx.document.authors,vec!["Ada Example"]);assert_eq!(ctx.document.date.as_deref(),Some("2024"));
        assert_eq!(ctx.document.doi.as_deref(),Some("https://doi.org/10.1234/fixture"));assert_eq!(ctx.document.abstract_text,meta.abstract_text);
        assert_eq!(ctx.context.before.as_deref(),Some("Immediate preceding paragraph."));
        assert_eq!(ctx.context.selected_paragraph.as_deref(),Some("We measured 42 units."));
        assert_eq!(ctx.context.after.as_deref(),Some("Immediate following paragraph."));
        let json=serde_json::to_string(&ctx)?;assert!(!json.contains("Unrelated")&&!json.contains(&source.unit_id)&&!json.contains(&source.sha256));
        assert!(reader.reader_markdown_document_context(&key,"incorrect").is_err());
        let mut forged=key.clone();if let ReaderAssistantAnchor::MarkdownRendered{source_start,..}=&mut forged.anchor{*source_start+=1;}
        assert!(reader.reader_markdown_document_context(&forged,selected).is_err());
        let changed=Metadata{abstract_text:Some("Private file /home/example/internal.txt".into()),..meta};
        lib.set_metadata(&id,changed)?;
        let changed=reader.reader_markdown_document_context(&key,selected)?;
        // Core returns the exact local candidate. The Research disclosure
        // boundary must reject this complete field before digest or egress.
        assert_eq!(changed.document.abstract_text.as_deref(),Some("Private file /home/example/internal.txt"));assert!(ctx!=changed);
        assert_eq!(bounded_context_text("Unicode and \\alpha, DOI 10.1234/fixture",128).as_deref(),Some("Unicode and \\alpha, DOI 10.1234/fixture"));
        assert!(bounded_context_text(&"x".repeat(MAX_CONTEXT_PARAGRAPH+1),MAX_CONTEXT_PARAGRAPH).is_none());
        Ok(())
    }
    #[test]
    fn actual_rendered_markdown_styles_emoji_duplicate_boundaries_and_cache_roundtrip()->Result<()>{
        let td=tempfile::tempdir()?;
        let mut lib=Library::open(td.path().join("library"))?;
        let id=lib.create("Rendered Markdown fixture")?;
        let raw="中**译**文🙂 重复 和 重复\n\n重复\n";
        let path=td.path().join("source.md");
        fs::write(&path,raw)?;
        lib.add_attachment(&id,&path)?;
        let manifest=lib.load(&id)?;
        let attachment=&manifest.attachments[0];
        let source=ReaderAssistantSource{unit_id:id,attachment_id:attachment.id.clone(),attachment_version:attachment.version,
            delta_id:None,sha256:attachment.sha256.clone()};
        let parsed=litshop_publication::parse_markdown_layout(raw.as_bytes(),"source.md")?;
        assert_eq!(parsed.source_sha256,source.sha256);
        let visible=parsed.layout.blocks[0].runs.iter().map(|run|run.text.as_str()).collect::<String>();
        assert_eq!(visible,"中译文🙂 重复 和 重复");
        let raw_range=parsed.source_range(0).unwrap();
        assert!(raw[raw_range.clone()].contains("**译**"));
        assert_ne!(raw_range.len(),visible.len());
        let make=|index:usize,from:usize,to:usize,selected:&str|->Result<ReaderAssistantKey>{
            let block=parsed.layout.blocks[index].runs.iter().map(|run|run.text.as_str()).collect::<String>();
            let range=parsed.source_range(index).unwrap();
            ReaderAssistantKey::new(source.clone(),ReaderAssistantAnchor::MarkdownRendered{
                block_ordinal:index as u64,source_start:range.start as u64,source_end:range.end as u64,
                rendered_start:from as u64,rendered_end:to as u64,rendered_block_sha256:digest(&block),
            },selected,Some("en-US".into()),digest("model"),ReaderAssistantKind::Translation)
        };
        let styled="中译文🙂";
        let styled_key=make(0,0,styled.len(),styled)?;
        assert_eq!(styled_key.verify_markdown_rendered_block(0,raw_range.start as u64,raw_range.end as u64,&visible)?,styled);
        let style_record=ReaderAssistantRecord::new(styled_key.clone(),styled.into(),vec![msg(ReaderAssistantRole::Assistant,"styled translation",1)])?;
        lib.save_reader_assistant(&style_record,None,&||true)?;
        assert_eq!(lib.cached_reader_translation(&styled_key)?,Some(style_record.clone()));

        // The legacy literal variant remains strict: raw Markdown source
        // offsets containing delimiters cannot be passed as visible offsets.
        assert!(ReaderAssistantKey::new(source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:"中**译**文🙂".len() as u64},
            styled,Some("en-US".into()),digest("model"),ReaderAssistantKind::Translation).is_err());

        let first=visible.find("重复").unwrap();
        let second=visible.rfind("重复").unwrap();
        assert!(second>first);
        let first_key=make(0,first,first+"重复".len(),"重复")?;
        let second_key=make(0,second,second+"重复".len(),"重复")?;
        let other_block_key=make(1,0,"重复".len(),"重复")?;
        assert_ne!(first_key,second_key);
        assert_ne!(other_block_key,second_key);
        assert_eq!(first_key.selection_sha256,second_key.selection_sha256);
        let record=ReaderAssistantRecord::new(second_key.clone(),"重复".into(),vec![msg(ReaderAssistantRole::Assistant,"second exact occurrence",2)])?;
        lib.save_reader_assistant(&record,None,&||true)?;
        assert!(lib.cached_reader_translation(&first_key)?.is_none());
        assert!(lib.cached_reader_translation(&other_block_key)?.is_none());
        assert_eq!(lib.cached_reader_translation(&second_key)?,Some(record.clone()));
        assert!(second_key.verify_markdown_rendered_block(1,raw_range.start as u64,raw_range.end as u64,&visible).is_err());

        // Same quote/digest but a forged raw source range is not accepted.
        let mut forged=record.clone();
        forged.id=Uuid::new_v4().to_string();
        if let ReaderAssistantAnchor::MarkdownRendered{source_start,..}=&mut forged.key.anchor{*source_start+=1;}
        assert!(lib.save_reader_assistant(&forged,None,&||true).is_err());
        // Same visible range but forged block hash is not accepted.
        if let ReaderAssistantAnchor::MarkdownRendered{source_start,rendered_block_sha256,..}=&mut forged.key.anchor{
            *source_start=raw_range.start as u64;*rendered_block_sha256=digest("other visible text");
        }
        assert!(lib.save_reader_assistant(&forged,None,&||true).is_err());
        // UTF-8 boundary failure cannot relocate a duplicate or cut an emoji.
        let emoji=visible.find('🙂').unwrap();
        let mut invalid=styled_key.clone();
        if let ReaderAssistantAnchor::MarkdownRendered{rendered_start,rendered_end,..}=&mut invalid.anchor{
            *rendered_start=(emoji+1) as u64;*rendered_end=(emoji+4) as u64;
        }
        assert!(invalid.verify_markdown_rendered_block(0,raw_range.start as u64,raw_range.end as u64,&visible).is_err());
        let mut stale=second_key.clone();stale.source.attachment_version+=1;
        assert!(lib.cached_reader_translation(&stale)?.is_none());
        stale=second_key.clone();stale.source.sha256=digest("different Markdown source");
        assert!(lib.cached_reader_translation(&stale)?.is_none());

        let packed=td.path().join("rendered.lit");lib.export_lit(&source.unit_id,&packed)?;
        let mut restored=Library::open(td.path().join("restored"))?;
        restored.import_lit(&packed)?;restored.verify_unit(&source.unit_id)?;
        assert_eq!(restored.cached_reader_translation(&second_key)?,Some(record));
        assert_eq!(restored.cached_reader_translation(&styled_key)?,Some(style_record));
        assert_eq!(restored.load(&source.unit_id)?.attachments,manifest.attachments);
        Ok(())
    }

}
