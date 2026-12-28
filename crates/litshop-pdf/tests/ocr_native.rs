use litshop_pdf::{
    ocr::{OcrCancellation, OcrConfig, OcrEngine, OcrOptions},
    PdfEngine,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

fn pdf(objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        bytes.extend_from_slice(obj);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref = bytes.len();
    let size = objects.len() + 1;
    bytes.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for n in offsets {
        bytes.extend_from_slice(format!("{n:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    bytes
}
fn digital_pdf() -> Vec<u8> {
    let text="BT /F1 28 Tf 50 680 Td (RESEARCH EVIDENCE 12345) Tj 0 -46 Td (LITERATURE OCR 67890) Tj ET\n";
    pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        format!("<< /Length {} >>\nstream\n{}endstream",text.len(),text).into_bytes(),
    ])
}
/// Turn the self-authored digital text page into a PDF containing only a
/// raster image object, as a scanned-paper test. No source text stream.
fn scan_pdf(raster: &litshop_pdf::RenderedPage) -> Vec<u8> {
    let rgb: Vec<u8> = raster
        .rgba
        .chunks_exact(4)
        .flat_map(|p| p[..3].iter().copied())
        .collect();
    let mut image=format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        raster.width,raster.height,rgb.len()).into_bytes();
    image.extend_from_slice(&rgb);
    image.extend_from_slice(b"\nendstream");
    let draw = "q 612 0 0 792 0 0 cm /Im1 Do Q\n";
    pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        image,
        format!("<< /Length {} >>\nstream\n{}endstream",draw.len(),draw).into_bytes(),
    ])
}
#[test]
#[ignore = "requires native PDFium and local Tesseract 5.x with eng pack"]
fn actual_scanned_pdf_ocr_and_native_text_skip_cache() {
    let exe = PathBuf::from(
        std::env::var_os("LIT_TESSERACT_PATH")
            .expect("set LIT_TESSERACT_PATH to trusted absolute tesseract executable"),
    );
    let mut cfg = OcrConfig::new(exe);
    if let Some(path) = std::env::var_os("LIT_TESSDATA_DIR") {
        cfg.tessdata_dir = Some(PathBuf::from(path));
    }
    let ocr = OcrEngine::new(cfg).unwrap();
    assert!(ocr.list_languages().unwrap().contains(&"eng".to_string()));
    let pdfium = PdfEngine::bind(None).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let digital = temp.path().join("digital.pdf");
    fs::write(&digital, digital_pdf()).unwrap();
    let original_digital = fs::read(&digital).unwrap();
    let raster = pdfium.render_page(&digital, 1, 1700).unwrap();
    let scan = temp.path().join("scan.pdf");
    fs::write(&scan, scan_pdf(&raster)).unwrap();
    let original_scan = fs::read(&scan).unwrap();
    assert!(pdfium.extract_text(&scan, 1).unwrap().trim().is_empty());
    let options = OcrOptions {
        dpi: 200,
        page_segmentation_mode: 6,
        ..Default::default()
    };
    let t = Instant::now();
    let scanned = ocr
        .ocr_pdf_page(&pdfium, &scan, 1, options.clone(), None)
        .unwrap();
    let cold = t.elapsed();
    let upper = scanned.text.to_ascii_uppercase();
    assert!(
        upper.contains("RESEARCH EVIDENCE")
            && upper.contains("12345")
            && upper.contains("LITERATURE OCR")
            && upper.contains("67890"),
        "{scanned:?}"
    );
    assert!(!scanned.skipped_existing_text && !scanned.cached);
    assert!(scanned.words.len() >= 6 && scanned.lines.len() == 2);
    assert!(scanned.mean_confidence.unwrap() > 75.0);
    for word in &scanned.words {
        assert!(word.rect.iter().all(|v| (0.0..=1.0).contains(v)));
    }
    let t = Instant::now();
    let cached = ocr
        .ocr_pdf_page(&pdfium, &scan, 1, options.clone(), None)
        .unwrap();
    let warm = t.elapsed();
    assert!(cached.cached);
    assert_eq!(cached.text, scanned.text);
    let t = Instant::now();
    let digital_result = ocr
        .ocr_pdf_page(&pdfium, &digital, 1, options.clone(), None)
        .unwrap();
    let skipped = t.elapsed();
    assert!(
        digital_result.skipped_existing_text
            && !digital_result.cached
            && digital_result.extractor.starts_with("pdfium-")
    );
    let force = OcrOptions {
        force: true,
        ..options.clone()
    };
    let t = Instant::now();
    let forced = ocr
        .ocr_pdf_page(&pdfium, &digital, 1, force.clone(), None)
        .unwrap();
    let force_time = t.elapsed();
    assert!(!forced.skipped_existing_text && forced.text.contains("12345"));
    assert_eq!(fs::read(&scan).unwrap(), original_scan);
    assert_eq!(fs::read(&digital).unwrap(), original_digital);
    println!("OCR Tesseract {} rendered {}x{} effective {:.1}DPI confidence {:.1}: cold {:.3}ms, cached {:.3}ms ({:.2}x); native text skip {:.3}ms, forced same-page OCR {:.3}ms",
        ocr.version(),scanned.image_width,scanned.image_height,scanned.effective_dpi,scanned.mean_confidence.unwrap(),
        cold.as_secs_f64()*1000.,warm.as_secs_f64()*1000.,cold.as_secs_f64()/warm.as_secs_f64(),
        skipped.as_secs_f64()*1000.,force_time.as_secs_f64()*1000.);
    // Exercise the real OCR output through the public authoritative library
    // correction path, then discard every derived index and recover .lit and
    // snapshot artifacts. The user-edit fixture appends a unique review token.
    {
        use litshop_core::{Library, PageText, SearchQuery};
        use litshop_pdf::ocr::OcrCorrection;
        let root = temp.path().join("ocr-library");
        let mut lib = Library::open(&root).unwrap();
        let id = lib.create("OCR scan source").unwrap();
        lib.add_attachment(&id, &scan).unwrap();
        let attachment = lib.load(&id).unwrap().attachments[0].clone();
        let machine = PageText {
            attachment_id: attachment.id.clone(),
            attachment_version: attachment.version,
            page: 1,
            text: scanned.text.clone(),
            extractor: scanned.extractor.clone(),
        };
        lib.store_page_text(&id, &machine).unwrap();
        let corrected = format!("{}\nverifiedtranscription", scanned.text.trim());
        let correction = OcrCorrection::new(
            attachment.id.clone(),
            attachment.version,
            attachment.sha256.clone(),
            1,
            &scanned.text,
            corrected.clone(),
        )
        .unwrap();
        let edited = PageText {
            text: corrected.clone(),
            extractor: correction.extractor().unwrap(),
            ..machine.clone()
        };
        lib.store_page_text(&id, &edited).unwrap();
        assert_eq!(
            lib.load(&id).unwrap().ocr_corrections[0].page_text(),
            edited
        );
        lib.replace_page_text(&id, &attachment.id, attachment.version, &[machine])
            .unwrap();
        let verify = |lib: &Library| {
            assert_eq!(
                lib.page_text(&id, &attachment.id, attachment.version)
                    .unwrap()[0],
                edited
            );
            assert_eq!(lib.search("verifiedtranscription").unwrap()[0].id, id);
            assert!(lib
                .search_advanced(&SearchQuery {
                    text: "verifiedtranscription".into(),
                    ..Default::default()
                })
                .unwrap()
                .iter()
                .any(
                    |h| h.attachment_id.as_deref() == Some(attachment.id.as_str())
                        && h.page == Some(1)
                ));
            assert_eq!(
                fs::read(lib.verified_attachment_path(&id, &attachment.id).unwrap()).unwrap(),
                original_scan
            );
        };
        verify(&lib);
        let packed = temp.path().join("ocr-review.lit");
        lib.export_lit(&id, &packed).unwrap();
        let snapshot = temp.path().join("ocr-snapshot");
        lib.export_library_snapshot(&snapshot).unwrap();
        drop(lib);
        for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
            let p = root.join(name);
            if p.exists() {
                fs::remove_file(p).unwrap();
            }
        }
        if root.join("indexes").exists() {
            fs::remove_dir_all(root.join("indexes")).unwrap();
        }
        let mut lib = Library::open(&root).unwrap();
        lib.rebuild_index().unwrap();
        verify(&lib);
        let mut recovered = Library::open(temp.path().join("ocr-imported")).unwrap();
        assert_eq!(recovered.import_lit(&packed).unwrap(), id);
        verify(&recovered);
        let rest = temp.path().join("ocr-restored");
        Library::restore_snapshot_new(&snapshot, &rest).unwrap();
        let restored = Library::open(rest).unwrap();
        verify(&restored);
        assert_eq!(fs::read(&scan).unwrap(), original_scan);
        println!("Authoritative actual OCR correction survives re-extraction, complete index deletion/rebuild, .lit import, snapshot restore; source bytes unchanged.");
    }
    // Exercise cancellation of actual OCR workflow on the authorized local
    // scan PNG, not an artificial shell or mocked OCR service.
    let png = temp.path().join("ocr-source.png");
    raster.write_png(&png).unwrap();
    let cancellation = OcrCancellation::default();
    let signal = cancellation.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        signal.cancel();
    });
    let t = Instant::now();
    let err = ocr.ocr_image(&png, force, Some(&cancellation)).unwrap_err();
    let elapsed = t.elapsed();
    worker.join().unwrap();
    assert!(err.to_string().contains("cancelled"), "{err:?}");
    assert!(
        elapsed < Duration::from_secs(5),
        "cancellation took {elapsed:?}"
    );
    println!(
        "Cancellation of local OCR workflow returned after {:.2}ms",
        elapsed.as_secs_f64() * 1000.
    );
}

fn mixed_index_pdf(scan: &litshop_pdf::RenderedPage) -> Vec<u8> {
    let rgb: Vec<u8> = scan
        .rgba
        .chunks_exact(4)
        .flat_map(|p| p[..3].iter().copied())
        .collect();
    fn image(w: u32, h: u32, rgb: Vec<u8>) -> Vec<u8> {
        let mut out=format!("<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",rgb.len()).into_bytes();
        out.extend_from_slice(&rgb);
        out.extend_from_slice(b"\nendstream");
        out
    }
    fn stream(s: &str) -> Vec<u8> {
        format!("<< /Length {} >>\nstream\n{s}endstream", s.len()).into_bytes()
    }
    pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 5 /Kids [3 0 R 6 0 R 9 0 R 10 0 R 13 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        stream("BT /F1 20 Tf 50 680 Td (NATIVE RESEARCH INDEX WITNESS 24680) Tj ET\n"),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 7 0 R >> >> /Contents 8 0 R >>".to_vec(),
        image(scan.width,scan.height,rgb),
        stream("q 612 0 0 792 0 0 cm /Im1 Do Q\n"),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /White 11 0 R >> >> /Contents 12 0 R >>".to_vec(),
        image(16,16,vec![255;16*16*3]),
        stream("q 612 0 0 792 0 0 cm /White Do Q\n"),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> /Contents 14 0 R >>".to_vec(),
        stream("0 0 0 RG 5 w 30 30 m 100 100 l S\n"),
    ])
}

#[test]
#[ignore = "requires trusted native PDFium and actual local Tesseract eng pack"]
fn actual_bounded_pdf_index_native_scanned_structural_empty_and_interruption() {
    use litshop_pdf::PdfIndexPageReceiptKind as K;
    use sha2::{Digest, Sha256};
    let exe = PathBuf::from(std::env::var_os("LIT_TESSERACT_PATH").expect("trusted path"));
    let mut cfg = OcrConfig::new(exe);
    if let Some(path) = std::env::var_os("LIT_TESSDATA_DIR") {
        cfg.tessdata_dir = Some(PathBuf::from(path));
    }
    let ocr = OcrEngine::new(cfg).unwrap();
    let opts = OcrOptions {
        dpi: 200,
        page_segmentation_mode: 6,
        ..Default::default()
    };
    let engine = ocr.index_identity(&opts).unwrap();
    assert!(engine.starts_with("tesseract-5.") && engine.contains(":sha256:"));
    assert_eq!(engine, ocr.index_identity(&opts).unwrap());
    let pdfium = PdfEngine::bind(None).unwrap();
    let d = tempfile::tempdir().unwrap();
    let digital = d.path().join("synthetic-text.pdf");
    fs::write(&digital, digital_pdf()).unwrap();
    let raster = pdfium.render_page(&digital, 1, 1500).unwrap();
    let path = d.path().join("mixed.pdf");
    let original = mixed_index_pdf(&raster);
    fs::write(&path, &original).unwrap();
    let sha = format!("{:x}", Sha256::digest(&original));
    let source = pdfium
        .inspect_index_source(&path, &sha, original.len() as u64)
        .unwrap();
    assert_eq!(source.page_count, 5);
    assert_eq!(source.reader, pdfium.index_runtime_identity().unwrap());
    assert!(source.reader.starts_with("pdfium-8179:sha256:"));
    let mut progress = vec![];
    let first = pdfium
        .extract_index_batch(&path, &source, 1, 2, 1024 * 1024, None, None, |n, t| {
            progress.push((n, t));
            Ok(())
        })
        .unwrap();
    assert_eq!(progress, vec![(0, 5), (1, 5), (2, 5)]);
    assert_eq!(
        first.pages.iter().map(|p| p.kind).collect::<Vec<_>>(),
        vec![K::NativeText, K::PendingOcr]
    );
    assert!(first.pages[0].text.contains("24680"));
    assert_eq!(first.pages[0].extractor, source.reader);
    assert!(first.pages[1].text.is_empty());
    assert_eq!(first.next_page, Some(3));
    let rest = pdfium
        .extract_index_batch(&path, &source, 3, 3, 1024 * 1024, None, None, |_, _| Ok(()))
        .unwrap();
    assert_eq!(
        rest.pages.iter().map(|p| p.kind).collect::<Vec<_>>(),
        vec![K::VerifiedEmpty, K::PendingOcr, K::PendingOcr]
    );
    assert!(rest.pages[0]
        .extractor
        .contains("zero_objects_zero_annotations_white_raster"));
    assert!(rest.pages[1].text.is_empty() && rest.pages[2].text.is_empty());
    assert_eq!(rest.next_page, None);
    let resumed = pdfium
        .extract_index_batch(
            &path,
            &source,
            1,
            3,
            1024 * 1024,
            Some((&ocr, &opts)),
            None,
            |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(
        resumed.pages.iter().map(|p| p.kind).collect::<Vec<_>>(),
        vec![K::NativeText, K::OcrText, K::VerifiedEmpty]
    );
    let scanned = resumed.pages[1].text.to_ascii_uppercase();
    assert!(
        scanned.contains("RESEARCH EVIDENCE")
            && scanned.contains("12345")
            && scanned.contains("67890"),
        "{scanned}"
    );
    let white = pdfium
        .extract_index_batch(
            &path,
            &source,
            4,
            1,
            1024 * 1024,
            Some((&ocr, &opts)),
            None,
            |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(white.pages[0].kind, K::PendingOcr);
    assert!(white.pages[0].extractor.contains("no-recognized-text"));
    assert!(white.pages[0].text.is_empty());
    // Force cancellation after the first processed receipt; no batch is
    // returned. Previously returned receipts are independent immutable data.
    let mut observed = vec![];
    assert!(pdfium
        .extract_index_batch(
            &path,
            &source,
            1,
            3,
            1024 * 1024,
            Some((&ocr, &opts)),
            None,
            |n, _| {
                observed.push(n);
                anyhow::ensure!(n < 1, "injected cancelled batch");
                Ok(())
            }
        )
        .is_err());
    assert_eq!(observed, vec![0, 1]);
    let cancel = OcrCancellation::default();
    cancel.cancel();
    assert!(pdfium
        .extract_index_batch(
            &path,
            &source,
            2,
            1,
            1024 * 1024,
            Some((&ocr, &opts)),
            Some(&cancel),
            |_, _| Ok(())
        )
        .is_err());
    assert!(pdfium
        .inspect_index_source(&path, &"00".repeat(32), original.len() as u64)
        .is_err());
    let mut forged = source.clone();
    forged.page_count += 1;
    assert!(pdfium
        .extract_index_batch(&path, &forged, 1, 1, 1024 * 1024, None, None, |_, _| Ok(()))
        .is_err());
    assert!(pdfium
        .extract_index_batch(&path, &source, 1, 1, 1, None, None, |_, _| Ok(()))
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    println!("Actual PDF durable batch: 5 exact pages; native text, real Tesseract OCR scan, structural empty, white image OCR no-text pending, vector page pending. Exact source SHA {sha}, PDFium {}, OCR engine/model identity {engine}; cancellation and wrong count/hash refused.",source.reader);
}
