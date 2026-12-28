//! Exact, bounded scientific-evidence excerpts. No inferred quote, rendered
//! PDF text, page geometry, external fetch, filesystem path or write authority
//! is created by this tool. A receipt identifies stored bytes, not the truth
//! of a claim or the quality of the cited study.
use super::*;
use litshop_core::{AgentSourceLocator,AgentSourceSelection,AgentSourceSnapshot};
pub(crate) const TOOL:&str="get_verified_excerpt";
const MAX_EXCERPT_BYTES:u32=64*1024;
const MAX_OFFSET:u64=litshop_core::MAX_ATTACHMENT_RESOURCE_SOURCE;

pub(crate) fn attachment_request(p:&Value)->bool{
    p.pointer("/locator/kind").and_then(Value::as_str)==Some("attachment_utf8")
}
pub(crate) fn is_attachment(s:&AgentSourceSnapshot)->bool{
    matches!(s.selection.locator,AgentSourceLocator::AttachmentUtf8{..})
}
fn only_keys(p:&Value,keys:&[&str])->Result<()>{
    let p=p.as_object().context("invalid excerpt object")?;
    anyhow::ensure!(p.len()==keys.len()&&keys.iter().all(|k|p.contains_key(*k)),"invalid excerpt fields");
    Ok(())
}
fn uuid(p:&Value,k:&str)->Result<String>{
    // Canonical UUIDs only. Never treat a caller string as a file path.
    let id=p.get(k).and_then(Value::as_str).context("invalid excerpt identity")?;
    anyhow::ensure!(id.len()==36&&id.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_digit()||(b'a'..=b'f').contains(&b)}),"invalid excerpt identity");
    Ok(id.to_owned())
}
fn positive(p:&Value,k:&str)->Result<u64>{
    p.get(k).and_then(Value::as_u64).filter(|v|*v>0).context("invalid excerpt number")
}
fn digest(p:&Value,k:&str)->Result<String>{
    let v=p.get(k).and_then(Value::as_str).context("invalid original digest")?;
    anyhow::ensure!(v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid original digest");
    Ok(v.to_owned())
}
fn selection(p:&Value)->Result<AgentSourceSelection>{
    only_keys(p,&["id","revision","locator","offset","length"])?;
    let unit_id=uuid(p,"id")?;
    let revision=positive(p,"revision")?;
    let offset=p.get("offset").and_then(Value::as_u64).context("invalid excerpt offset")?;
    let length=u32::try_from(positive(p,"length")?)?;
    anyhow::ensure!(length<=MAX_EXCERPT_BYTES&&offset.checked_add(u64::from(length)).is_some_and(|end|end<=MAX_OFFSET),"excerpt range exceeds limit");
    let loc=&p["locator"];
    let locator=match loc.get("kind").and_then(Value::as_str).context("invalid excerpt locator")?{
        "title"=>{only_keys(loc,&["kind"])?;AgentSourceLocator::Title},
        "abstract"=>{only_keys(loc,&["kind"])?;AgentSourceLocator::Abstract},
        "note"=>{only_keys(loc,&["kind","note_id"])?;AgentSourceLocator::Note{note_id:uuid(loc,"note_id")?}},
        "annotation"=>{only_keys(loc,&["kind","annotation_id","comment"])?;AgentSourceLocator::Annotation{
            annotation_id:uuid(loc,"annotation_id")?,comment:loc.get("comment").and_then(Value::as_bool).context("annotation text/comment selector required")?}},
        "attachment_utf8"=>{only_keys(loc,&["kind","attachment_id","version","sha256"])?;AgentSourceLocator::AttachmentUtf8{
            attachment_id:uuid(loc,"attachment_id")?,version:positive(loc,"version")?,sha256:digest(loc,"sha256")?}},
        _=>bail!("unsupported excerpt locator"),
    };
    Ok(AgentSourceSelection{unit_id,revision,locator,offset,length})
}
pub(crate) fn capture_snapshot(s:&ServerState,cap:&Capability,args:&Value)->Result<(AgentSourceSnapshot,BTreeSet<String>)>{
    let selected=selection(args)?;
    // Refuse attachment locators before loading a manifest or byte stream
    // unless the grant explicitly includes original attachment access.
    if matches!(selected.locator,AgentSourceLocator::AttachmentUtf8{..}){
        anyhow::ensure!(cap.attachment_read,"original attachment permission required");
    }
    anyhow::ensure!(cap.library||cap.approved_ids.contains(&selected.unit_id),"excerpt item outside approved scope");
    let live=cap.live_collection_keys(&s.root);
    let(approved,keys)=if cap.library{(None,None)}else{(Some(&cap.approved_ids),Some(&live))};
    let reader=LibraryReader::open(&s.root)?;
    if let AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=&selected.locator{
        // Reject non-plain/oversized/stale originals using the authorized
        // manifest descriptors before hashing the full source. No high-cost
        // PDF/OCR/media attempt can masquerade as an exact text excerpt.
        let descriptors=reader.list_attachment_resources_exact(&selected.unit_id,selected.revision,approved,keys)?;
        anyhow::ensure!(descriptors.iter().any(|a|&a.attachment_id==attachment_id&&a.version==*version&&&a.sha256==sha256
            &&a.media_type=="text/plain"&&a.size<=MAX_OFFSET
            &&selected.offset.checked_add(u64::from(selected.length)).is_some_and(|end|end<=a.size)),"plain original unavailable or stale");
    }
    let snapshot=reader.capture_agent_source_exact(&selected,approved,keys)?;
    Ok((snapshot,live))
}
pub(crate) fn capture(s:&ServerState,cap:&Capability,args:&Value,witness:&mut ScopeRelease)->Result<Value>{
    let (snapshot,live)=capture_snapshot(s,cap,args)?;
    let mut result=serde_json::to_value(&snapshot)?;
    result["offset_unit"]=json!("utf8_bytes");
    result["manifest_fingerprint_kind"]=json!("canonical_manifest_sha256");
    // Hold a bounded snapshot on the release witness. The dispatcher's
    // standard final root/token verification follows a fresh Core read,
    // including a second source digest proof for the attachment variant.
    if !cap.library{witness.keys=Some(live);}
    witness.excerpt=Some(snapshot);
    Ok(result)
}
pub(crate) fn definition()->Value{
    let id=json!({"type":"string","minLength":36,"maxLength":36,"pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"});
    let pos=json!({"type":"integer","minimum":1});
    json!({"name":TOOL,
        "description":"Read an exact current UTF-8 byte excerpt from an authorized item's title, abstract, stored note text, stored annotation text/comment, or verified original text/plain attachment (attachment:read required separately). Use id/revision from get_item, exact annotation/note IDs, and attachment version/SHA from authorized resource manifest. Returns selection, text, excerpt SHA-256, and canonical manifest SHA-256 fingerprint. Byte offsets must align with UTF-8 boundaries; no truncation, OCR, inferred quote, PDF geometry, file paths or external fetch. Stored text is evidence of source content, not validation of a scientific claim. Max 64 KiB per call.",
        "inputSchema":{"type":"object","properties":{"id":id,"revision":pos,
            "offset":{"type":"integer","minimum":0,"maximum":MAX_OFFSET},
            "length":{"type":"integer","minimum":1,"maximum":MAX_EXCERPT_BYTES},
            "locator":{"type":"object","oneOf":[
                {"type":"object","properties":{"kind":{"const":"title"}},"required":["kind"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"abstract"}},"required":["kind"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"note"},"note_id":id},"required":["kind","note_id"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"annotation"},"annotation_id":id,"comment":{"type":"boolean"}},"required":["kind","annotation_id","comment"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"attachment_utf8"},"attachment_id":id,"version":pos,"sha256":{"type":"string","minLength":64,"maxLength":64,"pattern":"^[0-9a-f]{64}$"}},"required":["kind","attachment_id","version","sha256"],"additionalProperties":false}
            ]}},"required":["id","revision","locator","offset","length"],"additionalProperties":false},"annotations":{"readOnlyHint":true}})
}
