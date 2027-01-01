//! Bounded conversion pipeline for immutable Zotero snapshots. The coordinator
//! owns the only live library writer; workers can mutate only their private stages.
use super::*;
use anyhow::Context as _;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
};

const MAX_WORKERS: usize = 4;

pub(super) fn default_workers() -> usize {
    thread::available_parallelism()
        .map(|n| match n.get() {
            1 => 1,
            2..=7 => 2,
            _ => MAX_WORKERS,
        })
        .unwrap_or(1)
}

struct Job<'a> {
    ordinal: usize,
    root: &'a LegacyItem,
    members: Vec<&'a LegacyItem>,
    fields: Map<String, Value>,
    source_keys: citation_key::SourceCitationKeys,
    title: String,
    stage: Option<ImportUnitStage>,
}

enum PreparedAuthority {
    Stage(litshop_core::PreparedImportUnit),
    Metadata(Metadata),
}

struct PreparedUnit {
    authority: PreparedAuthority,
    title: String,
    key: String,
    attachments: usize,
    notes: usize,
    annotations: usize,
    unresolved_annotation_geometry: usize,
    diagnostics: Vec<String>,
    has_references: bool,
}

enum Outcome {
    Prepared(PreparedUnit),
    AlreadyImported { key: String },
    UnattachedAnnotation { key: String },
}

enum Message {
    Progress {
        event: ImportProgress,
        // A boundary is observed by the coordinator before the worker proceeds.
        acknowledge: Option<SyncSender<()>>,
    },
    Done {
        worker: usize,
        ordinal: usize,
        outcome: Result<Outcome>,
    },
    WorkerFailed {
        worker: usize,
        error: anyhow::Error,
    },
}

struct Context<'a> {
    db: &'a Path,
    source: &'a Source,
    check: &'a (dyn Fn() -> Result<()> + Sync),
    data: &'a LegacyData,
    scopes: &'a source_scope::Scopes,
    native_collections: &'a BTreeMap<i64, (String, String)>,
    #[cfg(test)]
    panic_on_key: Option<&'a str>,
}

fn report_worker(sender: &SyncSender<Message>, event: ImportProgress) -> Result<()> {
    // Only the coordinator invokes the owner's callback. Boundary acknowledgements
    // preserve cancellation-before-action even when another unit is ahead.
    if event.is_cancel_boundary() {
        let (acknowledge, wait) = mpsc::sync_channel(0);
        sender
            .send(Message::Progress {
                event,
                acknowledge: Some(acknowledge),
            })
            .map_err(|_| anyhow!("migration coordinator stopped"))?;
        wait.recv().map_err(|_| anyhow!("migration cancelled"))?;
    } else {
        sender
            .send(Message::Progress {
                event,
                acknowledge: None,
            })
            .map_err(|_| anyhow!("migration coordinator stopped"))?;
    }
    Ok(())
}

fn conversion_worker(
    worker: usize,
    context: &Context<'_>,
    jobs: Receiver<Job<'_>>,
    messages: &SyncSender<Message>,
) -> Result<()> {
    // Reuse only this thread's prepared-statement cache and local annotation
    // engine. The SQLite connection points to the already verified PRIVATE
    // snapshot, never the original Zotero database.
    let conn = Connection::open_with_flags(
        context.db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let reader = MetadataReader::new(&conn)?;
    let mut geometry_engine = None;
    while let Ok(job) = jobs.recv() {
        let ordinal = job.ordinal;
        let outcome = convert_unit(context, &reader, job, &mut geometry_engine, |event| {
            report_worker(messages, event)
        })
        .map(Outcome::Prepared);
        if messages
            .send(Message::Done {
                worker,
                ordinal,
                outcome,
            })
            .is_err()
        {
            // A cancellation or earlier ordered failure dropped the receiver.
            // No worker can publish; the unsent private stage is discarded.
            break;
        }
    }
    Ok(())
}

fn convert_unit(
    context: &Context<'_>,
    reader: &MetadataReader<'_>,
    job: Job<'_>,
    geometry_engine: &mut Option<Result<litshop_pdf::PdfEngine>>,
    mut progress: impl FnMut(ImportProgress) -> Result<()>,
) -> Result<PreparedUnit> {
    let Job {
        root,
        members,
        fields: f,
        source_keys,
        title,
        stage: mut staging,
        ..
    } = job;
    let Context {
        source,
        check,
        data,
        scopes,
        native_collections,
        ..
    } = *context;
    check()?;
    let root_tags = tags(reader, root.id)?;
    notify_progress(
        &mut progress,
        ImportProgress::UnitStarted {
            key: progress_key(&root.key),
            title: progress_title(&title),
        },
    )?;
    #[cfg(test)]
    if context.panic_on_key == Some(root.key.as_str()) {
        panic!("injected migration worker failure");
    }
    let mut unresolved_annotation_geometry = 0;
    let mut unit_notes = 0usize;
    let mut unit_attachments = 0usize;
    let mut unit_annotations = 0usize;
    let mut missing = Vec::new();
    let mut children = Vec::new();
    let mut attachment_ids = HashMap::<i64, String>::new();
    let mut unresolved_annotations = Vec::new();
    let mut note_links: Vec<Value> = Vec::new();
    let mut annotation_links: Vec<Value> = Vec::new();
    let mut ordered_members = members.clone();
    ordered_members.sort_by_key(|item| (data.notes.contains_key(&item.id), item.id));
    for item in &ordered_members {
        check()?;
        if data.annotations.contains_key(&item.id) {
            continue;
        }
        let cf = if item.id == root.id {
            f.clone()
        } else {
            fields(reader, item.id)?
        };
        let mut child = json!({"source_key":item.key,"source_kind":item.kind,"created":item.date_added,"modified":item.date_modified,"source_parent_key":data.parent(item.id).and_then(|p|members.iter().find(|m|m.id==p).map(|m|m.key.as_str())),"fields":cf,"tags":if item.id == root.id {root_tags.clone()} else {tags(reader, item.id)?}});
        if item.id != root.id {
            let mut child_rel = relations(reader, item.id)?;
            for r in &mut child_rel {
                scopes.relation(r, item.library);
            }
            child["relations"] = json!(child_rel);
            child["creators"] = json!(creators(reader, item.id)?);
            child["collections"] = json!(collections(reader, item.id)?);
        }
        if let Some(attachment) = data.attachments.get(&item.id) {
            let staging = staging
                .as_mut()
                .ok_or_else(|| anyhow!("missing attachment staging"))?;
            let mut state = json!({"mime":attachment.mime,"source_link_mode":attachment.link_mode,"last_read":attachment.last_read,"charset_id":attachment.charset});
            // A cancellation request can discard this unit's staging,
            // but never interrupts a publication or claims a copy succeeded.
            let resolved = if attachment.link_mode == Some(3) {
                Ok(None)
            } else {
                resolve_attachment(source, item, attachment)
            };
            let display_name = resolved
                .as_ref()
                .ok()
                .and_then(|p| p.as_ref())
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .and_then(progress_attachment_name)
                .or_else(|| {
                    attachment
                        .path
                        .as_deref()
                        .and_then(|raw| raw.strip_prefix("storage:"))
                        .and_then(progress_attachment_name)
                });
            notify_progress(
                &mut progress,
                ImportProgress::AttachmentStarted {
                    key: progress_key(&item.key),
                    name: display_name.clone(),
                },
            )?;
            let status = match resolved {
                Ok(Some(path)) => {
                    // Preserve exact source bytes. A source attachment can change
                    // independently of sqlite, so reject an inconsistent copy.
                    let old = staging.load()?.attachments.len();
                    let is_html = attachment
                        .mime
                        .as_deref()
                        .is_some_and(|m| m == "text/html" || m == "application/xhtml+xml")
                        || path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                            e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm")
                        });
                    // The parent directory is imported only for a Zotero-managed
                    // snapshot, not an arbitrary parent of a linked HTML file.
                    let can_snapshot = is_html
                        && attachment
                            .path
                            .as_deref()
                            .is_some_and(|s| s.starts_with("storage:"));
                    let before=if can_snapshot {
                        let source_root = path.parent().context("missing Zotero snapshot directory")?;
                        let entry = Path::new(path.file_name().context("missing Zotero snapshot filename")?);
                        // The authoritative complete pre-copy inventory already
                        // hashes the primary. Keep the same reviewed digest
                        // through the staged copy and complete post-copy check.
                        let (tree_before,before)=review_snapshot(source_root,entry,check)
                            .with_context(||format!("review Zotero snapshot {}",item.key))?;
                        staging.add_verified_snapshot_checked(
                            source_root,entry,&tree_before,check,
                        )?;
                        verify_snapshot_after(source_root,entry,&tree_before,check)
                            .with_context(||format!("verify Zotero snapshot {}",item.key))?;
                        before
                    } else {
                        let before=hash_checked(&path,check)?;
                        staging.add_attachment_checked(&path, check)?;
                        if before != hash_checked(&path, check)? {
                            bail!(
                                "Zotero attachment changed while importing {}; close Zotero and retry",
                                item.key
                            )
                        }
                        before
                    };
                    let m = staging.load()?;
                    let native = m
                        .attachments
                        .get(old)
                        .ok_or_else(|| anyhow!("attachment result missing"))?
                        .id
                        .clone();
                    attachment_ids.insert(item.id, native.clone());
                    state["attachment_id"] = json!(native);
                    if m.attachments.get(old).unwrap().sha256 != before {
                        bail!("Zotero attachment {} changed during copy", item.key)
                    }
                    state["sha256"] = json!(before);
                    unit_attachments += 1;
                    AttachmentProgressStatus::Verified
                }
                Ok(None) if attachment.link_mode == Some(3) => {
                    // Link-only Zotero attachments intentionally contain no local
                    // file. Preserve the URI as metadata, never fetch it.
                    state["status"] = json!("link_only");
                    state["url"] = child["fields"]["url"].clone();
                    AttachmentProgressStatus::LinkOnly
                }
                Ok(None) => {
                    let reason = if attachment.path.is_none() {
                        "no saved file (linked or missing)"
                    } else {
                        "unresolved attachment base directory or external path"
                    };
                    state["status"] = json!(reason);
                    missing.push(format!("{}: {reason}", item.key));
                    AttachmentProgressStatus::Unresolved
                }
                Err(e) => {
                    state["status"] = json!(e.to_string());
                    missing.push(format!("{}: {e}", item.key));
                    AttachmentProgressStatus::Unresolved
                }
            };
            child["attachment"] = state;
            notify_progress(
                &mut progress,
                ImportProgress::AttachmentFinished {
                    key: progress_key(&item.key),
                    name: display_name,
                    status,
                },
            )?;
        }
        if let Some(note) = data.notes.get(&item.id) {
            let staging = staging
                .as_mut()
                .ok_or_else(|| anyhow!("missing note staging"))?;
            {
                // Only images that are actual child records of this source note,
                // successfully copied and hash-verified, can become note resources.
                // HTML src attributes have no authority to select files or URLs.
                let manifest = staging.load()?;
                let image_candidates: BTreeMap<String, (&litshop_core::Attachment, PathBuf)> =
                    members
                        .iter()
                        .filter(|candidate| {
                            data.attachments
                                .get(&candidate.id)
                                .is_some_and(|a| a.parent == Some(item.id))
                        })
                        .filter_map(|candidate| {
                            let id = attachment_ids.get(&candidate.id)?;
                            let attachment = manifest.attachments.iter().find(|a| a.id == *id)?;
                            if !matches!(
                                attachment.media_type.as_str(),
                                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                            ) || !candidate.key.bytes().all(|b| b.is_ascii_alphanumeric())
                            {
                                return None;
                            }
                            Some((
                                candidate.key.clone(),
                                (attachment, PathBuf::from(&attachment.relative_path)),
                            ))
                        })
                        .collect();
                let approved_images = image_candidates.keys().cloned().collect();
                let note_id = match note_html::convert(&note.title, &note.text, &approved_images) {
                    Ok(converted) => {
                        let markdown = converted.document.to_markdown()?;
                        let document = serde_json::to_value(&converted.document)?;
                        let root = staging.unit_path()?;
                        let inputs = converted
                            .used_images
                            .iter()
                            .map(|key| litshop_core::NoteResourceInput {
                                resource_id: key.clone(),
                                path: root.join(&image_candidates[key].1),
                            })
                            .collect::<Vec<_>>();
                        let id = staging.add_structured_note(&document, &markdown, &inputs)?;
                        let verified = staging.load()?;
                        let stored = verified
                            .notes
                            .iter()
                            .find(|n| n.id == id)
                            .ok_or_else(|| anyhow!("structured note missing"))?;
                        for resource in &stored.resources {
                            if resource.sha256 != image_candidates[&resource.resource_id].0.sha256 {
                                bail!("Zotero note embedded image changed during staging");
                            }
                        }
                        // Exact original HTML survives independently of the editable
                        // projection. It is never interpreted as executable content.
                        child["source_note_html"] = json!(note.text);
                        child["source_note_sha256"] =
                            json!(hex::encode(Sha256::digest(note.text.as_bytes())));
                        child["note_projection"] = json!("structured-inert-v1");
                        child["note_projection_document_sha256"] =
                            json!(stored.document.as_ref().map(|d| d.sha256.clone()));
                        child["note_conversion_warnings"] = json!(converted.warnings);
                        for link in converted.links {
                            if let Some(target) = scopes.target(&link.uri, item.library) {
                                note_links.push(json!({"source_note_key":item.key,"native_note_id":id,
                                    "unresolved_legacy_target":target,
                                    "projection":{"block_id":link.block_id,"list_item":link.list_item,"run":link.run,"label":link.label,"image_resource_id":link.image_resource_id}}));
                            }
                        }
                        id
                    }
                    Err(_) => {
                        staging.add_note(&note.text)?;
                        child["note_projection"] = json!("literal-original-fallback");
                        missing.push(format!("{}: HTML note retained literally because it exceeds or cannot satisfy native conversion limits",item.key));
                        staging
                            .load()?
                            .notes
                            .last()
                            .ok_or_else(|| anyhow!("note result missing"))?
                            .id
                            .clone()
                    }
                };
                child["note_id"] = json!(note_id);
                unit_notes += 1;
                for target in note_link_targets(&note.text, scopes, item.library) {
                    if !note_links.iter().any(|link| {
                        link["native_note_id"] == child["note_id"]
                            && link["unresolved_legacy_target"] == target
                    }) {
                        note_links.push(json!({"source_note_key":item.key,"native_note_id":child["note_id"],"unresolved_legacy_target":target}));
                    }
                }
            }
            child["note_format"] = json!("zotero-html");
            notify_progress(
                &mut progress,
                ImportProgress::NoteFinished {
                    key: progress_key(&item.key),
                    structured: child["note_projection"] == "structured-inert-v1",
                },
            )?;
        }
        if !data.annotations.contains_key(&item.id) {
            children.push(child);
        }
    }
    let mut unit_position_bytes=0usize;
    for window in members.chunks(litshop_pdf::PDF_POINT_ANCHOR_BATCH_ITEMS){
        check()?;
        for item in window{
            if let Some(a)=data.annotations.get(&item.id){
                unit_position_bytes=annotation_position::checked_total(unit_position_bytes,a.position_receipt_bytes,annotation_position::MAX_UNIT_RECEIPTS)?;
            }
        }
        let attached=window.iter().filter_map(|item|{
            let a=data.annotations.get(&item.id)?;
            Some((item.id,attachment_ids.get(&a.parent)?.as_str(),&a.data))
        }).collect::<Vec<_>>();
        let mut geometry=if attached.is_empty(){HashMap::new()}else{
            let stage=staging.as_ref().context("missing annotation staging")?;
            annotation_geometry_window(stage,attached,geometry_engine,check)?
        };
        for item in window {
        check()?;
        if let Some(a) = data.annotations.get(&item.id) {
            let mut ann = a.data.clone();
            ann["source_key"] = json!(item.key);
            ann["tags"] = json!(tags(reader, item.id)?);
            ann["created"] = json!(item.date_added);
            ann["modified"] = json!(item.date_modified);
            ann["fields"] = json!(fields(reader, item.id)?);
            ann["creators"] = json!(creators(reader, item.id)?);
            let mut annotation_relations = relations(reader, item.id)?;
            for relation in &mut annotation_relations {
                scopes.relation(relation, item.library);
            }
            ann["relations"] = json!(annotation_relations);
            ann["attachment_source_key"] = json!(
                members
                    .iter()
                    .find(|x| x.id == a.parent)
                    .map(|x| x.key.as_str())
            );
            if let Some(id) = attachment_ids.get(&a.parent) {
                let staging = staging
                    .as_mut()
                    .ok_or_else(|| anyhow!("missing annotation staging"))?;
                ann["attachment_id"] = json!(id);
                let page = ann
                    .get("position")
                    .and_then(|p| p.get("pageIndex"))
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok());
                let kind = match ann.get("type").and_then(Value::as_i64) {
                    Some(1) => "highlight",
                    Some(2) => "note",
                    Some(3) => "image",
                    Some(4) => "ink",
                    Some(5) => "underline",
                    Some(6) => "text",
                    _ => "unknown",
                };
                let mut annotation_status = AnnotationProgressStatus::Converted;
                match geometry.remove(&item.id).context("missing annotation geometry result")?{
                    Ok(anchor)=>apply_annotation_geometry(&mut ann,anchor),
                    Err(error)=>{
                        ann["geometry_status"] = json!("unresolved");
                        ann["geometry_diagnostic"] = json!(error.to_string());
                        unresolved_annotation_geometry += 1;
                        annotation_status = AnnotationProgressStatus::UnresolvedGeometry;
                        missing.push(format!(
                            "{}: annotation geometry retained but not rendered ({error})",
                            item.key
                        ));
                    }
                }
                let input = AnnotationInput {
                    attachment_id: id.clone(),
                    kind: kind.to_owned(),
                    text: ann
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    comment: ann
                        .get("comment")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    page,
                    timestamp_ms: None,
                    color: ann.get("color").and_then(Value::as_str).map(str::to_owned),
                    anchor: ann,
                };
                let anchor_relations=input.anchor.get("relations")
                    .filter(|v|v.as_array().is_some_and(|r|!r.is_empty())).cloned();
                let annotation_id=staging.add_annotation_with_id(input)?;
                if let Some(relations)=anchor_relations {
                    annotation_links.push(
                        json!({"source_annotation_key":item.key,"native_annotation_id":annotation_id,
                        "relations":relations}),
                    );
                }
                unit_annotations += 1;
                notify_progress(
                    &mut progress,
                    ImportProgress::AnnotationFinished {
                        key: progress_key(&item.key),
                        status: annotation_status,
                    },
                )?;
            } else {
                ann["attachment_missing"] = json!(true);
                ann["geometry_status"] = json!("unresolved_missing_attachment");
                unresolved_annotation_geometry += 1;
                unresolved_annotations.push(ann);
                missing.push(format!(
                    "{}: annotation preserved in migration metadata; original attachment missing",
                    item.key
                ));
                notify_progress(
                    &mut progress,
                    ImportProgress::AnnotationFinished {
                        key: progress_key(&item.key),
                        status: AnnotationProgressStatus::MissingAttachment,
                    },
                )?;
            }
        }
        }
        anyhow::ensure!(geometry.is_empty(),"unused annotation geometry result");
    }
    check()?;
    let mut rel = relations(reader, root.id)?;
    for r in &mut rel {
        scopes.relation(r, root.library);
    }
    let creators_data = creators(reader, root.id)?;
    let tags_data = root_tags;
    let collections_data = collections(reader, root.id)?;
    let str_field = |key: &str| f.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut extra = BTreeMap::new();
    let mut reserved_source_fields = serde_json::Map::new();
    for (k, v) in &f {
        if matches!(
            k.as_str(),
            "lit_citation_field_overrides_v1"
                | "lit_citation_field_source_before_edit_v1"
                | "lit_source_date_display_v1"
                | "source_citation_key"
                | "source_citation_keys_v1"
                | "citation_key_validation"
        ) {
            // Unknown source schema names are evidence, not native edit authority.
            reserved_source_fields.insert(k.clone(), v.clone());
            continue;
        }
        extra.insert(
            k.clone(),
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string()),
        );
    }
    let extra_field = |name: &str| {
        str_field("extra").and_then(|s| {
            s.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                (key.trim().eq_ignore_ascii_case(name) && !value.trim().is_empty())
                    .then(|| value.trim().to_owned())
            })
        })
    };
    if let Some(reason)=source_keys.project(&mut extra)? {
        missing.push(format!("{}: {reason}; review citation key before key-based export",progress_key(&root.key)));
    }
    let raw_doi = str_field("DOI").or_else(|| extra_field("DOI"));
    let doi = raw_doi.as_deref().and_then(normalize_doi);
    if let Some(raw) = raw_doi {
        extra.insert("source_doi".into(), raw);
        if let Some(v) = &doi {
            extra.insert("DOI".into(), v.clone());
        } else {
            extra.remove("DOI");
            extra.insert(
                "doi_validation".into(),
                "invalid source DOI retained".into(),
            );
        }
    }
    if let Some(raw) = str_field("ISBN").or_else(|| extra_field("ISBN")) {
        let variants = raw
            .split([';', ',', '\n'])
            .filter_map(normalize_isbn)
            .collect::<Vec<_>>();
        extra.insert("source_isbn".into(), raw);
        if let Some(v) = variants.first() {
            extra.insert("ISBN".into(), v.clone());
            extra.insert("isbn_variants".into(), serde_json::to_string(&variants)?);
        } else {
            extra.remove("ISBN");
            extra.insert(
                "isbn_validation".into(),
                "invalid source ISBN retained".into(),
            );
        }
    }
    if let Some(raw) = str_field("PMID").or_else(|| extra_field("PMID")) {
        extra.insert("source_pmid".into(), raw.clone());
        if let Some(v) = normalize_pmid(&raw) {
            extra.insert("PMID".into(), v);
        } else {
            extra.remove("PMID");
            extra.insert(
                "pmid_validation".into(),
                "invalid source PMID retained".into(),
            );
        }
    }
    if let Some(raw) = str_field("arXiv").or_else(|| extra_field("arXiv")) {
        extra.insert("source_arxiv".into(), raw.clone());
        if let Some(v) = normalize_arxiv(&raw) {
            extra.insert("arXiv".into(), v);
        } else {
            extra.remove("arXiv");
            extra.insert(
                "arxiv_validation".into(),
                "invalid source arXiv ID retained".into(),
            );
        }
    }
    extra.insert(
        "zotero_source".into(),
        serde_json::to_string(&provenance(source, root))?,
    );
    let legacy_annotation_records = members.iter().flat_map(|item| {
        data.legacy_annotation_records.for_attachment(item.id).iter().cloned().map(|mut record| {
            record["native_attachment_id"] = json!(attachment_ids.get(&item.id));
            record
        }).collect::<Vec<_>>()
    }).collect::<Vec<_>>();
    let mut migration_meta = json!({"created":root.date_added,"modified":root.date_modified,"creators":creators_data,"tags":tags_data,"collections":collections_data,"relations":rel,"legacy_children":children,"unresolved_annotations":unresolved_annotations,"note_reference_links":note_links,"annotation_reference_links":annotation_links,"migration_diagnostics":missing,"migration_complete":missing.is_empty()});
    let feed = data.feed_data.unit_receipts(&members,&source.namespace)?;
    if !feed.is_empty() {
        migration_meta["source_feed_entry_receipts_v1"] = json!(feed);
    }
    if !legacy_annotation_records.is_empty() {
        legacy_annotation_records::LegacyAnnotationRecords::check_unit_receipt(&legacy_annotation_records)?;
        migration_meta["legacy_annotation_records_v1"] = json!(legacy_annotation_records);
    }
    if !reserved_source_fields.is_empty() {
        migration_meta["reserved_source_fields"] =
            serde_json::Value::Object(reserved_source_fields);
    }
    let has_references = has_legacy_references(&migration_meta);
    extra.insert(
        "zotero_metadata".into(),
        serde_json::to_string(&migration_meta)?,
    );
    let base_aliases = source_base_fields(reader, &root.kind, &f);
    let (publication, publication_field) = native_publication(&root.kind, &f, &base_aliases);
    let date = nonblank_field(&f, "date").or_else(|| {
        base_aliases
            .get("date")
            .and_then(|key| nonblank_field(&f, key))
    });
    extra.insert(
        "zotero_base_fields".into(),
        serde_json::to_string(&base_aliases)?,
    );
    extra.insert("zotero_base_type".into(), root.kind.clone());
    extra.insert(
        "zotero_native_publication_field".into(),
        publication_field.into(),
    );
    let mut memberships = Vec::new();
    for collection in &collections_data {
        let source_id = collection["source_id"].as_i64();
        if let Some((native_id, path)) = source_id.and_then(|sid| native_collections.get(&sid)) {
            memberships.push(collection_membership_key(native_id)?);
            extra.insert(format!("lit.collection.path/{native_id}"), path.clone());
        } else {
            memberships.push(
                collection["path"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" / "),
            );
        }
    }
    let metadata = Metadata {
        creators: creators_data
            .iter()
            .map(|c| {
                let given = c["given"].as_str().unwrap_or_default();
                let family = c["family"].as_str().unwrap_or_default();
                format!("{given} {family}").trim().to_owned()
            })
            .collect(),
        tags: tags_data
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect(),
        collections: memberships,
        doi,
        date,
        publication,
        item_type: Some(root.kind.clone()),
        url: str_field("url"),
        abstract_text: str_field("abstractNote"),
        extra,
    };
    check()?;
    let authority=match staging {
        Some(stage)=>PreparedAuthority::Stage(stage.prepare_checked(metadata,check)?),
        None=>PreparedAuthority::Metadata(metadata),
    };
    Ok(PreparedUnit {
        authority,
        title,
        key: root.key.clone(),
        attachments: unit_attachments,
        notes: unit_notes,
        annotations: unit_annotations,
        unresolved_annotation_geometry,
        diagnostics: missing,
        has_references,
    })
}

fn publish(
    library: &mut Library,
    report: &mut ImportReport,
    has_references: &mut bool,
    outcome: Outcome,
    progress: &mut impl FnMut(ImportProgress) -> Result<()>,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    let event = match outcome {
        Outcome::AlreadyImported { key } => {
            report.skipped_units += 1;
            ImportProgress::UnitFinished {
                key: progress_key(&key),
                title: String::new(),
                status: UnitProgressStatus::AlreadyImported,
                attachments: 0,
                notes: 0,
                annotations: 0,
            }
        }
        Outcome::UnattachedAnnotation { key } => {
            report
                .diagnostics
                .push(format!("{key}: unattached annotation; skipped"));
            ImportProgress::UnitFinished {
                key: progress_key(&key),
                title: String::new(),
                status: UnitProgressStatus::UnattachedAnnotation,
                attachments: 0,
                notes: 0,
                annotations: 0,
            }
        }
        Outcome::Prepared(unit) => {
            let PreparedUnit {
                authority,
                title,
                key,
                attachments,
                notes,
                annotations,
                unresolved_annotation_geometry,
                diagnostics,
                has_references: references,
            } = unit;
            // Only this caller, and only in original source order, transfers
            // fully verified staged authority and builds the destination projection.
            // Core keeps its existing durable dirty marker, fsync, and recovery.
            match authority {
                PreparedAuthority::Stage(prepared)=> {
                    library.publish_prepared_import_unit_checked(prepared,check)
                        .with_context(|| format!("publish migrated unit {key}"))?;
                }
                PreparedAuthority::Metadata(metadata)=>{
                    library.create_import_metadata_checked(&title,metadata,check)
                        .with_context(|| format!("publish metadata-only migrated unit {key}"))?;
                }
            }
            report.imported_units += 1;
            report.attachments += attachments;
            report.notes += notes;
            report.annotations += annotations;
            report.unresolved_annotation_geometry += unresolved_annotation_geometry;
            report.diagnostics.extend(diagnostics);
            *has_references |= references;
            ImportProgress::UnitFinished {
                key: progress_key(&key),
                title: progress_title(&title),
                status: UnitProgressStatus::Imported,
                attachments,
                notes,
                annotations,
            }
        }
    };
    notify_progress(progress, event)
}

pub(super) fn import_units<'a>(
    library: &mut Library,
    db: &Path,
    source: &Source,
    data: &LegacyData,
    reader: &MetadataReader<'_>,
    scopes: &source_scope::Scopes,
    native_collections: &BTreeMap<i64, (String, String)>,
    groups: BTreeMap<i64, Vec<&'a LegacyItem>>,
    report: &mut ImportReport,
    progress: &mut impl FnMut(ImportProgress) -> Result<()>,
    workers: usize,
    check: &(dyn Fn() -> Result<()> + Sync),
    #[cfg(test)] panic_on_key: Option<&str>,
) -> Result<bool> {
    check()?;
    let (mut existing, mut has_references) = existing_sources(library, &source.namespace, check)?;
    let total = groups.len();
    // This event means exactly zero units have been considered in order, even
    // though descendant conversion events may later overlap across workers.
    notify_progress(progress, ImportProgress::Units { done: 0, total })?;
    if total == 0 {
        return Ok(has_references);
    }
    let workers = workers.clamp(1, MAX_WORKERS).min(total);
    let context = Context {
        db,
        source,
        check,
        data,
        scopes,
        native_collections,
        #[cfg(test)]
        panic_on_key,
    };
    thread::scope(|scope| -> Result<()> {
        // At most W uncommitted units exist: worker slots and ready results
        // share a source-order window. Detailed events use a bounded channel.
        // Drop all coordinator endpoints BEFORE scope joins on any early return;
        // this releases blocked senders/acks and discards only private stages.
        let (sender, messages) = mpsc::sync_channel::<Message>(workers * 2);
        let mut job_senders = Vec::with_capacity(workers);
        for worker in 0..workers {
            let (jobs, receiver) = mpsc::sync_channel::<Job<'a>>(1);
            let sender = sender.clone();
            let context = &context;
            thread::Builder::new()
                .name(format!("zotero-convert-{worker}"))
                .spawn_scoped(scope, move || {
                    // If conversion panics, the coordinator must never hang
                    // waiting for an ordinal while other workers sit idle.
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        conversion_worker(worker, context, receiver, &sender)
                    }));
                    let error = match result {
                        Ok(Ok(())) => return,
                        Ok(Err(error)) => error,
                        Err(_) => anyhow!("migration conversion worker panicked"),
                    };
                    let _ = sender.send(Message::WorkerFailed { worker, error });
                })?;
            job_senders.push(jobs);
        }
        drop(sender);
        let mut groups = groups.into_iter().enumerate();
        let mut next = 0usize;
        let mut assigned = 0usize;
        let mut free = (0..workers).rev().collect::<Vec<_>>();
        let mut ready = BTreeMap::<usize, Result<Outcome>>::new();
        while next < total {
            check()?;
            // Do not let a fast worker queue unlimited completed stages while a
            // large earlier unit is still converting or being published.
            while assigned < total && assigned - next < workers && !free.is_empty() {
                check()?;
                let (ordinal, (root_id, members)) = groups
                    .next()
                    .ok_or_else(|| anyhow!("migration source order exhausted"))?;
                let root = *members
                    .iter()
                    .find(|i| i.id == root_id)
                    .ok_or_else(|| anyhow!("root item unavailable"))?;
                let identity = (source.namespace.clone(), root.library, root.key.clone());
                if existing.contains(&identity) {
                    ready.insert(
                        ordinal,
                        Ok(Outcome::AlreadyImported {
                            key: root.key.clone(),
                        }),
                    );
                } else if data.annotations.contains_key(&root.id) {
                    ready.insert(
                        ordinal,
                        Ok(Outcome::UnattachedAnnotation {
                            key: root.key.clone(),
                        }),
                    );
                } else {
                    // Reserve this immutable source identity once, in source
                    // order; malformed duplicate source keys cannot race and
                    // publish two native units in the same initialization run.
                    existing.insert(identity);
                    let prepare = (|| -> Result<Job<'a>> {
                        let mut source_keys=citation_key::SourceCitationKeys::default();
                        let f=read_fields(reader,root.id,Some(&mut source_keys))?;
                        let title = title_from(root, &f, data);
                        let needs_staging = members.iter().any(|item| {
                            data.notes.contains_key(&item.id)
                                || data.attachments.contains_key(&item.id)
                                || data.annotations.contains_key(&item.id)
                        });
                        // The sole writer creates and binds each private stage.
                        // Its root, lock and filesystem are never shared with
                        // another worker or handed raw live destination access.
                        let stage = if needs_staging {
                            Some(library.begin_import_unit(&title)?)
                        } else {
                            None
                        };
                        Ok(Job {
                            ordinal,
                            root,
                            members,
                            fields: f,
                            source_keys,
                            title,
                            stage,
                        })
                    })();
                    match prepare {
                        Ok(job) => {
                            let worker = free.pop().unwrap();
                            job_senders[worker]
                                .send(job)
                                .map_err(|_| anyhow!("migration conversion worker stopped"))?;
                        }
                        Err(error) => {
                            ready.insert(ordinal, Err(error));
                        }
                    }
                }
                assigned += 1;
            }
            if let Some(outcome) = ready.remove(&next) {
                publish(
                    library,
                    report,
                    &mut has_references,
                    outcome?,
                    progress,
                    check,
                )?;
                next += 1;
                // Owner cancellation always precedes any subsequent authority
                // publication; this also handles staged results ready out of order.
                notify_progress(progress, ImportProgress::Units { done: next, total })?;
                continue;
            }
            // Poll owner cancellation even while every worker is hashing,
            // decoding or awaiting I/O, not just at the next telemetry event.
            match messages.recv_timeout(std::time::Duration::from_millis(50)) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("all migration workers stopped"));
                }
                Ok(message) => match message {
                    Message::Progress { event, acknowledge } => {
                        notify_progress(progress, event)?;
                        if let Some(acknowledge) = acknowledge {
                            acknowledge
                                .send(())
                                .map_err(|_| anyhow!("migration worker stopped before boundary"))?;
                        }
                    }
                    Message::Done {
                        worker,
                        ordinal,
                        outcome,
                    } => {
                        anyhow::ensure!(
                            ordinal >= next
                                && ordinal < assigned
                                && !free.contains(&worker)
                                && !ready.contains_key(&ordinal),
                            "unexpected migration worker result"
                        );
                        free.push(worker);
                        ready.insert(ordinal, outcome);
                    }
                    Message::WorkerFailed { worker, error } => {
                        return Err(error.context(format!("migration worker {worker} failed")));
                    }
                },
            }
        }
        Ok(())
    })?;
    Ok(has_references)
}
