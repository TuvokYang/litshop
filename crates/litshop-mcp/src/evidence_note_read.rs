//! Current reviewed note provenance only. No arbitrary revision selectors,
//! historical content, raw attachment bytes, paths or writes.
use super::*;
pub(crate) const TOOL:&str="verify_evidence_note";
pub(crate) fn attachment_request(p:&Value)->bool{p.get("include_attachments").and_then(Value::as_bool)==Some(true)}
fn id(p:&Value,k:&str)->Result<String>{
    let s=p.get(k).and_then(Value::as_str).context("invalid note identity")?;
    anyhow::ensure!(s.len()==36&&s.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_digit()||(b'a'..=b'f').contains(&b)}),"invalid note identity");
    Ok(s.into())
}
#[derive(Clone)]
pub(crate) struct EvidenceReportWitness{
    pub(crate) report:litshop_core::EvidenceVerificationReport,
    pub(crate) include_attachments:bool,
}
impl EvidenceReportWitness{
    pub(crate) fn current(&self,reader:&LibraryReader,approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,allow_attachment:bool)->bool{
        reader.verify_evidence_note_exact(&self.report.unit_id,self.report.unit_revision,&self.report.note_id,approved,keys,self.include_attachments,allow_attachment)
            .is_ok_and(|report|report==self.report)
    }
}
pub(crate) fn verify(s:&ServerState,cap:&Capability,p:&Value,witness:&mut ScopeRelease)->Result<Value>{
    let obj=p.as_object().context("invalid evidence note arguments")?;
    anyhow::ensure!(obj.keys().all(|k|matches!(k.as_str(),"id"|"revision"|"note_id"|"include_attachments")),"unexpected evidence note argument");
    let unit_id=id(p,"id")?;let note_id=id(p,"note_id")?;
    let rev=p.get("revision").and_then(Value::as_u64).filter(|r|*r>0).context("invalid revision")?;
    let include=p.get("include_attachments").map(|v|v.as_bool().context("invalid include_attachments")).transpose()?.unwrap_or(false);
    anyhow::ensure!(!include||cap.attachment_read,"attachment permission required");
    anyhow::ensure!(cap.library||cap.approved_ids.contains(&unit_id),"evidence note outside approved scope");
    let live=cap.live_collection_keys(&s.root);
    let(approved,keys)=if cap.library{(None,None)}else{(Some(&cap.approved_ids),Some(&live))};
    let reader=LibraryReader::open(&s.root)?;
    let report=reader.verify_evidence_note_exact(&unit_id,rev,&note_id,approved,keys,include,cap.attachment_read)?;
    let result=serde_json::to_value(&report)?;
    if !cap.library{witness.keys=Some(live);}
    witness.evidence_note=Some(EvidenceReportWitness{report,include_attachments:include});
    Ok(result)
}
pub(crate) fn definition()->Value{
    json!({"name":TOOL,"description":"Read and verify provenance of an existing reviewed evidence note using exact current unit revision and note ID from get_item. Returns stored receipt descriptors and per-source verified/unverified status, never historical text or attachment bytes. A verified digest is not a scientific judgment. Attachment descriptors are omitted unless include_attachments=true and separate attachment:read is authorized; up to two original checks at 64 MiB each. Cross-unit receipts require current source authorization; unavailable sources omit descriptors. No arbitrary history or write authority.","inputSchema":{"type":"object","properties":{"id":{"type":"string","minLength":36,"maxLength":36},"revision":{"type":"integer","minimum":1},"note_id":{"type":"string","minLength":36,"maxLength":36},"include_attachments":{"type":"boolean","default":false}},"required":["id","revision","note_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true}})
}
