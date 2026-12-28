//! Native-confirmed, one-shot MCP write plans. The sealed request can only be
//! applied through the application's existing Rust Core writer.
use super::*;
use litshop_core::{Library, Metadata};
use std::sync::Weak;
#[path="staged_transport.rs"]
pub(crate) mod staged_transport;
pub use staged_transport::WRITE_STAGED_ATTACHMENTS;
mod metadata_batch;
pub use metadata_batch::{BatchAction,BatchReview,BatchReviewEntry,BatchTagChange,WRITE_BATCH_METADATA};
pub const WRITE_EVIDENCE_NOTES: &str = "item:write:evidence_notes";
pub const WRITE_NOTES: &str = "item:write:notes";
pub const WRITE_METADATA: &str = "item:write:metadata";
pub const WRITE_CREATE: &str = "item:write:create";
pub const WRITE_TRASH: &str = "item:write:trash";
pub const WRITE_ATTACHMENTS: &str = "item:write:attachments";
const MAX_MCP_ATTACHMENT_BYTES:usize=512*1024;
pub(crate) const WRITE_SCOPES: &[&str] = &[WRITE_NOTES, WRITE_EVIDENCE_NOTES, WRITE_METADATA, WRITE_CREATE, WRITE_TRASH, WRITE_ATTACHMENTS, WRITE_STAGED_ATTACHMENTS, WRITE_BATCH_METADATA];
const WRITE_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING_WRITES: usize = 4;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum MutationPlan {
    AddNote {
        unit_id: String,
        title: String,
        expected_revision: u64,
        text: String,
    },
    AddEvidenceNote { unit_id:String,title:String,expected_revision:u64,target_manifest_fingerprint:String,text:String,uncertainty:String,receipts:Vec<litshop_core::AgentSourceSnapshot> },
    UpdateTags {
        unit_id: String,
        title: String,
        expected_revision: u64,
        before: Vec<String>,
        after: Vec<String>,
    },
    UpdateItem {
        unit_id: String,
        title: String,
        expected_revision: u64,
        changes: Vec<FieldChange>,
    },
    AddAttachment {
        unit_id:String, title:String, reviewed_current_revision:u64, ingest:litshop_core::AttachmentIngestPlan,
    },
    // Stage metadata only: no local paths or raw attachment bytes in the
    // public native preview. The private permit seals the exact stage.
    AddStagedAttachment {
        unit_id:String, title:String, reviewed_current_revision:u64,
        stage_id:String, client_operation_id:String, media_type:String, category:String,
        ingest:litshop_core::AttachmentIngestPlan,
    },
    MetadataBatch { review:BatchReview },
    TrashItem {
        unit_id: String,
        title: String,
        expected_revision: u64,
        attachment_count: usize,
        note_count: usize,
        annotation_count: usize,
    },
    AddItem {
        title: String,
        item_type: Option<String>,
        doi: Option<String>,
        date: Option<String>,
        url: Option<String>,
        creators: Vec<String>,
        tags: Vec<String>,
    },
}
#[derive(Debug, Clone, Serialize)]
pub struct FieldChange {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}
impl MutationPlan {
    fn unit(&self) -> Option<(&str, u64)> {
        match self {
            Self::AddNote {
                unit_id,
                expected_revision,
                ..
            }
            | Self::AddEvidenceNote {unit_id,expected_revision,..}
            | Self::UpdateTags {
                unit_id,
                expected_revision,
                ..
            }
            | Self::TrashItem { unit_id, expected_revision, .. }
            | Self::UpdateItem {
                unit_id,
                expected_revision,
                ..
            } => Some((unit_id, *expected_revision)),
            Self::AddItem { .. } | Self::MetadataBatch{..} => None,
            Self::AddAttachment{unit_id,reviewed_current_revision,..}|Self::AddStagedAttachment{unit_id,reviewed_current_revision,..}=>Some((unit_id,*reviewed_current_revision)),
        }
    }
    fn scope(&self) -> &'static str {
        match self {
            Self::AddNote { .. } => WRITE_NOTES,
            Self::AddEvidenceNote { .. } => WRITE_EVIDENCE_NOTES,
            Self::UpdateTags { .. } | Self::UpdateItem { .. } => WRITE_METADATA,
            Self::AddItem { .. } => WRITE_CREATE,
            Self::TrashItem { .. } => WRITE_TRASH,
            Self::AddAttachment{..}=>WRITE_ATTACHMENTS,
            Self::AddStagedAttachment{..}=>WRITE_STAGED_ATTACHMENTS,
            Self::MetadataBatch{..}=>WRITE_BATCH_METADATA,
        }
    }
    fn tool(&self) -> &'static str {
        match self {
            Self::AddNote { .. } => "add_note",
            Self::AddEvidenceNote { .. } => "add_evidence_note",
            Self::UpdateTags { .. } => "update_tags",
            Self::UpdateItem { .. } => "update_item",
            Self::AddItem { .. } => "add_item",
            Self::TrashItem { .. } => "trash_item",
            Self::AddAttachment{..}=>"add_attachment",
            Self::AddStagedAttachment{..}=>"attachment_stage_commit",
            Self::MetadataBatch{review}=>review.action.tool(),
        }
    }
}
pub(crate) fn tool_scope(tool: &str) -> Option<&'static str> {
    match tool {
        "add_note" => Some(WRITE_NOTES),
        "add_evidence_note" => Some(WRITE_EVIDENCE_NOTES),
        "update_tags" | "update_item" => Some(WRITE_METADATA),
        "add_item" => Some(WRITE_CREATE),
        "trash_item" => Some(WRITE_TRASH),
        "add_attachment"=>Some(WRITE_ATTACHMENTS),
        n if staged_transport::is_tool(n)=>Some(WRITE_STAGED_ATTACHMENTS),
        t if metadata_batch::is_tool(t)=>Some(WRITE_BATCH_METADATA),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MutationResult {
    pub unit_id: String,
    pub revision: u64,
    pub operation: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub attachment:Option<litshop_core::AttachmentIngestResult>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub batch:Option<litshop_core::MetadataEditBatchStatus>,
    request_id: String,
}
/// Public preview plus sealed short-lived grant. The native application can
/// call apply only after it presents this exact plan and receives confirmation.
/// HTTP callers cannot construct or execute the permit themselves.
pub struct MutationRequest {
    pub request_id: String,
    pub client_id: String,
    pub client_name: String,
    pub scope: String,
    pub plan: MutationPlan,
    pub expires_in: u64,
    permit: MutationPermit,
}
impl std::fmt::Debug for MutationRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MutationRequest")
            .field("request_id", &self.request_id)
            .field("client_id", &self.client_id)
            .field("scope", &self.scope)
            .field("plan", &self.plan)
            .field("expires_in", &self.expires_in)
            .finish_non_exhaustive()
    }
}
struct MutationPermit {
    state: Weak<ServerState>,
    token_hash: [u8; 32],
    grant_id: String,
    expires: Instant,
    consumed: AtomicBool,
    sealed_plan: MutationPlan,
    sealed_id: String,
    attachment_bytes: Option<Vec<u8>>,
    stage: Option<staged_transport::SealedStage>,
    batch: Option<metadata_batch::SealedBatch>,
}
impl MutationRequest {
    /// Invoke through the sole existing native Library writer, only on explicit
    /// user confirmation. Reject modified previews, stale items, revoked/expired
    /// grants, wrong libraries, and repeated apply attempts.
    pub fn apply(&self, library: &mut Library) -> Result<MutationResult> {
        if self.permit.consumed.swap(true, Ordering::AcqRel) {
            bail!("mutation permit already consumed")
        }
        if Instant::now() >= self.permit.expires {
            bail!("mutation approval expired")
        }
        // Public preview fields are UI data, never authoritative.
        if serde_json::to_value(&self.plan)? != serde_json::to_value(&self.permit.sealed_plan)?
            || self.request_id != self.permit.sealed_id
        {
            bail!("mutation preview altered")
        }
        let state = self.permit.state.upgrade().context("MCP service stopped")?;
        if library.root() != state.root {
            bail!("mutation targets a different library")
        }
        if let Some(batch)=self.permit.batch.as_ref(){
            return metadata_batch::apply(&state,self,library,batch);
        }
        let mut auth = state
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("authorization lock failed"))?;
        auth.prune();
        if state.stopping.load(Ordering::Acquire)
            || !auth.verify_library()
            || Instant::now() >= self.permit.expires
        {
            bail!("mutation authorization unavailable")
        }
        let grant = auth
            .tokens
            .get(&self.permit.token_hash)
            .filter(|g| g.grant_id == self.permit.grant_id && g.resource == state.resource)
            .cloned()
            .context("mutation grant revoked or expired")?;
        if self.client_id!=grant.client_id || self.scope!=grant.cap.scope()
            || auth.clients.get(&grant.client_id).is_none_or(|c|c.name!=self.client_name) {
            bail!("mutation review identity altered or unavailable");
        }
        let plan = &self.permit.sealed_plan;
        if !grant.cap.writes.contains(plan.scope()) {
            bail!("mutation scope not authorized")
        }
        if matches!(plan, MutationPlan::TrashItem{..}) && !grant.cap.library { bail!("trash requires whole-library scope"); }
        if let Some((id, revision)) = plan.unit() {
            let manifest = library.load(id)?;
            if !grant.cap.permits_live(library.root(),&manifest) || manifest.revision != revision {
                bail!("item scope or revision changed after preview")
            }
        } else if !grant.cap.library {
            bail!("creation requires whole-library scope")
        }
        // Persist approval audit before committing; grant lock serializes revoke
        // against this small Core transaction. No arbitrary I/O is delegated.
        auth.audit(
            &grant.client_id,
            plan.tool(),
            "native_approved",
            &grant.cap.scope(),
        )?;
        let result = if let Some(stage)=self.permit.stage.as_ref(){
            staged_transport::apply(library,plan,&self.permit.sealed_id,stage,&grant)
        }else{apply_plan(library,plan,&self.permit.sealed_id,self.permit.attachment_bytes.as_deref(),&grant.cap)};
        let outcome = if result.is_ok() {
            "committed"
        } else {
            "failed"
        };
        // If audit completion fails after commit, do NOT pretend the write did
        // not happen. Faulted service denies further calls; result remains true.
        let _ = auth.audit(&grant.client_id, plan.tool(), outcome, &grant.cap.scope());
        result
    }
}
fn apply_plan(lib: &mut Library, plan: &MutationPlan, request_id: &str,attachment_bytes:Option<&[u8]>,cap:&Capability) -> Result<MutationResult> {
    let mut warnings = Vec::new();
    let mut confirmed_revision=None;
    let mut attachment=None;
    let (id, operation) = match plan {
        MutationPlan::MetadataBatch{..}=>bail!("batch requires its sealed batch permit"),
        MutationPlan::AddNote { unit_id, text, .. } => {
            lib.add_note(unit_id, text)?;
            (unit_id.clone(), "add_note")
        }
        MutationPlan::AddEvidenceNote{unit_id,expected_revision,target_manifest_fingerprint,text,uncertainty,receipts,..}=>{
            let live=cap.live_collection_keys(lib.root());
            lib.add_reviewed_evidence_note(unit_id,*expected_revision,target_manifest_fingerprint,text,receipts,uncertainty,
                (!cap.library).then_some(&cap.approved_ids),(!cap.library).then_some(&live),cap.attachment_read)?;
            (unit_id.clone(),"add_evidence_note")
        }
        MutationPlan::UpdateTags {
            unit_id,
            expected_revision,
            after,
            ..
        } => {
            let mut m = lib.load(unit_id)?;
            m.metadata.tags = after.clone();
            lib.set_item_fields(unit_id, *expected_revision, None, m.metadata)?;
            (unit_id.clone(), "update_tags")
        }
        MutationPlan::UpdateItem {
            unit_id,
            expected_revision,
            changes,
            ..
        } => {
            let mut m = lib.load(unit_id)?;
            let mut title = None;
            for change in changes {
                match change.field.as_str() {
                    "title" => title = change.after.clone(),
                    "doi" => m.metadata.doi = change.after.clone(),
                    "date" => m.metadata.date = change.after.clone(),
                    "publication" => m.metadata.publication = change.after.clone(),
                    "url" => m.metadata.url = change.after.clone(),
                    "abstract_text" => m.metadata.abstract_text = change.after.clone(),
                    _ => bail!("unsupported mutation metadata field"),
                }
            }
            lib.set_item_fields(unit_id, *expected_revision, title.as_deref(), m.metadata)?;
            (unit_id.clone(), "update_item")
        }
        MutationPlan::AddAttachment{unit_id,ingest,..}=>{
            let bytes=attachment_bytes.context("missing sealed attachment bytes")?;
            let result=lib.commit_attachment_ingest(ingest,bytes)?;
            if !result.index_ready{warnings.push("Attachment revision committed; reconcile local index.".into());}
            confirmed_revision=Some(result.committed_revision);attachment=Some(result);
            (unit_id.clone(),"add_attachment")
        }
        MutationPlan::AddStagedAttachment{..}=>bail!("staged attachment requires sealed stage permit"),
        MutationPlan::TrashItem{unit_id,expected_revision,..}=>{
            let before=lib.load(unit_id)?;
            anyhow::ensure!(!before.deleted&&before.revision==*expected_revision,"stale trash preview");
            let target_revision=expected_revision.checked_add(1).context("trash revision overflow")?;
            let outcome=lib.delete(unit_id);
            let after=lib.load(unit_id).context("trash outcome not yet verified; inspect or rebuild the library before retrying")?;
            let mut expected=before.clone();expected.deleted=true;expected.revision=target_revision;expected.parent_revision=Some(*expected_revision);
            anyhow::ensure!(after==expected,"trash outcome not verified; inspect the library before retrying");
            if outcome.is_err(){
                // Core may have published authoritative data before a failed
                // SQLite projection. Never pretend it rolled back.
                lib.verify_unit(unit_id).context("trash outcome uncertain; inspect or rebuild before retrying")?;
                warnings.push("Trash revision is committed; local index needs rebuilding.".into());
            }
            confirmed_revision=Some(target_revision);
            (unit_id.clone(),"trash_item")
        }
        MutationPlan::AddItem {
            title,
            item_type,
            doi,
            date,
            url,
            creators,
            tags,
        } => {
            let metadata = Metadata {
                item_type: item_type.clone(),
                doi: doi.clone(),
                date: date.clone(),
                url: url.clone(),
                creators: creators.clone(),
                tags: tags.clone(),
                ..Default::default()
            };
            (lib.create_with_metadata(title, metadata)?, "add_item")
        }
    };
    Ok(MutationResult {
        unit_id: id.clone(),
        revision: match confirmed_revision{Some(r)=>r,None=>lib.load(&id)?.revision},
        operation: operation.into(),
        warnings,
        attachment,
        batch:None,
        request_id: request_id.into(),
    })
}
fn text_field(p: &Value, key: &str, max: usize) -> Result<Option<String>> {
    let Some(v) = p.get(key) else { return Ok(None) };
    if v.is_null() {
        return Ok(None);
    }
    let v = v.as_str().context("mutation field must be string")?;
    if v.len() > max || v.contains('\0') {
        bail!("mutation text exceeds limit")
    }
    Ok(Some(v.to_owned()))
}
fn list_field(p: &Value, key: &str, max_items: usize) -> Result<Vec<String>> {
    let Some(v) = p.get(key) else {
        return Ok(vec![]);
    };
    let a = v.as_array().context("mutation field must be array")?;
    if a.len() > max_items {
        bail!("mutation list exceeds limit")
    }
    let mut out = BTreeSet::new();
    for v in a {
        let s = v.as_str().context("invalid mutation list item")?.trim();
        if s.is_empty() || s.len() > 1024 || s.chars().any(char::is_control) {
            bail!("invalid mutation list item")
        }
        out.insert(s.to_owned());
    }
    Ok(out.into_iter().collect())
}
fn ordered_creators(p: &Value) -> Result<Vec<String>> {
    let Some(v) = p.get("creators") else {
        return Ok(vec![]);
    };
    let values = v.as_array().context("creators must be array")?;
    if values.len() > 128 {
        bail!("creator count exceeds limit")
    }
    values
        .iter()
        .map(|v| {
            let s = v.as_str().context("invalid creator")?.trim();
            if s.is_empty() || s.len() > 1024 || s.chars().any(char::is_control) {
                bail!("invalid creator")
            }
            Ok(s.to_owned())
        })
        .collect()
}
fn optional_url(value: Option<String>) -> Result<Option<String>> {
    if let Some(s)=value.as_ref(){
        if !crate::public_item_url(s){bail!("only credential-free HTTP(S) bibliographic URLs accepted");}
    }
    Ok(value)
}
fn only_keys(v: &Value, keys: &[&str]) -> Result<()> {
    let obj = v.as_object().context("tool arguments must be object")?;
    if obj.keys().any(|k| !keys.contains(&k.as_str())) {
        bail!("unexpected mutation argument")
    };
    Ok(())
}
fn decode_attachment(p:&Value)->Result<Vec<u8>>{
    use base64::engine::general_purpose::STANDARD;
    let text=p.get("data_base64").and_then(Value::as_str).context("attachment bytes required")?;
    anyhow::ensure!(text.len()<=MAX_MCP_ATTACHMENT_BYTES.div_ceil(3)*4,"attachment request exceeds direct upload limit");
    let bytes=STANDARD.decode(text)?;
    anyhow::ensure!(!bytes.is_empty()&&bytes.len()<=MAX_MCP_ATTACHMENT_BYTES&&STANDARD.encode(&bytes)==text,"invalid/noncanonical attachment bytes");
    let hash=p.get("sha256").and_then(Value::as_str).context("attachment SHA-256 required")?;
    anyhow::ensure!(hex(&Sha256::digest(&bytes))==hash,"attachment SHA-256 differs");
    Ok(bytes)
}
fn plan(s: &ServerState, grant: &AccessGrant, tool: &str, p: &Value) -> Result<MutationPlan> {
    let scope = tool_scope(tool).context("unknown mutation tool")?;
    if !grant.cap.writes.contains(scope) {
        bail!("mutation scope not granted")
    }
    if tool=="add_attachment"{
        only_keys(p,&["id","expected_revision","operation_id","file_name","sha256","data_base64"])?;
        let id=p.get("id").and_then(Value::as_str).filter(|s|valid_item_id(s)).context("valid item ID required")?;
        let rev=p.get("expected_revision").and_then(Value::as_u64).filter(|r|*r>0).context("expected_revision required")?;
        let op=p.get("operation_id").and_then(Value::as_str).context("operation_id required")?;
        let file=p.get("file_name").and_then(Value::as_str).context("file name required")?;
        let bytes=decode_attachment(p)?;
        anyhow::ensure!(grant.cap.library||grant.cap.approved_ids.contains(id),"attachment target outside scope");
        let live=grant.cap.live_collection_keys(&s.root);let reader=LibraryReader::open(&s.root)?;
        let current=reader.load(id)?;
        anyhow::ensure!(grant.cap.permits_with_keys(&current,&live),"attachment target outside scope");
        let ingest=reader.prepare_attachment_ingest_exact(op,id,rev,file,&bytes,(!grant.cap.library).then_some(&grant.cap.approved_ids),(!grant.cap.library).then_some(&live))?;
        return Ok(MutationPlan::AddAttachment{unit_id:id.to_owned(),title:current.title,reviewed_current_revision:current.revision,ingest});
    }
    if tool == "trash_item" && !grant.cap.library {bail!("trash requires whole-library scope");}
    if tool == "add_item" {
        if !grant.cap.library {
            bail!("creation requires whole-library scope")
        }
        only_keys(
            p,
            &[
                "title",
                "item_type",
                "doi",
                "date",
                "url",
                "creators",
                "tags",
            ],
        )?;
        let title = text_field(p, "title", 8192)?.context("title required")?;
        if title.trim().is_empty() {
            bail!("title required")
        }
        return Ok(MutationPlan::AddItem {
            title,
            item_type: text_field(p, "item_type", 128)?,
            doi: text_field(p, "doi", 4096)?,
            date: text_field(p, "date", 256)?,
            url: optional_url(text_field(p, "url", 8192)?)?,
            creators: ordered_creators(p)?,
            tags: list_field(p, "tags", 128)?,
        });
    }
    let id = p
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| valid_item_id(s))
        .context("valid item ID required")?;
    let revision = p
        .get("expected_revision")
        .and_then(Value::as_u64)
        .filter(|r| *r > 0)
        .context("expected_revision required")?;
    if tool=="add_evidence_note" { anyhow::ensure!(grant.cap.library||grant.cap.approved_ids.contains(id),"evidence target outside approved scope"); }
    let m = LibraryReader::open(&s.root)?.load(id)?;
    if !grant.cap.permits_live(&s.root,&m) || m.revision != revision {
        bail!("item unavailable, outside scope, or revision changed")
    }
    match tool {
        "trash_item" => {
            only_keys(p,&["id","expected_revision"])?;
            Ok(MutationPlan::TrashItem{unit_id:m.id,title:m.title,expected_revision:revision,attachment_count:m.attachments.len(),note_count:m.notes.len(),annotation_count:m.annotations.len()})
        }
        "add_note" => {
            only_keys(p, &["id", "expected_revision", "text"])?;
            let text = text_field(p, "text", 64 * 1024)?.context("note text required")?;
            if text.trim().is_empty() {
                bail!("note text required")
            }
            Ok(MutationPlan::AddNote {
                unit_id: m.id,
                title: m.title,
                expected_revision: revision,
                text,
            })
        }
        "add_evidence_note" => {
            only_keys(p,&["id","expected_revision","text","uncertainty","receipts"])?;
            let text=text_field(p,"text",64*1024)?.context("note text required")?;
            let uncertainty=text_field(p,"uncertainty",4096)?.context("uncertainty required")?;
            anyhow::ensure!(!text.trim().is_empty()&&!uncertainty.trim().is_empty(),"note text and uncertainty required");
            let sources=p.get("receipts").and_then(Value::as_array).context("evidence receipts required")?;
            anyhow::ensure!(!sources.is_empty()&&sources.len()<=16,"evidence receipt count exceeds limit");
            let mut total=0u64;
            let mut attachments=0usize;
            let mut seen=BTreeSet::new();
            let mut receipts=Vec::new();
            let mut fingerprints=BTreeMap::new();
            let reader=LibraryReader::open(&s.root)?;
            let live=grant.cap.live_collection_keys(&s.root);
            let(approved,keys)=if grant.cap.library{(None,None)}else{(Some(&grant.cap.approved_ids),Some(&live))};
            let target_manifest_fingerprint=reader.evidence_target_fingerprint_exact(id,revision,approved,keys)?;
            for value in sources{
                only_keys(value,&["selection","manifest_fingerprint","text_sha256"])?;
                let sel=value.get("selection").context("receipt selection required")?;
                only_keys(sel,&["unit_id","revision","locator","offset","length"])?;
                let source_id=sel.get("unit_id").and_then(Value::as_str).filter(|id|valid_item_id(id)).context("invalid source identity")?;
                let source_revision=sel.get("revision").and_then(Value::as_u64).filter(|r|*r>0).context("invalid source revision")?;
                anyhow::ensure!(grant.cap.library||grant.cap.approved_ids.contains(source_id),"source unavailable or outside approved scope");
                anyhow::ensure!(source_id!=id||source_revision==revision,"same-unit source must cite target revision");
                let len=sel.get("length").and_then(Value::as_u64).context("receipt length required")?;
                total=total.checked_add(len).context("receipt size overflow")?;
                anyhow::ensure!(total<=64*1024,"aggregate evidence range exceeds limit");
                let args=json!({"id":source_id,"revision":source_revision,"locator":sel["locator"],"offset":sel["offset"],"length":sel["length"]});
                anyhow::ensure!(seen.insert(serde_json::to_string(&args)?),"duplicate evidence receipt");
                if evidence_excerpt::attachment_request(&args) {
                    attachments+=1;
                    anyhow::ensure!(attachments<=2,"at most two original attachment receipts per approval");
                }
                let (verified,_)=evidence_excerpt::capture_snapshot(s,&grant.cap,&args)?;
                anyhow::ensure!(value["manifest_fingerprint"].as_str()==Some(&verified.manifest_fingerprint)&&
                    value["text_sha256"].as_str()==Some(&verified.text_sha256),"evidence receipt digest changed");
                anyhow::ensure!(source_id!=id||verified.manifest_fingerprint==target_manifest_fingerprint,"evidence target changed during preview");
                if let Some(prior)=fingerprints.insert(source_id.to_owned(),(source_revision,verified.manifest_fingerprint.clone())) {
                    anyhow::ensure!(prior==(source_revision,verified.manifest_fingerprint.clone()),"evidence source changed during preview");
                }
                receipts.push(verified);
            }
            anyhow::ensure!(grant.cap.live_collection_keys(&s.root)==live,"evidence scope changed during preview");
            anyhow::ensure!(reader.evidence_target_fingerprint_exact(id,revision,approved,keys)?==target_manifest_fingerprint&&reader.load(id)?==m,"evidence target changed during preview");
            for snapshot in &receipts{reader.revalidate_agent_source_exact(snapshot,approved,keys)?;}
            let plan=MutationPlan::AddEvidenceNote{unit_id:m.id,title:m.title,expected_revision:revision,target_manifest_fingerprint,text,uncertainty,receipts};
            anyhow::ensure!(serde_json::to_vec_pretty(&plan)?.len()<=125*1024,"evidence preview exceeds native review budget");
            Ok(plan)
        }
        "update_tags" => {
            only_keys(p, &["id", "expected_revision", "add", "remove"])?;
            let add = list_field(p, "add", 128)?;
            let remove = list_field(p, "remove", 128)?;
            if add.is_empty() && remove.is_empty() {
                bail!("no tag changes")
            }
            let before = m.metadata.tags;
            if add.iter().any(|t| remove.contains(t)) {
                bail!("same tag added and removed")
            }
            let mut after = before.iter().cloned().collect::<BTreeSet<_>>();
            for t in remove {
                after.remove(&t);
            }
            after.extend(add);
            if after.len() > 512 {
                bail!("tag limit exceeded")
            }
            let after = after.into_iter().collect::<Vec<_>>();
            if before.iter().cloned().collect::<BTreeSet<_>>() == after.iter().cloned().collect() {
                bail!("no effective tag changes")
            }
            Ok(MutationPlan::UpdateTags {
                unit_id: m.id,
                title: m.title,
                expected_revision: revision,
                before,
                after,
            })
        }
        "update_item" => {
            only_keys(p, &["id", "expected_revision", "fields"])?;
            let fields = p.get("fields").context("fields required")?;
            only_keys(
                fields,
                &[
                    "title",
                    "doi",
                    "date",
                    "publication",
                    "url",
                    "abstract_text",
                ],
            )?;
            let mut changes = Vec::new();
            for key in fields.as_object().unwrap().keys() {
                let before = match key.as_str() {
                    "title" => Some(m.title.clone()),
                    "doi" => m.metadata.doi.clone(),
                    "date" => m.metadata.date.clone(),
                    "publication" => m.metadata.publication.clone(),
                    "url" => m.metadata.url.clone(),
                    "abstract_text" => m.metadata.abstract_text.clone(),
                    _ => unreachable!(),
                };
                let max = match key.as_str() {
                    "date" => 256,
                    "abstract_text" => 64 * 1024,
                    _ => 8192,
                };
                let mut after = text_field(fields, key, max)?;
                if key == "title" && after.as_ref().map(|t| t.trim().is_empty()).unwrap_or(true) {
                    bail!("title cannot be cleared")
                }
                if key == "url" {
                    // A client cannot use equality/no-change or a native
                    // mutation prompt to probe an inaccessible old value.
                    if before.as_deref().is_some_and(|u|!u.is_empty()&&!crate::public_item_url(u)){
                        bail!("hidden native URL requires explicit native editing");
                    }
                    after = optional_url(after)?;
                }
                if before != after {
                    changes.push(FieldChange {
                        field: key.clone(),
                        before,
                        after,
                    });
                }
            }
            if changes.is_empty() {
                bail!("no effective metadata changes")
            }
            Ok(MutationPlan::UpdateItem {
                unit_id: m.id,
                title: m.title,
                expected_revision: revision,
                changes,
            })
        }
        _ => bail!("unknown mutation"),
    }
}
pub(crate) type Mutator = Arc<dyn Fn(MutationRequest) -> Result<MutationResult> + Send + Sync>;
pub(crate) fn authorize_and_apply(
    s: &Arc<ServerState>,
    grant: &AccessGrant,
    key: [u8; 32],
    tool: &str,
    args: &Value,
) -> Result<Value> {
    if staged_transport::is_tool(tool){return staged_transport::dispatch(s,grant,key,tool,args);}
    let count = s.active_mutations.fetch_add(1, Ordering::AcqRel);
    struct Active<'a>(&'a AtomicUsize);
    impl Drop for Active<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }
    let _active = Active(&s.active_mutations);
    if count >= MAX_PENDING_WRITES {
        bail!("too many pending native mutation approvals")
    }
    if metadata_batch::is_status(tool){
        return metadata_batch::status(s,grant,key,args);
    }
    let callback = s
        .mutator
        .as_ref()
        .context("native write handling disabled")?
        .clone();
    let (plan,batch)=if metadata_batch::is_tool(tool){
        let (plan,batch)=metadata_batch::plan(s,grant,tool,args)?;(plan,Some(batch))
    }else{(plan(s,grant,tool,args)?,None)};
    let attachment_bytes=if tool=="add_attachment"{Some(decode_attachment(args)?)}else{None};
    let request_id = secret();
    let client_name = {
        let mut auth = s.auth.lock().unwrap();
        auth.prune();
        if !auth.verify_library() || !grant_matches(s,&auth,&key,grant) || s.stopping.load(Ordering::Acquire) {
            bail!("mutation grant unavailable")
        }
        auth.audit(&grant.client_id, tool, "native_pending", &grant.cap.scope())?;
        auth.clients
            .get(&grant.client_id)
            .map(|c| c.name.clone())
            .unwrap_or_default()
    };
    let request = MutationRequest {
        request_id: request_id.clone(),
        client_id: grant.client_id.clone(),
        client_name,
        scope: grant.cap.scope(),
        plan: plan.clone(),
        expires_in: WRITE_TTL.as_secs(),
        permit: MutationPermit {
            state: Arc::downgrade(s),
            token_hash: key,
            grant_id: grant.grant_id.clone(),
            expires: Instant::now() + WRITE_TTL,
            consumed: AtomicBool::new(false),
            sealed_plan: plan,
            sealed_id: request_id.clone(),
            attachment_bytes,
            stage:None,
            batch,
        },
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(request)))
        .map_err(|_| anyhow::anyhow!("native approval unavailable"))
        .and_then(|r| r);
    match result {
        Ok(result) if result.request_id == request_id => {
            if let Some(status)=result.batch{
                let body=serde_json::to_value(status)?;
                let mut auth=s.auth.lock().map_err(|_|anyhow::anyhow!("authorization lock failed"))?;
                anyhow::ensure!(auth.verify_library()&&grant_matches(s,&auth,&key,grant),"batch authorization changed before release");
                Ok(body)
            }else{Ok(serde_json::to_value(result)?)}
        },
        Ok(_) => bail!("native mutation result does not match request"),
        Err(e) => {
            let _ = s.auth.lock().unwrap().audit(
                &grant.client_id,
                tool,
                "denied_or_failed",
                &grant.cap.scope(),
            );
            Err(e)
        }
    }
}
pub(crate) fn tool_definitions(cap: &Capability) -> Vec<Value> {
    let mut out = vec![];
    let id = json!({"type":"string","maxLength":128});
    let revision = json!({"type":"integer","minimum":1});
    if cap.writes.contains(WRITE_NOTES) {
        out.push(json!({"name":"add_note","description":"Propose a note addition; native user confirmation per operation is mandatory. Supply revision from get_item.","inputSchema":{"type":"object","properties":{"id":id,"expected_revision":revision,"text":{"type":"string","maxLength":65536}},"required":["id","expected_revision","text"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false}}));
    }
    if cap.writes.contains(WRITE_EVIDENCE_NOTES) {
        let excerpt=evidence_excerpt::definition();
        let locator=excerpt["inputSchema"]["properties"]["locator"].clone();
        let digest=json!({"type":"string","pattern":"^[0-9a-f]{64}$","minLength":64,"maxLength":64});
        out.push(json!({"name":"add_evidence_note","description":"Propose an evidence note citing current exact source revisions in this or other authorized units. Every source must be independently readable under the same grant, target revision separately reviewed; source units are never changed. Use selection, manifest_fingerprint and text_sha256 returned by get_verified_excerpt; omit raw text from receipts. Exact native review of note, uncertainty, and verified source excerpts is required. Attachment sources also require attachment:read. At most 16 receipts, two original attachment receipts, and 64 KiB total quote bytes. Source receipts are provenance, not scientific validation.","inputSchema":{"type":"object","properties":{"id":id,"expected_revision":revision,"text":{"type":"string","maxLength":65536},"uncertainty":{"type":"string","maxLength":4096},"receipts":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","properties":{"selection":{"type":"object","properties":{"unit_id":id,"revision":revision,"locator":locator,"offset":{"type":"integer","minimum":0},"length":{"type":"integer","minimum":1,"maximum":65536}},"required":["unit_id","revision","locator","offset","length"],"additionalProperties":false},"manifest_fingerprint":digest,"text_sha256":digest},"required":["selection","manifest_fingerprint","text_sha256"],"additionalProperties":false}}},"required":["id","expected_revision","text","uncertainty","receipts"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false}}));
    }
    if cap.writes.contains(WRITE_METADATA) {
        out.push(json!({"name":"update_tags","description":"Propose one item's tag additions/removals; native confirmation and exact revision required.","inputSchema":{"type":"object","properties":{"id":id,"expected_revision":revision,"add":{"type":"array","items":{"type":"string"},"maxItems":128},"remove":{"type":"array","items":{"type":"string"},"maxItems":128}},"required":["id","expected_revision"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false}}));
        out.push(json!({"name":"update_item","description":"Propose a single metadata update; native confirmation and exact revision required. Null clears optional fields only.","inputSchema":{"type":"object","properties":{"id":id,"expected_revision":revision,"fields":{"type":"object","properties":{"title":{"type":"string"},"doi":{"type":["string","null"]},"date":{"type":["string","null"]},"publication":{"type":["string","null"]},"url":{"type":["string","null"]},"abstract_text":{"type":["string","null"]}},"additionalProperties":false}},"required":["id","expected_revision","fields"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false}}));
    }
    if cap.writes.contains(WRITE_ATTACHMENTS){
        out.push(json!({"name":"add_attachment","description":"Propose an immutable original attachment, up to 512 KiB of canonical Base64 data per direct upload. Native review of name, size, digest and exact current revision; same approved operation UUID can be safely replayed. No external fetch or path.","inputSchema":{"type":"object","properties":{"id":id,"expected_revision":revision,"operation_id":{"type":"string","maxLength":36},"file_name":{"type":"string","maxLength":255},"sha256":{"type":"string","minLength":64,"maxLength":64},"data_base64":{"type":"string","maxLength":MAX_MCP_ATTACHMENT_BYTES.div_ceil(3)*4}},"required":["id","expected_revision","operation_id","file_name","sha256","data_base64"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true}}));
    }
    if cap.writes.contains(WRITE_STAGED_ATTACHMENTS){out.extend(staged_transport::tool_definitions());}
    if cap.library && cap.writes.contains(WRITE_TRASH) {
        out.push(json!({"name":"trash_item","description":"Propose a reversible move to Trash (all collections); originals and revision history retained. Native confirmation and exact revision mandatory. Never permanent deletion.","inputSchema":{"type":"object","properties":{"id":id,"expected_revision":revision},"required":["id","expected_revision"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false}}));
    }
    if cap.library && cap.writes.contains(WRITE_CREATE) {
        out.push(json!({"name":"add_item","description":"Propose creation of a bibliographic item; native confirmation required. No file upload or external fetch.","inputSchema":{"type":"object","properties":{"title":{"type":"string","maxLength":8192},"item_type":{"type":"string"},"doi":{"type":"string"},"date":{"type":"string"},"url":{"type":"string"},"creators":{"type":"array","items":{"type":"string"},"maxItems":128},"tags":{"type":"array","items":{"type":"string"},"maxItems":128}},"required":["title"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false}}));
    }
    out.extend(metadata_batch::tool_definitions(cap));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{TcpListener, TcpStream},
        sync::mpsc,
    };
    fn http(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, HashMap<String, String>, String) {
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut c = loop {
            match TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
                Ok(c) => break c,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("HTTP fixture connect: {e}"),
            }
        };
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(c,"{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",body.len()).unwrap();
        for (k, v) in headers {
            write!(c, "{k}: {v}\r\n").unwrap()
        }
        write!(c, "\r\n{body}").unwrap();
        c.flush().unwrap();
        let mut text = String::new();
        c.read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let mut lines = head.lines();
        let status = lines
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        (status, headers, body.into())
    }
    fn form_data(fields: &[(&str, &str)]) -> String {
        let mut f = url::form_urlencoded::Serializer::new(String::new());
        f.extend_pairs(fields.iter().copied());
        f.finish()
    }
    fn rpc(addr: SocketAddr, token: &str, tool: &str, arguments: Value) -> (u16, Value) {
        let auth = format!("Bearer {token}");
        let body=json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":tool,"arguments":arguments}}).to_string();
        let (status, _, body) = http(
            addr,
            "POST",
            "/mcp",
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            &body,
        );
        (status, serde_json::from_str(&body).unwrap())
    }
    #[test]
    fn http_scoped_write_native_confirm_stale_and_revoke() {
        let td = tempfile::tempdir().unwrap();
        let mut lib = Library::open(td.path().join("library")).unwrap();
        let mut meta = Metadata::default();
        meta.collections = vec!["Approved".into()];
        let allowed = lib.create_with_metadata("Approved article", meta).unwrap();
        let private = lib.create("Unapproved article").unwrap();
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let origin = format!("http://{addr}");
        let resource = format!("{origin}/mcp");
        let root = lib.root().to_owned();
        let store = td.path().join("auth");
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        struct Stop(Arc<AtomicBool>);
        impl Drop for Stop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let guard = Stop(stop);
        let (tx, rx) =
            mpsc::sync_channel::<(MutationRequest, mpsc::SyncSender<Result<MutationResult>>)>(1);
        let (control_tx, control_rx) = mpsc::sync_channel(1);
        let server = thread::spawn(move || {
            serve_mutations_with_store(
                &root,
                addr,
                worker_stop,
                &store,
                move |request| {
                    assert_eq!(request.write_scopes, [WRITE_NOTES]);
                    assert_eq!(request.collections, ["Approved"]);
                    true
                },
                move |request| {
                    let (reply, answer) = mpsc::sync_channel(1);
                    tx.send((request, reply))
                        .map_err(|_| anyhow::anyhow!("UI closed"))?;
                    answer
                        .recv_timeout(Duration::from_secs(5))
                        .context("UI approval timeout")?
                },
                move |control| {
                    let _ = control_tx.send(control);
                },
            )
        });
        let control = control_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        let redirect = "http://127.0.0.1:38444/callback";
        let (status,_,body)=http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":"Fixture","redirect_uris":[redirect],"application_type":"native","token_endpoint_auth_method":"none"}).to_string());
        assert_eq!(status, 201);
        let client = serde_json::from_str::<Value>(&body).unwrap()["client_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let scope = format!(
            "{COLLECTION_PREFIX}{} {WRITE_NOTES}",
            URL_SAFE_NO_PAD.encode("Approved")
        );
        let verifier = secret();
        let challenge = challenge(&verifier);
        let query = form_data(&[
            ("client_id", &client),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("state", "test"),
            ("resource", &resource),
            ("scope", &scope),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        let (status, headers, _) = http(addr, "GET", &format!("/oauth/authorize?{query}"), &[], "");
        assert_eq!(status, 302);
        let pending = Url::parse(&headers["location"]).unwrap();
        let p = format!("{}?{}", pending.path(), pending.query().unwrap());
        let deadline = Instant::now() + Duration::from_secs(4);
        let code = loop {
            assert!(Instant::now() < deadline);
            let (status, headers, _) = http(addr, "GET", &p, &[], "");
            if status == 302 {
                break Url::parse(&headers["location"])
                    .unwrap()
                    .query_pairs()
                    .find(|(k, _)| k == "code")
                    .unwrap()
                    .1
                    .into_owned();
            }
            assert_eq!(status, 200);
            thread::sleep(Duration::from_millis(20));
        };
        let form = form_data(&[
            ("client_id", &client),
            ("redirect_uri", redirect),
            ("resource", &resource),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
        ]);
        let (status, _, body) = http(
            addr,
            "POST",
            "/oauth/token",
            &[("Content-Type", "application/x-www-form-urlencoded")],
            &form,
        );
        assert_eq!(status, 200);
        let token = serde_json::from_str::<Value>(&body).unwrap()["access_token"]
            .as_str()
            .unwrap()
            .to_owned();
        let auth = format!("Bearer {token}");
        let (_, _, tools) = http(
            addr,
            "POST",
            "/mcp",
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        );
        assert!(tools.contains("add_note"));
        assert!(!tools.contains("update_tags"));
        assert!(!tools.contains("add_item"));
        let r = rpc(
            addr,
            &token,
            "update_tags",
            json!({"id":allowed,"expected_revision":1,"add":["unauthorized"]}),
        );
        assert_eq!(r.0, 403);
        let r = rpc(
            addr,
            &token,
            "add_note",
            json!({"id":private,"expected_revision":1,"text":"No access"}),
        );
        assert_eq!(r.1["result"]["isError"], true);
        assert!(rx.try_recv().is_err());
        let token_a = token.clone();
        let id = allowed.clone();
        let write = thread::spawn(move || {
            rpc(
                addr,
                &token_a,
                "add_note",
                json!({"id":id,"expected_revision":1,"text":"Explicitly approved"}),
            )
        });
        let (request, reply) = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(lib.load(&allowed).unwrap().notes.is_empty());
        let committed = request.apply(&mut lib).unwrap();
        assert_eq!(committed.unit_id, allowed);
        assert!(request.apply(&mut lib).is_err());
        reply.send(Ok(committed)).unwrap();
        assert_eq!(write.join().unwrap().1["result"]["isError"], false);
        assert_eq!(
            lib.load(&allowed).unwrap().notes[0].text,
            "Explicitly approved"
        );
        let token_a = token.clone();
        let id = allowed.clone();
        let revision = lib.load(&allowed).unwrap().revision;
        let write = thread::spawn(move || {
            rpc(
                addr,
                &token_a,
                "add_note",
                json!({"id":id,"expected_revision":revision,"text":"Stale request"}),
            )
        });
        let (request, reply) = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        lib.add_note(&allowed, "Native edit").unwrap();
        let result = request.apply(&mut lib);
        assert!(result.is_err());
        reply.send(result).unwrap();
        assert_eq!(write.join().unwrap().1["result"]["isError"], true);
        let revision = lib.load(&allowed).unwrap().revision;
        let token_a = token.clone();
        let id = allowed.clone();
        let write = thread::spawn(move || {
            rpc(
                addr,
                &token_a,
                "add_note",
                json!({"id":id,"expected_revision":revision,"text":"Revoked request"}),
            )
        });
        let (request, reply) = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        control.revoke_all().unwrap();
        let result = request.apply(&mut lib);
        assert!(result.is_err());
        reply.send(result).unwrap();
        assert_eq!(write.join().unwrap().1["result"]["isError"], true);
        let m = lib.load(&allowed).unwrap();
        assert_eq!(m.notes.len(), 2);
        assert!(!m.notes.iter().any(|n| n.text.contains("request")));
        drop(guard);
        server.join().unwrap().unwrap();
    }
    fn staged_test_token(addr:SocketAddr,resource:&str,scope:&str,name:&str)->String{
        let redirect="http://127.0.0.1:38444/callback";
        let(status,_,body)=http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],
            &json!({"client_name":name,"redirect_uris":[redirect],"application_type":"native","token_endpoint_auth_method":"none"}).to_string());
        assert_eq!(status,201);
        let client=serde_json::from_str::<Value>(&body).unwrap()["client_id"].as_str().unwrap().to_owned();
        let verifier=secret();
        let challenge=challenge(&verifier);
        let query=form_data(&[("client_id",&client),("redirect_uri",redirect),("response_type","code"),("state","owned-test"),
            ("resource",resource),("scope",scope),("code_challenge_method","S256"),("code_challenge",&challenge)]);
        let(status,headers,_)=http(addr,"GET",&format!("/oauth/authorize?{query}"),&[],"");
        assert_eq!(status,302);
        let pending=Url::parse(&headers["location"]).unwrap();
        let p=format!("{}?{}",pending.path(),pending.query().unwrap());
        let deadline=Instant::now()+Duration::from_secs(8);
        let code=loop{
            assert!(Instant::now()<deadline);
            let(status,headers,_)=http(addr,"GET",&p,&[],"");
            if status==302{break Url::parse(&headers["location"]).unwrap().query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();}
            assert_eq!(status,200);thread::sleep(Duration::from_millis(20));
        };
        let form=form_data(&[("client_id",&client),("redirect_uri",redirect),("resource",resource),("grant_type","authorization_code"),("code",&code),("code_verifier",&verifier)]);
        let(status,_,body)=http(addr,"POST","/oauth/token",&[("Content-Type","application/x-www-form-urlencoded")],&form);
        assert_eq!(status,200);
        serde_json::from_str::<Value>(&body).unwrap()["access_token"].as_str().unwrap().to_owned()
    }
    fn staged_ok(addr:SocketAddr,token:&str,tool:&str,args:Value)->Value{
        let(status,v)=rpc(addr,token,tool,args);
        assert_eq!(status,200,"{tool}: {v}");
        assert_eq!(v["result"]["isError"],false,"{tool}: {v}");
        serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    #[test]
    fn http_evidence_note_exact_native_review_scope_recovery() {
        let td=tempfile::tempdir().unwrap();
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let mut meta=Metadata::default();
        meta.collections=vec!["Approved".into()];
        meta.abstract_text=Some("甲乙 scientific evidence".into());
        let id=lib.create_with_metadata("Approved article",meta).unwrap();
        let private=lib.create("Private article").unwrap();
        let file=td.path().join("original.txt");
        std::fs::write(&file,b"private original bytes").unwrap();
        lib.add_attachment(&id,&file).unwrap();
        let original=lib.load(&id).unwrap();
        let revision=original.revision;
        let probe=TcpListener::bind("127.0.0.1:0").unwrap();let addr=probe.local_addr().unwrap();drop(probe);
        let root=lib.root().to_owned();let store=td.path().join("auth");
        let stop=Arc::new(AtomicBool::new(false));let worker_stop=stop.clone();
        struct Stop(Arc<AtomicBool>);impl Drop for Stop{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let guard=Stop(stop);
        let(tx,rx)=mpsc::sync_channel::<(MutationRequest,mpsc::SyncSender<Result<MutationResult>>)>(1);
        let(control_tx,control_rx)=mpsc::sync_channel(1);
        let server=thread::spawn(move||serve_mutations_with_store(&root,addr,worker_stop,&store,
            |r|r.collections==["Approved"]&&r.write_scopes.len()==1
                &&matches!(r.write_scopes[0].as_str(),WRITE_NOTES|WRITE_EVIDENCE_NOTES),
            move|request|{let(reply,answer)=mpsc::sync_channel(1);tx.send((request,reply)).unwrap();answer.recv_timeout(Duration::from_secs(5)).context("native test approval timeout")?},
            move|control|{let _=control_tx.send(control);}));
        let control=control_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        let resource=format!("http://{addr}/mcp");
        let collection=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Approved"));
        let ordinary=staged_test_token(addr,&resource,&format!("{collection} {WRITE_NOTES}"),"Ordinary note client");
        let token=staged_test_token(addr,&resource,&format!("{collection} {WRITE_EVIDENCE_NOTES}"),"Evidence client");
        let make_receipt=|rev|{let excerpt=staged_ok(addr,&token,"get_verified_excerpt",json!({"id":id,"revision":rev,"locator":{"kind":"abstract"},"offset":0,"length":6}));
            json!({"selection":excerpt["selection"],"manifest_fingerprint":excerpt["manifest_fingerprint"],"text_sha256":excerpt["text_sha256"]})};
        let receipt=make_receipt(revision);
        let args=json!({"id":id,"expected_revision":revision,"text":"Reviewed scientific inference","uncertainty":"Small sample","receipts":[receipt]});
        assert_eq!(rpc(addr,&ordinary,"add_evidence_note",args.clone()).0,403);
        assert_eq!(rpc(addr,&token,"add_note",json!({"id":id,"expected_revision":revision,"text":"Wrong scope"})).0,403);
        let mut wrong=args.clone();wrong["receipts"][0]["text_sha256"]=json!("0".repeat(64));
        assert_eq!(rpc(addr,&token,"add_evidence_note",wrong).1["result"]["isError"],true);
        let mut wrong=args.clone();wrong["receipts"][0]["selection"]["unit_id"]=json!(private);
        assert_eq!(rpc(addr,&token,"add_evidence_note",wrong).1["result"]["isError"],true);
        let mut wrong=args.clone();wrong["receipts"][0]["selection"]["locator"]=json!({"kind":"attachment_utf8","attachment_id":original.attachments[0].id,"version":1,"sha256":original.attachments[0].sha256});
        assert_eq!(rpc(addr,&token,"add_evidence_note",wrong).1["result"]["isError"],true);
        let mut wrong=args.clone();wrong["receipts"]=json!([args["receipts"][0],args["receipts"][0]]);
        assert_eq!(rpc(addr,&token,"add_evidence_note",wrong).1["result"]["isError"],true);
        assert!(rx.try_recv().is_err());assert_eq!(lib.load(&id).unwrap(),original);
        let spawn_write=|args:Value|{let token=token.clone();thread::spawn(move||rpc(addr,&token,"add_evidence_note",args))};
        let job=spawn_write(args.clone());let(mut request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        if let MutationPlan::AddEvidenceNote{receipts,text,uncertainty,..}=&mut request.plan{
            assert_eq!(receipts[0].text,"甲乙");assert_eq!(text,"Reviewed scientific inference");assert_eq!(uncertainty,"Small sample");receipts[0].text="丙丁".into();
        }else{panic!("evidence review absent");}
        reply.send(request.apply(&mut lib)).unwrap();
        assert_eq!(job.join().unwrap().1["result"]["isError"],true);assert_eq!(lib.load(&id).unwrap(),original);
        let job=spawn_write(args.clone());let(request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(lib.load(&id).unwrap(),original);
        let committed=request.apply(&mut lib).unwrap();assert_eq!(committed.operation,"add_evidence_note");assert!(request.apply(&mut lib).is_err());reply.send(Ok(committed)).unwrap();
        assert_eq!(job.join().unwrap().1["result"]["isError"],false);
        let current=lib.load(&id).unwrap();let note=current.notes[0].clone();assert_eq!(note.text,"Reviewed scientific inference");
        assert_eq!(note.evidence.as_ref().unwrap().sources[0].text_sha256,args["receipts"][0]["text_sha256"].as_str().unwrap());
        assert_eq!(current.attachments,original.attachments);
        let stale=spawn_write(args.clone());assert_eq!(stale.join().unwrap().1["result"]["isError"],true);assert!(rx.try_recv().is_err());
        let args2=json!({"id":id,"expected_revision":current.revision,"text":"Revoked inference","uncertainty":"Unknown","receipts":[make_receipt(current.revision)]});
        let job=spawn_write(args2);let(request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();control.revoke_all().unwrap();
        reply.send(request.apply(&mut lib)).unwrap();assert_eq!(job.join().unwrap().1["result"]["isError"],true);
        assert_eq!(lib.load(&id).unwrap(),current);
        let package=td.path().join("evidence.lit");lib.export_lit(&id,&package).unwrap();
        let mut rebuilt=Library::open(td.path().join("rebuilt")).unwrap();
        assert_eq!(rebuilt.import_lit(&package).unwrap(),id);rebuilt.rebuild_index().unwrap();
        assert_eq!(rebuilt.load(&id).unwrap().notes[0],note);
        let audit=serde_json::to_string(&control.audit(100).unwrap()).unwrap();
        assert!(!audit.contains("甲乙")&&!audit.contains("Reviewed scientific inference")&&!audit.contains("private original bytes"));
        drop(guard);server.join().unwrap().unwrap();
    }
    #[test]
    fn http_cross_unit_evidence_exact_scope_stale_source_native_review(){
        let td=tempfile::tempdir().unwrap();let mut lib=Library::open(td.path().join("library")).unwrap();
        let metadata=||Metadata{collections:vec!["Approved".into()],abstract_text:Some("Source first data".into()),..Default::default()};
        let target=lib.create_with_metadata("Independent target",metadata()).unwrap();
        let source=lib.create_with_metadata("Independent source",metadata()).unwrap();
        let private=lib.create("Private source").unwrap();
        let original=lib.load(&target).unwrap();
        let root=lib.root().to_owned();let store=td.path().join("auth");
        let probe=TcpListener::bind("127.0.0.1:0").unwrap();let addr=probe.local_addr().unwrap();drop(probe);
        let resource=format!("http://{addr}/mcp");
        let stop=Arc::new(AtomicBool::new(false));let worker_stop=stop.clone();
        struct Stop(Arc<AtomicBool>);impl Drop for Stop{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let guard=Stop(stop);
        let(tx,rx)=mpsc::sync_channel::<(MutationRequest,mpsc::SyncSender<Result<MutationResult>>)>(1);
        let(control_tx,control_rx)=mpsc::sync_channel(1);
        let server=thread::spawn(move||serve_mutations_with_store(&root,addr,worker_stop,&store,
            |r|r.collections==["Approved"]&&r.write_scopes==[WRITE_EVIDENCE_NOTES],
            move|request|{let(reply,answer)=mpsc::sync_channel(1);tx.send((request,reply)).unwrap();answer.recv_timeout(Duration::from_secs(10)).context("review timeout")?},
            move|control|{let _=control_tx.send(control);}));
        let control=control_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        let scope=format!("{COLLECTION_PREFIX}{} {WRITE_EVIDENCE_NOTES}",URL_SAFE_NO_PAD.encode("Approved"));
        let token=staged_test_token(addr,&resource,&scope,"Cross source client");
        let make=|rev|{let x=staged_ok(addr,&token,"get_verified_excerpt",json!({"id":source,"revision":rev,"locator":{"kind":"abstract"},"offset":0,"length":6}));
            json!({"selection":x["selection"],"manifest_fingerprint":x["manifest_fingerprint"],"text_sha256":x["text_sha256"]})};
        let build=|receipt|json!({"id":target,"expected_revision":original.revision,"text":"Reviewed multiple source inference","uncertainty":"Limited sample","receipts":[receipt]});
        let args=build(make(1));
        let mut invalid=args.clone();invalid["receipts"][0]["selection"]["unit_id"]=json!(private);
        assert_eq!(rpc(addr,&token,"add_evidence_note",invalid).1["result"]["isError"],true);assert!(rx.try_recv().is_err());
        let spawn=|args|{let token=token.clone();thread::spawn(move||rpc(addr,&token,"add_evidence_note",args))};
        let job=spawn(args.clone());let(request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        if let MutationPlan::AddEvidenceNote{target_manifest_fingerprint,receipts,..}=&request.plan{
            assert_ne!(target_manifest_fingerprint,&receipts[0].manifest_fingerprint);assert_eq!(receipts[0].selection.unit_id,source);assert_eq!(receipts[0].text,"Source");
        }else{panic!("missing cross-unit preview");}
        let old=lib.load(&source).unwrap();let mut changed=old.metadata.clone();changed.abstract_text=Some("New source data".into());
        lib.set_item_fields(&source,old.revision,None,changed).unwrap();
        reply.send(request.apply(&mut lib)).unwrap();assert_eq!(job.join().unwrap().1["result"]["isError"],true);assert_eq!(lib.load(&target).unwrap(),original);
        let source_before=lib.load(&source).unwrap();let args=build(make(source_before.revision));let job=spawn(args.clone());
        let(request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();let result=request.apply(&mut lib).unwrap();assert!(request.apply(&mut lib).is_err());reply.send(Ok(result)).unwrap();assert_eq!(job.join().unwrap().1["result"]["isError"],false);
        assert_eq!(lib.load(&source).unwrap(),source_before);let current=lib.load(&target).unwrap();let note=&current.notes[0];
        let verify=json!({"id":target,"revision":current.revision,"note_id":note.id});
        let checked=staged_ok(addr,&token,"verify_evidence_note",verify.clone());assert_eq!(checked["sources"][0]["status"],"verified");assert_eq!(checked["sources"][0]["receipt"]["selection"]["unit_id"],source);
        let mut metadata=source_before.metadata.clone();metadata.collections.clear();lib.set_item_fields(&source,source_before.revision,None,metadata).unwrap();
        let denied=staged_ok(addr,&token,"verify_evidence_note",verify);assert_eq!(denied["sources"][0]["status"],"source_unavailable");assert!(denied["sources"][0].get("receipt").is_none());assert!(!denied.to_string().contains(&source));
        assert_eq!(lib.load(&target).unwrap(),current);
        let audit=serde_json::to_string(&control.audit(100).unwrap()).unwrap();assert!(!audit.contains("Source first data")&&!audit.contains("Reviewed multiple source inference"));
        drop(guard);server.join().unwrap().unwrap();
    }
    #[test]
    fn http_staged_attachment_scope_resume_exact_review_and_revoke(){
        use base64::engine::general_purpose::STANDARD;
        use crate::staged_upload::STAGE_CHUNK_BYTES;
        let td=tempfile::tempdir().unwrap();
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let mut meta=Metadata::default();meta.collections=vec!["Approved".into()];
        let allowed=lib.create_with_metadata("Approved article",meta.clone()).unwrap();
        let changed=lib.create_with_metadata("Membership witness",meta).unwrap();
        let private=lib.create("Unapproved article").unwrap();
        let probe=TcpListener::bind("127.0.0.1:0").unwrap();let addr=probe.local_addr().unwrap();drop(probe);
        let resource=format!("http://{addr}/mcp");let root=lib.root().to_owned();
        let store=td.path().join("private-auth");
        let server_store=store.clone();
        let stop=Arc::new(AtomicBool::new(false));let worker_stop=stop.clone();
        struct Stop(Arc<AtomicBool>);impl Drop for Stop{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let guard=Stop(stop);
        let(tx,rx)=mpsc::sync_channel::<(MutationRequest,mpsc::SyncSender<Result<MutationResult>>)>(1);
        let(control_tx,control_rx)=mpsc::sync_channel(1);
        let server=thread::spawn(move||serve_mutations_with_store(&root,addr,worker_stop,&server_store,
            |r|r.collections==["Approved"]&&r.write_scopes.len()==1&&matches!(r.write_scopes[0].as_str(),WRITE_STAGED_ATTACHMENTS|WRITE_ATTACHMENTS),
            move|request|{let(reply,answer)=mpsc::sync_channel(1);tx.send((request,reply)).map_err(|_|anyhow::anyhow!("UI closed"))?;answer.recv_timeout(Duration::from_secs(8)).context("UI approval timeout")?},
            move|control|{let _=control_tx.send(control);}));
        let control=control_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let prefix=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Approved"));
        let token=staged_test_token(addr,&resource,&format!("{prefix} {WRITE_STAGED_ATTACHMENTS}"),"Stage owner");
        let other=staged_test_token(addr,&resource,&format!("{prefix} {WRITE_STAGED_ATTACHMENTS}"),"Other staged grant");
        let old=staged_test_token(addr,&resource,&format!("{prefix} {WRITE_ATTACHMENTS}"),"Direct-only prior scope");
        let tools=|token:&str|{
            let auth=format!("Bearer {token}");
            http(addr,"POST","/mcp",&[("Authorization",&auth),("Content-Type","application/json")],r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).2
        };
        let listing=tools(&token);assert!(listing.contains("attachment_stage_begin")&&listing.contains("attachment_stage_commit"));assert!(!listing.contains("\"name\":\"add_attachment\""));
        let direct=tools(&old);assert!(direct.contains("add_attachment")&&!direct.contains("attachment_stage_begin"));
        let bytes=(0..STAGE_CHUNK_BYTES+73).map(|n|(n%251) as u8).collect::<Vec<_>>();
        let digest=hex(&Sha256::digest(&bytes));let op=uuid_for_test();
        let args=json!({"id":allowed,"expected_revision":1,"operation_id":op,"file_name":"owned-original.bin","size":bytes.len(),"sha256":digest});
        assert_eq!(rpc(addr,&old,"attachment_stage_begin",args.clone()).0,403);
        let mut outside=args.clone();outside["id"]=json!(private);
        assert_eq!(rpc(addr,&token,"attachment_stage_begin",outside).1["result"]["isError"],true);
        let mut path=args.clone();path["file_name"]=json!("../outside.bin");
        assert_eq!(rpc(addr,&token,"attachment_stage_begin",path).1["result"]["isError"],true);
        let begin=staged_ok(addr,&token,"attachment_stage_begin",args.clone());
        let stage=begin["stage"]["stage_id"].as_str().unwrap().to_owned();
        assert_eq!(begin["stage"]["received"],0);
        let same=staged_ok(addr,&token,"attachment_stage_begin",args.clone());assert_eq!(same["stage"]["stage_id"],stage);
        let p=json!({"stage_id":stage});
        assert_eq!(rpc(addr,&other,"attachment_stage_status",p.clone()).1["result"]["isError"],true);
        assert_eq!(rpc(addr,&other,"attachment_stage_abort",p.clone()).1["result"]["isError"],true);
        assert_eq!(rpc(addr,&token,"attachment_stage_commit",p.clone()).1["result"]["isError"],true);
        assert!(rx.try_recv().is_err());
        let chunk=|offset:usize,data:&[u8]|json!({"stage_id":stage,"offset":offset,"data_base64":STANDARD.encode(data),"sha256":hex(&Sha256::digest(data))});
        let first=chunk(0,&bytes[..STAGE_CHUNK_BYTES]);
        let last=chunk(STAGE_CHUNK_BYTES,&bytes[STAGE_CHUNK_BYTES..]);
        assert_eq!(rpc(addr,&token,"attachment_stage_chunk",last.clone()).1["result"]["isError"],true);
        let mut bad=first.clone();bad["sha256"]=json!("0".repeat(64));
        assert_eq!(rpc(addr,&token,"attachment_stage_chunk",bad).1["result"]["isError"],true);
        let partial=staged_ok(addr,&token,"attachment_stage_chunk",first.clone());
        assert_eq!(partial["stage"]["received"],STAGE_CHUNK_BYTES);
        assert_eq!(staged_ok(addr,&token,"attachment_stage_chunk",first.clone())["stage"]["received"],STAGE_CHUNK_BYTES);
        let mut conflicting=bytes[..STAGE_CHUNK_BYTES].to_vec();conflicting[0]^=1;
        assert_eq!(rpc(addr,&token,"attachment_stage_chunk",chunk(0,&conflicting)).1["result"]["isError"],true);
        assert_eq!(staged_ok(addr,&token,"attachment_stage_status",p.clone())["stage"]["received"],STAGE_CHUNK_BYTES);
        assert_eq!(staged_ok(addr,&token,"attachment_stage_chunk",last)["stage"]["received"],bytes.len());
        assert!(store.join("mcp-attachment-stages-v1.db").is_file());
        // A correctly hashed individual chunk is insufficient if the declared
        // complete-object hash is wrong. No native approval is issued.
        let wrong_full=json!({"id":allowed,"expected_revision":1,"operation_id":uuid_for_test(),"file_name":"wrong.bin","size":3,"sha256":"0".repeat(64)});
        let wrong_stage=staged_ok(addr,&token,"attachment_stage_begin",wrong_full)["stage"]["stage_id"].as_str().unwrap().to_owned();
        staged_ok(addr,&token,"attachment_stage_chunk",json!({"stage_id":wrong_stage,"offset":0,"data_base64":"YWJj","sha256":hex(&Sha256::digest(b"abc"))}));
        assert_eq!(rpc(addr,&token,"attachment_stage_commit",json!({"stage_id":wrong_stage})).1["result"]["isError"],true);
        assert!(rx.try_recv().is_err());
        staged_ok(addr,&token,"attachment_stage_abort",json!({"stage_id":wrong_stage}));
        assert!(lib.load(&allowed).unwrap().attachments.is_empty());
        assert!(!lib.root().join("attachment-ingest").exists());assert!(rx.try_recv().is_err());
        let run=|t:String,p:Value|thread::spawn(move||rpc(addr,&t,"attachment_stage_commit",p));
        let denied=run(token.clone(),p.clone());
        let(request,reply)=rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let preview=serde_json::to_string(&request.plan).unwrap();
        assert!(preview.contains(&digest)&&preview.contains("owned-original.bin")&&preview.contains("application/octet-stream")&&preview.contains(&op));
        assert!(!preview.contains(first["data_base64"].as_str().unwrap()));assert!(!preview.contains(store.to_str().unwrap()));
        assert!(lib.load(&allowed).unwrap().attachments.is_empty());assert!(!lib.root().join("attachment-ingest").exists());
        reply.send(Err(anyhow::anyhow!("native deny"))).unwrap();
        assert_eq!(denied.join().unwrap().1["result"]["isError"],true);
        assert!(lib.load(&allowed).unwrap().attachments.is_empty());assert!(!lib.root().join("attachment-ingest").exists());
        let approved=run(token.clone(),p.clone());
        let(request,reply)=rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let result=request.apply(&mut lib).unwrap();
        let info=result.attachment.as_ref().unwrap();assert!(!info.already_committed);assert!(info.operation_id!=op);assert_eq!(info.committed_revision,2);
        assert!(request.apply(&mut lib).is_err());reply.send(Ok(result)).unwrap();
        let answer=approved.join().unwrap().1;assert_eq!(answer["result"]["isError"],false);
        let m=lib.load(&allowed).unwrap();assert_eq!(m.attachments.len(),1);assert_eq!(m.attachments[0].sha256,digest);
        assert_eq!(std::fs::read(lib.root().join("units").join(&allowed).join(&m.attachments[0].relative_path)).unwrap(),bytes);lib.verify_unit(&allowed).unwrap();
        assert_eq!(staged_ok(addr,&token,"attachment_stage_begin",args.clone())["stage"]["stage_id"],stage);
        let mut stale_new=args.clone();stale_new["operation_id"]=json!(uuid_for_test());
        assert_eq!(rpc(addr,&token,"attachment_stage_begin",stale_new).1["result"]["isError"],true);
        let retry=run(token.clone(),p.clone());
        let(request,reply)=rx.recv_timeout(Duration::from_secs(5)).unwrap();let result=request.apply(&mut lib).unwrap();
        assert!(result.attachment.as_ref().unwrap().already_committed);reply.send(Ok(result)).unwrap();
        assert_eq!(retry.join().unwrap().1["result"]["isError"],false);assert_eq!(lib.load(&allowed).unwrap(),m);
        assert_eq!(staged_ok(addr,&token,"attachment_stage_abort",p.clone())["discarded"],true);
        assert_eq!(lib.load(&allowed).unwrap(),m);assert_eq!(rpc(addr,&token,"attachment_stage_status",p).1["result"]["isError"],true);
        // Membership rechecked before private chunk updates/status/commit.
        let new_args=json!({"id":changed,"expected_revision":1,"operation_id":uuid_for_test(),"file_name":"tiny.bin","size":3,"sha256":hex(&Sha256::digest(b"abc"))});
        let witness=staged_ok(addr,&token,"attachment_stage_begin",new_args.clone())["stage"]["stage_id"].as_str().unwrap().to_owned();
        let mut metadata=lib.load(&changed).unwrap().metadata;metadata.collections.clear();
        lib.set_item_fields(&changed,1,None,metadata).unwrap();
        assert_eq!(rpc(addr,&token,"attachment_stage_status",json!({"stage_id":witness})).1["result"]["isError"],true);
        assert_eq!(rpc(addr,&token,"attachment_stage_chunk",json!({"stage_id":witness,"offset":0,"data_base64":"YWJj","sha256":hex(&Sha256::digest(b"abc"))})).1["result"]["isError"],true);
        assert_eq!(rpc(addr,&token,"attachment_stage_commit",json!({"stage_id":witness})).1["result"]["isError"],true);
        assert!(rx.try_recv().is_err());
        // A token revoked during final native review cannot publish bytes.
        let mut a=new_args;a["id"]=json!(allowed);a["expected_revision"]=json!(2);a["operation_id"]=json!(uuid_for_test());
        let second=staged_ok(addr,&token,"attachment_stage_begin",a)["stage"]["stage_id"].as_str().unwrap().to_owned();
        staged_ok(addr,&token,"attachment_stage_chunk",json!({"stage_id":second,"offset":0,"data_base64":"YWJj","sha256":hex(&Sha256::digest(b"abc"))}));
        let revoking=run(token.clone(),json!({"stage_id":second}));
        let(request,reply)=rx.recv_timeout(Duration::from_secs(5)).unwrap();
        control.revoke_all().unwrap();let result=request.apply(&mut lib);assert!(result.is_err());reply.send(result).unwrap();
        assert_eq!(revoking.join().unwrap().1["result"]["isError"],true);assert_eq!(lib.load(&allowed).unwrap(),m);
        assert_eq!(rpc(addr,&token,"attachment_stage_status",json!({"stage_id":second})).0,401);
        let audit=control.audit(100).unwrap();
        assert!(audit.iter().any(|r|r.event=="attachment_stage_commit"&&r.outcome=="committed"));
        let text=serde_json::to_string(&audit).unwrap();assert!(!text.contains(first["data_base64"].as_str().unwrap())&&!text.contains(&digest)&&!text.contains(&stage));
        drop(guard);server.join().unwrap().unwrap();
    }
    #[test]
    fn http_scoped_attachment_upload_exact_review_and_replay() {
        let td = tempfile::tempdir().unwrap();
        let mut lib = Library::open(td.path().join("library")).unwrap();
        let mut meta = Metadata::default();
        meta.collections = vec!["Approved".into()];
        let allowed = lib.create_with_metadata("Approved article", meta).unwrap();
        let private = lib.create("Unapproved article").unwrap();
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let origin = format!("http://{addr}");
        let resource = format!("{origin}/mcp");
        let root = lib.root().to_owned();
        let store = td.path().join("auth");
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        struct Stop(Arc<AtomicBool>);
        impl Drop for Stop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let guard = Stop(stop);
        let (tx, rx) =
            mpsc::sync_channel::<(MutationRequest, mpsc::SyncSender<Result<MutationResult>>)>(1);
        let (control_tx, control_rx) = mpsc::sync_channel(1);
        let server = thread::spawn(move || {
            serve_mutations_with_store(
                &root,
                addr,
                worker_stop,
                &store,
                move |request| {
                    assert_eq!(request.write_scopes, [WRITE_ATTACHMENTS]);
                    assert_eq!(request.collections, ["Approved"]);
                    true
                },
                move |request| {
                    let (reply, answer) = mpsc::sync_channel(1);
                    tx.send((request, reply))
                        .map_err(|_| anyhow::anyhow!("UI closed"))?;
                    answer
                        .recv_timeout(Duration::from_secs(5))
                        .context("UI approval timeout")?
                },
                move |control| {
                    let _ = control_tx.send(control);
                },
            )
        });
        let control = control_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        let redirect = "http://127.0.0.1:38444/callback";
        let (status,_,body)=http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":"Fixture","redirect_uris":[redirect],"application_type":"native","token_endpoint_auth_method":"none"}).to_string());
        assert_eq!(status, 201);
        let client = serde_json::from_str::<Value>(&body).unwrap()["client_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let scope = format!(
            "{COLLECTION_PREFIX}{} {WRITE_ATTACHMENTS}",
            URL_SAFE_NO_PAD.encode("Approved")
        );
        let verifier = secret();
        let challenge = challenge(&verifier);
        let query = form_data(&[
            ("client_id", &client),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("state", "test"),
            ("resource", &resource),
            ("scope", &scope),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        let (status, headers, _) = http(addr, "GET", &format!("/oauth/authorize?{query}"), &[], "");
        assert_eq!(status, 302);
        let pending = Url::parse(&headers["location"]).unwrap();
        let p = format!("{}?{}", pending.path(), pending.query().unwrap());
        let deadline = Instant::now() + Duration::from_secs(4);
        let code = loop {
            assert!(Instant::now() < deadline);
            let (status, headers, _) = http(addr, "GET", &p, &[], "");
            if status == 302 {
                break Url::parse(&headers["location"])
                    .unwrap()
                    .query_pairs()
                    .find(|(k, _)| k == "code")
                    .unwrap()
                    .1
                    .into_owned();
            }
            assert_eq!(status, 200);
            thread::sleep(Duration::from_millis(20));
        };
        let form = form_data(&[
            ("client_id", &client),
            ("redirect_uri", redirect),
            ("resource", &resource),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
        ]);
        let (status, _, body) = http(
            addr,
            "POST",
            "/oauth/token",
            &[("Content-Type", "application/x-www-form-urlencoded")],
            &form,
        );
        assert_eq!(status, 200);
        let token = serde_json::from_str::<Value>(&body).unwrap()["access_token"]
            .as_str()
            .unwrap()
            .to_owned();
        let auth = format!("Bearer {token}");
        let (_, _, tools) = http(
            addr,
            "POST",
            "/mcp",
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        );
        assert!(tools.contains("add_attachment"));assert!(!tools.contains("add_note")&&!tools.contains("trash_item"));
        use base64::engine::general_purpose::STANDARD;
        let bytes=b"OWNED ATTACHMENT SOURCE EXACT BYTES";
        let data=STANDARD.encode(bytes);
        let sha=hex(&Sha256::digest(bytes));
        let op=uuid_for_test();
        let args=json!({"id":allowed,"expected_revision":1,"operation_id":op,"file_name":"paper.txt","sha256":sha,"data_base64":data});
        let bad=json!({"id":allowed,"expected_revision":1,"operation_id":op,"file_name":"paper.txt","sha256":"0".repeat(64),"data_base64":data});
        assert_eq!(rpc(addr,&token,"add_attachment",bad).1["result"]["isError"],true);
        let outside=json!({"id":private,"expected_revision":1,"operation_id":uuid_for_test(),"file_name":"paper.txt","sha256":sha,"data_base64":data});
        assert_eq!(rpc(addr,&token,"add_attachment",outside).1["result"]["isError"],true);assert!(rx.try_recv().is_err());
        let run=|t:String,args:Value|thread::spawn(move||rpc(addr,&t,"add_attachment",args));
        let denied=run(token.clone(),args.clone());
        let (request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        let preview=serde_json::to_string(&request.plan).unwrap();
        assert!(preview.contains(&sha)&&preview.contains("paper.txt"));assert!(!preview.contains(&data)&&!preview.contains("OWNED ATTACHMENT SOURCE EXACT BYTES"));
        assert!(lib.load(&allowed).unwrap().attachments.is_empty());assert!(!lib.root().join("attachment-ingest").exists());
        reply.send(Err(anyhow::anyhow!("native deny"))).unwrap();assert_eq!(denied.join().unwrap().1["result"]["isError"],true);
        assert!(!lib.root().join("attachment-ingest").exists());
        let approved=run(token.clone(),args.clone());
        let (request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(lib.load(&allowed).unwrap().attachments.is_empty());
        let result=request.apply(&mut lib).unwrap();let info=result.attachment.as_ref().unwrap();
        assert!(!info.already_committed);assert_eq!(info.operation_id,op);assert_eq!(info.committed_revision,2);assert!(request.apply(&mut lib).is_err());
        reply.send(Ok(result)).unwrap();assert_eq!(approved.join().unwrap().1["result"]["isError"],false);
        let m=lib.load(&allowed).unwrap();assert_eq!(m.attachments.len(),1);assert_eq!(m.attachments[0].sha256,sha);
        assert_eq!(std::fs::read(lib.root().join("units").join(&allowed).join(&m.attachments[0].relative_path)).unwrap(),bytes);
        lib.verify_unit(&allowed).unwrap();
        // The same operation must be reviewed again after a retry; historical
        // exact target is proof of commitment, never a new attachment.
        let retry=run(token.clone(),args.clone());
        let(request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();let result=request.apply(&mut lib).unwrap();
        assert!(result.attachment.as_ref().unwrap().already_committed);reply.send(Ok(result)).unwrap();
        assert_eq!(retry.join().unwrap().1["result"]["isError"],false);assert_eq!(lib.load(&allowed).unwrap(),m);
        let new_args=json!({"id":allowed,"expected_revision":2,"operation_id":uuid_for_test(),"file_name":"second.txt","sha256":sha,"data_base64":data});
        let revoking=run(token.clone(),new_args);
        let(request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();control.revoke_all().unwrap();let result=request.apply(&mut lib);assert!(result.is_err());reply.send(result).unwrap();
        assert_eq!(revoking.join().unwrap().1["result"]["isError"],true);assert_eq!(lib.load(&allowed).unwrap(),m);
        let audit=control.audit(100).unwrap();assert!(audit.iter().any(|r|r.event=="add_attachment"&&r.outcome=="committed"));
        let text=serde_json::to_string(&audit).unwrap();assert!(!text.contains(&data)&&!text.contains(&sha));
        drop(guard);server.join().unwrap().unwrap();
    }
    mod batch_http_tests { include!("mutation/batch_http_tests.rs"); }
    // Use a native-generated valid UUID instead of another test dependency.
    fn uuid_for_test()->String{litshop_core::new_metadata_batch_operation_id()}
    #[test]
    fn http_trash_requires_review_and_retains_original_history() {
        let td = tempfile::tempdir().unwrap();
        let mut lib = Library::open(td.path().join("library")).unwrap();
        let mut meta = Metadata::default();
        meta.collections = vec!["Approved".into()];
        let allowed = lib.create_with_metadata("Approved article", meta).unwrap();
        let private = lib.create("Second synthetic article").unwrap();
        let file=td.path().join("owned-original.txt");std::fs::write(&file,"owned exact original").unwrap();
        lib.add_attachment(&allowed,&file).unwrap();lib.add_note(&allowed,"owned note").unwrap();
        let before=lib.load(&allowed).unwrap();let revision=before.revision;
        let scope_test=format!("{COLLECTION_PREFIX}{} {WRITE_TRASH}",URL_SAFE_NO_PAD.encode("Approved"));
        assert!(parse_capability_spec(&scope_test).is_err());
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let origin = format!("http://{addr}");
        let resource = format!("{origin}/mcp");
        let root = lib.root().to_owned();
        let store = td.path().join("auth");
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        struct Stop(Arc<AtomicBool>);
        impl Drop for Stop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let guard = Stop(stop);
        let (tx, rx) =
            mpsc::sync_channel::<(MutationRequest, mpsc::SyncSender<Result<MutationResult>>)>(1);
        let (control_tx, control_rx) = mpsc::sync_channel(1);
        let server = thread::spawn(move || {
            serve_mutations_with_store(
                &root,
                addr,
                worker_stop,
                &store,
                move |request| {
                    assert_eq!(request.write_scopes, [WRITE_TRASH]);
                    assert!(request.collections.is_empty());
                    true
                },
                move |request| {
                    let (reply, answer) = mpsc::sync_channel(1);
                    tx.send((request, reply))
                        .map_err(|_| anyhow::anyhow!("UI closed"))?;
                    answer
                        .recv_timeout(Duration::from_secs(5))
                        .context("UI approval timeout")?
                },
                move |control| {
                    let _ = control_tx.send(control);
                },
            )
        });
        let control = control_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        let redirect = "http://127.0.0.1:38444/callback";
        let (status,_,body)=http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":"Fixture","redirect_uris":[redirect],"application_type":"native","token_endpoint_auth_method":"none"}).to_string());
        assert_eq!(status, 201);
        let client = serde_json::from_str::<Value>(&body).unwrap()["client_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let scope=format!("{READ_SCOPE} {WRITE_TRASH}");
        let verifier = secret();
        let challenge = challenge(&verifier);
        let query = form_data(&[
            ("client_id", &client),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("state", "test"),
            ("resource", &resource),
            ("scope", &scope),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        let (status, headers, _) = http(addr, "GET", &format!("/oauth/authorize?{query}"), &[], "");
        assert_eq!(status, 302);
        let pending = Url::parse(&headers["location"]).unwrap();
        let p = format!("{}?{}", pending.path(), pending.query().unwrap());
        let deadline = Instant::now() + Duration::from_secs(4);
        let code = loop {
            assert!(Instant::now() < deadline);
            let (status, headers, _) = http(addr, "GET", &p, &[], "");
            if status == 302 {
                break Url::parse(&headers["location"])
                    .unwrap()
                    .query_pairs()
                    .find(|(k, _)| k == "code")
                    .unwrap()
                    .1
                    .into_owned();
            }
            assert_eq!(status, 200);
            thread::sleep(Duration::from_millis(20));
        };
        let form = form_data(&[
            ("client_id", &client),
            ("redirect_uri", redirect),
            ("resource", &resource),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
        ]);
        let (status, _, body) = http(
            addr,
            "POST",
            "/oauth/token",
            &[("Content-Type", "application/x-www-form-urlencoded")],
            &form,
        );
        assert_eq!(status, 200);
        let token = serde_json::from_str::<Value>(&body).unwrap()["access_token"]
            .as_str()
            .unwrap()
            .to_owned();
        let auth = format!("Bearer {token}");
        let (_, _, tools) = http(
            addr,
            "POST",
            "/mcp",
            &[
                ("Authorization", &auth),
                ("Content-Type", "application/json"),
            ],
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        );
        assert!(tools.contains("trash_item"));
        assert!(!tools.contains("add_note")&&!tools.contains("update_tags")&&!tools.contains("add_item"));
        assert_eq!(rpc(addr,&token,"update_tags",json!({"id":allowed,"expected_revision":revision,"add":["unauthorized"]})).0,403);
        assert_eq!(rpc(addr,&token,"trash_item",json!({"id":allowed,"expected_revision":revision,"permanent":true})).1["result"]["isError"],true);
        assert!(rx.try_recv().is_err());
        let call=|token:String,id:String,revision:u64| thread::spawn(move||rpc(addr,&token,"trash_item",json!({"id":id,"expected_revision":revision})));
        let denied=call(token.clone(),allowed.clone(),revision);
        let (request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(lib.load(&allowed).unwrap(),before);
        assert!(matches!(request.plan,MutationPlan::TrashItem{attachment_count:1,note_count:1,annotation_count:0,..}));
        reply.send(Err(anyhow::anyhow!("native user denied"))).unwrap();
        assert_eq!(denied.join().unwrap().1["result"]["isError"],true);
        assert_eq!(lib.load(&allowed).unwrap(),before);
        let approved=call(token.clone(),allowed.clone(),revision);
        let (request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(lib.load(&allowed).unwrap(),before);
        let receipt=request.apply(&mut lib).unwrap();assert_eq!(receipt.revision,revision+1);assert_eq!(receipt.operation,"trash_item");
        assert!(receipt.warnings.is_empty());assert!(request.apply(&mut lib).is_err());
        reply.send(Ok(receipt)).unwrap();assert_eq!(approved.join().unwrap().1["result"]["isError"],false);
        let after=lib.load(&allowed).unwrap();assert!(after.deleted);assert_eq!(after.parent_revision,Some(revision));
        assert_eq!(after.attachments,before.attachments);assert_eq!(after.notes,before.notes);assert_eq!(after.annotations,before.annotations);
        assert_eq!(lib.load_revision(&allowed,revision).unwrap(),before);
        lib.verify_unit(&allowed).unwrap();
        assert!(!lib.search("").unwrap().iter().any(|i|i.id==allowed));
        lib.restore_revision(&allowed,revision).unwrap();
        let restored=lib.load(&allowed).unwrap();assert!(!restored.deleted);assert_eq!(restored.revision,revision+2);assert_eq!(restored.attachments,before.attachments);
        lib.verify_unit(&allowed).unwrap();
        assert_eq!(rpc(addr,&token,"trash_item",json!({"id":allowed,"expected_revision":revision})).1["result"]["isError"],true);
        let stale=call(token.clone(),private.clone(),lib.load(&private).unwrap().revision);
        let (request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        lib.add_note(&private,"native edit").unwrap();let result=request.apply(&mut lib);assert!(result.is_err());reply.send(result).unwrap();
        assert_eq!(stale.join().unwrap().1["result"]["isError"],true);
        let tampered=call(token.clone(),private.clone(),lib.load(&private).unwrap().revision);
        let (mut request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();
        request.client_name="spoof".into();let result=request.apply(&mut lib);assert!(result.is_err());reply.send(result).unwrap();
        assert_eq!(tampered.join().unwrap().1["result"]["isError"],true);
        let revoking=call(token.clone(),private.clone(),lib.load(&private).unwrap().revision);
        let (request,reply)=rx.recv_timeout(Duration::from_secs(4)).unwrap();control.revoke_all().unwrap();let result=request.apply(&mut lib);assert!(result.is_err());reply.send(result).unwrap();
        assert_eq!(revoking.join().unwrap().1["result"]["isError"],true);
        assert!(!lib.load(&private).unwrap().deleted);
        assert!(control.audit(100).unwrap().iter().any(|r|r.event=="trash_item"&&r.outcome=="committed"));
        drop(guard);server.join().unwrap().unwrap();
    }
    #[test]
    fn deleted_native_collection_invalidates_confirmed_mutation_without_unit_revision_change(){
        let td=tempfile::tempdir().unwrap();
        let mut lib=Library::open(td.path()).unwrap();
        let id=lib.create("Target").unwrap();
        let col=lib.create_collection(lib.organization().unwrap().revision,"Approved",None).unwrap();
        lib.set_collection_membership(&id,lib.load(&id).unwrap().revision,&col,true).unwrap();
        let revision=lib.load(&id).unwrap().revision;
        let marker=litshop_core::collection_membership_key(&col).unwrap();
        let state=make_state(lib.root(),"127.0.0.1:34344".parse().unwrap(),Arc::new(|_|false)).unwrap();
        let grant=AccessGrant{grant_id:"stable-grant".into(),cap:Arc::new(Capability{library:false,collections:vec![marker],approved_ids:BTreeSet::from([id.clone()]),offline:false,attachment_read:false,writes:BTreeSet::from([WRITE_NOTES.into()])}),family:None,client_id:"fixture".into(),resource:state.resource.clone(),expires:Instant::now()+TOKEN_TTL};
        let key=hash("fixture");
        { let mut auth=state.auth.lock().unwrap(); auth.clients.insert("fixture".into(),Client{name:"fixture".into(),redirects:vec![],refresh:false}); auth.tokens.insert(key,grant.clone()); }
        let preview=plan(&state,&grant,"add_note",&json!({"id":id,"expected_revision":revision,"text":"Proposed note"})).unwrap();
        let request=MutationRequest{request_id:"req".into(),client_id:grant.client_id.clone(),client_name:"fixture".into(),scope:grant.cap.scope(),plan:preview.clone(),expires_in:120,permit:MutationPermit{state:Arc::downgrade(&state),token_hash:key,grant_id:grant.grant_id.clone(),expires:Instant::now()+WRITE_TTL,consumed:AtomicBool::new(false),sealed_plan:preview,sealed_id:"req".into(),attachment_bytes:None,stage:None,batch:None}};
        lib.delete_collection(lib.organization().unwrap().revision,&col).unwrap();
        assert_eq!(lib.load(&id).unwrap().revision,revision);
        assert!(request.apply(&mut lib).is_err());
        assert!(lib.load(&id).unwrap().notes.is_empty());
    }

    #[test]
    fn expired_tampered_and_wrong_library_mutation_permits_fail() {
        let td = tempfile::tempdir().unwrap();
        let library = Library::open(td.path().join("library")).unwrap();
        let mut lib = library;
        let id = lib.create("Target").unwrap();
        let state = make_state(
            lib.root(),
            "127.0.0.1:34344".parse().unwrap(),
            Arc::new(|_| false),
        )
        .unwrap();
        let mut cap = Capability::library();
        cap.writes.insert(WRITE_NOTES.into());
        let token_hash = hash("test token");
        let grant = AccessGrant {
            grant_id: "grant".into(),
            cap: Arc::new(cap.clone()),
            family: None,
            client_id: "fixture".into(),
            resource: state.resource.clone(),
            expires: Instant::now() + TOKEN_TTL,
        };
        {let mut auth=state.auth.lock().unwrap();auth.clients.insert("fixture".into(),Client{name:"fixture".into(),redirects:vec![],refresh:false});auth.tokens.insert(token_hash,grant.clone());}
        fn request(
            state: &Arc<ServerState>,
            grant: &AccessGrant,
            key: [u8; 32],
            id: &str,
        ) -> MutationRequest {
            let plan = MutationPlan::AddNote {
                unit_id: id.into(),
                title: "Target".into(),
                expected_revision: 1,
                text: "Not committed".into(),
            };
            MutationRequest {
                request_id: "req".into(),
                client_id: grant.client_id.clone(),
                client_name: "fixture".into(),
                scope: grant.cap.scope(),
                plan: plan.clone(),
                expires_in: 120,
                permit: MutationPermit {
                    state: Arc::downgrade(state),
                    token_hash: key,
                    grant_id: grant.grant_id.clone(),
                    expires: Instant::now() + WRITE_TTL,
                    consumed: AtomicBool::new(false),
                    sealed_plan: plan,
                    sealed_id: "req".into(),
                    attachment_bytes:None,
                    stage:None,
                    batch:None,
                },
            }
        }
        let mut expired = request(&state, &grant, token_hash, &id);
        expired.permit.expires = Instant::now() - Duration::from_secs(1);
        assert!(expired.apply(&mut lib).is_err());
        let mut tampered = request(&state, &grant, token_hash, &id);
        if let MutationPlan::AddNote { ref mut text, .. } = tampered.plan {
            *text = "Different".into();
        }
        assert!(tampered.apply(&mut lib).is_err());
        let mut other = Library::open(td.path().join("other")).unwrap();
        let wrong = request(&state, &grant, token_hash, &id);
        assert!(wrong.apply(&mut other).is_err());
        state
            .auth
            .lock()
            .unwrap()
            .tokens
            .get_mut(&token_hash)
            .unwrap()
            .expires = Instant::now() - Duration::from_secs(1);
        let expired_grant = request(&state, &grant, token_hash, &id);
        assert!(expired_grant.apply(&mut lib).is_err());
        assert!(lib.load(&id).unwrap().notes.is_empty());
        // Read-only services cannot negotiate write privileges; collection-only
        // capabilities never grant create.
        assert!(parse_capability(lib.root(), &format!("{} {}", READ_SCOPE, WRITE_NOTES)).is_ok());
        assert!(parse_capability(
            lib.root(),
            &format!(
                "{COLLECTION_PREFIX}{} {WRITE_CREATE}",
                URL_SAFE_NO_PAD.encode("Missing")
            )
        )
        .is_err());
        assert!(state.mutator.is_none()); // no native handler configured
    }
}
