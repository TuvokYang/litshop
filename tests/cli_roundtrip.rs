use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn run(root: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_litshop"))
        .arg("--library")
        .arg(root)
        .args(args)
        .output()
        .expect("launch CLI");
    assert!(
        out.status.success(),
        "CLI {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("UTF-8 stdout")
        .trim()
        .to_owned()
}
#[test]
fn portable_unit_and_index_recovery_via_real_cli() {
    let tmp = tempdir().unwrap();
    let src = tmp.path().join("source");
    let dest = tmp.path().join("restored");
    let unit_copy = tmp.path().join("from-directory");
    let pdf = tmp.path().join("paper.pdf");
    let video = tmp.path().join("sample.mp4");
    let source_bytes = b"%PDF-1.4\n% synthetic storage fixture\n";
    fs::write(&pdf, source_bytes).unwrap();
    fs::write(&video, b"synthetic video storage fixture").unwrap();
    let webpage = tmp.path().join("web");
    fs::create_dir_all(webpage.join("media")).unwrap();
    fs::write(
        webpage.join("index.html"),
        b"<html><body>web resource <img src='media/img.txt'></body></html>",
    )
    .unwrap();
    fs::write(webpage.join("media/img.txt"), b"resource").unwrap();
    let id = run(&src, &["new", "A portable study"]);
    run(&src, &["attach", &id, pdf.to_str().unwrap()]);
    run(&src, &["attach", &id, video.to_str().unwrap()]);
    run(&src, &["snapshot", &id, webpage.to_str().unwrap()]);
    run(&src, &["note", &id, "unique evidence phrase"]);
    let before: serde_json::Value = serde_json::from_str(&run(&src, &["show", &id])).unwrap();
    let attachment_id = before["attachments"][0]["id"].as_str().unwrap();
    run(
        &src,
        &[
            "annotate",
            &id,
            attachment_id,
            "independent annotation",
            "--page",
            "1",
        ],
    );
    run(&src, &["verify", &id]);
    assert_eq!(fs::read(&pdf).unwrap(), source_bytes);
    let archive = tmp.path().join("study.lit");
    run(&src, &["export", &id, archive.to_str().unwrap()]);
    let copy = src.join("units").join(&id);
    assert_eq!(
        run(&unit_copy, &["recover-unit", copy.to_str().unwrap()]),
        id
    );
    // Restore using only exported archive, not the original library.
    fs::remove_dir_all(&src).unwrap();
    assert_eq!(run(&dest, &["import", archive.to_str().unwrap()]), id);
    run(&dest, &["verify", &id]);
    let restored: serde_json::Value = serde_json::from_str(&run(&dest, &["show", &id])).unwrap();
    assert_eq!(restored["attachments"].as_array().unwrap().len(), 3);
    assert_eq!(restored["notes"][0]["text"], "unique evidence phrase");
    assert_eq!(restored["annotations"][0]["text"], "independent annotation");
    assert!(run(&dest, &["search", "unique evidence phrase"]).contains(&id));
    // Database is a projection and may be deleted; data remains.
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
        let file = dest.join(name);
        if file.exists() {
            fs::remove_file(file).unwrap();
        }
    }
    run(&dest, &["rebuild-index"]);
    assert!(run(&dest, &["list"]).contains("A portable study"));
    assert_eq!(run(&dest, &["import", archive.to_str().unwrap()]), id);
    assert_eq!(run(&dest, &["list"]).lines().count(), 1);
}
