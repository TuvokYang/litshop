use litshop_pdf::{AnnotationKind, DiffClass, ExportAnnotation, PdfAnchor, PdfEngine, PDFIUM_BUILD};
use std::{fs, path::Path};

/// Self-authored minimal valid PDF with one Helvetica text object.
fn tiny_pdf(text: &str, rotation: u16) -> Vec<u8> {
    let stream = format!("BT /F1 18 Tf 20 60 Td ({text}) Tj ET\n");
    custom_pdf(
        &stream,
        &format!("/MediaBox [0 0 200 100] /Rotate {rotation}"),
    )
}
fn custom_pdf(stream: &str, geometry: &str) -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R {geometry} /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{}endstream",stream.len(),stream),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, object).as_bytes());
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

fn put(path: &Path, text: &str, rotation: u16) {
    fs::write(path, tiny_pdf(text, rotation)).unwrap();
}

#[test]
#[ignore = "requires native PDFium"]
fn actual_absolute_point_migration_crop_rotation_alignment() {
    let dir = tempfile::tempdir().unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    for rotation in [0, 90, 180, 270] {
        let path = dir.path().join(format!("{rotation}.pdf"));
        // Absolute unrotated PDF points, nonzero MediaBox and distinct
        // CropBox. Red fill's actual raster is independent ground truth.
        let source = custom_pdf(
            "1 0 0 rg 40 35 50 20 re f\n",
            &format!("/MediaBox [10 5 230 125] /CropBox [25 20 210 110] /Rotate {rotation}"),
        );
        fs::write(&path, &source).unwrap();
        let anchor = engine
            .anchor_from_pdf_points(&path, 1, &[[40., 35., 90., 55.]], Some("Migrated".into()))
            .unwrap();
        let rendered = engine.render_page(&path, 1, 700).unwrap();
        let mut actual = [rendered.width, rendered.height, 0, 0];
        for (i, pixel) in rendered.rgba.chunks_exact(4).enumerate() {
            if pixel[0] > 200 && pixel[1] < 40 && pixel[2] < 40 {
                let x = i as u32 % rendered.width;
                let y = i as u32 / rendered.width;
                actual[0] = actual[0].min(x);
                actual[1] = actual[1].min(y);
                actual[2] = actual[2].max(x + 1);
                actual[3] = actual[3].max(y + 1);
            }
        }
        assert!(actual[0] < actual[2] && actual[1] < actual[3]);
        let expected = [
            actual[0] as f32 / rendered.width as f32,
            actual[1] as f32 / rendered.height as f32,
            actual[2] as f32 / rendered.width as f32,
            actual[3] as f32 / rendered.height as f32,
        ];
        for (a, b) in anchor.rect.into_iter().zip(expected) {
            assert!(
                (a - b).abs() < 0.006,
                "rotation {rotation}: native anchor {:?}, visual {:?}",
                anchor.rect,
                expected
            );
        }
        assert!(engine
            .anchor_from_pdf_points(&path, 1, &[[15., 35., 60., 55.]], None)
            .is_err());
        assert!(engine
            .anchor_from_pdf_points(&path, 1, &[[f32::NAN, 35., 90., 55.]], None)
            .is_err());
        let multi = engine
            .anchor_from_pdf_points(
                &path,
                1,
                &[[40., 35., 90., 55.], [50., 70., 80., 85.]],
                None,
            )
            .unwrap();
        assert_eq!(multi.effective_rects().len(), 2);
        assert_eq!(fs::read(&path).unwrap(), source);
        println!(
            "PDF absolute anchor rotation {rotation}: raster bounds {:?}, anchor {:?}",
            expected, anchor.rect
        );
    }
}

#[test]
#[ignore = "requires trusted native PDFium"]
fn actual_batched_pdf_points_match_single_rotated_crop_and_isolate_errors(){
    use litshop_pdf::{PdfPointAnchorRequest,PDF_POINT_ANCHOR_BATCH_ITEMS};
    let temp=tempfile::tempdir().unwrap();
    let engine=PdfEngine::bind(None).unwrap();
    for rotation in [0,90,180,270]{
        let path=temp.path().join(format!("batch-{rotation}.pdf"));
        let bytes=custom_pdf("1 0 0 rg 40 35 50 20 re f\n",
            &format!("/MediaBox [10 5 230 125] /CropBox [25 20 210 110] /Rotate {rotation}"));
        fs::write(&path,&bytes).unwrap();
        let request=|page,rects:Vec<[f32;4]>,quote:&str|PdfPointAnchorRequest{
            page,rects,quote:Some(quote.to_owned())
        };
        let input=[
            request(1,vec![[40.,35.,90.,55.]],"first"),
            request(1,vec![[15.,35.,60.,55.]],"outside crop"),
            request(1,vec![[40.,35.,90.,55.],[50.,70.,80.,85.]],"two rectangles"),
            request(2,vec![[40.,35.,90.,55.]],"missing page"),
            request(1,vec![[f32::NAN,35.,90.,55.]],"nonfinite"),
            request(1,vec![],"empty"),
            request(1,vec![[50.,70.,80.,85.]],"last after errors"),
        ];
        let actual=engine.anchors_from_pdf_points(&path,&input).unwrap();
        assert_eq!(actual.len(),input.len());
        let mut successes=0;
        for (batched,r) in actual.into_iter().zip(&input){
            let single=engine.anchor_from_pdf_points(&path,r.page,&r.rects,r.quote.clone());
            match (batched,single){
                (Ok(a),Ok(b))=>{assert_eq!(a,b);successes+=1;}
                (Err(_),Err(_))=>{}
                _=>panic!("batch/single status mismatch for {}",r.quote.as_deref().unwrap()),
            }
        }
        assert_eq!(successes,3);
        let excessive=(0..=PDF_POINT_ANCHOR_BATCH_ITEMS).map(|_|request(1,vec![[40.,35.,90.,55.]],"x")).collect::<Vec<_>>();
        assert!(engine.anchors_from_pdf_points(&path,&excessive).is_err());
        let excessive_rects=(0..3).map(|_|request(1,vec![[40.,35.,90.,55.];10_000],"x")).collect::<Vec<_>>();
        assert!(engine.anchors_from_pdf_points(&path,&excessive_rects).is_err());
        assert_eq!(fs::read(&path).unwrap(),bytes);
    }
}

#[test]
#[ignore = "requires pinned native PDFium release; set LIT_PDFIUM_PATH"]
fn actual_pdfium_read_geometry_search_render_and_annotation_export() {
    let tmp = tempfile::tempdir().unwrap();
    let original = tmp.path().join("input.pdf");
    put(&original, "Lit PDF Test", 0);
    let baseline = fs::read(&original).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let info = engine.page_info(&original).unwrap();
    assert_eq!(info.len(), 1);
    assert_eq!(
        (info[0].width_points, info[0].height_points),
        (200.0, 100.0)
    );
    assert!(engine
        .extract_text(&original, 1)
        .unwrap()
        .contains("Lit PDF Test"));
    let mut progress = Vec::new();
    let document = engine
        .extract_document_text_with_progress(&original, |n, total| {
            progress.push((n, total));
            Ok(())
        })
        .unwrap();
    assert_eq!(progress, vec![(0, 1), (1, 1)]);
    assert_eq!(document[0].extractor, format!("pdfium-{PDFIUM_BUILD}"));
    let hits = engine.search(&original, "PDF").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 1);
    assert!(!hits[0].rects.is_empty());
    let mut rect = hits[0].rects[0];
    rect[0] = (rect[0] - 0.015).max(0.0);
    rect[1] = (rect[1] - 0.02).max(0.0);
    rect[2] = (rect[2] + 0.015).min(1.0);
    rect[3] = (rect[3] + 0.02).min(1.0);
    assert!(engine
        .text_in_rect(&original, 1, rect)
        .unwrap()
        .contains("PDF"));
    assert!(engine
        .glyphs(&original, 1)
        .unwrap()
        .iter()
        .any(|g| g.character == 'P' && g.rect.is_some()));
    let bitmap = engine.render_page(&original, 1, 400).unwrap();
    assert_eq!((bitmap.width, bitmap.height), (400, 200));
    assert_eq!(bitmap.rgba.len(), 400 * 200 * 4);
    assert!(bitmap
        .rgba
        .chunks_exact(4)
        .any(|p| p[0] < 100 && p[1] < 100 && p[2] < 100));
    bitmap.write_png(&tmp.path().join("page.png")).unwrap();
    assert_eq!(
        engine
            .render_tile(&original, 1, 400, 20, 20, 100, 60)
            .unwrap()
            .rgba
            .len(),
        100 * 60 * 4
    );
    assert!(engine.cache_stats().unwrap().hits >= 1);
    assert!(engine.render_page(&original, 0, 400).is_err());
    assert!(engine.render_page(&original, 1, 100_000).is_err());

    let exported = tmp.path().join("annotated.pdf");
    let anchor = PdfAnchor {
        page: 1,
        rect,
        rects: vec![],
        quote: Some("PDF".into()),
        prefix: None,
        suffix: None,
    };
    let report = engine
        .export_annotated_pdf(
            &original,
            &exported,
            &[ExportAnnotation {
                kind: AnnotationKind::Highlight,
                anchor,
                color: [255, 255, 0, 100],
                comment: Some("Independent sidecar note".into()),
            }],
        )
        .unwrap();
    assert_eq!(report.annotations_written, 1);
    assert_eq!(engine.annotation_count(&original, 1).unwrap(), 0);
    assert_eq!(engine.annotation_count(&exported, 1).unwrap(), 1);
    let annotations = engine.embedded_annotations(&exported).unwrap();
    assert_eq!(annotations.len(), 1);
    assert_eq!(annotations[0].export_kind, Some(AnnotationKind::Highlight));
    assert_eq!(
        annotations[0].contents.as_deref(),
        Some("Independent sidecar note")
    );
    assert!(!annotations[0].rects.is_empty());
    let structured = engine
        .compare_embedded_annotations(&original, &exported)
        .unwrap();
    assert_eq!(structured.added_candidates.len(), 1);
    assert!(structured.removed_candidates.is_empty() && structured.requires_review);
    let plan = engine.plan_annotation_merge(&original, &exported).unwrap();
    assert_eq!(plan.candidates.len(), 1);
    let selected = vec![plan.candidates[0].id.clone()];
    let imported = engine
        .confirm_annotation_merge(
            &original,
            &exported,
            &plan.original_sha256,
            &plan.edited_sha256,
            &selected,
        )
        .unwrap();
    assert_eq!(imported[0].1.kind, AnnotationKind::Highlight);
    assert!(engine
        .confirm_annotation_merge(
            &original,
            &exported,
            "wrong",
            &plan.edited_sha256,
            &selected
        )
        .is_err());
    let merged = tmp.path().join("merged.pdf");
    engine
        .export_annotated_pdf(&original, &merged, &[imported[0].1.clone()])
        .unwrap();
    assert_eq!(engine.annotation_count(&merged, 1).unwrap(), 1);

    assert_eq!(fs::read(&original).unwrap(), baseline);
    let diff = engine.classify_external_edit(&original, &exported).unwrap();
    assert_eq!(diff.class, DiffClass::AnnotationOnlyCandidate, "{diff:?}");
    assert!(diff.keep_full_display);
    assert_eq!(
        engine
            .classify_external_edit(&original, &original)
            .unwrap()
            .class,
        DiffClass::IdenticalBytes
    );
    let changed = tmp.path().join("changed.pdf");
    put(&changed, "Other research", 0);
    assert_eq!(
        engine
            .classify_external_edit(&original, &changed)
            .unwrap()
            .class,
        DiffClass::FullDisplayFallback
    );
    let rotated = tmp.path().join("rotated.pdf");
    put(&rotated, "Lit PDF Test", 90);
    let image = engine.render_page(&rotated, 1, 200).unwrap();
    assert_eq!((image.width, image.height), (200, 400));
    let hits = engine.search(&rotated, "PDF").unwrap();
    assert!(!hits[0].rects.is_empty());
    let [x0, y0, x1, y1] = hits[0].rects[0];
    let selected = engine
        .text_in_rect(
            &rotated,
            1,
            [
                (x0 - 0.02).max(0.0),
                (y0 - 0.02).max(0.0),
                (x1 + 0.02).min(1.0),
                (y1 + 0.02).min(1.0),
            ],
        )
        .unwrap();
    assert!(selected.contains("PDF"), "{selected}");
}



#[test]
#[ignore = "requires native PDFium"]
fn actual_sparse_visual_delta_reconstructs_external_display() {
    use litshop_pdf::VisualDeltaResult;
    let d = tempfile::tempdir().unwrap();
    let original = d.path().join("base.pdf");
    let edited = d.path().join("changed.pdf");
    put(&original, "Lit PDF Test", 0);
    put(&edited, "Lit PDF NEW", 0);
    let original_bytes = fs::read(&original).unwrap();
    let edited_bytes = fs::read(&edited).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let VisualDeltaResult::Patch { delta } =
        engine.visual_delta(&original, &edited, 1, 1600).unwrap()
    else {
        panic!("expected sparse sample patch");
    };
    assert!(delta.changed_pixels > 0);
    assert!(delta.base_pdf_sha256.is_some() && delta.target_pdf_sha256.is_some());
    let decoded: litshop_pdf::PageVisualDelta =
        serde_json::from_slice(&serde_json::to_vec(&delta).unwrap()).unwrap();
    let actual = engine.render_visual_delta(&original, &decoded).unwrap();
    let complete = engine.render_page(&edited, 1, 1600).unwrap();
    assert_eq!(actual.rgba, complete.rgba);
    assert!(engine.render_visual_delta(&edited, &decoded).is_err());
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    assert_eq!(fs::read(&edited).unwrap(), edited_bytes);
    let rotated = d.path().join("rotated.pdf");
    put(&rotated, "Lit PDF NEW", 90);
    assert!(matches!(
        engine.visual_delta(&original, &rotated, 1, 400).unwrap(),
        VisualDeltaResult::FullDisplayFallback { .. }
    ));
}

#[test]
#[ignore = "requires pinned actual PDFium runtime"]
fn verified_selections_match_source_and_reject_same_length_replacement() {
    use litshop_pdf::{SelectionGeometry, VerifiedSelectionPage};
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.pdf");
    let original = tiny_pdf("Alpha evidence", 90);
    let digest = format!("{:x}", Sha256::digest(&original));
    let size = original.len() as u64;
    fs::write(&path, &original).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let mut cache = VerifiedSelectionPage::default();
    let region = [0.0, 0.0, 1.0, 1.0];
    let a = [0.0, 0.0];
    let b = [1.0, 1.0];
    assert_eq!(cache.select(&engine, &path, &digest, size, 1, SelectionGeometry::Region(region)).unwrap(),
               engine.select_text_region(&path, 1, region).unwrap());
    assert_eq!(cache.select(&engine, &path, &digest, size, 1, SelectionGeometry::Between(a, b)).unwrap(),
               engine.select_text_between(&path, 1, a, b).unwrap());
    assert!(cache.select(&engine, &path, &digest, size, 2, SelectionGeometry::Region(region)).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    let replacement = tiny_pdf("Omega evidence", 90);
    assert_eq!(replacement.len(), original.len());
    fs::write(&path, &replacement).unwrap();
    assert!(cache.select(&engine, &path, &digest, size, 1, SelectionGeometry::Region(region)).is_err());
    assert!(cache.select(&engine, &path, &format!("{:x}", Sha256::digest(&replacement)), size, 1,
                         SelectionGeometry::Region(region)).unwrap().quote.unwrap().contains("Omega"));
}

#[test]
#[ignore = "requires pinned actual PDFium runtime"]
fn actual_multi_rect_selection_export_reconcile_and_visible_gaps() {
    let t = tempfile::tempdir().unwrap();
    let original = t.path().join("lines.pdf");
    // Self-authored PDF with two text runs on separate visual lines.
    put(&original, "Alpha evidence) Tj 0 -32 Td (Beta result", 0);
    let bytes = fs::read(&original).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let hits = engine.search(&original, "Alpha").unwrap();
    let second = engine.search(&original, "result").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(second.len(), 1);
    let a = hits[0].rects[0];
    let b = second[0].rects[0];
    let start = [a[0] + 0.001, (a[1] + a[3]) * 0.5];
    let end = [b[2] - 0.001, (b[1] + b[3]) * 0.5];
    let selection = engine
        .select_text_between(&original, 1, start, end)
        .unwrap();
    assert!(
        selection
            .quote
            .as_deref()
            .unwrap()
            .contains("Alpha evidence"),
        "{selection:?}"
    );
    assert!(
        selection.quote.as_deref().unwrap().contains("Beta result"),
        "{selection:?}"
    );
    assert_eq!(selection.effective_rects().len(), 2, "{selection:?}");
    let regions = engine
        .select_text_region(&original, 1, [0.0, 0.0, 1.0, 1.0])
        .unwrap();
    assert_eq!(regions.effective_rects().len(), 2, "{regions:?}");
    let marks = selection.effective_rects();
    assert!(marks[0][3] < marks[1][1], "line gap must remain unpainted");
    let middle_y = (marks[0][3] + marks[1][1]) / 2.0;
    assert!(!marks.iter().any(|r| r[1] <= middle_y && r[3] >= middle_y));
    let out = t.path().join("multiline-highlight.pdf");
    let export = ExportAnnotation {
        kind: AnnotationKind::Highlight,
        anchor: selection.clone(),
        color: [255, 255, 0, 144],
        comment: Some("Two separate lines".into()),
    };
    engine
        .export_annotated_pdf(&original, &out, &[export])
        .unwrap();
    assert_eq!(engine.annotation_count(&out, 1).unwrap(), 1);
    let embedded = engine.embedded_annotations(&out).unwrap();
    assert_eq!(embedded[0].rects.len(), 2);
    assert_eq!(embedded[0].export_kind, Some(AnnotationKind::Highlight));
    for (actual, expected) in embedded[0].rects.iter().zip(marks) {
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.001),
            "{actual:?} != {expected:?}"
        );
    }
    let plan = engine.plan_annotation_merge(&original, &out).unwrap();
    assert_eq!(plan.candidates.len(), 1);
    assert!(plan.candidates[0]
        .import
        .as_ref()
        .is_some_and(|a| a.anchor.effective_rects().len() == 2));
    let ids = vec![plan.candidates[0].id.clone()];
    let accepted = engine
        .confirm_annotation_merge(
            &original,
            &out,
            &plan.original_sha256,
            &plan.edited_sha256,
            &ids,
        )
        .unwrap();
    assert_eq!(accepted[0].1.anchor.effective_rects().len(), 2);
    let merged = t.path().join("multiline-merged.pdf");
    engine
        .export_annotated_pdf(&original, &merged, &[accepted[0].1.clone()])
        .unwrap();
    assert_eq!(
        engine.embedded_annotations(&merged).unwrap()[0].rects.len(),
        2
    );
    // Actual PDFium raster check: annotation paints both rows but not gap.
    let base = engine
        .render_page_with_annotations(&out, 1, 800, false)
        .unwrap();
    let marked = engine
        .render_page_with_annotations(&out, 1, 800, true)
        .unwrap();
    let mut changed = [0usize; 2];
    let mut gap_changes = 0usize;
    for (i, (a, b)) in base
        .rgba
        .chunks_exact(4)
        .zip(marked.rgba.chunks_exact(4))
        .enumerate()
    {
        if a == b {
            continue;
        }
        let y = (i / base.width as usize) as f32 / base.height as f32;
        for (j, r) in marks.iter().enumerate() {
            if y >= r[1] - 0.025 && y <= r[3] + 0.025 {
                changed[j] += 1;
            }
        }
        if (y - middle_y).abs() < 0.015 {
            gap_changes += 1;
        }
    }
    assert!(
        changed[0] > 10 && changed[1] > 10,
        "highlight must visibly render on both rows: {changed:?}"
    );
    assert_eq!(gap_changes, 0, "highlight must not fill interline gap");
    assert_eq!(fs::read(&original).unwrap(), bytes);
    let legacy = ExportAnnotation {
        kind: AnnotationKind::Square,
        anchor: selection,
        color: [255, 0, 0, 255],
        comment: None,
    };
    assert!(engine
        .export_annotated_pdf(&original, &t.path().join("invalid-square.pdf"), &[legacy])
        .is_err());
}

#[test]
#[ignore = "requires PDFium plus trusted local Python with PyMuPDF/pypdf; set LIT_TEST_PYTHON"]
fn actual_external_pdf_annotation_interoperability() {
    use std::process::Command;
    let python = std::env::var_os("LIT_TEST_PYTHON").expect("trusted Python executable path");
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("input.pdf");
    // Self-authored two-line document; no external protected recording or PDF.
    put(&original, "Alpha evidence) Tj 0 -32 Td (Beta result", 0);
    let source_bytes = fs::read(&original).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let anchor = engine
        .select_text_region(&original, 1, [0.0, 0.0, 1.0, 1.0])
        .unwrap();
    assert_eq!(anchor.effective_rects().len(), 2);
    let marks = serde_json::to_string(anchor.effective_rects()).unwrap();
    let exported = temp.path().join("annotated.pdf");
    engine
        .export_annotated_pdf(
            &original,
            &exported,
            &[ExportAnnotation {
                kind: AnnotationKind::Highlight,
                anchor,
                color: [255, 255, 0, 130],
                comment: Some("Separate markup on both lines".into()),
            }],
        )
        .unwrap();
    let script = r#"
import sys,json,fitz
from pypdf import PdfReader
source,exported,geometry=sys.argv[1:]
marks=json.loads(geometry)
r=PdfReader(exported)
annots=r.pages[0]["/Annots"]
assert len(annots)==1
annot=annots[0].get_object()
assert annot["/Subtype"]=="/Highlight" and len(annot["/QuadPoints"])==16
q=list(map(float,annot["/QuadPoints"]))
for i in (0,8):
    x0,y0,x1,y1,x2,y2,x3,y3=q[i:i+8]
    assert abs(x0-x2)<.01 and abs(x1-x3)<.01 and abs(y0-y1)<.01 and abs(y2-y3)<.01
    assert x0<x1 and y0>y2, q

assert annot["/Contents"]=="Separate markup on both lines"
original=fitz.open(source)
doc=fitz.open(exported)
page=doc[0]
assert page.get_text()==original[0].get_text(), (page.get_text(),original[0].get_text())
anns=list(page.annots())
assert len(anns)==1 and len(anns[0].vertices)==8
scale=4
base=page.get_pixmap(matrix=fitz.Matrix(scale,scale),annots=False,alpha=False)
marked=page.get_pixmap(matrix=fitz.Matrix(scale,scale),annots=True,alpha=False)
assert (base.width,base.height,base.n)==(marked.width,marked.height,marked.n)
assert base.n==3
p0,p1=base.samples,marked.samples
gap=(marks[0][3]+marks[1][1])/2
changes=[0,0];gap_changes=0;extents=[[base.width,0],[base.width,0]]
for y in range(base.height):
    yy=y/base.height
    for x in range(base.width):
        i=(y*base.width+x)*base.n
        if p0[i:i+3]==p1[i:i+3]:continue
        if abs(yy-gap)<.012:gap_changes+=1
        for j,r in enumerate(marks):
            if r[1]-.025<=yy<=r[3]+.025:
                changes[j]+=1;extents[j][0]=min(extents[j][0],x);extents[j][1]=max(extents[j][1],x)
print("PyMuPDF independently rendered changed pixels per line:",changes,"extents:",extents,"gap:",gap_changes)
assert all(n>10 for n in changes) and gap_changes==0, (changes,gap_changes)
for j,r in enumerate(marks):
    assert (extents[j][1]-extents[j][0])/base.width >= .70*(r[2]-r[0]), (extents,r)
print("pypdf standards annotation fields and PyMuPDF render/text verified")
"#;
    let result = Command::new(python)
        .arg("-c")
        .arg(script)
        .arg(&original)
        .arg(&exported)
        .arg(marks)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "external PDF reader interoperability failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    println!("{}", String::from_utf8_lossy(&result.stdout));
    assert_eq!(fs::read(&original).unwrap(), source_bytes);
}

#[test]
#[ignore = "requires actual PDFium and trusted local Python/PyMuPDF"]
fn actual_external_authored_mixed_page_annotation_reconciliation() {
    use std::process::Command;
    let python = std::env::var_os("LIT_TEST_PYTHON").expect("set trusted local Python path");
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original.pdf");
    let edited = temp.path().join("edited.pdf");
    let script = r#"
import sys,re,fitz
original,edited=sys.argv[1:]
doc=fitz.open()
for label in ['Alpha evidence stable','Beta content stable','Repeat duplicate','Repeat duplicate','Gamma unique evidence']:
    p=doc.new_page(width=250,height=130)
    p.insert_text((20,35),label,fontsize=15)
    if label.startswith('Alpha'):
        p.insert_text((20,78),'Alpha result stable',fontsize=15)
p=doc[0]
old=p.add_highlight_annot(p.search_for('Alpha')[0])
old.set_colors(stroke=(.8,.5,.1));old.set_opacity(.7);old.set_info(content='old author note',title='Independent author');old.update()
doc.save(original);doc.close()
d=fitz.open(original)
d.move_page(0,to=4)
p=d.new_page(pno=0,width=250,height=130);p.insert_text((20,35),'Inserted page only',fontsize=15)
for i in range(len(d)):
    p=d[i];txt=p.get_text()
    if 'Alpha evidence' in txt:
        old=next(p.annots());old.set_info(content='modified existing note');old.update()
        h=p.add_highlight_annot([p.search_for('Alpha evidence stable')[0],p.search_for('Alpha result stable')[0]])
        h.set_colors(stroke=(.9,.8,.2));h.set_opacity(.6);h.set_info(content='external two-line highlight');h.update()
        u=p.add_underline_annot(p.search_for('evidence')[0]);u.set_colors(stroke=(.1,.3,.8));u.set_opacity(.7);u.set_info(content='external underline');u.update()
        s=p.add_strikeout_annot(p.search_for('result')[0]);s.set_info(content='external strikeout');s.update()
        bad=p.add_highlight_annot(p.search_for('stable')[0]);bad.set_colors(stroke=(.9,.8,.2));bad.set_info(content='mismatched custom appearance');bad.update()
        kind,ref=d.xref_get_key(bad.xref,'AP/N')
        assert kind=='xref'
        xref=int(ref.split()[0]);stream=d.xref_stream(xref)
        changed=re.sub(rb'(?m)^.* rg$',b'1 0 1 rg',stream,count=1)
        assert changed!=stream
        d.update_stream(xref,changed)
        invisible=p.add_highlight_annot(p.search_for('Alpha')[0]);invisible.set_opacity(0);invisible.set_info(content='invisible declared opacity');invisible.update()
    elif 'Beta content' in txt:
        p.insert_text((20,90),'External body edit',fontsize=15)
        h=p.add_highlight_annot(p.search_for('Beta')[0]);h.set_info(content='on changed body');h.update()
    elif 'Repeat duplicate' in txt and i==2:
        h=p.add_highlight_annot(p.search_for('Repeat')[0]);h.set_info(content='on ambiguous duplicate');h.update()
    elif 'Gamma unique' in txt:
        t=p.add_text_annot((200,70),'external text comment');t.update()
d.save(edited);d.close()
"#;
    let result = Command::new(python)
        .arg("-c")
        .arg(script)
        .arg(&original)
        .arg(&edited)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "external fixture creation failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let original_bytes = fs::read(&original).unwrap();
    let edited_bytes = fs::read(&edited).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let diff = engine.classify_external_edit(&original, &edited).unwrap();
    println!("Mixed external diff: {diff:?}");
    assert_eq!(diff.class, DiffClass::FullDisplayFallback);
    assert!(diff.keep_full_display);
    assert_eq!((diff.original_pages, diff.edited_pages), (Some(5), Some(6)));
    let alpha = diff
        .page_correspondences
        .iter()
        .find(|p| p.original_page == 1)
        .expect("unique moved page must map");
    assert_ne!(alpha.original_page, alpha.edited_page);
    assert!(
        alpha.annotation_metadata_verified,
        "independent metadata must pair on Alpha"
    );
    assert!(diff
        .page_correspondences
        .iter()
        .any(|p| p.original_page == 5));
    assert!(!diff
        .page_correspondences
        .iter()
        .any(|p| matches!(p.original_page, 2 | 3 | 4)));
    // Gamma's independent text comment is a sparse composite on a unique
    // page that moved following insertion. Reconstruct the exact native
    // target raster from the original's *different* page ordinal.
    let mapped = engine
        .review_mapped_visual_delta(&original, &edited, 5, 1200)
        .unwrap();
    assert_eq!(mapped.edited_page, Some(6));
    assert!(mapped.base_raster_matched && mapped.keep_full_display);
    let litshop_pdf::VisualDeltaResult::Patch { delta } = &mapped.result else {
        panic!("expected sparse mapped comment, got {:?}", mapped.result);
    };
    assert!(delta.changed_pixels > 0);
    assert_eq!(delta.page, 5);
    let restored = engine
        .render_reviewed_visual_delta(&original, &edited, &mapped)
        .unwrap();
    assert_eq!(
        restored.rgba,
        engine.render_page(&edited, 6, 1200).unwrap().rgba
    );
    println!(
        "Mapped visual patch: original page 5 -> edited page 6; {} changed pixels, {} tiles",
        delta.changed_pixels,
        delta.patches.len()
    );
    let mut wrong = mapped.clone();
    wrong.edited_page = Some(5);
    assert!(engine
        .render_reviewed_visual_delta(&original, &edited, &wrong)
        .is_err());
    assert!(engine
        .render_reviewed_visual_delta(&original, &original, &mapped)
        .is_err());
    for page in [2, 3, 4] {
        let denied = engine
            .review_mapped_visual_delta(&original, &edited, page, 600)
            .unwrap();
        assert!(denied.edited_page.is_none() && denied.keep_full_display);
        assert!(matches!(
            denied.result,
            litshop_pdf::VisualDeltaResult::FullDisplayFallback { .. }
        ));
    }
    let source = engine
        .select_text_region(&original, 1, [0.0, 0.0, 1.0, 1.0])
        .unwrap();
    let rebase = engine
        .review_anchor_rebase(&original, &edited, &source)
        .unwrap();
    assert_eq!(rebase.class, litshop_pdf::AnchorRebaseClass::UniqueSampledPage);
    assert_eq!(rebase.candidates[0].anchor.page, alpha.edited_page);
    assert_eq!(
        rebase.candidates[0].anchor.effective_rects(),
        source.effective_rects()
    );
    let beta = engine
        .select_text_region(&original, 2, [0.0, 0.0, 1.0, 1.0])
        .unwrap();
    let beta_review = engine
        .review_anchor_rebase(&original, &edited, &beta)
        .unwrap();
    assert_eq!(
        beta_review.class,
        litshop_pdf::AnchorRebaseClass::QuoteReviewCandidates,
        "{beta_review:?}"
    );
    assert!(!beta_review.candidates.is_empty());
    assert!(beta_review
        .candidates
        .iter()
        .all(|c| c.reason.contains("Review manually")));
    let plan = engine.plan_annotation_merge(&original, &edited).unwrap();
    println!("External candidate plan: {plan:#?}");
    assert!(plan.keep_full_display);
    assert!(plan
        .modified_for_review
        .iter()
        .any(
            |m| m.original.contents.as_deref() == Some("old author note")
                && m.edited.contents.as_deref() == Some("modified existing note")
        ));
    let by_comment = |comment: &str| {
        plan.candidates
            .iter()
            .find(|c| c.embedded.contents.as_deref() == Some(comment))
            .unwrap_or_else(|| panic!("missing candidate: {comment}"))
    };
    let h = by_comment("external two-line highlight");
    let imported = h
        .import
        .as_ref()
        .expect("authored real AP highlight must be supported");
    assert_eq!(h.original_page, Some(1));
    assert_eq!(imported.anchor.page, 1);
    assert_eq!(imported.anchor.effective_rects().len(), 2);
    assert_eq!(imported.color, [230, 204, 51, 153]); // independent /C + /CA
    assert!(matches!(
        h.embedded.appearance,
        litshop_pdf::AnnotationAppearance::SimpleVector { .. }
    ));
    let underline = by_comment("external underline");
    let strikeout = by_comment("external strikeout");
    assert_eq!(
        underline.import.as_ref().expect("authored underline").kind,
        AnnotationKind::Underline
    );
    assert_eq!(
        strikeout.import.as_ref().expect("authored strikeout").kind,
        AnnotationKind::Strikeout
    );
    let unsupported = by_comment("mismatched custom appearance");
    assert!(
        unsupported.import.is_none()
            && matches!(
                unsupported.embedded.appearance,
                litshop_pdf::AnnotationAppearance::Unsupported { .. }
            )
    );
    let invisible = by_comment("invisible declared opacity");
    assert!(invisible.import.is_none() && invisible.embedded.metadata_reason.is_some());
    let changed = by_comment("on changed body");
    assert!(changed.import.is_none() && changed.original_page.is_none());
    let duplicate = by_comment("on ambiguous duplicate");
    assert!(duplicate.import.is_none() && duplicate.original_page.is_none());
    let comment = by_comment("external text comment");
    assert_eq!(
        comment.import.as_ref().expect("external text comment").kind,
        AnnotationKind::TextComment
    );
    assert_eq!(comment.original_page, Some(5));
    let selected = vec![
        h.id.clone(),
        underline.id.clone(),
        strikeout.id.clone(),
        comment.id.clone(),
    ];
    let confirmed = engine
        .confirm_annotation_merge(
            &original,
            &edited,
            &plan.original_sha256,
            &plan.edited_sha256,
            &selected,
        )
        .unwrap();
    assert_eq!(confirmed.len(), 4);
    assert_eq!(
        confirmed.iter().filter(|(_, a)| a.anchor.page == 1).count(),
        3
    );
    assert_eq!(
        confirmed.iter().filter(|(_, a)| a.anchor.page == 5).count(),
        1
    );
    assert!(engine
        .confirm_annotation_merge(
            &original,
            &edited,
            &plan.original_sha256,
            &plan.edited_sha256,
            &[unsupported.id.clone()]
        )
        .is_err());
    let merged = temp.path().join("standalone-reconstructed.pdf");
    let additions = confirmed.into_iter().map(|(_, a)| a).collect::<Vec<_>>();
    engine
        .export_annotated_pdf(&original, &merged, &additions)
        .unwrap();
    let merged_annotations = engine.embedded_annotations(&merged).unwrap();
    assert!(merged_annotations
        .iter()
        .any(|a| a.contents.as_deref() == Some("old author note")));
    assert!(!merged_annotations
        .iter()
        .any(|a| a.contents.as_deref() == Some("modified existing note")));
    assert!(merged_annotations.iter().any(|a| a.contents.as_deref()
        == Some("external two-line highlight")
        && a.rects.len() == 2));
    assert_eq!(
        engine.extract_text(&merged, 2).unwrap(),
        engine.extract_text(&original, 2).unwrap()
    );
    assert!(engine.extract_text(&edited, 2).is_ok());
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    assert_eq!(fs::read(&edited).unwrap(), edited_bytes);
}

#[test]
#[ignore = "requires pinned PDFium and trusted Python PyMuPDF"]
fn actual_manual_cross_page_body_edit_patch_preserves_external_edition() {
    let d = tempfile::tempdir().unwrap();
    let original = d.path().join("original.pdf");
    let edited = d.path().join("edited.pdf");
    put(&original, "Original study", 0);
    let script = r#"
import fitz,sys
doc=fitz.open(sys.argv[1]); doc.new_page(pno=0,width=200,height=100).insert_text((20,35),"New cover")
doc[1].insert_text((15,87),"Changed research result",fontsize=12)
doc.save(sys.argv[2]);doc.close()
"#;
    let python = std::env::var_os("LIT_TEST_PYTHON").expect("set trusted local Python");
    let run = std::process::Command::new(python)
        .arg("-c")
        .arg(script)
        .arg(&original)
        .arg(&edited)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let before = fs::read(&original).unwrap();
    let after = fs::read(&edited).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let automatic = engine
        .review_mapped_visual_delta(&original, &edited, 1, 1600)
        .unwrap();
    assert!(
        automatic.edited_page.is_none(),
        "body changes must not auto-map"
    );
    let manual = engine
        .review_manual_visual_delta(&original, &edited, 1, 2, 1600)
        .unwrap();
    assert!(manual.keep_full_display);
    let litshop_pdf::VisualDeltaResult::Patch { delta } = &manual.result else {
        panic!("expected sparse patch, got {:?}", manual.result)
    };
    assert!(delta.changed_pixels > 0);
    let restored = engine
        .render_manual_visual_delta(&original, &edited, &manual)
        .unwrap();
    assert_eq!(
        restored.rgba,
        engine.render_page(&edited, 2, 1600).unwrap().rgba
    );
    let mut tampered = manual.clone();
    tampered.edited_page = 1;
    assert!(engine
        .render_manual_visual_delta(&original, &edited, &tampered)
        .is_err());
    assert!(engine
        .render_manual_visual_delta(&original, &original, &manual)
        .is_err());
    assert_eq!(fs::read(&original).unwrap(), before);
    assert_eq!(fs::read(&edited).unwrap(), after);
    println!("Manual selected body-edit patch from original page 1 -> edited page 2: {} changed pixels, {} tiles; exact raster reconstruction and both source byte identities verified",delta.changed_pixels,delta.patches.len());
}

#[test]
#[ignore = "requires pinned actual PDFium runtime"]
fn actual_pdf_region_capture_independent_atomic_note_image() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("area.pdf");
    put(&original, "Area selection", 90);
    let bytes = fs::read(&original).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let rectangle = [0.21, 0.17, 0.79, 0.64];
    let region = engine
        .capture_region(&original, 1, rectangle, 720, false)
        .unwrap();
    let full = engine
        .render_page_with_annotations(&original, 1, 720, false)
        .unwrap();
    assert_eq!(
        (region.page_width, region.page_height),
        (full.width, full.height)
    );
    assert_eq!(region.anchor.effective_rects(), &[rectangle]);
    assert!(region.anchor.quote.is_none() && !region.embedded_annotations);
    let [x, y, width, height] = region.pixel_rect;
    assert_eq!((width, height), (region.image.width, region.image.height));
    assert!(width < full.width && height < full.height && width > 0 && height > 0);
    let mut expected = Vec::new();
    for row in y..y + height {
        let start = (row as usize * full.width as usize + x as usize) * 4;
        expected.extend_from_slice(&full.rgba[start..start + width as usize * 4]);
    }
    assert_eq!(region.image.rgba, expected);
    use sha2::{Digest, Sha256};
    assert_eq!(
        region.source_sha256,
        format!("{:x}", Sha256::digest(&bytes))
    );
    let output = temp.path().join("area-note.png");
    region.image.write_png(&output).unwrap();
    let png = fs::read(&output).unwrap();
    assert_eq!(
        image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8()
            .into_raw(),
        expected
    );
    assert!(region.image.write_png(&output).is_err());
    assert_eq!(fs::read(&output).unwrap(), png);
    assert!(engine
        .capture_region(&original, 1, [0.8, 0.1, 0.2, 0.3], 720, false)
        .is_err());
    assert!(engine
        .capture_region(&original, 2, rectangle, 720, false)
        .is_err());
    assert_eq!(fs::read(&original).unwrap(), bytes);
    println!("Independent actual PDF area capture {}x{} from rotated {}x{} page at pixel {:?}; PNG decoded exact RGBA; source SHA256 unchanged",width,height,full.width,full.height,region.pixel_rect);
}

#[test]
#[ignore = "requires native pinned PDFium runtime"]
fn actual_sourced_region_note_recovers_exact_display_and_image_from_single_lit() {
    use litshop_core::{Library, NoteResourceInput, SearchKind, SearchQuery};
    use litshop_pdf::notes::{BlockContent, NoteBlock, NoteDocument, SourceLink};
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original.pdf");
    let edited = temp.path().join("save-as-edited.pdf");
    put(&original, "Original research", 0);
    put(&edited, "Independent external study edit", 0);
    let original_bytes = fs::read(&original).unwrap();
    let edited_bytes = fs::read(&edited).unwrap();
    let root = temp.path().join("library");
    let mut lib = Library::open(&root).unwrap();
    let id = lib.create("Research unit with region evidence").unwrap();
    lib.add_attachment(&id, &original).unwrap();
    let attachment = lib.load(&id).unwrap().attachments[0].clone();
    lib.add_delta(&id, &attachment.id, &edited).unwrap();
    let delta = lib.load(&id).unwrap().deltas[0].clone();
    let path = lib.verified_delta_path(&id, &delta.id).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let capture = engine
        .capture_region(&path, 1, [0.12, 0.2, 0.88, 0.75], 1000, true)
        .unwrap();
    assert_eq!(capture.source_sha256, delta.sha256);
    let output = temp.path().join("region.png");
    capture.image.write_png(&output).unwrap();
    let image_bytes = fs::read(&output).unwrap();
    let mut source = SourceLink::new(id.clone(), "Exact independent edited region");
    source.attachment_id = Some(attachment.id.clone());
    source.attachment_version = Some(attachment.version);
    source.delta_id = Some(delta.id.clone());
    source.page = Some(1);
    source.anchor = Some(capture.anchor);
    let mut block = NoteBlock::paragraph("");
    let resource_id = block.id.to_string();
    block.content = BlockContent::Image {
        resource_id: resource_id.clone(),
        alt: "uniqueprovenanceimage".into(),
        source: Some(source.clone()),
    };
    let mut doc = NoteDocument::new("Region screenshot");
    doc.revision = 1;
    let block_id = block.id;
    doc.blocks = vec![block];
    doc.validate().unwrap();
    let markdown = doc.to_markdown().unwrap();
    let value = serde_json::to_value(&doc).unwrap();
    let note_id = lib
        .add_structured_note(
            &id,
            &value,
            &markdown,
            &[NoteResourceInput {
                resource_id: resource_id.clone(),
                path: output,
            }],
        )
        .unwrap();
    let verify = |lib: &Library| {
        lib.verify_unit(&id).unwrap();
        let stored = lib.load_note_document(&id, &note_id).unwrap().unwrap();
        let actual = NoteDocument::from_json(&serde_json::to_vec(&stored).unwrap()).unwrap();
        assert_eq!(actual, doc);
        assert_eq!(actual.references(), vec![(block_id, source.clone())]);
        assert_eq!(
            fs::read(lib.note_resource_path(&id, &note_id, &resource_id).unwrap()).unwrap(),
            image_bytes
        );
        assert_eq!(
            fs::read(lib.verified_attachment_path(&id, &attachment.id).unwrap()).unwrap(),
            original_bytes
        );
        assert_eq!(
            fs::read(lib.verified_delta_path(&id, &delta.id).unwrap()).unwrap(),
            edited_bytes
        );
        assert!(lib
            .search_advanced(&SearchQuery {
                text: "uniqueprovenanceimage".into(),
                ..Default::default()
            })
            .unwrap()
            .iter()
            .any(|h| h.item_id == id && h.kind == SearchKind::Note && h.source_id == note_id));
    };
    verify(&lib);
    let archive = temp.path().join("region-evidence.lit");
    lib.export_lit(&id, &archive).unwrap();
    let snapshot = temp.path().join("snapshot");
    lib.export_library_snapshot(&snapshot).unwrap();
    drop(lib);
    for file in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
        let p = root.join(file);
        if p.exists() {
            fs::remove_file(p).unwrap();
        }
    }
    if root.join("indexes").exists() {
        fs::remove_dir_all(root.join("indexes")).unwrap();
    }
    let mut rebuilt = Library::open(&root).unwrap();
    rebuilt.rebuild_index().unwrap();
    verify(&rebuilt);
    let mut recovered = Library::open(temp.path().join("recovered")).unwrap();
    assert_eq!(recovered.import_lit(&archive).unwrap(), id);
    verify(&recovered);
    let restored_root = temp.path().join("restored");
    Library::restore_snapshot_new(&snapshot, &restored_root).unwrap();
    let restored = Library::open(restored_root).unwrap();
    verify(&restored);
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    assert_eq!(fs::read(&edited).unwrap(), edited_bytes);
    println!("Intrinsic image region source recovered from single .lit and snapshot/index rebuild: exact attachment version, external delta id, PDF geometry, PNG bytes, search and both original/edited PDF bytes verified");
}

#[test]
#[ignore = "requires native PDFium"]
fn actual_strict_stored_annotation_projection_exports_only_verified_regions() {
    let tmp = tempfile::tempdir().unwrap();
    let original = tmp.path().join("original.pdf");
    let output = tmp.path().join("annotated.pdf");
    put(&original, "Independent source", 0);
    let baseline = fs::read(&original).unwrap();
    let engine = PdfEngine::bind(None).unwrap();
    let anchor = serde_json::json!({
        "coordinate_space":"normalized-visible-top-left-v1",
        "rect":[0.1,0.2,0.6,0.5],
        "rects":[[0.1,0.2,0.6,0.3],[0.1,0.4,0.6,0.5]],
        "external_rgba":[20,40,60,100],
    });
    let project = |kind, a: &serde_json::Value| {
        litshop_pdf::project_stored_annotation(
            kind, Some(0), None, a, None, "Exact quote", "Separate comment",
        )
    };
    let valid = project("highlight", &anchor).unwrap();
    assert!(project("ink", &anchor).is_err());
    let mut bad = anchor.clone();
    bad["rects"] = serde_json::json!([[0.1,0.2,0.6,0.3],["invalid"]]);
    assert!(project("highlight", &bad).is_err());
    let report = engine.export_annotated_pdf(&original, &output, &[valid]).unwrap();
    assert_eq!(report.annotations_written, 1);
    assert_eq!(engine.annotation_count(&original, 1).unwrap(), 0);
    assert_eq!(engine.annotation_count(&output, 1).unwrap(), 1);
    let embedded = engine.embedded_annotations(&output).unwrap();
    assert_eq!(embedded.len(), 1);
    assert_eq!(embedded[0].export_kind, Some(AnnotationKind::Highlight));
    assert_eq!(embedded[0].rects.len(), 2);
    assert_eq!(embedded[0].contents.as_deref(), Some("Separate comment"));
    assert_eq!(fs::read(&original).unwrap(), baseline);
    assert_eq!(engine.extract_text(&output, 1).unwrap(), engine.extract_text(&original, 1).unwrap());
}
