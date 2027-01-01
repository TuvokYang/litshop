//! Normalize only actual server-provided diagnostic/token data against the
//! exact current UTF-8 snapshot and negotiated UTF-16 coordinates. No local
//! language guessing, external URI navigation, markup execution, or fake
//! severity. A malformed batch does not partially install highlights.
use crate::{OffsetRange,Position,Range,TextSnapshot};
use anyhow::{ensure,Context,Result};
use serde_json::Value;
use std::collections::BTreeSet;

pub const MAX_DIAGNOSTICS:usize=4096;
const MAX_DIAGNOSTIC_TEXT_BYTES:usize=1024*1024;
const MAX_DIAGNOSTIC_MESSAGE_BYTES:usize=16*1024;
pub const MAX_SEMANTIC_TOKENS:usize=65_536;
const MAX_SEMANTIC_LABEL_BYTES:usize=4*1024*1024;
const MAX_SEMANTIC_MODIFIER_ENTRIES:usize=262_144;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Severity{Error,Warning,Information,Hint}
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum DiagnosticCode{Integer(i32),String(String)}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct Diagnostic{
    pub range:Range,pub bytes:OffsetRange,pub severity:Option<Severity>,
    pub message:String,pub source:Option<String>,pub code:Option<DiagnosticCode>,
}
fn plain_display(text:&str,max:usize)->Result<String>{
    ensure!(text.len()<=max,"LSP display text exceeds bound");
    let mut out=String::with_capacity(text.len());
    for c in text.chars(){
        // Do not let bidi/zero-width/control characters conceal an actual
        // diagnostic in a native or WebView plain-text projection.
        if (c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))
            ||matches!(c,'\u{00ad}'|'\u{061c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'){
            use std::fmt::Write;write!(&mut out,"\\u{{{:04X}}}",c as u32)?;
        }else{out.push(c);}
        ensure!(out.len()<=max,"LSP escaped display text exceeds bound");
    }Ok(out)
}
fn optional_string(v:Option<&Value>,max:usize)->Result<Option<String>>{
    v.map(|v|plain_display(v.as_str().context("Invalid LSP string")?,max)).transpose()
}
pub fn normalize_diagnostics(snapshot:&TextSnapshot,value:&Value)->Result<Vec<Diagnostic>>{
    let items=value.as_array().context("Invalid LSP diagnostic array")?;
    ensure!(items.len()<=MAX_DIAGNOSTICS,"LSP diagnostic count exceeds bound");
    let mut rows=Vec::with_capacity(items.len());let mut text_bytes=0usize;
    for item in items{
        let item=item.as_object().context("Invalid LSP diagnostic")?;
        let range:Range=serde_json::from_value(item.get("range").context("Missing LSP diagnostic range")?.clone())?;
        let bytes=snapshot.range_bytes(range).context("Invalid LSP diagnostic UTF-16 range")?;
        let severity=item.get("severity").map(|v|match v.as_u64(){
            Some(1)=>Ok(Severity::Error),Some(2)=>Ok(Severity::Warning),Some(3)=>Ok(Severity::Information),Some(4)=>Ok(Severity::Hint),
            _=>anyhow::bail!("Invalid LSP diagnostic severity"),
        }).transpose()?;
        let message=plain_display(item.get("message").and_then(Value::as_str).context("Missing LSP diagnostic message")?,MAX_DIAGNOSTIC_MESSAGE_BYTES)?;
        let source=optional_string(item.get("source"),1024)?;
        let code=item.get("code").map(|v|->Result<DiagnosticCode>{
            if let Some(n)=v.as_i64(){Ok(DiagnosticCode::Integer(i32::try_from(n).context("Invalid LSP diagnostic code")?))}
            else{Ok(DiagnosticCode::String(plain_display(v.as_str().context("Invalid LSP diagnostic code")?,1024)?))}
        }).transpose()?;
        // RelatedInformation/data/codeDescription are not followed or
        // converted to hyperlinks, file reads, commands or authority.
        text_bytes=text_bytes.saturating_add(message.len()).saturating_add(source.as_ref().map_or(0,String::len))
            .saturating_add(match code.as_ref(){Some(DiagnosticCode::String(s))=>s.len(),_=>0});
        ensure!(text_bytes<=MAX_DIAGNOSTIC_TEXT_BYTES,"LSP diagnostic text budget exceeded");
        rows.push(Diagnostic{range,bytes,severity,message,source,code});
    }Ok(rows)
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct SemanticLegend{token_types:Vec<String>,token_modifiers:Vec<String>}
impl SemanticLegend{
    pub fn token_types(&self)->&[String]{&self.token_types}
    pub fn token_modifiers(&self)->&[String]{&self.token_modifiers}
    pub fn from_wire(value:&Value)->Result<Self>{
        fn labels(v:&Value,max:usize)->Result<Vec<String>>{
            let rows=v.as_array().context("Invalid LSP semantic legend")?;
            ensure!(rows.len()<=max,"LSP semantic legend exceeds bound");
            let mut seen=BTreeSet::new();let mut labels=Vec::with_capacity(rows.len());
            for row in rows{
                let label=row.as_str().context("Invalid LSP semantic label")?;
                ensure!(!label.is_empty()&&label.len()<=64&&label.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'.'))
                    &&seen.insert(label),"Invalid or duplicate LSP semantic label");labels.push(label.into());
            }Ok(labels)
        }
        let token_types=labels(value.get("tokenTypes").context("Missing semantic token types")?,256)?;
        ensure!(!token_types.is_empty(),"Empty semantic token legend");
        let token_modifiers=labels(value.get("tokenModifiers").context("Missing semantic modifiers")?,32)?;
        Ok(Self{token_types,token_modifiers})
    }
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct SemanticToken{
    pub range:Range,pub bytes:OffsetRange,pub token_type:String,pub modifiers:Vec<String>,
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct NormalizedSemanticTokens{pub tokens:Vec<SemanticToken>,pub result_id:Option<String>}
fn uinteger(v:&Value)->Result<u32>{
    v.as_u64().filter(|&n|n<=i32::MAX as u64).map(|n|n as u32).context("Invalid LSP semantic uinteger")
}
fn result_id(value:Option<&Value>)->Result<Option<String>>{
    value.map(|v|{
        let s=v.as_str().context("Invalid LSP result ID")?;
        ensure!(s.len()<=256&&!s.chars().any(char::is_control),"LSP result ID exceeds bound");Ok(s.to_owned())
    }).transpose()
}
pub fn normalize_semantic_tokens(snapshot:&TextSnapshot,legend:&SemanticLegend,value:&Value)->Result<NormalizedSemanticTokens>{
    ensure!(!value.is_null(),"No semantic token result");
    ensure!(legend.token_types.len()<=256&&!legend.token_types.is_empty()&&legend.token_modifiers.len()<=32,"Invalid negotiated LSP legend");
    let data=value.get("data").and_then(Value::as_array).context("Missing LSP full semantic token data")?;
    ensure!(data.len()%5==0&&data.len()/5<=MAX_SEMANTIC_TOKENS,"Invalid or excessive semantic token data");
    let mut line=0u32;let mut start=0u32;let mut previous:Option<Position>=None;
    let mut tokens=Vec::with_capacity(data.len()/5);
    let mut label_bytes=0usize;let mut modifier_entries=0usize;
    for chunk in data.chunks_exact(5){
        let delta_line=uinteger(&chunk[0])?;let delta_start=uinteger(&chunk[1])?;let length=uinteger(&chunk[2])?;
        let kind=uinteger(&chunk[3])? as usize;let mask=uinteger(&chunk[4])?;
        ensure!(length>0,"Zero-length LSP semantic token");
        line=line.checked_add(delta_line).context("LSP semantic line overflow")?;
        start=if delta_line==0{start.checked_add(delta_start).context("LSP semantic column overflow")?}else{delta_start};
        let end=start.checked_add(length).context("LSP semantic length overflow")?;
        let range=Range{start:Position{line,character:start},end:Position{line,character:end}};
        ensure!(previous.is_none_or(|p|p<=range.start),"Overlapping or unsorted LSP semantic token");
        // Client did not advertise multiline or overlap support. Both
        // endpoints must be exact UTF-16 positions on this actual line.
        let bytes=snapshot.range_bytes(range).context("Invalid LSP semantic UTF-16 range")?;
        let token_type=legend.token_types.get(kind).context("Unnegotiated semantic token type")?.clone();
        let valid=if legend.token_modifiers.len()==32{u32::MAX}else{(1u32<<legend.token_modifiers.len())-1};
        ensure!(mask&!valid==0,"Unnegotiated semantic modifier bits");
        // A compact bitset cannot cause millions of allocated modifier
        // strings. Bound expanded metadata before cloning actual labels.
        let selected=legend.token_modifiers.iter().enumerate().filter(|(i,_)|mask&(1u32<<*i)!=0);
        let count=selected.clone().count();
        let modifier_bytes=selected.clone().map(|(_,s)|s.len()).sum::<usize>();
        modifier_entries=modifier_entries.saturating_add(count);
        label_bytes=label_bytes.saturating_add(modifier_bytes).saturating_add(token_type.len());
        ensure!(modifier_entries<=MAX_SEMANTIC_MODIFIER_ENTRIES&&label_bytes<=MAX_SEMANTIC_LABEL_BYTES,
            "LSP expanded semantic metadata budget exceeded");
        let modifiers=selected.map(|(_,s)|s.clone()).collect();
        previous=Some(range.end);tokens.push(SemanticToken{range,bytes,token_type,modifiers});
    }
    Ok(NormalizedSemanticTokens{tokens,result_id:result_id(value.get("resultId"))?})
}
/// Exact accepted raw base for the negotiated delta method. Never exposed
/// to the editor, never used to paint the old source. LSP edits address
/// integer-array offsets, not normalized token indexes.
pub(crate) struct SemanticBase{pub(crate) result_id:String,pub(crate) data:Vec<u32>}
const MAX_RAW_SEMANTIC_VALUES:usize=MAX_SEMANTIC_TOKENS*5;
fn raw_values(value:&Value)->Result<Vec<u32>>{
    let rows=value.as_array().context("Missing raw semantic token array")?;
    ensure!(rows.len()<=MAX_RAW_SEMANTIC_VALUES,"Raw semantic values exceed bound");
    rows.iter().map(uinteger).collect()
}
fn semantic_delta(base:&[u32],edits:&Value)->Result<Vec<u32>>{
    let edits=edits.as_array().context("Invalid semantic edit array")?;
    ensure!(edits.len()<=128,"Semantic edit count exceeds bound");
    let mut rows=Vec::with_capacity(edits.len());let mut inserted=0usize;let mut deleted=0usize;
    for edit in edits{
        let start=uinteger(edit.get("start").context("Missing semantic edit start")?)? as usize;
        let count=uinteger(edit.get("deleteCount").context("Missing semantic delete count")?)? as usize;
        let end=start.checked_add(count).context("Semantic edit offset overflow")?;
        ensure!(end<=base.len(),"Semantic edit outside exact base array");
        let data=edit.get("data").map(raw_values).transpose()?.unwrap_or_default();
        inserted=inserted.checked_add(data.len()).context("Semantic inserted values overflow")?;
        deleted=deleted.checked_add(count).context("Semantic deleted values overflow")?;
        ensure!(inserted<=MAX_RAW_SEMANTIC_VALUES&&deleted<=base.len(),"Semantic delta exceeds aggregate bound");
        rows.push((start,end,data));
    }
    // Every offset is in the SAME old raw array. Servers need not sort edits.
    rows.sort_unstable_by_key(|r|r.0);
    let mut cursor=0usize;let mut previous=None;
    let capacity=base.len().checked_sub(deleted).and_then(|n|n.checked_add(inserted)).context("Semantic delta length overflow")?;
    ensure!(capacity<=MAX_RAW_SEMANTIC_VALUES&&capacity%5==0,"Invalid reconstructed semantic array length");
    let mut next=Vec::with_capacity(capacity);
    for (start,end,data) in rows{
        ensure!(start>=cursor&&previous!=Some(start),"Overlapping or ambiguous same-offset semantic edits");
        next.extend_from_slice(&base[cursor..start]);next.extend(data);
        cursor=end;previous=Some(start);
    }
    next.extend_from_slice(&base[cursor..]);
    ensure!(next.len()==capacity,"Semantic delta length mismatch");
    Ok(next)
}
/// A delta response may also return a full replacement. In both cases
/// normalize the ENTIRE reconstructed data against the current snapshot,
/// never display a retained old range or a partially installed edit.
pub(crate) fn semantic_response(snapshot:&TextSnapshot,legend:&SemanticLegend,value:&Value,
    base:Option<&SemanticBase>)->Result<(NormalizedSemanticTokens,Option<SemanticBase>)>{
    ensure!(value.is_object()&&value.get("data").is_some()!=value.get("edits").is_some(),"Expected one full or delta semantic result");
    let raw=if let Some(data)=value.get("data"){raw_values(data)?}else{
        let base=base.context("Unrequested semantic delta response")?;
        semantic_delta(&base.data,value.get("edits").unwrap())?
    };
    let id=result_id(value.get("resultId"))?.filter(|s|!s.is_empty());
    if let (Some(base),Some(id))=(base,id.as_ref()){
        ensure!(base.result_id!=*id||base.data==raw,"Semantic result ID reused for different data");
    }
    // Normalizer's existing full-only atomic validation and expanded label
    // limits also apply to reconstructed delta responses.
    let mut full=serde_json::json!({"data":&raw});
    if let Some(id)=id.as_ref(){full["resultId"]=serde_json::json!(id);}
    let result=normalize_semantic_tokens(snapshot,legend,&full)?;
    let next=id.map(|result_id|SemanticBase{result_id,data:raw});
    Ok((result,next))
}

pub(crate) fn normalize_pull_diagnostics(snapshot:&TextSnapshot,value:&Value)->Result<Vec<Diagnostic>>{
    // We never send previousResultId, so an unchanged-only or partial
    // workspace report is not an exact new document result.
    ensure!(value.get("kind").and_then(Value::as_str)==Some("full"),"Unsupported LSP diagnostic report kind");
    normalize_diagnostics(snapshot,value.get("items").context("Missing LSP diagnostic report items")?)
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]fn raw_semantic_delta_uses_unsorted_integer_offsets_and_rejects_overlap()->Result<()>{
        let doc=TextSnapshot::from_text("a😀".into())?;
        let legend=SemanticLegend::from_wire(&json!({"tokenTypes":["variable","keyword"],"tokenModifiers":["readonly"]}))?;
        let (_,base)=semantic_response(&doc,&legend,&json!({"resultId":"r1","data":[0,1,2,0,1]}),None)?;
        let base=base.unwrap();
        let (result,next)=semantic_response(&doc,&legend,&json!({"resultId":"r2","edits":[
            {"start":4,"deleteCount":1,"data":[0]},{"start":3,"deleteCount":1,"data":[1]}]}),Some(&base))?;
        assert_eq!(result.tokens[0].token_type,"keyword");assert!(result.tokens[0].modifiers.is_empty());
        assert_eq!(next.unwrap().data,vec![0,1,2,1,0]);
        for edits in [json!([{"start":3,"deleteCount":2,"data":[1,0]},{"start":4,"deleteCount":1,"data":[0]}]),
            json!([{"start":99,"deleteCount":0}]),json!([{"start":0,"deleteCount":1}]),
            json!([{"start":1,"deleteCount":0,"data":[1]},{"start":1,"deleteCount":0,"data":[2]}])]{
            assert!(semantic_response(&doc,&legend,&json!({"edits":edits}),Some(&base)).is_err());
        }
        assert!(semantic_response(&doc,&legend,&json!({"edits":[]}),None).is_err());
        assert!(semantic_response(&doc,&legend,&json!({"resultId":"r1","edits":[{"start":3,"deleteCount":1,"data":[1]}]}),Some(&base)).is_err());
        assert!(normalize_semantic_tokens(&doc,&legend,&Value::Null).is_err());
        Ok(())
    }
    #[test]fn exact_diagnostic_severity_and_surrogate_rejection()->Result<()>{
        let doc=TextSnapshot::from_text("a😀b\r\n尾".into())?;
        let items=json!([{"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"message":"Actual warning","severity":2},
            {"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":1}},"message":"No severity\u{202e}"}]);
        let rows=normalize_diagnostics(&doc,&items)?;
        assert_eq!(rows[0].severity,Some(Severity::Warning));assert_eq!(&doc.text()[rows[0].bytes.start..rows[0].bytes.end],"😀");
        assert_eq!(rows[1].severity,None);assert!(rows[1].message.contains("\\u{202E}"));
        let mut invalid=items.clone();invalid[0]["range"]["end"]["character"]=json!(2);
        assert!(normalize_diagnostics(&doc,&invalid).is_err());Ok(())
    }
    #[test]fn bitset_semantic_expansion_is_bounded()->Result<()>{
        let doc=TextSnapshot::from_text("a".repeat(4096))?;
        let modifiers=(0..31).map(|i|format!("modifier{i}_{}","x".repeat(48))).collect::<Vec<_>>();
        let legend=SemanticLegend::from_wire(&json!({"tokenTypes":["variable"],"tokenModifiers":modifiers}))?;
        let mut data=Vec::new();
        for i in 0..4096{data.extend_from_slice(&[0,if i==0{0}else{1},1,0,i32::MAX]);}
        assert!(normalize_semantic_tokens(&doc,&legend,&json!({"data":data})).is_err());
        Ok(())
    }
    #[test]fn semantic_relative_full_exact_types_and_negative_offsets()->Result<()>{
        let doc=TextSnapshot::from_text("a😀 b\n中文".into())?;
        let legend=SemanticLegend::from_wire(&json!({"tokenTypes":["variable","keyword"],"tokenModifiers":["readonly"]}))?;
        let data=json!({"resultId":"r1","data":[0,0,1,0,1,0,1,2,1,0,1,0,2,0,0]});
        let tokens=normalize_semantic_tokens(&doc,&legend,&data)?;
        assert_eq!(tokens.result_id.as_deref(),Some("r1"));
        assert_eq!(tokens.tokens[0].modifiers,vec!["readonly"]);assert_eq!(&doc.text()[tokens.tokens[1].bytes.start..tokens.tokens[1].bytes.end],"😀");
        for data in [json!([0,2,1,0,0]),json!([0,1,1,0,0]),json!([0,0,1,2,0]),json!([0,0,1,0,2]),
            json!([0,0,2,0,0,0,0,1,0,0]),json!([0,0,99,0,0]),json!([0,0,0,0,0]),json!([0,0,1])]{
            assert!(normalize_semantic_tokens(&doc,&legend,&json!({"data":data})).is_err());
        }Ok(())
    }
}
