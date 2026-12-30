//! Source citation-key evidence is distinct from an active native citation key.
//! No key is generated here. Preserve all recognized occurrences in one
//! deterministic receipt, including malformed or contradictory values.
use super::*;
use rusqlite::types::ValueRef;

#[derive(Default)]
pub(super) struct SourceCitationKeys {
    occurrences: Vec<Occurrence>,
    encoded_bytes: usize,
}
#[derive(Serialize)]
struct Occurrence {
    field_id: i64,
    value_id: Option<i64>,
    source: &'static str,
    raw: Value,
    candidate: Option<String>,
    invalid: bool,
}
const MAX_OCCURRENCES: usize = 256;
const MAX_RECEIPT_BYTES: usize = 1024 * 1024;
const INVALID: &str = "invalid source key retained";
const CONFLICTING: &str = "conflicting source keys retained";
fn valid_key(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'|b':'|b'.'))
}
impl SourceCitationKeys {
    fn push(&mut self, occurrence: Occurrence) -> Result<()> {
        anyhow::ensure!(self.occurrences.len() < MAX_OCCURRENCES,
            "source citation-key occurrence limit exceeded; no unit publication");
        let bytes=serde_json::to_vec(&occurrence)?.len();
        self.encoded_bytes=self.encoded_bytes.checked_add(bytes.saturating_add(1))
            .context("source citation-key receipt overflow")?;
        anyhow::ensure!(self.encoded_bytes<=MAX_RECEIPT_BYTES-2,
            "source citation-key receipt exceeds limit; no unit publication");
        self.occurrences.push(occurrence);
        Ok(())
    }
    pub(super) fn observe(&mut self,name:&str,field_id:i64,value_id:Option<i64>,raw:ValueRef<'_>)->Result<()> {
        if name=="citationKey" {
            if let ValueRef::Text(t)|ValueRef::Blob(t)=raw {
                anyhow::ensure!(t.len()<=MAX_RECEIPT_BYTES,
                    "source citation-key value exceeds limit; no unit publication");
            }
            let (raw,candidate,invalid)=match raw {
                // Empty native text is an unset field. A present SQL NULL
                // (including a dangling value reference) is malformed evidence.
                ValueRef::Null=>(Value::Null,None,true),
                ValueRef::Text(t)=>match std::str::from_utf8(t){
                    Ok("")=>(json!(""),None,false),
                    Ok(s)=>(json!(s),Some(s.to_owned()),!valid_key(s)),
                    Err(_)=>(json!({"type":"text","encoding":"hex","value":hex::encode(t)}),None,true),
                },
                ValueRef::Integer(n)=>(json!({"type":"integer","value":n}),None,true),
                // Preserve exact IEEE representation, including any special value.
                ValueRef::Real(n)=>(json!({"type":"real","bits":format!("{:016x}",n.to_bits())}),None,true),
                ValueRef::Blob(b)=>(json!({"type":"blob","encoding":"hex","value":hex::encode(b)}),None,true),
            };
            self.push(Occurrence{field_id,value_id,source:"native",raw,candidate,invalid})?;
        } else if name=="extra" {
            if let ValueRef::Text(t)=raw {
                // Extra syntax is line-oriented. Preserve the exact documented
                // label/value line (including CRLF or final whitespace) separately
                // from the interpreted candidate; never trim a native field.
                for line in t.split_inclusive(|b|*b==b'\n') {
                    let Some(colon)=line.iter().position(|b|*b==b':') else{continue};
                    let Ok(label)=std::str::from_utf8(&line[..colon]) else{continue};
                    if !label.trim().eq_ignore_ascii_case("Citation Key")
                        && !label.trim().eq_ignore_ascii_case("CitationKey"){continue;}
                    anyhow::ensure!(line.len()<=MAX_RECEIPT_BYTES,
                        "source citation-key line exceeds limit; no unit publication");
                    let (raw,candidate,invalid)=match std::str::from_utf8(line){
                        Ok(text)=>{
                            let value=text[colon+1..].trim();
                            (json!(text),Some(value.to_owned()),!valid_key(value))
                        }
                        Err(_)=>(json!({"type":"text","encoding":"hex","value":hex::encode(line)}),None,true),
                    };
                    self.push(Occurrence{field_id,value_id,source:"extra",raw,candidate,invalid})?;
                }
            }
        }
        Ok(())
    }
    /// Returns a compact warning label when an owner must review a source
    /// ambiguity. Exact evidence lives in the independent unit, never logs.
    pub(super) fn project(self,extra:&mut BTreeMap<String,String>)->Result<Option<&'static str>>{
        extra.remove("citationKey");
        if self.occurrences.is_empty(){return Ok(None);}
        let claims=self.occurrences.iter().filter_map(|r|r.candidate.as_deref()).collect::<BTreeSet<_>>();
        let invalid=self.occurrences.iter().any(|r|r.invalid);
        let unresolved=if claims.len()>1{Some(CONFLICTING)}else if invalid{Some(INVALID)}else{None};
        if claims.len()==1 {
            let raw=*claims.iter().next().unwrap();
            extra.insert("source_citation_key".into(),raw.into());
            if unresolved.is_none(){extra.insert("citationKey".into(),raw.into());}
        }
        // Stable ordering independent of SQLite row order (including malformed
        // duplicate names/IDs). Raw line order can be reconstructed from Extra
        // itself; the receipt retains every recognized exact occurrence.
        let mut serialized=self.occurrences.iter().map(serde_json::to_string).collect::<std::result::Result<Vec<_>,_>>()?;
        serialized.sort();
        let bytes=serialized.iter().try_fold(2usize,|sum,row|sum.checked_add(row.len()+1)).context("source citation-key receipt overflow")?;
        anyhow::ensure!(bytes<=MAX_RECEIPT_BYTES,"source citation-key receipt exceeds limit; no unit publication");
        extra.insert("source_citation_keys_v1".into(),format!("[{}]",serialized.join(",")));
        if let Some(reason)=unresolved{extra.insert("citation_key_validation".into(),reason.into());}
        Ok(unresolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receipt_bounds_fail_before_retaining_excess_claims() {
        let mut keys=SourceCitationKeys::default();
        for n in 0..MAX_OCCURRENCES {
            keys.observe("citationKey",2,Some(n as i64),ValueRef::Text(b"Key")).unwrap();
        }
        assert!(keys.observe("citationKey",2,Some(257),ValueRef::Text(b"Other")).is_err());
        assert_eq!(keys.occurrences.len(),MAX_OCCURRENCES);
        let large=vec![b'x';MAX_RECEIPT_BYTES+1];
        let mut keys=SourceCitationKeys::default();
        assert!(keys.observe("citationKey",2,Some(1),ValueRef::Text(&large)).is_err());
        assert!(keys.occurrences.is_empty());
        let large=vec![b'x';MAX_RECEIPT_BYTES/2];
        assert!(keys.observe("citationKey",2,Some(1),ValueRef::Text(&large)).is_err());
        assert!(keys.occurrences.is_empty());
    }
}
