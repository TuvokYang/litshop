//! Exact index coverage across several SQL/FTS batches and metadata-ready
//! completion. Fixture is synthetic native format, not copied user data.
use anyhow::Result;
use litshop_core::{Library, SearchQuery};
use serde_json::json;
use std::{fs, path::Path};
use uuid::Uuid;
fn create_fixture(root: &Path, count: u128) -> Result<Vec<String>> {
    let units = root.join("units");
    fs::create_dir_all(&units)?;
    let mut ids = Vec::new();
    for i in 1..=count {
        let id = Uuid::from_u128(i).to_string();
        let unit = units.join(&id);
        let rev = unit.join("revisions/00000000000000000001");
        fs::create_dir_all(&rev)?;
        fs::write(
            unit.join("unit.json"),
            serde_json::to_vec(
                &json!({"format":"LIT-LITERATURE-UNIT","format_version":1,"id":id}),
            )?,
        )?;
        let title = if i % 100 == 0 {
            format!("Research Batch Needle {i:06} 学术检索")
        } else {
            format!("Research Batch Plain {i:06}")
        };
        fs::write(
            rev.join("manifest.json"),
            serde_json::to_vec(
                &json!({"format_version":1,"id":id,"title":title,"revision":1,"parent_revision":null,"deleted":false,"metadata":{"tags":["batch-fixture"],"collections":["Legacy path"],"creators":["Synthetic Author"]},"notes":[],"attachments":[],"annotations":[],"deltas":[]}),
            )?,
        )?;
        ids.push(id);
    }
    Ok(ids)
}
#[test]
fn full_and_staged_fts_batches_retain_exact_hits_and_integrity() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ids = create_fixture(tmp.path(), 600)?;
    let mut lib = Library::open_metadata_ready(tmp.path())?;
    assert_eq!(lib.index_status()?.pending, 600);
    assert_eq!(lib.search("Needle")?.len(), 6); // fallback while metadata only
    lib.set_title(&ids[0], "Research Batch Needle revised 学术检索")?;
    assert_eq!(lib.index_status()?.pending, 599);
    let status = lib.complete_index_step(599)?;
    assert!(status.complete);
    lib.verify_index()?;
    assert_eq!(lib.search("Needle")?.len(), 7);
    assert_eq!(lib.search("学术检索")?.len(), 7);
    let hits = lib.search_advanced(&SearchQuery {
        text: "Needle".into(),
        tags: vec!["batch-fixture".into()],
        limit: 50,
        ..Default::default()
    })?;
    assert_eq!(hits.len(), 7);
    lib.refresh_projection(true)?;
    lib.verify_index()?;
    assert_eq!(lib.search("学术检索")?.len(), 7);
    lib.delete(&ids[0])?;
    lib.verify_index()?;
    assert_eq!(lib.search("Needle")?.len(), 6);
    drop(lib);
    let reopened = Library::open(tmp.path())?;
    assert_eq!(reopened.search("Needle")?.len(), 6);
    assert!(reopened.index_status()?.complete);
    reopened.verify_index()?;
    Ok(())
}
