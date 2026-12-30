//! Real native ACP / XML exact owner write test, with local synthetic content.
#![cfg(unix)]
use anyhow::{Context,Result};
use litshop_core::{Library,LibraryReader,Metadata};
use litshop_plugins::{acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup,CancelHandle},agent_profiles::AgentProfile,
    evidence_note_write_wire::TOOL,research_xml::{parse_tool_call,encode_tool_result}};
use litshop_research::{ResearchHost,ResearchScopeRequest,ResearchSessionLease};
use serde_json::{json,Value};
use std::{collections::BTreeSet,path::PathBuf,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicUsize,Ordering}},time::Duration};
fn names(values:&[&str])->BTreeSet<String>{values.iter().map(|v|v.to_string()).collect()}
fn frame(args:&Value)->String{
    let escaped=args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'', "&apos;");
    format!("<tool_call name=\"{TOOL}\" id=\"owned-evidence-xml\"><arguments>{escaped}</arguments></tool_call>")
}
fn config(timeout:Duration)->Result<AcpConfig>{
    let python=std::env::var_os("LIT_ACP_REFERENCE_PYTHON").map(PathBuf::from).unwrap_or_else(||PathBuf::from("/usr/bin/python3"));
    let fixture=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_evidence_note_write_agent.py").canonicalize()?;
    let mut config=AcpConfig::new(python,vec!["-B".into(),fixture.to_string_lossy().into_owned()]);
    config.trusted_external_process=true;config.timeout=timeout;Ok(config)
}
fn client(lease:Arc<ResearchSessionLease>,timeout:Duration)->Result<AcpClient>{
    let defs=lease.tool_definitions().to_vec();
    assert!(AcpNativeTools::new_guarded(defs.clone(),|_,_,_|Ok(json!(null))).is_err());
    let dispatch=lease.clone();
    let native=AcpNativeTools::new_owned_guarded(defs,move|name,args,guard|dispatch.call_tool_owned_guarded(name,args,guard))?;
    let mut client=AcpClient::spawn(config(timeout)?)?;client.initialize()?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Owned evidence note write fixture".into()))?.with_session_authority_guard(move||lease.authorized()))?;
    Ok(client)
}
#[test]
fn actual_native_xml_evidence_note_write_exact_scope_and_commit_fences()->Result<()> {
    let tmp=tempfile::tempdir()?;let root=tmp.path().join("library");
    let mut library=Library::open(&root)?;
    let collection=library.create_collection(0,"Cohort",None)?;
    let key=litshop_core::collection_membership_key(&collection)?;
    let target=library.create_with_metadata("Target",Metadata{collections:vec![key.clone()],..Default::default()})?;
    let foreign=library.create_with_metadata("Foreign source",Metadata{collections:vec![key.clone()],abstract_text:Some("Original abstract 中文".into()),..Default::default()})?;
    library.add_note(&foreign,"Stored source note")?;
    let foreign_manifest=library.load(&foreign)?;let note=foreign_manifest.notes[0].id.clone();
    let library=Arc::new(Mutex::new(library));let writer=library.clone();
    let reviews=Arc::new(AtomicUsize::new(0));let seen=reviews.clone();
    let cancel=Arc::new(Mutex::new(None::<CancelHandle>));let cancel_from_review=cancel.clone();
    let foreign_for_review=foreign.clone();
    let host=ResearchHost::new(root.clone(),move|request|{
        seen.fetch_add(1,Ordering::SeqCst);
        let new=&request.review()["new"];
        assert_eq!(new["scientific_validity_verified"],false);
        assert_eq!(new["sources"][0]["text"],"Original abstract 中文");
        assert_eq!(new["sources"][1]["text"],"Stored source note");
        let text=new["text"].as_str().unwrap();
        let mut writer=writer.lock().unwrap();
        if text=="owner denied"{return Err(litshop_plugins::acp::native_research_denied());}
        if text=="cancel during review"{
            cancel_from_review.lock().unwrap().take().context("missing real ACP cancel handle")?.cancel();
            assert!(!request.is_current());
        }
        if text=="stale during review"{writer.add_note(&foreign_for_review,"owner changed source")?;}
        if text=="elapsed review deadline"{std::thread::sleep(Duration::from_secs(3));assert!(!request.is_current());}
        request.apply(&mut writer)
    })?;
    let scope=|ids:BTreeSet<String>|ResearchScopeRequest::SelectedItems{ids};
    let grant=|scope,names:&[&str]|->Result<Arc<ResearchSessionLease>>{
        let lit=host.issue(host.prepare_restricted(true,"reviewed fixture",Some(scope),&self::names(names))?,true)?;
        Ok(Arc::new(ResearchSessionLease::new(Some(lit),None)?))
    };
    let broad_ids=BTreeSet::from([target.clone(),foreign.clone()]);
    let legacy=host.issue(host.prepare_scoped(true,"legacy",scope(broad_ids.clone()))?,true)?;
    assert!(!legacy.tool_names().iter().any(|n|n==TOOL));
    assert!(!AgentProfile::new("Default".into(),tmp.path().join("agent"))?.tool_ceiling().contains(TOOL));
    let broad=grant(scope(broad_ids.clone()),&[TOOL,"get_verified_excerpt","verify_evidence_note"])?;
    let source_requests=[json!({"id":foreign,"expected_revision":foreign_manifest.revision,"kind":"abstract","offset":0,"length":"Original abstract 中文".len()}),
        json!({"id":foreign,"expected_revision":foreign_manifest.revision,"kind":"note","source_id":note,"offset":0,"length":"Stored source note".len()})];
    let sources=source_requests.iter().map(|sel|{
        let snap=broad.call_tool("get_verified_excerpt",sel)?;let mut input=sel.clone();
        input["manifest_fingerprint"]=snap["manifest_fingerprint"].clone();input["text_sha256"]=snap["text_sha256"].clone();Ok(input)
    }).collect::<Result<Vec<Value>>>()?;
    let mut args=json!({"id":target,"expected_revision":1,"text":"owner denied","uncertainty":"Uncertain","sources":sources});
    let narrow=grant(scope(BTreeSet::from([target.clone()])),&[TOOL,"get_verified_excerpt"])?;
    assert!(narrow.call_tool(TOOL,&args).is_err());assert_eq!(reviews.load(Ordering::SeqCst),0);
    let no_read=grant(scope(broad_ids.clone()),&[TOOL])?;assert!(no_read.call_tool(TOOL,&args).is_err());
    assert!(parse_tool_call(&frame(&args),&[TOOL]).is_err());
    let xml_names=[TOOL,"get_verified_excerpt"];let xml=parse_tool_call(&frame(&args),&xml_names)?.context("XML frame")?;
    assert!(broad.call_tool(&xml.name,&xml.arguments).is_err());assert_eq!(reviews.load(Ordering::SeqCst),1);
    assert!(broad.call_tool_guarded(TOOL,&args,&||true).is_err(),"borrowed transport cannot queue new evidence write");
    // Actual native peer obtains its own exact source excerpts from ACP.
    let native_grant=grant(scope(broad_ids.clone()),&[TOOL,"get_verified_excerpt"])?;
    let mut native=client(native_grant,Duration::from_secs(20))?;let session=native.new_session()?;
    let prompt=json!({"id":target,"revision":1,"source_requests":source_requests});
    assert!(native.prompt(&session,&prompt.to_string())?.text.contains("OWNED_EVIDENCE_NOTE_WRITE"));
    assert_eq!(reviews.load(Ordering::SeqCst),3);
    let revised=library.lock().unwrap().load(&target)?;
    assert_eq!(revised.revision,2);assert_eq!(revised.notes.len(),1);
    let verified=broad.call_tool("verify_evidence_note",&json!({"id":target,"expected_revision":2,"note_id":revised.notes[0].id}))?;
    assert_eq!(verified["scientific_validity_verified"],false);
    assert_eq!(verified["sources"][0]["status"],"verified");assert_eq!(verified["sources"][1]["status"],"verified");
    args["expected_revision"]=json!(2);args["text"]=json!("XML reviewed evidence");
    let parsed=parse_tool_call(&frame(&args),&xml_names)?.context("XML valid")?;
    let result=broad.call_tool(&parsed.name,&parsed.arguments)?;assert!(encode_tool_result(&parsed,&result)?.contains("untrusted_json"));
    assert_eq!(result["revision"],3);assert_eq!(result["source_count"],2);
    let committed=library.lock().unwrap().load(&target)?;
    assert_eq!(committed.notes.len(),2);
    args["expected_revision"]=json!(3);
    // Exact native owned cancel handle toggles while review is in the owner
    // callback; no note commit despite the callback attempting to apply.
    let mut native=client(grant(scope(broad_ids.clone()),&[TOOL,"get_verified_excerpt"])?,Duration::from_secs(20))?;
    let session=native.new_session()?;*cancel.lock().unwrap()=Some(native.cancel_handle());
    let prompt=json!({"id":target,"revision":3,"source_requests":source_requests,"cancel":true});
    let _=native.prompt(&session,&prompt.to_string());
    assert!(cancel.lock().unwrap().is_none(),"native owner callback reached");
    assert_eq!(library.lock().unwrap().load(&target)?,committed);
    // Real ACP prompt deadline expires while the owner delay is pending.
    let before_deadline=reviews.load(Ordering::SeqCst);
    let mut timed=client(grant(scope(broad_ids.clone()),&[TOOL,"get_verified_excerpt"])?,Duration::from_secs(2))?;
    let timed_session=timed.new_session()?;
    let prompt=json!({"id":target,"revision":3,"source_requests":source_requests,"deadline":true});
    let _=timed.prompt(&timed_session,&prompt.to_string());
    assert_eq!(reviews.load(Ordering::SeqCst),before_deadline+1,"deadline expired inside owner review");
    assert_eq!(library.lock().unwrap().load(&target)?,committed);
    // XML owned guard denies after an explicit turn cancellation.
    let gate=Arc::new(AtomicBool::new(false));let active=gate.clone();
    assert!(broad.call_tool_owned_guarded(TOOL,&args,Arc::new(move||active.load(Ordering::Acquire))).is_err());
    assert_eq!(library.lock().unwrap().load(&target)?,committed);
    // Collection and cross-unit current revision revalidated again by the
    // sole writer after review; a changed foreign source cannot commit.
    let scoped=grant(ResearchScopeRequest::Collections{keys:BTreeSet::from([key])},&[TOOL,"get_verified_excerpt"])?;
    args["text"]=json!("stale during review");assert!(scoped.call_tool(TOOL,&args).is_err());
    assert_eq!(library.lock().unwrap().load(&target)?,committed);
    broad.revoke()?;assert!(broad.call_tool(TOOL,&args).is_err());
    let reader=LibraryReader::open(&root)?;let result=reader.verify_evidence_note_exact(&target,3,&committed.notes[1].id,None,None,false,false)?;
    assert_eq!(result.sources.len(),2);
    Ok(())
}
