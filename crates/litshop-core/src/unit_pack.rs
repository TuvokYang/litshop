//! Native V2 unit metadata journal. Logical file bytes and hashes remain exact
//! for V1 ancestry proofs; physical metadata is two append-only files.
use super::*;
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use std::{
    io::{Seek, SeekFrom},
    sync::{Arc, Mutex, OnceLock},
};

pub const UNIT_META_FILE: &str = "unit.meta";
pub const UNIT_HEAD_FILE: &str = "unit.head";
const META_MAGIC: &[u8; 8] = b"LITMETA2";
const HEAD_MAGIC: &[u8; 8] = b"LITHEAD2";
const FRAME_MAGIC: &[u8; 8] = b"LITFRM2!";
const FOOTER_MAGIC: &[u8; 8] = b"LITEND2!";
const HEADER_SIZE: usize = 69;
const RECEIPT_SIZE: usize = 80;
const MAX_FRAME: u64 = 128 * 1024 * 1024;
const MAX_PACK_CACHE: usize = 32;
const ZERO: [u8; 32] = [0; 32];

#[derive(Clone, Debug)]
struct Receipt {
    revision: u64,
    end: u64,
    frame_sha: [u8; 32],
    sha: [u8; 32],
}
#[derive(Clone, Debug)]
struct FrameInfo {
    offset: u64,
    end: u64,
    revision: u64,
    sha: [u8; 32],
}
#[derive(Clone, Debug)]
struct RecordLoc {
    frame: usize,
    offset: usize,
    size: u64,
    sha: [u8; 32],
}
struct View {
    identity: String,
    receipts: Vec<Receipt>,
    frames: Vec<FrameInfo>,
    records: BTreeMap<String, RecordLoc>,
    raw_cache: Mutex<Option<(usize, Arc<Vec<u8>>)>>,
}
impl View {
    fn revision(&self) -> u64 {
        self.receipts.last().map_or(0, |r| r.revision)
    }
    fn meta_end(&self) -> u64 {
        self.receipts.last().map_or(8, |r| r.end)
    }
    fn head_end(&self) -> u64 {
        8 + self.receipts.len() as u64 * RECEIPT_SIZE as u64
    }
}
static CACHE: OnceLock<Mutex<BTreeMap<PathBuf, Arc<View>>>> = OnceLock::new();
fn cache() -> &'static Mutex<BTreeMap<PathBuf, Arc<View>>> {
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}
fn invalidate(unit: &Path) {
    if let Ok(mut c) = cache().lock() {
        c.remove(unit);
    }
}
fn put(unit: &Path, v: Arc<View>) {
    if let Ok(mut c) = cache().lock() {
        if c.len() >= MAX_PACK_CACHE && !c.contains_key(unit) {
            if let Some(k) = c.keys().next().cloned() {
                c.remove(&k);
            }
        }
        c.insert(unit.to_path_buf(), v);
    }
}
pub(crate) fn is_packed(unit: &Path) -> bool {
    [UNIT_META_FILE, UNIT_HEAD_FILE]
        .iter()
        .any(|rel| match fs::symlink_metadata(unit.join(rel)) {
            Ok(_) => true,
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        })
}
#[cfg(test)]
thread_local! { static IDENTITY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn identity(unit: &Path) -> Result<String> {
    #[cfg(test)] IDENTITY_CALLS.with(|n| n.set(n.get() + 1));
    Ok(format!(
        "{}|{}",
        index::stat_identity(&unit.join(UNIT_META_FILE), false)?,
        index::stat_identity(&unit.join(UNIT_HEAD_FILE), false)?
    ))
}
fn open_pack_file(unit: &Path, rel: &str) -> Result<File> {
    Ok(File::open(checked_file(unit, rel)?)?)
}
fn digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}
fn number(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes.try_into().expect("fixed length"))
}
fn hash32(bytes: &[u8]) -> [u8; 32] {
    bytes.try_into().expect("fixed length")
}
fn receipt_bytes(
    revision: u64,
    end: u64,
    frame_sha: [u8; 32],
    previous: [u8; 32],
) -> [u8; RECEIPT_SIZE] {
    let mut bytes = [0; RECEIPT_SIZE];
    bytes[..8].copy_from_slice(&revision.to_le_bytes());
    bytes[8..16].copy_from_slice(&end.to_le_bytes());
    bytes[16..48].copy_from_slice(&frame_sha);
    let mut hash = Sha256::new();
    hash.update(previous);
    hash.update(&bytes[..48]);
    bytes[48..].copy_from_slice(&hash.finalize());
    bytes
}
fn read_receipts(unit: &Path) -> Result<Vec<Receipt>> {
    let mut file = open_pack_file(unit, UNIT_HEAD_FILE)?;
    read_receipts_from(&mut file)
}
fn read_receipts_from(file: &mut File) -> Result<Vec<Receipt>> {
    let length = file.metadata()?.len();
    ensure!(
        length >= 8 && length <= 8 + (MAX_PACKAGE_ENTRIES as u64 + 1) * RECEIPT_SIZE as u64,
        "invalid packed head length"
    );
    let mut magic = [0; 8];
    file.read_exact(&mut magic)?;
    ensure!(&magic == HEAD_MAGIC, "unsupported unit head format");
    let count = (length - 8) / RECEIPT_SIZE as u64;
    ensure!(
        count <= MAX_PACKAGE_ENTRIES as u64,
        "too many packed commit receipts"
    );
    let mut previous = ZERO;
    let mut end = 8;
    let mut receipts = Vec::with_capacity(count as usize);
    for i in 0..count {
        let mut bytes = [0; RECEIPT_SIZE];
        file.read_exact(&mut bytes)?;
        let revision = number(&bytes[..8]);
        let next = number(&bytes[8..16]);
        let frame_sha = hash32(&bytes[16..48]);
        let expected = receipt_bytes(revision, next, frame_sha, previous);
        ensure!(
            bytes == expected && revision == i + 1 && next > end && next <= MAX_PACKAGE_BYTES,
            "corrupt/ordered packed commit receipt at revision {}",
            i + 1
        );
        previous = hash32(&bytes[48..]);
        end = next;
        receipts.push(Receipt {
            revision,
            end,
            frame_sha,
            sha: previous,
        });
    }
    // Only a *partial* final receipt is treated as unpublished. Any full
    // malformed receipt or missing committed pack bytes is an explicit error.
    Ok(receipts)
}
fn decode_payload(stored: &[u8], codec: u8, raw_len: u64) -> Result<Vec<u8>> {
    ensure!(
        raw_len <= MAX_FRAME,
        "packed frame expanded size exceeds limit"
    );
    if codec == 0 {
        ensure!(
            stored.len() as u64 == raw_len,
            "packed stored length mismatch"
        );
        return Ok(stored.to_vec());
    }
    ensure!(codec == 1, "unsupported packed frame codec");
    let mut decoder = DeflateDecoder::new(stored);
    let mut raw = Vec::with_capacity(raw_len.min(4 * 1024 * 1024) as usize);
    (&mut decoder).take(raw_len + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 == raw_len && decoder.total_in() == stored.len() as u64,
        "packed frame decompression length/trailing bytes mismatch"
    );
    Ok(raw)
}
/// Explicit per-operation verification budget used by the local backlink
/// scanner. Existing unit open/recovery retains its established full proof.
pub(crate) struct PackReadBudget {
    pub(crate) bytes: u64,
    pub(crate) frames: usize,
}
impl PackReadBudget {
    fn charge(&mut self, bytes: u64, frames: usize) -> Result<()> {
        ensure!(
            bytes <= self.bytes && frames <= self.frames,
            "bounded packed verification budget exhausted"
        );
        self.bytes -= bytes;
        self.frames -= frames;
        Ok(())
    }
}
fn read_frame(
    file: &mut File,
    offset: u64,
    receipt: &Receipt,
    previous: [u8; 32],
) -> Result<(Vec<u8>, u32)> {
    read_frame_bounded(file, offset, receipt, previous, None)
}
fn read_frame_bounded(
    file: &mut File,
    offset: u64,
    receipt: &Receipt,
    previous: [u8; 32],
    budget: Option<&mut PackReadBudget>,
) -> Result<(Vec<u8>, u32)> {
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0; HEADER_SIZE];
    file.read_exact(&mut header)?;
    ensure!(
        &header[..8] == FRAME_MAGIC
            && number(&header[8..16]) == receipt.revision
            && hash32(&header[16..48]) == previous,
        "packed frame identity/ancestry mismatch"
    );
    let raw_len = number(&header[48..56]);
    let stored_len = number(&header[56..64]);
    let count = u32::from_le_bytes(header[64..68].try_into().unwrap());
    let codec = header[68];
    ensure!(
        raw_len <= MAX_FRAME
            && stored_len <= MAX_FRAME
            && count > 0
            && count as usize <= MAX_PACKAGE_ENTRIES,
        "packed frame bounds invalid"
    );
    let end = offset
        .checked_add(HEADER_SIZE as u64)
        .and_then(|n| n.checked_add(stored_len))
        .and_then(|n| n.checked_add(40))
        .ok_or_else(|| anyhow!("packed frame extent overflow"))?;
    ensure!(
        end == receipt.end && end <= file.metadata()?.len(),
        "committed packed frame truncated"
    );
    if let Some(budget) = budget {
        let proof_bytes = raw_len
            .checked_add(stored_len)
            .and_then(|n| n.checked_add(HEADER_SIZE as u64 + 40))
            .context("packed verification byte overflow")?;
        budget.charge(proof_bytes, 1)?;
    }
    let mut stored = vec![0; stored_len as usize];
    file.read_exact(&mut stored)?;
    let mut footer = [0; 40];
    file.read_exact(&mut footer)?;
    let mut sha = Sha256::new();
    sha.update(header);
    sha.update(&stored);
    let actual: [u8; 32] = sha.finalize().into();
    ensure!(
        &footer[32..] == FOOTER_MAGIC
            && hash32(&footer[..32]) == actual
            && actual == receipt.frame_sha,
        "committed packed frame checksum mismatch at revision {}",
        receipt.revision
    );
    Ok((decode_payload(&stored, codec, raw_len)?, count))
}
fn allowed_record(path: &str) -> bool {
    path == "unit.json"
        || path.starts_with("revisions/")
        || path.starts_with("notes/")
        || path.starts_with("annotations/")
        || path.starts_with("ocr-corrections/")
}
fn parse_records(
    raw: &[u8],
    count: u32,
    frame: usize,
    revision: u64,
    records: &mut BTreeMap<String, RecordLoc>,
) -> Result<()> {
    let mut pos = 0usize;
    let mut manifest = false;
    let mut header = false;
    for _ in 0..count {
        ensure!(
            raw.len().saturating_sub(pos) >= 42,
            "truncated packed record header"
        );
        let path_len = u16::from_le_bytes(raw[pos..pos + 2].try_into().unwrap()) as usize;
        let size = number(&raw[pos + 2..pos + 10]);
        let sha = hash32(&raw[pos + 10..pos + 42]);
        pos += 42;
        ensure!(
            path_len > 0 && path_len <= 4096 && size <= MAX_JSON_BYTES,
            "packed record exceeds path/data bounds"
        );
        let path_end = pos
            .checked_add(path_len)
            .ok_or_else(|| anyhow!("packed path overflow"))?;
        ensure!(path_end <= raw.len(), "truncated packed path");
        let path = std::str::from_utf8(&raw[pos..path_end])?.to_owned();
        pos = path_end;
        validate_relative(&path)?;
        ensure!(
            allowed_record(&path),
            "packed record outside metadata namespaces"
        );
        if path.starts_with("revisions/") {
            ensure!(
                path == revision_path(revision) && !manifest,
                "packed revision manifest path mismatch"
            );
            manifest = true;
        }
        if path == "unit.json" {
            ensure!(
                revision == 1 && !header,
                "packed unit header appears outside genesis"
            );
            header = true;
        }
        let end = pos
            .checked_add(size as usize)
            .ok_or_else(|| anyhow!("packed record extent overflow"))?;
        ensure!(
            end <= raw.len() && digest(&raw[pos..end]) == sha,
            "packed record checksum/length mismatch: {path}"
        );
        ensure!(
            !records.contains_key(&path),
            "duplicate immutable packed record: {path}"
        );
        records.insert(
            path,
            RecordLoc {
                frame,
                offset: pos,
                size,
                sha,
            },
        );
        pos = end;
        ensure!(
            records.len() <= MAX_PACKAGE_ENTRIES,
            "too many logical packed records"
        );
    }
    ensure!(
        pos == raw.len() && manifest && (revision != 1 || header),
        "packed frame closure/header/trailing bytes invalid"
    );
    Ok(())
}
fn scan(unit: &Path, identity: String) -> Result<View> {
    scan_bounded(unit, identity, None)
}
fn scan_bounded(
    unit: &Path,
    identity: String,
    mut budget: Option<&mut PackReadBudget>,
) -> Result<View> {
    if let Some(b) = budget.as_deref_mut() {
        let length = open_pack_file(unit, UNIT_HEAD_FILE)?.metadata()?.len();
        ensure!(
            length >= 8 && (length - 8) / RECEIPT_SIZE as u64 <= b.frames as u64,
            "bounded packed receipt count exhausted"
        );
        b.charge(length, 0)?;
    }
    let receipts = read_receipts(unit)?;
    if let Some(b) = budget.as_deref_mut() {
        ensure!(
            receipts.len() <= b.frames,
            "bounded packed receipt count exhausted"
        );
    }
    let mut file = open_pack_file(unit, UNIT_META_FILE)?;
    let mut magic = [0; 8];
    file.read_exact(&mut magic)?;
    ensure!(&magic == META_MAGIC, "unsupported unit metadata pack");
    let mut frames = Vec::with_capacity(receipts.len());
    let mut records = BTreeMap::new();
    let mut offset = 8;
    let mut previous = ZERO;
    let mut last = None;
    for receipt in &receipts {
        let (raw, count) =
            read_frame_bounded(&mut file, offset, receipt, previous, budget.as_deref_mut())?;
        parse_records(&raw, count, frames.len(), receipt.revision, &mut records)?;
        if raw.len() <= 4 * 1024 * 1024 {
            last = Some((frames.len(), Arc::new(raw)));
        } else {
            last = None;
        }
        frames.push(FrameInfo {
            offset,
            end: receipt.end,
            revision: receipt.revision,
            sha: receipt.frame_sha,
        });
        offset = receipt.end;
        previous = receipt.frame_sha;
    }
    let mut folded = BTreeSet::new();
    ensure!(
        records.keys().all(|p| folded.insert(p.to_lowercase())),
        "case-folded packed record collision"
    );
    Ok(View {
        identity,
        receipts,
        frames,
        records,
        raw_cache: Mutex::new(last),
    })
}
fn view(unit: &Path) -> Result<Arc<View>> {
    for _ in 0..3 {
        let token = identity(unit)?;
        if let Ok(c) = cache().lock() {
            if let Some(v) = c.get(unit).filter(|v| v.identity == token) {
                return Ok(v.clone());
            }
        }
        let v = Arc::new(scan(unit, token.clone())?);
        if identity(unit)? == token {
            put(unit, v.clone());
            return Ok(v);
        }
    }
    bail!("unit pack changed during verification")
}
pub(crate) fn verify_fresh(unit: &Path) -> Result<()> {
    invalidate(unit);
    view(unit)?;
    Ok(())
}
/// Owned request-local freshly verified view. Never reacquire through the
/// bounded global pack cache: unrelated concurrent library operations can
/// invalidate or evict that cache while a reverse scan is in progress.
pub(crate) struct VerifiedPackSnapshot {
    unit: PathBuf,
    view: Arc<View>,
}
/// Obtain an exact newly checked physical pack snapshot. Failure removes
/// pre-existing stat-identity cache evidence; successful proof stays local
/// to this operation, including its raw-frame cache and verification budget.
pub(crate) fn verify_fresh_bounded(
    unit: &Path,
    budget: &mut PackReadBudget,
) -> Result<VerifiedPackSnapshot> {
    invalidate(unit);
    let token = identity(unit)?;
    let view = Arc::new(scan_bounded(unit, token.clone(), Some(budget))?);
    ensure!(
        identity(unit)? == token,
        "packed source changed during bounded verification"
    );
    Ok(VerifiedPackSnapshot {
        unit: unit.to_owned(),
        view,
    })
}
impl VerifiedPackSnapshot {
    /// For brand-new metadata projection only: verified physical signature
    /// and an optional cache hint for ordinary signature construction.
    /// The caller retains this exact proof independently of that cache.
    pub(crate) fn require_exact_first_metadata(&self) -> Result<()> {
        ensure!(
            self.revision()? == 1
                && self.view.records.len() == 2
                && self.view.records.contains_key("unit.json")
                && self.view.records.contains_key(&revision_path(1)),
            "unexpected initial pack records"
        );
        ensure!(
            fs::metadata(checked_file(&self.unit, UNIT_META_FILE)?)?.len() == self.view.meta_end()
                && fs::metadata(checked_file(&self.unit, UNIT_HEAD_FILE)?)?.len()
                    == self.view.head_end(),
            "unpublished initial packed tails"
        );
        ensure!(
            identity(&self.unit)? == self.view.identity,
            "packed source changed during initial proof"
        );
        Ok(())
    }
    pub(crate) fn cache_signature_hint(&self) -> Result<String> {
        ensure!(
            identity(&self.unit)? == self.view.identity,
            "packed source changed before signature"
        );
        let receipt = self
            .view
            .receipts
            .last()
            .context("packed revision absent")?;
        let sig = format!(
            "pack2:{}:{}:{}",
            self.view.identity,
            receipt.revision,
            hex::encode(receipt.sha)
        );
        put(&self.unit, self.view.clone());
        Ok(sig)
    }

    pub(crate) fn revision(&self) -> Result<u64> {
        ensure!(
            identity(&self.unit)? == self.view.identity,
            "packed source changed during bounded verification"
        );
        let revision = self.view.revision();
        ensure!(revision > 0, "packed unit has no committed revision");
        Ok(revision)
    }
    /// Read only from this freshly verified snapshot. Re-decoding historical
    /// frames consumes remaining raw/stored budget; current identity changes
    /// fail closed. Neither a global cache eviction nor another operation's
    /// cached data can affect the source proof.
    pub(crate) fn read(&self, rel: &str, budget: &mut PackReadBudget) -> Result<Vec<u8>> {
        let unit = &self.unit;
        let v = &self.view;
        ensure!(
            identity(unit)? == v.identity,
            "packed source changed before bounded record read"
        );
        let loc = v.records.get(rel).context("logical record missing")?;
        let cached = v.raw_cache.lock().ok().and_then(|c| {
            c.as_ref()
                .filter(|(n, _)| *n == loc.frame)
                .map(|(_, raw)| raw.clone())
        });
        let raw = if let Some(raw) = cached {
            raw
        } else {
            let f = &v.frames[loc.frame];
            let receipt = &v.receipts[loc.frame];
            ensure!(
                f.end == receipt.end
                    && f.revision == receipt.revision
                    && f.sha == receipt.frame_sha,
                "packed index invariant"
            );
            let previous = loc.frame.checked_sub(1).map_or(ZERO, |i| v.frames[i].sha);
            let (raw, _) = read_frame_bounded(
                &mut open_pack_file(unit, UNIT_META_FILE)?,
                f.offset,
                receipt,
                previous,
                Some(budget),
            )?;
            let raw = Arc::new(raw);
            if raw.len() <= 4 * 1024 * 1024 {
                if let Ok(mut c) = v.raw_cache.lock() {
                    *c = Some((loc.frame, raw.clone()));
                }
            }
            raw
        };
        let end = loc
            .offset
            .checked_add(usize::try_from(loc.size)?)
            .context("logical record extent overflow")?;
        ensure!(
            end <= raw.len() && digest(&raw[loc.offset..end]) == loc.sha,
            "packed record changed"
        );
        ensure!(
            identity(unit)? == v.identity,
            "packed source changed during record read"
        );
        Ok(raw[loc.offset..end].to_vec())
    }
}

/// Owned exact first-revision proof for metadata-only projection. Never
/// enters the global decoded pack cache. The guard contains no raw payload.
pub(crate) struct InitialMetadataProof {
    pub(crate) manifest: UnitManifest,
    pub(crate) digest: String,
    pub(crate) manifest_bytes: usize,
    pub(crate) guard: InitialMetadataGuard,
}
pub(crate) struct InitialMetadataGuard {
    unit: PathBuf,
    dir_identity: String,
    meta_identity: String,
    head_identity: String,
    receipt_sha: [u8; 32],
}
fn checked_identity(path: &Path, md: &fs::Metadata, dir: bool) -> Result<String> {
    reject_reparse(md)?;
    index::stat_identity_metadata(path, md, dir)
}
impl InitialMetadataGuard {
    pub(crate) fn signature_parts(&self) -> Vec<String> {
        vec![
            self.dir_identity.clone(),
            format!(
                "pack2:{}|{}:1:{}",
                self.meta_identity,
                self.head_identity,
                hex::encode(self.receipt_sha)
            ),
        ]
    }
    pub(crate) fn check(&self) -> Result<()> {
        let unit = &self.unit;
        let dir = checked_identity(unit, &fs::symlink_metadata(unit)?, true)?;
        let meta = unit.join(UNIT_META_FILE);
        let head = unit.join(UNIT_HEAD_FILE);
        ensure!(
            dir == self.dir_identity
                && checked_identity(&meta, &fs::symlink_metadata(&meta)?, false)?
                    == self.meta_identity
                && checked_identity(&head, &fs::symlink_metadata(&head)?, false)?
                    == self.head_identity,
            "initial metadata source changed before projection"
        );
        Ok(())
    }
}
/// Only exact genesis metadata units qualify. Larger records, extra records,
/// non-genesis layout, or an unpublished tail take the established full
/// loader; invalid bytes on the qualifying path remain explicit errors.
/// The two exact path identities are matched to the opened handles, then
/// matched again after the freshly hashed read; the caller checks before SQL.
pub(crate) fn try_initial_metadata(unit: &Path, id: &str) -> Result<Option<InitialMetadataProof>> {
    let Some((raw, range, hash, guard)) = read_initial_manifest_bytes(unit,id)? else {return Ok(None)};
    let m: UnitManifest = serde_json::from_slice(&raw[range.clone()])?;
    validate_manifest(&m)?;
    ensure!(m.id == id, "initial metadata unit ID differs");
    if m.revision != 1 || m.deleted
        || !m.attachments.is_empty() || !m.notes.is_empty()
        || !m.annotations.is_empty() || !m.deltas.is_empty()
        || !m.merge_branches.is_empty() || !m.ocr_corrections.is_empty() {
        invalidate(unit);
        return Ok(None);
    }
    guard.check()?;
    Ok(Some(InitialMetadataProof { manifest:m, digest:hex::encode(hash),
        manifest_bytes:range.len(), guard }))
}

/// Freshly check both files, receipt chain, header, and every raw record.
/// The record SHA has already been recomputed by parse_records; no
/// decoded manifest, view cache, or stat-only proof crosses this boundary.
fn read_initial_manifest_bytes(unit:&Path,id:&str) -> Result<Option<(Vec<u8>,std::ops::Range<usize>,[u8;32],InitialMetadataGuard)>> {
    let head_path = unit.join(UNIT_HEAD_FILE);
    let head_md = match fs::symlink_metadata(&head_path) {
        Ok(md) => md,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if head_md.len() != 8 + RECEIPT_SIZE as u64 {
        return Ok(None);
    }
    let dir_identity = checked_identity(unit, &fs::symlink_metadata(unit)?, true)?;
    let head_identity = checked_identity(&head_path, &head_md, false)?;
    let meta_path = unit.join(UNIT_META_FILE);
    let meta_md = fs::symlink_metadata(&meta_path)?;
    let meta_identity = checked_identity(&meta_path, &meta_md, false)?;
    let mut head = File::open(&head_path)?;
    let mut meta = File::open(&meta_path)?;
    ensure!(
        checked_identity(&head_path, &head.metadata()?, false)? == head_identity
            && checked_identity(&meta_path, &meta.metadata()?, false)? == meta_identity,
        "initial metadata source replaced during open"
    );
    let receipts = read_receipts_from(&mut head)?;
    ensure!(
        receipts.len() == 1 && receipts[0].revision == 1,
        "initial receipt differs"
    );
    let receipt = &receipts[0];
    ensure!(
        meta_md.len() >= receipt.end,
        "committed initial pack truncated"
    );
    if meta_md.len() != receipt.end {
        invalidate(unit);
        return Ok(None);
    }
    let mut magic = [0; 8];
    meta.read_exact(&mut magic)?;
    ensure!(&magic == META_MAGIC, "unsupported unit metadata pack");
    let mut header = [0; HEADER_SIZE];
    meta.read_exact(&mut header)?;
    // Bounded optimization, not a new format limit. Larger packs use the
    // existing reader without imposing an additional compatibility cap.
    if number(&header[48..56]) > 4 * 1024 * 1024 || number(&header[56..64]) > 4 * 1024 * 1024 {
        invalidate(unit);
        return Ok(None);
    }
    let mut budget = PackReadBudget {
        bytes: 16 * 1024 * 1024,
        frames: 1,
    };
    let (raw, count) = read_frame_bounded(&mut meta, 8, receipt, ZERO, Some(&mut budget))?;
    let mut records = BTreeMap::new();
    parse_records(&raw, count, 0, 1, &mut records)?;
    if records.len() != 2 {
        invalidate(unit);
        return Ok(None);
    }
    let header = records
        .get("unit.json")
        .context("initial metadata header absent")?;
    let manifest = records
        .get(&revision_path(1))
        .context("initial metadata manifest absent")?;
    // parse_records independently checked every declared SHA and extent.
    let h: UnitHeader =
        serde_json::from_slice(&raw[header.offset..header.offset + usize::try_from(header.size)?])?;
    ensure!(
        h.id == id && h.format == UNIT_FORMAT_MAGIC && h.format_version == FORMAT_VERSION,
        "initial metadata unit header differs"
    );
    validate_id(&h.id)?;
    ensure!(
        checked_identity(&head_path, &head.metadata()?, false)? == head_identity
            && checked_identity(&meta_path, &meta.metadata()?, false)? == meta_identity,
        "initial metadata source changed during read"
    );
    let guard = InitialMetadataGuard {
        unit: unit.to_owned(),
        dir_identity,
        meta_identity,
        head_identity,
        receipt_sha: receipt.sha,
    };
    guard.check()?;
    Ok(Some((raw,manifest.offset..manifest.offset + usize::try_from(manifest.size)?,
        manifest.sha, guard)))
}

impl InitialMetadataGuard {
    /// Request-local equality of the exact manifest bytes already fully
    /// validated. A fresh parse of header/records is mandatory; only the
    /// duplicate manifest JSON deserialize/validation is omitted.
    pub(crate) fn revalidate(&self,id:&str,expected:&str)->Result<InitialMetadataGuard>{
        self.check()?;
        #[cfg(unix)]
        let (actual,fresh)={
            let (_,_,sha,fresh)=read_initial_manifest_bytes(&self.unit,id)?
                .context("initial metadata witness no longer eligible")?;
            (hex::encode(sha),fresh)
        };
        // The current Windows stat identity is not a volume/file ID
        // witness. Retain full fresh deserialization and validation there
        // (also preserve initial digest equality). Do not claim the Unix
        // physical identity fast path on unsupported platforms.
        #[cfg(not(unix))]
        let (actual,fresh)={
            let p=try_initial_metadata(&self.unit,id)?
                .context("initial metadata witness no longer eligible")?;
            (p.digest,p.guard)
        };
        ensure!(actual==expected,"initial metadata manifest changed");
        ensure!(fresh.signature_parts()==self.signature_parts(),"initial metadata physical source changed");
        self.check()?;
        Ok(fresh)
    }
}

fn frame_raw(unit: &Path, v: &View, idx: usize) -> Result<Arc<Vec<u8>>> {
    if let Ok(cache) = v.raw_cache.lock() {
        if let Some((n, raw)) = cache.as_ref().filter(|(n, _)| *n == idx) {
            let _ = n;
            return Ok(raw.clone());
        }
    }
    let f = &v.frames[idx];
    let receipt = &v.receipts[idx];
    ensure!(
        f.end == receipt.end && f.revision == receipt.revision && f.sha == receipt.frame_sha,
        "packed index invariant"
    );
    let previous = idx.checked_sub(1).map_or(ZERO, |i| v.frames[i].sha);
    let (raw, _) = read_frame(
        &mut open_pack_file(unit, UNIT_META_FILE)?,
        f.offset,
        receipt,
        previous,
    )?;
    let raw = Arc::new(raw);
    if raw.len() <= 4 * 1024 * 1024 {
        if let Ok(mut cache) = v.raw_cache.lock() {
            *cache = Some((idx, raw.clone()));
        }
    }
    Ok(raw)
}
pub(crate) fn read(unit: &Path, rel: &str) -> Result<Option<Vec<u8>>> {
    if !is_packed(unit) {
        return Ok(None);
    }
    let v = view(unit)?;
    read_from_view(unit, &v, rel)
}
fn read_from_view(unit: &Path, v: &View, rel: &str) -> Result<Option<Vec<u8>>> {
    let Some(loc) = v.records.get(rel) else {
        return Ok(None);
    };
    let raw = frame_raw(unit, v, loc.frame)?;
    let end = loc.offset.checked_add(usize::try_from(loc.size)?).context("packed record extent overflow")?;
    ensure!(
        end <= raw.len() && digest(&raw[loc.offset..end]) == loc.sha,
        "packed record changed"
    );
    Ok(Some(raw[loc.offset..end].to_vec()))
}

/// Read a current header + manifest against one already validated pack view.
/// Never carry this view through a request/audit boundary; every call obtains
/// and rechecks its own physical identity. Legacy units use the old reader.
pub(crate) fn current_manifest(unit: &Path, id: &str) -> Result<(UnitManifest, String, usize)> {
    checked_dir(unit)?;
    let v = view(unit)?;
    let header = read_from_view(unit, &v, "unit.json")?.context("packed header absent")?;
    ensure!(header.len() as u64 <= MAX_JSON_BYTES, "logical metadata exceeds read limit");
    let h: UnitHeader = serde_json::from_slice(&header)?;
    ensure!(h.format == UNIT_FORMAT_MAGIC && h.format_version == FORMAT_VERSION && h.id == id,
        "packed unit header differs");
    validate_id(&h.id)?;
    let revision = v.revision();
    ensure!(revision > 0, "packed unit has no committed revision");
    let bytes = read_from_view(unit, &v, &revision_path(revision))?.context("packed current manifest absent")?;
    ensure!(bytes.len() as u64 <= MAX_JSON_BYTES, "logical metadata exceeds read limit");
    let m: UnitManifest = serde_json::from_slice(&bytes)?;
    validate_manifest(&m)?;
    ensure!(m.id == id && m.revision == revision, "packed current manifest identity differs");
    // Unlike three independent view acquisitions, this cannot combine
    // header and revision observations from different physical generations.
    checked_dir(unit)?;
    ensure!(identity(unit)? == v.identity, "packed current manifest changed during read");
    Ok((m, hex::encode(Sha256::digest(&bytes)), bytes.len()))
}
pub(crate) fn stored(unit: &Path, rel: &str) -> Result<Option<StoredFile>> {
    if !is_packed(unit) {
        return Ok(None);
    }
    let v = view(unit)?;
    Ok(v.records.get(rel).map(|r| StoredFile {
        relative_path: rel.into(),
        sha256: hex::encode(r.sha),
        size: r.size,
    }))
}
pub(crate) fn record_paths(unit: &Path) -> Result<BTreeSet<String>> {
    Ok(view(unit)?.records.keys().cloned().collect())
}
pub(crate) fn revisions(unit: &Path) -> Result<Vec<u64>> {
    let v = view(unit)?;
    ensure!(v.revision() > 0, "packed unit has no committed revision");
    Ok((1..=v.revision()).collect())
}
pub(crate) fn signature(unit: &Path) -> Result<String> {
    let v = view(unit)?;
    let r = v
        .receipts
        .last()
        .ok_or_else(|| anyhow!("packed unit has no committed revision"))?;
    Ok(format!(
        "pack2:{}:{}:{}",
        v.identity,
        r.revision,
        hex::encode(r.sha)
    ))
}
pub(crate) fn initialize(unit: &Path) -> Result<()> {
    checked_dir(unit)?;
    ensure!(!is_packed(unit), "unit pack already exists");
    for (rel, magic) in [(UNIT_META_FILE, META_MAGIC), (UNIT_HEAD_FILE, HEAD_MAGIC)] {
        let mut f = create_new(&unit.join(rel))?;
        f.write_all(magic)?;
        f.sync_all()?;
    }
    sync_dir(unit)?;
    invalidate(unit);
    Ok(())
}
fn encode_records(records: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    ensure!(
        !records.is_empty() && records.len() <= MAX_PACKAGE_ENTRIES,
        "invalid packed record count"
    );
    let mut raw = vec![];
    for (path, bytes) in records {
        validate_relative(path)?;
        ensure!(
            allowed_record(path) && path.len() <= 4096 && bytes.len() as u64 <= MAX_JSON_BYTES,
            "invalid packed record"
        );
        let next = raw
            .len()
            .checked_add(42 + path.len())
            .and_then(|n| n.checked_add(bytes.len()))
            .ok_or_else(|| anyhow!("packed frame overflow"))?;
        ensure!(
            next as u64 <= MAX_FRAME,
            "packed frame exceeds expanded size bound"
        );
        raw.extend_from_slice(&(path.len() as u16).to_le_bytes());
        raw.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        raw.extend_from_slice(&digest(bytes));
        raw.extend_from_slice(path.as_bytes());
        raw.extend_from_slice(bytes);
    }
    Ok(raw)
}
/// Shared canonical frame encoding for append and unpublished initial stage.
fn encode_frame<'a>(
    raw: &'a [u8],
    record_count: u32,
    revision: u64,
    previous: [u8; 32],
) -> Result<([u8; HEADER_SIZE], std::borrow::Cow<'a, [u8]>, [u8; 32])> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(raw)?;
    let compressed = encoder.finish()?;
    let (codec, stored): (u8, std::borrow::Cow<'a, [u8]>) = if compressed.len() < raw.len() {
        (1, std::borrow::Cow::Owned(compressed))
    } else {
        (0, std::borrow::Cow::Borrowed(raw))
    };
    let mut header = [0; HEADER_SIZE];
    header[..8].copy_from_slice(FRAME_MAGIC);
    header[8..16].copy_from_slice(&revision.to_le_bytes());
    header[16..48].copy_from_slice(&previous);
    header[48..56].copy_from_slice(&(raw.len() as u64).to_le_bytes());
    header[56..64].copy_from_slice(&(stored.len() as u64).to_le_bytes());
    header[64..68].copy_from_slice(&(record_count).to_le_bytes());
    header[68] = codec;
    let mut sha = Sha256::new();
    sha.update(header);
    sha.update(stored.as_ref());
    let frame_sha: [u8; 32] = sha.finalize().into();
    Ok((header, stored, frame_sha))
}
/// New metadata-only stage: write each complete file once, never mutate an
/// existing pack. Metadata is synced before its receipt, and both before
/// the staging directory can be published by the caller.
pub(crate) fn initialize_metadata_first(
    unit: &Path,
    m: &UnitManifest,
    manifest: Vec<u8>,
) -> Result<()> {
    initialize_metadata_first_inner(unit, m, manifest, |_| Ok(()))
}
fn initialize_metadata_first_inner(
    unit: &Path,
    m: &UnitManifest,
    manifest: Vec<u8>,
    mut checkpoint: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    checked_dir(unit)?;
    ensure!(!is_packed(unit), "unit pack already exists");
    validate_manifest(m)?;
    validate_metadata_separation(m)?;
    ensure!(
        m.revision == 1
            && !m.deleted
            && m.attachments.is_empty()
            && m.notes.is_empty()
            && m.annotations.is_empty()
            && m.deltas.is_empty()
            && m.merge_branches.is_empty()
            && m.ocr_corrections.is_empty(),
        "initial packed stage requires metadata-only first revision"
    );
    ensure!(
        serde_json::from_slice::<UnitManifest>(&manifest)? == *m,
        "initial manifest bytes differ"
    );
    let header = UnitHeader {
        format: UNIT_FORMAT_MAGIC.into(),
        format_version: FORMAT_VERSION,
        id: m.id.clone(),
    };
    let mut header_raw = serde_json::to_vec_pretty(&header)?;
    header_raw.push(b'\n');
    let records = BTreeMap::from([
        ("unit.json".into(), header_raw),
        (revision_path(1), manifest),
    ]);
    let raw = encode_records(&records)?;
    let mut all = BTreeMap::new();
    parse_records(&raw, records.len() as u32, 0, 1, &mut all)?;
    let (header, stored, sha) = encode_frame(&raw, records.len() as u32, 1, ZERO)?;
    let end = 8u64
        .checked_add(HEADER_SIZE as u64 + stored.len() as u64 + 40)
        .context("pack length overflow")?;
    ensure!(
        end <= MAX_PACKAGE_BYTES,
        "unit metadata pack exceeds size limit"
    );
    let receipt = receipt_bytes(1, end, sha, ZERO);
    let mut meta = create_new(&unit.join(UNIT_META_FILE))?;
    meta.write_all(META_MAGIC)?;
    meta.write_all(&header)?;
    meta.write_all(stored.as_ref())?;
    meta.write_all(&sha)?;
    meta.write_all(FOOTER_MAGIC)?;
    meta.sync_all()?;
    checkpoint("initial_meta_synced")?;
    let mut head = create_new(&unit.join(UNIT_HEAD_FILE))?;
    head.write_all(HEAD_MAGIC)?;
    head.write_all(&receipt)?;
    head.sync_all()?;
    checkpoint("initial_head_synced")?;
    sync_dir(unit)?;
    invalidate(unit);
    Ok(())
}

pub(crate) fn append(unit: &Path, revision: u64, records: BTreeMap<String, Vec<u8>>) -> Result<()> {
    let old = view(unit)?;
    ensure!(
        revision == old.revision() + 1,
        "packed revision is not next"
    );
    let raw = encode_records(&records)?;
    let mut all = old.records.clone();
    parse_records(
        &raw,
        records.len() as u32,
        old.frames.len(),
        revision,
        &mut all,
    )?;
    let mut folded = BTreeSet::new();
    ensure!(
        all.keys().all(|p| folded.insert(p.to_lowercase())),
        "case-folded packed record collision"
    );
    let previous = old.frames.last().map_or(ZERO, |f| f.sha);
    let (header, stored, frame_sha) = encode_frame(&raw, records.len() as u32, revision, previous)?;
    let start = old.meta_end();
    let end = start
        .checked_add(HEADER_SIZE as u64 + stored.len() as u64 + 40)
        .ok_or_else(|| anyhow!("pack length overflow"))?;
    ensure!(
        end <= MAX_PACKAGE_BYTES,
        "unit metadata pack exceeds size limit"
    );
    let previous_receipt = old.receipts.last().map_or(ZERO, |r| r.sha);
    let receipt = receipt_bytes(revision, end, frame_sha, previous_receipt);
    // Discard only uncommitted tails after verifying the exact committed chain.
    // A full invalid receipt or truncated committed metadata fails in view().
    let mut mf = OpenOptions::new()
        .read(true)
        .write(true)
        .open(checked_file(unit, UNIT_META_FILE)?)?;
    let mut hf = OpenOptions::new()
        .read(true)
        .write(true)
        .open(checked_file(unit, UNIT_HEAD_FILE)?)?;
    ensure!(
        identity(unit)? == old.identity,
        "pack changed before append"
    );
    mf.set_len(start)?;
    mf.seek(SeekFrom::Start(start))?;
    mf.write_all(&header)?;
    mf.write_all(stored.as_ref())?;
    mf.write_all(&frame_sha)?;
    mf.write_all(FOOTER_MAGIC)?;
    mf.sync_all()?;
    durability_checkpoint("pack_meta_synced")?;
    hf.set_len(old.head_end())?;
    hf.seek(SeekFrom::Start(old.head_end()))?;
    hf.write_all(&receipt)?;
    hf.sync_all()?;
    durability_checkpoint("pack_head_synced")?;
    let mut receipts = old.receipts.clone();
    receipts.push(Receipt {
        revision,
        end,
        frame_sha,
        sha: hash32(&receipt[48..]),
    });
    let mut frames = old.frames.clone();
    frames.push(FrameInfo {
        offset: start,
        end,
        revision,
        sha: frame_sha,
    });
    drop(stored);
    let cached = if raw.len() <= 4 * 1024 * 1024 {
        Some((frames.len() - 1, Arc::new(raw)))
    } else {
        None
    };
    put(
        unit,
        Arc::new(View {
            identity: identity(unit)?,
            receipts,
            frames,
            records: all,
            raw_cache: Mutex::new(cached),
        }),
    );
    Ok(())
}
pub(crate) fn repair_tail(unit: &Path) -> Result<bool> {
    let v = view(unit)?;
    let mut changed = false;
    for (rel, end) in [
        (UNIT_META_FILE, v.meta_end()),
        (UNIT_HEAD_FILE, v.head_end()),
    ] {
        let f = OpenOptions::new()
            .write(true)
            .open(checked_file(unit, rel)?)?;
        if f.metadata()?.len() > end {
            f.set_len(end)?;
            f.sync_all()?;
            changed = true;
        }
    }
    if changed {
        invalidate(unit);
    }
    Ok(changed)
}
fn verified_prefix(unit: &Path, remote: &Path) -> Result<(Arc<View>, Arc<View>)> {
    let old = view(unit)?;
    let incoming = view(remote)?;
    ensure!(
        old.revision() > 0 && incoming.revision() > old.revision(),
        "packed incoming history is not newer"
    );
    ensure!(
        incoming
            .receipts
            .get(old.receipts.len() - 1)
            .is_some_and(|r| r.sha == old.receipts.last().unwrap().sha),
        "packed branch prefix differs"
    );
    for (rel, prior, next) in [
        (UNIT_META_FILE, old.meta_end(), incoming.meta_end()),
        (UNIT_HEAD_FILE, old.head_end(), incoming.head_end()),
    ] {
        ensure!(next >= prior, "packed incoming prefix shorter");
        let mut a = open_pack_file(unit, rel)?;
        let mut b = open_pack_file(remote, rel)?;
        let mut left = prior;
        let mut x = vec![0; 1024 * 1024];
        let mut y = vec![0; 1024 * 1024];
        while left > 0 {
            let n = left.min(x.len() as u64) as usize;
            a.read_exact(&mut x[..n])?;
            b.read_exact(&mut y[..n])?;
            ensure!(
                x[..n] == y[..n],
                "packed incoming physical prefix mismatch: {rel}"
            );
            left -= n as u64;
        }
    }
    ensure!(
        identity(unit)? == old.identity && identity(remote)? == incoming.identity,
        "pack changed during prefix verification"
    );
    Ok((old, incoming))
}
pub(crate) fn append_remote(unit: &Path, remote: &Path) -> Result<()> {
    let (old, incoming) = verified_prefix(unit, remote)?;
    let mut src = open_pack_file(remote, UNIT_META_FILE)?;
    src.seek(SeekFrom::Start(old.meta_end()))?;
    let mut dst = OpenOptions::new()
        .read(true)
        .write(true)
        .open(checked_file(unit, UNIT_META_FILE)?)?;
    dst.set_len(old.meta_end())?;
    dst.seek(SeekFrom::Start(old.meta_end()))?;
    ensure!(
        io::copy(
            &mut src.take(incoming.meta_end() - old.meta_end()),
            &mut dst
        )? == incoming.meta_end() - old.meta_end(),
        "packed incoming suffix truncated"
    );
    dst.sync_all()?;
    // Verify appended bytes against the already authenticated in-memory receipts
    // before any new head bytes can make them authoritative. A changed remote
    // stage or short write leaves only an unpublished local metadata suffix.
    let mut offset = old.meta_end();
    let mut previous = old.receipts.last().unwrap().frame_sha;
    for receipt in incoming.receipts.iter().skip(old.receipts.len()) {
        read_frame(&mut dst, offset, receipt, previous)?;
        offset = receipt.end;
        previous = receipt.frame_sha;
    }
    let mut hf = OpenOptions::new()
        .write(true)
        .open(checked_file(unit, UNIT_HEAD_FILE)?)?;
    hf.set_len(old.head_end())?;
    hf.seek(SeekFrom::Start(old.head_end()))?;
    let mut prior = old.receipts.last().unwrap().sha;
    for receipt in incoming.receipts.iter().skip(old.receipts.len()) {
        let bytes = receipt_bytes(receipt.revision, receipt.end, receipt.frame_sha, prior);
        ensure!(
            hash32(&bytes[48..]) == receipt.sha,
            "remote receipt changed"
        );
        hf.write_all(&bytes)?;
        prior = receipt.sha;
    }
    hf.sync_all()?;
    invalidate(unit);
    ensure!(
        view(unit)?.receipts.last().unwrap().sha == incoming.receipts.last().unwrap().sha,
        "packed appended head mismatch"
    );
    Ok(())
}

/// Generated metadata paths are staged only until the next authoritative commit.
pub(crate) fn generated_metadata_path(rel: &str) -> bool {
    if rel == "unit.json" {
        return true;
    }
    if let Some(rest) = rel.strip_prefix("notes/") {
        return !rest.contains('/') && (rest.ends_with(".md") || rest.ends_with(".json"));
    }
    rel.starts_with("annotations/")
        || rel.starts_with("ocr-corrections/")
        || rel.starts_with("revisions/")
}
pub(crate) fn staging_rel(rel: &str) -> String {
    format!(".pack-staging/{rel}")
}
pub(crate) fn metadata_refs(m: &UnitManifest) -> BTreeMap<String, StoredFile> {
    let mut refs = BTreeMap::new();
    for n in &m.notes {
        refs.insert(
            n.relative_path.clone(),
            StoredFile {
                relative_path: n.relative_path.clone(),
                sha256: n.sha256.clone(),
                size: n.size,
            },
        );
        if let Some(doc) = &n.document {
            refs.insert(doc.relative_path.clone(), doc.clone());
        }
    }
    for a in &m.annotations {
        refs.insert(
            a.relative_path.clone(),
            StoredFile {
                relative_path: a.relative_path.clone(),
                sha256: a.sha256.clone(),
                size: a.size,
            },
        );
    }
    for c in &m.ocr_corrections {
        let f = c.stored_file();
        refs.insert(f.relative_path.clone(), f);
    }
    refs
}
pub(crate) fn validate_metadata_separation(m: &UnitManifest) -> Result<()> {
    let metadata = metadata_refs(m);
    let binary = m
        .attachments
        .iter()
        .flat_map(|a| {
            std::iter::once(a.relative_path.as_str())
                .chain(a.resources.iter().map(|r| r.relative_path.as_str()))
        })
        .chain(
            m.notes
                .iter()
                .flat_map(|n| n.resources.iter().map(|r| r.relative_path.as_str())),
        )
        .chain(m.deltas.iter().map(|d| d.relative_path.as_str()))
        .chain(
            m.merge_branches
                .iter()
                .map(|b| b.archive.relative_path.as_str()),
        );
    for rel in binary {
        ensure!(
            !metadata.contains_key(rel),
            "packed metadata/binary path collision: {rel}"
        );
    }
    Ok(())
}
pub(crate) fn read_pending(unit: &Path, rel: &str) -> Result<Vec<u8>> {
    let staged = staging_rel(rel);
    let path = if unit.join(&staged).exists() {
        checked_file(unit, &staged)?
    } else {
        checked_file(unit, rel)?
    };
    ensure!(
        fs::metadata(&path)?.len() <= MAX_JSON_BYTES,
        "packed metadata record too large"
    );
    let bytes = fs::read(path)?;
    ensure!(
        bytes.len() as u64 <= MAX_JSON_BYTES,
        "packed metadata record too large"
    );
    Ok(bytes)
}
pub(crate) fn publish_revision_raw(unit: &Path, m: &UnitManifest, manifest: Vec<u8>) -> Result<()> {
    validate_metadata_separation(m)?;
    let mut records = BTreeMap::new();
    if m.revision == 1 {
        records.insert("unit.json".into(), read_pending(unit, "unit.json")?);
    }
    for (rel, expected) in metadata_refs(m) {
        if let Some(old) = stored(unit, &rel)? {
            ensure!(old == expected, "packed metadata record changed: {rel}");
            continue;
        }
        let raw = read_pending(unit, &rel)?;
        ensure!(
            raw.len() as u64 == expected.size && hex::encode(digest(&raw)) == expected.sha256,
            "packed staged metadata checksum mismatch: {rel}"
        );
        records.insert(rel, raw);
    }
    let manifest_path = revision_path(m.revision);
    records.insert(manifest_path.clone(), manifest);
    let committed = records.keys().cloned().collect::<Vec<_>>();
    append(unit, m.revision, records)?;
    // Staging files are never authoritative; after a durable commit remove only
    // the records included in that commit (other staged future revisions survive).
    for rel in committed {
        if rel == manifest_path {
            continue;
        }
        for path in [unit.join(staging_rel(&rel)), unit.join(&rel)] {
            if path.is_file() {
                let _ = fs::remove_file(&path);
            }
            let mut parent = path.parent();
            while let Some(p) = parent {
                if p == unit {
                    break;
                }
                if fs::remove_dir(p).is_err() {
                    break;
                }
                parent = p.parent();
            }
        }
    }
    sync_dir(unit)?;
    Ok(())
}
pub(crate) fn serialize_manifest(m: &UnitManifest) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(m)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() as u64 <= MAX_JSON_BYTES,
        "packed manifest exceeds JSON limit"
    );
    Ok(bytes)
}

/// Physical V2 inventory digest, distinct from the logical V1 ancestry proof.
pub fn unit_pack_inventory_digest(files: &[StoredFile]) -> Result<String> {
    ensure!(
        !files.is_empty() && files.len() <= MAX_PACKAGE_ENTRIES,
        "invalid packed inventory length"
    );
    let mut ordered = BTreeMap::new();
    let mut folded = BTreeSet::new();
    let mut total = 0u64;
    for file in files {
        validate_relative(&file.relative_path)?;
        ensure!(
            file.sha256.len() == 64
                && file.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && file.sha256 == file.sha256.to_ascii_lowercase(),
            "invalid packed inventory digest"
        );
        ensure!(
            folded.insert(file.relative_path.to_lowercase()),
            "duplicate packed inventory path"
        );
        total = total
            .checked_add(file.size)
            .ok_or_else(|| anyhow!("packed inventory size overflow"))?;
        ensure!(total <= MAX_PACKAGE_BYTES, "packed inventory size limit");
        ordered.insert(file.relative_path.clone(), file);
    }
    ensure!(
        ordered.contains_key(UNIT_META_FILE) && ordered.contains_key(UNIT_HEAD_FILE),
        "packed inventory missing commit files"
    );
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(
        &ordered.values().collect::<Vec<_>>(),
    )?)))
}
fn prefix_file(unit: &Path, rel: &str, length: u64) -> Result<StoredFile> {
    let mut f = open_pack_file(unit, rel)?;
    ensure!(
        f.metadata()?.len() >= length,
        "committed pack prefix truncated"
    );
    let mut sha = Sha256::new();
    let mut left = length;
    let mut buf = vec![0; 1024 * 1024];
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..n])?;
        sha.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(StoredFile {
        relative_path: rel.into(),
        sha256: hex::encode(sha.finalize()),
        size: length,
    })
}
pub(crate) fn physical_inventory(
    unit: &Path,
    logical: &BTreeMap<String, StoredFile>,
    _full_verify: bool,
) -> Result<BTreeMap<String, StoredFile>> {
    let v = view(unit)?;
    let mut out = BTreeMap::new();
    for (rel, f) in logical {
        if !v.records.contains_key(rel) {
            out.insert(rel.clone(), f.clone());
        }
    }
    for (rel, len) in [
        (UNIT_META_FILE, v.meta_end()),
        (UNIT_HEAD_FILE, v.head_end()),
    ] {
        out.insert(rel.into(), prefix_file(unit, rel, len)?);
    }
    ensure!(
        identity(unit)? == v.identity,
        "unit pack changed during inventory"
    );
    Ok(out)
}
pub(crate) fn copy_physical(
    source: &Path,
    dest: &Path,
    logical: &BTreeMap<String, StoredFile>,
) -> Result<()> {
    let files = physical_inventory(source, logical, true)?;
    for (rel, file) in &files {
        // Never route physical pack filenames through logical staging.
        let input = File::open(checked_file(source, rel)?)?;
        ensure!(
            store_stream_physical(dest, rel, input.take(file.size))? == *file,
            "packed source changed while copying: {rel}"
        );
    }
    ensure!(
        physical_inventory(dest, logical, true)? == files,
        "copied packed physical inventory differs"
    );
    Ok(())
}
/// Full authenticated logical metadata closure without requiring media files.
/// Used to inspect a sparse remote candidate before touching local media.
fn metadata_inventory(unit: &Path) -> Result<(UnitManifest, BTreeMap<String, StoredFile>)> {
    verify_fresh(unit)?;
    let header = read_header(unit)?;
    let mut verifier = ProjectionVerifier::default();
    let mut files = BTreeMap::from([("unit.json".into(), hash_unit_file(unit, "unit.json")?)]);
    let mut packed = BTreeSet::from(["unit.json".into()]);
    let mut latest = None;
    let mut prior_branches = BTreeMap::<String, MergeBranch>::new();
    for rev in revisions(unit)? {
        let rel = revision_path(rev);
        let m: UnitManifest = read_unit_json(unit, &rel)?;
        validate_manifest(&m)?;
        validate_metadata_separation(&m)?;
        ensure!(
            m.id == header.id && m.revision == rev,
            "packed revision identity mismatch"
        );
        collect_manifest_files(&m, &mut files)?;
        for (path, expected) in metadata_refs(&m) {
            ensure!(
                stored(unit, &path)?.as_ref() == Some(&expected),
                "packed metadata closure mismatch: {path}"
            );
            packed.insert(path);
        }
        verifier.verify(unit, &m, true)?;
        for prior in prior_branches.values() {
            ensure!(
                m.merge_branches.iter().any(|b| b == prior),
                "packed merge branch history disappeared"
            );
        }
        for branch in &m.merge_branches {
            if let Some(old) = prior_branches.get(&branch.remote_inventory_sha256) {
                ensure!(old == branch, "packed merge branch history changed");
            } else {
                ensure!(
                    branch.merge_revision == rev,
                    "packed merge branch origin mismatch"
                );
                prior_branches.insert(branch.remote_inventory_sha256.clone(), branch.clone());
            }
        }
        packed.insert(rel.clone());
        files.insert(rel.clone(), hash_unit_file(unit, &rel)?);
        latest = Some(m);
    }
    ensure!(
        record_paths(unit)? == packed,
        "unexpected or missing packed logical record"
    );
    ensure!(
        files.len() <= MAX_PACKAGE_ENTRIES,
        "packed logical closure too large"
    );
    let mut total = 0u64;
    let mut folded = BTreeSet::new();
    for (rel, f) in &files {
        ensure!(
            folded.insert(rel.to_lowercase()),
            "packed logical path collision"
        );
        total = total
            .checked_add(f.size)
            .ok_or_else(|| anyhow!("logical size overflow"))?;
        ensure!(
            total <= MAX_PACKAGE_BYTES,
            "packed logical closure too large"
        );
    }
    Ok((
        latest.ok_or_else(|| anyhow!("packed unit has no committed revision"))?,
        files,
    ))
}
/// Exact logical inventory proven by the complete packed metadata pair; binary
/// file bytes are not checked until full/sparse transport installation.
pub fn inspect_unit_pack_logical_inventory(path: &Path) -> Result<UnitDirectoryInfo> {
    let (m, files) = metadata_inventory(path)?;
    Ok(UnitDirectoryInfo {
        id: m.id,
        title: m.title,
        revision: m.revision,
        files: files.into_values().collect(),
    })
}
/// Physical transport inventory derived from the complete authenticated
/// metadata pair; binary hashes/sizes are declared by the exact logical history.
/// Binary bytes are checked when applying/recovering.
pub fn inspect_unit_pack_transport_inventory(path: &Path) -> Result<UnitDirectoryInfo> {
    let (m, logical) = metadata_inventory(path)?;
    let files = physical_inventory(path, &logical, true)?;
    ensure!(
        files[UNIT_META_FILE].size == fs::metadata(checked_file(path, UNIT_META_FILE)?)?.len()
            && files[UNIT_HEAD_FILE].size
                == fs::metadata(checked_file(path, UNIT_HEAD_FILE)?)?.len(),
        "packed transport pair contains unpublished tails"
    );
    Ok(UnitDirectoryInfo {
        id: m.id,
        title: m.title,
        revision: m.revision,
        files: files.into_values().collect(),
    })
}
pub fn inspect_unit_pack_head(path: &Path) -> Result<UnitManifest> {
    ensure!(is_packed(path), "not a V2 packed literature unit");
    Ok(metadata_inventory(path)?.0)
}
pub fn inspect_unit_pack_directory(path: &Path) -> Result<UnitDirectoryInfo> {
    ensure!(is_packed(path), "not a V2 packed literature unit");
    let (m, logical) = verify_directory(path)?;
    let files = physical_inventory(path, &logical, true)?;
    ensure!(
        files[UNIT_META_FILE].size == fs::metadata(checked_file(path, UNIT_META_FILE)?)?.len()
            && files[UNIT_HEAD_FILE].size
                == fs::metadata(checked_file(path, UNIT_HEAD_FILE)?)?.len(),
        "packed directory contains unpublished tails"
    );
    let mut actual = Vec::new();
    collect_source_files(path, path, &mut actual)?;
    ensure!(
        actual
            .into_iter()
            .map(|(rel, _)| rel)
            .collect::<BTreeSet<_>>()
            == files.keys().cloned().collect(),
        "packed directory contains undeclared files"
    );
    Ok(UnitDirectoryInfo {
        id: m.id,
        title: m.title,
        revision: m.revision,
        files: files.into_values().collect(),
    })
}
impl Library {
    pub fn is_unit_packed(&self, id: &str) -> Result<bool> {
        Ok(is_packed(&self.unit_path(id)?))
    }
    pub fn repair_unit_pack_tail(&mut self, id: &str) -> Result<bool> {
        let unit = self.unit_path(id)?;
        ensure!(is_packed(&unit), "unit not packed");
        // Valid committed state does not change; only unpublished suffix is removed.
        self.begin_mutation()?;
        let changed = repair_tail(&unit)?;
        let m = self.load(id)?;
        self.project(&m)?;
        Ok(changed)
    }
    pub fn unit_pack_inventory(&self, id: &str, full_verify: bool) -> Result<UnitDirectoryInfo> {
        let unit = self.unit_path(id)?;
        ensure!(
            is_packed(&unit),
            "unit is V1; migrate before packed transport"
        );
        let mut identities = BTreeMap::new();
        let (m, logical) =
            directory_inventory_record(&unit, full_verify, full_verify.then_some(&mut identities))?;
        let files = physical_inventory(&unit, &logical, full_verify)?;
        ensure!(
            files[UNIT_META_FILE].size == fs::metadata(checked_file(&unit, UNIT_META_FILE)?)?.len()
                && files[UNIT_HEAD_FILE].size
                    == fs::metadata(checked_file(&unit, UNIT_HEAD_FILE)?)?.len(),
            "repair unpublished packed tails before direct transport"
        );
        if full_verify {
            sparse::remember_verified(&self.root, id, &logical, &identities);
        }
        Ok(UnitDirectoryInfo {
            id: m.id,
            title: m.title,
            revision: m.revision,
            files: files.into_values().collect(),
        })
    }
    pub fn export_unit_pack_directory(&self, id: &str, dest: &Path) -> Result<()> {
        let (parent_path, destination_path) = protected_unit_export_target(&self.root, dest)?;
        let parent = parent_path.as_path();
        let dest = destination_path.as_path();
        let unit = self.unit_path(id)?;
        ensure!(is_packed(&unit), "unit is V1; migrate first");
        let (_, logical) = verify_directory(&unit)?;
        let stage = Stage {
            path: parent.join(format!(".lit-pack-{}", Uuid::new_v4())),
        };
        fs::create_dir(&stage.path)?;
        copy_physical(&unit, &stage.path, &logical)?;
        inspect_unit_pack_directory(&stage.path)?;
        sync_tree_directories(&stage.path)?;
        ensure!(!dest.exists(), "packed export destination exists");
        fs::rename(&stage.path, dest)?;
        sync_dir(parent)?;
        Ok(())
    }
    pub fn adopt_merged_unit_pack(
        &mut self,
        id: &str,
        path: &Path,
        expected_physical: &[StoredFile],
    ) -> Result<()> {
        let physical = inspect_unit_pack_directory(path)?;
        ensure!(
            physical.id == id
                && unit_pack_inventory_digest(&physical.files)?
                    == unit_pack_inventory_digest(expected_physical)?,
            "packed adoption physical inventory differs from authenticated remote"
        );
        let logical = inspect_unit_pack_logical_inventory(path)?;
        let local_path = self.unit_path(id)?;
        let local = self.unit_inventory(id, true)?;
        let remote_map = logical
            .files
            .iter()
            .map(|f| (&f.relative_path, f))
            .collect::<BTreeMap<_, _>>();
        if logical.revision >= local.revision
            && local
                .files
                .iter()
                .all(|f| remote_map.get(&f.relative_path) == Some(&f))
        {
            if is_packed(&local_path) {
                self.apply_unit_pack_changes(id, path, expected_physical)?;
            } else {
                // Verified compatible V1 history -> exact remote packed tree as
                // a copy-on-write migration, including every newer revision.
                let (_, old) = verify_directory(&local_path)?;
                let (_, new) = verify_directory(path)?;
                let parent = self.root.join("pack-migrations");
                fs::create_dir_all(&parent)?;
                checked_dir(&parent)?;
                let transaction = parent.join(Uuid::new_v4().to_string());
                fs::create_dir(&transaction)?;
                let staged = transaction.join("new");
                fs::create_dir(&staged)?;
                copy_physical(path, &staged, &new)?;
                let intent = MigrationIntent {
                    format: "LIT-PACK-MIGRATION-1".into(),
                    id: id.into(),
                    logical_sha256: logical_digest(&old)?,
                    target_logical_sha256: Some(logical_digest(&new)?),
                    target_physical_sha256: Some(unit_pack_inventory_digest(&physical.files)?),
                };
                verify_migration_tree(&staged, &intent, true)?;
                write_json_new(&transaction.join("intent.json"), &intent)?;
                sync_tree_directories(&transaction)?;
                sync_dir(&parent)?;
                self.begin_mutation()?;
                finish_migration(&self.root, &transaction, &intent)?;
                ensure!(
                    is_packed(&local_path),
                    "remote packed migration rolled back"
                );
                let head = inspect_unit_pack_head(&local_path)?;
                self.project(&head)?;
                ensure!(
                    self.unit_pack_inventory(id, true)?.files == physical.files,
                    "adopted packed transport bytes differ"
                );
            }
            return Ok(());
        }
        self.adopt_merged_unit(id, path, &logical.files)?;
        ensure!(
            self.unit_pack_inventory(id, true)?.files == physical.files,
            "adopted packed transport bytes differ"
        );
        Ok(())
    }
    pub fn recover_unit_pack_expected(&mut self, path: &Path, id: &str) -> Result<String> {
        let info = inspect_unit_pack_directory(path)?;
        ensure!(info.id == id, "packed unit identity mismatch");
        self.recover_unit_checked(path, Some(id))
    }
    /// Stage contains the complete authenticated pack/head pair and only newly
    /// needed binary resources. Existing original bytes are never copied.
    pub fn apply_unit_pack_changes(
        &mut self,
        id: &str,
        stage: &Path,
        expected_remote_inventory: &[StoredFile],
    ) -> Result<String> {
        let unit = self.unit_path(id)?;
        ensure!(
            is_packed(&unit) && is_packed(stage),
            "packed fast-forward requires V2 on both sides"
        );
        ensure!(
            !fs::canonicalize(stage)?.starts_with(fs::canonicalize(&unit)?),
            "packed stage inside live unit"
        );
        let (current, existing) = directory_inventory(&unit, false)?;
        let (latest, remote) = metadata_inventory(stage)?;
        ensure!(
            current.id == id && latest.id == id && latest.revision >= current.revision,
            "packed remote identity/revision mismatch"
        );
        ensure!(
            existing.iter().all(|(p, f)| remote.get(p) == Some(f)),
            "packed remote logical history diverged"
        );
        let physical = physical_inventory(stage, &remote, true)?;
        let mut expected = BTreeMap::new();
        for f in expected_remote_inventory {
            validate_relative(&f.relative_path)?;
            ensure!(
                expected
                    .insert(f.relative_path.clone(), f.clone())
                    .is_none(),
                "duplicate remote physical path"
            );
        }
        ensure!(
            physical == expected,
            "packed remote physical inventory differs"
        );
        let mut actual = Vec::new();
        collect_source_files(stage, stage, &mut actual)?;
        let mut seen = BTreeSet::new();
        for (rel, path) in actual {
            let f = expected
                .get(&rel)
                .ok_or_else(|| anyhow!("unexpected staged packed file {rel}"))?;
            ensure!(
                hash_file(&path, &rel)? == *f,
                "staged packed file hash mismatch: {rel}"
            );
            seen.insert(rel);
        }
        ensure!(
            seen.contains(UNIT_META_FILE) && seen.contains(UNIT_HEAD_FILE),
            "missing packed commit files"
        );
        let local_physical = physical_inventory(&unit, &existing, false)?;
        // Exact logical files/prefix and receipts verified; rehash unchanged binary
        // only if its local verification identity is missing or changed.
        let receipt = sparse::verify_existing(&self.root, id, &unit, &existing)?;
        for (rel, f) in &expected {
            if rel == UNIT_META_FILE || rel == UNIT_HEAD_FILE {
                continue;
            }
            if let Some(old) = local_physical.get(rel) {
                ensure!(old == f, "packed immutable binary path differs");
            } else {
                ensure!(seen.contains(rel), "missing new packed binary {rel}");
            }
        }
        if latest.revision == current.revision {
            ensure!(
                remote == existing && expected == local_physical,
                "same-revision packed physical history differs"
            );
            return Ok(id.into());
        }
        verified_prefix(&unit, stage)?;
        // Verify newly introduced branch archives against the candidate's
        // virtual exact manifest history before publishing a receipt.
        for rev in (current.revision + 1)..=latest.revision {
            let m: UnitManifest = read_unit_json(stage, &revision_path(rev))?;
            for branch in m.merge_branches.iter().filter(|b| b.merge_revision == rev) {
                semantic_merge::verify_branch_record(stage, id, branch)?;
            }
        }
        self.begin_mutation()?;
        for (rel, file) in &expected {
            if rel == UNIT_META_FILE || rel == UNIT_HEAD_FILE || local_physical.contains_key(rel) {
                continue;
            }
            if unit.join(rel).exists() {
                ensure!(
                    hash_file(&checked_file(&unit, rel)?, rel)? == *file,
                    "uncommitted packed binary collision"
                );
            } else {
                ensure!(
                    store_stream_physical(&unit, rel, File::open(checked_file(stage, rel)?)?)?
                        == *file,
                    "packed binary copy mismatch"
                );
            }
        }
        receipt.recheck(&unit)?;
        append_remote(&unit, stage)?;
        ensure!(
            physical_inventory(&unit, &remote, false)? == expected,
            "published packed physical inventory differs"
        );
        self.project(&latest)?;
        Ok(id.into())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MigrationIntent {
    format: String,
    id: String,
    logical_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_logical_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_physical_sha256: Option<String>,
}
fn logical_digest(files: &BTreeMap<String, StoredFile>) -> Result<String> {
    unit_inventory_digest(&files.values().cloned().collect::<Vec<_>>())
}
fn verify_migration_tree(path: &Path, intent: &MigrationIntent, packed: bool) -> Result<()> {
    ensure!(
        is_packed(path) == packed,
        "migration storage format differs"
    );
    let (m, files) = verify_directory(path)?;
    ensure!(
        m.id == intent.id
            && logical_digest(&files)?
                == if packed {
                    intent
                        .target_logical_sha256
                        .as_deref()
                        .unwrap_or(&intent.logical_sha256)
                } else {
                    &intent.logical_sha256
                },
        "migration logical history differs"
    );
    if packed {
        if let Some(expected) = &intent.target_physical_sha256 {
            let physical = inspect_unit_pack_directory(path)?;
            ensure!(
                unit_pack_inventory_digest(&physical.files)? == *expected,
                "migration physical history differs"
            );
        }
    }
    Ok(())
}
fn build_packed_from_legacy(
    source: &Path,
    dest: &Path,
    logical: &BTreeMap<String, StoredFile>,
) -> Result<()> {
    initialize(dest)?;
    let mut seen = BTreeSet::new();
    for rev in super::revisions(source)? {
        let rel = revision_path(rev);
        let bytes = read_unit_bytes(source, &rel, MAX_JSON_BYTES)?;
        let m: UnitManifest = serde_json::from_slice(&bytes)?;
        validate_manifest(&m)?;
        let mut records = BTreeMap::new();
        if rev == 1 {
            records.insert(
                "unit.json".into(),
                read_unit_bytes(source, "unit.json", MAX_JSON_BYTES)?,
            );
            seen.insert("unit.json".into());
        }
        for (path, f) in metadata_refs(&m) {
            if seen.insert(path.clone()) {
                let raw = read_unit_bytes(source, &path, MAX_JSON_BYTES)?;
                ensure!(
                    raw.len() as u64 == f.size && hex::encode(digest(&raw)) == f.sha256,
                    "migration metadata differs"
                );
                records.insert(path, raw);
            }
        }
        seen.insert(rel.clone());
        records.insert(rel, bytes);
        append(dest, rev, records)?;
    }
    for (rel, file) in logical {
        if seen.contains(rel) {
            continue;
        }
        ensure!(
            store_stream_physical(dest, rel, File::open(checked_file(source, rel)?)?)? == *file,
            "migration binary copy mismatch"
        );
    }
    ensure!(
        verify_directory(dest)?.1 == *logical,
        "migration changed exact logical inventory"
    );
    sync_tree_directories(dest)?;
    Ok(())
}
fn preserve_failed(root: &Path, transaction: &Path) -> Result<()> {
    let parent = root.join("recovery").join("failed-pack-migrations");
    fs::create_dir_all(&parent)?;
    checked_dir(&parent)?;
    let dest = parent.join(
        transaction
            .file_name()
            .ok_or_else(|| anyhow!("migration transaction name"))?,
    );
    ensure!(!dest.exists(), "migration evidence destination exists");
    fs::rename(transaction, &dest)?;
    sync_dir(&parent)?;
    sync_dir(&root.join("pack-migrations"))?;
    Ok(())
}
fn finish_migration(root: &Path, transaction: &Path, intent: &MigrationIntent) -> Result<()> {
    validate_id(&intent.id)?;
    ensure!(
        intent.format == "LIT-PACK-MIGRATION-1",
        "unsupported packed migration intent"
    );
    let active = root.join("units").join(&intent.id);
    let old = transaction.join("old");
    let new = transaction.join("new");
    if active.exists() && is_packed(&active) {
        verify_migration_tree(&active, intent, true)?;
    } else if active.exists() {
        verify_migration_tree(&active, intent, false)?;
        ensure!(!old.exists(), "migration old and active both exist");
        if verify_migration_tree(&new, intent, true).is_err() {
            preserve_failed(root, transaction)?;
            return Ok(());
        }
        fs::rename(&active, &old)?;
        sync_dir(&root.join("units"))?;
        sync_dir(transaction)?;
        fs::rename(&new, &active)?;
        sync_dir(&root.join("units"))?;
        sync_dir(transaction)?;
        invalidate(&active);
    } else {
        verify_migration_tree(&old, intent, false)?;
        if verify_migration_tree(&new, intent, true).is_ok() {
            fs::rename(&new, &active)?;
            sync_dir(&root.join("units"))?;
            sync_dir(transaction)?;
            invalidate(&active);
        } else {
            fs::rename(&old, &active)?;
            sync_dir(&root.join("units"))?;
            sync_dir(transaction)?;
            preserve_failed(root, transaction)?;
            return Ok(());
        }
    }
    verify_migration_tree(&active, intent, true)?;
    if old.exists() {
        verify_migration_tree(&old, intent, false)?;
        let parent = root.join("recovery").join("packed-v1");
        fs::create_dir_all(&parent)?;
        checked_dir(&parent)?;
        let dest = parent.join(format!(
            "{}-{}",
            intent.id,
            transaction.file_name().unwrap().to_string_lossy()
        ));
        ensure!(
            !dest.exists(),
            "legacy migration recovery destination exists"
        );
        fs::rename(&old, &dest)?;
        sync_dir(&parent)?;
        sync_dir(transaction)?;
    }
    // Only our own finalized transaction marker is removed. A leftover staged
    // candidate is preserved for inspection, never silently deleted.
    if new.exists() {
        preserve_failed(root, transaction)?;
    } else {
        fs::remove_file(transaction.join("intent.json"))?;
        fs::remove_dir(transaction)?;
        sync_dir(&root.join("pack-migrations"))?;
    }
    Ok(())
}
pub(crate) fn recover_migrations(root: &Path) -> Result<Vec<String>> {
    let parent = root.join("pack-migrations");
    if !parent.exists() {
        return Ok(vec![]);
    }
    checked_dir(&parent)?;
    let mut recovered = Vec::new();
    for entry in fs::read_dir(&parent)? {
        let entry = entry?;
        ensure!(
            entry.file_type()?.is_dir() && !entry.file_type()?.is_symlink(),
            "invalid migration transaction directory"
        );
        let transaction = entry.path();
        if !transaction.join("intent.json").exists() {
            continue;
        } // unpublished staging
        let intent: MigrationIntent = read_json(&checked_file(&transaction, "intent.json")?)?;
        finish_migration(root, &transaction, &intent)?;
        recovered.push(intent.id);
    }
    Ok(recovered)
}
impl Library {
    /// Explicit copy-on-write V1 -> V2 migration. Every exact logical byte/hash
    /// remains the same, old source directory retained under recovery/packed-v1.
    pub fn migrate_unit_to_pack(&mut self, id: &str) -> Result<()> {
        let source = self.unit_path(id)?;
        if is_packed(&source) {
            self.verify_unit(id)?;
            return Ok(());
        }
        let (m, logical) = verify_directory(&source)?;
        ensure!(m.id == id, "migration unit identity mismatch");
        let parent = self.root.join("pack-migrations");
        fs::create_dir_all(&parent)?;
        checked_dir(&parent)?;
        let transaction = parent.join(Uuid::new_v4().to_string());
        fs::create_dir(&transaction)?;
        let new = transaction.join("new");
        fs::create_dir(&new)?;
        let mut intent = MigrationIntent {
            format: "LIT-PACK-MIGRATION-1".into(),
            id: id.into(),
            logical_sha256: logical_digest(&logical)?,
            target_logical_sha256: None,
            target_physical_sha256: None,
        };
        build_packed_from_legacy(&source, &new, &logical)?;
        intent.target_physical_sha256 = Some(unit_pack_inventory_digest(
            &inspect_unit_pack_directory(&new)?.files,
        )?);
        verify_migration_tree(&new, &intent, true)?;
        write_json_new(&transaction.join("intent.json"), &intent)?;
        sync_dir(&transaction)?;
        sync_dir(&parent)?;
        self.begin_mutation()?;
        finish_migration(&self.root, &transaction, &intent)?;
        ensure!(
            is_packed(&source),
            "packed migration rolled back; prior V1 tree retained"
        );
        self.project(&m)?;
        self.verify_unit(id)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_manifest_single_view_exact_and_identity_work() -> Result<()> {
        // The production cache is process-wide and bounded; parallel tests
        // can legitimately evict this warmed entry between identity counts.
        // Measure the exact intended warmed path in a single-test child,
        // without changing the cache or relaxing either assertion.
        const CHILD: &str = "LIT_TEST_PACK_WARM_IDENTITY_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "unit_pack::tests::current_manifest_single_view_exact_and_identity_work", "--nocapture"])
                .env(CHILD, "1").output()?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            ensure!(output.status.success() && stdout.contains("1 passed")
                && stdout.contains("old=3, new=2"),
                "isolated warmed identity test failed: {stdout} {stderr}");
            println!("{stdout}");
            return Ok(());
        }
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path())?;
        let id = lib.create("packed current head")?;
        lib.add_note(&id, "revision two exact witness")?;
        let unit = lib.unit_path(&id)?;
        let old = || -> Result<(UnitManifest,String,usize)> {
            ensure!(read_header(&unit)?.id == id, "header mismatch");
            let rev = *super::super::revisions(&unit)?.last().context("missing head")?;
            let bytes = read_unit_bytes(&unit, &revision_path(rev), MAX_JSON_BYTES)?;
            let m: UnitManifest = serde_json::from_slice(&bytes)?;
            validate_manifest(&m)?;
            ensure!(m.id == id && m.revision == rev, "identity mismatch");
            Ok((m, hex::encode(Sha256::digest(&bytes)), bytes.len()))
        };
        // Warm the same verified view. No timing claim: count actual calls
        // to identity(), which individually examine both authoritative files.
        let exact = old()?;
        IDENTITY_CALLS.with(|n| n.set(0));
        assert_eq!(old()?, exact);
        let before = IDENTITY_CALLS.with(|n| n.get());
        IDENTITY_CALLS.with(|n| n.set(0));
        assert_eq!(current_manifest(&unit, &id)?, exact);
        let after = IDENTITY_CALLS.with(|n| n.get());
        assert_eq!((before, after), (3,2));
        println!("packed current authority, warmed identity calls: old={before}, new={after}");
        let other = lib.create("other unit")?;
        assert!(current_manifest(&unit, &other).is_err());
        // Warmed cache cannot authorize a corrupt changed pack.
        let path = unit.join(UNIT_META_FILE);
        let original = fs::read(&path)?;
        let mut corrupt = original.clone();
        let last = corrupt.len()-1;
        corrupt[last] ^= 1;
        fs::write(&path, corrupt)?;
        assert!(current_manifest(&unit, &id).is_err());
        fs::write(&path, original)?;
        assert_eq!(current_manifest(&unit, &id)?, exact);
        // A valid later revision is returned, never an old view.
        lib.add_note(&id, "revision three")?;
        let later = current_manifest(&unit, &id)?;
        assert_eq!(later, old()?);
        assert_eq!(later.0.revision, 3);
        Ok(())
    }

    #[test]
    fn bounded_verified_snapshot_survives_concurrent_global_eviction() -> Result<()> {
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path())?;
        let id = lib.create("request-local source")?;
        lib.add_note(&id, "immutable note authority")?;
        let unit = lib.unit_path(&id)?;
        let mut others = Vec::new();
        for n in 0..MAX_PACK_CACHE + 2 {
            let other = lib.create(&format!("concurrent cache peer {n}"))?;
            others.push(lib.unit_path(&other)?);
        }
        let mut budget = PackReadBudget {
            bytes: 8 * 1024 * 1024,
            frames: 128,
        };
        let snapshot = verify_fresh_bounded(&unit, &mut budget)?;
        let rev = snapshot.revision()?;
        let header = snapshot.read("unit.json", &mut budget)?;
        // Other concurrent readers can invalidate/evict every global cache
        // slot; the exact operation-owned snapshot must remain unaffected.
        std::thread::scope(|scope| -> Result<()> {
            let t = scope.spawn(|| -> Result<()> {
                for path in &others {
                    verify_fresh(path)?;
                }
                invalidate(&unit);
                Ok(())
            });
            t.join()
                .map_err(|_| anyhow!("cache eviction worker panicked"))??;
            assert_eq!(snapshot.revision()?, rev);
            assert_eq!(snapshot.read("unit.json", &mut budget)?, header);
            let bytes = snapshot.read(&revision_path(rev), &mut budget)?;
            let manifest: UnitManifest = serde_json::from_slice(&bytes)?;
            assert_eq!(manifest.id, id);
            assert_eq!(manifest.revision, rev);
            assert_eq!(manifest.notes[0].text, "immutable note authority");
            Ok(())
        })?;
        lib.verify_unit(&id)?;
        Ok(())
    }

    #[test]
    fn migration_crash_after_old_rename_finishes_or_rolls_back_verified_source() -> Result<()> {
        for corrupt in [false, true] {
            let t = tempfile::tempdir()?;
            let mut src = Library::open(t.path().join("src"))?;
            let id = src.create("Legacy recovery fixture")?;
            src.add_note(&id, "recoverable history")?;
            let logical = t.path().join("logical");
            src.export_unit_directory(&id, &logical)?;
            let root = t.path().join("legacy");
            let mut lib = Library::open(&root)?;
            lib.recover_unit(&logical)?;
            let live = lib.unit_path(&id)?;
            let (_, files) = verify_directory(&live)?;
            let parent = root.join("pack-migrations");
            fs::create_dir(&parent)?;
            let transaction = parent.join(Uuid::new_v4().to_string());
            fs::create_dir(&transaction)?;
            let new = transaction.join("new");
            fs::create_dir(&new)?;
            build_packed_from_legacy(&live, &new, &files)?;
            let intent = MigrationIntent {
                format: "LIT-PACK-MIGRATION-1".into(),
                id: id.clone(),
                logical_sha256: logical_digest(&files)?,
                target_logical_sha256: None,
                target_physical_sha256: None,
            };
            write_json_new(&transaction.join("intent.json"), &intent)?;
            sync_tree_directories(&transaction)?;
            lib.begin_mutation()?;
            fs::rename(&live, transaction.join("old"))?;
            sync_dir(&root.join("units"))?;
            sync_dir(&transaction)?;
            if corrupt {
                fs::write(new.join(UNIT_META_FILE), b"truncated staged pack")?;
            }
            drop(lib);
            let lib = Library::open(&root)?;
            assert_eq!(lib.is_unit_packed(&id)?, !corrupt);
            assert_eq!(
                lib.unit_inventory(&id, true)?.files,
                files.into_values().collect::<Vec<_>>()
            );
            assert_eq!(lib.search("recoverable history")?[0].id, id);
            let evidence = if corrupt {
                "failed-pack-migrations"
            } else {
                "packed-v1"
            };
            assert_eq!(
                fs::read_dir(root.join("recovery").join(evidence))?.count(),
                1
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod first_stage_fault_tests {
    use super::*;
    #[test]
    fn incomplete_initial_frame_stage_cannot_be_recovered_as_unit() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("reference")?;
        let m = lib.load(&id)?;
        let raw = serialize_manifest(&m)?;
        let stage = td.path().join("torn");
        fs::create_dir(&stage)?;
        assert!(
            initialize_metadata_first_inner(&stage, &m, raw.clone(), |p| {
                if p == "initial_meta_synced" {
                    bail!("fault before receipt")
                }
                Ok(())
            })
            .is_err()
        );
        assert!(inspect_unit_pack_head(&stage).is_err());
        assert!(initialize_metadata_first(&stage, &m, raw.clone()).is_err());
        let complete = td.path().join("complete");
        fs::create_dir(&complete)?;
        initialize_metadata_first(&complete, &m, raw)?;
        assert_eq!(inspect_unit_pack_head(&complete)?, m);
        let head = complete.join(UNIT_HEAD_FILE);
        OpenOptions::new()
            .write(true)
            .open(&head)?
            .set_len(8 + (RECEIPT_SIZE as u64) - 1)?;
        assert!(inspect_unit_pack_head(&complete).is_err());
        Ok(())
    }
}
