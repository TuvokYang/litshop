//! Integration tests using shared real loopback HTTP WebDAV fixture.
use litshop_sync::{DavClient, InventoryFile, SyncOptions};
use sha2::{Digest, Sha256};
use std::time::Instant;
#[path = "support/webdav.rs"]
mod fixture;
use fixture::Server;

#[test]
fn encrypted_upload_adapts_resumes_commits_and_restores() {
    let server = Server::start();
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("research.lit");
    let journal = d.path().join("journal.json");
    let bytes = (0..17 * 1024 * 1024)
        .map(|i| ((i * 17 + 13) % 251) as u8)
        .collect::<Vec<_>>();
    std::fs::write(&source, &bytes).unwrap();
    let key = [42; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let options = SyncOptions {
        chunk_size: 16 * 1024 * 1024,
        key,
    };
    // First attempt receives 413, adapts to 8MiB and aborts after repeated
    // injected 500 on the second chunk, without publishing a HEAD.
    assert!(c
        .upload_lit_with_journal("alpha", &source, &options, &journal)
        .is_err());
    assert!(journal.exists());
    {
        let mut s = server.state.lock().unwrap();
        assert!(s.rejected >= 1);
        assert_eq!(s.successful_conditional_commits, 0);
        assert_eq!(
            s.puts
                .iter()
                .filter(|(p, _)| p.ends_with("000000000000.part.enc"))
                .map(|(_, n)| n)
                .sum::<usize>(),
            1
        );
        s.fail_second = false;
    }
    let manifest = c
        .upload_lit_with_journal("alpha", &source, &options, &journal)
        .unwrap();
    assert_eq!(manifest.chunk_size, 8 * 1024 * 1024);
    assert_eq!(manifest.chunks.len(), 3);
    assert!(!journal.exists());
    {
        let s = server.state.lock().unwrap();
        assert_eq!(s.successful_conditional_commits, 1);
        assert_eq!(
            s.puts
                .iter()
                .filter(|(p, _)| p.ends_with("000000000000.part.enc"))
                .map(|(_, n)| n)
                .sum::<usize>(),
            1
        );
        // Files are independently namespaced and encrypted.
        assert!(s.files.keys().all(|p| p.starts_with("/units/alpha/")));
        assert!(s.locks.is_empty());
    }
    let dest = d.path().join("restored.lit");
    let restored = c.download_lit("alpha", &dest, &key).unwrap();
    assert_eq!(restored, manifest);
    assert_eq!(std::fs::read(dest).unwrap(), bytes);
    // Corruption must block reconstruction; nothing is published locally.
    {
        let mut s = server.state.lock().unwrap();
        let p = s
            .files
            .keys()
            .find(|p| p.ends_with("000000000001.part.enc"))
            .cloned()
            .unwrap();
        s.files.get_mut(&p).unwrap().0[33] ^= 1;
    }
    let bad = d.path().join("corrupt.lit");
    assert!(c.download_lit("alpha", &bad, &key).is_err());
    assert!(!bad.exists());

    // A stale device with a freshly generated archive cannot replace a
    // different nonempty HEAD simply by seeing the latest ETag.
    let changed = d.path().join("next.lit");
    std::fs::write(&changed, b"new local archive").unwrap();
    let err = c
        .upload_lit_with_journal("alpha", &changed, &options, &journal)
        .unwrap_err();
    assert!(err.to_string().contains("differs"));
    assert!(!journal.exists());
    let remote = c.read_remote_manifest("alpha", &key).unwrap().unwrap();
    assert_eq!(remote.plan_id, manifest.plan_id);
    let wrong = uuid::Uuid::new_v4().to_string();
    assert!(c
        .upload_lit_with_journal_expected("alpha", &changed, &options, &journal, Some(&wrong))
        .is_err());
    let updated = c
        .upload_lit_with_journal_expected(
            "alpha",
            &changed,
            &options,
            &journal,
            Some(&remote.plan_id),
        )
        .unwrap();
    assert_ne!(manifest.plan_id, updated.plan_id);
    let updated_file = d.path().join("updated.lit");
    c.download_lit("alpha", &updated_file, &key).unwrap();
    assert_eq!(std::fs::read(updated_file).unwrap(), b"new local archive");
    let s = server.state.lock().unwrap();
    assert_eq!(s.successful_conditional_commits, 2);
    assert!(s.files.keys().any(|p| p.contains(&manifest.plan_id))); // prior version retained
}

fn inventory_file(path: &str, data: &[u8]) -> InventoryFile {
    InventoryFile {
        relative_path: path.into(),
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(data)),
    }
}

#[test]
fn directory_incremental_sync_reuses_media_recovers_and_measures_bytes() {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("unit");
    std::fs::create_dir_all(source.join("attachments")).unwrap();
    std::fs::create_dir_all(source.join("notes")).unwrap();
    let journal = d.path().join("dir-journal.enc");
    // Stored/compressed video is effectively incompressible. A deliberately
    // small real transfer keeps the loopback integration test practical.
    let media = (0..2 * 1024 * 1024)
        .map(|i| ((i * 47 + 31) % 251) as u8)
        .collect::<Vec<_>>();
    std::fs::write(source.join("attachments/video.mp4"), &media).unwrap();
    std::fs::write(source.join("notes/note.md"), b"draft").unwrap();
    let video = inventory_file("attachments/video.mp4", &media);
    let mut inventory = vec![video.clone(), inventory_file("notes/note.md", b"draft")];
    let key = [51; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let first = c
        .upload_unit_inventory("dirunit", &source, &inventory, &options, &journal, None)
        .unwrap();
    let video_plan = first
        .files
        .iter()
        .find(|f| f.relative_path == video.relative_path)
        .unwrap()
        .file_plan_id
        .clone();
    let video_path = format!("/units/dirunit/files/{video_plan}/000000000000.part.enc");
    let (video_put, video_get) = {
        let s = server.state.lock().unwrap();
        (
            *s.puts.get(&video_path).unwrap(),
            *s.gets.get(&video_path).unwrap(),
        )
    };
    std::fs::write(source.join("notes/note.md"), b"revision 2").unwrap();
    inventory[1] = inventory_file("notes/note.md", b"revision 2");
    // Stale caller cannot silently replace the published remote revision.
    assert!(c
        .upload_unit_inventory("dirunit", &source, &inventory, &options, &journal, None)
        .is_err());
    assert!(!journal.exists());
    server.state.lock().unwrap().fail_directory_parts = true;
    assert!(c
        .upload_unit_inventory(
            "dirunit",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&first.plan_id)
        )
        .is_err());
    assert!(journal.exists());
    assert_eq!(
        c.read_remote_unit_manifest("dirunit", &key)
            .unwrap()
            .unwrap(),
        first
    );
    server.state.lock().unwrap().fail_directory_parts = false;
    let second = c
        .upload_unit_inventory(
            "dirunit",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&first.plan_id),
        )
        .unwrap();
    assert_eq!(
        second.parent_plan_id.as_deref(),
        Some(first.plan_id.as_str())
    );
    assert_eq!(
        second
            .files
            .iter()
            .find(|f| f.relative_path == video.relative_path)
            .unwrap()
            .file_plan_id,
        video_plan
    );
    assert!(!journal.exists());

    // Measure a normal note-only update. In inventory mode no local video
    // contents are reread, and the transport must not PUT/GET video bytes.
    std::fs::write(source.join("notes/note.md"), b"revision 3").unwrap();
    inventory[1] = inventory_file("notes/note.md", b"revision 3");
    let (before_put, before_get) = {
        let s = server.state.lock().unwrap();
        (s.put_body_bytes, s.get_body_bytes)
    };
    let start = Instant::now();
    let third = c
        .upload_unit_inventory(
            "dirunit",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&second.plan_id),
        )
        .unwrap();
    let incremental_time = start.elapsed();
    let (incremental_put, incremental_get) = {
        let s = server.state.lock().unwrap();
        assert_eq!(s.puts.get(&video_path), Some(&video_put));
        assert_eq!(s.gets.get(&video_path), Some(&video_get));
        (s.put_body_bytes - before_put, s.get_body_bytes - before_get)
    };
    assert_eq!(
        third.parent_plan_id.as_deref(),
        Some(second.plan_id.as_str())
    );
    // Equivalent whole-archive baseline: transfer a single file of media plus
    // note length with the actual archive protocol. The input is an
    // uncompressed archive-sized byte sequence (not a valid core .lit ZIP).
    let baseline_file = d.path().join("archive-sized-baseline.lit");
    let mut baseline = media.clone();
    baseline.extend_from_slice(b"revision 3");
    std::fs::write(&baseline_file, &baseline).unwrap();
    let (before_put, before_get) = {
        let s = server.state.lock().unwrap();
        (s.put_body_bytes, s.get_body_bytes)
    };
    let start = Instant::now();
    c.upload_lit("baseline", &baseline_file, &options).unwrap();
    let baseline_time = start.elapsed();
    let (baseline_put, baseline_get) = {
        let s = server.state.lock().unwrap();
        (s.put_body_bytes - before_put, s.get_body_bytes - before_get)
    };
    let ratio = baseline_put as f64 / incremental_put as f64;
    let wall_ratio = baseline_time.as_secs_f64() / incremental_time.as_secs_f64();
    assert!(
        ratio > 10.0,
        "incremental PUT body reduction must exceed 10× in this fixture"
    );
    // For a 1GiB stored video the full-archive transfer alone is >=1GiB.
    // At 64MiB it has 16 chunk descriptors instead of one. Conservatively
    // add 1024 bytes per extra descriptor to the measured incremental PUT
    // overhead. Projection, not a measurement of a 1GiB network transfer.
    let projected_put = incremental_put + 15 * 1024;
    eprintln!("directory benchmark: media_bytes={} full_archive_sized_put={} full_archive_sized_get={} incremental_put={} incremental_get={} put_ratio={:.2} full_ms={} incremental_ms={} wall_ratio={:.2}; logical_1GiB_projected_put_upper={} full_media_put_lower={} projected_ratio>={:.2}",
        media.len(),baseline_put,baseline_get,incremental_put,incremental_get,ratio,
        baseline_time.as_millis(),incremental_time.as_millis(),wall_ratio,
        projected_put,1024u64*1024*1024,(1024f64*1024.0*1024.0)/(projected_put as f64));
    let restored = d.path().join("latest");
    let before_download = server.state.lock().unwrap().get_body_bytes;
    let start = Instant::now();
    c.download_unit_dir("dirunit", &restored, &key).unwrap();
    let full_download_time = start.elapsed();
    let full_download_bytes = server.state.lock().unwrap().get_body_bytes - before_download;
    assert_eq!(
        std::fs::read(restored.join("attachments/video.mp4")).unwrap(),
        media
    );
    assert_eq!(
        std::fs::read(restored.join("notes/note.md")).unwrap(),
        b"revision 3"
    );
    // Simulate a different device at revision 2. Local video is identical,
    // but note is older, so only the latter needs a network payload.
    std::fs::write(source.join("notes/note.md"), b"revision 2").unwrap();
    let local_inventory = vec![
        video.clone(),
        inventory_file("notes/note.md", b"revision 2"),
    ];
    let (before_download, video_gets) = {
        let state = server.state.lock().unwrap();
        (state.get_body_bytes, *state.gets.get(&video_path).unwrap())
    };
    let incremental_dest = d.path().join("incremental-download");
    let start = Instant::now();
    c.download_unit_dir_with_local(
        "dirunit",
        &incremental_dest,
        &key,
        &source,
        &local_inventory,
    )
    .unwrap();
    let incremental_download_time = start.elapsed();
    let incremental_download_bytes = {
        let state = server.state.lock().unwrap();
        assert_eq!(state.gets.get(&video_path), Some(&video_gets));
        state.get_body_bytes - before_download
    };
    assert_eq!(
        std::fs::read(incremental_dest.join("attachments/video.mp4")).unwrap(),
        media
    );
    assert_eq!(
        std::fs::read(incremental_dest.join("notes/note.md")).unwrap(),
        b"revision 3"
    );
    let download_ratio = full_download_bytes as f64 / incremental_download_bytes as f64;
    assert!(download_ratio > 10.0);
    eprintln!("directory download benchmark: media_bytes={} full_get={} incremental_get={} get_ratio={:.2} full_ms={} incremental_ms={} wall_ratio={:.2}",
        media.len(),full_download_bytes,incremental_download_bytes,download_ratio,
        full_download_time.as_millis(),incremental_download_time.as_millis(),
        full_download_time.as_secs_f64()/incremental_download_time.as_secs_f64());
    // Native sparse apply transport has no local path argument, so it
    // cannot copy/read unchanged video bytes. It stages only the new note,
    // while returning the complete authenticated remote manifest.
    let (before_sparse, video_gets_before_sparse) = {
        let state = server.state.lock().unwrap();
        (state.get_body_bytes, *state.gets.get(&video_path).unwrap())
    };
    let sparse_dest = d.path().join("sparse-download");
    let start = Instant::now();
    let sparse_manifest = c
        .download_unit_changes("dirunit", &sparse_dest, &key, &local_inventory)
        .unwrap();
    let sparse_time = start.elapsed();
    let sparse_get = {
        let state = server.state.lock().unwrap();
        assert_eq!(state.gets.get(&video_path), Some(&video_gets_before_sparse));
        state.get_body_bytes - before_sparse
    };
    assert_eq!(sparse_manifest, third);
    assert!(!sparse_dest.join("attachments").exists());
    assert_eq!(
        std::fs::read(sparse_dest.join("notes/note.md")).unwrap(),
        b"revision 3"
    );
    assert_eq!(std::fs::read_dir(&sparse_dest).unwrap().count(), 1);
    assert!(full_download_bytes as f64 / sparse_get as f64 > 10.0);
    eprintln!("directory SPARSE benchmark: media_bytes={} full_get={} sparse_get={} byte_ratio={:.2} full_ms={} sparse_ms={} transport_wall_ratio={:.2}; staged_media_bytes=0 existing_media_reads=0; logical_1GiB_projected_get_upper={} projected_get_ratio>={:.2}",
        media.len(),full_download_bytes,sparse_get,full_download_bytes as f64/sparse_get as f64,
        full_download_time.as_millis(),sparse_time.as_millis(),full_download_time.as_secs_f64()/sparse_time.as_secs_f64(),
        sparse_get+15*1024,(1024f64*1024.0*1024.0)/((sparse_get+15*1024) as f64));
    // A failed sparse fetch must never expose an incomplete destination.
    let current_note = third
        .files
        .iter()
        .find(|f| f.relative_path == "notes/note.md")
        .unwrap();
    let note_path = format!(
        "/units/dirunit/files/{}/000000000000.part.enc",
        current_note.file_plan_id
    );
    let saved_note = server
        .state
        .lock()
        .unwrap()
        .files
        .remove(&note_path)
        .unwrap();
    let failed_sparse = d.path().join("failed-sparse");
    assert!(c
        .download_unit_changes("dirunit", &failed_sparse, &key, &local_inventory)
        .is_err());
    assert!(!failed_sparse.exists());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(note_path, saved_note);
    c.download_unit_changes("dirunit", &failed_sparse, &key, &local_inventory)
        .unwrap();
    assert_eq!(
        std::fs::read(failed_sparse.join("notes/note.md")).unwrap(),
        b"revision 3"
    );

    // A falsely claimed local digest (silent byte corruption) cannot leak
    // bad bytes into a restored unit. Repair the affected chunk from remote.
    let mut damaged = media.clone();
    damaged[0] ^= 1;
    std::fs::write(source.join("attachments/video.mp4"), &damaged).unwrap();
    let fallback_dest = d.path().join("fallback-download");
    c.download_unit_dir_with_local("dirunit", &fallback_dest, &key, &source, &local_inventory)
        .unwrap();
    assert_eq!(
        std::fs::read(fallback_dest.join("attachments/video.mp4")).unwrap(),
        media
    );
    assert!(
        server
            .state
            .lock()
            .unwrap()
            .gets
            .get(&video_path)
            .copied()
            .unwrap()
            > video_gets
    );
    std::fs::write(source.join("attachments/video.mp4"), &media).unwrap();
    std::fs::write(source.join("notes/note.md"), b"revision 3").unwrap();
    let historical = d.path().join("historical");
    c.download_unit_revision("dirunit", &first.plan_id, &historical, &key)
        .unwrap();
    assert_eq!(
        std::fs::read(historical.join("notes/note.md")).unwrap(),
        b"draft"
    );

    // A missing reused media chunk must not silently propagate. Explicitly
    // approving repair creates a new file plan and retains history.
    server.state.lock().unwrap().files.remove(&video_path);
    let missing = d.path().join("missing");
    assert!(c.download_unit_dir("dirunit", &missing, &key).is_err());
    assert!(!missing.exists());
    assert!(c
        .upload_unit_inventory("dirunit", &source, &inventory, &options, &journal, None)
        .is_err());
    let repaired = c
        .upload_unit_inventory(
            "dirunit",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&third.plan_id),
        )
        .unwrap();
    assert_ne!(
        repaired
            .files
            .iter()
            .find(|f| f.relative_path == video.relative_path)
            .unwrap()
            .file_plan_id,
        video_plan
    );
    assert_eq!(repaired.tree_sha256, third.tree_sha256);
    let restored = d.path().join("repaired");
    c.download_unit_dir("dirunit", &restored, &key).unwrap();
    assert_eq!(
        std::fs::read(restored.join("attachments/video.mp4")).unwrap(),
        media
    );
}

#[test]
fn directory_adaptive_413_and_resume_verified_part() {
    let server = Server::start();
    // Actual encrypted payload cap: 8MiB plus XChaCha20 nonce/tag overhead.
    server.state.lock().unwrap().max_put_bytes = 8 * 1024 * 1024 + 40;
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("unit");
    std::fs::create_dir(&source).unwrap();
    let bytes = vec![0xA5; 8 * 1024 * 1024 + 1];
    std::fs::write(source.join("large.bin"), &bytes).unwrap();
    let inventory = vec![inventory_file("large.bin", &bytes)];
    let journal = d.path().join("dir-adaptive.enc");
    let key = [61; 32];
    let options = SyncOptions {
        chunk_size: 16 * 1024 * 1024,
        key,
    };
    let c = DavClient::new(&server.addr, None, None).unwrap();
    // First plan is 413; new plan sends 8MiB then the injected second
    // chunk failure blocks publication. Journal persists exact file plan.
    assert!(c
        .upload_unit_inventory("adaptive", &source, &inventory, &options, &journal, None)
        .is_err());
    assert!(journal.exists());
    assert!(c
        .read_remote_unit_manifest("adaptive", &key)
        .unwrap()
        .is_none());
    {
        let mut s = server.state.lock().unwrap();
        assert!(s.rejected >= 1);
        assert_eq!(s.successful_conditional_commits, 0);
        assert_eq!(
            s.puts
                .iter()
                .filter(|(p, _)| p.ends_with("000000000000.part.enc"))
                .map(|(_, n)| n)
                .sum::<usize>(),
            1
        );
        s.fail_second = false;
    }
    let final_manifest = c
        .upload_unit_inventory("adaptive", &source, &inventory, &options, &journal, None)
        .unwrap();
    assert_eq!(final_manifest.files[0].chunk_size, 8 * 1024 * 1024);
    assert_eq!(final_manifest.files[0].chunks.len(), 2);
    assert!(!journal.exists());
    assert_eq!(
        server
            .state
            .lock()
            .unwrap()
            .puts
            .iter()
            .filter(|(p, _)| p.ends_with("000000000000.part.enc"))
            .map(|(_, n)| n)
            .sum::<usize>(),
        1
    );
    let restored = d.path().join("restored");
    c.download_unit_dir("adaptive", &restored, &key).unwrap();
    assert_eq!(std::fs::read(restored.join("large.bin")).unwrap(), bytes);
}

/// User-default plaintext transport: a lower-than-Cloudflare HTTP cap
/// forces adaptive pieces; an interrupted update cannot replace its prior
/// published head or its prior Catalog. Restart with public marker + exact
/// local journal, then recover a deliberately lost DIRHEAD confirmation.
#[test]
fn plaintext_adaptive_interrupted_update_resumes_exact_prefix_and_lost_ack() {
    let server=Server::start();
    {
        let mut s=server.state.lock().unwrap();
        s.fail_second=false;
        s.max_put_bytes=10*1024*1024;
    }
    let root=tempfile::tempdir().unwrap();
    let source=root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let old=b"prior immutable note";
    std::fs::write(source.join("note.md"),old).unwrap();
    let (writer,token)=DavClient::create_plaintext(&server.addr,None,None).unwrap();
    let options=SyncOptions::plaintext(token);
    assert_eq!(options.chunk_size,64*1024*1024);
    assert!(options.chunk_size+40 < 100_000_000);
    let previous=writer.upload_unit_inventory(
        "resume-plaintext",&source,&[inventory_file("note.md",old)],
        &options,&root.path().join("first.enc"),None,
    ).unwrap();
    let pinned=writer.publish_library_catalog(&token,None,&[previous.clone()],&[]).unwrap();
    let commits_before=server.state.lock().unwrap().successful_conditional_commits;
    let bytes=(0..17*1024*1024).map(|i|((i*31+19)%251) as u8).collect::<Vec<_>>();
    let new=b"exact updated note";
    std::fs::write(source.join("large.bin"),&bytes).unwrap();
    std::fs::write(source.join("note.md"),new).unwrap();
    let inventory=vec![inventory_file("large.bin",&bytes),inventory_file("note.md",new)];
    let journal=root.path().join("update.enc");
    server.state.lock().unwrap().fail_second=true;
    assert!(writer.upload_unit_inventory("resume-plaintext",&source,&inventory,&options,&journal,Some(&previous.plan_id)).is_err());
    assert!(journal.is_file());
    assert_eq!(writer.read_remote_unit_manifest("resume-plaintext",&token).unwrap(),Some(previous.clone()));
    assert_eq!(writer.read_library_catalog(&token).unwrap(),Some(pinned.clone()));
    let ns="/lit-plaintext-v1/units/resume-plaintext/";
    let prefix_len=8*1024*1024;
    let (first_part,first_value,first_puts)={
        let s=server.state.lock().unwrap();
        assert!(s.rejected>=1);
        assert_eq!(s.successful_conditional_commits,commits_before);
        let (path,value)=s.files.iter().find(|(path,(wire,_))|
            path.starts_with(ns)&&path.ends_with("000000000000.part.enc")
                &&wire.starts_with(b"LITPLN01")&&wire.get(40..)==Some(&bytes[..prefix_len])
        ).expect("verified first adaptive clear chunk");
        assert_eq!(s.puts[path],1);
        assert!(!s.files.contains_key(&path.replace("000000000000.part.enc","000000000001.part.enc")));
        (path.clone(),value.clone(),s.puts[path])
    };
    // A changed source cannot reuse the approved journal or issue any PUT.
    let changed=b"unreviewed edit";
    std::fs::write(source.join("note.md"),changed).unwrap();
    let changed_inventory=vec![inventory_file("large.bin",&bytes),inventory_file("note.md",changed)];
    let before=server.state.lock().unwrap().put_body_bytes;
    assert!(writer.upload_unit_inventory("resume-plaintext",&source,&changed_inventory,&options,&journal,Some(&previous.plan_id)).is_err());
    assert_eq!(server.state.lock().unwrap().put_body_bytes,before);
    assert!(journal.is_file());
    std::fs::write(source.join("note.md"),new).unwrap();
    drop(writer);
    // New client obtains only the public marker, reuses the exact local
    // journal/piece plan despite its default 64 MiB setting.
    let (peer,public)=DavClient::open_plaintext(&server.addr,None,None).unwrap();
    assert_eq!(public,token);
    let restart=SyncOptions::plaintext(public);
    {
        let mut s=server.state.lock().unwrap();
        s.fail_second=false;
        s.fail_after_unit_commit_get=true;
    }
    // The update actually commits but its final readback confirmation is lost.
    assert!(peer.upload_unit_inventory("resume-plaintext",&source,&inventory,&restart,&journal,Some(&previous.plan_id)).is_err());
    assert!(journal.is_file());
    let committed=peer.read_remote_unit_manifest("resume-plaintext",&public).unwrap().unwrap();
    assert_eq!(committed.parent_plan_id.as_deref(),Some(previous.plan_id.as_str()));
    assert_ne!(committed.plan_id,previous.plan_id);
    assert_eq!(peer.read_library_catalog(&public).unwrap(),Some(pinned));
    let media=committed.files.iter().find(|f|f.relative_path=="large.bin").unwrap();
    assert_eq!(media.chunk_size,prefix_len);
    assert_eq!(media.chunks.len(),3);
    {
        let s=server.state.lock().unwrap();
        assert_eq!(s.files[&first_part],first_value);
        assert_eq!(s.puts[&first_part],first_puts);
        assert_eq!(s.successful_conditional_commits,commits_before+1);
        for chunk in &media.chunks {
            let path=format!("{ns}files/{}/{:012}.part.enc",media.file_plan_id,chunk.index);
            let wire=&s.files[&path].0;
            assert!(wire.len()<=10*1024*1024);
            assert_eq!(&wire[..8],b"LITPLN01");
            assert_eq!(wire.len(),chunk.length as usize+40);
            let start=chunk.offset as usize;
            assert_eq!(&wire[40..],&bytes[start..start+chunk.length as usize]);
        }
    }
    drop(peer);
    let (final_peer,public)=DavClient::open_plaintext(&server.addr,None,None).unwrap();
    let per_unit_puts={
        let s=server.state.lock().unwrap();
        s.puts.iter().filter(|(path,_)|path.starts_with(ns)).map(|(p,n)|(p.clone(),*n)).collect::<std::collections::BTreeMap<_,_>>()
    };
    let retry=final_peer.upload_unit_inventory("resume-plaintext",&source,&inventory,&SyncOptions::plaintext(public),&journal,Some(&previous.plan_id)).unwrap();
    assert_eq!(retry,committed);
    assert!(!journal.exists());
    {
        let s=server.state.lock().unwrap();
        assert_eq!(s.puts.iter().filter(|(path,_)|path.starts_with(ns)).map(|(p,n)|(p.clone(),*n)).collect::<std::collections::BTreeMap<_,_>>(),per_unit_puts);
        assert_eq!(s.successful_conditional_commits,commits_before+1);
    }
    let restored=root.path().join("current");
    let historic=root.path().join("historical");
    final_peer.download_unit_dir("resume-plaintext",&restored,&public).unwrap();
    final_peer.download_unit_revision("resume-plaintext",&previous.plan_id,&historic,&public).unwrap();
    assert_eq!(std::fs::read(restored.join("large.bin")).unwrap(),bytes);
    assert_eq!(std::fs::read(restored.join("note.md")).unwrap(),new);
    assert_eq!(std::fs::read(source.join("note.md")).unwrap(),new);
    assert_eq!(std::fs::read(historic.join("note.md")).unwrap(),old);
    eprintln!("Plaintext default64MiB adaptive 413+interrupted update: old HEAD/Catalog preserved; exact first 8MiB not re-PUT, changed source rejected, three clear chunks, lost commit acknowledgement resumed without a duplicate unit PUT/HEAD, historic/current bytes restored.");
}

#[test]
fn directory_discovery_authenticates_each_published_head() {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    server.state.lock().unwrap().clean_listing = false;
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("unit");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("note.md"), b"document").unwrap();
    let inventory = vec![inventory_file("note.md", b"document")];
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let key = [71; 32];
    let options = SyncOptions::new(key);
    let alpha = client
        .upload_unit_inventory(
            "alpha",
            &source,
            &inventory,
            &options,
            &d.path().join("alpha.enc"),
            None,
        )
        .unwrap();
    let foreign_options = SyncOptions::new([72; 32]);
    client
        .upload_unit_inventory(
            "other_key",
            &source,
            &inventory,
            &foreign_options,
            &d.path().join("other.enc"),
            None,
        )
        .unwrap();
    server.state.lock().unwrap().fail_directory_parts = true;
    assert!(client
        .upload_unit_inventory(
            "pending",
            &source,
            &inventory,
            &options,
            &d.path().join("pending.enc"),
            None
        )
        .is_err());
    server.state.lock().unwrap().fail_directory_parts = false;
    let archive = d.path().join("archive.lit");
    std::fs::write(&archive, b"archive-only").unwrap();
    client
        .upload_lit("legacy_archive", &archive, &options)
        .unwrap();
    let listed = client.list_remote_units(&key).unwrap();
    assert_eq!(listed.units, vec![alpha]);
    assert_eq!(
        listed.unpublished,
        vec!["legacy_archive".to_owned(), "pending".to_owned()]
    );
    assert!(listed
        .errors
        .iter()
        .any(|e| e.unit_id.as_deref() == Some("other_key")));
    assert!(listed.errors.iter().any(|e| e.unit_id.is_none()));
    // No requests are made outside the configured WebDAV collection.
    assert!(!server
        .state
        .lock()
        .unwrap()
        .gets
        .keys()
        .any(|p| p.contains("evil")));
}

#[test]
fn directory_scrub_detects_same_etag_tampering_and_explicit_repair() {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("unit");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("video.mp4"), b"original video bytes").unwrap();
    std::fs::write(source.join("note.md"), b"note").unwrap();
    let inventory = vec![
        inventory_file("video.mp4", b"original video bytes"),
        inventory_file("note.md", b"note"),
    ];
    let key = [83; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let journal = d.path().join("journal.enc");
    let first = client
        .upload_unit_inventory("scrub", &source, &inventory, &options, &journal, None)
        .unwrap();
    let initial = client.scrub_remote_unit("scrub", &key).unwrap();
    assert!(initial.healthy);
    assert_eq!(initial.head_still_current, Some(true));
    assert_eq!(
        initial.verified_bytes,
        (b"original video bytes".len() + b"note".len()) as u64
    );
    let video = first
        .files
        .iter()
        .find(|f| f.relative_path == "video.mp4")
        .unwrap();
    let note = first
        .files
        .iter()
        .find(|f| f.relative_path == "note.md")
        .unwrap();
    let old_video_path = format!(
        "/units/scrub/files/{}/000000000000.part.enc",
        video.file_plan_id
    );
    let preserved_bad_ciphertext = {
        let mut server_state = server.state.lock().unwrap();
        let (ciphertext, _) = server_state.files.get_mut(&old_video_path).unwrap();
        // Flip a ciphertext byte; keep original strong ETag and body length.
        ciphertext[27] ^= 1;
        ciphertext.clone()
    };
    // Metadata-only incremental sync cannot detect a server that lies about
    // its immutable validators. It must not claim a full content scrub.
    let same = client
        .upload_unit_inventory("scrub", &source, &inventory, &options, &journal, None)
        .unwrap();
    assert_eq!(same.plan_id, first.plan_id);
    let report = client.scrub_remote_unit("scrub", &key).unwrap();
    assert!(!report.healthy);
    assert_eq!(report.head_still_current, Some(true));
    let bad = report
        .files
        .iter()
        .find(|f| f.relative_path == "video.mp4")
        .unwrap();
    assert!(!bad.content_verified);
    assert!(bad.validator_matches);
    assert!(bad
        .issues
        .iter()
        .any(|issue| issue.message.contains("authentication")));
    assert!(
        report
            .files
            .iter()
            .find(|f| f.relative_path == "note.md")
            .unwrap()
            .content_verified
    );
    assert_eq!(
        server.state.lock().unwrap().successful_conditional_commits,
        1
    );
    let corrupted = d.path().join("cannot-restore");
    assert!(client.download_unit_dir("scrub", &corrupted, &key).is_err());
    assert!(!corrupted.exists());
    let wrong = uuid::Uuid::new_v4().to_string();
    let selected = vec!["video.mp4".to_owned()];
    assert!(client
        .upload_unit_inventory_repair(
            "scrub", &source, &inventory, &options, &journal, &wrong, &selected
        )
        .is_err());
    let repaired = client
        .upload_unit_inventory_repair(
            "scrub",
            &source,
            &inventory,
            &options,
            &journal,
            &first.plan_id,
            &selected,
        )
        .unwrap();
    assert_ne!(repaired.plan_id, first.plan_id);
    assert_eq!(
        repaired.parent_plan_id.as_deref(),
        Some(first.plan_id.as_str())
    );
    assert_eq!(repaired.tree_sha256, first.tree_sha256);
    let new_video = repaired
        .files
        .iter()
        .find(|f| f.relative_path == "video.mp4")
        .unwrap();
    assert_ne!(new_video.file_plan_id, video.file_plan_id);
    assert_eq!(
        repaired
            .files
            .iter()
            .find(|f| f.relative_path == "note.md")
            .unwrap()
            .file_plan_id,
        note.file_plan_id
    );
    assert_eq!(
        server
            .state
            .lock()
            .unwrap()
            .files
            .get(&old_video_path)
            .unwrap()
            .0,
        preserved_bad_ciphertext
    );
    assert!(client.verify_remote_unit("scrub", &key).unwrap().healthy);
    let restored = d.path().join("restored");
    client.download_unit_dir("scrub", &restored, &key).unwrap();
    assert_eq!(
        std::fs::read(restored.join("video.mp4")).unwrap(),
        b"original video bytes"
    );
    // Validator drift even for correct content is reported separately.
    let repaired_video_path = format!(
        "/units/scrub/files/{}/000000000000.part.enc",
        new_video.file_plan_id
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .get_mut(&repaired_video_path)
        .unwrap()
        .1 = "\"changed-validator\"".into();
    let report = client.scrub_remote_unit("scrub", &key).unwrap();
    assert!(!report.healthy);
    let drift = report
        .files
        .iter()
        .find(|f| f.relative_path == "video.mp4")
        .unwrap();
    assert!(drift.content_verified);
    assert!(!drift.validator_matches);
    // A scrub is read-only and never changes the revision.
    assert_eq!(
        client
            .read_remote_unit_manifest("scrub", &key)
            .unwrap()
            .unwrap()
            .plan_id,
        repaired.plan_id
    );
}

#[test]
fn catalog_atomic_snapshot_exact_recovery_tombstones_and_crash() {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [95; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    assert!(client.read_library_catalog(&key).unwrap().is_none());
    let source_a = d.path().join("alpha");
    std::fs::create_dir(&source_a).unwrap();
    let source_b = d.path().join("beta");
    std::fs::create_dir(&source_b).unwrap();
    let source_g = d.path().join("gamma");
    std::fs::create_dir(&source_g).unwrap();
    let source_d = d.path().join("delta");
    std::fs::create_dir(&source_d).unwrap();
    std::fs::write(source_d.join("note.md"), b"new-then-deleted").unwrap();
    std::fs::write(source_a.join("note.md"), b"alpha-v1").unwrap();
    std::fs::write(source_b.join("note.md"), b"beta-v1").unwrap();
    std::fs::write(source_g.join("note.md"), b"gamma-v1").unwrap();
    let a1 = client
        .upload_unit_inventory(
            "alpha",
            &source_a,
            &[inventory_file("note.md", b"alpha-v1")],
            &options,
            &d.path().join("aj.enc"),
            None,
        )
        .unwrap();
    let b1 = client
        .upload_unit_inventory(
            "beta",
            &source_b,
            &[inventory_file("note.md", b"beta-v1")],
            &options,
            &d.path().join("bj.enc"),
            None,
        )
        .unwrap();
    let catalog1 = client
        .publish_library_catalog(&key, None, &[a1.clone(), b1.clone()], &[])
        .unwrap();
    assert_eq!(catalog1.entries.len(), 2);
    assert!(catalog1.entries.iter().all(|e| !e.tombstone));
    let frozen1 = client.open_library_catalog(None, &key).unwrap().unwrap();
    assert_eq!(frozen1.catalog(), &catalog1);
    assert_eq!(
        client
            .read_catalog_unit_file(&frozen1, "alpha", "note.md", 64, &key, false)
            .unwrap(),
        b"alpha-v1"
    );
    assert!(client
        .read_catalog_unit_file(&frozen1, "alpha", "note.md", 1, &key, false)
        .is_err());
    assert!(client
        .read_catalog_unit_file(&frozen1, "alpha", "../note.md", 64, &key, false)
        .is_err());

    // Advance individual unit heads. The authenticated library catalog
    // continues targeting immutable previously committed revisions.
    std::fs::write(source_a.join("note.md"), b"alpha-v2").unwrap();
    let a2 = client
        .upload_unit_inventory(
            "alpha",
            &source_a,
            &[inventory_file("note.md", b"alpha-v2")],
            &options,
            &d.path().join("aj.enc"),
            Some(&a1.plan_id),
        )
        .unwrap();
    let g1 = client
        .upload_unit_inventory(
            "gamma",
            &source_g,
            &[inventory_file("note.md", b"gamma-v1")],
            &options,
            &d.path().join("gj.enc"),
            None,
        )
        .unwrap();
    // Transport treats these as native revision bytes; Core can supply
    // a changed-then-deleted latest unit and a new-then-deleted unit.
    std::fs::write(source_b.join("note.md"), b"beta-deleted-v2").unwrap();
    let b2 = client
        .upload_unit_inventory(
            "beta",
            &source_b,
            &[inventory_file("note.md", b"beta-deleted-v2")],
            &options,
            &d.path().join("bj.enc"),
            Some(&b1.plan_id),
        )
        .unwrap();
    let d1 = client
        .upload_unit_inventory(
            "delta",
            &source_d,
            &[inventory_file("note.md", b"new-then-deleted")],
            &options,
            &d.path().join("dj.enc"),
            None,
        )
        .unwrap();
    assert_eq!(
        client.read_library_catalog(&key).unwrap().unwrap(),
        catalog1
    );
    let snapshot1 = d.path().join("frozen-alpha");
    let recovered = client
        .download_catalog_unit(&frozen1, "alpha", &snapshot1, &key, false)
        .unwrap();
    assert_eq!(recovered.plan_id, a1.plan_id);
    assert_eq!(
        std::fs::read(snapshot1.join("note.md")).unwrap(),
        b"alpha-v1"
    );
    // A caller may not pass an arbitrary made-up manifest as a published ref.
    let mut fake = a2.clone();
    fake.tree_sha256 = hex::encode(Sha256::digest(b"fake"));
    assert!(client
        .publish_library_catalog(&key, Some(&catalog1.catalog_id), &[fake], &[])
        .is_err());
    assert!(client
        .publish_library_catalog(&key, Some(&catalog1.catalog_id), &[], &["unknown".into()])
        .is_err());
    assert_eq!(
        client.read_library_catalog(&key).unwrap().unwrap(),
        catalog1
    );

    // A selected exact committed revision whose part is absent cannot be
    // published in a catalog. Restore valid media before retrying.
    let a2path = format!(
        "/units/alpha/files/{}/000000000000.part.enc",
        a2.files[0].file_plan_id
    );
    let missing = server.state.lock().unwrap().files.remove(&a2path).unwrap();
    assert!(client
        .publish_library_catalog(&key, Some(&catalog1.catalog_id), &[a2.clone()], &[])
        .is_err());
    assert_eq!(
        client.read_library_catalog(&key).unwrap().unwrap(),
        catalog1
    );
    server.state.lock().unwrap().files.insert(a2path, missing);

    // Crash/failure after candidate catalog upload but before global lock:
    // old catalog remains current; orphan candidate isn't accepted as history.
    server.state.lock().unwrap().fail_catalog_lock = true;
    assert!(client
        .publish_library_catalog(
            &key,
            Some(&catalog1.catalog_id),
            &[a2.clone(), g1.clone(), b2.clone(), d1.clone()],
            &["beta".into(), "delta".into()]
        )
        .is_err());
    assert_eq!(
        client.read_library_catalog(&key).unwrap().unwrap(),
        catalog1
    );
    let orphan = {
        let state = server.state.lock().unwrap();
        state
            .files
            .keys()
            .filter_map(|p| p.strip_prefix("/catalog/commits/"))
            .find(|id| *id != catalog1.catalog_id)
            .unwrap()
            .to_owned()
    };
    assert!(client.read_library_catalog_revision(&orphan, &key).is_err());
    server.state.lock().unwrap().fail_catalog_lock = false;

    let catalog2 = client
        .publish_library_catalog(
            &key,
            Some(&catalog1.catalog_id),
            &[a2.clone(), g1.clone(), b2.clone(), d1.clone()],
            &["beta".into(), "delta".into()],
        )
        .unwrap();
    assert_eq!(
        catalog2.parent_catalog_id.as_deref(),
        Some(catalog1.catalog_id.as_str())
    );
    assert_eq!(catalog2.entries.len(), 4);
    let beta = catalog2
        .entries
        .iter()
        .find(|e| e.unit_id == "beta")
        .unwrap();
    assert!(beta.tombstone);
    assert_eq!(beta.plan_id, b2.plan_id);
    let delta = catalog2
        .entries
        .iter()
        .find(|e| e.unit_id == "delta")
        .unwrap();
    assert!(delta.tombstone);
    assert_eq!(delta.plan_id, d1.plan_id);
    assert!(client
        .publish_library_catalog(&key, Some(&catalog1.catalog_id), &[a1.clone()], &[])
        .is_err());
    let frozen2 = client.open_library_catalog(None, &key).unwrap().unwrap();
    assert!(client
        .download_catalog_unit(
            &frozen2,
            "beta",
            &d.path().join("not-resurrected"),
            &key,
            false
        )
        .is_err());
    let explicit_beta = d.path().join("explicit-beta");
    client
        .download_catalog_unit(&frozen2, "beta", &explicit_beta, &key, true)
        .unwrap();
    assert_eq!(
        std::fs::read(explicit_beta.join("note.md")).unwrap(),
        b"beta-deleted-v2"
    );

    // Sparse restore from a frozen catalog uses that immutable plan, not
    // current unit HEAD; here alpha-v1 local inventory needs alpha-v2 note.
    let sparse = d.path().join("catalog-sparse");
    let chosen = client
        .download_catalog_unit_changes(
            &frozen2,
            "alpha",
            &sparse,
            &key,
            &[inventory_file("note.md", b"alpha-v1")],
            false,
        )
        .unwrap();
    assert_eq!(chosen.plan_id, a2.plan_id);
    assert_eq!(std::fs::read(sparse.join("note.md")).unwrap(), b"alpha-v2");

    let historical = client
        .read_library_catalog_revision(&catalog1.catalog_id, &key)
        .unwrap();
    assert_eq!(historical, catalog1);
    // Explicit rollback creates a new catalog commit; newly added gamma is
    // tombstoned instead of silently losing its last immutable reference.
    let catalog3 = client
        .restore_library_catalog(&catalog1.catalog_id, &catalog2.catalog_id, &key)
        .unwrap();
    assert_eq!(
        catalog3.parent_catalog_id.as_deref(),
        Some(catalog2.catalog_id.as_str())
    );
    assert_eq!(
        catalog3
            .entries
            .iter()
            .find(|e| e.unit_id == "alpha")
            .unwrap()
            .plan_id,
        a1.plan_id
    );
    assert!(
        !catalog3
            .entries
            .iter()
            .find(|e| e.unit_id == "beta")
            .unwrap()
            .tombstone
    );
    let gamma = catalog3
        .entries
        .iter()
        .find(|e| e.unit_id == "gamma")
        .unwrap();
    assert!(gamma.tombstone);
    assert_eq!(gamma.plan_id, g1.plan_id);
    let delta = catalog3
        .entries
        .iter()
        .find(|e| e.unit_id == "delta")
        .unwrap();
    assert!(delta.tombstone);
    assert_eq!(delta.plan_id, d1.plan_id);
    assert_eq!(
        client
            .read_remote_unit_manifest("alpha", &key)
            .unwrap()
            .unwrap()
            .plan_id,
        a2.plan_id
    );

    // Even loss of the latest mutable unit HEAD does not prevent recovery of
    // the exact catalog-selected revision, whose immutable files remain.
    server
        .state
        .lock()
        .unwrap()
        .files
        .remove("/units/alpha/DIRHEAD.enc");
    let frozen3 = client.open_library_catalog(None, &key).unwrap().unwrap();
    let restore = d.path().join("catalog-restored");
    client
        .download_catalog_unit(&frozen3, "alpha", &restore, &key, false)
        .unwrap();
    assert_eq!(std::fs::read(restore.join("note.md")).unwrap(), b"alpha-v1");
    assert_eq!(
        client
            .read_library_catalog_revision(&catalog2.catalog_id, &key)
            .unwrap(),
        catalog2
    );
    assert!(client
        .open_library_catalog(Some(&catalog1.catalog_id), &[96; 32])
        .is_err());
}

// The coordinator tests use the same real HTTP WebDAV fixture but isolate
// the orchestration contract from lit-core. This small native-like adapter
// checks exact files and deletion state; actual semantic history guarantees
// are independently tested in the Core/native adapter crates.
struct CoordinatorFixture {
    root: std::path::PathBuf,
    identity: String,
    merge_proof: Option<(String, String)>,
    adopt_proof: Option<(String, String)>,
    fail_after_apply: bool,
    apply_count: usize,
    metadata: Option<litshop_sync::LibraryMetadataSnapshot>,
    metadata_history: Vec<litshop_sync::LibraryMetadataSnapshot>,
    fail_after_metadata_apply: bool,
    control_enabled: bool,
}
impl CoordinatorFixture {
    fn new(parent: &std::path::Path, name: &str) -> Self {
        let root = parent.join(name);
        std::fs::create_dir_all(root.join("units")).unwrap();
        Self {
            root,
            identity: format!("fixture-{name}"),
            merge_proof: None,
            adopt_proof: None,
            fail_after_apply: false,
            apply_count: 0,
            metadata: None,
            metadata_history: vec![],
            fail_after_metadata_apply: false,
            control_enabled: false,
        }
    }
    fn state(&self) -> std::path::PathBuf {
        self.root.join("device")
    }
    fn unit_dir(&self, id: &str) -> std::path::PathBuf {
        self.root.join("units").join(id)
    }
    fn make_unit(&self, id: &str, note: &[u8], deleted: bool) {
        let dir = self.unit_dir(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("note.md"), note).unwrap();
        std::fs::write(dir.join("deleted.flag"), if deleted { b"1" } else { b"0" }).unwrap();
    }
    fn read_note(&self, id: &str) -> Vec<u8> {
        std::fs::read(self.unit_dir(id).join("note.md")).unwrap()
    }
    fn fixture_inventory(dir: &std::path::Path) -> anyhow::Result<Vec<InventoryFile>> {
        fn walk(
            root: &std::path::Path,
            path: &std::path::Path,
            out: &mut Vec<InventoryFile>,
        ) -> anyhow::Result<()> {
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    walk(root, &path, out)?;
                } else {
                    let relative = path
                        .strip_prefix(root)?
                        .components()
                        .map(|p| p.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    out.push(inventory_file(&relative, &std::fs::read(&path)?));
                }
            }
            Ok(())
        }
        let mut result = vec![];
        walk(dir, dir, &mut result)?;
        result.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(result)
    }
    fn apply(
        &mut self,
        id: &str,
        stage: &std::path::Path,
        expected: &[InventoryFile],
        tombstone: bool,
        full: bool,
    ) -> anyhow::Result<()> {
        let unit = self.unit_dir(id);
        let stage_files = Self::fixture_inventory(stage)?;
        let old = if full {
            vec![]
        } else {
            Self::fixture_inventory(&unit)?
        };
        let prior = old
            .iter()
            .map(|f| (f.relative_path.as_str(), f))
            .collect::<std::collections::BTreeMap<_, _>>();
        let incoming = stage_files
            .iter()
            .map(|f| (f.relative_path.as_str(), f))
            .collect::<std::collections::BTreeMap<_, _>>();
        for file in expected {
            anyhow::ensure!(
                incoming
                    .get(file.relative_path.as_str())
                    .or_else(|| prior.get(file.relative_path.as_str()))
                    .copied()
                    == Some(file),
                "fixture missing or incorrect expected file"
            );
        }
        anyhow::ensure!(
            incoming
                .keys()
                .chain(prior.keys())
                .all(|name| expected.iter().any(|f| f.relative_path.as_str() == *name)),
            "fixture unexpected local/staged file"
        );
        let deleted = if stage.join("deleted.flag").is_file() {
            std::fs::read(stage.join("deleted.flag"))?
        } else {
            std::fs::read(unit.join("deleted.flag"))?
        };
        anyhow::ensure!(
            (deleted == b"1") == tombstone,
            "fixture tombstone mismatch before apply"
        );
        if full {
            std::fs::create_dir(&unit)?;
        }
        for file in &stage_files {
            let target = unit.join(&file.relative_path);
            std::fs::create_dir_all(target.parent().unwrap())?;
            std::fs::copy(stage.join(&file.relative_path), target)?;
        }
        let mut sorted = expected.to_vec();
        sorted.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        anyhow::ensure!(
            Self::fixture_inventory(&unit)? == sorted,
            "fixture applied inventory mismatch"
        );
        self.apply_count += 1;
        if self.fail_after_apply {
            self.fail_after_apply = false;
            anyhow::bail!("injected lost local apply confirmation");
        }
        Ok(())
    }
}
impl litshop_sync::SyncLibrary for CoordinatorFixture {
    fn library_identity(&self) -> anyhow::Result<String> {
        Ok(self.identity.clone())
    }
    fn read_library_metadata(&self) -> anyhow::Result<Option<litshop_sync::LibraryMetadataSnapshot>> {
        Ok(self.metadata.clone())
    }
    fn validate_library_metadata(
        &self,
        target: &litshop_sync::LibraryMetadataSnapshot,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.metadata.is_some(), "metadata unsupported");
        target.validate()
    }
    fn apply_library_metadata(
        &mut self,
        expected: Option<&litshop_sync::LibraryMetadataSnapshot>,
        target: &litshop_sync::LibraryMetadataSnapshot,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.metadata.as_ref() == expected,
            "stale fixture organization"
        );
        if let Some(old) = self.metadata.replace(target.clone()) {
            self.metadata_history.push(old);
        }
        if self.fail_after_metadata_apply {
            self.fail_after_metadata_apply = false;
            anyhow::bail!("injected metadata apply response loss");
        }
        Ok(())
    }
    fn verify_metadata_merge(
        &self,
        base: Option<&litshop_sync::LibraryMetadataSnapshot>,
        local: &litshop_sync::LibraryMetadataSnapshot,
        remote: &litshop_sync::LibraryMetadataSnapshot,
        target: &litshop_sync::LibraryMetadataSnapshot,
        proof: &serde_json::Value,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            *proof == serde_json::json!({"fixture_choices":"both"})
                && *target == fixture_metadata_merge(base, local, remote),
            "fixture rejects arbitrary metadata merge target or proof"
        );
        Ok(())
    }
    fn apply_library_metadata_merge(
        &mut self,
        base: Option<&litshop_sync::LibraryMetadataSnapshot>,
        local: &litshop_sync::LibraryMetadataSnapshot,
        remote: &litshop_sync::LibraryMetadataSnapshot,
        target: &litshop_sync::LibraryMetadataSnapshot,
        proof: &serde_json::Value,
    ) -> anyhow::Result<()> {
        self.verify_metadata_merge(base, local, remote, target, proof)?;
        anyhow::ensure!(
            self.metadata.as_ref() == Some(local) || self.metadata.as_ref() == Some(target),
            "fixture merge local changed"
        );
        // Fixture models idempotent durable native branch retention; actual
        // Core merge audit and snapshot history tested independently.
        for snapshot in [local, remote] {
            if !self.metadata_history.contains(snapshot) {
                self.metadata_history.push(snapshot.clone());
            }
        }
        self.metadata = Some(target.clone());
        if self.fail_after_metadata_apply {
            self.fail_after_metadata_apply = false;
            anyhow::bail!("injected merged apply confirmation loss");
        }
        Ok(())
    }
    fn unit_transport_descriptor(
        &self,
        id: &str,
    ) -> anyhow::Result<Option<litshop_sync::UnitTransportDescriptor>> {
        let dir = self.unit_dir(id);
        Ok(
            if dir.join("unit.meta").is_file() && dir.join("unit.head").is_file() {
                Some(litshop_sync::UnitTransportDescriptor {
                    kind: litshop_sync::UnitTransportKind::PackedV2,
                    tombstone: std::fs::read(dir.join("deleted.flag"))? == b"1",
                })
            } else {
                None
            },
        )
    }
    fn prepare_organization_control(
        &self,
        _reviewed: &litshop_sync::LibraryMetadataPreview,
        target: &litshop_sync::LibraryMetadataSnapshot,
        _merge: Option<&litshop_sync::MetadataMergeApproval>,
        prior: Option<&std::path::Path>,
        stage: &std::path::Path,
    ) -> anyhow::Result<Option<Vec<InventoryFile>>> {
        if !self.control_enabled {
            return Ok(None);
        }
        let mut bytes = prior
            .map(|p| std::fs::read(p.join("organization.control")))
            .transpose()?
            .unwrap_or_default();
        let record = serde_json::to_vec(target)?;
        if bytes
            .split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .last()
            != Some(record.as_slice())
        {
            bytes.extend_from_slice(&record);
            bytes.push(b'\n');
        }
        if stage.exists() {
            anyhow::ensure!(
                std::fs::read(stage.join("organization.control"))? == bytes,
                "fixture existing control candidate changed"
            );
        } else {
            std::fs::create_dir(stage)?;
            std::fs::write(stage.join("organization.control"), &bytes)?;
        }
        Ok(Some(vec![inventory_file("organization.control", &bytes)]))
    }
    fn retain_organization_control(
        &self,
        source: &std::path::Path,
        target: &litshop_sync::LibraryMetadataSnapshot,
    ) -> anyhow::Result<()> {
        let bytes = std::fs::read(source.join("organization.control"))?;
        let record = serde_json::to_vec(target)?;
        anyhow::ensure!(
            bytes
                .split(|b| *b == b'\n')
                .filter(|s| !s.is_empty())
                .last()
                == Some(record.as_slice()),
            "fixture control target mismatch"
        );
        std::fs::write(self.root.join("retained-control"), bytes)?;
        Ok(())
    }
    fn apply_packed_sparse(
        &mut self,
        id: &str,
        stage: &std::path::Path,
        prior: &[InventoryFile],
        remote: &[InventoryFile],
        offsets: &std::collections::BTreeMap<String, u64>,
        expected_tombstone: bool,
    ) -> anyhow::Result<()> {
        let dir = self.unit_dir(id);
        let mut before = prior.to_vec();
        before.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        anyhow::ensure!(
            Self::fixture_inventory(&dir)? == before,
            "fixture packed prior changed"
        );
        for (name, offset) in offsets {
            let path = dir.join(name);
            let incoming = std::fs::read(stage.join(name))?;
            if *offset > 0 {
                anyhow::ensure!(
                    std::fs::metadata(&path)?.len() == *offset,
                    "fixture wrong packed prefix offset"
                );
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new().append(true).open(&path)?;
                f.write_all(&incoming)?;
            } else {
                anyhow::ensure!(!path.exists(), "fixture expected new resource");
                std::fs::create_dir_all(path.parent().unwrap())?;
                std::fs::write(path, incoming)?;
            }
        }
        let mut after = remote.to_vec();
        after.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        anyhow::ensure!(
            Self::fixture_inventory(&dir)? == after
                && (std::fs::read(dir.join("deleted.flag"))? == b"1") == expected_tombstone,
            "fixture packed append mismatch"
        );
        Ok(())
    }
    fn list_units(&self) -> anyhow::Result<Vec<litshop_sync::LocalUnitState>> {
        let mut result = vec![];
        for entry in std::fs::read_dir(self.root.join("units"))? {
            let id = entry?
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("bad fixture id"))?;
            result.push(self.local_unit(&id)?.unwrap());
        }
        Ok(result)
    }
    fn local_unit(&self, id: &str) -> anyhow::Result<Option<litshop_sync::LocalUnitState>> {
        let path = self.unit_dir(id);
        if !path.is_dir() {
            return Ok(None);
        }
        Ok(Some(litshop_sync::LocalUnitState {
            unit_id: id.into(),
            tombstone: std::fs::read(path.join("deleted.flag"))? == b"1",
            inventory: Self::fixture_inventory(&path)?,
        }))
    }
    fn unit_path(&self, id: &str) -> anyhow::Result<std::path::PathBuf> {
        Ok(self.unit_dir(id))
    }
    fn apply_sparse(
        &mut self,
        id: &str,
        stage: &std::path::Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> anyhow::Result<()> {
        self.apply(id, stage, inventory, expected_tombstone, false)
    }
    fn recover_full(
        &mut self,
        id: &str,
        stage: &std::path::Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> anyhow::Result<()> {
        self.apply(id, stage, inventory, expected_tombstone, true)
    }
    fn adopt_merged(
        &mut self,
        id: &str,
        stage: &std::path::Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> anyhow::Result<()> {
        // Fixture-only proof models native retained-branch verification;
        // actual Core adapter test checks the archived branch bytes.
        let expected_tree = litshop_sync::inventory_tree_sha256(inventory)?;
        anyhow::ensure!(
            self.adopt_proof.as_ref() == Some(&(id.to_owned(), expected_tree)),
            "fixture lacks exact merge adoption proof"
        );
        let mut sorted = inventory.to_vec();
        sorted.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        anyhow::ensure!(
            Self::fixture_inventory(stage)? == sorted,
            "fixture complete incoming tree mismatch"
        );
        anyhow::ensure!(
            (std::fs::read(stage.join("deleted.flag"))? == b"1") == expected_tombstone,
            "fixture incoming native tombstone mismatch"
        );
        let recovery = self.root.join("preserved");
        std::fs::create_dir_all(&recovery)?;
        let old = recovery.join(id);
        anyhow::ensure!(!old.exists(), "fixture preservation path already exists");
        std::fs::rename(self.unit_dir(id), old)?;
        self.apply(id, stage, inventory, expected_tombstone, true)
    }

    fn verify_merged_push(
        &self,
        id: &str,
        remote: &litshop_sync::DirectoryManifest,
        approval: &litshop_sync::MergedPushApproval,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.merge_proof.as_ref() == Some(&(id.to_owned(), remote.plan_id.clone()))
                && approval.remote_plan_id == remote.plan_id,
            "fixture has no explicit merge proof"
        );
        Ok(())
    }
}
fn coordinator_preview(
    client: &DavClient,
    lib: &CoordinatorFixture,
    key: &[u8; 32],
) -> litshop_sync::LibrarySyncPreview {
    use litshop_sync::SyncLibrary;
    client
        .preview_library_sync_with_metadata(
            &lib.state(),
            &lib.library_identity().unwrap(),
            key,
            &lib.list_units().unwrap(),
            lib.metadata.as_ref(),
        )
        .unwrap()
}
fn coordinator_execute(
    client: &DavClient,
    lib: &mut CoordinatorFixture,
    options: &SyncOptions,
    preview: &litshop_sync::LibrarySyncPreview,
    approvals: &[litshop_sync::MergedPushApproval],
) -> anyhow::Result<litshop_sync::LibrarySyncOutcome> {
    let state = lib.state();
    client.execute_library_sync(&state, options, lib, preview, approvals, None)
}
fn coordinator_resume(
    client: &DavClient,
    lib: &mut CoordinatorFixture,
    options: &SyncOptions,
) -> anyhow::Result<litshop_sync::LibrarySyncOutcome> {
    let state = lib.state();
    client.resume_library_sync(&state, options, lib, None)
}

#[test]
fn coordinator_offline_divergence_preview_merge_and_tombstone_recovery() {
    use litshop_sync::{MergedPushApproval, SyncAction, SyncLibrary};
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let dir = tempfile::tempdir().unwrap();
    let key = [107; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let mut a = CoordinatorFixture::new(dir.path(), "a");
    let mut b = CoordinatorFixture::new(dir.path(), "b");
    a.make_unit("alpha", b"base", false);
    let preview = coordinator_preview(&client, &a, &key);
    assert_eq!(preview.units[0].action, SyncAction::Push);
    let initial = coordinator_execute(&client, &mut a, &options, &preview, &[]).unwrap();
    let preview = coordinator_preview(&client, &b, &key);
    assert_eq!(preview.units[0].action, SyncAction::Pull);
    let received = coordinator_execute(&client, &mut b, &options, &preview, &[]).unwrap();
    assert_eq!(received.catalog_id, initial.catalog_id);
    assert_eq!(b.read_note("alpha"), b"base");

    // Offline divergent edits on two synchronized devices.
    a.make_unit("alpha", b"device A edit", false);
    b.make_unit("alpha", b"device B edit", false);
    let preview_a = coordinator_preview(&client, &a, &key);
    let version_a = coordinator_execute(&client, &mut a, &options, &preview_a, &[]).unwrap();
    let conflict = coordinator_preview(&client, &b, &key);
    assert_eq!(conflict.units[0].action, SyncAction::Conflict);
    assert!(coordinator_execute(&client, &mut b, &options, &conflict, &[]).is_err());
    assert_eq!(
        client
            .read_library_catalog(&key)
            .unwrap()
            .unwrap()
            .catalog_id,
        version_a.catalog_id.unwrap()
    );
    assert_eq!(b.read_note("alpha"), b"device B edit");
    let candidate = dir.path().join("conflict-remote");
    let remote = client
        .stage_sync_conflict(&conflict, "alpha", &candidate, &key)
        .unwrap();
    assert_eq!(
        std::fs::read(candidate.join("note.md")).unwrap(),
        b"device A edit"
    );
    // Native merge has occurred separately with a user-selected resolution;
    // fixture proof adapter models that contract, not actual Core merge.
    b.make_unit("alpha", b"merged A + B", false);
    let refreshed = coordinator_preview(&client, &b, &key);
    let row = &refreshed.units[0];
    let approval = MergedPushApproval {
        unit_id: "alpha".into(),
        remote_plan_id: remote.plan_id.clone(),
        local_tree_sha256: row.local.as_ref().unwrap().tree_sha256.clone(),
    };
    assert!(
        coordinator_execute(&client, &mut b, &options, &refreshed, &[approval.clone()]).is_err()
    );
    b.merge_proof = Some(("alpha".into(), remote.plan_id));
    coordinator_execute(&client, &mut b, &options, &refreshed, &[approval]).unwrap();
    let preview = coordinator_preview(&client, &a, &key);
    assert_eq!(preview.units[0].action, SyncAction::Pull);
    // A's exact old branch is not a prefix of B's merged primary tree;
    // missing proof must refuse any overwrite, retaining a full candidate.
    assert!(coordinator_execute(&client, &mut a, &options, &preview, &[]).is_err());
    assert_eq!(a.read_note("alpha"), b"device A edit");
    a.adopt_proof = Some((
        "alpha".into(),
        preview.units[0]
            .remote
            .as_ref()
            .unwrap()
            .tree_sha256
            .clone(),
    ));
    coordinator_resume(&client, &mut a, &options).unwrap();
    assert_eq!(a.read_note("alpha"), b"merged A + B");
    assert_eq!(
        std::fs::read(a.root.join("preserved/alpha/note.md")).unwrap(),
        b"device A edit"
    );
    // Explicit native tombstone propagates; missing local files alone are
    // not considered deletion and recover the exact remote tombstone.
    a.make_unit("alpha", b"merged A + B", true);
    let preview = coordinator_preview(&client, &a, &key);
    coordinator_execute(&client, &mut a, &options, &preview, &[]).unwrap();
    let catalog = client.read_library_catalog(&key).unwrap().unwrap();
    assert!(catalog.entries[0].tombstone);
    std::fs::remove_dir_all(b.unit_dir("alpha")).unwrap();
    let preview = coordinator_preview(&client, &b, &key);
    assert_eq!(preview.units[0].action, SyncAction::RecoverMissingLocal);
    coordinator_execute(&client, &mut b, &options, &preview, &[]).unwrap();
    assert!(b.local_unit("alpha").unwrap().unwrap().tombstone);
    assert_eq!(b.read_note("alpha"), b"merged A + B");
}

#[test]
fn coordinator_recovers_lost_unit_and_catalog_confirmation_and_local_apply() {
    use litshop_sync::{SyncAction, SyncLibrary};
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let dir = tempfile::tempdir().unwrap();
    let key = [108; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let mut a = CoordinatorFixture::new(dir.path(), "a");
    let mut b = CoordinatorFixture::new(dir.path(), "b");
    a.make_unit("alpha", b"v1", false);
    let preview = coordinator_preview(&client, &a, &key);
    // Unit DIRHEAD publication succeeds remotely but its confirmation GET
    // fails. Global catalog remains empty, transaction has durable intent.
    server.state.lock().unwrap().fail_after_unit_commit_get = true;
    assert!(coordinator_execute(&client, &mut a, &options, &preview, &[]).is_err());
    assert!(client.read_library_catalog(&key).unwrap().is_none());
    let partial = client
        .read_remote_unit_manifest("alpha", &key)
        .unwrap()
        .unwrap();
    assert!(client
        .read_sync_status(&a.state(), &a.library_identity().unwrap(), &key)
        .unwrap()
        .pending_transaction_id
        .is_some());
    // Resume adopts ONLY exact desired tree + approved predecessor. Then
    // catalog publication succeeds but response confirmation is lost.
    server.state.lock().unwrap().fail_after_catalog_commit_get = true;
    assert!(coordinator_resume(&client, &mut a, &options).is_err());
    let catalog = client.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(catalog.entries[0].plan_id, partial.plan_id);
    assert!(client
        .read_sync_status(&a.state(), &a.library_identity().unwrap(), &key)
        .unwrap()
        .baseline_catalog_id
        .is_none());
    let complete = coordinator_resume(&client, &mut a, &options).unwrap();
    assert_eq!(
        complete.catalog_id.as_deref(),
        Some(catalog.catalog_id.as_str())
    );
    assert!(client
        .read_sync_status(&a.state(), &a.library_identity().unwrap(), &key)
        .unwrap()
        .pending_transaction_id
        .is_none());
    // Exactly one unit HEAD and one catalog HEAD commit; no duplicate
    // revision from either lost response.
    assert_eq!(
        server.state.lock().unwrap().successful_conditional_commits,
        2
    );

    // Initial remote pull, native commit succeeds, callback/response is
    // lost. The durable coordinator must detect exact installed local data
    // on retry and NOT reapply.
    let preview = coordinator_preview(&client, &b, &key);
    assert_eq!(preview.units[0].action, SyncAction::Pull);
    b.fail_after_apply = true;
    assert!(coordinator_execute(&client, &mut b, &options, &preview, &[]).is_err());
    assert_eq!(b.read_note("alpha"), b"v1");
    assert_eq!(b.apply_count, 1);
    coordinator_resume(&client, &mut b, &options).unwrap();
    assert_eq!(b.apply_count, 1);
    assert_eq!(
        client
            .read_sync_status(&b.state(), &b.library_identity().unwrap(), &key)
            .unwrap()
            .baseline_catalog_id
            .as_deref(),
        Some(catalog.catalog_id.as_str())
    );

    // Prepare a second catalog, fail at global lock after unit heads
    // advanced; old catalog remains valid and fixed candidate retained.
    a.make_unit("alpha", b"v2", false);
    a.make_unit("beta", b"new deleted history", true);
    let preview = coordinator_preview(&client, &a, &key);
    server.state.lock().unwrap().fail_catalog_lock = true;
    assert!(coordinator_execute(&client, &mut a, &options, &preview, &[]).is_err());
    assert_eq!(client.read_library_catalog(&key).unwrap().unwrap(), catalog);
    let alpha = client
        .read_remote_unit_manifest("alpha", &key)
        .unwrap()
        .unwrap();
    let beta = client
        .read_remote_unit_manifest("beta", &key)
        .unwrap()
        .unwrap();
    server.state.lock().unwrap().fail_catalog_lock = false;
    let outcome = coordinator_resume(&client, &mut a, &options).unwrap();
    let new_catalog = client.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(
        outcome.catalog_id.as_deref(),
        Some(new_catalog.catalog_id.as_str())
    );
    assert_eq!(
        new_catalog
            .entries
            .iter()
            .find(|e| e.unit_id == "alpha")
            .unwrap()
            .plan_id,
        alpha.plan_id
    );
    let b_entry = new_catalog
        .entries
        .iter()
        .find(|e| e.unit_id == "beta")
        .unwrap();
    assert_eq!(b_entry.plan_id, beta.plan_id);
    assert!(b_entry.tombstone);
    assert_eq!(
        server
            .state
            .lock()
            .unwrap()
            .files
            .keys()
            .filter(|p| p.starts_with("/catalog/commits/"))
            .count(),
        2,
        "fixed catalog candidate reused after interruption"
    );
}

#[test]
fn coordinator_concurrent_catalog_preserves_candidate_and_other_device_units() {
    use litshop_sync::{SyncAction, SyncLibrary};
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let dir = tempfile::tempdir().unwrap();
    let key = [109; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let mut a = CoordinatorFixture::new(dir.path(), "a");
    let mut b = CoordinatorFixture::new(dir.path(), "b");
    a.make_unit("alpha", b"v1", false);
    let preview = coordinator_preview(&client, &a, &key);
    coordinator_execute(&client, &mut a, &options, &preview, &[]).unwrap();
    let preview = coordinator_preview(&client, &b, &key);
    coordinator_execute(&client, &mut b, &options, &preview, &[]).unwrap();
    let c1 = client.read_library_catalog(&key).unwrap().unwrap();
    a.make_unit("alpha", b"A edit", false);
    a.make_unit("beta", b"A new", false);
    let preview = coordinator_preview(&client, &a, &key);
    server.state.lock().unwrap().fail_catalog_lock = true;
    assert!(coordinator_execute(&client, &mut a, &options, &preview, &[]).is_err());
    assert_eq!(client.read_library_catalog(&key).unwrap().unwrap(), c1);
    let partial_alpha = client
        .read_remote_unit_manifest("alpha", &key)
        .unwrap()
        .unwrap();
    let partial_beta = client
        .read_remote_unit_manifest("beta", &key)
        .unwrap()
        .unwrap();
    // Device B publishes unrelated gamma while A is interrupted. Catalog is
    // authoritative; B must not auto-adopt A's independently advanced heads.
    server.state.lock().unwrap().fail_catalog_lock = false;
    b.make_unit("gamma", b"B new", false);
    let preview = coordinator_preview(&client, &b, &key);
    assert_eq!(
        preview
            .units
            .iter()
            .find(|u| u.unit_id == "alpha")
            .unwrap()
            .action,
        SyncAction::Unchanged
    );
    coordinator_execute(&client, &mut b, &options, &preview, &[]).unwrap();
    let c2 = client.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(c2.entries.len(), 2);
    assert_eq!(
        c2.entries
            .iter()
            .find(|e| e.unit_id == "alpha")
            .unwrap()
            .plan_id,
        c1.entries[0].plan_id
    );
    assert!(c2.entries.iter().all(|e| e.unit_id != "beta"));
    assert!(coordinator_resume(&client, &mut a, &options).is_err());
    assert_eq!(client.read_library_catalog(&key).unwrap().unwrap(), c2);
    let status = client
        .read_sync_status(&a.state(), &a.library_identity().unwrap(), &key)
        .unwrap();
    let interrupted = status.pending_transaction_id.unwrap();
    // Explicit abandonment retains every old transaction plan/candidate and
    // previous baseline. New approved preview safely adopts A's identical
    // prepared unit plans and pulls B's independent gamma.
    client
        .abandon_library_sync(
            &a.state(),
            &a.library_identity().unwrap(),
            &key,
            &interrupted,
        )
        .unwrap();
    assert!(a
        .state()
        .join("transactions")
        .join(&interrupted)
        .join("plan.enc")
        .exists());
    let preview = coordinator_preview(&client, &a, &key);
    assert_eq!(
        preview
            .units
            .iter()
            .find(|u| u.unit_id == "gamma")
            .unwrap()
            .action,
        SyncAction::Pull
    );
    coordinator_execute(&client, &mut a, &options, &preview, &[]).unwrap();
    let c3 = client.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(c3.entries.len(), 3);
    assert_eq!(
        c3.entries
            .iter()
            .find(|e| e.unit_id == "alpha")
            .unwrap()
            .plan_id,
        partial_alpha.plan_id
    );
    assert_eq!(
        c3.entries
            .iter()
            .find(|e| e.unit_id == "beta")
            .unwrap()
            .plan_id,
        partial_beta.plan_id
    );
    assert_eq!(a.read_note("gamma"), b"B new");
}

#[test]
fn coordinator_periodic_catalog_scrub_records_success_not_failed_integrity() {
    use litshop_sync::SyncLibrary;
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let dir = tempfile::tempdir().unwrap();
    let key = [110; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let mut library = CoordinatorFixture::new(dir.path(), "scrub-device");
    library.make_unit("alpha", b"verified history", true);
    let preview = coordinator_preview(&client, &library, &key);
    coordinator_execute(&client, &mut library, &options, &preview, &[]).unwrap();
    let state = library.state();
    let identity = library.library_identity().unwrap();
    let schedule = client
        .configure_sync_scrub_interval(&state, &identity, &key, 2)
        .unwrap();
    assert_eq!(schedule.interval_seconds, 2 * 86400);
    assert!(schedule.last_success_unix.is_none());
    let good = client
        .scrub_library_if_due(&state, &identity, &key, false)
        .unwrap()
        .unwrap();
    assert!(good.healthy);
    assert_eq!(good.catalog_still_current, Some(true));
    assert_eq!(good.reports.len(), 1); // even tombstoned native history is scrubbed
    assert!(client
        .scrub_library_if_due(&state, &identity, &key, false)
        .unwrap()
        .is_none());
    let before = client
        .read_sync_status(&state, &identity, &key)
        .unwrap()
        .scrub_schedule
        .last_success_unix;
    let catalog = client.open_library_catalog(None, &key).unwrap().unwrap();
    let unit = client
        .read_catalog_unit_manifest(&catalog, "alpha", &key, true)
        .unwrap();
    let file = unit
        .files
        .iter()
        .find(|f| f.relative_path == "note.md")
        .unwrap();
    let path = format!(
        "/units/alpha/files/{}/000000000000.part.enc",
        file.file_plan_id
    );
    server.state.lock().unwrap().files.get_mut(&path).unwrap().0[25] ^= 1;
    let bad = client
        .scrub_library_if_due(&state, &identity, &key, true)
        .unwrap()
        .unwrap();
    assert!(!bad.healthy);
    assert_eq!(
        client
            .read_sync_status(&state, &identity, &key)
            .unwrap()
            .scrub_schedule
            .last_success_unix,
        before
    );
    assert_eq!(
        client
            .read_library_catalog(&key)
            .unwrap()
            .unwrap()
            .catalog_id,
        good.catalog_id
    );
}

fn organization(name: &str) -> litshop_sync::LibraryMetadataSnapshot {
    litshop_sync::LibraryMetadataSnapshot {
        format_version: 1,
        content: serde_json::json!({
            "format_version":1,"collections":[{"id":"fixture","name":name}],"saved_searches":[]
        }),
    }
}
#[test]
fn coordinator_organization_migrates_and_conflict_preserves_history() {
    use litshop_sync::{MetadataConflictChoice, SyncAction};
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [111; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let legacy = client
        .publish_library_catalog(&key, None, &[], &[])
        .unwrap();
    assert_eq!(legacy.format_version, 1);
    assert!(legacy.metadata.is_none());
    let mut a = CoordinatorFixture::new(d.path(), "org-a");
    let mut b = CoordinatorFixture::new(d.path(), "org-b");
    // Both devices have a durable v1 baseline before upgrading the adapter.
    for lib in [&mut a, &mut b] {
        let p = coordinator_preview(&client, lib, &key);
        let settled = coordinator_execute(&client, lib, &options, &p, &[]).unwrap();
        assert_eq!(
            settled.catalog_id.as_deref(),
            Some(legacy.catalog_id.as_str())
        );
    }
    a.metadata = Some(organization("base"));
    b.metadata = a.metadata.clone();
    let p = coordinator_preview(&client, &a, &key);
    assert_eq!(p.metadata.as_ref().unwrap().action, SyncAction::Push);
    server.state.lock().unwrap().fail_after_catalog_commit_get = true;
    assert!(coordinator_execute(&client, &mut a, &options, &p, &[]).is_err());
    coordinator_resume(&client, &mut a, &options).unwrap();
    let base = client.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(base.format_version, 2);
    assert_eq!(base.metadata, a.metadata);
    assert_eq!(
        client
            .read_library_catalog_revision(&legacy.catalog_id, &key)
            .unwrap(),
        legacy
    );
    let p = coordinator_preview(&client, &b, &key);
    coordinator_execute(&client, &mut b, &options, &p, &[]).unwrap();
    a.metadata = Some(organization("A-edit"));
    b.metadata = Some(organization("B-edit"));
    let p = coordinator_preview(&client, &a, &key);
    assert_eq!(p.metadata.as_ref().unwrap().action, SyncAction::Push);
    coordinator_execute(&client, &mut a, &options, &p, &[]).unwrap();
    let remote_a = client.read_library_catalog(&key).unwrap().unwrap();
    let p = coordinator_preview(&client, &b, &key);
    assert_eq!(p.metadata.as_ref().unwrap().action, SyncAction::Conflict);
    assert!(coordinator_execute(&client, &mut b, &options, &p, &[]).is_err());
    let state = b.state();
    b.metadata = Some(organization("B-newer"));
    assert!(client
        .execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut b,
            &p,
            &[],
            Some(MetadataConflictChoice::Remote),
            None
        )
        .is_err());
    let p = coordinator_preview(&client, &b, &key);
    b.fail_after_metadata_apply = true;
    assert!(client
        .execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut b,
            &p,
            &[],
            Some(MetadataConflictChoice::Remote),
            None
        )
        .is_err());
    coordinator_resume(&client, &mut b, &options).unwrap();
    assert_eq!(b.metadata, a.metadata);
    assert_eq!(b.metadata_history, vec![organization("B-newer")]);
    assert_eq!(
        client.read_library_catalog(&key).unwrap().unwrap(),
        remote_a
    );
    // Independent edits again: choose local, old remote catalog retained.
    a.metadata = Some(organization("A-edit2"));
    b.metadata = Some(organization("B-edit2"));
    let p = coordinator_preview(&client, &a, &key);
    coordinator_execute(&client, &mut a, &options, &p, &[]).unwrap();
    let remote_a2 = client.read_library_catalog(&key).unwrap().unwrap();
    let p = coordinator_preview(&client, &b, &key);
    client
        .execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut b,
            &p,
            &[],
            Some(MetadataConflictChoice::Local),
            None,
        )
        .unwrap();
    let final_remote = client.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(final_remote.metadata, b.metadata);
    assert_eq!(
        client
            .read_library_catalog_revision(&remote_a2.catalog_id, &key)
            .unwrap(),
        remote_a2
    );
    // Unit-only catalog writes never erase organization; unknown adapter refuses.
    let direct = client
        .publish_library_catalog(&key, Some(&final_remote.catalog_id), &[], &[])
        .unwrap();
    assert_eq!(direct, final_remote);
    let mut unknown = CoordinatorFixture::new(d.path(), "unknown");
    let p = coordinator_preview(&client, &unknown, &key);
    assert_eq!(p.metadata.as_ref().unwrap().action, SyncAction::Conflict);
    let state = unknown.state();
    assert!(client
        .execute_library_sync_with_metadata_choice(
            &state,
            &options,
            &mut unknown,
            &p,
            &[],
            Some(MetadataConflictChoice::Remote),
            None
        )
        .is_err());
}

#[test]
fn catalog_bounded_parallel_validation_fails_closed() {
    let server = Server::start_parallel();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [112; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let mut inventory = vec![];
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    for i in 0..12 {
        let name = format!("file-{i:02}.md");
        std::fs::write(source.join(&name), b"doc").unwrap();
        inventory.push(inventory_file(&name, b"doc"));
    }
    let m = c
        .upload_unit_inventory(
            "parallel",
            &source,
            &inventory,
            &options,
            &d.path().join("journal"),
            None,
        )
        .unwrap();
    {
        let mut s = server.state.lock().unwrap();
        s.head_delay_ms = 50;
        s.head_max_active = 0;
    }
    let start = Instant::now();
    let catalog = c
        .publish_library_catalog(&key, None, &[m.clone()], &[])
        .unwrap();
    let elapsed = start.elapsed();
    let max = server.state.lock().unwrap().head_max_active;
    assert!(
        (2..=4).contains(&max),
        "unexpected concurrent validators: {max}"
    );
    eprintln!(
        "parallel HEAD validation: {} files, max_concurrent={}, elapsed_ms={}",
        m.files.len(),
        max,
        elapsed.as_millis()
    );
    let p = format!(
        "/units/parallel/files/{}/000000000000.part.enc",
        m.files[2].file_plan_id
    );
    server.state.lock().unwrap().files.remove(&p);
    assert!(c
        .publish_library_catalog(&key, Some(&catalog.catalog_id), &[m], &[])
        .is_err());
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), catalog);
}

/// Opt-in actual 64MiB+ loopback run; debug AEAD is intentionally slow.
/// Run with cargo test -p lit-sync actual_64mib -- --ignored --nocapture.
#[test]
#[ignore = "large payload benchmark; opt in"]
fn actual_64mib_note_only_incremental_transfer() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.max_put_bytes = 100_000_000;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [113; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let media = vec![0x5au8; 64 * 1024 * 1024 + 123];
    std::fs::write(source.join("video.bin"), &media).unwrap();
    std::fs::write(source.join("note.md"), b"before").unwrap();
    let mut inv = vec![
        inventory_file("video.bin", &media),
        inventory_file("note.md", b"before"),
    ];
    let journal = d.path().join("journal");
    let t = Instant::now();
    let first = c
        .upload_unit_inventory("large", &source, &inv, &options, &journal, None)
        .unwrap();
    let full_put_time = t.elapsed();
    let full_put = server.state.lock().unwrap().put_body_bytes;
    let before_get = server.state.lock().unwrap().get_body_bytes;
    let t = Instant::now();
    c.download_unit_dir("large", &d.path().join("complete"), &key)
        .unwrap();
    let full_get_time = t.elapsed();
    let full_get = server.state.lock().unwrap().get_body_bytes - before_get;
    let old = inv.clone();
    std::fs::write(source.join("note.md"), b"after").unwrap();
    inv[1] = inventory_file("note.md", b"after");
    let media_prefix = format!(
        "/units/large/files/{}/",
        first
            .files
            .iter()
            .find(|f| f.relative_path == "video.bin")
            .unwrap()
            .file_plan_id
    );
    let counters = || {
        let s = server.state.lock().unwrap();
        (
            s.puts
                .iter()
                .filter(|(p, _)| p.starts_with(&media_prefix))
                .map(|(_, n)| *n)
                .sum::<usize>(),
            s.gets
                .iter()
                .filter(|(p, _)| p.starts_with(&media_prefix))
                .map(|(_, n)| *n)
                .sum::<usize>(),
        )
    };
    let prev = counters();
    let before_put = server.state.lock().unwrap().put_body_bytes;
    let t = Instant::now();
    c.upload_unit_inventory(
        "large",
        &source,
        &inv,
        &options,
        &journal,
        Some(&first.plan_id),
    )
    .unwrap();
    let incremental_put_time = t.elapsed();
    let incremental_put = server.state.lock().unwrap().put_body_bytes - before_put;
    let before_get = server.state.lock().unwrap().get_body_bytes;
    let t = Instant::now();
    let sparse = d.path().join("sparse");
    c.download_unit_changes("large", &sparse, &key, &old)
        .unwrap();
    let sparse_time = t.elapsed();
    let sparse_get = server.state.lock().unwrap().get_body_bytes - before_get;
    assert_eq!(counters(), prev);
    assert!(!sparse.join("video.bin").exists());
    assert_eq!(std::fs::read(sparse.join("note.md")).unwrap(), b"after");
    eprintln!("64MiB+ loopback: media_bytes={} full_put={} incremental_put={} bytes_ratio={:.2} full_put_ms={} incremental_put_ms={} wall_ratio={:.2}; full_get={} sparse_get={} bytes_ratio={:.2} full_get_ms={} sparse_get_ms={} wall_ratio={:.2}",media.len(),full_put,incremental_put,full_put as f64/incremental_put as f64,full_put_time.as_millis(),incremental_put_time.as_millis(),full_put_time.as_secs_f64()/incremental_put_time.as_secs_f64(),full_get,sparse_get,full_get as f64/sparse_get as f64,full_get_time.as_millis(),sparse_time.as_millis(),full_get_time.as_secs_f64()/sparse_time.as_secs_f64());
    assert!(
        full_put as f64 / incremental_put as f64 > 10.0
            && full_get as f64 / sparse_get as f64 > 10.0
    );
}

fn fixture_metadata_merge(
    base: Option<&litshop_sync::LibraryMetadataSnapshot>,
    local: &litshop_sync::LibraryMetadataSnapshot,
    remote: &litshop_sync::LibraryMetadataSnapshot,
) -> litshop_sync::LibraryMetadataSnapshot {
    litshop_sync::LibraryMetadataSnapshot {
        format_version: 1,
        content: serde_json::json!({"base":base.map(|s|&s.content),"local":local.content,"remote":remote.content}),
    }
}
#[test]
fn coordinator_metadata_semantic_merge_proof_and_response_loss() {
    use litshop_sync::{library_metadata_sha256, MetadataMergeApproval, SyncAction};
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [114; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let mut a = CoordinatorFixture::new(d.path(), "a");
    let mut b = CoordinatorFixture::new(d.path(), "b");
    a.metadata = Some(organization("base"));
    b.metadata = a.metadata.clone();
    let p = coordinator_preview(&c, &a, &key);
    coordinator_execute(&c, &mut a, &options, &p, &[]).unwrap();
    let p = coordinator_preview(&c, &b, &key);
    coordinator_execute(&c, &mut b, &options, &p, &[]).unwrap();
    a.metadata = Some(organization("a changed"));
    b.metadata = Some(organization("b changed"));
    let p = coordinator_preview(&c, &a, &key);
    coordinator_execute(&c, &mut a, &options, &p, &[]).unwrap();
    let before = c.read_library_catalog(&key).unwrap().unwrap();
    let p = coordinator_preview(&c, &b, &key);
    let m = p.metadata.as_ref().unwrap();
    assert_eq!(m.action, SyncAction::Conflict);
    let target = fixture_metadata_merge(
        m.base.as_ref(),
        m.local.as_ref().unwrap(),
        m.remote.as_ref().unwrap(),
    );
    let approval = MetadataMergeApproval {
        base_sha256: m
            .base
            .as_ref()
            .map(library_metadata_sha256)
            .transpose()
            .unwrap(),
        local_sha256: library_metadata_sha256(m.local.as_ref().unwrap()).unwrap(),
        remote_sha256: library_metadata_sha256(m.remote.as_ref().unwrap()).unwrap(),
        target: target.clone(),
        proof: serde_json::json!({"fixture_choices":"both"}),
    };
    let state = b.state();
    let mut forged = approval.clone();
    forged.remote_sha256 = "00".repeat(32);
    assert!(c
        .execute_library_sync_with_metadata_merge(&state, &options, &mut b, &p, &[], &forged, None)
        .is_err());
    let mut forged = approval.clone();
    forged.target = organization("forged");
    assert!(c
        .execute_library_sync_with_metadata_merge(&state, &options, &mut b, &p, &[], &forged, None)
        .is_err());
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), before);
    server.state.lock().unwrap().fail_after_catalog_commit_get = true;
    assert!(c
        .execute_library_sync_with_metadata_merge(
            &state,
            &options,
            &mut b,
            &p,
            &[],
            &approval,
            None
        )
        .is_err());
    b.fail_after_metadata_apply = true;
    assert!(coordinator_resume(&c, &mut b, &options).is_err());
    let committed = c.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(committed.metadata.as_ref(), Some(&target));
    assert_eq!(b.metadata.as_ref(), Some(&target));
    coordinator_resume(&c, &mut b, &options).unwrap();
    assert_eq!(
        b.metadata_history,
        vec![m.local.clone().unwrap(), m.remote.clone().unwrap()]
    );
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), committed);
    assert_eq!(
        c.read_library_catalog_revision(&before.catalog_id, &key)
            .unwrap(),
        before
    );
}

/// Lost Catalog must not let a fresh normal sync hide independent units.
#[test]
fn initial_coordinator_refuses_uncataloged_remote_before_mutation() {
    use litshop_sync::SyncLibrary;
    let server=Server::start();
    server.state.lock().unwrap().fail_second=false;
    let d=tempfile::tempdir().unwrap();
    let key=[151u8;32];
    let options=SyncOptions::new(key);
    let client=DavClient::new(&server.addr,None,None).unwrap();
    let mut fresh=CoordinatorFixture::new(d.path(),"fresh");
    fresh.make_unit("new-local",b"local only",false);
    // Initially empty remote can be reviewed. A standalone committed unit
    // appearing after that review must block execution before any mutation.
    let preview=coordinator_preview(&client,&fresh,&key);
    let remote=d.path().join("independent");
    std::fs::create_dir(&remote).unwrap();
    std::fs::write(remote.join("note.md"),b"unlisted existing literature").unwrap();
    let unit=client.upload_unit_inventory("surviving",&remote,&[inventory_file("note.md",b"unlisted existing literature")],&options,&d.path().join("survivor.enc"),None).unwrap();
    assert!(client.read_library_catalog(&key).unwrap().is_none());
    let (files,puts,deletes,locks)={
        let s=server.state.lock().unwrap();
        (s.files.clone(),s.put_body_bytes,s.delete_paths.len(),s.locks.clone())
    };
    let state=fresh.state();let identity=fresh.library_identity().unwrap();
    let error=client.execute_library_sync(&state,&options,&mut fresh,&preview,&[],None).unwrap_err();
    assert!(error.to_string().contains("independent units"),"{error:#}");
    assert!(client.read_sync_status(&state,&identity,&key).unwrap().pending_transaction_id.is_none());
    let error=client.preview_library_sync_with_metadata(&state,&identity,&key,&fresh.list_units().unwrap(),fresh.metadata.as_ref()).unwrap_err();
    assert!(error.to_string().contains("explicitly rebuild"),"{error:#}");
    {
        let s=server.state.lock().unwrap();
        assert_eq!(s.files,files);assert_eq!(s.put_body_bytes,puts);
        assert_eq!(s.delete_paths.len(),deletes);assert_eq!(s.locks,locks);
    }
    assert!(client.read_library_catalog(&key).unwrap().is_none());
    assert_eq!(client.read_remote_unit_manifest("surviving",&key).unwrap(),Some(unit.clone()));
    assert_eq!(fresh.read_note("new-local"),b"local only");
    // Explicit reviewed catalog publication is still available, not a normal
    // sync side effect. The ordinary surviving unit is included exactly.
    let rebuilt=client.publish_library_catalog(&key,None,&[unit],&[]).unwrap();
    assert_eq!(rebuilt.entries.len(),1);
    assert_eq!(rebuilt.entries[0].unit_id,"surviving");
    assert!(client.read_library_catalog(&key).unwrap().is_some());
}

#[test]
fn initial_coordinator_refuses_unpublished_or_ambiguous_discovery() {
    use litshop_sync::SyncLibrary;
    for mode in ["unpublished","denied","foreign","control"] {
        let server=Server::start();
        server.state.lock().unwrap().fail_second=false;
        let d=tempfile::tempdir().unwrap();
        let key=[152u8;32];let options=SyncOptions::new(key);
        let client=DavClient::new(&server.addr,None,None).unwrap();
        let local=CoordinatorFixture::new(d.path(),mode);
        local.make_unit("new-local",b"local",false);
        if mode=="unpublished" {
            // Archive-only legacy unit is not an authenticated directory HEAD.
            let archive=d.path().join("old.lit");
            std::fs::write(&archive,b"legacy independent fixture").unwrap();
            client.upload_lit("legacy-only",&archive,&options).unwrap();
        }else if mode=="control" {
            let remote=d.path().join("remote-control-fixture");
            std::fs::create_dir(&remote).unwrap();
            std::fs::write(remote.join("organization.control"),b"organization authority fixture").unwrap();
            let desc=litshop_sync::UnitTransportDescriptor{kind:litshop_sync::UnitTransportKind::OrganizationControl,tombstone:false};
            client.upload_unit_inventory_typed(litshop_sync::ORGANIZATION_CONTROL_UNIT_ID,&remote,&[inventory_file("organization.control",b"organization authority fixture")],&options,&d.path().join("control.enc"),None,&desc).unwrap();
        }else if mode=="denied" {
            let remote=d.path().join("remote-hidden-fixture");
            std::fs::create_dir(&remote).unwrap();
            std::fs::write(remote.join("note.md"),b"hidden").unwrap();
            client.upload_unit_inventory("hidden",&remote,&[inventory_file("note.md",b"hidden")],&options,&d.path().join("hidden.enc"),None).unwrap();
            server.state.lock().unwrap().discovery_propstat_status.insert("hidden".into(),403);
        }else{
            server.state.lock().unwrap().clean_listing=false;
        }
        let before={let s=server.state.lock().unwrap();(s.files.clone(),s.put_body_bytes,s.delete_paths.len())};
        let error=client.preview_library_sync_with_metadata(&local.state(),&local.library_identity().unwrap(),&key,&local.list_units().unwrap(),local.metadata.as_ref()).unwrap_err();
        assert!(error.to_string().contains("explicitly rebuild"),"{mode}: {error:#}");
        let s=server.state.lock().unwrap();
        assert_eq!(s.files,before.0);assert_eq!(s.put_body_bytes,before.1);assert_eq!(s.delete_paths.len(),before.2);
    }
}

#[test]
fn initial_catalog_commit_guard_refuses_concurrent_independent_unit_and_retains_pending() {
    use litshop_sync::{SyncControl,SyncLibrary,SyncPhase};
    use std::cell::Cell;
    let server=Server::start();
    server.state.lock().unwrap().fail_second=false;
    let d=tempfile::tempdir().unwrap();
    let key=[153u8;32];let options=SyncOptions::new(key);
    let client=DavClient::new(&server.addr,None,None).unwrap();
    let mut local=CoordinatorFixture::new(d.path(),"initial-race");
    local.make_unit("approved",b"approved local unit",false);
    let preview=coordinator_preview(&client,&local,&key);
    let remote=d.path().join("concurrent-source");
    std::fs::create_dir(&remote).unwrap();
    std::fs::write(remote.join("note.md"),b"independent concurrent unit").unwrap();
    let inserted=Cell::new(false);
    let progress=|p:&litshop_sync::SyncProgress|{
        if p.phase==SyncPhase::PublishingCatalog&&!inserted.replace(true) {
            // Real standalone unit publication after the initial execute
            // emptiness check and after the prepared native unit's commit,
            // before the final Catalog-pointer CAS. No synthetic manifest.
            client.upload_unit_inventory("concurrent",&remote,&[inventory_file("note.md",b"independent concurrent unit")],&options,&d.path().join("race-unit.enc"),None).unwrap();
        }
    };
    let control=SyncControl{cancel:None,progress:Some(&progress)};
    let state=local.state();
    let result=client.execute_library_sync(&state,&options,&mut local,&preview,&[],Some(&control));
    assert!(inserted.get());
    let error=result.unwrap_err();
    assert!(error.to_string().contains("initial catalog discovery"),"{error:#}");
    assert!(client.read_library_catalog(&key).unwrap().is_none());
    let first=client.read_remote_unit_manifest("approved",&key).unwrap().unwrap();
    let second=client.read_remote_unit_manifest("concurrent",&key).unwrap().unwrap();
    let status=client.read_sync_status(&state,&local.library_identity().unwrap(),&key).unwrap();
    assert_eq!(status.phase,Some(SyncPhase::PublishingCatalog));
    let pending=status.pending_transaction_id.unwrap();
    let before={let s=server.state.lock().unwrap();(s.files.clone(),s.delete_paths.len())};
    assert!(coordinator_resume(&client,&mut local,&options).is_err(),"pending plan may not omit independent unit");
    {
        let s=server.state.lock().unwrap();
        assert_eq!(s.files,before.0);assert_eq!(s.delete_paths.len(),before.1);
    }
    assert!(client.read_library_catalog(&key).unwrap().is_none());
    assert_eq!(client.read_remote_unit_manifest("approved",&key).unwrap(),Some(first.clone()));
    assert_eq!(client.read_remote_unit_manifest("concurrent",&key).unwrap(),Some(second.clone()));
    assert_eq!(local.read_note("approved"),b"approved local unit");
    // Owner must explicitly abandon the refused plan, then can intentionally
    // rebuild a coherent catalog with BOTH independent committed revisions.
    client.abandon_library_sync(&state,&local.library_identity().unwrap(),&key,&pending).unwrap();
    let rebuilt=client.publish_library_catalog(&key,None,&[first,second],&[]).unwrap();
    assert_eq!(rebuilt.entries.len(),2);
}

#[test]
fn coordinator_fault_cancel_disk_marker_and_truncated_remote() {
    use litshop_sync::{SyncControl, SyncLibrary, SyncPhase};
    use std::sync::atomic::{AtomicBool, Ordering};
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [115; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let mut a = CoordinatorFixture::new(d.path(), "fault-a");
    a.make_unit("u", b"data", false);
    let state = a.state();
    let p = coordinator_preview(&c, &a, &key);
    let cancel = AtomicBool::new(false);
    let progress = |p: &litshop_sync::SyncProgress| {
        if p.phase == SyncPhase::PublishingCatalog {
            cancel.store(true, Ordering::Release);
        }
    };
    let control = SyncControl {
        cancel: Some(&cancel),
        progress: Some(&progress),
    };
    assert!(c
        .execute_library_sync(&state, &options, &mut a, &p, &[], Some(&control))
        .is_err());
    assert!(c.read_library_catalog(&key).unwrap().is_none());
    let status = c
        .read_sync_status(&state, &a.library_identity().unwrap(), &key)
        .unwrap();
    let tx = status.pending_transaction_id.unwrap();
    // Actual filesystem failure: an obstructing directory at the atomic
    // commit marker path forces tempfile persistence to fail (EISDIR on
    // Linux), after remote commit. No fake successful disk write.
    let marker = state.join("transactions").join(&tx).join("committed.enc");
    let progress = |p: &litshop_sync::SyncProgress| {
        if p.phase == SyncPhase::PublishingCatalog {
            std::fs::create_dir(&marker).unwrap();
        }
    };
    let control = SyncControl {
        cancel: None,
        progress: Some(&progress),
    };
    let err = c
        .resume_library_sync(&state, &options, &mut a, Some(&control))
        .unwrap_err();
    eprintln!("injected actual commit marker persistence error: {err:#}");
    let committed = c.read_library_catalog(&key).unwrap().unwrap();
    assert!(marker.is_dir());
    assert_eq!(
        c.read_sync_status(&state, &a.library_identity().unwrap(), &key)
            .unwrap()
            .pending_transaction_id
            .as_deref(),
        Some(tx.as_str())
    );
    std::fs::remove_dir(&marker).unwrap();
    coordinator_resume(&c, &mut a, &options).unwrap();
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), committed);
    assert_eq!(a.read_note("u"), b"data");
    let m = c.read_remote_unit_manifest("u", &key).unwrap().unwrap();
    let f = m
        .files
        .iter()
        .find(|f| f.relative_path == "note.md")
        .unwrap();
    let path = format!("/units/u/files/{}/000000000000.part.enc", f.file_plan_id);
    let old = {
        let mut s = server.state.lock().unwrap();
        let old = s.files.get(&path).unwrap().clone();
        s.files.get_mut(&path).unwrap().0.truncate(20);
        old
    };
    let mut b = CoordinatorFixture::new(d.path(), "fault-b");
    let p = coordinator_preview(&c, &b, &key);
    assert!(coordinator_execute(&c, &mut b, &options, &p, &[]).is_err());
    assert!(b.local_unit("u").unwrap().is_none());
    server.state.lock().unwrap().files.insert(path, old);
    coordinator_resume(&c, &mut b, &options).unwrap();
    assert_eq!(b.read_note("u"), b"data");
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), committed);
}

#[test]
fn unsafe_webdav_probe_blocks_all_actual_writes() {
    let server = Server::start();
    server.state.lock().unwrap().ignore_probe_conditions = true;
    let d = tempfile::tempdir().unwrap();
    let key = [116; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("note.md"), b"data").unwrap();
    let e = c
        .upload_unit_inventory(
            "u",
            &source,
            &[inventory_file("note.md", b"data")],
            &options,
            &d.path().join("journal"),
            None,
        )
        .unwrap_err();
    assert!(format!("{e:#}").contains("If-None-Match"));
    assert!(server.state.lock().unwrap().files.is_empty());
    assert!(c.publish_library_catalog(&key, None, &[], &[]).is_err());
    assert!(server.state.lock().unwrap().files.is_empty());
    server.state.lock().unwrap().ignore_probe_conditions = false;
    c.upload_unit_inventory(
        "u",
        &source,
        &[inventory_file("note.md", b"data")],
        &options,
        &d.path().join("journal"),
        None,
    )
    .unwrap();
    assert!(server
        .state
        .lock()
        .unwrap()
        .files
        .keys()
        .all(|p| !p.starts_with("/lit-sync-capability-probes/")));
}

/// Opt-in: use an isolated empty real server root, never a user's library.
#[test]
#[ignore = "requires isolated real WebDAV URL"]
fn real_webdav_interoperability_probe_and_roundtrip() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WebDAV URL required");
    let c = DavClient::new(&url, None, None).unwrap();
    let d = tempfile::tempdir().unwrap();
    let key = [117; 32];
    let options = SyncOptions::new(key);
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("note.md"), b"first").unwrap();
    let journal = d.path().join("journal");
    let inventory = [inventory_file("note.md", b"first")];
    if std::env::var_os("LIT_REAL_WEBDAV_EXPECT_UNSAFE").is_some() {
        let error = c
            .upload_unit_inventory("real-test", &source, &inventory, &options, &journal, None)
            .unwrap_err();
        eprintln!("Real WebDAV unsafe server rejected: {error:#}");
        assert!(format!("{error:#}").contains("WebDAV unsafe"));
        assert!(c.read_library_catalog(&key).unwrap().is_none());
        assert!(c
            .read_remote_unit_manifest("real-test", &key)
            .unwrap()
            .is_none());
        assert!(!journal.exists());
        return;
    }
    c.probe_webdav_write_capabilities().unwrap();
    let first = c
        .upload_unit_inventory("real-test", &source, &inventory, &options, &journal, None)
        .unwrap();
    let catalog = c
        .publish_library_catalog(&key, None, &[first.clone()], &[])
        .unwrap();
    std::fs::write(source.join("note.md"), b"second").unwrap();
    let second = c
        .upload_unit_inventory(
            "real-test",
            &source,
            &[inventory_file("note.md", b"second")],
            &options,
            &journal,
            Some(&first.plan_id),
        )
        .unwrap();
    assert!(c
        .publish_library_catalog(&key, None, &[second.clone()], &[])
        .is_err());
    let latest = c
        .publish_library_catalog(&key, Some(&catalog.catalog_id), &[second], &[])
        .unwrap();
    let verified = c
        .open_library_catalog(Some(&catalog.catalog_id), &key)
        .unwrap()
        .unwrap();
    c.download_catalog_unit(&verified, "real-test", &d.path().join("old"), &key, false)
        .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("old/note.md")).unwrap(),
        b"first"
    );
    let verified = c
        .open_library_catalog(Some(&latest.catalog_id), &key)
        .unwrap()
        .unwrap();
    c.download_catalog_unit(&verified, "real-test", &d.path().join("new"), &key, false)
        .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("new/note.md")).unwrap(),
        b"second"
    );
    assert!(c.scrub_remote_unit("real-test", &key).unwrap().healthy);
}

/// Child worker only; parent kills it after a durable phase marker.
#[test]
#[ignore = "subprocess crash worker; executed only by its parent test"]
fn coordinator_subprocess_crash_worker() {
    use litshop_sync::{SyncControl, SyncPhase};
    let root =
        std::path::PathBuf::from(std::env::var_os("LIT_CRASH_ROOT").expect("isolated test root"));
    let url = std::env::var("LIT_CRASH_URL").unwrap();
    let phase = std::env::var("LIT_CRASH_PHASE").unwrap();
    let key = [118; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&url, None, None).unwrap();
    let mut lib = CoordinatorFixture::new(&root, "device-a");
    lib.make_unit("u", b"crash-safe bytes", false);
    let p = coordinator_preview(&c, &lib, &key);
    let state = lib.state();
    let progress = |p: &litshop_sync::SyncProgress| {
        if (phase == "before" && p.phase == SyncPhase::PublishingCatalog)
            || (phase == "after" && p.phase == SyncPhase::Complete)
        {
            let ready = root.join("ready");
            let mut f = std::fs::File::create(ready).unwrap();
            use std::io::Write;
            f.write_all(p.transaction_id.as_bytes()).unwrap();
            f.sync_all().unwrap();
            // Parent uses OS process kill; never unwinds or runs destructors.
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
    };
    let control = SyncControl {
        cancel: None,
        progress: Some(&progress),
    };
    c.execute_library_sync(&state, &options, &mut lib, &p, &[], Some(&control))
        .unwrap();
    panic!("worker unexpectedly completed without crash");
}

#[test]
fn coordinator_real_process_kill_before_and_after_catalog_publication() {
    use litshop_sync::SyncLibrary;
    for phase in ["before", "after"] {
        let server = Server::start();
        server.state.lock().unwrap().fail_second = false;
        let d = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "coordinator_subprocess_crash_worker",
                "--ignored",
                "--nocapture",
            ])
            .env("LIT_CRASH_ROOT", d.path())
            .env("LIT_CRASH_URL", &server.addr)
            .env("LIT_CRASH_PHASE", phase)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        while !d.path().join("ready").is_file() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("crash worker exited before marker: {status}");
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("crash worker did not reach durable boundary");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        let key = [118; 32];
        let options = SyncOptions::new(key);
        let c = DavClient::new(&server.addr, None, None).unwrap();
        let before = c.read_library_catalog(&key).unwrap();
        assert_eq!(before.is_some(), phase == "after");
        let mut lib = CoordinatorFixture::new(d.path(), "device-a");
        let status = c
            .read_sync_status(&lib.state(), &lib.library_identity().unwrap(), &key)
            .unwrap();
        assert!(status.pending_transaction_id.is_some());
        let completed = coordinator_resume(&c, &mut lib, &options).unwrap();
        assert!(completed.baseline_updated);
        let current = c.read_library_catalog(&key).unwrap().unwrap();
        if let Some(before) = before {
            assert_eq!(current, before);
        }
        assert_eq!(lib.read_note("u"), b"crash-safe bytes");
        assert!(c
            .read_sync_status(&lib.state(), &lib.library_identity().unwrap(), &key)
            .unwrap()
            .pending_transaction_id
            .is_none());
        let verified = c.open_library_catalog(None, &key).unwrap().unwrap();
        c.download_catalog_unit(&verified, "u", &d.path().join("recovered"), &key, false)
            .unwrap();
        assert_eq!(
            std::fs::read(d.path().join("recovered/note.md")).unwrap(),
            b"crash-safe bytes"
        );
    }
}

fn packed_transport_case(media_size: usize) {
    use litshop_sync::{UnitTransportDescriptor, UnitTransportKind, ORGANIZATION_CONTROL_UNIT_ID};
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.max_put_bytes = 100_000_000;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [119; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let media = vec![0x6bu8; media_size];
    std::fs::write(source.join("video.bin"), &media).unwrap();
    let old_meta = b"packed metadata exact prefix";
    let old_head = b"receipt-one";
    std::fs::write(source.join("unit.meta"), old_meta).unwrap();
    std::fs::write(source.join("unit.head"), old_head).unwrap();
    let old_inventory = vec![
        inventory_file("unit.meta", old_meta),
        inventory_file("unit.head", old_head),
        inventory_file("video.bin", &media),
    ];
    let descriptor = UnitTransportDescriptor {
        kind: UnitTransportKind::PackedV2,
        tombstone: false,
    };
    let journal = d.path().join("journal");
    let start = Instant::now();
    let first = c
        .upload_unit_inventory_typed(
            "packed",
            &source,
            &old_inventory,
            &options,
            &journal,
            None,
            &descriptor,
        )
        .unwrap();
    let full_ms = start.elapsed().as_millis();
    let full_put = server.state.lock().unwrap().put_body_bytes;
    assert_eq!(first.format_version, 2);
    assert_eq!(first.transport.as_ref(), Some(&descriptor));
    let paths = first
        .files
        .iter()
        .flat_map(|f| {
            f.chunks.iter().map(move |ch| {
                format!(
                    "/units/packed/files/{}/{:012}.part.enc",
                    ch.segment_plan_id.as_deref().unwrap_or(&f.file_plan_id),
                    ch.index
                )
            })
        })
        .collect::<Vec<_>>();
    let counts = || {
        let s = server.state.lock().unwrap();
        paths
            .iter()
            .map(|p| {
                (
                    s.puts.get(p).copied().unwrap_or(0),
                    s.gets.get(p).copied().unwrap_or(0),
                )
            })
            .collect::<Vec<_>>()
    };
    let old_counts = counts();
    let tail_meta = b";new note and annotation";
    let tail_head = b";receipt-two";
    let new_meta = [old_meta.as_slice(), tail_meta.as_slice()].concat();
    let new_head = [old_head.as_slice(), tail_head.as_slice()].concat();
    std::fs::write(source.join("unit.meta"), &new_meta).unwrap();
    std::fs::write(source.join("unit.head"), &new_head).unwrap();
    let inventory = vec![
        inventory_file("unit.meta", &new_meta),
        inventory_file("unit.head", &new_head),
        inventory_file("video.bin", &media),
    ];
    // Failed upload does not advance the old independent unit HEAD.
    server.state.lock().unwrap().fail_directory_parts = true;
    assert!(c
        .upload_unit_inventory_typed(
            "packed",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&first.plan_id),
            &descriptor
        )
        .is_err());
    assert_eq!(
        c.read_remote_unit_manifest("packed", &key)
            .unwrap()
            .unwrap(),
        first
    );
    server.state.lock().unwrap().fail_directory_parts = false;
    let before = server.state.lock().unwrap().put_body_bytes;
    let start = Instant::now();
    let second = c
        .upload_unit_inventory_typed(
            "packed",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&first.plan_id),
            &descriptor,
        )
        .unwrap();
    let delta_ms = start.elapsed().as_millis();
    let delta_put = server.state.lock().unwrap().put_body_bytes - before;
    assert_eq!(
        counts(),
        old_counts,
        "old metadata segments/media must not be PUT/GET during append"
    );
    for name in ["unit.meta", "unit.head"] {
        let prior = first
            .files
            .iter()
            .find(|f| f.relative_path == name)
            .unwrap();
        let new = second
            .files
            .iter()
            .find(|f| f.relative_path == name)
            .unwrap();
        assert!(new.segmented);
        assert_eq!(new.chunks.len(), prior.chunks.len() + 1);
        assert_eq!(
            new.chunks[0].segment_plan_id.as_deref(),
            Some(prior.file_plan_id.as_str())
        );
        assert_eq!(new.chunks.last().unwrap().offset, prior.size);
    }
    assert!(c
        .upload_unit_inventory_typed(
            "packed",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&first.plan_id),
            &descriptor
        )
        .is_err());
    assert!(
        c.upload_unit_inventory(
            "packed",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&second.plan_id)
        )
        .is_err(),
        "legacy API must not downgrade typed head"
    );
    // Independent no-catalog tail restore: exact earlier plan via history,
    // no old metadata or unchanged media GET and no local source read.
    let before = server.state.lock().unwrap().get_body_bytes;
    let start = Instant::now();
    let (actual, offsets) = c
        .download_packed_unit_delta(
            "packed",
            &first.plan_id,
            &d.path().join("delta"),
            &key,
            &old_inventory,
        )
        .unwrap();
    let sparse_ms = start.elapsed().as_millis();
    let delta_get = server.state.lock().unwrap().get_body_bytes - before;
    assert_eq!(actual, second);
    assert_eq!(offsets["unit.meta"], old_meta.len() as u64);
    assert_eq!(offsets["unit.head"], old_head.len() as u64);
    assert_eq!(
        std::fs::read(d.path().join("delta/unit.meta")).unwrap(),
        tail_meta
    );
    assert_eq!(
        std::fs::read(d.path().join("delta/unit.head")).unwrap(),
        tail_head
    );
    assert!(!d.path().join("delta/video.bin").exists());
    assert_eq!(counts(), old_counts);
    assert!(c.read_library_catalog(&key).unwrap().is_none());
    let full = d.path().join("full");
    let before = server.state.lock().unwrap().get_body_bytes;
    let start = Instant::now();
    c.download_unit_dir("packed", &full, &key).unwrap();
    let full_get_ms = start.elapsed().as_millis();
    let full_get = server.state.lock().unwrap().get_body_bytes - before;
    assert_eq!(std::fs::read(full.join("unit.meta")).unwrap(), new_meta);
    assert_eq!(std::fs::read(full.join("unit.head")).unwrap(), new_head);
    assert_eq!(
        inventory_file("video.bin", &std::fs::read(full.join("video.bin")).unwrap()),
        inventory[2]
    );
    if media_size < 8 * 1024 * 1024 {
        let historical = d.path().join("historical");
        c.download_unit_revision("packed", &first.plan_id, &historical, &key)
            .unwrap();
        assert_eq!(
            std::fs::read(historical.join("unit.meta")).unwrap(),
            old_meta
        );
        assert_eq!(
            std::fs::read(historical.join("unit.head")).unwrap(),
            old_head
        );
    }
    // Remote old immutable prefix corruption must be visible in scrub and
    // fail a fresh independent full restore, not silently produce a unit.
    let path = paths
        .iter()
        .find(|p| {
            p.contains(
                &first
                    .files
                    .iter()
                    .find(|f| f.relative_path == "unit.meta")
                    .unwrap()
                    .file_plan_id,
            )
        })
        .unwrap()
        .clone();
    let saved = {
        let mut s = server.state.lock().unwrap();
        let v = s.files.get(&path).unwrap().clone();
        s.files.get_mut(&path).unwrap().0.truncate(8);
        v
    };
    assert!(!c.scrub_remote_unit("packed", &key).unwrap().healthy);
    let bad = d.path().join("bad");
    assert!(c.download_unit_dir("packed", &bad, &key).is_err());
    assert!(!bad.exists());
    server.state.lock().unwrap().files.insert(path, saved);
    // Actual native tombstone descriptor remains independently authenticated.
    let deleted = UnitTransportDescriptor {
        kind: UnitTransportKind::PackedV2,
        tombstone: true,
    };
    let third = c
        .upload_unit_inventory_typed(
            "packed",
            &source,
            &inventory,
            &options,
            &journal,
            Some(&second.plan_id),
            &deleted,
        )
        .unwrap();
    assert!(third.transport.as_ref().unwrap().tombstone);
    // Organization control is a distinct reserved unit, discovered without
    // needing any catalog; ordinary unit iteration never consumes it.
    let control = d.path().join("control");
    std::fs::create_dir(&control).unwrap();
    let body = b"self-contained organization control test bytes";
    std::fs::write(control.join("organization.control"), body).unwrap();
    let ctrl = UnitTransportDescriptor {
        kind: UnitTransportKind::OrganizationControl,
        tombstone: false,
    };
    let om = c
        .upload_unit_inventory_typed(
            ORGANIZATION_CONTROL_UNIT_ID,
            &control,
            &[inventory_file("organization.control", body)],
            &options,
            &d.path().join("org-journal"),
            None,
            &ctrl,
        )
        .unwrap();
    let discovery = c.list_remote_units(&key).unwrap();
    assert_eq!(discovery.units, vec![third.clone()]);
    assert_eq!(discovery.organization_control, Some(om.clone()));
    c.download_unit_dir(
        ORGANIZATION_CONTROL_UNIT_ID,
        &d.path().join("organization-recovered"),
        &key,
    )
    .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("organization-recovered/organization.control")).unwrap(),
        body
    );
    let metadata = litshop_sync::LibraryMetadataSnapshot {
        format_version: 1,
        content: serde_json::json!({"organization":"test"}),
    };
    let catalog = c
        .publish_library_catalog_with_control(
            &key,
            None,
            &[third],
            &["packed".into()],
            &metadata,
            &om,
        )
        .unwrap();
    assert_eq!(catalog.format_version, 3);
    assert_eq!(catalog.entries.len(), 1);
    assert_eq!(
        catalog.organization_control.as_ref().unwrap().unit_id,
        ORGANIZATION_CONTROL_UNIT_ID
    );
    let verified = c.open_library_catalog(None, &key).unwrap().unwrap();
    c.download_catalog_organization_control(&verified, &d.path().join("control-exact"), &key)
        .unwrap();
    eprintln!("Packed V2 media={} full_put={} delta_put={} full_ms={} delta_ms={} full_get={} delta_get={} full_get_ms={} sparse_ms={}, exact old metadata/media PUT/GET reuse",media_size,full_put,delta_put,full_ms,delta_ms,full_get,delta_get,full_get_ms,sparse_ms);
    assert!(full_put as f64 / delta_put as f64 > 10.0);
    assert!(full_get as f64 / delta_get as f64 > 10.0);
}

#[test]
fn packed_v2_independent_heads_append_delta_and_faults() {
    packed_transport_case(2 * 1024 * 1024);
}

#[test]
#[ignore = "large actual >64MiB packed transport benchmark"]
fn packed_v2_actual_64mib_media_append_faults() {
    packed_transport_case(64 * 1024 * 1024 + 123);
}

#[test]
fn coordinator_packed_suffix_and_control_catalogless_discovery() {
    use litshop_sync::{SyncLibrary, ORGANIZATION_CONTROL_UNIT_ID};
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [120; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let mut a = CoordinatorFixture::new(d.path(), "a");
    let mut b = CoordinatorFixture::new(d.path(), "b");
    a.control_enabled = true;
    b.control_enabled = true;
    a.metadata = Some(organization("base"));
    b.metadata = a.metadata.clone();
    a.make_unit("u", b"immutable", false);
    std::fs::write(a.unit_dir("u").join("unit.meta"), b"meta-base").unwrap();
    std::fs::write(a.unit_dir("u").join("unit.head"), b"receipt-base").unwrap();
    std::fs::write(a.unit_dir("u").join("video.bin"), vec![7u8; 1024 * 1024]).unwrap();
    let p = coordinator_preview(&c, &a, &key);
    coordinator_execute(&c, &mut a, &options, &p, &[]).unwrap();
    let first = c.read_library_catalog(&key).unwrap().unwrap();
    assert_eq!(first.format_version, 3);
    assert_eq!(
        first.organization_control.as_ref().unwrap().unit_id,
        ORGANIZATION_CONTROL_UNIT_ID
    );
    let p = coordinator_preview(&c, &b, &key);
    coordinator_execute(&c, &mut b, &options, &p, &[]).unwrap();
    assert_eq!(
        c.read_library_catalog(&key).unwrap().unwrap(),
        first,
        "read sync must not churn control/catalog"
    );
    let m = c.read_remote_unit_manifest("u", &key).unwrap().unwrap();
    let video = m
        .files
        .iter()
        .find(|f| f.relative_path == "video.bin")
        .unwrap();
    let path = format!(
        "/units/u/files/{}/000000000000.part.enc",
        video.file_plan_id
    );
    let counters = || {
        let s = server.state.lock().unwrap();
        (s.puts[&path], s.gets[&path])
    };
    let old = counters();
    std::fs::write(a.unit_dir("u").join("unit.meta"), b"meta-base;note").unwrap();
    std::fs::write(a.unit_dir("u").join("unit.head"), b"receipt-base;next").unwrap();
    a.metadata = Some(organization("changed"));
    let p = coordinator_preview(&c, &a, &key);
    server.state.lock().unwrap().fail_after_catalog_commit_get = true;
    assert!(coordinator_execute(&c, &mut a, &options, &p, &[]).is_err());
    coordinator_resume(&c, &mut a, &options).unwrap();
    let latest = c.read_library_catalog(&key).unwrap().unwrap();
    let p = coordinator_preview(&c, &b, &key);
    coordinator_execute(&c, &mut b, &options, &p, &[]).unwrap();
    assert_eq!(b.local_unit("u").unwrap(), a.local_unit("u").unwrap());
    assert_eq!(b.metadata, a.metadata);
    assert_eq!(
        counters(),
        old,
        "coordinator packed append must not GET/PUT unchanged media"
    );
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), latest);
    let p = coordinator_preview(&c, &a, &key);
    coordinator_execute(&c, &mut a, &options, &p, &[]).unwrap();
    assert_eq!(
        c.read_library_catalog(&key).unwrap().unwrap(),
        latest,
        "unchanged control no-op"
    );
    // Simulate loss of every catalog object, not merely hiding HEAD.
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    assert!(c.read_library_catalog(&key).unwrap().is_none());
    let discovery = c.list_remote_units(&key).unwrap();
    assert_eq!(discovery.units.len(), 1);
    assert!(discovery.organization_control.is_some());
    c.download_unit_dir("u", &d.path().join("independent-u"), &key)
        .unwrap();
    c.download_unit_dir(
        ORGANIZATION_CONTROL_UNIT_ID,
        &d.path().join("independent-org"),
        &key,
    )
    .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("independent-u/unit.meta")).unwrap(),
        b"meta-base;note"
    );
    assert_eq!(
        std::fs::read(d.path().join("independent-org/organization.control")).unwrap(),
        std::fs::read(a.root.join("retained-control")).unwrap()
    );
}

fn compaction_source_path(unit: &str, id: &litshop_sync::CompactionObjectId) -> String {
    match id {
        litshop_sync::CompactionObjectId::Chunk {
            file_plan_id,
            index,
            ..
        } => format!("/units/{unit}/files/{file_plan_id}/{index:012}.part.enc"),
        litshop_sync::CompactionObjectId::Manifest { plan_id, .. } => {
            format!("/units/{unit}/revisions/{plan_id}/manifest.enc")
        }
    }
}
fn packed_inventory_for_test(path: &std::path::Path) -> Vec<InventoryFile> {
    ["unit.meta", "unit.head", "video.bin"]
        .iter()
        .map(|name| inventory_file(name, &std::fs::read(path.join(name)).unwrap()))
        .collect()
}
fn packed_descriptor_for_test() -> litshop_sync::UnitTransportDescriptor {
    litshop_sync::UnitTransportDescriptor {
        kind: litshop_sync::UnitTransportKind::PackedV2,
        tombstone: false,
    }
}
fn compact_history_case(edits: usize) {
    use litshop_sync::DEFAULT_COMPACTION_CONTAINER_SIZE;
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.max_put_bytes = 100_000_000;
        s.clean_listing = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [121; 32];
    let options = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let media = vec![0x55u8; 1024 * 1024];
    std::fs::write(source.join("video.bin"), &media).unwrap();
    let mut meta = b"metadata-start".to_vec();
    let mut head = b"receipt-start".to_vec();
    std::fs::write(source.join("unit.meta"), &meta).unwrap();
    std::fs::write(source.join("unit.head"), &head).unwrap();
    let old_inventory = packed_inventory_for_test(&source);
    let journal = d.path().join("upload.enc");
    let desc = packed_descriptor_for_test();
    let initial = c
        .upload_unit_inventory_typed(
            "compact",
            &source,
            &old_inventory,
            &options,
            &journal,
            None,
            &desc,
        )
        .unwrap();
    let mut latest = initial.clone();
    let cat0 = c
        .publish_library_catalog(&key, None, &[initial.clone()], &[])
        .unwrap();
    let mut revisions = vec![(initial.clone(), meta.clone(), head.clone())];
    let video = initial
        .files
        .iter()
        .find(|f| f.relative_path == "video.bin")
        .unwrap();
    let video_path = format!(
        "/units/compact/files/{}/000000000000.part.enc",
        video.file_plan_id
    );
    for i in 0..edits {
        meta.extend_from_slice(format!(";note-{i:04}").as_bytes());
        head.extend_from_slice(format!(";receipt-{i:04}").as_bytes());
        std::fs::write(source.join("unit.meta"), &meta).unwrap();
        std::fs::write(source.join("unit.head"), &head).unwrap();
        latest = c
            .upload_unit_inventory_typed(
                "compact",
                &source,
                &packed_inventory_for_test(&source),
                &options,
                &journal,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        revisions.push((latest.clone(), meta.clone(), head.clone()));
    }
    let cat1 = c
        .publish_library_catalog(&key, Some(&cat0.catalog_id), &[latest.clone()], &[])
        .unwrap();
    let latest_inventory = packed_inventory_for_test(&source);
    let count_heads = || server.state.lock().unwrap().heads.values().sum::<usize>();
    let count_gets = || server.state.lock().unwrap().gets.values().sum::<usize>();
    let before_heads = count_heads();
    assert_eq!(
        c.upload_unit_inventory_typed(
            "compact",
            &source,
            &latest_inventory,
            &options,
            &journal,
            Some(&latest.plan_id),
            &desc
        )
        .unwrap(),
        latest
    );
    let uncompressed_heads = count_heads() - before_heads;
    // Compare exact historical read GET requests; count only successful GETs.
    let old_gets = count_gets();
    let old_get_bytes = server.state.lock().unwrap().get_body_bytes;
    for (n, expected) in revisions.iter().enumerate().step_by((edits / 4).max(1)) {
        c.download_unit_revision(
            "compact",
            &expected.0.plan_id,
            &d.path().join(format!("before-{n}")),
            &key,
        )
        .unwrap();
    }
    let uncompressed_gets = count_gets() - old_gets;
    let uncompressed_get_bytes = server.state.lock().unwrap().get_body_bytes - old_get_bytes;
    let (before_files, before_put, media_counts, before_deletes) = {
        let s = server.state.lock().unwrap();
        (
            s.files.len(),
            s.put_body_bytes,
            (s.puts[&video_path], s.gets[&video_path]),
            s.delete_paths.len(),
        )
    };
    let p = c
        .plan_unit_compaction("compact", &key, DEFAULT_COMPACTION_CONTAINER_SIZE)
        .unwrap();
    assert_eq!(p.historical_manifests, edits + 1);
    assert_eq!(p.candidates.len(), 3 * (edits + 1));
    assert_eq!(
        server.state.lock().unwrap().put_body_bytes,
        before_put,
        "dry-run plan must not write"
    );
    let compaction_journal = d.path().join("compaction.enc");
    // Fail all candidate container PUTs. Original HEAD and catalog stay exact.
    server.state.lock().unwrap().fail_storage_containers = true;
    assert!(c
        .execute_unit_compaction(&p, &key, &compaction_journal)
        .is_err());
    assert_eq!(
        c.read_remote_unit_manifest("compact", &key)
            .unwrap()
            .unwrap(),
        latest
    );
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), cat1);
    {
        let mut s = server.state.lock().unwrap();
        s.fail_storage_containers = false;
        s.fail_after_storage_commit_get = true;
    }
    assert!(
        c.execute_unit_compaction(&p, &key, &compaction_journal)
            .is_err(),
        "lost STORAGEHEAD ACK must retain durable transaction"
    );
    // Then lose the exact version gate ACK too. Both effects are recoverable.
    server.state.lock().unwrap().fail_after_unit_commit_get = true;
    assert!(c
        .execute_unit_compaction(&p, &key, &compaction_journal)
        .is_err());
    let r = c
        .execute_unit_compaction(&p, &key, &compaction_journal)
        .unwrap();
    assert!(r.resumed && r.directory_version_gated);
    assert_eq!(r.deleted_objects, 0);
    assert_eq!(r.relocated_objects, p.candidates.len());
    assert_eq!(
        c.read_remote_unit_manifest("compact", &key)
            .unwrap()
            .unwrap(),
        latest,
        "relocation must not rewrite original manifest/plan"
    );
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), cat1);
    let (after_files, delta_put, media_after, containers_put, delete_paths) = {
        let s = server.state.lock().unwrap();
        (
            s.files.len(),
            s.put_body_bytes - before_put,
            (s.puts[&video_path], s.gets[&video_path]),
            s.puts
                .iter()
                .filter(|(k, _)| k.contains("/storage/v3/containers/"))
                .map(|(_, v)| *v)
                .sum::<usize>(),
            s.delete_paths.clone(),
        )
    };
    assert_eq!(
        media_after, media_counts,
        "compaction must never fetch/upload media"
    );
    // No data deletion, only existing capability probe scratch may be removed.
    assert!(delete_paths
        .iter()
        .skip(before_deletes)
        .all(|p| p.starts_with("/lit-sync-capability-probes/")));
    assert_eq!(
        containers_put, r.new_containers,
        "resume must not PUT containers twice"
    );
    assert_eq!(
        after_files,
        before_files + r.new_containers + 2,
        "phase A duplicates: containers + map + STORAGEHEAD"
    );
    // Verify old client Head v1 gate behavior on actual authenticated bytes.
    {
        use chacha20poly1305::{
            aead::{Aead, KeyInit, Payload},
            XChaCha20Poly1305, XNonce,
        };
        let s = server.state.lock().unwrap();
        let encrypted = &s.files["/units/compact/DIRHEAD.enc"].0;
        let plain = XChaCha20Poly1305::new((&key).into())
            .decrypt(
                XNonce::from_slice(&encrypted[..24]),
                Payload {
                    msg: &encrypted[24..],
                    aad: b"lit-sync/v1/compact/DIRECTORY-HEAD",
                },
            )
            .unwrap();
        let old: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_ne!(
            old["format_version"], 1,
            "frozen old Head::validate requires version 1"
        );
    }
    let i = c.inspect_unit_compaction("compact", &key).unwrap();
    assert!(i.map_and_containers_healthy && i.originals_intact);
    assert_eq!(i.checked_records, p.candidates.len());
    let before_heads = count_heads();
    assert_eq!(
        c.upload_unit_inventory_typed(
            "compact",
            &source,
            &latest_inventory,
            &options,
            &journal,
            Some(&latest.plan_id),
            &desc
        )
        .unwrap(),
        latest
    );
    let compact_heads = count_heads() - before_heads;
    assert!(
        compact_heads < uncompressed_heads,
        "mapped fast validation must reduce repeated HEADs"
    );
    let old_gets = count_gets();
    let old_get_bytes = server.state.lock().unwrap().get_body_bytes;
    for (n, expected) in revisions.iter().enumerate().step_by((edits / 4).max(1)) {
        c.download_unit_revision(
            "compact",
            &expected.0.plan_id,
            &d.path().join(format!("after-{n}")),
            &key,
        )
        .unwrap();
        assert_eq!(
            std::fs::read(d.path().join(format!("after-{n}/unit.meta"))).unwrap(),
            expected.1
        );
    }
    let compact_gets = count_gets() - old_gets;
    let compact_get_bytes = server.state.lock().unwrap().get_body_bytes - old_get_bytes;
    // Hide original paths ONLY inside the synthetic fault fixture. Real
    // client compaction never calls DELETE for these objects.
    let removed = {
        let mut s = server.state.lock().unwrap();
        p.candidates
            .iter()
            .map(|a| {
                let path = compaction_source_path("compact", &a.object);
                let content = s.files.remove(&path).unwrap();
                (path, content)
            })
            .collect::<Vec<_>>()
    };
    let synthetic_hidden_files = server.state.lock().unwrap().files.len();
    assert_eq!(synthetic_hidden_files, after_files - removed.len());
    let verified = c
        .open_library_catalog(Some(&cat0.catalog_id), &key)
        .unwrap()
        .unwrap();
    c.download_catalog_unit(
        &verified,
        "compact",
        &d.path().join("old-catalog"),
        &key,
        false,
    )
    .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("old-catalog/unit.meta")).unwrap(),
        revisions[0].1
    );
    let verified = c
        .open_library_catalog(Some(&cat1.catalog_id), &key)
        .unwrap()
        .unwrap();
    c.download_catalog_unit(
        &verified,
        "compact",
        &d.path().join("latest-catalog"),
        &key,
        false,
    )
    .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("latest-catalog/unit.meta")).unwrap(),
        meta
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    assert!(c.read_library_catalog(&key).unwrap().is_none());
    let independent = DavClient::new(&server.addr, None, None).unwrap();
    let discovered = independent.list_remote_units(&key).unwrap();
    assert_eq!(discovered.units, vec![latest.clone()]);
    let full = d.path().join("independent");
    independent
        .download_unit_dir("compact", &full, &key)
        .unwrap();
    assert_eq!(std::fs::read(full.join("unit.meta")).unwrap(), meta);
    assert_eq!(std::fs::read(full.join("unit.head")).unwrap(), head);
    assert_eq!(std::fs::read(full.join("video.bin")).unwrap(), media);
    let historical = d.path().join("independent-old");
    independent
        .download_unit_revision("compact", &initial.plan_id, &historical, &key)
        .unwrap();
    assert_eq!(
        std::fs::read(historical.join("unit.meta")).unwrap(),
        revisions[0].1
    );
    let sparse = d.path().join("independent-delta");
    let before_media = server.state.lock().unwrap().gets[&video_path];
    let (actual, offsets) = independent
        .download_packed_unit_delta("compact", &initial.plan_id, &sparse, &key, &old_inventory)
        .unwrap();
    assert_eq!(actual, latest);
    assert_eq!(
        std::fs::read(sparse.join("unit.meta")).unwrap(),
        &meta[offsets["unit.meta"] as usize..]
    );
    assert!(!sparse.join("video.bin").exists());
    assert_eq!(server.state.lock().unwrap().gets[&video_path], before_media);
    let scrub = independent.scrub_remote_unit("compact", &key).unwrap();
    assert!(scrub.healthy);
    assert!(scrub
        .files
        .iter()
        .filter(|f| f.relative_path != "video.bin")
        .all(|f| f.relocated_chunks > 0));
    let i = independent
        .inspect_unit_compaction("compact", &key)
        .unwrap();
    assert!(i.map_and_containers_healthy && !i.originals_intact);
    // The next native append must reuse relocated prefixes and not
    // downgrade the gated HEAD, even with old original paths hidden.
    meta.extend_from_slice(b";after-compaction");
    head.extend_from_slice(b";new-receipt");
    std::fs::write(source.join("unit.meta"), &meta).unwrap();
    std::fs::write(source.join("unit.head"), &head).unwrap();
    let new = independent
        .upload_unit_inventory_typed(
            "compact",
            &source,
            &packed_inventory_for_test(&source),
            &options,
            &journal,
            Some(&latest.plan_id),
            &desc,
        )
        .unwrap();
    assert_eq!(new.parent_plan_id.as_deref(), Some(latest.plan_id.as_str()));
    assert_eq!(
        server.state.lock().unwrap().gets[&video_path],
        before_media + 1 /* scrub media only */
    );
    assert!(
        independent
            .inspect_unit_compaction("compact", &key)
            .unwrap()
            .directory_version_gated
    );
    let second_plan = independent
        .plan_unit_compaction("compact", &key, DEFAULT_COMPACTION_CONTAINER_SIZE)
        .unwrap();
    assert_eq!(second_plan.mapped_objects, p.candidates.len());
    assert_eq!(second_plan.candidates.len(), 3);
    let second = independent
        .execute_unit_compaction(&second_plan, &key, &d.path().join("second-compact"))
        .unwrap();
    assert_eq!(second.total_mapped_objects, p.candidates.len() + 3);
    // Corrupt container with same validator: fail closed, no partial exposed.
    let (container_path, saved) = {
        let mut s = server.state.lock().unwrap();
        let path = s
            .files
            .keys()
            .find(|k| k.contains("/storage/v3/containers/"))
            .unwrap()
            .clone();
        let saved = s.files[&path].clone();
        s.files.get_mut(&path).unwrap().0[0] ^= 1;
        (path, saved)
    };
    let bad = d.path().join("damaged");
    assert!(independent
        .download_unit_dir("compact", &bad, &key)
        .is_err());
    assert!(!bad.exists());
    assert!(
        !independent
            .inspect_unit_compaction("compact", &key)
            .unwrap()
            .map_and_containers_healthy
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(container_path, saved);
    // Restore all synthetic hidden sources; any originals remain exact.
    for (path, data) in removed {
        server.state.lock().unwrap().files.insert(path, data);
    }
    assert!(
        independent
            .inspect_unit_compaction("compact", &key)
            .unwrap()
            .originals_intact
    );
    eprintln!("V3 compaction edits={edits} original_physical_files={before_files} phase_A_physical_files={after_files} synthetic_hidden_original_files={synthetic_hidden_files} relocated_objects={} new_containers={} duplicated_bytes={} compaction_put_body={} HEAD_noop_before={uncompressed_heads} HEAD_noop_after={compact_heads} historical_GET_before={uncompressed_gets} historical_GET_after={compact_gets} historical_GET_body_before={uncompressed_get_bytes} historical_GET_body_after={compact_get_bytes}; no production deletes",r.relocated_objects,r.new_containers,r.duplicated_ciphertext_bytes,delta_put);
}

#[test]
fn relocation_v3_history_faults_and_independent_restore() {
    compact_history_case(12);
}

#[test]
#[ignore = "actual 100 immediately-synchronized metadata edits compaction benchmark"]
fn relocation_v3_actual_100_edits_inventory_benchmark() {
    compact_history_case(100);
}

#[test]
fn relocation_v3_stale_plan_413_split_and_corrupt_map() {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [122; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let options = SyncOptions::new(key);
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("video.bin"), b"immutable").unwrap();
    let journal = d.path().join("upload");
    let desc = packed_descriptor_for_test();
    let mut previous = None;
    for n in 0..5 {
        std::fs::write(source.join("unit.meta"), vec![b'm'; 50 + n]).unwrap();
        std::fs::write(source.join("unit.head"), vec![b'h'; 20 + n]).unwrap();
        let m = c
            .upload_unit_inventory_typed(
                "split",
                &source,
                &packed_inventory_for_test(&source),
                &options,
                &journal,
                previous.as_deref(),
                &desc,
            )
            .unwrap();
        previous = Some(m.plan_id);
    }
    let stale = c.plan_unit_compaction("split", &key, 64 * 1024).unwrap();
    std::fs::write(source.join("unit.meta"), vec![b'm'; 60]).unwrap();
    std::fs::write(source.join("unit.head"), vec![b'h'; 30]).unwrap();
    let latest = c
        .upload_unit_inventory_typed(
            "split",
            &source,
            &packed_inventory_for_test(&source),
            &options,
            &journal,
            previous.as_deref(),
            &desc,
        )
        .unwrap();
    assert!(c
        .execute_unit_compaction(&stale, &key, &d.path().join("stale"))
        .is_err());
    assert!(server
        .state
        .lock()
        .unwrap()
        .files
        .keys()
        .all(|p| !p.contains("/storage/v3/")));
    let p = c.plan_unit_compaction("split", &key, 64 * 1024).unwrap();
    let limit = p
        .candidates
        .iter()
        .map(|a| a.wire_bytes as usize)
        .max()
        .unwrap()
        + 128;
    assert!(p.candidate_wire_bytes > limit as u64);
    server.state.lock().unwrap().container_put_limit = Some(limit);
    let r = c
        .execute_unit_compaction(&p, &key, &d.path().join("relocate"))
        .unwrap();
    assert!(r.new_containers > p.estimated_new_containers);
    assert!(server.state.lock().unwrap().rejected > 0);
    assert!(server
        .state
        .lock()
        .unwrap()
        .files
        .iter()
        .filter(|(p, _)| p.contains("/storage/v3/containers/"))
        .all(|(_, v)| v.0.len() <= limit));
    let path = format!(
        "/units/split/storage/v3/maps/{}",
        r.storage_generation.unwrap()
    );
    let saved = {
        let mut s = server.state.lock().unwrap();
        let old = s.files[&path].clone();
        s.files.get_mut(&path).unwrap().0[5] ^= 1;
        old
    };
    assert!(
        c.read_remote_unit_manifest("split", &key).is_err(),
        "corrupt authenticated map cannot silently fall back"
    );
    assert!(c
        .download_unit_dir("split", &d.path().join("bad"), &key)
        .is_err());
    assert!(!d.path().join("bad").exists());
    server.state.lock().unwrap().files.insert(path, saved);
    assert_eq!(
        c.read_remote_unit_manifest("split", &key).unwrap().unwrap(),
        latest
    );
    assert!(
        c.inspect_unit_compaction("split", &key)
            .unwrap()
            .map_and_containers_healthy
    );
}

#[test]
#[ignore = "subprocess compaction crash worker"]
fn relocation_v3_crash_worker() {
    let root = std::path::PathBuf::from(
        std::env::var_os("LIT_COMPACT_CRASH_ROOT").expect("isolated fixture root"),
    );
    let c = DavClient::new(&std::env::var("LIT_COMPACT_CRASH_URL").unwrap(), None, None).unwrap();
    let p: litshop_sync::UnitCompactionPlan =
        serde_json::from_slice(&std::fs::read(root.join("approved.json")).unwrap()).unwrap();
    // Parent kills this process after first immutable container appears.
    let _ = c.execute_unit_compaction(&p, &[123; 32], &root.join("compact.enc"));
}

#[test]
fn relocation_v3_actual_process_kill_and_resume() {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [123; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"original metadata").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"immutable").unwrap();
    let latest = c
        .upload_unit_inventory_typed(
            "kill",
            &source,
            &packed_inventory_for_test(&source),
            &SyncOptions::new(key),
            &d.path().join("up"),
            None,
            &packed_descriptor_for_test(),
        )
        .unwrap();
    let p = c.plan_unit_compaction("kill", &key, 64 * 1024).unwrap();
    std::fs::write(
        d.path().join("approved.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    server.state.lock().unwrap().fail_storage_map = true;
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "relocation_v3_crash_worker",
            "--ignored",
            "--nocapture",
        ])
        .env("LIT_COMPACT_CRASH_ROOT", d.path())
        .env("LIT_COMPACT_CRASH_URL", &server.addr)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if server
            .state
            .lock()
            .unwrap()
            .files
            .keys()
            .any(|p| p.contains("/storage/v3/containers/"))
        {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("worker exited before container PUT: {status}");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("compaction child failed to reach durable boundary");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert_eq!(
        c.read_remote_unit_manifest("kill", &key).unwrap().unwrap(),
        latest
    );
    server.state.lock().unwrap().fail_storage_map = false;
    let r = c
        .execute_unit_compaction(&p, &key, &d.path().join("compact.enc"))
        .unwrap();
    assert!(r.resumed && r.directory_version_gated);
    assert_eq!(
        server
            .state
            .lock()
            .unwrap()
            .puts
            .iter()
            .filter(|(p, _)| p.contains("/storage/v3/containers/"))
            .map(|(_, n)| *n)
            .sum::<usize>(),
        r.new_containers
    );
    c.download_unit_dir("kill", &d.path().join("restored"), &key)
        .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("restored/unit.meta")).unwrap(),
        b"original metadata"
    );
}

#[test]
#[ignore = "actual >64MiB media independent V3 relocation test"]
fn relocation_v3_actual_64mib_media_untouched() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.max_put_bytes = 100_000_000;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [124; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let media = vec![0x39u8; 64 * 1024 * 1024 + 123];
    std::fs::write(source.join("video.bin"), &media).unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    let desc = packed_descriptor_for_test();
    let options = SyncOptions::new(key);
    let old_inventory = packed_inventory_for_test(&source);
    let initial = c
        .upload_unit_inventory_typed(
            "big-v3",
            &source,
            &old_inventory,
            &options,
            &d.path().join("upload"),
            None,
            &desc,
        )
        .unwrap();
    let video = initial
        .files
        .iter()
        .find(|f| f.relative_path == "video.bin")
        .unwrap();
    assert_eq!(video.chunks.len(), 2);
    let media_paths = video
        .chunks
        .iter()
        .map(|ch| {
            format!(
                "/units/big-v3/files/{}/{:012}.part.enc",
                video.file_plan_id, ch.index
            )
        })
        .collect::<Vec<_>>();
    let counters = || {
        let s = server.state.lock().unwrap();
        media_paths
            .iter()
            .map(|p| (s.puts[p], s.gets[p]))
            .collect::<Vec<_>>()
    };
    let old_counts = counters();
    std::fs::write(source.join("unit.meta"), b"metadata;new note").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt;next").unwrap();
    let latest = c
        .upload_unit_inventory_typed(
            "big-v3",
            &source,
            &packed_inventory_for_test(&source),
            &options,
            &d.path().join("upload"),
            Some(&initial.plan_id),
            &desc,
        )
        .unwrap();
    let p = c
        .plan_unit_compaction("big-v3", &key, litshop_sync::DEFAULT_COMPACTION_CONTAINER_SIZE)
        .unwrap();
    let start = Instant::now();
    let r = c
        .execute_unit_compaction(&p, &key, &d.path().join("compact"))
        .unwrap();
    assert_eq!(
        counters(),
        old_counts,
        "V3 compaction must not GET/PUT unchanged >64MiB media"
    );
    assert_eq!(r.deleted_objects, 0);
    assert_eq!(p.untouched_media_objects, 2);
    let delta = d.path().join("delta");
    let (manifest, _) = c
        .download_packed_unit_delta("big-v3", &initial.plan_id, &delta, &key, &old_inventory)
        .unwrap();
    assert_eq!(manifest, latest);
    assert_eq!(
        std::fs::read(delta.join("unit.meta")).unwrap(),
        b";new note"
    );
    assert!(!delta.join("video.bin").exists());
    assert_eq!(counters(), old_counts);
    // Fault simulation only in isolated fixture: hide relocated source paths.
    {
        let mut s = server.state.lock().unwrap();
        for a in &p.candidates {
            s.files
                .remove(&compaction_source_path("big-v3", &a.object))
                .unwrap();
        }
    }
    let restored = d.path().join("independent");
    c.download_unit_dir("big-v3", &restored, &key).unwrap();
    assert_eq!(std::fs::read(restored.join("video.bin")).unwrap(), media);
    assert_eq!(
        std::fs::read(restored.join("unit.meta")).unwrap(),
        b"metadata;new note"
    );
    eprintln!("V3 >64MiB media={} bytes, candidate objects={}, duplicated compact ciphertext={}B, containers={}, compaction+independent delta/full restore ms={}, unchanged media PUT/GET zero during compaction/delta",media.len(),r.relocated_objects,r.duplicated_ciphertext_bytes,r.new_containers,start.elapsed().as_millis());
}

/// Run only against an isolated empty strong-validator real server root.
#[test]
#[ignore = "requires isolated real WebDAV server"]
fn real_webdav_relocation_v3_roundtrip() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated real WebDAV URL");
    let c = DavClient::new(&url, None, None).unwrap();
    let key = [125; 32];
    let options = SyncOptions::new(key);
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("video.bin"), b"immutable media").unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    let desc = packed_descriptor_for_test();
    let prior = packed_inventory_for_test(&source);
    let initial = c
        .upload_unit_inventory_typed(
            "real-v3",
            &source,
            &prior,
            &options,
            &d.path().join("upload"),
            None,
            &desc,
        )
        .unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata;append").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt;next").unwrap();
    let latest = c
        .upload_unit_inventory_typed(
            "real-v3",
            &source,
            &packed_inventory_for_test(&source),
            &options,
            &d.path().join("upload"),
            Some(&initial.plan_id),
            &desc,
        )
        .unwrap();
    let p = c.plan_unit_compaction("real-v3", &key, 64 * 1024).unwrap();
    let report = c
        .execute_unit_compaction(&p, &key, &d.path().join("compaction"))
        .unwrap();
    assert!(report.directory_version_gated && report.deleted_objects == 0);
    let i = c.inspect_unit_compaction("real-v3", &key).unwrap();
    assert!(i.originals_intact && i.map_and_containers_healthy);
    let recovered = d.path().join("full");
    c.download_unit_dir("real-v3", &recovered, &key).unwrap();
    assert_eq!(
        std::fs::read(recovered.join("unit.meta")).unwrap(),
        b"metadata;append"
    );
    let historical = d.path().join("historical");
    c.download_unit_revision("real-v3", &initial.plan_id, &historical, &key)
        .unwrap();
    assert_eq!(
        std::fs::read(historical.join("unit.meta")).unwrap(),
        b"metadata"
    );
    let delta = d.path().join("delta");
    let (actual, _) = c
        .download_packed_unit_delta("real-v3", &initial.plan_id, &delta, &key, &prior)
        .unwrap();
    assert_eq!(actual, latest);
    assert_eq!(std::fs::read(delta.join("unit.meta")).unwrap(), b";append");
    assert!(c.scrub_remote_unit("real-v3", &key).unwrap().healthy);
    assert!(c.read_library_catalog(&key).unwrap().is_none());
    if let Some(old) = std::env::var_os("LIT_OLD_V2_CLI") {
        let preview = std::process::Command::new(&old)
            .args(["dav-recover-all", "--url", &url, "--library"])
            .arg(d.path().join("old-client-fresh"))
            .env("LIT_DAV_KEY", hex::encode(key))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&preview.stdout),
            String::from_utf8_lossy(&preview.stderr)
        );
        assert!(
            text.contains("unsupported HEAD version"),
            "old CLI did not identify incompatible V3 gate: {text}"
        );
        let output = std::process::Command::new(&old)
            .args(["dav-recover-all", "--url", &url, "--execute", "--library"])
            .arg(d.path().join("old-client-fresh"))
            .env("LIT_DAV_KEY", hex::encode(key))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !output.status.success(),
            "frozen old CLI unexpectedly accepted new gate: {text}"
        );
        assert!(
            text.contains("remote discovery incomplete"),
            "old CLI rejected for wrong reason: {text}"
        );
        eprintln!("frozen older V2 CLI preview explicitly reports unsupported HEAD version and execute refuses incomplete discovery");
    }
}

#[test]
fn reclaim_exact_duplicates_backs_up_history_and_resumes_lost_delete_ack() {
    use litshop_sync::{restore_unit_reclaim_backup, verify_unit_reclaim_backup};
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.allow_reclaim_delete = true;
        s.clean_listing = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [134; 32];
    let options = SyncOptions::new(key);
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("video.bin"), b"unaltered media").unwrap();
    std::fs::write(source.join("unit.meta"), vec![42; 300_000]).unwrap();
    std::fs::write(source.join("unit.head"), b"head").unwrap();
    let prior = packed_inventory_for_test(&source);
    let upload = d.path().join("upload");
    let desc = packed_descriptor_for_test();
    let a = client
        .upload_unit_inventory_typed("reclaim", &source, &prior, &options, &upload, None, &desc)
        .unwrap();
    let cat = client
        .publish_library_catalog(&key, None, &[a.clone()], &[])
        .unwrap();
    let mut meta = std::fs::read(source.join("unit.meta")).unwrap();
    meta.extend_from_slice(b"second edit");
    std::fs::write(source.join("unit.meta"), &meta).unwrap();
    std::fs::write(source.join("unit.head"), b"head;next").unwrap();
    let b = client
        .upload_unit_inventory_typed(
            "reclaim",
            &source,
            &packed_inventory_for_test(&source),
            &options,
            &upload,
            Some(&a.plan_id),
            &desc,
        )
        .unwrap();
    let compact = client
        .plan_unit_compaction("reclaim", &key, 1024 * 1024)
        .unwrap();
    client
        .execute_unit_compaction(&compact, &key, &d.path().join("compact"))
        .unwrap();
    let p = client.plan_unit_reclaim("reclaim", &key).unwrap();
    let expected_paths = p
        .candidates
        .iter()
        .map(|c| compaction_source_path("reclaim", &c.object))
        .collect::<std::collections::BTreeSet<_>>();
    let count_before = server.state.lock().unwrap().files.len();
    let backup = d.path().join("backup");
    let journal = d.path().join("reclaim-journal.enc");
    // No confirmation, no backup, unsafe provider all fail with no real deletes.
    assert!(client
        .execute_unit_reclaim(&p, &key, &backup, &journal, false)
        .is_err());
    assert!(client
        .execute_unit_reclaim(&p, &key, &backup, &journal, true)
        .is_err());
    let receipt = client
        .create_unit_reclaim_backup(&p, &key, &backup)
        .unwrap();
    assert_eq!(receipt.verified_revisions, 2);
    assert_eq!(
        litshop_sync::read_unit_reclaim_backup_plan(&key, &backup).unwrap(),
        p
    );
    assert_eq!(
        verify_unit_reclaim_backup(&p, &key, &backup).unwrap(),
        receipt
    );
    let restored = d.path().join("offline-older");
    assert_eq!(
        restore_unit_reclaim_backup(&p, &key, &backup, &a.plan_id, &restored).unwrap(),
        a
    );
    assert_eq!(
        std::fs::read(restored.join("unit.meta")).unwrap(),
        vec![42; 300_000]
    );
    assert_eq!(
        std::fs::read(restored.join("video.bin")).unwrap(),
        b"unaltered media"
    );
    // A same-length tampered local backup is no proof.
    let file = std::fs::read_dir(backup.join("objects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let saved = std::fs::read(&file).unwrap();
    let mut corrupt = saved.clone();
    corrupt[0] ^= 1;
    std::fs::write(&file, corrupt).unwrap();
    assert!(client
        .execute_unit_reclaim(&p, &key, &backup, &journal, true)
        .is_err());
    std::fs::write(&file, saved).unwrap();
    server.state.lock().unwrap().ignore_delete_condition = true;
    assert!(client
        .execute_unit_reclaim(&p, &key, &backup, &journal, true)
        .is_err());
    assert!(expected_paths.iter().all(|path| server
        .state
        .lock()
        .unwrap()
        .files
        .contains_key(path)));
    server.state.lock().unwrap().ignore_delete_condition = false;
    server.state.lock().unwrap().fail_after_reclaim_delete_head = true;
    assert!(client
        .execute_unit_reclaim(&p, &key, &backup, &journal, true)
        .is_err());
    assert!(journal.exists());
    let absent = expected_paths
        .iter()
        .filter(|path| !server.state.lock().unwrap().files.contains_key(*path))
        .count();
    assert_eq!(absent, 1);
    // Reader is usable while transaction incomplete, old catalog pins exact manifest.
    let in_flight = d.path().join("in-flight");
    client
        .download_unit_revision("reclaim", &a.plan_id, &in_flight, &key)
        .unwrap();
    let done = client
        .execute_unit_reclaim(&p, &key, &backup, &journal, true)
        .unwrap();
    assert!(done.resumed);
    assert_eq!(done.deleted_objects, expected_paths.len());
    let count_after = server.state.lock().unwrap().files.len();
    let actual_paths = server
        .state
        .lock()
        .unwrap()
        .delete_paths
        .iter()
        .filter(|path| path.starts_with("/units/"))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(actual_paths, expected_paths);
    assert_eq!(count_before - count_after, expected_paths.len());
    assert_eq!(client.read_library_catalog(&key).unwrap().unwrap(), cat);
    let historical = d.path().join("historical");
    let verified = client
        .open_library_catalog(Some(&cat.catalog_id), &key)
        .unwrap()
        .unwrap();
    client
        .download_catalog_unit(&verified, "reclaim", &historical, &key, false)
        .unwrap();
    assert_eq!(
        std::fs::read(historical.join("unit.meta")).unwrap(),
        vec![42; 300_000]
    );
    // Remove catalog fixture only: independent no-catalog recovery is intact.
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|path, _| !path.starts_with("/catalog/"));
    let latest = d.path().join("latest");
    assert_eq!(
        client.download_unit_dir("reclaim", &latest, &key).unwrap(),
        b
    );
    assert_eq!(std::fs::read(latest.join("unit.meta")).unwrap(), meta);
    assert!(client.scrub_remote_unit("reclaim", &key).unwrap().healthy);
    assert!(client
        .plan_unit_reclaim("reclaim", &key)
        .unwrap()
        .candidates
        .is_empty());
    // Exact bounded Range and strict malformed/corrupt response behavior.
    server.state.lock().unwrap().range_mode = 1;
    let before = server.state.lock().unwrap().range_requests;
    let r = d.path().join("range-read");
    client
        .download_unit_revision("reclaim", &a.plan_id, &r, &key)
        .unwrap();
    assert!(server.state.lock().unwrap().range_requests > before);
    assert!(server.state.lock().unwrap().range_body_bytes > 0);
    for mode in [2, 3] {
        server.state.lock().unwrap().range_mode = mode;
        assert!(client
            .download_unit_revision(
                "reclaim",
                &a.plan_id,
                &d.path().join(format!("bad-range-{mode}")),
                &key
            )
            .is_err());
    }
    server.state.lock().unwrap().range_mode = 0;
    client
        .download_unit_revision("reclaim", &a.plan_id, &d.path().join("fallback"), &key)
        .unwrap();
    eprintln!("Phase B actual remote files {count_before}->{count_after}; removed {} exact duplicate original objects, {} wire bytes; {} offline verified revisions and {} ciphertext objects; lost DELETE ACK resumed, history/catalog+no-catalog restore, valid/malformed/corrupt/200 Range tests",done.deleted_objects,done.reclaimed_ciphertext_bytes,receipt.verified_revisions,receipt.verified_objects);
}

/// Isolated disposable genuine WebDAV provider only; never supply user URL.
#[test]
#[ignore = "requires isolated real WebDAV server"]
fn real_webdav_reclaim_verified_duplicates() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated real WebDAV URL required");
    assert!(
        url.starts_with("http://127.0.0.1:"),
        "destructive test restricted to local isolated server"
    );
    let c = DavClient::new(&url, None, None).unwrap();
    let key = [135; 32];
    let opts = SyncOptions::new(key);
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("video.bin"), b"video").unwrap();
    std::fs::write(source.join("unit.meta"), vec![0x44; 300_000]).unwrap();
    std::fs::write(source.join("unit.head"), b"head").unwrap();
    let desc = packed_descriptor_for_test();
    let journal = d.path().join("upload");
    let a = c
        .upload_unit_inventory_typed(
            "real-reclaim",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            None,
            &desc,
        )
        .unwrap();
    let mut meta = std::fs::read(source.join("unit.meta")).unwrap();
    meta.extend_from_slice(b"next");
    std::fs::write(source.join("unit.meta"), &meta).unwrap();
    std::fs::write(source.join("unit.head"), b"head-next").unwrap();
    let b = c
        .upload_unit_inventory_typed(
            "real-reclaim",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            Some(&a.plan_id),
            &desc,
        )
        .unwrap();
    let p = c
        .plan_unit_compaction("real-reclaim", &key, 1024 * 1024)
        .unwrap();
    c.execute_unit_compaction(&p, &key, &d.path().join("compact"))
        .unwrap();
    let p = c.plan_unit_reclaim("real-reclaim", &key).unwrap();
    let backup = d.path().join("backup");
    c.create_unit_reclaim_backup(&p, &key, &backup).unwrap();
    let result = c.execute_unit_reclaim(&p, &key, &backup, &d.path().join("reclaim"), true);
    if std::env::var_os("LIT_REAL_RECLAIM_EXPECT_UNSAFE").is_some() {
        let err = result.unwrap_err();
        assert!(
            c.inspect_unit_compaction("real-reclaim", &key)
                .unwrap()
                .originals_intact
        );
        eprintln!("real WebDAV rejected conditional DELETE, originals retained: {err:#}");
        return;
    }
    let report = result.unwrap();
    assert_eq!(report.deleted_objects, p.candidates.len());
    assert!(c
        .plan_unit_reclaim("real-reclaim", &key)
        .unwrap()
        .candidates
        .is_empty());
    assert_eq!(
        c.download_unit_revision("real-reclaim", &a.plan_id, &d.path().join("older"), &key)
            .unwrap(),
        a
    );
    assert_eq!(
        c.download_unit_dir("real-reclaim", &d.path().join("latest"), &key)
            .unwrap(),
        b
    );
    assert!(c.scrub_remote_unit("real-reclaim", &key).unwrap().healthy);
    assert!(c.read_library_catalog(&key).unwrap().is_none());
    eprintln!("real isolated WebDAV conditional DELETE accepted, actual {} duplicate objects reclaimed; old and new exact history recovered",report.deleted_objects);
}

/// Aggregate metadata (not media) exceeds CF 100,000,000 wire cap while
/// each published original segment/container obeys it. Slow real AEAD test.
#[test]
#[ignore = "large actual metadata transfers and hashing"]
fn relocation_v3_actual_metadata_over_100mb_capped_with_offline_writer() {
    use std::io::Write;
    let start = Instant::now();
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.max_put_bytes = 100_000_000;
        s.clean_listing = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [137; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("video.bin"), vec![0x55; 1024 * 1024]).unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    let desc = packed_descriptor_for_test();
    let upload = d.path().join("upload");
    let initial = c
        .upload_unit_inventory_typed(
            "cf-meta",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &upload,
            None,
            &desc,
        )
        .unwrap();
    let cat = c
        .publish_library_catalog(&key, None, &[initial.clone()], &[])
        .unwrap();
    let mut latest = initial.clone();
    let video = &initial
        .files
        .iter()
        .find(|f| f.relative_path == "video.bin")
        .unwrap()
        .file_plan_id;
    let media_path = format!("/units/cf-meta/files/{video}/000000000000.part.enc");
    let media_counts = {
        let s = server.state.lock().unwrap();
        (s.puts[&media_path], s.gets[&media_path])
    };
    for i in 0..4 {
        let bytes = vec![(0x31 + i) as u8; 26 * 1024 * 1024];
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(&bytes)
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(&[i as u8])
            .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                "cf-meta",
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &upload,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        eprintln!(
            "aggregate metadata append {}/4, elapsed={}s",
            i + 1,
            start.elapsed().as_secs()
        );
    }
    let prior = packed_inventory_for_test(&source);
    let offline = d.path().join("offline-stage");
    std::fs::create_dir(&offline).unwrap();
    for file in ["unit.meta", "unit.head", "video.bin"] {
        std::fs::copy(source.join(file), offline.join(file)).unwrap();
    }
    std::fs::OpenOptions::new()
        .append(true)
        .open(offline.join("unit.meta"))
        .unwrap()
        .write_all(b"offline UNSYNCED edit")
        .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(offline.join("unit.head"))
        .unwrap()
        .write_all(b"x")
        .unwrap();
    let offline_inv = packed_inventory_for_test(&offline);
    let offline_j = d.path().join("offline-journal");
    server.state.lock().unwrap().fail_directory_parts = true;
    assert!(c
        .upload_unit_inventory_typed(
            "cf-meta",
            &offline,
            &offline_inv,
            &opts,
            &offline_j,
            Some(&latest.plan_id),
            &desc
        )
        .is_err());
    assert!(offline_j.exists());
    server.state.lock().unwrap().fail_directory_parts = false;
    let plan = c
        .plan_unit_compaction("cf-meta", &key, 64 * 1024 * 1024)
        .unwrap();
    assert!(
        plan.candidate_wire_bytes > 100_000_000,
        "must be actual aggregated eligible metadata, not media"
    );
    eprintln!(
        "eligible actual metadata+history wire bytes={}, {} records",
        plan.candidate_wire_bytes,
        plan.candidates.len()
    );
    // Additional stricter proxy cap forces container splitting, but each
    // 26MiB original segment remains a feasible indivisible record.
    {
        let mut s = server.state.lock().unwrap();
        s.container_put_limit = Some(45 * 1024 * 1024);
        s.fail_storage_map = true;
    }
    let journal = d.path().join("compact");
    assert!(c.execute_unit_compaction(&plan, &key, &journal).is_err());
    {
        let mut s = server.state.lock().unwrap();
        s.fail_storage_map = false;
        s.fail_after_storage_commit_get = true;
    }
    assert!(c.execute_unit_compaction(&plan, &key, &journal).is_err());
    let report = c.execute_unit_compaction(&plan, &key, &journal).unwrap();
    assert!(report.resumed && report.new_containers >= 4 && report.deleted_objects == 0);
    // In-flight old predecessor ETag cannot silently publish after gate.
    assert!(c
        .upload_unit_inventory_typed(
            "cf-meta",
            &offline,
            &offline_inv,
            &opts,
            &offline_j,
            Some(&latest.plan_id),
            &desc
        )
        .is_err());
    assert!(offline_j.exists());
    assert_eq!(packed_inventory_for_test(&offline), offline_inv);
    let (files, rejected, actual_max) = {
        let s = server.state.lock().unwrap();
        assert_eq!((s.puts[&media_path], s.gets[&media_path]), media_counts);
        (
            s.files.len(),
            s.rejected,
            s.files.values().map(|(b, _)| b.len()).max().unwrap(),
        )
    };
    assert!(rejected > 0 && actual_max < 100_000_000);
    eprintln!("compact committed {} containers, {}B duplicated, capped all actual files <= {}B, {} rejected 413; unchanged media PUT/GET zero until recovery, elapsed={}s",report.new_containers,report.duplicated_ciphertext_bytes,actual_max,rejected,start.elapsed().as_secs());
    // Synthetic removal of original copies only; never actual production DELETE.
    {
        let mut s = server.state.lock().unwrap();
        for r in &plan.candidates {
            s.files
                .remove(&compaction_source_path("cf-meta", &r.object))
                .unwrap();
        }
    }
    let verified = c
        .open_library_catalog(Some(&cat.catalog_id), &key)
        .unwrap()
        .unwrap();
    c.download_catalog_unit(&verified, "cf-meta", &d.path().join("old"), &key, false)
        .unwrap();
    assert_eq!(
        std::fs::read(d.path().join("old/unit.meta")).unwrap(),
        b"metadata"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|path, _| !path.starts_with("/catalog/"));
    let recovered = d.path().join("independent");
    assert_eq!(
        c.download_unit_dir("cf-meta", &recovered, &key).unwrap(),
        latest
    );
    assert_eq!(packed_inventory_for_test(&recovered), prior);
    let fresh = d.path().join("explicit-fresh-journal");
    let updated = c
        .upload_unit_inventory_typed(
            "cf-meta",
            &offline,
            &offline_inv,
            &opts,
            &fresh,
            Some(&latest.plan_id),
            &desc,
        )
        .unwrap();
    assert_ne!(updated.plan_id, latest.plan_id);
    let delta = d.path().join("delta");
    c.download_packed_unit_delta("cf-meta", &latest.plan_id, &delta, &key, &prior)
        .unwrap();
    assert_eq!(
        std::fs::read(delta.join("unit.meta")).unwrap(),
        b"offline UNSYNCED edit"
    );
    assert_eq!(
        server.state.lock().unwrap().puts[&media_path],
        media_counts.0
    );
    eprintln!("actual >100MB metadata cannot overflow CF or lose edits: files before synthetic quarantine={}, exact historical/no-catalog recovery, old journal stale rejected, local unsynced edit retained and fresh explicit append succeeded, elapsed={}s",files,start.elapsed().as_secs());
}

#[test]
#[ignore = "subprocess worker; run only from isolated parent fixture"]
fn reclaim_actual_crash_worker() {
    let root = std::path::PathBuf::from(
        std::env::var_os("LIT_RECLAIM_CRASH_ROOT").expect("isolated root"),
    );
    let url = std::env::var("LIT_RECLAIM_CRASH_URL").unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let p: litshop_sync::UnitReclaimPlan =
        serde_json::from_slice(&std::fs::read(root.join("approved.json")).unwrap()).unwrap();
    let c = DavClient::new(&url, None, None).unwrap();
    let _ = c.execute_unit_reclaim(
        &p,
        &[139; 32],
        &root.join("backup"),
        &root.join("reclaim-journal"),
        true,
    );
}

#[test]
fn reclaim_real_process_kill_after_delete_before_ack() {
    let server = Server::start_parallel();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [139; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"media").unwrap();
    let m = c
        .upload_unit_inventory_typed(
            "reclaim-kill",
            &source,
            &packed_inventory_for_test(&source),
            &SyncOptions::new(key),
            &d.path().join("upload"),
            None,
            &packed_descriptor_for_test(),
        )
        .unwrap();
    let comp = c
        .plan_unit_compaction("reclaim-kill", &key, 64 * 1024)
        .unwrap();
    c.execute_unit_compaction(&comp, &key, &d.path().join("compact"))
        .unwrap();
    let p = c.plan_unit_reclaim("reclaim-kill", &key).unwrap();
    c.create_unit_reclaim_backup(&p, &key, &d.path().join("backup"))
        .unwrap();
    std::fs::write(
        d.path().join("approved.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    let first = compaction_source_path("reclaim-kill", &p.candidates[0].object);
    server.state.lock().unwrap().pause_reclaim_delete_ack_ms = 4000;
    let mut worker = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "reclaim_actual_crash_worker",
            "--ignored",
            "--nocapture",
        ])
        .env("LIT_RECLAIM_CRASH_ROOT", d.path())
        .env("LIT_RECLAIM_CRASH_URL", &server.addr)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if !server.state.lock().unwrap().files.contains_key(&first) {
            break;
        }
        if let Some(status) = worker.try_wait().unwrap() {
            panic!("worker exited before irreversible boundary: {status}");
        }
        if Instant::now() > deadline {
            let _ = worker.kill();
            let _ = worker.wait();
            panic!("worker did not reach actual DELETE");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    worker.kill().unwrap();
    assert!(!worker.wait().unwrap().success());
    assert!(d.path().join("reclaim-journal").exists());
    // Simulate expiry of dead worker's WebDAV directory lock rather than
    // waiting for an actual 300s server lease. No data paths touched here.
    server
        .state
        .lock()
        .unwrap()
        .locks
        .remove("/units/reclaim-kill/DIRHEAD.enc");
    let staged = d.path().join("partial-live");
    assert_eq!(
        c.download_unit_dir("reclaim-kill", &staged, &key).unwrap(),
        m
    );
    let done = c
        .execute_unit_reclaim(
            &p,
            &key,
            &d.path().join("backup"),
            &d.path().join("reclaim-journal"),
            true,
        )
        .unwrap();
    assert!(done.resumed);
    assert_eq!(done.deleted_objects, p.candidates.len());
    let s = server.state.lock().unwrap();
    assert_eq!(
        s.delete_paths.iter().filter(|path| *path == &first).count(),
        1,
        "durable pending source must not be DELETEd twice"
    );
    drop(s);
    let recovered = d.path().join("after-crash");
    assert_eq!(
        c.download_unit_dir("reclaim-kill", &recovered, &key)
            .unwrap(),
        m
    );
    assert!(c.scrub_remote_unit("reclaim-kill", &key).unwrap().healthy);
    eprintln!("actual OS kill after DELETE before ACK; {} duplicate deletions completed exactly, first source deleted only once, independent recovery passed",done.deleted_objects);
}

#[test]
fn paged_map_migrates_reclaimed_history_direct_tail_and_faults() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.allow_reclaim_delete = true;
        s.clean_listing = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [143; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"meta").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"immutable media").unwrap();
    let desc = packed_descriptor_for_test();
    let journal = d.path().join("upload");
    let a = c
        .upload_unit_inventory_typed(
            "paged",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            None,
            &desc,
        )
        .unwrap();
    let cat = c
        .publish_library_catalog(&key, None, &[a.clone()], &[])
        .unwrap();
    std::fs::write(source.join("unit.meta"), b"meta;second").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt;second").unwrap();
    let b = c
        .upload_unit_inventory_typed(
            "paged",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            Some(&a.plan_id),
            &desc,
        )
        .unwrap();
    let old_inv = packed_inventory_for_test(&source);
    let comp = c.plan_unit_compaction("paged", &key, 64 * 1024).unwrap();
    assert!(!comp.paged_map);
    c.execute_unit_compaction(&comp, &key, &d.path().join("comp"))
        .unwrap();
    let reclaim = c.plan_unit_reclaim("paged", &key).unwrap();
    c.create_unit_reclaim_backup(&reclaim, &key, &d.path().join("backup"))
        .unwrap();
    c.execute_unit_reclaim(
        &reclaim,
        &key,
        &d.path().join("backup"),
        &d.path().join("reclaim"),
        true,
    )
    .unwrap();
    assert!(c
        .plan_unit_reclaim("paged", &key)
        .unwrap()
        .candidates
        .is_empty());
    // Migration only, already reclaimed originals must not be re-read.
    let plan = c
        .plan_unit_paged_compaction("paged", &key, 64 * 1024)
        .unwrap();
    assert!(plan.paged_map && plan.candidates.is_empty());
    server.state.lock().unwrap().fail_storage_pages = true;
    let page_j = d.path().join("page-journal");
    assert!(c.execute_unit_compaction(&plan, &key, &page_j).is_err());
    assert_eq!(
        c.read_remote_unit_manifest("paged", &key).unwrap().unwrap(),
        b
    );
    {
        let mut s = server.state.lock().unwrap();
        s.fail_storage_pages = false;
        s.fail_after_storage_commit_get = true;
    }
    assert!(c.execute_unit_compaction(&plan, &key, &page_j).is_err());
    server.state.lock().unwrap().fail_after_unit_commit_get = true;
    assert!(c.execute_unit_compaction(&plan, &key, &page_j).is_err());
    let migrated = c.execute_unit_compaction(&plan, &key, &page_j).unwrap();
    assert!(migrated.resumed && migrated.directory_version_gated && migrated.new_containers == 0);
    assert_eq!(migrated.total_mapped_objects, comp.candidates.len());
    let pages = server
        .state
        .lock()
        .unwrap()
        .files
        .keys()
        .filter(|p| p.contains("/storage/v3/pages/"))
        .cloned()
        .collect::<Vec<_>>();
    assert!(pages.len() >= 2);
    // Missing or same-validator tampered page must fail closed, no old path fallback.
    let page = pages[0].clone();
    let saved = server.state.lock().unwrap().files.remove(&page).unwrap();
    assert!(c
        .download_unit_dir("paged", &d.path().join("missing-page"), &key)
        .is_err());
    let mut corrupted = saved.clone();
    corrupted.0[25] ^= 1;
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(page.clone(), corrupted);
    assert!(c
        .download_unit_revision("paged", &a.plan_id, &d.path().join("bad-page"), &key)
        .is_err());
    server.state.lock().unwrap().files.insert(page, saved);
    let verified = c
        .open_library_catalog(Some(&cat.catalog_id), &key)
        .unwrap()
        .unwrap();
    assert_eq!(
        c.download_catalog_unit(&verified, "paged", &d.path().join("old"), &key, false)
            .unwrap(),
        a
    );
    let media_path = format!(
        "/units/paged/files/{}/000000000000.part.enc",
        a.files
            .iter()
            .find(|f| f.relative_path == "video.bin")
            .unwrap()
            .file_plan_id
    );
    let before = {
        let s = server.state.lock().unwrap();
        (s.files.len(), s.puts[&media_path], s.gets[&media_path])
    };
    std::fs::write(source.join("unit.meta"), b"meta;second;third").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt;second;third").unwrap();
    let inv = packed_inventory_for_test(&source);
    server.state.lock().unwrap().fail_after_container_put_get = true;
    assert!(c
        .upload_unit_inventory_typed(
            "paged",
            &source,
            &inv,
            &opts,
            &journal,
            Some(&b.plan_id),
            &desc
        )
        .is_err());
    assert_eq!(
        c.read_remote_unit_manifest("paged", &key).unwrap().unwrap(),
        b
    );
    let next = c
        .upload_unit_inventory_typed(
            "paged",
            &source,
            &inv,
            &opts,
            &journal,
            Some(&b.plan_id),
            &desc,
        )
        .unwrap();
    assert_eq!(next.format_version, 3);
    let direct = next
        .files
        .iter()
        .filter_map(|f| f.chunks.last().and_then(|c| c.direct_locator.as_ref()))
        .collect::<Vec<_>>();
    assert_eq!(direct.len(), 2);
    assert_eq!(direct[0].container_id, direct[1].container_id);
    let direct_path = format!(
        "/units/paged/storage/v3/containers/{}",
        direct[0].container_id
    );
    {
        let s = server.state.lock().unwrap();
        assert_eq!(s.files.len() - before.0, 2);
        assert_eq!(s.puts[&direct_path], 1);
        assert_eq!(
            (s.puts[&media_path], s.gets[&media_path]),
            (before.1, before.2)
        );
    }
    let delta = d.path().join("delta");
    assert_eq!(
        c.download_packed_unit_delta("paged", &b.plan_id, &delta, &key, &old_inv)
            .unwrap()
            .0,
        next
    );
    assert_eq!(std::fs::read(delta.join("unit.meta")).unwrap(), b";third");
    assert_eq!(std::fs::read(delta.join("unit.head")).unwrap(), b";third");
    assert!(c.scrub_remote_unit("paged", &key).unwrap().healthy);
    let original = server.state.lock().unwrap().files[&direct_path].clone();
    let mut tampered = original.clone();
    tampered.0[30] ^= 1;
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(direct_path.clone(), tampered);
    assert!(!c.scrub_remote_unit("paged", &key).unwrap().healthy);
    assert!(c
        .download_unit_dir("paged", &d.path().join("direct-corrupt"), &key)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(direct_path.clone(), original);
    // More compaction/reclaim may move new manifest, but never direct container.
    let p = c.plan_unit_compaction("paged", &key, 64 * 1024).unwrap();
    assert!(p.paged_map && p.candidates.len() == 1);
    c.execute_unit_compaction(&p, &key, &d.path().join("page2"))
        .unwrap();
    let r = c.plan_unit_reclaim("paged", &key).unwrap();
    assert_eq!(r.candidates.len(), 1);
    c.create_unit_reclaim_backup(&r, &key, &d.path().join("backup2"))
        .unwrap();
    c.execute_unit_reclaim(
        &r,
        &key,
        &d.path().join("backup2"),
        &d.path().join("reclaim2"),
        true,
    )
    .unwrap();
    assert!(server
        .state
        .lock()
        .unwrap()
        .files
        .contains_key(&direct_path));
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|path, _| !path.starts_with("/catalog/"));
    assert_eq!(
        c.download_unit_dir("paged", &d.path().join("latest"), &key)
            .unwrap(),
        next
    );
    assert_eq!(
        c.download_unit_revision("paged", &a.plan_id, &d.path().join("earlier"), &key)
            .unwrap(),
        a
    );
    // Force direct candidate too large at synthetic proxy, ordinary
    // standalone metadata tails remain safe fallback with prior locators.
    server.state.lock().unwrap().container_put_limit = Some(10);
    std::fs::write(source.join("unit.meta"), b"meta;second;third;fourth").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt;second;third;fourth").unwrap();
    let prior = packed_inventory_for_test(&d.path().join("latest"));
    let fourth = c
        .upload_unit_inventory_typed(
            "paged",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            Some(&next.plan_id),
            &desc,
        )
        .unwrap();
    assert_eq!(fourth.format_version, 3);
    assert!(fourth
        .files
        .iter()
        .filter(|f| f.relative_path.starts_with("unit."))
        .all(|f| f.chunks.last().unwrap().direct_locator.is_none()));
    let delta = d.path().join("fallback-delta");
    c.download_packed_unit_delta("paged", &next.plan_id, &delta, &key, &prior)
        .unwrap();
    assert_eq!(std::fs::read(delta.join("unit.meta")).unwrap(), b";fourth");
    assert!(c.scrub_remote_unit("paged", &key).unwrap().healthy);
    if let Some(old) = std::env::var_os("LIT_OLD_V3_CLI") {
        let output = std::process::Command::new(old)
            .args([
                "dav-recover-all",
                "--url",
                &server.addr,
                "--execute",
                "--library",
            ])
            .arg(d.path().join("old-client"))
            .env("LIT_DAV_KEY", hex::encode(key))
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "old client cannot safely recover gate3"
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            text.contains("remote discovery incomplete")
                || text.contains("unsupported HEAD version"),
            "unexpected old client failure: {text}"
        );
        eprintln!(
            "actual frozen V3 old client gate refused: {}",
            output.status
        );
    }
    eprintln!("actual post-reclaim paged migration {} pages, {} historical records; new append +2 files (one direct container with two exact records and one manifest), lost ACK no duplicate PUT, historical/no-catalog recovery and second reclaim passed",pages.len(),migrated.total_mapped_objects);
}

/// Genuine isolated WsgiDAV provider; no user endpoint.
#[test]
#[ignore = "requires isolated real WebDAV"]
fn real_webdav_paged_direct_tail_and_gate() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WebDAV URL");
    assert!(url.starts_with("http://127.0.0.1:"));
    let d = tempfile::tempdir().unwrap();
    let key = [144; 32];
    let c = DavClient::new(&url, None, None).unwrap();
    let opts = SyncOptions::new(key);
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata").unwrap();
    std::fs::write(source.join("unit.head"), b"head").unwrap();
    std::fs::write(source.join("video.bin"), b"original").unwrap();
    let prior = packed_inventory_for_test(&source);
    let desc = packed_descriptor_for_test();
    let journal = d.path().join("upload");
    let a = c
        .upload_unit_inventory_typed("real-page", &source, &prior, &opts, &journal, None, &desc)
        .unwrap();
    let p = c
        .plan_unit_paged_compaction("real-page", &key, 64 * 1024)
        .unwrap();
    let report = c
        .execute_unit_compaction(&p, &key, &d.path().join("page"))
        .unwrap();
    assert_eq!(report.directory_format_version, Some(3));
    assert_eq!(report.storage_map_format_version, Some(2));
    assert!(report.map_pages >= 2);
    let r = c.plan_unit_reclaim("real-page", &key).unwrap();
    c.create_unit_reclaim_backup(&r, &key, &d.path().join("backup"))
        .unwrap();
    c.execute_unit_reclaim(
        &r,
        &key,
        &d.path().join("backup"),
        &d.path().join("reclaim"),
        true,
    )
    .unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata;append").unwrap();
    std::fs::write(source.join("unit.head"), b"head;append").unwrap();
    let b = c
        .upload_unit_inventory_typed(
            "real-page",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            Some(&a.plan_id),
            &desc,
        )
        .unwrap();
    assert_eq!(b.format_version, 3);
    let loc = b
        .files
        .iter()
        .filter_map(|f| f.chunks.last().and_then(|c| c.direct_locator.as_ref()))
        .collect::<Vec<_>>();
    assert_eq!(loc.len(), 2);
    assert_eq!(loc[0].container_id, loc[1].container_id);
    assert_eq!(
        c.download_unit_revision("real-page", &a.plan_id, &d.path().join("old"), &key)
            .unwrap(),
        a
    );
    assert_eq!(
        c.download_unit_dir("real-page", &d.path().join("latest"), &key)
            .unwrap(),
        b
    );
    let delta = d.path().join("delta");
    c.download_packed_unit_delta("real-page", &a.plan_id, &delta, &key, &prior)
        .unwrap();
    assert_eq!(std::fs::read(delta.join("unit.meta")).unwrap(), b";append");
    assert!(c.scrub_remote_unit("real-page", &key).unwrap().healthy);
    if let Some(old) = std::env::var_os("LIT_OLD_V3_CLI") {
        let result = std::process::Command::new(old)
            .args(["dav-recover-all", "--url", &url, "--execute", "--library"])
            .arg(d.path().join("old-client"))
            .env("LIT_DAV_KEY", hex::encode(key))
            .output()
            .unwrap();
        assert!(!result.status.success());
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            text.contains("remote discovery incomplete")
                || text.contains("unsupported HEAD version"),
            "wrong old client failure: {text}"
        );
        eprintln!("frozen V3 client rejected gate3: {}", result.status);
    }
    eprintln!("genuine WsgiDAV paged format2, gate3, {} pages, actual {} verified duplicate deletions; direct-tail and independent historical/suffix restore pass",report.map_pages,r.candidates.len());
}

#[test]
#[ignore = "actual 88-edit cross-record-page pagination benchmark"]
fn paged_actual_88_edits_cross_record_page_boundary() {
    use std::io::Write;
    let start = Instant::now();
    let server = Server::start_parallel();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [145; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"initial").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"unchanged media").unwrap();
    let desc = packed_descriptor_for_test();
    let journal = d.path().join("upload");
    let a = c
        .upload_unit_inventory_typed(
            "page-many",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            None,
            &desc,
        )
        .unwrap();
    let mut latest = a.clone();
    for n in 0..88 {
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(format!(";note-{n}").as_bytes())
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(format!(";receipt-{n}").as_bytes())
            .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                "page-many",
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &journal,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        if (n + 1) % 22 == 0 {
            eprintln!(
                "actual page benchmark edits={} elapsed={}s",
                n + 1,
                start.elapsed().as_secs()
            );
        }
    }
    let p = c
        .plan_unit_paged_compaction("page-many", &key, 32 * 1024 * 1024)
        .unwrap();
    assert_eq!(p.candidates.len(), 267);
    let before = server.state.lock().unwrap().files.len();
    let report = c
        .execute_unit_compaction(&p, &key, &d.path().join("compact"))
        .unwrap();
    assert_eq!(report.map_pages, 3);
    let (after, page_paths) = {
        let s = server.state.lock().unwrap();
        (
            s.files.len(),
            s.files
                .keys()
                .filter(|p| p.contains("/storage/v3/pages/"))
                .cloned()
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(page_paths.len(), 3);
    // Simulate original path loss only; actual physical DELETE separate test.
    {
        let mut s = server.state.lock().unwrap();
        for object in &p.candidates {
            s.files
                .remove(&compaction_source_path("page-many", &object.object))
                .unwrap();
        }
    }
    assert_eq!(
        c.download_unit_revision("page-many", &a.plan_id, &d.path().join("old"), &key)
            .unwrap(),
        a
    );
    assert_eq!(
        c.download_unit_dir("page-many", &d.path().join("latest"), &key)
            .unwrap(),
        latest
    );
    assert_eq!(
        packed_inventory_for_test(&d.path().join("latest")),
        packed_inventory_for_test(&source)
    );
    let second = page_paths
        .iter()
        .find(|p| p.ends_with("00000002.enc"))
        .unwrap();
    let saved = server.state.lock().unwrap().files.remove(second).unwrap();
    assert!(c
        .download_unit_revision("page-many", &a.plan_id, &d.path().join("bad"), &key)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(second.clone(), saved);
    assert!(c.scrub_remote_unit("page-many", &key).unwrap().healthy);
    eprintln!("88 actual immediate sync edits: {} committed historical objects across {} bounded authenticated pages, remote files {}->{}, original loss synthetic, exact earliest/current restore and missing second record page fail-closed, elapsed={}s",report.total_mapped_objects,report.map_pages,before,after,start.elapsed().as_secs());
}

#[test]
fn direct_container_consolidation_reclaims_exact_sources_with_faults() {
    use std::io::Write;
    let start = Instant::now();
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.allow_reclaim_delete = true;
        s.clean_listing = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [150; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"initial").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"immutable PDF bytes").unwrap();
    let desc = packed_descriptor_for_test();
    let journal = d.path().join("upload");
    let first = c
        .upload_unit_inventory_typed(
            "bundle",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            None,
            &desc,
        )
        .unwrap();
    let catalog = c
        .publish_library_catalog(&key, None, &[first.clone()], &[])
        .unwrap();
    let p = c
        .plan_unit_paged_compaction("bundle", &key, 64 * 1024)
        .unwrap();
    c.execute_unit_compaction(&p, &key, &d.path().join("paged"))
        .unwrap();
    let r = c.plan_unit_reclaim("bundle", &key).unwrap();
    c.create_unit_reclaim_backup(&r, &key, &d.path().join("backup-legacy"))
        .unwrap();
    c.execute_unit_reclaim(
        &r,
        &key,
        &d.path().join("backup-legacy"),
        &d.path().join("reclaim-legacy"),
        true,
    )
    .unwrap();
    // Direct origin containers built on already-reclaimed authentic history.
    let mut latest = first.clone();
    let mut history = vec![first.clone()];
    let media = format!(
        "/units/bundle/files/{}/000000000000.part.enc",
        first
            .files
            .iter()
            .find(|f| f.relative_path == "video.bin")
            .unwrap()
            .file_plan_id
    );
    for i in 0..4 {
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(format!(";note{i}").as_bytes())
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(format!(";head{i}").as_bytes())
            .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                "bundle",
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &journal,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        history.push(latest.clone());
    }
    let latest_cat = c
        .publish_library_catalog(&key, Some(&catalog.catalog_id), &[latest.clone()], &[])
        .unwrap();
    let inventory = packed_inventory_for_test(&source);
    let old_catalog_path = format!("/catalog/commits/{}", catalog.catalog_id);
    let saved_catalog = server
        .state
        .lock()
        .unwrap()
        .files
        .remove(&old_catalog_path)
        .unwrap();
    assert!(
        c.plan_direct_container_consolidation("bundle", &key, 64 * 1024)
            .is_err(),
        "known broken catalog history must block consolidation"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(old_catalog_path, saved_catalog);
    let plan = c
        .plan_direct_container_consolidation("bundle", &key, 64 * 1024)
        .unwrap();
    assert_eq!(plan.candidates.len(), 4);
    assert!(plan.candidates.iter().all(|v| v.slots.len() == 2));
    let paths = plan
        .candidates
        .iter()
        .map(|v| format!("/units/bundle/storage/v3/containers/{}", v.source.id))
        .collect::<Vec<_>>();
    let before = {
        let s = server.state.lock().unwrap();
        (
            s.files.len(),
            s.puts[&media],
            s.gets[&media],
            s.delete_paths
                .iter()
                .filter(|p| p.starts_with("/units/"))
                .count(),
        )
    };
    // Source tamper with same tag and length -> no bundle publish.
    let bad = paths[0].clone();
    let saved = server.state.lock().unwrap().files[&bad].clone();
    let mut corrupt = saved.clone();
    corrupt.0[30] ^= 1;
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(bad.clone(), corrupt);
    let cj = d.path().join("bundle-journal");
    assert!(c
        .execute_direct_container_consolidation(&plan, &key, &cj)
        .is_err());
    server.state.lock().unwrap().files.insert(bad, saved);
    // Force actual 413 at bundle boundary (2 x source fits under cap,
    // 4 x source rejected); then fault map publication before commit.
    {
        let mut s = server.state.lock().unwrap();
        s.container_put_limit = Some((plan.candidate_wire_bytes / 2 + 10) as usize);
        s.fail_storage_map = true;
    }
    assert!(c
        .execute_direct_container_consolidation(&plan, &key, &cj)
        .is_err());
    assert_eq!(
        c.read_remote_unit_manifest("bundle", &key)
            .unwrap()
            .unwrap(),
        latest
    );
    {
        let mut s = server.state.lock().unwrap();
        s.fail_storage_map = false;
        s.fail_after_storage_commit_get = true;
    }
    assert!(c
        .execute_direct_container_consolidation(&plan, &key, &cj)
        .is_err());
    server.state.lock().unwrap().fail_after_unit_commit_get = true;
    assert!(c
        .execute_direct_container_consolidation(&plan, &key, &cj)
        .is_err());
    let done = c
        .execute_direct_container_consolidation(&plan, &key, &cj)
        .unwrap();
    assert!(
        done.resumed && done.directory_format_version == 4 && done.storage_map_format_version == 3
    );
    assert_eq!(done.relocated_sources, 4);
    assert_eq!(done.new_bundles, 2);
    assert_eq!(done.deleted_objects, 0);
    let root_page = server
        .state
        .lock()
        .unwrap()
        .files
        .keys()
        .filter(|path| path.contains(&format!("/storage/v3/pages/{}/", done.storage_generation)))
        .max()
        .unwrap()
        .clone();
    let saved_page = server
        .state
        .lock()
        .unwrap()
        .files
        .remove(&root_page)
        .unwrap();
    assert!(c
        .download_unit_dir("bundle", &d.path().join("missing-root3-page"), &key)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(root_page, saved_page);
    let after_copy = {
        let s = server.state.lock().unwrap();
        assert!(s.rejected > 0);
        assert_eq!(s.puts[&media], before.1);
        assert_eq!(s.gets[&media], before.2);
        assert_eq!(
            s.delete_paths
                .iter()
                .filter(|p| p.starts_with("/units/"))
                .count(),
            before.3
        );
        s.files.len()
    };
    let bundles = {
        let s = server.state.lock().unwrap();
        s.files
            .keys()
            .filter(|p| p.contains("/storage/v4/direct-bundles/"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(bundles.len(), 2);
    // Bad/missing mapped destination must fail closed, no silent fallback.
    let b = bundles[0].clone();
    let saved = server.state.lock().unwrap().files.remove(&b).unwrap();
    assert!(c
        .download_unit_dir("bundle", &d.path().join("missing-bundle"), &key)
        .is_err());
    let mut corrupt = saved.clone();
    corrupt.0[31] ^= 1;
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(b.clone(), corrupt);
    assert!(!c.scrub_remote_unit("bundle", &key).unwrap().healthy);
    server.state.lock().unwrap().files.insert(b, saved);
    let reclaim = c.plan_direct_container_reclaim("bundle", &key).unwrap();
    assert_eq!(reclaim.candidates.len(), 4);
    let backup = d.path().join("backup-direct");
    let receipt = c
        .create_unit_reclaim_backup(&reclaim.backup_plan, &key, &backup)
        .unwrap();
    assert_eq!(receipt.verified_revisions, 5);
    assert_eq!(
        litshop_sync::verify_direct_container_reclaim_backup(&reclaim, &key, &backup).unwrap(),
        receipt
    );
    let mut bad_origin_plan = reclaim.clone();
    bad_origin_plan.candidates[0].origin_manifest_sha256 = "0".repeat(64);
    assert!(
        litshop_sync::verify_direct_container_reclaim_backup(&bad_origin_plan, &key, &backup).is_err(),
        "offline backup verifier must authenticate origin manifest proof"
    );
    let rj = d.path().join("reclaim-direct");
    let old_legacy_container = server
        .state
        .lock()
        .unwrap()
        .files
        .keys()
        .find(|path| path.contains("/storage/v3/containers/") && !paths.contains(path))
        .unwrap()
        .clone();
    let saved = server.state.lock().unwrap().files[&old_legacy_container].clone();
    let mut corrupt = saved.clone();
    corrupt.0[30] ^= 1;
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(old_legacy_container.clone(), corrupt);
    assert!(
        c.execute_direct_container_reclaim(&reclaim, &key, &backup, &rj, true)
            .is_err(),
        "mixed old mapped legacy corruption must prevent direct deletion"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(old_legacy_container, saved);
    assert!(paths
        .iter()
        .all(|p| server.state.lock().unwrap().files.contains_key(p)));
    assert!(c
        .execute_direct_container_reclaim(&reclaim, &key, &backup, &rj, false)
        .is_err());
    let bad = std::fs::read_dir(backup.join("objects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let saved = std::fs::read(&bad).unwrap();
    let mut corrupt = saved.clone();
    corrupt[0] ^= 1;
    std::fs::write(&bad, corrupt).unwrap();
    assert!(c
        .execute_direct_container_reclaim(&reclaim, &key, &backup, &rj, true)
        .is_err());
    std::fs::write(&bad, saved).unwrap();
    server.state.lock().unwrap().ignore_delete_condition = true;
    assert!(c
        .execute_direct_container_reclaim(&reclaim, &key, &backup, &rj, true)
        .is_err());
    assert!(paths
        .iter()
        .all(|p| server.state.lock().unwrap().files.contains_key(p)));
    {
        let mut s = server.state.lock().unwrap();
        s.ignore_delete_condition = false;
        s.fail_after_reclaim_delete_head = true;
    }
    assert!(c
        .execute_direct_container_reclaim(&reclaim, &key, &backup, &rj, true)
        .is_err());
    assert!(rj.exists());
    assert_eq!(
        paths
            .iter()
            .filter(|p| !server.state.lock().unwrap().files.contains_key(*p))
            .count(),
        1
    );
    let restored = c
        .execute_direct_container_reclaim(&reclaim, &key, &backup, &rj, true)
        .unwrap();
    assert!(restored.resumed && restored.deleted_objects == 4);
    let after_reclaim = {
        let s = server.state.lock().unwrap();
        assert!(paths.iter().all(|p| !s.files.contains_key(p)));
        assert!(bundles.iter().all(|p| s.files.contains_key(p)));
        assert_eq!(
            s.delete_paths
                .iter()
                .filter(|p| paths.contains(p))
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            4
        );
        s.files.len()
    };
    assert_eq!(after_copy - after_reclaim, 4);
    assert_eq!(c.read_library_catalog(&key).unwrap().unwrap(), latest_cat);
    let verified = c
        .open_library_catalog(Some(&catalog.catalog_id), &key)
        .unwrap()
        .unwrap();
    assert_eq!(
        c.download_catalog_unit(
            &verified,
            "bundle",
            &d.path().join("old-catalog"),
            &key,
            false
        )
        .unwrap(),
        first
    );
    for (idx, m) in history.iter().enumerate() {
        assert_eq!(
            c.download_unit_revision(
                "bundle",
                &m.plan_id,
                &d.path().join(format!("history-{idx}")),
                &key
            )
            .unwrap(),
            *m
        );
    }
    // Actual backup alone restores exact newest archived native directory.
    assert_eq!(
        litshop_sync::restore_unit_reclaim_backup(
            &reclaim.backup_plan,
            &key,
            &backup,
            &latest.plan_id,
            &d.path().join("offline")
        )
        .unwrap(),
        latest
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|path, _| !path.starts_with("/catalog/"));
    assert_eq!(
        c.download_unit_dir("bundle", &d.path().join("no-catalog"), &key)
            .unwrap(),
        latest
    );
    assert_eq!(
        packed_inventory_for_test(&d.path().join("no-catalog")),
        inventory
    );
    server.state.lock().unwrap().container_put_limit = None;
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.meta"))
        .unwrap()
        .write_all(b";new")
        .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.head"))
        .unwrap()
        .write_all(b";new")
        .unwrap();
    let next = c
        .upload_unit_inventory_typed(
            "bundle",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            Some(&latest.plan_id),
            &desc,
        )
        .unwrap();
    assert_eq!(next.format_version, 3);
    assert!(next
        .files
        .iter()
        .filter(|f| f.relative_path.starts_with("unit."))
        .all(|f| f.chunks.last().unwrap().direct_locator.is_some()));
    let delta = d.path().join("delta");
    c.download_packed_unit_delta("bundle", &latest.plan_id, &delta, &key, &inventory)
        .unwrap();
    assert_eq!(std::fs::read(delta.join("unit.meta")).unwrap(), b";new");
    // Ordinary legacy manifest compaction cannot downgrade map3 or touch direct bundles.
    let p = c.plan_unit_compaction("bundle", &key, 64 * 1024).unwrap();
    let post = c
        .execute_unit_compaction(&p, &key, &d.path().join("post-compaction"))
        .unwrap();
    assert_eq!(post.directory_format_version, Some(4));
    assert_eq!(post.storage_map_format_version, Some(3));
    let legacy_after = c.plan_unit_reclaim("bundle", &key).unwrap();
    assert!(!legacy_after.candidates.is_empty());
    let backup_after = d.path().join("backup-legacy-after-gate4");
    c.create_unit_reclaim_backup(&legacy_after, &key, &backup_after)
        .unwrap();
    let saved = server.state.lock().unwrap().files[&bundles[0]].clone();
    let mut bad = saved.clone();
    bad.0[32] ^= 1;
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(bundles[0].clone(), bad);
    assert!(
        c.execute_unit_reclaim(
            &legacy_after,
            &key,
            &backup_after,
            &d.path().join("reclaim-legacy-after-gate4"),
            true
        )
        .is_err(),
        "mixed direct target corruption must prevent legacy removal"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(bundles[0].clone(), saved);
    let legacy_done = c
        .execute_unit_reclaim(
            &legacy_after,
            &key,
            &backup_after,
            &d.path().join("reclaim-legacy-after-gate4"),
            true,
        )
        .unwrap();
    assert_eq!(legacy_done.deleted_objects, legacy_after.candidates.len());
    assert!(bundles
        .iter()
        .all(|p| server.state.lock().unwrap().files.contains_key(p)));
    assert_eq!(
        c.download_unit_revision(
            "bundle",
            &latest.plan_id,
            &d.path().join("history-after"),
            &key
        )
        .unwrap(),
        latest
    );
    assert!(c.scrub_remote_unit("bundle", &key).unwrap().healthy);
    eprintln!("direct source consolidation actual files {}->{} copy-first ->{} after 4 exact original DELETEs, 2 bundles, 413 + lost ACK + bad/missing bundle + independent backup/full history proof, gate4 append and legacy compaction preserve map3; elapsed={}ms",before.0,after_copy,after_reclaim,start.elapsed().as_millis());
}

/// Genuine disposable WsgiDAV provider; never a user server.
#[test]
#[ignore = "requires isolated local WebDAV"]
fn real_webdav_direct_bundle_consolidation_reclaim() {
    use std::io::Write;
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WebDAV URL");
    assert!(url.starts_with("http://127.0.0.1:"));
    let d = tempfile::tempdir().unwrap();
    let key = [151; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&url, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"metadata").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"immutable").unwrap();
    let desc = packed_descriptor_for_test();
    let upload = d.path().join("upload");
    let first = c
        .upload_unit_inventory_typed(
            "real-bundle",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &upload,
            None,
            &desc,
        )
        .unwrap();
    let paged = c
        .plan_unit_paged_compaction("real-bundle", &key, 64 * 1024)
        .unwrap();
    c.execute_unit_compaction(&paged, &key, &d.path().join("page"))
        .unwrap();
    let legacy = c.plan_unit_reclaim("real-bundle", &key).unwrap();
    c.create_unit_reclaim_backup(&legacy, &key, &d.path().join("legacy-backup"))
        .unwrap();
    c.execute_unit_reclaim(
        &legacy,
        &key,
        &d.path().join("legacy-backup"),
        &d.path().join("legacy-reclaim"),
        true,
    )
    .unwrap();
    let mut latest = first.clone();
    let mut revisions = vec![first.clone()];
    let edits = std::env::var("LIT_REAL_DIRECT_EDITS")
        .ok()
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(3);
    assert!((3..=100).contains(&edits));
    for n in 0..edits {
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(format!(";note{n}").as_bytes())
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(format!(";head{n}").as_bytes())
            .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                "real-bundle",
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &upload,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        revisions.push(latest.clone());
    }
    let old_probe = std::env::var_os("LIT_OLD_GATE3_PROBE");
    if let Some(ref binary) = old_probe {
        let result = std::process::Command::new(binary)
            .args([&url, "real-bundle", &hex::encode(key), "ok"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "prior reader positive check failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        eprintln!("{}", String::from_utf8_lossy(&result.stdout));
    }
    fn count_files(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    count_files(&entry.path())
                } else {
                    1
                }
            })
            .sum()
    }
    let remote_root = std::env::var_os("LIT_REAL_WEBDAV_ROOT").map(std::path::PathBuf::from);
    let files_before = remote_root.as_ref().map(|root| count_files(root));
    let p = c
        .plan_direct_container_consolidation("real-bundle", &key, 64 * 1024)
        .unwrap();
    let copy = c
        .execute_direct_container_consolidation(&p, &key, &d.path().join("copy"))
        .unwrap();
    assert_eq!(copy.relocated_sources, edits);
    assert_eq!(copy.new_bundles, 1);
    assert_eq!(copy.directory_format_version, 4);
    assert_eq!(copy.storage_map_format_version, 3);
    let files_after_copy = remote_root.as_ref().map(|root| count_files(root));
    if let Some(ref binary) = old_probe {
        let result = std::process::Command::new(binary)
            .args([&url, "real-bundle", &hex::encode(key), "blocked"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "prior reader failed to refuse gate4: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        eprintln!("{}", String::from_utf8_lossy(&result.stdout));
    }
    let r = c
        .plan_direct_container_reclaim("real-bundle", &key)
        .unwrap();
    let backup = d.path().join("direct-backup");
    c.create_unit_reclaim_backup(&r.backup_plan, &key, &backup)
        .unwrap();
    let report = c
        .execute_direct_container_reclaim(&r, &key, &backup, &d.path().join("direct-delete"), true)
        .unwrap();
    assert_eq!(report.deleted_objects, edits);
    let files_after_reclaim = remote_root.as_ref().map(|root| count_files(root));
    if let (Some(before), Some(copied), Some(after)) =
        (files_before, files_after_copy, files_after_reclaim)
    {
        assert_eq!(copied - after, edits);
        if edits >= 20 {
            assert!(after<before,"larger origin consolidation should reduce physical files after exact duplicate reclaim");
        }
        eprintln!("actual provider physical files {before}->{copied} copy-first->{after} after conditional original reclaim");
    }

    assert!(c
        .plan_direct_container_reclaim("real-bundle", &key)
        .unwrap()
        .candidates
        .is_empty());
    for (n, m) in revisions.iter().enumerate() {
        assert_eq!(
            c.download_unit_revision(
                "real-bundle",
                &m.plan_id,
                &d.path().join(format!("revision{n}")),
                &key
            )
            .unwrap(),
            *m
        );
    }
    assert_eq!(
        c.download_unit_dir("real-bundle", &d.path().join("latest"), &key)
            .unwrap(),
        latest
    );
    assert!(c.read_library_catalog(&key).unwrap().is_none());
    assert!(c.scrub_remote_unit("real-bundle", &key).unwrap().healthy);
    eprintln!("real local WsgiDAV gate4/root3, {} actual originals already reclaimed before consolidation, {} direct originals -> {} immutable bundles, {} actual conditional deletes, exact all historical/no-catalog restore",legacy.candidates.len(),copy.relocated_sources,copy.new_bundles,report.deleted_objects);
}

#[test]
#[ignore = "direct maintenance subprocess worker; isolated parent only"]
fn direct_reclaim_actual_crash_worker() {
    let root = std::path::PathBuf::from(std::env::var_os("LIT_DIRECT_RECLAIM_CRASH_ROOT").unwrap());
    let url = std::env::var("LIT_DIRECT_RECLAIM_CRASH_URL").unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let p: litshop_sync::DirectContainerReclaimPlan =
        serde_json::from_slice(&std::fs::read(root.join("approved.json")).unwrap()).unwrap();
    let c = DavClient::new(&url, None, None).unwrap();
    let _ = c.execute_direct_container_reclaim(
        &p,
        &[152; 32],
        &root.join("backup"),
        &root.join("reclaim"),
        true,
    );
}

#[test]
fn direct_reclaim_actual_process_kill_after_delete_before_ack() {
    let server = Server::start_parallel();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [152; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"meta").unwrap();
    std::fs::write(source.join("unit.head"), b"head").unwrap();
    std::fs::write(source.join("video.bin"), b"media").unwrap();
    let desc = packed_descriptor_for_test();
    let journal = d.path().join("upload");
    let first = c
        .upload_unit_inventory_typed(
            "bundle-kill",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &journal,
            None,
            &desc,
        )
        .unwrap();
    let paged = c
        .plan_unit_paged_compaction("bundle-kill", &key, 64 * 1024)
        .unwrap();
    c.execute_unit_compaction(&paged, &key, &d.path().join("paged"))
        .unwrap();
    let mut latest = first.clone();
    for idx in 0..2 {
        std::fs::write(
            source.join("unit.meta"),
            format!("meta{}", "x".repeat(idx + 1)),
        )
        .unwrap();
        std::fs::write(
            source.join("unit.head"),
            format!("head{}", "y".repeat(idx + 1)),
        )
        .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                "bundle-kill",
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &journal,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
    }
    let p = c
        .plan_direct_container_consolidation("bundle-kill", &key, 64 * 1024)
        .unwrap();
    c.execute_direct_container_consolidation(&p, &key, &d.path().join("copy"))
        .unwrap();
    let r = c
        .plan_direct_container_reclaim("bundle-kill", &key)
        .unwrap();
    assert_eq!(r.candidates.len(), 2);
    c.create_unit_reclaim_backup(&r.backup_plan, &key, &d.path().join("backup"))
        .unwrap();
    std::fs::write(
        d.path().join("approved.json"),
        serde_json::to_vec(&r).unwrap(),
    )
    .unwrap();
    let first_path = format!(
        "/units/bundle-kill/storage/v3/containers/{}",
        r.candidates[0].source.id
    );
    server.state.lock().unwrap().pause_reclaim_delete_ack_ms = 4000;
    let mut worker = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "direct_reclaim_actual_crash_worker",
            "--ignored",
            "--nocapture",
        ])
        .env("LIT_DIRECT_RECLAIM_CRASH_ROOT", d.path())
        .env("LIT_DIRECT_RECLAIM_CRASH_URL", &server.addr)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if !server.state.lock().unwrap().files.contains_key(&first_path) {
            break;
        }
        if let Some(status) = worker.try_wait().unwrap() {
            panic!("worker exited before direct source DELETE: {status}");
        }
        if Instant::now() > deadline {
            let _ = worker.kill();
            let _ = worker.wait();
            panic!("worker failed to reach irreversible boundary");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    worker.kill().unwrap();
    assert!(!worker.wait().unwrap().success());
    assert!(d.path().join("reclaim").exists());
    // Synthetic lease expiration of dead worker's held directory lock.
    server
        .state
        .lock()
        .unwrap()
        .locks
        .remove("/units/bundle-kill/DIRHEAD.enc");
    assert_eq!(
        c.download_unit_dir("bundle-kill", &d.path().join("partial"), &key)
            .unwrap(),
        latest
    );
    let done = c
        .execute_direct_container_reclaim(
            &r,
            &key,
            &d.path().join("backup"),
            &d.path().join("reclaim"),
            true,
        )
        .unwrap();
    assert!(done.resumed);
    assert_eq!(done.deleted_objects, 2);
    assert_eq!(
        server
            .state
            .lock()
            .unwrap()
            .delete_paths
            .iter()
            .filter(|path| *path == &first_path)
            .count(),
        1
    );
    assert_eq!(
        c.download_unit_revision("bundle-kill", &first.plan_id, &d.path().join("old"), &key)
            .unwrap(),
        first
    );
    assert_eq!(
        c.download_unit_dir("bundle-kill", &d.path().join("final"), &key)
            .unwrap(),
        latest
    );
    eprintln!("actual OS kill after direct source container DELETE before ACK: 2 duplicates complete, first source DELETE exactly once, all history recoverable");
}

#[test]
fn lost_direct_journal_gate_only_repair_preserves_every_history_and_mixed_reclaim() {
    use std::io::Write;
    let start = Instant::now();
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.fail_second = false;
        s.clean_listing = true;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [160; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"meta").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"unchanged original PDF").unwrap();
    let desc = packed_descriptor_for_test();
    let up = d.path().join("upload");
    let first = c
        .upload_unit_inventory_typed(
            "repair-gate",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &up,
            None,
            &desc,
        )
        .unwrap();
    let old_catalog = c
        .publish_library_catalog(&key, None, &[first.clone()], &[])
        .unwrap();
    let p = c
        .plan_unit_paged_compaction("repair-gate", &key, 64 * 1024)
        .unwrap();
    let parent = c
        .execute_unit_compaction(&p, &key, &d.path().join("paged"))
        .unwrap();
    let r = c.plan_unit_reclaim("repair-gate", &key).unwrap();
    c.create_unit_reclaim_backup(&r, &key, &d.path().join("legacy-backup"))
        .unwrap();
    c.execute_unit_reclaim(
        &r,
        &key,
        &d.path().join("legacy-backup"),
        &d.path().join("legacy-delete"),
        true,
    )
    .unwrap();
    let mut latest = first.clone();
    let mut history = vec![first.clone()];
    for idx in 0..4 {
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(format!(";note{idx}").as_bytes())
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(format!(";head{idx}").as_bytes())
            .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                "repair-gate",
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &up,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        history.push(latest.clone());
    }
    let catalog = c
        .publish_library_catalog(&key, Some(&old_catalog.catalog_id), &[latest.clone()], &[])
        .unwrap();
    let consolidation = c
        .plan_direct_container_consolidation("repair-gate", &key, 64 * 1024)
        .unwrap();
    let journal = d.path().join("lost-journal");
    server.state.lock().unwrap().fail_after_storage_commit_get = true;
    assert!(c
        .execute_direct_container_consolidation(&consolidation, &key, &journal)
        .is_err());
    assert!(journal.exists());
    // Simulate irreversible local journal loss after root3 published but
    // gate4 was not. Fresh client sees no local journal or local DB.
    std::fs::remove_file(&journal).unwrap();
    assert!(!journal.exists());
    let fresh = DavClient::new(&server.addr, None, None).unwrap();
    assert_eq!(
        fresh
            .download_unit_dir("repair-gate", &d.path().join("pending-gate"), &key)
            .unwrap(),
        latest
    );
    assert!(fresh
        .upload_unit_inventory_typed(
            "repair-gate",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &d.path().join("blocked-upload"),
            Some(&latest.plan_id),
            &desc
        )
        .is_err());
    assert!(fresh
        .plan_direct_container_reclaim("repair-gate", &key)
        .is_err());
    let before = server.state.lock().unwrap().files.clone();
    let plan = fresh.plan_direct_gate_repair("repair-gate", &key).unwrap();
    assert_eq!(plan.directory_plan_id, latest.plan_id);
    assert_eq!(
        plan.parent_storage_generation,
        parent.storage_generation.unwrap()
    );
    assert_eq!(plan.verified_revisions, 5);
    assert_eq!(plan.verified_direct_sources, 4);
    assert_eq!(plan.absent_legacy_originals, r.candidates.len());
    assert_eq!(
        server.state.lock().unwrap().files,
        before,
        "read-only repair preview cannot mutate remote files"
    );
    assert!(fresh
        .execute_direct_gate_repair(&plan, &key, false)
        .is_err());
    // Missing/corrupt new and exact predecessor pages, direct source/target,
    // original non-moved media and known catalog ancestry, all must fail.
    let page = {
        let s = server.state.lock().unwrap();
        s.files
            .keys()
            .filter(|p| p.contains(&format!("/storage/v3/pages/{}/", plan.storage_generation)))
            .last()
            .unwrap()
            .clone()
    };
    let parent_page = {
        let s = server.state.lock().unwrap();
        s.files
            .keys()
            .find(|p| {
                p.contains(&format!(
                    "/storage/v3/pages/{}/",
                    plan.parent_storage_generation
                ))
            })
            .unwrap()
            .clone()
    };
    let direct_path = format!(
        "/units/repair-gate/storage/v3/containers/{}",
        consolidation.candidates[0].source.id
    );
    let bundle_path = {
        let s = server.state.lock().unwrap();
        s.files
            .keys()
            .find(|p| p.contains("/storage/v4/direct-bundles/"))
            .unwrap()
            .clone()
    };
    let media_path = format!(
        "/units/repair-gate/files/{}/000000000000.part.enc",
        first
            .files
            .iter()
            .find(|f| f.relative_path == "video.bin")
            .unwrap()
            .file_plan_id
    );
    let catalog_path = format!("/catalog/commits/{}", old_catalog.catalog_id);
    for path in [
        page,
        parent_page,
        direct_path,
        bundle_path,
        media_path,
        catalog_path,
    ] {
        let saved = server.state.lock().unwrap().files.remove(&path).unwrap();
        assert!(
            fresh.plan_direct_gate_repair("repair-gate", &key).is_err(),
            "missing proof prerequisite {path}"
        );
        let mut damaged = saved.clone();
        damaged.0[25] ^= 1;
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.clone(), damaged);
        assert!(
            fresh.execute_direct_gate_repair(&plan, &key, true).is_err(),
            "corrupt prerequisite with same tag {path}"
        );
        server.state.lock().unwrap().files.insert(path, saved);
    }
    // A malformed but correctly AEAD-authenticated catalog descriptor is
    // distinct from ciphertext tamper: it names the same exact committed
    // revision hash but lies about its tree or typed transport. Pin proof
    // must reject it just as ordinary exact catalog restore would.
    {
        use chacha20poly1305::{
            aead::{Aead, AeadCore, KeyInit, OsRng, Payload},
            XChaCha20Poly1305,
        };
        let seal_for_test = |aad: &str, plain: &[u8]| {
            let cipher = XChaCha20Poly1305::new((&key).into());
            let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
            let mut out = nonce.to_vec();
            out.extend(
                cipher
                    .encrypt(
                        &nonce,
                        Payload {
                            msg: plain,
                            aad: aad.as_bytes(),
                        },
                    )
                    .unwrap(),
            );
            out
        };
        let commit_path = format!("/catalog/commits/{}", catalog.catalog_id);
        let pointer_path = "/catalog/CATALOGHEAD.enc";
        let (saved_commit, saved_head) = {
            let s = server.state.lock().unwrap();
            (s.files[&commit_path].clone(), s.files[pointer_path].clone())
        };
        for wrong_tree in [true, false] {
            let mut malformed = catalog.clone();
            let entry = malformed
                .entries
                .iter_mut()
                .find(|e| e.unit_id == "repair-gate")
                .unwrap();
            if wrong_tree {
                entry.tree_sha256 = "0".repeat(64);
            } else {
                entry.tombstone = true;
                entry.transport.as_mut().unwrap().tombstone = true;
            }
            let plain = serde_json::to_vec(&malformed).unwrap();
            let hash = hex::encode(Sha256::digest(&plain));
            let new_commit = seal_for_test(
                &format!("lit-sync/v1/library/catalog/{}", catalog.catalog_id),
                &plain,
            );
            let new_head=seal_for_test("lit-sync/v1/library/CATALOGHEAD",&serde_json::to_vec(&serde_json::json!({"format_version":1,"plan_id":catalog.catalog_id,"manifest_sha256":hash})).unwrap());
            {
                let mut s = server.state.lock().unwrap();
                s.files
                    .insert(commit_path.clone(), (new_commit, r#""bad-commit""#.into()));
                s.files
                    .insert(pointer_path.into(), (new_head, r#""bad-head""#.into()));
            }
            let error = fresh
                .plan_direct_gate_repair("repair-gate", &key)
                .unwrap_err();
            assert!(
                format!("{error:#}").contains("catalog pin tree/transport descriptor differs"),
                "wrong failure for valid-auth malformed catalog: {error:#}"
            );
        }
        {
            let mut s = server.state.lock().unwrap();
            s.files.insert(commit_path, saved_commit);
            s.files.insert(pointer_path.into(), saved_head);
        }
    }
    // Exact current DIRHEAD tag and catalog pointer are bound to review.
    for path in [
        "/units/repair-gate/DIRHEAD.enc",
        "/catalog/CATALOGHEAD.enc",
        "/units/repair-gate/STORAGEHEAD.enc",
    ] {
        let saved = server.state.lock().unwrap().files[path].clone();
        server.state.lock().unwrap().files.get_mut(path).unwrap().1 = "\"changed\"".into();
        assert!(
            fresh.execute_direct_gate_repair(&plan, &key, true).is_err(),
            "stale reviewed {path}"
        );
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.into(), saved);
    }
    let mut tampered = plan.clone();
    tampered.history_inventory_sha256 = "0".repeat(64);
    assert!(fresh
        .execute_direct_gate_repair(&tampered, &key, true)
        .is_err());
    // Simulate failure before CAS, then lost GET ACK after successful CAS.
    server.state.lock().unwrap().fail_dir_head_put = true;
    assert!(fresh.execute_direct_gate_repair(&plan, &key, true).is_err());
    server.state.lock().unwrap().fail_dir_head_put = false;
    server.state.lock().unwrap().drop_dir_head_before_commit = true;
    assert!(
        fresh.execute_direct_gate_repair(&plan, &key, true).is_err(),
        "actual TCP drop before mutation must not commit"
    );
    server.state.lock().unwrap().drop_dir_head_before_commit = false;
    assert_eq!(
        fresh.plan_direct_gate_repair("repair-gate", &key).unwrap(),
        plan
    );
    {
        let mut s = server.state.lock().unwrap();
        s.fail_after_unit_commit_get = true;
        s.drop_dir_head_after_commit = true;
    }
    assert!(fresh.execute_direct_gate_repair(&plan, &key, true).is_err());
    let committed = fresh.execute_direct_gate_repair(&plan, &key, true).unwrap();
    assert!(committed.already_completed && committed.directory_format_version == 4);
    assert_eq!(committed.deleted_objects, 0);
    assert_eq!(committed.storage_generation, plan.storage_generation);
    assert_eq!(committed.storage_map_sha256, plan.storage_map_sha256);
    assert_eq!(
        committed.directory_manifest_sha256,
        plan.directory_manifest_sha256
    );
    assert_ne!(committed.directory_etag, plan.directory_etag);
    let after = server.state.lock().unwrap().files.clone();
    let changed = before
        .iter()
        .filter(|(path, bytes)| after.get(*path) != Some(*bytes))
        .map(|(path, _)| path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(changed, vec!["/units/repair-gate/DIRHEAD.enc"]);
    assert_eq!(
        after.len(),
        before.len(),
        "gate-only repair must not add/delete remote files"
    );
    let count_put = server.state.lock().unwrap().puts["/units/repair-gate/DIRHEAD.enc"];
    assert!(
        fresh
            .execute_direct_gate_repair(&plan, &key, true)
            .unwrap()
            .already_completed
    );
    assert_eq!(
        server.state.lock().unwrap().puts["/units/repair-gate/DIRHEAD.enc"],
        count_put
    );
    // All histories and both old catalogs still exact after gate-only write.
    for (idx, m) in history.iter().enumerate() {
        assert_eq!(
            fresh
                .download_unit_revision(
                    "repair-gate",
                    &m.plan_id,
                    &d.path().join(format!("history-{idx}")),
                    &key
                )
                .unwrap(),
            *m
        );
    }
    for (cat, m) in [(&old_catalog, &first), (&catalog, &latest)] {
        let verified = fresh
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        assert_eq!(
            fresh
                .read_catalog_unit_manifest(&verified, "repair-gate", &key, false)
                .unwrap(),
            *m
        );
    }
    assert!(
        fresh
            .scrub_remote_unit("repair-gate", &key)
            .unwrap()
            .healthy
    );
    // Now independently reviewed direct reclaim, followed by ordinary
    // legacy-manifest compaction and separately reviewed reclaim at gate4.
    let metrics = || {
        let s = server.state.lock().unwrap();
        (
            s.files.len(),
            s.files.values().map(|(b, _)| b.len() as u64).sum::<u64>(),
            s.put_body_bytes,
            s.get_body_bytes,
            s.puts.values().sum::<usize>(),
            s.gets.values().sum::<usize>(),
            s.heads.values().sum::<usize>(),
            s.delete_paths.len(),
        )
    };
    let before_reclaim_metrics = metrics();
    let before_reclaim = before_reclaim_metrics.0;
    let direct = fresh
        .plan_direct_container_reclaim("repair-gate", &key)
        .unwrap();
    assert_eq!(direct.candidates.len(), 4);
    let backup = d.path().join("direct-backup");
    fresh
        .create_unit_reclaim_backup(&direct.backup_plan, &key, &backup)
        .unwrap();
    let r = fresh
        .execute_direct_container_reclaim(
            &direct,
            &key,
            &backup,
            &d.path().join("direct-delete"),
            true,
        )
        .unwrap();
    assert_eq!(r.deleted_objects, 4);
    let after_direct_metrics = metrics();
    let after_direct = after_direct_metrics.0;
    assert_eq!(before_reclaim - after_direct, 4);
    let legacy = fresh
        .plan_unit_compaction("repair-gate", &key, 64 * 1024)
        .unwrap();
    assert_eq!(
        legacy.candidates.len(),
        4,
        "only postgate3 revision manifests remain to relocate"
    );
    let copy = fresh
        .execute_unit_compaction(&legacy, &key, &d.path().join("legacy-post-copy"))
        .unwrap();
    assert_eq!(copy.storage_map_format_version, Some(3));
    assert_eq!(copy.directory_format_version, Some(4));
    let after_legacy_copy_metrics = metrics();
    let after_legacy_copy = after_legacy_copy_metrics.0;
    let lr = fresh.plan_unit_reclaim("repair-gate", &key).unwrap();
    assert_eq!(lr.candidates.len(), 4);
    fresh
        .create_unit_reclaim_backup(&lr, &key, &d.path().join("legacy-post-backup"))
        .unwrap();
    let done = fresh
        .execute_unit_reclaim(
            &lr,
            &key,
            &d.path().join("legacy-post-backup"),
            &d.path().join("legacy-post-delete"),
            true,
        )
        .unwrap();
    assert_eq!(done.deleted_objects, 4);
    let after_legacy_reclaim_metrics = metrics();
    let after_legacy_reclaim = after_legacy_reclaim_metrics.0;
    assert_eq!(after_legacy_copy - after_legacy_reclaim, 4);
    for (cat, m) in [(&old_catalog, &first), (&catalog, &latest)] {
        let verified = fresh
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        assert_eq!(
            fresh
                .download_catalog_unit(
                    &verified,
                    "repair-gate",
                    &d.path().join(format!("catalog-{}", cat.catalog_id)),
                    &key,
                    false
                )
                .unwrap(),
            *m
        );
    }
    // Catalog may be absent; no catalog directory is needed for standalone
    // independent full or historical restore. Only synthetic fixture change.
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    assert_eq!(
        fresh
            .download_unit_dir("repair-gate", &d.path().join("no-catalog"), &key)
            .unwrap(),
        latest
    );
    assert_eq!(
        fresh
            .download_unit_revision(
                "repair-gate",
                &first.plan_id,
                &d.path().join("earliest-no-catalog"),
                &key
            )
            .unwrap(),
        first
    );
    eprintln!("mixed maintenance cumulative metrics (files,physical bytes,PUT body,GET body,successful PUT,successful GET,HEAD,DELETE requests incl probe; backup+verification included): before_direct={before_reclaim_metrics:?} after_direct={after_direct_metrics:?} after_legacy_copy={after_legacy_copy_metrics:?} after_legacy_reclaim={after_legacy_reclaim_metrics:?}");
    eprintln!("lost-journal gate repair: exactly one DIRHEAD changed, {} files unchanged count; {} authenticated revisions/{} objects, direct reclaim {}->{}, legacy manifest copy/reclaim {}->{}->{}, old Catalog and no-Catalog exact restore, elapsed={}ms",before.len(),plan.verified_revisions,plan.verified_objects,before_reclaim,after_direct,after_direct,after_legacy_copy,after_legacy_reclaim,start.elapsed().as_millis());
}

#[test]
fn gate_only_lost_journal_without_catalog_normal_commit() {
    let server = Server::start();
    server.state.lock().unwrap().fail_second = false;
    let d = tempfile::tempdir().unwrap();
    let key = [161; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"meta").unwrap();
    std::fs::write(source.join("unit.head"), b"head").unwrap();
    std::fs::write(source.join("video.bin"), b"original").unwrap();
    let desc = packed_descriptor_for_test();
    let up = d.path().join("upload");
    let first = c
        .upload_unit_inventory_typed(
            "gate-no-catalog",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &up,
            None,
            &desc,
        )
        .unwrap();
    let p = c
        .plan_unit_paged_compaction("gate-no-catalog", &key, 64 * 1024)
        .unwrap();
    c.execute_unit_compaction(&p, &key, &d.path().join("paged"))
        .unwrap();
    std::fs::write(source.join("unit.meta"), b"meta;tail").unwrap();
    std::fs::write(source.join("unit.head"), b"head;tail").unwrap();
    let second = c
        .upload_unit_inventory_typed(
            "gate-no-catalog",
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &up,
            Some(&first.plan_id),
            &desc,
        )
        .unwrap();
    let plan = c
        .plan_direct_container_consolidation("gate-no-catalog", &key, 64 * 1024)
        .unwrap();
    let journal = d.path().join("lost");
    server.state.lock().unwrap().fail_after_storage_commit_get = true;
    assert!(c
        .execute_direct_container_consolidation(&plan, &key, &journal)
        .is_err());
    std::fs::remove_file(&journal).unwrap();
    let fresh = DavClient::new(&server.addr, None, None).unwrap();
    let repair = fresh
        .plan_direct_gate_repair("gate-no-catalog", &key)
        .unwrap();
    assert!(repair.catalog_head.is_none());
    // In this unit all mapped legacy originals still exist, and the full
    // proof verifies each of them instead of needing an earlier reclaim.
    assert_eq!(repair.absent_legacy_originals, 0);
    assert!(repair.verified_legacy_originals > 0);
    let after = fresh
        .execute_direct_gate_repair(&repair, &key, true)
        .unwrap();
    assert!(!after.already_completed);
    assert_eq!(after.deleted_objects, 0);
    assert_eq!(
        fresh
            .download_unit_revision(
                "gate-no-catalog",
                &first.plan_id,
                &d.path().join("first"),
                &key
            )
            .unwrap(),
        first
    );
    assert_eq!(
        fresh
            .download_unit_dir("gate-no-catalog", &d.path().join("second"), &key)
            .unwrap(),
        second
    );
    assert!(fresh.read_library_catalog(&key).unwrap().is_none());
    eprintln!("normal gate-only repair commit with no catalog: {} verified legacy original sources, {} full historical revisions, zero deletes",repair.verified_legacy_originals,repair.verified_revisions);
}

/// Genuine disposable WsgiDAV with test-only marker refusing exactly
/// canonical unit DIRHEAD PUT. Never supply a user server or path.
#[test]
#[ignore = "requires isolated WsgiDAV with deny-unit-head-put-marker"]
fn real_webdav_lost_journal_gate_only_repair() {
    use std::collections::BTreeMap;
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated provider");
    assert!(url.starts_with("http://127.0.0.1:"));
    let marker = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_GATE_MARKER").expect("isolated marker outside provider"),
    );
    let provider = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated provider root"),
    );
    assert!(!marker.exists());
    assert!(!marker.starts_with(&provider));
    fn inventory(dir: &std::path::Path) -> BTreeMap<String, String> {
        fn visit(
            base: &std::path::Path,
            dir: &std::path::Path,
            out: &mut BTreeMap<String, String>,
        ) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    visit(base, &path, out);
                } else {
                    out.insert(
                        path.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                        hex::encode(Sha256::digest(std::fs::read(path).unwrap())),
                    );
                }
            }
        }
        let mut out = BTreeMap::new();
        visit(dir, dir, &mut out);
        out
    }
    let unit = "00000000-0000-4000-8000-0000000000aa";
    let d = tempfile::tempdir().unwrap();
    let key = [162; 32];
    let opts = SyncOptions::new(key);
    let c = DavClient::new(&url, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"meta").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"original").unwrap();
    let desc = packed_descriptor_for_test();
    let up = d.path().join("upload");
    let first = c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &up,
            None,
            &desc,
        )
        .unwrap();
    let p = c.plan_unit_paged_compaction(unit, &key, 64 * 1024).unwrap();
    c.execute_unit_compaction(&p, &key, &d.path().join("page"))
        .unwrap();
    let r = c.plan_unit_reclaim(unit, &key).unwrap();
    c.create_unit_reclaim_backup(&r, &key, &d.path().join("backup"))
        .unwrap();
    c.execute_unit_reclaim(
        &r,
        &key,
        &d.path().join("backup"),
        &d.path().join("legacy-delete"),
        true,
    )
    .unwrap();
    let mut latest = first.clone();
    let mut all = vec![first.clone()];
    for n in 0..3 {
        std::fs::write(
            source.join("unit.meta"),
            format!("meta{}", "x".repeat(n + 1)),
        )
        .unwrap();
        std::fs::write(
            source.join("unit.head"),
            format!("receipt{}", "y".repeat(n + 1)),
        )
        .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                unit,
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &up,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        all.push(latest.clone());
    }
    let p = c
        .plan_direct_container_consolidation(unit, &key, 64 * 1024)
        .unwrap();
    assert_eq!(p.candidates.len(), 3);
    let before = inventory(&provider);
    let journal = d.path().join("lost");
    std::fs::write(&marker, unit).unwrap();
    let rejected = c.execute_direct_container_consolidation(&p, &key, &journal);
    std::fs::remove_file(&marker).unwrap();
    assert!(rejected.is_err());
    assert!(journal.exists());
    let partial = inventory(&provider);
    let head = format!("units/{unit}/DIRHEAD.enc");
    let storage = format!("units/{unit}/STORAGEHEAD.enc");
    assert_eq!(partial[&head], before[&head]);
    assert_ne!(partial[&storage], before[&storage]);
    std::fs::remove_file(&journal).unwrap();
    let fresh = DavClient::new(&url, None, None).unwrap();
    let repair = fresh.plan_direct_gate_repair(unit, &key).unwrap();
    assert!(repair.catalog_head.is_none());
    assert_eq!(
        partial,
        inventory(&provider),
        "real provider planning writes nothing"
    );
    assert!(fresh
        .execute_direct_gate_repair(&repair, &key, false)
        .is_err());
    let report = fresh
        .execute_direct_gate_repair(&repair, &key, true)
        .unwrap();
    assert_eq!(report.deleted_objects, 0);
    assert!(!report.already_completed);
    let after = inventory(&provider);
    assert_eq!(after.len(), partial.len());
    assert_eq!(
        partial
            .iter()
            .filter(|(k, v)| after.get(*k) != Some(*v))
            .map(|(k, _)| k)
            .collect::<Vec<_>>(),
        vec![&head]
    );
    assert!(
        fresh
            .execute_direct_gate_repair(&repair, &key, true)
            .unwrap()
            .already_completed
    );
    assert_eq!(after, inventory(&provider));
    for (i, m) in all.iter().enumerate() {
        assert_eq!(
            fresh
                .download_unit_revision(unit, &m.plan_id, &d.path().join(format!("hist-{i}")), &key)
                .unwrap(),
            *m
        );
    }
    assert_eq!(
        fresh
            .download_unit_dir(unit, &d.path().join("latest"), &key)
            .unwrap(),
        latest
    );
    assert!(fresh.scrub_remote_unit(unit, &key).unwrap().healthy);
    eprintln!("genuine local WsgiDAV lost-local-journal gate-only repair: root3 published while actual DIRHEAD PUT denied, {} files before/after gate repair, exactly DIRHEAD content changed, {} exact historical revisions/no-catalog restore, exact retry no writes",after.len(),repair.verified_revisions);
}

// Build a genuine gate4/root3 unit whose initial legacy and direct sources
// were separately reclaimed, then append more ordinary shared direct tails.
// No source data is generated by the maintenance API itself.
fn combined_setup(
    c: &DavClient,
    unit: &str,
    root: &std::path::Path,
    key: &dyn litshop_sync::WireKey,
    edits: usize,
    cataloged: bool,
) -> (
    std::path::PathBuf,
    Vec<litshop_sync::DirectoryManifest>,
    Option<litshop_sync::LibraryCatalog>,
    Option<litshop_sync::LibraryCatalog>,
) {
    combined_setup_impl(c, unit, root, key, edits, cataloged, true)
}
fn combined_setup_impl(
    c: &DavClient,
    unit: &str,
    root: &std::path::Path,
    key: &dyn litshop_sync::WireKey,
    edits: usize,
    cataloged: bool,
    reclaim_seed: bool,
) -> (
    std::path::PathBuf,
    Vec<litshop_sync::DirectoryManifest>,
    Option<litshop_sync::LibraryCatalog>,
    Option<litshop_sync::LibraryCatalog>,
) {
    std::fs::create_dir(root).unwrap();
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"meta").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    std::fs::write(source.join("video.bin"), b"immutable PDF/media bytes").unwrap();
    let opts = SyncOptions {
        chunk_size: 64 * 1024 * 1024,
        key: key.encoding(),
    };
    let desc = packed_descriptor_for_test();
    let up = root.join("upload");
    let first = c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &up,
            None,
            &desc,
        )
        .unwrap();
    let old_catalog = if cataloged {
        let old = c.read_library_catalog(key).unwrap();
        Some(
            c.publish_library_catalog(
                key,
                old.as_ref().map(|v| v.catalog_id.as_str()),
                &[first.clone()],
                &[],
            )
            .unwrap(),
        )
    } else {
        None
    };
    assert!(
        c.plan_combined_maintenance(unit, key, 64 * 1024).is_err(),
        "gate1 cannot combine"
    );
    let p = c.plan_unit_paged_compaction(unit, key, 64 * 1024).unwrap();
    c.execute_unit_compaction(&p, key, &root.join("page"))
        .unwrap();
    if reclaim_seed {
        let legacy = c.plan_unit_reclaim(unit, key).unwrap();
        c.create_unit_reclaim_backup(&legacy, key, &root.join("initial-legacy-backup"))
            .unwrap();
        c.execute_unit_reclaim(
            &legacy,
            key,
            &root.join("initial-legacy-backup"),
            &root.join("initial-legacy-delete"),
            true,
        )
        .unwrap();
    }
    assert!(
        c.plan_combined_maintenance(unit, key, 64 * 1024).is_err(),
        "gate3 cannot combine"
    );
    std::fs::write(source.join("unit.meta"), b"meta;seed").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt;seed").unwrap();
    let seed = c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &packed_inventory_for_test(&source),
            &opts,
            &up,
            Some(&first.plan_id),
            &desc,
        )
        .unwrap();
    let p = c
        .plan_direct_container_consolidation(unit, key, 64 * 1024)
        .unwrap();
    c.execute_direct_container_consolidation(&p, key, &root.join("seed-copy"))
        .unwrap();
    if reclaim_seed {
        let r = c.plan_direct_container_reclaim(unit, key).unwrap();
        c.create_unit_reclaim_backup(&r.backup_plan, key, &root.join("seed-backup"))
            .unwrap();
        c.execute_direct_container_reclaim(
            &r,
            key,
            &root.join("seed-backup"),
            &root.join("seed-delete"),
            true,
        )
        .unwrap();
    }
    let mut history = vec![first, seed.clone()];
    let mut latest = seed;
    for idx in 0..edits {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(format!(";note{idx:02}").as_bytes())
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(format!(";head{idx:02}").as_bytes())
            .unwrap();
        latest = c
            .upload_unit_inventory_typed(
                unit,
                &source,
                &packed_inventory_for_test(&source),
                &opts,
                &up,
                Some(&latest.plan_id),
                &desc,
            )
            .unwrap();
        history.push(latest.clone());
    }
    let new_catalog = if cataloged {
        let old = c.read_library_catalog(key).unwrap();
        Some(
            c.publish_library_catalog(
                key,
                old.as_ref().map(|v| v.catalog_id.as_str()),
                &[latest],
                &[],
            )
            .unwrap(),
        )
    } else {
        None
    };
    (source, history, old_catalog, new_catalog)
}

#[test]
fn combined_copy_one_root_with_faults_then_separate_verified_reclaims() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [170; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let unit = "combo";
    let (source, mut history, old_catalog, previous_catalog) =
        combined_setup(&c, unit, &d.path().join("setup"), &key, 5, true);
    // Actual gate4 ordinary sync 413 fallback leaves legacy metadata parts
    // as well as the immutable manifest, alongside prior direct sources.
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.meta"))
        .unwrap()
        .write_all(b";legacy-part")
        .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.head"))
        .unwrap()
        .write_all(b";legacy-head")
        .unwrap();
    server.state.lock().unwrap().container_put_limit = Some(1);
    let fallback = c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &packed_inventory_for_test(&source),
            &SyncOptions::new(key),
            &d.path().join("fallback-upload"),
            Some(&history.last().unwrap().plan_id),
            &packed_descriptor_for_test(),
        )
        .unwrap();
    server.state.lock().unwrap().container_put_limit = None;
    assert!(fallback
        .files
        .iter()
        .filter(|f| f.relative_path.starts_with("unit."))
        .all(|f| f.chunks.last().unwrap().direct_locator.is_none()));
    let new_catalog = Some(
        c.publish_library_catalog(
            &key,
            Some(&previous_catalog.unwrap().catalog_id),
            &[fallback.clone()],
            &[],
        )
        .unwrap(),
    );
    history.push(fallback);
    let latest = history.last().unwrap();
    let p = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
    assert_eq!(p.direct.candidates.len(), 5);
    assert_eq!(p.legacy.candidates.len(), 9);
    assert_eq!(
        p.legacy
            .candidates
            .iter()
            .filter(|v| matches!(v.object, litshop_sync::CompactionObjectId::Chunk { .. }))
            .count(),
        2
    );
    assert_eq!(p.estimated_copy_files, 7);
    assert_eq!(p.estimated_fixed_files_avoided_vs_two_publications, 5);
    let dir_path = "/units/combo/DIRHEAD.enc";
    let storage_path = "/units/combo/STORAGEHEAD.enc";
    let media_path = format!(
        "/units/combo/files/{}/000000000000.part.enc",
        history[0]
            .files
            .iter()
            .find(|f| f.relative_path == "video.bin")
            .unwrap()
            .file_plan_id
    );
    let snapshot = || {
        let s = server.state.lock().unwrap();
        (
            s.files.len(),
            s.files.values().map(|(b, _)| b.len() as u64).sum::<u64>(),
            s.files[dir_path].clone(),
            s.files[storage_path].clone(),
            s.puts[dir_path],
            s.puts[storage_path],
            s.puts[&media_path],
            s.gets[&media_path],
            s.delete_paths
                .iter()
                .filter(|p| p.starts_with("/units/"))
                .count(),
        )
    };
    let before = snapshot();
    // Stale catalog/dir/storage review and empty nested plan must fail without publication.
    for path in [dir_path, storage_path, "/catalog/CATALOGHEAD.enc"] {
        let saved = server.state.lock().unwrap().files[path].clone();
        server.state.lock().unwrap().files.get_mut(path).unwrap().1 = "\"different\"".into();
        assert!(c
            .execute_combined_maintenance(&p, &key, &d.path().join("stale"))
            .is_err());
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.into(), saved);
    }
    let journal = d.path().join("combined");
    let direct_cap = (p.direct.candidate_wire_bytes / 2 + 30) as usize;
    let legacy_cap = (p.legacy.candidate_wire_bytes / 2
        + p.legacy
            .candidates
            .iter()
            .map(|c| c.wire_bytes)
            .max()
            .unwrap()
            / 2) as usize;
    {
        let mut s = server.state.lock().unwrap();
        s.direct_bundle_put_limit = Some(direct_cap);
        s.container_put_limit = Some(legacy_cap);
        s.fail_legacy_containers = true;
    }
    assert!(
        c.execute_combined_maintenance(&p, &key, &journal).is_err(),
        "direct targets first, legacy upload fails"
    );
    let interim = snapshot();
    assert_eq!((interim.2, interim.3), (before.2.clone(), before.3.clone()));
    let direct_puts = {
        let s = server.state.lock().unwrap();
        s.puts
            .iter()
            .filter(|(p, _)| p.contains("/storage/v4/direct-bundles/"))
            .map(|(p, n)| (p.clone(), *n))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    {
        let mut s = server.state.lock().unwrap();
        s.fail_legacy_containers = false;
        s.fail_storage_pages = true;
    }
    assert!(
        c.execute_combined_maintenance(&p, &key, &journal).is_err(),
        "both target classes saved, page upload fails"
    );
    assert_eq!(server.state.lock().unwrap().files[storage_path], before.3);
    {
        let mut s = server.state.lock().unwrap();
        s.fail_storage_pages = false;
        s.fail_after_storage_commit_get = true;
    }
    assert!(
        c.execute_combined_maintenance(&p, &key, &journal).is_err(),
        "actual commit with lost acknowledgement"
    );
    let report = c.execute_combined_maintenance(&p, &key, &journal).unwrap();
    assert!(report.resumed);
    assert_eq!(report.deleted_objects, 0);
    assert_eq!(report.relocated_direct_sources, 5);
    assert_eq!(report.relocated_legacy_objects, 9);
    assert!(report.new_bundles >= 2 && report.new_legacy_containers >= 2);
    let after = snapshot();
    assert_eq!(after.0 - before.0, report.copy_files);
    assert_eq!(
        after.1 - before.1,
        report.duplicated_ciphertext_bytes + report.map_ciphertext_bytes
    );
    assert_eq!(after.2, before.2);
    assert_eq!(after.4, before.4);
    assert_eq!(after.5 - before.5, 1);
    assert_eq!((after.6, after.7), (before.6, before.7));
    assert_eq!(after.8, before.8);
    {
        let s = server.state.lock().unwrap();
        for (path, count) in direct_puts {
            assert_eq!(
                s.puts[&path], count,
                "completed direct target must never repeat successful PUT"
            );
        }
    }
    let again = c.execute_combined_maintenance(&p, &key, &journal).unwrap();
    assert!(again.resumed);
    assert_eq!(snapshot(), after);
    // If the LOCAL combined journal is subsequently lost, gate4 remains
    // complete (unlike a format migration). Fresh review sees the exact
    // current map and neither source class is eligible for copying again.
    std::fs::remove_file(&journal).unwrap();
    let fresh = litshop_sync::DavClient::new(&server.addr, None, None).unwrap();
    let no_work = fresh
        .plan_combined_maintenance(unit, &key, 64 * 1024)
        .unwrap();
    assert!(no_work.direct.candidates.is_empty() && no_work.legacy.candidates.is_empty());
    assert_eq!(
        fresh
            .read_remote_unit_manifest(unit, &key)
            .unwrap()
            .unwrap(),
        *latest
    );
    assert_eq!(
        fresh
            .upload_unit_inventory_typed(
                unit,
                &source,
                &packed_inventory_for_test(&source),
                &SyncOptions::new(key),
                &d.path().join("after-lost-combined-journal"),
                Some(&latest.plan_id),
                &packed_descriptor_for_test()
            )
            .unwrap(),
        *latest
    );
    assert_eq!(snapshot(), after);
    // All originals remain at reviewed exact paths until separate approvals.
    let dr = c.plan_direct_container_reclaim(unit, &key).unwrap();
    assert_eq!(dr.candidates.len(), 5);
    let legacy = c.plan_unit_reclaim(unit, &key).unwrap();
    assert_eq!(legacy.candidates.len(), 9);
    let b = d.path().join("independent-direct");
    c.create_unit_reclaim_backup(&dr.backup_plan, &key, &b)
        .unwrap();
    c.execute_direct_container_reclaim(&dr, &key, &b, &d.path().join("delete-direct"), true)
        .unwrap();
    let after_direct = snapshot();
    assert_eq!(after.0 - after_direct.0, 5);
    let lr = c.plan_unit_reclaim(unit, &key).unwrap();
    let b2 = d.path().join("independent-legacy");
    c.create_unit_reclaim_backup(&lr, &key, &b2).unwrap();
    c.execute_unit_reclaim(&lr, &key, &b2, &d.path().join("delete-legacy"), true)
        .unwrap();
    let final_state = snapshot();
    assert_eq!(after_direct.0 - final_state.0, 9);
    assert_eq!(
        before.1 + report.map_ciphertext_bytes,
        final_state.1,
        "original ciphertext copied then exact duplicates reclaimed; pages retained"
    );
    assert_eq!(after.0 - final_state.0, 14);
    for (cat, m) in [
        (&old_catalog.unwrap(), &history[0]),
        (&new_catalog.unwrap(), latest),
    ] {
        let v = c
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        assert_eq!(
            c.download_catalog_unit(
                &v,
                unit,
                &d.path().join(format!("catalog-{}", cat.catalog_id)),
                &key,
                false
            )
            .unwrap(),
            *m
        );
    }
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    for (i, m) in history.iter().enumerate() {
        assert_eq!(
            c.download_unit_revision(
                unit,
                &m.plan_id,
                &d.path().join(format!("history{i}")),
                &key
            )
            .unwrap(),
            *m
        );
    }
    let recovered = d.path().join("latest");
    assert_eq!(
        c.download_unit_dir(unit, &recovered, &key).unwrap(),
        *latest
    );
    assert_eq!(
        packed_inventory_for_test(&source),
        packed_inventory_for_test(&recovered)
    );
    assert!(c.scrub_remote_unit(unit, &key).unwrap().healthy);
    eprintln!("combined actual HTTP gate4 one STORAGEHEAD CAS, zero DIRHEAD writes, direct/legacy 413 + page/candidate/ACK faults; files/bytes before={}/{} combined={}/{} direct-delete={}/{} legacy-delete={}/{}; projected fixed files avoided vs two publications={}",before.0,before.1,after.0,after.1,after_direct.0,after_direct.1,final_state.0,final_state.1,report.projected_fixed_files_avoided_vs_two_publications);
}

/// Actual same-provider comparison of independent equivalent units:
/// one combined root/page publication vs two separate publications.
#[test]
#[ignore = "requires isolated WsgiDAV with LIT_REAL_WEBDAV_ROOT"]
fn real_webdav_combined_vs_separate_maintenance_costs() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated provider");
    assert!(url.starts_with("http://127.0.0.1:"));
    let provider = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated provider root"),
    );
    assert!(provider.is_absolute());
    let d = tempfile::tempdir().unwrap();
    let key = [171; 32];
    let c = DavClient::new(&url, None, None).unwrap();
    let (source_a, history_a, old_a, new_a) =
        combined_setup(&c, "combined-a", &d.path().join("setup-a"), &key, 8, true);
    let (source_b, history_b, old_b, new_b) =
        combined_setup(&c, "combined-b", &d.path().join("setup-b"), &key, 8, true);
    fn metric(dir: &std::path::Path) -> (usize, u64) {
        let mut count = 0;
        let mut bytes = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                let (n, b) = metric(&entry.path());
                count += n;
                bytes += b;
            } else {
                count += 1;
                bytes += entry.metadata().unwrap().len();
            }
        }
        (count, bytes)
    }
    let aroot = provider.join("units/combined-a");
    let broot = provider.join("units/combined-b");
    let a_before = metric(&aroot);
    let b_before = metric(&broot);
    assert_eq!(a_before, b_before, "equivalent physical baselines");
    let dir_before = std::fs::read(aroot.join("DIRHEAD.enc")).unwrap();
    let p = c
        .plan_combined_maintenance("combined-a", &key, 64 * 1024)
        .unwrap();
    let combined = c
        .execute_combined_maintenance(&p, &key, &d.path().join("combined"))
        .unwrap();
    assert_eq!(combined.deleted_objects, 0);
    assert_eq!(
        std::fs::read(aroot.join("DIRHEAD.enc")).unwrap(),
        dir_before
    );
    let a_copied = metric(&aroot);
    let direct = c
        .plan_direct_container_consolidation("combined-b", &key, 64 * 1024)
        .unwrap();
    let dr = c
        .execute_direct_container_consolidation(&direct, &key, &d.path().join("separate-direct"))
        .unwrap();
    let b_mid = metric(&broot);
    let legacy = c
        .plan_unit_compaction("combined-b", &key, 64 * 1024)
        .unwrap();
    let lr = c
        .execute_unit_compaction(&legacy, &key, &d.path().join("separate-legacy"))
        .unwrap();
    let b_copied = metric(&broot);
    assert_eq!(dr.relocated_sources, combined.relocated_direct_sources);
    assert_eq!(lr.relocated_objects, combined.relocated_legacy_objects);
    assert_eq!(dr.new_bundles, combined.new_bundles);
    assert_eq!(lr.new_containers, combined.new_legacy_containers);
    let fewer_files = (b_copied.0 - b_before.0) - (a_copied.0 - a_before.0);
    let fewer_bytes = (b_copied.1 - b_before.1) - (a_copied.1 - a_before.1);
    assert_eq!(
        fewer_files,
        combined.projected_fixed_files_avoided_vs_two_publications
    );
    assert!(fewer_bytes > 0);
    // Reclamation remains two independent exact reviewed transactions.
    for (unit, name) in [("combined-a", "a"), ("combined-b", "b")] {
        let direct = c.plan_direct_container_reclaim(unit, &key).unwrap();
        let backup = d.path().join(format!("direct-backup-{name}"));
        c.create_unit_reclaim_backup(&direct.backup_plan, &key, &backup)
            .unwrap();
        let r = c
            .execute_direct_container_reclaim(
                &direct,
                &key,
                &backup,
                &d.path().join(format!("direct-delete-{name}")),
                true,
            )
            .unwrap();
        assert_eq!(r.deleted_objects, 8);
        let legacy = c.plan_unit_reclaim(unit, &key).unwrap();
        let backup = d.path().join(format!("legacy-backup-{name}"));
        c.create_unit_reclaim_backup(&legacy, &key, &backup)
            .unwrap();
        let r = c
            .execute_unit_reclaim(
                &legacy,
                &key,
                &backup,
                &d.path().join(format!("legacy-delete-{name}")),
                true,
            )
            .unwrap();
        assert_eq!(r.deleted_objects, 9);
    }
    let a_final = metric(&aroot);
    let b_final = metric(&broot);
    assert_eq!(a_copied.0 - a_final.0, 17);
    assert_eq!(b_copied.0 - b_final.0, 17);
    assert_eq!(b_final.0 - a_final.0, fewer_files);
    assert_eq!(b_final.1 - a_final.1, fewer_bytes);
    let a_retention = c.inspect_unit_retention("combined-a", &key).unwrap();
    let b_retention = c.inspect_unit_retention("combined-b", &key).unwrap();
    assert_eq!((metric(&aroot), metric(&broot)), (a_final, b_final));
    assert_eq!(
        b_retention.generations.len(),
        a_retention.generations.len() + 1
    );
    assert_eq!(
        b_retention.retained_map_and_target_files - a_retention.retained_map_and_target_files,
        fewer_files
    );
    assert_eq!(
        b_retention.retained_map_and_target_ciphertext_bytes
            - a_retention.retained_map_and_target_ciphertext_bytes,
        fewer_bytes as u64
    );
    assert_eq!(
        (
            a_retention.proven_reclaimable_target_files,
            b_retention.proven_reclaimable_target_files
        ),
        (0, 0)
    );
    eprintln!("genuine WsgiDAV retention proof: combined generations={} known retained objects={}/{}B, separate generations={} known retained objects={}/{}B; all authenticated ancestors and current target refs verified, no deletion",a_retention.generations.len(),a_retention.retained_map_and_target_files,a_retention.retained_map_and_target_ciphertext_bytes,b_retention.generations.len(),b_retention.retained_map_and_target_files,b_retention.retained_map_and_target_ciphertext_bytes);
    // Old exact catalogs independently pinned for both same-provider units.
    for (unit, cats, history) in [
        ("combined-a", [old_a.unwrap(), new_a.unwrap()], &history_a),
        ("combined-b", [old_b.unwrap(), new_b.unwrap()], &history_b),
    ] {
        for (cat, m) in [(&cats[0], &history[0]), (&cats[1], history.last().unwrap())] {
            let verified = c
                .open_library_catalog(Some(&cat.catalog_id), &key)
                .unwrap()
                .unwrap();
            assert_eq!(
                c.download_catalog_unit(
                    &verified,
                    unit,
                    &d.path().join(format!("catalog-{unit}-{}", cat.catalog_id)),
                    &key,
                    false
                )
                .unwrap(),
                *m
            );
        }
    }
    // Simulate catalog unavailable on disposable provider only, by moving
    // the test-owned catalog out of its served root; no source/object DELETE.
    let hidden = provider.parent().unwrap().join(format!(
        "{}.catalog-hidden",
        provider.file_name().unwrap().to_string_lossy()
    ));
    assert!(!hidden.exists());
    std::fs::rename(provider.join("catalog"), &hidden).unwrap();
    let recovery = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(c.read_library_catalog(&key).unwrap().is_none());
        for (unit, source, history) in [
            ("combined-a", &source_a, &history_a),
            ("combined-b", &source_b, &history_b),
        ] {
            for (i, m) in history.iter().enumerate() {
                assert_eq!(
                    c.download_unit_revision(
                        unit,
                        &m.plan_id,
                        &d.path().join(format!("hist-{unit}-{i}")),
                        &key
                    )
                    .unwrap(),
                    *m
                );
            }
            let dest = d.path().join(format!("latest-{unit}"));
            assert_eq!(
                c.download_unit_dir(unit, &dest, &key).unwrap(),
                *history.last().unwrap()
            );
            assert_eq!(
                packed_inventory_for_test(source),
                packed_inventory_for_test(&dest)
            );
            assert!(c.scrub_remote_unit(unit, &key).unwrap().healthy);
        }
    }));
    // Restore the test provider's catalog even on failed assertion.
    std::fs::rename(&hidden, provider.join("catalog")).unwrap();
    if let Err(e) = recovery {
        std::panic::resume_unwind(e);
    }

    eprintln!("genuine WsgiDAV equivalent units: combined {:?}->{:?}->{:?}, separate {:?}->{:?}->{:?}->{:?}; actual fewer fixed files {} and bytes {} after separately reviewed reclaim; exact all history/Catalog and no-Catalog/media restore",a_before,a_copied,a_final,b_before,b_mid,b_copied,b_final,fewer_files,fewer_bytes);
}

#[test]
#[ignore = "combined transaction worker; isolated parent only"]
fn combined_maintenance_crash_worker() {
    let root = std::path::PathBuf::from(std::env::var_os("LIT_COMBINED_CRASH_ROOT").unwrap());
    let url = std::env::var("LIT_COMBINED_CRASH_URL").unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let p: litshop_sync::CombinedMaintenancePlan =
        serde_json::from_slice(&std::fs::read(root.join("approved.json")).unwrap()).unwrap();
    let c = DavClient::new(&url, None, None).unwrap();
    let _ = c.execute_combined_maintenance(&p, &[172; 32], &root.join("combined"));
}
#[test]
fn combined_maintenance_actual_process_kill_after_direct_target() {
    let server = Server::start_parallel();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [172; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let (_, history, _, _) =
        combined_setup(&c, "combo-kill", &d.path().join("setup"), &key, 2, false);
    let p = c
        .plan_combined_maintenance("combo-kill", &key, 64 * 1024)
        .unwrap();
    assert_eq!(p.direct.candidates.len(), 2);
    std::fs::write(
        d.path().join("approved.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    let (old_ids, dir, storage) = {
        let s = server.state.lock().unwrap();
        (
            s.files
                .keys()
                .filter(|p| p.contains("/storage/v4/direct-bundles/"))
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            s.files["/units/combo-kill/DIRHEAD.enc"].clone(),
            s.files["/units/combo-kill/STORAGEHEAD.enc"].clone(),
        )
    };
    server.state.lock().unwrap().fail_legacy_containers = true;
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "combined_maintenance_crash_worker",
            "--ignored",
            "--nocapture",
        ])
        .env("LIT_COMBINED_CRASH_ROOT", d.path())
        .env("LIT_COMBINED_CRASH_URL", &server.addr)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    let new_target = loop {
        if let Some(path) = server
            .state
            .lock()
            .unwrap()
            .files
            .keys()
            .find(|p| p.contains("/storage/v4/direct-bundles/") && !old_ids.contains(*p))
            .cloned()
        {
            break path;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("child exited before real bundle PUT: {status}");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("worker did not reach real copy boundary");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(d.path().join("combined").exists());
    {
        let mut s = server.state.lock().unwrap();
        assert_eq!(s.files["/units/combo-kill/DIRHEAD.enc"], dir);
        assert_eq!(s.files["/units/combo-kill/STORAGEHEAD.enc"], storage);
        s.fail_legacy_containers = false;
    }
    assert_eq!(
        c.download_unit_dir("combo-kill", &d.path().join("before-resume"), &key)
            .unwrap(),
        *history.last().unwrap()
    );
    let done = c
        .execute_combined_maintenance(&p, &key, &d.path().join("combined"))
        .unwrap();
    assert!(done.resumed && done.deleted_objects == 0);
    {
        let s = server.state.lock().unwrap();
        assert_eq!(s.puts[&new_target], 1);
        assert_eq!(s.files["/units/combo-kill/DIRHEAD.enc"], dir);
        assert_ne!(s.files["/units/combo-kill/STORAGEHEAD.enc"], storage);
    }
    assert_eq!(
        c.download_unit_dir("combo-kill", &d.path().join("after"), &key)
            .unwrap(),
        *history.last().unwrap()
    );
    assert_eq!(
        c.download_unit_revision(
            "combo-kill",
            &history[0].plan_id,
            &d.path().join("earliest"),
            &key
        )
        .unwrap(),
        history[0]
    );
    eprintln!("actual OS kill after combined direct target PUT, before legacy/root publication; same durable journal resumed exact target without repeated successful PUT, one root publication, no DIRHEAD mutation or deletion, earliest/current recoverable");
}

#[test]
fn retention_original_direct_container_full_read_then_fresh_validator() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let tmp = tempfile::tempdir().unwrap();
    let key = [178; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let unit = "retention-direct-original";
    let (_, history, _, _) = combined_setup(&c, unit, &tmp.path().join("setup"), &key, 3, true);
    let latest = history.last().unwrap();
    let locator = latest
        .files
        .iter()
        .flat_map(|f| &f.chunks)
        .filter_map(|c| c.direct_locator.as_ref())
        .find(|loc| loc.container_id == latest.plan_id)
        .expect("latest direct tail origin is not yet consolidated");
    let path = format!(
        "/units/{unit}/storage/v3/containers/{}",
        locator.container_id
    );
    let read_counts = || {
        let s = server.state.lock().unwrap();
        (
            s.gets.get(&path).copied().unwrap_or(0),
            s.heads.get(&path).copied().unwrap_or(0),
        )
    };
    let before = read_counts();
    let proof = c.inspect_unit_retention(unit, &key).unwrap();
    let after = read_counts();
    assert_eq!(
        (after.0 - before.0, after.1 - before.1),
        (1, 1),
        "one exact full origin GET and final fresh HEAD"
    );
    assert!(
        proof
            .targets
            .iter()
            .all(|t| t.descriptor.id != locator.container_id),
        "test origin must not be a mapped physical target"
    );
    let saved = server.state.lock().unwrap().files[&path].clone();
    server.state.lock().unwrap().change_tag_after_get = Some(path.clone());
    assert!(
        c.inspect_unit_retention(unit, &key).is_err(),
        "unrelocated direct validator drift after full read must fail"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(path.clone(), saved.clone());
    server.state.lock().unwrap().files.get_mut(&path).unwrap().0[0] ^= 1;
    assert!(
        c.inspect_unit_retention(unit, &key).is_err(),
        "same length and same ETag corrupt original direct must fail full SHA"
    );
    server.state.lock().unwrap().files.insert(path, saved);
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), proof);
}

#[test]
fn retention_multigeneration_exact_proof_refuses_missing_corrupt_and_stale() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let tmp = tempfile::tempdir().unwrap();
    let key = [177; 32];
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let unit = "retained";
    let (_, history, old_catalog, new_catalog) =
        combined_setup(&c, unit, &tmp.path().join("setup"), &key, 3, true);
    let p = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
    c.execute_combined_maintenance(&p, &key, &tmp.path().join("combo"))
        .unwrap();
    // Previously reclaimed origin paths are legal; reclaim newly mapped originals
    // through existing independently backed and reviewed APIs only.
    let dp = c.plan_direct_container_reclaim(unit, &key).unwrap();
    let db = tmp.path().join("direct-backup");
    c.create_unit_reclaim_backup(&dp.backup_plan, &key, &db)
        .unwrap();
    c.execute_direct_container_reclaim(&dp, &key, &db, &tmp.path().join("direct-delete"), true)
        .unwrap();
    let lp = c.plan_unit_reclaim(unit, &key).unwrap();
    let lb = tmp.path().join("legacy-backup");
    c.create_unit_reclaim_backup(&lp, &key, &lb).unwrap();
    c.execute_unit_reclaim(&lp, &key, &lb, &tmp.path().join("legacy-delete"), true)
        .unwrap();
    let snapshot = || {
        let s = server.state.lock().unwrap();
        (s.files.clone(), s.puts.clone(), s.delete_paths.clone())
    };
    let before = snapshot();
    let gets_before = server.state.lock().unwrap().gets.clone();
    let proof = c.inspect_unit_retention(unit, &key).unwrap();
    assert_eq!(
        snapshot(),
        before,
        "inspection MUST NOT write, lock, probe or delete"
    );
    assert_eq!(proof.verified_revisions, history.len());
    assert!(proof.generations.len() >= 3 && proof.targets.len() >= 3);
    assert_eq!(proof.proven_reclaimable_target_files, 0);
    assert_eq!(proof.deleted_objects, 0);
    assert!(proof.unknown_unpublished_objects_not_classified);
    assert!(proof.targets.iter().all(|t| t.current_reference_count > 0));
    assert!(proof
        .targets
        .iter()
        .any(|t| t.historical_generation_references > 0));
    for cat in [old_catalog.unwrap(), new_catalog.unwrap()] {
        assert!(proof
            .catalog_pins
            .iter()
            .any(|p| p.catalog_id == cat.catalog_id && !p.entries.is_empty()));
    }
    let prefix = format!("/units/{unit}/storage/");
    let mut exact = Vec::new();
    for g in &proof.generations {
        exact.push(format!("{prefix}v3/maps/{}", g.generation));
        for p in &g.pages {
            exact.push(format!(
                "{prefix}v3/pages/{}/{:08}.enc",
                g.generation, p.index
            ));
        }
    }
    for t in &proof.targets {
        exact.push(format!(
            "{prefix}{}/{}",
            if t.kind == "direct_bundle" {
                "v4/direct-bundles"
            } else {
                "v3/containers"
            },
            t.descriptor.id
        ));
    }
    // Each small retained physical target fits the operation's bounded
    // ciphertext spool, and must be fully fetched once (not per scan).
    let target_paths = &exact[(exact.len() - proof.targets.len())..];
    assert!(
        proof
            .targets
            .iter()
            .map(|t| t.descriptor.wire_bytes)
            .sum::<u64>()
            < 128 * 1024 * 1024
    );
    let gets_after = server.state.lock().unwrap().gets.clone();
    for path in target_paths {
        assert_eq!(
            gets_after.get(path).copied().unwrap_or(0)
                - gets_before.get(path).copied().unwrap_or(0),
            1,
            "target must receive one authenticated full GET: {path}"
        );
    }
    // No cross-operation receipt: the repeat proves the same exact
    // result from fresh validators and whole target ciphertext again.
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), proof);
    let gets_repeat = server.state.lock().unwrap().gets.clone();
    for path in target_paths {
        assert_eq!(
            gets_repeat.get(path).copied().unwrap_or(0)
                - gets_after.get(path).copied().unwrap_or(0),
            1,
            "fresh proof must reauthenticate target: {path}"
        );
    }
    assert_eq!(exact.len(), proof.retained_map_and_target_files);
    let bytes = exact
        .iter()
        .map(|p| before.0[p].0.len() as u64)
        .sum::<u64>();
    assert_eq!(bytes, proof.retained_map_and_target_ciphertext_bytes);
    // An old root and an old page are mandatory even when current unit
    // remains readable. Target corruption with unchanged strong ETag also
    // must fail, not produce a misleading deletion candidate.
    let historical = &proof.generations[1];
    let old_root = format!("{prefix}v3/maps/{}", historical.generation);
    let old_page = format!(
        "{prefix}v3/pages/{}/{:08}.enc",
        historical.generation, historical.pages[0].index
    );
    let target = exact.last().unwrap();
    for path in [&old_root, &old_page, target] {
        let saved = server.state.lock().unwrap().files.remove(path).unwrap();
        assert!(
            c.inspect_unit_retention(unit, &key).is_err(),
            "missing authenticated object {path}"
        );
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.clone(), saved.clone());
        server.state.lock().unwrap().files.get_mut(path).unwrap().0[0] ^= 1;
        assert!(
            c.inspect_unit_retention(unit, &key).is_err(),
            "same ETag corrupted object {path}"
        );
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.clone(), saved);
    }
    server.state.lock().unwrap().change_tag_after_get = Some(target.clone());
    assert!(
        c.inspect_unit_retention(unit, &key).is_err(),
        "fresh final HEAD must catch changed target validator after full GET"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(target.clone(), before.0[target].clone());
    let catalog_head = "/catalog/CATALOGHEAD.enc";
    let storage_head = format!("/units/{unit}/STORAGEHEAD.enc");
    for path in [&storage_head, catalog_head] {
        server.state.lock().unwrap().change_tag_after_get = Some(path.to_owned());
        assert!(
            c.inspect_unit_retention(unit, &key).is_err(),
            "concurrent pointer validator changed"
        );
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.to_owned(), before.0[path].clone());
    }
    // An authenticated catalog pointer with missing ancestor is not the same
    // as an absent catalog; no proof until chain restored.
    let old_cat_pin = proof.catalog_pins.last().unwrap();
    let old_catalog_path = before
        .0
        .keys()
        .find(|p| p.starts_with("/catalog/") && p.contains(&old_cat_pin.catalog_id))
        .unwrap()
        .clone();
    let saved = server
        .state
        .lock()
        .unwrap()
        .files
        .remove(&old_catalog_path)
        .unwrap();
    assert!(c.inspect_unit_retention(unit, &key).is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(old_catalog_path, saved);
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), proof);
    assert_eq!(snapshot(), before);
    // No-catalog snapshot is independently proven but makes no statement
    // about missing external/past catalog pins or orphan objects.
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    let independent = c.inspect_unit_retention(unit, &key).unwrap();
    assert!(independent.catalog_head.is_none() && independent.catalog_pins.is_empty());
    assert_eq!(independent.targets, proof.targets);
    assert_eq!(
        independent.verified_logical_inventory_sha256,
        proof.verified_logical_inventory_sha256
    );
    eprintln!("retention actual HTTP generations={} catalog_generations={} history={} known retained files={} bytes={} targets={} reclaimable=0; missing/corrupt old roots/pages/targets, missing catalog ancestor and stale storage/catalog tags all refused; no-catalog proof exact and read-only",proof.generations.len(),proof.catalog_pins.len(),proof.verified_revisions,proof.retained_map_and_target_files,proof.retained_map_and_target_ciphertext_bytes,proof.targets.len());
}

fn ancestry_source_path(unit: &str, source: &litshop_sync::AncestryArchiveSource) -> String {
    if let Some(page) = source.object.page {
        format!(
            "/units/{unit}/storage/v3/pages/{}/{page:08}.enc",
            source.object.generation
        )
    } else {
        format!("/units/{unit}/storage/v3/maps/{}", source.object.generation)
    }
}
#[test]
fn ancestry_archive_stage_resume_and_quarantine_proof() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [178; 32];
    let unit = "archive-stage";
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let (source, history, old, new) =
        combined_setup(&c, unit, &d.path().join("setup"), &key, 3, true);
    let combined = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
    c.execute_combined_maintenance(&combined, &key, &d.path().join("combo"))
        .unwrap();
    let plan = c.plan_ancestry_archive(unit, &key, 64 * 1024).unwrap();
    assert!(plan.sources.len() > 3);
    let prefix = format!(
        "/units/{unit}/storage/ancestry-staging/v1/{}/",
        plan.archive_id
    );
    let before = server.state.lock().unwrap().files.clone();
    let root = ancestry_source_path(unit, &plan.sources[0]);
    let head = format!("/units/{unit}/STORAGEHEAD.enc");
    let idx = format!("{prefix}index.enc");
    let source_total = plan.sources.iter().map(|s| s.ciphertext_bytes).sum::<u64>();
    assert!(source_total < 64 * 1024);
    // Stale original even with same plaintext fails exact reviewed ciphertext/validator.
    server.state.lock().unwrap().files.get_mut(&root).unwrap().1 = "\"changed\"".into();
    assert!(c.stage_ancestry_archive(&plan, &key).is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(root.clone(), before[&root].clone());
    // Changed current pointer ETag is a stale plan, cannot stage or publish.
    server.state.lock().unwrap().files.get_mut(&head).unwrap().1 = "\"changed\"".into();
    assert!(c.stage_ancestry_archive(&plan, &key).is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(head.clone(), before[&head].clone());
    let cap = (plan
        .sources
        .iter()
        .map(|s| s.ciphertext_bytes)
        .max()
        .unwrap()
        + 40) as usize;
    assert!((cap as u64) < source_total);
    {
        let mut s = server.state.lock().unwrap();
        s.ancestry_pack_put_limit = Some(cap);
        s.fail_after_ancestry_pack_get = true;
    }
    assert!(
        c.stage_ancestry_archive(&plan, &key).is_err(),
        "actual pack copied, GET/ACK unavailable"
    );
    assert!(!server.state.lock().unwrap().files.contains_key(&idx));
    // Retry against same reviewed archive UUID; a successfully copied pack
    // is verified, not overwritten. A failed index leaves only staged bytes.
    server.state.lock().unwrap().pending_failed_gets.clear();
    server.state.lock().unwrap().fail_ancestry_index = true;
    assert!(c.stage_ancestry_archive(&plan, &key).is_err());
    assert!(!server.state.lock().unwrap().files.contains_key(&idx));
    let copied = server
        .state
        .lock()
        .unwrap()
        .puts
        .iter()
        .filter(|(p, _)| p.starts_with(&prefix) && p.contains("/packs/"))
        .map(|(p, n)| (p.clone(), *n))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert!(copied.len() > 1);
    {
        let mut s = server.state.lock().unwrap();
        s.fail_ancestry_index = false;
        s.drop_after_ancestry_index_put = true;
    }
    let report = c.stage_ancestry_archive(&plan, &key).unwrap();
    assert_eq!(
        report,
        c.verify_ancestry_archive(unit, &plan.archive_id, &key)
            .unwrap()
    );
    assert_eq!(report, c.stage_ancestry_archive(&plan, &key).unwrap());
    assert_eq!(report.archive_old_sources, plan.sources.len());
    assert_eq!(report.verified_revisions, history.len());
    assert_eq!(report.archive_pack_files, copied.len());
    assert!(!report.live_published && report.deleted_objects == 0);
    let after = server.state.lock().unwrap().files.clone();
    for (p, v) in &before {
        assert_eq!(
            after.get(p),
            Some(v),
            "existing physical object changed {p}"
        );
    }
    assert_eq!(after.len() - before.len(), report.archive_pack_files + 1);
    assert_eq!(
        after
            .iter()
            .filter(|(p, _)| p.starts_with(&prefix))
            .map(|(_, v)| v.0.len() as u64)
            .sum::<u64>(),
        report.archive_known_ciphertext_bytes
    );
    for (p, n) in &copied {
        assert_eq!(
            server.state.lock().unwrap().puts[p],
            *n,
            "successfully copied pack repeated"
        );
    }
    assert!(server.state.lock().unwrap().rejected > 0);
    // Authenticated index is the completion marker; no pack listing may
    // substitute for it, even if all candidate packs are still present.
    let saved_index = server.state.lock().unwrap().files.remove(&idx).unwrap();
    assert!(c
        .verify_ancestry_archive(unit, &plan.archive_id, &key)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(idx.clone(), saved_index.clone());
    server.state.lock().unwrap().files.get_mut(&idx).unwrap().0[0] ^= 1;
    assert!(c
        .verify_ancestry_archive(unit, &plan.archive_id, &key)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(idx.clone(), saved_index);
    assert!(c
        .verify_ancestry_archive(unit, &plan.archive_id, &[180; 32])
        .is_err());
    server.state.lock().unwrap().files.get_mut(&head).unwrap().1 = "\"stale-proof\"".into();
    assert!(c
        .verify_ancestry_archive(unit, &plan.archive_id, &key)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(head.clone(), before[&head].clone());
    // Quarantine only synthetic old map/page objects. Ordinary retention
    // remains strict and fails; explicitly staged archive verifier resolves
    // all old identities with no fallback, and normal data download uses
    // intact current root. There is deliberately no new live gate.
    {
        let mut s = server.state.lock().unwrap();
        for src in &plan.sources {
            s.files.remove(&ancestry_source_path(unit, src)).unwrap();
        }
    }
    assert!(c.inspect_unit_retention(unit, &key).is_err());
    assert_eq!(
        c.verify_ancestry_archive(unit, &plan.archive_id, &key)
            .unwrap(),
        report
    );
    let any_pack = copied.keys().next().unwrap().clone();
    let saved = server
        .state
        .lock()
        .unwrap()
        .files
        .remove(&any_pack)
        .unwrap();
    assert!(c
        .verify_ancestry_archive(unit, &plan.archive_id, &key)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(any_pack.clone(), saved.clone());
    server
        .state
        .lock()
        .unwrap()
        .files
        .get_mut(&any_pack)
        .unwrap()
        .0[0] ^= 1;
    assert!(c
        .verify_ancestry_archive(unit, &plan.archive_id, &key)
        .is_err());
    server.state.lock().unwrap().files.insert(any_pack, saved);
    for cat in [old.unwrap(), new.unwrap()] {
        let v = c
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        let m = cat.entries.iter().find(|e| e.unit_id == unit).unwrap();
        assert_eq!(
            c.download_catalog_unit(
                &v,
                unit,
                &d.path().join(format!("cat-{}", cat.catalog_id)),
                &key,
                false
            )
            .unwrap()
            .plan_id,
            m.plan_id
        );
    }
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    let independent = c
        .verify_ancestry_archive(unit, &plan.archive_id, &key)
        .unwrap();
    assert!(!independent.current_catalog_verified);
    assert_eq!(
        independent.verified_logical_inventory_sha256,
        report.verified_logical_inventory_sha256
    );
    for (i, m) in history.iter().enumerate() {
        assert_eq!(
            *m,
            c.download_unit_revision(unit, &m.plan_id, &d.path().join(format!("hist{i}")), &key)
                .unwrap()
        );
    }
    let recovered = d.path().join("recovered");
    c.download_unit_dir(unit, &recovered, &key).unwrap();
    assert_eq!(
        packed_inventory_for_test(&source),
        packed_inventory_for_test(&recovered)
    );
    // Restore every quarantined original from test fixture. No actual DELETE
    // requests for any unit source path; test simulates unavailability only.
    {
        let mut s = server.state.lock().unwrap();
        for src in &plan.sources {
            let p = ancestry_source_path(unit, src);
            s.files.insert(p.clone(), before[&p].clone());
        }
        for (p, v) in before.iter().filter(|(p, _)| p.starts_with("/catalog/")) {
            s.files.insert(p.clone(), v.clone());
        }
    }
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), plan.baseline);
    assert_eq!(
        c.verify_ancestry_archive(unit, &plan.archive_id, &key)
            .unwrap(),
        report
    );
    eprintln!("actual HTTP ancestry staging: {} old sources {}B copied into {} packs + 1 index={}B; physical files {}->{}; simulated quarantine old originals {} (NOT DELETE); exact history {} revisions; 413, stale tag, pack ACK, index fail/ACK, missing/corrupt pack fail closed; no gate/live pointer changed",report.archive_old_sources,source_total,report.archive_pack_files,report.archive_known_ciphertext_bytes,before.len(),after.len(),report.archive_old_sources,report.verified_revisions);
}

#[test]
#[ignore = "actual isolated WsgiDAV provider only"]
fn real_webdav_ancestry_archive_staging_quarantine() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated provider");
    assert!(url.starts_with("http://127.0.0.1:"));
    let provider = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated provider root"),
    );
    let d = tempfile::tempdir().unwrap();
    let key = [179; 32];
    let unit = "genuine-ancestry";
    let c = DavClient::new(&url, None, None).unwrap();
    let (source, history, old, new) =
        combined_setup(&c, unit, &d.path().join("setup"), &key, 6, true);
    let combined = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
    c.execute_combined_maintenance(&combined, &key, &d.path().join("combo"))
        .unwrap();
    fn metric(dir: &std::path::Path) -> (usize, u64) {
        let mut result = (0, 0);
        for item in std::fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            if item.file_type().unwrap().is_dir() {
                let (n, b) = metric(&item.path());
                result.0 += n;
                result.1 += b;
            } else {
                result.0 += 1;
                result.1 += item.metadata().unwrap().len();
            }
        }
        result
    }
    let unit_root = provider.join("units").join(unit);
    let before = metric(&unit_root);
    let dir = std::fs::read(unit_root.join("DIRHEAD.enc")).unwrap();
    let storage = std::fs::read(unit_root.join("STORAGEHEAD.enc")).unwrap();
    let plan = c.plan_ancestry_archive(unit, &key, 64 * 1024).unwrap();
    let report = c.stage_ancestry_archive(&plan, &key).unwrap();
    let staged = metric(&unit_root);
    assert_eq!(staged.0 - before.0, report.archive_pack_files + 1);
    assert_eq!(staged.1 - before.1, report.archive_known_ciphertext_bytes);
    assert_eq!(
        c.verify_ancestry_archive(unit, &plan.archive_id, &key)
            .unwrap(),
        report
    );
    assert_eq!(c.stage_ancestry_archive(&plan, &key).unwrap(), report);
    assert_eq!(metric(&unit_root), staged);
    assert_eq!(std::fs::read(unit_root.join("DIRHEAD.enc")).unwrap(), dir);
    assert_eq!(
        std::fs::read(unit_root.join("STORAGEHEAD.enc")).unwrap(),
        storage
    );
    assert!(!report.live_published && report.deleted_objects == 0);
    // Synthetic provider filesystem quarantine only. Never use HTTP DELETE
    // for old ancestry; restore originals even if a verification assertion fails.
    let quarantine = tempfile::Builder::new()
        .prefix("ancestry-originals-")
        .tempdir_in(provider.parent().unwrap())
        .unwrap();
    let mut moved = Vec::new();
    for (i, s) in plan.sources.iter().enumerate() {
        let from = provider.join(ancestry_source_path(unit, s).trim_start_matches('/'));
        let to = quarantine.path().join(format!("old-{i}"));
        if let Err(e) = std::fs::rename(&from, &to) {
            for (f, t) in moved.iter().rev() {
                std::fs::rename(t, f).unwrap();
            }
            panic!("synthetic quarantine failed: {e}");
        }
        moved.push((from, to));
    }
    let hidden_catalog = quarantine.path().join("catalog");
    let mut catalog_moved = false;
    let quarantined = metric(&unit_root);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_eq!(staged.0 - quarantined.0, report.archive_old_sources);
        assert_eq!(
            staged.1 - quarantined.1,
            report.archive_old_source_ciphertext_bytes
        );
        assert!(
            c.inspect_unit_retention(unit, &key).is_err(),
            "ordinary current wire format never infers archive"
        );
        assert_eq!(
            c.verify_ancestry_archive(unit, &plan.archive_id, &key)
                .unwrap(),
            report
        );
        for cat in [old.unwrap(), new.unwrap()] {
            let v = c
                .open_library_catalog(Some(&cat.catalog_id), &key)
                .unwrap()
                .unwrap();
            let entry = cat.entries.iter().find(|e| e.unit_id == unit).unwrap();
            assert_eq!(
                c.download_catalog_unit(
                    &v,
                    unit,
                    &d.path().join(format!("cat-{}", cat.catalog_id)),
                    &key,
                    false
                )
                .unwrap()
                .plan_id,
                entry.plan_id
            );
        }
        std::fs::rename(provider.join("catalog"), &hidden_catalog).unwrap();
        catalog_moved = true;
        let proof = c
            .verify_ancestry_archive(unit, &plan.archive_id, &key)
            .unwrap();
        assert!(!proof.current_catalog_verified);
        assert_eq!(
            proof.verified_logical_inventory_sha256,
            report.verified_logical_inventory_sha256
        );
        for (i, m) in history.iter().enumerate() {
            assert_eq!(
                *m,
                c.download_unit_revision(
                    unit,
                    &m.plan_id,
                    &d.path().join(format!("history{i}")),
                    &key
                )
                .unwrap()
            );
        }
        let recovered = d.path().join("recovered");
        c.download_unit_dir(unit, &recovered, &key).unwrap();
        assert_eq!(
            packed_inventory_for_test(&source),
            packed_inventory_for_test(&recovered)
        );
    }));
    if catalog_moved {
        std::fs::rename(&hidden_catalog, provider.join("catalog")).unwrap();
    }
    for (from, to) in moved.iter().rev() {
        std::fs::rename(to, from).unwrap();
    }
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
    assert_eq!(metric(&unit_root), staged);
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), plan.baseline);
    assert_eq!(
        c.verify_ancestry_archive(unit, &plan.archive_id, &key)
            .unwrap(),
        report
    );
    eprintln!("genuine WsgiDAV ancestry copy-only staged {:?}->{:?}; isolated temporary old-object quarantine {:?} (all originals restored to {:?}); {} exact old ciphertext sources into {} packs + 1 index; all historical/Catalog/no-Catalog source exact, live gate unchanged, zero DELETE",before,staged,quarantined,metric(&unit_root),report.archive_old_sources,report.archive_pack_files);
}

#[test]
fn live_ancestry_activation_partial_gate_repair_and_gate5_copy_maintenance() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [181; 32];
    let unit = "live-ancestry";
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let (source, mut history, old_catalog, new_catalog) =
        combined_setup_impl(&c, unit, &d.path().join("setup"), &key, 3, true, false);
    let combo = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
    c.execute_combined_maintenance(&combo, &key, &d.path().join("before-activation-combo"))
        .unwrap();
    let before_review = {
        let s = server.state.lock().unwrap();
        (s.files.clone(), s.puts.clone(), s.delete_paths.clone())
    };
    let too_small = c.inspect_unit_compactability(unit, &key, 41).unwrap();
    assert!(matches!(
        too_small.review,
        litshop_sync::CompactabilityReview::Blocked { .. }
    ));
    let reviewed = c
        .inspect_unit_compactability(unit, &key, 64 * 1024)
        .unwrap();
    let archived = match reviewed.review {
        litshop_sync::CompactabilityReview::StageArchive {
            plan,
            planned_index_objects: 1,
            ..
        } => plan,
        _ => panic!("complete gate4 needs exact copy-only review"),
    };
    {
        let s = server.state.lock().unwrap();
        assert_eq!(
            (s.files.clone(), s.puts.clone(), s.delete_paths.clone()),
            before_review
        );
    }
    let staged = c.stage_ancestry_archive(&archived, &key).unwrap();
    let p = c
        .plan_live_ancestry_activation(unit, &archived.archive_id, &key)
        .unwrap();
    let dir_path = format!("/units/{unit}/DIRHEAD.enc");
    let storage_path = format!("/units/{unit}/STORAGEHEAD.enc");
    let snapshot = || {
        let s = server.state.lock().unwrap();
        (
            s.files.clone(),
            s.puts.clone(),
            s.delete_paths
                .iter()
                .filter(|p| p.starts_with("/units/"))
                .cloned()
                .collect::<Vec<_>>(),
        )
    };
    let before = snapshot();
    assert!(c.execute_live_ancestry_activation(&p, &key, false).is_err());
    assert_eq!(snapshot(), before);
    // Actual immutable root/page failure before publication.
    server.state.lock().unwrap().fail_storage_pages = true;
    assert!(c.execute_live_ancestry_activation(&p, &key, true).is_err());
    {
        let s = server.state.lock().unwrap();
        assert_eq!(s.files[&dir_path], before.0[&dir_path]);
        assert_eq!(s.files[&storage_path], before.0[&storage_path]);
    }
    {
        let mut s = server.state.lock().unwrap();
        s.fail_storage_pages = false;
        s.fail_after_storage_commit_get = true;
    }
    assert!(
        c.execute_live_ancestry_activation(&p, &key, true).is_err(),
        "root4 committed; confirmation unavailable before gate5"
    );
    let partial = snapshot();
    assert_eq!(partial.0[&dir_path], before.0[&dir_path]);
    assert_ne!(partial.0[&storage_path], before.0[&storage_path]);
    for (path, bytes) in &before.0 {
        if path != &storage_path {
            assert_eq!(partial.0.get(path), Some(bytes));
        }
    }
    assert_eq!(
        partial.2, before.2,
        "activation must not DELETE any originals"
    );
    assert_eq!(
        c.read_remote_unit_manifest(unit, &key).unwrap().unwrap(),
        *history.last().unwrap(),
        "partial gate can recover current payload"
    );
    assert!(
        c.inspect_unit_retention(unit, &key).is_err(),
        "ordinary retention must not declare incomplete gate healthy"
    );
    assert!(c.plan_unit_compaction(unit, &key, 64 * 1024).is_err());
    assert!(c
        .plan_direct_container_consolidation(unit, &key, 64 * 1024)
        .is_err());
    assert!(c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &packed_inventory_for_test(&source),
            &SyncOptions::new(key),
            &d.path().join("partial-upload"),
            Some(&history.last().unwrap().plan_id),
            &packed_descriptor_for_test()
        )
        .is_err());
    // Simulate total loss of reviewed local activation plan; only exact
    // authenticated candidate and immutable archive remain remotely.
    drop(p);
    let fresh = DavClient::new(&server.addr, None, None).unwrap();
    let repair = fresh.plan_live_ancestry_gate_repair(unit, &key).unwrap();
    assert!(repair.repair_storage_etag.is_some());
    server.state.lock().unwrap().fail_dir_head_put = true;
    assert!(fresh
        .execute_live_ancestry_activation(&repair, &key, true)
        .is_err());
    assert_eq!(snapshot().0, partial.0);
    {
        let mut s = server.state.lock().unwrap();
        s.fail_dir_head_put = false;
        s.drop_dir_head_after_commit = true;
    }
    let report = fresh
        .execute_live_ancestry_activation(&repair, &key, true)
        .unwrap();
    assert_eq!(
        (
            report.directory_format_version,
            report.storage_map_format_version
        ),
        (5, 4)
    );
    assert!(report.live_published && report.resumed && !report.already_completed);
    assert_eq!(report.deleted_objects, 0);
    assert_eq!(
        report.exact_archived_originals_retained,
        archived.sources.len()
    );
    assert_eq!(
        report.verified_logical_inventory_sha256,
        staged.verified_logical_inventory_sha256
    );
    let completed = snapshot();
    assert_eq!(
        partial.0.keys().collect::<std::collections::BTreeSet<_>>(),
        completed.0.keys().collect()
    );
    assert_eq!(
        partial
            .0
            .iter()
            .filter(|(p, v)| completed.0.get(*p) != Some(*v))
            .map(|(p, _)| p)
            .collect::<Vec<_>>(),
        vec![&dir_path]
    );
    assert_eq!(completed.2, before.2);
    let repeated = fresh
        .execute_live_ancestry_activation(&repair, &key, true)
        .unwrap();
    assert!(repeated.already_completed && repeated.resumed);
    assert_eq!(snapshot(), completed);
    let compact = c
        .inspect_unit_compactability(unit, &key, 64 * 1024)
        .unwrap();
    assert!(matches!(
        compact.review,
        litshop_sync::CompactabilityReview::ReclaimArchivedOriginals { .. }
    ));
    assert_eq!(
        compact.exact_archived_originals_present,
        archived.sources.len()
    );
    assert_eq!(snapshot(), completed);
    let proof = c.inspect_unit_retention(unit, &key).unwrap();
    let live = proof.live_archive.as_ref().unwrap();
    assert_eq!(live.archive, report.archive);
    assert_eq!(
        (live.exact_originals_present, live.exact_originals_missing),
        (archived.sources.len(), 0)
    );
    assert_eq!(
        proof.generations.len(),
        archived.baseline.generations.len() + 1
    );
    assert_eq!(proof.proven_reclaimable_target_files, 0);
    assert_eq!(
        proof.retained_map_and_target_files,
        archived.baseline.retained_map_and_target_files
            + staged.archive_pack_files
            + 1
            + report.root_and_page_files
    );
    // Current readers fail closed on missing/corrupt authenticated archive
    // dependency even though old copies are still available.
    let prefix = format!(
        "/units/{unit}/storage/ancestry-staging/v1/{}/",
        archived.archive_id
    );
    let index_path = format!("{prefix}index.enc");
    let pack_path = completed
        .0
        .keys()
        .find(|p| p.starts_with(&prefix) && p.contains("/packs/"))
        .unwrap()
        .clone();
    // Each fresh complete proof checks the whole outer archive pack exactly
    // once and reads its independently authenticated inner ciphertext from
    // operation-local storage. This small fixture is below the fixed cap.
    let archive_packs: Vec<_> = completed
        .0
        .keys()
        .filter(|p| p.starts_with(&prefix) && p.contains("/packs/"))
        .cloned()
        .collect();
    let before_gets = server.state.lock().unwrap().gets.clone();
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), proof);
    let after_gets = server.state.lock().unwrap().gets.clone();
    for path in &archive_packs {
        assert_eq!(
            after_gets.get(path).copied().unwrap_or(0)
                - before_gets.get(path).copied().unwrap_or(0),
            1
        );
    }
    server.state.lock().unwrap().change_tag_after_get = Some(pack_path.clone());
    assert!(
        c.inspect_unit_retention(unit, &key).is_err(),
        "final fresh HEAD catches archive pack validator drift"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(pack_path.clone(), completed.0[&pack_path].clone());
    for path in [&index_path, &pack_path] {
        let saved = server.state.lock().unwrap().files.remove(path).unwrap();
        assert!(c.read_remote_unit_manifest(unit, &key).is_err());
        assert!(c.inspect_unit_retention(unit, &key).is_err());
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.clone(), saved.clone());
        server.state.lock().unwrap().files.get_mut(path).unwrap().0[0] ^= 1;
        assert!(c.read_remote_unit_manifest(unit, &key).is_err());
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.clone(), saved);
    }
    // Synthetic old-physical quarantine, *not* actual DELETE. Normal gate5
    // authenticated retention and independent historical payload recovery
    // both work with archived old roots/pages only.
    {
        let mut s = server.state.lock().unwrap();
        for old in &archived.sources {
            s.files.remove(&ancestry_source_path(unit, old)).unwrap();
        }
    }
    let compact = c
        .inspect_unit_compactability(unit, &key, 64 * 1024)
        .unwrap();
    assert!(matches!(
        compact.review,
        litshop_sync::CompactabilityReview::Blocked { .. }
    ));
    assert_eq!(
        compact.exact_archived_originals_missing,
        archived.sources.len()
    );
    assert_eq!(compact.exact_archived_original_ciphertext_bytes_present, 0);
    let quarantined = c.inspect_unit_retention(unit, &key).unwrap();
    assert_eq!(
        quarantined
            .live_archive
            .as_ref()
            .unwrap()
            .exact_originals_missing,
        archived.sources.len()
    );
    assert_eq!(
        proof.retained_map_and_target_files - quarantined.retained_map_and_target_files,
        archived.sources.len()
    );
    assert_eq!(
        quarantined.verified_logical_inventory_sha256,
        proof.verified_logical_inventory_sha256
    );
    for cat in [old_catalog.unwrap(), new_catalog.clone().unwrap()] {
        let v = c
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        let entry = cat.entries.iter().find(|v| v.unit_id == unit).unwrap();
        assert_eq!(
            c.download_catalog_unit(
                &v,
                unit,
                &d.path().join(format!("catalog-{}", cat.catalog_id)),
                &key,
                false
            )
            .unwrap()
            .plan_id,
            entry.plan_id
        );
    }
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    let independent = c.inspect_unit_retention(unit, &key).unwrap();
    assert!(independent.catalog_head.is_none());
    assert_eq!(
        independent.verified_logical_inventory_sha256,
        proof.verified_logical_inventory_sha256
    );
    for (i, m) in history.iter().enumerate() {
        assert_eq!(
            *m,
            c.download_unit_revision(unit, &m.plan_id, &d.path().join(format!("hist-{i}")), &key)
                .unwrap()
        );
    }
    let recovered = d.path().join("recovered");
    c.download_unit_dir(unit, &recovered, &key).unwrap();
    assert_eq!(
        packed_inventory_for_test(&recovered),
        packed_inventory_for_test(&source)
    );
    {
        let mut s = server.state.lock().unwrap();
        for old in &archived.sources {
            let path = ancestry_source_path(unit, old);
            s.files.insert(path.clone(), completed.0[&path].clone());
        }
        for (path, v) in completed
            .0
            .iter()
            .filter(|(p, _)| p.starts_with("/catalog/"))
        {
            s.files.insert(path.clone(), v.clone());
        }
    }
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), proof);
    // Current format ordinary uploads and all copy-only maintenance modes
    // retain the exact archive link even after native revisions advance.
    let mut cat = new_catalog.unwrap();
    for mode in ["combined", "legacy", "direct"] {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(mode.as_bytes())
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(mode.as_bytes())
            .unwrap();
        let m = c
            .upload_unit_inventory_typed(
                unit,
                &source,
                &packed_inventory_for_test(&source),
                &SyncOptions::new(key),
                &d.path().join(format!("upload-{mode}")),
                Some(&history.last().unwrap().plan_id),
                &packed_descriptor_for_test(),
            )
            .unwrap();
        cat = c
            .publish_library_catalog(&key, Some(&cat.catalog_id), &[m.clone()], &[])
            .unwrap();
        history.push(m);
        match mode {
            "combined" => {
                let p = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
                let r = c
                    .execute_combined_maintenance(&p, &key, &d.path().join("live-combo"))
                    .unwrap();
                assert_eq!(
                    (
                        r.directory_format_version,
                        r.storage_map_format_version,
                        r.deleted_objects
                    ),
                    (5, 4, 0)
                );
            }
            "legacy" => {
                let p = c.plan_unit_compaction(unit, &key, 64 * 1024).unwrap();
                let r = c
                    .execute_unit_compaction(&p, &key, &d.path().join("live-legacy"))
                    .unwrap();
                assert_eq!(
                    (
                        r.directory_format_version,
                        r.storage_map_format_version,
                        r.deleted_objects
                    ),
                    (Some(5), Some(4), 0)
                );
            }
            _ => {
                let p = c
                    .plan_direct_container_consolidation(unit, &key, 64 * 1024)
                    .unwrap();
                let r = c
                    .execute_direct_container_consolidation(&p, &key, &d.path().join("live-direct"))
                    .unwrap();
                assert_eq!(
                    (
                        r.directory_format_version,
                        r.storage_map_format_version,
                        r.deleted_objects
                    ),
                    (5, 4, 0)
                );
            }
        }
        let after = c.inspect_unit_retention(unit, &key).unwrap();
        assert_eq!(after.live_archive.as_ref().unwrap().archive, report.archive);
        assert_eq!(after.verified_revisions, history.len());
        assert_eq!(after.directory_format_version, 5);
        assert!(c.plan_unit_reclaim(unit, &key).is_err());
        assert!(c.plan_direct_container_reclaim(unit, &key).is_err());
    }
    assert_eq!(
        server
            .state
            .lock()
            .unwrap()
            .delete_paths
            .iter()
            .filter(|p| p.starts_with("/units/"))
            .cloned()
            .collect::<Vec<_>>(),
        before.2
    );
    eprintln!("live root4/gate5 actual HTTP: {} archive originals retained, {} immutable root/page copies; faulted root upload, lost root ACK, lost local plan, fresh exact gate-only repair and gate ACK, missing/corrupt linked index+pack, synthetic old-path quarantine, independent Catalog/no-Catalog history, ordinary upload and all 3 copy-only maintenance variants preserved archive, all reclaim refused",archived.sources.len(),report.root_and_page_files);
}

#[test]
#[ignore = "root4 activation process worker; isolated parent only"]
fn live_ancestry_activation_crash_worker() {
    let root = std::path::PathBuf::from(std::env::var_os("LIT_LIVE_ANCESTRY_CRASH_ROOT").unwrap());
    let url = std::env::var("LIT_LIVE_ANCESTRY_CRASH_URL").unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let p: litshop_sync::LiveAncestryActivationPlan =
        serde_json::from_slice(&std::fs::read(root.join("approved.json")).unwrap()).unwrap();
    let c = DavClient::new(&url, None, None).unwrap();
    let _ = c.execute_live_ancestry_activation(&p, &[182; 32], true);
}

#[test]
fn live_ancestry_actual_kill_after_root_before_gate_and_lost_plan() {
    let server = Server::start_parallel();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [182; 32];
    let unit = "activation-kill";
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let (_, history, _, _) =
        combined_setup_impl(&c, unit, &d.path().join("setup"), &key, 1, false, false);
    let staged = c.plan_ancestry_archive(unit, &key, 64 * 1024).unwrap();
    c.stage_ancestry_archive(&staged, &key).unwrap();
    let p = c
        .plan_live_ancestry_activation(unit, &staged.archive_id, &key)
        .unwrap();
    let path = d.path().join("approved.json");
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let dir_path = format!("/units/{unit}/DIRHEAD.enc");
    let storage_path = format!("/units/{unit}/STORAGEHEAD.enc");
    let before = server.state.lock().unwrap().files.clone();
    server.state.lock().unwrap().hold_gate_put_before_commit = true;
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "live_ancestry_activation_crash_worker",
            "--ignored",
            "--nocapture",
        ])
        .env("LIT_LIVE_ANCESTRY_CRASH_ROOT", d.path())
        .env("LIT_LIVE_ANCESTRY_CRASH_URL", &server.addr)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if server.state.lock().unwrap().gate_put_waiting {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("worker exited before gate boundary {status}");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("timeout waiting for ACTUAL storage commit and blocked DIRHEAD PUT");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    // Exact reviewed JSON lost. Synthetic lock timeout simulation (real
    // provider ordinarily releases after lease expires) before fresh repair.
    std::fs::remove_file(&path).unwrap();
    drop(p);
    {
        let mut s = server.state.lock().unwrap();
        assert_eq!(s.files[&dir_path], before[&dir_path]);
        assert_ne!(s.files[&storage_path], before[&storage_path]);
        s.release_gate_put = true;
        s.locks.remove(&dir_path);
    }
    let partial = server.state.lock().unwrap().files.clone();
    let repair = c.plan_live_ancestry_gate_repair(unit, &key).unwrap();
    let done = c
        .execute_live_ancestry_activation(&repair, &key, true)
        .unwrap();
    assert!(done.resumed && done.live_published && done.deleted_objects == 0);
    let final_files = server.state.lock().unwrap().files.clone();
    assert_eq!(partial.len(), final_files.len());
    for (p, v) in partial {
        if p != dir_path {
            assert_eq!(final_files.get(&p), Some(&v));
        }
    }
    assert_eq!(
        c.download_unit_dir(unit, &d.path().join("recovered"), &key)
            .unwrap(),
        *history.last().unwrap()
    );
    assert_eq!(
        c.inspect_unit_retention(unit, &key)
            .unwrap()
            .directory_format_version,
        5
    );
    eprintln!("actual process killed after root4 storage publication and before gate5 commit, lost reviewed JSON; after synthetic old lock expiry, fresh exact repair only DIRHEAD, all original source copies retained");
}

#[test]
fn current_inflight_directory_writer_blocks_after_partial_root4() {
    let server = Server::start_parallel();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [183; 32];
    let unit = "activation-inflight";
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let (source, history, _, _) =
        combined_setup_impl(&c, unit, &d.path().join("setup"), &key, 1, false, false);
    let staged = c.plan_ancestry_archive(unit, &key, 64 * 1024).unwrap();
    c.stage_ancestry_archive(&staged, &key).unwrap();
    let p = c
        .plan_live_ancestry_activation(unit, &staged.archive_id, &key)
        .unwrap();
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.meta"))
        .unwrap()
        .write_all(b";offline-inflight-edit")
        .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.head"))
        .unwrap()
        .write_all(b";offline-inflight-head")
        .unwrap();
    let dir_path = format!("/units/{unit}/DIRHEAD.enc");
    let before = server.state.lock().unwrap().files[&dir_path].clone();
    {
        let mut s = server.state.lock().unwrap();
        s.hold_manifest_ack = true;
    }
    let url = server.addr.clone();
    let src = source.clone();
    let journal = d.path().join("stale-inflight");
    let journal_check = journal.clone();
    let prior = history.last().unwrap().plan_id.clone();
    let worker = std::thread::spawn(move || {
        let peer = DavClient::new(&url, None, None).unwrap();
        peer.upload_unit_inventory_typed(
            unit,
            &src,
            &packed_inventory_for_test(&src),
            &SyncOptions::new(key),
            &journal,
            Some(&prior),
            &packed_descriptor_for_test(),
        )
    });
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    while !server.state.lock().unwrap().manifest_ack_waiting {
        assert!(
            Instant::now() < deadline,
            "inflight writer did not reach immutable manifest PUT"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    server.state.lock().unwrap().fail_dir_head_put = true;
    assert!(
        c.execute_live_ancestry_activation(&p, &key, true).is_err(),
        "activate root4 but intentionally fail gate5"
    );
    assert_eq!(server.state.lock().unwrap().files[&dir_path], before);
    {
        let mut s = server.state.lock().unwrap();
        s.fail_dir_head_put = false;
        s.release_manifest_ack = true;
    }
    let error = worker.join().unwrap().unwrap_err();
    assert!(
        format!("{error:#}").contains("storage map changed during directory upload"),
        "unexpected stale guard {error:#}"
    );
    assert!(
        journal_check.exists(),
        "inflight unsynced edit journal must remain"
    );
    assert_eq!(server.state.lock().unwrap().files[&dir_path], before);
    let repair = c.plan_live_ancestry_gate_repair(unit, &key).unwrap();
    c.execute_live_ancestry_activation(&repair, &key, true)
        .unwrap();
    assert_eq!(
        c.read_remote_unit_manifest(unit, &key).unwrap().unwrap(),
        *history.last().unwrap()
    );
    eprintln!("actual in-flight gate4 writer paused after staged immutable manifest PUT; partial root4/gate4 changed storage only; final locked directory CAS refused stale snapshot and retained local journal before fresh repair");
}

#[test]
#[ignore = "actual isolated WsgiDAV provider with synthetic DIRHEAD fault marker"]
fn real_webdav_live_ancestry_gate5_and_lost_plan_repair() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated provider URL");
    assert!(url.starts_with("http://127.0.0.1:"));
    let provider = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated provider root"),
    );
    let marker = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_GATE_MARKER").expect("isolated fault marker"),
    );
    assert_eq!(marker.parent(), provider.parent());
    assert!(!marker.exists());
    let d = tempfile::tempdir().unwrap();
    let key = [184; 32];
    let unit = "00000000-0000-4000-8000-000000000099";
    let c = DavClient::new(&url, None, None).unwrap();
    let (source, history, old, new) =
        combined_setup_impl(&c, unit, &d.path().join("setup"), &key, 3, true, false);
    let p = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
    c.execute_combined_maintenance(&p, &key, &d.path().join("combo"))
        .unwrap();
    let unit_root = provider.join("units").join(unit);
    fn tree(root: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
        fn walk(
            root: &std::path::Path,
            path: &std::path::Path,
            out: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
        ) {
            for entry in std::fs::read_dir(path).unwrap() {
                let e = entry.unwrap();
                if e.file_type().unwrap().is_dir() {
                    walk(root, &e.path(), out);
                } else {
                    out.insert(
                        e.path().strip_prefix(root).unwrap().to_path_buf(),
                        std::fs::read(e.path()).unwrap(),
                    );
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(root, root, &mut out);
        out
    }
    let metric = |v: &std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>| {
        (v.len(), v.values().map(Vec::len).sum::<usize>())
    };
    let original = tree(&unit_root);
    let archived = c.plan_ancestry_archive(unit, &key, 64 * 1024).unwrap();
    let staged = c.stage_ancestry_archive(&archived, &key).unwrap();
    let before = tree(&unit_root);
    let p = c
        .plan_live_ancestry_activation(unit, &archived.archive_id, &key)
        .unwrap();
    assert!(c.execute_live_ancestry_activation(&p, &key, false).is_err());
    assert_eq!(tree(&unit_root), before);
    std::fs::write(&marker, unit).unwrap();
    let outcome = c.execute_live_ancestry_activation(&p, &key, true);
    std::fs::remove_file(&marker).unwrap();
    assert!(
        outcome.is_err(),
        "actual provider injected gate PUT refusal"
    );
    drop(p); // no original reviewed JSON is available to the repairing client
    let partial = tree(&unit_root);
    let dir = std::path::Path::new("DIRHEAD.enc");
    let storage = std::path::Path::new("STORAGEHEAD.enc");
    assert_eq!(partial[dir], before[dir]);
    assert_ne!(partial[storage], before[storage]);
    for (p, v) in &before {
        if p != storage {
            assert_eq!(partial.get(p), Some(v));
        }
    }
    let fresh = DavClient::new(&url, None, None).unwrap();
    let repair = fresh.plan_live_ancestry_gate_repair(unit, &key).unwrap();
    let report = fresh
        .execute_live_ancestry_activation(&repair, &key, true)
        .unwrap();
    let after = tree(&unit_root);
    assert_eq!(partial.len(), after.len());
    assert_ne!(partial[dir], after[dir]);
    for (p, v) in &partial {
        if p != dir {
            assert_eq!(after.get(p), Some(v));
        }
    }
    assert!(report.live_published && report.resumed && report.deleted_objects == 0);
    assert_eq!(
        metric(&after).0 - metric(&before).0,
        report.root_and_page_files
    );
    assert!(
        fresh
            .execute_live_ancestry_activation(&repair, &key, true)
            .unwrap()
            .already_completed
    );
    assert_eq!(tree(&unit_root), after);
    let proof = c.inspect_unit_retention(unit, &key).unwrap();
    assert_eq!(
        proof.live_archive.as_ref().unwrap().exact_originals_present,
        archived.sources.len()
    );
    // Actual provider filesystem quarantine of test-owned archived
    // originals, outside served root. Restore on any assertion failure.
    let quarantine = tempfile::Builder::new()
        .prefix("lit-gate5-old-")
        .tempdir_in(provider.parent().unwrap())
        .unwrap();
    let mut moved = Vec::new();
    for (i, s) in archived.sources.iter().enumerate() {
        let from = provider.join(ancestry_source_path(unit, s).trim_start_matches('/'));
        let to = quarantine.path().join(format!("old-{i}"));
        if let Err(e) = std::fs::rename(&from, &to) {
            for (f, t) in moved.iter().rev() {
                std::fs::rename(t, f).unwrap();
            }
            panic!("synthetic quarantine failed:{e}");
        }
        moved.push((from, to));
    }
    let quarantined = tree(&unit_root);
    let hidden = quarantine.path().join("catalog");
    let mut catalog_moved = false;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let independent = c.inspect_unit_retention(unit, &key).unwrap();
        assert_eq!(
            independent
                .live_archive
                .as_ref()
                .unwrap()
                .exact_originals_missing,
            archived.sources.len()
        );
        assert_eq!(
            independent.verified_logical_inventory_sha256,
            staged.verified_logical_inventory_sha256
        );
        for cat in [old.unwrap(), new.unwrap()] {
            let v = c
                .open_library_catalog(Some(&cat.catalog_id), &key)
                .unwrap()
                .unwrap();
            let entry = cat.entries.iter().find(|e| e.unit_id == unit).unwrap();
            assert_eq!(
                c.download_catalog_unit(
                    &v,
                    unit,
                    &d.path().join(format!("catalog-{}", cat.catalog_id)),
                    &key,
                    false
                )
                .unwrap()
                .plan_id,
                entry.plan_id
            );
        }
        std::fs::rename(provider.join("catalog"), &hidden).unwrap();
        catalog_moved = true;
        let independent = c.inspect_unit_retention(unit, &key).unwrap();
        assert!(independent.catalog_head.is_none());
        assert_eq!(
            independent.verified_logical_inventory_sha256,
            proof.verified_logical_inventory_sha256
        );
        for (i, m) in history.iter().enumerate() {
            assert_eq!(
                *m,
                c.download_unit_revision(
                    unit,
                    &m.plan_id,
                    &d.path().join(format!("history{i}")),
                    &key
                )
                .unwrap()
            );
        }
        let restored = d.path().join("restored");
        c.download_unit_dir(unit, &restored, &key).unwrap();
        assert_eq!(
            packed_inventory_for_test(&source),
            packed_inventory_for_test(&restored)
        );
    }));
    if catalog_moved {
        std::fs::rename(&hidden, provider.join("catalog")).unwrap();
    }
    for (from, to) in moved.iter().rev() {
        std::fs::rename(to, from).unwrap();
    }
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
    assert_eq!(tree(&unit_root), after);
    assert_eq!(c.inspect_unit_retention(unit, &key).unwrap(), proof);
    assert!(c.plan_unit_reclaim(unit, &key).is_err());
    assert!(c.plan_direct_container_reclaim(unit, &key).is_err());
    eprintln!("genuine WsgiDAV gate5: physical files/bytes before archive {:?}, staged {:?}, activated {:?}; synthetic temporary old ancestry quarantine {:?}, all originals restored {:?}; denied real DIRHEAD PUT after root4 publication; fresh exact gate repair changed only DIRHEAD, archive resolves {} old objects; complete Catalog/no-Catalog history and media exact; zero old-object DELETE",metric(&original),metric(&before),metric(&after),metric(&quarantined),metric(&tree(&unit_root)),archived.sources.len());
}

fn prepare_ancestry_reclaim_history(
    c: &DavClient,
    unit: &str,
    root: &std::path::Path,
    key: &dyn litshop_sync::WireKey,
    cataloged: bool,
    extra_generations: usize,
) -> (
    std::path::PathBuf,
    Vec<litshop_sync::DirectoryManifest>,
    Option<litshop_sync::LibraryCatalog>,
    Option<litshop_sync::LibraryCatalog>,
) {
    let (source, mut history, old, mut catalog) =
        combined_setup_impl(c, unit, root, key, 2, cataloged, false);
    for n in 0..extra_generations {
        let combo = c.plan_combined_maintenance(unit, key, 64 * 1024).unwrap();
        c.execute_combined_maintenance(&combo, key, &root.join(format!("combo-{n}")))
            .unwrap();
        if n + 1 < extra_generations {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(source.join("unit.meta"))
                .unwrap()
                .write_all(format!(";generation-{n}").as_bytes())
                .unwrap();
            std::fs::OpenOptions::new()
                .append(true)
                .open(source.join("unit.head"))
                .unwrap()
                .write_all(format!(";receipt-{n}").as_bytes())
                .unwrap();
            let m = c
                .upload_unit_inventory_typed(
                    unit,
                    &source,
                    &packed_inventory_for_test(&source),
                    &SyncOptions {
                        chunk_size: 64 * 1024 * 1024,
                        key: key.encoding(),
                    },
                    &root.join(format!("edit-{n}")),
                    Some(&history.last().unwrap().plan_id),
                    &packed_descriptor_for_test(),
                )
                .unwrap();
            if let Some(prior) = catalog.as_ref() {
                catalog = Some(
                    c.publish_library_catalog(key, Some(&prior.catalog_id), &[m.clone()], &[])
                        .unwrap(),
                );
            }
            history.push(m);
        }
    }
    (source, history, old, catalog)
}
fn reclaim_live_setup(
    c: &DavClient,
    unit: &str,
    root: &std::path::Path,
    key: &[u8; 32],
    cataloged: bool,
    extra_generations: usize,
) -> (
    std::path::PathBuf,
    Vec<litshop_sync::DirectoryManifest>,
    Option<litshop_sync::LibraryCatalog>,
    Option<litshop_sync::LibraryCatalog>,
    litshop_sync::AncestryArchivePlan,
    litshop_sync::LiveAncestryActivationReport,
) {
    let (source, history, old, catalog) =
        prepare_ancestry_reclaim_history(c, unit, root, key, cataloged, extra_generations);
    let archived = c.plan_ancestry_archive(unit, key, 64 * 1024).unwrap();
    c.stage_ancestry_archive(&archived, key).unwrap();
    let migration = c
        .plan_live_ancestry_activation(unit, &archived.archive_id, key)
        .unwrap();
    let gate = c
        .execute_live_ancestry_activation(&migration, key, true)
        .unwrap();
    (source, history, old, catalog, archived, gate)
}

#[test]
fn ancestry_reclaim_verified_offline_backup_ledger_faults_and_lost_local() {
    let server = Server::start();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [185; 32];
    let unit = "ancestry-reclaim";
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let (source, history, old, new, archived, gate) =
        reclaim_live_setup(&c, unit, &d.path().join("setup"), &key, true, 2);
    let before = server.state.lock().unwrap().files.clone();
    let plan = c.plan_ancestry_reclaim(unit, &key).unwrap();
    assert_eq!(plan.candidates, archived.sources);
    assert!(plan.candidates.len() > gate.root_and_page_files + 1);
    let backup_dir = d.path().join("backup");
    let backup = c
        .create_ancestry_reclaim_backup(&plan, &key, &backup_dir)
        .unwrap();
    assert_eq!(
        litshop_sync::read_ancestry_reclaim_backup_plan(&key, &backup_dir).unwrap(),
        plan
    );
    assert_eq!(
        litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, &backup_dir).unwrap(),
        backup
    );
    assert_eq!(backup.verified_archive_sources, plan.candidates.len());
    assert_eq!(backup.logical_backup.verified_revisions, history.len());
    assert!(
        backup.verified_targets > 0
            && backup.verified_catalog_generations >= 2
            && backup.verified_map_generations >= 4
    );
    assert_eq!(
        server.state.lock().unwrap().files,
        before,
        "read-only preview/backup changed remote objects"
    );
    assert!(litshop_sync::verify_ancestry_reclaim_backup(&plan, &[186; 32], &backup_dir).is_err());
    for (n, m) in [history.first().unwrap(), history.last().unwrap()]
        .iter()
        .enumerate()
    {
        assert_eq!(
            litshop_sync::restore_ancestry_reclaim_backup(
                &plan,
                &key,
                &backup_dir,
                &m.plan_id,
                &d.path().join(format!("offline-{n}"))
            )
            .unwrap(),
            **m
        );
    }
    assert_eq!(
        packed_inventory_for_test(&d.path().join("offline-1")),
        packed_inventory_for_test(&source)
    );
    let journal = d.path().join("local-journal");
    assert!(c
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, false)
        .is_err());
    assert!(!journal.exists());
    // Corrupt a representative object in each independently verified part.
    for class in ["objects", "maps", "archive", "targets", "catalog"] {
        let path = std::fs::read_dir(backup_dir.join(class))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let bytes = std::fs::read(&path).unwrap();
        let mut bad = bytes.clone();
        bad[0] ^= 1;
        std::fs::write(&path, bad).unwrap();
        assert!(
            litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, &backup_dir).is_err(),
            "offline {class} corrupt accepted"
        );
        assert!(
            c.execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
                .is_err(),
            "corrupt backup {class} authorized DELETE"
        );
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(server.state.lock().unwrap().files, before);
    }
    let first_path = ancestry_source_path(unit, &plan.candidates[0]);
    let index_path = format!(
        "/units/{unit}/storage/ancestry-staging/v1/{}/index.enc",
        archived.archive_id
    );
    let pack_path = before
        .keys()
        .find(|p| {
            p.starts_with(&format!(
                "/units/{unit}/storage/ancestry-staging/v1/{}/packs/",
                archived.archive_id
            ))
        })
        .unwrap()
        .clone();
    let storage_path = format!("/units/{unit}/STORAGEHEAD.enc");
    for path in [&first_path, &index_path, &pack_path] {
        server.state.lock().unwrap().files.get_mut(path).unwrap().0[0] ^= 1;
        assert!(
            c.execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
                .is_err(),
            "same-ETag corrupted source/dependency authorized DELETE"
        );
        server
            .state
            .lock()
            .unwrap()
            .files
            .insert(path.clone(), before[path].clone());
    }
    server
        .state
        .lock()
        .unwrap()
        .files
        .get_mut(&storage_path)
        .unwrap()
        .1 = "\"stale-reclaim\"".into();
    assert!(c
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
        .is_err());
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(storage_path.clone(), before[&storage_path].clone());
    server
        .state
        .lock()
        .unwrap()
        .files
        .remove(&first_path)
        .unwrap();
    assert!(
        c.execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
            .is_err(),
        "unknown original absence authorized continued deletion"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(first_path.clone(), before[&first_path].clone());
    let unit_snapshot = || {
        server
            .state
            .lock()
            .unwrap()
            .files
            .iter()
            .filter(|(p, _)| p.starts_with("/units/") || p.starts_with("/catalog/"))
            .map(|(p, v)| (p.clone(), v.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let reviewed = unit_snapshot();
    server.state.lock().unwrap().ignore_delete_condition = true;
    assert!(
        c.execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
            .is_err(),
        "provider ignores conditional DELETE"
    );
    server.state.lock().unwrap().ignore_delete_condition = false;
    assert_eq!(unit_snapshot(), reviewed);
    // First genuine ledger pending PUT commits, its GET verification fails.
    // No old path has been deleted yet; exact remote intent survives.
    server
        .state
        .lock()
        .unwrap()
        .fail_after_ancestry_ledger_commit_get = true;
    assert!(c
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
        .is_err());
    assert!(server.state.lock().unwrap().files.contains_key(&first_path));
    let ledger_path = format!(
        "/units/{unit}/storage/ancestry-reclaim/v1/{}",
        archived.archive_id
    );
    assert!(server
        .state
        .lock()
        .unwrap()
        .files
        .contains_key(&ledger_path));
    // Now actual DELETE succeeds, response confirmation GET unavailable.
    server.state.lock().unwrap().fail_after_ancestry_delete_get = true;
    assert!(c
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
        .is_err());
    assert!(!server.state.lock().unwrap().files.contains_key(&first_path));
    let partial = unit_snapshot();
    std::fs::remove_file(&journal).unwrap(); // actual lost local journal
    let saved_ledger = server
        .state
        .lock()
        .unwrap()
        .files
        .remove(&ledger_path)
        .unwrap();
    assert!(
        c.execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
            .is_err(),
        "missing ledger must not infer absent source permission"
    );
    server
        .state
        .lock()
        .unwrap()
        .files
        .insert(ledger_path.clone(), saved_ledger);
    assert_eq!(unit_snapshot(), partial);
    assert!(
        c.plan_ancestry_reclaim(unit, &key).is_err(),
        "no fresh review over unknown absent originals"
    );
    let fresh = DavClient::new(&server.addr, None, None).unwrap();
    let report = fresh
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
        .unwrap();
    assert!(report.resumed && report.recovered_missing_local_journal);
    assert_eq!(report.deleted_objects, plan.candidates.len());
    assert_eq!(
        report.reclaimed_ciphertext_bytes,
        plan.candidate_ciphertext_bytes
    );
    assert_eq!(report.retained_ledger_files, 1);
    assert_eq!(report.backup, backup);
    let completed = unit_snapshot();
    let expected_removed = plan
        .candidates
        .iter()
        .map(|s| ancestry_source_path(unit, s))
        .collect::<std::collections::BTreeSet<_>>();
    let removed = reviewed
        .keys()
        .filter(|p| !completed.contains_key(*p))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(removed, expected_removed);
    assert_eq!(completed.len() + removed.len(), reviewed.len() + 1);
    for (path, wire) in &reviewed {
        if !removed.contains(path) {
            assert_eq!(completed.get(path), Some(wire));
        }
    }
    assert_eq!(
        completed[&ledger_path].0.len() as u64,
        report.retained_ledger_ciphertext_bytes
    );
    for path in &removed {
        assert_eq!(
            server
                .state
                .lock()
                .unwrap()
                .delete_paths
                .iter()
                .filter(|v| *v == path)
                .count(),
            1,
            "exact source deleted more than once"
        );
    }
    std::fs::remove_file(&journal).unwrap();
    let repeat = fresh
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
        .unwrap();
    assert!(
        repeat.resumed
            && repeat.recovered_missing_local_journal
            && repeat.deleted_objects == report.deleted_objects
    );
    assert_eq!(
        unit_snapshot(),
        completed,
        "completed retry must not write remote ledger or data"
    );
    let proof = c.inspect_unit_retention(unit, &key).unwrap();
    assert_eq!(
        proof.live_archive.as_ref().unwrap().exact_originals_missing,
        removed.len()
    );
    assert_eq!(
        proof.verified_logical_inventory_sha256,
        plan.baseline.verified_logical_inventory_sha256
    );
    for cat in [old.unwrap(), new.unwrap()] {
        let v = c
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        let entry = cat.entries.iter().find(|e| e.unit_id == unit).unwrap();
        assert_eq!(
            c.download_catalog_unit(
                &v,
                unit,
                &d.path().join(format!("cat-{}", cat.catalog_id)),
                &key,
                false
            )
            .unwrap()
            .plan_id,
            entry.plan_id
        );
    }
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|path, _| !path.starts_with("/catalog/"));
    for (i, m) in history.iter().enumerate() {
        assert_eq!(
            *m,
            c.download_unit_revision(unit, &m.plan_id, &d.path().join(format!("hist-{i}")), &key)
                .unwrap()
        );
    }
    let independent = d.path().join("independent");
    c.download_unit_dir(unit, &independent, &key).unwrap();
    assert_eq!(
        packed_inventory_for_test(&source),
        packed_inventory_for_test(&independent)
    );
    assert_eq!(
        litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, &backup_dir).unwrap(),
        backup
    );
    eprintln!("actual synthetic ancestry old-copy DELETE {} paths/{} bytes, retained ledger {}B; physical unit+Catalog files {}→{}; offline logical {} revisions, {} maps, {} catalog commits, {} archive sources, {} target copies; corrupt backup/source/index/pack, stale head, missing unexplained original, unsafe provider, lost ledger ACK, lost DELETE confirmation, missing ledger/local journal all guarded; no Catalog independent and offline history exact",report.deleted_objects,report.reclaimed_ciphertext_bytes,report.retained_ledger_ciphertext_bytes,reviewed.len(),completed.len(),backup.logical_backup.verified_revisions,backup.verified_map_generations,backup.verified_catalog_generations,backup.verified_archive_sources,backup.verified_targets);
}

#[test]
#[ignore = "actual ancestry reclaim subprocess worker; isolated parent only"]
fn ancestry_reclaim_crash_worker() {
    let root =
        std::path::PathBuf::from(std::env::var_os("LIT_ANCESTRY_RECLAIM_CRASH_ROOT").unwrap());
    let url = std::env::var("LIT_ANCESTRY_RECLAIM_CRASH_URL").unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let p: litshop_sync::AncestryReclaimPlan =
        serde_json::from_slice(&std::fs::read(root.join("approved.json")).unwrap()).unwrap();
    let c = DavClient::new(&url, None, None).unwrap();
    let _ = c.execute_ancestry_reclaim(
        &p,
        &[187; 32],
        &root.join("backup"),
        &root.join("journal"),
        true,
    );
}

#[test]
fn ancestry_reclaim_actual_process_kill_and_lost_local_journal() {
    let server = Server::start_parallel();
    {
        let mut s = server.state.lock().unwrap();
        s.clean_listing = true;
        s.fail_second = false;
        s.allow_reclaim_delete = true;
    }
    let d = tempfile::tempdir().unwrap();
    let key = [187; 32];
    let unit = "ancestry-reclaim-kill";
    let c = DavClient::new(&server.addr, None, None).unwrap();
    let (_, history, _, _, archived, _) =
        reclaim_live_setup(&c, unit, &d.path().join("setup"), &key, false, 1);
    let plan = c.plan_ancestry_reclaim(unit, &key).unwrap();
    let backup = c
        .create_ancestry_reclaim_backup(&plan, &key, &d.path().join("backup"))
        .unwrap();
    std::fs::write(
        d.path().join("approved.json"),
        serde_json::to_vec(&plan).unwrap(),
    )
    .unwrap();
    let first = ancestry_source_path(unit, &plan.candidates[0]);
    server.state.lock().unwrap().pause_reclaim_delete_ack_ms = 5000;
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ancestry_reclaim_crash_worker",
            "--ignored",
            "--nocapture",
        ])
        .env("LIT_ANCESTRY_RECLAIM_CRASH_ROOT", d.path())
        .env("LIT_ANCESTRY_RECLAIM_CRASH_URL", &server.addr)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(40);
    loop {
        if !server.state.lock().unwrap().files.contains_key(&first) {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("worker exited before actual ancestry source DELETE {status}");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("worker failed to reach actual DELETE");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    let ledger = format!(
        "/units/{unit}/storage/ancestry-reclaim/v1/{}",
        archived.archive_id
    );
    {
        let mut s = server.state.lock().unwrap();
        assert!(
            s.files.contains_key(&ledger),
            "durable remote intent missing"
        );
        // Fixture has no real lease clock; simulate expiry of dead worker's
        // DIRHEAD lock only, never force unlock an actual live server lock.
        s.locks.remove(&format!("/units/{unit}/DIRHEAD.enc"));
    }
    std::fs::remove_file(d.path().join("journal")).unwrap();
    let fresh = DavClient::new(&server.addr, None, None).unwrap();
    let report = fresh
        .execute_ancestry_reclaim(
            &plan,
            &key,
            &d.path().join("backup"),
            &d.path().join("journal"),
            true,
        )
        .unwrap();
    assert!(report.resumed && report.recovered_missing_local_journal);
    assert_eq!(report.deleted_objects, plan.candidates.len());
    for s in &plan.candidates {
        let path = ancestry_source_path(unit, s);
        assert_eq!(
            server
                .state
                .lock()
                .unwrap()
                .delete_paths
                .iter()
                .filter(|p| **p == path)
                .count(),
            1
        );
    }
    assert_eq!(
        litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, &d.path().join("backup")).unwrap(),
        backup
    );
    assert_eq!(
        fresh
            .download_unit_dir(unit, &d.path().join("recovered"), &key)
            .unwrap(),
        *history.last().unwrap()
    );
    eprintln!("actual OS kill after ancestry source DELETE before ACK, destroyed local journal, authenticated remote exact plan/backup pending ledger reconciled absence and completed {} sources exactly once; offline backup and independent recovery verified",report.deleted_objects);
}

#[test]
#[ignore = "actual isolated genuine WsgiDAV ancestry original duplicate reclaim"]
fn real_webdav_ancestry_reclaim_complete_backup_and_independent_restore() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WsgiDAV");
    assert!(url.starts_with("http://127.0.0.1:"));
    let provider = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated provider root"),
    );
    let d = tempfile::tempdir().unwrap();
    let key = [188; 32];
    let unit = "00000000-0000-4000-8000-000000000098";
    let c = DavClient::new(&url, None, None).unwrap();
    let (source, history, old, new) =
        prepare_ancestry_reclaim_history(&c, unit, &d.path().join("setup"), &key, true, 3);
    let unit_root = provider.join("units").join(unit);
    fn metric(dir: &std::path::Path) -> (usize, u64) {
        let mut r = (0, 0);
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                let (n, b) = metric(&e.path());
                r.0 += n;
                r.1 += b;
            } else {
                r.0 += 1;
                r.1 += e.metadata().unwrap().len();
            }
        }
        r
    }
    fn exact_tree(
        root: &std::path::Path,
    ) -> std::collections::BTreeMap<std::path::PathBuf, (u64, [u8; 32])> {
        fn walk(
            root: &std::path::Path,
            path: &std::path::Path,
            out: &mut std::collections::BTreeMap<std::path::PathBuf, (u64, [u8; 32])>,
        ) {
            for e in std::fs::read_dir(path).unwrap() {
                let e = e.unwrap();
                if e.file_type().unwrap().is_dir() {
                    walk(root, &e.path(), out)
                } else {
                    let raw = std::fs::read(e.path()).unwrap();
                    out.insert(
                        e.path().strip_prefix(root).unwrap().to_path_buf(),
                        (raw.len() as u64, Sha256::digest(&raw).into()),
                    );
                }
            }
        }
        let mut r = std::collections::BTreeMap::new();
        walk(root, root, &mut r);
        r
    }
    let original = metric(&unit_root);
    let original_tree = exact_tree(&unit_root);
    let compact = c
        .inspect_unit_compactability(unit, &key, 64 * 1024)
        .unwrap();
    assert_eq!(exact_tree(&unit_root), original_tree);
    assert!(compact.known_physical_objects <= original.0);
    assert!(compact.known_physical_ciphertext_bytes <= original.1);
    assert_eq!(
        compact.known_physical_objects,
        compact.live_unarchived_map_objects + compact.pinned_target_objects
    );
    let (archived, pack_count) = match compact.review {
        litshop_sync::CompactabilityReview::StageArchive {
            plan,
            planned_pack_objects_before_413,
            planned_index_objects: 1,
        } => (plan, planned_pack_objects_before_413),
        _ => panic!("expected exact copy-only archive review"),
    };
    let stage = c.stage_ancestry_archive(&archived, &key).unwrap();
    let staged = metric(&unit_root);
    assert_eq!(stage.archive_pack_files, pack_count);
    let p = c
        .plan_live_ancestry_activation(unit, &archived.archive_id, &key)
        .unwrap();
    let gate = c.execute_live_ancestry_activation(&p, &key, true).unwrap();
    let activated = metric(&unit_root);
    let before = exact_tree(&unit_root);
    let cat_before = exact_tree(&provider.join("catalog"));
    let compact = c
        .inspect_unit_compactability(unit, &key, 64 * 1024)
        .unwrap();
    assert_eq!(exact_tree(&unit_root), before);
    assert_eq!(exact_tree(&provider.join("catalog")), cat_before);
    assert_eq!(
        compact.exact_archived_originals_present,
        archived.sources.len()
    );
    assert_eq!(
        compact.archive_objects,
        stage.archive_pack_files + stage.archive_index_files
    );
    assert_eq!(
        compact.known_physical_objects,
        compact.live_unarchived_map_objects
            + compact.pinned_target_objects
            + compact.archive_objects
            + compact.exact_archived_originals_present
    );
    let plan = match compact.review {
        litshop_sync::CompactabilityReview::ReclaimArchivedOriginals { plan } => plan,
        _ => panic!("expected exact separately reviewed duplicate-only plan"),
    };
    assert_eq!(
        compact.exact_archived_original_ciphertext_bytes_present,
        plan.candidate_ciphertext_bytes
    );
    assert!(
        plan.candidates.len()
            > stage.archive_pack_files + stage.archive_index_files + gate.root_and_page_files + 1,
        "fixture must demonstrate net count reduction including ledger"
    );
    let backup_dir = d.path().join("backup");
    let backup = c
        .create_ancestry_reclaim_backup(&plan, &key, &backup_dir)
        .unwrap();
    assert_eq!(
        litshop_sync::read_ancestry_reclaim_backup_plan(&key, &backup_dir).unwrap(),
        plan
    );
    assert_eq!(
        litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, &backup_dir).unwrap(),
        backup
    );
    assert_eq!(exact_tree(&unit_root), before);
    for (i, m) in [history.first().unwrap(), history.last().unwrap()]
        .iter()
        .enumerate()
    {
        assert_eq!(
            litshop_sync::restore_ancestry_reclaim_backup(
                &plan,
                &key,
                &backup_dir,
                &m.plan_id,
                &d.path().join(format!("offline-{i}"))
            )
            .unwrap(),
            **m
        );
    }
    let journal = d.path().join("journal");
    assert!(c
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, false)
        .is_err());
    assert_eq!(exact_tree(&unit_root), before);
    let report = c
        .execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
        .unwrap();
    assert_eq!(report.deleted_objects, archived.sources.len());
    let after = exact_tree(&unit_root);
    let reclaimed = metric(&unit_root);
    assert_eq!(activated.0 + 1 - reclaimed.0, report.deleted_objects);
    assert_eq!(
        activated.1 + report.retained_ledger_ciphertext_bytes - reclaimed.1,
        report.reclaimed_ciphertext_bytes
    );
    assert!(
        reclaimed.0 < original.0,
        "actual net physical reduction after all overhead"
    );
    let removed = before
        .keys()
        .filter(|p| !after.contains_key(*p))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let expected = plan
        .candidates
        .iter()
        .map(|s| {
            std::path::PathBuf::from(ancestry_source_path(unit, s).trim_start_matches('/'))
                .strip_prefix(format!("units/{unit}"))
                .unwrap()
                .to_path_buf()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(removed, expected);
    for (p, v) in &before {
        if !removed.contains(p) {
            assert_eq!(after.get(p), Some(v));
        }
    }
    assert_eq!(
        exact_tree(&provider.join("catalog")),
        cat_before,
        "reclaim changed Catalog"
    );
    std::fs::remove_file(&journal).unwrap();
    assert!(
        c.execute_ancestry_reclaim(&plan, &key, &backup_dir, &journal, true)
            .unwrap()
            .recovered_missing_local_journal
    );
    assert_eq!(exact_tree(&unit_root), after);
    let compact = c
        .inspect_unit_compactability(unit, &key, 64 * 1024)
        .unwrap();
    assert!(matches!(
        compact.review,
        litshop_sync::CompactabilityReview::Blocked { .. }
    ));
    assert_eq!(compact.exact_archived_originals_present, 0);
    assert_eq!(compact.exact_archived_original_ciphertext_bytes_present, 0);
    assert_eq!(compact.exact_archived_originals_missing, removed.len());
    assert_eq!(exact_tree(&unit_root), after);
    assert!(compact.known_physical_objects <= reclaimed.0);
    eprintln!("authenticated known subset after exact reclaim: {} objects/{}B (unarchived roots/pages {}, pinned targets {}, archive packs/index {}); no orphan classification",compact.known_physical_objects,compact.known_physical_ciphertext_bytes,compact.live_unarchived_map_objects,compact.pinned_target_objects,compact.archive_objects);
    let proof = compact.proof;
    assert_eq!(
        proof.live_archive.as_ref().unwrap().exact_originals_missing,
        removed.len()
    );
    for cat in [old.unwrap(), new.clone().unwrap()] {
        let v = c
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        let entry = cat.entries.iter().find(|e| e.unit_id == unit).unwrap();
        assert_eq!(
            c.download_catalog_unit(
                &v,
                unit,
                &d.path().join(format!("cat-{}", cat.catalog_id)),
                &key,
                false
            )
            .unwrap()
            .plan_id,
            entry.plan_id
        );
    }
    let hidden = tempfile::Builder::new()
        .prefix("ancestry-catalog-")
        .tempdir_in(provider.parent().unwrap())
        .unwrap();
    std::fs::rename(provider.join("catalog"), hidden.path().join("catalog")).unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(c
            .inspect_unit_retention(unit, &key)
            .unwrap()
            .catalog_head
            .is_none());
        assert_eq!(
            litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, &backup_dir).unwrap(),
            backup
        );
        for (i, m) in history.iter().enumerate() {
            assert_eq!(
                *m,
                c.download_unit_revision(
                    unit,
                    &m.plan_id,
                    &d.path().join(format!("hist-{i}")),
                    &key
                )
                .unwrap()
            );
        }
        let independent = d.path().join("independent");
        c.download_unit_dir(unit, &independent, &key).unwrap();
        assert_eq!(
            packed_inventory_for_test(&source),
            packed_inventory_for_test(&independent)
        );
        assert_eq!(
            litshop_sync::restore_ancestry_reclaim_backup(
                &plan,
                &key,
                &backup_dir,
                &history[0].plan_id,
                &d.path().join("offline-after-delete")
            )
            .unwrap(),
            history[0]
        );
    }));
    std::fs::rename(hidden.path().join("catalog"), provider.join("catalog")).unwrap();
    if let Err(e) = outcome {
        std::panic::resume_unwind(e);
    }
    // Entire provider absent independently, verify/restore each revision from
    // the encrypted reviewed backup without any remote or Catalog.
    let offline = tempfile::tempdir_in(provider.parent().unwrap()).unwrap();
    std::fs::rename(&provider, offline.path().join("remote")).unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_eq!(
            litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, &backup_dir).unwrap(),
            backup
        );
        for (i, m) in history.iter().enumerate() {
            assert_eq!(
                *m,
                litshop_sync::restore_ancestry_reclaim_backup(
                    &plan,
                    &key,
                    &backup_dir,
                    &m.plan_id,
                    &d.path().join(format!("offline-all-{i}"))
                )
                .unwrap()
            );
        }
    }));
    std::fs::rename(offline.path().join("remote"), &provider).unwrap();
    if let Err(e) = outcome {
        std::panic::resume_unwind(e);
    }
    // Ordinary gate5 writer + combined copy-only compaction preserves exact
    // live archive after real old ancestry original DELETEs.
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.meta"))
        .unwrap()
        .write_all(b";post-reclaim")
        .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(source.join("unit.head"))
        .unwrap()
        .write_all(b";post-reclaim")
        .unwrap();
    let m = c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &packed_inventory_for_test(&source),
            &SyncOptions::new(key),
            &d.path().join("post-reclaim-upload"),
            Some(&history.last().unwrap().plan_id),
            &packed_descriptor_for_test(),
        )
        .unwrap();
    c.publish_library_catalog(&key, Some(&new.unwrap().catalog_id), &[m], &[])
        .unwrap();
    let p = c.plan_combined_maintenance(unit, &key, 64 * 1024).unwrap();
    let later = c
        .execute_combined_maintenance(&p, &key, &d.path().join("post-reclaim-combo"))
        .unwrap();
    assert_eq!(later.directory_format_version, 5);
    assert_eq!(
        c.inspect_unit_retention(unit, &key)
            .unwrap()
            .live_archive
            .as_ref()
            .unwrap()
            .archive,
        gate.archive
    );
    eprintln!("genuine WsgiDAV old ancestry original reclaim: actual physical unit files/bytes prearchive {:?} stage {:?} gate5 {:?} after exact DELETE+retained ledger {:?}; {} old paths removed ({} bytes), net files vs prearchive -{}, ledger {} bytes; {} exact logical revisions, {} map gens, {} Catalog commits and {} archived originals verified offline; historical/current Catalog/no-Catalog restore and postreclaim sync/combined preserved live archive",original,staged,activated,reclaimed,report.deleted_objects,report.reclaimed_ciphertext_bytes,original.0-reclaimed.0,report.retained_ledger_ciphertext_bytes,backup.logical_backup.verified_revisions,backup.verified_map_generations,backup.verified_catalog_generations,backup.verified_archive_sources);
}

fn bounded_pack_inventory_for_large_test(path: &std::path::Path) -> Vec<InventoryFile> {
    use std::io::Read;
    ["unit.meta", "unit.head", "video.bin"]
        .iter()
        .map(|name| {
            let mut f = std::fs::File::open(path.join(name)).unwrap();
            let mut h = Sha256::new();
            let mut n = 0u64;
            let mut block = [0u8; 64 * 1024];
            loop {
                let got = f.read(&mut block).unwrap();
                if got == 0 {
                    break;
                }
                h.update(&block[..got]);
                n += got as u64;
            }
            InventoryFile {
                relative_path: (*name).into(),
                size: n,
                sha256: hex::encode(h.finalize()),
            }
        })
        .collect()
}
fn client_peak_rss_kib_for_test() -> u64 {
    // Linux measurement of this actual integration client process only;
    // excludes distinct WsgiDAV server process and disk/page cache.
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(0)
}
fn write_large_test_metadata(path: &std::path::Path, mib: usize, byte: u8) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    let block = vec![byte; 1024 * 1024];
    for _ in 0..mib {
        f.write_all(&block).unwrap();
    }
}
#[test]
#[ignore = "large actual >100MB synthetic typed metadata payload on genuine isolated WsgiDAV with strict 45MiB proxy cap"]
fn real_webdav_large_metadata_gate5_backup_and_reclaim() {
    use std::io::Write;
    let start = Instant::now();
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WsgiDAV URL");
    assert!(url.starts_with("http://127.0.0.1:"));
    let provider = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated real provider"),
    );
    assert_eq!(
        std::env::var("LIT_REAL_STRICT_PUT_CAP").unwrap(),
        "47185920"
    );
    let d = tempfile::tempdir().unwrap();
    let key = [189; 32];
    let unit = "00000000-0000-4000-8000-000000000097";
    let c = DavClient::new(&url, None, None).unwrap();
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(
        source.join("unit.meta"),
        b"synthetic typed packed metadata;",
    )
    .unwrap();
    std::fs::write(source.join("unit.head"), b"synthetic receipt;").unwrap();
    std::fs::write(source.join("video.bin"), vec![0x57; 1024 * 1024]).unwrap();
    let opts = SyncOptions::new(key);
    assert_eq!(opts.chunk_size, 64 * 1024 * 1024);
    assert_eq!(
        litshop_sync::DEFAULT_COMPACTION_CONTAINER_SIZE,
        64 * 1024 * 1024
    );
    assert_eq!(litshop_sync::DEFAULT_ANCESTRY_ARCHIVE_BYTES, 64 * 1024 * 1024);
    let up = d.path().join("upload");
    let first = c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &bounded_pack_inventory_for_large_test(&source),
            &opts,
            &up,
            None,
            &packed_descriptor_for_test(),
        )
        .unwrap();
    let old_catalog = c
        .publish_library_catalog(&key, None, &[first.clone()], &[])
        .unwrap();
    let mut history = vec![first.clone()];
    let media = first
        .files
        .iter()
        .find(|f| f.relative_path == "video.bin")
        .unwrap()
        .clone();
    // Genuine 70MiB append provokes default64MiB piece HTTP413 on
    // a 45MiB cap, then falls back to 32MiB. Two further 20MiB
    // metadata appends make >100MB actual encrypted metadata payload.
    for (i, (mib, byte)) in [(70, 0x31), (20, 0x32), (20, 0x33)].into_iter().enumerate() {
        write_large_test_metadata(&source.join("unit.meta"), mib, byte);
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(&[byte])
            .unwrap();
        let m = c
            .upload_unit_inventory_typed(
                unit,
                &source,
                &bounded_pack_inventory_for_large_test(&source),
                &opts,
                &up,
                Some(&history.last().unwrap().plan_id),
                &packed_descriptor_for_test(),
            )
            .unwrap();
        let meta = m
            .files
            .iter()
            .find(|f| f.relative_path == "unit.meta")
            .unwrap();
        if i == 0 {
            assert_eq!(
                meta.chunk_size,
                32 * 1024 * 1024,
                "default64MiB must actually adapt under cap"
            );
            assert!(meta
                .chunks
                .iter()
                .all(|v| v.length + 40 <= 45 * 1024 * 1024));
        }
        assert_eq!(
            m.files
                .iter()
                .find(|f| f.relative_path == "video.bin")
                .unwrap(),
            &media
        );
        history.push(m);
        eprintln!(
            "large packed metadata append {}/3 complete, elapsed={}s client peak RSS={} KiB",
            i + 1,
            start.elapsed().as_secs(),
            client_peak_rss_kib_for_test()
        );
    }
    let aggregate = history
        .last()
        .unwrap()
        .files
        .iter()
        .find(|f| f.relative_path == "unit.meta")
        .unwrap()
        .size;
    assert!(aggregate > 100_000_000);
    let mut catalog = c
        .publish_library_catalog(
            &key,
            Some(&old_catalog.catalog_id),
            &[history.last().unwrap().clone()],
            &[],
        )
        .unwrap();
    let plan = c
        .plan_unit_paged_compaction(unit, &key, litshop_sync::DEFAULT_COMPACTION_CONTAINER_SIZE)
        .unwrap();
    assert!(
        plan.candidate_wire_bytes > 100_000_000,
        "eligible actual metadata ciphertext must exceed 100MB"
    );
    let comp = c
        .execute_unit_compaction(&plan, &key, &d.path().join("large-legacy-paged"))
        .unwrap();
    assert_eq!(
        (
            comp.directory_format_version,
            comp.storage_map_format_version
        ),
        (Some(3), Some(2))
    );
    assert_eq!(comp.deleted_objects, 0);
    assert_eq!(comp.relocated_objects, plan.candidates.len());
    eprintln!("actual {}B eligible packed metadata+history copied to {} bounded legacy containers; elapsed={}s RSS={} KiB",plan.candidate_wire_bytes,comp.new_containers,start.elapsed().as_secs(),client_peak_rss_kib_for_test());
    for i in 0..3 {
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.meta"))
            .unwrap()
            .write_all(format!(";tail-{i}").as_bytes())
            .unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(source.join("unit.head"))
            .unwrap()
            .write_all(format!(";receipt-{i}").as_bytes())
            .unwrap();
        let m = c
            .upload_unit_inventory_typed(
                unit,
                &source,
                &bounded_pack_inventory_for_large_test(&source),
                &opts,
                &up,
                Some(&history.last().unwrap().plan_id),
                &packed_descriptor_for_test(),
            )
            .unwrap();
        assert_eq!(
            m.files
                .iter()
                .find(|f| f.relative_path == "video.bin")
                .unwrap(),
            &media
        );
        catalog = c
            .publish_library_catalog(&key, Some(&catalog.catalog_id), &[m.clone()], &[])
            .unwrap();
        history.push(m);
        if i == 0 {
            let p = c
                .plan_direct_container_consolidation(
                    unit,
                    &key,
                    litshop_sync::DEFAULT_COMPACTION_CONTAINER_SIZE,
                )
                .unwrap();
            let r = c
                .execute_direct_container_consolidation(&p, &key, &d.path().join("direct-seed"))
                .unwrap();
            assert_eq!(
                (r.directory_format_version, r.storage_map_format_version),
                (4, 3)
            );
        } else {
            let p = c
                .plan_combined_maintenance(unit, &key, litshop_sync::DEFAULT_COMPACTION_CONTAINER_SIZE)
                .unwrap();
            let r = c
                .execute_combined_maintenance(&p, &key, &d.path().join(format!("combo-{i}")))
                .unwrap();
            assert_eq!(
                (
                    r.directory_format_version,
                    r.storage_map_format_version,
                    r.deleted_objects
                ),
                (4, 3, 0)
            );
        }
    }
    let unit_root = provider.join("units").join(unit);
    fn metric(path: &std::path::Path) -> (usize, u64) {
        let mut r = (0, 0);
        for e in std::fs::read_dir(path).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                let (n, b) = metric(&e.path());
                r.0 += n;
                r.1 += b;
            } else {
                r.0 += 1;
                r.1 += e.metadata().unwrap().len();
            }
        }
        r
    }
    let before_archive = metric(&unit_root);
    let archive = c
        .plan_ancestry_archive(unit, &key, litshop_sync::DEFAULT_ANCESTRY_ARCHIVE_BYTES)
        .unwrap();
    let staged = c.stage_ancestry_archive(&archive, &key).unwrap();
    let stage_physical = metric(&unit_root);
    let activation = c
        .plan_live_ancestry_activation(unit, &archive.archive_id, &key)
        .unwrap();
    let gate = c
        .execute_live_ancestry_activation(&activation, &key, true)
        .unwrap();
    let live = metric(&unit_root);
    assert_eq!(
        (
            gate.directory_format_version,
            gate.storage_map_format_version
        ),
        (5, 4)
    );
    let reclaim = c.plan_ancestry_reclaim(unit, &key).unwrap();
    eprintln!("large payload live gate5, {} old map/page originals ({}B, distinguished from {}B metadata payload), elapsed={}s RSS={} KiB",reclaim.candidates.len(),reclaim.candidate_ciphertext_bytes,aggregate,start.elapsed().as_secs(),client_peak_rss_kib_for_test());
    let backup_dir = d.path().join("backup");
    let journal = d.path().join("journal");
    let backup_start = Instant::now();
    let receipt = c
        .create_ancestry_reclaim_backup(&reclaim, &key, &backup_dir)
        .unwrap();
    let backup_secs = backup_start.elapsed().as_secs_f64();
    assert!(receipt.logical_backup.verified_ciphertext_bytes > 100_000_000);
    assert!(receipt.physical_evidence_ciphertext_bytes > 100_000_000);
    assert_eq!(receipt.logical_backup.verified_revisions, history.len());
    eprintln!("large independent backup created and verified in {:.2}s; logical ciphertext={}B, physical evidence={}B, actual backup footprint={:?}, RSS={} KiB",backup_secs,receipt.logical_backup.verified_ciphertext_bytes,receipt.physical_evidence_ciphertext_bytes,metric(&backup_dir),client_peak_rss_kib_for_test());
    let reclaim_start = Instant::now();
    let report = c
        .execute_ancestry_reclaim(&reclaim, &key, &backup_dir, &journal, true)
        .unwrap();
    let reclaim_secs = reclaim_start.elapsed().as_secs_f64();
    let reclaimed = metric(&unit_root);
    assert_eq!(live.0 + 1 - reclaimed.0, report.deleted_objects);
    assert_eq!(
        live.1 + report.retained_ledger_ciphertext_bytes - reclaimed.1,
        report.reclaimed_ciphertext_bytes
    );
    assert!(
        reclaimed.0 < before_archive.0,
        "actual net old-file reduction including stage/live/ledger overhead"
    );
    eprintln!("large metadata actual old-map duplicate reclamation in {:.2}s: files/bytes prearchive {:?}, staged {:?}, gate5 {:?}, reclaimed {:?}; archive old source ciphertext={}B pack/index={}B new root/pages={}B ledger={}B, RSS={} KiB",reclaim_secs,before_archive,stage_physical,live,reclaimed,staged.archive_old_source_ciphertext_bytes,staged.archive_known_ciphertext_bytes,gate.root_and_page_ciphertext_bytes,report.retained_ledger_ciphertext_bytes,client_peak_rss_kib_for_test());
    let live_proof = c.inspect_unit_retention(unit, &key).unwrap();
    assert_eq!(
        live_proof
            .live_archive
            .as_ref()
            .unwrap()
            .exact_originals_missing,
        report.deleted_objects
    );
    // Prove actual current/historical Catalog references while provider
    // exists, then no-Catalog EVERY historical committed revision.
    for cat in [old_catalog, catalog] {
        let verified = c
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        let temp = tempfile::tempdir_in(d.path()).unwrap();
        let dest = temp.path().join("unit");
        let m = c
            .download_catalog_unit(&verified, unit, &dest, &key, false)
            .unwrap();
        assert_eq!(
            m.files
                .iter()
                .find(|f| f.relative_path == "video.bin")
                .unwrap(),
            &media
        );
    }
    let quarantine = tempfile::Builder::new()
        .prefix("w17-catalog-")
        .tempdir_in(provider.parent().unwrap())
        .unwrap();
    std::fs::rename(provider.join("catalog"), quarantine.path().join("catalog")).unwrap();
    let no_cat_start = Instant::now();
    let no_cat = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let proof = c.inspect_unit_retention(unit, &key).unwrap();
        assert!(proof.catalog_head.is_none());
        assert_eq!(
            proof.verified_logical_inventory_sha256,
            live_proof.verified_logical_inventory_sha256
        );
        for m in &history {
            let temp = tempfile::tempdir_in(d.path()).unwrap();
            let dest = temp.path().join("unit");
            assert_eq!(
                c.download_unit_revision(unit, &m.plan_id, &dest, &key)
                    .unwrap(),
                *m
            );
            let actual = bounded_pack_inventory_for_large_test(&dest);
            for f in &m.files {
                assert!(actual.iter().any(|v| v.relative_path == f.relative_path
                    && v.size == f.size
                    && v.sha256 == f.sha256));
            }
        }
    }));
    std::fs::rename(quarantine.path().join("catalog"), provider.join("catalog")).unwrap();
    if let Err(e) = no_cat {
        std::panic::resume_unwind(e);
    }
    let no_cat_secs = no_cat_start.elapsed().as_secs_f64();
    // Prove independent offline restore with the ENTIRE fixture provider
    // root temporarily unavailable. No original copies or Catalog accessible.
    let hidden = tempfile::Builder::new()
        .prefix("w17-offline-provider-")
        .tempdir_in(provider.parent().unwrap())
        .unwrap();
    std::fs::rename(&provider, hidden.path().join("remote")).unwrap();
    let offline_start = Instant::now();
    let offline = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_eq!(
            litshop_sync::read_ancestry_reclaim_backup_plan(&key, &backup_dir).unwrap(),
            reclaim
        );
        assert_eq!(
            litshop_sync::verify_ancestry_reclaim_backup(&reclaim, &key, &backup_dir).unwrap(),
            receipt
        );
        for m in &history {
            let temp = tempfile::tempdir_in(d.path()).unwrap();
            let dest = temp.path().join("unit");
            assert_eq!(
                litshop_sync::restore_ancestry_reclaim_backup(
                    &reclaim,
                    &key,
                    &backup_dir,
                    &m.plan_id,
                    &dest
                )
                .unwrap(),
                *m
            );
            let actual = bounded_pack_inventory_for_large_test(&dest);
            for f in &m.files {
                assert!(actual.iter().any(|v| v.relative_path == f.relative_path
                    && v.size == f.size
                    && v.sha256 == f.sha256));
            }
        }
    }));
    std::fs::rename(hidden.path().join("remote"), &provider).unwrap();
    if let Err(e) = offline {
        std::panic::resume_unwind(e);
    }
    assert_eq!(
        c.inspect_unit_retention(unit, &key)
            .unwrap()
            .verified_logical_inventory_sha256,
        live_proof.verified_logical_inventory_sha256
    );
    eprintln!("FINAL genuine WsgiDAV >100MB typed synthetic packed METADATA ({}B) all {} revisions no-Catalog actual read+hash {:.2}s, provider physically unavailable offline full backup/restore every revision {:.2}s; backup {:.2}s reclaim {:.2}s total {:.2}s client VmHWM {} KiB; no media counted toward metadata; actual files {:?}->{:?}->{:?}->{:?}, net file reduction {} including stage/activation/ledger, byte overhead vs prearchive {}B; archived old ROOT/PAGE ciphertext only {}B (not >100MB archive claim)", aggregate,history.len(),no_cat_secs,offline_start.elapsed().as_secs_f64(),backup_secs,reclaim_secs,start.elapsed().as_secs_f64(),client_peak_rss_kib_for_test(),before_archive,stage_physical,live,reclaimed,before_archive.0-reclaimed.0,reclaimed.1 as i64-before_archive.1 as i64,staged.archive_old_source_ciphertext_bytes);
}

// The following stress fixture is deliberately synthetic wire metadata,
// not thousands of actual Zotero/native edits. Long valid *opaque prior
// validators* and cumulative descriptor generations exercise >100MB of
// old root/page ciphertext without gigabytes of repeated media. Original
// logical ciphertexts actually exist in authenticated current containers;
// current provider ETags use genuine WsgiDAV SHA. All public archive,
// activation, backup and recovery calls are the real production APIs.
#[test]
#[ignore = "large >100MB authenticated old root/page archive stress on isolated actual WsgiDAV"]
fn real_webdav_large_old_map_archive_profile() {
    use chacha20poly1305::{
        aead::{Aead, AeadCore, KeyInit, OsRng, Payload},
        XChaCha20Poly1305,
    };
    use litshop_sync::{
        CompactionObjectId, DirectChunkLocator, DirectContainerCandidate,
        DirectContainerDescriptor, DirectoryChunk, DirectoryFile, DirectoryManifest,
    };
    use serde_json::{json, Value};
    let start = Instant::now();
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WsgiDAV URL");
    assert!(url.starts_with("http://127.0.0.1:"));
    let provider = std::path::PathBuf::from(
        std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated actual provider"),
    );
    assert_eq!(
        std::env::var("LIT_REAL_STRICT_PUT_CAP").unwrap(),
        "47185920"
    );
    assert!(
        provider.is_dir() && std::fs::read_dir(&provider).unwrap().next().is_none(),
        "fresh isolated provider required"
    );
    let d = tempfile::tempdir().unwrap();
    let key = [190; 32];
    let unit = "00000000-0000-4000-8000-000000000096";
    let uid = provider.join("units").join(unit);
    std::fs::create_dir_all(&uid).unwrap();
    let hash = |v: &[u8]| hex::encode(Sha256::digest(v));
    let encrypt = |aad: &str, plain: &[u8]| {
        let cipher = XChaCha20Poly1305::new((&key).into());
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let body = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plain,
                    aad: aad.as_bytes(),
                },
            )
            .unwrap();
        let mut out = nonce.to_vec();
        out.extend_from_slice(&body);
        out
    };
    let write = |rel: &str, wire: &[u8]| {
        let path = uid.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert!(!path.exists());
        std::fs::write(path, wire).unwrap();
    };
    let actual_etag = |rel: &str, expected: &[u8]| {
        let response = reqwest::blocking::get(format!("{url}/units/{unit}/{rel}")).unwrap();
        assert!(response.status().is_success());
        let tag = response.headers()["ETag"].to_str().unwrap().to_owned();
        assert_eq!(hash(&response.bytes().unwrap()), hash(expected));
        tag
    };
    let part_context = |plan: &str, path: &str, index: u64, offset: u64| {
        format!(
            "lit-sync/v1/{unit}/DIRECTORY-file/{plan}/{}/{index}:{offset}",
            hash(path.as_bytes())
        )
    };
    let plan_id = uuid::Uuid::new_v4().to_string();
    let file_id = uuid::Uuid::new_v4().to_string();
    let head_id = uuid::Uuid::new_v4().to_string();
    let media_id = uuid::Uuid::new_v4().to_string();
    let legacy_target_id = uuid::Uuid::new_v4().to_string();
    let bundle_id = uuid::Uuid::new_v4().to_string();
    let count = 3600usize;
    let mut records = Vec::<Value>::with_capacity(count);
    let mut chunks = Vec::with_capacity(count);
    let mut metadata = Vec::new();
    let mut legacy_wire = Vec::new();
    let opaque_validator_prefix = "V".repeat(3000);
    for n in 0..count {
        let bytes = (n as u64).to_le_bytes();
        let offset = metadata.len() as u64;
        metadata.extend_from_slice(&bytes);
        let wire = encrypt(
            &part_context(&file_id, "unit.meta", n as u64, offset),
            &bytes,
        );
        // Synthetic strong historical validators of relocated originals
        // deliberately long but below typical HTTP header maximum; not
        // claimed to have been generated by this SHA-ETag provider.
        let tag = format!("\"{opaque_validator_prefix}{n:06}\"");
        let id = CompactionObjectId::Chunk {
            file_plan_id: file_id.clone(),
            index: n as u64,
            relative_path: "unit.meta".into(),
            offset,
            length: bytes.len() as u64,
            plaintext_sha256: hash(&bytes),
            original_etag: tag.clone(),
            direct_locator: None,
        };
        records.push(json!({"object":id,"source_etag":tag,"container_id":legacy_target_id,"position":legacy_wire.len(),"wire_bytes":wire.len(),"ciphertext_sha256":hash(&wire)}));
        chunks.push(DirectoryChunk {
            index: n as u64,
            offset,
            length: bytes.len() as u64,
            sha256: hash(&bytes),
            remote_etag: format!("\"{opaque_validator_prefix}{n:06}\""),
            segment_plan_id: None,
            direct_locator: None,
        });
        legacy_wire.extend_from_slice(&wire);
    }
    let legacy_rel = format!("storage/v3/containers/{legacy_target_id}");
    write(&legacy_rel, &legacy_wire);
    let legacy_descriptor = DirectContainerDescriptor {
        id: legacy_target_id.clone(),
        wire_bytes: legacy_wire.len() as u64,
        ciphertext_sha256: hash(&legacy_wire),
        etag: actual_etag(&legacy_rel, &legacy_wire),
    };
    let head = b"synthetic direct origin receipt";
    let head_wire = encrypt(&part_context(&head_id, "unit.head", 0, 0), head);
    let origin_rel = format!("storage/v3/containers/{plan_id}");
    write(&origin_rel, &head_wire);
    let origin = DirectContainerDescriptor {
        id: plan_id.clone(),
        wire_bytes: head_wire.len() as u64,
        ciphertext_sha256: hash(&head_wire),
        etag: actual_etag(&origin_rel, &head_wire),
    };
    let locator = DirectChunkLocator {
        container_id: plan_id.clone(),
        container_wire_bytes: origin.wire_bytes,
        container_sha256: origin.ciphertext_sha256.clone(),
        container_etag: origin.etag.clone(),
        position: 0,
        wire_bytes: origin.wire_bytes,
        ciphertext_sha256: origin.ciphertext_sha256.clone(),
    };
    let slot = CompactionObjectId::Chunk {
        file_plan_id: head_id.clone(),
        index: 0,
        relative_path: "unit.head".into(),
        offset: 0,
        length: head.len() as u64,
        plaintext_sha256: hash(head),
        original_etag: String::new(),
        direct_locator: Some(locator.clone()),
    };
    let bundle_rel = format!("storage/v4/direct-bundles/{bundle_id}");
    write(&bundle_rel, &head_wire);
    let bundle = DirectContainerDescriptor {
        id: bundle_id.clone(),
        wire_bytes: head_wire.len() as u64,
        ciphertext_sha256: hash(&head_wire),
        etag: actual_etag(&bundle_rel, &head_wire),
    };
    let media = b"self-contained synthetic original source";
    let media_wire = encrypt(&part_context(&media_id, "video.bin", 0, 0), media);
    let media_rel = format!("files/{media_id}/000000000000.part.enc");
    write(&media_rel, &media_wire);
    let media_etag = actual_etag(&media_rel, &media_wire);
    let mut iv = vec![
        InventoryFile {
            relative_path: "unit.head".into(),
            size: head.len() as u64,
            sha256: hash(head),
        },
        InventoryFile {
            relative_path: "unit.meta".into(),
            size: metadata.len() as u64,
            sha256: hash(&metadata),
        },
        InventoryFile {
            relative_path: "video.bin".into(),
            size: media.len() as u64,
            sha256: hash(media),
        },
    ];
    iv.sort_by_key(|v| match v.relative_path.as_str() {
        "unit.meta" => 0,
        "unit.head" => 1,
        _ => 2,
    });
    let dir_manifest = DirectoryManifest {
        format_version: 3,
        unit_id: unit.into(),
        plan_id: plan_id.clone(),
        parent_plan_id: None,
        parent_manifest_sha256: None,
        tree_sha256: litshop_sync::inventory_tree_sha256(&iv).unwrap(),
        directories: vec![],
        files: vec![
            DirectoryFile {
                relative_path: "unit.head".into(),
                file_plan_id: head_id,
                size: head.len() as u64,
                sha256: hash(head),
                chunk_size: 64 * 1024 * 1024,
                segmented: true,
                chunks: vec![DirectoryChunk {
                    index: 0,
                    offset: 0,
                    length: head.len() as u64,
                    sha256: hash(head),
                    remote_etag: String::new(),
                    segment_plan_id: None,
                    direct_locator: Some(locator),
                }],
            },
            DirectoryFile {
                relative_path: "unit.meta".into(),
                file_plan_id: file_id.clone(),
                size: metadata.len() as u64,
                sha256: hash(&metadata),
                chunk_size: 64 * 1024 * 1024,
                segmented: true,
                chunks,
            },
            DirectoryFile {
                relative_path: "video.bin".into(),
                file_plan_id: media_id,
                size: media.len() as u64,
                sha256: hash(media),
                chunk_size: 64 * 1024 * 1024,
                segmented: false,
                chunks: vec![DirectoryChunk {
                    index: 0,
                    offset: 0,
                    length: media.len() as u64,
                    sha256: hash(media),
                    remote_etag: media_etag,
                    segment_plan_id: None,
                    direct_locator: None,
                }],
            },
        ],
        transport: Some(packed_descriptor_for_test()),
    };
    let manifest_plain = serde_json::to_vec(&dir_manifest).unwrap();
    let manifest_hash = hash(&manifest_plain);
    write(
        &format!("revisions/{plan_id}/manifest.enc"),
        &encrypt(
            &format!("lit-sync/v1/{unit}/DIRECTORY-revision/{plan_id}"),
            &manifest_plain,
        ),
    );
    drop(manifest_plain);
    let candidate = DirectContainerCandidate {
        source: origin.clone(),
        origin_manifest_sha256: manifest_hash.clone(),
        slots: vec![slot],
    };
    let mv = json!({"source":origin,"bundle_id":bundle_id,"position":0,"origin_manifest_sha256":manifest_hash,"coverage_sha256":hash(&serde_json::to_vec(&candidate).unwrap())});
    // One root2 predecessor, then five root3 generations preserving
    // exact identical cumulative records and mapped source coverage.
    // Each is independently encrypted and physically stored; no virtual
    // "logical bytes" projection counted as archive bytes.
    let mut parent: Option<(String, String)> = None;
    let mut old_archive_wire = 0u64;
    for n in 0..6 {
        let generation = uuid::Uuid::new_v4().to_string();
        let version = if n == 0 { 2 } else { 3 };
        let mut refs = Vec::<Value>::new();
        let mut generation_bytes = 0u64;
        let mut emit = |kind: &str, items: Value, first: String, last: String, count: usize| {
            let index = refs.len();
            let body = serde_json::to_vec(&json!({"kind":kind,"items":items})).unwrap();
            assert!(body.len() <= 2 * 1024 * 1024);
            let wire = encrypt(
                &format!("lit-sync/v1/{unit}/STORAGE-MAP-PAGE-V4/{generation}/{index}"),
                &body,
            );
            generation_bytes += wire.len() as u64;
            write(
                &format!("storage/v3/pages/{generation}/{index:08}.enc"),
                &wire,
            );
            refs.push(json!({"index":index,"kind":kind,"count":count,"first":first,"last":last,"bytes":body.len(),"sha256":hash(&body)}));
        };
        emit(
            "containers",
            json!([legacy_descriptor]),
            legacy_target_id.clone(),
            legacy_target_id.clone(),
            1,
        );
        for (i, part) in records.chunks(256).enumerate() {
            let first = i * 256;
            let last = first + part.len() - 1;
            emit(
                "records",
                json!(part),
                format!("units/{unit}/files/{file_id}/{first:012}.part.enc"),
                format!("units/{unit}/files/{file_id}/{last:012}.part.enc"),
                part.len(),
            );
        }
        if version == 3 {
            emit(
                "bundles",
                json!([bundle]),
                bundle_id.clone(),
                bundle_id.clone(),
                1,
            );
            emit(
                "direct_moves",
                json!([mv]),
                plan_id.clone(),
                plan_id.clone(),
                1,
            );
        }
        let header = json!({"format_version":version,"unit_id":unit,"generation":generation,
            "parent_generation":parent.as_ref().map(|p|p.0.as_str()),"parent_sha256":parent.as_ref().map(|p|p.1.as_str()),
            "based_on_directory_plan":plan_id,"based_on_directory_sha256":manifest_hash,"containers":[],"records":[],"bundles":[],"direct_moves":[]});
        let root=serde_json::to_vec(&json!({"format_version":version,"header":header,"pages":refs,"records":count,"containers":1,"bundles":if version==3{1}else{0},"direct_moves":if version==3{1}else{0}})).unwrap();
        let wire = encrypt(
            &format!("lit-sync/v1/{unit}/STORAGE-MAP-V3/{generation}"),
            &root,
        );
        generation_bytes += wire.len() as u64;
        write(&format!("storage/v3/maps/{generation}"), &wire);
        if n < 5 {
            old_archive_wire += generation_bytes;
        }
        parent = Some((generation, hash(&root)));
    }
    drop(records);
    drop(legacy_wire);
    let (generation, map_hash) = parent.unwrap();
    let dir_head = serde_json::to_vec(
        &json!({"format_version":4,"plan_id":plan_id,"manifest_sha256":manifest_hash}),
    )
    .unwrap();
    let storage_head = serde_json::to_vec(
        &json!({"format_version":1,"plan_id":generation,"manifest_sha256":map_hash}),
    )
    .unwrap();
    write(
        "DIRHEAD.enc",
        &encrypt(&format!("lit-sync/v1/{unit}/DIRECTORY-HEAD"), &dir_head),
    );
    write(
        "STORAGEHEAD.enc",
        &encrypt(
            &format!("lit-sync/v1/{unit}/STORAGE-HEAD-V3"),
            &storage_head,
        ),
    );
    assert!(old_archive_wire > 100_000_000);
    let c = DavClient::new(&url, None, None).unwrap();
    let recovered_manifest = c.read_remote_unit_manifest(unit, &key).unwrap().unwrap();
    assert_eq!(recovered_manifest, dir_manifest);
    let cat = c
        .publish_library_catalog(&key, None, &[dir_manifest.clone()], &[])
        .unwrap();
    drop(recovered_manifest);
    // Now all actual production APIs, against genuine isolated provider.
    // All previous roots/pages are real physical bytes, not a mock map.
    let review = c
        .plan_ancestry_archive(unit, &key, litshop_sync::DEFAULT_ANCESTRY_ARCHIVE_BYTES)
        .unwrap();
    let archived_bytes = review
        .sources
        .iter()
        .map(|s| s.ciphertext_bytes)
        .sum::<u64>();
    assert_eq!(archived_bytes, old_archive_wire);
    eprintln!("actual synthetic descriptor fixture: {} old root/page ciphertext bytes, {} sources, {} short native transport segments, 6 map generations, RSS={} KiB elapsed={}s",archived_bytes,review.sources.len(),count,client_peak_rss_kib_for_test(),start.elapsed().as_secs());
    let stage_start = Instant::now();
    let staged = c.stage_ancestry_archive(&review, &key).unwrap();
    assert_eq!(staged.archive_old_source_ciphertext_bytes, archived_bytes);
    assert!(
        staged.archive_pack_files > archived_bytes.div_ceil(64 * 1024 * 1024) as usize,
        "actual lower provider cap should split large archive packs"
    );
    eprintln!("archive >100MB actual stage {:.2}s: {} packs, {}B exact inner vs {}B staged including index, RSS={} KiB",stage_start.elapsed().as_secs_f64(),staged.archive_pack_files,archived_bytes,staged.archive_known_ciphertext_bytes,client_peak_rss_kib_for_test());
    let activation = c
        .plan_live_ancestry_activation(unit, &review.archive_id, &key)
        .unwrap();
    let live = c
        .execute_live_ancestry_activation(&activation, &key, true)
        .unwrap();
    assert_eq!(
        (
            live.directory_format_version,
            live.storage_map_format_version
        ),
        (5, 4)
    );
    let p = c.plan_ancestry_reclaim(unit, &key).unwrap();
    let backup_dir = d.path().join("backup");
    let backup_start = Instant::now();
    let backup = c
        .create_ancestry_reclaim_backup(&p, &key, &backup_dir)
        .unwrap();
    assert!(backup.physical_evidence_ciphertext_bytes > 200_000_000);
    assert_eq!(backup.verified_map_generations, 7);
    assert_eq!(backup.verified_archive_sources, review.sources.len());
    eprintln!("large archive actual offline backup+verification {:.2}s, physical evidence {}B ({} files), RSS={} KiB elapsed={}s",backup_start.elapsed().as_secs_f64(),backup.physical_evidence_ciphertext_bytes,backup.physical_evidence_files,client_peak_rss_kib_for_test(),start.elapsed().as_secs());
    // Archive-only verification after physically quarantining old source
    // paths and catalog on the disposable provider. No actual DELETE of
    // these large archive old roots/pages in this stress fixture.
    let hidden = tempfile::Builder::new()
        .prefix("w17-large-map-quarantine-")
        .tempdir_in(provider.parent().unwrap())
        .unwrap();
    let mut moved = Vec::new();
    for (i, s) in review.sources.iter().enumerate() {
        let path = provider.join(ancestry_source_path(unit, s).trim_start_matches('/'));
        let save = hidden.path().join(format!("old-{i}"));
        if let Err(e) = std::fs::rename(&path, &save) {
            for (p, t) in moved.iter().rev() {
                std::fs::rename(t, p).unwrap();
            }
            panic!("quarantine failed: {e}");
        }
        moved.push((path, save));
    }
    let cat_hidden = hidden.path().join("catalog");
    let mut cat_moved = false;
    let no_catalog = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let proof = c.inspect_unit_retention(unit, &key).unwrap();
        assert_eq!(
            proof.live_archive.as_ref().unwrap().exact_originals_missing,
            review.sources.len()
        );
        let v = c
            .open_library_catalog(Some(&cat.catalog_id), &key)
            .unwrap()
            .unwrap();
        let restore = d.path().join("catalog-restore");
        assert_eq!(
            c.download_catalog_unit(&v, unit, &restore, &key, false)
                .unwrap(),
            dir_manifest
        );
        assert_eq!(bounded_pack_inventory_for_large_test(&restore), iv);
        std::fs::rename(provider.join("catalog"), &cat_hidden).unwrap();
        cat_moved = true;
        let proof2 = c.inspect_unit_retention(unit, &key).unwrap();
        assert!(proof2.catalog_head.is_none());
        assert_eq!(
            proof.verified_logical_inventory_sha256,
            proof2.verified_logical_inventory_sha256
        );
        let restore = d.path().join("no-cat");
        assert_eq!(
            c.download_unit_dir(unit, &restore, &key).unwrap(),
            dir_manifest
        );
        assert_eq!(bounded_pack_inventory_for_large_test(&restore), iv);
    }));
    if cat_moved {
        std::fs::rename(&cat_hidden, provider.join("catalog")).unwrap();
    }
    for (p, t) in moved.iter().rev() {
        std::fs::rename(t, p).unwrap();
    }
    if let Err(e) = no_catalog {
        std::panic::resume_unwind(e);
    }
    let disconnected = tempfile::Builder::new()
        .prefix("w17-large-map-offline-")
        .tempdir_in(provider.parent().unwrap())
        .unwrap();
    std::fs::rename(&provider, disconnected.path().join("remote")).unwrap();
    let offline_start = Instant::now();
    let offline = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_eq!(
            litshop_sync::verify_ancestry_reclaim_backup(&p, &key, &backup_dir).unwrap(),
            backup
        );
        let restore = d.path().join("offline");
        assert_eq!(
            litshop_sync::restore_ancestry_reclaim_backup(&p, &key, &backup_dir, &plan_id, &restore)
                .unwrap(),
            dir_manifest
        );
        assert_eq!(bounded_pack_inventory_for_large_test(&restore), iv);
    }));
    std::fs::rename(disconnected.path().join("remote"), &provider).unwrap();
    if let Err(e) = offline {
        std::panic::resume_unwind(e);
    }
    eprintln!("FINAL genuine WsgiDAV >100MB old archive ciphertext stress archive={}B in {} bounded packs, old original files={} (all retained/restored), gate5 current/history+Catalog/no-Catalog archive proof; complete independent encrypted offline backup verification+restore with provider physically unavailable {:.2}s; 7 map generations/1 synthetic logical revision/{} exact metadata segments, total {:.2}s client VmHWM {} KiB; no actual old-root DELETE in this stress fixture",archived_bytes,staged.archive_pack_files,review.sources.len(),offline_start.elapsed().as_secs_f64(),count,start.elapsed().as_secs_f64(),client_peak_rss_kib_for_test());
}

#[test]
#[ignore = "genuine isolated WsgiDAV explicit plaintext library lifecycle, exact history and offline backup"]
fn real_webdav_plaintext_no_secret_and_legacy_isolation() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WsgiDAV");
    assert!(url.starts_with("http://127.0.0.1:"));
    let provider =
        std::path::PathBuf::from(std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated root"));
    let d = tempfile::tempdir().unwrap();
    let legacy = DavClient::new(&url, None, None).unwrap();
    let legacy_key = [0x91; 32];
    let original = d.path().join("legacy.lit");
    std::fs::write(&original, b"legacy secret material synthetic").unwrap();
    let legacy_manifest = legacy
        .upload_lit("legacy-isolated", &original, &SyncOptions::new(legacy_key))
        .unwrap();
    let tree = |root: &std::path::Path| {
        fn walk(
            root: &std::path::Path,
            dir: &std::path::Path,
            out: &mut std::collections::BTreeMap<std::path::PathBuf, String>,
        ) {
            for e in std::fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                if e.file_type().unwrap().is_dir() {
                    walk(root, &e.path(), out)
                } else {
                    out.insert(
                        e.path().strip_prefix(root).unwrap().into(),
                        hex::encode(Sha256::digest(std::fs::read(e.path()).unwrap())),
                    );
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(root, root, &mut out);
        out
    };
    let before = tree(&provider);
    assert!(DavClient::open_plaintext(&url, None, None).is_err());
    assert_eq!(
        tree(&provider),
        before,
        "open cannot create or modify existing encrypted library"
    );
    let (c, token) = DavClient::create_plaintext(&url, None, None).unwrap();
    let plain_root = provider.join("lit-plaintext-v1");
    assert!(plain_root.join("LIT-WIRE-V1.json").is_file());
    let (_, opened) = DavClient::open_plaintext(&url, None, None).unwrap();
    assert_eq!(opened, token);
    assert!(DavClient::create_plaintext(&url, None, None).is_err());
    assert!(
        legacy.read_library_catalog(&token).is_err(),
        "plaintext token cannot write/read encrypted endpoint"
    );
    assert!(
        c.read_library_catalog(&legacy_key).is_err(),
        "encrypted key cannot use plaintext endpoint"
    );
    assert_eq!(
        legacy
            .read_remote_manifest("legacy-isolated", &legacy_key)
            .unwrap()
            .unwrap(),
        legacy_manifest
    );
    let unit = "00000000-0000-4000-8000-000000000092";
    let (source, history, old, new) =
        prepare_ancestry_reclaim_history(&c, unit, &d.path().join("setup"), &token, true, 3);
    // Verify clear payload in server storage, not encrypted with any public
    // or fixed secret. Synthetic small immutable original remains readable
    // after the 40-byte integrity frame.
    let media = history[0]
        .files
        .iter()
        .find(|f| f.relative_path == "video.bin")
        .unwrap();
    let media_path = plain_root
        .join("units")
        .join(unit)
        .join("files")
        .join(&media.file_plan_id)
        .join("000000000000.part.enc");
    let raw = std::fs::read(&media_path).unwrap();
    assert_eq!(&raw[..8], b"LITPLN01");
    assert_eq!(&raw[40..], b"immutable PDF/media bytes");
    let proof = c
        .inspect_unit_compactability(unit, &token, 64 * 1024)
        .unwrap();
    let plan = match proof.review {
        litshop_sync::CompactabilityReview::StageArchive { plan, .. } => plan,
        _ => panic!("expected plaintext exact archive plan"),
    };
    c.stage_ancestry_archive(&plan, &token).unwrap();
    let live = c
        .plan_live_ancestry_activation(unit, &plan.archive_id, &token)
        .unwrap();
    c.execute_live_ancestry_activation(&live, &token, true)
        .unwrap();
    let review = c.plan_ancestry_reclaim(unit, &token).unwrap();
    let backup_dir = d.path().join("backup");
    let backup = c
        .create_ancestry_reclaim_backup(&review, &token, &backup_dir)
        .unwrap();
    let public_token = litshop_sync::PlaintextKey::from_backup(&backup_dir).unwrap();
    assert_eq!(token, public_token);
    assert_eq!(
        litshop_sync::read_ancestry_reclaim_backup_plan(&public_token, &backup_dir).unwrap(),
        review
    );
    assert_eq!(
        litshop_sync::verify_ancestry_reclaim_backup(&review, &public_token, &backup_dir).unwrap(),
        backup
    );
    let result = c
        .execute_ancestry_reclaim(
            &review,
            &token,
            &backup_dir,
            &d.path().join("journal"),
            true,
        )
        .unwrap();
    assert_eq!(result.deleted_objects, review.candidates.len());
    for cat in [old.unwrap(), new.unwrap()] {
        let selected = c
            .open_library_catalog(Some(&cat.catalog_id), &token)
            .unwrap()
            .unwrap();
        c.download_catalog_unit(
            &selected,
            unit,
            &d.path().join(format!("cat-{}", cat.catalog_id)),
            &token,
            false,
        )
        .unwrap();
    }
    let hidden = tempfile::tempdir_in(&provider).unwrap();
    std::fs::rename(plain_root.join("catalog"), hidden.path().join("catalog")).unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let discovery = c.list_remote_units(&token).unwrap();
        assert!(discovery.errors.is_empty() && discovery.units.iter().any(|m| m.unit_id == unit));
        for (i, m) in history.iter().enumerate() {
            assert_eq!(
                c.download_unit_revision(
                    unit,
                    &m.plan_id,
                    &d.path().join(format!("history-{i}")),
                    &token
                )
                .unwrap(),
                *m
            );
        }
        let latest = d.path().join("latest");
        c.download_unit_dir(unit, &latest, &token).unwrap();
        assert_eq!(
            packed_inventory_for_test(&latest),
            packed_inventory_for_test(&source)
        );
    }));
    std::fs::rename(hidden.path().join("catalog"), plain_root.join("catalog")).unwrap();
    if let Err(e) = outcome {
        std::panic::resume_unwind(e);
    }
    // Change same-length plaintext bytes: content digests detect accidental
    // corruption, not malicious provider rewrites of every public digest.
    std::fs::write(&media_path, {
        let mut b = raw.clone();
        b[40] ^= 1;
        b
    })
    .unwrap();
    assert!(c
        .download_unit_dir(unit, &d.path().join("corrupt"), &token)
        .is_err());
    std::fs::write(&media_path, &raw).unwrap();
    // Marker identity drift must fail before remote data access. Restore exact
    // marker in this disposable synthetic provider only.
    let marker = plain_root.join("LIT-WIRE-V1.json");
    let marker_bytes = std::fs::read(&marker).unwrap();
    let changed = String::from_utf8(marker_bytes.clone())
        .unwrap()
        .replace(&token.library_id(), &uuid::Uuid::new_v4().to_string());
    std::fs::write(&marker, changed).unwrap();
    assert!(c.list_remote_units(&token).is_err());
    std::fs::write(&marker, &marker_bytes).unwrap();
    // Provider entirely unavailable; backup marker is public, no key needed.
    let hidden = tempfile::tempdir_in(provider.parent().unwrap()).unwrap();
    std::fs::rename(&provider, hidden.path().join("remote")).unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let token = litshop_sync::PlaintextKey::from_backup(&backup_dir).unwrap();
        assert_eq!(
            litshop_sync::verify_ancestry_reclaim_backup(&review, &token, &backup_dir).unwrap(),
            backup
        );
        for (i, m) in history.iter().enumerate() {
            assert_eq!(
                litshop_sync::restore_ancestry_reclaim_backup(
                    &review,
                    &token,
                    &backup_dir,
                    &m.plan_id,
                    &d.path().join(format!("offline-{i}"))
                )
                .unwrap(),
                *m
            );
        }
    }));
    std::fs::rename(hidden.path().join("remote"), &provider).unwrap();
    if let Err(e) = outcome {
        std::panic::resume_unwind(e);
    }
    let after = tree(&provider);
    assert_eq!(
        before,
        after
            .into_iter()
            .filter(|(p, _)| !p.starts_with("lit-plaintext-v1"))
            .collect(),
        "legacy encrypted physical namespace must not change"
    );
    eprintln!("plaintext no-secret genuine provider, clear payload, existing encrypted namespace exact, {} complete revisions and no-Catalog recovery, {} exact old paths reviewed/removed, provider absent offline all history via public backup marker; default64MiB",history.len(),result.deleted_objects);
}

#[test]
#[ignore = "genuine isolated WsgiDAV plaintext default64MiB adaptive lower-cap 413 and clear media parts"]
fn real_webdav_plaintext_default64mib_adaptive413_clear_media() {
    let url = std::env::var("LIT_REAL_WEBDAV_URL").expect("isolated WsgiDAV");
    assert!(url.starts_with("http://127.0.0.1:"));
    assert_eq!(
        std::env::var("LIT_REAL_STRICT_PUT_CAP").unwrap(),
        "10485760"
    );
    let provider =
        std::path::PathBuf::from(std::env::var_os("LIT_REAL_WEBDAV_ROOT").expect("isolated root"));
    let d = tempfile::tempdir().unwrap();
    let (c, token) = DavClient::create_plaintext(&url, None, None).unwrap();
    let options = SyncOptions::plaintext(token);
    assert_eq!(options.chunk_size, 64 * 1024 * 1024);
    let source = d.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("unit.meta"), b"synthetic plaintext pack").unwrap();
    std::fs::write(source.join("unit.head"), b"receipt").unwrap();
    let data = (0..17 * 1024 * 1024)
        .map(|n| ((n * 31 + 19) % 251) as u8)
        .collect::<Vec<_>>();
    std::fs::write(source.join("video.bin"), &data).unwrap();
    let unit = "plaintext-adaptive";
    let m = c
        .upload_unit_inventory_typed(
            unit,
            &source,
            &packed_inventory_for_test(&source),
            &options,
            &d.path().join("journal"),
            None,
            &packed_descriptor_for_test(),
        )
        .unwrap();
    let media = m
        .files
        .iter()
        .find(|f| f.relative_path == "video.bin")
        .unwrap();
    assert_eq!(media.chunk_size, 8 * 1024 * 1024);
    assert_eq!(media.chunks.len(), 3);
    for chunk in &media.chunks {
        let path = provider
            .join("lit-plaintext-v1")
            .join("units")
            .join(unit)
            .join("files")
            .join(&media.file_plan_id)
            .join(format!("{:012}.part.enc", chunk.index));
        let wire = std::fs::read(path).unwrap();
        assert!(wire.len() <= 10 * 1024 * 1024);
        assert_eq!(&wire[..8], b"LITPLN01");
        assert_eq!(wire.len(), chunk.length as usize + 40);
        let start = chunk.offset as usize;
        assert_eq!(&wire[40..], &data[start..start + chunk.length as usize]);
    }
    // Fresh process-style constructor, public marker only, no Catalog.
    let (peer, public) = DavClient::open_plaintext(&url, None, None).unwrap();
    assert_eq!(token, public);
    assert!(peer.read_library_catalog(&public).unwrap().is_none());
    let discovery = peer.list_remote_units(&public).unwrap();
    assert!(discovery.errors.is_empty() && discovery.units == vec![m.clone()]);
    let dest = d.path().join("recovered");
    assert_eq!(peer.download_unit_dir(unit, &dest, &public).unwrap(), m);
    assert_eq!(std::fs::read(dest.join("video.bin")).unwrap(), data);
    assert_eq!(
        packed_inventory_for_test(&dest),
        packed_inventory_for_test(&source)
    );
    eprintln!("plaintext actual64MiB default, 17MiB visible unencrypted original, genuine 10MiB provider cap, adaptive8MiB 3 exact clear pieces and no-Catalog independent restore");
}

// Small loopback-only regressions for resumable restore data integrity. No
// user directories, real WebDAV service, or external network are involved.
#[test]
fn restore_archive_rejects_hardlinked_partial_and_can_resume() {
    let server = Server::start();
    let td = tempfile::tempdir().unwrap();
    let source = td.path().join("source.lit");
    let journal = td.path().join("journal.json");
    let bytes = b"complete remote archive";
    std::fs::write(&source, bytes).unwrap();
    let key = [89; 32];
    let client = DavClient::new(&server.addr, None, None).unwrap();
    let manifest = client.upload_lit_with_journal("safe-archive", &source, &SyncOptions::new(key), &journal).unwrap();
    let remote_chunk = format!("/units/safe-archive/archives/{}/000000000000.part.enc", manifest.plan_id);
    let saved = server.state.lock().unwrap().files.remove(&remote_chunk).unwrap();
    let destination = td.path().join("restored.lit");
    assert!(client.download_lit("safe-archive", &destination, &key).is_err());
    let partial = std::fs::read_dir(td.path()).unwrap().flatten().map(|e|e.path())
        .find(|p|p.file_name().unwrap().to_string_lossy().starts_with(".lit-download-")).unwrap();
    let original = td.path().join("prior.lit");
    let original_bytes = b"previously recovered independent literature must not change";
    std::fs::write(&original, original_bytes).unwrap();
    std::fs::remove_file(&partial).unwrap();
    std::fs::hard_link(&original, &partial).unwrap();
    server.state.lock().unwrap().files.insert(remote_chunk,saved);
    let error = client.download_lit("safe-archive",&destination,&key).unwrap_err();
    assert!(format!("{error:#}").contains("hard links"));
    assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
    assert_eq!(std::fs::read(&partial).unwrap(), original_bytes);
    assert!(!destination.exists());
    // Only the synthetic test's owner removes the suspect alias, not the
    // production restore implementation. A subsequent clean restore works.
    std::fs::remove_file(&partial).unwrap();
    assert_eq!(client.download_lit("safe-archive",&destination,&key).unwrap(),manifest);
    assert_eq!(std::fs::read(&destination).unwrap(),bytes);
    assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
}

#[test]
fn restore_directory_rejects_hardlinked_stage_and_can_resume() {
    let server = Server::start();
    let td = tempfile::tempdir().unwrap();
    let source = td.path().join("unit");
    std::fs::create_dir(&source).unwrap();
    let bytes = b"independent remote document";
    std::fs::write(source.join("note.md"),bytes).unwrap();
    let key = [91;32];
    let client = DavClient::new(&server.addr,None,None).unwrap();
    let manifest = client.upload_unit_dir("safe-directory",&source,&SyncOptions::new(key),&td.path().join("dir-journal.enc"),None).unwrap();
    let remote_chunk=format!("/units/safe-directory/files/{}/000000000000.part.enc",manifest.files[0].file_plan_id);
    let saved=server.state.lock().unwrap().files.remove(&remote_chunk).unwrap();
    let destination=td.path().join("restored-unit");
    assert!(client.download_unit_dir("safe-directory",&destination,&key).is_err());
    let stage=std::fs::read_dir(td.path()).unwrap().flatten().map(|e|e.path())
        .find(|p|p.file_name().unwrap().to_string_lossy().starts_with(".lit-dir-download-")).unwrap();
    let staged=stage.join("note.md");
    let original=td.path().join("prior-note.md");
    let original_bytes=b"previously recovered note remains immutable and independent of staging";
    std::fs::write(&original,original_bytes).unwrap();
    std::fs::remove_file(&staged).unwrap();
    std::fs::hard_link(&original,&staged).unwrap();
    server.state.lock().unwrap().files.insert(remote_chunk,saved);
    let error=client.download_unit_dir("safe-directory",&destination,&key).unwrap_err();
    assert!(format!("{error:#}").contains("hard links"));
    assert_eq!(std::fs::read(&original).unwrap(),original_bytes);
    assert_eq!(std::fs::read(&staged).unwrap(),original_bytes);
    assert!(!destination.exists());
    std::fs::remove_file(&staged).unwrap();
    assert_eq!(client.download_unit_dir("safe-directory",&destination,&key).unwrap(),manifest);
    assert_eq!(std::fs::read(destination.join("note.md")).unwrap(),bytes);
    assert_eq!(std::fs::read(&original).unwrap(),original_bytes);
}

#[test]
fn restore_same_destination_lock_covers_both_archive_and_directory() {
    use std::fs::OpenOptions;
    let server=Server::start();
    let td=tempfile::tempdir().unwrap();
    let source=td.path().join("archive.lit");
    std::fs::write(&source,b"archive").unwrap();
    let unit=td.path().join("unit");std::fs::create_dir(&unit).unwrap();
    std::fs::write(unit.join("note.md"),b"unit file").unwrap();
    let key=[92;32];let opt=SyncOptions::new(key);
    let client=DavClient::new(&server.addr,None,None).unwrap();
    client.upload_lit_with_journal("lock-archive",&source,&opt,&td.path().join("archive.json")).unwrap();
    client.upload_unit_dir("lock-directory",&unit,&opt,&td.path().join("directory.enc"),None).unwrap();
    let dest=td.path().join("Target.lit");
    let lock_name=format!(".litshop-restore-{}.lock", &hex::encode(Sha256::digest(b"target.lit"))[..32]);
    let lock=OpenOptions::new().create_new(true).read(true).write(true).open(td.path().join(lock_name)).unwrap();
    lock.try_lock().unwrap();
    let before=server.state.lock().unwrap().request_count;
    let error=client.download_lit("lock-archive",&dest,&key).unwrap_err();
    assert!(format!("{error:#}").contains("another local restore"));
    assert_eq!(server.state.lock().unwrap().request_count,before);
    let error=client.download_unit_dir("lock-directory",&td.path().join(".").join("target.lit"),&key).unwrap_err();
    assert!(format!("{error:#}").contains("another local restore"));
    assert!(!dest.exists());
    assert!(!std::fs::read_dir(td.path()).unwrap().flatten().any(|e|e.file_name().to_string_lossy().starts_with(".lit-download-")||e.file_name().to_string_lossy().starts_with(".lit-dir-download-")));
    drop(lock);
    client.download_lit("lock-archive",&dest,&key).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(),b"archive");
    assert!(client.download_unit_dir("lock-directory",&dest,&key).is_err());
    assert_eq!(std::fs::read(&dest).unwrap(),b"archive");
}

#[test]
fn interrupted_archive_changed_source_retains_exact_journal_without_remote_requests() {
    // Both encrypted legacy and the current default plaintext mode; the
    // latter normally makes a marker GET before every remote operation.
    let server=Server::start();
    let key=[93;32];
    let client=DavClient::new(&server.addr,None,None).unwrap();
    changed_archive_journal_case(&server,&client,SyncOptions{key,chunk_size:litshop_sync::MIN_CHUNK_SIZE});
    let server=Server::start();
    let (client,key)=DavClient::create_plaintext(&server.addr,None,None).unwrap();
    changed_archive_journal_case(&server,&client,SyncOptions{key,chunk_size:litshop_sync::MIN_CHUNK_SIZE});
}
fn changed_archive_journal_case(server:&Server, client:&DavClient, opt:SyncOptions<impl litshop_sync::WireKey>) {
    let td=tempfile::tempdir().unwrap();
    let source=td.path().join("source.lit");
    let journal=td.path().join("pending.json");
    let original=vec![0x5a;litshop_sync::MIN_CHUNK_SIZE+1];
    std::fs::write(&source,&original).unwrap();

    assert!(client.upload_lit_with_journal("changed-source",&source,&opt,&journal).is_err());
    let prior=std::fs::read(&journal).unwrap();
    let (before, remote)={let s=server.state.lock().unwrap(); (s.request_count,s.files.clone())};
    std::fs::write(&source,b"different local revision").unwrap();
    let error=client.upload_lit_with_journal("changed-source",&source,&opt,&journal).unwrap_err();
    assert!(format!("{error:#}").contains("local source changed"));
    assert_eq!(std::fs::read(&journal).unwrap(),prior);
    {let s=server.state.lock().unwrap();assert_eq!(s.request_count,before);assert_eq!(s.files,remote);}
    // A separately chosen journal is a new operation; the old interrupted
    // journal and already staged immutable remote chunks are retained.
    server.state.lock().unwrap().fail_second=false;
    let fresh=td.path().join("reviewed-new.json");
    let updated=client.upload_lit_with_journal("changed-source",&source,&opt,&fresh).unwrap();
    assert_eq!(updated.size,b"different local revision".len() as u64);
    assert_eq!(std::fs::read(&journal).unwrap(),prior);
    assert!(!fresh.exists());
    let s=server.state.lock().unwrap();
    assert_eq!(s.successful_conditional_commits,1);
    for (path,value) in remote.iter().filter(|(p,_)|p.ends_with(".part.enc")){assert_eq!(s.files.get(path),Some(value));}
}
