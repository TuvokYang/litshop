//! Ephemeral, owner-published browser evidence, never a live browser controller.
//! Only the authenticated desktop connector can publish; research callers can
//! review and read the exact immutable snapshot until replacement/revocation.
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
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
}

#[derive(Clone)]
pub struct BrowserSession(Arc<Mutex<Session>>);
struct Session {
    running: bool,
    pending: Option<Pending>,
    page: Option<(BrowserPage, Instant)>,
}
struct Pending {
    generation: String,
    extension: String,
    origin: String,
    tab_id: u64,
    digest: String,
    expires: Instant,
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
fn canonical_origin(origin: &str) -> bool {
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
fn safe_text(s: &str, limit: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= limit
        && !s
            .chars()
            .any(|c| invisible_format(c) || (c.is_control() && !matches!(c, '\n' | '\t')))
}
// Best-effort rejection of unmistakable credential/challenge content even
// if a local sender bypasses the extension's DOM check. This is not a DLP
// classifier or proof that all visible data is public.
fn sensitive_content(s: &str) -> bool {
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
        }
    }
    pub(crate) fn stop(&self) {
        if let Ok(mut s) = self.0.lock() {
            s.running = false;
            s.pending = None;
            s.page = None;
        }
    }
    pub(crate) fn prepare(&self, extension: &str, p: Prepare) -> Result<String> {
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
                && expected.origin == p.origin,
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
        s.page = Some((
            BrowserPage {
                generation: p.generation,
                tab_id: p.tab_id,
                origin: p.origin,
                title: p.title,
                text: p.text,
            },
            Instant::now() + PAGE_TTL,
        ));
        Ok(generation)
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
}
