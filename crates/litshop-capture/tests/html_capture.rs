use anyhow::Result;
use litshop_capture::{
    capture,
    html::{
        capture_html, extract_html_metadata, project_translator_document, translator_web_input,
    },
    CaptureRequest,
};
use litshop_core::Library;
use serde_json::json;
const ARTICLE: &str = include_str!("fixtures/html/scholarly_article.html");
const BOOK: &str = include_str!("fixtures/html/book_jsonld.html");
const MALFORMED: &str = include_str!("fixtures/html/malformed.html");
#[test]
fn real_html_metadata_precedence_canonical_identifiers_and_unknown_fields() -> Result<()> {
    let m = extract_html_metadata(ARTICLE, Some("https://example.org/view?id=123"))?;
    assert_eq!(m.title, "Evidence-aware Literature Capture");
    assert_eq!(m.metadata["type"], "article-journal");
    assert_eq!(m.metadata["DOI"], "10.1234/evidence");
    assert_eq!(m.metadata["PMID"], "123");
    assert_eq!(m.metadata["issued"]["date-parts"], json!([[2025, 2, 3]]));
    assert_eq!(
        m.metadata["container-title"],
        "Journal of Open Research Fixtures"
    );
    assert_eq!(m.metadata["page"], "42-57");
    assert_eq!(m.metadata["author"][0]["family"], "Doe");
    assert_eq!(m.metadata["author"][1]["family"], "张");
    assert_eq!(
        m.metadata["URL"],
        "https://example.org/research/2025/article"
    );
    assert_eq!(
        m.metadata["source-bibliographic-meta"]["citation_custom_field"][0],
        "Preserve publisher-specific bibliographic extension"
    );
    assert!(!m.metadata.to_string().contains("NEVER_RETAIN_SECRET"));
    let book = extract_html_metadata(BOOK, Some("https://example.org/book"))?;
    assert_eq!(book.title, "Portable Research Archives");
    assert_eq!(book.metadata["ISBN"], "9780306406157");
    assert_eq!(book.metadata["editor"][0]["family"], "Hopper");
    assert_eq!(book.metadata["publisher"], "Fixture Press");
    let bad = extract_html_metadata(MALFORMED, Some("https://example.org/bad"))?;
    assert_eq!(bad.title, "Malformed fixture");
    assert!(bad.metadata.get("DOI").is_none());
    assert!(bad.metadata.get("ISBN").is_none());
    assert!(bad.warnings.iter().any(|w| w.contains("Malformed JSON-LD")));
    assert_eq!(
        bad.metadata["source-bibliographic-meta"]["citation_extra_unknown"][0],
        "original value"
    );
    assert!(!bad.metadata.to_string().contains("secret-value"));
    Ok(())
}
#[test]
fn actual_css_projection_matches_document_and_rejects_invalid_selectors() -> Result<()> {
    let selectors = vec![
        "meta[name='citation_title']".into(),
        "article#paper > h1".into(),
        "article a.download[href$='.pdf']".into(),
        ".references li:nth-child(2)".into(),
        "article img[alt]".into(),
        ".missing".into(),
    ];
    let d = project_translator_document(ARTICLE, "https://example.org/view", &selectors)?;
    assert_eq!(
        d.selectors[&selectors[0]][0].attributes["content"],
        "Evidence-aware Literature Capture"
    );
    assert_eq!(
        d.selectors[&selectors[1]][0].text,
        "Evidence-aware Literature Capture"
    );
    let a = &d.selectors[&selectors[2]][0];
    assert_eq!(a.attributes["href"], "files/paper.pdf");
    assert_eq!(
        a.href.as_deref(),
        Some("https://example.org/research/2025/files/paper.pdf")
    );
    assert_eq!(d.selectors[&selectors[3]][0].text, "Beta");
    assert_eq!(
        d.selectors[&selectors[4]][0].src.as_deref(),
        Some("https://example.org/research/2025/figures/figure.png")
    );
    assert!(d.selectors[&selectors[5]].is_empty());
    assert!(
        project_translator_document(ARTICLE, "https://example.org/view", &["???".into()]).is_err()
    );
    let input = translator_web_input(ARTICLE, "https://example.org/view", &selectors, vec![])?;
    input.validate()?;
    Ok(())
}
#[test]
fn real_html_capture_restorable_with_explicit_metadata_precedence() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut l = Library::open(temp.path())?;
    let id = capture_html(&mut l, ARTICLE, Some("https://example.org/view"), vec![])?;
    let m = l.load(&id)?;
    assert_eq!(m.metadata.doi.as_deref(), Some("10.1234/evidence"));
    assert_eq!(m.attachments.len(), 1);
    l.verify_unit(&id)?;
    let id2 = capture(
        &mut l,
        CaptureRequest {
            operation_id: None,
            expected_capture_scope: None,
            api_version: 1,
            title: "User corrected title".into(),
            html: Some(MALFORMED.into()),
            metadata: json!({"DOI":" DOI:10.5555/USER ","ISBN":"ISBN-10: 0-306-40615-2"}),
            ..Default::default()
        },
    )?;
    let m = l.load(&id2)?;
    assert_eq!(m.title, "User corrected title");
    assert_eq!(m.metadata.doi.as_deref(), Some("10.5555/user"));
    assert_eq!(m.metadata.extra["ISBN"], "9780306406157");
    assert_eq!(m.metadata.extra["source_doi"], " DOI:10.5555/USER ");
    let snapshot = l.unit_path(&id2)?.join(&m.attachments[0].relative_path);
    let body = std::fs::read_to_string(snapshot)?;
    assert!(!body.contains("should never execute"));
    assert!(!body.contains("<iframe"));
    assert!(body.contains("Content-Security-Policy"));
    let archive = temp.path().join("capture.lit");
    l.export_lit(&id2, &archive)?;
    let other = tempfile::tempdir()?;
    let mut restored = Library::open(other.path())?;
    let same = restored.import_lit(&archive)?;
    assert_eq!(
        restored.load(&same)?.metadata.extra["ISBN"],
        "9780306406157"
    );
    Ok(())
}

#[test]
fn scholarly_search_row_scoped_css_projection() -> anyhow::Result<()> {
    // Original representative fixture shaped around the real arXiv search
    // markup: distinguish per-result children, not global selector results.
    let doc = r#"<html><title>Search</title><body><ol><li class="arxiv-result"><div class="list-title"><a href="/abs/2401.00001">arXiv:2401.00001</a></div><p class="title">First evidence</p></li><li class="arxiv-result"><div class="list-title"><a href="/abs/2401.00002">arXiv:2401.00002</a></div><p class="title">Second evidence</p></li></ol></body></html>"#;
    let projection = litshop_capture::html::project_translator_document(
        doc,
        "https://arxiv.org/search/?query=evidence",
        &[
            ".arxiv-result => .list-title a".into(),
            ".arxiv-result => p.title".into(),
        ],
    )?;
    let rows = &projection.selectors[".arxiv-result"];
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].selectors["p.title"][0].text, "First evidence");
    assert_eq!(rows[1].selectors["p.title"][0].text, "Second evidence");
    assert_eq!(
        rows[1].selectors[".list-title a"][0].href.as_deref(),
        Some("https://arxiv.org/abs/2401.00002")
    );
    assert!(!projection.selectors.contains_key("p.title"));
    assert!(litshop_capture::html::project_translator_document(
        doc,
        "https://arxiv.org/search/",
        &[".none => ???".into()]
    )
    .is_err());
    Ok(())
}

#[test]
fn exact_native_browser_raw_date_and_html_precision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut lib = Library::open(dir.path())?;
    for (i, (raw, date, issued)) in [
        (
            "2024/2/29",
            "2024-02-29",
            json!({"date-parts":[[2024,2,29]]}),
        ),
        (
            "2022-11/2023-02-03",
            "2022-11/2023-02-03",
            json!({"date-parts":[[2022,11],[2023,2,3]]}),
        ),
        (
            "2022~",
            "2022~",
            json!({"date-parts":[[2022]],"circa":true}),
        ),
        ("2022?", "2022?", json!({"literal":"2022?"})),
        ("2024-02-31", "2024-02-31", json!({"literal":"2024-02-31"})),
        (
            "2024-02-29T15:09:08+08:00",
            "2024-02-29",
            json!({"date-parts":[[2024,2,29]]}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let html = format!("<html><head><title>Date fixture {i}</title><meta name='citation_publication_date' content='{raw}'><meta name='DC.date' content='1999'></head><body>Fixture</body></html>");
        let inferred = extract_html_metadata(&html, Some("https://example.invalid/"))?;
        assert_eq!(inferred.metadata["issued"], issued);
        assert_eq!(inferred.metadata["date"], raw);
        let html_id = capture_html(&mut lib, &html, Some("https://example.invalid/"), vec![])?;
        let offline_id = capture(
            &mut lib,
            CaptureRequest {
                api_version: 1,
                title: format!("Offline browser fixture {i}"),
                html: Some(html.replace(raw, "1998")),
                metadata: json!({"date":raw}),
                ..Default::default()
            },
        )?;
        let metadata_id = capture(
            &mut lib,
            CaptureRequest {
                api_version: 1,
                title: format!("Metadata browser fixture {i}"),
                metadata: json!({"date":raw}),
                ..Default::default()
            },
        )?;
        for id in [html_id, offline_id, metadata_id] {
            lib.verify_unit(&id)?;
            let m = lib.load(&id)?;
            assert_eq!(m.metadata.date.as_deref(), Some(date), "source {raw}");
            let csl: serde_json::Value = serde_json::from_str(&m.metadata.extra["csl_json"])?;
            assert_eq!(csl["issued"], issued);
            assert_eq!(csl["date"], raw);
        }
    }
    // Explicit caller-supplied structured CSL remains an intentional override.
    let id = capture(
        &mut lib,
        CaptureRequest {
            api_version: 1,
            title: "Explicit date".into(),
            metadata: json!({"date":"2022?","issued":{"date-parts":[[2025,2,1]]}}),
            ..Default::default()
        },
    )?;
    assert_eq!(lib.load(&id)?.metadata.date.as_deref(), Some("2025-02-01"));
    Ok(())
}
