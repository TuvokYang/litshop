//! Actual native/Core matched bounded receipt profiling on synthetic
//! medium and large PDFs. Opt-in, never a whole-product speed assertion.
use anyhow::{ensure, Context, Result};
use litshop_core::{
    Library, PageText, PdfIndexOptions, PdfPageReceipt, PdfPageReceiptKind, SearchHit, SearchKind,
    SearchQuery,
};
use litshop_pdf::{
    ocr::{OcrCancellation, OcrCorrection},
    PdfEngine, PdfIndexPageReceiptKind,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn fixture(path: &Path, pages: u32, edge: u32) -> Result<()> {
    ensure!(
        (1..=256).contains(&pages) && (1..=512).contains(&edge),
        "fixture bounds"
    );
    let mut out = File::create(path)?;
    out.write_all(b"%PDF-1.4\n%\xff\xff\xff\xff\n")?;
    let mut offsets = vec![0u64];
    fn obj(out: &mut File, offsets: &mut Vec<u64>, body: &[u8]) -> Result<()> {
        let id = offsets.len();
        offsets.push(out.stream_position()?);
        write!(out, "{id} 0 obj\n")?;
        out.write_all(body)?;
        out.write_all(b"\nendobj\n")?;
        Ok(())
    }
    obj(&mut out, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>")?;
    let kids = (0..pages)
        .map(|n| format!("{} 0 R", 4 + 3 * n))
        .collect::<Vec<_>>()
        .join(" ");
    obj(
        &mut out,
        &mut offsets,
        format!("<< /Type /Pages /Count {pages} /Kids [{kids}] >>").as_bytes(),
    )?;
    obj(
        &mut out,
        &mut offsets,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    )?;
    for n in 0..pages {
        let page = 4 + 3 * n;
        let content = page + 1;
        let image = page + 2;
        obj(&mut out,&mut offsets,format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> /XObject << /Im {image} 0 R >> >> /Contents {content} 0 R >>").as_bytes())?;
        let text=format!("BT /F1 18 Tf 45 700 Td (PROFILEWITNESS{:04} synthetic literature) Tj ET\nq 200 0 0 200 45 300 cm /Im Do Q\n",n+1);
        obj(
            &mut out,
            &mut offsets,
            format!("<< /Length {} >>\nstream\n{text}endstream", text.len()).as_bytes(),
        )?;
        // Genuine image object, deterministic self-authored pixel pattern.
        // No external media, no dependence on a lossy compressor; representative
        // larger source bytes must be included in every exact SHA check.
        let len = edge as usize * edge as usize * 3;
        let mut body=format!("<< /Type /XObject /Subtype /Image /Width {edge} /Height {edge} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {len} >>\nstream\n").into_bytes();
        body.reserve(len + 16);
        for y in 0..edge {
            for x in 0..edge {
                let v = (x.wrapping_mul(29) ^ y.wrapping_mul(13) ^ n.wrapping_mul(73)) as u8;
                body.extend_from_slice(&[v, v.rotate_left(2), v.rotate_left(5)]);
            }
        }
        body.extend_from_slice(b"\nendstream");
        obj(&mut out, &mut offsets, &body)?;
    }
    let xref = out.stream_position()?;
    writeln!(out, "xref\n0 {}\n0000000000 65535 f ", offsets.len())?;
    for offset in offsets.iter().skip(1) {
        writeln!(out, "{offset:010} 00000 n ")?;
    }
    write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len()
    )?;
    out.sync_all()?;
    Ok(())
}
fn hash(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut digest = Sha256::new();
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn copy_tree(src: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let to = dest.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else if e.file_type()?.is_file() {
            fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}
fn quantile(values: &[f64], q: f64) -> f64 {
    let mut vals = values.to_vec();
    vals.sort_by(f64::total_cmp);
    vals[((vals.len() - 1) as f64 * q).ceil() as usize]
}
#[derive(Serialize)]
struct Phase {
    total_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
}
fn phase(samples: &[f64]) -> Phase {
    Phase {
        total_ms: samples.iter().sum(),
        p50_ms: quantile(samples, 0.5),
        p95_ms: quantile(samples, 0.95),
    }
}
#[derive(Serialize)]
struct Trial {
    mode: &'static str,
    pages: u32,
    source_bytes: u64,
    batch_pages: u32,
    step_count: usize,
    prepare_ms: f64,
    adapter_prechecks: Phase,
    reader_batch: Phase,
    core_commit: Phase,
    total: Phase,
    peak_rss_kib: Option<u64>,
    exact_source_sha256: String,
    query_hits_sha256: String,
}
fn rss_kib() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix("VmHWM:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}
fn to_core(p: litshop_pdf::PdfIndexPageReceipt) -> PdfPageReceipt {
    use PdfIndexPageReceiptKind as K;
    let kind = match p.kind {
        K::NativeText => PdfPageReceiptKind::NativeText,
        K::OcrText => PdfPageReceiptKind::OcrText,
        K::VerifiedEmpty => PdfPageReceiptKind::VerifiedEmpty,
        K::PendingOcr => PdfPageReceiptKind::PendingOcr,
        K::RuntimeUnavailable => PdfPageReceiptKind::RuntimeUnavailable,
    };
    PdfPageReceipt {
        page: p.page,
        text: p.text,
        kind,
        extractor: p.extractor,
    }
}
fn query(lib: &Library, pages: u32) -> Result<Vec<SearchHit>> {
    let mut out = vec![];
    for page in [1, pages / 2, pages] {
        let q = SearchQuery {
            text: format!("PROFILEWITNESS{page:04}"),
            kinds: vec![SearchKind::PdfPage],
            ..Default::default()
        };
        let hits = lib.search_advanced(&q)?;
        ensure!(
            hits.len() == 1 && hits[0].page == Some(page),
            "exact native PDF hit absent"
        );
        out.extend(hits);
    }
    Ok(out)
}
fn trial(
    root: &Path,
    unit: &str,
    aid: &str,
    pdf: &PdfEngine,
    pages: u32,
    batch_pages: u32,
    baseline: bool,
) -> Result<(Trial, Vec<SearchHit>)> {
    let mut lib = Library::open(root)?;
    let m = lib.load(unit)?;
    let a = m
        .attachments
        .iter()
        .find(|a| a.id == aid)
        .context("fixture attachment missing")?;
    let t = Instant::now();
    // Compare baseline adapter pre-flight checks against the candidate
    // scoped path and reader proof. BOTH reader and Core still perform all
    // independent source hash verification before/after/at commit.
    let path = if baseline {
        lib.verified_attachment_path(unit, aid)?
    } else {
        lib.attachment_path(unit, aid)?
    };
    let pre_reader = if baseline {
        Some(pdf.index_runtime_identity()?)
    } else {
        None
    };
    let source = pdf.inspect_index_source(&path, &a.sha256, a.size)?;
    ensure!(
        source.page_count == pages && pre_reader.as_ref().is_none_or(|v| *v == source.reader),
        "exact page count/runtime"
    );
    let mut cursor = lib.start_pdf_index(
        unit,
        aid,
        a.version,
        pages,
        PdfIndexOptions {
            reader: source.reader.clone(),
            ocr: None,
        },
    )?;
    let prepare_ms = ms(t);
    let mut pre = vec![];
    let mut native = vec![];
    let mut commit = vec![];
    let mut total = vec![];
    while let Some(c) = cursor {
        let step_start = Instant::now();
        let t = Instant::now();
        if baseline {
            ensure!(
                pdf.index_runtime_identity()? == c.options.reader,
                "baseline runtime precheck differs"
            );
        }
        let limit = lib.pdf_index_batch_limit(&c, batch_pages)?;
        let path = if baseline {
            lib.verified_attachment_path(unit, aid)?
        } else {
            lib.attachment_path(unit, aid)?
        };
        pre.push(ms(t));
        let t = Instant::now();
        let batch = pdf.extract_index_batch(
            &path,
            &source,
            c.next_page,
            limit,
            16 * 1024 * 1024,
            None,
            None,
            |_, _| Ok(()),
        )?;
        ensure!(
            batch.source == source
                && batch.ocr_engine_identity.is_none()
                && batch
                    .pages
                    .iter()
                    .all(|p| p.kind == PdfIndexPageReceiptKind::NativeText),
            "exact native receipt identity"
        );
        native.push(ms(t));
        let t = Instant::now();
        let rows = batch.pages.into_iter().map(to_core).collect::<Vec<_>>();
        let p = lib.advance_pdf_index(&c, &rows)?;
        commit.push(ms(t));
        total.push(ms(step_start));
        cursor = p.next;
    }
    let coverage = lib.index_source_coverage_summary()?;
    ensure!(
        coverage.source_coverage_complete,
        "profile PDF falsely incomplete"
    );
    let hits = query(&lib, pages)?;
    lib.verify_unit(unit)?;
    ensure!(
        lib.load(unit)? == m && hash(&path)? == a.sha256,
        "profile mutated source authority"
    );
    let query_hits_sha256 = format!("{:x}", Sha256::digest(serde_json::to_vec(&hits)?));
    Ok((
        Trial {
            mode: if baseline {
                "baseline_adapter"
            } else {
                "candidate_adapter"
            },
            pages,
            source_bytes: a.size,
            batch_pages,
            step_count: total.len(),
            prepare_ms,
            adapter_prechecks: phase(&pre),
            reader_batch: phase(&native),
            core_commit: phase(&commit),
            total: phase(&total),
            peak_rss_kib: rss_kib(),
            exact_source_sha256: a.sha256.clone(),
            query_hits_sha256,
        },
        hits,
    ))
}
#[test]
#[ignore = "actual pinned PDFium medium/large native receipt profile; opt-in"]
fn actual_medium_large_durable_receipt_profile() -> Result<()> {
    let pdf = PdfEngine::bind(None)?;
    let base = std::env::var_os("LIT_PROFILE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let d = tempfile::Builder::new()
        .prefix("lit-pdf-profile-")
        .tempdir_in(base)?;
    let workloads = [(64, 256), (128, 384)];
    let batch_pages = std::env::var("LIT_PDF_PROFILE_BATCH")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(16);
    for (pages, edge) in workloads {
        let folder = d.path().join(format!("pages-{pages}"));
        fs::create_dir_all(&folder)?;
        let original = folder.join("synthetic-image-native.pdf");
        fixture(&original, pages, edge)?;
        let template = folder.join("template");
        let mut lib = Library::open(&template)?;
        let unit = lib.create("Synthetic receipt profiling source")?;
        lib.add_attachment(&unit, &original)?;
        let aid = lib.load(&unit)?.attachments[0].id.clone();
        drop(lib);
        let baseline = folder.join("baseline");
        let candidate = folder.join("candidate");
        copy_tree(&template, &baseline)?;
        copy_tree(&template, &candidate)?;
        let (b, h1) = trial(&baseline, &unit, &aid, &pdf, pages, batch_pages, true)?;
        let (c, h2) = trial(&candidate, &unit, &aid, &pdf, pages, batch_pages, false)?;
        ensure!(
            h1 == h2
                && b.query_hits_sha256 == c.query_hits_sha256
                && b.exact_source_sha256 == c.exact_source_sha256,
            "matched adapter output differs"
        );
        println!("{}", serde_json::to_string(&b)?);
        println!("{}", serde_json::to_string(&c)?);
        // Cancellation responsiveness at a fixed 10ms signal during the
        // exact proof stage. Compare this same binary/profile before/after
        // cancellable chunk hashing; no weakening of source proof.
        let source =
            pdf.inspect_index_source(&original, &hash(&original)?, fs::metadata(&original)?.len())?;
        let cancel = OcrCancellation::default();
        let signal = cancel.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            signal.cancel();
        });
        let t = Instant::now();
        let err = pdf
            .extract_index_batch(
                &original,
                &source,
                1,
                batch_pages,
                16 * 1024 * 1024,
                None,
                Some(&cancel),
                |_, _| Ok(()),
            )
            .expect_err("cancelled batch must produce no receipt");
        worker.join().unwrap();
        ensure!(
            format!("{err:#}").contains("cancel"),
            "unexpected cancel error: {err:#}"
        );
        println!(
            "cancel_signal_ms=10 return_ms={:.3} pages={pages} source_bytes={}",
            ms(t),
            source.bytes
        );
        // Actual authoritative correction on indexed native text; reset
        // derived projection and verify the user correction is still a
        // searchable authority, not a machine receipt replacement.
        let mut l = Library::open(&candidate)?;
        let m = l.load(&unit)?;
        let a = &m.attachments[0];
        let page = pages / 2;
        let current = l
            .page_text(&unit, &aid, a.version)?
            .into_iter()
            .find(|p| p.page == page)
            .context("profile page cache missing")?;
        let corrected = format!("{} humanprofilecorrectionomega", current.text);
        let correction = OcrCorrection::new(
            aid.clone(),
            a.version,
            a.sha256.clone(),
            page,
            &current.text,
            corrected.clone(),
        )?;
        l.store_ocr_correction(
            &unit,
            &PageText {
                attachment_id: aid.clone(),
                attachment_version: a.version,
                page,
                text: corrected,
                extractor: correction.extractor()?,
            },
        )?;
        l.reset_pdf_index(&unit, &aid, a.version)?;
        let hit = l.search_advanced(&SearchQuery {
            text: "humanprofilecorrectionomega".into(),
            kinds: vec![SearchKind::PdfPage],
            ..Default::default()
        })?;
        ensure!(
            hit.len() == 1 && hit[0].page == Some(page) && hash(&original)? == source.sha256,
            "authoritative correction/reset integrity"
        );
        l.verify_unit(&unit)?;
    }
    Ok(())
}

#[test]
#[ignore = "actual pinned PDFium matched source hash cancellation profile; opt-in"]
fn actual_cancellable_hash_medium_large() -> Result<()> {
    let pdf = PdfEngine::bind(None)?;
    let base = std::env::var_os("LIT_PROFILE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let d = tempfile::Builder::new()
        .prefix("lit-pdf-cancel-profile-")
        .tempdir_in(base)?;
    for (pages, edge) in [(64, 256), (128, 384)] {
        let path = d.path().join(format!("fixture-{pages}.pdf"));
        fixture(&path, pages, edge)?;
        let digest = hash(&path)?;
        let source = pdf.inspect_index_source(&path, &digest, fs::metadata(&path)?.len())?;
        let signal = OcrCancellation::default();
        let worker_signal = signal.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            worker_signal.cancel();
        });
        let t = Instant::now();
        let err = pdf
            .extract_index_batch(
                &path,
                &source,
                1,
                16,
                16 * 1024 * 1024,
                None,
                Some(&signal),
                |_, _| Ok(()),
            )
            .expect_err("cancelled hash cannot publish a receipt");
        let returned = ms(t);
        worker.join().unwrap();
        ensure!(
            format!("{err:#}").contains("cancel"),
            "unexpected cancellation error {err:#}"
        );
        let actual = pdf.extract_index_batch(
            &path,
            &source,
            1,
            16,
            16 * 1024 * 1024,
            None,
            None,
            |_, _| Ok(()),
        )?;
        ensure!(
            actual.pages.len() == 16
                && actual.pages[0].text.contains("PROFILEWITNESS0001")
                && actual.source == source
                && actual.next_page == Some(17),
            "actual bounded successful receipt differs"
        );
        ensure!(hash(&path)? == digest, "source changed");
        // Deliberately corrupt a disposable same-length copy. Exact
        // SHA verification must still refuse it despite fast cancellation.
        let altered = d.path().join(format!("altered-{pages}.pdf"));
        fs::copy(&path, &altered)?;
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&altered)?;
        file.seek(std::io::SeekFrom::Start(8192))?;
        let mut byte = [0u8];
        file.read_exact(&mut byte)?;
        file.seek(std::io::SeekFrom::Start(8192))?;
        byte[0] ^= 1;
        file.write_all(&byte)?;
        file.sync_all()?;
        drop(file);
        ensure!(
            fs::metadata(&altered)?.len() == source.bytes
                && pdf
                    .extract_index_batch(
                        &altered,
                        &source,
                        1,
                        1,
                        16 * 1024 * 1024,
                        None,
                        None,
                        |_, _| Ok(())
                    )
                    .is_err(),
            "same-length corrupt source accepted"
        );
        println!("cancel_signal_ms=10 return_ms={returned:.3} pages={pages} source_bytes={} exact_source_sha256={digest} successful_native_batch=16 corrupted_same_size_rejected=true",source.bytes);
    }
    Ok(())
}
