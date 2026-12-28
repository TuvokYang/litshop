//! Scoped MCP staging transport. Nothing here publishes a library resource
//! except an exact, one-shot native review applied through the Core writer.
//! Grant IDs (not access-token contents) bind durable staging across refresh;
//! new/revoked grants cannot adopt another grant's bytes or operation ID.
use super::*;
use crate::staged_upload::{StageBinding,StageSpec,StageStatus,StageStore,STAGE_CHUNK_BYTES,MAX_STAGED_BYTES};
use base64::engine::general_purpose::STANDARD;
pub const WRITE_STAGED_ATTACHMENTS:&str="item:write:attachments:staged";
const TOOLS:&[&str]=&[
    "attachment_stage_begin","attachment_stage_chunk","attachment_stage_status",
    "attachment_stage_commit","attachment_stage_abort",
];
pub(crate) fn is_tool(n:&str)->bool{TOOLS.contains(&n)}
pub(super) struct SealedStage{
    store:StageStore,binding:StageBinding,status:StageStatus,
}
fn checked_auth<'a>(s:&'a ServerState,grant:&AccessGrant,key:&[u8;32])->Result<std::sync::MutexGuard<'a,AuthState>>{
    let mut auth=s.auth.lock().map_err(|_|anyhow::anyhow!("authorization unavailable"))?;
    auth.prune();
    anyhow::ensure!(!s.stopping.load(Ordering::Acquire)&&auth.verify_library()&&grant_matches(s,&auth,key,grant)&&grant.cap.writes.contains(WRITE_STAGED_ATTACHMENTS),"staged grant unavailable");
    Ok(auth)
}
fn owner(grant:&AccessGrant)->StageBinding{
    StageBinding{client_id:grant.client_id.clone(),grant_id:grant.grant_id.clone()}
}
fn current_item(s:&ServerState,grant:&AccessGrant,id:&str)->Result<UnitManifest>{
    anyhow::ensure!(valid_item_id(id)&&(grant.cap.library||grant.cap.approved_ids.contains(id)),"staged target outside scope");
    let reader=LibraryReader::open(&s.root)?;
    let item=reader.load(id)?;
    anyhow::ensure!(grant.cap.permits_live(&s.root,&item),"staged target outside live scope");
    Ok(item)
}
fn stage_store(s:&ServerState,grant:&AccessGrant,key:&[u8;32])->Result<StageStore>{
    let(base,ns)={
        let auth=checked_auth(s,grant,key)?;
        auth.store.as_ref().context("staged upload needs durable authorization")?.stage_location()?
    };
    // Private DB opening/expiry sweep may contend with the bounded writer;
    // keep it outside the authorization mutex.
    StageStore::open(&base,&ns)
}
/// No client credential is needed for internal expiry housekeeping. Never
/// create a new staging database if staging has not been used on this device.
pub(crate) fn cleanup_existing(s:&ServerState)->Result<()>{
    let(base,ns)={
        let auth=s.auth.lock().map_err(|_|anyhow::anyhow!("authorization unavailable"))?;
        let Some(store)=&auth.store else{return Ok(())};
        store.stage_location()?
    };
    match std::fs::symlink_metadata(base.join("mcp-attachment-stages-v1.db")){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(()),
        Err(e)=>return Err(e.into()),
        Ok(_)=>{},
    }
    if !s.stopping.load(Ordering::Acquire){let _=StageStore::open(&base,&ns)?.cleanup()?;}
    Ok(())
}
fn required_text<'a>(p:&'a Value,k:&str,max:usize)->Result<&'a str>{
    p.get(k).and_then(Value::as_str).filter(|v|!v.is_empty()&&v.len()<=max&&!v.chars().any(char::is_control)).context("invalid staged argument")
}
fn sha<'a>(p:&'a Value,k:&str)->Result<&'a str>{
    let v=required_text(p,k,64)?;
    anyhow::ensure!(v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid digest");
    Ok(v)
}
fn stage_id(p:&Value)->Result<&str>{required_text(p,"stage_id",128)}
fn status_result(st:&StageStatus)->Result<Value>{
    Ok(json!({"stage":serde_json::to_value(st)?,"chunk_size":STAGE_CHUNK_BYTES,
        "max_size":MAX_STAGED_BYTES,
        "note":"Staging is private and has not itself committed an attachment. Only a native-approved commit publishes a library revision."}))
}
fn begin_spec(args:&Value)->Result<StageSpec>{
    only_keys(args,&["id","expected_revision","operation_id","file_name","size","sha256"])?;
    let id=required_text(args,"id",128)?;
    anyhow::ensure!(valid_item_id(id),"invalid item id");
    let rev=args.get("expected_revision").and_then(Value::as_u64).filter(|v|*v>0).context("invalid revision")?;
    let name=required_text(args,"file_name",255)?;
    let media=litshop_core::original_attachment_media_type(name)?;
    let size=args.get("size").and_then(Value::as_u64).filter(|v|*v>0&&*v<=MAX_STAGED_BYTES).context("invalid attachment size")?;
    Ok(StageSpec{operation_id:required_text(args,"operation_id",36)?.into(),unit_id:id.into(),
        expected_revision:rev,file_name:name.into(),media_type:media,size,sha256:sha(args,"sha256")?.into()})
}
fn decode_chunk(args:&Value)->Result<(u64,Vec<u8>,&str)>{
    only_keys(args,&["stage_id","offset","data_base64","sha256"])?;
    let offset=args.get("offset").and_then(Value::as_u64).context("invalid chunk offset")?;
    let data=required_text(args,"data_base64",STAGE_CHUNK_BYTES.div_ceil(3)*4)?;
    let bytes=STANDARD.decode(data)?;
    anyhow::ensure!(!bytes.is_empty()&&bytes.len()<=STAGE_CHUNK_BYTES&&STANDARD.encode(&bytes)==data,"noncanonical or oversized chunk");
    let digest=sha(args,"sha256")?;
    anyhow::ensure!(hex(&Sha256::digest(&bytes))==digest,"chunk digest differs");
    Ok((offset,bytes,digest))
}
pub(super) fn dispatch(s:&Arc<ServerState>,grant:&AccessGrant,key:[u8;32],tool:&str,args:&Value)->Result<Value>{
    let result=dispatch_inner(s,grant,key,tool,args);
    if result.is_err(){
        if let Ok(mut auth)=s.auth.lock(){let _=auth.audit(&grant.client_id,tool,"denied_or_failed",&grant.cap.scope());}
    }
    result
}
fn dispatch_inner(s:&Arc<ServerState>,grant:&AccessGrant,key:[u8;32],tool:&str,args:&Value)->Result<Value>{
    anyhow::ensure!(is_tool(tool)&&s.mutator.is_some(),"staging unavailable");
    // Validate exact schema before allocating private file metadata where practical.
    let spec=if tool=="attachment_stage_begin"{Some(begin_spec(args)?)}else{
        let _=stage_id(args)?;
        if tool!="attachment_stage_chunk"{only_keys(args,&["stage_id"])?;}
        None
    };
    let chunk=if tool=="attachment_stage_chunk"{Some(decode_chunk(args)?)}else{None};
    let store=stage_store(s,grant,&key)?;
    let binding=owner(grant);
    if tool=="attachment_stage_commit"{return request_commit(s,grant,key,store,binding,stage_id(args)?);}
    // Serialize authorization/revocation against bounded private staging DB
    // updates, not against full-file verification or native confirmation.
    let mut auth=checked_auth(s,grant,&key)?;
    let (result,unit)=if let Some(spec)=spec{
        let current=current_item(s,grant,&spec.unit_id)?;
        // A lost stage_id can be recovered by the same bound operation
        // after a commit advanced the head. No stale new reservation is made.
        let status=if current.revision==spec.expected_revision{store.begin(&binding,&spec)?}
            else{store.resume_existing(&binding,&spec)?.context("staged target revision changed")?};
        (status_result(&status)?,spec.unit_id)
    }else{
        let id=stage_id(args)?;
        let before=store.status(&binding,id)?;
        current_item(s,grant,&before.spec.unit_id)?;
        let result=match tool{
            "attachment_stage_status"=>status_result(&before)?,
            "attachment_stage_chunk"=>{
                let(offset,bytes,digest)=chunk.context("missing decoded chunk")?;
                status_result(&store.append(&binding,id,offset,&bytes,digest)?)?
            },
            "attachment_stage_abort"=>{
                store.discard(&binding,id)?;
                json!({"stage_id":id,"discarded":true,"note":"Only private staged bytes were discarded. Any already committed library revision is unchanged."})
            },
            _=>bail!("unknown staged tool"),
        };
        (result,before.spec.unit_id)
    };
    // Native collection membership/revision may change without the auth mutex.
    // Revalidate live scope at the private response release point.
    anyhow::ensure!(auth.verify_library(),"staged release denied");
    current_item(s,grant,&unit)?;
    anyhow::ensure!(auth.verify_library()&&grant_matches(s,&auth,&key,grant)&&!s.stopping.load(Ordering::Acquire),"staged release denied");
    auth.audit(&grant.client_id,tool,"success",&grant.cap.scope())?;
    Ok(result)
}
fn request_commit(s:&Arc<ServerState>,grant:&AccessGrant,key:[u8;32],store:StageStore,binding:StageBinding,id:&str)->Result<Value>{
    let callback=s.mutator.as_ref().context("native write handling disabled")?.clone();
    let count=s.active_mutations.fetch_add(1,Ordering::AcqRel);
    struct Active<'a>(&'a AtomicUsize);
    impl Drop for Active<'_>{fn drop(&mut self){self.0.fetch_sub(1,Ordering::AcqRel);}}
    let _active=Active(&s.active_mutations);
    anyhow::ensure!(count<MAX_PENDING_WRITES,"too many pending native mutation approvals");
    {
        let _auth=checked_auth(s,grant,&key)?;
        let before=store.status(&binding,id)?;
        current_item(s,grant,&before.spec.unit_id)?;
    }
    // Full staged hash is checked by the backend without blocking grant
    // revocations. No native mutation has been authorized or attempted yet.
    let status=store.finalize(&binding,id)?;
    anyhow::ensure!(status.ready&&status.received==status.spec.size&&status.category=="original","staging verification incomplete");
    let request_id=secret();
    let current={
        let _auth=checked_auth(s,grant,&key)?;
        current_item(s,grant,&status.spec.unit_id)?
    };
    // Core preparation can verify historical resource digests. It does not
    // write library authority; release the authorization lock while reading.
    let live=grant.cap.live_collection_keys(&s.root);
    let reader=LibraryReader::open(&s.root)?;
    let ingest=reader.prepare_staged_attachment_ingest_exact(&status.core_operation_id,&status.spec.unit_id,
        status.spec.expected_revision,&status.spec.file_name,status.spec.size,&status.spec.sha256,
        (!grant.cap.library).then_some(&grant.cap.approved_ids),(!grant.cap.library).then_some(&live))?;
    let (plan,client_name)={
        let mut auth=checked_auth(s,grant,&key)?;
        anyhow::ensure!(current_item(s,grant,&status.spec.unit_id)?==current,"staged target changed during preparation");
        anyhow::ensure!(store.status(&binding,&status.stage_id)?==status,"staged payload changed during preparation");
        let plan=MutationPlan::AddStagedAttachment{unit_id:current.id,title:current.title,reviewed_current_revision:current.revision,
            stage_id:status.stage_id.clone(),client_operation_id:status.spec.operation_id.clone(),media_type:status.spec.media_type.clone(),category:status.category.clone(),ingest};
        auth.audit(&grant.client_id,"attachment_stage_commit","native_pending",&grant.cap.scope())?;
        let name=auth.clients.get(&grant.client_id).context("staging client unavailable")?.name.clone();
        (plan,name)
    };
    let unit=status.spec.unit_id.clone();
    let user_operation=status.spec.operation_id.clone();
    let stage_id=status.stage_id.clone();
    let request=MutationRequest{
        request_id:request_id.clone(),client_id:grant.client_id.clone(),client_name,
        scope:grant.cap.scope(),plan:plan.clone(),expires_in:WRITE_TTL.as_secs(),
        permit:MutationPermit{state:Arc::downgrade(s),token_hash:key,grant_id:grant.grant_id.clone(),
            expires:Instant::now()+WRITE_TTL,consumed:AtomicBool::new(false),sealed_plan:plan,sealed_id:request_id.clone(),
            attachment_bytes:None,stage:Some(SealedStage{store,binding,status}),batch:None},
    };
    // The native callback may block while the operator reviews. No grant
    // mutex or SQLite snapshot is held across the human confirmation.
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||callback(request)))
        .map_err(|_|anyhow::anyhow!("native approval unavailable"))??;
    anyhow::ensure!(result.request_id==request_id,"native staged result does not match request");
    // A revoke after committing is not a rollback and must not leak the
    // receipt to a newly unauthorized caller. Native audit retains truth.
    let mut auth=checked_auth(s,grant,&key)?;
    current_item(s,grant,&unit)?;
    auth.audit(&grant.client_id,"attachment_stage_commit","receipt_released",&grant.cap.scope())?;
    let mut output=serde_json::to_value(result)?;
    output["stage_id"]=json!(stage_id);
    output["client_operation_id"]=json!(user_operation);
    Ok(output)
}
pub(super) fn apply(lib:&mut Library,plan:&MutationPlan,request_id:&str,stage:&SealedStage,grant:&AccessGrant)->Result<MutationResult>{
    let MutationPlan::AddStagedAttachment{unit_id,stage_id,client_operation_id,media_type,category,ingest,..}=plan else{bail!("staged permit mismatch")};
    let status=&stage.status;
    anyhow::ensure!(stage.binding.client_id==grant.client_id&&stage.binding.grant_id==grant.grant_id
        &&status.ready&&status.received==status.spec.size&&status.stage_id==*stage_id
        &&status.spec.unit_id==*unit_id&&status.spec.operation_id==*client_operation_id
        &&status.spec.media_type==*media_type&&status.category==*category&&category=="original"
        &&ingest.unit_id==*unit_id&&ingest.expected_revision==status.spec.expected_revision
        &&ingest.operation_id==status.core_operation_id&&ingest.size==status.spec.size
        &&ingest.sha256==status.spec.sha256&&ingest.file_name==status.spec.file_name,"staged review identity differs");
    // Caller (MutationRequest::apply) already holds the live grant mutex
    // and validated exact native preview, library identity and current scope.
    // Backend owns a stable read snapshot; an abort/changed stage cannot
    // replace sealed bytes even if it runs on another connection.
    let reader=stage.store.verified_reader(&stage.binding,status)?;
    let attachment=lib.commit_staged_attachment_ingest(ingest,reader)?;
    let warnings=if attachment.index_ready{vec![]}else{vec!["Attachment revision committed; reconcile local index.".into()]};
    Ok(MutationResult{unit_id:unit_id.clone(),revision:attachment.committed_revision,
        operation:"attachment_stage_commit".into(),warnings,attachment:Some(attachment),batch:None,request_id:request_id.into()})
}
pub(super) fn tool_definitions()->Vec<Value>{
    let stage=json!({"type":"string","maxLength":128});
    let sha=json!({"type":"string","minLength":64,"maxLength":64,"pattern":"^[0-9a-f]{64}$"});
    vec![
        json!({"name":"attachment_stage_begin","description":"Create or resume a private immutable-original upload proposal for one currently authorized literature item. Use an exact current revision and client UUID; up to 512 MiB, chunks of 512 KiB (last may be smaller). No library changes. Retain returned stage_id for status and commit.","inputSchema":{"type":"object","properties":{"id":{"type":"string","maxLength":128},"expected_revision":{"type":"integer","minimum":1},"operation_id":{"type":"string","minLength":36,"maxLength":36},"file_name":{"type":"string","maxLength":255},"size":{"type":"integer","minimum":1,"maximum":MAX_STAGED_BYTES},"sha256":sha},"required":["id","expected_revision","operation_id","file_name","size","sha256"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true}}),
        json!({"name":"attachment_stage_chunk","description":"Append one canonical Base64 chunk to your own stage at its returned received offset; exact duplicate retries are allowed. Provide lowercase SHA-256 of this chunk. No library changes.","inputSchema":{"type":"object","properties":{"stage_id":stage,"offset":{"type":"integer","minimum":0},"data_base64":{"type":"string","maxLength":STAGE_CHUNK_BYTES.div_ceil(3)*4},"sha256":sha},"required":["stage_id","offset","data_base64","sha256"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true}}),
        json!({"name":"attachment_stage_status","description":"Get your own private stage's progress, expiry and exact proposed metadata; ready is not a committed library revision.","inputSchema":{"type":"object","properties":{"stage_id":stage},"required":["stage_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
        json!({"name":"attachment_stage_commit","description":"Verify the entire staged digest and request native approval of the exact attachment. Every commit/replay needs a fresh user confirmation. On an uncertain outcome retry the same stage before expiry; Core exact historical receipts prevent duplicate revisions. No path or external fetch.","inputSchema":{"type":"object","properties":{"stage_id":stage},"required":["stage_id"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true}}),
        json!({"name":"attachment_stage_abort","description":"Discard your private staged payload only; never remove or roll back any committed library revision. Expired stages are swept on startup and periodically while the service runs.","inputSchema":{"type":"object","properties":{"stage_id":stage},"required":["stage_id"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":true}}),
    ]
}
