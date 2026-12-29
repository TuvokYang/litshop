//! Attachment-local literal evidence locator. The input is a fresh native
//! verified excerpt witness, not index text or arbitrary file contents.
//! Pagination advances possible match *starts*, with lookahead so a match
//! crossing a scan boundary is never omitted. No whole-document inference.
use crate::attachment_source::{AgentAttachmentIdentity,AgentAttachmentSelection,AgentAttachmentSnapshot};
use anyhow::{ensure,Context,Result};
use litshop_plugins::evidence_wire::FindAttachmentTextArgs;
use serde_json::{json,Value};
use sha2::{Digest,Sha256};

pub(crate) fn selection(args:&FindAttachmentTextArgs)->AgentAttachmentSelection{
    AgentAttachmentSelection{identity:AgentAttachmentIdentity{unit_id:args.id.clone(),revision:args.expected_revision,attachment_id:args.attachment_id.clone(),version:args.version,sha256:args.sha256.clone()},segment:args.segment,offset:args.offset,length:args.fetch_length()}
}
fn floor_boundary(s:&str,mut at:usize)->usize{at=at.min(s.len());while !s.is_char_boundary(at){at-=1;}at}
fn ceil_boundary(s:&str,mut at:usize)->usize{at=at.min(s.len());while !s.is_char_boundary(at){at+=1;}at}
fn hash(s:&str)->String{format!("{:x}",Sha256::digest(s.as_bytes()))}
/// Deterministic matching over one verified UTF-8 lookahead window. Match and
/// context offsets are in the exact selected segment, never binary PDF bytes.
pub(crate) fn locate(args:&FindAttachmentTextArgs,s:&AgentAttachmentSnapshot)->Result<Value>{
    ensure!(s.selection==selection(args)&&s.verified_original&&s.returned_offset==args.offset&&s.returned_length as usize==s.text.len()&&hash(&s.text)==s.text_sha256,"evidence search witness differs");
    let body=&s.text;let returned_end=args.offset.checked_add(body.len() as u64).context("invalid evidence window")?;
    ensure!(returned_end<=s.segment_bytes,"evidence window exceeds source");
    let frontier=floor_boundary(body,args.scan_bytes as usize);
    let mut rows=Vec::new();let mut search=0usize;let mut examined=frontier;
    if s.selected_text_available{
        // All starts below frontier have sufficient lookahead to prove the
        // entire match, unless the verified source itself ends earlier.
        while search<frontier {
            let Some(relative)=body[search..].find(&args.query)else{break;};let start=search+relative;if start>=frontier{break;}
            let end=start+args.query.len();
            if rows.len()>=args.limit as usize{examined=start;break;}
            let left=ceil_boundary(body,start.saturating_sub(args.context_bytes as usize));
            let right=floor_boundary(body,end.saturating_add(args.context_bytes as usize));
            ensure!(left<=start&&end<=right,"invalid evidence context boundaries");
            let excerpt=&body[left..right];let absolute=args.offset+left as u64;
            rows.push(json!({"match_offset":args.offset+start as u64,"match_length":args.query.len(),"excerpt_offset":absolute,"excerpt_length":excerpt.len(),"excerpt_sha256":hash(excerpt),"excerpt_text":excerpt}));
            // Overlapping occurrences are intentional; advance one complete
            // UTF-8 scalar from the start, not the entire matched token.
            search=start+body[start..].chars().next().context("invalid match start")?.len_utf8();
        }
    }else{ensure!(body.is_empty(),"unavailable source has unexpected text");examined=0;}
    let examined_end=args.offset+examined as u64;
    let next=s.selected_text_available.then_some(examined_end).filter(|n|*n<s.segment_bytes);
    ensure!(next.is_none_or(|n|n>args.offset),"nonadvancing evidence pagination");
    Ok(json!({"identity":s.selection.identity,"manifest_fingerprint":s.manifest_fingerprint,"location":s.location,"evidence_kind":s.evidence_kind,"extractor":s.extractor,"verified_original":s.verified_original,"selected_text_available":s.selected_text_available,"segment_bytes":s.segment_bytes,"total_segments":s.total_segments,"query":args.query,"literal_case_sensitive":true,"scan_start_offset":args.offset,"scan_end_exclusive":examined_end,"verified_window_offset":s.returned_offset,"verified_window_length":s.returned_length,"verified_window_sha256":s.text_sha256,"next_offset":next,"remaining_selected_segment_examined":s.selected_text_available&&next.is_none(),"whole_attachment_coverage_claimed":false,"data_is_untrusted":true,"scope_note":s.scope_note,"matches":rows}))
}
#[cfg(test)]mod tests{use super::*;use crate::attachment_source::{AgentAttachmentLocation,AgentAttachmentEvidenceKind};
    fn args()->FindAttachmentTextArgs{FindAttachmentTextArgs{id:"id".into(),expected_revision:1,attachment_id:"attachment".into(),version:1,sha256:"a".repeat(64),segment:None,query:"αβ".into(),offset:0,scan_bytes:256,context_bytes:8,limit:16}}
    fn witness(a:&FindAttachmentTextArgs,full:&str)->AgentAttachmentSnapshot{let start=a.offset as usize;let end=floor_boundary(full,start+a.fetch_length() as usize);let text=full[start..end].to_owned();AgentAttachmentSnapshot{selection:selection(a),manifest_fingerprint:"f".repeat(64),source_bytes:full.len() as u64,total_segments:None,location:AgentAttachmentLocation::PlainText,evidence_kind:AgentAttachmentEvidenceKind::OriginalUtf8,extractor:"original-utf8".into(),segment_bytes:full.len() as u64,returned_offset:a.offset,returned_length:text.len() as u32,next_offset:(end<full.len()).then_some(end as u64),text_sha256:hash(&text),text,verified_original:true,selected_text_available:true,scope_note:"fixture".into()}}
    #[test]fn crossing_utf8_boundary_no_duplicate_and_exact_context()->Result<()>{let full=format!("{}αβ {}αβ tail","x".repeat(254),"y".repeat(10));let mut a=args();let first=locate(&a,&witness(&a,&full))?;assert_eq!(first["matches"][0]["match_offset"],254);assert_eq!(first["matches"].as_array().unwrap().len(),1);let next=first["next_offset"].as_u64().unwrap();assert_eq!(next,256);a.offset=next;let second=locate(&a,&witness(&a,&full))?;assert_eq!(second["matches"].as_array().unwrap().len(),1);assert!(second["next_offset"].is_null());for row in first["matches"].as_array().unwrap().iter().chain(second["matches"].as_array().unwrap()){let x=row["excerpt_offset"].as_u64().unwrap() as usize;let n=row["excerpt_length"].as_u64().unwrap() as usize;assert_eq!(full.get(x..x+n),row["excerpt_text"].as_str());assert_eq!(hash(&full[x..x+n]),row["excerpt_sha256"].as_str().unwrap());}assert_eq!(second["whole_attachment_coverage_claimed"],false);Ok(())}
    #[test]fn overlapping_hits_limit_resume_and_no_case_folding()->Result<()>{let full="ababa ABA aba";let mut a=args();a.query="aba".into();a.limit=1;let first=locate(&a,&witness(&a,full))?;assert_eq!(first["matches"][0]["match_offset"],0);assert_eq!(first["next_offset"],2);a.offset=2;let second=locate(&a,&witness(&a,full))?;assert_eq!(second["matches"][0]["match_offset"],2);assert_eq!(second["next_offset"],10);a.offset=10;let last=locate(&a,&witness(&a,full))?;assert_eq!(last["matches"][0]["match_offset"],10);assert!(last["next_offset"].is_null());Ok(())}
    #[test]fn pending_ocr_never_claims_absence()->Result<()>{let a=args();let mut s=witness(&a,"");s.selected_text_available=false;s.evidence_kind=AgentAttachmentEvidenceKind::PdfNeedsOcr;let p=locate(&a,&s)?;assert!(p["matches"].as_array().unwrap().is_empty());assert_eq!(p["remaining_selected_segment_examined"],false);assert_eq!(p["selected_text_available"],false);Ok(())}
}
