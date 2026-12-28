//! Local reverse note-reference discovery. Authority is the current immutable
//! structured note document, not Markdown, FTS, or a hyperlink's text.
//! Bounded cursor pages never claim total completeness until all source units
//! have been visited without unsupported/corrupt sources. No sidecar authority.
use super::*;
use serde_json::Value;
pub(crate) mod indexed;
pub use indexed::BacklinkIndexReport;

const MAX_UNITS: usize = 100_000;
const PAGE_UNITS: usize = 512;
const PAGE_NOTES: usize = 2048;
const PAGE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_LINK_BYTES: usize = 256 * 1024;
const MAX_EDGES: usize = 20_000;
const MAX_PAGE_HITS: usize = 200;
const MAX_PAGE_HIT_BYTES: usize = 4 * 1024 * 1024;
// Separate actual expanded + stored frame proof bound. No stat-identity
// cache can substitute for fresh packed source validation.
const MAX_PACK_PROOF_BYTES: u64 = 256 * 1024 * 1024;
const MAX_PACK_PROOF_FRAMES: usize = 2048;
const MAX_WARNINGS: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NoteLinkTarget {
    pub unit_id: String,
    #[serde(default)]
    pub attachment_id: Option<String>,
    #[serde(default)]
    pub attachment_version: Option<u64>,
    #[serde(default)]
    pub annotation_id: Option<String>,
    #[serde(default)]
    pub block_id: Option<String>,
}
impl NoteLinkTarget {
    fn validate(&self) -> Result<()> {
        validate_id(&self.unit_id)?;
        for id in [&self.attachment_id, &self.annotation_id, &self.block_id]
            .into_iter()
            .flatten()
        {
            validate_id(id)?;
        }
        ensure!(
            self.attachment_version
                .is_none_or(|v| v > 0 && self.attachment_id.is_some()),
            "attachment version requires an exact attachment"
        );
        Ok(())
    }
    fn matches(&self, v: &Value) -> bool {
        v["unit_id"].as_str() == Some(self.unit_id.as_str())
            && self
                .attachment_id
                .as_deref()
                .is_none_or(|s| v["attachment_id"].as_str() == Some(s))
            && self
                .attachment_version
                .is_none_or(|n| v["attachment_version"].as_u64() == Some(n))
            && self
                .annotation_id
                .as_deref()
                .is_none_or(|s| v["annotation_id"].as_str() == Some(s))
            && self
                .block_id
                .as_deref()
                .is_none_or(|s| v["block_id"].as_str() == Some(s))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteBacklinkQuery {
    pub target: NoteLinkTarget,
    #[serde(default)]
    pub after: Option<NoteBacklinkCursor>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}
fn default_limit() -> usize {
    50
}

/// Opaque resumable local scan position. A cursor is not an authorization or
/// a cross-library identifier; any native/index mutation invalidates it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NoteBacklinkCursor {
    generation: String,
    target: NoteLinkTarget,
    // None note => whole unit visited; None block => whole note visited;
    // otherwise resume after exact source block + occurrence.
    unit_id: String,
    note_id: Option<String>,
    block_id: Option<String>,
    occurrence: Option<u32>,
    incomplete: bool,
}
impl NoteBacklinkCursor {
    fn validate(&self) -> Result<()> {
        validate_id(&self.unit_id)?;
        if let Some(s) = &self.note_id {
            validate_id(s)?;
        }
        if let Some(s) = &self.block_id {
            validate_id(s)?;
        }
        ensure!(
            self.block_id.is_some() == self.occurrence.is_some()
                && (self.block_id.is_none() || self.note_id.is_some()),
            "invalid backlink cursor"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoteBacklink {
    pub source_unit_id: String,
    pub source_unit_revision: u64,
    pub source_note_id: String,
    pub source_note_revision: u64,
    pub source_block_id: String,
    pub source_document_sha256: String,
    pub occurrence: u32,
    pub source_link: Value,
    pub source_note_title: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteBacklinkPage {
    #[serde(default)]
    pub indexed: bool,
    pub hits: Vec<NoteBacklink>,
    pub next: Option<NoteBacklinkCursor>,
    pub warnings: Vec<String>,
    /// True only if every source through the terminal page was checked.
    pub scan_complete: bool,
    pub scanned_units: usize,
    pub scanned_notes: usize,
    pub target_unit_status: String,
}

#[derive(Debug)]
pub(crate) struct ExtractedLink {
    pub block_id: String,
    pub occurrence: u32,
    pub source_link: Value,
}
fn obj<'a>(v: &'a Value, label: &str) -> Result<&'a serde_json::Map<String, Value>> {
    v.as_object()
        .with_context(|| format!("invalid {label} object"))
}
fn array<'a>(v: &'a Value, label: &str) -> Result<&'a Vec<Value>> {
    v.as_array()
        .with_context(|| format!("invalid {label} array"))
}
fn kind<'a>(v: &'a Value, label: &str) -> Result<&'a str> {
    v.get("kind")
        .and_then(Value::as_str)
        .with_context(|| format!("missing {label} kind"))
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("missing {key} text"))
}
fn opt_str<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => Ok(Some(x.as_str().with_context(|| format!("invalid {key}"))?)),
    }
}
fn opt_u64(v: &Value, key: &str) -> Result<Option<u64>> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => Ok(Some(x.as_u64().with_context(|| format!("invalid {key}"))?)),
    }
}
fn source_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn keys(v: &Value, allowed: &[&str], label: &str) -> Result<()> {
    ensure!(
        obj(v, label)?.keys().all(|k| allowed.contains(&k.as_str())),
        "unknown {label} field; reference coverage incomplete"
    );
    Ok(())
}
fn rect(v: &Value) -> Result<()> {
    let r = array(v, "PDF rect")?;
    ensure!(r.len() == 4, "invalid PDF rect dimensions");
    let n = r
        .iter()
        .map(|x| {
            x.as_f64()
                .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
                .context("invalid normalized coordinate")
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(n[0] < n[2] && n[1] < n[3], "invalid PDF rect extent");
    Ok(())
}
fn validate_source_link(v: &Value) -> Result<()> {
    keys(
        v,
        &[
            "unit_id",
            "attachment_id",
            "attachment_version",
            "delta_id",
            "page",
            "timestamp_ms",
            "end_timestamp_ms",
            "chapter",
            "fragment",
            "annotation_id",
            "block_id",
            "anchor",
            "label",
        ],
        "source locator",
    )?;
    ensure!(
        source_id(text(v, "unit_id")?),
        "invalid source unit identity"
    );
    text(v, "label")?;
    for k in ["attachment_id", "annotation_id", "delta_id"] {
        if let Some(s) = opt_str(v, k)? {
            ensure!(source_id(s), "invalid {k}");
        }
    }
    if let Some(b) = opt_str(v, "block_id")? {
        validate_id(b)?;
    }
    let attachment = opt_str(v, "attachment_id")?;
    let ver = opt_u64(v, "attachment_version")?;
    let page = opt_u64(v, "page")?;
    let chapter = opt_u64(v, "chapter")?;
    let time = opt_u64(v, "timestamp_ms")?;
    let end = opt_u64(v, "end_timestamp_ms")?;
    let fragment = opt_str(v, "fragment")?;
    ensure!(
        ver.is_none_or(|n| n > 0 && attachment.is_some())
            && page.is_none_or(|n| n > 0 && n <= u32::MAX as u64 && attachment.is_some())
            && chapter.is_none_or(|n| n > 0 && n <= u32::MAX as u64 && attachment.is_some())
            && (time.is_none() || attachment.is_some())
            && end.is_none_or(|n| time.is_some_and(|t| n >= t))
            && (opt_str(v, "delta_id")?.is_none() || attachment.is_some())
            && fragment.is_none_or(|s| attachment.is_some()
                && !s.is_empty()
                && s.len() <= 512
                && !s.chars().any(char::is_control)),
        "inconsistent source locator"
    );
    let anchor = v.get("anchor").filter(|x| !x.is_null());
    ensure!(
        (page.is_none() && anchor.is_none()
            || time.is_none() && chapter.is_none() && fragment.is_none())
            && (time.is_none() || chapter.is_none() && fragment.is_none()),
        "conflicting source location kinds"
    );
    if let Some(a) = anchor {
        keys(
            a,
            &["page", "rect", "rects", "quote", "prefix", "suffix"],
            "PDF anchor",
        )?;
        let n = opt_u64(a, "page")?.context("missing anchor page")?;
        ensure!(
            n > 0 && n <= u32::MAX as u64 && page.is_none_or(|p| p == n),
            "invalid anchor page"
        );
        rect(&a["rect"])?;
        if let Some(rects) = a.get("rects") {
            let rs = array(rects, "PDF rects")?;
            ensure!(rs.len() <= 4096, "too many source rectangles");
            for r in rs {
                rect(r)?;
            }
        }
        for k in ["quote", "prefix", "suffix"] {
            opt_str(a, k)?;
        }
    }
    ensure!(
        serde_json::to_vec(v)?.len() <= MAX_LINK_BYTES,
        "source locator exceeds bounded reverse projection"
    );
    Ok(())
}
fn add(out: &mut Vec<ExtractedLink>, block: &str, ordinal: &mut u32, v: &Value) -> Result<()> {
    validate_source_link(v)?;
    ensure!(
        out.len() < MAX_EDGES,
        "note reverse reference count exceeds bounded projection"
    );
    out.push(ExtractedLink {
        block_id: block.into(),
        occurrence: *ordinal,
        source_link: v.clone(),
    });
    *ordinal = ordinal
        .checked_add(1)
        .context("reference occurrence overflow")?;
    Ok(())
}
fn inlines(out: &mut Vec<ExtractedLink>, block: &str, ordinal: &mut u32, v: &Value) -> Result<()> {
    let items = array(v, "inline content")?;
    ensure!(items.len() <= MAX_EDGES, "too many inlines");
    for inline in items {
        let mut i = inline;
        if kind(i, "inline")? == "formatted" {
            keys(i, &["kind", "content", "marks"], "formatted inline")?;
            let marks = obj(&i["marks"], "marks")?;
            ensure!(
                marks.keys().all(|k| matches!(
                    k.as_str(),
                    "bold" | "italic" | "strikethrough" | "underline"
                )) && marks.values().all(Value::is_boolean)
                    && marks.values().any(|v| v.as_bool() == Some(true)),
                "invalid inline marks"
            );
            i = &i["content"];
            ensure!(
                matches!(kind(i, "inline")?, "text" | "code" | "link" | "citation"),
                "unsupported formatted inline content"
            );
        }
        match kind(i, "inline")? {
            "citation" => {
                keys(i, &["kind", "source"], "citation")?;
                add(out, block, ordinal, &i["source"])?;
            }
            "text" | "bold" | "italic" | "code" => {
                keys(i, &["kind", "text"], "text inline")?;
                text(i, "text")?;
            }
            "link" => {
                keys(i, &["kind", "text", "url"], "link")?;
                text(i, "text")?;
                text(i, "url")?;
            }
            _ => bail!("unsupported inline kind; backlink coverage incomplete"),
        }
    }
    Ok(())
}

/// Strict projection of known format1 typed note references. Unknown block,
/// inline or locator fields fail explicitly; never search arbitrary strings,
/// raw imported markup, URLs, Markdown, or a field named source recursively.
pub(crate) fn extract_links(v: &Value) -> Result<Vec<ExtractedLink>> {
    keys(
        v,
        &["format_version", "note_id", "revision", "title", "blocks"],
        "note document",
    )?;
    ensure!(
        v["format_version"].as_u64() == Some(1),
        "unsupported structured note format"
    );
    validate_id(text(v, "note_id")?)?;
    ensure!(
        v["revision"].as_u64().is_some_and(|n| n > 0),
        "invalid note revision"
    );
    text(v, "title")?;
    let blocks = array(&v["blocks"], "blocks")?;
    ensure!(blocks.len() <= MAX_EDGES, "too many note blocks");
    let mut ids = BTreeSet::new();
    let mut out = Vec::new();
    for b in blocks {
        keys(b, &["id", "content"], "block")?;
        let id = text(b, "id")?;
        validate_id(id)?;
        ensure!(ids.insert(id), "duplicate note block");
        let c = &b["content"];
        let mut ordinal = 0;
        match kind(c, "block")? {
            "paragraph" => {
                keys(c, &["kind", "content"], "paragraph")?;
                inlines(&mut out, id, &mut ordinal, &c["content"])?;
            }
            "heading" => {
                keys(c, &["kind", "level", "content"], "heading")?;
                inlines(&mut out, id, &mut ordinal, &c["content"])?;
            }
            "task" => {
                keys(c, &["kind", "done", "content"], "task")?;
                inlines(&mut out, id, &mut ordinal, &c["content"])?;
            }
            "quote" => {
                keys(c, &["kind", "content", "source"], "quote")?;
                inlines(&mut out, id, &mut ordinal, &c["content"])?;
                if let Some(s) = c.get("source").filter(|x| !x.is_null()) {
                    add(&mut out, id, &mut ordinal, s)?;
                }
            }
            "bulleted" | "numbered" => {
                keys(c, &["kind", "items"], "list")?;
                for i in array(&c["items"], "list items")? {
                    inlines(&mut out, id, &mut ordinal, i)?;
                }
            }
            "reference" => {
                keys(c, &["kind", "source"], "reference")?;
                add(&mut out, id, &mut ordinal, &c["source"])?;
            }
            "image" => {
                keys(c, &["kind", "resource_id", "alt", "source"], "image")?;
                if let Some(s) = c.get("source").filter(|v| !v.is_null()) {
                    add(&mut out, id, &mut ordinal, s)?;
                }
            }
            "code" => keys(c, &["kind", "language", "text"], "code")?,
            "formula" => keys(c, &["kind", "latex"], "formula")?,
            "table" => keys(c, &["kind", "headers", "rows"], "table")?,
            "divider" => keys(c, &["kind"], "divider")?,
            "imported_markup" => keys(c, &["kind", "format", "source"], "imported markup")?,
            _ => bail!("unsupported note block kind; backlink coverage incomplete"),
        }
    }
    out.sort_by(|a, b| (&a.block_id, a.occurrence).cmp(&(&b.block_id, b.occurrence)));
    Ok(out)
}

fn document(
    unit: &Path,
    note: &Note,
    snapshot: Option<&unit_pack::VerifiedPackSnapshot>,
    pack_budget: &mut unit_pack::PackReadBudget,
) -> Result<(Value, String, u64)> {
    let doc = note.document.as_ref().context("not a structured note")?;
    ensure!(
        doc.size <= MAX_JSON_BYTES,
        "note document exceeds bounded read"
    );
    let bytes = if let Some(snapshot) = snapshot {
        snapshot.read(&doc.relative_path, pack_budget)?
    } else {
        ensure!(
            !unit_pack::is_packed(unit),
            "native source representation changed during reverse scan"
        );
        read_unit_bytes(unit, &doc.relative_path, MAX_JSON_BYTES)?
    };
    ensure!(
        bytes.len() as u64 == doc.size && hex::encode(Sha256::digest(&bytes)) == doc.sha256,
        "structured note content checksum mismatch"
    );
    let v: Value = serde_json::from_slice(&bytes)?;
    rich_notes::verify_note_document_value(&v, note)?;
    let revision = v["revision"].as_u64().context("invalid note revision")?;
    Ok((v, doc.sha256.clone(), revision))
}
fn mark_warning(warnings: &mut Vec<String>, incomplete: &mut bool, message: String) {
    *incomplete = true;
    if warnings.len() < MAX_WARNINGS {
        warnings.push(message);
    }
}
fn pack_budget() -> unit_pack::PackReadBudget {
    unit_pack::PackReadBudget {
        bytes: MAX_PACK_PROOF_BYTES,
        frames: MAX_PACK_PROOF_FRAMES,
    }
}
fn fresh_load(
    lib: &Library,
    id: &str,
    budget: &mut unit_pack::PackReadBudget,
) -> Result<(UnitManifest, Option<unit_pack::VerifiedPackSnapshot>)> {
    let unit = lib.unit_path(id)?;
    if !unit_pack::is_packed(&unit) {
        return Ok((lib.load(id)?, None));
    }
    let snapshot = unit_pack::verify_fresh_bounded(&unit, budget)?;
    let revision = snapshot.revision()?;
    let h: UnitHeader = serde_json::from_slice(&snapshot.read("unit.json", budget)?)?;
    ensure!(
        h.format == UNIT_FORMAT_MAGIC && h.format_version == FORMAT_VERSION && h.id == id,
        "packed source header identity mismatch"
    );
    let raw = snapshot.read(&revision_path(revision), budget)?;
    ensure!(
        raw.len() as u64 <= MAX_JSON_BYTES,
        "manifest exceeds bounded read"
    );
    let m: UnitManifest = serde_json::from_slice(&raw)?;
    validate_manifest(&m)?;
    ensure!(
        m.id == id && m.revision == revision,
        "packed source manifest identity mismatch"
    );
    // A clean current native projection must still correspond to the
    // exact manifest; external authority edits/regression require reopen.
    let prior = index::projection_state(&lib.db, id)?
        .context("current source projection missing; rebuild")?;
    ensure!(
        prior.revision == revision && prior.manifest_sha256 == hex::encode(Sha256::digest(&raw)),
        "current native manifest differs from committed revision; recover or reopen"
    );
    Ok((m, Some(snapshot)))
}
fn generation_for_scan(lib: &Library) -> Result<String> {
    let (generation, dirty): (String, bool) = lib.db.query_row(
        "SELECT generation,dirty FROM index_generation WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        !dirty,
        "local projection has pending mutation; recover before reverse reference scan"
    );
    Ok(generation)
}
impl Library {
    /// Bounded exact local reverse lookup, currently an authoritative scanner
    /// instead of relying on an unchecked/disposable reverse index. Cursor
    /// pages of up to 200 verified references and 512 units. Target can be
    /// absent: source references remain authoritative and unresolved.
    pub fn note_backlinks(&self, q: &NoteBacklinkQuery) -> Result<NoteBacklinkPage> {
        q.target.validate()?;
        ensure!(
            (1..=MAX_PAGE_HITS).contains(&q.limit),
            "backlink limit must be 1–200"
        );
        let generation = generation_for_scan(self)?;
        if let Some(c) = &q.after {
            c.validate()?;
            ensure!(
                c.generation == generation && c.target == q.target,
                "stale or mismatched backlink cursor; restart scan"
            );
        }
        if let Ok(Some(page)) = indexed::query(self, q) {
            return Ok(page);
        }
        self.scan_note_backlinks(q)
    }
    fn scan_note_backlinks(&self, q: &NoteBacklinkQuery) -> Result<NoteBacklinkPage> {
        q.target.validate()?;
        ensure!(
            (1..=MAX_PAGE_HITS).contains(&q.limit),
            "backlink limit must be 1–200"
        );
        let generation = generation_for_scan(self)?;
        if let Some(c) = &q.after {
            c.validate()?;
            ensure!(
                c.generation == generation && c.target == q.target,
                "stale or mismatched backlink cursor; restart scan"
            );
        }
        let mut page = NoteBacklinkPage {
            indexed: false,
            hits: Vec::new(),
            next: None,
            warnings: Vec::new(),
            scan_complete: false,
            scanned_units: 0,
            scanned_notes: 0,
            target_unit_status: match fresh_load(self, &q.target.unit_id, &mut pack_budget()) {
                Ok((m, _)) if m.deleted => "deleted",
                Ok(_) => "live",
                Err(_) => "missing_or_unverified",
            }
            .into(),
        };
        let mut incomplete = q.after.as_ref().is_some_and(|c| c.incomplete);
        let units = self.root.join("units");
        checked_dir(&units)?;
        let mut ids = Vec::new();
        for (i, e) in fs::read_dir(&units)?.enumerate() {
            ensure!(
                i < MAX_UNITS,
                "native unit count exceeds bounded backlink inventory; no complete result"
            );
            let e = e?;
            let os = e.file_name();
            if let Some(id) = os.to_str().filter(|s| validate_id(s).is_ok()) {
                ids.push(id.to_owned());
            } else {
                mark_warning(
                    &mut page.warnings,
                    &mut incomplete,
                    "unrecognized native unit directory; reverse scan incomplete".into(),
                );
            }
        }
        ids.sort_unstable();
        let mut position = q.after.clone();
        let mut bytes = 0u64;
        let mut pack_budget = pack_budget();
        let mut hit_bytes = 0usize;
        let mut paused = false;
        macro_rules! advance {
            ($u:expr,$n:expr,$b:expr,$o:expr) => {{
                position = Some(NoteBacklinkCursor {
                    generation: generation.clone(),
                    target: q.target.clone(),
                    unit_id: $u.to_owned(),
                    note_id: $n,
                    block_id: $b,
                    occurrence: $o,
                    incomplete,
                });
            }};
        }
        'units: for id in ids {
            let resume = q.after.as_ref().filter(|c| c.unit_id == id);
            if q.after
                .as_ref()
                .is_some_and(|c| id < c.unit_id || id == c.unit_id && c.note_id.is_none())
            {
                continue;
            }
            if page.scanned_units >= PAGE_UNITS {
                paused = true;
                break;
            }
            page.scanned_units += 1;
            let unit = units.join(&id);
            let (m, snapshot) = match fresh_load(self, &id, &mut pack_budget) {
                Ok((m, snapshot)) if !m.deleted => (m, snapshot),
                Ok(_) => {
                    advance!(&id, None, None, None);
                    continue;
                }
                Err(e) => {
                    mark_warning(
                        &mut page.warnings,
                        &mut incomplete,
                        format!("unit {id}: {e:#}"),
                    );
                    advance!(&id, None, None, None);
                    continue;
                }
            };
            let mut notes = m
                .notes
                .iter()
                .filter(|n| n.document.is_some())
                .collect::<Vec<_>>();
            notes.sort_by(|a, b| a.id.cmp(&b.id));
            for note in notes {
                let resume_note = resume.filter(|c| c.note_id.as_deref() == Some(note.id.as_str()));
                if resume.and_then(|c| c.note_id.as_ref()).is_some_and(|n| {
                    note.id < *n
                        || note.id == *n && resume_note.is_some_and(|c| c.block_id.is_none())
                }) {
                    continue;
                }
                let size = note.document.as_ref().unwrap().size;
                if page.scanned_notes >= PAGE_NOTES
                    || bytes.saturating_add(size) > PAGE_BYTES && page.scanned_notes > 0
                {
                    paused = true;
                    break 'units;
                }
                page.scanned_notes += 1;
                bytes = bytes.saturating_add(size.min(PAGE_BYTES));
                let (value, sha, revision, refs) =
                    match document(&unit, note, snapshot.as_ref(), &mut pack_budget)
                        .and_then(|(v, s, r)| extract_links(&v).map(|links| (v, s, r, links)))
                    {
                        Ok(v) => v,
                        Err(e) => {
                            mark_warning(
                                &mut page.warnings,
                                &mut incomplete,
                                format!("unit {id} note {}: {e:#}", note.id),
                            );
                            advance!(&id, Some(note.id.clone()), None, None);
                            continue;
                        }
                    };
                let title = text(&value, "title")?;
                // Huge title does not emit unbounded private output, nor
                // silently drop references; display title explicitly bounded.
                let title: String = title.chars().take(512).collect();
                for r in refs {
                    if resume_note
                        .and_then(|c| c.block_id.as_ref())
                        .is_some_and(|b| {
                            r.block_id < *b
                                || r.block_id == *b
                                    && r.occurrence <= resume_note.unwrap().occurrence.unwrap()
                        })
                    {
                        continue;
                    }
                    if q.target.matches(&r.source_link) {
                        let size = serde_json::to_vec(&r.source_link)?
                            .len()
                            .saturating_add(title.len())
                            .saturating_add(512);
                        if page.hits.len() >= q.limit
                            || hit_bytes.saturating_add(size) > MAX_PAGE_HIT_BYTES
                        {
                            paused = true;
                            break 'units;
                        }
                        hit_bytes = hit_bytes.saturating_add(size);
                        page.hits.push(NoteBacklink {
                            source_unit_id: id.clone(),
                            source_unit_revision: m.revision,
                            source_note_id: note.id.clone(),
                            source_note_revision: revision,
                            source_block_id: r.block_id.clone(),
                            source_document_sha256: sha.clone(),
                            occurrence: r.occurrence,
                            source_link: r.source_link,
                            source_note_title: title.clone(),
                        });
                    }
                    advance!(
                        &id,
                        Some(note.id.clone()),
                        Some(r.block_id),
                        Some(r.occurrence)
                    );
                }
                advance!(&id, Some(note.id.clone()), None, None);
            }
            advance!(&id, None, None, None);
        }
        ensure!(
            generation_for_scan(self)? == generation,
            "native generation changed during reverse scan"
        );
        if paused {
            let mut c = position.context("reverse scan failed to make bounded progress")?;
            c.incomplete = incomplete;
            page.next = Some(c);
        }
        page.scan_complete = !paused && !incomplete;
        Ok(page)
    }
    /// Revalidate the exact saved source document and occurrence before
    /// opening the note. Current edits/removal fail closed; the caller can
    /// explicitly open immutable history separately, never guessed content.
    pub fn verify_note_backlink(&self, hit: &NoteBacklink) -> Result<Value> {
        self.verify_note_backlink_budgeted(hit, &mut pack_budget())
    }
    fn verify_note_backlink_budgeted(
        &self,
        hit: &NoteBacklink,
        pack_budget: &mut unit_pack::PackReadBudget,
    ) -> Result<Value> {
        let (m, snapshot) = fresh_load(self, &hit.source_unit_id, pack_budget)?;
        ensure!(
            !m.deleted && m.revision == hit.source_unit_revision,
            "stale backlink unit revision"
        );
        let note = m
            .notes
            .iter()
            .find(|n| n.id == hit.source_note_id)
            .context("source note removed")?;
        let (v, sha, revision) = document(
            &self.unit_path(&m.id)?,
            note,
            snapshot.as_ref(),
            pack_budget,
        )?;
        ensure!(
            sha == hit.source_document_sha256 && revision == hit.source_note_revision,
            "stale backlink document revision"
        );
        ensure!(
            extract_links(&v)?
                .iter()
                .any(|r| r.block_id == hit.source_block_id
                    && r.occurrence == hit.occurrence
                    && r.source_link == hit.source_link),
            "backlink source occurrence changed"
        );
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn id() -> String {
        Uuid::new_v4().to_string()
    }
    fn query(unit: &str, limit: usize) -> NoteBacklinkQuery {
        NoteBacklinkQuery {
            target: NoteLinkTarget {
                unit_id: unit.into(),
                attachment_id: None,
                attachment_version: None,
                annotation_id: None,
                block_id: None,
            },
            after: None,
            limit,
        }
    }
    fn all(lib: &Library, mut q: NoteBacklinkQuery) -> Result<Vec<NoteBacklink>> {
        let mut hits = Vec::new();
        loop {
            let p = lib.note_backlinks(&q)?;
            assert!(p.warnings.is_empty(), "{:?}", p.warnings);
            hits.extend(p.hits);
            if let Some(c) = p.next {
                assert!(!p.scan_complete);
                q.after = Some(c);
            } else {
                assert!(p.scan_complete);
                break;
            }
        }
        Ok(hits)
    }
    #[test]
    fn exact_references_pagination_undo_deleted_unit_and_unit_only_recovery() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("initial");
        let mut lib = Library::open(&root)?;
        let a = lib.create("source research note")?;
        let b = lib.create("target PDF")?;
        let pdf = dir.path().join("original.pdf");
        // No synthetic rendering claim; immutable source bytes are exact.
        let original = b"%PDF-1.4\nself-authored source anchor fixture\n%%EOF\n";
        fs::write(&pdf, original)?;
        lib.add_attachment(&b, &pdf)?;
        let target = lib.load(&b)?.attachments[0].clone();
        let ann = id();
        let locator = json!({"unit_id":b,"attachment_id":target.id,"attachment_version":target.version,
            "annotation_id":ann,"page":3,"anchor":{"page":3,"rect":[0.1,0.2,0.5,0.6],"rects":[[0.1,0.2,0.5,0.3],[0.2,0.4,0.4,0.6]],"quote":"self-authored anchor","prefix":null,"suffix":null},
            "label":"page three"});
        let note = id();
        let block = id();
        let quote = id();
        let decoy = id();
        let mut doc = json!({"format_version":1,"note_id":note,"revision":1,"title":"research note","blocks":[
            {"id":block,"content":{"kind":"paragraph","content":[
                {"kind":"citation","source":locator},
                {"kind":"formatted","marks":{"bold":true,"italic":true},"content":{"kind":"citation","source":locator}}
            ]}},
            {"id":quote,"content":{"kind":"quote","content":[{"kind":"text","text":"observed quote"}],"source":locator}},
            {"id":decoy,"content":{"kind":"imported_markup","format":"html","source":format!("<a href='lit://unit/{b}'>literal legacy link</a>")}}
        ]});
        let id_note = lib.add_structured_note(&a, &doc, "independent projected note text", &[])?;
        assert_eq!(id_note, note);
        lib.add_note(
            &a,
            &format!("literal lit://unit/{b} is not a typed citation"),
        )?;
        let saved_rev = lib.load(&a)?.revision;
        let q = query(&b, 1);
        let page = lib.note_backlinks(&q)?;
        assert_eq!(page.hits.len(), 1);
        assert!(page.next.is_some());
        assert!(!page.scan_complete);
        let hits = all(&lib, q.clone())?;
        assert_eq!(hits.len(), 3);
        assert!(hits.iter().all(|h| h.source_unit_id == a
            && h.source_note_id == note
            && h.source_link == locator));
        for h in &hits {
            assert_eq!(lib.verify_note_backlink(h)?, doc);
        }
        let mut exact = query(&b, 200);
        exact.target.attachment_id = Some(target.id.clone());
        exact.target.attachment_version = Some(target.version);
        exact.target.annotation_id = Some(ann);
        assert_eq!(all(&lib, exact.clone())?.len(), 3);
        exact.target.attachment_version = Some(target.version + 1);
        assert!(all(&lib, exact)?.is_empty());

        let export_a = dir.path().join("a.lit");
        let export_b = dir.path().join("b.lit");
        lib.export_lit(&a, &export_a)?;
        lib.export_lit(&b, &export_b)?;
        let mut restore = Library::open(dir.path().join("source_only"))?;
        assert_eq!(restore.import_lit(&export_a)?, a);
        let missing = restore.note_backlinks(&query(&b, 200))?;
        assert_eq!(missing.target_unit_status, "missing_or_unverified");
        assert_eq!(missing.hits, hits);
        assert_eq!(restore.import_lit(&export_b)?, b);
        assert_eq!(
            restore.note_backlinks(&query(&b, 200))?.target_unit_status,
            "live"
        );
        assert_eq!(all(&restore, query(&b, 2))?, hits);
        let rr = restore.root().to_owned();
        drop(restore);
        for n in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
            let p = rr.join(n);
            if p.exists() {
                fs::remove_file(p)?;
            }
        }
        let restore = Library::open(&rr)?;
        assert_eq!(all(&restore, query(&b, 2))?, hits);
        assert_eq!(
            fs::read(restore.attachment_path(&b, &target.id)?)?,
            original
        );

        doc["revision"] = json!(2);
        doc["blocks"] = json!([{"id":block,"content":{"kind":"paragraph","content":[{"kind":"text","text":"citation removed"}]}}]);
        lib.update_structured_note(&a, &note, 1, &doc, "citation removed", &[])?;
        assert!(all(&lib, query(&b, 200))?.is_empty());
        assert!(lib.verify_note_backlink(&hits[0]).is_err());
        let mut stale = q.clone();
        stale.after = page.next;
        assert!(lib.note_backlinks(&stale).is_err());
        let current = lib.load(&a)?.revision;
        lib.restore_note_revision(&a, &note, saved_rev, current)?;
        let restored = all(&lib, query(&b, 2))?;
        assert_eq!(restored.len(), 3);
        assert!(restored.iter().all(|h| h.source_note_revision == 3));
        lib.delete(&a)?;
        assert!(all(&lib, query(&b, 200))?.is_empty());
        assert!(lib.verify_note_backlink(&restored[0]).is_err());
        lib.restore_revision(&a, saved_rev)?;
        assert_eq!(all(&lib, query(&b, 200))?.len(), 3);
        lib.verify_unit(&a)?;
        lib.verify_unit(&b)?;
        assert_eq!(fs::read(lib.attachment_path(&b, &target.id)?)?, original);
        Ok(())
    }
    #[test]
    fn packed_source_same_size_same_mtime_corruption_is_not_cached_authority() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut lib = Library::open(d.path())?;
        let a = lib.create("source")?;
        let b = lib.create("target")?;
        let note = json!({"format_version":1,"note_id":id(),"revision":1,"title":"verified","blocks":[
            {"id":id(),"content":{"kind":"reference","source":{"unit_id":b,"label":"source"}}}
        ]});
        lib.add_structured_note(&a, &note, "exact reference", &[])?;
        let q = query(&b, 20);
        let hit = all(&lib, q.clone())?.pop().unwrap();
        let unit = lib.unit_path(&a)?;
        let path = unit.join(UNIT_META_FILE);
        let original = fs::read(&path)?;
        let mtime = fs::metadata(&path)?.modified()?;
        let mut corrupt = original.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 1;
        let replace = |bytes: &[u8]| -> Result<()> {
            let mut file = OpenOptions::new().write(true).truncate(true).open(&path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            file.set_times(std::fs::FileTimes::new().set_modified(mtime))?;
            ensure!(
                fs::metadata(&path)?.len() == original.len() as u64
                    && fs::metadata(&path)?.modified()? == mtime,
                "corruption fixture identity mismatch"
            );
            Ok(())
        };
        replace(&corrupt)?;
        let scan = lib.note_backlinks(&q)?;
        assert!(!scan.scan_complete);
        assert!(scan.hits.is_empty());
        assert!(!scan.warnings.is_empty());
        assert!(lib.verify_note_backlink(&hit).is_err());
        replace(&original)?;
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(all(&lib, q)?, vec![hit]);
        lib.verify_unit(&a)?;
        // Explicit expanded/stored budget and receipt limit fail closed.
        assert!(unit_pack::verify_fresh_bounded(
            &unit,
            &mut unit_pack::PackReadBudget {
                bytes: 1,
                frames: 1
            }
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn unknown_typed_structure_and_corrupt_doc_never_claim_absence() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut lib = Library::open(d.path())?;
        let a = lib.create("unrecognized structure")?;
        let b = lib.create("target")?;
        let doc = json!({"format_version":1,"note_id":id(),"revision":1,"title":"unknown","blocks":[
            {"id":id(),"content":{"kind":"future_block","source":{"unit_id":b,"label":"not a supported typed link"}}}
        ]});
        lib.add_structured_note(&a, &doc, "opaque unknown type", &[])?;
        let p = lib.note_backlinks(&query(&b, 20))?;
        assert!(!p.scan_complete);
        assert!(p.hits.is_empty());
        assert!(!p.warnings.is_empty());
        // Invalid locator fields and conflicting source location kinds cannot
        // be treated as validated references, even with a correct unit ID.
        let bad = json!({"format_version":1,"note_id":id(),"revision":1,"title":"bad","blocks":[
          {"id":id(),"content":{"kind":"reference","source":{"unit_id":b,"label":"bad","page":2,"timestamp_ms":9}}}
        ]});
        assert!(extract_links(&bad).is_err());
        let fake = json!({"format_version":1,"note_id":id(),"revision":1,"title":"fake","blocks":[
          {"id":id(),"content":{"kind":"paragraph","content":[{"kind":"link","text":"not citation","url":format!("lit://unit/{b}")}]}}
        ]});
        assert!(extract_links(&fake)?.is_empty());
        Ok(())
    }
}
