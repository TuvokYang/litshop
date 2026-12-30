use anyhow::Result;
use litshop_rpc::{
    client::{Client, SpawnOptions},
    review_metadata_mutation::Operation,
    *,
};
use std::path::{Path, PathBuf};
use uuid::Uuid;
fn opts(root: &Path, write: bool) -> SpawnOptions {
    let mut options = SpawnOptions::new(
        PathBuf::from(env!("CARGO_BIN_EXE_litshopd")),
        root.to_owned(),
        "metadata-test",
    );
    options.metadata_writes = write;
    options
}
fn op() -> String {
    Uuid::new_v4().to_string()
}
fn request(client: &Client, id: &str, operation: Operation) -> ReviewMetadataMutation {
    ReviewMetadataMutation {
        owner_session: client.capabilities().owner_session.clone(),
        operation_id: id.into(),
        operation: Some(operation),
    }
}
fn create(title: &str) -> Operation {
    Operation::Create(CreateMetadata {
        after: Some(EditableMetadata {
            title: title.into(),
            creators: vec!["Synthetic author".into()],
            doi: Some(OptionalString {
                value: "10.1000/fixture".into(),
            }),
            ..Default::default()
        }),
    })
}
fn edit(view: &ItemDetail, title: &str) -> Operation {
    let mut after = view.editable.clone().unwrap();
    after.title = title.into();
    Operation::Edit(EditMetadata {
        item_id: view.summary.as_ref().unwrap().id.clone(),
        expected_revision: view.summary.as_ref().unwrap().revision,
        expected_manifest_sha256: view.manifest_sha256.clone(),
        after: Some(after),
    })
}
fn commit_req(client: &Client, r: &MutationReview) -> CommitMetadataMutation {
    CommitMetadataMutation {
        owner_session: client.capabilities().owner_session.clone(),
        review_id: r.review_id.clone(),
        review_sha256: r.review_sha256.clone(),
    }
}
fn count(client: &mut Client) -> usize {
    client
        .list(ListItems {
            after: None,
            limit: 64,
        })
        .unwrap()
        .items
        .len()
}
fn poll(client: &mut Client, after: Option<EventCursor>) -> Result<CommittedEvents> {
    client.poll_committed_events(PollCommittedEvents {
        owner_session: client.capabilities().owner_session.clone(),
        after,
        limit: 64,
    })
}
fn err_code<T: std::fmt::Debug>(result: Result<T>, expected: i32) {
    let e = result.unwrap_err();
    assert_eq!(
        e.downcast_ref::<RpcError>().map(|x| x.code),
        Some(expected),
        "{e:?}"
    );
}
#[test]
fn real_writer_review_commit_dispositions_events_and_reconnect() -> Result<()> {
    let td = tempfile::tempdir()?;
    let root = td.path().join("library");
    let mut native = litshop_core::Library::open(&root)?;
    let mut meta = litshop_core::Metadata::default();
    meta.extra
        .insert("private-native".into(), "must stay unchanged".into());
    let original = native.create_with_metadata("Existing literature", meta)?;
    native.add_note(&original, "Original private note")?;
    let initial = native.load(&original)?;
    assert!(
        Client::connect(opts(&root, true)).is_err(),
        "another native writer cannot coexist"
    );
    drop(native);
    let mut read = Client::connect(opts(&root, false))?;
    assert!(!read.capabilities().mutation);
    assert!(read
        .get(GetItem {
            id: original.clone()
        })?
        .editable
        .is_none());
    let read_req = request(&read, &op(), create("Unapproved create"));
    err_code(read.review_metadata(read_req), -32020);
    read.stop();

    let mut c = Client::connect(opts(&root, true))?;
    assert!(c.capabilities().mutation && c.capabilities().committed_event_poll);
    assert!(litshop_core::Library::open(&root).is_err());
    assert!(Client::connect(opts(&root, true)).is_err());
    assert_eq!(count(&mut c), 1);
    let first_cursor = poll(&mut c, None)?;
    assert!(first_cursor.reset_required);
    assert_eq!(first_cursor.cursor.as_ref().unwrap().sequence, 0);
    let mut invalid = request(&c, &op(), create("Denied"));
    invalid.owner_session = op();
    err_code(c.review_metadata(invalid), -32020);
    let cancel_id = op();
    let r = c.review_metadata(request(&c, &cancel_id, create("Canceled")))?;
    c.cancel_review(CancelMutationReview {
        owner_session: c.capabilities().owner_session.clone(),
        review_id: r.review_id.clone(),
    })?;
    err_code(c.commit_metadata(commit_req(&c, &r)), -32021);
    let r = c.review_metadata(request(&c, &op(), create("Wrong digest")))?;
    let mut bad = commit_req(&c, &r);
    bad.review_sha256 = "0".repeat(64);
    err_code(c.commit_metadata(bad), -32021);
    err_code(c.commit_metadata(commit_req(&c, &r)), -32021);
    assert_eq!(count(&mut c), 1);
    let created_op = op();
    let operation = create("Alpha new visible evidence");
    let r = c.review_metadata(request(&c, &created_op, operation.clone()))?;
    assert_eq!(
        r.after.as_ref().unwrap().title,
        "Alpha new visible evidence"
    );
    assert!(r.before.is_none());
    assert!(!r.review_id.is_empty() && r.existing.is_none());
    let rcp = c.commit_metadata(commit_req(&c, &r))?;
    assert_eq!(rcp.disposition, MutationDisposition::Committed as i32);
    let new = rcp.item.as_ref().unwrap().id.clone();
    assert_eq!(rcp.item.as_ref().unwrap().revision, 1);
    assert_eq!(count(&mut c), 2);
    let sr = c.search(SearchItems {
        query: "Alpha new visible evidence".into(),
        after: None,
        limit: 64,
    })?;
    assert_eq!(sr.items[0].id, new);
    let e = poll(&mut c, first_cursor.cursor.clone())?;
    assert!(!e.reset_required);
    assert_eq!(e.events.len(), 1);
    assert_eq!(
        e.events[0].receipt.as_ref().unwrap().operation_id,
        created_op
    );
    let repeated = c.review_metadata(request(&c, &created_op, operation.clone()))?;
    assert!(repeated.review_id.is_empty());
    assert_eq!(
        repeated.existing.as_ref().unwrap().disposition,
        MutationDisposition::AlreadyCommitted as i32
    );
    assert_eq!(
        repeated
            .existing
            .as_ref()
            .unwrap()
            .item
            .as_ref()
            .unwrap()
            .id,
        new
    );
    assert!(poll(&mut c, e.cursor.clone())?.events.is_empty());
    err_code(
        c.review_metadata(request(&c, &created_op, create("different proposal"))),
        -32022,
    );
    assert_eq!(count(&mut c), 2);

    let view = c.get(GetItem {
        id: original.clone(),
    })?;
    assert_eq!(view.summary.as_ref().unwrap().revision, initial.revision);
    assert_eq!(view.manifest_sha256.len(), 64);
    let mut bad = edit(&view, "Wrong expected digest");
    if let Operation::Edit(e) = &mut bad {
        e.expected_manifest_sha256 = "a".repeat(64)
    }
    err_code(c.review_metadata(request(&c, &op(), bad)), -32021);
    let stale_op = op();
    let stale_review = c.review_metadata(request(&c, &stale_op, edit(&view, "Stale title")))?;
    let edit_op = op();
    let exact_edit = edit(&view, "Reviewed edited title");
    let fresh = c.review_metadata(request(&c, &edit_op, exact_edit.clone()))?;
    assert_eq!(fresh.before, view.editable);
    assert_eq!(fresh.expected_manifest_sha256, view.manifest_sha256);
    let edited = c.commit_metadata(commit_req(&c, &fresh))?;
    assert_eq!(edited.disposition, MutationDisposition::Committed as i32);
    assert_eq!(edited.item.as_ref().unwrap().revision, initial.revision + 1);
    err_code(c.commit_metadata(commit_req(&c, &stale_review)), -32021);
    err_code(
        c.review_metadata(request(&c, &created_op, exact_edit.clone())),
        -32022,
    );
    let updated = c.get(GetItem {
        id: original.clone(),
    })?;
    assert_eq!(
        updated.summary.as_ref().unwrap().title,
        "Reviewed edited title"
    );
    assert_eq!(updated.notes, initial.notes.len() as u32);
    let events = poll(&mut c, e.cursor.clone())?;
    assert_eq!(events.events.len(), 1);
    assert_eq!(
        events.events[0].receipt.as_ref().unwrap().operation_id,
        edit_op
    );
    let pending = c.review_metadata(request(&c, &op(), create("Revoke me")))?;
    let owner = c.capabilities().owner_session.clone();
    c.revoke_writer(RevokeMetadataWriter {
        owner_session: owner.clone(),
    })?;
    err_code(
        c.commit_metadata(CommitMetadataMutation {
            owner_session: owner,
            review_id: pending.review_id,
            review_sha256: pending.review_sha256,
        }),
        -32020,
    );
    assert!(!c.capabilities().mutation);
    assert_eq!(count(&mut c), 2);
    let native = litshop_core::Library::open(&root)?;
    let actual = native.load(&original)?;
    assert_eq!(actual.metadata.extra, initial.metadata.extra);
    assert_eq!(actual.notes, initial.notes);
    assert_eq!(actual.title, "Reviewed edited title");
    drop(native);
    c.stop();

    let mut reopened = Client::connect(opts(&root, true))?;
    let reset = poll(&mut reopened, events.cursor)?;
    assert!(reset.reset_required && reset.events.is_empty());
    let prior = reopened.review_metadata(request(&reopened, &created_op, operation))?;
    assert_eq!(prior.existing.unwrap().item.unwrap().id, new);
    let prior = reopened.review_metadata(request(&reopened, &edit_op, exact_edit))?;
    assert_eq!(
        prior.existing.unwrap().disposition,
        MutationDisposition::AlreadyCommitted as i32
    );
    assert_eq!(count(&mut reopened), 2);
    assert!(poll(&mut reopened, reset.cursor)?.events.is_empty());
    reopened.stop();
    Ok(())
}

#[test]
fn cancellation_and_root_drift_publish_nothing() -> Result<()> {
    let td = tempfile::tempdir()?;
    let root = td.path().join("library");
    let mut w = litshop_core::Library::open(&root)?;
    let id = w.create("Original")?;
    let original = w.load(&id)?;
    drop(w);
    let mut c = Client::connect(opts(&root, true))?;
    let canceled = op();
    let review = c.review_metadata(request(&c, &canceled, create("Must not publish")))?;
    let req = commit_req(&c, &review);
    c.abort_handle().cancel();
    assert!(c.commit_metadata(req).is_err());
    c.stop();
    let w = litshop_core::Library::open(&root)?;
    assert_eq!(w.load(&id)?, original);
    assert_eq!(w.list()?.len(), 1);
    drop(w);
    let mut c = Client::connect(opts(&root, true))?;
    let r = c.review_metadata(request(&c, &canceled, create("Must not publish")))?;
    assert!(!r.review_id.is_empty() && r.existing.is_none());
    // Explicit review canceled by parent before any write. Unix rename of
    // root while descriptor/lock exists must be rejected by identity guard.
    #[cfg(unix)]
    {
        let relocated = td.path().join("relocated");
        std::fs::rename(&root, &relocated)?;
        std::fs::create_dir(&root)?;
        assert!(c.commit_metadata(commit_req(&c, &r)).is_err());
        c.stop();
        let w = litshop_core::Library::open(&relocated)?;
        assert_eq!(w.load(&id)?, original);
        assert_eq!(w.list()?.len(), 1);
    }
    #[cfg(not(unix))]
    {
        c.cancel_review(CancelMutationReview {
            owner_session: c.capabilities().owner_session.clone(),
            review_id: r.review_id,
        })?;
        c.stop();
    }
    Ok(())
}
