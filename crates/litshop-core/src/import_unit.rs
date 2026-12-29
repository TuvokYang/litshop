//! Private one-unit import construction. The destination owns the stage and
//! only the fully verified canonical unit becomes live. We never create a
//! provisional SQLite projection for each intermediate imported revision.
use super::*;

/// A disposable import stage bound to one destination root and one unit ID.
/// It grants no ability to move an arbitrary external/recovered directory.
/// Dropping before publication discards only the newly created private stage.
pub struct ImportUnitStage {
    // Drop SQLite and the scratch writer handle before TempDir (Windows).
    library: Library,
    temporary: tempfile::TempDir,
    destination: PathBuf,
    id: String,
}
impl ImportUnitStage {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn load(&self) -> Result<UnitManifest> {
        self.library.load(&self.id)
    }
    pub fn unit_path(&self) -> Result<PathBuf> {
        self.library.unit_path(&self.id)
    }
    pub fn add_attachment(&mut self, path: &Path) -> Result<()> {
        self.library.add_attachment(&self.id, path)
    }
    pub fn add_snapshot(&mut self, path: &Path) -> Result<()> {
        self.library.add_snapshot(&self.id, path)
    }
    pub fn add_note(&mut self, text: &str) -> Result<()> {
        self.library.add_note(&self.id, text)
    }
    pub fn add_structured_note(
        &mut self,
        document: &serde_json::Value,
        markdown: &str,
        resources: &[NoteResourceInput],
    ) -> Result<String> {
        self.library
            .add_structured_note(&self.id, document, markdown, resources)
    }
    pub fn add_annotation(&mut self, input: AnnotationInput) -> Result<()> {
        self.library.add_annotation(&self.id, input)
    }
}

impl Library {
    /// Create a new private scratch unit on the destination volume. All
    /// existing immutable resource/revision writers and their durable writes
    /// are reused; only the disposable intermediate search projections are
    /// omitted. The resulting stage can be published only back into this root.
    pub fn begin_import_unit(&self, title: &str) -> Result<ImportUnitStage> {
        ensure!(
            !self.private_import_stage,
            "nested import stage not allowed"
        );
        let staging = self.root.join("staging");
        checked_dir(&staging)?;
        let temporary = tempfile::Builder::new()
            .prefix("import-")
            .tempdir_in(staging)?;
        let root = fs::canonicalize(temporary.path())?;
        checked_dir(&root)?;
        ensure!(
            root.parent() == Some(self.root.join("staging").as_path()),
            "import stage escaped destination"
        );
        fs::create_dir(root.join("units"))?;
        fs::create_dir(root.join("staging"))?;
        let lock = create_new(&root.join(".writer.lock"))?;
        lock.try_lock_exclusive()?;
        let mut library = Library {
            root,
            db: Connection::open_in_memory()?,
            _writer_lock: lock,
            warnings: Vec::new(),
            last_refresh: IndexRefresh::default(),
            private_import_stage: true,
        };
        let id = library.create(title)?;
        Ok(ImportUnitStage {
            library,
            temporary,
            destination: self.root.clone(),
            id,
        })
    }

    /// Finalize one initial import. The privately constructed unit is fully
    /// verified before its durable authority rename, with one final destination
    /// verification and no second physical payload copy. No existing unit
    /// is overwritten; general untrusted/cross-volume recovery is unchanged.
    pub fn publish_import_unit(
        &mut self,
        stage: ImportUnitStage,
        metadata: Metadata,
    ) -> Result<String> {
        self.publish_import_unit_guarded(stage, metadata, &|| true)
    }

    /// Cancellation/owner authority guard for private initial imports. The
    /// guard must be non-blocking and never re-enter the library writer.
    /// Once durable authority rename starts, finish projection/recovery:
    /// cancellation cannot undo an already committed unit.
    pub fn publish_import_unit_guarded(
        &mut self,
        mut stage: ImportUnitStage,
        metadata: Metadata,
        current: &dyn Fn() -> bool,
    ) -> Result<String> {
        ensure!(current(), "import publication canceled");
        ensure!(
            !self.private_import_stage && stage.destination == self.root,
            "import stage belongs to another library"
        );
        let id = stage.id.clone();
        validate_id(&id)?;
        let root = fs::canonicalize(stage.temporary.path())?;
        ensure!(
            root == stage.library.root
                && root.parent() == Some(self.root.join("staging").as_path()),
            "import stage identity changed"
        );
        checked_dir(&root)?;
        checked_dir(&root.join("units"))?;
        stage.library.set_metadata(&id, metadata)?;
        let unit = stage.library.unit_path(&id)?;
        let (latest, _) = verify_directory(&unit)?;
        ensure!(
            latest.id == id && !latest.deleted,
            "invalid staged import identity"
        );
        let target = self.root.join("units").join(&id);
        checked_dir(&self.root.join("units"))?;
        let ensure_absent = || -> Result<()> {
            match fs::symlink_metadata(&target) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Ok(_) => bail!("import unit identity already exists"),
                Err(e) => Err(e.into()),
            }
        };
        ensure_absent()?;
        sync_tree_directories(&unit)?;
        ensure!(current(), "import publication canceled before mutation");
        self.begin_mutation()?;
        ensure_absent()?;
        ensure!(
            current(),
            "import publication canceled before authority rename"
        );
        fs::rename(&unit, &target).context("publish verified private import unit")?;
        // After the rename, only the destination owns the canonical unit. If
        // either sync or projection fails, the dirty intent ensures reopening
        // reconciles the authority instead of silently treating it as absent.
        sync_dir(&self.root.join("units"))?;
        sync_dir(&root.join("units"))?;
        self.project(&latest)
            .context("import authority stored safely; SQLite projection needs rebuilding")?;
        self.verify_unit(&id)?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_private_import_cancellation_at_final_rename_preserves_no_unit() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let temp = tempfile::tempdir()?;
        let mut library = Library::open(temp.path())?;
        let stage = library.begin_import_unit("cancel final publication")?;
        let id = stage.id().to_owned();
        let checks = AtomicUsize::new(0);
        assert!(library
            .publish_import_unit_guarded(stage, Metadata::default(), &|| checks
                .fetch_add(1, Ordering::AcqRel)
                < 2)
            .is_err());
        assert!(checks.load(Ordering::Acquire) >= 3);
        assert!(!library.root().join("units").join(&id).exists());
        drop(library);
        let library = Library::open(temp.path())?;
        assert!(library.list()?.is_empty());
        Ok(())
    }

    #[test]
    fn private_import_stage_full_verification_and_exact_root_binding() -> Result<()> {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let mut lib = Library::open(a.path())?;
        let mut other = Library::open(b.path())?;
        let source = a.path().join("source.txt");
        fs::write(&source, b"exact attachment evidence")?;
        let mut abandoned = lib.begin_import_unit("abandon")?;
        abandoned.add_attachment(&source)?;
        let abandoned_id = abandoned.id().to_owned();
        assert!(lib.list()?.is_empty());
        drop(abandoned);
        assert!(!a.path().join("units").join(&abandoned_id).exists());
        assert!(fs::read_dir(a.path().join("staging"))?.next().is_none());

        let mut wrong = lib.begin_import_unit("wrong target")?;
        wrong.add_note("not published")?;
        assert!(other
            .publish_import_unit(wrong, Metadata::default())
            .is_err());
        assert!(other.list()?.is_empty());
        let mut damaged = lib.begin_import_unit("damage")?;
        damaged.add_attachment(&source)?;
        let m = damaged.load()?;
        fs::write(
            damaged.unit_path()?.join(&m.attachments[0].relative_path),
            b"tampered",
        )?;
        assert!(lib
            .publish_import_unit(damaged, Metadata::default())
            .is_err());
        assert!(lib.list()?.is_empty());

        let mut stage = lib.begin_import_unit("correct title")?;
        stage.add_attachment(&source)?;
        stage.add_note("correct note evidence")?;
        let draft = stage.load()?;
        assert_eq!(draft.revision, 3);
        assert!(!stage.library.root.join("library.sqlite").exists());
        let mut metadata = Metadata::default();
        metadata.tags = vec!["testtag".into()];
        let id = lib.publish_import_unit(stage, metadata.clone())?;
        let published = lib.load(&id)?;
        assert_eq!(published.revision, 4);
        assert_eq!(published.metadata, metadata);
        assert_eq!(published.attachments, draft.attachments);
        assert_eq!(published.notes, draft.notes);
        assert_eq!(lib.search("correct note evidence")?.len(), 1);
        lib.verify_unit(&id)?;
        drop(lib);
        let lib = Library::open(a.path())?;
        lib.verify_unit(&id)?;
        assert_eq!(lib.load(&id)?, published);
        assert_eq!(fs::read(&source)?, b"exact attachment evidence");
        Ok(())
    }
    #[test]
    fn private_import_stage_projection_failure_reopens_exact_authority() -> Result<()> {
        let a = tempfile::tempdir()?;
        let source = a.path().join("source.txt");
        fs::write(&source, b"durable attachment proof")?;
        let mut library = Library::open(a.path())?;
        let mut stage = library.begin_import_unit("durable import")?;
        stage.add_attachment(&source)?;
        stage.add_note("durable integration evidence")?;
        let id = stage.id().to_owned();
        let attachment = stage.load()?.attachments[0].clone();
        library.db.execute_batch(
            "CREATE TRIGGER reject_import_projection BEFORE INSERT ON items              BEGIN SELECT RAISE(ABORT, 'injected projection failure'); END;",
        )?;
        assert!(library
            .publish_import_unit(stage, Metadata::default())
            .is_err());
        assert!(library.unit_path(&id)?.is_dir());
        assert_eq!(
            fs::read(library.unit_path(&id)?.join(&attachment.relative_path))?,
            b"durable attachment proof"
        );
        assert!(!library.index_status()?.complete);
        // Remove only the deliberately injected disposable projection fault,
        // leaving its dirty marker untouched so normal startup must reconcile.
        library
            .db
            .execute_batch("DROP TRIGGER reject_import_projection")?;
        drop(library);
        let library = Library::open(a.path())?;
        assert!(library.index_status()?.complete);
        assert_eq!(library.list()?.len(), 1);
        assert_eq!(library.list()?[0].id, id);
        assert_eq!(library.load(&id)?.attachments, vec![attachment]);
        assert_eq!(library.search("durable integration evidence")?.len(), 1);
        library.verify_unit(&id)?;
        assert!(fs::read_dir(a.path().join("staging"))?.next().is_none());
        Ok(())
    }
}
