//! Scoped Unicode text paging for note/annotation bodies. Unlike a verified
//! scientific excerpt, these are convenient character pages, not evidence
//! receipts. Never read private anchors, resources or filesystem paths.
use super::*;
pub(crate) const TOOL:&str="get_item_text";
const MAX_CHARS:u64=8192;
const MAX_OFFSET:u64=64*1024*1024;

pub(crate) fn definition()->Value{
    json!({"name":TOOL,"description":"Read a bounded Unicode scalar range from current note text, annotation text or annotation comment. Use id/revision and detail ID from get_item_details. Offset is zero-based Unicode scalar (not byte or grapheme); default 0. Limit 1–8192 scalars, default 4096. Follow opaque next_cursor with the same arguments except omit offset; it binds the exact current manifest and grant. No attachment bytes, hidden anchors or paths. For scientific byte-exact evidence use get_verified_excerpt.",
        "inputSchema":{"type":"object","properties":{"id":{"type":"string","maxLength":128},"revision":{"type":"integer","minimum":1},"detail_id":{"type":"string","maxLength":128},"field":{"type":"string","enum":["note_text","annotation_text","annotation_comment"]},"offset":{"type":"integer","minimum":0,"maximum":MAX_OFFSET},"limit":{"type":"integer","minimum":1,"maximum":MAX_CHARS},"cursor":{"type":"string","maxLength":54}},"required":["id","revision","detail_id","field"],"additionalProperties":false},"annotations":{"readOnlyHint":true}})
}

pub(crate) fn read(s:&ServerState,cap:&Capability,grant_id:Option<&str>,args:&Value,witness:&mut ScopeRelease)->Result<Value>{
    let o=args.as_object().context("invalid text request")?;
    anyhow::ensure!(o.keys().all(|k|matches!(k.as_str(),"id"|"revision"|"detail_id"|"field"|"offset"|"limit"|"cursor")),"invalid text request");
    let id=o.get("id").and_then(Value::as_str).filter(|v|valid_item_id(v)).context("invalid item ID")?;
    let detail=o.get("detail_id").and_then(Value::as_str).filter(|v|valid_item_id(v)).context("invalid detail ID")?;
    let revision=o.get("revision").and_then(Value::as_u64).filter(|v|*v>0).context("invalid revision")?;
    let field=o.get("field").and_then(Value::as_str).filter(|v|matches!(*v,"note_text"|"annotation_text"|"annotation_comment")).context("invalid field")?;
    let limit=match o.get("limit"){None=>4096,Some(v)=>v.as_u64().filter(|v|(1..=MAX_CHARS).contains(v)).context("invalid limit")?};
    anyhow::ensure!(!(o.contains_key("offset")&&o.contains_key("cursor")),"ambiguous range");
    anyhow::ensure!(cap.library||cap.approved_ids.contains(id),"item unavailable");
    let grant_id=grant_id.context("grant required")?;
    let library=LibraryReader::open(&s.root)?;
    let live=cap.live_collection_keys(&s.root);
    let(approved,keys)=if cap.library{(None,None)}else{(Some(&cap.approved_ids),Some(&live))};
    let actual=library.load_many_exact(&[(id.to_owned(),revision)],approved,keys)?;
    let m=actual.first().context("item unavailable")?;
    anyhow::ensure!(actual.len()==1&&m.id==id&&m.revision==revision&&cap.permits_with_keys(m,&live),"item unavailable");
    let digest=item_manifest_digest(m)?;
    let scope=cap.scope();
    let sign=|offset:u64|->Result<[u8;32]>{
        let message=serde_json::to_vec(&("lit-item-text-v1",id,revision,detail,field,limit,offset,digest,&scope,grant_id))?;
        Ok(detail_cursor_mac(&s.cursor_key,&message))
    };
    let offset=match o.get("cursor"){
        Some(c)=>{
            let token=c.as_str().filter(|s|s.len()==54).context("invalid cursor")?;
            let raw=URL_SAFE_NO_PAD.decode(token)?;
            anyhow::ensure!(raw.len()==40&&URL_SAFE_NO_PAD.encode(&raw)==token,"invalid cursor");
            let offset=u64::from_be_bytes(raw[..8].try_into()?);
            anyhow::ensure!(bool::from(sign(offset)?.as_slice().ct_eq(&raw[8..])),"invalid cursor");
            offset
        }
        None=>match o.get("offset"){None=>0,Some(v)=>v.as_u64().filter(|v|*v<=MAX_OFFSET).context("invalid offset")?},
    };
    let body=if field=="note_text"{
        let mut found=m.notes.iter().filter(|n|n.id==detail);
        let n=found.next().context("detail unavailable")?;
        anyhow::ensure!(found.next().is_none(),"ambiguous detail");
        n.text.as_str()
    }else{
        let mut found=m.annotations.iter().filter(|a|a.id==detail);
        let a=found.next().context("detail unavailable")?;
        anyhow::ensure!(found.next().is_none(),"ambiguous detail");
        if field=="annotation_text"{a.text.as_str()}else{a.comment.as_str()}
    };
    let total=u64::try_from(body.chars().count())?;
    anyhow::ensure!(total<=MAX_OFFSET&&offset<=total,"range unavailable");
    let end=offset.checked_add(limit).context("range overflow")?.min(total);
    let text=body.chars().skip(usize::try_from(offset)?).take(usize::try_from(end-offset)?).collect::<String>();
    let next_cursor=if end<total{
        let mut raw=[0u8;40];
        raw[..8].copy_from_slice(&end.to_be_bytes());raw[8..].copy_from_slice(&sign(end)?);
        Some(URL_SAFE_NO_PAD.encode(raw))
    }else{None};
    let data=json!({"id":id,"revision":revision,"detail_id":detail,"field":field,"offset_unit":"unicode_scalar","offset":offset,"end_offset":end,"total":total,"text":text,"next_cursor":next_cursor});
    anyhow::ensure!(serde_json::to_vec(&data)?.len()<=64*1024,"text response exceeds budget");
    if !cap.library{witness.keys=Some(live);}
    witness.batch_items.push((m.id.clone(),m.revision,digest));
    Ok(data)
}
