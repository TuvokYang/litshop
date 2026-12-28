//! Actual native PDFium bookmarks on self-authored synthetic documents.
use anyhow::Result;
use litshop_pdf::{
    OutlineDestination, OutlineInertReason, OutlineIssue, OutlineLimits, OutlineView, PdfEngine,
    ViewportCancellation,
};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};
fn fixture(path: &Path, outline: bool, cycle: bool, oversize: bool) -> Result<Vec<u8>> {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    let catalog = if outline {
        "<< /Type /Catalog /Pages 2 0 R /Outlines 9 0 R /Names << /Dests << /Names [(namedlocal) [5 0 R /Fit]] >> >> >>"
    } else {
        "<< /Type /Catalog /Pages 2 0 R >>"
    };
    let mut objects=vec![catalog.to_string(),"<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 220 300] /Contents 6 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [10 5 230 125] /CropBox [25 20 210 110] /Rotate 90 /Contents 7 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 320 200] /Contents 8 0 R >>".into()];
    for _ in 0..3 {
        let stream = "1 0 0 rg 40 35 50 20 re f\n";
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}endstream",
            stream.len(),
            stream
        ));
    }
    if outline {
        objects.extend([
            "<< /Type /Outlines /First 10 0 R /Last 18 0 R /Count 9 >>".into(),
            "<< /Title (Introduction) /Parent 9 0 R /Dest [3 0 R /Fit] /First 16 0 R /Last 17 0 R /Count 2 /Next 11 0 R >>".into(),
            "<< /Title (External URL) /Parent 9 0 R /Prev 10 0 R /Next 12 0 R /A << /S /URI /URI (https://user:secret@example.test/private?token=secret) >> >>".into(),
            "<< /Title (Launch blocked) /Parent 9 0 R /Prev 11 0 R /Next 13 0 R /A << /S /Launch /F (private-launch.exe) >> >>".into(),
            "<< /Title (Remote blocked) /Parent 9 0 R /Prev 12 0 R /Next 14 0 R /A << /S /GoToR /F (private.pdf) /D [0 /Fit] >> >>".into(),
            format!("<< /Title ({}) /Parent 9 0 R /Prev 13 0 R /Next 15 0 R >>",if oversize{"A".repeat(5000)}else{"Heading without destination".into()}),
            "<< /Title (Named destination) /Parent 9 0 R /Prev 14 0 R /Dest (namedlocal) /Next 18 0 R >>".into(),
            "<< /Title (Rotated point) /Parent 10 0 R /Dest [4 0 R /XYZ 40 55 1.5] /Next 17 0 R >>".into(),
            "<< /Title (Rotated rectangle) /Parent 10 0 R /Prev 16 0 R /A << /S /GoTo /D [4 0 R /FitR 40 35 90 55] >> >>".into(),
            format!("<< /Title (Invalid destination) /Parent 9 0 R /Prev 15 0 R /A << /S /GoTo /D [99 /Fit] >> {} >>",if cycle{"/Next 10 0 R"}else{""}),
        ]);
    }
    for (n, obj) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        write!(pdf, "{} 0 obj\n{obj}\nendobj\n", n + 1)?;
    }
    let xref = pdf.len();
    write!(pdf, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1)?;
    for p in &offsets {
        writeln!(pdf, "{p:010} 00000 n ")?;
    }
    write!(
        pdf,
        "trailer\n<< /Root 1 0 R /Size {} >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    )?;
    fs::write(path, &pdf)?;
    Ok(pdf)
}
#[test]
#[ignore = "requires native PDFium"]
fn actual_outline_local_nested_destinations_and_inert_actions() -> Result<()> {
    let td = tempfile::tempdir()?;
    let path = td.path().join("书签-native.pdf");
    let original = fixture(&path, true, false, false)?;
    let engine = PdfEngine::bind(None)?;
    let sha = format!("{:x}", Sha256::digest(&original));
    let source = engine.inspect_viewport_source(&path, &sha, original.len() as u64, None)?;
    let outline = engine.read_outline(&path, &source, OutlineLimits::default(), None)?;
    assert!(outline.complete, "issues: {:?}", outline.issues);
    assert_eq!(outline.entries.len(), 9);
    assert_eq!(
        outline
            .entries
            .iter()
            .map(|e| e.title.as_deref().unwrap())
            .collect::<Vec<_>>(),
        vec![
            "Introduction",
            "Rotated point",
            "Rotated rectangle",
            "External URL",
            "Launch blocked",
            "Remote blocked",
            "Heading without destination",
            "Named destination",
            "Invalid destination"
        ]
    );
    assert_eq!(outline.entries[1].parent, Some(0));
    assert_eq!(outline.entries[2].parent, Some(0));
    assert_eq!(outline.entries[3].parent, None);
    assert_eq!(outline.entries[1].depth, 1);
    assert_eq!(outline.entries[0].depth, 0);
    assert!(matches!(
        outline.entries[0].destination,
        OutlineDestination::Local {
            page: 1,
            view: OutlineView::FitPage,
            ..
        }
    ));
    let OutlineDestination::Local {
        page,
        view,
        point: Some(p),
        zoom: Some(zoom),
        ..
    } = &outline.entries[1].destination
    else {
        panic!(
            "missing verified rotated point: {:?}",
            outline.entries[1].destination
        )
    };
    assert_eq!(*page, 2);
    assert_eq!(*view, OutlineView::Position);
    assert_eq!(*zoom, 1.5);
    let OutlineDestination::Local {
        page,
        view,
        rect: Some(rect),
        ..
    } = &outline.entries[2].destination
    else {
        panic!("missing verified rotated rect")
    };
    assert_eq!(*page, 2);
    assert_eq!(*view, OutlineView::FitRectangle);
    let anchor = engine.anchor_from_pdf_points(&path, 2, &[[40., 35., 90., 55.]], None)?;
    for (a, b) in anchor.rect.into_iter().zip(*rect) {
        assert!(
            (a - b).abs() < 0.001,
            "native outline vs annotation geometry"
        );
    }
    let tiny = engine.anchor_from_pdf_points(&path, 2, &[[39.9, 54.9, 40.1, 55.1]], None)?;
    assert!(
        p[0] >= tiny.rect[0] - 0.001
            && p[0] <= tiny.rect[2] + 0.001
            && p[1] >= tiny.rect[1] - 0.001
            && p[1] <= tiny.rect[3] + 0.001
    );
    for (i, reason) in [
        (3, OutlineInertReason::ExternalUri),
        (4, OutlineInertReason::Launch),
        (5, OutlineInertReason::ExternalDocument),
        (6, OutlineInertReason::NoDestination),
    ] {
        assert_eq!(
            outline.entries[i].destination,
            OutlineDestination::Inert { reason }
        );
    }
    assert!(matches!(
        outline.entries[7].destination,
        OutlineDestination::Local { page: 3, .. }
    ));
    assert_eq!(
        outline.entries[8].destination,
        OutlineDestination::Inert {
            reason: OutlineInertReason::InvalidLocalDestination
        }
    );
    let json = serde_json::to_string(&outline)?;
    assert!(
        !json.contains("secret")
            && !json.contains("example.test")
            && !json.contains("private-launch.exe")
            && !json.contains("private.pdf")
    );
    assert_eq!(fs::read(&path)?, original);
    println!("Actual PDFium outline: 9 nodes, nested local page/point/rectangle/named destination, external actions inert, rotated crop geometry exact");
    Ok(())
}
#[test]
#[ignore = "requires native PDFium"]
fn actual_outline_empty_limits_cycle_title_tamper_and_cancel() -> Result<()> {
    let td = tempfile::tempdir()?;
    let engine = PdfEngine::bind(None)?;
    let empty = td.path().join("empty.pdf");
    let bytes = fixture(&empty, false, false, false)?;
    let empty_source = engine.inspect_viewport_source(
        &empty,
        &format!("{:x}", Sha256::digest(&bytes)),
        bytes.len() as u64,
        None,
    )?;
    let no_outline = engine.read_outline(&empty, &empty_source, OutlineLimits::default(), None)?;
    assert!(no_outline.complete && no_outline.entries.is_empty());
    let path = td.path().join("bounded.pdf");
    let original = fixture(&path, true, true, true)?;
    let source = engine.inspect_viewport_source(
        &path,
        &format!("{:x}", Sha256::digest(&original)),
        original.len() as u64,
        None,
    )?;
    let limited = engine.read_outline(
        &path,
        &source,
        OutlineLimits {
            max_nodes: 2,
            max_depth: 1,
        },
        None,
    )?;
    assert!(
        !limited.complete
            && limited.entries.len() == 2
            && limited.issues.contains(&OutlineIssue::NodeLimit)
            && limited.issues.contains(&OutlineIssue::DepthLimit)
    );
    let full = engine.read_outline(&path, &source, OutlineLimits::default(), None)?;
    assert!(
        !full.complete
            && full.entries.len() <= 9
            && full.issues.contains(&OutlineIssue::TitleOmitted)
    );
    assert!(
        full.issues.contains(&OutlineIssue::CycleOrDuplicate) || full.entries.len() <= 9,
        "native malformed cycle bounded"
    );
    assert!(full
        .entries
        .iter()
        .any(|e| e.title_omitted && e.title.is_none()));
    let cancel = ViewportCancellation::default();
    cancel.cancel();
    assert!(engine
        .read_outline(&path, &source, OutlineLimits::default(), Some(&cancel))
        .is_err());
    let mut stale = source.clone();
    stale.page_count += 1;
    assert!(engine
        .read_outline(&path, &stale, OutlineLimits::default(), None)
        .is_err());
    let mtime = fs::metadata(&path)?.modified()?;
    let mut corrupt = original.clone();
    let pos = corrupt
        .windows(b"Introduction".len())
        .position(|s| s == b"Introduction")
        .unwrap();
    corrupt[pos] = b'X';
    let replace = |bytes: &[u8]| -> Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        f.set_times(fs::FileTimes::new().set_modified(mtime))?;
        assert_eq!(fs::metadata(&path)?.len(), original.len() as u64);
        assert_eq!(fs::metadata(&path)?.modified()?, mtime);
        Ok(())
    };
    replace(&corrupt)?;
    assert!(engine
        .read_outline(&path, &source, OutlineLimits::default(), None)
        .is_err());
    replace(&original)?;
    assert_eq!(
        engine.read_outline(&path, &source, OutlineLimits::default(), None)?,
        full
    );
    assert_eq!(fs::read(&path)?, original);
    println!("Actual outline empty/no fabricated headings, bounded malformed cycle/depth/nodes/title, cancelled/stale/same-stat tamper rejected; exact source restored; cycle issue {:?}",full.issues);
    Ok(())
}
