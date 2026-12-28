//! Bounded exact read-only attachment resource access. No caller paths.
use super::*;

pub const MAX_ATTACHMENT_RESOURCE_RANGE: u32 = 1024 * 1024;
pub const MAX_ATTACHMENT_RESOURCE_SOURCE: u64 = 512 * 1024 * 1024;
const MAX_LIST: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachmentResource {
    pub unit_id: String,
    pub unit_revision: u64,
    pub attachment_id: String,
    pub version: u64,
    pub sha256: String,
    pub size: u64,
    pub media_type: String,
    pub file_name: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachmentRange {
    pub resource: AttachmentResource,
    pub offset: u64,
    pub bytes: Vec<u8>,
}
fn dto(m: &UnitManifest, a: &Attachment) -> Result<AttachmentResource> {
    ensure!(!a.file_name.is_empty() && a.file_name.len() <= 1024 && !a.file_name.contains('/') && !a.file_name.contains('\\') && !a.file_name.chars().any(char::is_control), "invalid attachment display name");
    ensure!(!a.media_type.is_empty() && a.media_type.len() <= 128 && !a.media_type.chars().any(char::is_control), "invalid attachment media type");
    Ok(AttachmentResource { unit_id: m.id.clone(), unit_revision: m.revision, attachment_id: a.id.clone(), version: a.version, sha256: a.sha256.clone(), size: a.size, media_type: a.media_type.clone(), file_name: a.file_name.clone() })
}
fn exact(reader: &LibraryReader, id: &str, rev: u64, approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>) -> Result<UnitManifest> {
    let mut manifests = reader.load_many_exact(&[(id.to_owned(), rev)], approved, keys)?;
    let m = manifests.pop().context("attachment unit unavailable")?;
    ensure!(m.id == id && m.revision == rev && !m.deleted, "attachment unit changed");
    Ok(m)
}
fn identity(path: &Path, md: &fs::Metadata) -> Result<String> {
    reject_reparse(md)?;
    index::stat_identity_metadata(path, md, false)
}
impl LibraryReader {
    /// Caller must already hold a separately approved attachment-read scope.
    /// Lists manifest descriptors, not verified file contents.
    pub fn list_attachment_resources_exact(&self, id: &str, revision: u64, approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>) -> Result<Vec<AttachmentResource>> {
        let m = exact(self, id, revision, approved, keys)?;
        ensure!(m.attachments.len() <= MAX_LIST, "attachment resource list exceeds limit");
        m.attachments.iter().map(|a| dto(&m, a)).collect()
    }
    /// Only exact live revision, attachment/version/SHA. Reads the complete
    /// bounded original from one file handle to verify the digest; retains
    /// only the requested byte range. No path returned.
    pub fn read_attachment_range_exact(&self, id: &str, revision: u64, attachment_id: &str, version: u64, source_sha: &str, offset: u64, length: u32, approved: Option<&BTreeSet<String>>, keys: Option<&BTreeSet<String>>) -> Result<AttachmentRange> {
        validate_id(attachment_id)?;
        ensure!(version > 0 && length > 0 && length <= MAX_ATTACHMENT_RESOURCE_RANGE, "invalid attachment resource range");
        let end = offset.checked_add(u64::from(length)).context("attachment range overflow")?;
        let m = exact(self, id, revision, approved, keys)?;
        let a = m.attachments.iter().find(|a| a.id == attachment_id).context("attachment unavailable")?;
        ensure!(a.version == version && a.sha256 == source_sha && end <= a.size && a.size <= MAX_ATTACHMENT_RESOURCE_SOURCE, "attachment source version or bounds differ");
        let resource = dto(&m, a)?;
        let unit = self.root.join("units").join(id);
        validate_stored(&a.stored_file(), "attachments/")?;
        let file = checked_file(&unit, &a.relative_path)?;
        let before = identity(&file, &fs::symlink_metadata(&file)?)?;
        let mut opened = File::open(&file)?;
        let md = opened.metadata()?;
        ensure!(md.len() == a.size && identity(&file, &md)? == before, "attachment source changed before read");
        let mut hash = Sha256::new();
        let mut bytes = Vec::with_capacity(length as usize);
        let mut position = 0u64;
        let mut buf = [0u8; 64 * 1024];
        while position < a.size {
            let n = usize::try_from((a.size - position).min(buf.len() as u64))?;
            opened.read_exact(&mut buf[..n])?;
            hash.update(&buf[..n]);
            let next = position + n as u64;
            let lo = offset.max(position); let hi = end.min(next);
            if lo < hi { bytes.extend_from_slice(&buf[(lo-position) as usize..(hi-position) as usize]); }
            position = next;
        }
        ensure!(opened.read(&mut buf[..1])? == 0 && bytes.len() == length as usize && hex::encode(hash.finalize()) == a.sha256, "attachment original digest differs");
        ensure!(identity(&file, &opened.metadata()?)? == before && checked_file(&unit, &a.relative_path)? == file && identity(&file, &fs::symlink_metadata(&file)?)? == before, "attachment source changed during read");
        let late = exact(self, id, revision, approved, keys)?;
        ensure!(late == m, "attachment unit changed during read");
        ensure!(checked_file(&unit, &a.relative_path)? == file && identity(&file, &fs::symlink_metadata(&file)?)? == before && identity(&file, &opened.metadata()?)? == before, "attachment source changed before release");
        Ok(AttachmentRange { resource, offset, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_resource_scope_range_tamper_revision() -> Result<()> {
        let td = tempfile::tempdir()?; let root = td.path().join("lib");
        let mut lib = Library::open(&root)?;
        let id = lib.create_with_metadata("resource fixture", Metadata { collections: vec!["Allowed".into()], ..Default::default() })?;
        let source = td.path().join("fixture.txt");
        let content = b"first line\nExact resource body\nlast line\n";
        fs::write(&source, content)?; lib.add_attachment(&id, &source)?;
        let m = lib.load(&id)?; let a = m.attachments[0].clone(); let rev = m.revision;
        let r = LibraryReader::open(&root)?;
        let approved = BTreeSet::from([id.clone()]);
        let allowed = BTreeSet::from(["Allowed".to_owned()]);
        let denied = BTreeSet::from(["Other".to_owned()]); let empty = BTreeSet::new();
        assert!(r.list_attachment_resources_exact(&id, rev, Some(&empty), Some(&allowed)).unwrap_err().to_string().contains("scope witness ID not approved"));
        assert!(r.list_attachment_resources_exact(&id, rev, Some(&approved), Some(&denied)).is_err());
        let d = r.list_attachment_resources_exact(&id, rev, Some(&approved), Some(&allowed))?;
        assert_eq!(d.len(), 1); assert_eq!(d[0].attachment_id, a.id); assert!(!serde_json::to_string(&d)?.contains("relative_path"));
        let range = r.read_attachment_range_exact(&id, rev, &a.id, a.version, &a.sha256, 11, 5, Some(&approved), Some(&allowed))?;
        assert_eq!(range.bytes, content[11..16]); assert_eq!(range.resource, d[0]);
        assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version+1, &a.sha256, 0, 1, None, None).is_err());
        assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version, &"0".repeat(64), 0, 1, None, None).is_err());
        assert!(r.read_attachment_range_exact(&id, rev, "../../outside", a.version, &a.sha256, 0, 1, None, None).is_err());
        assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version, &a.sha256, u64::MAX, 1, None, None).is_err());
        assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version, &a.sha256, 0, MAX_ATTACHMENT_RESOURCE_RANGE+1, None, None).is_err());
        let path = lib.unit_path(&id)?.join(&a.relative_path);
        let modified = fs::metadata(&path)?.modified()?;
        let mut bad = content.to_vec(); let last = bad.len()-2; bad[last] ^= 1;
        fs::write(&path, &bad)?; File::options().write(true).open(&path)?.set_times(fs::FileTimes::new().set_modified(modified))?;
        assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version, &a.sha256, 0, 1, None, None).is_err());
        fs::write(&path, content)?;
        #[cfg(unix)] {
            use std::os::unix::fs::symlink;
            let outside = td.path().join("outside.txt"); fs::rename(&path, &outside)?; symlink(&outside, &path)?;
            assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version, &a.sha256, 0, 1, Some(&empty), Some(&allowed)).unwrap_err().to_string().contains("scope witness ID not approved"));
            assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version, &a.sha256, 0, 1, None, None).is_err());
            fs::remove_file(&path)?; fs::rename(&outside, &path)?;
        }
        lib.add_note(&id, "later revision")?;
        assert!(r.read_attachment_range_exact(&id, rev, &a.id, a.version, &a.sha256, 0, 1, None, None).is_err());
        let now = lib.load(&id)?.revision;
        assert_eq!(r.read_attachment_range_exact(&id, now, &a.id, a.version, &a.sha256, 0, 1, None, None)?.bytes, content[..1]);
        lib.delete(&id)?;
        assert!(r.list_attachment_resources_exact(&id, now, None, None).is_err());
        Ok(())
    }
}
