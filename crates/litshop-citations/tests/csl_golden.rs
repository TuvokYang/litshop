use anyhow::Result;
use litshop_citations::{render, unit_to_csl, CitationCluster, CitationItemRequest, CitationRequest};
use litshop_core::{Library, Metadata};
use serde_json::{json, Value};
use std::collections::BTreeMap;
fn normalized(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn request(id: &str, style: &str, locale: &str, locator: Option<String>) -> CitationRequest {
    CitationRequest {
        api_version: 1,
        document_id: "golden-doc".into(),
        document_revision: 42,
        style: style.into(),
        locale: Some(locale.into()),
        clusters: vec![CitationCluster {
            id: "first".into(),
            items: vec![CitationItemRequest {
                unit_id: id.into(),
                locator,
                label: Some("page".into()),
                purpose: None,
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}
#[test]
fn golden_standard_styles_and_locale() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/csl_golden.json"))?;
    let r = &fixture["record"];
    let temp = tempfile::tempdir()?;
    let mut lib = Library::open(temp.path())?;
    let id = lib.create_with_metadata(
        r["title"].as_str().unwrap(),
        Metadata {
            creators: vec!["Jane Doe".into()],
            date: Some(r["year"].as_str().unwrap().into()),
            publication: Some(r["journal"].as_str().unwrap().into()),
            item_type: Some("article-journal".into()),
            doi: Some(r["doi"].as_str().unwrap().into()),
            extra: BTreeMap::from([
                ("volume".into(), "12".into()),
                ("issue".into(), "3".into()),
                ("page".into(), "10-20".into()),
            ]),
            ..Default::default()
        },
    )?;
    for test in fixture["styles"].as_array().unwrap() {
        let style = test["style"].as_str().unwrap();
        let o = render(
            &lib,
            &request(
                &id,
                style,
                test["locale"].as_str().unwrap(),
                test["locator"].as_str().map(str::to_owned),
            ),
        )?;
        println!(
            "{style}: citation={:?}; bibliography={:?}",
            o.clusters[0].text.plain, o.bibliography[0].text.plain
        );
        assert_eq!(
            normalized(&o.clusters[0].text.plain),
            test["citation"].as_str().unwrap(),
            "CSL golden style {style}"
        );
        assert_eq!(o.bibliography[0].unit_id, id);
        assert!(o.bibliography[0]
            .text
            .plain
            .to_lowercase()
            .contains("example research"));
        assert_eq!(o.document_revision, 42);
        assert!(o.unit_revisions.contains_key(&id));
    }
    let mut custom = request(&id, "custom", "en-US", Some("42".into()));
    custom.style_xml = Some(include_str!("fixtures/lit-fixture.csl").into());
    custom.locale_xml = vec![include_str!("fixtures/lit-locale.xml").into()];
    let o = render(&lib, &custom)?;
    assert_eq!(o.clusters[0].text.plain, "(Doe, 2024, pg 42)");
    assert_eq!(o.bibliography[0].text.plain, "Example research. 2024.");
    Ok(())
}
#[test]
fn structured_migration_roles_and_identifier_normalization() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut lib = Library::open(temp.path())?;
    let id=lib.create_with_metadata("Edited volume chapter",Metadata{creators:vec!["Jane Doe".into(),"Grace Editor".into()],item_type:Some("bookSection".into()),date:Some("2024".into()),doi:Some("HTTPS://DOI.ORG/10.1234%2FEXAMPLE".into()),extra:BTreeMap::from([("ISBN".into(),"0-306-40615-2".into()),("zotero_metadata".into(),json!({"creators":[{"given":"Jane","family":"Doe","role":"author","literal_name":false},{"given":"Grace","family":"Editor","role":"editor","literal_name":false}]}).to_string())]),..Default::default()})?;
    let csl = unit_to_csl(&lib.load(&id)?);
    assert_eq!(csl["DOI"], "10.1234/example");
    assert_eq!(csl["ISBN"], "9780306406157");
    assert_eq!(csl["author"].as_array().unwrap().len(), 1);
    assert_eq!(csl["author"][0]["family"], "Doe");
    assert_eq!(csl["editor"][0]["family"], "Editor");
    let o = render(&lib, &request(&id, "apa", "en-US", None))?;
    assert_eq!(o.clusters[0].text.plain, "(Doe, 2024)");
    let invalid = lib.create_with_metadata(
        "Invalid legacy DOI",
        Metadata {
            doi: Some("not-a-doi".into()),
            extra: BTreeMap::from([
                ("ISBN".into(), "9780306406158".into()),
                (
                    "csl_json".into(),
                    json!({"DOI":"10.9999/stale"}).to_string(),
                ),
            ]),
            ..Default::default()
        },
    )?;
    let csl = unit_to_csl(&lib.load(&invalid)?);
    assert!(csl.get("DOI").is_none());
    assert!(csl.get("ISBN").is_none());
    Ok(())
}

#[test]
fn local_dependent_style_parent_identity_and_locale() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut lib = Library::open(temp.path())?;
    let id = lib.create_with_metadata(
        "Example research",
        Metadata {
            creators: vec!["Jane Doe".into()],
            date: Some("2024".into()),
            ..Default::default()
        },
    )?;
    let parent = include_str!("fixtures/lit-fixture.csl");
    let dependent = |href: &str| {
        format!(
            r#"<style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" default-locale="en-US"><info><title>Independent adaptation</title><id>https://example.org/csl/adaptation</id><link href="{href}" rel="independent-parent"/><updated>2025-01-01T00:00:00+00:00</updated></info></style>"#
        )
    };
    let mut baseline = request(&id, "custom", "en-US", Some("42".into()));
    baseline.style_xml = Some(parent.into());
    baseline.locale_xml = vec![include_str!("fixtures/lit-locale.xml").into()];
    let expected = render(&lib, &baseline)?;
    let mut req = baseline.clone();
    req.locale = None; // dependent sets the locale explicitly
    req.style_xml = Some(dependent("https://example.org/csl/lit-fixture"));
    assert!(render(&lib, &req).is_err()); // no remote parent retrieval
    req.parent_style_xml = Some(parent.into());
    let out = render(&lib, &req)?;
    assert_eq!(out.clusters[0].text.plain, expected.clusters[0].text.plain);
    assert_eq!(
        out.bibliography[0].text.html,
        expected.bibliography[0].text.html
    );
    req.style_xml = Some(dependent("https://wrong.example/csl/lit-fixture"));
    assert!(render(&lib, &req).is_err());
    req.style_xml = baseline.style_xml.clone();
    assert!(render(&lib, &req).is_err()); // redundant parent is an error
    let archived_parent = hayagriva::archive::ArchivedStyle::by_name("apa")
        .unwrap()
        .get();
    let hayagriva::citationberg::Style::Independent(apa) = archived_parent else {
        panic!("bundled APA must be independent")
    };
    let mut archived = request(&id, "custom", "en-US", None);
    archived.style_xml = Some(dependent(&apa.info.id));
    assert_eq!(
        render(&lib, &archived)?.clusters[0].text.plain,
        render(&lib, &request(&id, "apa", "en-US", None))?.clusters[0]
            .text
            .plain
    );
    archived.style_xml = Some(dependent("https://wrong.example/styles/apa"));
    assert!(render(&lib, &archived).is_err());
    Ok(())
}

#[test]
fn date_interval_render_fails_without_panic_or_metadata_loss() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut lib = Library::open(temp.path())?;
    for (field, date) in [
        ("issued", json!({"date-parts":[[2022,11],[2023,2,3]]})),
        ("accessed", json!({"raw":"2022-11/2023-02-03"})),
    ] {
        let mut raw = json!({"type":"book","title":"Date interval fixture"});
        raw[field] = date.clone();
        let id = lib.create_with_metadata(
            "Date interval fixture",
            Metadata {
                item_type: Some("book".into()),
                date: (field == "issued").then(|| "2022-11/2023-02-03".into()),
                extra: BTreeMap::from([("csl_json".into(), raw.to_string())]),
                ..Default::default()
            },
        )?;
        let error = render(&lib, &request(&id, "apa", "en-US", None)).unwrap_err();
        assert!(
            error.to_string().contains("cannot render intervals"),
            "{error}"
        );
        assert_eq!(unit_to_csl(&lib.load(&id)?)[field], date);
        lib.verify_unit(&id)?;
    }
    let malformed = json!({"date-parts":[[]]});
    let id = lib.create_with_metadata(
        "Malformed date fixture",
        Metadata {
            extra: BTreeMap::from([("csl_json".into(), json!({"accessed":malformed}).to_string())]),
            ..Default::default()
        },
    )?;
    let error = render(&lib, &request(&id, "apa", "en-US", None)).unwrap_err();
    assert!(
        error.to_string().contains("malformed CSL date components"),
        "{error}"
    );
    assert_eq!(unit_to_csl(&lib.load(&id)?)["accessed"], malformed);
    Ok(())
}

#[test]
fn native_edtf_approximation_and_uncertain_literal_preservation() -> Result<()> {
    use litshop_citations::{export_bibliography, BibliographyFormat};
    let t = tempfile::tempdir()?;
    let mut lib = Library::open(t.path())?;
    for raw in ["2022~", "2022?", "2022%", "2022/..", "19XX"] {
        let id = lib.create_with_metadata(
            "Synthetic date",
            Metadata {
                date: Some(raw.into()),
                ..Default::default()
            },
        )?;
        let csl = unit_to_csl(&lib.load(&id)?);
        if raw == "2022~" {
            assert_eq!(csl["issued"], json!({"date-parts":[[2022]],"circa":true}));
        } else {
            assert_eq!(csl["issued"], json!({"literal":raw}));
            assert!(render(&lib, &request(&id, "apa", "en-US", None))
                .unwrap_err()
                .to_string()
                .contains("EDTF"));
        }
        let bib = export_bibliography(&lib, &[id.clone()], BibliographyFormat::BibTex)?;
        assert!(bib.contains(&format!("date = {{{raw}}}")), "{bib}");
        assert!(
            !bib.contains("  year ="),
            "qualifier must not silently become a legacy exact year"
        );
        lib.verify_unit(&id)?;
    }
    Ok(())
}

#[test]
fn zotero_base_field_projection_respects_native_edits() -> Result<()> {
    let t = tempfile::tempdir()?;
    let mut lib = Library::open(t.path())?;
    let mut metadata = Metadata {
        item_type: Some("thesis".into()),
        date: Some("2024-00-00 2024".into()),
        publication: Some("Fixture University".into()),
        creators: vec!["Jane Doe".into()],
        extra: BTreeMap::from([
            ("zotero_source".into(), "{}".into()),
            ("date".into(), "2024-00-00 2024".into()),
            ("zotero_base_type".into(), "thesis".into()),
            ("zotero_native_publication_field".into(), "publisher".into()),
            (
                "zotero_base_fields".into(),
                json!({"publisher":"university","type":"thesisType"}).to_string(),
            ),
            ("university".into(), "Fixture University".into()),
            ("thesisType".into(), "Doctoral thesis".into()),
            ("numPages".into(), "90".into()),
        ]),
        ..Default::default()
    };
    let id = lib.create_with_metadata("Thesis fixture", metadata.clone())?;
    let csl = unit_to_csl(&lib.load(&id)?);
    assert_eq!(csl["publisher"], "Fixture University");
    assert_eq!(csl["genre"], "Doctoral thesis");
    assert_eq!(csl["number-of-pages"], "90");
    assert_eq!(csl["issued"], json!({"date-parts":[[2024]]}));
    metadata.publication = Some("User edited press".into());
    metadata.date = Some("2025-00-00 circa 2025".into());
    lib.set_metadata(&id, metadata.clone())?;
    let csl = unit_to_csl(&lib.load(&id)?);
    assert_eq!(csl["publisher"], "User edited press");
    assert_eq!(csl["issued"], json!({"literal":"2025-00-00 circa 2025"}));
    metadata.publication = None;
    metadata.date = None;
    lib.set_metadata(&id, metadata)?;
    let csl = unit_to_csl(&lib.load(&id)?);
    assert!(
        csl.get("publisher").is_none(),
        "stale source publisher resurrected"
    );
    assert!(csl.get("issued").is_none(), "stale source date resurrected");
    // CSL JSON interchange must not parse a numeric-prefix literal as an exact year.
    let literal = "2020-00-00 circa 2020";
    let cid = lib.create_with_metadata(
        "CSL literal reimport",
        Metadata {
            date: Some(literal.into()),
            extra: BTreeMap::from([(
                "csl_json".into(),
                json!({"issued":{"literal":literal}}).to_string(),
            )]),
            ..Default::default()
        },
    )?;
    assert_eq!(
        unit_to_csl(&lib.load(&cid)?)["issued"],
        json!({"literal":literal})
    );
    Ok(())
}

#[test]
fn manual_dates_are_complete_calendar_or_explicit_literal() -> Result<()> {
    use litshop_citations::{export_bibliography, BibliographyFormat};
    let dir = tempfile::tempdir()?;
    let mut lib = Library::open(dir.path())?;
    for (raw, expected) in [
        ("2024", json!({"date-parts":[[2024]]})),
        ("2024-02", json!({"date-parts":[[2024,2]]})),
        ("2024/2/29", json!({"date-parts":[[2024,2,29]]})),
        ("2024-2-29", json!({"date-parts":[[2024,2,29]]})),
        ("2022/2023", json!({"date-parts":[[2022],[2023]]})),
        (
            "2022-11/2023-02-03",
            json!({"date-parts":[[2022,11],[2023,2,3]]}),
        ),
        (
            "2024/2/29~",
            json!({"date-parts":[[2024,2,29]],"circa":true}),
        ),
        ("2022~", json!({"date-parts":[[2022]],"circa":true})),
    ] {
        let id = lib.create_with_metadata(
            "Calendar date",
            Metadata {
                date: Some(raw.into()),
                ..Default::default()
            },
        )?;
        assert_eq!(unit_to_csl(&lib.load(&id)?)["issued"], expected, "{raw}");
        let output: Value = serde_json::from_str(&export_bibliography(
            &lib,
            &[id.clone()],
            BibliographyFormat::CslJson,
        )?)?;
        assert_eq!(output[0]["issued"], expected);
        lib.verify_unit(&id)?;
    }
    for raw in [
        "2024-02-31",
        "2023-02-29",
        "2024-00-01",
        "2024-13",
        "2024/02/31",
        "2024-02-29garbage",
        "2024-02-29T15:00:00Z",
        "2024-02-00 other",
        "2024-11/2024-02",
        "2023/2022",
        "2022?",
        "2022/..",
        "2024 trailing text",
    ] {
        let id = lib.create_with_metadata(
            "Invalid/unsupported native date",
            Metadata {
                date: Some(raw.into()),
                ..Default::default()
            },
        )?;
        let source = lib.load(&id)?;
        assert_eq!(
            unit_to_csl(&source)["issued"],
            json!({"literal":raw}),
            "{raw}"
        );
        let error = render(&lib, &request(&id, "apa", "en-US", None)).unwrap_err();
        assert!(
            error.to_string().contains("date") || error.to_string().contains("EDTF"),
            "{raw}: {error}"
        );
        let csl: Value = serde_json::from_str(&export_bibliography(
            &lib,
            &[id.clone()],
            BibliographyFormat::CslJson,
        )?)?;
        assert_eq!(csl[0]["issued"], json!({"literal":raw}));
        let ris = export_bibliography(&lib, &[id.clone()], BibliographyFormat::Ris)?;
        assert!(
            ris.contains(&format!("DA  - {raw}")) && !ris.contains("PY  - "),
            "{ris}"
        );
        let endnote = export_bibliography(&lib, &[id.clone()], BibliographyFormat::EndNoteTagged)?;
        assert!(endnote.contains(&format!("%D {raw}")), "{endnote}");
        let bib = export_bibliography(&lib, &[id.clone()], BibliographyFormat::BibTex)?;
        assert!(
            bib.contains("  date = ") && !bib.contains("  year = "),
            "{bib}"
        );
        assert_eq!(lib.load(&id)?, source);
        lib.verify_unit(&id)?;
    }
    let range = lib.create_with_metadata(
        "Exact interval",
        Metadata {
            date: Some("2022/2023".into()),
            ..Default::default()
        },
    )?;
    let ris = export_bibliography(&lib, &[range.clone()], BibliographyFormat::Ris)?;
    assert!(ris.contains("DA  - 2022/2023") && !ris.contains("PY  - "));
    let bib = export_bibliography(&lib, &[range], BibliographyFormat::BibTex)?;
    assert!(bib.contains("date = {2022/2023}") && !bib.contains("  year = "));
    Ok(())
}

#[test]
fn malformed_source_calendar_is_inert_and_runtime_rejects_before_upstream() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut lib = Library::open(dir.path())?;
    for raw in [
        json!({"raw":"2024-00-00"}),
        json!({"raw":"2024-02-31"}),
        json!({"raw":"2024-02-29garbage"}),
        json!({"date-parts":[[2024,0,1]]}),
        json!({"date-parts":[[2024,2,31]]}),
        json!({"date-parts":[[2023,2,29]]}),
        json!({"date-parts":[[2024,2,29,7]]}),
        json!({"date-parts":[[2024,11],[2024,2]]}),
        json!({"date-parts":[[2024]],"raw":"2023"}),
    ] {
        let source = json!({"accessed":raw});
        let id = lib.create_with_metadata(
            "Preserved malformed external date",
            Metadata {
                extra: BTreeMap::from([("csl_json".into(), source.to_string())]),
                ..Default::default()
            },
        )?;
        assert_eq!(unit_to_csl(&lib.load(&id)?)["accessed"], raw);
        let error = render(&lib, &request(&id, "apa", "en-US", None)).unwrap_err();
        assert!(
            error.to_string().contains("malformed CSL")
                || error.to_string().contains("conflicting raw and typed"),
            "{raw}: {error}"
        );
        lib.verify_unit(&id)?;
    }
    let opaque = json!({"date-parts":[[2024,{"session":"DO_NOT_EXPORT_NESTED_DATE"},"DO_NOT_EXPORT_OPAQUE_COMPONENT"]],"raw":{"token":"DO_NOT_EXPORT_RAW"},"literal":{"secret":"DO_NOT_EXPORT_LITERAL"},"season":{"private":"DO_NOT_EXPORT_SEASON"},"unrecognized":"DO_NOT_EXPORT_UNKNOWN"});
    let source = json!({"accessed":opaque});
    let id = lib.create_with_metadata(
        "Nested malformed date source",
        Metadata {
            extra: BTreeMap::from([("csl_json".into(), source.to_string())]),
            ..Default::default()
        },
    )?;
    let m = lib.load(&id)?;
    assert_eq!(
        serde_json::from_str::<Value>(&m.metadata.extra["csl_json"])?,
        source
    );
    let effective = unit_to_csl(&m);
    assert_eq!(
        effective["accessed"]["date-parts"],
        json!([[2024, null, null]])
    );
    assert!(!effective.to_string().contains("DO_NOT_EXPORT"));
    for format in [
        litshop_citations::BibliographyFormat::CslJson,
        litshop_citations::BibliographyFormat::BibTex,
        litshop_citations::BibliographyFormat::Ris,
    ] {
        assert!(
            !litshop_citations::export_bibliography(&lib, &[id.clone()], format)?
                .contains("DO_NOT_EXPORT")
        );
    }
    assert!(render(&lib, &request(&id, "apa", "en-US", None)).is_err());
    let conflict = json!({"date-parts":[[2024]],"raw":"2023"});
    let id = lib.create_with_metadata(
        "Contradictory source date",
        Metadata {
            date: Some("2024".into()),
            extra: BTreeMap::from([("csl_json".into(), json!({"issued":conflict}).to_string())]),
            ..Default::default()
        },
    )?;
    assert_eq!(unit_to_csl(&lib.load(&id)?)["issued"], conflict);
    let ris = litshop_citations::export_bibliography(
        &lib,
        &[id.clone()],
        litshop_citations::BibliographyFormat::Ris,
    )?;
    assert!(
        ris.contains("DA  - conflicting source dates:") && !ris.contains("PY  - "),
        "{ris}"
    );
    let bib = litshop_citations::export_bibliography(
        &lib,
        &[id.clone()],
        litshop_citations::BibliographyFormat::BibTex,
    )?;
    assert!(
        bib.contains("conflicting source dates:") && !bib.contains("  year = "),
        "{bib}"
    );
    let endnote = litshop_citations::export_bibliography(
        &lib,
        &[id],
        litshop_citations::BibliographyFormat::EndNoteTagged,
    )?;
    assert!(
        endnote.contains("%D conflicting source dates:"),
        "{endnote}"
    );
    let invalid = json!({"date-parts":[[2024,2,31]],"raw":"2023"});
    let id = lib.create_with_metadata(
        "Malformed typed source with raw fallback",
        Metadata {
            date: Some("2024-02-31".into()),
            extra: BTreeMap::from([("csl_json".into(), json!({"issued":invalid}).to_string())]),
            ..Default::default()
        },
    )?;
    assert_eq!(unit_to_csl(&lib.load(&id)?)["issued"], invalid);
    let ris =
        litshop_citations::export_bibliography(&lib, &[id], litshop_citations::BibliographyFormat::Ris)?;
    assert!(
        ris.contains("DA  - invalid source date components:") && !ris.contains("PY  - "),
        "{ris}"
    );
    // A new imported source date marker distinguishes a user's subsequent
    // explicit exact-year edit from the original approximate year.
    let mut md = Metadata {
        date: Some("2024~".into()),
        extra: BTreeMap::from([
            (
                "csl_json".into(),
                json!({"issued":{"date-parts":[[2024]],"circa":true}}).to_string(),
            ),
            ("lit_source_date_display_v1".into(), "2024~".into()),
        ]),
        ..Default::default()
    };
    let id = lib.create_with_metadata("Approximate source", md.clone())?;
    assert_eq!(
        unit_to_csl(&lib.load(&id)?)["issued"],
        json!({"date-parts":[[2024]],"circa":true})
    );
    md.date = Some("2024".into());
    lib.set_metadata(&id, md)?;
    assert_eq!(
        unit_to_csl(&lib.load(&id)?)["issued"],
        json!({"date-parts":[[2024]]})
    );
    // Legacy normalized Zotero source is allowed only while exact source
    // provenance still matches the native date, never after a manual edit.
    let mut md = Metadata {
        date: Some("2024-00-00 2024".into()),
        extra: BTreeMap::from([
            ("zotero_source".into(), "{}".into()),
            ("date".into(), "2024-00-00 2024".into()),
        ]),
        ..Default::default()
    };
    let id = lib.create_with_metadata("Zotero source date", md.clone())?;
    assert_eq!(
        unit_to_csl(&lib.load(&id)?)["issued"],
        json!({"date-parts":[[2024]]})
    );
    md.date = Some("2025-02-00 February 2025".into());
    lib.set_metadata(&id, md)?;
    assert_eq!(
        unit_to_csl(&lib.load(&id)?)["issued"],
        json!({"literal":"2025-02-00 February 2025"})
    );
    Ok(())
}

#[test]
fn retrieval_dates_export_without_publication_date_invention() -> Result<()> {
    use litshop_citations::{export_bibliography, BibliographyFormat};
    let temp = tempfile::tempdir()?;
    let mut lib = Library::open(temp.path())?;
    for (accessed, ris_date, bib_date) in [
        (json!({"date-parts":[[2024,2,29]]}), "2024/02/29", "2024-02-29"),
        (json!({"date-parts":[[2024]],"circa":true}), "2024~", "2024~"),
        (json!({"literal":"Spring 2024"}), "Spring 2024", "Spring 2024"),
    ] {
        let id = lib.create_with_metadata("Synthetic web reference", Metadata {
            item_type: Some("webpage".into()),
            extra: std::collections::BTreeMap::from([("csl_json".into(), json!({"accessed":accessed}).to_string())]),
            ..Default::default()
        })?;
        let original = lib.load(&id)?;
        assert_eq!(unit_to_csl(&original)["accessed"], accessed);
        let ris = export_bibliography(&lib, &[id.clone()], BibliographyFormat::Ris)?;
        assert!(ris.contains(&format!("Y2  - {ris_date}\n")), "{ris}");
        assert!(!ris.contains("PY  - ") && !ris.contains("DA  - "));
        let bib = export_bibliography(&lib, &[id.clone()], BibliographyFormat::BibTex)?;
        assert!(bib.contains(&format!("  urldate = {{{bib_date}}},\n")), "{bib}");
        assert!(!bib.contains("  date = ") && !bib.contains("  year = "));
        assert_eq!(lib.load(&id)?, original);
        lib.verify_unit(&id)?;
    }
    Ok(())
}
