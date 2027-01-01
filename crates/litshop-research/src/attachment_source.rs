//! Local attachment evidence for the explicitly approved native research host.
//! No MCP, HTTP, index text cache, arbitrary caller path, active HTML, media
//! transcription or OCR process invocation. Attachment bytes and correction
//! resources are verified by Core at an exact live revision; parsing occurs
//! from those bytes (or a private sealed copy for path-based native readers).
use anyhow::{bail, ensure, Context, Result};
use litshop_core::{AgentPdfOriginalStage, Attachment, LibraryReader, UnitManifest, MAX_AGENT_PDF_ORIGINAL};
use litshop_pdf::{PdfEngine, PdfIndexPageReceiptKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAX_EXCERPT: u32 = 65_536;
const MAX_NATIVE_SEGMENT: usize = 16 * 1024 * 1024;
const LEGACY_ORIGINAL_PDF_CAP:u64=64*1024*1024;
const fn pdf_original_cap(private_stage_available:bool)->u64{
    if private_stage_available{MAX_AGENT_PDF_ORIGINAL}else{LEGACY_ORIGINAL_PDF_CAP}
}
const MAX_CAPTION_PARSE: usize = 16 * 1024 * 1024;
const MAX_CAPTION_CUES: u32 = 20_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentAttachmentIdentity {
    pub unit_id: String,
    pub revision: u64,
    pub attachment_id: String,
    pub version: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentAttachmentSelection {
    pub identity: AgentAttachmentIdentity,
    /// One-based native PDF page, HTML layout block, EPUB spine chapter,
    /// or supplied subtitle cue. Omitted for raw UTF-8 plaintext.
    pub segment: Option<u64>,
    pub offset: u64,
    /// Maximum response text bytes. The end may move back to a UTF-8
    /// boundary; the offset never moves. Actual range is in the snapshot.
    pub length: u32,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentAttachmentKind {
    PlainText,
    HtmlSemantic,
    Epub,
    Pdf,
    SubtitleVtt,
    SubtitleSrt,
    Unsupported,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentAttachmentAvailability {
    /// Source identity and its structural inventory were established;
    /// this is not a claim that every segment has extractable text.
    InventoryVerified,
    UnsupportedKind,
    UnsupportedEncoding,
    ParserUnavailableOrMalformed,
    ParseBudgetExceeded,
    PdfRuntimeUnavailable,
    PdfNotExtractable,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentAttachmentInfo {
    pub identity: AgentAttachmentIdentity,
    pub manifest_fingerprint: String,
    pub source_bytes: u64,
    pub media_type: String,
    pub kind: AgentAttachmentKind,
    pub availability: AgentAttachmentAvailability,
    /// The exact full original was verified against its manifest. This
    /// does not authenticate a paper's claims or extracted text fidelity.
    pub verified_original: bool,
    /// Inventory count, not whole-document text coverage.
    pub total_segments: Option<u64>,
    pub plain_text_bytes: Option<u64>,
    pub extractor: Option<String>,
    pub scope_note: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentAttachmentLocation {
    PlainText,
    HtmlBlock { block: u64, fragment: Option<String>, heading_level: Option<u8> },
    EpubChapter { chapter: u64 },
    SuppliedSubtitleCue { cue: u64, start_ms: u64, end_ms: u64 },
    PdfPage { page: u64, correction_revision: Option<u64>, correction_sha256: Option<String> },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentAttachmentEvidenceKind {
    OriginalUtf8,
    NativeHtmlSemanticText,
    NativeEpubChapterText,
    SuppliedCaptionText,
    NativePdfText,
    AuthoritativeOcrCorrection,
    VerifiedEmptyPdfPage,
    /// A native parse yielded no reliable text. No inferred blank page,
    /// transcription, or text is released; human/OCR processing is needed.
    PdfNeedsOcr,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentAttachmentSnapshot {
    pub selection: AgentAttachmentSelection,
    pub manifest_fingerprint: String,
    pub source_bytes: u64,
    pub total_segments: Option<u64>,
    pub location: AgentAttachmentLocation,
    pub evidence_kind: AgentAttachmentEvidenceKind,
    pub extractor: String,
    /// Byte coordinates within the locally derived segment, *not* original
    /// PDF/HTML/EPUB byte offsets. Plaintext is the original byte coordinate.
    pub segment_bytes: u64,
    pub returned_offset: u64,
    pub returned_length: u32,
    pub next_offset: Option<u64>,
    pub text_sha256: String,
    pub text: String,
    pub verified_original: bool,
    /// True only for the selected segment's text (not the whole attachment),
    /// false for a pending OCR page.
    pub selected_text_available: bool,
    pub scope_note: String,
}

type Correction = Option<(String, u64, String)>;
struct Original {
    manifest: UnitManifest,
    fingerprint: String,
    bytes: Vec<u8>,
    correction: Correction,
    pdf:Option<AgentPdfOriginalStage>,
}
fn hash(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

impl Original {
    fn attachment(&self, id: &AgentAttachmentIdentity) -> Result<&Attachment> {
        self.manifest.attachments.iter().find(|a| a.id == id.attachment_id).context("attachment missing")
    }
}
fn read_original(
    reader: &LibraryReader, id: &AgentAttachmentIdentity, correction_page: Option<u32>,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>, current:&dyn Fn()->bool,
) -> Result<Original> {
    if cfg!(unix)&&attachment_kind_exact(reader,id,approved,keys)?==AgentAttachmentKind::Pdf{
        let staged=reader.stage_agent_pdf_original_exact(&id.unit_id,id.revision,&id.attachment_id,id.version,&id.sha256,correction_page,approved,keys,current)?;
        return Ok(Original{manifest:staged.proof.manifest.clone(),fingerprint:staged.proof.fingerprint.clone(),bytes:Vec::new(),correction:staged.proof.correction.clone(),pdf:Some(staged)});
    }
    let (manifest, fingerprint, bytes, correction) = reader.capture_agent_attachment_original_exact(
        &id.unit_id, id.revision, &id.attachment_id, id.version, &id.sha256, correction_page, approved, keys,
    )?;
    Ok(Original { manifest, fingerprint, bytes, correction,pdf:None })
}
fn verify_late(
    reader: &LibraryReader, id: &AgentAttachmentIdentity, before: &Original, correction_page: Option<u32>,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>,current:&dyn Fn()->bool,
) -> Result<()> {
    // A PDF has exactly one staged copy in this capture. Recheck the original
    // with a streaming hash, not a duplicate staged file or original Vec.
    if let Some(staged)=&before.pdf{
        let proof=reader.verify_agent_pdf_original_exact(&id.unit_id,id.revision,&id.attachment_id,id.version,&id.sha256,correction_page,approved,keys,current)?;
        ensure!(proof==staged.proof,"native PDF evidence changed before release");
        return Ok(());
    }
    let now = read_original(reader, id, correction_page, approved, keys,current)?;
    ensure!(now.manifest == before.manifest && now.fingerprint == before.fingerprint
        && now.bytes == before.bytes && now.correction == before.correction,
        "native attachment evidence changed before release");
    Ok(())
}
fn kind(a: &Attachment) -> AgentAttachmentKind {
    let mime = a.media_type.to_ascii_lowercase();
    let name = a.file_name.to_ascii_lowercase();
    let unknown = mime == "application/octet-stream";
    match mime.as_str() {
        "application/pdf" => AgentAttachmentKind::Pdf,
        "text/html" | "application/xhtml+xml" => AgentAttachmentKind::HtmlSemantic,
        "application/epub+zip" => AgentAttachmentKind::Epub,
        "text/vtt" => AgentAttachmentKind::SubtitleVtt,
        "application/x-subrip" | "application/srt" | "text/srt" => AgentAttachmentKind::SubtitleSrt,
        _ if (unknown || mime == "text/plain") && name.ends_with(".vtt") => AgentAttachmentKind::SubtitleVtt,
        _ if (unknown || mime == "text/plain") && name.ends_with(".srt") => AgentAttachmentKind::SubtitleSrt,
        _ if unknown && name.ends_with(".epub") => AgentAttachmentKind::Epub,
        _ if unknown && name.ends_with(".pdf") => AgentAttachmentKind::Pdf,
        "text/plain" | "text/markdown" | "text/x-markdown" | "text/csv" | "text/tab-separated-values" => AgentAttachmentKind::PlainText,
        _ => AgentAttachmentKind::Unsupported,
    }
}
fn note(kind: AgentAttachmentKind) -> &'static str {
    match kind {
        AgentAttachmentKind::PlainText => "Exact original UTF-8 bytes; no encoding guessing.",
        AgentAttachmentKind::HtmlSemantic => "Native semantic layout text only; no scripts, CSS execution, linked resources, or network.",
        AgentAttachmentKind::Epub => "Locally parsed EPUB spine chapter text; not a PDF page or whole-book coverage.",
        AgentAttachmentKind::Pdf => "Fresh PDF page extraction or verified human OCR correction; reading order may differ from visual order. No automatic OCR.",
        AgentAttachmentKind::SubtitleVtt | AgentAttachmentKind::SubtitleSrt => "Supplied caption file cue and its own timestamps; not a media transcript or inferred media synchronization.",
        AgentAttachmentKind::Unsupported => "No native text parser for this attachment type.",
    }
}
struct PrivateCopy {
    _dir: tempfile::TempDir,
    path: PathBuf,
}
impl PrivateCopy {
    fn new(bytes: &[u8]) -> Result<Self> {
        let dir = tempfile::tempdir().context("private attachment parse staging unavailable")?;
        let path = dir.path().join("source");
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        let mut f = options.open(&path)?;
        f.write_all(bytes)?;
        f.flush()?;
        drop(f);
        Ok(Self { _dir: dir, path })
    }
    fn check(&self, id: &AgentAttachmentIdentity, size: u64) -> Result<()> {
        let mut f = File::open(&self.path)?;
        ensure!(f.metadata()?.is_file() && f.metadata()?.len() == size, "private source copy changed");
        let mut h = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut left = size;
        while left > 0 {
            let n = usize::try_from(left.min(buf.len() as u64))?;
            f.read_exact(&mut buf[..n])?; h.update(&buf[..n]); left -= n as u64;
        }
        ensure!(f.read(&mut buf[..1])? == 0 && format!("{:x}", h.finalize()) == id.sha256,
            "private source copy checksum differs");
        Ok(())
    }
}
// On platforms without proven owner-private staged ACLs, retain the
// previous bounded small-PDF reader; never expand its 64MiB source limit.
enum PdfParseCopy<'a>{Verified(&'a AgentPdfOriginalStage),Legacy(PrivateCopy)}
impl<'a> PdfParseCopy<'a>{
    fn new(original:&'a Original)->Result<Self>{
        if let Some(stage)=&original.pdf {return Ok(Self::Verified(stage));}
        ensure!(original.bytes.len() as u64<=LEGACY_ORIGINAL_PDF_CAP,"portable PDF source exceeds legacy cap");
        Ok(Self::Legacy(PrivateCopy::new(&original.bytes)?))
    }
    fn path(&self)->&Path{match self{Self::Verified(stage)=>stage.path(),Self::Legacy(copy)=>&copy.path}}
    fn check(&self,id:&AgentAttachmentIdentity,size:u64,current:&dyn Fn()->bool)->Result<()>{
        ensure!(current(),"PDF selection authority revoked");
        match self{Self::Verified(stage)=>stage.check(current)?,Self::Legacy(copy)=>copy.check(id,size)?,}
        ensure!(current(),"PDF selection authority revoked");Ok(())
    }
}
fn html_layout(before: &Original, a: &Attachment) -> Result<litshop_publication::PublicationLayout> {
    let base = Path::new(&a.relative_path).file_name().and_then(|n| n.to_str()).context("HTML source name invalid")?;
    litshop_publication::parse_html_layout(&before.bytes, base)
}
fn caption_parse(copy: &PrivateCopy, typ: AgentAttachmentKind, size: u64) -> Result<litshop_publication::CaptionIndexExtraction> {
    let format = if typ == AgentAttachmentKind::SubtitleVtt { litshop_publication::CaptionFormat::WebVtt } else { litshop_publication::CaptionFormat::Srt };
    litshop_publication::extract_caption_index(&copy.path, format, None, MAX_CAPTION_PARSE, size, MAX_CAPTION_CUES)
}
fn caption_available(p: &litshop_publication::CaptionIndexExtraction) -> AgentAttachmentAvailability {
    if p.complete && p.status == litshop_publication::DerivedParseStatus::Complete && p.total_cues.is_some() {
        AgentAttachmentAvailability::InventoryVerified
    } else if p.status == litshop_publication::DerivedParseStatus::BudgetExceeded {
        AgentAttachmentAvailability::ParseBudgetExceeded
    } else {
        AgentAttachmentAvailability::ParserUnavailableOrMalformed
    }
}
fn pdf_reader() -> Result<PdfEngine> {
    // Existing native engine binds only to explicitly configured/trusted
    // local runtime or executable-adjacent PDFium. Durable proof refuses an
    // anonymous system-loader runtime whose digest cannot be established.
    let engine = PdfEngine::bind_with_cache_bytes(None, 0).map_err(|_| anyhow::anyhow!("pinned PDFium runtime unavailable"))?;
    engine.index_runtime_identity().map_err(|_| anyhow::anyhow!("pinned PDFium identity unavailable"))?;
    Ok(engine)
}
fn make_info(before: &Original, id: &AgentAttachmentIdentity,current:&dyn Fn()->bool) -> Result<AgentAttachmentInfo> {
    let a = before.attachment(id)?;
    ensure!(!a.media_type.is_empty() && a.media_type.len() <= 128 && !a.media_type.chars().any(char::is_control), "invalid media type");
    let typ = kind(a);
    let mut info = AgentAttachmentInfo {
        identity: id.clone(), manifest_fingerprint: before.fingerprint.clone(), source_bytes: a.size,
        media_type: a.media_type.clone(), kind: typ, availability: AgentAttachmentAvailability::InventoryVerified,
        verified_original: true, total_segments: None, plain_text_bytes: None, extractor: None, scope_note: note(typ).into(),
    };
    match typ {
        AgentAttachmentKind::PlainText => {
            if std::str::from_utf8(&before.bytes).is_ok() {
                info.plain_text_bytes = Some(a.size); info.extractor = Some("original-utf8".into());
            } else { info.availability = AgentAttachmentAvailability::UnsupportedEncoding; }
        },
        AgentAttachmentKind::HtmlSemantic => match html_layout(before, a) {
            Ok(layout) => {
                info.total_segments = Some(layout.blocks.len() as u64);
                info.extractor = Some(litshop_publication::HTML_INDEX_SCOPE.into());
            },
            Err(_) => info.availability = AgentAttachmentAvailability::ParserUnavailableOrMalformed,
        },
        AgentAttachmentKind::Epub => {
            let copy = PrivateCopy::new(&before.bytes)?;
            let parsed = litshop_publication::EpubReader::open(&copy.path);
            // Reader's file handle is dropped before verifying staged bytes.
            match parsed {
                Ok(book) => { info.total_segments = Some(book.chapter_count() as u64); info.extractor = Some("native-epub-spine-text-v1".into()); },
                Err(_) => info.availability = AgentAttachmentAvailability::ParserUnavailableOrMalformed,
            }
            copy.check(id, a.size)?;
        },
        AgentAttachmentKind::SubtitleVtt | AgentAttachmentKind::SubtitleSrt => {
            let copy = PrivateCopy::new(&before.bytes)?;
            match caption_parse(&copy, typ, a.size) {
                Ok(parsed) => {
                    info.availability = caption_available(&parsed);
                    if info.availability == AgentAttachmentAvailability::InventoryVerified {
                        info.total_segments = parsed.total_cues.map(u64::from); info.extractor = Some("native-supplied-caption-cue-v1".into());
                    }
                },
                Err(_) => info.availability = AgentAttachmentAvailability::ParserUnavailableOrMalformed,
            }
            copy.check(id, a.size)?;
        },
        AgentAttachmentKind::Pdf => {
            let engine = match pdf_reader() {
                Ok(e) => e,
                Err(_) => { info.availability = AgentAttachmentAvailability::PdfRuntimeUnavailable; return Ok(info); },
            };
            let copy=PdfParseCopy::new(before)?;
            match engine.inspect_index_source(copy.path(), &id.sha256, a.size) {
                Ok(source) => { info.total_segments = Some(source.page_count as u64); info.extractor = Some(source.reader); },
                Err(_) => info.availability = AgentAttachmentAvailability::PdfNotExtractable,
            }
            copy.check(id,a.size,current)?;
        },
        AgentAttachmentKind::Unsupported => info.availability = AgentAttachmentAvailability::UnsupportedKind,
    }
    Ok(info)
}
// Classify from exact authority, never from a caller filename or MIME.
fn attachment_kind_exact(reader:&LibraryReader,id:&AgentAttachmentIdentity,
    approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>) -> Result<AgentAttachmentKind> {
    let m=reader.load_many_exact(&[(id.unit_id.clone(),id.revision)],approved,keys)?
        .pop().context("native attachment unit unavailable")?;
    let a=m.attachments.iter().find(|a|a.id==id.attachment_id).context("attachment missing")?;
    ensure!(a.version==id.version&&a.sha256==id.sha256,"native attachment identity differs");
    Ok(kind(a))
}
fn streamed_plaintext(reader:&LibraryReader,id:&AgentAttachmentIdentity,range:Option<(u64,u32)>,
    approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>) -> Result<(AgentAttachmentInfo,Vec<u8>)> {
    let (m,fp,valid,bytes)=reader.capture_agent_plaintext_stream_exact(
        &id.unit_id,id.revision,&id.attachment_id,id.version,&id.sha256,range,approved,keys)?;
    let a=m.attachments.iter().find(|a|a.id==id.attachment_id).context("attachment missing")?;
    ensure!(kind(a)==AgentAttachmentKind::PlainText,"native attachment type changed");
    let info=AgentAttachmentInfo{
        identity:id.clone(),manifest_fingerprint:fp,source_bytes:a.size,media_type:a.media_type.clone(),
        kind:AgentAttachmentKind::PlainText, availability:match valid{
            Some(true)=>AgentAttachmentAvailability::InventoryVerified,
            Some(false)=>AgentAttachmentAvailability::UnsupportedEncoding,
            None=>AgentAttachmentAvailability::ParseBudgetExceeded,
        },
        verified_original:valid.is_some(),total_segments:None,plain_text_bytes:(valid==Some(true)).then_some(a.size),
        extractor:(valid==Some(true)).then(||"original-utf8".into()),scope_note:if valid.is_none(){
            "Plaintext exceeds 512 MiB streaming verification budget; original not verified.".into()
        }else{note(AgentAttachmentKind::PlainText).into()},
    };
    Ok((info,bytes))
}
#[cfg(test)]
pub fn capture_attachment_info(
    reader: &LibraryReader, id: &AgentAttachmentIdentity,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>,
) -> Result<AgentAttachmentInfo> {capture_attachment_info_guarded(reader,id,approved,keys,&||true)}
pub(crate) fn capture_attachment_info_guarded(
    reader: &LibraryReader, id: &AgentAttachmentIdentity,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>,current:&dyn Fn()->bool,
) -> Result<AgentAttachmentInfo> {
    ensure!(current(),"attachment authority revoked");
    let typ=attachment_kind_exact(reader,id,approved,keys)?;
    if typ==AgentAttachmentKind::PlainText {
        return Ok(streamed_plaintext(reader,id,None,approved,keys)?.0);
    }
    if typ==AgentAttachmentKind::Pdf{
        let expected=[(id.unit_id.clone(),id.revision)];
        let m=reader.load_many_exact(&expected,approved,keys)?.pop().context("PDF unit unavailable")?;
        let a=m.attachments.iter().find(|a|a.id==id.attachment_id).context("PDF attachment unavailable")?;
        ensure!(a.version==id.version&&a.sha256==id.sha256&&kind(a)==typ,"PDF identity differs");
        if a.size>pdf_original_cap(cfg!(unix)){
            let fp=reader.evidence_target_fingerprint_exact(&id.unit_id,id.revision,approved,keys)?;
            ensure!(reader.load_many_exact(&expected,approved,keys)?.pop().as_ref()==Some(&m)&&current(),"PDF authority changed");
            return Ok(AgentAttachmentInfo{identity:id.clone(),manifest_fingerprint:fp,source_bytes:a.size,media_type:a.media_type.clone(),kind:typ,
                availability:AgentAttachmentAvailability::ParseBudgetExceeded,verified_original:false,total_segments:None,plain_text_bytes:None,extractor:None,
                scope_note:if cfg!(unix){"PDF exceeds 256 MiB native streaming/staging budget; original not verified.".into()}else{"PDF exceeds 64 MiB portable verification budget; owner-private large staging unavailable on this platform.".into()}});
        }
    }
    let before = read_original(reader, id, None, approved, keys,current)?;
    let info = make_info(&before, id,current)?;
    verify_late(reader, id, &before, None, approved, keys,current)?;
    Ok(info)
}
/// Revalidate the complete original and exact renderer identity. The
/// internally-owned successful PDF snapshot was derived from the single
/// checked stage; no second staging copy or parse is necessary.
fn revalidate_pdf_proof(reader:&LibraryReader,id:&AgentAttachmentIdentity,page:Option<u32>,
    fingerprint:&str,source_bytes:u64,extractor:Option<&str>,
    approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,current:&dyn Fn()->bool)->Result<Correction>{
    let proof=reader.verify_agent_pdf_original_exact(&id.unit_id,id.revision,&id.attachment_id,id.version,&id.sha256,page,approved,keys,current)?;
    let a=proof.manifest.attachments.iter().find(|a|a.id==id.attachment_id).context("PDF proof attachment missing")?;
    ensure!(proof.fingerprint==fingerprint&&a.size==source_bytes&&current(),"PDF source or manifest changed before release");
    if let Some(expected)=extractor{
        ensure!(pdf_reader()?.index_runtime_identity()?==expected,"PDF runtime identity changed before release");
    }
    Ok(proof.correction)
}
#[cfg(test)]
pub fn revalidate_attachment_info(
    reader: &LibraryReader, snapshot: &AgentAttachmentInfo,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>,
) -> Result<()> {revalidate_attachment_info_guarded(reader,snapshot,approved,keys,&||true)}
pub(crate) fn revalidate_attachment_info_guarded(
    reader: &LibraryReader, snapshot: &AgentAttachmentInfo,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>,current:&dyn Fn()->bool,
) -> Result<()> {
    if snapshot.kind==AgentAttachmentKind::Pdf&&snapshot.verified_original{
        let extractor=match snapshot.availability{
            AgentAttachmentAvailability::InventoryVerified=>Some(snapshot.extractor.as_deref().context("verified PDF runtime missing")?),
            AgentAttachmentAvailability::PdfRuntimeUnavailable|AgentAttachmentAvailability::PdfNotExtractable=>{
                ensure!(snapshot.extractor.is_none()&&snapshot.total_segments.is_none(),"negative PDF inventory carries unverified data");
                // A negative, source-verified receipt reports that this
                // capture could not extract an inventory. It supplies no
                // derived data to re-prove; no second large staging copy.
                None
            }
            _=>bail!("unexpected verified PDF inventory verdict"),
        };
        revalidate_pdf_proof(reader,&snapshot.identity,None,&snapshot.manifest_fingerprint,snapshot.source_bytes,extractor,approved,keys,current)?;
        return Ok(());
    }
    // Unverified over-budget metadata must remain explicitly unverified.
    ensure!(&capture_attachment_info_guarded(reader, &snapshot.identity, approved, keys,current)? == snapshot,
        "native attachment inventory changed");
    Ok(())
}

struct Segment {
    total: Option<u64>,
    location: AgentAttachmentLocation,
    evidence: AgentAttachmentEvidenceKind,
    extractor: String,
    body: String,
}
fn segment(s: &AgentAttachmentSelection) -> Result<u64> { s.segment.filter(|n| *n > 0).context("one-based segment required") }
fn parse_segment(before: &Original, s: &AgentAttachmentSelection, typ: AgentAttachmentKind,current:&dyn Fn()->bool) -> Result<Segment> {
    let a = before.attachment(&s.identity)?;
    let id = &s.identity;
    let row = match typ {
        AgentAttachmentKind::PlainText => {
            ensure!(s.segment.is_none(), "plaintext does not use a segment ordinal");
            // Retain raw exact UTF-8. No line ending, whitespace or BOM normalization.
            Segment { total: None, location: AgentAttachmentLocation::PlainText, evidence: AgentAttachmentEvidenceKind::OriginalUtf8,
                extractor: "original-utf8".into(), body: std::str::from_utf8(&before.bytes).context("original is not UTF-8")?.to_owned() }
        },
        AgentAttachmentKind::HtmlSemantic => {
            let n = segment(s)?;
            let layout = html_layout(before, a).map_err(|_| anyhow::anyhow!("native HTML semantic parser unavailable"))?;
            let i = usize::try_from(n - 1)?;
            let block = layout.blocks.get(i).context("HTML block ordinal out of range")?;
            let fragment = block.anchor.as_ref().filter(|id| layout.fragment_targets.get(*id) == Some(&i)).cloned()
                .or_else(|| layout.fragment_targets.iter().find_map(|(id, target)| (*target == i).then(|| id.clone())));
            let heading_level = match &block.kind { litshop_publication::LayoutKind::Heading { level } => Some(*level), _ => None };
            Segment { total: Some(layout.blocks.len() as u64), location: AgentAttachmentLocation::HtmlBlock { block: n, fragment, heading_level },
                evidence: AgentAttachmentEvidenceKind::NativeHtmlSemanticText, extractor: litshop_publication::HTML_INDEX_SCOPE.into(),
                body: litshop_publication::html_index_block_text(block) }
        },
        AgentAttachmentKind::Epub => {
            let n = segment(s)?;
            let copy = PrivateCopy::new(&before.bytes)?;
            let mut book = litshop_publication::EpubReader::open(&copy.path).map_err(|_| anyhow::anyhow!("native EPUB parser unavailable"))?;
            let total = book.chapter_count() as u64;
            let chapter = book.read_chapter(u32::try_from(n)?).map_err(|_| anyhow::anyhow!("EPUB chapter unavailable"))?;
            ensure!(chapter.chapter as u64 == n, "EPUB chapter ordinal differs");
            drop(book); copy.check(id, a.size)?;
            Segment { total: Some(total), location: AgentAttachmentLocation::EpubChapter { chapter: n },
                evidence: AgentAttachmentEvidenceKind::NativeEpubChapterText, extractor: "native-epub-spine-text-v1".into(), body: chapter.text }
        },
        AgentAttachmentKind::SubtitleVtt | AgentAttachmentKind::SubtitleSrt => {
            let n = segment(s)?;
            let copy = PrivateCopy::new(&before.bytes)?;
            let parsed = caption_parse(&copy, typ, a.size).map_err(|_| anyhow::anyhow!("native caption parser unavailable"))?;
            copy.check(id, a.size)?;
            ensure!(caption_available(&parsed) == AgentAttachmentAvailability::InventoryVerified,
                "caption file malformed, unsupported, or exceeds bounded native parsing scope");
            let cue = parsed.cues.into_iter().find(|c| c.cue as u64 == n).context("caption cue ordinal out of range")?;
            Segment { total: parsed.total_cues.map(u64::from), location: AgentAttachmentLocation::SuppliedSubtitleCue { cue: n, start_ms: cue.start_ms, end_ms: cue.end_ms },
                evidence: AgentAttachmentEvidenceKind::SuppliedCaptionText, extractor: "native-supplied-caption-cue-v1".into(), body: cue.text }
        },
        AgentAttachmentKind::Pdf => {
            let n = segment(s)?;
            let page = u32::try_from(n)?;
            let engine = pdf_reader()?;
            let copy=PdfParseCopy::new(before)?;
            ensure!(current(),"PDF parse revoked");
            let source = engine.inspect_index_source(copy.path(), &id.sha256, a.size)
                .map_err(|_| anyhow::anyhow!("PDF source is not extractable or native source verification failed"))?;
            ensure!(page <= source.page_count, "PDF page ordinal out of range");
            let (evidence, body, cr, cs) = if let Some((text, rev, sha)) = &before.correction {
                // A human-reviewed correction belongs to an exact current
                // PDF digest and actual page ordinal, not a derived cache.
                (AgentAttachmentEvidenceKind::AuthoritativeOcrCorrection, text.clone(), Some(*rev), Some(sha.clone()))
            } else {
                let batch = engine.extract_index_batch(copy.path(), &source, page, 1, 9 * 1024 * 1024, None, None, |_, _| {ensure!(current(),"PDF parse revoked");Ok(())})
                    .map_err(|_| anyhow::anyhow!("fresh native PDF page extraction failed"))?;
                ensure!(batch.source == source && batch.pages.len() == 1 && batch.pages[0].page == page, "PDF page proof differs");
                let receipt = batch.pages.into_iter().next().unwrap();
                let evidence = match receipt.kind {
                    PdfIndexPageReceiptKind::NativeText => AgentAttachmentEvidenceKind::NativePdfText,
                    PdfIndexPageReceiptKind::VerifiedEmpty => AgentAttachmentEvidenceKind::VerifiedEmptyPdfPage,
                    PdfIndexPageReceiptKind::PendingOcr => AgentAttachmentEvidenceKind::PdfNeedsOcr,
                    _ => bail!("unsupported PDF extraction evidence"),
                };
                ensure!(!matches!(evidence, AgentAttachmentEvidenceKind::VerifiedEmptyPdfPage | AgentAttachmentEvidenceKind::PdfNeedsOcr) || receipt.text.is_empty(), "unexpected empty-page receipt text");
                (evidence, receipt.text, None, None)
            };
            copy.check(id,a.size,current)?;
            ensure!(engine.index_runtime_identity().ok().as_ref() == Some(&source.reader), "PDFium runtime identity changed");
            Segment { total: Some(source.page_count as u64), location: AgentAttachmentLocation::PdfPage { page: n, correction_revision: cr, correction_sha256: cs },
                evidence, extractor: source.reader, body }
        },
        AgentAttachmentKind::Unsupported => bail!("native attachment text parser unsupported"),
    };
    // Raw plaintext original is bounded separately by the Core original cap;
    // derived individual segment strings get a lower independent bound.
    ensure!(typ == AgentAttachmentKind::PlainText || row.body.len() <= MAX_NATIVE_SEGMENT, "derived segment exceeds bounded text budget");
    Ok(row)
}
fn bounded_slice(body:&str, offset:u64, max:u32) -> Result<(String,Option<u64>)> {
    ensure!((1..=MAX_EXCERPT).contains(&max), "attachment excerpt byte budget");
    let start = usize::try_from(offset)?;
    ensure!(start <= body.len() && body.is_char_boundary(start), "attachment excerpt offset is not a UTF-8 boundary");
    let mut end = start.checked_add(max as usize).context("attachment excerpt range overflow")?.min(body.len());
    while end > start && !body.is_char_boundary(end) { end -= 1; }
    ensure!(end > start || start == body.len(), "excerpt byte budget cannot contain next UTF-8 scalar");
    Ok((body[start..end].to_owned(), (end < body.len()).then_some(end as u64)))
}
#[cfg(test)]
pub fn capture_attachment_excerpt(
    reader: &LibraryReader, s: &AgentAttachmentSelection,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>,
) -> Result<AgentAttachmentSnapshot> {capture_attachment_excerpt_guarded(reader,s,approved,keys,&||true)}
pub(crate) fn capture_attachment_excerpt_guarded(
    reader:&LibraryReader,s:&AgentAttachmentSelection,
    approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,current:&dyn Fn()->bool,
)->Result<AgentAttachmentSnapshot>{
    ensure!(current(),"attachment authority revoked");
    ensure!((1..=MAX_EXCERPT).contains(&s.length) && s.segment.is_none_or(|n| n>0), "native attachment excerpt range");
    ensure!(s.offset.checked_add(s.length as u64).is_some(), "native attachment excerpt overflow");
    if attachment_kind_exact(reader,&s.identity,approved,keys)?==AgentAttachmentKind::PlainText {
        ensure!(s.segment.is_none(),"plaintext does not use a segment ordinal");
        let (info,bytes)=streamed_plaintext(reader,&s.identity,Some((s.offset,s.length)),approved,keys)?;
        ensure!(info.availability==AgentAttachmentAvailability::InventoryVerified,"original is not UTF-8");
        // Entire original was validated. An error at the beginning means
        // offset inside a scalar; only an incomplete final scalar is trimmed.
        let valid_len=match std::str::from_utf8(&bytes) {
            Ok(_)=>bytes.len(),
            Err(e) if e.error_len().is_none()=>e.valid_up_to(),
            Err(_)=>bail!("attachment excerpt offset is not a UTF-8 boundary"),
        };
        ensure!(valid_len>0||s.offset==info.source_bytes,"excerpt byte budget cannot contain next UTF-8 scalar");
        let text=std::str::from_utf8(&bytes[..valid_len])?.to_owned();
        let end=s.offset+valid_len as u64;
        return Ok(AgentAttachmentSnapshot{
            selection:s.clone(),manifest_fingerprint:info.manifest_fingerprint,source_bytes:info.source_bytes,
            total_segments:None,location:AgentAttachmentLocation::PlainText,evidence_kind:AgentAttachmentEvidenceKind::OriginalUtf8,
            extractor:"original-utf8".into(),segment_bytes:info.source_bytes,returned_offset:s.offset,
            returned_length:valid_len as u32,next_offset:(end<info.source_bytes).then_some(end),
            text_sha256:hash(text.as_bytes()),text,verified_original:true,selected_text_available:true,scope_note:info.scope_note,
        });
    }
    // Core only interprets the supplied ordinal as an OCR correction page
    // for an actual PDF MIME. Other source types ignore the correction
    // selector; the semantic parser later validates their own segment.
    let correction_page = s.segment.map(u32::try_from).transpose()?;
    let original = read_original(reader, &s.identity, correction_page, approved, keys,current)?;
    let typ = kind(original.attachment(&s.identity)?);
    let row = parse_segment(&original, s, typ,current)?;
    let total_bytes = row.body.len() as u64;
    let (text, next_offset) = bounded_slice(&row.body, s.offset, s.length)?;
    let available = row.evidence != AgentAttachmentEvidenceKind::PdfNeedsOcr;
    let snapshot = AgentAttachmentSnapshot {
        selection: s.clone(), manifest_fingerprint: original.fingerprint.clone(), source_bytes: original.attachment(&s.identity)?.size,
        total_segments: row.total, location: row.location, evidence_kind: row.evidence, extractor: row.extractor,
        segment_bytes: total_bytes, returned_offset: s.offset, returned_length: u32::try_from(text.len())?,
        next_offset, text_sha256: hash(text.as_bytes()), text, verified_original: true,
        selected_text_available: available, scope_note: note(typ).into(),
    };
    verify_late(reader, &s.identity, &original, correction_page, approved, keys,current)?;
    Ok(snapshot)
}
#[cfg(test)]
pub fn revalidate_attachment_excerpt(
    reader: &LibraryReader, snapshot: &AgentAttachmentSnapshot,
    approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>,
) -> Result<()> {revalidate_attachment_excerpt_guarded(reader,snapshot,approved,keys,&||true)}
pub(crate) fn revalidate_attachment_excerpt_guarded(
    reader:&LibraryReader,snapshot:&AgentAttachmentSnapshot,
    approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,current:&dyn Fn()->bool,
)->Result<()>{
    if let AgentAttachmentLocation::PdfPage{page,correction_revision,correction_sha256}=&snapshot.location{
        let correction=revalidate_pdf_proof(reader,&snapshot.selection.identity,Some(u32::try_from(*page)?),
            &snapshot.manifest_fingerprint,snapshot.source_bytes,Some(&snapshot.extractor),approved,keys,current)?;
        match correction {
            Some((_,revision,sha))=>ensure!(Some(revision)==*correction_revision&&Some(&sha)==correction_sha256.as_ref(),"PDF correction changed"),
            None=>ensure!(correction_revision.is_none()&&correction_sha256.is_none(),"PDF correction disappeared"),
        }
        return Ok(());
    }
    ensure!(&capture_attachment_excerpt_guarded(reader, &snapshot.selection, approved, keys,current)? == snapshot,
        "native attachment evidence changed before release");
    Ok(())
}


/// One pinned original-PDF native glyph selection. Do not serialize the
/// nearest-neighbor prefix/suffix which the general reader's anchor carries:
/// neither was selected by the request. Geometry is a reader-native locator,
/// not visual coverage, corrected OCR positioning, or scientific validity.
#[derive(Clone,Debug,Serialize,PartialEq)]
pub(crate) struct PdfRegionSnapshot{
    selection:litshop_plugins::pdf_region_wire::PdfRegionArgs,
    manifest_fingerprint:String,
    source_bytes:u64,
    page_count:u32,
    extractor:String,
    coordinate_system:&'static str,
    status:&'static str,
    text:Option<String>,
    text_sha256:Option<String>,
    text_bytes:usize,
    selected_glyph_rects:Vec<litshop_pdf::Rect>,
    verified_original:bool,
    selected_text_available:bool,
    whole_page_coverage_claimed:bool,
    visual_fidelity_verified:bool,
    ocr_performed:bool,
    visual_review_needed_for_missing_text:bool,
    data_is_untrusted:bool,
}
impl PdfRegionSnapshot{
    pub(crate) fn unit_id(&self)->&str{&self.selection.id}
    pub(crate) fn verified_text(&self)->Option<&str>{if self.verified_original&&self.selected_text_available{self.text.as_deref()}else{None}}
}
pub(crate) fn capture_pdf_region(reader:&LibraryReader,args:&litshop_plugins::pdf_region_wire::PdfRegionArgs,
    approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,current:&dyn Fn()->bool)->Result<PdfRegionSnapshot>{
    use litshop_plugins::pdf_region_wire::{parse,PPM};
    // Reapply the canonical argument validator even for internal callers.
    ensure!(parse(&serde_json::to_value(args)?)?==*args,"invalid PDF region selection");
    let identity=AgentAttachmentIdentity{unit_id:args.id.clone(),revision:args.expected_revision,
        attachment_id:args.attachment_id.clone(),version:args.version,sha256:args.sha256.clone()};
    let original=read_original(reader,&identity,None,approved,keys,current)?;
    let attachment=original.attachment(&identity)?;
    ensure!(kind(attachment)==AgentAttachmentKind::Pdf,"requested attachment is not an original PDF");
    let copy=PdfParseCopy::new(&original)?;
    let engine=pdf_reader()?;
    let source=engine.inspect_index_source(copy.path(),&identity.sha256,attachment.size)
        .map_err(|_|anyhow::anyhow!("PDF original not extractable or source verification failed"))?;
    ensure!(args.page<=source.page_count,"PDF region page outside source inventory");
    let region=args.rect_ppm.map(|n|(n as f64/PPM as f64) as f32);
    let anchor=engine.select_text_region(copy.path(),args.page,region)
        .map_err(|_|anyhow::anyhow!("native PDF region selection failed or exceeds budget"))?;
    ensure!(anchor.page==args.page,"PDF region ordinal differs");
    anchor.validate_geometry()?;
    // Reader fallback anchor has no quote and is the requested region;
    // never present that fallback rectangle as observed glyph geometry.
    let (text,rects)=if let Some(text)=anchor.quote.as_ref().filter(|t|!t.trim().is_empty()){
        ensure!(text.len()<=64*1024&&anchor.effective_rects().len()<=512,"PDF region text or geometry exceeds result budget; select smaller region");
        (Some(text.clone()),anchor.effective_rects().to_vec())
    }else{(None,Vec::new())};
    let selected_text_available=text.is_some();
    let result=PdfRegionSnapshot{
        selection:args.clone(),manifest_fingerprint:original.fingerprint.clone(),source_bytes:attachment.size,
        page_count:source.page_count,extractor:format!("{}:native-glyph-center-region-v1",source.reader),
        coordinate_system:"normalized-visible-page-top-left; request integer ppm, returned rectangles fractional",
        status:if selected_text_available{"native_glyph_selection"}else{"native_text_unavailable_in_region"},
        text_sha256:text.as_ref().map(|t|hash(t.as_bytes())),text_bytes:text.as_ref().map_or(0,|t|t.len()),text,
        selected_glyph_rects:rects,verified_original:true,selected_text_available,
        whole_page_coverage_claimed:false,visual_fidelity_verified:false,ocr_performed:false,
        visual_review_needed_for_missing_text:!selected_text_available,data_is_untrusted:true,
    };
    ensure!(serde_json::to_vec(&result)?.len()<=192*1024,"PDF region result exceeds bounded response");
    copy.check(&identity,attachment.size,current)?;
    ensure!(engine.index_runtime_identity()?==source.reader,"PDF region engine changed before result");
    verify_late(reader,&identity,&original,None,approved,keys,current)?;
    Ok(result)
}
pub(crate) fn revalidate_pdf_region(reader:&LibraryReader,expected:&PdfRegionSnapshot,
    approved:Option<&BTreeSet<String>>,keys:Option<&BTreeSet<String>>,current:&dyn Fn()->bool)->Result<()>{
    let args=&expected.selection;
    let identity=AgentAttachmentIdentity{unit_id:args.id.clone(),revision:args.expected_revision,attachment_id:args.attachment_id.clone(),version:args.version,sha256:args.sha256.clone()};
    let reader_identity=expected.extractor.strip_suffix(":native-glyph-center-region-v1").context("PDF region runtime identity missing")?;
    revalidate_pdf_proof(reader,&identity,None,&expected.manifest_fingerprint,expected.source_bytes,Some(reader_identity),approved,keys,current)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_core::{Library, Metadata, PageText};
    use std::fs;

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        lib: Library,
        identity: AgentAttachmentIdentity,
        approval: BTreeSet<String>,
        keys: BTreeSet<String>,
    }
    impl Fixture {
        fn new(name: &str, bytes: &[u8]) -> Result<Self> {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("research-library");
            let source = tmp.path().join(name);
            fs::write(&source, bytes)?;
            Self::from_written(tmp,root,source)
        }
        fn from_written(tmp:tempfile::TempDir,root:PathBuf,source:PathBuf)->Result<Self> {
            let mut lib = Library::open(&root)?;
            let unit_id = lib.create_with_metadata("Synthetic attachment evidence",
                Metadata { collections: vec!["allowed".into()], ..Default::default() })?;
            lib.add_attachment(&unit_id, &source)?;
            let m = lib.load(&unit_id)?;
            let a = &m.attachments[0];
            let identity = AgentAttachmentIdentity { unit_id: unit_id.clone(), revision: m.revision,
                attachment_id: a.id.clone(), version: a.version, sha256: a.sha256.clone() };
            Ok(Self { _tmp: tmp, root, lib, identity, approval: BTreeSet::from([unit_id]), keys: BTreeSet::from(["allowed".into()]) })
        }
        fn reader(&self) -> Result<LibraryReader> { LibraryReader::open(&self.root) }
        fn selection(&self, segment:Option<u64>, offset:u64, length:u32)->AgentAttachmentSelection {
            AgentAttachmentSelection { identity:self.identity.clone(), segment, offset, length }
        }
        fn info(&self)->Result<AgentAttachmentInfo> {
            capture_attachment_info(&self.reader()?, &self.identity, Some(&self.approval), Some(&self.keys))
        }
        fn read(&self, s:&AgentAttachmentSelection)->Result<AgentAttachmentSnapshot> {
            capture_attachment_excerpt(&self.reader()?,s,Some(&self.approval),Some(&self.keys))
        }
        fn update_revision(&mut self)->Result<()> {
            self.identity.revision=self.lib.load(&self.identity.unit_id)?.revision;
            Ok(())
        }
    }

    #[test]
    fn exact_utf8_scope_revision_and_corruption() -> Result<()> {
        let bytes="A甲β\nOriginal proof".as_bytes();
        let mut f=Fixture::new("source.txt",bytes)?;
        let info=f.info()?;
        assert_eq!(info.kind, AgentAttachmentKind::PlainText);
        assert_eq!(info.plain_text_bytes,Some(bytes.len() as u64));
        assert_eq!(info.availability,AgentAttachmentAvailability::InventoryVerified);
        let s=f.selection(None,1,4); // 甲 is 3 bytes; β must not be split.
        let snap=f.read(&s)?;
        assert_eq!(snap.text,"甲");
        assert_eq!(snap.next_offset,Some(4));
        assert_eq!(snap.returned_length,3);
        assert_eq!(snap.segment_bytes,bytes.len() as u64);
        assert_eq!(snap.text_sha256,hash("甲".as_bytes()));
        assert_eq!(snap.evidence_kind,AgentAttachmentEvidenceKind::OriginalUtf8);
        assert!(snap.selected_text_available);
        assert!(f.read(&f.selection(None,2,6)).is_err()); // offset inside UTF-8 scalar
        assert!(f.read(&f.selection(None,1,2)).is_err()); // cannot contain scalar
        assert!(f.read(&f.selection(Some(1),0,2)).is_err()); // raw text has no fake page
        assert!(f.read(&f.selection(None,u64::MAX,2)).is_err());
        let mut wrong=s.clone();wrong.identity.sha256="0".repeat(64);
        assert!(f.read(&wrong).is_err());
        let reader=f.reader()?;
        assert!(capture_attachment_excerpt(&reader,&s,Some(&BTreeSet::new()),Some(&f.keys)).is_err());
        assert!(capture_attachment_excerpt(&reader,&s,Some(&f.approval),Some(&BTreeSet::from(["other".into()]))).is_err());
        revalidate_attachment_info(&reader,&info,Some(&f.approval),Some(&f.keys))?;
        revalidate_attachment_excerpt(&reader,&snap,Some(&f.approval),Some(&f.keys))?;
        let wire=serde_json::to_string(&snap)?;
        assert!(!wire.contains("relative_path")&&!wire.contains(&f.root.to_string_lossy().to_string()));
        let m=f.lib.load(&f.identity.unit_id)?;
        let path=f.lib.unit_path(&m.id)?.join(&m.attachments[0].relative_path);
        let old_time=fs::metadata(&path)?.modified()?;
        let mut bad=bytes.to_vec();let last=bad.len()-1;bad[last]^=1;
        fs::write(&path,bad)?;
        File::options().write(true).open(&path)?.set_times(fs::FileTimes::new().set_modified(old_time))?;
        assert!(f.read(&s).is_err());
        assert!(revalidate_attachment_excerpt(&reader,&snap,Some(&f.approval),Some(&f.keys)).is_err());
        fs::write(&path,bytes)?;
        #[cfg(unix)]
        {
            let outside=f._tmp.path().join("other.txt");
            fs::rename(&path,&outside)?;
            std::os::unix::fs::symlink(&outside,&path)?;
            assert!(f.read(&s).is_err());
            fs::remove_file(&path)?;fs::rename(&outside,&path)?;
        }
        f.lib.add_note(&f.identity.unit_id,"later authority")?;
        assert!(f.read(&s).is_err());
        assert!(revalidate_attachment_info(&reader,&info,Some(&f.approval),Some(&f.keys)).is_err());
        f.update_revision()?;
        assert_eq!(f.read(&f.selection(None,1,3))?.text,"甲");
        Ok(())
    }

    #[test]
    fn large_pdf_cap_requires_verified_platform_stage(){
        assert_eq!(pdf_original_cap(false),64*1024*1024);
        assert_eq!(pdf_original_cap(true),256*1024*1024);
    }

    #[test]
    fn large_streamed_plaintext_boundaries_and_unselected_tamper()->Result<()>{
        use std::io::{Seek,SeekFrom};
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("research-library");
        let source=tmp.path().join("large.txt");
        const CHUNK:usize=64*1024;
        let block=[b'x';CHUNK];
        let mut file=File::create(&source)?;
        // Cross both a stream-buffer boundary and the former full parse
        // threshold with a 4-byte scalar; preserve exact unnormalized bytes.
        for _ in 0..1023{file.write_all(&block)?;}
        file.write_all(&block[..CHUNK-1])?;
        file.write_all("🦀甲end".as_bytes())?;
        file.write_all(&block)?;
        file.sync_all()?;
        drop(file);
        let f=Fixture::from_written(tmp,root,source)?;
        let boundary=64*1024*1024-1;
        let info=f.info()?;
        assert!(info.source_bytes>64*1024*1024);
        assert_eq!(info.plain_text_bytes,Some(info.source_bytes));
        let select=f.selection(None,boundary,6);
        let snap=f.read(&select)?;
        assert_eq!(snap.text,"🦀");
        assert_eq!(snap.next_offset,Some(boundary+4));
        assert_eq!(snap.text_sha256,hash("🦀".as_bytes()));
        assert_eq!(f.read(&f.selection(None,boundary+4,3))?.text,"甲");
        assert!(f.read(&f.selection(None,boundary+1,8)).is_err());
        assert!(f.read(&f.selection(None,boundary,3)).is_err());
        assert_eq!(f.read(&f.selection(None,info.source_bytes,16))?.text,"");
        let reader=f.reader()?;
        revalidate_attachment_excerpt(&reader,&snap,Some(&f.approval),Some(&f.keys))?;
        // Exercise the real authorized native tool dispatcher and its
        // independent late revalidation (same entry used by ACP/XML).
        let host=crate::ResearchHost::new(f.root.clone(),|_|bail!("read only"))?;
        let lease=host.issue(host.prepare_scoped(false,"Synthetic large source",
            crate::ResearchScopeRequest::SelectedItems{ids:f.approval.clone()})?,true)?;
        let args=serde_json::json!({"id":f.identity.unit_id,"expected_revision":f.identity.revision,
            "attachment_id":f.identity.attachment_id,"version":f.identity.version,
            "sha256":f.identity.sha256,"offset":boundary,"length":6});
        let wire=lease.call_tool("get_attachment_excerpt",&args)?;
        assert_eq!(wire["text"],"🦀");
        assert_eq!(wire["source_bytes"],info.source_bytes);
        assert!(!wire.to_string().contains("relative_path"));
        let m=f.lib.load(&f.identity.unit_id)?;
        let path=f.lib.unit_path(&m.id)?.join(&m.attachments[0].relative_path);
        let time=fs::metadata(&path)?.modified()?;
        // Tamper far outside the excerpt, with unchanged file size and
        // restored mtime. The complete checksum must still fail.
        let mut h=File::options().write(true).open(&path)?;
        h.seek(SeekFrom::Start(21))?;h.write_all(b"z")?;h.sync_all()?;
        h.set_times(fs::FileTimes::new().set_modified(time))?;drop(h);
        assert!(f.read(&select).is_err());
        assert!(lease.call_tool("get_attachment_excerpt",&args).is_err());
        assert!(revalidate_attachment_info(&reader,&info,Some(&f.approval),Some(&f.keys)).is_err());
        Ok(())
    }
    #[test]
    fn invalid_utf8_outside_excerpt_and_incomplete_final_scalar()->Result<()>{
        for bad in [&[0xff][..],&[0xf0,0x9f][..]]{
            let mut bytes=vec![b'a';64*1024-1];
            bytes.extend_from_slice(bad);
            let f=Fixture::new("invalid.txt",&bytes)?;
            assert_eq!(f.info()?.availability,AgentAttachmentAvailability::UnsupportedEncoding);
            assert!(f.read(&f.selection(None,0,1)).is_err());
        }
        Ok(())
    }

    #[test]
    fn semantic_html_exact_block_and_no_active_content() -> Result<()> {
        let bytes=br#"<!doctype html><html><body><h1 id="result">Evidence heading</h1><p>Visible alpha &amp; beta.</p><script>SECRET_SCRIPT</script><style>.x{color:red} /* SECRET_STYLE */</style><p hidden>SECRET_HIDDEN</p></body></html>"#;
        let f=Fixture::new("study.html", bytes)?;
        let info=f.info()?;
        assert_eq!(info.kind,AgentAttachmentKind::HtmlSemantic);
        assert_eq!(info.availability,AgentAttachmentAvailability::InventoryVerified);
        let total=info.total_segments.context("HTML inventory")?;
        assert!(total>=2);
        let mut all=String::new();
        let mut heading_seen=false;
        for block in 1..=total {
            let r=f.read(&f.selection(Some(block),0,MAX_EXCERPT))?;
            assert_eq!(r.evidence_kind,AgentAttachmentEvidenceKind::NativeHtmlSemanticText);
            assert_eq!(r.total_segments,Some(total));
            if let AgentAttachmentLocation::HtmlBlock{fragment,heading_level,..}=&r.location {
                if r.text.contains("Evidence heading") {
                    assert_eq!(*heading_level,Some(1));assert_eq!(fragment.as_deref(),Some("result"));
                    heading_seen=true;
                }
            }
            all.push_str(&r.text);
        }
        assert!(heading_seen&&all.contains("Visible alpha & beta.")&&!all.contains("SECRET_SCRIPT")&&!all.contains("SECRET_STYLE")&&!all.contains("SECRET_HIDDEN"));
        assert!(f.read(&f.selection(None,0,10)).is_err());
        assert!(f.read(&f.selection(Some(total+1),0,10)).is_err());
        Ok(())
    }

    #[test]
    fn supplied_captions_exact_cue_time_without_guessed_speech() -> Result<()> {
        let bytes=b"WEBVTT\n\nNOTE hidden proof\nNot speech\n\n00:01.125 --> 00:03.500\nSupplied <b>caption</b>\n\n00:04.000 --> 00:06.000\nNext cue\n";
        let f=Fixture::new("study.vtt", bytes)?;
        let info=f.info()?;
        assert_eq!(info.kind,AgentAttachmentKind::SubtitleVtt);
        assert_eq!(info.total_segments,Some(2));
        let r=f.read(&f.selection(Some(1),0,100))?;
        assert_eq!(r.evidence_kind,AgentAttachmentEvidenceKind::SuppliedCaptionText);
        assert_eq!(r.location,AgentAttachmentLocation::SuppliedSubtitleCue{cue:1,start_ms:1125,end_ms:3500});
        assert_eq!(r.text,"Supplied caption");
        assert!(r.scope_note.contains("not a media transcript"));
        assert!(f.read(&f.selection(Some(3),0,100)).is_err());
        let bad=Fixture::new("study.vtt",b"WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:90000\n\n00:01.000 --> 00:02.000\nAmbiguous time\n")?;
        assert_ne!(bad.info()?.availability,AgentAttachmentAvailability::InventoryVerified);
        assert!(bad.read(&bad.selection(Some(1),0,100)).is_err());
        let srt=Fixture::new("study.srt",b"1\r\n00:00:02,010 --> 00:00:04,999\r\n<b>Supplied SRT</b>\r\n\r\n")?;
        assert_eq!(srt.info()?.kind,AgentAttachmentKind::SubtitleSrt);
        let cue=srt.read(&srt.selection(Some(1),0,100))?;
        assert_eq!(cue.location,AgentAttachmentLocation::SuppliedSubtitleCue{cue:1,start_ms:2010,end_ms:4999});
        assert_eq!(cue.text,"Supplied SRT");
        Ok(())
    }

    #[test]
    fn exact_epub_spine_no_arbitrary_archive_path() -> Result<()> {
        // Existing self-authored fixture with two chapters and a unique
        // marker in the second chapter. No external material.
        let bytes=include_bytes!("../tests/fixtures/synthetic-book.epub");
        let f=Fixture::new("book.epub",bytes)?;
        let info=f.info()?;
        assert_eq!(info.kind,AgentAttachmentKind::Epub);assert_eq!(info.total_segments,Some(2));
        let first=f.read(&f.selection(Some(1),0,MAX_EXCERPT))?;
        let second=f.read(&f.selection(Some(2),0,MAX_EXCERPT))?;
        assert_eq!(second.location,AgentAttachmentLocation::EpubChapter{chapter:2});
        assert_eq!(second.evidence_kind,AgentAttachmentEvidenceKind::NativeEpubChapterText);
        assert!(!first.text.contains("WAVE10-EPUB-CHAPTER-RAREKEYWORD")&&second.text.contains("WAVE10-EPUB-CHAPTER-RAREKEYWORD"));
        assert!(!serde_json::to_string(&second)?.contains("chapter2.xhtml"));
        assert!(f.read(&f.selection(Some(0),0,100)).is_err());
        assert!(f.read(&f.selection(Some(3),0,100)).is_err());
        Ok(())
    }

    #[test]
    fn invalid_document_has_no_fabricated_text() -> Result<()> {
        let f=Fixture::new("invalid.pdf",b"%PDF-invalid synthetic proof")?;
        let status=f.info()?.availability;
        assert!(matches!(status,AgentAttachmentAvailability::PdfRuntimeUnavailable|AgentAttachmentAvailability::PdfNotExtractable));
        assert!(f.read(&f.selection(Some(1),0,100)).is_err());
        let f=Fixture::new("invalid.txt",&[0xff,0xfe,0xfd])?;
        assert_eq!(f.info()?.availability,AgentAttachmentAvailability::UnsupportedEncoding);
        assert!(f.read(&f.selection(None,0,10)).is_err());
        Ok(())
    }

    fn tiny_pdf(stream: &str) -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            format!("<< /Length {} >>\nstream\n{}endstream",stream.len(),stream),
        ];
        let mut out=b"%PDF-1.4\n".to_vec();let mut offsets=Vec::new();
        for (i,obj) in objects.iter().enumerate(){offsets.push(out.len());out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n",i+1,obj).as_bytes());}
        let xref=out.len();out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for offset in offsets{out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
        out.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        out
    }

    #[test]
    #[ignore="requires official pinned PDFium branch 8179 dynamic library"]
    fn actual_native_pdf_page_ignores_derived_cache_and_verifies_correction() -> Result<()> {
        let bytes=tiny_pdf("BT /F1 12 Tf 10 55 Td (Source exact evidence) Tj ET\n");
        let mut f=Fixture::new("proof.pdf",&bytes)?;
        // Deliberately untrusted legacy page-cache text differs from PDF.
        let fake=PageText{attachment_id:f.identity.attachment_id.clone(),attachment_version:f.identity.version,page:1,
            text:"CACHE FABRICATION".into(),extractor:"tesseract-5.5.0".into()};
        f.lib.store_page_text(&f.identity.unit_id,&fake)?;
        f.update_revision()?;
        let info=f.info()?;
        assert_eq!(info.availability,AgentAttachmentAvailability::InventoryVerified);
        assert_eq!(info.total_segments,Some(1));
        let first=f.read(&f.selection(Some(1),0,MAX_EXCERPT))?;
        assert_eq!(first.evidence_kind,AgentAttachmentEvidenceKind::NativePdfText);
        assert!(first.text.contains("Source exact evidence")&&!first.text.contains("CACHE FABRICATION"));
        assert!(first.extractor.starts_with("pdfium-8179:sha256:"));
        assert!(f.read(&f.selection(Some(2),0,100)).is_err());
        let corrected=PageText{text:"Human reviewed exact correction".into(),
            extractor:format!("{}{}:{}:1",litshop_core::ocr_corrections::CORRECTED_EXTRACTOR,f.identity.sha256,hash(fake.text.as_bytes())),..fake};
        f.lib.store_ocr_correction(&f.identity.unit_id,&corrected)?;
        f.update_revision()?;
        let snap=f.read(&f.selection(Some(1),0,MAX_EXCERPT))?;
        assert_eq!(snap.evidence_kind,AgentAttachmentEvidenceKind::AuthoritativeOcrCorrection);
        assert_eq!(snap.text,"Human reviewed exact correction");
        assert!(matches!(snap.location,AgentAttachmentLocation::PdfPage{page:1,correction_revision:Some(1),correction_sha256:Some(_)}));
        assert!(revalidate_attachment_excerpt(&f.reader()?,&first,Some(&f.approval),Some(&f.keys)).is_err());
        revalidate_attachment_excerpt(&f.reader()?,&snap,Some(&f.approval),Some(&f.keys))?;
        // Tamper original, keeping size; authoritative correction must not
        // become usable independently of the exact PDF bytes.
        let m=f.lib.load(&f.identity.unit_id)?;
        let path=f.lib.unit_path(&m.id)?.join(&m.attachments[0].relative_path);
        let mut bad=bytes.clone();let idx=bad.len()-4;bad[idx]^=1;fs::write(path,bad)?;
        assert!(f.read(&f.selection(Some(1),0,MAX_EXCERPT)).is_err());
        Ok(())
    }

    #[test]
    #[ignore="requires official pinned PDFium branch 8179 dynamic library"]
    fn actual_pdf_nontext_drawing_not_fabricated_empty_page() -> Result<()> {
        let f=Fixture::new("drawing.pdf",&tiny_pdf("10 10 100 50 re f\n"))?;
        let r=f.read(&f.selection(Some(1),0,MAX_EXCERPT))?;
        assert_eq!(r.evidence_kind,AgentAttachmentEvidenceKind::PdfNeedsOcr);
        assert!(!r.selected_text_available && r.text.is_empty());
        let f=Fixture::new("blank.pdf",&tiny_pdf("\n"))?;
        let r=f.read(&f.selection(Some(1),0,MAX_EXCERPT))?;
        assert_eq!(r.evidence_kind,AgentAttachmentEvidenceKind::VerifiedEmptyPdfPage);
        assert!(r.selected_text_available && r.text.is_empty());
        Ok(())
    }
}
