//! Opt-in actual independently installed Pandoc citeproc process.
use anyhow::{Context, Result};
use litshop_citations::{
    render, render_with_pandoc, unit_to_csl, CitationCluster, CitationItemRequest, CitationRequest,
};
use litshop_core::{Library, Metadata};
use serde_json::json;
use std::{collections::BTreeMap, path::PathBuf};
#[test]
#[ignore = "requires explicitly trusted LIT_TEST_PANDOC absolute executable"]
fn actual_local_citeproc_interval() -> Result<()> {
    let exe = PathBuf::from(
        std::env::var_os("LIT_TEST_PANDOC").context("trusted LIT_TEST_PANDOC required")?,
    );
    let temp = tempfile::tempdir()?;
    let mut lib = Library::open(temp.path())?;
    let interval = json!({"date-parts":[[2022,11],[2023,2,3]]});
    let first = lib.create_with_metadata(
        "Synthetic interval study",
        Metadata {
            creators: vec!["Jane Doe".into()],
            date: Some("2022-11/2023-02-03".into()),
            publication: Some("Fixture Journal".into()),
            item_type: Some("article-journal".into()),
            extra: BTreeMap::from([("csl_json".into(), json!({"issued":interval}).to_string())]),
            ..Default::default()
        },
    )?;
    let second = lib.create_with_metadata(
        "Additional fixture",
        Metadata {
            creators: vec!["Grace Other".into()],
            date: Some("2024".into()),
            ..Default::default()
        },
    )?;
    let rev = lib.load(&first)?.revision;
    let request = CitationRequest {
        api_version: 1,
        document_id: "local-citeproc-fixture".into(),
        document_revision: 8,
        style: "apa".into(),
        locale: Some("en-US".into()),
        clusters: vec![
            CitationCluster {
                id: "c1".into(),
                items: vec![CitationItemRequest {
                    unit_id: first.clone(),
                    locator: Some("42".into()),
                    label: Some("page".into()),
                    ..Default::default()
                }],
                ..Default::default()
            },
            CitationCluster {
                id: "c2".into(),
                items: vec![CitationItemRequest {
                    unit_id: first.clone(),
                    ..Default::default()
                }],
                prefix: "see ".into(),
                ..Default::default()
            },
        ],
        bibliography_only: vec![second.clone()],
        ..Default::default()
    };
    assert!(render(&lib, &request).is_err());
    let out = render_with_pandoc(&lib, &request, &exe)?;
    println!(
        "Actual local citeproc: {:?}; {:?}; bibliography {:?}",
        out.clusters[0].text.plain,
        out.clusters[1].text.plain,
        out.bibliography
            .iter()
            .map(|b| &b.text.html)
            .collect::<Vec<_>>()
    );
    assert!(
        out.clusters[0].text.plain.contains("2022–2023"),
        "{:?}",
        out.clusters[0].text.plain
    );
    assert!(out.clusters[0].text.plain.contains("42"));
    assert!(out.clusters[1].text.plain.starts_with("see "));
    assert_eq!(
        out.clusters
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        vec!["c1", "c2"]
    );
    assert_eq!(out.bibliography.len(), 2);
    assert!(out.bibliography.iter().any(|b| b.unit_id == second));
    assert!(out.bibliography.iter().any(|b| b.unit_id == first
        && b.text.html.contains("2022–2023")
        && b.text.html.contains("<i>")));
    assert_eq!(out.document_revision, 8);
    assert_eq!(out.unit_revisions[&first], rev);
    assert_eq!(unit_to_csl(&lib.load(&first)?)["issued"], interval);
    lib.verify_unit(&first)?;
    let mut unsupported = request.clone();
    unsupported.clusters[0].items[0].purpose = Some("year".into());
    assert!(render_with_pandoc(&lib, &unsupported, &exe).is_err());
    assert!(render_with_pandoc(&lib, &request, std::path::Path::new("pandoc")).is_err());
    let mut multi = request.clone();
    multi.bibliography_only.clear();
    multi.clusters[0].items.push(CitationItemRequest {
        unit_id: second.clone(),
        ..Default::default()
    });
    multi.clusters[1].items[0].purpose = Some("prose".into());
    let prose = render_with_pandoc(&lib, &multi, &exe)?;
    println!(
        "Actual multi/prose: {:?}; {:?}",
        prose.clusters[0].text.plain, prose.clusters[1].text.plain
    );
    assert!(
        prose.clusters[0].text.plain.contains("Doe")
            && prose.clusters[0].text.plain.contains("Other")
    );
    assert!(prose.clusters[1].text.plain.contains("Doe (2022–2023)"));
    multi.clusters[1].items[0].purpose = None;
    multi.style = "ieee".into();
    let ieee = render_with_pandoc(&lib, &multi, &exe)?;
    println!(
        "Actual IEEE: {:?}; {:?}",
        ieee.clusters[0].text.plain,
        ieee.bibliography
            .iter()
            .map(|b| &b.text.plain)
            .collect::<Vec<_>>()
    );
    assert!(ieee.clusters[0].text.plain.contains("1"));
    assert_eq!(
        ieee.bibliography
            .iter()
            .map(|b| b.unit_id.as_str())
            .collect::<Vec<_>>(),
        vec![first.as_str(), second.as_str()]
    );
    let mut dependent = request.clone();
    dependent.style_xml=Some(r#"<style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" default-locale="en-US"><info><title>Synthetic dependent test</title><id>https://example.org/csl/dependent</id><link href="https://example.org/csl/lit-fixture" rel="independent-parent"/><updated>2025-01-01T00:00:00+00:00</updated></info></style>"#.into());
    assert!(render_with_pandoc(&lib, &dependent, &exe).is_err());
    dependent.parent_style_xml = Some(include_str!("fixtures/lit-fixture.csl").into());
    let actual = render_with_pandoc(&lib, &dependent, &exe)?;
    println!(
        "Actual dependent style: {:?}",
        actual.clusters[0].text.plain
    );
    assert!(actual.clusters[0].text.plain.contains("2022–2023"));
    Ok(())
}
