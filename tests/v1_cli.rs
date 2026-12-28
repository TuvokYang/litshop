use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn run(root: &Path, args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_litshop"))
        .arg("--library")
        .arg(root)
        .args(args)
        .output()
        .expect("launch CLI");
    assert!(
        result.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}
fn put_json(path: &Path, v: &Value) {
    fs::write(path, serde_json::to_vec_pretty(v).unwrap()).unwrap()
}
#[test]
fn capture_search_metadata_csl_roundtrip() {
    let d = tempdir().unwrap();
    let library = d.path().join("library");
    let capture = d.path().join("capture.json");
    put_json(
        &capture,
        &json!({"api_version":1,"title":"Research Example 试验","url":"https://example.org/study","html":"<html><body>Sample research evidence</body></html>","metadata":{"type":"article-journal","DOI":"10.1234/example","author":[{"family":"Wang","given":"Li"}],"issued":{"date-parts":[[2024]]},"container-title":"Example Journal"},"selection":"关键词研究证据"}),
    );
    let id = run(&library, &["capture-json", capture.to_str().unwrap()]);
    assert!(!id.is_empty());
    let search = d.path().join("search.json");
    put_json(&search, &json!({"text":"研究证据","limit":20}));
    let hits: Value = serde_json::from_str(&run(
        &library,
        &["search-advanced", search.to_str().unwrap()],
    ))
    .unwrap();
    assert!(hits.as_array().unwrap().iter().any(|h| h["item_id"] == id));
    let patch = d.path().join("patch.json");
    put_json(&patch, &json!({"add_tags":["reviewed"]}));
    let preview = run(
        &library,
        &["metadata-preview", patch.to_str().unwrap(), &id],
    );
    let preview_file = d.path().join("preview.json");
    fs::write(&preview_file, preview).unwrap();
    run(
        &library,
        &[
            "metadata-apply",
            preview_file.to_str().unwrap(),
            "--confirm",
        ],
    );
    put_json(&search, &json!({"tags":["reviewed"],"limit":20}));
    let filtered: Value = serde_json::from_str(&run(
        &library,
        &["search-advanced", search.to_str().unwrap()],
    ))
    .unwrap();
    assert!(filtered
        .as_array()
        .unwrap()
        .iter()
        .any(|h| h["item_id"] == id));
    let request = d.path().join("citation.json");
    put_json(
        &request,
        &json!({"api_version":1,"document_id":"test-doc","document_revision":1,"style":"apa","clusters":[{"id":"first","items":[{"unit_id":id.clone(),"locator":"5","label":"page"}]}]}),
    );
    let citation: Value =
        serde_json::from_str(&run(&library, &["csl-render", request.to_str().unwrap()])).unwrap();
    assert_eq!(citation["clusters"][0]["id"], "first");
    assert_eq!(citation["bibliography"][0]["unit_id"], id);
    assert!(citation["bibliography"][0]["text"]["plain"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("wang"));
    let archive = d.path().join("capture.lit");
    run(&library, &["export", &id, archive.to_str().unwrap()]);
    let restored = d.path().join("restored");
    assert_eq!(run(&restored, &["import", archive.to_str().unwrap()]), id);
    run(&restored, &["verify", &id]);
    let rerender: Value =
        serde_json::from_str(&run(&restored, &["csl-render", request.to_str().unwrap()])).unwrap();
    assert_eq!(citation["bibliography"], rerender["bibliography"]);
}

#[test]
fn divergent_native_merge_review_and_archive_recovery() {
    let d = tempdir().unwrap();
    let left = d.path().join("left");
    let right = d.path().join("right");
    let base = d.path().join("base.lit");
    let id = run(&left, &["new", "common title"]);
    run(&left, &["export", &id, base.to_str().unwrap()]);
    assert_eq!(run(&right, &["import", base.to_str().unwrap()]), id);
    // Use actual Core APIs for deterministic offline edits to both independently
    // restored databases; use real CLI entry points for review/apply/export.
    {
        let mut l = litshop_core::Library::open(&left).unwrap();
        l.set_title(&id, "left title").unwrap();
    }
    {
        let mut r = litshop_core::Library::open(&right).unwrap();
        r.set_title(&id, "right title").unwrap();
    }
    run(&left, &["note", &id, "local-only evidence"]);
    run(&right, &["note", &id, "remote-only evidence"]);
    let branch = d.path().join("remote-branch");
    litshop_core::Library::open(&right)
        .unwrap()
        .export_unit_directory(&id, &branch)
        .unwrap();
    let preview_file = d.path().join("merge-preview.json");
    let choice_file = d.path().join("choices.json");
    let preview: Value = serde_json::from_str(&run(
        &left,
        &["unit-merge-preview", &id, branch.to_str().unwrap()],
    ))
    .unwrap();
    let conflicts = preview["conflicts"].as_array().unwrap();
    assert!(!conflicts.is_empty());
    let choices = conflicts
        .iter()
        .map(|c| (c["id"].as_str().unwrap().to_owned(), json!("remote")))
        .collect::<serde_json::Map<String, Value>>();
    put_json(&preview_file, &preview);
    put_json(&choice_file, &Value::Object(choices));
    // Explicit confirmation is mandatory. A rejected command must leave the
    // original local title/history intact.
    let rejected = Command::new(env!("CARGO_BIN_EXE_litshop"))
        .arg("--library")
        .arg(&left)
        .args([
            "unit-merge-apply",
            preview_file.to_str().unwrap(),
            branch.to_str().unwrap(),
            choice_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    let before: Value = serde_json::from_str(&run(&left, &["show", &id])).unwrap();
    assert_eq!(before["title"], "left title");
    let merged: Value = serde_json::from_str(&run(
        &left,
        &[
            "unit-merge-apply",
            preview_file.to_str().unwrap(),
            branch.to_str().unwrap(),
            choice_file.to_str().unwrap(),
            "--confirm",
        ],
    ))
    .unwrap();
    assert_eq!(merged["unit_id"], id);
    let after: Value = serde_json::from_str(&run(&left, &["show", &id])).unwrap();
    assert_eq!(after["title"], "right title");
    let notes = after["notes"].as_array().unwrap();
    assert!(notes.iter().any(|n| n["text"] == "local-only evidence"));
    assert!(notes.iter().any(|n| n["text"] == "remote-only evidence"));
    assert!(left
        .join("units")
        .join(&id)
        .join(merged["branch_archive_path"].as_str().unwrap())
        .is_file());
    let portable = d.path().join("merged.lit");
    run(&left, &["export", &id, portable.to_str().unwrap()]);
    let restored = d.path().join("restored");
    assert_eq!(run(&restored, &["import", portable.to_str().unwrap()]), id);
    run(&restored, &["verify", &id]);
    let manifest: Value = serde_json::from_str(&run(&restored, &["show", &id])).unwrap();
    assert_eq!(manifest["merge_branches"], after["merge_branches"]);
    assert_eq!(manifest["notes"], after["notes"]);
}

#[test]
fn actual_html_capture_and_typed_markdown_note_roundtrip() {
    let d = tempdir().unwrap();
    let library = d.path().join("library");
    let html = d.path().join("article.html");
    fs::write(&html,r#"<!doctype html><html><head><title>fallback</title><meta name="citation_title" content="Scholarly fixture"><meta name="citation_author" content="Jane Example"><meta name="citation_doi" content="10.1234/FIXTURE"></head><body><article class="abstract">Independent evidence</article></body></html>"#).unwrap();
    let id = run(
        &library,
        &[
            "capture-html",
            html.to_str().unwrap(),
            "--url",
            "https://example.org/paper",
        ],
    );
    let item: Value = serde_json::from_str(&run(&library, &["show", &id])).unwrap();
    assert_eq!(item["title"], "Scholarly fixture");
    let input = d.path().join("note.md");
    fs::write(
        &input,
        "# Review\n\n**Evidence** with *emphasis*.\n\n- [x] read\n- [ ] cite\n",
    )
    .unwrap();
    let typed_file = d.path().join("typed.json");
    let typed: Value = serde_json::from_str(&run(
        &library,
        &[
            "note-markdown-parse",
            input.to_str().unwrap(),
            "--title",
            "Paper notes",
        ],
    ))
    .unwrap();
    put_json(&typed_file, &typed);
    let note = run(
        &library,
        &["rich-note-add", &id, typed_file.to_str().unwrap()],
    );
    let envelope = d.path().join("lossless.md");
    let output = Command::new(env!("CARGO_BIN_EXE_litshop"))
        .arg("--library")
        .arg(&library)
        .args(["rich-note-markdown", &id, &note, "--lossless"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(&envelope, output.stdout).unwrap();
    let decoded: Value = serde_json::from_str(&run(
        &library,
        &[
            "note-markdown-parse",
            envelope.to_str().unwrap(),
            "--lossless",
        ],
    ))
    .unwrap();
    assert_eq!(decoded, typed);
    let archive = d.path().join("portable.lit");
    run(&library, &["export", &id, archive.to_str().unwrap()]);
    let recovered = d.path().join("recovered");
    assert_eq!(run(&recovered, &["import", archive.to_str().unwrap()]), id);
    let persisted: Value =
        serde_json::from_str(&run(&recovered, &["rich-note-show", &id, &note])).unwrap();
    assert_eq!(persisted, typed);
    let exported = d.path().join("note.html");
    let before = run(&recovered, &["show", &id]);
    let report: Value = serde_json::from_str(&run(
        &recovered,
        &["rich-note-html", &id, &note, exported.to_str().unwrap()],
    ))
    .unwrap();
    let html = fs::read_to_string(&exported).unwrap();
    assert!(html.contains("<strong>Evidence</strong>"));
    assert!(html.contains("<em>emphasis</em>"));
    assert_eq!(report["bytes"], html.len());
    for bad in [&exported, &recovered.join("inside.html")] {
        let result = Command::new(env!("CARGO_BIN_EXE_litshop"))
            .arg("--library")
            .arg(&recovered)
            .args(["rich-note-html", &id, &note, bad.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!result.status.success());
    }
    assert_eq!(fs::read_to_string(exported).unwrap(), html);
    assert_eq!(run(&recovered, &["show", &id]), before);
}

#[test]
fn stable_organization_portable_history_and_bibliography_export() {
    let d = tempdir().unwrap();
    let library = d.path().join("library");
    let parent = run(&library, &["collection-create", "0", "Research"]);
    let child = run(
        &library,
        &[
            "collection-create",
            "1",
            "Empty papers",
            "--parent",
            &parent,
        ],
    );
    let capture = d.path().join("capture.json");
    put_json(
        &capture,
        &json!({"api_version":1,"title":"Stable scholarly paper","url":"https://example.org/stable-paper","metadata":{"type":"article-journal","DOI":"10.1234/stable","author":[{"family":"Wang","given":"Li"}],"issued":{"date-parts":[[2025]]},"container-title":"Example Journal"}}),
    );
    let id = run(&library, &["capture-json", capture.to_str().unwrap()]);
    let before: Value = serde_json::from_str(&run(&library, &["show", &id])).unwrap();
    let revision = before["revision"].as_u64().unwrap().to_string();
    run(&library, &["collection-membership", &id, &revision, &child]);
    let query = d.path().join("query.json");
    put_json(
        &query,
        &json!({"text":"Stable","collections":[format!("lit-collection:{child}")],"limit":10}),
    );
    let saved = run(
        &library,
        &[
            "saved-search-create",
            "2",
            "Stable papers",
            query.to_str().unwrap(),
        ],
    );
    let hits: Value = serde_json::from_str(&run(&library, &["saved-search-run", &saved])).unwrap();
    assert!(hits
        .as_array()
        .unwrap()
        .iter()
        .any(|hit| hit["item_id"] == id));
    let after_membership: Value = serde_json::from_str(&run(&library, &["show", &id])).unwrap();
    run(
        &library,
        &["collection-rename", "3", &child, "Renamed papers"],
    );
    let after_rename: Value = serde_json::from_str(&run(&library, &["show", &id])).unwrap();
    assert_eq!(
        after_rename["revision"], after_membership["revision"],
        "rename must not rewrite every unit"
    );
    assert_eq!(
        after_rename["metadata"]["extra"][format!("lit.collection.path/{child}")],
        "Research/Empty papers"
    );
    let org: Value = serde_json::from_str(&run(&library, &["organization"])).unwrap();
    assert_eq!(org["revision"], 4);
    assert!(org["collections"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == child && c["name"] == "Renamed papers"));
    let backup = d.path().join("backup");
    run(&library, &["backup-library", backup.to_str().unwrap()]);
    let restored = d.path().join("restored");
    run(
        &library,
        &[
            "restore-backup-new",
            backup.to_str().unwrap(),
            restored.to_str().unwrap(),
        ],
    );
    let restored_org: Value = serde_json::from_str(&run(&restored, &["organization"])).unwrap();
    assert_eq!(restored_org, org);
    let restored_hits: Value =
        serde_json::from_str(&run(&restored, &["saved-search-run", &saved])).unwrap();
    assert!(restored_hits
        .as_array()
        .unwrap()
        .iter()
        .any(|h| h["item_id"] == id));
    let archive = d.path().join("standalone.lit");
    run(&library, &["export", &id, archive.to_str().unwrap()]);
    let standalone = d.path().join("standalone");
    assert_eq!(run(&standalone, &["import", archive.to_str().unwrap()]), id);
    let recovered_unit: Value = serde_json::from_str(&run(&standalone, &["show", &id])).unwrap();
    assert!(recovered_unit["metadata"]["collections"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == &format!("lit-collection:{child}")));
    assert_eq!(
        recovered_unit["metadata"]["extra"][format!("lit.collection.path/{child}")],
        "Research/Empty papers"
    );
    let ris = d.path().join("export.ris");
    fs::write(
        &ris,
        run(&library, &["export-bibliography", "--format", "ris", &id]),
    )
    .unwrap();
    let reimported = d.path().join("bib");
    run(&reimported, &["import-bibliography", ris.to_str().unwrap()]);
    let result = run(&reimported, &["list"]);
    assert!(result.contains("Stable scholarly paper"));
}

#[test]
fn bibliography_child_notes_roundtrip_requires_explicit_export() {
    let d = tempdir().unwrap();
    let lib = d.path().join("library");
    let input = d.path().join("source.ris");
    fs::write(&input, "TY  - JOUR\nTI  - Source with private note\nAU  - Writer, Test\nPY  - 2025\nN1  - synthetic private observation\nER  - \n").unwrap();
    run(&lib, &["import-bibliography", input.to_str().unwrap()]);
    let list = run(&lib, &["list"]);
    let id = list.split_once('\t').unwrap().0;
    let default = run(&lib, &["export-bibliography", "--format", "ris", id]);
    assert!(!default.contains("synthetic private observation"));
    let requested = run(
        &lib,
        &[
            "export-bibliography",
            "--format",
            "ris",
            "--include-notes",
            id,
        ],
    );
    assert!(requested.contains("synthetic private observation"));
    let exported = d.path().join("explicit.ris");
    fs::write(&exported, requested).unwrap();
    let dest = d.path().join("reimport");
    run(&dest, &["import-bibliography", exported.to_str().unwrap()]);
    let result = run(&dest, &["list"]);
    let reimport_id = result.split_once('\t').unwrap().0;
    let output = run(
        &dest,
        &[
            "export-bibliography",
            "--format",
            "csl-json",
            "--include-notes",
            reimport_id,
        ],
    );
    assert!(output.contains("synthetic private observation"));
    let archive = d.path().join("unit.lit");
    run(&dest, &["export", reimport_id, archive.to_str().unwrap()]);
    let recovered = d.path().join("recovered");
    assert_eq!(
        run(&recovered, &["import", archive.to_str().unwrap()]),
        reimport_id
    );
    let restored = run(
        &recovered,
        &[
            "export-bibliography",
            "--format",
            "ris",
            "--include-notes",
            reimport_id,
        ],
    );
    assert!(restored.contains("synthetic private observation"));
}

#[path = "../crates/litshop-sync/tests/support/webdav.rs"]
mod dav_fixture;

#[test]
fn webdav_probe_is_explicit_and_does_not_create_library_or_catalog() {
    let d = tempdir().unwrap();
    let path = d.path().join("not-a-library");
    let server = dav_fixture::Server::start();
    let invoke = |confirm: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_litshop"));
        command
            .arg("--library")
            .arg(&path)
            .args(["dav-probe", "--url", &server.addr]);
        if confirm {
            command.arg("--confirm");
        }
        command.output().unwrap()
    };
    assert!(!invoke(false).status.success());
    assert!(!path.exists());
    assert!(server.state.lock().unwrap().files.is_empty());
    let result = invoke(true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["write_capability_probe_passed"], true);
    assert!(!path.exists());
    let state = server.state.lock().unwrap();
    assert!(state.files.is_empty(), "probe file residue");
    assert!(state
        .puts
        .keys()
        .all(|p| p.contains("lit-sync-capability-probes")));
    drop(state);
    server.state.lock().unwrap().ignore_probe_conditions = true;
    assert!(!invoke(true).status.success());
    assert!(!path.exists());
    assert!(server
        .state
        .lock()
        .unwrap()
        .puts
        .keys()
        .all(|p| p.contains("lit-sync-capability-probes")));
}

#[test]
fn cli_reviewed_organization_merge_combines_independent_changes() {
    let d = tempdir().unwrap();
    let a = d.path().join("a");
    let b = d.path().join("b");
    let server = dav_fixture::Server::start();
    server.state.lock().unwrap().fail_second = false;
    let invoke = |lib: &Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_litshop"))
            .arg("--library")
            .arg(lib)
            .args(args)
            .env("LIT_DAV_URL", &server.addr)
            .env("LIT_DAV_KEY", "4f".repeat(32))
            .env_remove("LIT_DAV_USER")
            .env_remove("LIT_DAV_PASSWORD")
            .output()
            .unwrap()
    };
    let success = |lib: &Path, args: &[&str]| {
        let out = invoke(lib, args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let pa = d.path().join("a-plan.json");
    let pb = d.path().join("b-plan.json");
    let reviewed = d.path().join("reviewed.json");
    let approval = d.path().join("approval.json");
    let aplan = pa.to_str().unwrap();
    let bplan = pb.to_str().unwrap();
    let review = reviewed.to_str().unwrap();
    let proof = approval.to_str().unwrap();
    success(&a, &["collection-create", "0", "Shared base"]);
    fs::write(&pa, success(&a, &["sync-preview"])).unwrap();
    success(&a, &["sync-execute", aplan, "--confirm"]);
    fs::write(&pb, success(&b, &["sync-preview"])).unwrap();
    success(
        &b,
        &[
            "sync-execute",
            bplan,
            "--organization-choice",
            "remote",
            "--confirm",
        ],
    );
    success(&a, &["collection-create", "1", "A independent folder"]);
    success(&b, &["collection-create", "1", "B independent folder"]);
    fs::write(&pa, success(&a, &["sync-preview"])).unwrap();
    success(&a, &["sync-execute", aplan, "--confirm"]);
    fs::write(&pb, success(&b, &["sync-preview"])).unwrap();
    assert!(
        !invoke(&a, &["sync-organization-preview", bplan])
            .status
            .success(),
        "cross-library preview"
    );
    let merged = success(&b, &["sync-organization-preview", bplan]);
    let review_value: Value = serde_json::from_str(&merged).unwrap();
    assert!(review_value["conflicts"].as_array().unwrap().is_empty());
    assert!(
        review_value["candidate"]["collections"]
            .as_array()
            .unwrap()
            .len()
            == 3
    );
    fs::write(&reviewed, merged).unwrap();
    assert!(
        !invoke(&b, &["sync-organization-approve", bplan, review])
            .status
            .success(),
        "missing consent"
    );
    fs::write(
        &approval,
        success(
            &b,
            &["sync-organization-approve", bplan, review, "--confirm"],
        ),
    )
    .unwrap();
    success(
        &b,
        &[
            "sync-execute",
            bplan,
            "--organization-merge",
            proof,
            "--confirm",
        ],
    );
    fs::write(&pa, success(&a, &["sync-preview"])).unwrap();
    success(&a, &["sync-execute", aplan, "--confirm"]);
    let ao: Value = serde_json::from_str(&success(&a, &["organization"])).unwrap();
    let bo: Value = serde_json::from_str(&success(&b, &["organization"])).unwrap();
    assert_eq!(ao["collections"], bo["collections"]);
    assert_eq!(ao["collections"], review_value["candidate"]["collections"]);
}

/// Actual native PDFium re-extraction from only remote V2 unit/control heads.
#[test]
#[ignore = "requires trusted actual PDFium runtime in LIT_PDFIUM_PATH"]
fn cli_remote_only_recovery_reextracts_pdf_fulltext() {
    let temp = tempdir().unwrap();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    let server = dav_fixture::Server::start();
    server.state.lock().unwrap().fail_second = false;
    server.state.lock().unwrap().clean_listing = true;
    let pdfium = std::env::var("LIT_PDFIUM_PATH").expect("set trusted PDFium runtime");
    let pdf = temp.path().join("original.pdf");
    let stream = b"BT /F1 14 Tf 20 100 Td (pdffulltextrecover) Tj ET\n";
    let mut content = format!("<< /Length {} >>\nstream\n", stream.len()).into_bytes();
    content.extend_from_slice(stream);
    content.extend_from_slice(b"endstream");
    let objects=vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 250 150] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        content,
    ];
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        bytes.extend_from_slice(obj);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for off in offsets {
        bytes.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(
        format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    fs::write(&pdf, &bytes).unwrap();
    let invoke = |lib: &Path, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_litshop"))
            .arg("--library")
            .arg(lib)
            .args(args)
            .env("LIT_DAV_URL", &server.addr)
            .env("LIT_DAV_KEY", "66".repeat(32))
            .env_remove("LIT_DAV_USER")
            .env_remove("LIT_DAV_PASSWORD")
            .env("LIT_PDFIUM_PATH", &pdfium)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let id = invoke(&a, &["new", "Source PDF metadata"]);
    invoke(&a, &["attach", &id, pdf.to_str().unwrap()]);
    let org = invoke(&a, &["collection-create", "0", "Empty preserved"]);
    assert!(!org.is_empty());
    let manifest: Value = serde_json::from_str(&invoke(&a, &["show", &id])).unwrap();
    let aid = manifest["attachments"][0]["id"].as_str().unwrap();
    // Deliberately index local original only; derived SQLite/page-cache never
    // appears in remote authoritative unit inventory.
    invoke(&a, &["pdf-index", &id, aid]);
    let plan = temp.path().join("plan.json");
    fs::write(&plan, invoke(&a, &["sync-preview"])).unwrap();
    invoke(&a, &["sync-execute", plan.to_str().unwrap(), "--confirm"]);
    server
        .state
        .lock()
        .unwrap()
        .files
        .retain(|p, _| !p.starts_with("/catalog/"));
    // No previous local database, cache or device identity.
    let restored: Value = serde_json::from_str(&invoke(
        &b,
        &["dav-recover-all", "--execute", "--pdfium", &pdfium],
    ))
    .unwrap();
    assert_eq!(restored["complete_discovered_index"], true);
    assert_eq!(restored["fulltext"]["indexed_pages"], 1);
    let query = temp.path().join("query.json");
    put_json(
        &query,
        &json!({"text":"pdffulltextrecover","kinds":["pdf_page"]}),
    );
    let after: Value =
        serde_json::from_str(&invoke(&b, &["search-advanced", query.to_str().unwrap()])).unwrap();
    assert!(after
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["item_id"] == id && v["page"] == 1));
    assert_eq!(
        manifest,
        serde_json::from_str::<Value>(&invoke(&b, &["show", &id])).unwrap()
    );
    let native = litshop_core::Library::open(&b).unwrap();
    assert!(native.is_unit_packed(&id).unwrap());
    assert_eq!(
        fs::read(native.verified_attachment_path(&id, aid).unwrap()).unwrap(),
        bytes
    );
    native.verify_index().unwrap();
    eprintln!("Actual PDFium full text restored from independent native packed units; remote catalog removed; original bytes exact.");
}
