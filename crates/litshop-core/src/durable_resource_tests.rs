//! Real child-process termination at native resource durability boundaries.
use super::*;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn create_minimal(lib: &mut Library) -> Result<String> {
    let op = new_metadata_batch_operation_id();
    let r = lib.ingest_metadata_batch(
        &op,
        &[MetadataBatchRecord {
            title: "Durable independent source".into(),
            metadata: Metadata::default(),
        }],
    )?;
    Ok(r.entries[0].unit_id.clone())
}
fn write_wave(path: &Path, sample: i16) -> Result<Vec<u8>> {
    // Real mono signed PCM16 WAV: one sample, 8 kHz.
    let mut b = b"RIFF".to_vec();
    b.extend_from_slice(&38u32.to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&2u32.to_le_bytes());
    b.extend_from_slice(&sample.to_le_bytes());
    fs::write(path, &b)?;
    Ok(b)
}
fn add_resources(lib: &mut Library, id: &str, fixture: &Path) -> Result<()> {
    let original = fixture.join("original.wav");
    let display = fixture.join("display.wav");
    let html = fixture.join("snapshot");
    lib.add_attachment(id, &original)?;
    let a = lib.load(id)?.attachments[0].clone();
    lib.add_snapshot(id, &html)?;
    lib.add_note(id, "durable source note")?;
    lib.add_annotation(
        id,
        AnnotationInput {
            attachment_id: a.id.clone(),
            kind: "comment".into(),
            text: "durable media annotation".into(),
            comment: "source time".into(),
            page: None,
            timestamp_ms: Some(0),
            anchor: serde_json::json!({"time_ms":0}),
            color: None,
        },
    )?;
    lib.add_delta(id, &a.id, &display)?;
    assert_eq!(
        fs::read(lib.unit_path(id)?.join(&a.relative_path))?,
        fs::read(original)?
    );
    lib.verify_unit(id)?;
    lib.verify_index()?;
    Ok(())
}
#[test]
fn minimal_metadata_stage_lazy_resources_and_old_layout_independent_recovery() -> Result<()> {
    let td = tempfile::tempdir()?;
    let fixture = td.path().join("fixture");
    fs::create_dir_all(fixture.join("snapshot/assets/deep/sub"))?;
    write_wave(&fixture.join("original.wav"), 123)?;
    write_wave(&fixture.join("display.wav"), -456)?;
    fs::write(
        fixture.join("snapshot/index.html"),
        b"<p>Durable nested HTML witness</p><audio src='assets/deep/sub/sound.wav'></audio>",
    )?;
    let nested = write_wave(&fixture.join("snapshot/assets/deep/sub/sound.wav"), 5)?;
    let mut lib = Library::open(td.path().join("lib"))?;
    let minimal = create_minimal(&mut lib)?;
    let old = lib.create("Old layout")?;
    for d in ["attachments", "notes", "annotations", "changes"] {
        assert!(!lib.unit_path(&minimal)?.join(d).exists());
        assert!(lib.unit_path(&old)?.join(d).is_dir());
    }
    // First revision still exact packed-only physical authority.
    let files = lib.unit_pack_inventory(&minimal, true)?;
    assert_eq!(files.files.len(), 2);
    for id in [&minimal, &old] {
        add_resources(&mut lib, id, &fixture)?;
        let m = lib.load(id)?;
        assert_eq!(m.revision, 6);
        let html = &m.attachments[1];
        let file = html
            .resources
            .iter()
            .find(|f| f.relative_path.ends_with("assets/deep/sub/sound.wav"))
            .unwrap();
        assert_eq!(
            fs::read(lib.unit_path(id)?.join(&file.relative_path))?,
            nested
        );
        assert_eq!(m.notes.len(), 1);
        assert_eq!(m.annotations.len(), 1);
        assert_eq!(m.deltas.len(), 1);
        let archive = td.path().join(format!("{id}.lit"));
        lib.export_lit(id, &archive)?;
        let mut imported = Library::open(td.path().join(format!("import-{id}")))?;
        imported.import_lit(&archive)?;
        for rev in 1..=m.revision {
            assert_eq!(
                imported.load_revision(id, rev)?,
                lib.load_revision(id, rev)?
            );
        }
        imported.verify_unit(id)?;
        imported.verify_index()?;
        let fresh = td.path().join(format!("only-{id}"));
        fs::create_dir_all(fresh.join("units").join(id))?;
        // Copy exactly the standalone authoritative pack and resources, no
        // SQLite/device/receipt/catalog. Empty resource dirs aren't required.
        let physical = unit_pack::inspect_unit_pack_directory(&imported.unit_path(id)?)?;
        for f in physical.files {
            let to = fresh.join("units").join(id).join(&f.relative_path);
            fs::create_dir_all(to.parent().unwrap())?;
            fs::copy(imported.unit_path(id)?.join(&f.relative_path), to)?;
        }
        let recovered = Library::open(&fresh)?;
        assert_eq!(recovered.load(id)?, m);
        recovered.verify_unit(id)?;
        recovered.verify_index()?;
        assert!(recovered
            .search("durable source note")?
            .iter()
            .any(|r| r.id == *id));
        assert!(recovered
            .search("Durable nested HTML witness")?
            .iter()
            .any(|r| r.id == *id));
    }
    Ok(())
}

#[test]
fn resource_durability_crash_child() -> Result<()> {
    let Ok(root) = std::env::var("LIT_TEST_RESOURCE_ROOT") else {
        return Ok(());
    };
    let id = std::env::var("LIT_TEST_RESOURCE_ID")?;
    let path = std::env::var("LIT_TEST_RESOURCE_SNAPSHOT")?;
    let mut lib = Library::open(root)?;
    lib.add_snapshot(&id, Path::new(&path))?;
    bail!("resource crash checkpoint not reached")
}
#[test]
fn actual_process_kill_resource_ancestor_and_pack_boundaries() -> Result<()> {
    let td = tempfile::tempdir()?;
    let fixture = td.path().join("snapshot");
    fs::create_dir_all(fixture.join("assets/deep/sub"))?;
    fs::write(
        fixture.join("index.html"),
        b"<p>resource crash witness</p><audio src='assets/deep/sub/sample.wav'></audio>",
    )?;
    let wav = write_wave(&fixture.join("assets/deep/sub/sample.wav"), 17)?;
    for (checkpoint, occurrence) in [
        ("ancestor_created", 1),
        ("ancestor_parent_synced", 1),
        ("ancestor_created", 3),
        ("ancestor_parent_synced", 3),
        ("resource_file_parent_synced", 1),
        ("pack_meta_synced", 1),
        ("pack_head_synced", 1),
    ] {
        let label = format!("{checkpoint}-{occurrence}");
        let root = td.path().join(&label);
        let mut lib = Library::open(&root)?;
        let id = create_minimal(&mut lib)?;
        drop(lib);
        let ready = td.path().join(format!("ready-{label}"));
        let mut child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "durable_resource_tests::resource_durability_crash_child",
                "--nocapture",
            ])
            .env("LIT_TEST_RESOURCE_ROOT", &root)
            .env("LIT_TEST_RESOURCE_ID", &id)
            .env("LIT_TEST_RESOURCE_SNAPSHOT", &fixture)
            .env("LIT_TEST_RESOURCE_DURABILITY_POINT", checkpoint)
            .env(
                "LIT_TEST_RESOURCE_DURABILITY_OCCURRENCE",
                occurrence.to_string(),
            )
            .env("LIT_TEST_RESOURCE_DURABILITY_READY", &ready)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let start = Instant::now();
        while !ready.exists() {
            if let Some(status) = child.try_wait()? {
                bail!("resource crash child exited before {checkpoint}: {status}");
            }
            if start.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                let _ = child.wait();
                bail!("resource crash checkpoint timeout {checkpoint}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        child.kill()?;
        child.wait()?;
        let mut lib = Library::open(&root)?;
        let prior = lib.load(&id)?;
        let committed = checkpoint == "pack_head_synced";
        assert_eq!(
            prior.revision,
            if committed { 2 } else { 1 },
            "{checkpoint}"
        );
        assert_eq!(prior.attachments.len(), usize::from(committed));
        lib.verify_unit(&id)?;
        // The resource_file/append pre-receipt crashes may leave an
        // unreferenced immutable resource. Do not remove it automatically
        // and do not fabricate a published attachment. An explicit retry
        // creates a new attachment ID and durable ancestor chain.
        if !committed {
            lib.add_snapshot(&id, &fixture)?;
        }
        let m = lib.load(&id)?;
        assert_eq!(m.revision, 2);
        assert_eq!(m.attachments.len(), 1);
        let file = m.attachments[0]
            .resources
            .iter()
            .find(|f| f.relative_path.ends_with("assets/deep/sub/sample.wav"))
            .unwrap();
        assert_eq!(
            fs::read(lib.unit_path(&id)?.join(&file.relative_path))?,
            wav
        );
        lib.verify_unit(&id)?;
        lib.verify_index()?;
        let archive = td.path().join(format!("{label}.lit"));
        lib.export_lit(&id, &archive)?;
        let mut independent = Library::open(td.path().join(format!("independent-{label}")))?;
        independent.import_lit(&archive)?;
        assert_eq!(independent.load(&id)?, m);
        independent.verify_unit(&id)?;
        independent.verify_index()?;
    }
    Ok(())
}
#[cfg(unix)]
#[test]
fn resource_ancestor_and_existing_dangling_target_refused() -> Result<()> {
    use std::os::unix::fs::symlink;
    let td = tempfile::tempdir()?;
    let root = td.path().join("root");
    fs::create_dir(&root)?;
    let outside = td.path().join("outside");
    fs::create_dir(&outside)?;
    symlink(&outside, root.join("bad"))?;
    assert!(store_bytes(&root, "bad/new/source.txt", b"forbidden").is_err());
    assert!(!outside.join("new").exists());
    fs::create_dir(root.join("good"))?;
    symlink(outside.join("missing"), root.join("good/target"))?;
    assert!(store_bytes(&root, "good/target", b"forbidden overwrite").is_err());
    assert!(fs::symlink_metadata(root.join("good/target"))?
        .file_type()
        .is_symlink());
    assert!(!outside.join("missing").exists());
    Ok(())
}
