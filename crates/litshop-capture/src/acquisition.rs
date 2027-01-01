//! Reviewed, single-result acquisition into a *new* self-contained literature
//! unit. No arbitrary URLs, credential harvesting, paywall bypass, or automatic
//! duplicate updates. Search evidence is an opaque typed result; only the
//! matching public arXiv version's official PDF link permits a download.
//! The owner reviews the bibliographic record and collection before any
//! transfer, then reviews exact staged bytes/metadata before publication.
use crate::{
    literature_search::{LiteratureHit, LiteratureIdentity, SearchProvider},
    Record,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use litshop_core::{
    collection_membership_key,
    identifier::{normalize_arxiv, normalize_doi, normalize_pmid},
    organization_content_digest, Library, LibraryOrganization, LibraryReader, Metadata,
};
use litshop_network::{resolve_device_route, ProxyTarget, ResolvedRoute};
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use url::Url;

pub const MAX_ACQUISITION_PDF_BYTES: u64 = 48 * 1024 * 1024;
const MAX_HIT_BYTES: usize = 512 * 1024;
const MAX_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEDUP_UNITS: usize = 200_000;
const REVIEW_LIFETIME: Duration = Duration::from_secs(300);
const FINAL_REVIEW_LIFETIME: Duration = Duration::from_secs(600);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(90);
// Single interactive selection, not indiscriminate/automated crawling:
// https://info.arxiv.org/help/robots.html
// https://info.arxiv.org/help/api/user-manual.html (§3.3.2.3 exact version links)
static PDF_TRANSFER: Mutex<Option<Instant>> = Mutex::new(None);
const MIN_PDF_REQUEST_INTERVAL: Duration = Duration::from_secs(3);
const SOURCE_RECORD: &str = "lit.acquisition.source_record_v1";
const SOURCE_RECORD_SHA: &str = "lit.acquisition.source_record_sha256_v1";
const SOURCE_PDF: &str = "lit.acquisition.public_pdf_v1";
const COLLECTION_HINT_PREFIX: &str = "lit.collection.path/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionMode {
    MetadataOnly,
    PublicPdf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcquisitionPdfInfo {
    pub sha256: String,
    pub size: u64,
    pub mime: String,
    pub url: String,
    pub file_name: String,
}
/// Local owner-facing preview. Never deserialize or use as a capability.
/// It describes the exact bibliographic projection and native collection
/// membership; PDF digest is absent until a verified transfer succeeds.
#[derive(Debug, Clone, Serialize)]
pub struct AcquisitionPreview {
    pub record: Record,
    pub provider: SearchProvider,
    pub identity: LiteratureIdentity,
    pub provenance: Value,
    pub collection_id: String,
    pub collection_path: String,
    pub organization_revision: u64,
    pub organization_sha256: String,
    pub mode: AcquisitionMode,
    pub source_url: Option<String>,
    pub route_summary: Option<String>,
    pub pdf: Option<AcquisitionPdfInfo>,
}
#[derive(Debug, Clone, Serialize)]
pub struct AcquisitionReceipt {
    pub unit_id: String,
    pub collection_id: String,
    pub identity: LiteratureIdentity,
    pub pdf: Option<AcquisitionPdfInfo>,
}
fn current(cancel: &AtomicBool) -> bool {
    !cancel.load(Ordering::Acquire)
}
fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(current(cancel), "literature acquisition canceled");
    Ok(())
}
fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DirectoryIdentity(u64, u64);
fn directory_identity(path: &Path) -> Result<DirectoryIdentity> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && !m.file_type().is_symlink(),
        "invalid acquisition library directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(DirectoryIdentity(m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        };
        use windows_sys::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
                FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
                FILE_FLAG_OPEN_REPARSE_POINT,
            },
        };
        ensure!(
            m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "reparse acquisition library directory denied"
        );
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            unsafe { GetFileInformationByHandle(f.as_raw_handle() as HANDLE, &mut info) } != 0
                && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "invalid acquisition library identity"
        );
        Ok(DirectoryIdentity(
            info.dwVolumeSerialNumber as u64,
            ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        ))
    }
    #[cfg(not(any(unix, windows)))]
    {
        bail!("acquisition directory identity unavailable")
    }
}
#[derive(Debug)]
struct LibraryBinding {
    root: PathBuf,
    root_id: DirectoryIdentity,
    units_id: DirectoryIdentity,
}
impl LibraryBinding {
    fn new(reader: &LibraryReader) -> Result<Self> {
        let root = reader.root().to_owned();
        ensure!(
            root.is_absolute() && root.canonicalize()? == root,
            "acquisition requires canonical library root"
        );
        Ok(Self {
            root_id: directory_identity(&root)?,
            units_id: directory_identity(&root.join("units"))?,
            root,
        })
    }
    fn verify(&self, root: &Path) -> Result<()> {
        ensure!(
            root == self.root
                && root.canonicalize()? == self.root
                && directory_identity(root)? == self.root_id
                && directory_identity(&root.join("units"))? == self.units_id,
            "acquisition library changed; review again"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    id: String,
    path: String,
    revision: u64,
    sha256: String,
}
fn collection_target(org: &LibraryOrganization, id: &str, expected: u64) -> Result<Target> {
    ensure!(
        org.revision == expected,
        "collection organization changed; review again"
    );
    if id.is_empty() {
        return Ok(Target {
            id: String::new(),
            path: String::new(),
            revision: expected,
            sha256: organization_content_digest(&org.snapshot())?,
        });
    }
    // Validates canonical collection UUID independently of provider data.
    collection_membership_key(id)?;
    let by_id = org
        .collections
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    let mut parts = Vec::new();
    let mut seen = BTreeSet::new();
    let mut current = Some(id);
    while let Some(key) = current {
        ensure!(
            seen.insert(key) && seen.len() <= 128,
            "invalid collection hierarchy"
        );
        let item = by_id
            .get(key)
            .ok_or_else(|| anyhow!("choose an existing collection"))?;
        ensure!(!item.deleted, "acquisition target collection was deleted");
        parts.push(item.name.as_str());
        current = item.parent_id.as_deref();
    }
    parts.reverse();
    Ok(Target {
        id: id.into(),
        path: parts.join("/"),
        revision: expected,
        sha256: organization_content_digest(&org.snapshot())?,
    })
}
fn verify_target(org: &LibraryOrganization, target: &Target) -> Result<()> {
    ensure!(
        collection_target(org, &target.id, target.revision)? == *target,
        "collection target changed; review again"
    );
    Ok(())
}
fn classify(record: &mut Record, target: &Target) -> Result<()> {
    // Source metadata may not name an arbitrary local collection. Membership
    // and fallback hint are in the initial unit manifest, not a later write.
    record.metadata.collections.clear();
    record
        .metadata
        .extra
        .retain(|k, _| !k.starts_with(COLLECTION_HINT_PREFIX));
    if !target.id.is_empty() {
        record
            .metadata
            .collections
            .push(collection_membership_key(&target.id)?);
        record.metadata.extra.insert(
            format!("{COLLECTION_HINT_PREFIX}{}", target.id),
            target.path.clone(),
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Doi(String),
    Arxiv(String),
    Pmid(String),
    Pmcid(String),
    EuropePmc(String, String),
    WebOfScience(String),
    IeeeXplore(String),
}
fn arxiv_base(raw: &str) -> Option<String> {
    let id = normalize_arxiv(raw)?;
    let base = id
        .rsplit_once('v')
        .filter(|(_, v)| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()))
        .map(|(b, _)| b)
        .unwrap_or(&id);
    Some(base.to_ascii_lowercase())
}
fn pmcid(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let digits = raw
        .get(..3)
        .filter(|s| s.eq_ignore_ascii_case("PMC"))
        .and_then(|_| raw.get(3..))?;
    if digits.is_empty() || digits.len() > 16 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return None;
    }
    Some(format!("PMC{digits}"))
}
fn europe(source: &str, id: &str) -> Option<Key> {
    if source.is_empty()
        || source.len() > 16
        || !source.bytes().all(|b| b.is_ascii_alphanumeric())
        || id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return None;
    }
    Some(Key::EuropePmc(source.to_ascii_uppercase(), id.to_owned()))
}
fn identity_key(identity: &LiteratureIdentity) -> Result<Key> {
    let key = match identity {
        LiteratureIdentity::Doi(v) => normalize_doi(v).map(Key::Doi),
        LiteratureIdentity::Arxiv(v) => arxiv_base(v).map(Key::Arxiv),
        LiteratureIdentity::Pmid(v) => normalize_pmid(v).map(Key::Pmid),
        LiteratureIdentity::Pmcid(v) => pmcid(v).map(Key::Pmcid),
        LiteratureIdentity::EuropePmc { source, id } => europe(source, id),
        LiteratureIdentity::WebOfScience(v) => crate::literature_search::wos_uid(v).map(Key::WebOfScience),
        LiteratureIdentity::IeeeXplore(v) => crate::literature_search::ieee_number(v).map(Key::IeeeXplore),
    };
    key.ok_or_else(|| anyhow!("invalid verified acquisition identity"))
}
fn metadata_keys(m: &Metadata) -> BTreeSet<Key> {
    let mut keys = BTreeSet::new();
    if let Some(doi) = m.doi.as_deref().and_then(normalize_doi) {
        keys.insert(Key::Doi(doi));
    }
    // Common canonical identifiers from verified lookup/import, not fuzzy
    // title matching. Conservative conflict refusal covers inactive records.
    for k in ["DOI", "doi"] {
        if let Some(v) = m.extra.get(k).and_then(|v| normalize_doi(v)) {
            keys.insert(Key::Doi(v));
        }
    }
    for k in ["arXiv", "arxiv", "arxiv_base"] {
        if let Some(v) = m.extra.get(k).and_then(|v| arxiv_base(v)) {
            keys.insert(Key::Arxiv(v));
        }
    }
    for k in ["PMID", "pmid"] {
        if let Some(v) = m.extra.get(k).and_then(|v| normalize_pmid(v)) {
            keys.insert(Key::Pmid(v));
        }
    }
    for k in ["PMCID", "pmcid"] {
        if let Some(v) = m.extra.get(k).and_then(|v| pmcid(v)) {
            keys.insert(Key::Pmcid(v));
        }
    }
    if let (Some(source), Some(id)) = (
        m.extra.get("europe_pmc_source"),
        m.extra.get("europe_pmc_id"),
    ) {
        if let Some(key) = europe(source, id) {
            keys.insert(key);
        }
    }
    if let Some(v)=m.extra.get("wos_uid").and_then(|v|crate::literature_search::wos_uid(v)){keys.insert(Key::WebOfScience(v));}
    if let Some(v)=m.extra.get("ieee_article_number").and_then(|v|crate::literature_search::ieee_number(v)){keys.insert(Key::IeeeXplore(v));}
    if let Some(url) = m.url.as_deref() {
        if url.starts_with("https://arxiv.org/") || url.starts_with("http://arxiv.org/") {
            if let Some(v) = arxiv_base(url) {
                keys.insert(Key::Arxiv(v));
            }
        }
        if url.starts_with("https://pubmed.ncbi.nlm.nih.gov/")
            || url.starts_with("http://pubmed.ncbi.nlm.nih.gov/")
        {
            if let Some(v) = normalize_pmid(url) {
                keys.insert(Key::Pmid(v));
            }
        }
        if let Some(v) = normalize_doi(url) {
            keys.insert(Key::Doi(v));
        }
        if let Some(v)=crate::provider_identity(url).and_then(|v|v.strip_prefix("ieee:").and_then(crate::literature_search::ieee_number)) { keys.insert(Key::IeeeXplore(v)); }
    }
    keys
}
fn hit_keys(hit: &LiteratureHit) -> Result<BTreeSet<Key>> {
    let keys = metadata_keys(&hit.record().metadata);
    let primary = identity_key(hit.identity())?;
    ensure!(
        keys.contains(&primary),
        "provider identity does not match its bibliographic record"
    );
    if let Some(doi) = hit.record().metadata.doi.as_deref() {
        ensure!(
            normalize_doi(doi).as_deref() == Some(doi),
            "provider DOI is not canonical"
        );
    }
    Ok(keys)
}
fn early_duplicate_check(
    reader: &LibraryReader,
    keys: &BTreeSet<Key>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    let items = reader.list()?;
    ensure!(
        items.len() <= MAX_DEDUP_UNITS,
        "library exceeds acquisition identity scan budget"
    );
    for item in items {
        if let Some(c) = cancel {
            check_cancel(c)?;
        }
        // An index row is only a projection. A physically absent UUID
        // may retain a stale row after a disconnected library restore.
        // Skip only the direct, root/guard-checked absence; unavailable or
        // corrupt units are still errors. Final publish scans actual units.
        let Some(unit) = reader.reference_unit(&item.id)? else {continue};
        if !keys.is_disjoint(&metadata_keys(&unit.metadata)) {
            bail!("matching literature identity already exists; no new unit created");
        }
    }
    Ok(())
}
fn final_duplicate_check(
    library: &Library,
    keys: &BTreeSet<Key>,
    cancel: &AtomicBool,
    pdf_sha256: Option<&str>,
) -> Result<()> {
    // Do not rely on a disposable SQLite projection to establish absence.
    let ids = library.list_authoritative_unit_ids_for_recovery()?;
    ensure!(
        ids.len() <= MAX_DEDUP_UNITS,
        "library exceeds acquisition identity scan budget"
    );
    for id in ids {
        check_cancel(cancel)?;
        let unit = library.load(&id)?;
        if !keys.is_disjoint(&metadata_keys(&unit.metadata))
            || pdf_sha256.is_some_and(|sha|unit.attachments.iter().any(|a|a.sha256==sha)) {
            bail!("matching literature identity or PDF digest already exists (including deleted units); no new unit created");
        }
    }
    Ok(())
}
fn official_arxiv_pdf(hit: &LiteratureHit) -> Result<String> {
    ensure!(
        hit.provider() == SearchProvider::Arxiv,
        "only exact arXiv public PDF evidence is supported"
    );
    let evidence = hit
        .public_pdf()
        .ok_or_else(|| anyhow!("no verified public PDF; use metadata-only mode"))?;
    let id = normalize_arxiv(evidence.arxiv_id())
        .ok_or_else(|| anyhow!("invalid arXiv PDF identity"))?;
    ensure!(
        id == evidence.arxiv_id()
            && id
                .rsplit_once('v')
                .is_some_and(|(_, v)| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            && matches!(hit.identity(),LiteratureIdentity::Arxiv(v) if v==&id),
        "arXiv PDF is not the exact reviewed version"
    );
    let url = format!("https://arxiv.org/pdf/{id}");
    ensure!(
        evidence.url() == url,
        "arXiv PDF link does not match verified record"
    );
    let parsed = Url::parse(&url)?;
    ensure!(
        parsed.scheme() == "https"
            && parsed.host_str() == Some("arxiv.org")
            && parsed.port().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "arXiv PDF origin denied"
    );
    Ok(url)
}

struct StagedPdf {
    _temporary: tempfile::TempDir,
    path: PathBuf,
    info: AcquisitionPdfInfo,
}
fn verify_pdf(path: &Path, cancel: &AtomicBool) -> Result<(u64, String)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    ensure!(
        (14..=MAX_ACQUISITION_PDF_BYTES).contains(&size),
        "PDF size outside acquisition limits"
    );
    let mut header = [0; 9];
    file.read_exact(&mut header)?;
    ensure!(
        ((&header[..7] == b"%PDF-1." && matches!(header[7], b'0'..=b'7'))
            || &header[..8] == b"%PDF-2.0")
            && matches!(header[8], b'\r' | b'\n'),
        "invalid PDF header"
    );
    let tail_len = size.min(8192);
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0; tail_len as usize];
    file.read_exact(&mut tail)?;
    let end = tail
        .iter()
        .rposition(|b| !matches!(*b, b' ' | b'\r' | b'\n' | b'\t' | 0))
        .map(|i| i + 1)
        .unwrap_or(0);
    ensure!(
        end >= 5 && &tail[end - 5..end] == b"%%EOF",
        "missing terminal PDF marker"
    );
    file.seek(SeekFrom::Start(0))?;
    let mut sha = Sha256::new();
    let mut count = 0;
    let mut buf = [0; 64 * 1024];
    loop {
        check_cancel(cancel)?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        ensure!(count <= MAX_ACQUISITION_PDF_BYTES, "PDF too large");
        sha.update(&buf[..n]);
    }
    ensure!(count == size, "PDF size changed during verification");
    Ok((count, hex::encode(sha.finalize())))
}
fn stream_pdf(
    mut body: impl Read,
    length: Option<u64>,
    url: &str,
    cancel: &AtomicBool,
) -> Result<StagedPdf> {
    check_cancel(cancel)?;
    if let Some(n) = length {
        ensure!(
            (14..=MAX_ACQUISITION_PDF_BYTES).contains(&n),
            "declared PDF size outside bounds"
        );
    }
    let temporary = tempfile::Builder::new()
        .prefix("litshop-acquisition-")
        .tempdir()?;
    let path = temporary.path().join("article.pdf");
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    let mut sha = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0; 64 * 1024];
    let started = Instant::now();
    loop {
        check_cancel(cancel)?;
        ensure!(
            started.elapsed() < TRANSFER_TIMEOUT,
            "PDF transfer deadline exceeded"
        );
        let n = body.read(&mut buf).context("public PDF transfer failed")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(
            total <= MAX_ACQUISITION_PDF_BYTES && length.is_none_or(|n| total <= n),
            "PDF body exceeds bounds"
        );
        file.write_all(&buf[..n])?;
        sha.update(&buf[..n]);
    }
    check_cancel(cancel)?;
    ensure!(length.is_none_or(|n| total == n), "PDF length mismatch");
    file.sync_all()?;
    drop(file);
    let (size, sha256) = verify_pdf(&path, cancel)?;
    ensure!(
        size == total && sha256 == hex::encode(sha.finalize()),
        "staged PDF digest mismatch"
    );
    Ok(StagedPdf {
        _temporary: temporary,
        path,
        info: AcquisitionPdfInfo {
            sha256,
            size,
            mime: "application/pdf".into(),
            url: url.into(),
            file_name: "article.pdf".into(),
        },
    })
}
fn validate_response(
    expected: &str,
    actual: &str,
    status: u16,
    headers: &reqwest::header::HeaderMap,
) -> Result<Option<u64>> {
    ensure!(
        status == 200 && actual == expected,
        "public PDF endpoint returned a non-success status or unexpected URL (no redirects)"
    );
    let one = |name: &reqwest::header::HeaderName| -> Result<Option<&str>> {
        let mut values = headers.get_all(name).iter();
        let value = values.next().map(|v| v.to_str()).transpose()?;
        ensure!(values.next().is_none(), "ambiguous PDF response header");
        Ok(value)
    };
    ensure!(
        one(&CONTENT_TYPE)?.is_some_and(|v| v.trim().eq_ignore_ascii_case("application/pdf")),
        "public PDF requires application/pdf MIME"
    );
    ensure!(
        one(&CONTENT_ENCODING)?.is_none_or(|v| v.eq_ignore_ascii_case("identity")),
        "encoded PDF response denied"
    );
    one(&CONTENT_LENGTH)?
        .map(|v| v.parse::<u64>().context("invalid PDF content length"))
        .transpose()
}
fn fetch_pdf(url: &str, route: &ResolvedRoute, cancel: &AtomicBool) -> Result<StagedPdf> {
    // The only caller has already validated an opaque provider capability.
    // Serialize interactive fetches, enforce a cooldown, and never retry via
    // another domain or direct route. Challenge/error responses fail closed.
    let mut guard = PDF_TRANSFER
        .try_lock()
        .map_err(|_| anyhow!("another public PDF transfer is active"))?;
    if let Some(last) = *guard {
        while last.elapsed() < MIN_PDF_REQUEST_INTERVAL {
            check_cancel(cancel)?;
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    check_cancel(cancel)?;
    ensure!(
        &resolve_device_route(&ProxyTarget::Download)? == route,
        "download proxy changed; review again"
    );
    let client = route
        .blocking_client_builder()?
        .https_only(true)
        .timeout(TRANSFER_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!(
            "litshop/",
            env!("CARGO_PKG_VERSION"),
            " interactive literature acquisition"
        ))
        .build()?;
    *guard = Some(Instant::now());
    let response = client
        .get(url)
        .header(ACCEPT, "application/pdf")
        .header(ACCEPT_ENCODING, "identity")
        .send()
        .map_err(|_| anyhow!("public PDF request failed (no alternate endpoint attempted)"))?;
    let length = validate_response(
        url,
        response.url().as_str(),
        response.status().as_u16(),
        response.headers(),
    )?;
    stream_pdf(response, length, url, cancel)
}

/// Move-only owner review capability; the preview itself never authorizes I/O.
pub struct AcquisitionReview {
    binding: LibraryBinding,
    target: Target,
    keys: BTreeSet<Key>,
    preview: AcquisitionPreview,
    route: Option<ResolvedRoute>,
    deadline: Instant,
}
/// Move-only exact final approval, holding privately staged source bytes.
pub struct AcquisitionFinalReview {
    binding: LibraryBinding,
    target: Target,
    keys: BTreeSet<Key>,
    preview: AcquisitionPreview,
    staged_pdf: Option<StagedPdf>,
    deadline: Instant,
}
fn bounded_preview(preview: &AcquisitionPreview) -> Result<()> {
    ensure!(
        serde_json::to_vec(preview)?.len() <= MAX_PREVIEW_BYTES,
        "acquisition review exceeds visual review limit"
    );
    Ok(())
}
fn check_review(approved: bool, deadline: Instant, cancel: &AtomicBool) -> Result<()> {
    ensure!(approved, "owner did not approve literature acquisition");
    ensure!(Instant::now() < deadline, "acquisition review expired");
    check_cancel(cancel)
}
impl AcquisitionReview {
    pub fn prepare(
        reader: &LibraryReader,
        hit: LiteratureHit,
        collection_id: &str,
        expected_organization_revision: u64,
        mode: AcquisitionMode,
    ) -> Result<Self> {
        ensure!(
            !collection_id.is_empty(),
            "choose an existing collection or explicit unclassified acquisition"
        );
        Self::prepare_inner(
            reader,
            hit,
            collection_id,
            expected_organization_revision,
            mode,
        )
    }
    pub fn prepare_unclassified(
        reader: &LibraryReader,
        hit: LiteratureHit,
        expected_organization_revision: u64,
        mode: AcquisitionMode,
    ) -> Result<Self> {
        Self::prepare_inner(reader, hit, "", expected_organization_revision, mode)
    }
    fn prepare_inner(
        reader: &LibraryReader,
        hit: LiteratureHit,
        collection_id: &str,
        revision: u64,
        mode: AcquisitionMode,
    ) -> Result<Self> {
        let binding = LibraryBinding::new(reader)?;
        let target = collection_target(&reader.organization()?, collection_id, revision)?;
        let keys = hit_keys(&hit)?;
        early_duplicate_check(reader, &keys, None)?;
        let hit_json = serde_json::to_vec(&hit)?;
        ensure!(
            hit_json.len() <= MAX_HIT_BYTES,
            "provider record is too large to review"
        );
        let provenance = hit.provenance();
        ensure!(
            provenance.provider == hit.provider()
                && provenance.response_sha256.len() == 64
                && provenance
                    .response_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
            "invalid provider response identity"
        );
        let mut record = hit.record().clone();
        ensure!(
            !record.title.trim().is_empty(),
            "provider returned an empty title"
        );
        record
            .metadata
            .extra
            .insert(SOURCE_RECORD.into(), String::from_utf8(hit_json.clone())?);
        record
            .metadata
            .extra
            .insert(SOURCE_RECORD_SHA.into(), digest(&hit_json));
        classify(&mut record, &target)?;
        let (source_url, route) = match mode {
            AcquisitionMode::MetadataOnly => (None, None),
            AcquisitionMode::PublicPdf => (
                Some(official_arxiv_pdf(&hit)?),
                Some(resolve_device_route(&ProxyTarget::Download)?),
            ),
        };
        let preview = AcquisitionPreview {
            record,
            provider: hit.provider(),
            identity: hit.identity().clone(),
            provenance: serde_json::to_value(provenance)?,
            collection_id: target.id.clone(),
            collection_path: target.path.clone(),
            organization_revision: target.revision,
            organization_sha256: target.sha256.clone(),
            mode,
            source_url,
            route_summary: route.as_ref().map(ResolvedRoute::summary),
            pdf: None,
        };
        bounded_preview(&preview)?;
        Ok(Self {
            binding,
            target,
            keys,
            preview,
            route,
            deadline: Instant::now() + REVIEW_LIFETIME,
        })
    }
    pub fn preview(&self) -> &AcquisitionPreview {
        &self.preview
    }
    pub fn library_root(&self) -> &Path {
        &self.binding.root
    }
    pub fn stage(self, approved: bool, cancel: &AtomicBool) -> Result<AcquisitionFinalReview> {
        self.stage_with(approved, cancel, fetch_pdf)
    }
    fn stage_with(
        mut self,
        approved: bool,
        cancel: &AtomicBool,
        transfer: impl FnOnce(&str, &ResolvedRoute, &AtomicBool) -> Result<StagedPdf>,
    ) -> Result<AcquisitionFinalReview> {
        check_review(approved, self.deadline, cancel)?;
        self.binding.verify(&self.binding.root)?;
        let reader = LibraryReader::open(&self.binding.root)?;
        verify_target(&reader.organization()?, &self.target)?;
        early_duplicate_check(&reader, &self.keys, Some(cancel))?;
        let staged_pdf = match (
            self.preview.mode,
            self.preview.source_url.as_deref(),
            self.route.as_ref(),
        ) {
            (AcquisitionMode::MetadataOnly, None, None) => None,
            (AcquisitionMode::PublicPdf, Some(url), Some(route)) => {
                ensure!(
                    &resolve_device_route(&ProxyTarget::Download)? == route,
                    "download proxy changed; review again"
                );
                let pdf = transfer(url, route, cancel)?;
                ensure!(
                    pdf.info.url == url,
                    "staged PDF source does not match review"
                );
                self.preview
                    .record
                    .metadata
                    .extra
                    .insert(SOURCE_PDF.into(), serde_json::to_string(&pdf.info)?);
                self.preview.pdf = Some(pdf.info.clone());
                Some(pdf)
            }
            _ => bail!("inconsistent acquisition mode"),
        };
        check_cancel(cancel)?;
        self.binding.verify(reader.root())?;
        verify_target(&reader.organization()?, &self.target)?;
        bounded_preview(&self.preview)?;
        Ok(AcquisitionFinalReview {
            binding: self.binding,
            target: self.target,
            keys: self.keys,
            preview: self.preview,
            staged_pdf,
            deadline: Instant::now() + FINAL_REVIEW_LIFETIME,
        })
    }
}
impl AcquisitionFinalReview {
    pub fn preview(&self) -> &AcquisitionPreview {
        &self.preview
    }
    pub fn library_root(&self) -> &Path {
        &self.binding.root
    }
    pub fn publish(
        self,
        library: &mut Library,
        approved: bool,
        cancel: &AtomicBool,
    ) -> Result<AcquisitionReceipt> {
        self.publish_guarded(library,approved,cancel,&||true)
    }
    /// Shared sole-writer authority additionally checks its exact operation
    /// fence right at the library publication, not only a polled cancel flag.
    pub fn publish_guarded(
        self,library:&mut Library,approved:bool,cancel:&AtomicBool,authority:&dyn Fn()->bool
    )->Result<AcquisitionReceipt>{
        check_review(approved, self.deadline, cancel)?;
        ensure!(authority(),"acquisition authority changed");
        self.binding.verify(library.root())?;
        verify_target(&library.organization()?, &self.target)?;
        final_duplicate_check(library, &self.keys, cancel,self.preview.pdf.as_ref().map(|p|p.sha256.as_str()))?;
        let mut stage = library.begin_import_unit(&self.preview.record.title)?;
        let unit_id = stage.id().to_owned();
        if let Some(pdf) = self.staged_pdf.as_ref() {
            let (size, sha) = verify_pdf(&pdf.path, cancel)?;
            ensure!(
                self.preview.pdf.as_ref() == Some(&pdf.info)
                    && size == pdf.info.size
                    && sha == pdf.info.sha256,
                "approved PDF changed before publication"
            );
            stage.add_attachment(&pdf.path)?;
            let manifest = stage.load()?;
            ensure!(
                manifest.attachments.len() == 1,
                "wrong staged attachment count"
            );
            let a = &manifest.attachments[0];
            ensure!(
                a.sha256 == pdf.info.sha256
                    && a.size == pdf.info.size
                    && a.file_name == pdf.info.file_name
                    && a.media_type == pdf.info.mime,
                "staged attachment does not match reviewed PDF"
            );
        } else {
            ensure!(
                self.preview.pdf.is_none() && self.preview.mode == AcquisitionMode::MetadataOnly,
                "missing approved PDF"
            );
        }
        for note in &self.preview.record.notes {
            check_cancel(cancel)?;
            stage.add_note(note)?;
        }
        self.binding.verify(library.root())?;
        verify_target(&library.organization()?, &self.target)?;
        let guard = || current(cancel) && Instant::now() < self.deadline && authority();
        // The sole destination writer guarantees no competing acquisition or
        // organization mutation during this operation. The core checks the
        // guard at the authority rename; after commit starts never claim a
        // cancellation undid it. Any ambiguous error has a known unit ID and
        // is checked against authority again before retry.
        let id = library
            .publish_import_unit_guarded(stage, self.preview.record.metadata.clone(), &guard)
            .with_context(|| {
                format!("publication did not complete cleanly; inspect unit {unit_id} before retry")
            })?;
        ensure!(id == unit_id, "unexpected publication identity");
        Ok(AcquisitionReceipt {
            unit_id: id,
            collection_id: self.target.id,
            identity: self.preview.identity,
            pdf: self.preview.pdf,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::literature_search::{parse_search_fixture, LiteratureQuery};
    const DOI_FIXTURE:&[u8]=br#"{"status":"ok","message-type":"work-list","message":{"total-results":1,"items":[{"DOI":"10.1234/Fixture","title":["Reviewed article"],"type":"journal-article","author":[{"given":"A","family":"Author"}],"published":{"date-parts":[[2024]]}}]}}"#;
    const ARXIV_FIXTURE:&[u8]=br#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>http://arxiv.org/abs/2401.01234v2</id><title>Reviewed preprint</title><author><name>A Author</name></author><published>2024-01-04T00:00:00Z</published><link title="pdf" rel="related" type="application/pdf" href="https://arxiv.org/pdf/2401.01234v2"/></entry></feed>"#;
    const PDF: &[u8] = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n";
    fn hit(provider: SearchProvider) -> Result<LiteratureHit> {
        let bytes = if provider == SearchProvider::Arxiv {
            ARXIV_FIXTURE
        } else {
            DOI_FIXTURE
        };
        parse_search_fixture(&LiteratureQuery::new(provider, "fixture", 1)?, bytes)?
            .hits
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("fixture has no hit"))
    }
    fn collection(lib: &mut Library) -> Result<(String, u64)> {
        let id = lib.create_collection(lib.organization()?.revision, "Papers", None)?;
        Ok((id, lib.organization()?.revision))
    }
    #[test]
    fn acquisition_authenticated_metadata_provider_ids_and_no_pdf_authority()->Result<()> {
        let temp=tempfile::tempdir()?;let mut lib=Library::open(temp.path())?;
        let (id,revision)=collection(&mut lib)?;let reader=LibraryReader::open(lib.root())?;let cancel=AtomicBool::new(false);
        for (provider,data,field,expected) in [
            (SearchProvider::WebOfScience,br#"{"metadata":{"page":1,"total":1},"hits":[{"uid":"WOS:TEST123","title":"WOS metadata no DOI"}]}"#.as_slice(),"wos_uid","WOS:TEST123"),
            (SearchProvider::IeeeXplore,br#"{"total_records":1,"articles":[{"article_number":7777,"title":"IEEE metadata no DOI","access_type":"Open Access"}]}"#.as_slice(),"ieee_article_number","7777"),
        ]{
            let query=LiteratureQuery::new(provider,"fixture",1)?;
            let hit=parse_search_fixture(&query,data)?.hits.into_iter().next().unwrap();
            assert!(hit.public_pdf().is_none());assert!(AcquisitionReview::prepare(&reader,hit.clone(),&id,revision,AcquisitionMode::PublicPdf).is_err());
            let receipt=AcquisitionReview::prepare(&reader,hit.clone(),&id,revision,AcquisitionMode::MetadataOnly)?.stage(true,&cancel)?.publish(&mut lib,true,&cancel)?;
            let stored=lib.load(&receipt.unit_id)?;assert!(stored.attachments.is_empty());assert_eq!(stored.metadata.extra[field],expected);assert_eq!(stored.metadata.collections,vec![collection_membership_key(&id)?]);
            assert!(AcquisitionReview::prepare(&reader,hit,&id,revision,AcquisitionMode::MetadataOnly).is_err());
        }Ok(())
    }
    #[test]
    fn acquisition_metadata_classification_and_duplicate_tombstone() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut lib = Library::open(temp.path())?;
        let (id, revision) = collection(&mut lib)?;
        let reader = LibraryReader::open(lib.root())?;
        let cancel = AtomicBool::new(false);
        let review = AcquisitionReview::prepare(
            &reader,
            hit(SearchProvider::Crossref)?,
            &id,
            revision,
            AcquisitionMode::MetadataOnly,
        )?;
        let final_review = review.stage(true, &cancel)?;
        let receipt = final_review.publish(&mut lib, true, &cancel)?;
        let m = lib.load(&receipt.unit_id)?;
        assert_eq!(
            m.metadata.collections,
            vec![collection_membership_key(&id)?]
        );
        assert_eq!(
            m.metadata.extra[SOURCE_RECORD_SHA],
            digest(m.metadata.extra[SOURCE_RECORD].as_bytes())
        );
        assert!(m.attachments.is_empty());
        assert_eq!(m.metadata.doi.as_deref(), Some("10.1234/fixture"));
        assert!(AcquisitionReview::prepare(
            &reader,
            hit(SearchProvider::Crossref)?,
            &id,
            revision,
            AcquisitionMode::MetadataOnly
        )
        .is_err());
        lib.delete(&receipt.unit_id)?;
        let late = AcquisitionReview::prepare(
            &reader,
            hit(SearchProvider::Crossref)?,
            &id,
            revision,
            AcquisitionMode::MetadataOnly,
        )?
        .stage(true, &cancel)?;
        assert!(late.publish(&mut lib, true, &cancel).is_err());
        assert_eq!(
            lib.list_authoritative_unit_ids_for_recovery()?,
            vec![receipt.unit_id]
        );
        Ok(())
    }
    #[test]
    fn acquisition_denial_stale_root_collection_and_cancellation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let mut lib = Library::open(temp.path())?;
        let mut foreign = Library::open(other.path())?;
        let (id, revision) = collection(&mut lib)?;
        let reader = LibraryReader::open(lib.root())?;
        let cancel = AtomicBool::new(false);
        let prepare = || {
            AcquisitionReview::prepare(
                &reader,
                hit(SearchProvider::Crossref)?,
                &id,
                revision,
                AcquisitionMode::MetadataOnly,
            )
        };
        assert!(prepare()?.stage(false, &cancel).is_err());
        assert!(prepare()?
            .stage(true, &cancel)?
            .publish(&mut lib, false, &cancel)
            .is_err());
        assert!(prepare()?
            .stage(true, &cancel)?
            .publish(&mut foreign, true, &cancel)
            .is_err());
        let staged = prepare()?.stage(true, &cancel)?;
        cancel.store(true, Ordering::Release);
        assert!(staged.publish(&mut lib, true, &cancel).is_err());
        cancel.store(false, Ordering::Release);
        let stale = prepare()?.stage(true, &cancel)?;
        lib.rename_collection(revision, &id, "Renamed")?;
        assert!(stale.publish(&mut lib, true, &cancel).is_err());
        assert!(prepare().is_err());
        assert!(lib.list_authoritative_unit_ids_for_recovery()?.is_empty());
        assert!(foreign
            .list_authoritative_unit_ids_for_recovery()?
            .is_empty());
        let review = AcquisitionReview::prepare_unclassified(
            &reader,
            hit(SearchProvider::Crossref)?,
            lib.organization()?.revision,
            AcquisitionMode::MetadataOnly,
        )?;
        let receipt = review
            .stage(true, &cancel)?
            .publish(&mut lib, true, &cancel)?;
        assert!(
            receipt.collection_id.is_empty()
                && lib.load(&receipt.unit_id)?.metadata.collections.is_empty()
        );
        Ok(())
    }
    #[test]
    fn physically_absent_stale_candidate_does_not_block_stage_but_reappearance_blocks_publish()->Result<()>{
        let temp=tempfile::tempdir()?;
        let mut library=Library::open(temp.path())?;
        let original=library.create_with_metadata("Reviewed article",Metadata{doi:Some("10.1234/fixture".into()),..Default::default()})?;
        let reader=LibraryReader::open(library.root())?;
        let path=library.root().join("units").join(&original);
        let parked=library.root().join("fixture-parked");
        fs::rename(&path,&parked)?;
        assert!(reader.list()?.iter().any(|x|x.id==original),"fixture must retain stale index row");
        assert!(reader.reference_unit(&original)?.is_none());
        let cancel=AtomicBool::new(false);
        let r=AcquisitionReview::prepare_unclassified(&reader,hit(SearchProvider::Crossref)?,library.organization()?.revision,AcquisitionMode::MetadataOnly)?;
        let stage=r.stage(true,&cancel)?;
        fs::rename(&parked,&path)?;
        assert!(stage.publish(&mut library,true,&cancel).is_err(),"source reappearance cannot duplicate the original");
        assert_eq!(library.list_authoritative_unit_ids_for_recovery()?,vec![original]);
        Ok(())
    }
    #[test]
    fn acquisition_public_pdf_digest_exact_and_reopen() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut lib = Library::open(temp.path())?;
        let (id, revision) = collection(&mut lib)?;
        let reader = LibraryReader::open(lib.root())?;
        let cancel = AtomicBool::new(false);
        let prepare = || {
            AcquisitionReview::prepare(
                &reader,
                hit(SearchProvider::Arxiv)?,
                &id,
                revision,
                AcquisitionMode::PublicPdf,
            )
        };
        let wrong = prepare()?.stage_with(true, &cancel, |_, _, c| {
            stream_pdf(PDF, None, "https://other.invalid/pdf", c)
        });
        assert!(wrong.is_err());
        let tampered =
            prepare()?.stage_with(true, &cancel, |url, _, c| stream_pdf(PDF, None, url, c))?;
        fs::write(
            &tampered.staged_pdf.as_ref().unwrap().path,
            b"%PDF-1.4\nmodified\n%%EOF\n",
        )?;
        assert!(tampered.publish(&mut lib, true, &cancel).is_err());
        let denied = prepare()?.stage_with(true,&cancel,|url,_,c|stream_pdf(PDF,None,url,c))?;
        assert!(denied.publish_guarded(&mut lib,true,&cancel,&||false).is_err());
        assert!(lib.list_authoritative_unit_ids_for_recovery()?.is_empty());
        // Gate may change after entry, at the actual authoritative rename.
        let stale = prepare()?.stage_with(true,&cancel,|url,_,c|stream_pdf(PDF,None,url,c))?;
        let calls=std::sync::atomic::AtomicUsize::new(0);
        assert!(stale.publish_guarded(&mut lib,true,&cancel,&||calls.fetch_add(1,Ordering::SeqCst)==0).is_err());
        assert!(lib.list_authoritative_unit_ids_for_recovery()?.is_empty());
        let staged = prepare()?.stage_with(true, &cancel, |url, _, c| {
            stream_pdf(PDF, Some(PDF.len() as u64), url, c)
        })?;
        assert_eq!(staged.preview().pdf.as_ref().unwrap().sha256, digest(PDF));
        let receipt = staged.publish(&mut lib, true, &cancel)?;
        drop(lib);
        let lib = Library::open(temp.path())?;
        let m = lib.load(&receipt.unit_id)?;
        assert_eq!(m.attachments.len(), 1);
        assert_eq!(m.attachments[0].sha256, digest(PDF));
        assert_eq!(
            fs::read(lib.verified_attachment_path(&receipt.unit_id, &m.attachments[0].id)?)?,
            PDF
        );
        let info: Value = serde_json::from_str(&m.metadata.extra[SOURCE_PDF])?;
        assert_eq!(info["sha256"], digest(PDF));
        // The same PDF under a different provider ID is not a new literature
        // unit. Final authoritative writer checks attachment digest too.
        let mut lib=lib;
        let other=std::str::from_utf8(ARXIV_FIXTURE)?.replace("2401.01234v2","2401.01235v2");
        let another=parse_search_fixture(&LiteratureQuery::new(SearchProvider::Arxiv,"fixture",1)?,other.as_bytes())?.hits.remove(0);
        let review=AcquisitionReview::prepare_unclassified(&LibraryReader::open(lib.root())?,another,lib.organization()?.revision,AcquisitionMode::PublicPdf)?;
        let same=review.stage_with(true,&cancel,|url,_,c|stream_pdf(PDF,None,url,c))?;
        assert!(same.publish(&mut lib,true,&cancel).is_err());
        assert_eq!(lib.list()?.len(), 1);
        Ok(())
    }
    #[test]
    fn acquisition_response_and_transfer_fail_closed() -> Result<()> {
        let url = "https://arxiv.org/pdf/2401.01234v2";
        let cancel = AtomicBool::new(false);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(CONTENT_TYPE, "application/pdf".parse()?);
        assert!(validate_response(url, url, 200, &headers)?.is_none());
        assert!(validate_response(url, "https://127.0.0.1/", 200, &headers).is_err());
        assert!(validate_response(url, url, 302, &headers).is_err());
        headers.insert(CONTENT_TYPE, "text/html".parse()?);
        assert!(validate_response(url, url, 200, &headers).is_err());
        assert!(stream_pdf(&b"not a pdf whatsoever"[..], None, url, &cancel).is_err());
        assert!(stream_pdf(&b"%PDF-1.4\ntruncated payload"[..], None, url, &cancel).is_err());
        assert!(stream_pdf(PDF, Some(MAX_ACQUISITION_PDF_BYTES + 1), url, &cancel).is_err());
        assert!(stream_pdf(PDF, Some(PDF.len() as u64 + 1), url, &cancel).is_err());
        cancel.store(true, Ordering::Release);
        assert!(stream_pdf(PDF, None, url, &cancel).is_err());
        assert!(official_arxiv_pdf(&hit(SearchProvider::Crossref)?).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "explicit public-network smoke; one public arXiv research PDF, private temporary library"]
    fn real_arxiv_public_acquisition() -> Result<()> {
        use crate::literature_search::{resolve_literature_route, search_literature};
        let cancel = AtomicBool::new(false);
        let route = resolve_literature_route()?;
        let hit = search_literature(
            &LiteratureQuery::new(SearchProvider::Arxiv, "open science", 1)?,
            &route,
            &cancel,
        )?
        .hits
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no public arXiv result"))?;
        ensure!(hit.public_pdf().is_some(), "no typed public PDF evidence");
        let temp = tempfile::tempdir()?;
        let mut lib = Library::open(temp.path())?;
        let (id, revision) = collection(&mut lib)?;
        let reader = LibraryReader::open(lib.root())?;
        let review =
            AcquisitionReview::prepare(&reader, hit, &id, revision, AcquisitionMode::PublicPdf)?;
        let staged = review.stage(true, &cancel)?;
        let pdf = staged
            .preview()
            .pdf
            .clone()
            .ok_or_else(|| anyhow!("missing exact staged PDF"))?;
        let receipt = staged.publish(&mut lib, true, &cancel)?;
        drop(lib);
        let lib = Library::open(temp.path())?;
        let m = lib.load(&receipt.unit_id)?;
        ensure!(
            m.attachments.len() == 1
                && m.attachments[0].sha256 == pdf.sha256
                && m.attachments[0].size == pdf.size,
            "reopened public PDF differs"
        );
        let attachment = lib.verified_attachment_path(&receipt.unit_id, &m.attachments[0].id)?;
        ensure!(
            verify_pdf(&attachment, &cancel)? == (pdf.size, pdf.sha256.clone()),
            "reopened PDF digest differs"
        );
        eprintln!(
            "single public PDF acquisition verified: {:?}; {} bytes; sha256 {}",
            receipt.identity, pdf.size, pdf.sha256
        );
        Ok(())
    }
}
