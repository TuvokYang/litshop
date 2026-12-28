//! Independent synthetic provider response fixtures, real parser/native import.
//! No network, external entities, arbitrary URL, user data or copied implementation.
use anyhow::Result;
use litshop_capture::{
    import_records, parse_identifier_response, parse_identifier_text, Identifier, IdentifierKind,
    IdentifierProvider,
};
use litshop_core::Library;
use serde_json::Value;
const PUBMED: &[u8] = include_bytes!("fixtures/identifiers/pubmed.xml");
const CROSSREF: &[u8] = include_bytes!("fixtures/identifiers/crossref.json");
const DATACITE: &[u8] = include_bytes!("fixtures/identifiers/datacite.json");
const OPENLIB: &[u8] = include_bytes!("fixtures/identifiers/open-library.json");
const ARXIV: &[u8] = include_bytes!("fixtures/identifiers/arxiv.xml");
fn id(kind: IdentifierKind, value: &str) -> Identifier {
    Identifier {
        kind,
        value: value.into(),
    }
}
fn csl(record: &litshop_capture::Record) -> Value {
    serde_json::from_str(&record.metadata.extra["csl_json"]).unwrap()
}
#[test]
fn native_pubmed_structured_metadata_and_identity() -> Result<()> {
    let request = id(IdentifierKind::Pmid, "PMID:12345678");
    let r = parse_identifier_response(&request, IdentifierProvider::Pubmed, PUBMED)?;
    let v = csl(&r);
    assert_eq!(
        r.title,
        "Independent structured PubMed & identifier fixture"
    );
    assert_eq!(r.metadata.date.as_deref(), Some("2024-02-29"));
    assert_eq!(
        r.metadata.creators,
        ["Jane Alice Doe, Jr.", "Independent Test Consortium", "Q Li"]
    );
    assert_eq!(v["author"][0]["suffix"], "Jr.");
    assert_eq!(v["author"][1]["literal"], "Independent Test Consortium");
    assert_eq!(r.metadata.extra["PMID"], "12345678");
    assert_eq!(r.metadata.extra["PMCID"], "PMC1234567");
    assert_eq!(r.metadata.doi.as_deref(), Some("10.1234/synthetic"));
    assert!(r
        .metadata
        .abstract_text
        .as_deref()
        .unwrap()
        .contains("BACKGROUND: An independently authored synthetic abstract."));
    assert!(r.metadata.tags.contains(&"Compound, Named".into()));
    let details: Value = serde_json::from_str(&r.metadata.extra["pubmed_author_details"])?;
    assert_eq!(details[0]["identifiers"][0]["source"], "ORCID");
    assert_eq!(
        details[0]["affiliations"][0]["affiliation"],
        "Synthetic Institute"
    );
    assert!(parse_identifier_response(
        &id(IdentifierKind::Pmid, "12345679"),
        IdentifierProvider::Pubmed,
        PUBMED
    )
    .is_err());
    let text = std::str::from_utf8(PUBMED)?;
    let conflict = text.replace(
        "<ArticleId IdType=\"pubmed\">12345678</ArticleId>",
        "<ArticleId IdType=\"pubmed\">12345679</ArticleId>",
    );
    assert!(
        parse_identifier_response(&request, IdentifierProvider::Pubmed, conflict.as_bytes())
            .is_err()
    );
    let entity = text.replace(
        "<!DOCTYPE PubmedArticleSet PUBLIC",
        "<!DOCTYPE PubmedArticleSet [<!ENTITY xxe SYSTEM 'file:///private'>] PUBLIC",
    );
    assert!(
        parse_identifier_response(&request, IdentifierProvider::Pubmed, entity.as_bytes()).is_err()
    );
    let unknown = text.replace("Synthetic Journal", "&unknown;");
    assert!(
        parse_identifier_response(&request, IdentifierProvider::Pubmed, unknown.as_bytes())
            .is_err()
    );
    let doi_conflict = text.replace(
        "<ArticleId IdType=\"doi\">10.1234/synthetic</ArticleId>",
        "<ArticleId IdType=\"doi\">10.1234/other</ArticleId>",
    );
    let conflict = parse_identifier_response(
        &request,
        IdentifierProvider::Pubmed,
        doi_conflict.as_bytes(),
    )?;
    assert!(conflict.metadata.doi.is_none());
    assert!(conflict.metadata.extra["doi_validation"].contains("conflicting"));
    Ok(())
}
#[test]
fn provider_identity_and_native_metadata_fidelity() -> Result<()> {
    let a = parse_identifier_response(
        &id(IdentifierKind::Doi, "10.1234/synthetic-c"),
        IdentifierProvider::Crossref,
        CROSSREF,
    )?;
    let b = parse_identifier_response(
        &id(IdentifierKind::Doi, "10.1234/synthetic-d"),
        IdentifierProvider::Datacite,
        DATACITE,
    )?;
    let c = parse_identifier_response(
        &id(IdentifierKind::Isbn, "0306406152"),
        IdentifierProvider::OpenLibrary,
        OPENLIB,
    )?;
    let d = parse_identifier_response(
        &id(IdentifierKind::Arxiv, "2401.01234"),
        IdentifierProvider::Arxiv,
        ARXIV,
    )?;
    assert_eq!(a.metadata.doi.as_deref(), Some("10.1234/synthetic-c"));
    assert_eq!(csl(&a)["event-title"], "Independent Meeting");
    assert_eq!(csl(&a)["number"], "A12");
    assert_eq!(
        a.metadata.url.as_deref(),
        Some("https://example.invalid/paper?edition=2")
    );
    assert!(!csl(&a).to_string().contains("synthetic-secret"));
    assert_eq!(
        a.metadata.abstract_text.as_deref(),
        Some("Independent source abstract.")
    );
    assert_eq!(b.metadata.date.as_deref(), Some("2025-02-03"));
    assert_eq!(
        b.metadata.publication.as_deref(),
        Some("Fixture Edited Book")
    );
    assert_eq!(csl(&b)["editor"][0]["family"], "Editor");
    assert_eq!(csl(&b)["page"], "12-19");
    assert_eq!(c.metadata.extra["ISBN"], "9780306406157");
    assert_eq!(c.metadata.date.as_deref(), Some("2004-03"));
    assert_eq!(csl(&c)["publisher-place"], "Fixture City");
    assert_eq!(csl(&c)["number-of-pages"], 321);
    assert_eq!(d.metadata.extra["arXiv"], "2401.01234v2");
    assert_eq!(d.metadata.extra["arxiv_base"], "2401.01234");
    assert_eq!(
        d.metadata.extra["arxiv_pdf_proposal"],
        "https://arxiv.org/pdf/2401.01234v2"
    );
    assert_eq!(d.metadata.date.as_deref(), Some("2024-01-02"));
    assert!(parse_identifier_response(
        &id(IdentifierKind::Doi, "10.1234/other"),
        IdentifierProvider::Crossref,
        CROSSREF
    )
    .is_err());
    assert!(parse_identifier_response(
        &id(IdentifierKind::Doi, "10.1234/synthetic-c"),
        IdentifierProvider::Datacite,
        DATACITE
    )
    .is_err());
    assert!(parse_identifier_response(
        &id(IdentifierKind::Pmid, "12345678"),
        IdentifierProvider::Crossref,
        CROSSREF
    )
    .is_err());
    assert!(parse_identifier_response(
        &id(IdentifierKind::Arxiv, "2401.01234v1"),
        IdentifierProvider::Arxiv,
        ARXIV
    )
    .is_err());
    assert!(parse_identifier_response(
        &id(IdentifierKind::Arxiv, "2401.01234v2"),
        IdentifierProvider::Arxiv,
        ARXIV
    )
    .is_ok());
    let t = tempfile::tempdir()?;
    let mut lib = Library::open(t.path())?;
    let pubmed = parse_identifier_response(
        &id(IdentifierKind::Pmid, "12345678"),
        IdentifierProvider::Pubmed,
        PUBMED,
    )?;
    let ids = import_records(&mut lib, vec![a, b, c, d, pubmed])?;
    assert_eq!(ids.len(), 5);
    for id in ids {
        lib.verify_unit(&id)?;
        assert!(lib
            .load(&id)?
            .metadata
            .extra
            .contains_key("identifier_response_sha256"));
    }
    Ok(())
}
#[test]
fn unambiguous_identifier_paste() -> Result<()> {
    for (input, expected) in [
        ("https://doi.org/10.1234/ABC", "10.1234/abc"),
        ("ISBN:0306406152", "9780306406157"),
        ("9780306406157", "9780306406157"),
        ("https://pubmed.ncbi.nlm.nih.gov/12345678/", "12345678"),
        ("https://arxiv.org/pdf/2401.01234v2.pdf", "2401.01234v2"),
        ("2401.01234", "2401.01234"),
    ] {
        assert_eq!(parse_identifier_text(input)?.value, expected);
    }
    for invalid in [
        "1234567890",
        "doi:unknown",
        "isbn:9780306406158",
        "https://example.invalid/1234",
        "arxiv:2401.01234junk",
    ] {
        assert!(parse_identifier_text(invalid).is_err());
    }
    Ok(())
}
