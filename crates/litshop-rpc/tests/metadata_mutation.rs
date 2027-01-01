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

fn inspect_request(c: &Client, r: &MutationReview) -> InspectMetadataRecovery {
    InspectMetadataRecovery {
        original: None,
        expected_review_sha256: r.review_sha256.clone(),
        owner_session: c.capabilities().owner_session.clone(),
        operation_id: r.operation_id.clone(),
    }
}
fn recover_request(c: &Client, r: &RecoveryReview) -> CommitMetadataRecovery {
    CommitMetadataRecovery {
        owner_session: c.capabilities().owner_session.clone(),
        recovery_id: r.recovery_id.clone(),
        state_sha256: r.status.as_ref().unwrap().state_sha256.clone(),
    }
}
fn prepare_edit_journal(root: &Path, r: &MutationReview) -> Result<()> {
    let mut w = litshop_core::Library::open(root)?;
    let patch = litshop_core::MetadataPatch {
        title: Some(r.after.as_ref().unwrap().title.clone()),
        ..Default::default()
    };
    let change = w.preview_metadata_patch(&r.item_id, &patch)?;
    assert_eq!(change.expected_revision, r.expected_revision);
    w.prepare_metadata_edit_batch(&r.operation_id, &[change])?;
    Ok(())
}
fn held_edit_review(c: &mut Client, id: &str, title: &str) -> Result<MutationReview> {
    let view = c.get(GetItem { id: id.into() })?;
    let review = c.review_metadata(request(c, &op(), edit(&view, title)))?;
    // Only the review digest and operation ID survive the frontend restart.
    c.cancel_review(CancelMutationReview {
        owner_session: c.capabilities().owner_session.clone(),
        review_id: review.review_id.clone(),
    })?;
    Ok(review)
}
#[test]
fn recovery_pending_exact_state_and_ledger_only_reconstruction() -> Result<()> {
    let td = tempfile::tempdir()?;
    let root = td.path().join("library");
    let mut w = litshop_core::Library::open(&root)?;
    let id = w.create("Before")?;
    w.add_note(&id, "Keep this note")?;
    let original = w.load(&id)?;
    drop(w);
    let mut c = Client::connect(opts(&root, true))?;
    assert!(c.capabilities().metadata_recovery);
    let review = held_edit_review(&mut c, &id, "Recover pending edit")?;
    let absent = c.inspect_metadata_recovery(inspect_request(&c, &review))?;
    assert_eq!(absent.state, RecoveryState::NoJournal as i32);
    assert_eq!(absent.action, RecoveryAction::None as i32);
    c.stop();
    // A real native journal is durably prepared, without publishing a revision.
    prepare_edit_journal(&root, &review)?;
    let mut c = Client::connect(opts(&root, true))?;
    let inspect = inspect_request(&c, &review);
    let s = c.inspect_metadata_recovery(inspect.clone())?;
    assert_eq!(s.state, RecoveryState::Pending as i32);
    assert_eq!(s.action, RecoveryAction::ResumeEdit as i32);
    assert_eq!(s.before, review.before);
    assert_eq!(s.after, review.after);
    assert_eq!(s.current, review.before);
    assert_eq!(s.current_manifest_sha256, review.expected_manifest_sha256);
    assert!(!s.requires_original_proposal);
    err_code(
        c.review_metadata_recovery(ReviewMetadataRecovery {
            inspect: Some(inspect.clone()),
            expected_state_sha256: "0".repeat(64),
        }),
        -32021,
    );
    let rr = c.review_metadata_recovery(ReviewMetadataRecovery {
        inspect: Some(inspect.clone()),
        expected_state_sha256: s.state_sha256.clone(),
    })?;
    c.cancel_review(CancelMutationReview {
        owner_session: c.capabilities().owner_session.clone(),
        review_id: rr.recovery_id.clone(),
    })?;
    err_code(c.commit_metadata_recovery(recover_request(&c, &rr)), -32021);
    let rr = c.review_metadata_recovery(ReviewMetadataRecovery {
        inspect: Some(inspect.clone()),
        expected_state_sha256: s.state_sha256,
    })?;
    // Normal and recovery reviews share the same 16-token budget. With
    // one recovery token held, 15 independent normal plans fit; the next
    // request must not admit a seventeenth pending operation.
    let mut normal = Vec::new();
    for i in 0..15 {
        normal.push(c.review_metadata(request(
            &c,
            &op(),
            create(&format!("No-write budget fixture {i}")),
        ))?);
    }
    err_code(
        c.review_metadata(request(&c, &op(), create("Budget overflow"))),
        -32023,
    );
    for held in normal {
        c.cancel_review(CancelMutationReview {
            owner_session: c.capabilities().owner_session.clone(),
            review_id: held.review_id,
        })?;
    }
    let cursor = poll(&mut c, None)?.cursor;
    let result = c.commit_metadata_recovery(recover_request(&c, &rr))?;
    assert_eq!(
        result.receipt.as_ref().unwrap().disposition,
        MutationDisposition::Committed as i32
    );
    let after = result.status.unwrap();
    assert_eq!(after.state, RecoveryState::Committed as i32);
    assert_eq!(after.action, RecoveryAction::None as i32);
    assert_eq!(poll(&mut c, cursor)?.events.len(), 1);
    err_code(c.commit_metadata_recovery(recover_request(&c, &rr)), -32021);
    let s = c.inspect_metadata_recovery(inspect.clone())?;
    assert_eq!(s.action, RecoveryAction::None as i32);
    c.stop();
    let w = litshop_core::Library::open(&root)?;
    let m = w.load(&id)?;
    assert_eq!(m.title, "Recover pending edit");
    assert_eq!(m.notes, original.notes);
    assert_eq!(m.revision, original.revision + 1);
    assert_eq!(
        w.inspect_metadata_edit_batch(&review.operation_id)?
            .terminal,
        Some(litshop_core::MetadataEditTerminal::Completed)
    );
    Ok(())
}
#[test]
fn recovery_observed_equivalence_never_republishes_and_drift_denied() -> Result<()> {
    let td = tempfile::tempdir()?;
    let root = td.path().join("library");
    let mut w = litshop_core::Library::open(&root)?;
    let id = w.create("Before")?;
    drop(w);
    let mut c = Client::connect(opts(&root, true))?;
    let review = held_edit_review(&mut c, &id, "Equivalent existing revision")?;
    c.stop();
    prepare_edit_journal(&root, &review)?;
    let mut w = litshop_core::Library::open(&root)?;
    let plan = w.inspect_metadata_edit_batch(&review.operation_id)?;
    // Native committed authority and intent/receipt, terminal acknowledgement
    // deliberately interrupted. Remove the synthetic receipt to reproduce
    // the native earlier lost-ack marker boundary; no production authority
    // is modified, and the immutable real Core revision is verified below.
    assert!(w
        .resume_metadata_edit_batch_guarded(
            &review.operation_id,
            &plan.plan_sha256,
            false,
            |entry| {
                if entry.is_none() {
                    anyhow::bail!("fixture terminal interruption")
                }
                Ok(())
            }
        )
        .is_err());
    let m = w.load(&id)?;
    let receipt = root
        .join("metadata-edit-batches")
        .join(&review.operation_id)
        .join("000-receipt.json");
    assert!(receipt.is_file());
    std::fs::remove_file(receipt)?;
    assert_eq!(
        w.inspect_metadata_edit_batch(&review.operation_id)?.entries[0].state,
        litshop_core::MetadataEditState::ObservedExactAfter
    );
    drop(w);
    let mut c = Client::connect(opts(&root, true))?;
    let inspect = inspect_request(&c, &review);
    let s = c.inspect_metadata_recovery(inspect.clone())?;
    assert_eq!(s.state, RecoveryState::ObservedEquivalent as i32);
    assert_eq!(s.action, RecoveryAction::AcknowledgeEquivalentEdit as i32);
    let cursor = poll(&mut c, None)?.cursor;
    let rr = c.review_metadata_recovery(ReviewMetadataRecovery {
        inspect: Some(inspect.clone()),
        expected_state_sha256: s.state_sha256,
    })?;
    let result = c.commit_metadata_recovery(recover_request(&c, &rr))?;
    assert_eq!(
        result.receipt.unwrap().disposition,
        MutationDisposition::ObservedEquivalent as i32
    );
    assert_eq!(result.status.unwrap().action, RecoveryAction::None as i32);
    assert!(poll(&mut c, cursor)?.events.is_empty());
    assert_eq!(
        c.get(GetItem { id: id.clone() })?.summary.unwrap().revision,
        m.revision
    );
    let drift = held_edit_review(&mut c, &id, "Do not apply if head changed")?;
    c.stop();
    prepare_edit_journal(&root, &drift)?;
    let mut c = Client::connect(opts(&root, true))?;
    let inspect = inspect_request(&c, &drift);
    let s = c.inspect_metadata_recovery(inspect.clone())?;
    let rr = c.review_metadata_recovery(ReviewMetadataRecovery {
        inspect: Some(inspect.clone()),
        expected_state_sha256: s.state_sha256,
    })?;
    let detail = c.get(GetItem { id: id.clone() })?;
    let ordinary =
        c.review_metadata(request(&c, &op(), edit(&detail, "Newer reviewed metadata")))?;
    let cmt = c.commit_metadata(commit_req(&c, &ordinary))?;
    assert_eq!(cmt.disposition, MutationDisposition::Committed as i32);
    assert!(c
        .commit_metadata_recovery(recover_request(&c, &rr))
        .is_err());
    assert_eq!(
        c.get(GetItem { id: id.clone() })?.summary.unwrap().title,
        "Newer reviewed metadata"
    );
    let s = c.inspect_metadata_recovery(inspect)?;
    assert_eq!(s.state, RecoveryState::Conflict as i32);
    assert_eq!(s.action, RecoveryAction::None as i32);
    c.stop();
    Ok(())
}

#[test]
fn recovery_published_create_reconstructs_original_and_only_finalizes() -> Result<()> {
    let td = tempfile::tempdir()?;
    let root = td.path().join("library");
    drop(litshop_core::Library::open(&root)?);
    let mut c = Client::connect(opts(&root, true))?;
    let review = c.review_metadata(request(&c, &op(), create("Created authority")))?;
    let committed = c.commit_metadata(commit_req(&c, &review))?;
    let unit = committed.item.unwrap();
    c.stop();
    // Synthetic lost completion marker: the actual native plan and exact
    // initial revision remain. This models an interrupted acknowledgement,
    // not deletion/recreation of authority.
    let marker = root
        .join("metadata-ingest")
        .join(&review.operation_id)
        .join("complete.json");
    assert!(marker.is_file());
    std::fs::remove_file(marker)?;
    let w = litshop_core::Library::open(&root)?;
    let before = w.load(&unit.id)?;
    let native = w.inspect_metadata_batch(&review.operation_id)?;
    assert!(!native.receipt.complete);
    assert_eq!(
        native.states,
        [litshop_core::MetadataBatchEntryState::Published]
    );
    drop(w);
    let mut c = Client::connect(opts(&root, true))?;
    let inspect = inspect_request(&c, &review);
    let s = c.inspect_metadata_recovery(inspect.clone())?;
    assert_eq!(s.state, RecoveryState::AuthorityProjectionPending as i32);
    assert_eq!(s.action, RecoveryAction::ReconcileCreatedProjection as i32);
    assert_eq!(s.after, review.after);
    assert_eq!(s.current_item.as_ref().unwrap().id, unit.id);
    assert!(!s.requires_original_proposal);
    let cursor = poll(&mut c, None)?.cursor;
    let rr = c.review_metadata_recovery(ReviewMetadataRecovery {
        inspect: Some(inspect),
        expected_state_sha256: s.state_sha256,
    })?;
    let outcome = c.commit_metadata_recovery(recover_request(&c, &rr))?;
    assert_eq!(
        outcome.receipt.unwrap().disposition,
        MutationDisposition::AlreadyCommitted as i32
    );
    let s = outcome.status.unwrap();
    assert_eq!(s.state, RecoveryState::Committed as i32);
    assert_eq!(s.action, RecoveryAction::None as i32);
    assert!(poll(&mut c, cursor)?.events.is_empty());
    assert_eq!(count(&mut c), 1);
    c.stop();
    let w = litshop_core::Library::open(&root)?;
    assert_eq!(w.load(&unit.id)?, before);
    assert!(
        w.inspect_metadata_batch(&review.operation_id)?
            .receipt
            .complete
    );
    Ok(())
}

/// The cross-language client suite may explicitly provision its own synthetic
/// library. Never accepts an existing directory (including an existing Litshop
/// library), and does not run by default or use the user's preferred root.
#[test]
#[ignore = "explicit synthetic recovery fixture for the cross-language client"]
fn provision_cross_language_pending_recovery_fixture() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("LITSHOP_RPC_RECOVERY_FIXTURE").ok_or_else(|| {
            anyhow::anyhow!("Set LITSHOP_RPC_RECOVERY_FIXTURE to a new absolute directory")
        })?,
    );
    anyhow::ensure!(dir.is_absolute(), "Fixture directory must be absolute");
    // Atomically refuse existing paths, including symlinks and real libraries.
    std::fs::create_dir(&dir)?;
    std::fs::write(
        dir.join("SYNTHETIC-TEST-ONLY"),
        b"litshop metadata recovery fixture\n",
    )?;
    let root = dir.join("library");
    let mut writer = litshop_core::Library::open(&root)?;
    let id = writer.create("Pending recovery fixture")?;
    writer.add_note(&id, "Synthetic note must remain unchanged")?;
    let original = writer.load(&id)?;
    drop(writer);
    let mut client = Client::connect(opts(&root, true))?;
    let review = held_edit_review(&mut client, &id, "Recovered synthetic metadata")?;
    client.stop();
    prepare_edit_journal(&root, &review)?;
    let mut client = Client::connect(opts(&root, true))?;
    let inspected = client.inspect_metadata_recovery(inspect_request(&client, &review))?;
    assert_eq!(inspected.state, RecoveryState::Pending as i32);
    assert_eq!(inspected.action, RecoveryAction::ResumeEdit as i32);
    assert_eq!(inspected.before, review.before);
    assert_eq!(inspected.after, review.after);
    client.stop();
    let manifest = serde_json::json!({
        "syntheticTestOnly": true,
        "itemId": id,
        "operationId": review.operation_id,
        "reviewSha256": review.review_sha256,
        "stateSha256": inspected.state_sha256,
        "expectedState": RecoveryState::Pending as i32,
        "expectedAction": RecoveryAction::ResumeEdit as i32,
        "beforeTitle": "Pending recovery fixture",
        "afterTitle": "Recovered synthetic metadata",
        "beforeRevision": original.revision.to_string(),
        "afterRevision": (original.revision + 1).to_string(),
    });
    std::fs::write(
        dir.join("fixture.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}

/// Use actual owner publication and .lit import, not a metadata label or
/// fabricated marker, to prove the read projection and review deny both paths.
#[cfg(target_os="linux")]
#[test]
#[ignore="requires verified local workspace test filesystem"]
fn sealed_published_and_imported_results_are_read_only_even_in_writer_session()->Result<()> {
    use litshop_research::{study_project::StudyProject,study_scheduler::{StudyStore,TaskSpec,TaskStatus},
        research_result::{ResearchResultManifest,ResultFileRole},research_result_controller::{ArchiveProject,ArchiveLifetime},
        research_result_service::{ArchiveRequest,ArchiveFileRequest,ArchiveConfirmation,ArchiveCommitOutcome}};
    use sha2::{Digest,Sha256};
    use std::{collections::BTreeMap,fs};
    let root=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").ok_or_else(||anyhow::anyhow!("Verified local test filesystem required"))?;
    let td=tempfile::tempdir_in(root)?;
    let original_root=td.path().join("library");let imported_root=td.path().join("imported-library");
    let mut lib=litshop_core::Library::open(&original_root)?;
    let project=StudyProject::create(&td.path().join("studies"),lib.root(),"Sealed result fixture","")?;
    let schedule=project.root().join("schedule");fs::create_dir(&schedule)?;
    let mut store=StudyStore::create(&schedule,"Sealed result fixture","")?;
    let task=store.add_task(TaskSpec{title:"Completed work".into(),prompt:"Controlled fixture".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
    let rev=store.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
    let run=store.claim_ready(1,&BTreeMap::from([(task.clone(),rev)]))?.remove(0).run_id;
    store.mark_running(&task,&run)?;store.finish(&task,&run,TaskStatus::Succeeded,"Controlled report")?;drop(store);
    fs::write(project.workspace().join("report.md"),b"# Actual published result fixture")?;
    let lifetime=ArchiveLifetime::default();let guard=lifetime.guard();
    let inspection=ArchiveProject::inspect(lib.root(),project.root(),&guard)?;
    let review=inspection.prepare(&lib,ArchiveRequest{title:"Sealed result".into(),selected:vec![ArchiveFileRequest{path:"report.md".into(),role:ResultFileRole::FinalReport}],remote_snapshot:None},true,&guard,&||true)?;
    let confirmation=ArchiveConfirmation{candidate_unit_id:review.view().preview.unit_id.clone(),review_sha256:review.view().review_sha256.clone(),approved:true};
    let ArchiveCommitOutcome::Published{selection}=review.confirm(&mut lib,confirmation,&||true)? else{anyhow::bail!("Result not published")};
    let published_id=selection.selected_unit_id;let sealed=lib.load(&published_id)?;
    assert!(litshop_core::is_sealed_research_result(&sealed));let manifest=ResearchResultManifest::from_unit(&sealed)?;
    let package=td.path().join("result.lit");lib.export_lit(&published_id,&package)?;drop(lib);
    let mut imported=litshop_core::Library::open(&imported_root)?;let imported_id=imported.import_lit(&package)?;
    assert_eq!(ResearchResultManifest::from_unit(&imported.load(&imported_id)?)?,manifest);drop(imported);
    for (library,id) in [(&original_root,published_id),(&imported_root,imported_id)] {
        // Do not confuse a user's ordinary item-type label with an actual seal.
        let mut writer=litshop_core::Library::open(library)?;
        let ordinary=writer.create_with_metadata("Unsealed ordinary label",litshop_core::Metadata{item_type:Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE.into()),..Default::default()})?;
        let before=writer.load(&id)?;
        let exact_digest=hex::encode(Sha256::digest(serde_json::to_vec(&before)?));drop(writer);
        let mut c=Client::connect(opts(library,true))?;
        assert!(c.capabilities().mutation);
        let detail=c.get(GetItem{id:id.clone()})?;
        assert_eq!(detail.summary.as_ref().unwrap().revision,before.revision);
        assert!(detail.editable.is_none()&&detail.manifest_sha256.is_empty());
        let result=detail.research_result.as_ref().ok_or_else(||anyhow::anyhow!("Missing verified result projection"))?;
        assert_eq!(result.item_revision,before.revision);assert_eq!(result.completed_tasks,1);assert!(result.resident_service.is_none());
        assert_eq!(result.file_roles,vec![ResearchResultFileCount{role:ResearchResultFileRole::FinalReport as i32,count:1}]);
        let lookalike=c.get(GetItem{id:ordinary.clone()})?;assert!(lookalike.editable.is_some()&&lookalike.research_result.is_none());
        assert!(c.capabilities().sealed_research_result_list);
        let mut after=None;let mut verified=Vec::new();let mut examined=0;let mut pages=0;
        loop{
            let page=c.list_sealed_research_results(ListSealedResearchResults{after:after.clone(),candidate_limit:1})?;
            // No candidate title/ID leaked in the opaque continuation.
            let wire=format!("{page:?}");assert!(!wire.contains(&ordinary)&&!wire.contains("Unsealed ordinary label"));
            assert_eq!(page.unverified,0);examined+=page.examined;pages+=1;
            verified.extend(page.items.into_iter().map(|r|r.id));after=page.next;
            if after.is_none(){break;}assert!(pages<5);
        }
        assert_eq!(verified,vec![id.clone()]);assert_eq!(examined,2);assert_eq!(pages,2);
        let first=c.list_sealed_research_results(ListSealedResearchResults{after:None,candidate_limit:1})?;
        let held=first.next.ok_or_else(||anyhow::anyhow!("held result continuation"))?;
        c.list_sealed_research_results(ListSealedResearchResults{after:Some(held.clone()),candidate_limit:1})?;
        assert!(c.list_sealed_research_results(ListSealedResearchResults{after:Some(held),candidate_limit:1}).is_err());

        // Direct native caller even with the independently known exact digest
        // receives no approval token. No operation journal can be committed.
        let attempt=Operation::Edit(EditMetadata{item_id:id.clone(),expected_revision:before.revision,expected_manifest_sha256:exact_digest,after:Some(EditableMetadata{title:"Illicit edit".into(),..Default::default()})});
        err_code(c.review_metadata(request(&c,&op(),attempt)),-32020);
        c.stop();drop(c);
        let again=litshop_core::LibraryReader::open(library)?.load(&id)?;
        assert_eq!(again,before);assert_eq!(ResearchResultManifest::from_unit(&again)?,manifest);
    }
    Ok(())
}
