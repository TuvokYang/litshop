//! Only explicitly authorized immutable attachment resources. URI syntax is
//! local, canonical and opaque; no external URL is followed or path accepted.
use super::*;
use base64::engine::general_purpose::STANDARD;
use litshop_core::{MAX_ATTACHMENT_RESOURCE_RANGE, MAX_ATTACHMENT_RESOURCE_SOURCE};

pub const ATTACHMENT_SCOPE: &str = "attachment:read";
const PREFIX: &str = "lit://library/";
const MANIFEST_TEMPLATE: &str = "lit://library/{item_id}/{revision}/attachments";
const RANGE_TEMPLATE: &str = "lit://library/{item_id}/{revision}/attachments/{attachment_id}/{version}/{sha256}/{offset}/{length}";

pub(crate) fn templates(cap: &Capability) -> Value {
    let templates=if cap.attachment_read {
        vec![
            json!({"uriTemplate":MANIFEST_TEMPLATE,"name":"attachment_manifest","title":"Attachment manifest","description":"List original attachment IDs, versions, hashes, sizes and MIME types for one exact authorized literature revision; no paths.","mimeType":"application/json"}),
            json!({"uriTemplate":RANGE_TEMPLATE,"name":"attachment_range","title":"Verified attachment range","description":"Read original bytes, at most 1 MiB per request, after verifying the full source SHA-256 (source at most 512 MiB). Use the exact original manifest fields and concatenate consecutive ranges if needed."}),
        ]
    } else {vec![]};
    json!({"resourceTemplates":templates})
}
fn decimal(s:&str)->Result<u64>{
    let n=s.parse::<u64>()?;
    anyhow::ensure!(n.to_string()==s,"noncanonical resource number");
    Ok(n)
}
fn checked_id(s:&str)->Result<&str>{
    anyhow::ensure!(valid_item_id(s),"invalid resource identifier");
    Ok(s)
}
fn mime(value:&str)->&str{
    // Restrict to valid simple MIME tokens instead of echoing arbitrary
    // importer strings as MIME metadata. Data is returned as a blob, not executed.
    if value.split_once('/').is_some_and(|(a,b)| !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c|c.is_ascii_alphanumeric()||b"+-._".contains(&c))) {
        value
    }else{"application/octet-stream"}
}
struct ReadSlot<'a>(&'a AtomicUsize);
impl Drop for ReadSlot<'_>{fn drop(&mut self){self.0.fetch_sub(1,Ordering::AcqRel);}}
pub(crate) fn read(s:&ServerState,cap:&Capability,uri:&str,witness:&mut ScopeRelease)->Result<Value>{
    anyhow::ensure!(cap.attachment_read,"attachment permission required");
    anyhow::ensure!(uri.len()<=1024 && uri.starts_with(PREFIX),"invalid resource URI");
    let parts=uri[PREFIX.len()..].split('/').collect::<Vec<_>>();
    anyhow::ensure!(matches!(parts.len(),3|8)&&parts[2]=="attachments","invalid resource URI");
    let id=checked_id(parts[0])?;
    let rev=decimal(parts[1])?;
    anyhow::ensure!(rev>0,"invalid revision");
    // Refuse an unapproved UUID before reading any native manifest, attachment,
    // or expensive file data.
    anyhow::ensure!(cap.library||cap.approved_ids.contains(id),"unapproved resource");
    let counter=&s.active_attachment_reads;
    let mut active=counter.load(Ordering::Acquire); loop {anyhow::ensure!(active<2,"attachment resource busy"); match counter.compare_exchange_weak(active,active+1,Ordering::AcqRel,Ordering::Acquire){Ok(_)=>break,Err(current)=>active=current}}
    let _slot=ReadSlot(counter);
    let live=cap.live_collection_keys(&s.root);
    let approved=(!cap.library).then_some(&cap.approved_ids);
    let keys=(!cap.library).then_some(&live);
    let library=LibraryReader::open(&s.root)?;
    let response=if parts.len()==3{
        let descriptors=library.list_attachment_resources_exact(id,rev,approved,keys)?;
        let rows=descriptors.into_iter().map(|a|{
            let base=format!("{PREFIX}{}/{}/attachments/{}/{}/{}/",a.unit_id,a.unit_revision,a.attachment_id,a.version,a.sha256);
            json!({"attachment_id":a.attachment_id,"version":a.version,"sha256":a.sha256,"size":a.size,"file_name":a.file_name,"mime_type":mime(&a.media_type),
                "range_uri_template":format!("{base}{{offset}}/{{length}}"),"max_range_bytes":MAX_ATTACHMENT_RESOURCE_RANGE,
                "available":a.size>0&&a.size<=MAX_ATTACHMENT_RESOURCE_SOURCE})
        }).collect::<Vec<_>>();
        let text=serde_json::to_string(&json!({"id":id,"revision":rev,"attachments":rows}))?;
        json!({"contents":[{"uri":uri,"mimeType":"application/json","text":text}]})
    }else{
        let aid=checked_id(parts[3])?;let version=decimal(parts[4])?;
        let sha=parts[5];anyhow::ensure!(sha.len()==64&&sha.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"invalid digest");
        let offset=decimal(parts[6])?;let length=u32::try_from(decimal(parts[7])?)?;
        let data=library.read_attachment_range_exact(id,rev,aid,version,sha,offset,length,approved,keys)?;
        // Partial files must not masquerade as complete PDF/media documents.
        let content_type=if offset==0&&u64::from(length)==data.resource.size{mime(&data.resource.media_type)}else{"application/octet-stream"};
        json!({"contents":[{"uri":uri,"mimeType":content_type,"blob":STANDARD.encode(data.bytes)}]})
    };
    if !cap.library{witness.keys=Some(live);}
    witness.items.push((id.to_owned(),rev));
    Ok(response)
}
