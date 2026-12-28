//! Explicitly opt-in interoperability fixture. Never uses user libraries or
//! real accounts. The official JS client is installed and pinned separately.
//! The native approval callback is a synthetic, exact-bound test operator.
use anyhow::{Context,Result,ensure};
use litshop_core::{Library,Metadata};
use litshop_mcp::{ApprovalRequest,MutationPlan,MutationRequest,BatchAction,ATTACHMENT_SCOPE,WRITE_NOTES,WRITE_STAGED_ATTACHMENTS,WRITE_BATCH_METADATA};
use sha2::{Sha256,Digest};
use std::{path::PathBuf,net::TcpListener,process::Command,sync::{Arc,Mutex,mpsc,atomic::{AtomicBool,Ordering}},thread,time::Duration};

#[test]
#[ignore="Requires separately installed, verified pinned official MCP TypeScript SDK and explicit LIT_MCP_SDK_SCRIPT/NODE paths"]
fn official_sdk_loopback_native_fixture()->Result<()> {
    let script=PathBuf::from(std::env::var_os("LIT_MCP_SDK_SCRIPT").context("explicit SDK fixture script required")?);
    let node=PathBuf::from(std::env::var_os("LIT_MCP_SDK_NODE").context("explicit Node binary required")?);
    ensure!(script.is_absolute()&&script.is_file()&&node.is_absolute()&&node.is_file(),"absolute fixture paths required");
    let td=tempfile::tempdir()?;
    let mut library=Library::open(td.path().join("synthetic-library"))?;
    let mut metadata=Metadata::default();metadata.collections=vec!["SDK fixture".into()];metadata.creators=vec!["Synthetic author".into()];
    let id=library.create_with_metadata("Owned SDK interoperability witness",metadata)?;
    let second_id=library.create("Owned SDK batch secondary document")?;
    let stage_bytes=(0..512*1024+73).map(|n|(n%251) as u8).collect::<Vec<_>>();
    let stage_sha=Sha256::digest(&stage_bytes).iter().map(|b|format!("{b:02x}")).collect::<String>();
    const STAGE_OP:&str="b53c1db0-1735-4b3b-9968-1b5016a5cf22";
    const BATCH_OP:&str="bc0239f5-30de-4efd-8b54-fefe5a992312";
    let original=b"OWNED_SYNTHETIC_SDK_ATTACHMENT_V1\n";
    let file=td.path().join("sdk-owned-original.txt");std::fs::write(&file,original)?;
    library.add_attachment(&id,&file)?;
    let item=library.load(&id)?;
    let revision=item.revision;
    let uri=format!("lit://library/{id}/{revision}/attachments");
    let writer=Arc::new(Mutex::new(library));
    let root=writer.lock().unwrap().root().to_path_buf();
    let store=td.path().join("private-auth");
    let listener=TcpListener::bind("127.0.0.1:0")?;let addr=listener.local_addr()?;drop(listener);
    let resource=format!("http://{addr}/mcp");
    let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
    let guard=Stop(stop);
    let approvals=Arc::new(Mutex::new(Vec::<String>::new()));let approval_log=approvals.clone();
    let expected_resource=resource.clone();let expected_root=root.clone();
    let writer_native=writer.clone();let item_id=id.clone();let item2_id=second_id.clone();
    let expected_stage_sha=stage_sha.clone();let stage_len=stage_bytes.len() as u64;
    let (ready_tx,ready_rx)=mpsc::sync_channel(1);
    let server=thread::spawn(move||litshop_mcp::serve_mutations_with_store(
        &root,addr,stop_server,&store,
        move|r:ApprovalRequest|{
            let scopes=r.scope.split_ascii_whitespace().collect::<Vec<_>>();
            let accepted=r.client_name=="litshop SDK witness"&&r.resource==expected_resource&&r.library_root==expected_root
                &&scopes.contains(&"library:read")&&scopes.iter().all(|s|matches!(*s,"library:read"|ATTACHMENT_SCOPE|WRITE_NOTES|WRITE_STAGED_ATTACHMENTS|WRITE_BATCH_METADATA))
                &&r.collections.is_empty()&&!r.refresh_allowed;
            if accepted{approval_log.lock().unwrap().push(r.scope);}
            accepted
        },
        move|request:MutationRequest|{
            let mut lib=writer_native.lock().unwrap();
            match &request.plan{
                MutationPlan::AddNote{unit_id,expected_revision,text,..}=>{
                    ensure!(unit_id==&item_id&&*expected_revision==revision&&text=="Owned SDK native-confirmed note","unexpected fixture mutation");
                },
                MutationPlan::AddStagedAttachment{unit_id,reviewed_current_revision,client_operation_id,media_type,category,ingest,..}=>{
                    ensure!(unit_id==&item_id&&client_operation_id==STAGE_OP&&media_type=="application/octet-stream"&&category=="original"
                        &&ingest.unit_id==item_id&&ingest.expected_revision==revision+1&&ingest.file_name=="sdk-staged-original.bin"
                        &&ingest.size==stage_len&&ingest.sha256==expected_stage_sha,"unexpected staged review");
                    let m=lib.load(&item_id)?;
                    ensure!(m.revision==*reviewed_current_revision&&((m.revision==revision+1&&m.attachments.len()==1)||(m.revision==revision+2&&m.attachments.len()==2)),"unexpected preapproval library state");
                },
                MutationPlan::MetadataBatch{review}=>{
                    ensure!(review.action==BatchAction::Apply&&review.status.operation_id==BATCH_OP&&review.entries.len()==2&&review.status.terminal.is_none(),"unexpected batch review");
                    let first=review.entries.iter().find(|e|e.unit_id==item_id).context("first batch document missing")?;
                    let second=review.entries.iter().find(|e|e.unit_id==item2_id).context("second batch document missing")?;
                    let tags=first.tags.as_ref().context("exact tag review missing")?;
                    ensure!(first.expected_revision==revision+2&&first.fields.is_empty()&&tags.before.is_empty()&&tags.after==["sdk-reviewed"]
                        &&second.expected_revision==1&&second.tags.is_none()&&second.fields.len()==1&&second.fields[0].field=="publication"
                        &&second.fields[0].before.is_none()&&second.fields[0].after.as_deref()==Some("Owned SDK journal"),"unexpected batch changes");
                    ensure!(lib.load(&item_id)?.metadata.tags.is_empty()&&lib.load(&item2_id)?.metadata.publication.is_none(),"batch published prior to review");
                },
                _=>anyhow::bail!("fixture operator denies other mutations"),
            }
            request.apply(&mut lib)
        },
        move|control|{let _=ready_tx.send(control);}
    ));
    let control=ready_rx.recv_timeout(Duration::from_secs(5))?;
    let child=Command::new(&node).arg(&script).arg(&resource).arg(&id).arg(revision.to_string()).arg(&uri).arg(&second_id)
        .env_clear().env("LC_ALL","C.UTF-8").output().context("execute official SDK client")?;
    println!("SDK stdout:\n{}",String::from_utf8_lossy(&child.stdout));
    eprintln!("SDK stderr:\n{}",String::from_utf8_lossy(&child.stderr));
    let audit=control.audit(200)?;
    let rows=audit.iter().map(|e|(&e.event,&e.outcome,&e.scope)).collect::<Vec<_>>();
    println!("Owned native approval scopes: {:?}",approvals.lock().unwrap());
    println!("Owned audit summaries: {rows:?}");
    drop(guard);server.join().map_err(|_|anyhow::anyhow!("fixture server panicked"))??;
    ensure!(child.status.success(),"official SDK witness failed ({})",child.status);
    let lib=writer.lock().unwrap();
    let m=lib.load(&id)?;
    ensure!(m.notes.len()==1&&m.notes[0].text=="Owned SDK native-confirmed note"&&m.revision==revision+3,"exact native publication missing");
    ensure!(m.attachments.len()==2&&m.metadata.tags==["sdk-reviewed"],"expected one staged attachment and exact batch tags");
    let a=m.attachments.iter().find(|a|a.file_name=="sdk-staged-original.bin").context("staged original missing")?;
    ensure!(a.sha256==stage_sha&&a.size==stage_len&&std::fs::read(lib.root().join("units").join(&id).join(&a.relative_path))?==stage_bytes,"staged bytes differ");
    let second=lib.load(&second_id)?;
    ensure!(second.revision==2&&second.metadata.publication.as_deref()==Some("Owned SDK journal"),"second batch metadata differs");
    lib.verify_unit(&id)?;lib.verify_unit(&second_id)?;
    ensure!(approvals.lock().unwrap().len()==5,"expected initial read + four distinct step-up approvals");
    ensure!(audit.iter().filter(|a|a.event=="add_note"&&a.outcome=="committed").count()==1,"expected one audited native note");
    ensure!(audit.iter().filter(|a|a.event=="attachment_stage_commit"&&a.outcome=="committed").count()==2,"expected approved stage and exact historical retry");
    ensure!(audit.iter().filter(|a|a.event=="metadata_batch_apply"&&a.outcome=="batch_unit_authorized").count()==4,"expected preflight plus commit authorization for both batch documents");
    Ok(())
}
