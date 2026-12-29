//! Real SQLite/library receipt verification via actual Native ACP and strict
//! XML, plus original mutation and live authorization checks. Synthetic only.
#![cfg(unix)]
use anyhow::{bail,ensure,Context,Result};
use litshop_core::{AgentSourceLocator,AgentSourceSelection,AnnotationInput,Library,LibraryReader,Metadata};
use litshop_plugins::{
    acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup},
    evidence_receipt_wire::TOOL,
    research_xml::{parse_tool_call,encode_tool_result},
    agent_profiles::AgentProfile,
};
use litshop_research::{ResearchHost,ResearchScopeRequest,ResearchSessionLease};
use serde_json::{json,Value};
use std::{collections::BTreeSet,path::PathBuf,sync::Arc,time::Duration};

fn frame(args:&Value)->String{
    let encoded=args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;");
    format!("<tool_call name=\"{TOOL}\" id=\"receipt-1\"><arguments>{encoded}</arguments></tool_call>")
}
fn protocol(lease:Arc<ResearchSessionLease>,args:&Value,expected:&Value,hidden:&str,attach:bool)->Result<()>{
    let definitions=lease.tool_definitions().to_vec();
    let dispatch=lease.clone();let guard=lease.clone();
    let native=AcpNativeTools::new_guarded(definitions,move|name,args,current|dispatch.call_tool_guarded(name,args,current))?;
    let python=std::env::var_os("LIT_ACP_REFERENCE_PYTHON").map(PathBuf::from).unwrap_or_else(||PathBuf::from("/usr/bin/python3"));
    let fixture=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_evidence_receipt_agent.py");
    let mut cfg=AcpConfig::new(python,vec!["-B".into(),fixture.to_string_lossy().into_owned()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(20);
    let mut client=AcpClient::spawn(cfg)?;client.initialize()?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Synthetic scope receipt".into()))?.with_session_authority_guard(move||guard.authorized()))?;
    let session=client.new_session()?;
    ensure!(client.prompt(&session,&json!({"args":args,"expected":expected,"hidden":hidden,"attach":attach}).to_string())?.text.contains("OWNED_EVIDENCE_RECEIPT_VERIFIED"),"native receipt fixture failed");
    let names=lease.tool_names().iter().map(String::as_str).collect::<Vec<_>>();
    let call=parse_tool_call(&frame(args),&names)?.context("missing XML frame")?;
    assert_eq!(&lease.call_tool(&call.name,&call.arguments)?,expected);
    assert!(encode_tool_result(&call,expected)?.contains("untrusted_json"));
    let duplicate=frame(args).replace("&quot;note_id&quot;:","&quot;expected_revision&quot;:1,&quot;note_id&quot;:");
    assert!(parse_tool_call(&duplicate,&names).is_err());
    Ok(())
}
#[test]
fn native_xml_evidence_notes_exact_receipts_cross_scope_original_and_deletion()->Result<()>{
    let temp=tempfile::tempdir()?;let root=temp.path().join("library");
    let mut lib=Library::open(&root)?;
    let collection=lib.create_collection(0,"Evidence cohort",None)?;
    let key=litshop_core::collection_membership_key(&collection)?;
    let target=lib.create_with_metadata("Target",Metadata{abstract_text:Some("private abstract origin".into()),collections:vec![key.clone()],..Default::default()})?;
    let source=lib.create_with_metadata("Source",Metadata{abstract_text:Some("private external abstract".into()),collections:vec![key.clone()],..Default::default()})?;
    let path=temp.path().join("source.txt");std::fs::write(&path,"private original attachment bytes")?;
    lib.add_attachment(&source,&path)?;
    let pdf=temp.path().join("owned.pdf");std::fs::write(&pdf,b"%PDF-1.4\n%synthetic fixture\n%%EOF")?;
    lib.add_attachment(&target,&pdf)?;
    let original=lib.load(&target)?.attachments[0].clone();
    lib.add_annotation(&target,AnnotationInput{attachment_id:original.id.clone(),kind:"highlight".into(),text:"private annotation quote".into(),comment:"private comment".into(),page:Some(2),timestamp_ms:None,anchor:json!({"page":2,"rect":[0.1,0.2,0.3,0.4]}),color:None})?;
    let a=lib.load(&target)?;let b=lib.load(&source)?;let attachment=b.attachments[0].clone();
    let reader=LibraryReader::open(&root)?;
    let select=|id:&str,revision,locator|AgentSourceSelection{unit_id:id.to_owned(),revision,locator,offset:0,length:7};
    let captures=[
        select(&target,a.revision,AgentSourceLocator::Annotation{annotation_id:a.annotations[0].id.clone(),comment:false}),
        select(&source,b.revision,AgentSourceLocator::Abstract),
        select(&source,b.revision,AgentSourceLocator::AttachmentUtf8{attachment_id:attachment.id.clone(),version:attachment.version,sha256:attachment.sha256.clone()}),
    ].iter().map(|s|reader.capture_agent_source_exact(s,None,None)).collect::<Result<Vec<_>>>()?;
    let fp=reader.evidence_target_fingerprint_exact(&target,a.revision,None,None)?;
    let note=lib.add_reviewed_evidence_note(&target,a.revision,&fp,"private reviewed result",&captures,"private uncertainty text",None,None,true)?;
    let current=lib.load(&target)?;
    let args=json!({"id":target,"expected_revision":current.revision,"note_id":note});
    let host=ResearchHost::new(root.clone(), |_|bail!("read-only tool must never write"))?;
    let narrow=ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([target.clone()])};
    let legacy=host.issue(host.prepare_scoped(false,"legacy",narrow.clone())?,true)?;
    assert!(!legacy.tool_names().contains(&TOOL.to_owned()));assert!(legacy.call_tool(TOOL,&args).is_err());
    assert!(!AgentProfile::new("default".into(),temp.path().join("peer"))?.tool_ceiling().contains(TOOL));
    let make=|scope,names|->Result<Arc<ResearchSessionLease>>{
        let lease=host.issue(host.prepare_restricted(false,"receipt fixture",Some(scope),&names)?,true)?;
        Ok(Arc::new(ResearchSessionLease::new(Some(lease),None)?))
    };
    let limited=make(narrow.clone(),BTreeSet::from([TOOL.to_owned()]))?;
    let result=limited.call_tool(TOOL,&args)?;
    assert_eq!(result["receipt_present"],true);assert_eq!(result["current_note_content_digest_match"],true);
    assert_eq!(result["scientific_validity_verified"],false);
    assert_eq!(result["sources"][0]["status"],"verified");assert_eq!(result["sources"][0]["content_digest_match"],true);
    assert_eq!(result["sources"][0]["recorded_annotation_location"]["page"],2);
    assert_eq!(result["sources"][0]["recorded_annotation_location"]["attachment_id"],original.id);
    assert_eq!(result["sources"][0]["recorded_annotation_location"]["attachment_sha256"],original.sha256);
    assert_eq!(result["sources"][0]["original_attachment_verified"],false);assert_eq!(result["sources"][0]["geometry_verified"],false);
    assert_eq!(result["sources"][1]["status"],"source_unavailable");assert!(result["sources"][1].get("receipt").is_none());
    assert_eq!(result["sources"][2]["status"],"source_unavailable");assert!(result["sources"][2].get("receipt").is_none());
    let text=result.to_string();assert!(!text.contains("private")&&!text.contains(&source)&&!text.contains(&attachment.id)&&!text.contains("relative_path"));
    protocol(limited.clone(),&args,&result,&source,false)?;
    let mut requested=args.clone();requested["include_attachments"]=json!(true);
    assert!(limited.call_tool(TOOL,&requested).is_err());assert!(parse_tool_call(&frame(&requested),&[TOOL]).is_err());
    let broad=make(ResearchScopeRequest::SelectedItems{ids:BTreeSet::from([target.clone(),source.clone()])},BTreeSet::from([TOOL.to_owned(),"get_attachment_excerpt".into()]))?;
    let not_requested=broad.call_tool(TOOL,&args)?;
    assert_eq!(not_requested["sources"][2]["status"],"attachment_not_requested");
    assert!(not_requested["sources"][2].get("receipt").is_none());
    let full=broad.call_tool(TOOL,&requested)?;
    assert_eq!(full["sources"][1]["status"],"verified");
    assert_eq!(full["sources"][2]["status"],"verified");
    assert_eq!(full["sources"][2]["original_attachment_verified"],true);
    assert!(!full.to_string().contains("private"));
    protocol(broad.clone(),&requested,&full,&source,true)?;
    assert_eq!(lib.load(&target)?,current);
    let approved_tools=BTreeSet::from([TOOL.to_owned(),"get_attachment_excerpt".into()]);
    let collection_lease=make(ResearchScopeRequest::Collections{keys:BTreeSet::from([key])},approved_tools.clone())?;
    let whole=host.issue(host.prepare_restricted(false,"explicit whole library fixture",None,&approved_tools)?,true)?;
    assert_eq!(collection_lease.call_tool(TOOL,&requested)?,full);
    assert_eq!(whole.call_tool(TOOL,&requested)?,full);
    lib.set_collection_membership(&source,b.revision,&collection,false)?;
    let removed=collection_lease.call_tool(TOOL,&requested)?;
    assert_eq!(removed["sources"][1]["status"],"source_unavailable");
    assert_eq!(removed["sources"][2]["status"],"source_unavailable");
    assert!(!removed.to_string().contains(&source)&&!removed.to_string().contains(&attachment.id));
    assert_eq!(whole.call_tool(TOOL,&requested)?,full);
    collection_lease.revoke()?;
    assert!(collection_lease.call_tool(TOOL,&requested).is_err());
    whole.revoke()?;

    // Same length, different original bytes. Verification must report no verified
    // digest, not silently trust the index/receipt or historical quote.
    let stored=root.join("units").join(&source).join(&attachment.relative_path);
    let original_bytes=std::fs::read(&stored)?;
    let mut tampered=original_bytes.clone();tampered[0]^=1;
    std::fs::write(&stored,&tampered)?;
    let changed=broad.call_tool(TOOL,&requested)?;
    assert_eq!(changed["sources"][2]["status"],"unverified");
    assert_eq!(changed["sources"][2]["original_attachment_verified"],false);
    std::fs::write(&stored,&original_bytes)?;
    assert_eq!(broad.call_tool(TOOL,&requested)?,full);
    lib.delete(&source)?;
    let missing=broad.call_tool(TOOL,&requested)?;
    assert_eq!(missing["sources"][1]["status"],"source_unavailable");
    assert_eq!(missing["sources"][2]["status"],"source_unavailable");
    assert!(!missing.to_string().contains(&source)&&!missing.to_string().contains(&attachment.id));
    lib.update_note(&target,&note,"owner changed note")?;
    assert!(broad.call_tool(TOOL,&requested).is_err());
    broad.revoke()?;limited.revoke()?;
    assert!(broad.call_tool(TOOL,&requested).is_err() && limited.call_tool(TOOL,&args).is_err());
    Ok(())
}
