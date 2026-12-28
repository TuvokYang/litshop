//! User OCR edits are authoritative literature-unit records, not disposable
//! extraction caches. The original PDF stays untouched. Every correction is
//! an immutable checked JSON resource referenced by a new unit revision.
use super::*;

pub const CORRECTED_EXTRACTOR: &str = "lit-ocr-corrected-v1:";
const MAX_CORRECTED_TEXT: usize = 8 * 1024 * 1024;

pub fn is_corrected_extractor(extractor: &str) -> bool {
    extractor.starts_with(CORRECTED_EXTRACTOR)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OcrCorrectionRecord {
    pub attachment_id: String,
    pub attachment_version: u64,
    pub page: u32,
    pub source_sha256: String,
    pub machine_text_sha256: String,
    pub corrected_text: String,
    pub revision: u64,
    pub relative_path: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct CorrectionBody {
    format_version: u32,
    attachment_id: String,
    attachment_version: u64,
    page: u32,
    source_sha256: String,
    machine_text_sha256: String,
    corrected_text: String,
    revision: u64,
}
fn digest(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}
fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn parse_marker(extractor: &str) -> Result<(&str, &str, u64)> {
    let data = extractor
        .strip_prefix(CORRECTED_EXTRACTOR)
        .context("not an OCR correction marker")?;
    let mut parts = data.split(':');
    let source = parts.next().context("missing OCR source hash")?;
    let machine = parts.next().context("missing OCR machine text hash")?;
    let revision = parts
        .next()
        .context("missing OCR correction revision")?
        .parse::<u64>()?;
    ensure!(
        parts.next().is_none() && valid_digest(source) && valid_digest(machine) && revision > 0,
        "invalid OCR correction marker"
    );
    ensure!(
        extractor == format!("{CORRECTED_EXTRACTOR}{source}:{machine}:{revision}"),
        "noncanonical OCR correction marker"
    );
    Ok((source, machine, revision))
}
impl OcrCorrectionRecord {
    pub(crate) fn stored_file(&self) -> StoredFile {
        StoredFile {
            relative_path: self.relative_path.clone(),
            sha256: self.sha256.clone(),
            size: self.size,
        }
    }
    fn body(&self) -> CorrectionBody {
        CorrectionBody {
            format_version: 1,
            attachment_id: self.attachment_id.clone(),
            attachment_version: self.attachment_version,
            page: self.page,
            source_sha256: self.source_sha256.clone(),
            machine_text_sha256: self.machine_text_sha256.clone(),
            corrected_text: self.corrected_text.clone(),
            revision: self.revision,
        }
    }
    pub fn page_text(&self) -> PageText {
        PageText {
            attachment_id: self.attachment_id.clone(),
            attachment_version: self.attachment_version,
            page: self.page,
            text: self.corrected_text.clone(),
            extractor: format!(
                "{CORRECTED_EXTRACTOR}{}:{}:{}",
                self.source_sha256, self.machine_text_sha256, self.revision
            ),
        }
    }
    fn key(&self) -> (&str, u64, u32) {
        (&self.attachment_id, self.attachment_version, self.page)
    }
}
pub(crate) fn validate_corrections(m: &UnitManifest) -> Result<()> {
    let mut keys = BTreeSet::new();
    let mut resources = BTreeSet::new();
    for r in &m.ocr_corrections {
        validate_id(&r.attachment_id)?;
        ensure!(
            r.attachment_version > 0 && r.page > 0 && r.revision > 0,
            "invalid OCR correction page/version"
        );
        ensure!(
            valid_digest(&r.source_sha256) && valid_digest(&r.machine_text_sha256),
            "invalid OCR correction digest"
        );
        ensure!(
            r.corrected_text.len() <= MAX_CORRECTED_TEXT,
            "OCR correction text exceeds size limit"
        );
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == r.attachment_id && a.version == r.attachment_version)
            .context("OCR correction attachment version missing")?;
        ensure!(
            a.media_type == "application/pdf" && a.sha256 == r.source_sha256,
            "OCR correction source does not match immutable PDF"
        );
        ensure!(
            keys.insert(r.key()) && resources.insert(&r.relative_path),
            "duplicate OCR correction page/resource"
        );
        validate_stored(&r.stored_file(), "ocr-corrections/")?;
        ensure!(r.size <= MAX_JSON_BYTES, "OCR correction JSON too large");
        // Require a canonical body hash corresponding to manifest data. This
        // makes metadata-only recovery checkable prior to reading the resource.
        let bytes = serde_json::to_vec(&r.body())?;
        ensure!(
            r.size == bytes.len() as u64 && r.sha256 == hex::encode(Sha256::digest(&bytes)),
            "OCR correction manifest/body checksum mismatch"
        );
    }
    Ok(())
}
pub(crate) fn verify_correction_record_unit(
    unit: &Path,
    record: &OcrCorrectionRecord,
) -> Result<()> {
    ensure!(
        hash_unit_file(unit, &record.relative_path)? == record.stored_file(),
        "OCR correction content checksum mismatch"
    );
    let body: CorrectionBody = read_unit_json(unit, &record.relative_path)?;
    ensure!(
        body == record.body(),
        "OCR correction manifest/content mismatch"
    );
    Ok(())
}
/// Duplicate-unit merge remaps the attachment identity while retaining the
/// exact same source PDF digest/page and user text. The new key starts its
/// own correction revision history.
pub(crate) fn remap_correction_record(
    unit: &Path,
    record: &OcrCorrectionRecord,
    new_attachment_id: &str,
) -> Result<OcrCorrectionRecord> {
    validate_id(new_attachment_id)?;
    let mut new = record.clone();
    new.attachment_id = new_attachment_id.into();
    new.revision = 1;
    let bytes = serde_json::to_vec(&new.body())?;
    ensure!(
        bytes.len() as u64 <= MAX_JSON_BYTES,
        "OCR correction exceeds JSON limit"
    );
    let rel = format!(
        "ocr-corrections/{}-v{}-p{}-r{}-{}.json",
        new.attachment_id,
        new.attachment_version,
        new.page,
        new.revision,
        Uuid::new_v4()
    );
    let stored = store_bytes(unit, &rel, &bytes)?;
    new.relative_path = stored.relative_path;
    new.sha256 = stored.sha256;
    new.size = stored.size;
    Ok(new)
}
/// Republish a merge-selected text at a revision above both branches, so
/// pending edits from either competing correction cannot overwrite it.
pub(crate) fn revise_correction_record(
    unit: &Path,
    record: &OcrCorrectionRecord,
    new_revision: u64,
) -> Result<OcrCorrectionRecord> {
    ensure!(
        new_revision > record.revision,
        "merged OCR correction revision must advance"
    );
    let mut next = record.clone();
    next.revision = new_revision;
    let bytes = serde_json::to_vec(&next.body())?;
    ensure!(
        bytes.len() as u64 <= MAX_JSON_BYTES,
        "OCR correction exceeds JSON limit"
    );
    let rel = format!(
        "ocr-corrections/{}-v{}-p{}-r{}-{}.json",
        next.attachment_id,
        next.attachment_version,
        next.page,
        next.revision,
        Uuid::new_v4()
    );
    let stored = store_bytes(unit, &rel, &bytes)?;
    next.relative_path = stored.relative_path;
    next.sha256 = stored.sha256;
    next.size = stored.size;
    Ok(next)
}
impl Library {
    /// Publish a manual correction as a new durable unit revision. First
    /// correction is revision 1; subsequent edits must advance exactly one.
    /// Machine extraction remains a cache and cannot silently replace this.
    pub fn store_ocr_correction(&mut self, id: &str, page: &PageText) -> Result<()> {
        let (source, machine, revision) = parse_marker(&page.extractor)?;
        ensure!(
            page.page > 0 && page.attachment_version > 0 && page.text.len() <= MAX_CORRECTED_TEXT,
            "invalid corrected page"
        );
        validate_id(&page.attachment_id)?;
        let mut m = self.load(id)?;
        ensure!(!m.deleted, "item is deleted");
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == page.attachment_id && a.version == page.attachment_version)
            .context("OCR correction attachment version not found")?;
        ensure!(
            a.media_type == "application/pdf" && a.sha256 == source,
            "OCR correction source SHA mismatch"
        );
        let unit = self.unit_path(id)?;
        ensure!(
            hash_file(&checked_file(&unit, &a.relative_path)?, &a.relative_path)?
                == a.stored_file(),
            "original PDF checksum mismatch"
        );
        let key = (
            page.attachment_id.as_str(),
            page.attachment_version,
            page.page,
        );
        let previous = m.ocr_corrections.iter().position(|r| r.key() == key);
        if let Some(i) = previous {
            let old = &m.ocr_corrections[i];
            ensure!(
                old.machine_text_sha256 == machine,
                "OCR machine provenance changed during correction"
            );
            ensure!(
                revision
                    == old
                        .revision
                        .checked_add(1)
                        .context("OCR correction revision overflow")?,
                "stale OCR correction revision"
            );
        } else {
            ensure!(
                revision == 1,
                "a new OCR correction must start at revision 1"
            );
            // If current machine cache is available, also reject stale machine
            // text. A lost derived cache is not a reason to discard an already
            // reviewed correction with a valid original-document binding.
            if let Some(current) = self
                .page_text(id, &page.attachment_id, page.attachment_version)?
                .into_iter()
                .find(|p| p.page == page.page && !is_corrected_extractor(&p.extractor))
            {
                ensure!(
                    digest(&current.text) == machine,
                    "machine OCR text changed since review"
                );
            }
        }
        let body = CorrectionBody {
            format_version: 1,
            attachment_id: page.attachment_id.clone(),
            attachment_version: page.attachment_version,
            page: page.page,
            source_sha256: source.into(),
            machine_text_sha256: machine.into(),
            corrected_text: page.text.clone(),
            revision,
        };
        let bytes = serde_json::to_vec(&body)?;
        ensure!(
            bytes.len() as u64 <= MAX_JSON_BYTES,
            "OCR correction exceeds JSON limit"
        );
        let path = format!(
            "ocr-corrections/{}-v{}-p{}-r{}-{}.json",
            page.attachment_id,
            page.attachment_version,
            page.page,
            revision,
            Uuid::new_v4()
        );
        let f = store_bytes(&unit, &path, &bytes)?;
        let record = OcrCorrectionRecord {
            attachment_id: body.attachment_id,
            attachment_version: body.attachment_version,
            page: body.page,
            source_sha256: body.source_sha256,
            machine_text_sha256: body.machine_text_sha256,
            corrected_text: body.corrected_text,
            revision: body.revision,
            relative_path: f.relative_path,
            sha256: f.sha256,
            size: f.size,
        };
        if let Some(i) = previous {
            m.ocr_corrections[i] = record;
        } else {
            m.ocr_corrections.push(record);
        }
        self.commit(m)
    }
    /// Explicit revision-checked reset. Historical immutable correction bytes
    /// and unit revisions are preserved and remain available for recovery.
    pub fn reset_ocr_correction(
        &mut self,
        id: &str,
        attachment_id: &str,
        version: u64,
        page: u32,
        expected_revision: u64,
    ) -> Result<()> {
        let mut m = self.load(id)?;
        ensure!(!m.deleted, "item is deleted");
        let index = m
            .ocr_corrections
            .iter()
            .position(|r| r.key() == (attachment_id, version, page))
            .context("OCR correction not found")?;
        ensure!(
            m.ocr_corrections[index].revision == expected_revision,
            "stale OCR correction reset"
        );
        self.clear_legacy_corrected_page(id, attachment_id, version, page)?;
        m.ocr_corrections.remove(index);
        self.commit(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // A minimal self-authored valid PDF with no text layer and a one-pixel
    // raster image. This is a persistence test; actual recognition quality
    // is tested separately using a native Tesseract/PDFium fixture.
    fn scanned_fixture() -> Vec<u8> {
        let image = b"\x00";
        let mut objects=vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
            b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n".to_vec(),
        ];
        objects[3].extend_from_slice(image);
        objects[3].extend_from_slice(b"\nendstream");
        let stream = b"q 100 0 0 100 0 0 cm /Im0 Do Q\n";
        let mut content = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
        content.extend_from_slice(stream);
        content.extend_from_slice(b"endstream");
        objects.push(content);
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![];
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(object);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        pdf
    }
    fn assert_corrected(
        lib: &Library,
        id: &str,
        attachment: &Attachment,
        text: &str,
    ) -> Result<()> {
        let pages = lib.page_text(id, &attachment.id, attachment.version)?;
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].text, text);
        assert!(is_corrected_extractor(&pages[0].extractor));
        assert!(lib.search(text)?.iter().any(|i| i.id == id));
        let hits = lib.search_advanced(&SearchQuery {
            text: text.into(),
            ..Default::default()
        })?;
        assert!(hits.iter().any(
            |h| h.attachment_id.as_deref() == Some(attachment.id.as_str()) && h.page == Some(1)
        ));
        assert_eq!(
            fs::read(lib.verified_attachment_path(id, &attachment.id)?)?,
            scanned_fixture()
        );
        Ok(())
    }
    #[test]
    fn portable_revisioned_correction_survives_rebuild_archive_snapshot_and_reset() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("lib");
        let path = temp.path().join("scan.pdf");
        fs::write(&path, scanned_fixture())?;
        let mut lib = Library::open(&root)?;
        let id = lib.create("scanned document")?;
        lib.add_attachment(&id, &path)?;
        let a = lib.load(&id)?.attachments[0].clone();
        let mut machine = PageText {
            attachment_id: a.id.clone(),
            attachment_version: a.version,
            page: 1,
            text: "m1sread".into(),
            extractor: "tesseract-5.5.0".into(),
        };
        lib.store_page_text(&id, &machine)?;
        let corrected = PageText {
            text: "reviewedtoken".into(),
            extractor: format!(
                "{CORRECTED_EXTRACTOR}{}:{}:1",
                a.sha256,
                digest(&machine.text)
            ),
            ..machine.clone()
        };
        let mut stale_machine = corrected.clone();
        stale_machine.extractor = format!(
            "{CORRECTED_EXTRACTOR}{}:{}:1",
            a.sha256,
            digest("stale machine output")
        );
        assert!(lib.store_ocr_correction(&id, &stale_machine).is_err());
        let mut wrong_source = corrected.clone();
        wrong_source.extractor = format!(
            "{CORRECTED_EXTRACTOR}{}:{}:1",
            "ff".repeat(32),
            digest(&machine.text)
        );
        assert!(lib.store_ocr_correction(&id, &wrong_source).is_err());
        // Public page-text save route must publish the authoritative edit.
        lib.store_page_text(&id, &corrected)?;
        let first = lib.load(&id)?.ocr_corrections[0].clone();
        assert_eq!(first.page_text(), corrected);
        assert!(lib.store_ocr_correction(&id, &corrected).is_err());
        let mut revised = corrected.clone();
        revised.text = "durablecorrection".into();
        revised.extractor = format!(
            "{CORRECTED_EXTRACTOR}{}:{}:2",
            a.sha256,
            digest(&machine.text)
        );
        lib.store_ocr_correction(&id, &revised)?;
        machine.text = "automaticretry".into();
        lib.replace_page_text(&id, &a.id, a.version, &[machine.clone()])?;
        assert_corrected(&lib, &id, &a, "durablecorrection")?;
        lib.export_lit(&id, &temp.path().join("unit.lit"))?;
        lib.export_unit_directory(&id, &temp.path().join("unit-copy"))?;
        lib.export_library_snapshot(&temp.path().join("snapshot"))?;
        drop(lib);
        // Remove both caches completely, rather than only SQLite.
        fs::remove_file(root.join("library.sqlite"))?;
        for suffix in ["library.sqlite-wal", "library.sqlite-shm"] {
            if root.join(suffix).exists() {
                fs::remove_file(root.join(suffix))?;
            }
        }
        let indexes = root.join("indexes");
        if indexes.exists() {
            fs::remove_dir_all(&indexes)?;
        }
        let mut lib = Library::open(&root)?;
        lib.rebuild_index()?;
        assert_corrected(&lib, &id, &a, "durablecorrection")?;
        let mut imported = Library::open(temp.path().join("imported"))?;
        assert_eq!(imported.import_lit(&temp.path().join("unit.lit"))?, id);
        assert_corrected(&imported, &id, &a, "durablecorrection")?;
        let mut recovered = Library::open(temp.path().join("recovered"))?;
        assert_eq!(recovered.recover_unit(&temp.path().join("unit-copy"))?, id);
        assert_corrected(&recovered, &id, &a, "durablecorrection")?;
        // A damaged correction resource must not be treated as a verified unit.
        let exported = temp.path().join("unit-copy");
        let latest = recovered.load(&id)?.ocr_corrections[0].clone();
        fs::write(exported.join(&latest.relative_path), b"corrupt correction")?;
        let mut rejected = Library::open(temp.path().join("rejected"))?;
        assert!(rejected.recover_unit(&exported).is_err());
        assert!(rejected.list()?.is_empty());

        let restored = temp.path().join("restored");
        Library::restore_snapshot_new(&temp.path().join("snapshot"), &restored)?;
        let restored = Library::open(&restored)?;
        assert_corrected(&restored, &id, &a, "durablecorrection")?;
        assert!(lib
            .reset_ocr_correction(&id, &a.id, a.version, 1, 1)
            .is_err());
        lib.reset_ocr_correction(&id, &a.id, a.version, 1, 2)?;
        assert!(lib.load(&id)?.ocr_corrections.is_empty());
        assert!(lib.search("durablecorrection")?.is_empty());
        assert!(hash_unit_file(&lib.unit_path(&id)?, &first.relative_path).is_ok());
        assert_eq!(
            fs::read(lib.verified_attachment_path(&id, &a.id)?)?,
            scanned_fixture()
        );
        Ok(())
    }
}
