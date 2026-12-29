//! Exact paginated child descriptors. Text bodies and filesystem resources
//! are never embedded; use existing verified excerpt tools for text.
use anyhow::{ensure, Context, Result};
use litshop_core::UnitManifest;
use serde_json::{json, Value};
const BUDGET: usize = 128 * 1024;
pub(crate) fn list(manifest: &UnitManifest, args: &Value) -> Result<Value> {
    let kind = args["kind"].as_str().context("child kind")?;
    let offset = usize::try_from(args["offset"].as_u64().context("child offset")?)?;
    let limit = usize::try_from(args["limit"].as_u64().context("child limit")?)?;
    let total = match kind {
        "notes" => manifest.notes.len(),
        "annotations" => manifest.annotations.len(),
        "attachments" => manifest.attachments.len(),
        _ => anyhow::bail!("unsupported child kind"),
    };
    ensure!(offset <= total, "child page offset exceeds current count");
    let mut entries = Vec::new();
    let mut bytes = 0usize;
    for i in offset..offset.saturating_add(limit).min(total) {
        let item = match kind {
            "notes" => {
                let n = &manifest.notes[i];
                json!({"id":n.id,"sha256":n.sha256,"text_bytes":n.size,"structured":n.document.is_some(),"resource_count":n.resources.len(),"evidence_bound":n.evidence.is_some(),"plain_editable":n.document.is_none()&&n.resources.is_empty()&&n.evidence.is_none()&&n.size<=65536})
            }
            "annotations" => {
                let a = &manifest.annotations[i];
                let source = manifest
                    .attachments
                    .iter()
                    .find(|s| s.id == a.attachment_id && s.version == a.attachment_version)
                    .context("annotation attachment missing")?;
                json!({"id":a.id,"sha256":a.sha256,"kind":a.kind,"text_bytes":a.text.len(),"comment_bytes":a.comment.len(),"page":a.page,"timestamp_ms":a.timestamp_ms,
                    "attachment_id":source.id,"attachment_version":source.version,"attachment_sha256":source.sha256,"comment_editable":a.comment.len()<=65536&&a.size<=512*1024&&source.size<=128*1024*1024})
            }
            "attachments" => {
                let a = &manifest.attachments[i];
                // Filenames may be user-selected metadata; only expose the
                // basename, never raw local storage/resource paths.
                let basename = a.file_name.rsplit(['/', '\\']).next().unwrap_or("");
                json!({"id":a.id,"version":a.version,"sha256":a.sha256,"size":a.size,"file_name":basename,"media_type":a.media_type,"resource_count":a.resources.len()})
            }
            _ => unreachable!(),
        };
        let size = serde_json::to_vec(&item)?.len();
        ensure!(size <= BUDGET, "child descriptor exceeds response budget");
        if bytes + size > BUDGET {
            break;
        }
        bytes += size;
        entries.push(item);
    }
    let next = offset + entries.len();
    ensure!(
        next == total || !entries.is_empty(),
        "child page cannot advance"
    );
    Ok(
        json!({"id":manifest.id,"revision":manifest.revision,"kind":kind,"total":total,"offset":offset,"items":entries,"next_offset":if next<total{Some(next)}else{None},"data_is_untrusted":true}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ResearchHost, ResearchScopeRequest};
    use litshop_core::{AnnotationInput, Library};
    use litshop_plugins::research_xml::parse_tool_call;
    use std::{
        collections::BTreeSet,
        fs,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc, Mutex,
        },
        thread,
    };
    #[test]
    fn exact_paginated_children_and_reviewed_edits_preserve_source_and_history() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("paper")?;
        let outside = lib.create("private outside")?;
        lib.add_note(&id, "old note")?;
        lib.add_note(&id, "second note")?;
        let rich_id = uuid::Uuid::new_v4().to_string();
        let rich = json!({"format_version":1,"note_id":rich_id,"revision":1,"title":"structured","blocks":[{"id":uuid::Uuid::new_v4().to_string(),"content":{"kind":"paragraph","text":"structured note"}}]});
        lib.add_structured_note(&id, &rich, "structured note", &[])?;
        let path = tmp.path().join("paper.pdf");
        let source = b"%PDF-1.4\n% synthetic immutable source fixture\n%%EOF\n";
        fs::write(&path, source)?;
        lib.add_attachment(&id, &path)?;
        let attachment = lib.load(&id)?.attachments[0].clone();
        let input = AnnotationInput {
            attachment_id: attachment.id.clone(),
            kind: "highlight".into(),
            text: "verbatim quote".into(),
            comment: "old comment".into(),
            page: Some(1),
            timestamp_ms: None,
            anchor: json!({"page":1,"rect":[0.1,0.2,0.3,0.4]}),
            color: Some("#ffff00".into()),
        };
        lib.add_annotation(&id, input)?;
        let before = lib.load(&id)?;
        let rev = before.revision;
        let note = before.notes[0].clone();
        let rich = before.notes[2].clone();
        let ann = before.annotations[0].clone();
        let writer = Arc::new(Mutex::new(lib));
        let w = writer.clone();
        let approve = Arc::new(AtomicBool::new(false));
        let gate = approve.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let host = ResearchHost::new(root, move |request| {
            observed.fetch_add(1, Ordering::SeqCst);
            match request.review()["action"].as_str().unwrap() {
                "update_note_text" => {
                    assert_eq!(request.review()["old"]["text"], "old note");
                    assert_eq!(request.review()["new"]["text"], "new note");
                }
                "update_annotation_comment" => {
                    assert_eq!(request.review()["old"]["comment"], "old comment");
                    assert_eq!(request.review()["old"]["quote"], "verbatim quote");
                    assert_eq!(request.review()["new"]["comment"], "new comment");
                }
                _ => panic!("unexpected write"),
            }
            ensure!(gate.load(Ordering::Acquire), "owner denied");
            let result = request.apply(&mut w.lock().unwrap());
            if let Err(error) = &result {
                eprintln!("fixture owner apply refused: {error:#}");
            }
            result
        })?;
        let grant = BTreeSet::from([
            "list_item_children".into(),
            "update_note_text".into(),
            "update_annotation_comment".into(),
        ]);
        let scope = ResearchScopeRequest::SelectedItems {
            ids: BTreeSet::from([id.clone()]),
        };
        assert!(host
            .prepare_restricted(false, "read mode", Some(scope.clone()), &grant)
            .is_err());
        let legacy = host.issue(host.prepare(true, "legacy")?, true)?;
        for name in &grant {
            assert!(!legacy.tool_names().contains(name));
        }
        let lease = host.issue(
            host.prepare_restricted(true, "child edits", Some(scope), &grant)?,
            true,
        )?;
        let list = |kind: &str, offset: u64, limit: u64, rev: u64| {
            lease.call_tool(
                "list_item_children",
                &json!({"id":id,"expected_revision":rev,"kind":kind,"offset":offset,"limit":limit}),
            )
        };
        let first = list("notes", 0, 1, rev).context("first note page")?;
        assert_eq!(first["items"][0]["id"], note.id);
        assert_eq!(first["next_offset"], 1);
        let next = list("notes", 1, 2, rev)?;
        assert_eq!(next["items"].as_array().unwrap().len(), 2);
        assert!(next["next_offset"].is_null());
        assert_eq!(next["items"][1]["plain_editable"], false);
        assert!(!next.to_string().contains("structured note"));
        let annotations = list("annotations", 0, 32, rev)?;
        assert_eq!(
            annotations["items"][0]["attachment_sha256"],
            attachment.sha256
        );
        assert!(
            !annotations.to_string().contains("verbatim quote")
                && !annotations.to_string().contains("old comment")
        );
        let attachments = list("attachments", 0, 32, rev)?;
        assert_eq!(attachments["items"][0]["sha256"], attachment.sha256);
        assert!(!attachments.to_string().contains("relative_path"));
        assert!(list("notes", 4, 1, rev).is_err());
        assert!(lease
            .call_tool(
                "list_item_children",
                &json!({"id":outside,"expected_revision":1,"kind":"notes","offset":0,"limit":1})
            )
            .is_err());
        let mut edit = json!({"id":id,"expected_revision":rev,"note_id":note.id,"note_sha256":note.sha256,"text":"new note"});
        let mut bad = edit.clone();
        bad["note_sha256"] = json!("0".repeat(64));
        assert!(lease.call_tool("update_note_text", &bad).is_err());
        let mut bad = edit.clone();
        bad["note_id"] = json!(rich.id);
        bad["note_sha256"] = json!(rich.sha256);
        assert!(lease.call_tool("update_note_text", &bad).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(lease.call_tool("update_note_text", &edit).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(writer.lock().unwrap().load(&id)?.revision, rev);
        approve.store(true, Ordering::Release);
        assert_eq!(
            lease
                .call_tool("update_note_text", &edit)
                .context("approved plain note edit")?["committed"],
            true
        );
        let after = writer.lock().unwrap().load(&id)?;
        assert_eq!(after.revision, rev + 1);
        assert_eq!(after.notes[0].text, "new note");
        assert_ne!(after.notes[0].sha256, note.sha256);
        assert_eq!(
            writer.lock().unwrap().load_revision(&id, rev)?.notes[0],
            note
        );
        assert!(list("notes", 0, 1, rev).is_err());
        assert!(lease.call_tool("update_note_text", &edit).is_err());
        edit = json!({"id":id,"expected_revision":after.revision,"annotation_id":ann.id,"annotation_sha256":ann.sha256,"attachment_id":attachment.id,"version":attachment.version,"sha256":attachment.sha256,"comment":"new comment"});
        let mut bad = edit.clone();
        bad["version"] = json!(attachment.version + 1);
        assert!(lease.call_tool("update_annotation_comment", &bad).is_err());
        let frame=format!("<tool_call name=\"update_annotation_comment\" id=\"edit\"><arguments>{}</arguments></tool_call>",edit);
        let parsed = parse_tool_call(&frame, &["update_annotation_comment"])?.unwrap();
        assert_eq!(
            lease
                .call_tool(&parsed.name, &parsed.arguments)
                .context("approved annotation comment")?["committed"],
            true
        );
        let lib = writer.lock().unwrap();
        let final_m = lib.load(&id)?;
        let changed = &final_m.annotations[0];
        assert_eq!(changed.comment, "new comment");
        assert_eq!(changed.text, ann.text);
        assert_eq!(changed.anchor, ann.anchor);
        assert_eq!(changed.page, ann.page);
        assert_eq!(changed.kind, ann.kind);
        assert_eq!(changed.color, ann.color);
        assert_ne!(changed.sha256, ann.sha256);
        assert_eq!(lib.load_revision(&id, after.revision)?.annotations[0], ann);
        assert_eq!(final_m.attachments[0], attachment);
        assert_eq!(
            fs::read(lib.verified_attachment_path(&id, &attachment.id)?)?,
            source
        );
        lib.verify_unit(&id)?;
        Ok(())
    }
    #[test]
    fn concurrent_cancel_at_core_publication_fence_keeps_note_and_record_history() -> Result<()> {
        use sha2::{Digest, Sha256};
        use std::sync::mpsc;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("paper")?;
        lib.add_note(&id, "old")?;
        let before = lib.load(&id)?;
        let note = before.notes[0].clone();
        let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&before)?).into();
        let unit = lib.unit_path(&id)?;
        let old_meta = fs::read(unit.join("unit.meta"))?;
        let old_head = fs::read(unit.join("unit.head"))?;
        let staged_dir = unit.join(".pack-staging/notes");
        let old_count = fs::read_dir(&staged_dir).map(|it| it.count()).unwrap_or(0);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancelled.clone();
        let (entered_tx, entered_rx) = mpsc::sync_channel(0);
        let (resume_tx, resume_rx) = mpsc::sync_channel(0);
        let worker = thread::spawn(move || {
            let checks = AtomicUsize::new(0);
            let result = lib.update_reviewed_agent_note_text(
                &id,
                before.revision,
                digest,
                &note.id,
                &note.sha256,
                "new",
                &|| {
                    if checks.fetch_add(1, Ordering::SeqCst) == 2 {
                        entered_tx.send(()).unwrap();
                        resume_rx
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .unwrap();
                    }
                    !worker_cancel.load(Ordering::Acquire)
                },
            );
            assert!(result.is_err());
            assert_eq!(lib.load(&id).unwrap(), before);
            assert_eq!(fs::read(unit.join("unit.meta")).unwrap(), old_meta);
            assert_eq!(fs::read(unit.join("unit.head")).unwrap(), old_head);
            assert_eq!(
                fs::read_dir(staged_dir)
                    .map(|iter| iter.count())
                    .unwrap_or(0),
                old_count
            );
        });
        entered_rx.recv_timeout(std::time::Duration::from_secs(5))?;
        cancelled.store(true, Ordering::Release);
        resume_tx.send(())?;
        worker.join().unwrap();
        Ok(())
    }
}
