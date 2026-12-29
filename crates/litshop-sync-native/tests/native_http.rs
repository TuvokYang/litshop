//! Actual native Core + coordinator + loopback WebDAV remote. Two isolated native
//! libraries edit offline. No fake adapter or synthetic pre-approved merge proof.
#[path = "../../litshop-sync/tests/support/webdav.rs"]
mod fixture;
use anyhow::{Context, Result};
use fixture::Server;
use litshop_core::{Library, UnitMergeChoice};
use litshop_sync::{
    DavClient, LibrarySyncPreview, MergedPushApproval, SyncAction, SyncLibrary, SyncOptions,
};
use litshop_sync_native::NativeSyncLibrary;
use std::collections::BTreeMap;

fn preview(client: &DavClient, lib: &mut Library, key: &[u8; 32]) -> Result<LibrarySyncPreview> {
    let adapter = NativeSyncLibrary::new(lib)?;
    client.preview_library_sync_with_metadata(
        &adapter.state_dir(),
        adapter.identity(),
        key,
        &adapter.list_units()?,
        adapter.read_library_metadata()?.as_ref(),
    )
}
fn execute(
    client: &DavClient,
    lib: &mut Library,
    options: &SyncOptions,
    p: &LibrarySyncPreview,
    approvals: &[MergedPushApproval],
) -> Result<()> {
    let mut adapter = NativeSyncLibrary::new(lib)?;
    let state = adapter.state_dir();
    let outcome = client.execute_library_sync(&state, options, &mut adapter, p, approvals, None)?;
    assert!(outcome.baseline_updated);
    Ok(())
}
fn action(p: &LibrarySyncPreview, id: &str) -> SyncAction {
    p.units.iter().find(|u| u.unit_id == id).unwrap().action
}
#[test]
fn native_two_device_offline_merge_requires_proof_and_retains_both_histories() -> Result<()> {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let temp = tempfile::tempdir()?;
    let mut a = Library::open(temp.path().join("a"))?;
    let mut b = Library::open(temp.path().join("b"))?;
    let key = [37u8; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let id = a.create("common original")?;
    let pa = preview(&client, &mut a, &key)?;
    assert_eq!(action(&pa, &id), SyncAction::Push);
    execute(&client, &mut a, &options, &pa, &[])?;
    let pb = preview(&client, &mut b, &key)?;
    assert_eq!(action(&pb, &id), SyncAction::Pull);
    execute(&client, &mut b, &options, &pb, &[])?;
    a.set_title(&id, "device A title")?;
    a.add_note(&id, "device A independent note")?;
    b.set_title(&id, "device B title")?;
    b.add_note(&id, "device B independent note")?;
    let pa = preview(&client, &mut a, &key)?;
    assert_eq!(action(&pa, &id), SyncAction::Push);
    execute(&client, &mut a, &options, &pa, &[])?;
    let pb = preview(&client, &mut b, &key)?;
    assert_eq!(action(&pb, &id), SyncAction::Conflict);
    let unit = pb
        .units
        .iter()
        .find(|u| u.unit_id == id)
        .context("missing conflicting unit")?;
    let dishonest = MergedPushApproval {
        unit_id: id.clone(),
        remote_plan_id: unit.remote.as_ref().unwrap().plan_id.clone(),
        local_tree_sha256: unit.local.as_ref().unwrap().tree_sha256.clone(),
    };
    assert!(
        execute(&client, &mut b, &options, &pb, &[dishonest]).is_err(),
        "unmerged local tree cannot be published just by claiming approval"
    );
    let remote = temp.path().join("remote-a");
    client.stage_sync_conflict(&pb, &id, &remote, &key)?;
    let merge = b.preview_unit_merge(&id, &remote)?;
    assert!(!merge.conflicts.is_empty());
    let choices = merge
        .conflicts
        .iter()
        .map(|c| (c.id.clone(), UnitMergeChoice::Remote))
        .collect::<BTreeMap<_, _>>();
    let merged = b.merge_unit(&merge, &remote, &choices)?;
    assert!(b
        .unit_path(&id)?
        .join(&merged.branch_archive_path)
        .is_file());
    let refreshed = preview(&client, &mut b, &key)?;
    assert_eq!(action(&refreshed, &id), SyncAction::Conflict);
    let unit = refreshed.units.iter().find(|u| u.unit_id == id).unwrap();
    let approval = MergedPushApproval {
        unit_id: id.clone(),
        remote_plan_id: unit.remote.as_ref().unwrap().plan_id.clone(),
        local_tree_sha256: unit.local.as_ref().unwrap().tree_sha256.clone(),
    };
    execute(&client, &mut b, &options, &refreshed, &[approval])?;
    let committed = client
        .read_library_catalog(&key)?
        .context("merged catalog missing")?;
    let m = b.load(&id)?;
    assert_eq!(m.title, "device A title");
    assert!(m
        .notes
        .iter()
        .any(|n| n.text == "device A independent note"));
    assert!(m
        .notes
        .iter()
        .any(|n| n.text == "device B independent note"));
    // Device A's primary path diverged from B's. Exact archived-A provenance
    // must permit non-destructive canonical adoption, not append a ping-pong
    // merge or leave an unreadable device forever. Verify the exact trees.
    let a_pull = preview(&client, &mut a, &key)?;
    assert_eq!(action(&a_pull, &id), SyncAction::Pull);
    execute(&client, &mut a, &options, &a_pull, &[])?;
    assert_eq!(a.load(&id)?, m);
    a.verify_unit(&id)?;
    assert_eq!(a.unit_inventory(&id, true)?, b.unit_inventory(&id, true)?);
    let a_after = preview(&client, &mut a, &key)?;
    assert_eq!(action(&a_after, &id), SyncAction::Unchanged);
    // Fresh independent device reconstructs the exact merged canonical tree.
    let mut c = Library::open(temp.path().join("c"))?;
    let pc = preview(&client, &mut c, &key)?;
    assert_eq!(action(&pc, &id), SyncAction::Pull);
    execute(&client, &mut c, &options, &pc, &[])?;
    assert_eq!(m, c.load(&id)?);
    c.verify_unit(&id)?;
    let after = client.read_library_catalog(&key)?.unwrap();
    assert_eq!(committed.catalog_id, after.catalog_id);
    Ok(())
}

#[test]
fn native_metadata_only_collections_searches_conflict_review_and_recover() -> Result<()> {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let tmp = tempfile::tempdir()?;
    let key = [77; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut a = Library::open(tmp.path().join("a"))?;
    let mut b = Library::open(tmp.path().join("b"))?;
    let top = a.create_collection(0, "Empty folder", None)?;
    let search = a.create_saved_search(
        a.organization()?.revision,
        "My papers",
        litshop_core::SearchQuery {
            text: "evidence".into(),
            ..Default::default()
        },
    )?;
    let pa = preview(&client, &mut a, &key)?;
    assert!(pa.units.is_empty());
    assert_eq!(pa.metadata.as_ref().unwrap().action, SyncAction::Push);
    execute(&client, &mut a, &options, &pa, &[])?;
    let pb = preview(&client, &mut b, &key)?;
    assert_eq!(pb.metadata.as_ref().unwrap().action, SyncAction::Conflict);
    {
        let mut adapter = NativeSyncLibrary::new(&mut b)?;
        let state = adapter.state_dir();
        client.execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut adapter,
            &pb,
            &[],
            Some(litshop_sync::MetadataConflictChoice::Remote),
            None,
        )?;
    }
    assert_eq!(a.organization_snapshot()?, b.organization_snapshot()?);
    a.rename_collection(a.organization()?.revision, &top, "A rename")?;
    b.rename_collection(b.organization()?.revision, &top, "B rename")?;
    let pa = preview(&client, &mut a, &key)?;
    execute(&client, &mut a, &options, &pa, &[])?;
    let pb = preview(&client, &mut b, &key)?;
    assert_eq!(pb.metadata.as_ref().unwrap().action, SyncAction::Conflict);
    assert!(execute(&client, &mut b, &options, &pb, &[]).is_err());
    {
        let mut adapter = NativeSyncLibrary::new(&mut b)?;
        let state = adapter.state_dir();
        let outcome = client.execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut adapter,
            &pb,
            &[],
            Some(litshop_sync::MetadataConflictChoice::Remote),
            None,
        )?;
        assert!(outcome.baseline_updated);
    }
    assert_eq!(a.organization_snapshot()?, b.organization_snapshot()?);
    assert!(b
        .organization_history()?
        .iter()
        .any(|r| r.collections.iter().any(|c| c.name == "B rename")));
    assert_eq!(b.organization()?.saved_searches[0].id, search);
    let mut c = Library::open(tmp.path().join("c"))?;
    let pc = preview(&client, &mut c, &key)?;
    assert_eq!(pc.metadata.as_ref().unwrap().action, SyncAction::Conflict);
    {
        let mut adapter = NativeSyncLibrary::new(&mut c)?;
        let state = adapter.state_dir();
        client.execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut adapter,
            &pc,
            &[],
            Some(litshop_sync::MetadataConflictChoice::Remote),
            None,
        )?;
    }
    assert_eq!(a.organization_snapshot()?, c.organization_snapshot()?);
    assert!(c.list()?.is_empty());
    // Legacy/None is not treated as empty; a known empty v2 snapshot is explicit.
    let committed = client.read_library_catalog(&key)?.unwrap();
    assert!(committed.metadata.is_some());
    Ok(())
}

#[test]
fn organization_semantic_merge_recovers_commit_ack_and_authenticates_exact_branches() -> Result<()>
{
    use litshop_core::OrganizationMergeChoice;
    use litshop_sync::MetadataConflictChoice;
    use litshop_sync_native::{
        approve_organization_merge, decode_organization, encode_organization,
        preview_organization_merge,
    };
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let tmp = tempfile::tempdir()?;
    let key = [79; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut a = Library::open(tmp.path().join("a"))?;
    let mut b = Library::open(tmp.path().join("b"))?;
    let common = a.create_collection(0, "Original", None)?;
    let pa = preview(&client, &mut a, &key)?;
    execute(&client, &mut a, &options, &pa, &[])?;
    let pb = preview(&client, &mut b, &key)?;
    {
        let mut adapter = NativeSyncLibrary::new(&mut b)?;
        let state = adapter.state_dir();
        client.execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut adapter,
            &pb,
            &[],
            Some(MetadataConflictChoice::Remote),
            None,
        )?;
    }
    let base = a.organization_snapshot()?;
    assert_eq!(base, b.organization_snapshot()?);
    // Independent new definitions plus one genuine conflicting rename.
    a.rename_collection(a.organization()?.revision, &common, "A name")?;
    let a_folder = a.create_collection(a.organization()?.revision, "A empty collection", None)?;
    b.rename_collection(b.organization()?.revision, &common, "B name")?;
    let b_search = b.create_saved_search(
        b.organization()?.revision,
        "B private search",
        litshop_core::SearchQuery {
            text: "evidence".into(),
            ..Default::default()
        },
    )?;
    let remote_branch = a.organization_snapshot()?;
    let local_branch = b.organization_snapshot()?;
    let pa = preview(&client, &mut a, &key)?;
    execute(&client, &mut a, &options, &pa, &[])?;
    let pb = preview(&client, &mut b, &key)?;
    let m = pb.metadata.as_ref().unwrap();
    assert_eq!(m.action, SyncAction::Conflict);
    assert_eq!(decode_organization(m.base.as_ref().unwrap())?, base);
    assert_eq!(
        decode_organization(m.remote.as_ref().unwrap())?,
        remote_branch
    );
    assert_eq!(
        decode_organization(m.local.as_ref().unwrap())?,
        local_branch
    );
    let empty = BTreeMap::new();
    let initial = preview_organization_merge(&pb, &empty)?;
    assert_eq!(initial.unresolved().len(), 1);
    assert!(initial.candidate.is_none());
    assert!(approve_organization_merge(&pb, &initial, &empty).is_err());
    let choices = BTreeMap::from([(
        initial.unresolved()[0].id.clone(),
        OrganizationMergeChoice::Local,
    )]);
    let reviewed = preview_organization_merge(&pb, &choices)?;
    let expected = reviewed
        .candidate
        .clone()
        .context("fully reviewed candidate")?;
    assert!(expected
        .collections
        .iter()
        .any(|d| d.id == common && d.name == "B name"));
    assert!(expected.collections.iter().any(|d| d.id == a_folder));
    assert!(expected.saved_searches.iter().any(|d| d.id == b_search));
    let approval = approve_organization_merge(&pb, &reviewed, &choices)?;
    let remote_before = client.read_library_catalog(&key)?.unwrap();
    {
        let mut adapter = NativeSyncLibrary::new(&mut b)?;
        adapter.validate_local_organization_preview(&pb)?;
        let state = adapter.state_dir();
        // A superficially valid canonical snapshot is not a valid semantic proof.
        let mut forged = approval.clone();
        forged.target = encode_organization(&remote_branch)?;
        assert!(client
            .execute_library_sync_with_metadata_merge(
                &state,
                &options,
                &mut adapter,
                &pb,
                &[],
                &forged,
                None
            )
            .is_err());
        let mut forged = approval.clone();
        forged.base_sha256 = None;
        assert!(client
            .execute_library_sync_with_metadata_merge(
                &state,
                &options,
                &mut adapter,
                &pb,
                &[],
                &forged,
                None
            )
            .is_err());
        assert!(client
            .read_sync_status(&state, adapter.identity(), &key)?
            .pending_transaction_id
            .is_none());
        assert_eq!(
            client.read_library_catalog(&key)?.unwrap().catalog_id,
            remote_before.catalog_id
        );
        // Actual server commits the correct encrypted catalog but loses its
        // confirmation read. The old local state is not falsely marked done.
        server.state.lock().unwrap().fail_after_catalog_commit_get = true;
        assert!(client
            .execute_library_sync_with_metadata_merge(
                &state,
                &options,
                &mut adapter,
                &pb,
                &[],
                &approval,
                None
            )
            .is_err());
        assert!(client
            .read_sync_status(&state, adapter.identity(), &key)?
            .pending_transaction_id
            .is_some());
    }
    let committed = client.read_library_catalog(&key)?.unwrap();
    assert_ne!(committed.catalog_id, remote_before.catalog_id);
    assert_eq!(
        decode_organization(committed.metadata.as_ref().unwrap())?,
        expected
    );
    assert_eq!(b.organization_snapshot()?, local_branch);
    {
        let mut adapter = NativeSyncLibrary::new(&mut b)?;
        let state = adapter.state_dir();
        let result = client.resume_library_sync(&state, &options, &mut adapter, None)?;
        assert!(result.baseline_updated);
        assert_eq!(
            result.catalog_id.as_deref(),
            Some(committed.catalog_id.as_str())
        );
    }
    assert_eq!(b.organization_snapshot()?, expected);
    assert!(b
        .organization_history()?
        .iter()
        .any(|r| r.snapshot() == local_branch));
    let audit = b.organization_merge_history()?;
    assert_eq!(audit.len(), 1);
    // Audit field names are validated by Core; native backup/restore must
    // carry the exact remote branch, including the losing rename.
    assert!(serde_json::to_string(&audit)?.contains("A name"));
    let pa = preview(&client, &mut a, &key)?;
    execute(&client, &mut a, &options, &pa, &[])?;
    assert_eq!(a.organization_snapshot()?, expected);
    let mut c = Library::open(tmp.path().join("c"))?;
    let pc = preview(&client, &mut c, &key)?;
    {
        let mut adapter = NativeSyncLibrary::new(&mut c)?;
        let state = adapter.state_dir();
        client.execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut adapter,
            &pc,
            &[],
            Some(MetadataConflictChoice::Remote),
            None,
        )?;
    }
    assert_eq!(c.organization_snapshot()?, expected);
    assert_eq!(
        client.read_library_catalog(&key)?.unwrap().catalog_id,
        committed.catalog_id
    );
    Ok(())
}

// Actual native V2 recovery after deleting every catalog object. The unit
// manifests and independent organization control are the only remote authority.
fn synthetic_scan_pdf() -> Vec<u8> {
    let mut objects=vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n".to_vec(),
    ];
    objects[3].push(0);
    objects[3].extend_from_slice(b"\nendstream");
    let stream = b"q 100 0 0 100 0 0 cm /Im0 Do Q\n";
    let mut content = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
    content.extend_from_slice(stream);
    content.extend_from_slice(b"endstream");
    objects.push(content);
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(o);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    pdf
}

#[test]
fn native_packed_independent_units_recover_authoritative_index_without_catalog() -> Result<()> {
    use litshop_core::{AnnotationInput, Metadata, NoteResourceInput, PageText, SearchQuery};
    use sha2::{Digest, Sha256};
    use std::fs;
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    server.state.lock().unwrap().clean_listing = true;
    let tmp = tempfile::tempdir()?;
    let key = [92u8; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut a = Library::open(tmp.path().join("a"))?;
    let id = a.create("packed corpus raremetadata")?;
    let tomb = a.create("tombstone ghosttoken")?;
    let coll = a.create_collection(0, "Stable collection", None)?;
    let empty = a.create_collection(a.organization()?.revision, "Empty but authoritative", None)?;
    let saved = a.create_saved_search(
        a.organization()?.revision,
        "Evidence search",
        SearchQuery {
            text: "durableevidence".into(),
            ..Default::default()
        },
    )?;
    let mut meta = Metadata {
        creators: vec!["Synthetic Researcher".into()],
        tags: vec!["packtag".into()],
        doi: Some("10.1234/synthetic".into()),
        ..Default::default()
    };
    meta.extra.insert("related_unit".into(), tomb.clone());
    a.set_metadata(&id, meta)?;
    a.set_collection_membership(&id, a.load(&id)?.revision, &coll, true)?;
    let pdf = tmp.path().join("source.pdf");
    let original = synthetic_scan_pdf();
    fs::write(&pdf, &original)?;
    a.add_attachment(&id, &pdf)?;
    let pa = a.load(&id)?.attachments[0].clone();
    let machine = PageText {
        attachment_id: pa.id.clone(),
        attachment_version: pa.version,
        page: 1,
        text: "wrongmachine".into(),
        extractor: "tesseract-5.5.0".into(),
    };
    a.store_page_text(&id, &machine)?;
    let corrected = PageText {
        text: "durableevidence".into(),
        extractor: format!(
            "{}{}:{}:1",
            litshop_core::ocr_corrections::CORRECTED_EXTRACTOR,
            pa.sha256,
            hex::encode(Sha256::digest(machine.text.as_bytes()))
        ),
        ..machine
    };
    a.store_ocr_correction(&id, &corrected)?;
    let snapshot = tmp.path().join("html");
    fs::create_dir(&snapshot)?;
    fs::write(
        snapshot.join("index.html"),
        "<html><body>offlinehtmltoken</body></html>",
    )?;
    fs::write(snapshot.join("style.css"), "body{color:black}")?;
    a.add_snapshot(&id, &snapshot)?;
    let media = tmp.path().join("media.bin");
    fs::write(&media, vec![17u8; 2 * 1024 * 1024])?;
    a.add_attachment(&id, &media)?;
    let image = tmp.path().join("figure.png");
    fs::write(&image, b"synthetic image resource")?;
    let note = uuid::Uuid::new_v4().to_string();
    let doc = serde_json::json!({"format_version":1,"note_id":note,"revision":1,"title":"Typed note","blocks":[
        {"id":uuid::Uuid::new_v4().to_string(),"content":{"kind":"paragraph","text":"richnotetoken"}},
        {"id":uuid::Uuid::new_v4().to_string(),"content":{"kind":"image","resource_id":"figure-1","alt":"Figure One"}}]});
    a.add_structured_note(
        &id,
        &doc,
        "richnotetoken\n![Figure One](lit-resource:figure-1)",
        &[NoteResourceInput {
            resource_id: "figure-1".into(),
            path: image,
        }],
    )?;
    a.add_annotation(
        &id,
        AnnotationInput {
            attachment_id: pa.id.clone(),
            kind: "highlight".into(),
            text: "annotationtoken".into(),
            comment: "commenttoken".into(),
            page: Some(1),
            timestamp_ms: None,
            anchor: serde_json::json!({"rect":[0.1,0.2,0.3,0.4]}),
            color: Some("#FFFF00".into()),
        },
    )?;
    a.delete(&tomb)?;
    assert!(a.is_unit_packed(&id)?);
    let pre = preview(&client, &mut a, &key)?;
    execute(&client, &mut a, &options, &pre, &[])?;
    let cat = client.read_library_catalog(&key)?.unwrap();
    assert!(cat.organization_control.is_some());
    let initial = client.read_remote_unit_manifest(&id, &key)?.unwrap();
    let media_name = a
        .load(&id)?
        .attachments
        .iter()
        .find(|x| x.file_name == "media.bin")
        .unwrap()
        .relative_path
        .clone();
    let media_before = initial
        .files
        .iter()
        .find(|f| f.relative_path == media_name)
        .unwrap()
        .clone();
    // Real second native device collects initial state.
    let mut b = Library::open(tmp.path().join("b"))?;
    let pb = preview(&client, &mut b, &key)?;
    {
        let mut adapter = NativeSyncLibrary::new(&mut b)?;
        let state = adapter.state_dir();
        client.execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut adapter,
            &pb,
            &[],
            Some(litshop_sync::MetadataConflictChoice::Remote),
            None,
        )?;
    }
    assert_eq!(a.load(&id)?, b.load(&id)?);
    a.add_note(&id, "incrementalnotetoken")?;
    a.rename_collection(
        a.organization()?.revision,
        &coll,
        "Renamed without rewriting item",
    )?;
    let before = server.state.lock().unwrap().put_body_bytes;
    let pre = preview(&client, &mut a, &key)?;
    execute(&client, &mut a, &options, &pre, &[])?;
    let after = server.state.lock().unwrap().put_body_bytes;
    let latest = client.read_remote_unit_manifest(&id, &key)?.unwrap();
    assert_eq!(
        latest
            .files
            .iter()
            .find(|f| f.relative_path == media_name)
            .unwrap(),
        &media_before
    );
    assert!(
        after - before < 256 * 1024,
        "note + small organization update must not send 2MiB unchanged media"
    );
    let pb = preview(&client, &mut b, &key)?;
    execute(&client, &mut b, &options, &pb, &[])?;
    assert_eq!(a.load(&id)?, b.load(&id)?);
    assert_eq!(
        a.unit_pack_inventory(&id, true)?,
        b.unit_pack_inventory(&id, true)?
    );
    // Exact independent discovery after deleting every catalog object. Do not
    // use the source library or local sync journal for recovery.
    {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|path, _| !path.starts_with("/catalog/"));
    }
    assert!(client.read_library_catalog(&key)?.is_none());
    let discovery = client.list_remote_units(&key)?;
    assert_eq!(discovery.units.len(), 2);
    assert!(discovery.organization_control.is_some());
    let mut c = Library::open(tmp.path().join("c"))?;
    let report =
        litshop_sync_native::recover_independent_units(&client, &mut c, &key, &discovery, false)?;
    assert!(report.index_verified && report.organization_restored && report.failures.is_empty());
    assert!(report.historical_membership_evidence.is_none());
    assert!(!report.atomic_library_snapshot);
    assert_eq!(a.organization_snapshot()?, c.organization_snapshot()?);
    assert_eq!(
        c.organization()?
            .collections
            .iter()
            .find(|x| x.id == empty)
            .unwrap()
            .name,
        "Empty but authoritative"
    );
    assert_eq!(
        c.collection_members(&coll)?
            .iter()
            .map(|x| &x.id)
            .collect::<Vec<_>>(),
        vec![&id]
    );
    assert!(c
        .run_saved_search(&saved)?
        .iter()
        .any(|hit| hit.item_id == id));
    for unit in [&id, &tomb] {
        assert_eq!(a.load(unit)?, c.load(unit)?);
        assert_eq!(
            a.unit_inventory(unit, true)?.files,
            c.unit_inventory(unit, true)?.files
        );
        assert_eq!(
            a.unit_pack_inventory(unit, true)?.files,
            c.unit_pack_inventory(unit, true)?.files
        );
    }
    assert!(c.load(&tomb)?.deleted);
    assert!(c.search("ghosttoken")?.is_empty());
    assert_eq!(c.load_note_document(&id, &note)?, Some(doc));
    assert_eq!(
        fs::read(c.verified_attachment_path(&id, &pa.id)?)?,
        original
    );
    // Force a second complete projection from only packed native authority.
    // This is a disposable synthetic recovery target, not user data.
    let c_root=c.root().to_path_buf();
    drop(c);
    for name in ["library.sqlite","library.sqlite-wal","library.sqlite-shm","index-projection.json"] {
        if c_root.join(name).exists(){fs::remove_file(c_root.join(name))?;}
    }
    if c_root.join("indexes").exists(){fs::remove_dir_all(c_root.join("indexes"))?;}
    let c=Library::open(&c_root)?;
    c.verify_index()?;
    for token in [
        "raremetadata",
        "durableevidence",
        "offlinehtmltoken",
        "richnotetoken",
        "annotationtoken",
        "incrementalnotetoken",
    ] {
        let q = SearchQuery {
            text: token.into(),
            ..Default::default()
        };
        let expected = a.search_advanced(&q)?;
        let actual = c.search_advanced(&q)?;
        assert!(!actual.is_empty(), "missing recovered token {token}");
        let signature = |h: &litshop_core::SearchHit| {
            (
                h.item_id.clone(),
                h.kind,
                h.source_id.clone(),
                h.page,
                h.snippet.clone(),
            )
        };
        assert_eq!(
            expected.iter().map(signature).collect::<Vec<_>>(),
            actual.iter().map(signature).collect::<Vec<_>>(),
            "full derived query results differ for {token}"
        );
    }
    // Missing authoritative control is explicit, not an invented empty folder.
    {
        let mut s = server.state.lock().unwrap();
        let prefix = format!("/units/{}/", litshop_sync::ORGANIZATION_CONTROL_UNIT_ID);
        s.files.retain(|path, _| !path.starts_with(&prefix));
    }
    let discovery = client.list_remote_units(&key)?;
    assert!(discovery.organization_control.is_none());
    let mut d = Library::open(tmp.path().join("d"))?;
    let missing =
        litshop_sync_native::recover_independent_units(&client, &mut d, &key, &discovery, true)?;
    assert!(
        missing.index_verified
            && !missing.organization_restored
            && missing.organization_issue.is_some()
    );
    assert_eq!(d.load(&id)?, a.load(&id)?);
    assert!(d.search("durableevidence")?.iter().any(|x| x.id == id));
    assert!(d.organization_snapshot()?.collections.is_empty());
    let evidence = missing.historical_membership_evidence.as_ref().context("missing independent membership evidence")?;
    assert!(evidence.evidence_complete);
    assert_eq!(evidence.verified_live_units, 1);
    assert_eq!(evidence.verified_tombstones, 1);
    assert_eq!(evidence.groups.len(), 1);
    let group = &evidence.groups[&coll];
    assert_eq!(group.member_count, 1);
    assert_eq!(group.historical_path_counts, BTreeMap::from([("Stable collection".to_owned(),1)]));
    assert_eq!(group.members_without_hint, 0);
    assert_eq!(group.membership_key, litshop_core::collection_membership_key(&coll)?);
    assert!(!evidence.groups.contains_key(&empty)); // no invented empty or renamed definitions
    let filter = SearchQuery {collections:vec![group.membership_key.clone()],tags:vec!["packtag".into()],..Default::default()};
    let expected = a.search_advanced(&filter)?;
    assert!(expected.iter().any(|h|h.item_id==id));
    assert_eq!(d.search_advanced(&filter)?,expected);
    // The ordinary stable membership facet and tag are still searchable after
    // destroying the derived index of the target without organization authority.
    let root=d.root().to_owned();drop(d);
    for name in ["library.sqlite","library.sqlite-wal","library.sqlite-shm","index-projection.json"] {
        if root.join(name).exists(){fs::remove_file(root.join(name))?;}
    }
    if root.join("indexes").exists(){fs::remove_dir_all(root.join("indexes"))?;}
    let d=Library::open(root)?;
    d.verify_index()?;
    assert_eq!(d.search_advanced(&filter)?,expected);
    assert_eq!(d.load(&id)?,a.load(&id)?);
    assert!(d.organization_snapshot()?.collections.is_empty());
    eprintln!("Actual packed independent recovery: {} items, organization control restored, no catalog, incremental bytes={} complete metadata+notes+HTML+correction/annotation queries, tombstone/source exact",report.restored.len(),after-before);
    Ok(())
}

/// Independent ordinary-unit recovery preserves stable membership facets even
/// when the current organization-definition authority is gone. Conflicting
/// historical labels stay separate evidence, never an inferred current name.
#[test]
fn plaintext_ordinary_units_recover_historical_membership_without_catalog_or_control() -> Result<()> {
    use litshop_core::{Metadata, SearchQuery};
    use std::fs;
    let server=Server::start();
    {let mut s=server.state.lock().unwrap();s.fail_second=false;s.clean_listing=true;}
    let temp=tempfile::tempdir()?;
    let (writer, public)=DavClient::create_plaintext(&server.addr,None,None)?;
    let options=SyncOptions::plaintext(public);
    let mut source=Library::open(temp.path().join("source"))?;
    let coll=source.create_collection(0,"Historical first name",None)?;
    let empty=source.create_collection(source.organization()?.revision,"Never referenced",None)?;
    let a=source.create_with_metadata("First recoverable chapter",Metadata{tags:vec!["recovery-tag".into()],..Default::default()})?;
    source.set_collection_membership(&a,source.load(&a)?.revision,&coll,true)?;
    source.rename_collection(source.organization()?.revision,&coll,"Historical later name")?;
    let b=source.create_with_metadata("Second recoverable chapter",Metadata{tags:vec!["recovery-tag".into()],..Default::default()})?;
    source.set_collection_membership(&b,source.load(&b)?.revision,&coll,true)?;
    let tomb=source.create("Deleted member")?;
    source.set_collection_membership(&tomb,source.load(&tomb)?.revision,&coll,true)?;
    source.delete(&tomb)?;
    let conflict=source.create("Remote member not overwritten")?;
    source.set_collection_membership(&conflict,source.load(&conflict)?.revision,&coll,true)?;
    let mut native=NativeSyncLibrary::new(&mut source)?;
    let state=native.state_dir();
    let plan=writer.preview_library_sync_with_metadata(&state,native.identity(),&public,&native.list_units()?,native.read_library_metadata()?.as_ref())?;
    assert!(writer.execute_library_sync(&state,&options,&mut native,&plan,&[],None)?.baseline_updated);
    drop(native);
    assert!(writer.read_library_catalog(&public)?.unwrap().organization_control.is_some());
    let prefix="/lit-plaintext-v1/";
    let (remote_before,put_before,deletes_before,locks_before)={
        let mut s=server.state.lock().unwrap();
        let control=format!("{prefix}units/{}/",litshop_sync::ORGANIZATION_CONTROL_UNIT_ID);
        s.files.retain(|path,_|!path.starts_with(&format!("{prefix}catalog/"))&&!path.starts_with(&control));
        (s.files.clone(),s.put_body_bytes,s.delete_paths.len(),s.locks.clone())
    };
    let (reader,key)=DavClient::open_plaintext(&server.addr,None,None)?;
    assert_eq!(key,public);
    assert!(reader.read_library_catalog(&key)?.is_none());
    let discovery=reader.list_remote_units(&key)?;
    assert_eq!(discovery.units.len(),4);
    assert!(discovery.organization_control.is_none()&&discovery.errors.is_empty()&&discovery.unpublished.is_empty());
    let target_root=temp.path().join("target");
    let mut target=Library::open(&target_root)?;
    target.create_with_metadata_and_id("Preserve exact local conflict",Metadata::default(),&conflict)?;
    target.add_note(&conflict,"Local independent edit")?;
    let local=target.load(&conflict)?;
    let report=litshop_sync_native::recover_independent_units(&reader,&mut target,&key,&discovery,true)?;
    assert_eq!(report.restored.len(),3);
    assert!(report.failures.contains_key(&conflict));
    assert_eq!(target.load(&conflict)?,local);
    assert!(!report.organization_restored&&report.organization_issue.is_some()&&report.index_verified);
    assert!(target.organization_snapshot()?.collections.is_empty());
    let e=report.historical_membership_evidence.as_ref().context("missing evidence")?;
    assert!(e.evidence_complete);
    assert_eq!(e.verified_live_units,2);assert_eq!(e.verified_tombstones,1);
    assert_eq!(e.groups.len(),1);
    let group=&e.groups[&coll];
    assert_eq!(group.member_count,2);
    assert_eq!(group.historical_path_counts,BTreeMap::from([
        ("Historical first name".to_owned(),1),("Historical later name".to_owned(),1)]));
    assert!(!e.groups.contains_key(&empty));
    assert!(target.collection_members(&coll).is_err(),"do not invent authoritative definition");
    let q=SearchQuery{collections:vec![group.membership_key.clone()],tags:vec!["recovery-tag".into()],..Default::default()};
    let expected=source.search_advanced(&q)?;
    assert_eq!(expected.len(),2);
    assert_eq!(target.search_advanced(&q)?,expected);
    drop(target);
    for name in ["library.sqlite","library.sqlite-wal","library.sqlite-shm","index-projection.json"] {
        let p=target_root.join(name);if p.exists(){fs::remove_file(p)?;}
    }
    if target_root.join("indexes").exists(){fs::remove_dir_all(target_root.join("indexes"))?;}
    let mut target=Library::open(&target_root)?;
    target.verify_index()?;
    assert_eq!(target.search_advanced(&q)?,expected);
    assert_eq!(target.load(&a)?,source.load(&a)?);
    assert_eq!(target.load(&b)?,source.load(&b)?);
    assert!(target.load(&tomb)?.deleted);
    let repeat=litshop_sync_native::recover_independent_units(&reader,&mut target,&key,&discovery,true)?;
    assert_eq!(repeat.restored.len(),0);
    assert!(repeat.failures.contains_key(&conflict));
    assert_eq!(repeat.historical_membership_evidence.as_ref(),Some(e));
    assert_eq!(target.load(&conflict)?,local);
    let s=server.state.lock().unwrap();
    assert_eq!(s.files,remote_before);assert_eq!(s.put_body_bytes,put_before);
    assert_eq!(s.delete_paths.len(),deletes_before);assert_eq!(s.locks,locks_before);
    eprintln!("No-Catalog/control plaintext recovery: two exact historical labels for stable member facet; verified live+deleted, existing local branch retained, projection rebuilt from units, zero remote mutations.");
    Ok(())
}

/// A 207 can conceal individual forbidden resources/properties. Exercise the
/// real DAV parser -> no-Catalog native recovery entry, not a mocked report.
#[test]
fn native_independent_recovery_rejects_failed_207_resource_and_property() -> Result<()> {
    use std::{
        fs::{self, File},
        io::{Seek, SeekFrom, Write},
    };
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.max_put_bytes = 80 * 1024 * 1024;
        s.clean_listing = true;
        s.discovery_ordinary_resource = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [94u8; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let hidden = source.create("hiddenlargeauthoritytoken")?;
    let visible = source.create("visiblepartialauthoritytoken")?;
    source.create_collection(0, "independent organization", None)?;
    let size = 64 * 1024 * 1024 + 123;
    let media = tmp.path().join("large.bin");
    {
        let mut f = File::create(&media)?;
        f.set_len(size)?;
        f.seek(SeekFrom::End(-1))?;
        f.write_all(&[0x92])?;
        f.sync_all()?;
    }
    source.add_attachment(&hidden, &media)?;
    let attachment = source.load(&hidden)?.attachments[0].clone();
    assert!(source.is_unit_packed(&hidden)?);
    let initial = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &initial, &[])?;
    let manifest = client.read_remote_unit_manifest(&hidden, &key)?.unwrap();
    let large_file = manifest.files.iter().find(|f| f.size == size).context("large media missing")?.clone();
    assert_eq!(large_file.chunk_size, 64 * 1024 * 1024);
    assert_eq!(large_file.chunks.len(), 2);
    assert_eq!(large_file.chunks[0].length, 64 * 1024 * 1024);
    assert_eq!(large_file.chunks[1].length, 123);
    source.add_note(&hidden, "latestindependentnotetoken")?;
    let put_before = server.state.lock().unwrap().put_body_bytes;
    let update = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &update, &[])?;
    let put_delta = server.state.lock().unwrap().put_body_bytes - put_before;
    let latest = client.read_remote_unit_manifest(&hidden, &key)?.unwrap();
    assert_eq!(latest.files.iter().find(|f| f.size == size), Some(&large_file));
    assert!(put_delta < 256 * 1024, "note update retransmitted large media");

    // All global catalog objects are absent. The published unit and control
    // directory are still physically present. Instead of a successful type,
    // one 207 member now reports a 403 propstat with a bare resourcetype;
    // another reports an HTTP 424 resource-level error. Neither is absence.
    {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|path, _| !path.starts_with("/catalog/"));
        s.discovery_propstat_status.insert(hidden.clone(), 403);
        s.discovery_resource_status.insert(litshop_sync::ORGANIZATION_CONTROL_UNIT_ID.into(), 424);
    }
    assert!(client.read_library_catalog(&key)?.is_none());
    let incomplete = client.list_remote_units(&key)?;
    assert_eq!(incomplete.units.len(), 1);
    assert_eq!(incomplete.units[0].unit_id, visible);
    assert!(incomplete.organization_control.is_none());
    assert!(incomplete.unpublished.is_empty());
    assert_eq!(incomplete.errors.len(), 2);
    assert!(incomplete.errors.iter().any(|e| e.unit_id.as_deref() == Some(&hidden) && e.reason.contains("403")));
    assert!(incomplete.errors.iter().any(|e| e.unit_id.as_deref() == Some(litshop_sync::ORGANIZATION_CONTROL_UNIT_ID) && e.reason.contains("424")));
    // No unapproved partial writes. Incomplete discovery can't be accepted
    // as a complete receive even though the remaining good unit verifies.
    let mut target = Library::open(tmp.path().join("target"))?;
    assert!(litshop_sync_native::recover_independent_units(&client, &mut target, &key, &incomplete, false).is_err());
    assert!(target.list()?.is_empty());
    assert!(!target.root().join("sync-recovery-inbox").exists());
    let partial = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &incomplete, true)?;
    assert_eq!(partial.restored, vec![visible.clone()]);
    assert_eq!(partial.discovery_errors, incomplete.errors);
    assert!(!partial.organization_restored && !partial.atomic_library_snapshot);
    assert!(target.search("hiddenlargeauthoritytoken")?.is_empty());
    assert_eq!(target.load(&visible)?, source.load(&visible)?);

    // Permissions/listing recover without any remote PUT or local old device
    // journals. Valid ordinary (successful empty resourcetype) is not a unit.
    {
        let mut s = server.state.lock().unwrap();
        s.discovery_propstat_status.clear();
        s.discovery_resource_status.clear();
    }
    let final_discovery = client.list_remote_units(&key)?;
    assert!(final_discovery.errors.is_empty() && final_discovery.unpublished.is_empty());
    assert_eq!(final_discovery.units.len(), 2);
    assert!(final_discovery.organization_control.is_some());
    let put_before_recovery = server.state.lock().unwrap().put_body_bytes;
    let complete = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &final_discovery, false)?;
    assert_eq!(complete.restored, vec![hidden.clone()]);
    assert_eq!(complete.unchanged, vec![visible]);
    assert!(complete.discovery_errors.is_empty() && complete.failures.is_empty());
    assert!(complete.index_verified && complete.organization_restored);
    assert!(!complete.atomic_library_snapshot);
    assert_eq!(source.organization_snapshot()?, target.organization_snapshot()?);
    assert_eq!(source.load(&hidden)?, target.load(&hidden)?);
    assert_eq!(source.unit_pack_inventory(&hidden, true)?, target.unit_pack_inventory(&hidden, true)?);
    let restored = target.verified_attachment_path(&hidden, &attachment.id)?;
    // Actual original and recovered bytes, not merely matching manifests.
    assert_eq!(fs::read(restored)?, fs::read(&media)?);
    assert_eq!(put_before_recovery, server.state.lock().unwrap().put_body_bytes);
    // Neither failure nor successful ordinary resource makes a foreign GET.
    assert!(!server.state.lock().unwrap().gets.keys().any(|p| p.starts_with("/units/ordinary.txt")));

    // Rebuild the derived index from only restored native authority and verify
    // both the previously omitted unit and the independent latest note.
    let target_root = target.root().to_path_buf();
    drop(target);
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm", "index-projection.json"] {
        let p = target_root.join(name);
        if p.exists() { fs::remove_file(p)?; }
    }
    let indexes = target_root.join("indexes");
    if indexes.exists() { fs::remove_dir_all(indexes)?; }
    let target = Library::open(&target_root)?;
    target.verify_index()?;
    for token in ["visiblepartialauthoritytoken", "hiddenlargeauthoritytoken", "latestindependentnotetoken"] {
        let expected = source.search(token)?;
        let actual = target.search(token)?;
        assert!(!actual.is_empty(), "missing rebuilt index token {token}");
        assert_eq!(expected, actual);
    }
    eprintln!("Native no-Catalog recovery: real HTTP 207 property 403 and resource 424 blocked complete restore; partial retained valid unit; retry restored exact {size} bytes ({}, {} chunks), note delta PUT {put_delta} bytes, rebuilt index, zero recovery PUT", large_file.chunks[0].length, large_file.chunks[1].length);
    Ok(())
}

/// The user-default plaintext mode uses the same status-aware 207 parser.
/// Exercise its actual public marker, separate HTTP namespace, clear payload,
/// and receive-only native recovery; plaintext checks detect accidental
/// corruption, not arbitrary changes by a hostile storage provider.
#[test]
fn native_plaintext_independent_recovery_rejects_failed_207_without_secret() -> Result<()> {
    use std::fs;
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.max_put_bytes = 80 * 1024 * 1024;
        s.clean_listing = true;
        s.discovery_ordinary_resource = true;
    }
    let tmp = tempfile::tempdir()?;
    let (writer, token) = DavClient::create_plaintext(&server.addr, None, None)?;
    let options = SyncOptions::plaintext(token);
    assert_eq!(options.chunk_size, litshop_sync::DEFAULT_CHUNK_SIZE);
    let mut source = Library::open(tmp.path().join("source"))?;
    let hidden = source.create("plainhiddenauthoritytoken")?;
    let visible = source.create("plainvisibleauthoritytoken")?;
    source.create_collection(0, "Plaintext organization", None)?;
    let size = litshop_sync::DEFAULT_CHUNK_SIZE + 123;
    let mut original = vec![0x37; size];
    original[size - 1] = 0x92;
    let media = tmp.path().join("original.bin");
    fs::write(&media, &original)?;
    source.add_attachment(&hidden, &media)?;
    let attachment = source.load(&hidden)?.attachments[0].clone();
    let mut native = NativeSyncLibrary::new(&mut source)?;
    let state = native.state_dir();
    let pre = writer.preview_library_sync_with_metadata(
        &state,
        native.identity(),
        &token,
        &native.list_units()?,
        native.read_library_metadata()?.as_ref(),
    )?;
    let outcome = writer.execute_library_sync(&state, &options, &mut native, &pre, &[], None)?;
    assert!(outcome.baseline_updated);
    drop(native);
    let initial_manifest = writer.read_remote_unit_manifest(&hidden, &token)?.context("missing initial plaintext unit")?;
    let large_file = initial_manifest.files.iter().find(|f| f.size == size as u64).context("missing plaintext media")?.clone();
    assert_eq!(large_file.chunk_size, litshop_sync::DEFAULT_CHUNK_SIZE);
    assert_eq!(large_file.chunks.len(), 2);
    assert_eq!(large_file.chunks[0].length, litshop_sync::DEFAULT_CHUNK_SIZE as u64);
    assert_eq!(large_file.chunks[1].length, 123);
    source.add_note(&hidden, "plaintextindependentnotetoken")?;
    let put_before_note = server.state.lock().unwrap().put_body_bytes;
    let mut native = NativeSyncLibrary::new(&mut source)?;
    let state = native.state_dir();
    let pre = writer.preview_library_sync_with_metadata(
        &state, native.identity(), &token, &native.list_units()?,
        native.read_library_metadata()?.as_ref(),
    )?;
    assert!(writer.execute_library_sync(&state, &options, &mut native, &pre, &[], None)?.baseline_updated);
    drop(native);
    let note_delta = server.state.lock().unwrap().put_body_bytes - put_before_note;
    let latest = writer.read_remote_unit_manifest(&hidden, &token)?.context("missing updated plaintext unit")?;
    assert_eq!(latest.files.iter().find(|f| f.size == size as u64), Some(&large_file));
    assert!(note_delta < 256 * 1024, "plaintext note update retransmitted media");
    // Verify real clear wire bytes and public (non-secret) marker. A fresh
    // peer opens the same namespace by reading that marker over HTTP only.
    let prefix = "/lit-plaintext-v1/";
    {
        let mut s = server.state.lock().unwrap();
        let marker = &s.files[&format!("{prefix}LIT-WIRE-V1.json")].0;
        let expected = serde_json::json!({
            "format_version": 1,
            "mode": "plaintext",
            "library_id": token.library_id()
        });
        assert_eq!(serde_json::from_slice::<serde_json::Value>(marker)?, expected);
        assert!(s.files.iter().any(|(path, (bytes, _))| {
            path.starts_with(&format!("{prefix}units/{hidden}/"))
                && bytes.starts_with(b"LITPLN01")
                && bytes.get(40..) == Some(&original[..litshop_sync::DEFAULT_CHUNK_SIZE])
        }));
        assert!(s.files.iter().any(|(path, (bytes, _))| {
            path.starts_with(&format!("{prefix}units/{hidden}/"))
                && bytes.starts_with(b"LITPLN01")
                && bytes.get(40..) == Some(&original[litshop_sync::DEFAULT_CHUNK_SIZE..])
        }));
        assert!(s.files.keys().all(|path| path.starts_with(prefix)));
        s.files.retain(|path, _| !path.starts_with(&format!("{prefix}catalog/")));
        s.files.insert(
            format!("{prefix}units/ordinary.txt"),
            (b"regular unrelated DAV file".to_vec(), "\"ordinary\"".into()),
        );
        s.discovery_propstat_status.insert(hidden.clone(), 403);
        s.discovery_resource_status
            .insert(litshop_sync::ORGANIZATION_CONTROL_UNIT_ID.into(), 424);
    }
    let (peer, public) = DavClient::open_plaintext(&server.addr, None, None)?;
    assert_eq!(public, token);
    assert!(peer.read_library_catalog(&public)?.is_none());
    let (put_before, delete_count, remote_before, denied_gets_before) = {
        let s = server.state.lock().unwrap();
        let denied: Vec<_> = [hidden.as_str(), litshop_sync::ORGANIZATION_CONTROL_UNIT_ID]
            .iter()
            .map(|id| s.gets.iter().filter(|(p, _)| p.starts_with(&format!("{prefix}units/{id}/"))).map(|(_, n)| *n).sum::<usize>())
            .collect();
        (s.put_body_bytes, s.delete_paths.len(), s.files.clone(), denied)
    };
    let incomplete = peer.list_remote_units(&public)?;
    assert_eq!(incomplete.units.len(), 1);
    assert_eq!(incomplete.units[0].unit_id, visible);
    assert!(incomplete.organization_control.is_none() && incomplete.unpublished.is_empty());
    assert_eq!(incomplete.errors.len(), 2);
    assert!(incomplete.errors.iter().any(|e| e.unit_id.as_deref() == Some(&hidden) && e.reason.contains("403")));
    assert!(incomplete.errors.iter().any(|e| e.unit_id.as_deref() == Some(litshop_sync::ORGANIZATION_CONTROL_UNIT_ID) && e.reason.contains("424")));

    let mut target = Library::open(tmp.path().join("target"))?;
    assert!(litshop_sync_native::recover_independent_units(&peer, &mut target, &public, &incomplete, false).is_err());
    assert!(target.list()?.is_empty() && !target.root().join("sync-recovery-inbox").exists());
    let partial = litshop_sync_native::recover_independent_units(&peer, &mut target, &public, &incomplete, true)?;
    assert_eq!(partial.restored, vec![visible.clone()]);
    assert_eq!(partial.discovery_errors, incomplete.errors);
    assert!(!partial.organization_restored && !partial.atomic_library_snapshot);
    assert!(target.search("plainhiddenauthoritytoken")?.is_empty());
    {
        let mut s = server.state.lock().unwrap();
        // The injected failed responses do not even trigger reads of the
        // hidden unit/control's contents, despite those files still existing.
        for (id, before) in [hidden.as_str(), litshop_sync::ORGANIZATION_CONTROL_UNIT_ID].iter().zip(denied_gets_before) {
            let after = s.gets.iter().filter(|(p, _)| p.starts_with(&format!("{prefix}units/{id}/"))).map(|(_, n)| *n).sum::<usize>();
            assert_eq!(after, before);
        }
        assert!(!s.gets.contains_key(&format!("{prefix}units/ordinary.txt")));
        s.discovery_propstat_status.clear();
        s.discovery_resource_status.clear();
    }
    let complete_discovery = peer.list_remote_units(&public)?;
    assert!(complete_discovery.errors.is_empty() && complete_discovery.unpublished.is_empty());
    assert_eq!(complete_discovery.units.len(), 2);
    assert!(complete_discovery.organization_control.is_some());
    // The second (small) plaintext chunk may arrive with an unchanged
    // validator and length, but one flipped byte. This models damaged remote
    // storage rather than a listing issue. The staged prefix must not publish
    // the unit. Repair only the owned in-memory fixture object, then retry
    // the identical immutable manifest without any client remote mutation.
    let corrupt_chunk_path = {
        let mut s = server.state.lock().unwrap();
        let (path, (bytes, _)) = s.files.iter_mut().find(|(path, (bytes, _))| {
            path.starts_with(&format!("{prefix}units/{hidden}/"))
                && bytes.starts_with(b"LITPLN01")
                && bytes.get(40..) == Some(&original[litshop_sync::DEFAULT_CHUNK_SIZE..])
        }).context("second plaintext wire chunk missing")?;
        *bytes.last_mut().unwrap() ^= 1;
        path.clone()
    };
    let (first_chunk_path, first_before) = {
        let s = server.state.lock().unwrap();
        let path = s.files.iter().find(|(path, (bytes, _))| {
            path.starts_with(&format!("{prefix}units/{hidden}/"))
                && bytes.starts_with(b"LITPLN01")
                && bytes.get(40..) == Some(&original[..litshop_sync::DEFAULT_CHUNK_SIZE])
        }).context("first plaintext wire chunk missing")?.0.clone();
        let n = s.gets.get(&path).copied().unwrap_or(0);
        (path, n)
    };
    let damaged = litshop_sync_native::recover_independent_units(&peer, &mut target, &public, &complete_discovery, false)?;
    assert!(damaged.failures.contains_key(&hidden));
    assert!(damaged.restored.is_empty());
    assert!(!target.root().join("units").join(&hidden).exists());
    assert!(target.search("plainhiddenauthoritytoken")?.is_empty());
    {
        let mut s = server.state.lock().unwrap();
        let (bytes, _) = s.files.get_mut(&corrupt_chunk_path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        assert_eq!(s.files, remote_before);
        assert_eq!(s.put_body_bytes, put_before);
        assert_eq!(s.delete_paths.len(), delete_count);
    }
    let first_after_failure = server.state.lock().unwrap().gets[&first_chunk_path];
    assert_eq!(first_after_failure, first_before + 1, "first 64MiB chunk received before fault");
    assert!(target.root().join("sync-recovery-inbox/partial-unit-revisions").is_dir());
    let complete = litshop_sync_native::recover_independent_units(&peer, &mut target, &public, &complete_discovery, false)?;
    assert_eq!(server.state.lock().unwrap().gets[&first_chunk_path], first_after_failure,
        "fresh recovery report must reuse the physically verified first 64MiB chunk, not download again");
    assert_ne!(damaged.recovery_directory, complete.recovery_directory);
    assert_eq!(complete.restored, vec![hidden.clone()]);
    assert_eq!(complete.unchanged, vec![visible]);
    assert!(complete.failures.is_empty() && complete.discovery_errors.is_empty());
    assert!(complete.index_verified && complete.organization_restored);
    assert!(!complete.atomic_library_snapshot);
    assert_eq!(source.organization_snapshot()?, target.organization_snapshot()?);
    assert_eq!(source.load(&hidden)?, target.load(&hidden)?);
    assert_eq!(source.unit_pack_inventory(&hidden, true)?, target.unit_pack_inventory(&hidden, true)?);
    assert_eq!(fs::read(target.verified_attachment_path(&hidden, &attachment.id)?)?, original);
    {
        let s = server.state.lock().unwrap();
        assert!(!s.gets.contains_key(&format!("{prefix}units/ordinary.txt")));
        assert_eq!(s.put_body_bytes, put_before);
        assert_eq!(s.delete_paths.len(), delete_count);
        assert_eq!(s.files, remote_before);
    }
    // Existing local media can be damaged with its length and all manifests
    // unchanged. A repeated receive must not silently report that unit
    // unchanged, overwrite it, or modify anything on the remote.
    let restored_path = target.verified_attachment_path(&hidden, &attachment.id)?;
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut corrupt = fs::OpenOptions::new().write(true).open(&restored_path)?;
        corrupt.seek(SeekFrom::End(-1))?;
        corrupt.write_all(&[0x95])?;
        corrupt.sync_all()?;
    }
    assert!(target.verified_attachment_path(&hidden, &attachment.id).is_err());
    let corrupt_report = litshop_sync_native::recover_independent_units(&peer, &mut target, &public, &complete_discovery, false)?;
    assert!(corrupt_report.failures.contains_key(&hidden));
    assert!(!corrupt_report.unchanged.contains(&hidden));
    assert!(corrupt_report.restored.is_empty());
    assert_eq!(fs::read(&restored_path)?.last(), Some(&0x95));
    // Simulate an explicit local repair by restoring the owned synthetic bytes;
    // the next receive independently rehashes them and can accept unchanged.
    fs::write(&restored_path, &original)?;
    let repaired = litshop_sync_native::recover_independent_units(&peer, &mut target, &public, &complete_discovery, false)?;
    assert!(repaired.failures.is_empty() && repaired.restored.is_empty());
    assert!(repaired.unchanged.contains(&hidden));
    assert_eq!(fs::read(target.verified_attachment_path(&hidden, &attachment.id)?)?, original);
    {
        let s = server.state.lock().unwrap();
        assert_eq!(s.put_body_bytes, put_before);
        assert_eq!(s.delete_paths.len(), delete_count);
        assert_eq!(s.files, remote_before);
    }
    // Force a separate full derived rebuild from restored native authority.
    let target_root = target.root().to_path_buf();
    drop(target);
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm", "index-projection.json"] {
        let p = target_root.join(name);
        if p.exists() { fs::remove_file(p)?; }
    }
    let indexes = target_root.join("indexes");
    if indexes.exists() { fs::remove_dir_all(indexes)?; }
    let target = Library::open(&target_root)?;
    target.verify_index()?;
    for query in ["plainhiddenauthoritytoken", "plainvisibleauthoritytoken", "plaintextindependentnotetoken"] {
        let actual = target.search(query)?;
        assert!(!actual.is_empty());
        assert_eq!(actual, source.search(query)?);
    }
    eprintln!("Plaintext no-secret 207 recovery actual: public marker-only peer, clear {} bytes split 64MiB+123, incremental note PUT {note_delta} bytes, 403/424 refused before writes, same-validator second-chunk corruption denied; retry reused first 64MiB with zero re-GET then exact organization/index, same-size local tamper denied then explicit repair accepted, ordinary file skipped, unchanged full remote files and zero recovery PUT/DELETE", original.len());
    Ok(())
}

/// A stale reviewed listing is not a reviewed historical restore. Test both
/// before payload transfer and a synthetic concurrent publisher during it.
#[test]
fn native_independent_recovery_rejects_stale_and_mid_transfer_heads() -> Result<()> {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [81u8;32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let id = source.create("oldreviewedheadtoken")?;
    let collection = source.create_collection(0, "Old hierarchy", None)?;
    let original = tmp.path().join("file.bin");
    std::fs::write(&original, vec![0x67; 8192])?;
    source.add_attachment(&id, &original)?;
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    let old = client.list_remote_units(&key)?;
    assert!(old.errors.is_empty() && old.unpublished.is_empty());
    let old_media = old.units.iter().find(|m|m.unit_id==id).unwrap().files.iter()
        .find(|f|f.size==8192).context("missing exact media manifest")?;
    let segment = old_media.chunks[0].segment_plan_id.as_deref().unwrap_or(&old_media.file_plan_id);
    let (head_path, old_head, chunk_path) = {
        let s = server.state.lock().unwrap();
        let (path, bytes) = s.files.iter()
            .find(|(p, _)| p.contains(&format!("/units/{id}/")) && p.ends_with("/DIRHEAD.enc"))
            .context("missing old HEAD")?;
        let chunk = s.files.iter()
            .find(|(p, (b, _))| p.contains(&format!("/units/{id}/files/{segment}/")) && b.len() > 8192)
            .context("missing media chunk")?;
        (path.clone(), bytes.clone(), chunk.0.clone())
    };
    // Recover old revision while it is actually current, then test that a
    // stale discovery cannot mark that old local revision unchanged.
    let mut existing = Library::open(tmp.path().join("existing"))?;
    let report = litshop_sync_native::recover_independent_units(&client, &mut existing, &key, &old, false)?;
    assert_eq!(report.restored, vec![id.clone()]);
    source.set_title(&id, "newcurrentheadtoken")?;
    source.rename_collection(source.organization()?.revision, &collection, "Current hierarchy")?;
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    let new = client.list_remote_units(&key)?;
    assert!(new.errors.is_empty() && new.unpublished.is_empty());
    // Remove only the owned fixture catalog to prove unit-only recovery.
    server.state.lock().unwrap().files.retain(|p,_| !p.starts_with("/catalog/"));
    assert!(client.read_library_catalog(&key)?.is_none());
    let (new_head, put, deletes, remote) = {
        let s = server.state.lock().unwrap();
        (s.files[&head_path].clone(), s.put_body_bytes, s.delete_paths.len(), s.files.clone())
    };
    assert_ne!(old_head, new_head);
    let stale = litshop_sync_native::recover_independent_units(&client, &mut existing, &key, &old, false)?;
    assert!(stale.failures[&id].contains("reviewed remote head changed"));
    assert!(stale.unchanged.is_empty() && stale.restored.is_empty());
    assert!(stale.organization_issue.as_deref().unwrap_or("").contains("reviewed remote head changed"));
    assert_eq!(existing.load(&id)?.title, "oldreviewedheadtoken");
    let mut target = Library::open(tmp.path().join("target"))?;
    let stale = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &old, false)?;
    assert!(stale.failures.contains_key(&id));
    assert!(target.list()?.is_empty());
    // The fixture retains both authenticated revision payloads. Temporarily
    // expose the old HEAD, then install the genuine newer published HEAD
    // on the exact old media GET, between the precheck and local publication.
    {
        let mut s = server.state.lock().unwrap();
        s.files.insert(head_path.clone(), old_head);
        s.replace_head_on_get = Some((chunk_path, head_path.clone(), new_head));
    }
    let race = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &old, false)?;
    assert!(race.failures[&id].contains("reviewed remote head changed"));
    assert!(race.restored.is_empty() && target.list()?.is_empty());
    assert!(!target.root().join("units").join(&id).exists());
    {
        let s = server.state.lock().unwrap();
        assert!(s.replace_head_on_get.is_none());
        assert_eq!(s.files, remote);
        assert_eq!(s.put_body_bytes, put);
        assert_eq!(s.delete_paths.len(), deletes);
    }
    let retry = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &new, false)?;
    assert_eq!(retry.restored, vec![id.clone()]);
    assert!(retry.failures.is_empty() && retry.organization_restored && retry.index_verified);
    assert_eq!(target.load(&id)?, source.load(&id)?);
    assert_eq!(target.unit_pack_inventory(&id,true)?, source.unit_pack_inventory(&id,true)?);
    assert_eq!(target.organization_snapshot()?, source.organization_snapshot()?);
    assert_eq!(target.search("newcurrentheadtoken")?, source.search("newcurrentheadtoken")?);
    assert!(target.search("oldreviewedheadtoken")?.is_empty());
    let s = server.state.lock().unwrap();
    assert_eq!(s.files, remote);
    assert_eq!(s.put_body_bytes, put);
    assert_eq!(s.delete_paths.len(), deletes);
    Ok(())
}

/// A successful 207 row cannot override a denial for the same canonical
/// href. Only unaffected units may be followed during explicit partial recovery.
#[test]
fn native_independent_recovery_quarantines_contradictory_duplicate_discovery() -> Result<()> {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [82u8;32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let disputed = source.create("duplicatedisputetoken")?;
    let clear = source.create("duplicatecleartoken")?;
    source.create_collection(0, "Duplicate test hierarchy", None)?;
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    let full = client.list_remote_units(&key)?;
    assert!(full.errors.is_empty() && full.unpublished.is_empty());
    let get_count = |s: &fixture::State| s.gets.iter()
        .filter(|(p, _)| p.starts_with(&format!("/units/{disputed}/")))
        .map(|(_, n)| *n).sum::<usize>();
    let (gets, puts, deletes, remote) = {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|p,_| !p.starts_with("/catalog/"));
        s.discovery_duplicate_denial = Some(disputed.clone());
        (get_count(&s), s.put_body_bytes, s.delete_paths.len(), s.files.clone())
    };
    assert!(client.read_library_catalog(&key)?.is_none());
    let partial = client.list_remote_units(&key)?;
    assert_eq!(partial.units.iter().map(|m| m.unit_id.as_str()).collect::<Vec<_>>(), vec![clear.as_str()]);
    assert!(partial.errors.iter().any(|e| e.unit_id.as_deref()==Some(disputed.as_str()) && e.reason.contains("403")));
    assert_eq!(get_count(&server.state.lock().unwrap()), gets);
    let mut target = Library::open(tmp.path().join("target"))?;
    assert!(litshop_sync_native::recover_independent_units(&client, &mut target, &key, &partial, false).is_err());
    // Persisted/reconstructed plans cannot re-introduce a disputed unit
    // or duplicate an accepted unit, even with explicit partial enabled.
    let mut contradictory = partial.clone();
    contradictory.units.push(full.units.iter().find(|m|m.unit_id==disputed).unwrap().clone());
    assert!(litshop_sync_native::recover_independent_units(&client, &mut target, &key, &contradictory, true).is_err());
    let mut duplicate = partial.clone();
    duplicate.units.push(duplicate.units[0].clone());
    assert!(litshop_sync_native::recover_independent_units(&client, &mut target, &key, &duplicate, true).is_err());
    assert!(target.list()?.is_empty() && !target.root().join("sync-recovery-inbox").exists());
    let report = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &partial, true)?;
    assert_eq!(report.restored, vec![clear.clone()]);
    assert!(report.failures.is_empty() && report.unchanged.is_empty());
    assert!(target.search("duplicatedisputetoken")?.is_empty());
    {
        let mut s=server.state.lock().unwrap();
        assert_eq!(get_count(&s), gets);
        s.discovery_duplicate_denial=None;
    }
    let retry = client.list_remote_units(&key)?;
    assert!(retry.errors.is_empty());
    let report = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &retry, false)?;
    assert_eq!(report.restored, vec![disputed.clone()]);
    assert_eq!(report.unchanged, vec![clear.clone()]);
    assert!(report.failures.is_empty() && report.index_verified && report.organization_restored);
    for id in [&disputed,&clear] {
        assert_eq!(target.load(id)?, source.load(id)?);
        assert_eq!(target.unit_pack_inventory(id,true)?, source.unit_pack_inventory(id,true)?);
    }
    assert_eq!(target.search("duplicatedisputetoken")?, source.search("duplicatedisputetoken")?);
    assert_eq!(target.search("duplicatecleartoken")?, source.search("duplicatecleartoken")?);
    let s = server.state.lock().unwrap();
    assert_eq!(s.files, remote);
    assert_eq!(s.put_body_bytes, puts);
    assert_eq!(s.delete_paths.len(), deletes);
    Ok(())
}

#[test]
fn native_independent_recovery_reuses_exact_control_only() -> Result<()> {
    use std::fs;
    use sha2::{Digest, Sha256};
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [83u8; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let id = source.create("retrycontroltoken")?;
    source.create_collection(0, "Empty retained hierarchy", None)?;
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    let discovery = client.list_remote_units(&key)?;
    assert!(discovery.errors.is_empty() && discovery.unpublished.is_empty());
    let control = discovery.organization_control.as_ref().context("missing control")?;
    let (puts, deletes, remote) = {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|p,_| !p.starts_with("/catalog/"));
        (s.put_body_bytes, s.delete_paths.len(), s.files.clone())
    };
    let mut target = Library::open(tmp.path().join("target"))?;
    // Simulate process loss immediately after complete transport publication
    // into the stable inbox, before the invocation-specific review rename.
    let resume = target.root().join("sync-recovery-inbox/partial-unit-revisions");
    fs::create_dir_all(&resume)?;
    let pending = resume.join(hex::encode(Sha256::digest(serde_json::to_vec(control)?)));
    assert_eq!(client.download_unit_revision(&control.unit_id, &control.plan_id, &pending, &key)?, *control);
    let chunk = &control.files[0].chunks[0];
    let plan = chunk.segment_plan_id.as_deref().unwrap_or(&control.files[0].file_plan_id);
    let payload = {
        let s = server.state.lock().unwrap();
        let prefix = format!("/units/{}/files/{plan}/", control.unit_id);
        s.files.iter().find(|(p, (bytes, _))| p.starts_with(&prefix)
            && bytes.len() > chunk.length as usize).context("control payload missing")?.0.clone()
    };
    let received_count = server.state.lock().unwrap().gets[&payload];
    let first = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    assert!(first.organization_restored && first.index_verified);
    assert_eq!(server.state.lock().unwrap().gets[&payload], received_count,
        "completed exact staged control must be reused without re-download");
    assert!(!pending.exists());
    assert_eq!(first.restored, vec![id.clone()]);
    let original = fs::read(first.recovery_directory.join("organization-control/organization.control"))?;
    let retained = target.root().join("organization-control").join(format!("{}.pack", control.files[0].sha256));
    assert_eq!(fs::read(&retained)?, original);
    let retry = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    assert!(retry.organization_restored && retry.index_verified);
    assert!(retry.restored.is_empty() && retry.failures.is_empty());
    assert_eq!(retry.unchanged, vec![id.clone()]);
    assert_eq!(fs::read_dir(&retry.recovery_directory)?.count(), 0,
        "no duplicate unit or organization payload on exact repeated recovery");
    // Same size, changed byte: never accept filename/metadata as authority.
    let mut damaged = original.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&retained, &damaged)?;
    // Independent same-size damage to a completed private transport
    // candidate must preserve that evidence and download a fresh review copy.
    assert_eq!(client.download_unit_revision(&control.unit_id, &control.plan_id, &pending, &key)?, *control);
    fs::write(pending.join("organization.control"), &damaged)?;
    let before_damage_retry = server.state.lock().unwrap().gets[&payload];
    let failed = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    assert!(!failed.organization_restored && failed.organization_issue.is_some());
    assert_eq!(fs::read(&retained)?, damaged);
    assert_eq!(fs::read(pending.join("organization.control"))?, damaged);
    assert_eq!(server.state.lock().unwrap().gets[&payload], before_damage_retry,
        "a previously published exact control remains reusable even when deterministic staging is damaged");
    assert_eq!(fs::read(first.recovery_directory.join("organization-control/organization.control"))?, original);
    assert_eq!(fs::read_dir(&failed.recovery_directory)?.count(), 0);
    // Explicit synthetic repair; the next retry works without a staged copy.
    fs::write(&retained, &original)?;
    let repaired = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    assert!(repaired.organization_restored && repaired.index_verified);
    assert_eq!(fs::read_dir(&repaired.recovery_directory)?.count(), 0);
    assert_eq!(target.organization_snapshot()?, source.organization_snapshot()?);
    assert_eq!(target.unit_pack_inventory(&id,true)?, source.unit_pack_inventory(&id,true)?);
    assert_eq!(target.search("retrycontroltoken")?, source.search("retrycontroltoken")?);
    let s = server.state.lock().unwrap();
    assert_eq!(s.files, remote);
    assert_eq!(s.put_body_bytes, puts);
    assert_eq!(s.delete_paths.len(), deletes);
    Ok(())
}

/// A process interrupted after transport publication but before the review
/// move can resume from the completed private candidate. Same-length damage
/// must cause a fresh download without overwriting that evidence.
#[test]
fn independent_recovery_reuses_complete_staged_revision_or_preserves_damage() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::fs;
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [84; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let id = source.create("completedretrytoken")?;
    let original = vec![0x62; 8192];
    let file = tmp.path().join("media.bin");
    fs::write(&file, &original)?;
    source.add_attachment(&id, &file)?;
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    let discovery = client.list_remote_units(&key)?;
    assert!(discovery.errors.is_empty() && discovery.unpublished.is_empty());
    let manifest = discovery.units.iter().find(|m| m.unit_id == id).context("unit missing")?;
    let media = manifest.files.iter().find(|f| f.size == original.len() as u64).context("media missing")?;
    let plan = media.chunks[0].segment_plan_id.as_deref().unwrap_or(&media.file_plan_id);
    let (chunk, remote, puts, deletes) = {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|p, _| !p.starts_with("/catalog/"));
        let path = s.files.iter().find(|(p, (bytes, _))| {
            p.contains(&format!("/units/{id}/files/{plan}/"))
                && bytes.len() > original.len()
        }).context("wire media chunk missing")?.0.clone();
        (path, s.files.clone(), s.put_body_bytes, s.delete_paths.len())
    };
    assert!(client.read_library_catalog(&key)?.is_none());
    for (folder, corrupt) in [("exact", false), ("damaged", true)] {
        let mut target = Library::open(tmp.path().join(folder))?;
        let resume = target.root().join("sync-recovery-inbox/partial-unit-revisions");
        fs::create_dir_all(&resume)?;
        let pending = resume.join(hex::encode(Sha256::digest(serde_json::to_vec(manifest)?)));
        assert_eq!(client.download_unit_revision(&id, &manifest.plan_id, &pending, &key)?, *manifest);
        let media_path = pending.join(&media.relative_path);
        assert_eq!(fs::read(&media_path)?, original);
        if corrupt {
            let mut changed = original.clone();
            changed[0] ^= 1;
            fs::write(&media_path, changed)?;
        }
        let before = server.state.lock().unwrap().gets[&chunk];
        let report = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
        assert!(report.index_verified && report.failures.is_empty());
        assert_eq!(report.restored, vec![id.clone()]);
        assert_eq!(target.unit_pack_inventory(&id, true)?, source.unit_pack_inventory(&id, true)?);
        assert_eq!(target.search("completedretrytoken")?, source.search("completedretrytoken")?);
        let attachment = source.load(&id)?.attachments[0].clone();
        assert_eq!(fs::read(target.verified_attachment_path(&id, &attachment.id)?)?, original);
        let after = server.state.lock().unwrap().gets[&chunk];
        if corrupt {
            assert_eq!(after, before + 1);
            let mut changed = original.clone();
            changed[0] ^= 1;
            assert_eq!(fs::read(&media_path)?, changed);
        } else {
            assert_eq!(after, before);
            assert!(!pending.exists());
        }
    }
    let s = server.state.lock().unwrap();
    assert_eq!(s.files, remote);
    assert_eq!(s.put_body_bytes, puts);
    assert_eq!(s.delete_paths.len(), deletes);
    Ok(())
}

/// Organization metadata uses the same manifest-bound receive journal as an
/// ordinary unit. A long organization history can span several wire chunks;
/// an interrupted recovery must not restart its already verified prefix.
#[test]
fn independent_control_recovery_resumes_verified_prefix_across_reports() -> Result<()> {
    use litshop_core::{CollectionDefinition, SavedSearchDefinition, SearchQuery};
    use sha2::{Digest, Sha256};
    use std::fs;

    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [85u8; 32];
    // Keep this real multi-chunk loopback regression affordable while using
    // the supported wire minimum (the product default stays 64 MiB).
    let mut options = SyncOptions::new(key);
    options.chunk_size = litshop_sync::MIN_CHUNK_SIZE;
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let id = source.create("controlresumeindependenttoken")?;
    let before = source.organization_snapshot()?;
    let mut next = before.clone();
    next.collections = vec![CollectionDefinition {
        id: uuid::Uuid::from_u128(1).to_string(),
        parent_id: None,
        name: "Empty synthetic folder".into(),
        deleted: false,
    }];
    // Long but legal saved-search facets exercise a multi-chunk control pack
    // without the unrelated cost of tens of thousands of separate tree nodes.
    next.saved_searches = (0..140u128).map(|n| SavedSearchDefinition {
        id: uuid::Uuid::from_u128(n + 2).to_string(),
        name: format!("Synthetic saved search {n:03}"),
        query: SearchQuery {
            tags: (0..64).map(|m| format!("fixture-{n:03}-{m:02}-{}", "x".repeat(1000))).collect(),
            ..Default::default()
        },
        deleted: false,
    }).collect();
    source.apply_organization_snapshot(&before, &next)?;
    eprintln!("Fixture organization applied: {} saved searches", next.saved_searches.len());
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    eprintln!("Fixture control and unit published");
    let discovery = client.list_remote_units(&key)?;
    assert!(discovery.errors.is_empty() && discovery.unpublished.is_empty());
    let control = discovery.organization_control.as_ref().context("missing control")?;
    let file = &control.files[0];
    assert_eq!(file.relative_path, "organization.control");
    assert_eq!(file.chunks.len(), 2);
    assert_eq!(file.chunks[0].length, litshop_sync::MIN_CHUNK_SIZE as u64);
    let (first, second, remote, puts, deletes) = {
        let mut s = server.state.lock().unwrap();
        // This disposable fixture has no catalog, so the control unit itself
        // must retain all empty collection definitions.
        s.files.retain(|p, _| !p.starts_with("/catalog/"));
        let find = |chunk: &litshop_sync::DirectoryChunk| -> Result<String> {
            let plan = chunk.segment_plan_id.as_deref().unwrap_or(&file.file_plan_id);
            let prefix = format!("/units/{}/files/{plan}/", control.unit_id);
            let matches: Vec<_> = s.files.iter().filter(|(path, (bytes, _))| {
                path.starts_with(&prefix)
                    && bytes.len() > chunk.length as usize
                    && bytes.len() < chunk.length as usize + 1024
            }).map(|(path, _)| path.clone()).collect();
            assert_eq!(matches.len(), 1, "ambiguous control payload path");
            Ok(matches.into_iter().next().unwrap())
        };
        (find(&file.chunks[0])?, find(&file.chunks[1])?, s.files.clone(), s.put_body_bytes, s.delete_paths.len())
    };
    assert!(client.read_library_catalog(&key)?.is_none());
    let mut target = Library::open(tmp.path().join("target"))?;
    let first_before = server.state.lock().unwrap().gets.get(&first).copied().unwrap_or(0);
    {
        // Change one encrypted payload byte without changing size or ETag:
        // this is a remote integrity fault, not a listing failure.
        let mut s = server.state.lock().unwrap();
        *s.files.get_mut(&second).unwrap().0.last_mut().unwrap() ^= 1;
    }
    let failed = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    eprintln!("Corrupt control second chunk denied");
    assert!(!failed.organization_restored && failed.organization_issue.is_some());
    assert!(target.organization_snapshot()?.collections.is_empty());
    assert_eq!(failed.restored, vec![id.clone()]);
    assert!(!failed.recovery_directory.join("organization-control").exists());
    let resume = target.root().join("sync-recovery-inbox/partial-unit-revisions");
    assert!(resume.is_dir());
    let first_after_fault = server.state.lock().unwrap().gets[&first];
    assert_eq!(first_after_fault, first_before + 1);
    {
        let mut s = server.state.lock().unwrap();
        *s.files.get_mut(&second).unwrap().0.last_mut().unwrap() ^= 1;
        assert_eq!(s.files, remote);
    }
    let retry = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    assert!(retry.organization_restored && retry.index_verified);
    assert!(retry.failures.is_empty());
    assert_eq!(retry.unchanged, vec![id.clone()]);
    assert_ne!(failed.recovery_directory, retry.recovery_directory);
    assert_eq!(server.state.lock().unwrap().gets[&first], first_after_fault,
        "verified 8 MiB organization prefix must not be fetched again");
    let recovered = retry.recovery_directory.join("organization-control/organization.control");
    assert_eq!(hex::encode(Sha256::digest(fs::read(&recovered)?)), file.sha256);
    assert_eq!(target.organization_snapshot()?, source.organization_snapshot()?);
    assert_eq!(target.unit_pack_inventory(&id,true)?, source.unit_pack_inventory(&id,true)?);
    assert_eq!(target.search("controlresumeindependenttoken")?, source.search("controlresumeindependenttoken")?);
    let s = server.state.lock().unwrap();
    assert_eq!(s.files, remote);
    assert_eq!(s.put_body_bytes, puts);
    assert_eq!(s.delete_paths.len(), deletes);
    eprintln!("Loopback HTTP organization control: {} bytes in {} chunks; one corrupt second chunk rejected and verified 8MiB prefix reused without GET; {} saved searches and empty collection, native index exact, zero remote writes/reclaims", file.size, file.chunks.len(), next.saved_searches.len());
    Ok(())
}

/// Independent receive is an authority-only recovery path, not a new device
/// baseline. Neither a missing identity beside retained transactions nor a
/// malformed identity should block recovery of otherwise authenticated
/// independent units. A fresh restore must not create a new sync identity.
#[test]
fn independent_recovery_ignores_and_preserves_device_sync_state() -> Result<()> {
    use std::fs;
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [86u8; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let a = source.create("identitylossrecoverytoken")?;
    let b = source.create("otherindependentunit")?;
    source.add_note(&b, "separateunitnotetoken")?;
    let attachment = tmp.path().join("original.bin");
    let body = b"original fixture attachment; identity independent";
    fs::write(&attachment, body)?;
    source.add_attachment(&a, &attachment)?;
    let _empty = source.create_collection(0, "Independent empty collection", None)?;
    let approved = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &approved, &[])?;
    let (remote_files, writes, deletes) = {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|p, _| !p.starts_with("/catalog/"));
        (s.files.clone(), s.put_body_bytes, s.delete_paths.len())
    };
    assert!(client.read_library_catalog(&key)?.is_none());
    let discovery = client.list_remote_units(&key)?;
    assert!(discovery.errors.is_empty() && discovery.unpublished.is_empty());
    assert_eq!(discovery.units.len(), 2);

    for (name, bad_identity) in [
        ("fresh", None),
        ("identity-lost", Some(false)),
        ("identity-corrupt", Some(true)),
    ] {
        let mut target = Library::open(tmp.path().join(name))?;
        let device = target.root().join("device-sync");
        assert!(!device.exists());
        let retained = b"preserve interrupted transaction evidence verbatim";
        let invalid = b"{malformed existing identity";
        if let Some(corrupt) = bad_identity {
            fs::create_dir(&device)?;
            fs::create_dir(device.join("pending"))?;
            fs::write(device.join("pending/transaction.enc"), retained)?;
            if corrupt {
                fs::write(device.join("identity.json"), invalid)?;
            }
            // Normal coordinator still fails closed. The recovery-only
            // adapter does not create or reset a device implicitly.
            assert!(NativeSyncLibrary::new(&mut target).is_err());
        }
        let assert_state = || -> Result<()> {
            match bad_identity {
                None => assert!(!device.exists(), "receive created unrelated device state"),
                Some(corrupt) => {
                    let names = fs::read_dir(&device)?
                        .map(|r| Ok(r?.file_name()))
                        .collect::<std::io::Result<std::collections::BTreeSet<_>>>()?;
                    let mut expected = std::collections::BTreeSet::<std::ffi::OsString>::from(["pending".into()]);
                    if corrupt {
                        expected.insert("identity.json".into());
                        assert_eq!(fs::read(device.join("identity.json"))?, invalid);
                    } else {
                        assert!(!device.join("identity.json").exists());
                    }
                    assert_eq!(names, expected);
                    assert_eq!(fs::read_dir(device.join("pending"))?.count(), 1);
                    assert_eq!(fs::read(device.join("pending/transaction.enc"))?, retained);
                }
            }
            Ok(())
        };
        let report = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(report.index_verified && report.organization_restored);
        assert!(!report.atomic_library_snapshot);
        assert_eq!(report.restored.len(), 2);
        assert_eq!(target.unit_pack_inventory(&a, true)?, source.unit_pack_inventory(&a, true)?);
        assert_eq!(target.unit_pack_inventory(&b, true)?, source.unit_pack_inventory(&b, true)?);
        assert_eq!(target.organization_snapshot()?, source.organization_snapshot()?);
        assert_eq!(target.search("identitylossrecoverytoken")?, source.search("identitylossrecoverytoken")?);
        assert_eq!(target.search("separateunitnotetoken")?, source.search("separateunitnotetoken")?);
        let original = source.load(&a)?.attachments[0].clone();
        assert_eq!(fs::read(target.verified_attachment_path(&a, &original.id)?)?, body);
        assert_state()?;

        // Reopen from physical authority before retry. Already installed
        // authorities are verified and marked unchanged without changing or
        // relying on device state.
        drop(target);
        let mut target = Library::open(tmp.path().join(name))?;
        let retry = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
        assert!(retry.failures.is_empty() && retry.index_verified && retry.organization_restored);
        assert!(retry.restored.is_empty());
        assert_eq!(retry.unchanged.len(), 2);
        if bad_identity.is_some() {
            assert!(NativeSyncLibrary::new(&mut target).is_err());
        }
        assert_state()?;
    }
    let s = server.state.lock().unwrap();
    assert_eq!(s.files, remote_files);
    assert_eq!(s.put_body_bytes, writes);
    assert_eq!(s.delete_paths.len(), deletes);
    Ok(())
}

/// A transfer can complete before the final remote HEAD verification fails.
/// Keep the closed manifest-bound stage so a retry does not redownload it.
#[test]
fn independent_recovery_completed_transfer_survives_head_read_failure() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::fs;
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [87; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let id = source.create("completeheadreadretrytoken")?;
    let media_bytes = vec![0x71; 8192];
    let path = tmp.path().join("media.bin");
    fs::write(&path, &media_bytes)?;
    source.add_attachment(&id, &path)?;
    source.add_note(&id, "verified note after transient head error")?;
    source.create_collection(0, "Empty recovered collection", None)?;
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    let discovery = client.list_remote_units(&key)?;
    assert!(discovery.errors.is_empty() && discovery.unpublished.is_empty());
    let manifest = discovery.units.iter().find(|m| m.unit_id == id).context("unit missing")?;
    let media = manifest.files.iter().find(|f| f.size == media_bytes.len() as u64).context("media missing")?;
    let plan = media.chunks[0].segment_plan_id.as_deref().unwrap_or(&media.file_plan_id);
    let (head_path, head, wire_path, remote, put, deletes) = {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|p, _| !p.starts_with("/catalog/"));
        let (head_path, head) = s.files.iter().find(|(p, _)| p.contains(&format!("/units/{id}/")) && p.ends_with("/DIRHEAD.enc")).context("head missing")?;
        let wire = s.files.iter().find(|(p, (b, _))| p.contains(&format!("/units/{id}/files/{plan}/")) && b.len() > media_bytes.len()).context("media wire missing")?.0.clone();
        (head_path.clone(), head.clone(), wire, s.files.clone(), s.put_body_bytes, s.delete_paths.len())
    };
    assert!(client.read_library_catalog(&key)?.is_none());
    let target_root = tmp.path().join("target");
    let mut target = Library::open(&target_root)?;
    // Device state may also have been damaged. Recovery should not reset it.
    let device = target_root.join("device-sync");
    fs::create_dir_all(&device)?;
    let identity = device.join("identity.json");
    fs::write(&identity, b"invalid retained identity")?;
    let mut bad_head = head.clone();
    *bad_head.0.last_mut().unwrap() ^= 1;
    {
        let mut s = server.state.lock().unwrap();
        s.replace_head_on_get = Some((wire_path.clone(), head_path.clone(), bad_head));
    }
    let incomplete = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    assert!(incomplete.organization_restored);
    assert!(incomplete.failures[&id].contains("completed recovery candidate retained pending current-head verification"));
    assert!(incomplete.restored.is_empty() && target.list()?.is_empty());
    let pending = target_root.join("sync-recovery-inbox/partial-unit-revisions")
        .join(hex::encode(Sha256::digest(serde_json::to_vec(manifest)?)));
    assert_eq!(fs::read(pending.join(&media.relative_path))?, media_bytes);
    let inventory = litshop_core::inspect_unit_pack_directory(&pending)?;
    assert_eq!(inventory.id, id);
    let counts = {
        let mut s = server.state.lock().unwrap();
        assert!(s.replace_head_on_get.is_none());
        s.files.insert(head_path, head);
        assert_eq!(s.files, remote);
        s.gets.clone()
    };
    drop(target);
    let mut target = Library::open(&target_root)?;
    let review = client.list_remote_units(&key)?;
    assert_eq!(review.units, discovery.units);
    let complete = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &review, false)?;
    assert!(complete.index_verified && complete.organization_restored && complete.failures.is_empty());
    assert_eq!(complete.restored, vec![id.clone()]);
    assert!(!pending.exists());
    assert_eq!(target.unit_pack_inventory(&id, true)?, source.unit_pack_inventory(&id, true)?);
    assert_eq!(target.organization_snapshot()?, source.organization_snapshot()?);
    assert_eq!(target.search("completeheadreadretrytoken")?, source.search("completeheadreadretrytoken")?);
    assert_eq!(fs::read(&identity)?, b"invalid retained identity");
    let s = server.state.lock().unwrap();
    assert_eq!(s.gets[&wire_path], counts[&wire_path], "same completed revision must not re-GET its media");
    let payload_prefix = format!("/units/{id}/files/");
    for wire in remote.keys().filter(|path| path.starts_with(&payload_prefix)) {
        assert_eq!(s.gets.get(wire), counts.get(wire), "same completed revision must not re-GET any payload: {wire}");
    }
    assert_eq!(s.files, remote);
    assert_eq!(s.put_body_bytes, put);
    assert_eq!(s.delete_paths.len(), deletes);
    Ok(())
}

/// Receive preflight sees no local authority; a synthetic local blocker
/// appears during the actual HTTP payload GET. HEAD remains authentic and
/// the complete review candidate is published, but Core installation fails.
/// Reopening the library and removing only the synthetic blocker reproduces
/// the post-publication/pre-adoption restart boundary without another GET.
#[test]
fn independent_recovery_reuses_published_review_after_adoption_failure() -> Result<()> {
    use std::fs;
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let tmp = tempfile::tempdir()?;
    let key = [89; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None)?;
    let mut source = Library::open(tmp.path().join("source"))?;
    let id = source.create("publishedreviewrecoverytoken")?;
    let bytes = vec![0x73; 8192];
    let path = tmp.path().join("media.bin");
    fs::write(&path, &bytes)?;
    source.add_attachment(&id, &path)?;
    source.create_collection(0, "Empty collection", None)?;
    let p = preview(&client, &mut source, &key)?;
    execute(&client, &mut source, &options, &p, &[])?;
    let discovery = client.list_remote_units(&key)?;
    let manifest = discovery.units.iter().find(|m| m.unit_id == id).context("unit missing")?;
    let media = manifest.files.iter().find(|f| f.size == bytes.len() as u64).context("media missing")?;
    let plan = media.chunks[0].segment_plan_id.as_deref().unwrap_or(&media.file_plan_id);
    for damaged in [false, true] {
    let root = tmp.path().join(if damaged { "target-damaged" } else { "target-exact" });
    let mut target = Library::open(&root)?;
    let blocker = root.join("units").join(&id);
    let (media_wire, remote, writes, deletes) = {
        let mut s = server.state.lock().unwrap();
        s.files.retain(|p, _| !p.starts_with("/catalog/"));
        let wire = s.files.iter().find(|(p, (b, _))| p.contains(&format!("/units/{id}/files/{plan}/")) && b.len() > bytes.len()).context("wire missing")?.0.clone();
        s.block_local_recovery_on_get = Some((wire.clone(), blocker.clone()));
        (wire, s.files.clone(), s.put_body_bytes, s.delete_paths.len())
    };
    let failed = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &discovery, false)?;
    assert!(failed.organization_restored);
    assert!(failed.failures.contains_key(&id) && failed.restored.is_empty());
    let ready = failed.recovery_directory.join(format!("{}-{}", id, manifest.plan_id));
    assert_eq!(fs::read(ready.join(&media.relative_path))?, bytes);
    let retained = litshop_core::inspect_unit_pack_directory(&ready)?;
    assert_eq!(retained.id, id);
    assert!(blocker.is_dir());
    // A locator and filename alone are never proof: a modified published
    // candidate must be preserved, rejected, and redownloaded.
    let mut corrupted = bytes.clone();
    corrupted[0] ^= 1;
    if damaged { fs::write(ready.join(&media.relative_path), &corrupted)?; }
    // The fixture created an empty blocker, not user authority.
    fs::remove_dir(&blocker)?;
    let counts = server.state.lock().unwrap().gets.clone();
    drop(target);
    let mut target = Library::open(&root)?;
    let review = client.list_remote_units(&key)?;
    let restored = litshop_sync_native::recover_independent_units(&client, &mut target, &key, &review, false)?;
    assert!(restored.index_verified && restored.organization_restored && restored.failures.is_empty());
    assert_eq!(restored.restored, vec![id.clone()]);
    assert_eq!(target.unit_pack_inventory(&id, true)?, source.unit_pack_inventory(&id, true)?);
    assert_eq!(target.search("publishedreviewrecoverytoken")?, source.search("publishedreviewrecoverytoken")?);
    if damaged {
        assert_eq!(fs::read(ready.join(&media.relative_path))?, corrupted);
        assert!(litshop_core::inspect_unit_pack_directory(&ready).is_err());
    } else {
        assert_eq!(litshop_core::inspect_unit_pack_directory(&ready)?.files, retained.files);
    }
    let s = server.state.lock().unwrap();
    assert!(s.block_local_recovery_on_get.is_none());
    if damaged {
        assert_eq!(s.gets[&media_wire], counts[&media_wire] + 1);
    } else {
        for wire in remote.keys().filter(|path| path.starts_with(&format!("/units/{id}/files/"))) {
            assert_eq!(s.gets.get(wire), counts.get(wire), "published candidate retry must not fetch {wire}");
        }
    }
    assert_eq!(s.files, remote);
    assert_eq!(s.put_body_bytes, writes);
    assert_eq!(s.delete_paths.len(), deletes);
    }
    Ok(())
}

/// The remote unit alone authenticates an existing complete local unit even
/// if the disposable SQLite witness was accidentally damaged. The independent
/// receiver repairs only the verified projection, not native unit bytes, and
/// preserves the ordinary read/sync immutable-history guard until review.
#[test]
fn native_recovery_repairs_damaged_projection_for_exact_existing_units_only() -> Result<()> {
    let server = Server::start();
    {
        let mut s=server.state.lock().unwrap();
        s.fail_second=false;
        s.clean_listing=true;
    }
    let tmp=tempfile::tempdir()?;
    let key=[91u8;32];
    let client=DavClient::new(&server.addr,None,None)?;
    let options=SyncOptions::new(key);
    let mut source=Library::open(tmp.path().join("source"))?;
    let a=source.create("verifiedexistingalpha")?;
    source.add_note(&a,"rebuildauthenticatednote")?;
    let b=source.create("verifiedexistingdeleted")?;
    source.delete(&b)?;
    let c=source.create("conflictinglocaloriginal")?;
    source.create_collection(0,"Empty retained recovery collection",None)?;
    let preview=preview(&client,&mut source,&key)?;
    execute(&client,&mut source,&options,&preview,&[])?;
    let mut target=Library::open(tmp.path().join("target"))?;
    let discovery=client.list_remote_units(&key)?;
    assert!(discovery.errors.is_empty());
    let first=litshop_sync_native::recover_independent_units(&client,&mut target,&key,&discovery,false)?;
    assert!(first.organization_restored&&first.index_verified&&first.failures.is_empty());
    // Capture exact physical source packs; no authority is modified by
    // deliberate SQLite projection corruption in this disposable fixture.
    let before_a=target.unit_pack_inventory(&a,true)?;
    let before_b=target.unit_pack_inventory(&b,true)?;
    // Real divergent local branch, retained throughout recovery.
    target.set_title(&c,"locallydivergentretained")?;
    let before_c=target.unit_pack_inventory(&c,true)?;
    {
        let db=rusqlite::Connection::open(target.root().join("library.sqlite"))?;
        assert_eq!(db.execute("UPDATE unit_projection SET manifest_sha256=?1 WHERE id=?2",rusqlite::params!["0".repeat(64),&a])?,1);
        assert_eq!(db.execute("UPDATE unit_projection SET revision=9999 WHERE id=?1",rusqlite::params![&b])?,1);
    }
    // Ordinary read remains guarded; independent authenticated recovery is
    // what allows repairing this particular stale witness.
    assert!(target.load(&a).is_err());
    assert!(target.load(&b).is_err());
    // An incomplete/incorrect reviewed inventory cannot clear the witness.
    let mut wrong=before_a.files.clone();
    wrong.first_mut().context("fixture inventory empty")?.sha256="f".repeat(64);
    assert!(target.reconcile_verified_unit_projection(&a,&wrong,false).is_err());
    assert!(target.reconcile_verified_unit_projection(&a,&before_a.files,true).is_err());
    assert!(target.load(&a).is_err());
    let (puts,deletes,remote)={
        let mut s=server.state.lock().unwrap();
        // Delete only the synthetic catalog to prove no reliance on it.
        s.files.retain(|path,_|!path.starts_with("/catalog/"));
        (s.put_body_bytes,s.delete_paths.len(),s.files.clone())
    };
    let report=litshop_sync_native::recover_independent_units(&client,&mut target,&key,&discovery,false)?;
    assert!(report.unchanged.contains(&a)&&report.unchanged.contains(&b),"exact native authority must be accepted: {:?}",report.failures);
    assert_eq!(report.failures.len(),1);
    assert!(report.failures.contains_key(&c));
    assert!(report.restored.is_empty()&&report.organization_restored&&report.index_verified,"{:?}",report.index_warnings);
    assert_eq!(before_a,target.unit_pack_inventory(&a,true)?);
    assert_eq!(before_b,target.unit_pack_inventory(&b,true)?);
    assert_eq!(before_c,target.unit_pack_inventory(&c,true)?);
    assert_eq!(target.load(&a)?.title,"verifiedexistingalpha");
    assert!(target.load(&b)?.deleted);
    assert_eq!(target.load(&c)?.title,"locallydivergentretained");
    assert!(target.search("rebuildauthenticatednote")?.iter().any(|item|item.id==a));
    assert!(target.search("verifiedexistingdeleted")?.iter().all(|item|item.id!=b));
    {
        let s=server.state.lock().unwrap();
        assert_eq!(puts,s.put_body_bytes);
        assert_eq!(deletes,s.delete_paths.len());
        assert_eq!(remote,s.files);
    }
    Ok(())
}

#[test]
fn independent_receive_pause_preserves_complete_units_and_never_visits_remaining_remote_heads()->Result<()>{
    use litshop_sync_native::{recover_independent_units_with_progress as recover,IndependentRecoveryProgress as Stage};
    let server=Server::start();
    {
        let mut s=server.state.lock().unwrap();
        s.fail_second=false;
        s.clean_listing=true;
    }
    let tmp=tempfile::tempdir()?;
    let key=[97u8;32];
    let options=SyncOptions::new(key);
    let client=DavClient::new(&server.addr,None,None)?;
    let mut source=Library::open(tmp.path().join("source"))?;
    let first=source.create("pause fixture one")?;
    let second=source.create("pause fixture two")?;
    let third=source.create("pause fixture retained tombstone")?;
    let data=tmp.path().join("source.txt");
    std::fs::write(&data,b"verified independent fixture attachment")?;
    for id in [&first,&second,&third]{
        source.add_attachment(id,&data)?;
        source.add_note(id,"retained source note")?;
    }
    source.delete(&third)?;
    source.create_collection(0,"Retained empty collection",None)?;
    let plan=preview(&client,&mut source,&key)?;
    execute(&client,&mut source,&options,&plan,&[])?;
    {
        // Synthetic fixture only: emulate a missing Catalog so independent
        // receive has to prove every exact unit/control itself.
        server.state.lock().unwrap().files.retain(|p,_|!p.starts_with("/catalog/"));
    }
    let discovery=client.list_remote_units(&key)?;
    assert_eq!(discovery.units.len(),3);
    assert!(discovery.organization_control.is_some());
    assert!(discovery.errors.is_empty()&&discovery.unpublished.is_empty());
    let ids=discovery.units.iter().map(|m|m.unit_id.clone()).collect::<Vec<_>>();
    let count_gets=|s:&fixture::State,id:&str|{
        s.gets.iter().filter(|(path,_)|path.starts_with(&format!("/units/{id}/"))).map(|(_,n)|*n).sum::<usize>()
    };
    let (remote,writes,deletes,before,org_before)={
        let s=server.state.lock().unwrap();
        (s.files.clone(),s.put_body_bytes,s.delete_paths.len(),
            ids.iter().map(|id|count_gets(&s,id)).collect::<Vec<_>>(),
            count_gets(&s,litshop_sync::ORGANIZATION_CONTROL_UNIT_ID))
    };
    // Cancel before the first organization/control action: no remote fetch
    // or local authority mutation, and no invented verified index.
    let mut untouched=Library::open(tmp.path().join("untouched"))?;
    let cancelled=recover(&client,&mut untouched,&key,&discovery,false,|_|false)?;
    assert!(cancelled.cancelled&&cancelled.restored.is_empty()&&cancelled.unchanged.is_empty());
    assert_eq!(cancelled.unprocessed,ids);
    assert!(!cancelled.organization_restored&&!cancelled.index_verified);
    assert!(untouched.list()?.is_empty());
    {
        let s=server.state.lock().unwrap();
        assert_eq!(ids.iter().map(|id|count_gets(&s,id)).collect::<Vec<_>>(),before);
        assert_eq!(count_gets(&s,litshop_sync::ORGANIZATION_CONTROL_UNIT_ID),org_before);
    }
    // Continue through one whole authenticated unit and stop before the
    // next. A preexisting, unrelated local unit must survive untouched.
    let target_root=tmp.path().join("target");
    let mut target=Library::open(&target_root)?;
    let local=target.create("unrelated local material")?;
    let local_manifest=target.load(&local)?;
    let mut observed=Vec::new();
    let paused=recover(&client,&mut target,&key,&discovery,false,|stage|{
        let stop=matches!(&stage,Stage::Unit{completed:1,..});
        observed.push(stage);
        !stop
    })?;
    assert_eq!(observed,vec![
        Stage::Organization{total:3},
        Stage::Unit{id:ids[0].clone(),completed:0,total:3},
        Stage::Unit{id:ids[1].clone(),completed:1,total:3},
        Stage::Reconcile{completed:1,total:3},
        Stage::Finished{completed:1,total:3},
    ]);
    assert!(paused.cancelled&&paused.organization_restored&&paused.index_verified);
    assert!(paused.failures.is_empty()&&paused.unpublished.is_empty());
    assert_eq!(paused.restored,vec![ids[0].clone()]);
    assert_eq!(paused.unprocessed,ids[1..]);
    assert_eq!(target.load(&ids[0])?,source.load(&ids[0])?);
    let inventory=target.unit_pack_inventory(&ids[0],true)?;
    assert_eq!(inventory,source.unit_pack_inventory(&ids[0],true)?);
    assert_eq!(target.load(&local)?,local_manifest);
    assert!(target.load(&ids[1]).is_err()&&target.load(&ids[2]).is_err());
    {
        let s=server.state.lock().unwrap();
        assert_eq!(count_gets(&s,&ids[1]),before[1]);
        assert_eq!(count_gets(&s,&ids[2]),before[2]);
        assert_eq!(s.files,remote);
        assert_eq!(s.put_body_bytes,writes);
        assert_eq!(s.delete_paths.len(),deletes);
    }
    // Observe actual receipt payload GETs, not just the report classification:
    // the first committed unit's attachment is never fetched again on retry.
    let media=discovery.units[0].files.iter().find(|f|f.relative_path.starts_with("attachments/"))
        .context("missing first unit's synthetic attachment transport")?;
    let segment=media.chunks.first().context("missing synthetic media chunk")?;
    let plan=segment.segment_plan_id.as_deref().unwrap_or(&media.file_plan_id);
    let media_prefix=format!("/units/{}/files/{plan}/",ids[0]);
    let media_get_count=|s:&fixture::State|s.gets.iter().filter(|(path,_)|path.starts_with(&media_prefix)).map(|(_,n)|*n).sum::<usize>();
    let before_retry=media_get_count(&server.state.lock().unwrap());
    assert!(before_retry>0,"fixture must have actually fetched the initial attachment payload");
    // Close/reopen and re-read the authenticated heads. The earlier commit
    // remains exact; retry recognizes it as unchanged and restores only the
    // unstarted units, including a tombstone's retained history.
    drop(target);
    let mut target=Library::open(&target_root)?;
    assert_eq!(target.unit_pack_inventory(&ids[0],true)?,inventory);
    let retry=client.list_remote_units(&key)?;
    let complete=litshop_sync_native::recover_independent_units(&client,&mut target,&key,&retry,false)?;
    assert!(!complete.cancelled&&complete.unprocessed.is_empty());
    assert_eq!(complete.unchanged,vec![ids[0].clone()]);
    assert_eq!(complete.restored,ids[1..]);
    assert!(complete.index_verified&&complete.organization_restored&&complete.failures.is_empty());
    for id in &ids{
        assert_eq!(target.load(id)?,source.load(id)?);
        assert_eq!(target.unit_pack_inventory(id,true)?,source.unit_pack_inventory(id,true)?);
    }
    assert_eq!(target.load(&local)?,local_manifest);
    assert!(target.load(&third)?.deleted);
    target.verify_index()?;
    assert_eq!(target.search("pause fixture")?,source.search("pause fixture")?);
    assert_eq!(target.search("retained source note")?,source.search("retained source note")?);
    let s=server.state.lock().unwrap();
    assert_eq!(media_get_count(&s),before_retry);
    assert_eq!(s.files,remote);
    assert_eq!(s.put_body_bytes,writes);
    assert_eq!(s.delete_paths.len(),deletes);
    Ok(())
}

#[test]
fn native_adaptive_chunk_ceiling_resumes_and_reuses_across_files_and_units()->Result<()>{
    use litshop_sync::{DEFAULT_CHUNK_SIZE,MIN_CHUNK_SIZE};
    let server=Server::start();
    {let mut s=server.state.lock().unwrap();s.fail_second=false;s.clean_listing=true;s.max_put_bytes=MIN_CHUNK_SIZE+40;}
    let temp=tempfile::tempdir()?;let key=[113u8;32];let options=SyncOptions::new(key);
    assert_eq!(options.chunk_size,DEFAULT_CHUNK_SIZE);assert_eq!(DEFAULT_CHUNK_SIZE,64*1024*1024);assert!(DEFAULT_CHUNK_SIZE+40<100_000_000);
    let source_root=temp.path().join("source");let mut source=Library::open(&source_root)?;
    let mut ids=vec![source.create("adaptive source one")?,source.create("adaptive source two")?];ids.sort();
    for id in &ids{source.add_note(id,"prior retained note")?;}
    let client=DavClient::new(&server.addr,None,None)?;
    let baseline=preview(&client,&mut source,&key)?;
    execute(&client,&mut source,&options,&baseline,&[])?;
    let old=client.read_library_catalog(&key)?.context("old complete catalog")?;
    assert_eq!(client.directory_chunk_adaptation().observed_http_413,0);
    let prior_heads=ids.iter().map(|id|client.read_remote_unit_manifest(id,&key).map(|m|m.unwrap())).collect::<Result<Vec<_>>>()?;
    let old_objects={let s=server.state.lock().unwrap();s.files.iter().filter(|(p,_)|p.contains("/revisions/")||p.contains("/files/")||p.contains("/catalog/commits/")).map(|(p,v)|(p.clone(),v.clone())).collect::<BTreeMap<_,_>>()};
    // Every new attachment exceeds the server body cap but is small enough
    // that the exact failed first chunk repeats until the 8 MiB plan.
    for (n,id) in [(0,&ids[0]),(1,&ids[0]),(2,&ids[1])]{
        let payload=temp.path().join(format!("payload-{n}.bin"));
        let bytes=vec![0x61+n as u8;MIN_CHUNK_SIZE+1];std::fs::write(&payload,&bytes)?;source.add_attachment(id,&payload)?;
    }
    let chosen=preview(&client,&mut source,&key)?;
    {server.state.lock().unwrap().fail_second=true;}
    let mut adapter=NativeSyncLibrary::new(&mut source)?;let state=adapter.state_dir();
    let error=client.execute_library_sync(&state,&options,&mut adapter,&chosen,&[],None).expect_err("interruption after adaptive first chunk");
    assert!(format!("{error:#}").contains("500"));
    drop(adapter);
    let learned=client.directory_chunk_adaptation();
    assert_eq!(learned.learned_chunk_ceiling,Some(MIN_CHUNK_SIZE));assert_eq!(learned.reductions,3);assert_eq!(learned.observed_http_413,3);assert!(!learned.minimum_rejected);
    assert_eq!(client.read_library_catalog(&key)?,Some(old.clone()));
    for (id,prior) in ids.iter().zip(&prior_heads){assert_eq!(client.read_remote_unit_manifest(id,&key)?,Some(prior.clone()));}
    let (first_part,part_bytes,part_puts,rejected,commit_count,delete_count)={
        let s=server.state.lock().unwrap();assert_eq!(s.rejected,3);assert_eq!(s.delete_paths.len(),1);assert!(s.delete_paths.iter().all(|p|p.starts_with("/lit-sync-capability-probes/")),"baseline and interrupted upload never delete user data");
        let (p,v)=s.files.iter().find(|(p,(v,_))|p.starts_with(&format!("/units/{}/files/",ids[0]))&&p.ends_with("000000000000.part.enc")&&v.len()==MIN_CHUNK_SIZE+40).context("first staged adaptive chunk")?;
        assert_eq!(s.puts[p],1);(p.clone(),v.clone(),s.puts[p],s.rejected,s.successful_conditional_commits,s.delete_paths.len())
    };
    drop(source);drop(client);
    // Reopen under the user's unchanged default64 setting. The exact journal
    // first chunk stays in the same immutable namespace; subsequent fresh
    // plans (including second unit) use the learned ceiling from this session.
    let mut source=Library::open(&source_root)?;let client=DavClient::new(&server.addr,None,None)?;
    assert_eq!(client.directory_chunk_adaptation(),Default::default());
    {server.state.lock().unwrap().fail_second=false;}
    let mut adapter=NativeSyncLibrary::new(&mut source)?;let state=adapter.state_dir();
    let progress_log=std::cell::RefCell::new(Vec::new());let progress=|p:&litshop_sync::SyncProgress|progress_log.borrow_mut().push(p.clone());
    let control=litshop_sync::SyncControl{cancel:None,progress:Some(&progress)};
    let outcome=client.resume_library_sync(&state,&options,&mut adapter,Some(&control))?;
    assert!(progress_log.borrow().iter().any(|p|p.phase==litshop_sync::SyncPhase::PublishingCatalog&&p.chunk_adaptation.learned_chunk_ceiling==Some(MIN_CHUNK_SIZE)));
    assert!(outcome.baseline_updated);assert_eq!(outcome.pushed.len(),2);assert_eq!(outcome.chunk_adaptation.learned_chunk_ceiling,Some(MIN_CHUNK_SIZE));
    assert!(outcome.chunk_adaptation.retained_journal_ceiling);assert_eq!(outcome.chunk_adaptation.observed_http_413,0);assert_eq!(outcome.chunk_adaptation.reductions,0);
    drop(adapter);
    let latest=client.read_library_catalog(&key)?.context("new complete catalog")?;
    assert_ne!(latest.catalog_id,old.catalog_id);assert_eq!(latest.parent_catalog_id.as_deref(),Some(old.catalog_id.as_str()));
    assert_eq!(client.read_library_catalog_revision(&old.catalog_id,&key)?,old.clone());
    for (i,id) in ids.iter().enumerate(){
        let m=client.read_remote_unit_manifest(id,&key)?.context("restored unit head")?;
        assert_eq!(m.parent_plan_id.as_deref(),Some(prior_heads[i].plan_id.as_str()));
        let media=m.files.iter().filter(|f|f.relative_path.starts_with("attachments/")&&f.size==MIN_CHUNK_SIZE as u64+1).collect::<Vec<_>>();
        assert_eq!(media.len(),if i==0{2}else{1});for f in media{assert_eq!(f.chunk_size,MIN_CHUNK_SIZE);assert_eq!(f.chunks.len(),2);}
    }
    let (remote,puts,deletes)={let s=server.state.lock().unwrap();assert_eq!(s.rejected,rejected,"new files/next unit repeated 413 rather than using observed ceiling");assert_eq!(s.files[&first_part],part_bytes);assert_eq!(s.puts[&first_part],part_puts);assert_eq!(s.successful_conditional_commits,commit_count+3,"two units and one catalog advance");assert_eq!(s.delete_paths.len(),delete_count+1,"fresh client cleans its own one isolated conditional capability probe");assert!(s.delete_paths.iter().all(|p|p.starts_with("/lit-sync-capability-probes/")),"no literature, index, or catalog object may be deleted");eprintln!("Only isolated capability-probe cleanup during the two write connections: {:?}",s.delete_paths);for (p,v) in old_objects{assert_eq!(s.files[&p],v,"immutable prior object changed: {p}");}(s.files.clone(),s.put_body_bytes,s.delete_paths.len())};
    // Disposable fixture only: remove catalogs after checking complete old
    // and new catalog history; the remaining standalone units must recover.
    let remote={let mut s=server.state.lock().unwrap();assert_eq!(s.files,remote);s.files.retain(|p,_|!p.starts_with("/catalog/"));s.files.clone()};
    let discovery=client.list_remote_units(&key)?;assert!(discovery.errors.is_empty()&&discovery.unpublished.is_empty());
    let mut restored=Library::open(temp.path().join("independent"))?;
    let report=litshop_sync_native::recover_independent_units(&client,&mut restored,&key,&discovery,false)?;assert!(report.index_verified&&report.organization_restored&&report.failures.is_empty());
    for id in &ids{assert_eq!(restored.load(id)?,source.load(id)?);assert_eq!(restored.unit_pack_inventory(id,true)?,source.unit_pack_inventory(id,true)?);}
    assert_eq!(restored.search("prior retained note")?,source.search("prior retained note")?);
    {let s=server.state.lock().unwrap();assert_eq!(s.files,remote);assert_eq!(s.put_body_bytes,puts);assert_eq!(s.delete_paths.len(),deletes);}
    eprintln!("Native adaptive chunk: exact default64MiB→8MiB after 3 real HTTP413, retry retained first object, three attachments across two units used8MiB, no more413 after restart or later files; prior catalog/immutable objects unchanged, new complete catalog, independent index exact; recovery zero remote writes or deletes");
    Ok(())
}

#[test]
fn native_chunk_adaptation_does_not_learn_from_metadata_413_or_other_http_errors()->Result<()>{
    let server=Server::start();{let mut s=server.state.lock().unwrap();s.clean_listing=true;s.fail_second=false;}
    let tmp=tempfile::tempdir()?;let key=[114u8;32];let options=SyncOptions::new(key);let client=DavClient::new(&server.addr,None,None)?;
    let mut source=Library::open(tmp.path().join("source"))?;let id=source.create("metadata-only 413 fixture")?;let p=preview(&client,&mut source,&key)?;execute(&client,&mut source,&options,&p,&[])?;
    let original=client.read_remote_unit_manifest(&id,&key)?.context("original unit")?;let catalog=client.read_library_catalog(&key)?.context("original catalog")?;
    let attachment=tmp.path().join("new.bin");std::fs::write(&attachment,b"independent fixture data")?;source.add_attachment(&id,&attachment)?;let p=preview(&client,&mut source,&key)?;
    let mut adapter=NativeSyncLibrary::new(&mut source)?;let state=adapter.state_dir();
    {server.state.lock().unwrap().fail_directory_parts=true;}
    let err=client.execute_library_sync(&state,&options,&mut adapter,&p,&[],None).expect_err("500 data failure");assert!(format!("{err:#}").contains("500"));assert_eq!(client.directory_chunk_adaptation(),Default::default());
    assert_eq!(client.read_library_catalog(&key)?,Some(catalog.clone()));assert_eq!(client.read_remote_unit_manifest(&id,&key)?,Some(original.clone()));
    {let mut s=server.state.lock().unwrap();s.fail_directory_parts=false;s.reject_directory_manifest_413=true;}
    let err=client.resume_library_sync(&state,&options,&mut adapter,None).expect_err("manifest 413");let message=format!("{err:#}");assert!(message.contains("HTTP 413: directory manifest")&&message.contains("wire bytes"));assert_eq!(client.directory_chunk_adaptation(),Default::default());
    assert_eq!(client.read_library_catalog(&key)?,Some(catalog.clone()));assert_eq!(client.read_remote_unit_manifest(&id,&key)?,Some(original.clone()));
    let immutable_files={let mut s=server.state.lock().unwrap();s.reject_directory_manifest_413=false;s.reject_catalog_manifest_413=true;s.files.iter().filter(|(path,_)|path.contains("/files/")).map(|(p,v)|(p.clone(),(v.clone(),s.puts[p]))).collect::<BTreeMap<_,_>>()};
    let err=client.resume_library_sync(&state,&options,&mut adapter,None).expect_err("catalog 413");let message=format!("{err:#}");assert!(message.contains("HTTP 413: library catalog")&&message.contains("wire bytes"));assert_eq!(client.directory_chunk_adaptation(),Default::default());
    // A fully verified unit may have committed independently. The frozen
    // library view is not published until the catalog itself succeeds.
    assert_eq!(client.read_library_catalog(&key)?,Some(catalog.clone()));let new_head=client.read_remote_unit_manifest(&id,&key)?.context("complete new unit")?;assert_eq!(new_head.parent_plan_id.as_deref(),Some(original.plan_id.as_str()));
    {server.state.lock().unwrap().reject_catalog_manifest_413=false;}
    let complete=client.resume_library_sync(&state,&options,&mut adapter,None)?;assert!(complete.baseline_updated);assert_eq!(complete.chunk_adaptation,Default::default());assert_eq!(client.read_remote_unit_manifest(&id,&key)?,Some(new_head));assert_ne!(client.read_library_catalog(&key)?.unwrap().catalog_id,catalog.catalog_id);
    let s=server.state.lock().unwrap();assert_eq!(s.rejected,2);for (p,(v,n)) in immutable_files{assert_eq!(s.files[&p],v);assert_eq!(s.puts[&p],n);}
    eprintln!("Native ordinary HTTP500 and manifest/catalog HTTP413: no false adaptive data hint, old catalog until complete commit, all verified data objects retained without re-PUT");Ok(())
}

#[test]
fn native_adaptive_chunk_floor_rejection_retains_exact_retry()->Result<()>{
    let server=Server::start();{let mut s=server.state.lock().unwrap();s.clean_listing=true;s.fail_second=false;s.max_put_bytes=1024*1024;}
    let tmp=tempfile::tempdir()?;let key=[115u8;32];let mut options=SyncOptions::new(key);options.chunk_size=litshop_sync::MIN_CHUNK_SIZE;let client=DavClient::new(&server.addr,None,None)?;
    let mut source=Library::open(tmp.path().join("source"))?;let id=source.create("minimum data plan fixture")?;let p=preview(&client,&mut source,&key)?;execute(&client,&mut source,&options,&p,&[])?;let catalog=client.read_library_catalog(&key)?;
    let attachment=tmp.path().join("large.bin");std::fs::write(&attachment,vec![0x91;2*1024*1024])?;source.add_attachment(&id,&attachment)?;let p=preview(&client,&mut source,&key)?;
    let mut adapter=NativeSyncLibrary::new(&mut source)?;let state=adapter.state_dir();
    let error=client.execute_library_sync(&state,&options,&mut adapter,&p,&[],None).expect_err("minimum rejected");let message=format!("{error:#}");assert!(message.contains("minimum 8 MiB")&&message.contains("request-body limit")&&message.contains("retained transaction"));
    let a=client.directory_chunk_adaptation();assert_eq!(a.observed_http_413,1);assert!(a.minimum_rejected);assert_eq!(a.reductions,0);assert_eq!(a.learned_chunk_ceiling,None);assert_eq!(client.read_library_catalog(&key)?,catalog);
    {let mut s=server.state.lock().unwrap();assert_eq!(s.rejected,1);s.max_put_bytes=3*1024*1024;}
    let fresh=DavClient::new(&server.addr,None,None)?;let outcome=fresh.resume_library_sync(&state,&options,&mut adapter,None)?;assert!(outcome.baseline_updated);assert_eq!(outcome.chunk_adaptation,Default::default());assert_ne!(fresh.read_library_catalog(&key)?,catalog);assert_eq!(server.state.lock().unwrap().rejected,1);Ok(())
}
