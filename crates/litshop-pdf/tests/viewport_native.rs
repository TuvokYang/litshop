//! Native exact-source bounded viewport fixture. Generated synthetic PDFs
//! only, never a protected page or external source.
use anyhow::Result;
use litshop_pdf::viewport::{GEOMETRY_MAX_PAGES, VIEWPORT_MAX_BYTES};
use litshop_pdf::{PdfEngine, ViewportCancellation, ViewportPageRequest, ViewportSource};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};

fn fixture(path: &Path, pages: u32) -> Result<Vec<u8>> {fixture_padded(path,pages,0)}
fn fixture_padded(path:&Path,pages:u32,padding:usize)->Result<Vec<u8>>{
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::<usize>::new();
    fn obj(pdf: &mut Vec<u8>, offsets: &mut Vec<usize>, s: &str) -> Result<()> {
        offsets.push(pdf.len());
        write!(pdf, "{} 0 obj\n{s}\nendobj\n", offsets.len())?;
        Ok(())
    }
    obj(&mut pdf, &mut offsets, "<< /Type /Catalog /Pages 2 0 R >>")?;
    let kids = (0..pages)
        .map(|n| format!("{} 0 R", 4 + n * 2))
        .collect::<Vec<_>>()
        .join(" ");
    obj(
        &mut pdf,
        &mut offsets,
        &format!("<< /Type /Pages /Count {pages} /Kids [{kids}] >>"),
    )?;
    obj(
        &mut pdf,
        &mut offsets,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    )?;
    for n in 0..pages {
        let geo = match n % 4 {
            0 => "/MediaBox [0 0 220 300] /Rotate 0",
            1 => "/MediaBox [0 0 320 200] /Rotate 0",
            2 => "/MediaBox [10 5 230 125] /CropBox [25 20 210 110] /Rotate 90",
            _ => "/MediaBox [10 5 230 125] /CropBox [25 20 210 110] /Rotate 270",
        };
        let content = 5 + n * 2;
        obj(&mut pdf,&mut offsets,&format!("<< /Type /Page /Parent 2 0 R {geo} /Resources << /Font << /F1 3 0 R >> >> /Contents {content} 0 R >>"))?;
        let stream=format!("1 0 0 rg 40 35 50 20 re f\n0 0 0 rg BT /F1 10 Tf 35 80 Td (VIEWPORT PAGE {:04}) Tj ET\n",n+1);
        obj(
            &mut pdf,
            &mut offsets,
            &format!(
                "<< /Length {} >>\nstream\n{}endstream",
                stream.len(),
                stream
            ),
        )?;
    }
    // Legal PDF comments before the xref keep every object offset exact.
    for _ in 0..padding{pdf.extend_from_slice(b"% ..............................................................................................................................\n");}
    let pos = pdf.len();
    write!(pdf, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1)?;
    for offset in &offsets {
        writeln!(pdf, "{offset:010} 00000 n ")?;
    }
    write!(
        pdf,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{pos}\n%%EOF\n",
        offsets.len() + 1
    )?;
    fs::write(path, &pdf)?;
    Ok(pdf)
}
fn source(engine: &PdfEngine, path: &Path, bytes: &[u8]) -> Result<ViewportSource> {
    engine.inspect_viewport_source(
        path,
        &format!("{:x}", Sha256::digest(bytes)),
        bytes.len() as u64,
        None,
    )
}
fn request(page: u32, width: u32, include_text: bool) -> ViewportPageRequest {
    ViewportPageRequest {
        page,
        width,
        embedded_annotations: true,
        include_text,
    }
}

#[test]
#[ignore = "requires native PDFium"]
fn actual_viewport_geometry_batch_and_page_relative_anchor() -> Result<()> {
    let td = tempfile::tempdir()?;
    let path = td.path().join("mixed-native.pdf");
    let original = fixture(&path, 1000)?;
    let engine = PdfEngine::bind(None)?;
    let source = source(&engine, &path, &original)?;
    assert_eq!(source.page_count, 1000);
    let ordinary = engine.page_info(&path)?;
    let mut cursor = Some(1);
    let mut pages = Vec::new();
    while let Some(next) = cursor {
        let range =
            engine.viewport_geometry_range(&path, &source, next, GEOMETRY_MAX_PAGES, None)?;
        assert_eq!(range.source, source);
        assert_eq!(range.pages[0].page, next);
        assert!(range.pages.len() <= GEOMETRY_MAX_PAGES as usize);
        pages.extend(range.pages);
        cursor = range.next_page;
    }
    assert_eq!(pages, ordinary);
    assert!(pages[0].height_points > pages[0].width_points);
    assert!(pages[1].width_points > pages[1].height_points);
    assert_eq!(pages[2].rotation_degrees, 90);
    assert_eq!(pages[3].rotation_degrees, 270);
    let requests = [
        request(1, 480, false),
        request(3, 700, true),
        request(4, 700, false),
        request(501, 512, false),
        request(1000, 128, false),
    ];
    let mut progress = vec![];
    let batch = engine.render_viewport_batch(
        &path,
        &source,
        &requests,
        VIEWPORT_MAX_BYTES,
        None,
        |n, total| {
            progress.push((n, total));
            Ok(())
        },
    )?;
    assert_eq!(batch.source, source);
    assert_eq!(batch.pages.len(), requests.len());
    assert_eq!(
        progress,
        (0..=requests.len())
            .map(|n| (n, requests.len()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        batch.rgba_bytes,
        batch
            .pages
            .iter()
            .map(|p| p.raster.rgba.len())
            .sum::<usize>()
    );
    assert!(batch.rgba_bytes + batch.text_bytes <= VIEWPORT_MAX_BYTES);
    for (request, p) in requests.iter().zip(&batch.pages) {
        assert_eq!(&p.request, request);
        assert_eq!(p.geometry, ordinary[(request.page - 1) as usize]);
        let direct = engine.render_page_with_annotations(
            &path,
            request.page,
            request.width,
            request.embedded_annotations,
        )?;
        assert_eq!(
            (p.raster.width, p.raster.height),
            (direct.width, direct.height)
        );
        assert_eq!(p.raster.rgba, direct.rgba);
        if request.include_text {
            // Rotated/cropped extraction order/whitespace is PDFium's
            // actual result, not a guessed normalized text string.
            let direct_text = engine.extract_text(&path, request.page)?;
            assert!(
                !direct_text.trim().is_empty(),
                "fixture active page has no text"
            );
            println!("active rotated page actual native text: {:?}", direct_text);
            assert_eq!(p.text.as_deref(), Some(direct_text.as_str()));
            assert!(p.text_warning.is_none());
        } else {
            assert!(p.text.is_none());
        }
    }
    // Actual red rectangle's visible raster, on the cropped rotated page,
    // must match the existing native absolute-point conversion precisely.
    let p = &batch.pages[1].raster;
    let anchor = engine.anchor_from_pdf_points(
        &path,
        3,
        &[[40., 35., 90., 55.]],
        Some("viewport source".into()),
    )?;
    let mut pixel = [p.width, p.height, 0, 0];
    for (i, c) in p.rgba.chunks_exact(4).enumerate() {
        if c[0] > 200 && c[1] < 40 && c[2] < 40 {
            let x = i as u32 % p.width;
            let y = i as u32 / p.width;
            pixel[0] = pixel[0].min(x);
            pixel[1] = pixel[1].min(y);
            pixel[2] = pixel[2].max(x + 1);
            pixel[3] = pixel[3].max(y + 1);
        }
    }
    assert!(pixel[0] < pixel[2] && pixel[1] < pixel[3]);
    let normalized = [
        pixel[0] as f32 / p.width as f32,
        pixel[1] as f32 / p.height as f32,
        pixel[2] as f32 / p.width as f32,
        pixel[3] as f32 / p.height as f32,
    ];
    for (a, b) in anchor.rect.into_iter().zip(normalized) {
        assert!(
            (a - b).abs() < 0.008,
            "anchor vs actual rotated visible viewport pixels"
        );
    }
    assert_eq!(fs::read(&path)?, original);
    println!("Actual viewport 1000 geometry pages, {} rendered pages, {} RGBA bytes, exact raster equality and rotated source anchor",batch.pages.len(),batch.rgba_bytes);
    Ok(())
}
#[test]
#[ignore = "requires native PDFium"]
fn actual_viewport_fails_closed_on_budget_cancellation_and_same_stat_tamper() -> Result<()> {
    let td = tempfile::tempdir()?;
    let path = td.path().join("synthetic.pdf");
    let original = fixture(&path, 200)?;
    let engine = PdfEngine::bind(None)?;
    let source = source(&engine, &path, &original)?;
    let requests = [request(1, 620, false), request(2, 620, false)];
    let mut called = false;
    assert!(engine
        .render_viewport_batch(&path, &source, &requests, 4096, None, |_, _| {
            called = true;
            Ok(())
        })
        .is_err());
    assert!(
        !called,
        "budget must be rejected before any native render progress"
    );
    assert!(engine
        .render_viewport_batch(
            &path,
            &source,
            &[request(1, 128, false), request(1, 256, false)],
            VIEWPORT_MAX_BYTES,
            None,
            |_, _| Ok(())
        )
        .is_err());
    assert!(engine
        .render_viewport_batch(
            &path,
            &source,
            &[request(201, 128, false)],
            VIEWPORT_MAX_BYTES,
            None,
            |_, _| Ok(())
        )
        .is_err());
    assert!(engine
        .viewport_geometry_range(&path, &source, 201, 20, None)
        .is_err());
    let mut stale = source.clone();
    stale.page_count -= 1;
    assert!(engine
        .viewport_geometry_range(&path, &stale, 1, 10, None)
        .is_err());
    let cancel = ViewportCancellation::default();
    cancel.cancel();
    assert!(engine
        .viewport_geometry_range(&path, &source, 1, 10, Some(&cancel))
        .is_err());
    let cancel = ViewportCancellation::default();
    let mut seen = vec![];
    assert!(engine
        .render_viewport_batch(
            &path,
            &source,
            &requests,
            VIEWPORT_MAX_BYTES,
            Some(&cancel),
            |n, _| {
                seen.push(n);
                if n == 1 {
                    cancel.cancel();
                }
                Ok(())
            }
        )
        .is_err());
    assert_eq!(seen, vec![0, 1]);
    // Warm the existing stat-keyed PDF cache before changing same-size,
    // same-mtime bytes. Fresh viewport must never reuse that stale bitmap.
    let _ = engine.render_page_shared(&path, 1, 620, true)?;
    let modified = fs::metadata(&path)?.modified()?;
    let mut changed = original.clone();
    let marker = b"VIEWPORT PAGE 0001";
    let pos = changed
        .windows(marker.len())
        .position(|w| w == marker)
        .unwrap();
    changed[pos] = b'X';
    let replace = |bytes: &[u8]| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        file.set_times(fs::FileTimes::new().set_modified(modified))?;
        assert_eq!(fs::metadata(&path)?.len(), original.len() as u64);
        assert_eq!(fs::metadata(&path)?.modified()?, modified);
        Ok(())
    };
    replace(&changed)?;
    assert!(engine
        .render_viewport_batch(
            &path,
            &source,
            &requests,
            VIEWPORT_MAX_BYTES,
            None,
            |_, _| Ok(())
        )
        .is_err());
    assert!(engine
        .viewport_geometry_range(&path, &source, 1, 20, None)
        .is_err());
    replace(&original)?;
    let result = engine.render_viewport_batch(
        &path,
        &source,
        &requests,
        VIEWPORT_MAX_BYTES,
        None,
        |_, _| Ok(()),
    )?;
    assert_eq!(result.pages.len(), 2);
    assert_eq!(fs::read(&path)?, original);
    println!("Actual viewport rejected byte budget, duplicate/stale ordinals, cooperative cancellation and same-size/same-mtime altered source; original restored exactly");
    Ok(())
}


#[test]
#[ignore = "requires native PDFium"]
fn actual_large_pdf_first_viewport_uses_single_bound_operation()->Result<()>{
    use std::time::Instant;
    let td=tempfile::tempdir()?;
    let path=td.path().join("large.pdf");
    let original=fixture_padded(&path,1000,256*1024)?;
    let sha=format!("{:x}",Sha256::digest(&original));
    let bytes=original.len() as u64;
    let engine=PdfEngine::bind(None)?;
    let start=Instant::now();
    let old_source=engine.inspect_viewport_source(&path,&sha,bytes,None)?;
    let geometry=engine.viewport_geometry_range(&path,&old_source,1,512,None)?;
    assert_eq!(geometry.pages.len(),512);
    let old=engine.render_viewport_batch(&path,&old_source,&[request(7,850,true)],VIEWPORT_MAX_BYTES,None,|_,_|Ok(()))?;
    let old_elapsed=start.elapsed();
    let start=Instant::now();
    let (focus,new)=engine.render_reader_viewport(&path,&sha,bytes,None,7,850,false,false,None)?;
    let new_elapsed=start.elapsed();
    assert_eq!(focus,7);
    assert_eq!(new.source,old.source);
    assert_eq!(new.pages[0].geometry,old.pages[0].geometry);
    assert_eq!(new.pages[0].text,old.pages[0].text);
    assert_eq!(new.pages[0].raster.rgba,old.pages[0].raster.rgba);
    assert!(new.pages.len()<=2);
    assert!(engine.render_reader_viewport(&path,&sha,bytes,Some(&ViewportSource{page_count:999,..new.source.clone()}),7,850,false,false,None).is_err());
    let cancel=ViewportCancellation::default();cancel.cancel();
    assert!(engine.render_reader_viewport(&path,&sha,bytes,None,7,850,false,false,Some(&cancel)).is_err());
    let mut modified=original.clone();modified[48]^=1;
    fs::write(&path,&modified)?;
    assert!(engine.render_reader_viewport(&path,&sha,bytes,None,7,850,false,false,None).is_err());
    fs::write(&path,&original)?;
    println!("native PDF {} bytes, 1000 pages, legacy geometry/viewport {:?}, fused viewport {:?}",bytes,old_elapsed,new_elapsed);
    Ok(())
}
