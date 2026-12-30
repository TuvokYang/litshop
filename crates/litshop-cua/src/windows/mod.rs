//! Unmounted Windows CUA adapter. Native acceptance is mandatory before
//! the common broker advertises any capability. The isolated prototype
//! workspace compiles the same implementation for owner-only diagnostics.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
const OWNER_DEADLINE: Duration = Duration::from_secs(60);

/// Owner-held selector lifetime. Each explicit arm invalidates the prior
/// generation; dropping the owner picker revokes every outstanding review.
/// Never construct a selection from a caller-supplied native handle.
#[derive(Default)]
pub struct OwnerPicker {
    current: Mutex<Option<Arc<ReviewGate>>>,
}
impl OwnerPicker {
    pub fn arm(&self) -> Result<ArmedSelection> {
        let mut active = self
            .current
            .lock()
            .map_err(|_| anyhow::anyhow!("owner picker unavailable"))?;
        if let Some(previous) = active.take() {
            previous.revoke();
        }
        let gate = Arc::new(ReviewGate::new());
        *active = Some(gate.clone());
        Ok(ArmedSelection {
            gate,
            deadline: Instant::now() + OWNER_DEADLINE,
        })
    }
    pub fn revoke(&self) {
        // Recover the token even if another owner callback panicked.
        if let Some(active) = self
            .current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            active.revoke();
        }
    }
}
impl Drop for OwnerPicker {
    fn drop(&mut self) {
        self.revoke();
    }
}
struct ReviewGate(AtomicBool);
impl ReviewGate {
    fn new() -> Self {
        Self(AtomicBool::new(true))
    }
    fn revoke(&self) {
        self.0.store(false, Ordering::Release);
    }
    fn check(&self, deadline: Instant) -> Result<()> {
        ensure!(
            self.0.load(Ordering::Acquire) && Instant::now() < deadline,
            "owner selection revoked or expired"
        );
        Ok(())
    }
}
/// One-shot selection token; only the Windows owner picker action can consume
/// it after the owner manually focuses the chosen application.
pub struct ArmedSelection {
    gate: Arc<ReviewGate>,
    deadline: Instant,
}
impl ArmedSelection {
    pub fn is_current(&self) -> bool {
        self.gate.check(self.deadline).is_ok()
    }
}
const WORKER_NAME: &str = "litshop-windows-uia-broker-prototype.exe";
#[cfg(any(windows, test))]
fn install_segments(value: &str) -> Result<Vec<&str>> {
    let bytes = value.as_bytes();
    ensure!(
        bytes.len() >= 4
            && bytes.len() <= 4096
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\',
        "worker must be on an ordinary local absolute drive path"
    );
    let segments = value[3..].split('\\').collect::<Vec<_>>();
    ensure!(
        segments.len() >= 2
            && segments
                .last()
                .is_some_and(|v| v.eq_ignore_ascii_case(WORKER_NAME)),
        "fixed worker filename required"
    );
    for segment in &segments {
        ensure!(
            !segment.is_empty()
                && !segment.ends_with(['.', ' '])
                && !segment.chars().any(|c| c.is_control()
                    || matches!(c, '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*')),
            "unsafe worker path component"
        );
        let name = segment
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !matches!(
                name.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) && !["COM", "LPT"]
                .iter()
                .any(|p| name.strip_prefix(p).is_some_and(|n| matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                ))),
            "device name denied"
        );
    }
    Ok(segments)
}
/// Fixed refusal classification for the owned native diagnostic; never
/// expose raw provider errors or partially captured text.
#[derive(Debug)]
pub struct SensitiveSurfaceDenied;
impl std::fmt::Display for SensitiveSurfaceDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("protected password/edit/document control refused")
    }
}
impl std::error::Error for SensitiveSurfaceDenied {}
pub const SENSITIVE_SURFACE_EXIT: i32 = 42;
const MAX_LABELS: usize = 128;
const MAX_LABEL_BYTES: usize = 1024;
const MAX_TEXT_BYTES: usize = 32 * 1024;
const MAX_WIRE: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
impl Rect {
    fn valid(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }
    fn contains(&self, x: &Self) -> bool {
        x.valid()
            && self.left <= x.left
            && self.top <= x.top
            && self.right >= x.right
            && self.bottom >= x.bottom
    }
}
/// Local IPC only. Neither HWND nor process identity may become Agent data.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowIdentity {
    hwnd: usize,
    pid: u32,
    tid: u32,
    creation: u64,
    class: String,
    title: String,
    rect: Rect,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Label {
    text: String,
    rect: Rect,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    target: WindowIdentity,
    labels: Vec<Label>,
}

fn safe_label(s: &str) -> bool {
    if s.len()>MAX_LABEL_BYTES || s.trim().is_empty() || s.chars().any(|c| c.is_control() ||
        matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')){return false;}
    let value = s.to_lowercase();
    ![
        "password",
        "passcode",
        "sign in",
        "log in",
        "credential",
        "windows security",
        "authentication",
        "authorization:",
        "bearer ",
        "private key",
        "access token",
        "api key",
        "one-time code",
        "verification",
        "captcha",
        "密码",
        "验证码",
        "人机验证",
        "登录",
        "身份验证",
        "密钥",
    ]
    .iter()
    .any(|p| value.contains(p))
}
fn validate(snapshot: &Snapshot) -> Result<()> {
    ensure!(
        snapshot.target.rect.valid() && safe_label(&snapshot.target.title),
        "unsafe window title or geometry"
    );
    ensure!(
        !snapshot.labels.is_empty() && snapshot.labels.len() <= MAX_LABELS,
        "no eligible static labels or too many labels"
    );
    let mut total = 0usize;
    for label in &snapshot.labels {
        ensure!(
            safe_label(&label.text) && snapshot.target.rect.contains(&label.rect),
            "unsafe or out-of-window label"
        );
        total += label.text.len();
        ensure!(
            total <= MAX_TEXT_BYTES,
            "label text exceeds disclosure budget"
        );
    }
    ensure!(
        serde_json::to_vec(snapshot)?.len() <= MAX_WIRE,
        "snapshot exceeds wire budget"
    );
    Ok(())
}
fn digest(snapshot: &Snapshot) -> Result<String> {
    validate(snapshot)?;
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(snapshot)?)
    ))
}

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{
    run_worker, ApprovedStaticLabels, ForegroundReview, InstalledWorker, StaticLabelReview,
};

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Snapshot {
        Snapshot {
            target: WindowIdentity {
                hwnd: 1,
                pid: 2,
                tid: 3,
                creation: 4,
                class: "Fixture".into(),
                title: "Science".into(),
                rect: Rect {
                    left: 10,
                    top: 10,
                    right: 100,
                    bottom: 100,
                },
            },
            labels: vec![Label {
                text: "Evidence".into(),
                rect: Rect {
                    left: 20,
                    top: 20,
                    right: 30,
                    bottom: 30,
                },
            }],
        }
    }
    #[test]
    fn trusted_worker_spelling_refuses_ambiguous_or_external_paths() {
        assert!(install_segments(
            r"C:\Program Files\Litshop UIA\litshop-windows-uia-broker-prototype.exe"
        )
        .is_ok());
        for path in [
            r"C:worker\litshop-windows-uia-broker-prototype.exe",
            r"\\server\share\litshop-windows-uia-broker-prototype.exe",
            r"\\?\C:\Litshop\litshop-windows-uia-broker-prototype.exe",
            r"C:\Litshop.\litshop-windows-uia-broker-prototype.exe",
            r"C:\..\litshop-windows-uia-broker-prototype.exe",
            r"C:\CON\litshop-windows-uia-broker-prototype.exe",
            r"C:\Litshop\arbitrary.exe",
            r"C:\Litshop\litshop-windows-uia-broker-prototype.exe:payload",
        ] {
            assert!(install_segments(path).is_err(), "{path}");
        }
    }
    #[test]
    fn owner_generation_replacement_revocation_and_deadline() {
        let picker = OwnerPicker::default();
        let first = picker.arm().unwrap();
        let second = picker.arm().unwrap();
        assert!(!first.is_current());
        assert!(second.is_current());
        picker.revoke();
        assert!(!second.is_current());
        let third = picker.arm().unwrap();
        assert!(third.gate.check(Instant::now()).is_err());
        assert!(third.is_current());
        drop(picker);
        assert!(!third.is_current());
    }
    #[test]
    fn eligibility_and_exact_digest() {
        let original = fixture();
        let original_sha = digest(&original).unwrap();
        let mut changed = original.clone();
        changed.labels[0].text = "Other evidence".into();
        assert_ne!(digest(&changed).unwrap(), original_sha);
        for text in [
            "Password: dummy",
            "access token",
            "hidden\u{202e}format",
            "验证码",
            "\0",
        ] {
            let mut denied = fixture();
            denied.labels[0].text = text.into();
            assert!(digest(&denied).is_err());
        }
        let mut outside = fixture();
        outside.labels[0].rect.left = 2;
        assert!(digest(&outside).is_err());
        let mut denied = fixture();
        denied.labels = vec![denied.labels[0].clone(); MAX_LABELS + 1];
        assert!(digest(&denied).is_err());
    }
}
