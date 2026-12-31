//! Host-only disclosure guard. Never put a credential value in a denial,
//! event, receipt, or model-facing alias. A blocked mutation may already
//! have committed locally; callers must not report it as a clean refusal.
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD}, Engine};
use serde_json::Value;
use std::sync::{Arc,RwLock};

type Matcher = Arc<dyn Fn(&[u8])->bool + Send + Sync>;
type Projector = Arc<dyn Fn(&str,Option<uuid::Uuid>)->Option<String> + Send + Sync>;
#[derive(Clone,Default)]
pub struct ResultGuard {
    state: Arc<RwLock<Policy>>,
}
#[derive(Default)]
enum Policy {
    /// No owner manager attached by this caller; baseline field/path guard.
    #[default]
    Baseline,
    Managed(Matcher,Option<Projector>),
    Blocked,
}
#[derive(Debug)]
pub struct Withheld;
impl std::fmt::Display for Withheld {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        f.write_str("Execution data withheld by the credential boundary; inspect local state before retrying")
    }
}
impl std::error::Error for Withheld {}
impl ResultGuard {
    pub fn replace_matcher(&self,matcher:Matcher) {
        if let Ok(mut state)=self.state.write(){*state=Policy::Managed(matcher,None);}
    }
    pub fn replace_matcher_and_projector(&self,matcher:Matcher,projector:Projector) {
        if let Ok(mut state)=self.state.write(){*state=Policy::Managed(matcher,Some(projector));}
    }
    /// A projected copy for an owner-initiated message, not a tool grant.
    /// Never mutate the composer while typing. Unknown prefix matches get
    /// a non-resolvable mask, never a new secret or fake alias.
    pub fn project_prompt(&self,text:&str)->Result<String>{self.project_prompt_for_scope(text,None)}
    pub fn project_prompt_for_scope(&self,text:&str,scope:Option<uuid::Uuid>)->Result<String>{
        let mut projected={
            let state=self.state.read().map_err(|_|Withheld)?;
            match &*state{
                Policy::Blocked=>return Err(Withheld.into()),
                Policy::Managed(matcher,projector) if matcher(text.as_bytes())=>match projector{
                    Some(projector)=>projector(text,scope).ok_or(Withheld)?,
                    None=>"[credential withheld; use credential manager]".into(),
                },
                _=>text.to_owned(),
            }
        };
        for range in potential_credential_spans(&projected).into_iter().rev(){
            let token=&projected[range.clone()];
            let prefix_len=if token.starts_with("sk-proj-"){8}else if token.starts_with("github_pat_"){11}else if token.starts_with("ghp_"){4}else{4};
            let prefix_end=(prefix_len+4).min(token.len().saturating_sub(8));
            let mask=format!("{}******{} [unregistered credential]",&token[..prefix_end],&token[token.len()-4..]);
            projected.replace_range(range,&mask);
        }
        // Unknown raw credential expressions or protected locators have no
        // trustworthy alias; withhold rather than guess or send plaintext.
        if self.check_bytes(projected.as_bytes()).is_err(){
            let marker="[credential or sensitive locator withheld; use credential manager]";
            self.check_bytes(marker.as_bytes())?;return Ok(marker.into());
        }
        Ok(projected)
    }
    /// Set before catalog changes (and keep on vault failure).
    pub fn block(&self) {if let Ok(mut state)=self.state.write(){*state=Policy::Blocked;}}
    /// Whether a manager snapshot or a blocked state exists. The actual ACP
    /// transport currently buffers all provider text, including baseline
    /// sessions, since a prefix match can also span arbitrary chunks.
    pub fn requires_buffering(&self)->bool {
        !self.state.read().is_ok_and(|s|matches!(*s,Policy::Baseline))
    }
    pub fn check_bytes(&self,bytes:&[u8])->Result<()> {
        let state=self.state.read().map_err(|_|Withheld)?;
        match &*state {
            Policy::Blocked=>return Err(Withheld.into()),
            Policy::Managed(matcher,_) if matcher(bytes)=>return Err(Withheld.into()),
            _=>{}
        }
        if let Ok(text)=std::str::from_utf8(bytes) {
            ensure!(!sensitive_text(text),Withheld);
        }
        Ok(())
    }
    pub fn check_json(&self,value:&Value)->Result<()> {
        self.check_bytes(&[])?;
        let mut pending=vec![value];
        let mut count=0usize;
        while let Some(v)=pending.pop(){
            count+=1;
            ensure!(count<=65_536&&pending.len()<=65_536,Withheld);
            match v {
                Value::String(s)=>self.check_bytes(s.as_bytes())?,
                Value::Array(a)=>{
                    ensure!(a.len().saturating_add(pending.len())<=65_536,Withheld);
                    pending.extend(a);
                }
                Value::Object(o)=>{
                    ensure!(o.len().saturating_add(pending.len())<=65_536,Withheld);
                    for(k,v)in o {
                        self.check_bytes(k.as_bytes())?;
                        // An actual credential payload is not an ordinary tool
                        // argument/result. Null/empty means absent, numbers are
                        // not credentials, and an exact opaque alias is safe
                        // metadata, not permission or an execution grant.
                        if credential_key(k){
                            ensure!(v.is_null()||v.as_str().is_some_and(|s|s.is_empty()||exact_alias(s))||v.as_array().is_some_and(Vec::is_empty)||v.as_object().is_some_and(serde_json::Map::is_empty),Withheld);
                        }
                        pending.push(v);
                    }
                    // Workspace reads / typed attachments often encode a
                    // larger binary blob; matching a base64 encoding of just
                    // the secret misses alignment inside that blob.
                    let encoded=o.get("encoding").and_then(Value::as_str)==Some("base64");
                    for key in ["data_base64","blob","data"] {
                        if (key=="data_base64"||encoded&&key=="data"||o.get("mimeType").is_some()&&matches!(key,"data"|"blob"))&&o.get(key).and_then(Value::as_str).is_some(){
                            let s=o[key].as_str().unwrap();
                            ensure!(s.len()<=16*1024*1024,Withheld);
                            let decoded=STANDARD.decode(s).or_else(|_|STANDARD_NO_PAD.decode(s)).or_else(|_|URL_SAFE.decode(s)).or_else(|_|URL_SAFE_NO_PAD.decode(s)).map_err(|_|Withheld)?;
                            self.check_bytes(&decoded)?;
                        }
                    }
                }
                _=>{},
            }
        }
        Ok(())
    }
}
fn exact_alias(s:&str)->bool {
    s.strip_prefix("secret:").and_then(|v|uuid::Uuid::parse_str(v).ok())
        .is_some_and(|id|!id.is_nil()&&s==format!("secret:{id}"))
}
fn credential_key(key:&str)->bool {
    let key=key.to_ascii_lowercase().replace(['_','-'],"");
    matches!(key.as_str(),"apikey"|"accesstoken"|"refreshtoken"|"idtoken"|"authtoken"|"clientsecret"|"password"|"passwd"|"privatekey"|"authorization"|"cookie"|"setcookie"|"awssecretaccesskey"|"secretaccesskey"|"credential"|"credentials"|"secret")
}
/// Source byte range only. A potential credential is not authorization, and
/// must be registered through the owner-side manager before becoming an alias.
pub fn potential_credential_spans(text:&str)->Vec<std::ops::Range<usize>>{
    let bytes=text.as_bytes();
    let mut out=vec![];
    let mut i=0;
    while i<bytes.len(){
        let token_byte=|b:u8|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-');
        if !token_byte(bytes[i]){i+=1;continue}
        let start=i;while i<bytes.len()&&token_byte(bytes[i]){i+=1;}
        let token=&text[start..i];
        let suffix=if let Some(s)=token.strip_prefix("sk-proj-"){Some((s,24))}
            else if let Some(s)=token.strip_prefix("sk-"){Some((s,20))}
            else if let Some(s)=token.strip_prefix("ghp_"){Some((s,30))}
            else if let Some(s)=token.strip_prefix("github_pat_"){Some((s,30))}
            else if let Some(s)=token.strip_prefix("xoxb-"){Some((s,20))}
            else if token.len()==20&&token.starts_with("AKIA")&&token[4..].bytes().all(|b|b.is_ascii_uppercase()||b.is_ascii_digit()){Some((&token[4..],16))}
            else{None};
        if let Some((suffix,min))=suffix{
            // Placeholder strings and low-information examples are not
            // automatically registered. Real-shaped tokens are withheld,
            // never shown as claims about a provider's authentication.
            let lower=suffix.to_ascii_lowercase();
            let diverse=suffix.bytes().collect::<std::collections::BTreeSet<_>>().len()>=5;
            if suffix.len()>=min&&diverse&&!lower.starts_with("example")&&!lower.starts_with("placeholder")&&!lower.starts_with("xxxx"){
                out.push(start..i);
                if out.len()>=128{break;}
            }
        }
    }
    out
}
fn contains_credential_assignment(text:&str)->bool{
    // Quoted JSON string fields inside XML, Markdown, or provider messages.
    // A whole structured tool payload is checked separately; this catches
    // plain-text representations before they enter a transcript.
    let mut rest=text;
    while let Some(open)=rest.find('"'){
        let tail=&rest[open+1..];let Some(close)=tail.find('"')else{break};
        let key=&tail[..close];let after=tail[close+1..].trim_start();
        rest=&tail[close+1..];
        if !credential_key(key){continue}
        let Some(value)=after.strip_prefix(':').map(str::trim_start).and_then(|s|s.strip_prefix('"'))else{continue};
        let Some(end)=value.find('"')else{return true};
        let raw=&value[..end];
        if !raw.is_empty()&&!exact_alias(raw)&&raw!="[credential withheld]"&&
            !raw.strip_prefix("[******; ").and_then(|x|x.strip_suffix(']')).is_some_and(exact_alias){return true}
    }
    false
}
fn sensitive_text(text:&str)->bool {
    let lower=text.to_ascii_lowercase();
    if lower.contains("-----begin private key-----")||lower.contains("-----begin openssh private key-----")||
        lower.contains("-----begin rsa private key-----")||lower.contains("-----begin ec private key-----")||
        lower.contains("-----begin encrypted private key-----")||
        lower.contains("authorization: bearer ")||lower.contains("authorization: basic ")||
        !potential_credential_spans(text).is_empty()||contains_credential_assignment(text) {
        return true
    }
    for token in text.split(|c:char|c.is_whitespace()||matches!(c,'"'|'\''|'<'|'>'|'('|')'|'['|']'|'{'|'}'|','|';'|'='|'\x60')) {
        let token=token.trim_matches(|c|matches!(c,'!'|'?'));
        if token.is_empty()||exact_alias(token) {continue}
        // The locator classifier is *not* a prose classifier. In particular
        // applying ADS detection to arbitrary colons/URLs would deny DOI,
        // JSON, Markdown timestamps and safe opaque aliases. Only probable
        // path tokens are fed to it. Typed workspace locators have their own
        // authoritative validation even when the name is an ordinary word.
        let t=token.to_ascii_lowercase();
        let path_like=(token.contains(['/','\\'])&&!t.starts_with("http://")&&!t.starts_with("https://"))
            ||t.starts_with(".env")||t.starts_with(".ssh")||t.starts_with(".aws")
            ||t.starts_with("id_rsa")||t.starts_with("id_ed25519")||t.ends_with(".pem")||t.ends_with(".p12")
            ||t.ends_with(".pfx")||t.ends_with(".ppk")||t.ends_with(".key");
        if path_like&&crate::sensitive_locator::classify(token).is_some_and(|d|matches!(d.kind(),
            crate::sensitive_locator::SensitiveLocatorKind::CredentialDirectory|
            crate::sensitive_locator::SensitiveLocatorKind::CredentialFile|
            crate::sensitive_locator::SensitiveLocatorKind::PrivateKeyContainer)){
            return true
        }
    }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]fn exact_match_keys_nested_and_binary_and_safe_alias()->Result<()> {
        let guard=ResultGuard::default();
        let secret=b"synthetic-guard-secret-314159";
        guard.replace_matcher(Arc::new(move|bytes|bytes.windows(secret.len()).any(|w|w==secret)));
        for v in [json!({"content":"synthetic-guard-secret-314159"}),json!({"nested":{"synthetic-guard-secret-314159":true}}),
            json!({"encoding":"base64","data":STANDARD.encode([b"P".as_slice(),secret,b"Z"].concat())}),
            json!({"private_key":"unregistered credential"}),json!({"content":"see ~/.ssh/id_rsa"})] {
            assert!(guard.check_json(&v).is_err());
        }
        let alias=format!("secret:{}",uuid::Uuid::new_v4());
        guard.check_json(&json!({"credential":alias,"read_tokens":50,"status":"ready","url":"https://example.com:443/x","message":"token 1:2, DOI 10.1000/test.0; use secret alias"}))?;
        assert!(potential_credential_spans("sk-xxxxxxxxxxxxxxxxxxxxxxxx and sk-example-123456789abcdefghijkl").is_empty());
        assert_eq!(potential_credential_spans("abc sk-proj-SyntheticCode0123456789Example test").len(),1);
        let message=guard.project_prompt("abc sk-proj-SyntheticCode0123456789Example test")?;
        assert!(message.starts_with("abc sk-proj-")&&message.contains("******")&&message.ends_with(" test")&&!message.contains("0123456789"));
        guard.block();assert!(guard.check_json(&json!({"status":"ready"})).is_err());Ok(())
    }
}
