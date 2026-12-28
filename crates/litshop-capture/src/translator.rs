//! Typed data boundary for independent Zotero-style translator probes.
//! JavaScript/TypeScript execution belongs to the capability-gated plugin host;
//! this module never executes code, fetches attachment URLs, or accepts an
//! arbitrary path returned by a translator. `complete()` output is a draft
//! preview and explicit approval is required before native mutation.
use super::{credential_name, csl_record, Record};
use anyhow::{anyhow, bail, ensure, Result};
use litshop_core::Library;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use url::Url;
pub const TRANSLATOR_PROTOCOL_VERSION: u32 = 1;
const MAX_MESSAGE: usize = 900 * 1024;
const MAX_RECORDS: usize = 1000;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TranslatorKind {
    Import,
    Web,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatorInput {
    pub kind: TranslatorKind,
    /// Run detection only, without invoking the translation action.
    #[serde(default)]
    pub detect_only: bool,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub document: Option<OfflineDocument>,
    #[serde(default)]
    pub selected_ids: Vec<String>,
    /// Explicit caller-supplied offline response snapshots; never a network
    /// request, file path, credential store or fall-through HTTP capability.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub responses: BTreeMap<String, TranslatorResponse>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatorResponse {
    pub status: u16,
    pub content_type: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<OfflineDocument>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OfflineDocument {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub selectors: BTreeMap<String, Vec<OfflineElement>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineElement {
    pub text: String,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    /// Explicitly authorized descendant selector projections, not live DOM.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub selectors: BTreeMap<String, Vec<OfflineElement>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TranslatorResult {
    #[serde(default)]
    pub detected: Option<String>,
    #[serde(default)]
    pub items: Vec<TranslatorDraft>,
    #[serde(default)]
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatorDraft {
    pub title: String,
    pub item_type: String,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub creators: Vec<TranslatorCreator>,
    #[serde(default)]
    pub tags: Vec<TranslatorTag>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub attachments: Vec<TranslatorAttachment>,
    #[serde(default)]
    pub relations: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatorCreator {
    #[serde(default)]
    pub given: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub literal: bool,
    #[serde(default)]
    pub role: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatorTag {
    pub name: String,
    #[serde(default)]
    pub automatic: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatorAttachment {
    pub title: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub snapshot: bool,
    #[serde(default)]
    pub resource_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatorPlan {
    pub item_count: usize,
    pub local_resource_ids: Vec<String>,
    pub unresolved_link_proposals: usize,
    pub warnings: Vec<String>,
    pub drafts: Vec<TranslatorDraft>,
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn allowed_url(s: &str) -> bool {
    Url::parse(s).ok().is_some_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && !u.query_pairs().any(|(k, _)| credential_name(&k))
            && !u.fragment().is_some_and(|fragment| {
                url::form_urlencoded::parse(fragment.as_bytes()).any(|(k, _)| credential_name(&k))
            })
    })
}
fn validate_projection(
    p: &BTreeMap<String, Vec<OfflineElement>>,
    depth: usize,
    count: &mut usize,
) -> Result<()> {
    ensure!(
        depth <= 4 && p.len() <= 128,
        "invalid offline selector tree"
    );
    for (selector, rows) in p {
        ensure!(
            !selector.is_empty() && selector.len() <= 1024 && rows.len() <= 1024,
            "offline selector exceeds bounds"
        );
        for row in rows {
            *count += 1;
            ensure!(
                *count <= 4096
                    && row.text.len() <= 128 * 1024
                    && row.attributes.len() <= 128
                    && row.attributes.values().all(|v| v.len() <= 65536),
                "offline document projection exceeds bounds"
            );
            if let Some(url) = &row.href {
                ensure!(allowed_url(url), "unsafe projected href");
            }
            if let Some(url) = &row.src {
                ensure!(allowed_url(url), "unsafe projected src");
            }
            if !row.selectors.is_empty() {
                validate_projection(&row.selectors, depth + 1, count)?;
            }
        }
    }
    Ok(())
}
fn validate_document(doc: &OfflineDocument, count: &mut usize) -> Result<()> {
    ensure!(
        doc.title.as_ref().is_none_or(|s| s.len() <= 16 * 1024)
            && doc.text.as_ref().is_none_or(|s| s.len() <= 256 * 1024),
        "offline document title/text exceeds budget"
    );
    validate_projection(&doc.selectors, 1, count)
}
impl TranslatorInput {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            serde_json::to_vec(self)?.len() <= MAX_MESSAGE,
            "translator input exceeds host protocol budget"
        );
        ensure!(
            self.selected_ids.len() <= MAX_RECORDS
                && self
                    .selected_ids
                    .iter()
                    .all(|s| !s.is_empty() && s.len() <= 4096),
            "invalid translator selection"
        );
        if let Some(url) = &self.url {
            ensure!(
                allowed_url(url),
                "translator URL must be a credential-free HTTP(S) location"
            );
        }
        match self.kind {
            TranslatorKind::Import => ensure!(
                self.text.as_ref().is_some_and(|s| !s.is_empty()),
                "import translator requires user-supplied text"
            ),
            TranslatorKind::Web => ensure!(
                self.url.is_some() && self.document.is_some(),
                "web translator requires offline URL and document projection"
            ),
        };
        let mut count = 0;
        if let Some(doc) = &self.document {
            validate_document(doc, &mut count)?;
        }
        ensure!(
            self.responses.len() <= 32,
            "too many offline translator response snapshots"
        );
        for (key, response) in &self.responses {
            ensure!(key.len() <= 8192, "offline response URL exceeds limit");
            let url = Url::parse(key).map_err(|_| anyhow!("invalid offline response URL"))?;
            ensure!(
                url.scheme() == "https"
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none()
                    && url.as_str() == key,
                "offline response URL must be exact canonical credential-free HTTPS"
            );
            ensure!(
                allowed_url(key)
                    && !url
                        .query_pairs()
                        .any(|(k, _)| k.eq_ignore_ascii_case("key")),
                "credential-bearing offline response URL rejected"
            );
            ensure!(
                (200..=599).contains(&response.status),
                "invalid offline response status"
            );
            ensure!(
                !response.content_type.is_empty()
                    && response.content_type.len() <= 256
                    && response
                        .content_type
                        .bytes()
                        .all(|b| b.is_ascii_graphic() || b == b' '),
                "invalid offline response media type"
            );
            ensure!(
                response.body.len() <= MAX_MESSAGE,
                "offline response body exceeds limit"
            );
            if let Some(doc) = &response.document {
                validate_document(doc, &mut count)?;
            }
        }
        Ok(())
    }
}
/// Validate drafts before presentation/applied write. Authorized resource map
/// is separate from the translator output and supplied only by the host/user.
/// This function does not read file contents or publish any item.
pub fn validate_translator_result(
    result: &TranslatorResult,
    resources: &BTreeMap<String, PathBuf>,
) -> Result<TranslatorPlan> {
    ensure!(
        serde_json::to_vec(result)?.len() <= MAX_MESSAGE,
        "translator output exceeds host protocol budget"
    );
    ensure!(
        result.items.len() <= MAX_RECORDS,
        "translator item count exceeds limit"
    );
    let mut ids = BTreeSet::new();
    let mut unresolved = 0;
    let mut warnings = result.warnings.clone();
    for draft in &result.items {
        ensure!(
            !draft.title.trim().is_empty() && draft.title.len() <= 16384,
            "translator draft has invalid title"
        );
        ensure!(identifier(&draft.item_type), "invalid translator item type");
        ensure!(
            draft.fields.len() <= 256
                && draft.creators.len() <= 256
                && draft.tags.len() <= 1024
                && draft.notes.len() <= 256
                && draft.attachments.len() <= 256
                && draft.relations.len() <= 1024,
            "translator draft exceeds structural limit"
        );
        for (k, v) in &draft.fields {
            ensure!(
                identifier(k) && v.len() <= 256 * 1024,
                "invalid translator field"
            );
            let lower = k.to_ascii_lowercase();
            ensure!(
                !matches!(
                    lower.as_str(),
                    "password"
                        | "token"
                        | "apikey"
                        | "api_key"
                        | "secret"
                        | "authorization"
                        | "credential"
                        | "csl_json"
                        | "translator_structured"
                        | "translator_resources"
                        | "zotero_source"
                        | "zotero_metadata"
                        | "feed_entry_key"
                        | "feed_article_key"
                ),
                "credential-like or reserved translator field rejected"
            );
            if matches!(lower.as_str(), "url" | "uri") && !v.is_empty() {
                ensure!(allowed_url(v), "translator field URL is not allowed");
            }
        }
        for c in &draft.creators {
            ensure!(
                c.given.len() <= 4096 && c.family.len() <= 4096 && c.role.len() <= 128,
                "creator field too large"
            );
        }
        for t in &draft.tags {
            ensure!(
                !t.name.trim().is_empty() && t.name.len() <= 4096,
                "invalid translator tag"
            );
        }
        for note in &draft.notes {
            ensure!(note.len() <= 256 * 1024, "translator note too large");
        }
        for attachment in &draft.attachments {
            ensure!(
                !attachment.title.trim().is_empty() && attachment.title.len() <= 8192,
                "invalid attachment proposal title"
            );
            if let Some(url) = &attachment.url {
                ensure!(
                    allowed_url(url),
                    "attachment proposal URL must be HTTP(S) without embedded credentials"
                );
            }
            if let Some(id) = &attachment.resource_id {
                ensure!(
                    !id.is_empty()
                        && id.len() <= 128
                        && id.bytes().all(|b| b.is_ascii_alphanumeric()
                            || matches!(b, b'_' | b'-' | b'.' | b'@' | b'+')),
                    "invalid attachment resource ID"
                );
                let path = resources.get(id).ok_or_else(|| {
                    anyhow!("translator referenced non-authorized resource ID {id}")
                })?;
                let m = fs::symlink_metadata(path).with_context_path(id)?;
                ensure!(
                    !m.file_type().is_symlink() && (m.is_file() || m.is_dir()),
                    "resource {id} must be a regular file or dedicated directory"
                );
                if m.is_dir() {
                    ensure!(
                        attachment.snapshot && path.join("index.html").is_file(),
                        "directory resource requires an approved HTML snapshot with index.html"
                    );
                }
                ids.insert(id.clone());
            } else {
                unresolved += 1;
                warnings.push(format!(
                    "{}: attachment '{}' is an unresolved proposal; no network fetch performed",
                    draft.title, attachment.title
                ));
            }
        }
        for relation in &draft.relations {
            ensure!(relation.len() <= 8192, "translator relation too long");
            ensure!(
                allowed_url(relation) || identifier(relation),
                "unsupported translator relation; no arbitrary URI/path accepted"
            );
        }
    }
    Ok(TranslatorPlan {
        item_count: result.items.len(),
        local_resource_ids: ids.into_iter().collect(),
        unresolved_link_proposals: unresolved,
        warnings,
        drafts: result.items.clone(),
    })
}
trait ResourceContext<T> {
    fn with_context_path(self, id: &str) -> Result<T>;
}
impl<T> ResourceContext<T> for std::io::Result<T> {
    fn with_context_path(self, id: &str) -> Result<T> {
        self.map_err(|e| anyhow!("authorized resource {id} unavailable: {e}"))
    }
}
fn csl_type(s: &str) -> &str {
    match s {
        "journalArticle" | "article-journal" => "article-journal",
        "book" => "book",
        "bookSection" | "chapter" => "chapter",
        "conferencePaper" | "paper-conference" => "paper-conference",
        "report" => "report",
        "thesis" => "thesis",
        "patent" => "patent",
        "webpage" => "webpage",
        "blogPost" => "post-weblog",
        "magazineArticle" => "article-magazine",
        "newspaperArticle" => "article-newspaper",
        "videoRecording" | "film" => "motion_picture",
        "dataset" => "dataset",
        "software" | "computerProgram" => "software",
        _ => "document",
    }
}
fn draft_record(draft: &TranslatorDraft) -> Result<Record> {
    let mut value = json!({"title":draft.title,"type":csl_type(&draft.item_type),"author":draft.creators.iter().filter(|c|c.role=="author"||c.role.is_empty()).map(name).collect::<Vec<_>>(),"editor":draft.creators.iter().filter(|c|c.role=="editor").map(name).collect::<Vec<_>>(),"translator":draft.creators.iter().filter(|c|c.role=="translator").map(name).collect::<Vec<_>>(),"keyword":draft.tags.iter().map(|t|t.name.as_str()).collect::<Vec<_>>().join(";")});
    for (src, dest) in [
        ("DOI", "DOI"),
        ("url", "URL"),
        ("date", "date"),
        ("publicationTitle", "container-title"),
        ("bookTitle", "container-title"),
        ("websiteTitle", "container-title"),
        ("publisher", "publisher"),
        ("place", "publisher-place"),
        ("volume", "volume"),
        ("issue", "issue"),
        ("pages", "page"),
        ("ISBN", "ISBN"),
        ("PMID", "PMID"),
        ("ISSN", "ISSN"),
        ("language", "language"),
        ("abstractNote", "abstract"),
    ] {
        if let Some(s) = draft.fields.get(src) {
            if value.get(dest).is_none() {
                value[dest] = json!(s);
            }
        }
    }
    let mut record = csl_record(&value)?;
    record.metadata.item_type = Some(draft.item_type.clone());
    for (k, v) in &draft.fields {
        // csl_record validated canonical mapped identifiers; retain raw values
        // in original CSL metadata instead of overwriting those canonical keys.
        if matches!(k.as_str(), "DOI" | "ISBN" | "PMID") {
            continue;
        }
        record.metadata.extra.insert(k.clone(), v.clone());
    }
    record.metadata.extra.insert("translator_structured".into(),serde_json::to_string(&json!({"creators":draft.creators,"tags":draft.tags,"relations":draft.relations,"attachment_proposals":draft.attachments}))?);
    // Preserve all roles and display names even when a translator emits no
    // author but does have editors/contributors; structured roles remain above.
    if record.metadata.creators.is_empty() {
        record.metadata.creators = draft
            .creators
            .iter()
            .map(|c| format!("{} {}", c.given, c.family).trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
    Ok(record)
}
fn name(c: &TranslatorCreator) -> serde_json::Value {
    if c.literal {
        json!({"literal":format!("{} {}",c.given,c.family).trim()})
    } else {
        json!({"given":c.given,"family":c.family})
    }
}
fn fingerprint(path: &Path) -> Result<BTreeMap<PathBuf, String>> {
    fn walk(
        root: &Path,
        p: &Path,
        out: &mut BTreeMap<PathBuf, String>,
        depth: usize,
    ) -> Result<()> {
        ensure!(
            depth <= 256 && out.len() < 100_000,
            "resource tree exceeds structural limit"
        );
        let meta = fs::symlink_metadata(p)?;
        ensure!(
            !meta.file_type().is_symlink(),
            "symbolic link in approved attachment resource"
        );
        ensure!(
            p.canonicalize()?.starts_with(root.canonicalize()?),
            "resource resolved outside its approved root"
        );
        if meta.is_dir() {
            for e in fs::read_dir(p)? {
                walk(root, &e?.path(), out, depth + 1)?;
            }
        } else if meta.is_file() {
            let mut f = fs::File::open(p)?;
            let mut h = Sha256::new();
            let mut buf = vec![0u8; 128 * 1024];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            out.insert(p.strip_prefix(root)?.to_owned(), hex::encode(h.finalize()));
        } else {
            bail!("non-regular file in approved resource")
        };
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(path, path, &mut out, 0)?;
    Ok(out)
}
/// Explicitly commit vetted translator drafts. No remote attachment fetch or
/// translator execution is possible in this code path; each complete unit is
/// staged and verified before native publication.
pub fn apply_translator_result(
    library: &mut Library,
    result: &TranslatorResult,
    resources: &BTreeMap<String, PathBuf>,
    approved: bool,
) -> Result<Vec<String>> {
    ensure!(
        approved,
        "explicit approval required before applying translator drafts"
    );
    let plan = validate_translator_result(result, resources)?;
    // Validate and fingerprint all local resources before publication starts.
    let mut fingerprints = BTreeMap::new();
    for id in &plan.local_resource_ids {
        fingerprints.insert(id.clone(), fingerprint(&resources[id])?);
    }
    let records = plan
        .drafts
        .iter()
        .map(draft_record)
        .collect::<Result<Vec<_>>>()?;
    if plan
        .drafts
        .iter()
        .all(|d| d.notes.is_empty() && d.attachments.iter().all(|a| a.resource_id.is_none()))
    {
        let mut ids = vec![];
        for record in records {
            let id = library
                .create_with_metadata(&record.title, record.metadata)
                .map_err(|e| {
                    anyhow!(
                        "native publication failed; {} preceding drafts committed: {e}",
                        ids.len()
                    )
                })?;
            ids.push(id);
        }
        return Ok(ids);
    }
    // Stage every rich draft before publishing any target unit, so a missing or
    // changing resource in a later draft cannot leave an earlier partial import.
    let temp = tempfile::tempdir()?;
    let mut stage = Library::open(temp.path())?;
    let mut staged_ids = Vec::new();
    for (draft, record) in plan.drafts.iter().zip(records) {
        let id = stage.create_with_metadata(&record.title, record.metadata)?;
        let mut copied = BTreeMap::new();
        for attachment in &draft.attachments {
            if let Some(resource_id) = &attachment.resource_id {
                if copied.contains_key(resource_id) {
                    continue;
                }
                let path = &resources[resource_id];
                let is_directory = attachment.snapshot && path.is_dir();
                if is_directory {
                    stage.add_snapshot(&id, path)?;
                } else {
                    stage.add_attachment(&id, path)?;
                }
                let manifest = stage.load(&id)?;
                let stored = manifest
                    .attachments
                    .last()
                    .ok_or_else(|| anyhow!("approved resource did not produce attachment"))?;
                let actual = if is_directory {
                    let prefix = Path::new(&stored.relative_path)
                        .parent()
                        .ok_or_else(|| anyhow!("snapshot has no relative root"))?;
                    stored
                        .resources
                        .iter()
                        .map(|r| {
                            Ok((
                                Path::new(&r.relative_path).strip_prefix(prefix)?.to_owned(),
                                r.sha256.clone(),
                            ))
                        })
                        .collect::<Result<BTreeMap<_, _>>>()?
                } else {
                    BTreeMap::from([(PathBuf::new(), stored.sha256.clone())])
                };
                ensure!(
                    fingerprints[resource_id] == actual
                        && fingerprints[resource_id] == fingerprint(path)?,
                    "authorized resource changed during translator import"
                );
                copied.insert(resource_id.clone(), stored.id.clone());
            }
        }
        for note in &draft.notes {
            stage.add_note(&id, note)?;
        }
        if !copied.is_empty() {
            let mut md = stage.load(&id)?.metadata;
            md.extra.insert(
                "translator_resources".into(),
                serde_json::to_string(&copied)?,
            );
            stage.set_metadata(&id, md)?;
        }
        stage.verify_unit(&id)?;
        staged_ids.push(id);
    }
    let mut ids = vec![];
    for id in staged_ids {
        let imported = library.recover_unit(&stage.unit_path(&id)?).map_err(|e| {
            anyhow!("native publication failed; preceding committed unit IDs: {ids:?}; {e}")
        })?;
        ids.push(imported);
    }
    Ok(ids)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_preview_approval_and_local_only_commit() -> Result<()> {
        let input: TranslatorInput = serde_json::from_value(
            json!({"kind":"web","url":"https://example.org/paper","document":{"title":"Paper","text":"Offline","selectors":{"meta[name=title]":[{"text":"Paper","attributes":{"content":"Paper"}}]}},"selected_ids":[]}),
        )?;
        input.validate()?;
        let result: TranslatorResult = serde_json::from_value(
            json!({"detected":"journalArticle","items":[{"title":"Fixture article","item_type":"journalArticle","fields":{"DOI":"10.1234/test","publicationTitle":"Journal"},"creators":[{"given":"Jane","family":"Doe","literal":false,"role":"author"}],"tags":[{"name":"Research","automatic":false}],"notes":["Original note"],"attachments":[{"title":"Local PDF","resource_id":"pdf-1","mime_type":"application/pdf","snapshot":false},{"title":"Remote article","url":"https://example.org/remote.pdf","snapshot":false}],"relations":[]}],"warnings":[]}),
        )?;
        let src = tempfile::tempdir()?;
        let path = src.path().join("paper.pdf");
        fs::write(&path, b"%PDF-1.7 fixture")?;
        let resources = BTreeMap::from([("pdf-1".into(), path)]);
        let plan = validate_translator_result(&result, &resources)?;
        assert_eq!(plan.unresolved_link_proposals, 1);
        assert_eq!(plan.local_resource_ids, ["pdf-1"]);
        let dest = tempfile::tempdir()?;
        let mut l = Library::open(dest.path())?;
        assert!(apply_translator_result(&mut l, &result, &resources, false).is_err());
        assert!(l.list()?.is_empty());
        assert!(validate_translator_result(&result, &BTreeMap::new()).is_err());
        let ids = apply_translator_result(&mut l, &result, &resources, true)?;
        let m = l.load(&ids[0])?;
        assert_eq!(m.attachments.len(), 1);
        assert_eq!(m.notes.len(), 1);
        assert_eq!(m.metadata.doi.as_deref(), Some("10.1234/test"));
        assert_eq!(m.metadata.creators, ["Jane Doe"]);
        l.verify_unit(&ids[0])?;
        Ok(())
    }
    #[test]
    fn rejects_credential_paths_and_unsupported_urls() -> Result<()> {
        let r: TranslatorResult = serde_json::from_value(
            json!({"items":[{"title":"Bad","item_type":"book","attachments":[{"title":"File","url":"file:///private"}]}]}),
        )?;
        assert!(validate_translator_result(&r, &BTreeMap::new()).is_err());
        for unsafe_url in [
            "https://example.org/paper?access_token=private",
            "https://example.org/paper?X-Amz-Signature=private",
            "https://example.org/paper#access_token=private",
            "https://example.org/paper?%61pi_key=private",
        ] {
            for draft in [
                json!({"title":"Bad","item_type":"book","fields":{"url":unsafe_url}}),
                json!({"title":"Bad","item_type":"book","relations":[unsafe_url]}),
                json!({"title":"Bad","item_type":"book","attachments":[{"title":"Bad","url":unsafe_url}]}),
            ] {
                let result: TranslatorResult = serde_json::from_value(json!({"items":[draft]}))?;
                assert!(validate_translator_result(&result, &BTreeMap::new()).is_err());
            }
            let input: TranslatorInput = serde_json::from_value(
                json!({"kind":"web","url":unsafe_url,"document":{"title":"A"}}),
            )?;
            assert!(input.validate().is_err());
            let projected: TranslatorInput = serde_json::from_value(
                json!({"kind":"web","url":"https://example.org/paper","document":{"selectors":{"a":[{"text":"Link","href":unsafe_url}]}}}),
            )?;
            assert!(projected.validate().is_err());
        }
        assert!(allowed_url("https://example.org/paper?id=42#reference-1"));
        Ok(())
    }
}

#[cfg(test)]
mod response_snapshot_tests {
    use super::*;
    #[test]
    fn explicit_response_snapshot_validation() -> Result<()> {
        let mut input: TranslatorInput = serde_json::from_value(
            json!({"kind":"web","url":"https://example.org/article","document":{"title":"A"},"responses":{"https://example.org/api?id=42":{"status":200,"content_type":"application/json","body":"{\"title\":\"A\"}"}}}),
        )?;
        input.validate()?;
        let response = input.responses.values().next().unwrap().clone();
        for key in [
            "http://example.org/api",
            "https://user:pass@example.org/api",
            "https://example.org/api#fragment",
            "https://example.org/api?access_token=private",
            "https://example.org/api?X-Goog-Signature=private",
            "https://example.org/api?key=private",
            "https://EXAMPLE.org/api",
        ] {
            let mut invalid = input.clone();
            invalid.responses.insert(key.into(), response.clone());
            assert!(invalid.validate().is_err(), "{key}");
        }
        input.responses.values_mut().next().unwrap().body = "x".repeat(MAX_MESSAGE + 1);
        assert!(input.validate().is_err());
        Ok(())
    }
}
