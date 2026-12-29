//! Conservative literal research identifier candidates in an already
//! reviewed text snapshot. No URL decoding, provider lookup, or inferred
//! bibliographic identity. Offsets always index the exact original UTF-8.
use serde_json::{json,Value};

const MAX_CANDIDATES:usize=32;
const MAX_LITERAL_BYTES:usize=256;
#[derive(Clone,Copy)]
enum Marker{Doi,Arxiv,Pmid,PmidUrl}
impl Marker{
    fn kind(self)->&'static str{match self{Self::Doi=>"doi",Self::Arxiv=>"arxiv",Self::Pmid|Self::PmidUrl=>"pmid"}}
}
const MARKERS:[(&str,Marker,bool);6]=[
    ("https://doi.org/",Marker::Doi,false),
    ("https://arxiv.org/abs/",Marker::Arxiv,false),
    ("https://pubmed.ncbi.nlm.nih.gov/",Marker::PmidUrl,false),
    ("doi:",Marker::Doi,true),
    ("arxiv:",Marker::Arxiv,true),
    ("pmid:",Marker::Pmid,true),
];

fn boundary(text:&str,start:usize)->bool{
    text[..start].chars().next_back().is_none_or(|c|c.is_whitespace()||matches!(c,'('| '[' | '{' | '<' | '"' | '\''))
}
fn uint_digits(s:&str,min:usize,max:usize)->bool{
    (min..=max).contains(&s.len())&&s.bytes().all(|b|b.is_ascii_digit())
}
fn doi_literal(s:&str)->bool{
    let Some((registrant,suffix))=s.strip_prefix("10.").and_then(|s|s.split_once('/'))else{return false;};
    // Conservative subset: fail rather than stripping a punctuation suffix
    // whose meaning may be part of the DOI. Never consume URL credentials,
    // query strings, fragments or encoded delimiters.
    uint_digits(registrant,4,9)&&suffix.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        &&suffix.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
        &&suffix.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'/'))
}
fn arxiv_literal(s:&str)->bool{
    // Modern explicit arXiv identifier only; legacy category identifiers,
    // PDFs and URI query strings are not normalized or guessed.
    let (base,version)=match s.split_once('v'){Some((base,v))=>(base,Some(v)),None=>(s,None)};
    let Some((date,number))=base.split_once('.')else{return false;};
    if !uint_digits(date,4,4)||!uint_digits(number,4,5){return false;}
    let month=date.as_bytes();
    let month=(month[2]-b'0')*10+(month[3]-b'0');
    (1..=12).contains(&month)&&version.is_none_or(|v|uint_digits(v,1,3)&&!v.starts_with('0'))
}
fn pmid_literal(s:&str)->bool{uint_digits(s,1,10)&&!s.starts_with('0')}
/// Return a complete bounded non-whitespace token; there is no partial
/// extraction from overlong, malformed or ambiguous tokens.
fn literal_token(text:&str,start:usize)->Option<&str>{
    let remaining=text.get(start..)?;
    let mut end=0;
    for (i,c) in remaining.char_indices(){
        if c.is_whitespace(){end=i;break;}
        end=i+c.len_utf8();
        if end>MAX_LITERAL_BYTES{return None;}
    }
    (end>0).then(||&remaining[..end])
}
fn match_literal(marker:Marker,token:&str)->Option<&str>{
    let valid=match marker{
        Marker::Doi=>doi_literal(token),Marker::Arxiv=>arxiv_literal(token),
        Marker::Pmid=>pmid_literal(token),
        Marker::PmidUrl=>return Some(token.strip_suffix('/').unwrap_or(token)).filter(|s|pmid_literal(s)),
    };
    valid.then_some(token)
}
pub(crate) fn candidates(text:&str,page_sha256:&str)->Value{
    let mut entries=Vec::new();let mut truncated=false;
    for (start,_) in text.char_indices(){
        if !boundary(text,start){continue;}
        for &(prefix,marker,allow_space) in &MARKERS{
            let Some(part)=text.as_bytes().get(start..start+prefix.len())else{continue;};
            if !part.eq_ignore_ascii_case(prefix.as_bytes()){continue;}
            let mut literal_start=start+prefix.len();
            if allow_space{
                // No crossing a newline to invent an association.
                while text.as_bytes().get(literal_start).is_some_and(|b|matches!(b,b' '|b'\t')){
                    literal_start+=1;
                }
            }
            let Some(literal)=literal_token(text,literal_start).and_then(|t|match_literal(marker,t))else{continue;};
            if entries.len()==MAX_CANDIDATES{truncated=true;break;}
            entries.push(json!({"kind":marker.kind(),"literal":literal,"byte_start":literal_start,"byte_end":literal_start+literal.len()}));
            break;
        }
        if truncated{break;}
    }
    json!({"source":"owner_selected_browser_snapshot","data_is_untrusted":true,"identifiers_verified":false,
        "page_sha256":page_sha256,"candidates":entries,"truncated":truncated})
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_unicode_offsets_and_no_ambiguous_partial_identifiers(){
        let text="研究 DOI: 10.1234/ABC-1 arXiv:2401.12345v2 PMID:12345678 https://doi.org/10.98765/def https://arxiv.org/abs/2501.01234 https://pubmed.ncbi.nlm.nih.gov/456/\n            xDOI:10.1234/hidden doi:10.123/bad doi:10.1234/partial. doi:10.1234/foo;PMID:1234 doi:10.1234/abc?secret=never             https://elsewhere.invalid/?doi:10.1234/private arxiv:2413.12345 arxiv:2401.12345v0             arxiv:abc/9901234 PMID:000023 PMID:123abc PMID:\n1234 https://pubmed.ncbi.nlm.nih.gov/123/?secret=x";
        let result=candidates(text,"fixture");
        let rows=result["candidates"].as_array().unwrap();
        assert_eq!(rows.iter().map(|r|r["literal"].as_str().unwrap()).collect::<Vec<_>>(),
            ["10.1234/ABC-1","2401.12345v2","12345678","10.98765/def","2501.01234","456"]);
        for row in rows {
            let start=row["byte_start"].as_u64().unwrap() as usize;let end=row["byte_end"].as_u64().unwrap() as usize;
            assert_eq!(text.get(start..end),row["literal"].as_str());
        }
        assert_eq!(result["identifiers_verified"],false);
        assert_eq!(result["truncated"],false);
        assert!(result.get("text").is_none());assert!(!result.to_string().contains("secret"));
    }
    #[test]
    fn bounded_occurrences_preserve_literal_case_without_normalizing(){
        let text="doi: 10.1234/Case ".repeat(MAX_CANDIDATES+3);
        let out=candidates(&text,"fixture");
        assert_eq!(out["candidates"].as_array().unwrap().len(),MAX_CANDIDATES);
        assert_eq!(out["truncated"],true);
        assert_eq!(out["candidates"][0]["literal"],"10.1234/Case");
        let long=format!("DOI: 10.1234/{}",&"a".repeat(300));
        assert!(candidates(&long,"fixture")["candidates"].as_array().unwrap().is_empty());
    }
}
