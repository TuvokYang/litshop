//! Private one-unit import construction. The destination owns the stage and
//! only the fully verified canonical unit becomes live. We never create a
//! provisional SQLite projection for each intermediate imported revision.
use super::*;
mod stage_witness;
use stage_witness::TreeWitness;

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
/// Opaque, single-use result from a bounded conversion worker. It owns the
/// same private TempDir and never grants access to the destination writer.
pub struct PreparedImportUnit {
    stage: ImportUnitStage,
    worker_proof: Option<WorkerProof>,
}

struct VerifiedStage {
    latest: UnitManifest,
    files: BTreeMap<String, StoredFile>,
    identities: BTreeMap<String, String>,
}

impl VerifiedStage {
    fn verify(unit: &Path, id: &str) -> Result<Self> {
        let mut identities=BTreeMap::new();
        let (latest, files)=directory_inventory_record(unit,true,Some(&mut identities))?;
        ensure!(latest.id == id && !latest.deleted, "invalid staged import identity");
        Ok(Self{latest,files,identities})
    }
}

struct WorkerProof {
    verified: VerifiedStage,
    witness: TreeWitness,
}

fn worker_proof(stage: &ImportUnitStage, root: &Path) -> Result<Option<WorkerProof>> {
    let Some(before)=TreeWitness::capture(root,&stage.id)? else {return Ok(None);};
    if !before.within_worker_budget(){return Ok(None);}
    let unit=stage.library.unit_path(&stage.id)?;
    let verified=VerifiedStage::verify(&unit,&stage.id)?;
    let path_bytes=verified.files.keys().try_fold(0usize,|n,path|n.checked_add(path.len()));
    let latest_size=verified.files.get(&revision_path(verified.latest.revision))
        .context("verified stage latest revision missing")?.size;
    if verified.files.len()>8192 || path_bytes.is_none_or(|n|n>2*1024*1024)
        || latest_size>8*1024*1024 {
        return Ok(None);
    }
    // The verified logical pack records and physical payloads have exact
    // closure. Physical pack prefixes are independently checked; their sizes
    // must equal actual file lengths, so a tail cannot ride a witness.
    ensure!(unit_pack::is_packed(&unit),"private import stage is not native packed authority");
    let physical=unit_pack::physical_inventory(&unit,&verified.files,true)?;
    before.require_inventory(&physical)?;
    let after=TreeWitness::capture(root,&stage.id)?
        .context("private import witness became unavailable during verification")?;
    ensure!(before==after,"private import tree changed during worker verification");
    Ok(Some(WorkerProof{verified,witness:after}))
}

#[cfg(test)]
thread_local!{static WORKER_PROOF_REUSED:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}

impl ImportUnitStage {
    fn checked_root(&self, destination:&Path) -> Result<PathBuf> {
        ensure!(self.destination==destination,"import stage belongs to another library");
        validate_id(&self.id)?;
        let root=fs::canonicalize(self.temporary.path())?;
        ensure!(root==self.library.root && root.parent()==Some(destination.join("staging").as_path()),
            "import stage identity changed");
        checked_dir(&root)?;
        checked_dir(&root.join("units"))?;
        Ok(root)
    }

    /// Finalize the private metadata and, only on a supported checked local
    /// filesystem, fully hash the staged authority in its bounded worker.
    /// Unsupported systems keep the ordinary entire writer-side verification.
    pub fn prepare_checked(mut self, metadata:Metadata, check:&dyn Fn()->Result<()>) -> Result<PreparedImportUnit> {
        check()?;
        let root=self.checked_root(&self.destination)?;
        self.library.set_metadata(&self.id,metadata)?;
        check()?;
        let worker_proof=worker_proof(&self,&root)?;
        check()?;
        Ok(PreparedImportUnit{stage:self,worker_proof})
    }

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
    pub fn add_attachment_checked(
        &mut self,
        path: &Path,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.library.add_attachment_checked(&self.id, path, check)
    }

    /// Copy the caller's exact reviewed snapshot resource names and digests
    /// straight into this disposable unit. No preliminary clean directory
    /// copy and no implicit collection of unreviewed source files. The caller
    /// must compare its complete source inventory before and after this step.
    pub fn add_verified_snapshot_checked(
        &mut self,
        source_root: &Path,
        entry: &Path,
        expected: &BTreeMap<PathBuf, String>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        fn relative_name(path: &Path) -> Result<String> {
            use std::path::Component;
            let parts = path
                .components()
                .map(|p| match p {
                    Component::Normal(part) => part.to_str().context("snapshot path is not UTF-8"),
                    _ => bail!("invalid reviewed snapshot relative path"),
                })
                .collect::<Result<Vec<_>>>()?;
            let rel = parts.join("/");
            validate_relative(&rel)?;
            Ok(rel)
        }
        check()?;
        ensure!(
            !expected.is_empty() && expected.len() <= MAX_PACKAGE_ENTRIES,
            "reviewed snapshot resource count"
        );
        ensure!(
            expected.contains_key(entry),
            "reviewed snapshot entry is missing"
        );
        checked_dir(source_root)?;
        let entry_path = relative_name(entry)?;
        let entry_name = file_name(entry)?;
        let root = self.library.unit_path(&self.id)?;
        let prefix = format!("attachments/{}-v1", Uuid::new_v4());
        let mut m = self.library.load_live_for_edit(&self.id)?;
        let mut resources = Vec::with_capacity(expected.len());
        for (rel, sha) in expected {
            check()?;
            let relative = relative_name(rel)?;
            let source = checked_file(source_root, &relative)?;
            let stored =
                store_file_checked(&root, &format!("{prefix}/{relative}"), &source, check)?;
            ensure!(
                &stored.sha256 == sha,
                "reviewed snapshot resource changed during copy"
            );
            resources.push(stored);
        }
        let relative_path = format!("{prefix}/{entry_path}");
        let primary = resources
            .iter()
            .find(|f| f.relative_path == relative_path)
            .context("reviewed snapshot entry missing")?
            .clone();
        m.attachments.push(Attachment {
            id: prefix
                .trim_start_matches("attachments/")
                .trim_end_matches("-v1")
                .to_owned(),
            file_name: entry_name,
            relative_path,
            sha256: primary.sha256,
            size: primary.size,
            version: 1,
            media_type: "text/html".into(),
            resources,
        });
        check()?;
        self.library.commit(m)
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
        let mut builder = tempfile::Builder::new();
        builder.prefix("import-");
        #[cfg(target_os = "linux")]
        {
            // Create with private permissions atomically (not chmod after an
            // observable directory appears). Tempfile's default follows the
            // caller's umask and is not necessarily owner-only.
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let temporary = builder.tempdir_in(staging)?;
        let root = fs::canonicalize(temporary.path())?;
        checked_dir(&root)?;
        ensure!(
            root.parent() == Some(self.root.join("staging").as_path()),
            "import stage escaped destination"
        );
        fs::create_dir(root.join("units"))?;
        fs::create_dir(root.join("staging"))?;
        let lock = WriterLock::try_acquire(create_new(&root.join(".writer.lock"))?)?;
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
        stage: ImportUnitStage,
        metadata: Metadata,
        current: &dyn Fn() -> bool,
    ) -> Result<String> {
        self.publish_import_unit_checked(stage, metadata, &|| {
            ensure!(current(), "import publication canceled");
            Ok(())
        })
    }

    /// Same authority boundary with an error-returning checkpoint: a typed
    /// owner cancellation propagates without conflating corruption or I/O.
    pub fn publish_import_unit_checked(
        &mut self,
        mut stage: ImportUnitStage,
        metadata: Metadata,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        check()?;
        ensure!(!self.private_import_stage,"nested import publication not allowed");
        stage.checked_root(&self.root)?;
        stage.library.set_metadata(&stage.id,metadata)?;
        self.publish_finalized_import_stage(PreparedImportUnit{stage,worker_proof:None},check)
    }

    /// Publish a single finalized worker stage, using exactly the same
    /// ordered authority boundary as nonparallel/unsupported imports.
    pub fn publish_prepared_import_unit_checked(
        &mut self,
        prepared: PreparedImportUnit,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        check()?;
        self.publish_finalized_import_stage(prepared,check)
    }

    fn publish_finalized_import_stage(
        &mut self,
        prepared: PreparedImportUnit,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        ensure!(!self.private_import_stage,"nested import publication not allowed");
        let PreparedImportUnit{stage,worker_proof:prior}=prepared;
        let root=stage.checked_root(&self.root)?;
        let id=stage.id.clone();
        let unit=stage.library.unit_path(&id)?;
        // A stale (e.g. timestamp-only changed) worker witness never silently
        // grants reuse. Full fresh verification can recover only the exact
        // same logical inventory and strict physical closure. If the witness
        // cannot be reestablished or extra files appear, reject this stage.
        let (verified,witness)=match prior {
            None=>(VerifiedStage::verify(&unit,&id)?,None),
            Some(prior)=>{
                let actual=TreeWitness::capture(&root,&id)?;
                if actual.as_ref()==Some(&prior.witness){
                    #[cfg(test)] WORKER_PROOF_REUSED.with(|hits|hits.set(hits.get()+1));
                    (prior.verified,Some(prior.witness))
                }else{
                    let fresh=worker_proof(&stage,&root)?
                        .context("private import worker witness cannot be reestablished")?;
                    ensure!(fresh.verified.latest==prior.verified.latest
                        && fresh.verified.files==prior.verified.files,
                        "private import authority changed after worker verification");
                    (fresh.verified,Some(fresh.witness))
                }
            }
        };
        let VerifiedStage{latest,files,identities:_}=verified;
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
        check()?;
        self.begin_mutation()?;
        ensure_absent()?;
        self.check_import_commit_guard(check)?;
        // The last check after the durable dirty intent and owner boundary is
        // the exact complete tree, not a cached file size/mtime. Do not attempt
        // an unbounded retry or publish a stage which changed in this window.
        if let Some(witness)=witness {
            let rechecked=(||->Result<()>{
                stage.checked_root(&self.root)?;
                ensure!(TreeWitness::capture(&root,&id)?.as_ref()==Some(&witness),
                    "private import tree changed before authority rename");
                Ok(())
            })();
            if let Err(error)=rechecked {
                self.refresh_index().context("import stopped before authority rename; index recovery failed")?;
                return Err(error);
            }
        }
        fs::rename(&unit, &target).context("publish verified private import unit")?;
        // After the rename, only the destination owns the canonical unit. If
        // either sync or projection fails, the dirty intent ensures reopening
        // reconciles the authority instead of silently treating it as absent.
        sync_dir(&self.root.join("units"))?;
        sync_dir(&root.join("units"))?;
        // Verify the actual, durably renamed destination independently of
        // the staged proof. Until this complete payload/packed-history check
        // succeeds, the persisted mutation intent remains dirty and no new
        // clean projection/marker may be advertised. On failure the canonical
        // bytes are preserved in place for recovery; never delete or retry a
        // published authority as though its rename had not happened.
        let final_verified=VerifiedStage::verify(&target,&id).context(
            "import final verification failed; authority retained and projection remains dirty for recovery",
        )?;
        ensure!(final_verified.latest==latest && final_verified.files==files,
            "import final verification failed; destination authority differs from verified stage; projection remains dirty");
        sparse::remember_verified(&self.root,&id,&final_verified.files,&final_verified.identities);
        // The projection can reuse only fresh identities of the actually
        // verified destination, not the worker's potentially older witness.
        let proof = sparse::ImportSourceProof::new(&self.root, &id,
            &final_verified.files,&final_verified.identities);
        self.warnings = index::project_import(&self.db, &latest, &self.root, &proof)
            .context("import authority stored safely; SQLite projection needs rebuilding")?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared_fixture(library:&Library, source:&Path, title:&str) -> Result<(PreparedImportUnit,String,Attachment)> {
        let mut stage=library.begin_import_unit(title)?;
        stage.add_attachment(source)?;
        stage.add_note("worker-owned independent evidence")?;
        let id=stage.id().to_owned();
        let attachment=stage.load()?.attachments[0].clone();
        let prepared=stage.prepare_checked(Metadata::default(),&||Ok(()))?;
        Ok((prepared,id,attachment))
    }

    #[test]
    fn worker_stage_witness_and_ordinary_fallback_publish_exact_authority() -> Result<()> {
        let td=tempfile::tempdir()?;
        let source=td.path().join("source.pdf");
        fs::write(&source,b"%PDF owned worker payload")?;
        let mut lib=Library::open(td.path().join("lib"))?;
        let (prepared,id,attachment)=prepared_fixture(&lib,&source,"worker publication")?;
        let supported=prepared.worker_proof.is_some();
        eprintln!("worker local physical witness supported: {supported}");
        WORKER_PROOF_REUSED.with(|hits|hits.set(0));
        assert_eq!(lib.publish_prepared_import_unit_checked(prepared,&||Ok(()))?,id);
        assert_eq!(WORKER_PROOF_REUSED.with(|hits|hits.replace(0)),usize::from(supported));
        lib.verify_unit(&id)?;
        assert_eq!(lib.load(&id)?.attachments,vec![attachment]);
        let (mut fallback,id,attachment)=prepared_fixture(&lib,&source,"ordinary writer fallback")?;
        // Explicitly exercise the same path as an unsupported OS, filesystem,
        // kernel mount witness or over-budget logical inventory.
        fallback.worker_proof=None;
        assert_eq!(lib.publish_prepared_import_unit_checked(fallback,&||Ok(()))?,id);
        assert_eq!(WORKER_PROOF_REUSED.with(|hits|hits.replace(0)),0);
        lib.verify_unit(&id)?;
        assert_eq!(lib.load(&id)?.attachments,vec![attachment]);
        assert_eq!(fs::read(&source)?,b"%PDF owned worker payload");
        assert_eq!(lib.list()?.len(),2);
        Ok(())
    }

    #[test]
    fn worker_witness_rejects_payload_and_tree_drift_preserves_source() -> Result<()> {
        let td=tempfile::tempdir()?;
        let source=td.path().join("source.bin");
        let original=b"owned stage original";
        fs::write(&source,original)?;
        let mut lib=Library::open(td.path().join("lib"))?;
        for change in ["bytes","extra-file","extra-dir","delete","rename","hardlink"] {
            let (prepared,id,attachment)=prepared_fixture(&lib,&source,change)?;
            let unit=prepared.stage.unit_path()?;
            let path=unit.join(&attachment.relative_path);
            if prepared.worker_proof.is_none() && matches!(change,"extra-file"|"extra-dir"|"hardlink") {
                // Ordinary unsupported-platform behavior has no transferred
                // witness; the supported-branch tests assert physical closure.
                continue;
            }
            match change {
                "bytes"=>{let mut corrupt=original.to_vec();corrupt[0]^=1;fs::write(&path,corrupt)?;},
                "extra-file"=>fs::write(unit.join("unreferenced.bin"),b"unknown evidence")?,
                "extra-dir"=>fs::create_dir(unit.join("unreferenced"))?,
                "delete"=>fs::remove_file(&path)?,
                "rename"=>fs::rename(&path,unit.join("renamed.bin"))?,
                "hardlink"=>fs::hard_link(&path,unit.join("alias.bin"))?,
                _=>unreachable!(),
            }
            ensure!(lib.publish_prepared_import_unit_checked(prepared,&||Ok(())).is_err(),
                "changed private proof published: {change}");
            assert!(!lib.root().join("units").join(&id).exists());
            assert_eq!(fs::read(&source)?,original);
        }
        assert!(lib.list()?.is_empty());
        assert!(fs::read_dir(lib.root().join("staging"))?.next().is_none());
        Ok(())
    }

    #[cfg(target_os="linux")]
    #[test]
    fn worker_witness_revalidates_same_bytes_and_rejects_final_guard_drift() -> Result<()> {
        let td=tempfile::tempdir()?;
        let source=td.path().join("source.bin");
        let original=b"owned stage original";
        fs::write(&source,original)?;
        let mut lib=Library::open(td.path().join("lib"))?;
        let (prepared,id,attachment)=prepared_fixture(&lib,&source,"same bytes full recheck")?;
        if prepared.worker_proof.is_none(){return Ok(());}
        let path=prepared.stage.unit_path()?.join(&attachment.relative_path);
        std::thread::sleep(std::time::Duration::from_millis(12));
        fs::write(&path,original)?;
        WORKER_PROOF_REUSED.with(|hits|hits.set(0));
        assert_eq!(lib.publish_prepared_import_unit_checked(prepared,&||Ok(()))?,id);
        assert_eq!(WORKER_PROOF_REUSED.with(|hits|hits.replace(0)),0,
            "changed stat identity requires the ordinary full SHA recheck");
        lib.verify_unit(&id)?;

        let (prepared,id,attachment)=prepared_fixture(&lib,&source,"final guard drift")?;
        assert!(prepared.worker_proof.is_some());
        let path=prepared.stage.unit_path()?.join(&attachment.relative_path);
        let checkpoint=std::cell::Cell::new(0);
        let result=lib.publish_prepared_import_unit_checked(prepared,&||{
            let n=checkpoint.get()+1; checkpoint.set(n);
            if n==3 { let mut corrupt=original.to_vec();corrupt[0]^=1;fs::write(&path,corrupt)?; }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(checkpoint.get(),3);
        assert!(!lib.root().join("units").join(&id).exists());
        assert_eq!(lib.list()?.len(),1);
        assert!(lib.index_status()?.complete);
        assert_eq!(fs::read(&source)?,original);
        Ok(())
    }

    #[test]
    fn worker_proof_wrong_destination_and_cancellation_never_publish() -> Result<()> {
        let td=tempfile::tempdir()?;
        let source=td.path().join("source.bin");
        fs::write(&source,b"owned source")?;
        let mut first=Library::open(td.path().join("a"))?;
        let mut other=Library::open(td.path().join("b"))?;
        let (prepared,id,_)=prepared_fixture(&first,&source,"wrong destination")?;
        assert!(other.publish_prepared_import_unit_checked(prepared,&||Ok(())).is_err());
        assert!(!first.root().join("units").join(&id).exists());
        assert!(!other.root().join("units").join(&id).exists());

        let (prepared,id,_)=prepared_fixture(&first,&source,"cancel at durable intent")?;
        let checkpoint=std::cell::Cell::new(0);
        assert!(first.publish_prepared_import_unit_checked(prepared,&||{
            let n=checkpoint.get()+1;checkpoint.set(n);
            ensure!(n!=3,"cancel after dirty intent");
            Ok(())
        }).is_err());
        assert!(!first.root().join("units").join(&id).exists());
        assert!(first.index_status()?.complete);
        assert!(first.list()?.is_empty());
        assert!(other.list()?.is_empty());
        assert_eq!(fs::read(&source)?,b"owned source");
        Ok(())
    }

    #[test]
    fn initial_import_pdf_projection_reuses_only_fresh_local_file_identity() -> Result<()> {
        let td=tempfile::tempdir()?;
        let mut lib=Library::open(td.path().join("lib"))?;
        let source=td.path().join("original.pdf");
        let bytes=b"%PDF owned synthetic import payload";
        fs::write(&source,bytes)?;
        let mut stage=lib.begin_import_unit("reviewed original")?;
        stage.add_attachment(&source)?;
        let _=sparse::take_import_proof_hits();
        let id=lib.publish_import_unit(stage,Metadata::default())?;
        let unit=lib.unit_path(&id)?;
        let mut identities=BTreeMap::new();
        let (m,files)=directory_inventory_record(&unit,true,Some(&mut identities))?;
        let proof=sparse::ImportSourceProof::new(lib.root(),&id,&files,&identities);
        let hits=sparse::take_import_proof_hits();
        let a=m.attachments.first().unwrap();
        assert_eq!(a.media_type,"application/pdf");
        if proof.supports_local_reuse(){
            assert_eq!(hits,1,"exact atomic rename should retain the fully verified PDF inode");
            assert_eq!(proof.verified_pdf_path(lib.root(),&m,&unit,a),Some(unit.join(&a.relative_path)));
        }else{
            assert_eq!(hits,0,"unsupported local identity must use full hash");
            assert!(proof.verified_pdf_path(lib.root(),&m,&unit,a).is_none());
        }
        assert!(proof.verified_pdf_path(td.path(),&m,&unit,a).is_none());
        let mut wrong=a.clone();wrong.sha256="0".repeat(64);
        assert!(proof.verified_pdf_path(lib.root(),&m,&unit,&wrong).is_none());
        // Changed data of identical length cannot be accepted using an old
        // operation-local proof. Original bytes in source never change.
        let dest=unit.join(&a.relative_path);
        let mut changed=bytes.to_vec();let last=changed.len()-1;changed[last]^=1;
        fs::write(&dest,&changed)?;
        assert!(proof.verified_pdf_path(lib.root(),&m,&unit,a).is_none());
        assert!(lib.verify_unit(&id).is_err(),"final independent verification must hash and reject corrupted payload");
        assert_eq!(fs::read(source)?,bytes);
        Ok(())
    }

    #[test]
    fn reviewed_snapshot_copies_only_exact_resources_and_rejects_mismatch() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut library = Library::open(temp.path().join("lib"))?;
        let source = temp.path().join("snapshot");
        fs::create_dir_all(source.join("nested"))?;
        fs::write(source.join("index.html"), b"<p>snapshot evidence</p>")?;
        fs::write(source.join("nested/image.png"), b"sample image bytes")?;
        fs::write(source.join(".zotero-private"), b"do not import")?;
        let expected = BTreeMap::from([
            (
                PathBuf::from("index.html"),
                hex::encode(Sha256::digest(b"<p>snapshot evidence</p>")),
            ),
            (
                PathBuf::from("nested/image.png"),
                hex::encode(Sha256::digest(b"sample image bytes")),
            ),
        ]);
        let mut wrong = library.begin_import_unit("mismatch")?;
        let mut invalid = expected.clone();
        invalid.insert(PathBuf::from("nested/image.png"), "00".repeat(32));
        assert!(
            wrong
                .add_verified_snapshot_checked(&source, Path::new("index.html"), &invalid, &|| Ok(
                    ()
                ))
                .is_err()
        );
        assert!(wrong.load()?.attachments.is_empty());
        drop(wrong);
        let mut stage = library.begin_import_unit("verified")?;
        stage.add_verified_snapshot_checked(
            &source,
            Path::new("index.html"),
            &expected,
            &|| Ok(()),
        )?;
        let manifest = stage.load()?;
        assert_eq!(manifest.attachments.len(), 1);
        let attachment = &manifest.attachments[0];
        assert_eq!(attachment.resources.len(), 2);
        for resource in &attachment.resources {
            let prefix = attachment.relative_path.rsplit_once('/').unwrap().0;
            let rel = resource
                .relative_path
                .strip_prefix(&format!("{prefix}/"))
                .unwrap();
            assert_eq!(expected[Path::new(rel)], resource.sha256);
        }
        let unit = library.publish_import_unit(stage, Metadata::default())?;
        library.verify_unit(&unit)?;
        assert_eq!(fs::read(source.join(".zotero-private"))?, b"do not import");
        Ok(())
    }

    #[test]
    fn checked_attachment_copy_and_final_metadata_intent_cancel_without_authority() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let temp = tempfile::tempdir()?;
        let mut library = Library::open(temp.path().join("library"))?;
        let source = temp.path().join("large.bin");
        fs::write(&source, vec![42; 3 * 1024 * 1024])?;
        let mut stage = library.begin_import_unit("cancel copy")?;
        let checks = AtomicUsize::new(0);
        let result = stage.add_attachment_checked(&source, &|| {
            ensure!(
                checks.fetch_add(1, Ordering::AcqRel) < 5,
                "owner stopped copy"
            );
            Ok(())
        });
        assert!(result.is_err());
        assert!(stage.load()?.attachments.is_empty());
        drop(stage);
        assert!(library.list()?.is_empty());
        let calls = AtomicUsize::new(0);
        let cancelled = library.create_import_metadata_checked(
            "metadata canceled",
            Metadata::default(),
            &|| {
                ensure!(
                    calls.fetch_add(1, Ordering::AcqRel) < 2,
                    "owner stopped final creation"
                );
                Ok(())
            },
        );
        assert!(cancelled.is_err());
        assert!(library.list()?.is_empty());
        assert!(library.index_status()?.complete);
        Ok(())
    }

    #[test]
    fn guarded_private_import_cancellation_at_final_rename_preserves_no_unit() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let temp = tempfile::tempdir()?;
        let mut library = Library::open(temp.path())?;
        let stage = library.begin_import_unit("cancel final publication")?;
        let id = stage.id().to_owned();
        let checks = AtomicUsize::new(0);
        assert!(
            library
                .publish_import_unit_guarded(stage, Metadata::default(), &|| checks
                    .fetch_add(1, Ordering::AcqRel)
                    < 2)
                .is_err()
        );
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
        assert!(
            other
                .publish_import_unit(wrong, Metadata::default())
                .is_err()
        );
        assert!(other.list()?.is_empty());
        let mut damaged = lib.begin_import_unit("damage")?;
        damaged.add_attachment(&source)?;
        let m = damaged.load()?;
        fs::write(
            damaged.unit_path()?.join(&m.attachments[0].relative_path),
            b"tampered",
        )?;
        assert!(
            lib.publish_import_unit(damaged, Metadata::default())
                .is_err()
        );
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
    fn final_import_verification_failure_never_advances_clean_projection() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("source.bin");
        let original = b"owned original payload";
        let mut corrupt = original.to_vec();
        corrupt[0] ^= 1;
        fs::write(&source, original)?;
        let mut library = Library::open(temp.path().join("library"))?;
        let existing = library.create("existing unrelated unit")?;
        let root = library.root().to_path_buf();
        let marker_path = root.join("index-projection.json");
        let clean_marker = fs::read(&marker_path)?;
        let clean_generation: String = library.db.query_row(
            "SELECT generation FROM index_generation WHERE singleton=1", [], |r| r.get(0),
        )?;
        let mut stage = library.begin_import_unit("corruption injection")?;
        stage.add_attachment(&source)?;
        let id = stage.id().to_owned();
        let attachment = stage.load()?.attachments[0].clone();
        let staged_path = stage.unit_path()?.join(&attachment.relative_path);
        let published_path = root.join("units").join(&id).join(&attachment.relative_path);

        // Inject same-length damage precisely at the final pre-rename guard,
        // after the independent staged SHA verification and durable dirty
        // intent. The actual renamed destination must be checked before any
        // clean SQLite transaction or marker publication, even for opaque bytes.
        let checkpoints = std::cell::Cell::new(0);
        let result = library.publish_import_unit_checked(stage, Metadata::default(), &|| {
            let n = checkpoints.get() + 1;
            checkpoints.set(n);
            if n == 3 {
                fs::write(&staged_path, &corrupt)?;
            }
            Ok(())
        });
        assert!(format!("{:#}", result.unwrap_err()).contains("import final verification failed"));
        assert_eq!(checkpoints.get(), 3);
        assert_eq!(fs::read(&published_path)?, corrupt);
        assert_eq!(fs::read(&source)?, original);
        assert!(!staged_path.exists());
        assert_eq!(fs::read(&marker_path)?, clean_marker);
        let (generation, dirty): (String, bool) = library.db.query_row(
            "SELECT generation,dirty FROM index_generation WHERE singleton=1", [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(generation, clean_generation);
        assert!(dirty);
        let new_rows: usize = library.db.query_row(
            "SELECT count(*) FROM unit_projection WHERE id=?1", [&id], |r| r.get(0),
        )?;
        assert_eq!(new_rows, 0);
        assert_eq!(library.load(&existing)?.title, "existing unrelated unit");
        assert!(library.verify_unit(&id).is_err());
        drop(library);

        // A reviewed repair restores exact original bytes. The generic dirty
        // recovery mechanism then rebuilds the projection from the existing
        // published authority. It never removes or replaces the unit itself.
        fs::write(&published_path, original)?;
        let library = Library::open(&root)?;
        library.verify_unit(&id)?;
        library.verify_unit(&existing)?;
        assert!(library.index_status()?.complete);
        assert_eq!(library.load(&id)?.attachments, vec![attachment]);
        assert_eq!(library.list()?.len(), 2);
        assert_eq!(fs::read(&source)?, original);
        assert_ne!(fs::read(&marker_path)?, clean_marker);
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
        assert!(
            library
                .publish_import_unit(stage, Metadata::default())
                .is_err()
        );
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
