//! MCP boundary for Core's recoverable independent metadata revisions. A
//! remote status never contains the private immutable plan or native paths.
use super::*;
use litshop_core::{MetadataChange, MetadataEditBatchStatus, MetadataEditState, METADATA_EDIT_BATCH_MAX};
pub const WRITE_BATCH_METADATA:&str="item:write:batch_metadata";

const APPLY:&str="metadata_batch_apply";
const STATUS:&str="metadata_batch_status";
const RESUME:&str="metadata_batch_resume";
const ABORT:&str="metadata_batch_abort";
const MAX_REVIEW_BYTES:usize=96*1024;
// Bound retained before/after snapshots as they are accumulated, before
// asking Core to compute its (also bounded) full plan digest.
const MAX_PRIVATE_CHANGE_BYTES:usize=3*1024*1024;

pub(super) fn is_tool(tool:&str)->bool{matches!(tool,APPLY|STATUS|RESUME|ABORT)}
pub(super) fn is_status(tool:&str)->bool{tool==STATUS}

#[derive(Debug,Clone,Serialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum BatchAction { Apply, Resume, Abort }
impl BatchAction {
    pub(super) fn tool(&self)->&'static str{match self{Self::Apply=>APPLY,Self::Resume=>RESUME,Self::Abort=>ABORT}}
}
#[derive(Debug,Clone,Serialize)]
pub struct BatchTagChange{pub before:Vec<String>,pub after:Vec<String>}
#[derive(Debug,Clone,Serialize)]
pub struct BatchReviewEntry{
    pub unit_id:String,
    pub title:String,
    pub expected_revision:u64,
    pub fields:Vec<FieldChange>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub tags:Option<BatchTagChange>,
}
#[derive(Debug,Clone,Serialize)]
pub struct BatchReview{
    pub action:BatchAction,
    pub status:MetadataEditBatchStatus,
    pub entries:Vec<BatchReviewEntry>,
    pub accept_equivalent:bool,
    // Fixed review text: independent transactions; abort never reverts.
    pub completion_model:&'static str,
}
pub(super) struct SealedBatch{
    internal_id:String,
    review:BatchReview,
    changes:Vec<MetadataChange>,
}

fn operation_id(p:&Value)->Result<String>{
    let id=p.get("operation_id").and_then(Value::as_str).context("batch operation UUID required")?;
    anyhow::ensure!(id.len()==36&&id.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_digit()||matches!(b,b'a'..=b'f')}),"canonical lowercase operation UUID required");
    Ok(id.into())
}
fn digest(p:&Value)->Result<String>{
    let d=p.get("plan_sha256").and_then(Value::as_str).context("batch plan digest required")?;
    anyhow::ensure!(d.len()==64&&d.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')),"invalid plan digest");
    Ok(d.into())
}
/// Domain-separated deterministic UUID (RFC9562 custom v8 bits). Client IDs
/// survive OAuth refresh/restart but are never supplied by MCP parameters.
fn internal_id(client:&str,operation:&str)->String{
    let mut h=Sha256::new();h.update(b"lit-mcp-metadata-batch-v1\0");h.update((client.len() as u64).to_be_bytes());h.update(client.as_bytes());h.update(operation.as_bytes());
    let mut bytes:[u8;16]=h.finalize()[..16].try_into().expect("fixed hash size");
    bytes[6]=(bytes[6]&0x0f)|0x80;bytes[8]=(bytes[8]&0x3f)|0x80;
    let s=hex(&bytes);
    format!("{}-{}-{}-{}-{}",&s[..8],&s[8..12],&s[12..16],&s[16..20],&s[20..32])
}
fn external_status(mut status:MetadataEditBatchStatus,id:&str)->MetadataEditBatchStatus{status.operation_id=id.into();status}
fn require_scope(grant:&AccessGrant)->Result<()>{
    anyhow::ensure!(grant.cap.library&&grant.cap.writes.contains(WRITE_BATCH_METADATA),"batch requires whole-library and explicit batch scope");Ok(())
}
fn preview_entry(reader:&LibraryReader,p:&Value)->Result<MetadataChange>{
    only_keys(p,&["id","expected_revision","fields","add_tags","remove_tags"])?;
    let id=p.get("id").and_then(Value::as_str).filter(|s|valid_item_id(s)).context("item ID required")?;
    let expected_revision=p.get("expected_revision").and_then(Value::as_u64).filter(|r|*r>0&&*r<u64::MAX).context("expected revision required")?;
    let m=reader.load(id)?;
    anyhow::ensure!(!m.deleted&&m.revision==expected_revision,"item unavailable or revision changed");
    let mut after=m.metadata.clone();let mut after_title=m.title.clone();
    if let Some(fields)=p.get("fields"){
        only_keys(fields,&["title","doi","date","publication","url","abstract_text"])?;
        for key in fields.as_object().expect("validated object").keys(){
            let max=match key.as_str(){"date"=>256,"abstract_text"=>64*1024,_=>8192};
            let v=text_field(fields,key,max)?;
            match key.as_str(){
                "title"=>{after_title=v.filter(|s|!s.trim().is_empty()).context("title cannot be cleared")?;},
                "doi"=>after.doi=v,
                "date"=>after.date=v,
                "publication"=>after.publication=v,
                "abstract_text"=>after.abstract_text=v,
                "url"=>{
                    anyhow::ensure!(!m.metadata.url.as_deref().is_some_and(|s|!s.is_empty()&&!crate::public_item_url(s)),"hidden native URL needs native editing");
                    after.url=optional_url(v)?;
                }
                _=>unreachable!()
            }
        }
    }
    let add=list_field(p,"add_tags",128)?;
    let remove=list_field(p,"remove_tags",128)?;
    anyhow::ensure!(!add.iter().any(|t|remove.contains(t)),"same tag added and removed");
    if !add.is_empty()||!remove.is_empty(){
        let mut tags=m.metadata.tags.iter().cloned().collect::<BTreeSet<_>>();
        let before=tags.clone();for tag in remove{tags.remove(&tag);}tags.extend(add);
        anyhow::ensure!(tags.len()<=512,"tag limit exceeded");
        // Preserve existing ordering/duplicates if there was no effective
        // change, rather than rewriting metadata not actually requested.
        if tags!=before{after.tags=tags.into_iter().collect();}
    }
    anyhow::ensure!(after_title!=m.title||after!=m.metadata,"no effective batch changes");
    Ok(MetadataChange{id:m.id,expected_revision,before_title:m.title,after_title,before:m.metadata,after})
}
/// Reconstruct the exact allowed visible diff and assert that cloning before
/// and applying those visible changes reproduces the full intended metadata.
fn review_entry(c:&MetadataChange)->Result<BatchReviewEntry>{
    let mut rebuilt=c.before.clone();let mut fields=Vec::new();
    if c.before_title!=c.after_title{
        anyhow::ensure!(!c.after_title.trim().is_empty()&&c.after_title.len()<=8192&&!c.after_title.contains('\0'),"invalid reviewed title");
        fields.push(FieldChange{field:"title".into(),before:Some(c.before_title.clone()),after:Some(c.after_title.clone())});
    }
    macro_rules! field{($key:ident,$limit:expr)=>{
        if c.before.$key!=c.after.$key{
            anyhow::ensure!(c.after.$key.as_ref().is_none_or(|s|s.len()<=$limit&&!s.contains('\0')),"invalid reviewed metadata");
            fields.push(FieldChange{field:stringify!($key).into(),before:c.before.$key.clone(),after:c.after.$key.clone()});
            rebuilt.$key=c.after.$key.clone();
        }
    }}
    field!(doi,8192);field!(date,256);field!(publication,8192);field!(abstract_text,64*1024);
    if c.before.url!=c.after.url{
        anyhow::ensure!(!c.before.url.as_deref().is_some_and(|s|!s.is_empty()&&!crate::public_item_url(s)),"hidden native URL cannot be reviewed remotely");
        anyhow::ensure!(c.after.url.as_ref().is_none_or(|s|s.len()<=8192&&!s.contains('\0')),"invalid reviewed URL");
        optional_url(c.after.url.clone())?;field!(url,8192);
    }
    let tags=if c.before.tags!=c.after.tags{
        anyhow::ensure!(c.after.tags.len()<=512,"tag limit exceeded");
        // Existing native tags may be arbitrary and unchanged, but every
        // newly introduced tag must satisfy the public input policy.
        anyhow::ensure!(c.after.tags.iter().filter(|t|!c.before.tags.contains(t)).all(|t|!t.trim().is_empty()&&t.len()<=1024&&!t.chars().any(char::is_control)),"invalid reviewed tags");
        rebuilt.tags=c.after.tags.clone();Some(BatchTagChange{before:c.before.tags.clone(),after:c.after.tags.clone()})
    }else{None};
    anyhow::ensure!(rebuilt==c.after&&(!fields.is_empty()||tags.is_some()),"batch contains unreviewed or no-op metadata changes");
    Ok(BatchReviewEntry{unit_id:c.id.clone(),title:c.before_title.clone(),expected_revision:c.expected_revision,fields,tags})
}

pub(super) fn plan(s:&ServerState,grant:&AccessGrant,tool:&str,p:&Value)->Result<(MutationPlan,SealedBatch)>{
    require_scope(grant)?;
    let id=operation_id(p)?;let internal_id=internal_id(&grant.client_id,&id);
    let reader=LibraryReader::open(&s.root)?;
    let (action,status,changes,accept_equivalent)=match tool{
        APPLY=>{
            only_keys(p,&["operation_id","items"])?;
            let items=p.get("items").and_then(Value::as_array).context("batch items required")?;
            anyhow::ensure!((1..=METADATA_EDIT_BATCH_MAX).contains(&items.len()),"batch item limit");
            let mut changes=Vec::with_capacity(items.len());let mut retained=0usize;
            let mut ids=BTreeSet::new();
            for p in items{
                let change=preview_entry(&reader,p)?;
                anyhow::ensure!(ids.insert(change.id.clone()),"duplicate batch item");
                retained=retained.checked_add(serde_json::to_vec(&change)?.len()).context("batch plan size overflow")?;
                anyhow::ensure!(retained<=MAX_PRIVATE_CHANGE_BYTES,"batch plan exceeds private size limit; use smaller batches");
                changes.push(change);
            }
            let status=reader.preview_metadata_edit_batch(&internal_id,&changes)?;
            (BatchAction::Apply,status,changes,false)
        }
        RESUME|ABORT=>{
            only_keys(p,if tool==RESUME{&["operation_id","plan_sha256","accept_equivalent"][..]}else{&["operation_id","plan_sha256"][..]})?;
            let accept_equivalent=match p.get("accept_equivalent"){None=>false,Some(v)=>v.as_bool().context("accept_equivalent must be boolean")?};
            let (status,changes)=reader.review_metadata_edit_batch(&internal_id)?;
            anyhow::ensure!(status.plan_sha256==digest(p)?,"batch digest changed");
            anyhow::ensure!(status.terminal.is_none(),"batch is terminal; inspect its receipt");
            if tool==RESUME{
                anyhow::ensure!(!status.entries.iter().any(|e|e.state==MetadataEditState::Conflict),"batch has a conflict; abort remaining entries");
                anyhow::ensure!(accept_equivalent||!status.entries.iter().any(|e|e.state==MetadataEditState::ObservedExactAfter),"explicit acceptance of equivalent evidence required");
            }
            (if tool==RESUME{BatchAction::Resume}else{BatchAction::Abort},status,changes,accept_equivalent)
        }
        _=>bail!("unknown batch mutation"),
    };
    let review=BatchReview{action,status:external_status(status,&id),entries:changes.iter().map(review_entry).collect::<Result<Vec<_>>>()?,accept_equivalent,
        completion_model:"Independent document commits; partial completion is possible. Abort stops remaining work and never reverts committed revisions."};
    anyhow::ensure!(serde_json::to_vec_pretty(&review)?.len()<=MAX_REVIEW_BYTES,"batch review exceeds native limit; use smaller batches");
    Ok((MutationPlan::MetadataBatch{review:review.clone()},SealedBatch{internal_id,review,changes}))
}

/// The status is verified from Core authority history, not copied from the
/// client. Revalidate live grant and library identity after all reads and
/// durably audit before returning data. Errors are sanitized at the RPC layer.
pub(super) fn status(s:&ServerState,grant:&AccessGrant,key:[u8;32],p:&Value)->Result<Value>{
    require_scope(grant)?;only_keys(p,&["operation_id"])?;let id=operation_id(p)?;
    let status=LibraryReader::open(&s.root)?.inspect_metadata_edit_batch(&internal_id(&grant.client_id,&id))?;
    let body=serde_json::to_value(external_status(status,&id))?;
    let mut auth=s.auth.lock().map_err(|_|anyhow::anyhow!("authorization lock failed"))?;
    anyhow::ensure!(auth.verify_library()&&grant_matches(s,&auth,&key,grant),"batch authorization changed");
    auth.audit(&grant.client_id,STATUS,"success",&grant.cap.scope())?;
    anyhow::ensure!(grant_matches(s,&auth,&key,grant),"batch authorization changed before release");
    Ok(body)
}
fn auth_guard<'a>(s:&'a ServerState,request:&MutationRequest)->Result<std::sync::MutexGuard<'a,AuthState>>{
    let mut auth=s.auth.lock().map_err(|_|anyhow::anyhow!("authorization lock failed"))?;
    auth.prune();
    anyhow::ensure!(Instant::now()<request.permit.expires&&auth.verify_library(),"batch authorization unavailable");
    let g=live_grant(s,&auth,&request.permit.token_hash).context("batch grant revoked or expired")?;
    require_scope(g)?;
    anyhow::ensure!(g.grant_id==request.permit.grant_id&&request.client_id==g.client_id&&request.scope==g.cap.scope()&&auth.clients.get(&g.client_id).is_some_and(|c|c.name==request.client_name),"batch review identity or scope changed");
    Ok(auth)
}
pub(super) fn apply(s:&ServerState,request:&MutationRequest,library:&mut Library,batch:&SealedBatch)->Result<MutationResult>{
    let review=&batch.review;let reader=LibraryReader::open(library.root())?;
    let tool=review.action.tool();
    let scope=request.scope.as_str();let client=request.client_id.as_str();
    // Fresh native approval; no Core journal creation before it. Re-prove
    // exact plan identity/status from authority, not the public preview.
    drop(auth_guard(s,request)?);
    let (status,changes)=if review.action==BatchAction::Apply{
        (reader.preview_metadata_edit_batch(&batch.internal_id,&batch.changes)?,batch.changes.clone())
    }else{reader.review_metadata_edit_batch(&batch.internal_id)?};
    anyhow::ensure!(external_status(status,&review.status.operation_id)==review.status&&changes==batch.changes,"batch preview changed after review");
    anyhow::ensure!(review.action!=BatchAction::Apply||!reader.metadata_edit_batch_exists(&batch.internal_id)?,"batch operation exists");
    // Fresh authorization and audit immediately before a journal mutation,
    // holding the guard only through publication of that marker. Read-only
    // verification of all units does not hold the auth mutex.
    let approve=||->Result<_>{
        let mut auth=auth_guard(s,request)?;
        auth.audit(client,tool,"native_approved",scope)?;Ok(auth)
    };
    let result=match review.action{
        BatchAction::Apply=>{
            let status=library.prepare_metadata_edit_batch_guarded(&batch.internal_id,&batch.changes,Some(&review.status.plan_sha256),approve)?;
            anyhow::ensure!(external_status(status,&review.status.operation_id)==review.status,"new batch journal differs from approved plan");
            resume(s,request,library,batch)
        }
        BatchAction::Resume=>{
            drop(approve()?);resume(s,request,library,batch)
        }
        BatchAction::Abort=>library.abort_metadata_edit_batch_guarded(&batch.internal_id,&review.status.plan_sha256,approve),
    };
    let status=match result{
        Ok(status)=>status,
        Err(e)=>{
            // Prior units may already be committed. The RPC failure is generic,
            // and the caller can use scoped status with a live grant to recover.
            return Err(e)
        }
    };
    let status=external_status(status,&review.status.operation_id);
    let mut auth=auth_guard(s,request)?;
    auth.audit(client,tool,if status.terminal.is_some(){"batch_terminal"}else{"batch_partial"},scope)?;
    // One last grant/expiry check before release; no disclosure after revoke.
    anyhow::ensure!(Instant::now()<request.permit.expires&&live_grant(s,&auth,&request.permit.token_hash).is_some(),"batch authorization expired before release");
    Ok(MutationResult{unit_id:String::new(),revision:0,operation:tool.into(),warnings:vec![],attachment:None,batch:Some(status),request_id:request.request_id.clone()})
}
fn resume(s:&ServerState,request:&MutationRequest,lib:&mut Library,batch:&SealedBatch)->Result<MetadataEditBatchStatus>{
    let scope=request.scope.as_str();let client=request.client_id.as_str();
    let reader=LibraryReader::open(lib.root())?;
    lib.resume_metadata_edit_batch_guarded(&batch.internal_id,&batch.review.status.plan_sha256,batch.review.accept_equivalent,|change|{
        let mut auth=auth_guard(s,request)?;
        if let Some(change)=change{
            let grant=live_grant(s,&auth,&request.permit.token_hash).context("batch grant unavailable")?;
            let current=reader.load(&change.id)?;
            anyhow::ensure!(grant.cap.permits_live(reader.root(),&current)&&current.revision==change.expected_revision,"batch item authorization or revision changed");
            auth.audit(client,batch.review.action.tool(),"batch_unit_authorized",scope)?;
        }else{auth.audit(client,batch.review.action.tool(),"batch_terminal_authorized",scope)?;}
        Ok(auth)
    })
}
pub(super) fn tool_definitions(cap:&Capability)->Vec<Value>{
    if !cap.library||!cap.writes.contains(WRITE_BATCH_METADATA){return vec![]}
    let id=json!({"type":"string","minLength":36,"maxLength":36});
    let digest=json!({"type":"string","minLength":64,"maxLength":64});
    let item=json!({"type":"object","properties":{"id":{"type":"string","maxLength":128},"expected_revision":{"type":"integer","minimum":1},"fields":{"type":"object","properties":{"title":{"type":"string"},"doi":{"type":["string","null"]},"date":{"type":["string","null"]},"publication":{"type":["string","null"]},"url":{"type":["string","null"]},"abstract_text":{"type":["string","null"]}},"additionalProperties":false},"add_tags":{"type":"array","items":{"type":"string"},"maxItems":128},"remove_tags":{"type":"array","items":{"type":"string"},"maxItems":128}},"required":["id","expected_revision"],"additionalProperties":false});
    vec![
        json!({"name":APPLY,"description":"Propose 1–32 exact-revision metadata changes. A fresh native approval is required. Independent document commits, never all-or-nothing. Use a new canonical lowercase operation UUID; after interruption inspect status with the same UUID instead of resubmitting.","inputSchema":{"type":"object","properties":{"operation_id":id,"items":{"type":"array","items":item,"minItems":1,"maxItems":METADATA_EDIT_BATCH_MAX}},"required":["operation_id","items"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false}}),
        json!({"name":STATUS,"description":"Read this OAuth client's verified batch receipt, including per-item status and plan digest. Does not return private plan contents or modify metadata.","inputSchema":{"type":"object","properties":{"operation_id":id},"required":["operation_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
        json!({"name":RESUME,"description":"Request fresh native approval to resume the exact stored plan digest. Committed revisions never replay. Explicitly acknowledge observed equivalent history if required; inspect and repair projection before resuming.","inputSchema":{"type":"object","properties":{"operation_id":id,"plan_sha256":digest,"accept_equivalent":{"type":"boolean","default":false}},"required":["operation_id","plan_sha256"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":true}}),
        json!({"name":ABORT,"description":"Request fresh native approval to abort only pending work for the exact stored plan. Committed revisions are never reverted.","inputSchema":{"type":"object","properties":{"operation_id":id,"plan_sha256":digest},"required":["operation_id","plan_sha256"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true}})
    ]
}
