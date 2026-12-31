//! Structured note persistence. The typed editor/renderer owns block semantics; this module
//! ensures documents and referenced resources are immutable, versioned and self-contained.
use super::*;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteResource {
    pub resource_id: String,
    pub file_name: String,
    pub relative_path: String,
    pub sha256: String,
    pub size: u64,
}
impl NoteResource {
    pub(crate) fn stored_file(&self) -> StoredFile {
        StoredFile {
            relative_path: self.relative_path.clone(),
            sha256: self.sha256.clone(),
            size: self.size,
        }
    }
}
#[derive(Debug, Clone)]
pub struct NoteResourceInput {
    pub resource_id: String,
    pub path: PathBuf,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteHistoryEntry {
    pub unit_revision: u64,
    pub note_revision: Option<u64>,
    pub structured: bool,
    pub preview: String,
}
struct DocInfo {
    id: String,
    revision: u64,
    resources: BTreeSet<String>,
}
fn validate_resource_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 256
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
        "invalid note resource ID"
    );
    Ok(())
}
fn inspect_document(document: &serde_json::Value) -> Result<DocInfo> {
    ensure!(
        document.get("format_version").and_then(|v| v.as_u64()) == Some(1),
        "unsupported structured note format"
    );
    let id = document
        .get("note_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("missing note identity"))?
        .to_owned();
    validate_id(&id)?;
    let revision = document
        .get("revision")
        .and_then(|v| v.as_u64())
        .filter(|n| *n > 0)
        .ok_or_else(|| anyhow!("invalid note revision"))?;
    ensure!(
        document.get("title").and_then(|v| v.as_str()).is_some(),
        "missing note title"
    );
    let blocks = document
        .get("blocks")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("missing note blocks"))?;
    ensure!(blocks.len() <= 100_000, "too many note blocks");
    let mut block_ids = BTreeSet::new();
    let mut resources = BTreeSet::new();
    for block in blocks {
        let block_id = block
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("missing block ID"))?;
        validate_id(block_id)?;
        ensure!(block_ids.insert(block_id), "duplicate note block ID");
        let content = block
            .get("content")
            .ok_or_else(|| anyhow!("missing block content"))?;
        let kind = content
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("missing block kind"))?;
        ensure!(!kind.is_empty() && kind.len() <= 64, "invalid block kind");
        if kind == "image" {
            let resource_id = content
                .get("resource_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing image resource ID"))?;
            validate_resource_id(resource_id)?;
            resources.insert(resource_id.to_owned());
        }
    }
    Ok(DocInfo {
        id,
        revision,
        resources,
    })
}
pub(crate) fn validate_note_manifest(note: &Note) -> Result<()> {
    if let Some(doc) = &note.document {
        validate_stored(doc, "notes/")?;
        let mut seen = BTreeSet::new();
        for res in &note.resources {
            validate_resource_id(&res.resource_id)?;
            ensure!(seen.insert(&res.resource_id), "duplicate note resource ID");
            validate_stored(&res.stored_file(), "notes/")?;
        }
    } else {
        ensure!(
            note.resources.is_empty(),
            "plain note has undeclared rich resources"
        );
    }
    Ok(())
}
pub(crate) fn verify_note_document(unit: &Path, note: &Note) -> Result<()> {
    let Some(doc) = &note.document else {
        return Ok(());
    };
    let data: serde_json::Value = read_unit_json(unit, &doc.relative_path)?;
    verify_note_document_value(&data, note)
}
/// Only a writer materializing a new merge revision may inspect its staged
/// document; normal readers and history verification never see pending records.
pub(crate) fn verify_note_document_staged(unit: &Path, note: &Note) -> Result<()> {
    let Some(doc) = &note.document else {
        return Ok(());
    };
    if unit_pack::is_packed(unit) && unit_pack::stored(unit, &doc.relative_path)?.is_none() {
        let raw = unit_pack::read_pending(unit, &doc.relative_path)?;
        ensure!(
            raw.len() as u64 == doc.size && hex::encode(Sha256::digest(&raw)) == doc.sha256,
            "staged rich note checksum mismatch"
        );
        let data: serde_json::Value = serde_json::from_slice(&raw)?;
        verify_note_document_value(&data, note)
    } else {
        verify_note_document(unit, note)
    }
}
pub(crate) fn verify_note_document_value(data: &serde_json::Value, note: &Note) -> Result<()> {
    reader_assistant::verify_document_value(data,note)?;
    let info = inspect_document(data)?;
    ensure!(info.id == note.id, "structured note identity mismatch");
    let declared = note
        .resources
        .iter()
        .map(|r| r.resource_id.clone())
        .collect::<BTreeSet<_>>();
    ensure!(
        declared == info.resources,
        "structured note resource references differ from manifest"
    );
    Ok(())
}
fn prepare_note(
    unit: &Path,
    document: &serde_json::Value,
    markdown: &str,
    new_resources: &[NoteResourceInput],
    old: Option<&Note>,
) -> Result<Note> {
    ensure!(document.get("reader_assistant").is_none()&&old.is_none_or(|n|n.reader_assistant.is_none()),
        "Use dedicated reading-assistant record operations");
    let info = inspect_document(document)?;
    let mut available: BTreeMap<String, NoteResource> = old
        .map(|n| {
            n.resources
                .iter()
                .map(|r| (r.resource_id.clone(), r.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut seen = BTreeSet::new();
    for input in new_resources {
        validate_resource_id(&input.resource_id)?;
        ensure!(
            seen.insert(&input.resource_id),
            "duplicate supplied resource"
        );
        ensure!(
            info.resources.contains(&input.resource_id),
            "supplied note resource is not referenced by a block"
        );
        // Do not execute or auto-open any note resource. A renderer separately checks media type.
        let rel = format!(
            "notes/{}-resources/{}{}",
            info.id,
            Uuid::new_v4(),
            safe_extension(&input.path)
        );
        let f = store_file(unit, &rel, &input.path)?;
        available.insert(
            input.resource_id.clone(),
            NoteResource {
                resource_id: input.resource_id.clone(),
                file_name: file_name(&input.path)?,
                relative_path: f.relative_path,
                sha256: f.sha256,
                size: f.size,
            },
        );
    }
    let mut resources = Vec::new();
    for id in &info.resources {
        let res = available
            .remove(id)
            .ok_or_else(|| anyhow!("missing note resource: {id}"))?;
        let file = checked_file(unit, &res.relative_path)?;
        ensure!(
            hash_file(&file, &res.relative_path)? == res.stored_file(),
            "note resource checksum mismatch"
        );
        resources.push(res);
    }
    let version = Uuid::new_v4().to_string();
    let document_bytes = serde_json::to_vec_pretty(document)?;
    ensure!(
        document_bytes.len() as u64 <= MAX_JSON_BYTES,
        "structured note document too large"
    );
    let doc = store_bytes(
        unit,
        &format!("notes/{}-{version}.json", info.id),
        &document_bytes,
    )?;
    let projected = store_bytes(
        unit,
        &format!("notes/{}-{version}.md", info.id),
        markdown.as_bytes(),
    )?;
    let note = Note {
        id: info.id,
        text: markdown.into(),
        relative_path: projected.relative_path,
        sha256: projected.sha256,
        size: projected.size,
        document: Some(doc),
        resources,
        evidence: None,
        reader_assistant:None,
    };
    validate_note_manifest(&note)?;
    Ok(note)
}
fn read_note_document(unit: &Path, note: &Note) -> Result<Option<serde_json::Value>> {
    let Some(doc) = &note.document else {
        return Ok(None);
    };
    ensure!(
        hash_unit_file(unit, &doc.relative_path)? == *doc,
        "structured note checksum mismatch"
    );
    verify_note_document(unit, note)?;
    Ok(Some(read_unit_json(unit, &doc.relative_path)?))
}
impl LibraryReader {
    /// Verified current note document without acquiring the library writer or
    /// exposing its physical/packed storage path to another subsystem.
    pub fn load_note_document(&self,item_id:&str,note_id:&str)->Result<Option<serde_json::Value>>{
        validate_id(item_id)?;
        validate_id(note_id)?;
        let m=self.load(item_id)?;
        ensure!(!m.deleted,"item deleted");
        let note=m.notes.iter().find(|n|n.id==note_id).ok_or_else(||anyhow!("note not found"))?;
        let unit=self.root().join("units").join(item_id);
        checked_dir(&unit)?;
        read_note_document(&unit,note)
    }
}
impl Library {
    pub fn add_structured_note(
        &mut self,
        item_id: &str,
        document: &serde_json::Value,
        markdown: &str,
        resources: &[NoteResourceInput],
    ) -> Result<String> {
        let mut m = self.load(item_id)?;
        ensure!(!m.deleted, "item is deleted");
        let unit = self.unit_path(item_id)?;
        let info = inspect_document(document)?;
        ensure!(
            info.revision == 1,
            "new note document must start at revision 1"
        );
        ensure!(
            !m.notes.iter().any(|n| n.id == info.id),
            "note ID already exists"
        );
        let note = prepare_note(&unit, document, markdown, resources, None)?;
        let id = note.id.clone();
        m.notes.push(note);
        self.commit(m)?;
        Ok(id)
    }
    pub fn update_structured_note(
        &mut self,
        item_id: &str,
        note_id: &str,
        expected_note_revision: u64,
        document: &serde_json::Value,
        markdown: &str,
        resources: &[NoteResourceInput],
    ) -> Result<()> {
        let unit = self.unit_path(item_id)?;
        let mut m = self.load(item_id)?;
        ensure!(!m.deleted, "item is deleted");
        let index = m
            .notes
            .iter()
            .position(|n| n.id == note_id)
            .ok_or_else(|| anyhow!("note not found"))?;
        let old = m.notes[index].clone();
        let current = self
            .load_note_document(item_id, note_id)?
            .ok_or_else(|| anyhow!("note is plain text"))?;
        let previous = inspect_document(&current)?;
        let next = inspect_document(document)?;
        ensure!(
            next.id == note_id
                && previous.revision == expected_note_revision
                && next.revision
                    == expected_note_revision
                        .checked_add(1)
                        .ok_or_else(|| anyhow!("note revision overflow"))?,
            "stale or invalid structured note revision"
        );
        m.notes[index] = prepare_note(&unit, document, markdown, resources, Some(&old))?;
        self.commit(m)
    }
    pub fn load_note_document(
        &self,
        item_id: &str,
        note_id: &str,
    ) -> Result<Option<serde_json::Value>> {
        let m = self.load(item_id)?;
        let note = m
            .notes
            .iter()
            .find(|n| n.id == note_id)
            .ok_or_else(|| anyhow!("note not found"))?;
        read_note_document(&self.unit_path(item_id)?, note)
    }
    pub fn load_note_document_at(
        &self,
        item_id: &str,
        note_id: &str,
        unit_revision: u64,
    ) -> Result<Option<serde_json::Value>> {
        let m = self.load_revision(item_id, unit_revision)?;
        let note = m
            .notes
            .iter()
            .find(|n| n.id == note_id)
            .ok_or_else(|| anyhow!("note not present in historical revision"))?;
        read_note_document(&self.unit_path(item_id)?, note)
    }
    pub fn note_history(&self, item_id: &str, note_id: &str) -> Result<Vec<NoteHistoryEntry>> {
        let unit = self.unit_path(item_id)?;
        let mut history = Vec::new();
        let mut last: Option<Note> = None;
        for rev in revisions(&unit)? {
            let m = self.load_revision(item_id, rev)?;
            let note = m.notes.iter().find(|n| n.id == note_id).cloned();
            if note == last {
                continue;
            }
            if let Some(n) = &note {
                let note_revision = read_note_document(&unit, n)?
                    .map(|d| inspect_document(&d).map(|i| i.revision))
                    .transpose()?;
                history.push(NoteHistoryEntry {
                    unit_revision: rev,
                    note_revision,
                    structured: n.document.is_some(),
                    preview: n.text.chars().take(160).collect(),
                });
            }
            last = note;
        }
        Ok(history)
    }
    /// Restore only this note's historical state, preserving other current unit fields.
    /// A rich document obtains a new note revision (> all preserved revisions), with
    /// its original owned resources. Nothing is overwritten or removed.
    pub fn restore_note_revision(
        &mut self,
        item_id: &str,
        note_id: &str,
        historical_unit_revision: u64,
        expected_unit_revision: u64,
    ) -> Result<()> {
        let unit = self.unit_path(item_id)?;
        let mut current = self.load(item_id)?;
        ensure!(
            !current.deleted && current.revision == expected_unit_revision,
            "stale note restore preview"
        );
        let historical = self.load_revision(item_id, historical_unit_revision)?;
        let old = historical
            .notes
            .iter()
            .find(|n| n.id == note_id)
            .ok_or_else(|| anyhow!("note absent from selected history"))?
            .clone();
        ensure!(old.reader_assistant.is_none()&&current.notes.iter().find(|n|n.id==note_id).is_none_or(|n|n.reader_assistant.is_none()),
            "Use literature history or dedicated reading-assistant record operations");
        let restored = if let Some(mut document) = read_note_document(&unit, &old)? {
            let max = self
                .note_history(item_id, note_id)?
                .into_iter()
                .filter_map(|e| e.note_revision)
                .max()
                .unwrap_or(0);
            document["revision"] = serde_json::json!(max
                .checked_add(1)
                .ok_or_else(|| anyhow!("note revision overflow"))?);
            prepare_note(&unit, &document, &old.text, &[], Some(&old))?
        } else {
            ensure!(
                hash_unit_file(&unit, &old.relative_path)?
                    == StoredFile {
                        relative_path: old.relative_path.clone(),
                        sha256: old.sha256.clone(),
                        size: old.size
                    },
                "historical note checksum mismatch"
            );
            old
        };
        if let Some(index) = current.notes.iter().position(|n| n.id == note_id) {
            current.notes[index] = restored;
        } else {
            current.notes.push(restored);
        }
        self.commit(current)
    }
    pub fn note_resource_path(
        &self,
        item_id: &str,
        note_id: &str,
        resource_id: &str,
    ) -> Result<PathBuf> {
        let m = self.load(item_id)?;
        let note = m
            .notes
            .iter()
            .find(|n| n.id == note_id)
            .ok_or_else(|| anyhow!("note not found"))?;
        let r = note
            .resources
            .iter()
            .find(|r| r.resource_id == resource_id)
            .ok_or_else(|| anyhow!("note resource not found"))?;
        let path = checked_file(&self.unit_path(item_id)?, &r.relative_path)?;
        ensure!(
            hash_file(&path, &r.relative_path)? == r.stored_file(),
            "note resource checksum mismatch"
        );
        Ok(path)
    }
}
pub(crate) fn copy_structured_note(
    unit: &Path,
    src: &Path,
    note: &Note,
    new_id: &str,
) -> Result<Note> {
    let doc = note
        .document
        .as_ref()
        .ok_or_else(|| anyhow!("missing rich document"))?;
    let mut document: serde_json::Value = read_unit_json(src, &doc.relative_path)?;
    document["note_id"] = serde_json::Value::String(new_id.into());
    document["revision"] = serde_json::json!(1);
    let inputs = note
        .resources
        .iter()
        .map(|r| {
            Ok(NoteResourceInput {
                resource_id: r.resource_id.clone(),
                path: checked_file(src, &r.relative_path)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut copied = prepare_note(unit, &document, &note.text, &inputs, None)?;
    for resource in &mut copied.resources {
        if let Some(old) = note
            .resources
            .iter()
            .find(|r| r.resource_id == resource.resource_id)
        {
            resource.file_name = old.file_name.clone();
        }
    }
    Ok(copied)
}
