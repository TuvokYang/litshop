//! Local display of *recorded* provenance, not a source re-verification.
use anyhow::{ensure, Result};
use litshop_core::{AgentSourceLocator, Note};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_NOTE: usize = 2 * 1024 * 1024;
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReceiptKey {
    unit: String,
    revision: u64,
    note: String,
    digest: String,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReceiptValue {
    Exact(String),
    Localized(&'static str),
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReceiptRow(pub &'static str, pub ReceiptValue);
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReceiptView {
    pub note: Vec<ReceiptRow>,
    pub sources: Vec<Vec<ReceiptRow>>,
}
fn exact(key:&'static str, value: impl ToString)->ReceiptRow { ReceiptRow(key,ReceiptValue::Exact(value.to_string())) }
fn label(key:&'static str, value:&'static str)->ReceiptRow { ReceiptRow(key,ReceiptValue::Localized(value)) }
fn digest(s:&str)->bool {s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn sha(bytes:&[u8])->String {format!("{:x}",Sha256::digest(bytes))}
fn identifier(s:&str)->bool { !s.is_empty()&&s.len()<=128 }

/// UI expansion follows the selected document revision and exact receipt
/// serialization. A changed/recovered receipt cannot inherit an open panel.
pub(crate) fn receipt_key(unit:&str, revision:u64, note:&Note)->Option<ReceiptKey>{
    let receipt=note.evidence.as_ref()?;
    if !identifier(unit)||revision==0||!identifier(&note.id)||receipt.sources.len()>16{return None;}
    let bytes=serde_json::to_vec(&(note.sha256.as_str(),receipt)).ok()?;
    if bytes.len()>64*1024{return None;}
    Some(ReceiptKey{unit:unit.into(),revision,note:note.id.clone(),digest:sha(&bytes)})
}

/// Check structure and binding to local note bytes; never claim the historic
/// source exists or matches. A source may refer to another unit after merging;
/// preserve its original stable ID rather than relabeling it as the target.
pub(crate) fn receipt_view(note:&Note)->Result<ReceiptView>{
    let receipt=note.evidence.as_ref().ok_or_else(||anyhow::anyhow!("missing receipt"))?;
    ensure!(matches!(receipt.format_version,1|2)&&note.document.is_none()&&note.text.len()<=MAX_NOTE&&
        note.size==note.text.len() as u64&&digest(&receipt.reviewed_note_sha256)&&
        receipt.reviewed_note_sha256==note.sha256&&sha(note.text.as_bytes())==note.sha256&&
        !receipt.uncertainty.trim().is_empty()&&receipt.uncertainty.len()<=4096&&
        (1..=16).contains(&receipt.sources.len()),"invalid receipt binding");
    let mut sources=Vec::new();
    let mut seen=BTreeSet::new();
    for source in &receipt.sources{
        let s=&source.selection;
        ensure!(identifier(&s.unit_id)&&s.revision>0&&s.length>0&&s.length<=64*1024&&
            s.offset.checked_add(u64::from(s.length)).is_some_and(|end|end<=litshop_core::MAX_ATTACHMENT_RESOURCE_SOURCE)&&
            digest(&source.manifest_fingerprint)&&digest(&source.text_sha256)&&seen.insert(serde_json::to_string(s)?),"invalid historical coordinates");
        let mut rows=vec![exact("mcp.review.unit-id",&s.unit_id),exact("note.evidence.source-revision",s.revision)];
        match &s.locator{
            AgentSourceLocator::Title=>rows.push(label("mcp.review.source-kind","mcp.review.title")),
            AgentSourceLocator::Abstract=>rows.push(label("mcp.review.source-kind","mcp.review.abstract")),
            AgentSourceLocator::Note{note_id}=>{
                ensure!(identifier(note_id),"invalid source note ID");
                rows.extend([label("mcp.review.source-kind","mcp.review.evidence-source-note"),exact("mcp.review.note-id",note_id)]);
            },
            AgentSourceLocator::Annotation{annotation_id,comment}=>{
                ensure!(identifier(annotation_id),"invalid source annotation ID");
                rows.extend([label("mcp.review.source-kind","mcp.review.evidence-source-annotation"),exact("mcp.review.annotation-id",annotation_id),
                    label("mcp.review.annotation-comment",if *comment{"mcp.review.yes"}else{"mcp.review.no"})]);
            },
            AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=>{
                ensure!(identifier(attachment_id)&&*version>0&&digest(sha256),"invalid source attachment");
                rows.extend([label("mcp.review.source-kind","mcp.review.evidence-source-attachment"),exact("mcp.review.attachment-id",attachment_id),
                    exact("mcp.review.attachment-version",version),exact("mcp.review.content-digest",sha256)]);
            },
        }
        rows.extend([exact("mcp.review.byte-offset",s.offset),exact("mcp.review.byte-length",s.length),
            exact("mcp.review.quote-digest",&source.text_sha256),exact("mcp.review.manifest-fingerprint",&source.manifest_fingerprint)]);
        sources.push(rows);
    }
    Ok(ReceiptView{note:vec![exact("mcp.review.uncertainty",&receipt.uncertainty),exact("note.evidence.note-digest",&receipt.reviewed_note_sha256)],sources})
}

/// A verification report is point-in-time and belongs only to this exact
/// receipt, not to another note, revision, or similarly titled source.
pub(crate) fn verification_labels(unit:&str,revision:u64,note:&Note, report:&litshop_core::EvidenceVerificationReport)->Option<Vec<&'static str>>{
    receipt_view(note).ok()?;
    let receipt=note.evidence.as_ref()?;
    if report.unit_id!=unit || report.unit_revision!=revision || report.note_id!=note.id ||
        report.reviewed_note_sha256!=receipt.reviewed_note_sha256 || report.uncertainty!=receipt.uncertainty ||
        report.sources.len()!=receipt.sources.len(){return None;}
    receipt.sources.iter().zip(&report.sources).map(|(expected,actual)|{
        if actual.receipt.is_none(){
            return match actual.status.as_str(){
                "source_unavailable" if receipt.format_version==2&&expected.selection.unit_id!=unit=>Some("note.evidence.unavailable"),
                "attachment_not_requested" if matches!(&expected.selection.locator,AgentSourceLocator::AttachmentUtf8{..})=>Some("note.evidence.not-requested"),
                _=>None,
            };
        }
        if actual.receipt.as_ref()!=Some(expected){return None;}
        match actual.status.as_str(){
            "verified"=>Some("note.evidence.verified"),
            "unverified"=>Some("note.evidence.unverified"),
            "verification_budget_exceeded"=>Some("note.evidence.limited"),
            _=>None,
        }
    }).collect()
}

/// A portable v2 receipt can contain external coordinates that do not identify
/// any accessible native object after import. Only reveal external details after
/// a fresh local check returns a bound, non-redacted receipt for this ordinal.
pub(crate) fn show_source_details(note:&Note,unit:&str,index:usize,label:Option<&str>)->bool{
    let Some(receipt)=note.evidence.as_ref()else{return false;};
    let Some(source)=receipt.sources.get(index)else{return false;};
    receipt.format_version==1||source.selection.unit_id==unit||
        matches!(label,Some("note.evidence.verified"|"note.evidence.unverified"|"note.evidence.limited"))
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::{AgentSourceSelection,EvidenceNoteReceipt,VerifiedSourceReceipt};
    fn make()->Note{
        let text="Exact note\n";
        let locators=[AgentSourceLocator::Title,AgentSourceLocator::Abstract,AgentSourceLocator::Note{note_id:"source-note".into()},
            AgentSourceLocator::Annotation{annotation_id:"source-annotation".into(),comment:false},AgentSourceLocator::AttachmentUtf8{attachment_id:"original".into(),version:3,sha256:"f".repeat(64)}];
        Note{id:"note".into(),text:text.into(),relative_path:"notes/note.md".into(),sha256:sha(text.as_bytes()),size:text.len() as u64,document:None,resources:vec![],reader_assistant:None,
            evidence:Some(EvidenceNoteReceipt{format_version:1,reviewed_note_sha256:sha(text.as_bytes()),uncertainty:"Unknown\u{202e}  suffix".into(),sources:locators.into_iter().enumerate().map(|(i,locator)|VerifiedSourceReceipt{
                selection:AgentSourceSelection{unit_id:"historic-source".into(),revision:2,locator,offset:100*i as u64,length:7},manifest_fingerprint:"a".repeat(64),text_sha256:"b".repeat(64),
            }).collect()})}
    }
    #[test]
    fn complete_recorded_locators_preserve_exact_history_without_relabeling(){
        let n=make(); let view=receipt_view(&n).unwrap();assert_eq!(view.note[0],exact("mcp.review.uncertainty","Unknown\u{202e}  suffix"));assert_eq!(view.sources.len(),5);
        for (i, rows) in view.sources.iter().enumerate(){assert_eq!(rows[0],exact("mcp.review.unit-id","historic-source"));assert_eq!(rows[1],exact("note.evidence.source-revision",2));
            assert!(rows.contains(&exact("mcp.review.byte-offset",100*i)));assert!(rows.contains(&exact("mcp.review.byte-length",7)));
            assert!(rows.contains(&exact("mcp.review.quote-digest","b".repeat(64))));assert!(rows.contains(&exact("mcp.review.manifest-fingerprint","a".repeat(64))));}
        assert!(view.sources[2].contains(&exact("mcp.review.note-id","source-note")));
        assert!(view.sources[3].contains(&exact("mcp.review.annotation-id","source-annotation")));
        assert!(view.sources[3].contains(&label("mcp.review.annotation-comment","mcp.review.no")));
        assert!(view.sources[4].contains(&exact("mcp.review.attachment-id","original")));assert!(view.sources[4].contains(&exact("mcp.review.attachment-version",3)));
        assert!(view.sources[4].contains(&exact("mcp.review.content-digest","f".repeat(64))));
    }
    #[test]
    fn verification_result_is_bound_to_exact_note_and_order(){
        let n=make();let receipt=n.evidence.as_ref().unwrap();
        let mut r=litshop_core::EvidenceVerificationReport{unit_id:"target".into(),unit_revision:8,note_id:n.id.clone(),
            reviewed_note_sha256:n.sha256.clone(),uncertainty:receipt.uncertainty.clone(),
            sources:receipt.sources.iter().enumerate().map(|(i,x)|litshop_core::EvidenceSourceCheck{
                receipt:Some(x.clone()),recorded_annotation_location:None,status:if i==4{"unverified"}else{"verified"}.into()}).collect()};
        let labels=verification_labels("target",8,&n,&r).unwrap();assert_eq!(labels[4],"note.evidence.unverified");
        assert!(verification_labels("target",9,&n,&r).is_none());
        r.sources.swap(0,1);assert!(verification_labels("target",8,&n,&r).is_none());r.sources.swap(0,1);
        r.sources[0].status="fake".into();assert!(verification_labels("target",8,&n,&r).is_none());
    }
    #[test]
    fn v2_external_missing_is_redacted_and_explicitly_unavailable(){
        let mut n=make();n.evidence.as_mut().unwrap().format_version=2;
        let receipt=n.evidence.as_ref().unwrap();
        assert!(receipt_view(&n).is_ok());
        let mut r=litshop_core::EvidenceVerificationReport{unit_id:"target".into(),unit_revision:8,note_id:n.id.clone(),
            reviewed_note_sha256:n.sha256.clone(),uncertainty:receipt.uncertainty.clone(),
            sources:receipt.sources.iter().map(|x|litshop_core::EvidenceSourceCheck{receipt:Some(x.clone()),status:"verified".into(),recorded_annotation_location:None}).collect()};
        assert!(!show_source_details(&n,"target",0,None));
        r.sources[0]=litshop_core::EvidenceSourceCheck{receipt:None,status:"source_unavailable".into(),recorded_annotation_location:None};
        let labels=verification_labels("target",8,&n,&r).unwrap();
        assert_eq!(labels[0],"note.evidence.unavailable");
        assert!(!show_source_details(&n,"target",0,Some(labels[0])));
        assert!(show_source_details(&n,"target",1,Some(labels[1])));
        r.sources[0].status="verified".into();
        assert!(verification_labels("target",8,&n,&r).is_none());
    }
    #[test]
    fn rejects_changed_bytes_malformed_receipts_and_never_carries_expansion_to_new_identity(){
        let n=make();let key=receipt_key("new-target",8,&n).unwrap();assert_ne!(Some(key.clone()),receipt_key("other",8,&n));assert_ne!(Some(key.clone()),receipt_key("new-target",9,&n));
        let mut changed=n.clone();changed.evidence.as_mut().unwrap().uncertainty.push('!');assert_ne!(Some(key.clone()),receipt_key("new-target",8,&changed));
        let mut changed=n.clone();changed.text.push('!');assert!(receipt_view(&changed).is_err());
        let mut bad=n.clone();bad.evidence.as_mut().unwrap().sources[0].text_sha256="unknown".into();assert!(receipt_view(&bad).is_err());
        let mut bad=n.clone();let sources=&mut bad.evidence.as_mut().unwrap().sources;sources.push(sources[0].clone());assert!(receipt_view(&bad).is_err());
        let mut bad=n;bad.evidence=None;assert!(receipt_key("new-target",8,&bad).is_none());assert!(receipt_view(&bad).is_err());
    }
}
