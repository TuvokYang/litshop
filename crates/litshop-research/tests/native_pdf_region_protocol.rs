//! Real pinned PDFium extraction, ACP stdio and strict XML on an isolated
//! two-page fixture containing distinct text columns and a raster-only page.
#![cfg(unix)]
use anyhow::{bail, ensure, Context, Result};
use litshop_core::{Library, Metadata};
use litshop_plugins::{
    acp::{AcpClient, AcpConfig, AcpNativeTools, AcpSessionSetup},
    agent_profiles::AgentProfile,
    pdf_region_wire::TOOL,
    research_xml::{encode_tool_result, parse_tool_call},
};
use litshop_research::{ResearchHost, ResearchScopeRequest, ResearchSessionLease};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};

fn pdf() -> Vec<u8> {
    let page1 =
        "BT /F1 10 Tf 10 70 Td (LEFT_ALPHA) Tj ET\nBT /F1 10 Tf 120 70 Td (RIGHT_BETA) Tj ET\n";
    let page2 = "q 140 0 0 70 30 15 cm /Im0 Do Q\n";
    let raster = "00ff80ff>\n";
    let stream = |raw: &str| format!("<< /Length {} >>\nstream\n{}endstream", raw.len(), raw);
    let objects=[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        stream(page1),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /XObject << /Im0 8 0 R >> >> /Contents 7 0 R >>".into(),
        stream(page2),
        format!("<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /ASCIIHexDecode /Length {} >>\nstream\n{}endstream",raster.len(),raster),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, obj).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 9\n0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size 9 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}
fn frame(args: &Value) -> String {
    let encoded = args
        .to_string()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    format!(
        "<tool_call name=\"{TOOL}\" id=\"region-1\"><arguments>{encoded}</arguments></tool_call>"
    )
}
#[test]
#[ignore = "requires official pinned PDFium branch 8179 dynamic library; run explicitly with LIT_PDFIUM_PATH"]
fn actual_pdf_region_native_xml_exact_columns_raster_and_scope() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("library");
    let mut library = Library::open(&root)?;
    let collection = library.create_collection(0, "Evidence", None)?;
    let key = litshop_core::collection_membership_key(&collection)?;
    let a = library.create_with_metadata(
        "First",
        Metadata {
            collections: vec![key.clone()],
            ..Default::default()
        },
    )?;
    let b = library.create("Outside")?;
    let bytes = pdf();
    let file = tmp.path().join("columns.pdf");
    std::fs::write(&file, &bytes)?;
    library.add_attachment(&a, &file)?;
    library.add_attachment(&b, &file)?;
    let manifest = library.load(&a)?;
    let m_b = library.load(&b)?;
    let attachment = &manifest.attachments[0];
    let other = &m_b.attachments[0];
    let left = json!({"id":a,"expected_revision":manifest.revision,"attachment_id":attachment.id,"version":attachment.version,
        "sha256":attachment.sha256,"page":1,"rect_ppm":[0,0,500000,500000]});
    let mut right = left.clone();
    right["rect_ppm"] = json!([500000, 0, 1000000, 500000]);
    let mut raster = left.clone();
    raster["page"] = json!(2);
    raster["rect_ppm"] = json!([0, 0, 1000000, 1000000]);
    let mut denied = left.clone();
    denied["id"] = json!(b);
    denied["expected_revision"] = json!(m_b.revision);
    denied["attachment_id"] = json!(other.id);
    denied["sha256"] = json!(other.sha256);
    denied["version"] = json!(other.version);
    let host = ResearchHost::new(root.clone(), |_| bail!("read-only PDF region fixture"))?;
    let scoped = ResearchScopeRequest::SelectedItems {
        ids: BTreeSet::from([a.clone()]),
    };
    let old = host.issue(host.prepare_scoped(false, "legacy", scoped.clone())?, true)?;
    assert!(!old.tool_names().contains(&TOOL.to_owned()) && old.call_tool(TOOL, &left).is_err());
    assert!(
        !AgentProfile::new("default".into(), tmp.path().join("peer"))?
            .tool_ceiling()
            .contains(TOOL)
    );
    let tools = BTreeSet::from([TOOL.to_owned()]);
    let limited = host.issue(
        host.prepare_restricted(false, "actual PDF region", Some(scoped), &tools)?,
        true,
    )?;
    let lease = Arc::new(ResearchSessionLease::new(Some(limited), None)?);
    let l = lease.call_tool(TOOL, &left)?;
    let r = lease.call_tool(TOOL, &right)?;
    let scan = lease.call_tool(TOOL, &raster)?;
    // The pinned selector can insert a line separator around a glyph
    // whose tight bounds lie on a distinct visual baseline (e.g. '_').
    // Compare exact native text and geometry, not a guessed reading order.
    let engine = litshop_pdf::PdfEngine::bind_with_cache_bytes(None, 0)?;
    for (value, args, word) in [(&l, &left, "LEFT_ALPHA"), (&r, &right, "RIGHT_BETA")] {
        let parsed = litshop_plugins::pdf_region_wire::parse(args)?;
        let rect = parsed
            .rect_ppm
            .map(|n| (n as f64 / litshop_plugins::pdf_region_wire::PPM as f64) as f32);
        let actual = engine.select_text_region(&file, parsed.page, rect)?;
        let expected = actual.quote.as_deref().context("fixture glyph text")?;
        let actual_text = value["text"].as_str().context("tool glyph text")?;
        assert_eq!(actual_text, expected);
        // Independently verify all and only the intended glyphs, regardless
        // of native separator whitespace, and no raw outside-column quote.
        assert_eq!(
            actual_text
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>(),
            word
        );
        assert_eq!(
            value["selected_glyph_rects"],
            serde_json::to_value(actual.effective_rects())?
        );
        assert_eq!(value["selection"], *args);
        assert_eq!(value["page_count"], 2);
        assert_eq!(value["verified_original"], true);
        assert!(value["extractor"]
            .as_str()
            .unwrap()
            .starts_with("pdfium-8179:sha256:"));
        assert_eq!(
            value["text_sha256"],
            format!("{:x}", Sha256::digest(expected.as_bytes()))
        );
        assert_eq!(value["whole_page_coverage_claimed"], false);
        assert_eq!(value["visual_fidelity_verified"], false);
        assert!(!value["selected_glyph_rects"].as_array().unwrap().is_empty());
        let encoded = value.to_string();
        assert!(
            !encoded.contains("prefix")
                && !encoded.contains("suffix")
                && !encoded.contains("relative_path")
        );
        assert!(!encoded.contains(if word == "LEFT_ALPHA" {
            "RIGHT_BETA"
        } else {
            "LEFT_ALPHA"
        }));
    }
    assert_eq!(scan["status"], "native_text_unavailable_in_region");
    assert_eq!(scan["selected_text_available"], false);
    assert!(
        scan["text"].is_null()
            && scan["text_sha256"].is_null()
            && scan["selected_glyph_rects"].as_array().unwrap().is_empty()
    );
    assert_eq!(scan["visual_review_needed_for_missing_text"], true);
    assert_eq!(scan["ocr_performed"], false);
    assert_eq!(scan["verified_original"], true);
    let dispatcher = lease.clone();
    let guard = lease.clone();
    let native = AcpNativeTools::new_guarded(
        lease.tool_definitions().to_vec(),
        move |name, args, current| dispatcher.call_tool_guarded(name, args, current),
    )?;
    let python = std::env::var_os("LIT_ACP_REFERENCE_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_pdf_region_agent.py");
    let mut cfg = AcpConfig::new(
        python,
        vec!["-B".into(), fixture.to_string_lossy().into_owned()],
    );
    cfg.trusted_external_process = true;
    cfg.timeout = Duration::from_secs(30);
    let mut client = AcpClient::spawn(cfg)?;
    client.initialize()?;
    client.set_session_setup(
        AcpSessionSetup::new(Some(native), Some("Synthetic two-column PDF region".into()))?
            .with_session_authority_guard(move || guard.authorized()),
    )?;
    let session = client.new_session()?;
    ensure!(client.prompt(&session,&json!({"left":left,"right":right,"raster":raster,"denied":denied,"expected":[l,r,scan]}).to_string())?.text.contains("OWNED_PDF_REGION_VERIFIED"),"actual ACP region fixture failed");
    for (args, expected) in [(&left, &l), (&right, &r), (&raster, &scan)] {
        let call = parse_tool_call(&frame(args), &[TOOL])?.context("XML call missing")?;
        assert_eq!(&lease.call_tool(&call.name, &call.arguments)?, expected);
        assert!(encode_tool_result(&call, expected)?.contains("untrusted_json"));
    }
    assert!(lease.call_tool(TOOL, &denied).is_err());
    let mut invalid = left.clone();
    invalid["rect_ppm"] = json!([0, 0, 1_000_001, 1]);
    assert!(parse_tool_call(&frame(&invalid), &[TOOL]).is_err());
    assert!(lease.call_tool(TOOL, &invalid).is_err());
    assert!(parse_tool_call(
        &frame(&left).replace("&quot;page&quot;:", "&quot;page&quot;:1,&quot;page&quot;:"),
        &[TOOL]
    )
    .is_err());
    let collection_lease = host.issue(
        host.prepare_restricted(
            false,
            "live collection",
            Some(ResearchScopeRequest::Collections {
                keys: BTreeSet::from([key]),
            }),
            &tools,
        )?,
        true,
    )?;
    assert_eq!(collection_lease.call_tool(TOOL, &left)?, l);
    assert!(collection_lease.call_tool(TOOL, &denied).is_err());
    let stored = root.join("units").join(&a).join(&attachment.relative_path);
    let mut corrupt = bytes.clone();
    let last = corrupt.len() - 3;
    corrupt[last] ^= 1;
    std::fs::write(&stored, &corrupt)?;
    assert!(
        lease.call_tool(TOOL, &left).is_err() && collection_lease.call_tool(TOOL, &left).is_err()
    );
    std::fs::write(&stored, &bytes)?;
    assert_eq!(lease.call_tool(TOOL, &left)?, l);
    assert_eq!(library.load(&a)?, manifest);
    library.set_collection_membership(&a, manifest.revision, &collection, false)?;
    assert!(lease.call_tool(TOOL, &left).is_err());
    let mut latest = left.clone();
    latest["expected_revision"] = json!(library.load(&a)?.revision);
    assert!(collection_lease.call_tool(TOOL, &latest).is_err());
    assert_eq!(lease.call_tool(TOOL, &latest)?["text"], l["text"]);
    lease.revoke()?;
    assert!(lease.call_tool(TOOL, &latest).is_err());
    Ok(())
}
