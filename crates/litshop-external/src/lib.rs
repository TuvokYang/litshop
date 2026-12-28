//! External PDF Save As workflow. The original is never handed to an editor;
//! only a distinct read-only display copy is exposed. Complete saved PDFs are
//! preserved as independent changes; no semantic diff extraction is claimed.
use anyhow::{anyhow, bail, ensure, Context, Result};
use litshop_core::Library;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const SESSION_FORMAT: &str = "lit-external-pdf-session";
const VERSION: u32 = 1;
const SAVE_FOLDER: &str = "save-as";
const DISPLAY_FOLDER: &str = "display";
const SESSION_MANIFEST: &str = "session.json";
const MAX_PDF_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const STABILITY_DELAY: Duration = Duration::from_millis(600);
const RECEIPT_MAX_AGE: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionManifest {
    format: String,
    format_version: u32,
    session_id: String,
    library_root: PathBuf,
    unit_id: String,
    attachment_id: String,
    attachment_version: u64,
    base_unit_revision: u64,
    baseline_sha256: String,
    baseline_size: u64,
    display_file: String,
    created_unix_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub session_id: String,
    pub unit_id: String,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub base_unit_revision: u64,
    pub baseline_sha256: String,
    pub session_dir: PathBuf,
    pub display_path: PathBuf,
    pub save_as_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedVersion {
    pub file_name: String,
    pub sha256: String,
    pub delta_id: String,
    pub unit_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureIssue {
    pub file_name: String,
    pub reason: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct CaptureReport {
    pub scanned: usize,
    pub captured: Vec<CapturedVersion>,
    pub skipped: Vec<CaptureIssue>,
    pub pending: Vec<CaptureIssue>,
    pub errors: Vec<CaptureIssue>,
    /// Cheap observation only. Use inspect_session for full content check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayStatus {
    VerifiedReadOnly,
    VerifiedWritable,
    Missing,
    Changed,
    Unsafe,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInspection {
    pub session: Session,
    pub display_status: DisplayStatus,
    /// Exact registered attachment identity still agrees with the persisted
    /// session, and the current unit passed a full integrity verification.
    pub source_matches: bool,
    pub warning: Option<String>,
}

fn issue(path: &Path, reason: impl Into<String>) -> CaptureIssue {
    CaptureIssue {
        file_name: path
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default(),
        reason: reason.into(),
    }
}

fn check_dir(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "not a real directory: {}",
        path.display()
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "reparse directories are not admitted"
        );
    }
    Ok(())
}

fn check_file(path: &Path) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "not a regular file: {}",
        path.display()
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "reparse files are not admitted"
        );
    }
    Ok(meta)
}

fn absolute(path: &Path) -> Result<PathBuf> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    ensure!(
        !path.components().any(|c| matches!(c, Component::ParentDir)),
        "parent traversal is not admitted in session paths"
    );
    Ok(path)
}

/// Validate the existing ancestor before creating directories, so a caller
/// cannot accidentally create a Save As session inside the immutable units tree.
fn create_session_root(lib: &Library, path: &Path) -> Result<PathBuf> {
    let path = absolute(path)?;
    let units = lib.root().join("units").canonicalize()?;
    let mut ancestor = path.as_path();
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .context("session root has no existing ancestor")?;
    }
    let resolved_ancestor = ancestor.canonicalize()?;
    ensure!(
        !resolved_ancestor.starts_with(&units),
        "session root must be outside immutable literature units"
    );
    fs::create_dir_all(&path)?;
    let canonical = path.canonicalize()?;
    ensure!(
        !canonical.starts_with(&units),
        "session root must be outside immutable literature units"
    );
    check_dir(&canonical)?;
    Ok(canonical)
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    check_file(path)?;
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).context("file size overflow")?;
        ensure!(
            size <= MAX_PDF_BYTES,
            "PDF exceeds external capture size limit"
        );
        hasher.update(&buffer[..n]);
    }
    Ok((format!("{:x}", hasher.finalize()), size))
}

fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn ascii_pdf_ws(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn trim_pdf_ws(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !ascii_pdf_ws(*b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !ascii_pdf_ws(*b))
        .map(|i| i + 1)
        .unwrap_or(start);
    &bytes[start..end]
}

/// Strict basic structural check only; this is NOT a semantic PDF parser,
/// renderer, malware scanner, or signature verification. Accept traditional
/// xref tables and xref streams; reject missing/truncated trailer and bad offsets.
pub fn validate_pdf_structure(path: &Path) -> Result<()> {
    let meta = check_file(path)?;
    ensure!(
        meta.len() >= 32 && meta.len() <= MAX_PDF_BYTES,
        "invalid or oversized PDF"
    );
    let mut file = File::open(path)?;
    let mut head = [0u8; 9];
    file.read_exact(&mut head)?;
    ensure!(
        &head[..5] == b"%PDF-"
            && matches!(head[5], b'1' | b'2')
            && head[6] == b'.'
            && head[7].is_ascii_digit()
            && matches!(head[8], b'\r' | b'\n'),
        "invalid PDF header"
    );
    let tail_len = meta.len().min(64 * 1024) as usize;
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;
    let tail = trim_pdf_ws(&tail);
    ensure!(tail.ends_with(b"%%EOF"), "missing complete PDF EOF marker");
    let end = &tail[..tail.len() - 5];
    let marker = b"startxref";
    let start = end
        .windows(marker.len())
        .rposition(|w| w == marker)
        .context("missing PDF startxref marker")?;
    let offset = std::str::from_utf8(trim_pdf_ws(&end[start + marker.len()..]))?
        .parse::<u64>()
        .context("invalid PDF startxref offset")?;
    ensure!(
        offset >= 9 && offset < meta.len() - 5,
        "PDF xref offset outside document"
    );
    file.seek(SeekFrom::Start(offset))?;
    let mut xref = [0u8; 128];
    let n = file.read(&mut xref)?;
    let tokens: Vec<&[u8]> = xref[..n]
        .split(|b| ascii_pdf_ws(*b))
        .filter(|t| !t.is_empty())
        .take(3)
        .collect();
    let table = tokens.first().is_some_and(|s| *s == b"xref");
    let stream = tokens.len() == 3
        && !tokens[0].is_empty()
        && !tokens[1].is_empty()
        && tokens[0].iter().all(|b| b.is_ascii_digit())
        && tokens[1].iter().all(|b| b.is_ascii_digit())
        && tokens[2] == b"obj";
    ensure!(
        table || stream,
        "PDF xref offset does not identify a table or stream object"
    );
    Ok(())
}

fn persist_manifest(path: &Path, manifest: &SessionManifest) -> Result<()> {
    let mut f = OpenOptions::new().create_new(true).write(true).open(path)?;
    serde_json::to_writer_pretty(&mut f, manifest)?;
    f.write_all(b"\n")?;
    f.sync_all()?;
    Ok(())
}

fn read_manifest(path: &Path) -> Result<SessionManifest> {
    let meta = check_file(path)?;
    ensure!(meta.len() <= 64 * 1024, "session manifest is oversized");
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?
        .take(64 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 64 * 1024 && bytes.len() as u64 == meta.len(),
        "session manifest changed or exceeds limit"
    );
    let manifest: SessionManifest = serde_json::from_slice(&bytes)?;
    ensure!(
        manifest.format == SESSION_FORMAT && manifest.format_version == VERSION,
        "unsupported edit-session format"
    );
    ensure!(
        Uuid::parse_str(&manifest.session_id).is_ok(),
        "invalid session id"
    );
    ensure!(
        manifest.baseline_sha256.len() == 64
            && manifest
                .baseline_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit()),
        "invalid baseline digest"
    );
    let display = Path::new(&manifest.display_file);
    ensure!(
        display.components().count() == 1
            && matches!(display.components().next(), Some(Component::Normal(_))),
        "invalid display file name"
    );
    Ok(manifest)
}

/// Create a session directory and a disposable display copy. The original
/// remains internal. The caller should show the user the Save As directory.
pub fn prepare_session(
    lib: &Library,
    id: &str,
    attachment_id: &str,
    session_root: &Path,
) -> Result<Session> {
    let m = lib.load(id)?;
    ensure!(
        !m.deleted,
        "cannot start edit session for deleted literature"
    );
    let attachment = m
        .attachments
        .iter()
        .find(|a| a.id == attachment_id)
        .context("attachment missing")?;
    ensure!(
        is_pdf_path(Path::new(&attachment.file_name)) && attachment.media_type == "application/pdf",
        "external PDF edit sessions require a PDF attachment"
    );
    ensure!(
        attachment.size <= MAX_PDF_BYTES,
        "PDF exceeds external capture size limit"
    );
    let root = create_session_root(lib, session_root)?;
    let session_id = Uuid::new_v4().to_string();
    let dir = root.join(&session_id);
    fs::create_dir(&dir)?;
    let save_as_dir = dir.join(SAVE_FOLDER);
    let display_dir = dir.join(DISPLAY_FOLDER);
    fs::create_dir(&save_as_dir)?;
    fs::create_dir(&display_dir)?;

    let display_path = lib.open_readonly_attachment(id, attachment_id, &display_dir)?;
    validate_pdf_structure(&display_path)
        .context("original PDF failed basic structural validation")?;
    let (digest, size) = hash_file(&display_path)?;
    ensure!(
        digest == attachment.sha256 && size == attachment.size,
        "display copy differs from original"
    );
    let display_file = display_path
        .file_name()
        .and_then(|name| name.to_str())
        .context("invalid display file name")?
        .to_owned();
    let manifest = SessionManifest {
        format: SESSION_FORMAT.into(),
        format_version: VERSION,
        session_id: session_id.clone(),
        library_root: lib.root().canonicalize()?,
        unit_id: id.into(),
        attachment_id: attachment_id.into(),
        attachment_version: attachment.version,
        base_unit_revision: m.revision,
        baseline_sha256: digest.clone(),
        baseline_size: size,
        display_file,
        created_unix_seconds: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    };
    // A failed preparation never leaves an authorized capture manifest.
    persist_manifest(&dir.join(SESSION_MANIFEST), &manifest)?;
    Ok(Session {
        session_id,
        unit_id: id.into(),
        attachment_id: attachment_id.into(),
        attachment_version: attachment.version,
        base_unit_revision: m.revision,
        baseline_sha256: digest,
        session_dir: dir,
        display_path,
        save_as_dir,
    })
}

/// Native file identity including a filesystem change timestamp, not just mtime.
/// Unsupported filesystems/platforms return None and must not use fast receipts.
/// This is a change observation, never a content integrity guarantee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFileIdentity {
    volume: u64,
    file_id: [u8; 16],
    change_time: i128,
    size: u64,
}
#[cfg(unix)]
pub fn save_file_identity(path: &Path) -> Result<Option<SaveFileIdentity>> {
    use std::os::unix::fs::MetadataExt;
    let m = check_file(path)?;
    let mut file_id = [0u8; 16];
    file_id[..8].copy_from_slice(&m.ino().to_le_bytes());
    Ok(Some(SaveFileIdentity {
        volume: m.dev(),
        file_id,
        change_time: m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128,
        size: m.len(),
    }))
}
#[cfg(windows)]
pub fn save_file_identity(path: &Path) -> Result<Option<SaveFileIdentity>> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
    };
    check_file(path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut basic = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    // Same handle, metadata-only Windows query. Some filesystems/network
    // volumes do not support a stable ID; fall back to verified full read.
    let ok_basic = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    let ok_id = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok_basic == 0 || ok_id == 0 || basic.ChangeTime == 0 || id.FileId.Identifier == [0; 16] {
        return Ok(None);
    }
    ensure!(
        basic.FileAttributes & 0x400 == 0,
        "reparse files are not admitted"
    );
    Ok(Some(SaveFileIdentity {
        volume: id.VolumeSerialNumber,
        file_id: id.FileId.Identifier,
        change_time: basic.ChangeTime as i128,
        size: file.metadata()?.len(),
    }))
}
#[cfg(not(any(unix, windows)))]
pub fn save_file_identity(path: &Path) -> Result<Option<SaveFileIdentity>> {
    check_file(path)?;
    Ok(None)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    size: u64,
    modified: SystemTime,
    native: Option<SaveFileIdentity>,
}
fn fingerprint(path: &Path) -> Result<Fingerprint> {
    let meta = check_file(path)?;
    ensure!(
        meta.len() <= MAX_PDF_BYTES,
        "PDF exceeds external capture size limit"
    );
    Ok(Fingerprint {
        size: meta.len(),
        modified: meta.modified()?,
        native: save_file_identity(path)?,
    })
}

fn capture_snapshot(
    path: &Path,
    temp_dir: &Path,
    expected: &Fingerprint,
) -> Result<(tempfile::TempPath, String)> {
    ensure!(
        &fingerprint(path)? == expected,
        "file changed before capture"
    );
    let mut input = File::open(path)?;
    let temp = tempfile::Builder::new()
        .suffix(".pdf")
        .tempfile_in(temp_dir)?;
    let mut output = temp.reopen()?;
    let copied = io::copy(&mut (&mut input).take(MAX_PDF_BYTES + 1), &mut output)?;
    output.sync_all()?;
    drop(output);
    ensure!(
        copied == expected.size && &fingerprint(path)? == expected,
        "file changed during capture"
    );
    let (digest, size) = hash_file(temp.path())?;
    let (source_digest, source_size) = hash_file(path)?;
    ensure!(
        digest == source_digest
            && size == source_size
            && size == copied
            && &fingerprint(path)? == expected,
        "file content changed during capture"
    );
    validate_pdf_structure(temp.path())?;
    Ok((temp.into_temp_path(), digest))
}

/// Validate the persisted authorization boundary without reading arbitrary
/// directories. Display copies and Save As folders are immediate, real
/// subdirectories of this one explicitly selected session.
fn authorized_session(
    lib: &Library,
    session_path: &Path,
) -> Result<(PathBuf, SessionManifest, PathBuf, PathBuf)> {
    let path = absolute(session_path)?;
    let dir = if path.file_name().is_some_and(|s| s == SESSION_MANIFEST) {
        path.parent().context("no session directory")?.to_path_buf()
    } else {
        path
    };
    check_dir(&dir)?;
    let dir = dir.canonicalize()?;
    let units = lib.root().join("units").canonicalize()?;
    ensure!(
        !dir.starts_with(&units),
        "invalid session directory inside immutable units"
    );
    let manifest = read_manifest(&dir.join(SESSION_MANIFEST))?;
    ensure!(
        dir.file_name().and_then(|s| s.to_str()) == Some(manifest.session_id.as_str()),
        "session directory does not match manifest id"
    );
    ensure!(
        manifest.library_root == lib.root().canonicalize()?,
        "edit session belongs to another library"
    );
    let save = dir.join(SAVE_FOLDER);
    let display = dir.join(DISPLAY_FOLDER);
    check_dir(&save)?;
    check_dir(&display)?;
    ensure!(
        save.canonicalize()?.parent() == Some(dir.as_path())
            && display.canonicalize()?.parent() == Some(dir.as_path()),
        "session subdirectory escaped authorization boundary"
    );
    Ok((dir, manifest, save, display))
}
fn display_warning(path: &Path, baseline_size: u64) -> Option<String> {
    match check_file(path) {
        Ok(m) if m.len()!=baseline_size=>Some("Read-only display size changed; do not overwrite it. If these are your edits, use Save As into the authorized save-as directory.".into()),
        Ok(m) if !m.permissions().readonly()=>Some("Disposable display copy is no longer read-only. Your original remains internal; use Save As for any edits.".into()),
        Ok(_)=>None,
        Err(e)=>Some(format!("Display copy missing or unsafe: {e}. Open a fresh session; do not overwrite possible edits.")),
    }
}
/// Explicitly resume/inspect a persisted session. The display copy is checked
/// by full digest, not just metadata. It is *never* repaired, overwritten,
/// removed, or silently captured. Saved edits remain in their independent
/// directory; if a viewer ignored read-only and edited the display copy,
/// the user may explicitly Save As. Stale source versions cannot be captured.
pub fn inspect_session(lib: &Library, session_path: &Path) -> Result<SessionInspection> {
    let (dir, m, save, display) = authorized_session(lib, session_path)?;
    let path = display.join(&m.display_file);
    let session = Session {
        session_id: m.session_id.clone(),
        unit_id: m.unit_id.clone(),
        attachment_id: m.attachment_id.clone(),
        attachment_version: m.attachment_version,
        base_unit_revision: m.base_unit_revision,
        baseline_sha256: m.baseline_sha256.clone(),
        session_dir: dir,
        display_path: path.clone(),
        save_as_dir: save,
    };
    let source_matches = lib.load(&m.unit_id).ok().is_some_and(|unit| {
        !unit.deleted
            && unit.attachments.iter().any(|a| {
                a.id == m.attachment_id
                    && a.version == m.attachment_version
                    && a.sha256 == m.baseline_sha256
                    && a.size == m.baseline_size
            })
    }) && lib.verify_unit(&m.unit_id).is_ok();
    let display_status = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => DisplayStatus::Missing,
        Err(_) => DisplayStatus::Unsafe,
        Ok(_) => {
            let check = (|| -> Result<DisplayStatus> {
                let meta = check_file(&path)?;
                ensure!(
                    path.canonicalize()?.parent() == Some(display.as_path()),
                    "display escaped session boundary"
                );
                if meta.len() != m.baseline_size {
                    return Ok(DisplayStatus::Changed);
                }
                let prior = fingerprint(&path)?;
                let (digest, size) = hash_file(&path)?;
                ensure!(
                    fingerprint(&path)? == prior,
                    "display changed during inspection"
                );
                if digest != m.baseline_sha256 || size != m.baseline_size {
                    return Ok(DisplayStatus::Changed);
                }
                Ok(if check_file(&path)?.permissions().readonly() {
                    DisplayStatus::VerifiedReadOnly
                } else {
                    DisplayStatus::VerifiedWritable
                })
            })();
            check.unwrap_or(DisplayStatus::Unsafe)
        }
    };
    let mut warnings = vec![];
    if !source_matches {
        warnings.push("Original attachment version is missing, changed or unverified; capture is blocked. Start a new session from a verified original.".to_owned());
    }
    match display_status{
        DisplayStatus::VerifiedReadOnly=>{},
        DisplayStatus::VerifiedWritable=>warnings.push("Display bytes match the baseline, but copy is writable. Use Save As or start a fresh read-only session.".into()),
        DisplayStatus::Changed=>warnings.push("Disposable display differs from the original baseline. It has not been overwritten or captured; save your intended edits separately in save-as.".into()),
        DisplayStatus::Missing=>warnings.push("Disposable display copy is missing. Existing Save As files remain untouched.".into()),
        DisplayStatus::Unsafe=>warnings.push("Display copy was unsafe or unstable and was not opened for use. Existing Save As files remain untouched.".into()),
    }
    Ok(SessionInspection {
        session,
        display_status,
        source_matches,
        warning: (!warnings.is_empty()).then(|| warnings.join(" ")),
    })
}

/// Poll only the exact Save As directory of an authorized persisted session.
/// Wait for two unchanged observations, capture a separate private snapshot,
/// validate then store it as a complete immutable display-version change.
/// The save directory and the original PDF are never overwritten or deleted.
#[derive(Debug)]
struct CaptureReceipt {
    observed: Fingerprint,
    digest: String,
    verified: Instant,
}
/// In-memory watcher receipts for one or multiple explicitly authorized sessions.
/// A receipt skips only an already durable, known digest with the exact native
/// identity, at most ten minutes. New files, failed captures, uncertain identity,
/// changed source metadata, prior history rollback, or explicit capture re-verify.
#[derive(Default)]
pub struct CaptureMonitor {
    receipts: BTreeMap<PathBuf, CaptureReceipt>,
}
impl CaptureMonitor {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn poll_saved(&mut self, lib: &mut Library, session_path: &Path) -> Result<CaptureReport> {
        capture_saved_impl(lib, session_path, Some(&mut self.receipts))
    }
    pub fn forget_session(&mut self, session_dir: &Path) {
        self.receipts
            .retain(|path, _| !path.starts_with(session_dir));
    }
}
pub fn capture_saved(lib: &mut Library, session_path: &Path) -> Result<CaptureReport> {
    capture_saved_impl(lib, session_path, None)
}
fn capture_saved_impl(
    lib: &mut Library,
    session_path: &Path,
    mut receipts: Option<&mut BTreeMap<PathBuf, CaptureReceipt>>,
) -> Result<CaptureReport> {
    let (dir, manifest, save, display) = authorized_session(lib, session_path)?;
    let observed_display_warning = display_warning(
        &display.join(&manifest.display_file),
        manifest.baseline_size,
    );
    let m = lib.load(&manifest.unit_id)?;
    ensure!(!m.deleted, "session literature was deleted");
    let a = m
        .attachments
        .iter()
        .find(|a| a.id == manifest.attachment_id)
        .context("original attachment no longer available")?;
    ensure!(
        a.version == manifest.attachment_version
            && a.sha256 == manifest.baseline_sha256
            && a.size == manifest.baseline_size,
        "original version differs from session baseline; start a new session"
    );
    let mut known: BTreeSet<String> = m
        .deltas
        .iter()
        .filter(|d| {
            d.attachment_id == manifest.attachment_id
                && d.attachment_version == manifest.attachment_version
        })
        .map(|d| d.sha256.clone())
        .collect();
    known.insert(manifest.baseline_sha256.clone());
    let mut report = CaptureReport {
        display_warning: observed_display_warning,
        ..Default::default()
    };
    let mut observations = BTreeMap::new();
    let mut present = BTreeSet::new();
    for entry in fs::read_dir(&save)? {
        let entry = entry?;
        let path = entry.path();
        if !is_pdf_path(&path) {
            continue;
        }
        present.insert(path.clone());
        report.scanned += 1;
        if report.scanned > 1024 {
            bail!("too many PDFs in the authorized Save As folder");
        }
        match fingerprint(&path) {
            Ok(fp) => {
                let reusable = receipts
                    .as_ref()
                    .and_then(|r| r.get(&path))
                    .is_some_and(|r| {
                        fp.native.is_some()
                            && r.observed == fp
                            && r.verified.elapsed() < RECEIPT_MAX_AGE
                            && known.contains(&r.digest)
                    });
                if reusable {
                    report.skipped.push(issue(
                        &path,
                        "unchanged verified native file identity; previously captured",
                    ));
                } else {
                    observations.insert(path, fp);
                }
            }
            Err(err) => report.errors.push(issue(&path, err.to_string())),
        }
    }
    if let Some(r) = receipts.as_mut() {
        r.retain(|path, _| !path.starts_with(&save) || present.contains(path));
    }
    if observations.is_empty() {
        return Ok(report);
    }
    thread::sleep(STABILITY_DELAY);

    // Verify the current independent unit before capturing any new versions.
    lib.verify_unit(&manifest.unit_id)
        .context("cannot capture into an unverified literature unit")?;
    for (path, observed) in observations {
        if fingerprint(&path).ok().as_ref() != Some(&observed) {
            report.pending.push(issue(
                &path,
                "PDF is still changing or was removed; retry later",
            ));
            continue;
        }
        if path
            .canonicalize()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .as_ref()
            != Some(&save)
        {
            report
                .errors
                .push(issue(&path, "PDF is not inside authorized Save As folder"));
            continue;
        }
        let (temp, digest) = match capture_snapshot(&path, &dir, &observed) {
            Ok(result) => result,
            Err(err) => {
                // A file can look unchanged at the first two observations
                // but still be undergoing an incremental save.
                report
                    .pending
                    .push(issue(&path, format!("not yet a stable valid PDF: {err}")));
                continue;
            }
        };
        if known.contains(&digest) {
            if let Some(r) = receipts.as_mut() {
                if observed.native.is_some() {
                    r.insert(
                        path.clone(),
                        CaptureReceipt {
                            observed: observed.clone(),
                            digest: digest.clone(),
                            verified: Instant::now(),
                        },
                    );
                }
            }
            report.skipped.push(issue(
                &path,
                "identical to original or previously captured version",
            ));
            continue;
        }
        // Give the stable snapshot the user's relative filename for provenance.
        // This directory is independent of all library units and the source.
        let capture_stage = tempfile::Builder::new()
            .prefix("capture-")
            .tempdir_in(&dir)?;
        let staged = capture_stage.path().join(
            path.file_name()
                .ok_or_else(|| anyhow!("missing PDF file name"))?,
        );
        fs::rename(&temp, &staged).context("stage captured file")?;
        if let Err(err) = lib.add_delta(&manifest.unit_id, &manifest.attachment_id, &staged) {
            report.errors.push(issue(
                &path,
                format!("could not register independent saved version: {err}"),
            ));
            continue;
        }
        // Core stores revision history and content digest; it is also durable
        // dedup authority if the process crashes before a report is emitted.
        let latest = lib.load(&manifest.unit_id)?;
        let delta = latest
            .deltas
            .iter()
            .rev()
            .find(|d| {
                d.attachment_id == manifest.attachment_id
                    && d.attachment_version == manifest.attachment_version
                    && d.sha256 == digest
            })
            .context("registered delta is missing from current unit manifest")?;
        report.captured.push(CapturedVersion {
            file_name: path.file_name().unwrap().to_string_lossy().into_owned(),
            sha256: digest.clone(),
            delta_id: delta.id.clone(),
            unit_revision: latest.revision,
        });
        if let Some(r) = receipts.as_mut() {
            if observed.native.is_some() {
                r.insert(
                    path.clone(),
                    CaptureReceipt {
                        observed: observed.clone(),
                        digest: digest.clone(),
                        verified: Instant::now(),
                    },
                );
            }
        }
        known.insert(digest);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Real minimal xref table PDF with optional harmless comment.
    fn pdf(comment: &str) -> Vec<u8> {
        let mut bytes = format!("%PDF-1.4\n% {}\n", comment).into_bytes();
        let mut offsets = vec![];
        for obj in [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>\nendobj\n",
        ] {
            offsets.push(bytes.len());
            bytes.extend_from_slice(obj.as_bytes());
        }
        let xref = bytes.len();
        bytes.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
        for offset in offsets {
            bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend_from_slice(
            format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        bytes
    }
    #[test]
    fn save_as_registers_delta_without_touching_original() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("library");
        let sessions = temp.path().join("sessions");
        let original = temp.path().join("original.pdf");
        fs::write(&original, pdf("original")).unwrap();
        let mut lib = Library::open(&root).unwrap();
        let id = lib.create("test title").unwrap();
        lib.add_attachment(&id, &original).unwrap();
        let a = lib.load(&id).unwrap().attachments[0].clone();
        let session = prepare_session(&lib, &id, &a.id, &sessions).unwrap();
        assert!(fs::metadata(&session.display_path)
            .unwrap()
            .permissions()
            .readonly());
        assert_ne!(session.display_path, original);
        fs::write(session.save_as_dir.join("modified.PDF"), pdf("modified")).unwrap();
        fs::write(session.save_as_dir.join("duplicate.pdf"), pdf("original")).unwrap();
        fs::write(
            session.save_as_dir.join("unfinished.pdf"),
            b"%PDF-1.4\ntruncated",
        )
        .unwrap();
        let unrelated = session.session_dir.join("unrelated.pdf");
        fs::write(unrelated, pdf("not in save-as")).unwrap();
        let report = capture_saved(&mut lib, &session.session_dir).unwrap();
        assert_eq!(report.captured.len(), 1);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.pending.len(), 1);
        let m = lib.load(&id).unwrap();
        assert_eq!(m.attachments[0], a);
        assert_eq!(m.deltas.len(), 1);
        assert_eq!(
            fs::read(root.join("units").join(&id).join(&a.relative_path)).unwrap(),
            pdf("original")
        );
        assert_eq!(
            fs::read(
                root.join("units")
                    .join(&id)
                    .join(&m.deltas[0].relative_path)
            )
            .unwrap(),
            pdf("modified")
        );
        let second = capture_saved(&mut lib, &session.session_dir.join(SESSION_MANIFEST)).unwrap();
        assert_eq!(second.captured.len(), 0);
        assert_eq!(second.skipped.len(), 2);
    }
    #[test]
    fn monitor_uses_native_receipt_but_captures_same_size_changed_edit() {
        let t = tempfile::tempdir().unwrap();
        let mut lib = Library::open(t.path().join("lib")).unwrap();
        let id = lib.create("sample").unwrap();
        let source = t.path().join("source.pdf");
        let original = pdf("original");
        fs::write(&source, &original).unwrap();
        lib.add_attachment(&id, &source).unwrap();
        let att = lib.load(&id).unwrap().attachments[0].clone();
        let session = prepare_session(&lib, &id, &att.id, &t.path().join("edits")).unwrap();
        let save = session.save_as_dir.join("edited.pdf");
        fs::write(&save, pdf("edit-one")).unwrap();
        let mut monitor = CaptureMonitor::new();
        assert_eq!(
            monitor
                .poll_saved(&mut lib, &session.session_dir)
                .unwrap()
                .captured
                .len(),
            1
        );
        let start = Instant::now();
        let repeat = monitor.poll_saved(&mut lib, &session.session_dir).unwrap();
        let cached_ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(repeat.captured.is_empty());
        assert_eq!(repeat.skipped.len(), 1);
        if save_file_identity(&save).unwrap().is_some() {
            assert!(repeat.skipped[0].reason.contains("native file identity"));
        }
        let start = Instant::now();
        assert_eq!(
            capture_saved(&mut lib, &session.session_dir)
                .unwrap()
                .skipped
                .len(),
            1
        );
        let full_ms = start.elapsed().as_secs_f64() * 1000.;
        println!("Save As unchanged poll: native receipt {cached_ms:.3} ms; explicit full revalidation {full_ms:.3} ms (not equivalent integrity audit)");
        let old_modified = fs::metadata(&save).unwrap().modified().unwrap();
        let old_len = fs::metadata(&save).unwrap().len();
        fs::write(&save, pdf("edit-two")).unwrap();
        // Deliberately conceal the change from size/mtime-only polling. Native
        // filesystem change time/file ID must invalidate the checked receipt.
        OpenOptions::new()
            .write(true)
            .open(&save)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old_modified))
            .unwrap();
        assert_eq!(
            fs::metadata(&save).unwrap().modified().unwrap(),
            old_modified
        );
        assert_eq!(fs::metadata(&save).unwrap().len(), old_len);
        assert_eq!(
            monitor
                .poll_saved(&mut lib, &session.session_dir)
                .unwrap()
                .captured
                .len(),
            1
        );
        let m = lib.load(&id).unwrap();
        assert_eq!(m.deltas.len(), 2);
        assert_eq!(m.attachments[0], att);
        assert_eq!(fs::read(&source).unwrap(), original);
    }
    #[test]
    fn external_capture_reopens_and_recovers_pending_save_without_duplicate() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("library");
        let source = t.path().join("source.pdf");
        fs::write(&source, pdf("original")).unwrap();
        let mut lib = Library::open(&root).unwrap();
        let id = lib.create("Restart capture fixture").unwrap();
        lib.add_attachment(&id, &source).unwrap();
        let original = lib.load(&id).unwrap().attachments[0].clone();
        let session = prepare_session(&lib, &id, &original.id, &t.path().join("sessions")).unwrap();
        fs::write(session.save_as_dir.join("first.pdf"), pdf("first edit")).unwrap();
        let pending = session.save_as_dir.join("pending.pdf");
        fs::write(&pending, b"%PDF-1.4\npartial write").unwrap();
        let report = CaptureMonitor::new()
            .poll_saved(&mut lib, &session.session_dir)
            .unwrap();
        assert_eq!(report.captured.len(), 1);
        assert_eq!(report.pending.len(), 1);
        let first = report.captured[0].delta_id.clone();
        drop(lib);
        // Simulate losing the in-memory native receipt cache / process restart.
        let mut lib = Library::open(&root).unwrap();
        fs::write(&pending, pdf("completed edit")).unwrap();
        let result = CaptureMonitor::new()
            .poll_saved(&mut lib, &session.session_dir)
            .unwrap();
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.captured.len(), 1);
        assert!(result.pending.is_empty());
        let m = lib.load(&id).unwrap();
        assert_eq!(m.attachments[0], original);
        assert_eq!(m.deltas.len(), 2);
        assert!(m.deltas.iter().any(|d| d.id == first));
        assert_eq!(fs::read(&source).unwrap(), pdf("original"));
        assert!(lib.verify_unit(&id).is_ok());
    }
    #[test]
    fn persisted_session_inspection_never_overwrites_or_captures_edited_display() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("library");
        let original = t.path().join("source.pdf");
        let bytes = pdf("source");
        fs::write(&original, &bytes).unwrap();
        let mut lib = Library::open(&root).unwrap();
        let id = lib.create("Inspect saved session").unwrap();
        lib.add_attachment(&id, &original).unwrap();
        let att = lib.load(&id).unwrap().attachments[0].clone();
        let s = prepare_session(&lib, &id, &att.id, &t.path().join("sessions")).unwrap();
        drop(lib);
        let mut lib = Library::open(&root).unwrap();
        let initial = inspect_session(&lib, &s.session_dir.join(SESSION_MANIFEST)).unwrap();
        assert!(initial.source_matches);
        assert_eq!(initial.display_status, DisplayStatus::VerifiedReadOnly);
        assert_eq!(initial.session.session_id, s.session_id);
        let mut perms = fs::metadata(&s.display_path).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(perms.mode() | 0o200);
        }
        #[cfg(not(unix))]
        {
            perms.set_readonly(false);
        }
        fs::set_permissions(&s.display_path, perms).unwrap();
        let writable = inspect_session(&lib, &s.session_dir).unwrap();
        assert_eq!(writable.display_status, DisplayStatus::VerifiedWritable);
        let changed = pdf("changed by editor ignoring readonly");
        fs::write(&s.display_path, &changed).unwrap();
        let altered = inspect_session(&lib, &s.session_dir).unwrap();
        assert_eq!(altered.display_status, DisplayStatus::Changed);
        assert!(altered.warning.is_some());
        let empty = capture_saved(&mut lib, &s.session_dir).unwrap();
        assert!(empty.captured.is_empty() && empty.display_warning.is_some());
        assert_eq!(fs::read(&s.display_path).unwrap(), changed);
        assert!(lib.load(&id).unwrap().deltas.is_empty());
        fs::write(s.save_as_dir.join("explicit-save.pdf"), &changed).unwrap();
        let captured = capture_saved(&mut lib, &s.session_dir).unwrap();
        assert_eq!(captured.captured.len(), 1);
        assert_eq!(fs::read(&s.display_path).unwrap(), changed);
        assert_eq!(fs::read(&original).unwrap(), bytes);
        assert_eq!(lib.load(&id).unwrap().attachments[0], att);
        fs::remove_file(&s.display_path).unwrap();
        assert_eq!(
            inspect_session(&lib, &s.session_dir)
                .unwrap()
                .display_status,
            DisplayStatus::Missing
        );
        lib.delete(&id).unwrap();
        let stale = inspect_session(&lib, &s.session_dir).unwrap();
        assert!(!stale.source_matches && stale.warning.is_some());
        assert!(capture_saved(&mut lib, &s.session_dir).is_err());
        assert!(s.save_as_dir.join("explicit-save.pdf").is_file());
    }
    #[test]
    fn rejects_non_pdf_and_bad_xref() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bad.pdf");
        fs::write(&path, b"%PDF-1.4\ninvalid xref\nstartxref\n9\n%%EOF\n").unwrap();
        assert!(validate_pdf_structure(&path).is_err());
        fs::write(&path, pdf("valid")).unwrap();
        assert!(validate_pdf_structure(&path).is_ok());
    }
    #[test]
    fn cannot_authorize_session_under_units() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::open(temp.path().join("library")).unwrap();
        let invalid = lib.root().join("units").join("session-not-created");
        assert!(create_session_root(&lib, &invalid).is_err());
        assert!(!invalid.exists());
    }
}
