//! End-to-end owner CLI acceptance on isolated synthetic libraries.
use litshop_core::{Library, Metadata};
use serde_json::Value;
use std::{path::Path, process::Command};
use tempfile::tempdir;

fn command(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_litshop"))
        .arg("--library")
        .arg(root)
        .arg("study")
        .args(args)
        .output()
        .expect("launch real litshop study CLI")
}
fn run(root: &Path, args: &[&str]) -> Value {
    let out = command(root, args);
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("actual structured CLI output")
}
fn deny(root: &Path, args: &[&str]) {
    let out = command(root, args);
    assert!(!out.status.success(), "unexpected success: {args:?}");
}
fn project(root: &Path, base: &Path) -> String {
    let output = run(root, &["create", "Synthetic study", "--base", base.to_str().unwrap()]);
    output["root"].as_str().unwrap().to_owned()
}
fn generation(snapshot: &Value) -> String {
    snapshot["generation"].as_u64().unwrap().to_string()
}
fn revision(snapshot: &Value, id: &str) -> String {
    snapshot["tasks"].as_array().unwrap().iter().find(|task| task["id"] == id)
        .unwrap()["revision"].as_u64().unwrap().to_string()
}

#[test]
fn study_reference_survives_missing_library_and_old_links() {
    let tmp = tempdir().unwrap();
    let library = tmp.path().join("literature");
    let base = tmp.path().join("separate-studies");
    let (id, replacement) = {
        let mut lib = Library::open(&library).unwrap();
        let id = lib.create_with_metadata("Original synthetic paper", Metadata {
            doi: Some("10.1234/example".into()),
            url: Some("https://example.org/paper".into()),
            creators: vec!["Synthetic Author".into()],
            ..Default::default()
        }).unwrap();
        let replacement = lib.create_with_metadata("Replacement synthetic paper", Metadata {
            doi: Some("10.1234/replacement".into()),
            ..Default::default()
        }).unwrap();
        (id, replacement)
    };
    let p = project(&library, &base);
    assert!(Path::new(&p).starts_with(&base));
    assert!(!Path::new(&p).starts_with(&library));
    assert!(Path::new(&p).join("workspace").is_dir());
    let initial = run(&library, &["show", &p]);
    let g = generation(&initial);
    deny(&library, &["link", &p, "--generation", &g, &id, "--revision", "2"]);
    let linked = run(&library, &["link", &p, "--generation", &g, &id, "--revision", "1"]);
    let reference = linked["references"][0]["id"].as_str().unwrap().to_owned();
    deny(&library, &["detach", &p, "--generation", &g, &reference]);
    {
        let mut lib = Library::open(&library).unwrap();
        lib.delete(&id).unwrap();
    }
    let missing = run(&library, &["mark-missing", &p, "--generation", &generation(&linked), &reference]);
    assert_eq!(missing["references"][0]["history"][1]["status"], "missing");
    let replaced = run(&library, &["replace", &p, "--generation", &generation(&missing), &reference, &replacement, "--revision", "1"]);
    let history = replaced["references"][0]["history"].as_array().unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0]["literature"]["doi"], "10.1234/example");
    assert_eq!(history[1]["literature"]["url"], "https://example.org/paper");
    assert_eq!(history[2]["literature"]["unit_id"], replacement);
    std::fs::rename(&library, tmp.path().join("relocated-literature")).unwrap();
    deny(&library, &["show", &p]);
    let recovered = run(&library, &["recover", &p]);
    assert_eq!(recovered, replaced);
    assert!(!library.exists());
}

#[test]
fn study_todo_dependency_controls_and_invalidated_history_via_cli() {
    let tmp = tempdir().unwrap();
    let library = tmp.path().join("literature");
    drop(Library::open(&library).unwrap());
    let p = project(&library, &tmp.path().join("studies"));
    run(&library, &["schedule-init", &p, "--goal", "Reproduce synthetic calculations"]);
    let a = run(&library, &["task-add", &p, "Extract", "--prompt", "Read synthetic data"]);
    let aid = a["id"].as_str().unwrap().to_owned();
    let b = run(&library, &["task-add", &p, "Compare", "--prompt", "Compare extracted data", "--depends-on", &aid]);
    let bid = b["id"].as_str().unwrap().to_owned();
    let plan = &b["plan"];
    let a_rev = revision(plan, &aid);
    let b_rev = revision(plan, &bid);
    deny(&library, &["task-finish", &p, &bid, "--revision", &b_rev, "--output", "blocked"]);
    let a_done = run(&library, &["task-finish", &p, &aid, "--revision", &a_rev, "--output", "owner-supplied extraction"]);
    let b_done = run(&library, &["task-finish", &p, &bid, "--revision", &revision(&a_done, &bid), "--output", "owner-supplied comparison"]);
    let invalidated = run(&library, &["task-invalidate", &p, &aid, "--revision", &revision(&b_done, &aid), "--reason", "superseded input"]);
    assert_eq!(invalidated["tasks"].as_array().unwrap().len(), 2);
    assert!(invalidated["tasks"].as_array().unwrap().iter().any(|t| t["id"] == aid && t["status"] == "invalidated"));
    let history = run(&library, &["task-history", &p]);
    assert!(history.as_array().unwrap().iter().any(|e| e["payload"]["output"] == "owner-supplied extraction"));
    assert!(history.as_array().unwrap().iter().any(|e| e["payload"]["output"] == "owner-supplied comparison"));
    assert_eq!(run(&library, &["tasks", &p]), invalidated);
}

#[test]
fn study_create_selects_workspace_without_rewriting_existing_files() {
    let tmp = tempdir().unwrap();
    let library = tmp.path().join("literature");
    drop(Library::open(&library).unwrap());
    let base = tmp.path().join("studies");
    let ws = tmp.path().join("owner workspace");
    std::fs::create_dir(&ws).unwrap();
    std::fs::write(ws.join("existing.txt"), b"original").unwrap();
    let output = run(&library, &["create", "Selected workspace", "--base",
        base.to_str().unwrap(), "--workspace", ws.to_str().unwrap()]);
    let root = Path::new(output["root"].as_str().unwrap());
    assert_eq!(std::fs::canonicalize(output["workspace"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&ws).unwrap());
    let p = litshop_research::study_project::StudyProject::open(root, &library).unwrap();
    assert_eq!(std::fs::canonicalize(p.workspace()).unwrap(), std::fs::canonicalize(&ws).unwrap());
    assert_eq!(std::fs::read(ws.join("existing.txt")).unwrap(), b"original");
    deny(&library, &["create", "Invalid library workspace", "--base",
        base.to_str().unwrap(), "--workspace", library.to_str().unwrap()]);
    let default = run(&library, &["create", "Managed workspace", "--base", base.to_str().unwrap()]);
    assert_eq!(Path::new(default["workspace"].as_str().unwrap()),
        Path::new(default["root"].as_str().unwrap()).join("workspace"));
}
