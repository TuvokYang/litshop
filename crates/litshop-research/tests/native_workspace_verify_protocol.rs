//! Owned synthetic transaction journal + actual Native ACP/strict XML.
//! Digest-only proof, no arbitrary file/read/write/process/network capability.
#![cfg(target_os = "linux")]
use anyhow::{ensure, Context, Result};
use litshop_core::Library;
use litshop_plugins::{
    acp::{AcpClient, AcpConfig, AcpNativeTools, AcpSessionSetup},
    agent_profiles::AgentProfile,
    research_xml::{encode_tool_result, parse_tool_call},
};
use litshop_research::{
    study_project::StudyProject, study_tools::StudyToolReview,
    study_workspace_tools::StudyWorkspaceToolReview, ResearchSessionLease,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

const TOOL: &str = "verify_workspace_artifact";
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}
fn frame(args: &Value) -> String {
    let body = args
        .to_string()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    format!("<tool_call name=\"{TOOL}\" id=\"artifact-digest-1\"><arguments>{body}</arguments></tool_call>")
}
fn verify_lease(project: &StudyProject) -> Result<Arc<ResearchSessionLease>> {
    let scoped =
        StudyToolReview::prepare_scope_only(project, "artifact verification")?.approve(true)?;
    let workspace =
        StudyWorkspaceToolReview::prepare(project, "artifact verification", &names(&[TOOL]))?
            .approve(true, |_| {
                panic!("digest-only verification never requests writes")
            })?;
    Ok(Arc::new(ResearchSessionLease::with_workspace(
        None,
        Some(scoped),
        Some(workspace),
    )?))
}
#[test]
fn actual_native_xml_artifact_receipt_current_retained_scope_tamper_and_revoke() -> Result<()> {
    // The Linux confined backend refuses tmpfs/overlay as workspace roots.
    let temp = tempfile::tempdir_in(std::env::current_dir()?)?;
    let root = temp.path().join("library");
    let _lib = Library::open(&root)?;
    let project = StudyProject::create(
        &temp.path().join("projects"),
        &root,
        "Owned verification",
        "",
    )?;
    let foreign = StudyProject::create(&temp.path().join("projects"), &root, "Other project", "")?;
    let mut previous = vec![b'p'; 128 * 1024];
    previous[..14].copy_from_slice(b"PRIVATE_BEFORE");
    let current = "PRIVATE_AFTER";
    let prior_sha = sha(&previous);
    let current_sha = sha(current.as_bytes());
    fs::write(project.workspace().join("artifact.dat"), &previous)?;
    let writer = StudyWorkspaceToolReview::prepare(
        &project,
        "owner seed synthetic fixture",
        &names(&["write_workspace_file", "restore_workspace_file"]),
    )?
    .approve(true, |_| Ok(true))?;
    let replaced=writer.call_tool("write_workspace_file",&json!({"path":"artifact.dat","expected_sha256":prior_sha,"encoding":"utf8","data":current}))?;
    let receipt = replaced["receipt"]["id"]
        .as_str()
        .context("replace receipt")?
        .to_owned();
    let restored = writer.call_tool(
        "restore_workspace_file",
        &json!({"receipt_id":receipt,"path":"recovered.dat","expected_sha256":prior_sha}),
    )?;
    let restore_id = restored["receipt"]["id"]
        .as_str()
        .context("restore receipt")?
        .to_owned();
    drop(writer);
    let other_writer = StudyWorkspaceToolReview::prepare(
        &foreign,
        "owner seed foreign synthetic fixture",
        &names(&["write_workspace_file"]),
    )?
    .approve(true, |_| Ok(true))?;
    let other=other_writer.call_tool("write_workspace_file",&json!({"path":"artifact.dat","expected_sha256":"missing","encoding":"utf8","data":current}))?;
    let foreign_receipt = other["receipt"]["id"]
        .as_str()
        .context("foreign receipt")?
        .to_owned();
    drop(other_writer);
    // Old exact read-only permissions do not acquire verification implicitly.
    let old = StudyWorkspaceToolReview::prepare(
        &project,
        "old",
        &names(&["read_workspace_file", "list_workspace_transactions"]),
    )?
    .approve(true, |_| Ok(false))?;
    let args = json!({"receipt_id":receipt,"path":"artifact.dat","expected_sha256":current_sha,"expected_previous_sha256":prior_sha});
    assert!(old.call_tool(TOOL, &args).is_err());
    drop(old);
    assert!(
        !AgentProfile::new("default".into(), temp.path().join("peer"))?
            .tool_ceiling()
            .contains(TOOL)
    );
    let lease = verify_lease(&project)?;
    assert_eq!(lease.tool_names(), [TOOL]);
    let value = lease.call_tool(TOOL, &args)?;
    assert_eq!(value["project_id"], project.snapshot()?.id);
    assert_eq!(value["generation"], project.snapshot()?.generation);
    assert_eq!(value["path"], "artifact.dat");
    assert_eq!(value["receipt_id"], receipt);
    assert_eq!(value["kind"], "replace");
    assert_eq!(value["committed_receipt_verified"], true);
    assert_eq!(value["current_digest_verified"], true);
    assert_eq!(value["current_bytes"], current.len());
    assert_eq!(value["current_sha256"], current_sha);
    assert_eq!(value["previous_digest_verified"], true);
    assert_eq!(value["previous_bytes"], previous.len());
    assert_eq!(value["previous_sha256"], prior_sha);
    assert_eq!(value["execution_verified"], false);
    assert_eq!(value["scientific_validity_verified"], false);
    assert_eq!(value["restore_lineage_verified"], false);
    let encoded = value.to_string();
    assert!(
        !encoded.contains("PRIVATE_")
            && !encoded.contains(".litshop-workspace")
            && !encoded.contains(&project.workspace().to_string_lossy().to_string())
    );
    assert!(value.get("data").is_none() && value.get("bytes").is_none());
    let mut no_prior = args.clone();
    no_prior
        .as_object_mut()
        .unwrap()
        .remove("expected_previous_sha256");
    assert_eq!(lease.call_tool(TOOL, &no_prior)?, value);
    let restore_args =
        json!({"receipt_id":restore_id,"path":"recovered.dat","expected_sha256":prior_sha});
    let restore = lease.call_tool(TOOL, &restore_args)?;
    assert_eq!(restore["kind"], "restore");
    assert_eq!(restore["current_bytes"], previous.len());
    assert_eq!(restore["current_digest_verified"], true);
    assert_eq!(restore["previous_digest_verified"], false);
    assert_eq!(restore["restore_lineage_verified"], false);
    assert!(restore["previous_sha256"].is_null());
    let mut denied = args.clone();
    denied["receipt_id"] = json!(foreign_receipt);
    assert!(lease.call_tool(TOOL, &denied).is_err());
    assert!(lease
        .call_tool("read_workspace_file", &json!({"path":"artifact.dat"}))
        .is_err());
    assert!(lease
        .call_tool("list_workspace_transactions", &json!({}))
        .is_err());
    let dispatcher = lease.clone();
    let guard = lease.clone();
    let native = AcpNativeTools::new_guarded(
        lease.tool_definitions().to_vec(),
        move |name, args, current| dispatcher.call_tool_guarded(name, args, current),
    )?;
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/owned_workspace_verify_agent.py");
    let python = std::env::var_os("LIT_ACP_REFERENCE_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
    let mut config = AcpConfig::new(
        python,
        vec!["-B".into(), fixture.to_string_lossy().into_owned()],
    );
    config.trusted_external_process = true;
    config.timeout = Duration::from_secs(30);
    let mut client = AcpClient::spawn(config)?;
    client.initialize()?;
    client.set_session_setup(
        AcpSessionSetup::new(Some(native), Some("Owned digest-only verification".into()))?
            .with_session_authority_guard(move || guard.authorized()),
    )?;
    let session = client.new_session()?;
    ensure!(client.prompt(&session,&json!({"args":args,"expected":value,"restore_args":restore_args,"restore":restore,"foreign":denied}).to_string())?.text.contains("WORKSPACE_ARTIFACT_VERIFIED"),"actual native verification fixture failed");
    for (args, expected) in [(&args, &value), (&restore_args, &restore)] {
        let call = parse_tool_call(&frame(args), &[TOOL])?.context("XML call missing")?;
        assert_eq!(&lease.call_tool(&call.name, &call.arguments)?, expected);
        assert!(encode_tool_result(&call, expected)?.contains("untrusted_json"));
    }
    let mut malformed = args.clone();
    malformed["path"] = json!("../library");
    assert!(
        parse_tool_call(&frame(&malformed), &[TOOL]).is_err()
            && lease.call_tool(TOOL, &malformed).is_err()
    );
    assert!(parse_tool_call(
        &frame(&args).replace(
            "&quot;path&quot;:",
            "&quot;path&quot;:&quot;artifact.dat&quot;,&quot;path&quot;:"
        ),
        &[TOOL]
    )
    .is_err());
    let mut wrong = args.clone();
    wrong["expected_previous_sha256"] = json!("0".repeat(64));
    assert!(lease.call_tool(TOOL, &wrong).is_err());
    let mut restore_invalid = restore_args.clone();
    restore_invalid["expected_previous_sha256"] = json!(prior_sha);
    assert!(lease.call_tool(TOOL, &restore_invalid).is_err());
    // Tamper retained bytes and current bytes independently. A matching
    // current file alone is not enough for a successful replacement proof.
    let retained = project
        .workspace()
        .join(".litshop-workspace")
        .join("transactions")
        .join(&receipt)
        .join("content");
    assert_eq!(fs::read(&retained)?, previous);
    let mut tamper = previous.clone();
    tamper[100_000] ^= 1;
    fs::write(&retained, tamper)?;
    assert!(lease.call_tool(TOOL, &args).is_err());
    fs::write(&retained, &previous)?;
    assert_eq!(lease.call_tool(TOOL, &args)?, value);
    fs::write(project.workspace().join("artifact.dat"), "PRIVATE_WRONG")?;
    assert!(lease.call_tool(TOOL, &args).is_err());
    fs::write(project.workspace().join("artifact.dat"), current)?;
    assert_eq!(lease.call_tool(TOOL, &args)?, value);
    // Marker missing/mismatched fails closed; do not accept an intent alone.
    let marker = retained.parent().unwrap().join("committed.json");
    let saved = fs::read(&marker)?;
    fs::remove_file(&marker)?;
    assert!(lease.call_tool(TOOL, &args).is_err());
    fs::write(&marker, &saved)?;
    assert_eq!(lease.call_tool(TOOL, &args)?, value);
    let count = AtomicUsize::new(0);
    assert!(lease
        .call_tool_guarded(TOOL, &args, &|| count.fetch_add(1, Ordering::Relaxed) < 7)
        .is_err());
    assert_eq!(
        fs::read(project.workspace().join("artifact.dat"))?,
        current.as_bytes()
    );
    assert_eq!(fs::read(&retained)?, previous);
    lease.revoke()?;
    assert!(lease.call_tool(TOOL, &args).is_err());
    drop(client);
    drop(lease);
    let latest = verify_lease(&project)?;
    let generation = project.snapshot()?.generation;
    project.update_metadata(generation, "Changed scope", "")?;
    assert!(latest.call_tool(TOOL, &args).is_err());
    Ok(())
}
