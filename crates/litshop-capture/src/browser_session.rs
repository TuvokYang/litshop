//! Ephemeral, owner-published browser evidence, never a live browser controller.
//! Only the authenticated desktop connector can publish; research callers can
//! review and read the exact immutable snapshot until replacement/revocation.
use anyhow::{anyhow, ensure, Context, Result};
use crate::browser_navigation::{self,ReviewedNavigation,BrowserLink,NavigationPublish,NavigationIdentity,NavigationDecision,NavigationHandoff};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex,atomic::{AtomicBool,Ordering}},
    time::{Duration, Instant},
};
use url::{Host, Url};
use uuid::Uuid;

pub(crate) const MAX_BROWSER_WIRE: usize = 256 * 1024;
const MAX_TEXT: usize = 32 * 1024;
const MAX_TITLE: usize = 512;
const PREPARE_TTL: Duration = Duration::from_secs(60);
const PAGE_TTL: Duration = Duration::from_secs(300);

#[derive(Clone, Serialize)]
pub struct BrowserPage {
    generation: String,
    tab_id: u64,
    origin: String,
    title: String,
    text: String,
    #[serde(skip)]
    navigation:Option<ReviewedNavigation>,
}
impl BrowserPage {
    pub fn generation(&self) -> &str {
        &self.generation
    }
    pub fn tab_id(&self) -> u64 {
        self.tab_id
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn navigation_links(&self)->&[BrowserLink]{self.navigation.as_ref().map(|n|n.links.as_slice()).unwrap_or_default()}
    pub fn navigation_supported(&self)->bool{self.navigation.as_ref().is_some_and(|n|!n.links.is_empty())}
    pub fn navigation_source(&self)->Option<&str>{self.navigation.as_ref().map(|n|n.identity.url.as_str())}
}

#[derive(Clone)]
pub struct BrowserSession(Arc<Mutex<Session>>);
struct Session {
    running: bool,
    pending: Option<Pending>,
    page: Option<(BrowserPage, Instant)>,
    navigation:Option<PendingNavigation>,
}
struct PendingNavigation{revoked:Arc<AtomicBool>,generation:String,identity:NavigationIdentity,extension:String,handoff:NavigationHandoff,expires:Instant}
struct Pending {
    generation: String,
    extension: String,
    origin: String,
    tab_id: u64,
    digest: String,
    expires: Instant,
    navigation:bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Prepare {
    pub tab_id: u64,
    pub origin: String,
    pub digest: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Publish {
    pub generation: String,
    pub tab_id: u64,
    pub origin: String,
    pub title: String,
    pub text: String,
}
#[derive(Clone)]
pub struct BrowserSelection {
    session: BrowserSession,
    page: BrowserPage,
}
impl std::fmt::Debug for BrowserSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserSession").finish_non_exhaustive()
    }
}
impl std::fmt::Debug for BrowserSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserSelection")
            .field("generation", &self.page.generation)
            .field("tab_id", &self.page.tab_id)
            .finish_non_exhaustive()
    }
}
impl PartialEq for BrowserSelection {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.session.0, &other.session.0)
            && self.page.generation == other.page.generation
            && self.page.tab_id == other.page.tab_id
            && self.page.origin == other.page.origin
    }
}
impl Eq for BrowserSelection {}
impl BrowserSelection {
    pub fn current(&self) -> bool {
        self.read().is_ok()
    }
    /// Owner-facing exact disclosure preview. This is not a current-page check.
    pub fn page(&self) -> &BrowserPage {
        &self.page
    }
    /// Queue one exact desktop-reviewed link for explicit extension-owner
    /// confirmation. This does not navigate or certify a remote page load.
    pub fn queue_navigation(&self,link_id:&str,revoked:Arc<AtomicBool>)->Result<String>{
        let mut s=self.session.0.lock().map_err(|_|anyhow!("browser selection unavailable"))?;ensure!(s.running,"browser connector stopped");
        let (page,expires)=s.page.as_ref().context("browser page absent")?;ensure!(Instant::now()<*expires&&page.generation==self.page.generation&&page.tab_id==self.page.tab_id&&page.origin==self.page.origin,"browser page selection changed");
        let n=page.navigation.as_ref().context("selected tab has no navigation capability")?;let link=n.links.iter().find(|l|l.id==link_id).context("unknown reviewed visible link")?;
        let action_id=Uuid::new_v4().to_string();let handoff=NavigationHandoff{action_id:action_id.clone(),source_url:n.identity.url.clone(),target_url:link.url.clone(),label:link.label.clone(),link_id:link.id.clone()};
        let pending=PendingNavigation{revoked:revoked.clone(),generation:page.generation.clone(),identity:n.identity.clone(),extension:n.extension.clone(),handoff,expires:Instant::now()+Duration::from_secs(90)};
        ensure!(!revoked.load(Ordering::Acquire)&&s.navigation.as_ref().is_none_or(|p|Instant::now()>=p.expires||p.revoked.load(Ordering::Acquire)),"another navigation is awaiting owner confirmation");s.navigation=Some(pending);Ok(action_id)
    }
    pub fn cancel_navigation(&self,action_id:&str){if let Ok(mut s)=self.session.0.lock(){if s.navigation.as_ref().is_some_and(|p|p.generation==self.page.generation&&p.handoff.action_id==action_id){s.navigation=None;}}}
    pub fn read(&self) -> Result<BrowserPage> {
        self.session.read_reviewed(
            self.page.generation(),
            self.page.tab_id(),
            self.page.origin(),
        )
    }
}

// A domain-shaped HTTPS hostname is only an eligibility gate, not proof a
// page is public or that DNS resolved outside the local network. No DNS or
// network probing occurs here; the owner reviews the exact captured content.
fn ordinary_https_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    if host.ends_with('.') || host.len() > 253 || !host.contains('.') {
        return false;
    }
    let labels = host.split('.').collect::<Vec<_>>();
    if labels.iter().any(|label| {
        label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return false;
    }
    const PRIVATE_SUFFIXES: &[&str] = &[
        "local",
        "localhost",
        "internal",
        "intranet",
        "lan",
        "home",
        "corp",
        "test",
        "invalid",
        "onion",
        "arpa",
        "example",
    ];
    const AUTH_LABELS: &[&str] = &[
        "auth",
        "oauth",
        "sso",
        "login",
        "logon",
        "signin",
        "account",
        "accounts",
        "captcha",
        "challenge",
        "verify",
        "verification",
        "passport",
        "password",
    ];
    !PRIVATE_SUFFIXES.contains(labels.last().unwrap())
        && !labels.iter().any(|label| AUTH_LABELS.contains(label))
}
pub(crate) fn canonical_origin(origin: &str) -> bool {
    if origin.len() > 512 || origin.chars().any(char::is_control) {
        return false;
    }
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.origin().ascii_serialization() == origin
        && matches!(url.host(), Some(Host::Domain(host)) if ordinary_https_host(host))
}
fn invisible_format(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
        '\u{2060}'..='\u{206f}' | '\u{feff}')
}
pub(crate) fn safe_text(s: &str, limit: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= limit
        && !s
            .chars()
            .any(|c| invisible_format(c) || (c.is_control() && !matches!(c, '\n' | '\t')))
}
// Best-effort rejection of unmistakable credential/challenge content even
// if a local sender bypasses the extension's DOM check. This is not a DLP
// classifier or proof that all visible data is public.
pub(crate) fn sensitive_content(s: &str) -> bool {
    let lower = s.to_lowercase();
    let text = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    [
        "authorization: bearer",
        "-----begin private key-----",
        "-----begin rsa private key-----",
        "-----begin openssh private key-----",
        "-----begin ec private key-----",
        "password:",
        "password：",
        "access token:",
        "api key:",
        "one-time code:",
        "private key:",
        "access_token=",
        "api_key=",
        "sign in to your account",
        "log in to your account",
        "verify you are human",
        "verify your identity",
        "human verification",
        "robot verification",
        "security check",
        "验证码",
        "人机验证",
        "登录验证",
        "身份验证",
        "用户登录",
        "账号登录",
        "密码:",
        "密码：",
        "访问令牌:",
        "访问令牌：",
        "密钥:",
        "密钥：",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}
fn digest(title: &str, text: &str) -> String {
    // Separator cannot occur in validated content.
    let mut hash = Sha256::new();
    hash.update(title.as_bytes());
    hash.update([0]);
    hash.update(text.as_bytes());
    hex::encode(hash.finalize())
}
impl BrowserSession {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(Session {
            running: true,
            pending: None,
            page: None,
            navigation:None,
        })))
    }
    /// Returns only current, unexpired owner-published evidence.
    pub fn snapshot(&self) -> Option<BrowserPage> {
        let mut s = self.0.lock().ok()?;
        if !s.running {
            return None;
        }
        if s.page
            .as_ref()
            .is_some_and(|(_, expiry)| Instant::now() >= *expiry)
        {
            s.page = None;
            s.navigation=None;
        }
        s.page.as_ref().map(|(page, _)| page.clone())
    }
    pub fn review(&self) -> Option<BrowserSelection> {
        Some(BrowserSelection {
            session: self.clone(),
            page: self.snapshot()?,
        })
    }
    pub fn read_reviewed(
        &self,
        generation: &str,
        tab_id: u64,
        origin: &str,
    ) -> Result<BrowserPage> {
        let page = self
            .snapshot()
            .ok_or_else(|| anyhow!("browser page absent or expired"))?;
        ensure!(
            page.generation == generation && page.tab_id == tab_id && page.origin == origin,
            "browser page selection changed"
        );
        Ok(page)
    }
    /// Owner revocation; releases the page and any unpublished capability.
    pub fn clear(&self) {
        if let Ok(mut s) = self.0.lock() {
            s.pending = None;
            s.page = None;
            s.navigation=None;
        }
    }
    pub(crate) fn stop(&self) {
        if let Ok(mut s) = self.0.lock() {
            s.running = false;
            s.pending = None;
            s.page = None;
            s.navigation=None;
        }
    }
    pub(crate) fn prepare(&self, extension: &str, p: Prepare) -> Result<String> {self.prepare_mode(extension,p,false)}
    pub(crate) fn prepare_navigation(&self,extension:&str,p:Prepare)->Result<String>{self.prepare_mode(extension,p,true)}
    fn prepare_mode(&self, extension: &str, p: Prepare,navigation:bool) -> Result<String> {
        ensure!(
            canonical_origin(&p.origin)
                && p.tab_id <= 9_007_199_254_740_991
                && p.digest.len() == 64
                && p.digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
            "invalid browser page identity"
        );
        let mut s = self
            .0
            .lock()
            .map_err(|_| anyhow!("browser selection unavailable"))?;
        ensure!(s.running, "browser connector stopped");
        let generation = Uuid::new_v4().to_string();
        s.pending = Some(Pending {
            generation: generation.clone(),
            extension: extension.to_owned(),
            origin: p.origin,
            tab_id: p.tab_id,
            digest: p.digest,
            expires: Instant::now() + PREPARE_TTL,
            navigation,
        });
        Ok(generation)
    }
    pub(crate) fn publish(&self, extension: &str, p: Publish) -> Result<String> {
        let mut s = self
            .0
            .lock()
            .map_err(|_| anyhow!("browser selection unavailable"))?;
        ensure!(s.running, "browser connector stopped");
        let expected = s
            .pending
            .as_ref()
            .ok_or_else(|| anyhow!("browser capability absent"))?;
        ensure!(
            Instant::now() < expected.expires
                && expected.generation == p.generation
                && expected.extension == extension
                && expected.tab_id == p.tab_id
                && expected.origin == p.origin && !expected.navigation,
            "browser capability mismatch or expired"
        );
        // A matching attempt consumes the permission even on malformed content.
        let expected = s.pending.take().unwrap();
        ensure!(
            safe_text(&p.title, MAX_TITLE)
                && safe_text(&p.text, MAX_TEXT)
                && !sensitive_content(&p.title)
                && !sensitive_content(&p.text)
                && digest(&p.title, &p.text) == expected.digest,
            "browser preview changed or exceeded limits"
        );
        let generation = p.generation.clone();
        s.navigation=None;
        s.page = Some((
            BrowserPage {
                generation: p.generation,
                tab_id: p.tab_id,
                origin: p.origin,
                title: p.title,
                text: p.text,
                navigation:None,
            },
            Instant::now() + PAGE_TTL,
        ));
        Ok(generation)
    }
    pub(crate) fn publish_navigation(&self,extension:&str,p:NavigationPublish)->Result<String>{
        let mut s=self.0.lock().map_err(|_|anyhow!("browser selection unavailable"))?;ensure!(s.running,"browser connector stopped");
        let expected=s.pending.as_ref().context("browser navigation preview absent")?;
        ensure!(Instant::now()<expected.expires&&expected.navigation&&expected.generation==p.generation&&expected.extension==extension&&expected.tab_id==p.tab_id&&expected.origin==p.origin,"browser navigation preview mismatch");
        let expected=s.pending.take().unwrap();ensure!(safe_text(&p.title,MAX_TITLE)&&safe_text(&p.text,MAX_TEXT)&&!sensitive_content(&p.title)&&!sensitive_content(&p.text),"browser preview denied");
        let navigation=browser_navigation::validate_publish(&p,extension,&expected.digest)?;let generation=p.generation.clone();s.navigation=None;
        s.page=Some((BrowserPage{generation:p.generation,tab_id:p.tab_id,origin:p.origin,title:p.title,text:p.text,navigation:Some(navigation)},Instant::now()+PAGE_TTL));Ok(generation)
    }
    pub(crate) fn navigation_poll(&self,extension:&str,identity:NavigationIdentity)->Result<Option<NavigationHandoff>>{
        ensure!(browser_navigation::valid_identity(&identity),"invalid navigation context");let mut s=self.0.lock().map_err(|_|anyhow!("browser selection unavailable"))?;ensure!(s.running,"browser connector stopped");
        if s.navigation.as_ref().is_some_and(|n|Instant::now()>=n.expires||n.revoked.load(Ordering::Acquire)){s.navigation=None;}
        let Some(n)=s.navigation.as_ref()else{return Ok(None)};
        if n.extension!=extension||n.identity!=identity||!s.page.as_ref().is_some_and(|(p,expires)|Instant::now()<*expires&&p.generation==n.generation){return Ok(None)}
        Ok(Some(n.handoff.clone()))
    }
    pub(crate) fn navigation_decide(&self,extension:&str,decision:NavigationDecision,claim:bool)->Result<NavigationHandoff>{
        ensure!(browser_navigation::valid_identity(&decision.identity),"invalid navigation context");let mut s=self.0.lock().map_err(|_|anyhow!("browser selection unavailable"))?;ensure!(s.running,"browser connector stopped");
        let n=s.navigation.as_ref().context("navigation handoff absent")?;ensure!(!n.revoked.load(Ordering::Acquire)&&Instant::now()<n.expires&&n.handoff.action_id==decision.action_id&&n.extension==extension&&n.identity==decision.identity&&s.page.as_ref().is_some_and(|(p,expires)|Instant::now()<*expires&&p.generation==n.generation),"navigation handoff stale");
        let n=s.navigation.take().unwrap();if claim{s.page=None;s.pending=None;}Ok(n.handoff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXT: &str = "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ORIGIN: &str = "https://example.org";
    fn prepare(s: &BrowserSession, text: &str) -> String {
        s.prepare(
            EXT,
            Prepare {
                tab_id: 1,
                origin: ORIGIN.into(),
                digest: digest("Title", text),
            },
        )
        .unwrap()
    }
    fn publish(generation: String, text: &str) -> Publish {
        Publish {
            generation,
            tab_id: 1,
            origin: ORIGIN.into(),
            title: "Title".into(),
            text: text.into(),
        }
    }
    #[test]
    fn capability_bound_and_read_revoked() {
        let s = BrowserSession::new();
        let g = prepare(&s, "text");
        let mut wrong = publish(g.clone(), "text");
        wrong.tab_id = 2;
        assert!(s.publish(EXT, wrong).is_err());
        assert!(s.publish("other", publish(g.clone(), "text")).is_err());
        assert!(s.publish(EXT, publish(g.clone(), "changed")).is_err());
        assert!(s.publish(EXT, publish(g, "text")).is_err());
        let g = prepare(&s, "text");
        s.publish(EXT, publish(g.clone(), "text")).unwrap();
        assert!(s.publish(EXT, publish(g, "text")).is_err());
        let reviewed = s.review().unwrap();
        assert_eq!(reviewed.read().unwrap().text(), "text");
        let g = prepare(&s, "new");
        s.publish(EXT, publish(g, "new")).unwrap();
        assert!(reviewed.read().is_err());
        let reviewed = s.review().unwrap();
        s.stop();
        assert!(reviewed.read().is_err());
        assert!(s
            .prepare(
                EXT,
                Prepare {
                    tab_id: 1,
                    origin: ORIGIN.into(),
                    digest: digest("Title", "text")
                }
            )
            .is_err());
    }
    #[test]
    fn canonical_origin_and_limits() {
        for v in [
            "https://a:b@example.org",
            "https://example.org/path",
            "https://example.org?a=b",
            "https://example.org#frag",
            "file:///tmp/page",
            "https://example.org/",
            "http://example.org",
            "https://localhost",
            "https://127.0.0.1",
            "https://[::1]",
            "https://10.1.2.3",
            "https://private.internal",
            "https://intranet",
            "https://school.local",
            "https://example.org:8443",
            "https://auth.example.org",
            "https://example.org.",
        ] {
            assert!(!canonical_origin(v), "{v}");
        }
        assert!(canonical_origin(ORIGIN));
        assert!(!safe_text("null\0byte", 20));
        assert!(!safe_text("review\u{202e}hidden", 64));
        assert!(sensitive_content("Authorization:   Bearer synthetic_only"));
        assert!(sensitive_content("verify you are human"));
        let s = BrowserSession::new();
        let generation = prepare(&s, "password: synthetic-only");
        assert!(s
            .publish(EXT, publish(generation, "password: synthetic-only"))
            .is_err());
        assert!(!safe_text(&"a".repeat(MAX_TEXT + 1), MAX_TEXT));
        let s = BrowserSession::new();
        let g = prepare(&s, "text");
        s.0.lock().unwrap().pending.as_mut().unwrap().expires = Instant::now();
        assert!(s.publish(EXT, publish(g, "text")).is_err());
        let g = prepare(&s, "text");
        s.publish(EXT, publish(g, "text")).unwrap();
        let reviewed = s.review().unwrap();
        s.0.lock().unwrap().page.as_mut().unwrap().1 = Instant::now();
        assert!(reviewed.read().is_err());
        assert!(s.snapshot().is_none());
    }
    fn nav_snapshot(s:&BrowserSession)->(BrowserSelection,NavigationIdentity){
        let links=vec![browser_navigation::InputLink{label:"Paper two".into(),url:"https://example.org/papers/two".into()}];
        let url="https://example.org/papers/one";let document="123.45";let d=browser_navigation::digest("Title","Visible Paper two",url,document,&links);
        let generation=s.prepare_navigation(EXT,Prepare{tab_id:7,origin:ORIGIN.into(),digest:d.clone()}).unwrap();
        s.publish_navigation(EXT,NavigationPublish{generation,tab_id:7,origin:ORIGIN.into(),title:"Title".into(),text:"Visible Paper two".into(),url:url.into(),document:document.into(),links}).unwrap();
        (s.review().unwrap(),NavigationIdentity{tab_id:7,origin:ORIGIN.into(),url:url.into(),document:document.into(),digest:d})
    }
    #[test]fn navigation_handoff_exact_single_use_context_and_revoke(){
        let s=BrowserSession::new();let (selection,identity)=nav_snapshot(&s);let revoked=Arc::new(AtomicBool::new(false));
        assert!(selection.page().navigation_supported());assert_eq!(selection.page().navigation_links()[0].id,"L1");
        assert!(selection.queue_navigation("L2",revoked.clone()).is_err());let id=selection.queue_navigation("L1",revoked.clone()).unwrap();
        assert!(selection.queue_navigation("L1",revoked.clone()).is_err());
        let mut wrong=identity.clone();wrong.document="123.46".into();assert!(s.navigation_poll(EXT,wrong.clone()).unwrap().is_none());
        assert!(s.navigation_poll("chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",identity.clone()).unwrap().is_none());
        let pending=s.navigation_poll(EXT,identity.clone()).unwrap().unwrap();assert_eq!(pending.action_id,id);assert_eq!(pending.target_url,"https://example.org/papers/two");
        assert!(s.navigation_decide(EXT,NavigationDecision{identity:wrong,action_id:id.clone()},true).is_err());assert!(selection.current());
        assert!(s.navigation_decide(EXT,NavigationDecision{identity:identity.clone(),action_id:id.clone()},true).is_ok());assert!(!selection.current());
        assert!(s.navigation_decide(EXT,NavigationDecision{identity:identity.clone(),action_id:id},true).is_err());
        let (selection,identity)=nav_snapshot(&s);let id=selection.queue_navigation("L1",revoked.clone()).unwrap();revoked.store(true,Ordering::Release);
        assert!(s.navigation_decide(EXT,NavigationDecision{identity:identity.clone(),action_id:id},true).is_err());assert!(s.navigation_poll(EXT,identity.clone()).unwrap().is_none());assert!(selection.current());
        let grant=Arc::new(AtomicBool::new(false));let id=selection.queue_navigation("L1",grant).unwrap();assert!(s.navigation_decide(EXT,NavigationDecision{identity,action_id:id},false).is_ok());assert!(selection.current());
    }
    #[test]fn navigation_snapshot_is_opt_in_and_bound_to_exact_digest(){
        let s=BrowserSession::new();let old=prepare(&s,"Old text");s.publish(EXT,publish(old,"Old text")).unwrap();let old=s.review().unwrap();assert!(!old.page().navigation_supported());assert!(old.queue_navigation("L1",Arc::new(AtomicBool::new(false))).is_err());
        let links=vec![browser_navigation::InputLink{label:"Other site".into(),url:"https://other.org/paper".into()}];let d=browser_navigation::digest("Title","Visible text","https://example.org/paper","1",&links);
        let generation=s.prepare_navigation(EXT,Prepare{tab_id:1,origin:ORIGIN.into(),digest:d}).unwrap();assert!(s.publish_navigation(EXT,NavigationPublish{generation,tab_id:1,origin:ORIGIN.into(),title:"Title".into(),text:"Visible text".into(),url:"https://example.org/paper".into(),document:"1".into(),links}).is_err());assert!(old.current());
    }

}
