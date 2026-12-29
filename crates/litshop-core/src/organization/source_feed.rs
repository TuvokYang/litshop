//! Inert Zotero feed archives. Credentials, endpoints and raw errors never
//! enter organization control. These records do not configure a downloader.
use super::*;

const MAX_FEED_RECEIPTS: usize = 4096;
const MAX_FEED_RECEIPT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum FeedArchiveCell {
    Missing,
    Null,
    Integer(i64),
    RealBits(String),
    Text(String),
    WithheldPotentialSecret,
    WithheldUnsupported,
}
impl FeedArchiveCell {
    /// Deliberately conservative: even URL paths, encoded URLs and relative
    /// token links are not recopied into synchronized receipts.
    pub fn safe_identifier_text(s: &str) -> bool {
        if s.len() > 2048 {
            return false;
        }
        let lowered = s.to_ascii_lowercase();
        !s.chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '?' | '#' | '@' | '%' | '='))
            && ![
                "http:",
                "https:",
                "ftp:",
                "file:",
                "mailto:",
                "www.",
                "url:",
                "bearer ",
                "authorization:",
                "password:",
                "token:",
                "secret:",
                "apikey:",
                "api_key:",
            ]
            .iter()
            .any(|p| lowered.contains(p))
            && !s.contains("://")
    }
    pub fn safe_timestamp_text(s: &str) -> bool {
        s.len() <= 128
            && !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_digit() || b"-.+: TZtz".contains(&b))
            && s.bytes().any(|b| b.is_ascii_digit())
    }
    pub fn safe_interval_text(s: &str) -> bool {
        s.len() <= 128
            && !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit() || b"+-.".contains(&b))
            && s.bytes().any(|b| b.is_ascii_digit())
    }
    pub fn withheld(&self) -> bool {
        matches!(
            self,
            Self::WithheldPotentialSecret | Self::WithheldUnsupported
        )
    }
    fn validate_with(&self, text_safe: fn(&str) -> bool) -> bool {
        match self {
            Self::Text(s) => text_safe(s),
            Self::RealBits(s) => {
                s.len() == 16
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            }
            _ => true,
        }
    }
}

/// Safe, bounded fields from a single source feed library. There is no
/// endpoint slot, error string or executable query in this model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceFeedSubscriptionFields {
    pub name: FeedArchiveCell,
    pub last_update: FeedArchiveCell,
    pub last_check: FeedArchiveCell,
    pub cleanup_read_after: FeedArchiveCell,
    pub cleanup_unread_after: FeedArchiveCell,
    pub refresh_interval: FeedArchiveCell,
    pub endpoint_present_but_withheld: bool,
    pub last_check_error_present_but_withheld: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceFeedSubscriptionReceipt {
    pub sha256: String,
    pub source_namespace: String,
    pub source_library_id: i64,
    pub fields: SourceFeedSubscriptionFields,
}
impl SourceFeedSubscriptionReceipt {
    pub fn new(
        source_namespace: String,
        source_library_id: i64,
        fields: SourceFeedSubscriptionFields,
    ) -> Result<Self> {
        let mut result = Self {
            sha256: String::new(),
            source_namespace,
            source_library_id,
            fields,
        };
        result.sha256 = result.digest()?;
        Ok(result)
    }
    fn digest(&self) -> Result<String> {
        ensure!(
            self.source_namespace.len() == 64
                && self
                    .source_namespace
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid archived feed source namespace"
        );
        let f = &self.fields;
        ensure!(
            f.name.validate_with(FeedArchiveCell::safe_identifier_text)
                && f.last_update
                    .validate_with(FeedArchiveCell::safe_timestamp_text)
                && f.last_check
                    .validate_with(FeedArchiveCell::safe_timestamp_text)
                && f.cleanup_read_after
                    .validate_with(FeedArchiveCell::safe_interval_text)
                && f.cleanup_unread_after
                    .validate_with(FeedArchiveCell::safe_interval_text)
                && f.refresh_interval
                    .validate_with(FeedArchiveCell::safe_interval_text),
            "unsafe or malformed archived feed field"
        );
        let bytes = serde_json::to_vec(&(
            "lit-zotero-feed-subscription-v1",
            &self.source_namespace,
            self.source_library_id,
            f,
        ))?;
        ensure!(bytes.len() <= 16 * 1024, "archived feed receipt too large");
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}

pub(crate) fn union_source_feed_receipts<'a>(
    snapshots: impl IntoIterator<Item = &'a OrganizationSnapshot>,
) -> Result<Vec<SourceFeedSubscriptionReceipt>> {
    let mut result = BTreeMap::<String, SourceFeedSubscriptionReceipt>::new();
    let mut size = 2usize;
    for snapshot in snapshots {
        for receipt in &snapshot.source_feed_subscription_receipts {
            ensure!(
                receipt.digest()? == receipt.sha256,
                "archived feed receipt digest mismatch"
            );
            if let Some(old) = result.get(&receipt.sha256) {
                ensure!(old == receipt, "archived feed receipt collision");
            } else {
                ensure!(
                    result.len() < MAX_FEED_RECEIPTS,
                    "too many archived feed subscriptions"
                );
                size = size
                    .checked_add(serde_json::to_vec(receipt)?.len() + 1)
                    .context("archived feed receipt size overflow")?;
                ensure!(
                    size <= MAX_FEED_RECEIPT_BYTES,
                    "archived feed receipts exceed organization bound"
                );
                result.insert(receipt.sha256.clone(), receipt.clone());
            }
        }
    }
    Ok(result.into_values().collect())
}
