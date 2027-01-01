//! Host-only disclosure guard. Never put a credential value in a denial,
//! event, receipt, or model-facing alias. A blocked mutation may already
//! have committed locally; callers must not report it as a clean refusal.
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD}, Engine};
use serde_json::Value;
use crate::execution_security_signal::{AlertCategory,SecurityAlertChannel};
use std::sync::{Arc,RwLock};

type Matcher = Arc<dyn Fn(&[u8])->bool + Send + Sync>;
type Projector = Arc<dyn Fn(&str,Option<uuid::Uuid>)->Option<String> + Send + Sync>;
type DynamicPatternBound = Arc<dyn Fn()->usize + Send + Sync>;
enum PatternBound{Unknown,Fixed(usize),Dynamic(DynamicPatternBound)}
impl PatternBound{
    fn max(&self)->Option<usize>{match self{Self::Unknown=>None,Self::Fixed(n)=>Some(*n),Self::Dynamic(read)=>Some(read())}}
}
#[derive(Clone,Default)]
pub struct ResultGuard {
    state: Arc<RwLock<GuardState>>,
    // Policy state is shared; the observer remains scoped to this attempt.
    alerts:Option<SecurityAlertChannel>,
}
#[derive(Default)]
struct GuardState{policy:Policy,revision:u64}
#[derive(Default)]
enum Policy {
    /// No owner manager attached by this caller; baseline field/path guard.
    #[default]
    Baseline,
    Managed(Matcher,Option<Projector>,PatternBound),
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
    pub(crate) fn for_attempt(&self,alerts:SecurityAlertChannel)->Result<Self>{
        ensure!(self.alerts.is_none(),"Security observation channel already scoped");
        Ok(Self{state:self.state.clone(),alerts:Some(alerts)})
    }
    pub(crate) fn alert_scope(&self)->Option<&crate::execution_security_signal::SecurityAlertScope>{
        self.alerts.as_ref().map(SecurityAlertChannel::scope)
    }
    /// Called only when an actual known native/XML external tool invocation
    /// was rejected by its reviewed catalog. NOT an OS-level network audit.
    pub(crate) fn report_denied_external_tool(&self,name:&str){
        if crate::agent_profiles::permission_class(name)==Some(crate::agent_profiles::PermissionClass::External){
            let category=if matches!(name,"search_public_literature"|"search_missing_reference"|"stage_reference_pdf"|"request_selected_browser_navigation"){
                AlertCategory::NetworkRequested
            }else{AlertCategory::ExternalOperation};
            self.report_attempt(category);
        }
    }
    pub(crate) fn report_attempt(&self,category:AlertCategory){
        if let Some(channel)=&self.alerts{channel.report_attempt(category);}
    }
    fn deny<T>(&self,category:AlertCategory)->Result<T>{
        self.report_attempt(category);Err(Withheld.into())
    }
    pub fn replace_matcher(&self,matcher:Matcher) {
        self.replace(Policy::Managed(matcher,None,PatternBound::Unknown));
    }
    pub fn replace_matcher_and_projector(&self,matcher:Matcher,projector:Projector) {
        self.replace(Policy::Managed(matcher,Some(projector),PatternBound::Unknown));
    }
    /// Only a trusted manager can supply the exact maximum known literal or
    /// encoded-pattern byte length. Legacy/unknown bounds retain whole-turn
    /// buffering; the model never specifies this value.
    pub fn replace_matcher_and_projector_with_bound(&self,matcher:Matcher,projector:Projector,max_pattern_bytes:usize){
        self.replace(Policy::Managed(matcher,Some(projector),PatternBound::Fixed(max_pattern_bytes)));
    }
    /// A host-owned redaction registry may acquire a new, previously unknown
    /// value during an owner modal. Keep the same policy revision while
    /// observing its current maximum pattern length at each release fence.
    /// If the bound increases, recheck the entire joined prefix before any
    /// further release. Already-released pre-enrollment bytes cannot be
    /// retroactively withheld. Never a model-provided bound.
    pub fn replace_matcher_and_projector_with_dynamic_bound(&self,matcher:Matcher,projector:Projector,max_pattern_bytes:DynamicPatternBound){
        self.replace(Policy::Managed(matcher,Some(projector),PatternBound::Dynamic(max_pattern_bytes)));
    }
    fn replace(&self,policy:Policy){
        if let Ok(mut state)=self.state.write(){
            match state.revision.checked_add(1){
                Some(next)=>{state.revision=next;state.policy=policy;}
                None=>state.policy=Policy::Blocked,
            }
        }
    }
    /// A projected copy for an owner-initiated message, not a tool grant.
    /// Never mutate the composer while typing. Unknown prefix matches get
    /// a non-resolvable mask, never a new secret or fake alias.
    pub fn project_prompt(&self,text:&str)->Result<String>{self.project_prompt_for_scope(text,None)}
    pub fn project_prompt_for_scope(&self,text:&str,scope:Option<uuid::Uuid>)->Result<String>{
        let mut projected={
            let state=self.state.read().map_err(|_|Withheld)?;
            match &state.policy{
                Policy::Blocked=>return Err(Withheld.into()),
                Policy::Managed(matcher,projector,_) if matcher(text.as_bytes())=>match projector{
                    Some(projector)=>projector(text,scope).ok_or(Withheld)?,
                    None=>"[credential withheld; use private secret request]".into(),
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
            let marker="[credential or sensitive locator withheld; use private secret request]";
            self.check_bytes(marker.as_bytes())?;return Ok(marker.into());
        }
        Ok(projected)
    }
    /// Set before catalog changes (and keep on vault failure).
    pub fn block(&self) {self.replace(Policy::Blocked);}
    /// No known pattern bound means no prefix may be released.
    pub fn requires_buffering(&self)->bool {
        !self.state.read().is_ok_and(|s|matches!(&s.policy,Policy::Baseline|Policy::Managed(_,_,PatternBound::Fixed(_)|PatternBound::Dynamic(_))))
    }
    pub fn check_bytes(&self,bytes:&[u8])->Result<()> {
        // The callback is never invoked while holding shared credential
        // policy state. The typed report cannot turn a refusal into a grant.
        let category=match self.state.read(){
            Err(_)=>Some(AlertCategory::DisclosureBoundaryUnavailable),
            Ok(state)=>classify_policy(&state.policy,bytes),
        };
        match category{Some(c)=>self.deny(c),None=>Ok(())}
    }
    pub(crate) fn stream(&self,force_defer:bool)->Result<TextStream>{
        let state=match self.state.read(){Ok(s)=>s,Err(_)=>return self.deny(AlertCategory::DisclosureBoundaryUnavailable)};
        let max=match &state.policy{
            Policy::Baseline=>Some(0),
            Policy::Managed(_,_,bound)=>bound.max(),
            Policy::Blocked=>{drop(state);return self.deny(AlertCategory::DisclosureBoundaryUnavailable)},
        };
        Ok(TextStream{revision:state.revision,overlap:max.unwrap_or(0).saturating_sub(1),released:0,deferred:force_defer||max.is_none()})
    }
    pub fn check_json(&self,value:&Value)->Result<()> {
        self.check_bytes(&[])?;
        let mut pending=vec![value];
        let mut count=0usize;
        while let Some(v)=pending.pop(){
            count+=1;
            if count>65_536||pending.len()>65_536{return self.deny(AlertCategory::DisclosureBoundaryUnavailable);}
            match v {
                Value::String(s)=>self.check_bytes(s.as_bytes())?,
                // The wire serializes these scalars as text too. A known
                // registered numeric credential is not safe simply because
                // a tool converted it to a JSON number. Apply the existing
                // matcher, not a heuristic ban on numbers/booleans/null.
                Value::Number(n)=>self.check_bytes(n.to_string().as_bytes())?,
                Value::Bool(b)=>self.check_bytes(if *b {b"true"} else {b"false"})?,
                Value::Null=>self.check_bytes(b"null")?,
                Value::Array(a)=>{
                    if a.len().saturating_add(pending.len())>65_536{return self.deny(AlertCategory::DisclosureBoundaryUnavailable);}
                    pending.extend(a);
                }
                Value::Object(o)=>{
                    if o.len().saturating_add(pending.len())>65_536{return self.deny(AlertCategory::DisclosureBoundaryUnavailable);}
                    for(k,v)in o {
                        self.check_bytes(k.as_bytes())?;
                        // An actual credential payload is not an ordinary tool
                        // argument/result. Null/empty means absent and an exact
                        // opaque alias is safe metadata, not permission or an
                        // execution grant. All scalar values still undergo the
                        // known-secret matcher independently of the key.
                        if credential_key(k){
                            if !(v.is_null()||v.as_str().is_some_and(|s|s.is_empty()||exact_alias(s))||v.as_array().is_some_and(Vec::is_empty)||v.as_object().is_some_and(serde_json::Map::is_empty)){return self.deny(AlertCategory::CredentialResult);}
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
                            if s.len()>16*1024*1024{return self.deny(AlertCategory::DisclosureBoundaryUnavailable);}
                            let decoded=match STANDARD.decode(s).or_else(|_|STANDARD_NO_PAD.decode(s)).or_else(|_|URL_SAFE.decode(s)).or_else(|_|URL_SAFE_NO_PAD.decode(s)){Ok(data)=>data,Err(_)=>return self.deny(AlertCategory::DisclosureBoundaryUnavailable)};
                            self.check_bytes(&decoded)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
fn classify_policy(policy:&Policy,bytes:&[u8])->Option<AlertCategory>{
    match policy{
        Policy::Blocked=>Some(AlertCategory::DisclosureBoundaryUnavailable),
        Policy::Managed(matcher,_,_) if matcher(bytes)=>Some(AlertCategory::CredentialResult),
        _=>std::str::from_utf8(bytes).ok().and_then(sensitive_text),
    }
}

/// A watermark over the single canonical joined response. It withholds an
/// unfinished token and maximum encoded-pattern lookbehind, rather than
/// trusting ACP chunk boundaries. Credential-like structured prose is deferred
/// from its first marker to completion. This is not a covert-channel detector.
pub(crate) struct TextStream{revision:u64,overlap:usize,released:usize,deferred:bool}
impl TextStream{
    pub(crate) fn defer(&mut self){self.deferred=true;}
    pub(crate) fn ready<'a>(&mut self,guard:&ResultGuard,joined:&'a str)->Result<&'a str>{
        let state=match guard.state.read(){Ok(s)=>s,Err(_)=>return guard.deny(AlertCategory::DisclosureBoundaryUnavailable)};
        if state.revision!=self.revision||matches!(&state.policy,Policy::Blocked){
            drop(state);return guard.deny(AlertCategory::DisclosureBoundaryUnavailable);
        }
        let pending=match joined.get(self.released..){Some(p)=>p,None=>{drop(state);return guard.deny(AlertCategory::DisclosureBoundaryUnavailable)}};
        if self.deferred{return Ok("")}
        // New known values can appear after a private owner response. A
        // larger bound requires checking the already-joined prefix before
        // releasing any additional suffix; never shrink the lookbehind.
        if let Policy::Managed(_,_,PatternBound::Dynamic(bound))=&state.policy{
            let needed=bound().saturating_sub(1);
            if needed>self.overlap{
                if let Some(category)=classify_policy(&state.policy,joined.as_bytes()){drop(state);return guard.deny(category);}
                self.overlap=needed;
            }
        }
        let lower=pending.to_ascii_lowercase();
        // Never release quoted assignments, multiline PEM, or bearer header
        // prefixes until their complete joined response is available. A
        // partial marker remains inside the trailing unfinished token.
        if pending.contains('"')||lower.contains("authorization")||lower.contains("-----begin")||has_plain_credential_key(pending){
            self.deferred=true;return Ok("")
        }
        if let Some(category)=classify_policy(&state.policy,pending.as_bytes()){drop(state);return guard.deny(category);}
        if let Policy::Managed(_,_,PatternBound::Dynamic(bound))=&state.policy{
            let needed=bound().saturating_sub(1);
            if needed>self.overlap{
                if let Some(category)=classify_policy(&state.policy,joined.as_bytes()){drop(state);return guard.deny(category);}
                self.overlap=needed;
            }
        }
        let limit=pending.len().saturating_sub(self.overlap);
        let mut end=0;
        let mut path_token=false;
        for (i,c) in pending.char_indices(){
            let after=i+c.len_utf8();if after>limit{break}
            if c.is_whitespace(){end=after;path_token=false;}
            else if matches!(c,'/'|'\\'|'／'|'＼'){path_token=true;}
            // Han characters are not ASCII provider-token characters; normal
            // Chinese prose need not wait for a space. Do not split a path
            // token containing Han characters or a compatibility separator.
            else if !path_token&&('\u{4e00}'..='\u{9fff}').contains(&c){end=after;}
        }
        let start=self.released;self.released+=end;
        Ok(&joined[start..self.released])
    }
    pub(crate) fn finish<'a>(&mut self,guard:&ResultGuard,joined:&'a str)->Result<&'a str>{
        let state=match guard.state.read(){Ok(s)=>s,Err(_)=>return guard.deny(AlertCategory::DisclosureBoundaryUnavailable)};
        if state.revision!=self.revision{drop(state);return guard.deny(AlertCategory::DisclosureBoundaryUnavailable);}
        if let Some(category)=classify_policy(&state.policy,joined.as_bytes()){drop(state);return guard.deny(category);}
        let rest=match joined.get(self.released..){Some(p)=>p,None=>{drop(state);return guard.deny(AlertCategory::DisclosureBoundaryUnavailable)}};
        self.released=joined.len();Ok(rest)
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
/// Recognize conventional credential variable names, not arbitrary opaque
/// strings or scientific identifiers named "key". No claim of exhaustive
/// unknown-secret detection is made.
fn plain_credential_key(key:&str)->bool{
    let upper=key.to_ascii_uppercase();
    credential_key(key)||["_API_KEY","_ACCESS_TOKEN","_REFRESH_TOKEN","_AUTH_TOKEN","_SECRET_KEY","_ACCESS_KEY","_CLIENT_SECRET","_PASSWORD","_PRIVATE_KEY","_CREDENTIAL"].iter().any(|suffix|upper.ends_with(suffix))
}
fn has_plain_credential_key(text:&str)->bool{
    text.split(|c:char|!c.is_ascii_alphanumeric()&&!matches!(c,'_'|'-')).any(plain_credential_key)
}
/// Conservative env/config assignment guard. Empty values, comparisons and
/// existing opaque aliases are metadata, not raw credential payloads.
fn contains_plain_credential_assignment(text:&str)->bool{
    let bytes=text.as_bytes();let mut i=0;
    let token=|b:u8|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-');
    while i<bytes.len(){
        if !token(bytes[i]){i+=1;continue}
        let start=i;while i<bytes.len()&&token(bytes[i]){i+=1;}
        if !plain_credential_key(&text[start..i]){continue}
        let tail=text[i..].trim_start_matches([' ','\t']);
        let Some(after)=tail.strip_prefix('=')else{continue};
        if after.starts_with('='){continue}
        let value=after.trim_start_matches([' ','\t']);
        if value.is_empty()||value.starts_with(['\n','\r','#',';']){continue}
        let value=if value.starts_with(['"','\'']){
            let q=value.as_bytes()[0] as char;
            let Some(end)=value[1..].find(q)else{return true};
            &value[1..1+end]
        }else{value.split(|c:char|c.is_whitespace()||matches!(c,';'|','|'#')).next().unwrap_or("")};
        if !value.is_empty()&&!exact_alias(value)&&!matches!(value,"[credential withheld]"|"null"|"None"){return true}
    }
    false
}
fn sensitive_text(text:&str)->Option<AlertCategory> {
    let lower=text.to_ascii_lowercase();
    if lower.contains("-----begin private key-----")||lower.contains("-----begin openssh private key-----")||
        lower.contains("-----begin rsa private key-----")||lower.contains("-----begin ec private key-----")||
        lower.contains("-----begin encrypted private key-----")||
        lower.contains("authorization: bearer ")||lower.contains("authorization: basic ")||
        !potential_credential_spans(text).is_empty()||contains_credential_assignment(text)||contains_plain_credential_assignment(text) {
        return Some(AlertCategory::CredentialResult)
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
            return Some(AlertCategory::SensitiveLocator)
        }
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]fn watermark_never_releases_incomplete_prefix_or_known_literal()->Result<()>{
        let g=ResultGuard::default();
        let mut stream=g.stream(false)?;let mut joined="普通文本 ".to_owned();
        assert_eq!(stream.ready(&g,&joined)?,"普通文本 ");
        joined.push_str("sk-proj-Synt");
        assert_eq!(stream.ready(&g,&joined)?,"");
        joined.push_str("heticCode0123456789Example ");
        assert!(stream.ready(&g,&joined).is_err());
        let known="private value across lines";
        g.replace_matcher_and_projector_with_bound(Arc::new(move|bytes|bytes.windows(known.len()).any(|w|w==known.as_bytes())),
            Arc::new(|_,_|None),known.len());
        let mut stream=g.stream(false)?;
        let mut joined="ordinary safe text ".repeat(10);
        assert!(!stream.ready(&g,&joined)?.is_empty());
        joined.push_str("private value ");
        assert!(!stream.ready(&g,&joined)?.contains("private"));
        joined.push_str("across lines ");
        assert!(stream.ready(&g,&joined).is_err());
        let mut stream=g.stream(false)?;
        g.block();assert!(stream.ready(&g,"safe ").is_err());Ok(())
    }
    #[test]fn dynamic_redaction_guard_protects_owner_enrollment_without_invalidating_turn()->Result<()>{
        use std::sync::atomic::{AtomicBool,Ordering};
        let guard=ResultGuard::default();
        let active=Arc::new(AtomicBool::new(false));let matcher=active.clone();let bound=active.clone();
        let secret=b"fixture-inserted-secret-value";
        guard.replace_matcher_and_projector_with_dynamic_bound(
            Arc::new(move|b|matcher.load(Ordering::Acquire)&&b.windows(secret.len()).any(|x|x==secret)),
            Arc::new(|_,_|Some("[credential withheld]".into())),
            Arc::new(move||if bound.load(Ordering::Acquire){secret.len()}else{0})
        );
        let mut stream=guard.stream(false)?;
        let mut text="Initial ordinary text ".to_owned();
        assert_eq!(stream.ready(&guard,&text)?,"Initial ordinary text ");
        active.store(true,Ordering::Release);
        text.push_str("fixture-inserted-");
        assert_eq!(stream.ready(&guard,&text)?,"");
        text.push_str("secret-value ");
        assert!(stream.ready(&guard,&text).is_err());
        assert!(stream.finish(&guard,&text).is_err());
        Ok(())
    }
    #[test]fn plain_assignment_and_split_stream_protect_unknown_credential_values()->Result<()>{
        let g=ResultGuard::default();
        assert!(g.check_bytes(b"OPENAI_API_KEY=opaque-fixture-value").is_err());
        assert!(g.check_bytes(b"export SERVICE_PASSWORD = 'opaque-fixture-value'").is_err());
        let safe=format!("API_KEY=secret:{}",uuid::Uuid::new_v4());
        g.check_bytes(safe.as_bytes())?;
        g.check_bytes(b"API_KEY=\"\"; count=2")?;
        assert!(!g.project_prompt("API_KEY=opaque-fixture-value")?.contains("opaque-fixture-value"));
        let mut stream=g.stream(false)?;
        let mut joined="API_KEY ".to_owned();assert_eq!(stream.ready(&g,&joined)?,"");
        joined.push_str("= ");assert_eq!(stream.ready(&g,&joined)?,"");
        joined.push_str("opaque-fixture-value ");assert_eq!(stream.ready(&g,&joined)?,"");
        assert!(stream.finish(&g,&joined).is_err());
        Ok(())
    }
    #[test]fn structured_and_unknown_matcher_bounds_are_deferred()->Result<()>{
        let g=ResultGuard::default();let mut stream=g.stream(false)?;
        let mut joined="safe ".to_owned();assert_eq!(stream.ready(&g,&joined)?,"safe ");
        joined.push_str("Authorization: ");assert_eq!(stream.ready(&g,&joined)?,"");
        joined.push_str("Bearer synthetic-unknown");assert_eq!(stream.ready(&g,&joined)?,"");
        assert!(stream.finish(&g,&joined).is_err());
        g.replace_matcher(Arc::new(|_|false));
        let mut stream=g.stream(false)?;assert_eq!(stream.ready(&g,"normal text ")?,"");
        assert_eq!(stream.finish(&g,"normal text ")?, "normal text ");Ok(())
    }
    #[test]fn known_canonical_json_scalars_are_guarded_without_banning_ordinary_metrics()->Result<()> {
        const NUMERIC:&str="73926410582739";
        let guard=ResultGuard::default();
        // No heuristic inference from a long ordinary decimal or a normal
        // usage/timing/statistics field before an owner matcher knows it.
        let value=json!({"measurements":[73926410582739u64,{"seconds":3.25,"ok":true,"absent":null}]});
        guard.check_json(&value)?;
        guard.replace_matcher(Arc::new(|bytes|bytes.windows(NUMERIC.len()).any(|part|part==NUMERIC.as_bytes())));
        assert!(guard.check_json(&value).is_err());
        assert!(guard.check_json(&json!(-73926410582739i64)).is_err());
        assert!(guard.check_json(&json!({"read_tokens":NUMERIC})).is_err());
        guard.check_json(&json!({"read_tokens":42,"seconds":3.25,"flags":[true,false,null]}))?;
        // A matcher may also explicitly know a canonical boolean/null
        // literal; ordinary unrelated typed scalars remain permitted.
        guard.replace_matcher(Arc::new(|bytes|bytes==b"true"||bytes==b"null"));
        assert!(guard.check_json(&json!({"flag":true})).is_err());
        assert!(guard.check_json(&json!([null])).is_err());
        guard.check_json(&json!({"flag":false,"count":42}))?;
        Ok(())
    }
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
