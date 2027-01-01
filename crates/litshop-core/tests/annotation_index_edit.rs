use anyhow::Result;
use litshop_core::{AnnotationInput, Library, PageText};
use std::fs;

// Exercise production defaults, not the opt-in index diagnostic mode.
#[test]
fn new_mark_and_recolor_preserve_pdf_text_and_searchable_quotes() -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path().join("library");
    let mut lib = Library::open(&root)?;
    let id = lib.create("PDF evidence")?;
    let path = d.path().join("paper.pdf");
    let bytes = b"%PDF-1.4\noriginal document";
    fs::write(&path, bytes)?;
    lib.add_attachment(&id, &path)?;
    let a = lib.load(&id)?.attachments[0].clone();
    let pages = vec![PageText { attachment_id: a.id.clone(), attachment_version: a.version,
        page: 1, text: "stable scientific evidence".into(), extractor:"verified-fixture".into() }];
    lib.replace_page_text_complete(&id, &a.id, a.version, &pages, 1)?;
    let mark = AnnotationInput { attachment_id:a.id.clone(), kind:"highlight".into(),
        text:"selected quotation".into(), comment:"reviewed".into(), page:Some(0),
        timestamp_ms:None, anchor:serde_json::json!({"rect":[0.1,0.2,0.3,0.4]}),
        color:Some("#FFFF00".into()) };
    let prior = lib.index_reuse_diagnostics();
    lib.add_annotation(&id, mark.clone())?;
    let mid = lib.load(&id)?;
    let mark_id = mid.annotations[0].id.clone();
    lib.update_annotation(&id, &mark_id, AnnotationInput{color:Some("#00AA88".into()), ..mark})?;
    let current = lib.load(&id)?;
    assert_eq!(current.annotations.len(), 1);
    assert_eq!(current.annotations[0].id, mark_id);
    assert_eq!(current.annotations[0].color.as_deref(), Some("#00AA88"));
    assert_eq!(lib.load_revision(&id, mid.revision)?.annotations[0].color.as_deref(), Some("#FFFF00"));
    if std::env::var_os("LIT_INDEX_REUSE_UNCHANGED").is_none() {
        assert!(lib.index_reuse_diagnostics().0 >= prior.0 + 2);
    }
    lib.verify_index()?;
    drop(lib);
    let lib = Library::open(&root)?;
    for term in ["stable scientific evidence", "selected quotation"] {
        assert_eq!(lib.search(term)?[0].id, id);
    }
    assert_eq!(fs::read(lib.unit_path(&id)?.join(a.relative_path))?, bytes);
    Ok(())
}
