use anyhow::Result;
use litshop_capture::{import_bibliography, retry_bibliography_metadata_batch};
use litshop_core::{Library, MetadataBatchEntryState};
use std::fs;

#[test]
fn actual_bibliography_batch_receipts_bind_original_file_and_order() -> Result<()> {
    let td = tempfile::tempdir()?;
    let path = td.path().join("fixture.ris");
    let text = (0..66)
        .map(|i| {
            format!("TY  - JOUR\nTI  - Ordered batch research {i:02}\nAU  - Doe, Jane\nER  - \n")
        })
        .collect::<String>();
    fs::write(&path, &text)?;
    let root = td.path().join("library");
    let mut lib = Library::open(&root)?;
    let ids = import_bibliography(&mut lib, &path)?;
    assert_eq!(ids.len(), 66);
    let mut receipts = fs::read_dir(root.join("metadata-ingest"))?
        .map(|ent| {
            let id = ent?.file_name().to_string_lossy().into_owned();
            lib.inspect_metadata_batch(&id)
        })
        .collect::<Result<Vec<_>>>()?;
    receipts.sort_by_key(|r| r.receipt.origin.as_ref().unwrap().start_ordinal);
    assert_eq!(receipts.len(), 2);
    for (start, count, status) in [(0, 64, &receipts[0]), (64, 2, &receipts[1])] {
        assert!(status.receipt.complete);
        assert_eq!(status.receipt.origin.as_ref().unwrap().start_ordinal, start);
        assert_eq!(
            status.states,
            vec![MetadataBatchEntryState::Published; count]
        );
        assert_eq!(
            status
                .receipt
                .entries
                .iter()
                .map(|e| e.unit_id.clone())
                .collect::<Vec<_>>(),
            ids[start..start + count]
        );
        assert_eq!(
            retry_bibliography_metadata_batch(
                &mut lib,
                &path,
                &status.receipt.operation_id,
                start,
                count
            )?,
            ids[start..start + count]
        );
        assert!(retry_bibliography_metadata_batch(
            &mut lib,
            &path,
            &status.receipt.operation_id,
            start + 1,
            count
        )
        .is_err());
    }
    lib.add_note(&ids[0], "later user note must persist")?;
    let status = &receipts[0];
    assert_eq!(
        retry_bibliography_metadata_batch(&mut lib, &path, &status.receipt.operation_id, 0, 64)?,
        ids[..64]
    );
    assert_eq!(lib.load(&ids[0])?.revision, 2);
    fs::write(&path, format!("{text}\n"))?;
    assert!(
        retry_bibliography_metadata_batch(&mut lib, &path, &status.receipt.operation_id, 0, 64)
            .is_err(),
        "raw source digest must bind retry even if parsed records unchanged"
    );
    assert_eq!(lib.list()?.len(), 66);
    assert_eq!(lib.search("Ordered batch research")?.len(), 66);
    lib.verify_index()?;
    Ok(())
}
