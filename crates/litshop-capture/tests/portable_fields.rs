use anyhow::Result;
use litshop_capture::parse_bibliography;
use serde_json::Value;

#[test]
fn ris_tagged_types_suffix_and_priority() -> Result<()> {
    let fixture = "TY  - PAT\nTI  - Sample patent\nT2  - Different container\nJO  - Preferred container\nAU  - Doe, Jr., Jane\nA4  - Research Division,\nJ2  - Pref. Cont.\nET  - 2\nT3  - Series\nM3  - Technical patent\nSP  - 10\nEP  - 20\nER  -\n\nTY  - DATA\nTI  - Sample dataset\nER  -\n";
    let records = parse_bibliography(fixture, "ris")?;
    assert_eq!(records.len(), 2);
    let v: Value = serde_json::from_str(&records[0].metadata.extra["csl_json"])?;
    assert_eq!(v["type"], "patent");
    assert_eq!(v["author"][0]["suffix"], "Jr.");
    assert_eq!(v["author"][0]["given"], "Jane");
    assert_eq!(v["translator"][0]["literal"], "Research Division");
    assert_eq!(v["container-title"], "Preferred container");
    assert_eq!(v["container-title-short"], "Pref. Cont.");
    assert_eq!(v["edition"], "2");
    assert_eq!(v["collection-title"], "Series");
    assert_eq!(v["genre"], "Technical patent");
    assert_eq!(v["page"], "10-20");
    assert_eq!(records[1].metadata.item_type.as_deref(), Some("dataset"));
    Ok(())
}

#[test]
fn biblatex_and_endnote_typed_fields() -> Result<()> {
    let bib = r#"@patent{sample,title={Sample patent},author={van Doe, Jr., Jane},shorttitle={Short},edition={2},series={Series},pagetotal={20},version={1.1},type={Technical patent}}"#;
    let record = parse_bibliography(bib, "bib")?.remove(0);
    let v: Value = serde_json::from_str(&record.metadata.extra["csl_json"])?;
    assert_eq!(v["type"], "patent");
    assert_eq!(v["author"][0]["suffix"], "Jr.");
    assert_eq!(v["author"][0]["family"], "Doe");
    assert_eq!(v["author"][0]["non-dropping-particle"], "van");
    assert_eq!(record.metadata.creators, vec!["Jane van Doe, Jr."]);
    assert_eq!(v["title-short"], "Short");
    assert_eq!(v["edition"], "2");
    assert_eq!(v["collection-title"], "Series");
    assert_eq!(v["number-of-pages"], "20");
    assert_eq!(v["version"], "1.1");
    assert_eq!(v["genre"], "Technical patent");
    let enw = "%0 Patent\n%T Sample patent\n%A Doe, Jr., Jane\n%E Research Division,\n%7 2\n%S Series\n%9 Technical patent\n";
    let r = parse_bibliography(enw, "enw")?.remove(0);
    let v: Value = serde_json::from_str(&r.metadata.extra["csl_json"])?;
    assert_eq!(v["type"], "patent");
    assert_eq!(v["author"][0]["suffix"], "Jr.");
    assert_eq!(v["editor"][0]["literal"], "Research Division");
    assert_eq!(v["edition"], "2");
    assert_eq!(v["collection-title"], "Series");
    assert_eq!(v["genre"], "Technical patent");
    Ok(())
}

#[test]
fn biblatex_qualifiers_retained_as_original_native_date() -> Result<()> {
    for raw in ["2022~", "2022?", "2022%", "2022/..", "19XX"] {
        let bib = format!("@book{{fixture,title={{Synthetic date}},date={{{raw}}}}}");
        let r = parse_bibliography(&bib, "bib")?.remove(0);
        assert_eq!(r.metadata.date.as_deref(), Some(raw), "{raw}");
    }
    Ok(())
}

#[test]
fn retrieval_dates_remain_separate_from_publication_dates() -> Result<()> {
    for (format, fixture, expected) in [
        ("ris", "TY  - ELEC\nTI  - Synthetic access\nY2  - 2024/02/29/\nER  -\n", serde_json::json!({"date-parts":[[2024,2,29]]})),
        ("bib", "@online{fixture,title={Synthetic access},urldate={2024-02-29}}", serde_json::json!({"date-parts":[[2024,2,29]]})),
        ("ris", "TY  - ELEC\nTI  - Synthetic access\nY2  - 2023/02/29\nER  -\n", serde_json::json!({"literal":"2023/02/29"})),
        ("bib", "@online{fixture,title={Synthetic access},urldate={2024~}}", serde_json::json!({"date-parts":[[2024]],"circa":true})),
    ] {
        let record = parse_bibliography(fixture, format)?.remove(0);
        let v: Value = serde_json::from_str(&record.metadata.extra["csl_json"])?;
        assert_eq!(v["accessed"], expected, "{fixture}");
        assert!(record.metadata.date.is_none(), "access date became publication date");
    }
    let r = parse_bibliography("TY  - ELEC\nTI  - Synthetic separate\nPY  - 2020\nY2  - 2024/02/29/\nER  -\n", "ris")?.remove(0);
    assert_eq!(r.metadata.date.as_deref(), Some("2020"));
    Ok(())
}
