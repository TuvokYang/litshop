//! Valid original >64 MiB; actual pinned PDFium region/page extraction,
//! native ACP/stdout and strict XML, local authority/tamper/cleanup tests.
#![cfg(unix)]
use anyhow::{bail, ensure, Context, Result};
use litshop_core::{Library, LibraryReader};
use litshop_plugins::{
    acp::{AcpClient, AcpConfig, AcpNativeTools, AcpSessionSetup},
    research_xml::{encode_tool_result, parse_tool_call},
};
use litshop_research::{ResearchHost, ResearchScopeRequest, ResearchSessionLease};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

const PAD: u64 = 65 * 1024 * 1024;
/// Write a structurally valid PDF with a bounded unused stream large enough
/// to cross the former original parse limit. The selected page is authentic,
/// not padded/truncated text or a malformed file.
fn large_pdf(path: &Path) -> Result<u64> {
    let mut f = File::create(path)?;
    f.write_all(b"%PDF-1.4\n")?;
    let page = "BT /F1 12 Tf 20 60 Td (Large exact source) Tj ET\n";
    let objs=[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{}endstream",page.len(),page),
    ];
    let mut offsets = Vec::new();
    for (i, obj) in objs.iter().enumerate() {
        offsets.push(f.stream_position()?);
        write!(f, "{} 0 obj\n{}\nendobj\n", i + 1, obj)?;
    }
    offsets.push(f.stream_position()?);
    write!(f, "6 0 obj\n<< /Length {PAD} >>\nstream\n")?;
    let padding_start = f.stream_position()?;
    let chunk = [b'X'; 64 * 1024];
    for _ in 0..PAD / chunk.len() as u64 {
        f.write_all(&chunk)?;
    }
    f.write_all(b"\nendstream\nendobj\n")?;
    let xref = f.stream_position()?;
    f.write_all(b"xref\n0 7\n0000000000 65535 f \n")?;
    for off in offsets {
        writeln!(f, "{off:010} 00000 n ")?;
    }
    write!(
        f,
        "trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    )?;
    f.sync_all()?;
    Ok(padding_start + PAD / 2)
}
fn frame(name: &str, args: &Value) -> String {
    let body = args
        .to_string()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    format!("<tool_call name=\"{name}\" id=\"large-1\"><arguments>{body}</arguments></tool_call>")
}
#[test]
#[ignore = "requires actual pinned PDFium 8179 library and bounded temporary disk"]
fn actual_large_original_pdf_native_xml_exact_page_region_and_tamper() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("library");
    let file = temp.path().join("large.pdf");
    let tamper_offset = large_pdf(&file)?;
    let size = fs::metadata(&file)?.len();
    ensure!(
        size > 64 * 1024 * 1024 && size < litshop_core::MAX_AGENT_PDF_ORIGINAL,
        "fixture exceeds former cap"
    );
    let mut lib = Library::open(&root)?;
    let id = lib.create("Large verified PDF")?;
    lib.add_attachment(&id, &file)?;
    let m = lib.load(&id)?;
    let a = &m.attachments[0];
    let other = lib.create("Excluded unit")?;
    let reader = LibraryReader::open(&root)?;
    let base = json!({"id":id,"expected_revision":m.revision,"attachment_id":a.id,"version":a.version,"sha256":a.sha256});
    // Core stage is owner-local, exactly one 65 MiB original, no returned
    // persisted path/index file. Drop deletes both file and directory.
    let stage = reader.stage_agent_pdf_original_exact(
        &id,
        m.revision,
        &a.id,
        a.version,
        &a.sha256,
        None,
        None,
        None,
        &|| true,
    )?;
    assert_eq!(stage.proof.manifest, m);
    assert_eq!(fs::metadata(stage.path())?.len(), size);
    assert!(fs::metadata(stage.path())?.permissions().readonly());
    let stage_path = stage.path().to_owned();
    let directory = stage_path.parent().unwrap().to_owned();
    assert!(!stage_path.starts_with(&root));
    stage.check(&|| true)?;
    assert_eq!(
        reader.verify_agent_pdf_original_exact(
            &id,
            m.revision,
            &a.id,
            a.version,
            &a.sha256,
            None,
            None,
            None,
            &|| true
        )?,
        stage.proof
    );
    drop(stage);
    assert!(!stage_path.exists() && !directory.exists());
    let ticks = AtomicUsize::new(0);
    assert!(reader
        .stage_agent_pdf_original_exact(
            &id,
            m.revision,
            &a.id,
            a.version,
            &a.sha256,
            None,
            None,
            None,
            &|| ticks.fetch_add(1, Ordering::Relaxed) < 12
        )
        .is_err());
    assert!(ticks.load(Ordering::Relaxed) >= 12);
    let host = ResearchHost::new(root.clone(), |_| bail!("readonly large PDF fixture"))?;
    let tools = BTreeSet::from([
        "get_attachment_info".into(),
        "get_attachment_excerpt".into(),
        "find_attachment_text".into(),
        "read_pdf_region".into(),
    ]);
    let scope = ResearchScopeRequest::SelectedItems {
        ids: BTreeSet::from([id.clone()]),
    };
    let lease = Arc::new(ResearchSessionLease::new(
        Some(host.issue(
            host.prepare_restricted(false, "large PDF owned", Some(scope), &tools)?,
            true,
        )?),
        None,
    )?);
    let info = lease.call_tool("get_attachment_info", &base)?;
    assert_eq!(info["source_bytes"], size);
    assert_eq!(info["verified_original"], true);
    assert_eq!(info["total_segments"], 1);
    let mut page = base.clone();
    page["segment"] = json!(1);
    page["offset"] = json!(0);
    page["length"] = json!(128);
    let p = lease.call_tool("get_attachment_excerpt", &page)?;
    assert_eq!(p["source_bytes"], size);
    assert_eq!(p["location"]["page"], 1);
    assert!(p["text"].as_str().unwrap().contains("Large exact source"));
    let mut region = base.clone();
    region["page"] = json!(1);
    region["rect_ppm"] = json!([0, 0, 1000000, 1000000]);
    let r = lease.call_tool("read_pdf_region", &region)?;
    assert_eq!(r["source_bytes"], size);
    assert_eq!(r["verified_original"], true);
    assert_eq!(r["whole_page_coverage_claimed"], false);
    assert_eq!(
        r["text"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .collect::<String>(),
        "Largeexactsource"
    );
    let mut find = base.clone();
    find["segment"] = json!(1);
    find["offset"] = json!(0);
    find["query"] = json!("exact");
    find["scan_bytes"] = json!(256);
    let f = lease.call_tool("find_attachment_text", &find)?;
    assert_eq!(f["matches"].as_array().unwrap().len(), 1);
    let dispatcher = lease.clone();
    let guard = lease.clone();
    let native = AcpNativeTools::new_guarded(
        lease.tool_definitions().to_vec(),
        move |name, args, current| dispatcher.call_tool_guarded(name, args, current),
    )?;
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_large_pdf_agent.py");
    let python = std::env::var_os("LIT_ACP_REFERENCE_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
    let mut config = AcpConfig::new(
        python,
        vec!["-B".into(), fixture.to_string_lossy().into_owned()],
    );
    config.trusted_external_process = true;
    config.timeout = Duration::from_secs(180);
    let mut client = AcpClient::spawn(config)?;
    client.initialize()?;
    client.set_session_setup(
        AcpSessionSetup::new(Some(native), Some("Large synthetic original PDF".into()))?
            .with_session_authority_guard(move || guard.authorized()),
    )?;
    let session = client.new_session()?;
    let mut denied = page.clone();
    denied["id"] = json!(other);
    ensure!(client.prompt(&session,&json!({"page":page,"region":region,"page_result":p,"region_result":r,"denied":denied}).to_string())?.text.contains("LARGE_PDF_NATIVE_VERIFIED"),"actual native large PDF fixture failed");
    let allowed = lease
        .tool_names()
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    for (name, args, result) in [
        ("get_attachment_excerpt", &page, &p),
        ("read_pdf_region", &region, &r),
    ] {
        let call = parse_tool_call(&frame(name, args), &allowed)?.context("XML frame missing")?;
        let actual = lease.call_tool(&call.name, &call.arguments)?;
        assert_eq!(&actual, result);
        assert!(encode_tool_result(&call, &actual)?.contains("untrusted_json"));
        assert!(
            !actual.to_string().contains("relative_path")
                && !actual.to_string().contains("litshop-pdf-evidence-")
        );
    }
    // Tamper unused bytes, preserving size and mtime: no location-only hash.
    let stored = root.join("units").join(&id).join(&a.relative_path);
    let before = fs::metadata(&stored)?.modified()?;
    let mut file = OpenOptions::new().read(true).write(true).open(&stored)?;
    file.seek(SeekFrom::Start(tamper_offset))?;
    let mut original = [0; 1];
    file.read_exact(&mut original)?;
    file.seek(SeekFrom::Start(tamper_offset))?;
    file.write_all(&[original[0] ^ 1])?;
    file.sync_all()?;
    file.set_times(fs::FileTimes::new().set_modified(before))?;
    drop(file);
    assert!(
        lease.call_tool("get_attachment_excerpt", &page).is_err()
            && lease.call_tool("read_pdf_region", &region).is_err()
    );
    let mut file = OpenOptions::new().write(true).open(&stored)?;
    file.seek(SeekFrom::Start(tamper_offset))?;
    file.write_all(&original)?;
    file.sync_all()?;
    drop(file);
    assert_eq!(lease.call_tool("get_attachment_excerpt", &page)?, p);
    assert_eq!(lib.load(&id)?, m);
    lease.revoke()?;
    assert!(lease.call_tool("read_pdf_region", &region).is_err());
    Ok(())
}
