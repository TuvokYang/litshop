//! Standalone feasibility prototype: *not* registered with litshop or ACP.
//! Owner picker integration and native Windows security acceptance required.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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
pub use win::{run_worker, ForegroundReview, StaticLabelReview};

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
