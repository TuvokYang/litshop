//! Self-contained, encrypted, resumable archive transport over ordinary WebDAV.
//! Each document has a separate namespace; there is no cross-document object pool.
//! The protocol commits a single complete .lit archive by switching that unit's
//! HEAD with a strong ETag and a WebDAV exclusive lock.
use anyhow::{anyhow, bail, ensure, Context, Result};
use chacha20poly1305::{
    aead::{Aead, AeadCore, AeadInPlace, KeyInit, OsRng, Payload},
    XChaCha20Poly1305, XNonce,
};
use reqwest::{
    blocking::{Client, RequestBuilder, Response},
    header::{HeaderMap, HeaderValue, CACHE_CONTROL, ETAG, IF_MATCH, IF_NONE_MATCH},
    Method, StatusCode, Url,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use tempfile::NamedTempFile;
use uuid::Uuid;

pub mod workspace_webdav;
mod discovery;
pub use discovery::{RemoteUnitDiscovery, RemoteUnitError};
mod coordinator;
pub use coordinator::{
    library_metadata_sha256, DeviceSyncStatus, LibraryMetadataPreview, LibraryScrubOutcome,
    LibrarySyncOutcome, LibrarySyncPreview, LocalFingerprint, LocalUnitState, MergedPushApproval,
    MetadataConflictChoice, MetadataMergeApproval, ScrubSchedule, SyncAction, SyncControl,
    SyncLibrary, SyncPhase, SyncProgress, SyncUnitPreview,
};
mod catalog;
mod directory;
mod local_restore;
mod relocation;
pub use catalog::{CatalogEntry, LibraryCatalog, LibraryMetadataSnapshot, VerifiedLibraryCatalog};
pub use directory::{
    inventory_tree_sha256, DirectChunkLocator, DirectoryChunk, DirectoryFile, DirectoryManifest,
    InventoryFile, RemoteChunkIssue, RemoteFileIntegrity, RemoteScrubReport,
    UnitTransportDescriptor, UnitTransportKind, ORGANIZATION_CONTROL_UNIT_ID,
};
pub use relocation::{
    read_ancestry_reclaim_backup_plan, read_unit_reclaim_backup_plan,
    restore_ancestry_reclaim_backup, restore_unit_reclaim_backup, verify_ancestry_reclaim_backup,
    verify_direct_container_reclaim_backup, verify_unit_reclaim_backup, AncestryArchivePack,
    AncestryArchivePlan, AncestryArchiveReport, AncestryArchiveSource, AncestryObjectKey,
    AncestryReclaimBackup, AncestryReclaimPlan, AncestryReclaimReport, CombinedMaintenancePlan,
    CombinedMaintenanceReport, CompactabilityReview, CompactionCandidate, CompactionObjectId,
    DirectConsolidationPlan, DirectConsolidationReport, DirectContainerCandidate,
    DirectContainerDescriptor, DirectContainerReclaimPlan, DirectContainerReclaimReport,
    DirectGateCatalogRef, DirectGateRepairPlan, DirectGateRepairReport, LiveAncestryActivationPlan,
    LiveAncestryActivationReport, LiveAncestryArchiveRef, LiveAncestryRetention, ReclaimCandidate,
    RetentionCatalogPin, RetentionGeneration, RetentionPage, RetentionTarget, UnitCompactability,
    UnitCompactionInspection, UnitCompactionPlan, UnitCompactionReport, UnitReclaimBackup,
    UnitReclaimPlan, UnitReclaimReport, UnitRetentionProof, DEFAULT_ANCESTRY_ARCHIVE_BYTES,
    DEFAULT_COMPACTION_CONTAINER_SIZE,
};

pub const DEFAULT_CHUNK_SIZE: usize = 64 * 1024 * 1024;
pub const MIN_CHUNK_SIZE: usize = 8 * 1024 * 1024;
// The ceiling permits a direct origin without a 100 MB proxy.
const MAX_CHUNK_SIZE: usize = 256 * 1024 * 1024;
const MAX_MANIFEST_SIZE: usize = 64 * 1024 * 1024;
const ENVELOPE_OVERHEAD: usize = 24 + 16;

/// Public library identity used by key-free plaintext wire mode. Not a secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaintextKey(Uuid);
impl PlaintextKey {
    pub fn from_library_id(id: &str) -> Result<Self> {
        validate_plan(id)?;
        Ok(Self(Uuid::parse_str(id)?))
    }
    pub fn library_id(&self) -> String {
        self.0.to_string()
    }
    /// Independent offline backup embeds only this public mode/identity marker.
    pub fn from_backup(dir: &Path) -> Result<Self> {
        decode_plaintext_marker(&relocation::read_regular(
            &dir.join(PLAINTEXT_MARKER),
            4096,
        )?)
    }
}
#[derive(Clone, Copy)]
pub enum WireEncoding {
    Encrypted([u8; 32]),
    Plaintext(PlaintextKey),
}
impl std::fmt::Debug for WireEncoding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encrypted(_) => f.write_str("Encrypted(<redacted>)"),
            Self::Plaintext(token) => f.debug_tuple("Plaintext").field(token).finish(),
        }
    }
}
mod sealed_wire_key {
    pub trait Sealed {}
    impl Sealed for [u8; 32] {}
    impl Sealed for super::PlaintextKey {}
    impl Sealed for super::WireEncoding {}
}
/// Explicit wire encoding; existing encrypted callers retain their byte-array
/// keys and wire compatibility. Plaintext mode provides corruption detection,
/// not cryptographic authenticity against a hostile provider.
pub trait WireKey: sealed_wire_key::Sealed + Send + Sync {
    fn encoding(&self) -> WireEncoding;
    fn fingerprint(&self) -> String {
        match self.encoding() {
            WireEncoding::Encrypted(key) => sha(&key),
            WireEncoding::Plaintext(token) => {
                sha(format!("lit-plaintext-v1/{}", token.library_id()).as_bytes())
            }
        }
    }
}
impl WireKey for [u8; 32] {
    fn encoding(&self) -> WireEncoding {
        WireEncoding::Encrypted(*self)
    }
}
impl WireKey for PlaintextKey {
    fn encoding(&self) -> WireEncoding {
        WireEncoding::Plaintext(*self)
    }
}
impl WireKey for WireEncoding {
    fn encoding(&self) -> WireEncoding {
        *self
    }
}
pub struct SyncOptions<K: WireKey = [u8; 32]> {
    pub chunk_size: usize,
    pub key: K,
}
impl SyncOptions<[u8; 32]> {
    pub fn new(key: [u8; 32]) -> Self {
        Self {
            chunk_size: DEFAULT_CHUNK_SIZE,
            key,
        }
    }
}
impl SyncOptions<PlaintextKey> {
    pub fn plaintext(token: PlaintextKey) -> Self {
        Self {
            chunk_size: DEFAULT_CHUNK_SIZE,
            key: token,
        }
    }
}
const PLAINTEXT_NAMESPACE: &str = "lit-plaintext-v1";
const PLAINTEXT_MARKER: &str = "LIT-WIRE-V1.json";
const PLAINTEXT_MAGIC: &[u8; 8] = b"LITPLN01";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaintextMarker {
    format_version: u32,
    mode: String,
    library_id: String,
}
fn plaintext_marker(token: PlaintextKey) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&PlaintextMarker {
        format_version: 1,
        mode: "plaintext".into(),
        library_id: token.library_id(),
    })?)
}
fn decode_plaintext_marker(bytes: &[u8]) -> Result<PlaintextKey> {
    let marker: PlaintextMarker = serde_json::from_slice(bytes)?;
    ensure!(
        marker.format_version == 1 && marker.mode == "plaintext",
        "unsupported plaintext namespace marker"
    );
    let token = PlaintextKey::from_library_id(&marker.library_id)?;
    ensure!(
        plaintext_marker(token)? == bytes,
        "noncanonical plaintext namespace marker"
    );
    Ok(token)
}
fn plaintext_digest(token: PlaintextKey, aad: &str, data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"lit-sync/plaintext-envelope/v1\0");
    h.update(token.0.as_bytes());
    h.update((aad.len() as u64).to_be_bytes());
    h.update(aad.as_bytes());
    h.update((data.len() as u64).to_be_bytes());
    h.update(data);
    h.finalize().into()
}
fn verify_plaintext_frame(token: PlaintextKey, aad: &str, wire: &[u8]) -> Result<()> {
    ensure!(
        wire.len() >= ENVELOPE_OVERHEAD && wire.starts_with(PLAINTEXT_MAGIC),
        "wrong or truncated plaintext wire format"
    );
    ensure!(
        wire[8..40] == plaintext_digest(token, aad, &wire[40..]),
        "plaintext content digest differs"
    );
    Ok(())
}

/// Generate a random archive-sync key using the operating system's CSPRNG.
pub fn generate_key() -> [u8; 32] {
    XChaCha20Poly1305::generate_key(&mut OsRng).into()
}

pub fn hex_key(key: &str) -> Result<[u8; 32]> {
    let decoded = hex::decode(key).context("key must be 64 hexadecimal characters")?;
    decoded
        .try_into()
        .map_err(|_| anyhow!("key must be 32 bytes"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Chunk {
    pub index: u64,
    pub offset: u64,
    pub length: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub format_version: u32,
    pub unit_id: String,
    pub plan_id: String,
    pub size: u64,
    pub sha256: String,
    pub chunk_size: usize,
    pub chunks: Vec<Chunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Head {
    format_version: u32,
    plan_id: Option<String>,
    manifest_sha256: Option<String>,
}
impl Head {
    fn empty() -> Self {
        Self {
            format_version: 1,
            plan_id: None,
            manifest_sha256: None,
        }
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.format_version, 1 | 2 | 3 | 4 | 5)
                && (self.format_version == 1 || self.plan_id.is_some()),
            "unsupported HEAD version"
        );
        match (&self.plan_id, &self.manifest_sha256) {
            (None, None) => Ok(()),
            (Some(plan), Some(hash)) => {
                validate_plan(plan)?;
                validate_sha(hash)
            }
            _ => bail!("invalid HEAD"),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct UploadJournal {
    format_version: u32,
    server: String,
    unit_id: String,
    source_sha256: String,
    source_size: u64,
    chunk_size: usize,
    plan_id: String,
    baseline_etag: String,
    uploaded: Vec<Chunk>,
}

#[derive(Debug)]
enum PartFailure {
    TooLarge,
    Collision,
    Other(anyhow::Error),
}
impl From<anyhow::Error> for PartFailure {
    fn from(value: anyhow::Error) -> Self {
        Self::Other(value)
    }
}

fn validate_unit(unit: &str) -> Result<()> {
    ensure!(
        !unit.is_empty()
            && unit.len() <= 128
            && unit
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "unit ID must be 1–128 ASCII letters, digits, hyphens or underscores"
    );
    Ok(())
}
fn validate_plan(plan: &str) -> Result<()> {
    let parsed = Uuid::parse_str(plan).context("invalid archive plan ID")?;
    ensure!(parsed.to_string() == plan, "noncanonical archive plan ID");
    Ok(())
}
fn validate_sha(hash: &str) -> Result<()> {
    ensure!(
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid SHA-256 digest"
    );
    Ok(())
}
fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn file_digest(path: &Path) -> Result<(u64, String)> {
    let mut f = File::open(path).context("open source file")?;
    ensure!(f.metadata()?.is_file(), "source must be a file");
    let mut hasher = Sha256::new();
    let mut len = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len = len.checked_add(n as u64).context("source too large")?;
        hasher.update(&buf[..n]);
    }
    Ok((len, hex::encode(hasher.finalize())))
}

fn aad(unit: &str, path: &str) -> String {
    format!("lit-sync/v1/{unit}/{path}")
}
fn seal(key: &dyn WireKey, aad: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
    let key = match key.encoding() {
        WireEncoding::Encrypted(key) => key,
        WireEncoding::Plaintext(token) => {
            let n = plaintext
                .len()
                .checked_add(ENVELOPE_OVERHEAD)
                .context("plaintext frame length overflow")?;
            let mut output = Vec::new();
            output
                .try_reserve_exact(n)
                .context("allocate plaintext frame")?;
            output.extend_from_slice(PLAINTEXT_MAGIC);
            output.extend_from_slice(&plaintext_digest(token, aad, plaintext));
            output.extend_from_slice(plaintext);
            return Ok(output);
        }
    };
    let cipher = XChaCha20Poly1305::new((&key).into());
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    // Preserve the original nonce || ciphertext || tag wire format and
    // AAD. Encrypt in the single exact-capacity output allocation, rather
    // than holding an encrypted body and a second prefixed copy.
    let n = plaintext
        .len()
        .checked_add(ENVELOPE_OVERHEAD)
        .context("encrypted envelope length overflow")?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(n)
        .context("allocate encrypted envelope")?;
    output.extend_from_slice(&nonce);
    output.extend_from_slice(plaintext);
    let tag = cipher
        .encrypt_in_place_detached(&nonce, aad.as_bytes(), &mut output[24..])
        .map_err(|_| anyhow!("encryption failed"))?;
    output.extend_from_slice(&tag);
    Ok(output)
}

fn unseal(key: &dyn WireKey, aad: &str, encrypted: &[u8]) -> Result<Vec<u8>> {
    let key = match key.encoding() {
        WireEncoding::Encrypted(key) => key,
        WireEncoding::Plaintext(token) => {
            verify_plaintext_frame(token, aad, encrypted)?;
            return Ok(encrypted[40..].to_vec());
        }
    };
    ensure!(
        encrypted.len() >= ENVELOPE_OVERHEAD,
        "truncated encrypted file"
    );
    let (nonce, ciphertext) = encrypted.split_at(24);
    XChaCha20Poly1305::new((&key).into())
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("authentication failed: wrong key or corrupted remote data"))
}

/// Authenticated owned-buffer decode, byte-for-byte same wire format and AAD.
/// The caller must check any expected ciphertext identity before consuming
/// the wire bytes. It never releases unauthenticated plaintext.
fn unseal_owned(key: &dyn WireKey, aad: &str, mut encrypted: Vec<u8>) -> Result<Vec<u8>> {
    let key = match key.encoding() {
        WireEncoding::Encrypted(key) => key,
        WireEncoding::Plaintext(token) => {
            verify_plaintext_frame(token, aad, &encrypted)?;
            let len = encrypted.len() - ENVELOPE_OVERHEAD;
            encrypted.copy_within(ENVELOPE_OVERHEAD.., 0);
            encrypted.truncate(len);
            return Ok(encrypted);
        }
    };
    ensure!(
        encrypted.len() >= ENVELOPE_OVERHEAD,
        "truncated encrypted file"
    );
    let mut nonce = [0u8; 24];
    nonce.copy_from_slice(&encrypted[..24]);
    let tail = encrypted.len() - 16;
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&encrypted[tail..]);
    let len = tail - 24;
    encrypted.copy_within(24..tail, 0);
    encrypted.truncate(len);
    XChaCha20Poly1305::new((&key).into())
        .decrypt_in_place_detached(
            XNonce::from_slice(&nonce),
            aad.as_bytes(),
            &mut encrypted,
            (&tag).into(),
        )
        .map_err(|_| anyhow!("authentication failed: wrong key or corrupted remote data"))?;
    Ok(encrypted)
}

fn validate_manifest(m: &Manifest, unit: &str, plan: &str) -> Result<()> {
    ensure!(
        m.format_version == 1 && m.unit_id == unit && m.plan_id == plan,
        "wrong manifest identity/version"
    );
    validate_plan(plan)?;
    validate_sha(&m.sha256)?;
    ensure!(
        m.size > 0 && (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&m.chunk_size),
        "invalid file/chunk size"
    );
    let expected = 1 + (m.size - 1) / m.chunk_size as u64;
    ensure!(
        m.chunks.len() as u64 == expected,
        "missing or unexpected chunks"
    );
    let mut offset = 0u64;
    for (i, c) in m.chunks.iter().enumerate() {
        ensure!(
            c.index == i as u64 && c.offset == offset,
            "invalid chunk order"
        );
        let len = (m.size - offset).min(m.chunk_size as u64);
        ensure!(c.length == len, "invalid chunk length");
        validate_sha(&c.sha256)?;
        offset += len;
    }
    ensure!(offset == m.size, "incomplete manifest");
    Ok(())
}

fn persist_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = NamedTempFile::new_in(parent)?;
    serde_json::to_writer(tmp.as_file_mut(), value)?;
    tmp.as_file_mut().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn read_bounded(response: Response, max: usize) -> Result<Vec<u8>> {
    let limit = u64::try_from(max)?
        .checked_add(1)
        .context("response limit overflow")?;
    let declared = response.content_length();
    if let Some(n) = declared {
        ensure!(n < limit, "remote response exceeds expected size");
    }
    let mut buf = Vec::new();
    // Content-Length is an allocation hint only, never the integrity proof.
    // Unknown/incorrect shorter length uses bounded controlled growth.
    let hint = declared
        .map(usize::try_from)
        .transpose()?
        .unwrap_or(max.min(64 * 1024));
    buf.try_reserve_exact(hint)
        .context("allocate bounded remote response")?;
    let mut r = response.take(limit);
    let mut block = [0u8; 64 * 1024];
    loop {
        let n = r.read(&mut block)?;
        if n == 0 {
            break;
        }
        let end = buf
            .len()
            .checked_add(n)
            .context("remote response length overflow")?;
        ensure!(end <= max, "remote response exceeds expected size");
        if end > buf.capacity() {
            let next = buf.capacity().saturating_mul(2).max(end).min(max);
            buf.try_reserve_exact(next - buf.len())
                .context("grow bounded remote response")?;
        }
        buf.extend_from_slice(&block[..n]);
    }
    Ok(buf)
}

fn etag(headers: &HeaderMap) -> Result<String> {
    let value = headers
        .get(ETAG)
        .context("WebDAV HEAD GET missing ETag")?
        .to_str()?;
    ensure!(
        value.starts_with('"') && value.ends_with('"') && value.len() >= 2,
        "WebDAV returned a weak or invalid ETag; safe publication is unavailable"
    );
    Ok(value.to_owned())
}

/// Conservative connection-local hint learned only from real HTTP 413 on
/// ordinary directory data chunks. It is not the server's advertised limit,
/// nor a promised accepted maximum. Existing immutable plans are unaffected.
#[derive(Debug,Clone,Default,Serialize,Deserialize,PartialEq,Eq)]
pub struct DirectoryChunkAdaptation {
    pub learned_chunk_ceiling:Option<usize>,
    pub observed_http_413:u64,
    pub reductions:u64,
    pub retained_journal_ceiling:bool,
    pub minimum_rejected:bool,
}
impl DirectoryChunkAdaptation {
    fn learn(&mut self,ceiling:usize){self.learned_chunk_ceiling=Some(self.learned_chunk_ceiling.map_or(ceiling,|old|old.min(ceiling)));}
}
pub struct DavClient {
    base: Url,
    client: Client,
    auth: Option<(String, String)>,
    safe_write_verified: std::sync::Mutex<bool>,
    directory_chunk_adaptation:std::sync::Mutex<DirectoryChunkAdaptation>,
    plaintext: Option<PlaintextKey>,
}
impl DavClient {
    fn validated_endpoint(base_url:&str,username:Option<&str>,password:Option<&str>)->Result<(Url,bool)> {
        let base = Url::parse(base_url).context("invalid WebDAV URL")?;
        ensure!(
            base.query().is_none() && base.fragment().is_none(),
            "WebDAV base URL must not contain query or fragment"
        );
        ensure!(
            base.username().is_empty() && base.password().is_none(),
            "pass credentials separately, not in the URL"
        );
        ensure!(base.host_str().is_some(), "WebDAV URL missing host");
        let local = matches!(
            base.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
        );
        ensure!(
            base.scheme() == "https" || (base.scheme() == "http" && local),
            "WebDAV requires HTTPS (plain HTTP only for local tests)"
        );
        ensure!(
            username.is_some() == password.is_some(),
            "supply both username and password, or neither"
        );
        Ok((base,local))
    }
    pub fn new(base_url: &str, username: Option<&str>, password: Option<&str>) -> Result<Self> {
        let (base,local)=Self::validated_endpoint(base_url,username,password)?;
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(600));
        if local {
            builder = builder.no_proxy();
        }
        let client = builder.build()?;
        Ok(Self::from_validated(base,client,username,password))
    }
    fn from_validated(base:Url,client:Client,username:Option<&str>,password:Option<&str>)->Self {
        Self {
            base,
            client,
            auth: username
                .zip(password)
                .map(|(u, p)| (u.to_owned(), p.to_owned())),
            safe_write_verified: std::sync::Mutex::new(false),
            directory_chunk_adaptation:std::sync::Mutex::new(DirectoryChunkAdaptation::default()),
            plaintext: None,
        }
    }
    /// Advisory per-client observations. A new client (including a new URL,
    /// mode, account, or reviewed configuration) starts with no hint; only a
    /// validated matching unit's retained journal can restore an earlier hint.
    pub fn directory_chunk_adaptation(&self)->DirectoryChunkAdaptation{
        self.directory_chunk_adaptation.lock().unwrap_or_else(|p|p.into_inner()).clone()
    }
    pub(crate) fn use_retained_directory_ceiling(&self,ceiling:usize){
        let mut report=self.directory_chunk_adaptation.lock().unwrap_or_else(|p|p.into_inner());
        report.learn(ceiling);report.retained_journal_ceiling=true;
    }
    pub(crate) fn reduce_directory_chunk_after_413(&self,previous:usize)->Option<usize>{
        let mut report=self.directory_chunk_adaptation.lock().unwrap_or_else(|p|p.into_inner());
        report.observed_http_413=report.observed_http_413.saturating_add(1);
        if previous<=MIN_CHUNK_SIZE{report.minimum_rejected=true;return None;}
        let next=(previous/2).max(MIN_CHUNK_SIZE);
        report.learn(next);report.reductions=report.reductions.saturating_add(1);
        report.learned_chunk_ceiling
    }
    fn plaintext_child(
        base_url: &str,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<Self> {
        let mut c = Self::new(base_url, username, password)?;
        c.base = c.url(&[PLAINTEXT_NAMESPACE, ""])?;
        Ok(c)
    }
    /// Local configuration constructor. No connection, creation or fallback.
    /// Each remote operation checks the exact marker before accessing data.
    pub fn for_plaintext(
        base_url: &str,
        username: Option<&str>,
        password: Option<&str>,
        token: PlaintextKey,
    ) -> Result<Self> {
        let mut c = Self::plaintext_child(base_url, username, password)?;
        c.plaintext = Some(token);
        Ok(c)
    }
    pub fn open_plaintext(
        base_url: &str,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<(Self, PlaintextKey)> {
        let mut c = Self::plaintext_child(base_url, username, password)?;
        let token = c.read_plaintext_marker()?.context(
            "plaintext library does not exist; explicitly create a new plaintext namespace",
        )?;
        c.plaintext = Some(token);
        Ok((c, token))
    }
    fn read_plaintext_marker(&self) -> Result<Option<PlaintextKey>> {
        self.get_tagged(&[PLAINTEXT_MARKER], 4096)?
            .map(|(b, t)| {
                directory::strong_tag(&t)?;
                decode_plaintext_marker(&b)
            })
            .transpose()
    }
    fn ensure_wire_key(&self, key: &dyn WireKey) -> Result<()> {
        match (self.plaintext, key.encoding()) {
            (Some(expected), WireEncoding::Plaintext(actual)) if expected == actual => {
                ensure!(
                    self.read_plaintext_marker()? == Some(expected),
                    "plaintext library marker missing or replaced"
                );
                Ok(())
            }
            (None, WireEncoding::Encrypted(_)) => {
                // Legacy clients may still have an encrypted collection whose
                // last path segment happens to equal our new reserved name.
                // Do not change that format; only a present plaintext marker blocks.
                if self.base.path().trim_end_matches('/').rsplit('/').next()
                    == Some(PLAINTEXT_NAMESPACE)
                {
                    ensure!(
                        self.get_optional(&[PLAINTEXT_MARKER], 4096)?.is_none(),
                        "plaintext namespace cannot be used with encryption key"
                    );
                }
                Ok(())
            }
            _ => bail!("wire mode/library identity differs from client; no automatic conversion"),
        }
    }
    /// Explicit creation of a separate, previously absent plaintext library.
    /// Never initialize over an existing unknown or encrypted collection.
    pub fn create_plaintext(
        base_url: &str,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<(Self, PlaintextKey)> {
        let parent = Self::new(base_url, username, password)?;
        // A positive MKCOL creation acknowledgement is mandatory. 405/409,
        // timeouts or ambiguous outcomes never authorize adoption.
        let status = parent
            .request(Method::from_bytes(b"MKCOL")?, &[PLAINTEXT_NAMESPACE])?
            .send()?
            .status();
        ensure!(status==StatusCode::CREATED,"plaintext namespace already exists or creation was not confirmed ({status}); use open, do not overwrite");
        let mut c = Self::plaintext_child(base_url, username, password)?;
        c.require_empty_plaintext_collection()?;
        c.probe_webdav_write_capabilities()?;
        let token = PlaintextKey(Uuid::new_v4());
        let bytes = plaintext_marker(token)?;
        let response = c
            .request(Method::PUT, &[PLAINTEXT_MARKER])?
            .header(IF_NONE_MATCH, "*")
            .body(bytes)
            .send()?;
        ensure!(
            response.status().is_success(),
            "conditional plaintext marker creation failed"
        );
        ensure!(
            c.read_plaintext_marker()? == Some(token),
            "plaintext marker publication not confirmed"
        );
        c.plaintext = Some(token);
        Ok((c, token))
    }
    fn require_empty_plaintext_collection(&self) -> Result<()> {
        let response = self
            .request(Method::from_bytes(b"PROPFIND")?, &[""])?
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(r#"<D:propfind xmlns:D="DAV:"><D:prop><D:resourcetype/></D:prop></D:propfind>"#)
            .send()?;
        ensure!(
            response.status() == StatusCode::MULTI_STATUS,
            "cannot verify newly created empty plaintext collection"
        );
        let bytes = read_bounded(response, 64 * 1024)?;
        let doc = roxmltree::Document::parse_with_options(
            std::str::from_utf8(&bytes)?,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 1024,
            },
        )?;
        let root = doc.root_element();
        ensure!(
            root.has_tag_name(("DAV:", "multistatus")),
            "invalid empty collection listing"
        );
        let entries: Vec<_> = root.children().filter(|n| n.is_element()).collect();
        ensure!(
            entries.len() == 1 && entries[0].has_tag_name(("DAV:", "response")),
            "plaintext namespace is not empty"
        );
        let item = entries[0];
        let hrefs: Vec<_> = item
            .children()
            .filter(|n| n.has_tag_name(("DAV:", "href")))
            .collect();
        ensure!(
            hrefs.len() == 1 && !hrefs[0].children().any(|n| n.is_element()),
            "invalid empty collection response href"
        );
        let reported = self
            .base
            .join(hrefs[0].text().context("missing collection href")?)?;
        ensure!(
            reported.scheme() == self.base.scheme()
                && reported.host_str() == self.base.host_str()
                && reported.port_or_known_default() == self.base.port_or_known_default()
                && reported.path().trim_end_matches('/') == self.base.path().trim_end_matches('/')
                && reported.query().is_none()
                && reported.fragment().is_none()
                && reported.username().is_empty()
                && reported.password().is_none()
                && item
                    .children()
                    .filter(|n| n.has_tag_name(("DAV:", "propstat")))
                    .any(|p| p.children().any(|n| n.has_tag_name(("DAV:", "status"))
                        && n.text()
                            .is_some_and(|s| s.split_whitespace().nth(1) == Some("200")))
                        && p.descendants()
                            .any(|n| n.has_tag_name(("DAV:", "resourcetype"))
                                && n.children().any(|x| x.has_tag_name(("DAV:", "collection"))))),
            "PROPFIND did not prove the exact empty collection"
        );
        Ok(())
    }
    fn url(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| anyhow!("invalid base URL path"))?;
            path.pop_if_empty();
            for segment in segments {
                path.push(segment);
            }
        }
        Ok(url)
    }
    fn request(&self, method: Method, segments: &[&str]) -> Result<RequestBuilder> {
        let mut req = self
            .client
            .request(method, self.url(segments)?)
            .header(CACHE_CONTROL, "no-cache, no-store");
        if let Some((user, pass)) = &self.auth {
            req = req.basic_auth(user, Some(pass));
        }
        Ok(req)
    }
    fn mkcol(&self, segments: &[&str]) -> Result<()> {
        let status = self
            .request(Method::from_bytes(b"MKCOL")?, segments)?
            .send()?
            .status();
        ensure!(
            status.is_success() || status == StatusCode::METHOD_NOT_ALLOWED,
            "MKCOL failed with {status} (ensure the base WebDAV collection exists)"
        );
        Ok(())
    }
    /// Verify strict write preconditions using one disposable random file,
    /// never a unit or catalog. Cache success only in this client instance
    /// (exact URL and credentials); every new session probes again. A
    /// noncompliant WebDAV gateway is unsafe for immutable PUT and HEAD.
    pub fn probe_webdav_write_capabilities(&self) -> Result<()> {
        if let Some(token) = self.plaintext {
            self.ensure_wire_key(&token)?;
        }
        let mut verified = self
            .safe_write_verified
            .lock()
            .map_err(|_| anyhow!("write capability probe lock poisoned"))?;
        if *verified {
            return Ok(());
        }
        self.mkcol(&["lit-sync-capability-probes"])?;
        let name = format!("{}.probe", Uuid::new_v4());
        let path = ["lit-sync-capability-probes", name.as_str()];
        let first = format!("lit-sync capability {} initial", Uuid::new_v4()).into_bytes();
        let next = format!("lit-sync capability {} updated", Uuid::new_v4()).into_bytes();
        let wrong = format!("lit-sync capability {} rejected", Uuid::new_v4()).into_bytes();
        let read = || -> Result<Option<(Vec<u8>, String)>> {
            let response = self.request(Method::GET, &path)?.send()?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            ensure!(
                response.status() == StatusCode::OK,
                "capability probe GET failed: {}",
                response.status()
            );
            let tag = etag(response.headers())?;
            Ok(Some((read_bounded(response, 4096)?, tag)))
        };
        ensure!(
            read()?.is_none(),
            "random capability path unexpectedly occupied; no write attempted"
        );
        let mut lock: Option<String> = None;
        let result = (|| -> Result<()> {
            let response = self
                .request(Method::PUT, &path)?
                .header(IF_NONE_MATCH, "*")
                .body(first.clone())
                .send()?;
            ensure!(
                response.status().is_success(),
                "capability probe initial PUT failed: {}",
                response.status()
            );
            let (bytes, tag) = read()?.context("capability probe PUT not visible")?;
            ensure!(bytes == first, "capability probe initial content mismatch");
            let response = self
                .request(Method::PUT, &path)?
                .header(IF_NONE_MATCH, "*")
                .body(wrong.clone())
                .send()?;
            ensure!(response.status()==StatusCode::PRECONDITION_FAILED,
                "WebDAV unsafe: server did not reject existing-file If-None-Match:* PUT (status {})",response.status());
            ensure!(
                read()?.as_ref() == Some(&(first.clone(), tag.clone())),
                "WebDAV unsafe: rejected create altered probe bytes/ETag"
            );
            let response = self
                .request(Method::PUT, &path)?
                .header(IF_MATCH, r#""lit-sync-known-wrong-etag""#)
                .body(wrong.clone())
                .send()?;
            ensure!(
                response.status() == StatusCode::PRECONDITION_FAILED,
                "WebDAV unsafe: server did not reject wrong If-Match PUT (status {})",
                response.status()
            );
            ensure!(
                read()?.as_ref() == Some(&(first.clone(), tag.clone())),
                "WebDAV unsafe: rejected stale PUT altered probe"
            );
            lock = Some(self.lock_pointer(&path)?);
            let token = lock.as_ref().unwrap();
            let duplicate=self.request(Method::from_bytes(b"LOCK")?,&path)?
                .header("Depth","0").header("Timeout","Second-300")
                .header("Content-Type","application/xml; charset=utf-8")
                .body(r#"<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner><D:href>lit-sync-probe</D:href></D:owner></D:lockinfo>"#).send()?;
            ensure!(
                duplicate.status() == StatusCode::LOCKED
                    || duplicate.status() == StatusCode::CONFLICT,
                "WebDAV unsafe: second exclusive LOCK not rejected (status {})",
                duplicate.status()
            );
            let response = self
                .request(Method::PUT, &path)?
                .header(IF_MATCH, HeaderValue::from_str(&tag)?)
                .body(wrong.clone())
                .send()?;
            ensure!(
                matches!(
                    response.status(),
                    StatusCode::LOCKED | StatusCode::PRECONDITION_FAILED
                ),
                "WebDAV unsafe: locked file PUT without token not rejected (status {})",
                response.status()
            );
            ensure!(
                read()?.as_ref() == Some(&(first.clone(), tag.clone())),
                "WebDAV unsafe: locked probe altered without token"
            );
            let response = self
                .request(Method::PUT, &path)?
                .header(IF_MATCH, r#""lit-sync-known-wrong-etag""#)
                .header("If", HeaderValue::from_str(&format!("({token})"))?)
                .body(wrong.clone())
                .send()?;
            ensure!(
                response.status() == StatusCode::PRECONDITION_FAILED,
                "WebDAV unsafe: stale If-Match with valid lock token not rejected (status {})",
                response.status()
            );
            ensure!(
                read()?.as_ref() == Some(&(first.clone(), tag.clone())),
                "WebDAV unsafe: rejected locked stale PUT altered probe"
            );
            // Repeated same-length changes catch coarse timestamp ETags
            // even if one write happens to straddle a clock second.
            let mut previous_tag = tag;
            for wanted in [&next, &first, &next] {
                let response = self
                    .request(Method::PUT, &path)?
                    .header(IF_MATCH, HeaderValue::from_str(&previous_tag)?)
                    .header("If", HeaderValue::from_str(&format!("({token})"))?)
                    .body(wanted.clone())
                    .send()?;
                ensure!(
                    response.status().is_success(),
                    "WebDAV capability valid locked PUT failed: {}",
                    response.status()
                );
                let (bytes, updated_tag) = read()?.context("updated probe not visible")?;
                ensure!(&bytes==wanted && updated_tag!=previous_tag,
                    "WebDAV unsafe: updated probe content/strong ETag mismatch (same-length content changes require new validators)");
                previous_tag = updated_tag;
            }
            Ok(())
        })();
        let release = match lock {
            Some(token) => self.unlock_pointer(&path, &token),
            None => Ok(()),
        };
        // Delete only a random probe whose bytes match one of our exact
        // generated values; ambiguous/foreign data is never removed.
        let cleanup = (|| -> Result<()> {
            if let Some((bytes, tag)) = read()? {
                ensure!(
                    bytes == first || bytes == next || bytes == wrong,
                    "capability probe contains unknown bytes; retained at {name}"
                );
                let status = self
                    .request(Method::DELETE, &path)?
                    .header(IF_MATCH, HeaderValue::from_str(&tag)?)
                    .send()?
                    .status();
                ensure!(
                    status.is_success() || status == StatusCode::NOT_FOUND,
                    "capability probe cleanup failed at {name}: {status}"
                );
                ensure!(
                    read()?.is_none(),
                    "capability probe cleanup unconfirmed at {name}"
                );
            }
            Ok(())
        })();
        result.context("WebDAV write capability check failed; no unit/catalog written")?;
        release.context("WebDAV capability lock release failed")?;
        cleanup?;
        *verified = true;
        Ok(())
    }

    fn prepare_unit(&self, unit: &str) -> Result<()> {
        validate_unit(unit)?;
        ensure!(
            unit != ORGANIZATION_CONTROL_UNIT_ID,
            "reserved organization control cannot be a legacy archive"
        );
        self.probe_webdav_write_capabilities()?;
        self.mkcol(&["units"])?;
        self.mkcol(&["units", unit])?;
        self.mkcol(&["units", unit, "archives"])?;
        Ok(())
    }
    fn get_optional(&self, segments: &[&str], max: usize) -> Result<Option<Vec<u8>>> {
        let mut last = None;
        for attempt in 0..3 {
            match self.request(Method::GET, segments)?.send() {
                Ok(r) if r.status() == StatusCode::NOT_FOUND => return Ok(None),
                Ok(r) if r.status().is_success() => match read_bounded(r, max) {
                    Ok(data) => return Ok(Some(data)),
                    Err(e) => last = Some(e),
                },
                Ok(r)
                    if r.status().is_server_error()
                        || r.status() == StatusCode::TOO_MANY_REQUESTS =>
                {
                    last = Some(anyhow!("WebDAV GET failed with {}", r.status()));
                }
                Ok(r) => bail!("WebDAV GET failed with {}", r.status()),
                Err(e) => last = Some(anyhow!(e)),
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(250 * (1 << attempt)));
            }
        }
        Err(last.unwrap_or_else(|| anyhow!("GET failed")))
    }
    fn get_head(&self, unit: &str, key: &dyn WireKey) -> Result<Option<(Head, String)>> {
        self.get_head_at(unit, key, "HEAD.enc", "HEAD")
    }
    fn ensure_head(&self, unit: &str, key: &dyn WireKey) -> Result<(Head, String)> {
        self.ensure_head_at(unit, key, "HEAD.enc", "HEAD")
    }
    fn publish(&self, unit: &str, etag: &str, head: &Head, key: &dyn WireKey) -> Result<()> {
        self.publish_at(unit, etag, head, key, "HEAD.enc", "HEAD")
    }
    fn get_head_at(
        &self,
        unit: &str,
        key: &dyn WireKey,
        name: &str,
        context: &str,
    ) -> Result<Option<(Head, String)>> {
        self.get_pointer(&["units", unit, name], key, &aad(unit, context))
    }
    fn ensure_head_at(
        &self,
        unit: &str,
        key: &dyn WireKey,
        name: &str,
        context: &str,
    ) -> Result<(Head, String)> {
        self.ensure_pointer(&["units", unit, name], key, &aad(unit, context))
    }
    fn publish_at(
        &self,
        unit: &str,
        original_etag: &str,
        head: &Head,
        key: &dyn WireKey,
        name: &str,
        context: &str,
    ) -> Result<()> {
        self.publish_pointer(
            &["units", unit, name],
            original_etag,
            head,
            key,
            &aad(unit, context),
        )
    }
    fn get_pointer(
        &self,
        path: &[&str],
        key: &dyn WireKey,
        associated: &str,
    ) -> Result<Option<(Head, String)>> {
        self.ensure_wire_key(key)?;
        let r = self.request(Method::GET, path)?.send()?;
        if r.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        ensure!(
            r.status().is_success(),
            "GET HEAD failed with {}",
            r.status()
        );
        let tag = etag(r.headers())?;
        let envelope = read_bounded(r, 64 * 1024)?;
        let plain = unseal(key, associated, &envelope)?;
        let head: Head = serde_json::from_slice(&plain)?;
        head.validate()?;
        ensure!(
            head.format_version == 1 || path.last() == Some(&directory::DIR_HEAD),
            "unsupported HEAD version for this pointer"
        );
        Ok(Some((head, tag)))
    }
    fn ensure_pointer(
        &self,
        path: &[&str],
        key: &dyn WireKey,
        associated: &str,
    ) -> Result<(Head, String)> {
        if let Some(value) = self.get_pointer(path, key, associated)? {
            return Ok(value);
        }
        let envelope = seal(key, associated, &serde_json::to_vec(&Head::empty())?)?;
        let response = self
            .request(Method::PUT, path)?
            .header(IF_NONE_MATCH, "*")
            .body(envelope)
            .send();
        if let Ok(ref r) = response {
            ensure!(
                r.status().is_success() || r.status() == StatusCode::PRECONDITION_FAILED,
                "creating HEAD failed with {}",
                r.status()
            );
        }
        self.get_pointer(path, key, associated)?
            .context("could not confirm creation of HEAD")
    }
    fn lock_pointer(&self, path: &[&str]) -> Result<String> {
        let body = r#"<?xml version="1.0" encoding="utf-8"?>
<D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner><D:href>lit-sync</D:href></D:owner></D:lockinfo>"#;
        let r = self
            .request(Method::from_bytes(b"LOCK")?, path)?
            .header("Depth", "0")
            .header("Timeout", "Second-300")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body)
            .send()?;
        ensure!(
            r.status().is_success(),
            "LOCK failed with {}; cannot safely publish",
            r.status()
        );
        let token = r
            .headers()
            .get("Lock-Token")
            .context("LOCK response did not include token")?
            .to_str()?
            .to_owned();
        ensure!(
            token.starts_with('<')
                && token.ends_with('>')
                && token.len() > 2
                && !token[1..token.len() - 1]
                    .chars()
                    .any(|c| matches!(c, '<' | '>' | '\r' | '\n')),
            "invalid LOCK token"
        );
        Ok(token)
    }
    fn unlock_pointer(&self, path: &[&str], token: &str) -> Result<()> {
        let r = self
            .request(Method::from_bytes(b"UNLOCK")?, path)?
            .header("Lock-Token", HeaderValue::from_str(token)?)
            .send()?;
        ensure!(r.status().is_success(), "UNLOCK failed with {}", r.status());
        Ok(())
    }
    fn publish_pointer(
        &self,
        path: &[&str],
        original_etag: &str,
        head: &Head,
        key: &dyn WireKey,
        associated: &str,
    ) -> Result<()> {
        self.publish_pointer_guarded(path, original_etag, head, key, associated, || Ok(()))
    }

    fn publish_pointer_guarded<F: FnOnce() -> Result<()>>(
        &self,
        path: &[&str],
        original_etag: &str,
        head: &Head,
        key: &dyn WireKey,
        associated: &str,
        guard: F,
    ) -> Result<()> {
        head.validate()?;
        ensure!(
            head.format_version == 1 || path.last() == Some(&directory::DIR_HEAD),
            "unsupported HEAD version for this pointer"
        );
        let token = self.lock_pointer(path)?;
        let result = (|| {
            let (current, tag) = self
                .get_pointer(path, key, associated)?
                .context("HEAD disappeared during commit")?;
            if current == *head {
                return Ok(());
            }
            ensure!(tag == original_etag, "synchronization conflict: HEAD changed since upload began; remote and local data retained");
            guard()?;
            let encoded = seal(key, associated, &serde_json::to_vec(head)?)?;
            let response = self
                .request(Method::PUT, path)?
                .header(IF_MATCH, HeaderValue::from_str(&tag)?)
                .header("If", HeaderValue::from_str(&format!("({token})"))?)
                .body(encoded)
                .send();
            if let Ok(ref r) = response {
                ensure!(
                    r.status().is_success(),
                    "conditional HEAD PUT failed with {}",
                    r.status()
                );
            }
            let (confirmed, _) = self
                .get_pointer(path, key, associated)?
                .context("HEAD disappeared after publication")?;
            ensure!(
                confirmed == *head,
                "HEAD commit unconfirmed; candidate retained"
            );
            Ok(())
        })();
        let release = self.unlock_pointer(path, &token);
        match (result, release) {
            (Ok(()), Ok(())) => Ok(()),
            (Ok(()), Err(e)) => Err(e.context(
                "revision was published, but lock release failed; retry after lock expires",
            )),
            (Err(e), _) => Err(e),
        }
    }
    fn put_immutable(
        &self,
        path: &[&str],
        associated: &str,
        plain: &[u8],
        key: &dyn WireKey,
    ) -> std::result::Result<(), PartFailure> {
        let max = plain
            .len()
            .checked_add(ENVELOPE_OVERHEAD)
            .context("file too large")?;
        let verify = |data: &[u8]| -> std::result::Result<(), PartFailure> {
            match unseal(key, associated, data) {
                Ok(decoded) if decoded == plain => Ok(()),
                _ => Err(PartFailure::Collision),
            }
        };
        if let Some(existing) = self.get_optional(path, max)? {
            return verify(&existing);
        }
        let mut last = None;
        for attempt in 0..3 {
            let encoded = seal(key, associated, plain)?;
            match self
                .request(Method::PUT, path)?
                .header(IF_NONE_MATCH, "*")
                .body(encoded)
                .send()
            {
                Ok(r) if r.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                    return Err(PartFailure::TooLarge)
                }
                Ok(r)
                    if r.status().is_success() || r.status() == StatusCode::PRECONDITION_FAILED =>
                {
                    last = Some(anyhow!("uploaded file could not be confirmed"));
                }
                Ok(r)
                    if r.status().is_server_error()
                        || r.status() == StatusCode::TOO_MANY_REQUESTS =>
                {
                    last = Some(anyhow!("PUT failed with {}", r.status()));
                }
                Ok(r) => return Err(anyhow!("PUT failed with {}", r.status()).into()),
                Err(e) => last = Some(anyhow!(e)),
            }
            // A lost response or concurrent conditional create must not be retried
            // by replacing the file. Read and authenticate the bytes instead.
            match self.get_optional(path, max) {
                Ok(Some(data)) => return verify(&data),
                Ok(None) => (),
                Err(e) => last = Some(e),
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(250 * (1 << attempt)));
            }
        }
        Err(last.unwrap_or_else(|| anyhow!("PUT failed")).into())
    }

    fn read_manifest(&self, unit: &str, head: &Head, key: &dyn WireKey) -> Result<Manifest> {
        let plan = head.plan_id.as_deref().context("no published archive")?;
        validate_plan(plan)?;
        let encrypted = self
            .get_optional(
                &["units", unit, "archives", plan, "manifest.enc"],
                MAX_MANIFEST_SIZE + ENVELOPE_OVERHEAD,
            )?
            .context("published archive manifest missing")?;
        let plain = unseal(key, &aad(unit, &format!("{plan}/manifest")), &encrypted)?;
        ensure!(
            head.manifest_sha256.as_deref() == Some(sha(&plain).as_str()),
            "manifest digest differs from HEAD"
        );
        let manifest: Manifest = serde_json::from_slice(&plain)?;
        validate_manifest(&manifest, unit, plan)?;
        Ok(manifest)
    }

    fn get_chunk(&self, m: &Manifest, c: &Chunk, key: &dyn WireKey) -> Result<Vec<u8>> {
        let name = format!("{:012}.part.enc", c.index);
        let max = usize::try_from(c.length)?
            .checked_add(ENVELOPE_OVERHEAD)
            .context("invalid chunk size")?;
        let encrypted = self
            .get_optional(&["units", &m.unit_id, "archives", &m.plan_id, &name], max)?
            .with_context(|| format!("missing chunk {}", c.index))?;
        let plain = unseal(
            key,
            &aad(
                &m.unit_id,
                &format!("{}/{}:{}", m.plan_id, c.index, c.offset),
            ),
            &encrypted,
        )?;
        ensure!(
            plain.len() as u64 == c.length && sha(&plain) == c.sha256,
            "chunk {} digest/length mismatch",
            c.index
        );
        Ok(plain)
    }

    fn confirm_complete(&self, m: &Manifest, key: &dyn WireKey) -> Result<()> {
        let mut h = Sha256::new();
        for c in &m.chunks {
            h.update(self.get_chunk(m, c, key)?);
        }
        ensure!(
            hex::encode(h.finalize()) == m.sha256,
            "full archive digest mismatch"
        );
        Ok(())
    }

    fn sync_plan(
        &self,
        source: &Path,
        key: &dyn WireKey,
        journal_file: &Path,
        journal: &mut UploadJournal,
    ) -> std::result::Result<Manifest, PartFailure> {
        let unit = journal.unit_id.clone();
        let plan = journal.plan_id.clone();
        self.mkcol(&["units", &unit, "archives", &plan])?;
        let mut input = File::open(source).map_err(anyhow::Error::from)?;
        let mut hasher = Sha256::new();
        let mut manifest = Manifest {
            format_version: 1,
            unit_id: unit.clone(),
            plan_id: plan.clone(),
            size: journal.source_size,
            sha256: journal.source_sha256.clone(),
            chunk_size: journal.chunk_size,
            chunks: Vec::new(),
        };
        // Resume only by checking the remote ciphertext. A journal's recorded
        // upload status alone is never proof that bytes arrived intact.
        journal.uploaded.clear();
        let mut offset = 0u64;
        while offset < journal.source_size {
            let size = (journal.source_size - offset).min(journal.chunk_size as u64) as usize;
            let mut chunk = vec![0; size];
            input.read_exact(&mut chunk).map_err(anyhow::Error::from)?;
            hasher.update(&chunk);
            let index = manifest.chunks.len() as u64;
            let record = Chunk {
                index,
                offset,
                length: size as u64,
                sha256: sha(&chunk),
            };
            let part_name = format!("{index:012}.part.enc");
            self.put_immutable(
                &["units", &unit, "archives", &plan, &part_name],
                &aad(&unit, &format!("{plan}/{index}:{offset}")),
                &chunk,
                key,
            )?;
            manifest.chunks.push(record.clone());
            journal.uploaded.push(record);
            persist_json(journal_file, journal)?;
            offset += size as u64;
        }
        let mut one = [0];
        if input.read(&mut one).map_err(anyhow::Error::from)? != 0
            || hex::encode(hasher.finalize()) != journal.source_sha256
        {
            return Err(anyhow!(
                "local source changed during synchronization; archive not published"
            )
            .into());
        }
        validate_manifest(&manifest, &unit, &plan)?;
        let encoded = serde_json::to_vec(&manifest).map_err(anyhow::Error::from)?;
        if encoded.len() > MAX_MANIFEST_SIZE {
            return Err(anyhow!(
                "manifest exceeds implementation limit; use a larger per-file chunk size"
            )
            .into());
        }
        // A very large manifest is a separate implementation limitation; don't
        // decrease chunk size if its PUT receives 413 (that increases its size).
        match self.put_immutable(
            &["units", &unit, "archives", &plan, "manifest.enc"],
            &aad(&unit, &format!("{plan}/manifest")),
            &encoded,
            key,
        ) {
            Err(PartFailure::TooLarge) => {
                return Err(anyhow!(
                "manifest exceeds remote request limit; increase chunk size or reduce archive size"
            )
                .into())
            }
            other => other?,
        }
        let head = Head {
            format_version: 1,
            plan_id: Some(plan),
            manifest_sha256: Some(sha(&encoded)),
        };
        self.publish(&unit, &journal.baseline_etag, &head, key)?;
        Ok(manifest)
    }

    /// Synchronize an immutable snapshot archive. The source may be any file
    /// (normal callers provide a validated .lit archive). A crash-safe
    /// sidecar journal is stored adjacent to source. To resolve a conflict
    /// explicitly, retain the candidate and remove the journal only after
    /// deciding which revision should become the new remote HEAD.
    pub fn upload_lit(
        &self,
        unit_id: &str,
        source: &Path,
        options: &SyncOptions<impl WireKey>,
    ) -> Result<Manifest> {
        validate_unit(unit_id)?;
        let canonical = fs::canonicalize(source)?;
        let name = format!(
            ".lit-sync-{}.json",
            &sha(format!("{}|{unit_id}|{}", self.base, canonical.display()).as_bytes())[..32]
        );
        let journal = canonical
            .parent()
            .context("source path missing parent")?
            .join(name);
        self.upload_lit_with_journal(unit_id, &canonical, options, &journal)
    }

    /// Read and authenticate the current remote archive manifest. This
    /// describes the current plan, but does not download/verify its chunks.
    /// Use the returned plan_id as the expected predecessor only after
    /// reviewing the remote revision and deciding to replace it.
    pub fn read_remote_manifest(&self, unit: &str, key: &dyn WireKey) -> Result<Option<Manifest>> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        match self.get_head(unit, key)? {
            Some((head, _)) if head.plan_id.is_some() => {
                self.read_manifest(unit, &head, key).map(Some)
            }
            _ => Ok(None),
        }
    }

    pub fn upload_lit_with_journal(
        &self,
        unit: &str,
        source: &Path,
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
    ) -> Result<Manifest> {
        self.upload_lit_with_journal_expected(unit, source, options, journal_file, None)
    }

    /// Publish a new archive only against an explicitly approved current
    /// remote plan, an empty HEAD, or the baseline saved by an interrupted
    /// journal. A fresh push cannot replace different nonempty remote data
    /// just because it observed the latest ETag.
    pub fn upload_lit_with_journal_expected(
        &self,
        unit: &str,
        source: &Path,
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: Option<&str>,
    ) -> Result<Manifest> {
        validate_unit(unit)?;
        if let Some(plan) = expected_remote_plan {
            validate_plan(plan)?;
        }
        ensure!(
            (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&options.chunk_size),
            "chunk size must be between 8 and 256 MiB"
        );
        let (size, digest) = file_digest(source)?;
        ensure!(size > 0, "cannot sync empty archive");
        let server = self.base.to_string();
        let existing: Option<UploadJournal> = match fs::symlink_metadata(journal_file) {
            Ok(metadata) => {
                ensure!(
                    metadata.is_file() && !metadata.file_type().is_symlink(),
                    "upload journal must be a regular file"
                );
                ensure!(
                    fs::canonicalize(journal_file)? != fs::canonicalize(source)?,
                    "upload journal must not be the source archive"
                );
                ensure!(
                    metadata.len() <= MAX_MANIFEST_SIZE as u64,
                    "upload journal exceeds size limit"
                );
                Some(
                    serde_json::from_slice(&fs::read(journal_file)?)
                        .context("corrupt upload journal; inspect before discarding")?,
                )
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(j) = &existing {
            ensure!(
                j.format_version == 1
                    && j.server == server
                    && j.unit_id == unit
                    && (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&j.chunk_size),
                "upload journal belongs to a different server/unit or uses an unsupported format"
            );
            ensure!(j.source_size == size && j.source_sha256 == digest,
                "local source changed since interrupted transfer; preserve journal and use a new path after reviewing remote state");
        }
        // The exact local journal/source preflight must precede even the
        // plaintext library-marker GET, so a stale source never contacts DAV.
        self.ensure_wire_key(&options.key)?;
        self.prepare_unit(unit)?;
        let (head, tag) = self.ensure_head(unit, &options.key)?;
        let mut journal = if let Some(j) = existing {
            validate_plan(&j.plan_id)?;
            if head.plan_id.as_deref() == Some(j.plan_id.as_str()) {
                let m = self.read_manifest(unit, &head, &options.key)?;
                ensure!(
                    m.sha256 == digest && m.size == size,
                    "published archive differs from source"
                );
                self.confirm_complete(&m, &options.key)?;
                remove_journal(journal_file)?;
                return Ok(m);
            }
            ensure!(
                tag == j.baseline_etag,
                "synchronization conflict: remote HEAD changed; local journal retained"
            );
            if let Some(expected) = expected_remote_plan {
                ensure!(
                    head.plan_id.as_deref() == Some(expected),
                    "synchronization conflict: expected remote plan is not the current plan"
                );
            }
            j
        } else {
            if let Some(current) = head.plan_id.as_deref() {
                // On a fresh plan, the caller must prove that it chose the
                // current remote revision as predecessor; observing its ETag
                // during an upload alone is not enough.
                if let Some(expected) = expected_remote_plan {
                    ensure!(current == expected,
                        "synchronization conflict: expected remote plan is not current plan {current}");
                }
                let remote = self.read_manifest(unit, &head, &options.key)?;
                if remote.sha256 == digest && remote.size == size {
                    match self.confirm_complete(&remote, &options.key) {
                        Ok(()) => return Ok(remote),
                        Err(error) if expected_remote_plan.is_none() => return Err(error),
                        // An explicitly approved current predecessor may be
                        // replaced with an intact archive to repair corruption.
                        Err(_) => (),
                    }
                }
                ensure!(expected_remote_plan == Some(current),
                    "remote plan {current} differs; review it and supply its exact plan ID to approve replacement");
            } else {
                ensure!(
                    expected_remote_plan.is_none(),
                    "remote HEAD is empty; expected predecessor does not exist"
                );
            }
            UploadJournal {
                format_version: 1,
                server,
                unit_id: unit.to_owned(),
                source_sha256: digest,
                source_size: size,
                chunk_size: options.chunk_size,
                plan_id: Uuid::new_v4().to_string(),
                baseline_etag: tag,
                uploaded: vec![],
            }
        };
        let mut collisions = 0;
        loop {
            persist_json(journal_file, &journal)?;
            match self.sync_plan(source, &options.key, journal_file, &mut journal) {
                Ok(m) => {
                    remove_journal(journal_file)?;
                    return Ok(m);
                }
                Err(PartFailure::TooLarge) if journal.chunk_size > MIN_CHUNK_SIZE => {
                    journal.chunk_size = (journal.chunk_size / 2).max(MIN_CHUNK_SIZE);
                    journal.plan_id = Uuid::new_v4().to_string();
                    journal.uploaded.clear();
                }
                Err(PartFailure::TooLarge) => {
                    bail!("remote HTTP 413 even at minimum 8 MiB chunk size; journal retained")
                }
                Err(PartFailure::Collision) if collisions < 1 => {
                    collisions += 1;
                    journal.plan_id = Uuid::new_v4().to_string();
                    journal.uploaded.clear();
                }
                Err(PartFailure::Collision) => bail!(
                    "immutable remote chunk collided or failed authentication; journal retained"
                ),
                Err(PartFailure::Other(e)) => return Err(e),
            }
        }
    }

    /// Download a published archive, validating every AEAD envelope and the
    /// final archive hash. A durable partial file adjacent to the destination
    /// is verified chunk-by-chunk before resuming. Never replaces an existing
    /// destination.
    pub fn download_lit(
        &self,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
    ) -> Result<Manifest> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let guard = local_restore::RestoreGuard::acquire(destination)?;
        let (head, _) = self.get_head(unit, key)?.context("no remote unit")?;
        let manifest = self.read_manifest(unit, &head, key)?;
        // Preserve the existing partial naming scheme for interrupted older
        // downloads, but resolve it under the canonical destination parent.
        let partial_name = partial_path(destination, &manifest.plan_id);
        let partial = guard.path().with_file_name(partial_name.file_name().context("partial filename")?);
        guard.verify()?;
        let mut output = local_restore::open_resume_file(&partial)?;
        let mut hasher = Sha256::new();
        let mut prefix_valid = true;
        let mut original_len = output.metadata()?.len();
        if original_len > manifest.size {
            guard.verify()?;
            local_restore::verify_resume_file(&partial, &output)?;
            output.set_len(manifest.size)?;
            original_len = manifest.size;
        }
        for c in &manifest.chunks {
            output.seek(SeekFrom::Start(c.offset))?;
            let mut existing = Vec::new();
            if prefix_valid && original_len >= c.offset + c.length {
                existing.resize(usize::try_from(c.length)?, 0);
                if output.read_exact(&mut existing).is_err() || sha(&existing) != c.sha256 {
                    prefix_valid = false;
                }
            } else {
                prefix_valid = false;
            }
            if prefix_valid {
                hasher.update(&existing);
            } else {
                // Fetch and authenticate before truncating a valid prefix.
                let piece = self.get_chunk(&manifest, c, key)?;
                guard.verify()?;
                local_restore::verify_resume_file(&partial, &output)?;
                output.set_len(c.offset)?;
                output.seek(SeekFrom::Start(c.offset))?;
                output.write_all(&piece)?;
                output.sync_data()?;
                hasher.update(&piece);
            }
        }
        ensure!(
            hex::encode(hasher.finalize()) == manifest.sha256,
            "full archive digest mismatch"
        );
        ensure!(
            output.metadata()?.len() == manifest.size,
            "restored archive size differs"
        );
        output.sync_all()?;
        guard.verify()?;
        local_restore::verify_resume_file(&partial, &output)?;
        drop(output);
        // Hard-link publication is atomic and fails if a file already exists.
        // Both files are in the same directory; no destructive overwrite.
        fs::hard_link(&partial, guard.path())
            .context("publish downloaded archive (destination must not exist)")?;
        fs::remove_file(&partial).context("archive published, but partial cleanup failed")?;
        Ok(manifest)
    }
}

fn remove_journal(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn partial_path(destination: &Path, plan: &str) -> PathBuf {
    let name = format!(
        ".lit-download-{}-{}.partial",
        &sha(destination.to_string_lossy().as_bytes())[..16],
        &plan[..16]
    );
    destination.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_envelope_binds_location_and_key() {
        let key = [7; 32];
        let s = seal(&key, "x/0", b"document").unwrap();
        assert_eq!(unseal(&key, "x/0", &s).unwrap(), b"document");
        assert!(unseal(&key, "x/1", &s).is_err());
        assert!(unseal(&[8; 32], "x/0", &s).is_err());
        let mut mutated = s.clone();
        mutated[30] ^= 1;
        assert!(unseal(&key, "x/0", &mutated).is_err());
        assert_ne!(s, seal(&key, "x/0", b"document").unwrap());
        assert_eq!(unseal_owned(&key, "x/0", s.clone()).unwrap(), b"document");
        assert!(unseal_owned(&key, "x/1", s.clone()).is_err());
        assert!(unseal_owned(&[8; 32], "x/0", s.clone()).is_err());
        assert!(unseal_owned(&key, "x/0", mutated).is_err());
        assert!(unseal_owned(&key, "x/0", vec![0; 39]).is_err());
        // Independent previous envelope layout (allocating Aead encrypt)
        // remains decodable by the memory-bounded owned path, including empty.
        for msg in [b"".as_slice(), b"previous envelope".as_slice()] {
            let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
            let old_body = XChaCha20Poly1305::new((&key).into())
                .encrypt(&nonce, Payload { msg, aad: b"x/0" })
                .unwrap();
            let mut old_wire = nonce.to_vec();
            old_wire.extend_from_slice(&old_body);
            assert_eq!(unseal_owned(&key, "x/0", old_wire).unwrap(), msg);
            let new = seal(&key, "x/0", msg).unwrap();
            assert_eq!(unseal(&key, "x/0", &new).unwrap(), msg);
            assert_eq!(unseal_owned(&key, "x/0", new).unwrap(), msg);
        }
    }
    #[test]
    fn plaintext_wire_visible_exact_mode_and_context() {
        let first = PlaintextKey(Uuid::new_v4());
        let second = PlaintextKey(Uuid::new_v4());
        let payload = b"this is deliberately server-readable plaintext";
        let wire = seal(&first, "unit/part", payload).unwrap();
        assert_eq!(&wire[40..], payload);
        assert_eq!(wire.len(), payload.len() + 40);
        assert_eq!(unseal(&first, "unit/part", &wire).unwrap(), payload);
        assert_eq!(
            unseal_owned(&first, "unit/part", wire.clone()).unwrap(),
            payload
        );
        assert!(unseal(&second, "unit/part", &wire).is_err());
        assert!(unseal(&first, "another/part", &wire).is_err());
        assert!(unseal(&[1; 32], "unit/part", &wire).is_err());
        let encrypted = seal(&[1; 32], "unit/part", payload).unwrap();
        assert!(unseal(&first, "unit/part", &encrypted).is_err());
        let mut damaged = wire.clone();
        damaged[40] ^= 1;
        assert!(unseal_owned(&first, "unit/part", damaged).is_err());
        assert!(unseal(&first, "unit/part", &wire[..39]).is_err());
        assert_eq!(
            decode_plaintext_marker(&plaintext_marker(first).unwrap()).unwrap(),
            first
        );
        assert_ne!(first.fingerprint(), second.fingerprint());
        assert_eq!(SyncOptions::plaintext(first).chunk_size, 64 * 1024 * 1024);
    }

    #[test]
    fn validates_sequence_size_and_hashes() {
        let data = b"sample";
        let plan = Uuid::new_v4().to_string();
        let mut m = Manifest {
            format_version: 1,
            unit_id: "unit1".into(),
            plan_id: plan.clone(),
            size: data.len() as u64,
            sha256: sha(data),
            chunk_size: DEFAULT_CHUNK_SIZE,
            chunks: vec![Chunk {
                index: 0,
                offset: 0,
                length: data.len() as u64,
                sha256: sha(data),
            }],
        };
        assert!(validate_manifest(&m, "unit1", &plan).is_ok());
        m.chunks[0].offset = 1;
        assert!(validate_manifest(&m, "unit1", &plan).is_err());
        assert!(validate_unit("../x").is_err());
        assert_eq!(DEFAULT_CHUNK_SIZE, 64 * 1024 * 1024);
    }
    #[test]
    fn checks_urls_and_keys() {
        assert!(DavClient::new("https://example.test/dav/", Some("u"), Some("p")).is_ok());
        assert!(DavClient::new("http://example.test/dav/", None, None).is_err());
        assert!(DavClient::new("https://u:p@example.test/dav", None, None).is_err());
        assert!(hex_key("xyz").is_err());
        assert_eq!(hex_key(&hex::encode([8; 32])).unwrap(), [8; 32]);
    }
}
