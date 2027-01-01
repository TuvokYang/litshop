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
    recovery_nonce: String,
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
    physical: BTreeMap<String, StoredFile>,
    expected: import_recovery::ExpectedAuthority,
}

impl VerifiedStage {
    fn verify(unit: &Path, id: &str) -> Result<Self> {
        let mut identities=BTreeMap::new();
        let (latest, files)=directory_inventory_record(unit,true,Some(&mut identities))?;
        ensure!(latest.id == id && !latest.deleted, "invalid staged import identity");
        let (expected,physical)=import_recovery::expected_authority(unit,&latest,&files)?;
        Ok(Self{latest,files,identities,physical,expected})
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
    before.require_inventory(&verified.physical)?;
    let after=TreeWitness::capture(root,&stage.id)?
        .context("private import witness became unavailable during verification")?;
    ensure!(before==after,"private import tree changed during worker verification");
    Ok(Some(WorkerProof{verified,witness:after}))
}

#[cfg(test)]
thread_local!{static WORKER_PROOF_REUSED:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}

impl ImportUnitStage {
    /// Same resource count and per-file byte ceilings used by the exact
    /// private-stage copy. Source inventory callers can reject oversized
    /// input before hashing an otherwise unimportable snapshot.
    pub const MAX_VERIFIED_SNAPSHOT_RESOURCES:usize=MAX_PACKAGE_ENTRIES;
    pub fn verified_snapshot_resource_byte_limit(path:&Path,is_entry:bool)->u64{
        html_attachment_limit(path,is_entry)
    }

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
        ensure!(!has_research_result_marker(&metadata),"Research archive marker requires explicit reviewed publication");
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
            !expected.is_empty() && expected.len() <= Self::MAX_VERIFIED_SNAPSHOT_RESOURCES,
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
                store_new_attachment_file(&root, &format!("{prefix}/{relative}"), &source, rel == entry, check)?;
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
    /// Exact committed ID of the new annotation in this private stage, not
    /// an inferred position from a newly loaded whole manifest.
    pub fn add_annotation_with_id(&mut self,input:AnnotationInput)->Result<String>{
        self.library.add_annotation_with_id(&self.id,input)
    }
}

impl Library {
    /// Reconcile exact durable native authorities before Zotero source
    /// identity deduplication, including the same live writer returning
    /// from a failed projection after an authority rename. Import-only:
    /// unresolved identities do not block unrelated native reads/writes.
    pub fn reconcile_import_retry(&mut self)->Result<()>{
        if index::import_retry_needs_reconciliation(&self.db,&self.root)?
            || import_recovery::guard_sync(&self.root).is_err(){
            self.refresh_projection(false)?;
            import_recovery::guard_sync(&self.root).context(
                "Zotero import paused: review unresolved import verification in Recovery before retrying (other literature operations remain available)")?;
            ensure!(!index::import_retry_needs_reconciliation(&self.db,&self.root)?,
                "Zotero import projection needs recovery before duplicate-safe retry");
        }
        Ok(())
    }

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
            validation_worker:None,
            root,
            db: Connection::open_in_memory()?,
            _writer_lock: lock,
            warnings: Vec::new(),
            last_refresh: IndexRefresh::default(),
            private_import_stage: true,
        };
        let id = library.create(title)?;
        // The random device-local stage marker exists before any worker
        // witness. It is deliberately outside the portable literature unit.
        let recovery_nonce=import_recovery::create_stage_marker(library.root(),&id)?;
        Ok(ImportUnitStage {
            library,
            temporary,
            destination: self.root.clone(),
            id,
            recovery_nonce,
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
        stage: ImportUnitStage,
        metadata: Metadata,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        check()?;
        ensure!(!has_research_result_marker(&metadata),"Research archive marker requires explicit reviewed publication");
        self.finalize_initial_stage(stage,metadata,check)
    }

    /// Only the owner research archive service may publish a sealed result,
    /// after presenting the exact reviewed content SHA. This is not a
    /// replacement for the research domain's task/evidence validation.
    pub fn publish_reviewed_research_result_checked(&mut self,stage:ImportUnitStage,metadata:Metadata,expected_review_sha256:&str,approved:bool,check:&dyn Fn()->Result<()>)->Result<String>{
        ensure!(approved&&expected_review_sha256.len()==64&&expected_review_sha256.as_bytes().iter().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(b)),"Explicit research archive approval required");
        check()?;
        let raw=metadata.extra.get(RESEARCH_RESULT_MANIFEST_KEY).context("Missing reviewed result manifest")?;
        ensure!(raw.len()<=MAX_RESEARCH_RESULT_MANIFEST_BYTES,"Result manifest exceeds budget");
        let data:serde_json::Value=serde_json::from_str(raw)?;
        ensure!(data["reviewed_sha256"].as_str()==Some(expected_review_sha256)&&data["owner_confirmed_ms"].as_u64().is_some_and(|n|n>0),
            "Research archive confirmation differs from the reviewed digest");
        self.finalize_initial_stage(stage,metadata,check)
    }
    fn finalize_initial_stage(&mut self,mut stage:ImportUnitStage,metadata:Metadata,check:&dyn Fn()->Result<()>)->Result<String>{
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
                        && fresh.verified.files==prior.verified.files
                        && fresh.verified.expected==prior.verified.expected,
                        "private import authority changed after worker verification");
                    (fresh.verified,Some(fresh.witness))
                }
            }
        };
        let VerifiedStage{latest,files,expected,identities:_,physical:_}=verified;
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
        // Persist exact intended authority before exposing any canonical
        // bytes. The marker+receipt are local transaction evidence only.
        let receipt=import_recovery::begin(&self.root,&root,&stage.recovery_nonce,&expected)?;
        durability_checkpoint("import_intent_durable")?;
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
                import_recovery::abandon_unpublished(&self.root,&receipt)
                    .context("import stopped before rename; intent retained for recovery")?;
                self.refresh_index().context("import stopped before authority rename; index recovery failed")?;
                return Err(error);
            }
        }
        ensure_absent()?;
        fs::rename(&unit, &target).context("publish verified private import unit")?;
        // After the rename, only the destination owns the canonical unit. If
        // either sync or projection fails, the dirty intent ensures reopening
        // reconciles the authority instead of silently treating it as absent.
        sync_dir(&self.root.join("units"))?;
        sync_dir(&root.join("units"))?;
        durability_checkpoint("import_authority_renamed")?;
        // Verify the actual, durably renamed destination independently of
        // the staged proof. Until this complete payload/packed-history check
        // succeeds, the persisted mutation intent remains dirty and no new
        // clean projection/marker may be advertised. On failure the canonical
        // bytes are preserved in place for recovery; never delete or retry a
        // published authority as though its rename had not happened.
        let final_verified=(||->Result<VerifiedStage>{
            let verified=VerifiedStage::verify(&target,&id)?;
            ensure!(verified.latest==latest && verified.files==files,
                "import destination authority differs from verified stage");
            import_recovery::matches(&receipt,&verified.expected)?;
            Ok(verified)
        })();
        let final_verified=match final_verified {
            Ok(verified)=>verified,
            Err(error)=>{
                // Only an exactly bound, newly renamed unit can be isolated.
                // Ambiguous or different-version authority stays fenced in
                // its original path. Never delete original user bytes.
                let isolated=import_recovery::isolate_if_bound(&self.root,&receipt).unwrap_or(false);
                let path=if isolated{format!("recovery/import-verification/{id}/quarantined-unit")}
                    else{format!("units/{id}")};
                self.warnings.push(format!("{id}: import verification pending; evidence retained at {path}"));
                return Err(error.context(format!("import final verification failed; authority retained at {path}; projection remains dirty for recovery")));
            }
        };
        durability_checkpoint("import_destination_verified")?;
        import_recovery::clear_verified(&self.root,&receipt)?;
        durability_checkpoint("import_intent_cleared")?;
        self.notify_validation(&latest);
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
        let isolated=root.join("recovery/import-verification").join(&id).join("quarantined-unit");
        let evidence=if isolated.exists(){isolated.join(&attachment.relative_path)}
            else{published_path.clone()};
        assert_eq!(fs::read(&evidence)?, corrupt);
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

        // A reviewed repair restores exact original bytes. If isolated,
        // repair a separate copy and use the existing verified recovery API;
        // preserve the corrupt original evidence in recovery.
        let mut library=if isolated.exists(){
            let repaired=temp.path().join("repaired-copy");
            copy_recovery_fixture(&isolated,&repaired)?;
            fs::write(repaired.join(&attachment.relative_path),original)?;
            let mut library=Library::open(&root)?;
            assert!(library.list_unit_ids().is_err(),"unresolved isolated identity cannot become a sync deletion");
            assert_eq!(library.recover_unit(&repaired)?,id);
            assert_eq!(fs::read(&evidence)?,corrupt);
            library
        }else{
            fs::write(&published_path,original)?;
            Library::open(&root)?
        };
        library.refresh_projection(false)?;
        library.verify_unit(&id)?;
        library.verify_unit(&existing)?;
        assert!(library.index_status()?.complete);
        assert_eq!(library.load(&id)?.attachments, vec![attachment]);
        assert_eq!(library.list()?.len(), 2);
        assert_eq!(fs::read(&source)?, original);
        assert_ne!(fs::read(&marker_path)?, clean_marker);
        Ok(())
    }

    fn copy_recovery_fixture(source:&Path,destination:&Path)->Result<()>{
        fs::create_dir_all(destination)?;
        let mut files=Vec::new();
        collect_source_files(source,source,&mut files)?;
        for (relative,path) in files {
            let target=destination.join(relative);
            fs::create_dir_all(target.parent().context("fixture missing parent")?)?;
            fs::copy(path,target)?;
        }
        Ok(())
    }

    // This test is the subprocess entry point. A parent parks it at a real
    // filesystem durability checkpoint and kills the whole process.
    #[test]
    fn import_recovery_crash_child() -> Result<()> {
        let Ok(mode)=std::env::var("LIT_TEST_IMPORT_RECOVERY_MODE") else{return Ok(());};
        let root=PathBuf::from(std::env::var("LIT_TEST_IMPORT_RECOVERY_ROOT")?);
        let mut lib=Library::open(root)?;
        if mode=="recover"{return Ok(());}
        ensure!(mode=="publish","unknown import recovery fixture mode");
        let source=PathBuf::from(std::env::var("LIT_TEST_IMPORT_RECOVERY_SOURCE")?);
        let mut stage=lib.begin_import_unit("durable pending import")?;
        stage.add_attachment(&source)?;
        stage.add_note("durable pending import note")?;
        let id=stage.id().to_owned();
        let id_file=PathBuf::from(std::env::var("LIT_TEST_IMPORT_RECOVERY_ID")?);
        let mut f=create_new(&id_file)?;
        f.write_all(id.as_bytes())?;
        f.sync_all()?;
        lib.publish_import_unit(stage,Metadata::default())?;
        Ok(())
    }

    fn crash_at(base:&Path,root:&Path,source:&Path,phase:&str,mode:&str)->Result<()>{
        use std::{process::{Command,Stdio},time::{Duration,Instant}};
        let ready=base.join(format!("ready-{phase}"));
        let mut child=Command::new(std::env::current_exe()?)
            .args(["--exact","import_unit::tests::import_recovery_crash_child","--nocapture","--test-threads=1"])
            .env("LIT_TEST_IMPORT_RECOVERY_MODE",mode)
            .env("LIT_TEST_IMPORT_RECOVERY_ROOT",root)
            .env("LIT_TEST_IMPORT_RECOVERY_SOURCE",source)
            .env("LIT_TEST_IMPORT_RECOVERY_ID",base.join("unit-id"))
            .env("LIT_TEST_RESOURCE_DURABILITY_POINT",phase)
            .env("LIT_TEST_RESOURCE_DURABILITY_READY",&ready)
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let deadline=Instant::now()+Duration::from_secs(20);
        loop{
            if ready.is_file(){break;}
            if let Some(status)=child.try_wait()?{
                bail!("import recovery crash child exited before {phase}: {status}");
            }
            if Instant::now()>=deadline{
                let _=child.kill();let _=child.wait();
                bail!("import recovery crash child did not reach {phase}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        child.kill()?;
        ensure!(!child.wait()?.success(),"crash fixture did not terminate");
        Ok(())
    }

    fn crash_fixture(base:&Path,phase:&str)->Result<(PathBuf,String,String,PathBuf)>{
        let root=base.join("library");
        let source=base.join("source.bin");
        fs::write(&source,b"owned original opaque payload")?;
        let mut lib=Library::open(&root)?;
        let other=lib.create("other healthy authority")?;
        drop(lib);
        crash_at(base,&root,&source,phase,"publish")?;
        let id=fs::read_to_string(base.join("unit-id"))?;
        validate_id(&id)?;
        Ok((root,id,other,source))
    }

    #[test]
    fn pending_import_real_kill_boundaries_recover_exact_or_unpublished() -> Result<()>{
        for phase in ["import_intent_durable","import_authority_renamed",
            "import_destination_verified","import_intent_cleared"]{
            let td=tempfile::tempdir()?;
            let (root,id,other,source)=crash_fixture(td.path(),phase)?;
            let txn=root.join("recovery/import-verification").join(&id);
            let published=root.join("units").join(&id);
            assert_eq!(published.exists(),phase!="import_intent_durable");
            assert_eq!(txn.join("pending.json").exists(),phase!="import_intent_cleared");
            let lib=Library::open(&root)?;
            lib.verify_unit(&other)?;
            assert_eq!(fs::read(&source)?,b"owned original opaque payload");
            if phase=="import_intent_durable"{
                assert!(txn.join("unpublished.json").is_file());
                assert_eq!(lib.list()?.len(),1);
                assert!(!published.exists());
                // The crash-left stage evidence is still intact, independently
                // verifiable and was not implicitly published.
                let mut found=false;
                for entry in fs::read_dir(root.join("staging"))?{
                    let candidate=entry?.path().join("units").join(&id);
                    if candidate.is_dir(){
                        verify_directory(&candidate)?;
                        found=true;
                    }
                }
                assert!(found);
            }else{
                assert_eq!(lib.list()?.len(),2);
                lib.verify_unit(&id)?;
                assert_eq!(lib.search("durable pending import note")?.len(),1);
            }
            assert!(!txn.join("pending.json").exists());
            assert!(lib.index_status()?.complete);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pending_import_real_kill_corrupt_after_hash_quarantine_is_idempotent() -> Result<()>{
        let td=tempfile::tempdir()?;
        let (root,id,other,source)=crash_fixture(td.path(),"import_destination_verified")?;
        let unit=root.join("units").join(&id);
        let (manifest,_)=verify_directory(&unit)?;
        let attachment=manifest.attachments[0].clone();
        let mut corrupt=fs::read(&source)?;
        corrupt[0]^=1;
        fs::write(unit.join(&attachment.relative_path),&corrupt)?;
        // Startup independently rehashes, cannot reuse the pre-crash final
        // receipt. Park after durable quarantine rename, before archive.
        crash_at(td.path(),&root,&source,"import_quarantine_renamed","recover")?;
        let txn=root.join("recovery/import-verification").join(&id);
        let isolated=txn.join("quarantined-unit");
        assert!(!unit.exists());
        assert!(txn.join("pending.json").is_file());
        assert_eq!(fs::read(isolated.join(&attachment.relative_path))?,corrupt);
        let mut lib=Library::open(&root)?;
        assert!(txn.join("quarantined.json").is_file());
        assert!(!txn.join("pending.json").exists());
        assert!(lib.list_unit_ids().is_err(),"quarantine is not a sync deletion");
        assert!(!lib.index_status()?.complete);
        assert!(!lib.last_index_refresh().warnings.is_empty());
        assert!(!lib.refresh_projection(false)?.warnings.is_empty());
        assert!(lib.rebuild_index().is_err(),"unresolved quarantine cannot claim complete rebuild");
        assert!(lib.load(&id).is_err());
        lib.add_note(&other,"healthy unit still writable")?;
        assert_eq!(lib.search("healthy unit still writable")?.len(),1);
        let repair=td.path().join("repair-copy");
        copy_recovery_fixture(&isolated,&repair)?;
        fs::write(repair.join(&attachment.relative_path),fs::read(&source)?)?;
        assert_eq!(lib.recover_unit(&repair)?,id);
        assert!(lib.refresh_projection(false)?.warnings.is_empty());
        assert!(lib.index_status()?.complete);
        assert_eq!(lib.list_unit_ids()?.len(),2);
        lib.verify_unit(&id)?;
        assert_eq!(fs::read(isolated.join(&attachment.relative_path))?,corrupt);
        assert_eq!(fs::read(&source)?,b"owned original opaque payload");
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn archived_quarantine_reappearance_requires_exact_independent_restore() -> Result<()>{
        let td=tempfile::tempdir()?;
        let (root,id,other,source)=crash_fixture(td.path(),"import_authority_renamed")?;
        let unit=root.join("units").join(&id);
        let (manifest,_)=verify_directory(&unit)?;
        let attachment=manifest.attachments[0].clone();
        let original=fs::read(&source)?;
        let mut corrupt=original.clone();corrupt[0]^=1;
        fs::write(unit.join(&attachment.relative_path),&corrupt)?;
        let lib=Library::open(&root)?;
        let txn=root.join("recovery/import-verification").join(&id);
        let isolated=txn.join("quarantined-unit");
        assert!(txn.join("quarantined.json").is_file());
        let original_receipt=fs::read(txn.join("quarantined.json"))?;
        assert!(!unit.exists());
        drop(lib);

        // Ordinary manual path reappearance is not a verified recovery.
        // Neither startup nor explicit rebuild may advertise corrupt bytes.
        copy_recovery_fixture(&isolated,&unit)?;
        let mut lib=Library::open(&root)?;
        assert!(unit.is_dir());
        assert!(lib.load(&id).is_err());
        assert!(lib.list_unit_ids().is_err());
        assert!(!lib.index_status()?.complete);
        assert!(lib.rebuild_index().is_err());
        assert_eq!(lib.list()?.len(),1);
        lib.add_note(&other,"still healthy after bad manual reappearance")?;
        assert_eq!(lib.search("still healthy after bad manual reappearance")?.len(),1);
        assert_eq!(fs::read(unit.join(&attachment.relative_path))?,corrupt);
        assert!(!txn.join("restored.json").exists());

        // Explicit repair of the separate canonical copy by exact original
        // bytes re-verifies and resolves, without touching quarantine evidence.
        fs::write(unit.join(&attachment.relative_path),&original)?;
        assert!(lib.refresh_projection(false)?.warnings.is_empty());
        assert!(lib.index_status()?.complete);
        assert_eq!(lib.list_unit_ids()?.len(),2);
        lib.verify_unit(&id)?;
        assert_eq!(fs::read(txn.join("restored.json"))?,original_receipt);
        assert!(!txn.join("quarantined.json").exists());
        assert_eq!(fs::read(isolated.join(&attachment.relative_path))?,corrupt);
        assert_eq!(fs::read(&source)?,original);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn archived_quarantine_different_valid_current_requires_owner_review() -> Result<()>{
        let td=tempfile::tempdir()?;
        let (root,id,other,source)=crash_fixture(td.path(),"import_authority_renamed")?;
        let unit=root.join("units").join(&id);
        let (manifest,_)=verify_directory(&unit)?;
        let attachment=manifest.attachments[0].clone();
        let mut corrupt=fs::read(&source)?;corrupt[0]^=1;
        fs::write(unit.join(&attachment.relative_path),&corrupt)?;
        drop(Library::open(&root)?);
        let txn=root.join("recovery/import-verification").join(&id);
        let isolated=txn.join("quarantined-unit");
        let retained_receipt=fs::read(txn.join("quarantined.json"))?;

        let foreign=td.path().join("foreign");
        let mut other_lib=Library::open(&foreign)?;
        other_lib.create_with_metadata_and_id("reviewed different legal version",Metadata::default(),&id)?;
        other_lib.add_note(&id,"legal distinct authority")?;
        let foreign_unit=other_lib.unit_path(&id)?;
        let expected=verify_directory(&foreign_unit)?;
        drop(other_lib);
        let mut lib=Library::open(&root)?;
        assert!(lib.recover_unit(&foreign_unit).is_err(),"ordinary restore must match exact intended receipt");
        assert!(!unit.exists());
        drop(lib);
        fs::rename(&foreign_unit,&unit)?;
        let mut lib=Library::open(&root)?;
        assert!(lib.load(&id).is_err());
        assert!(lib.list_unit_ids().is_err());
        assert_eq!(lib.load(&other)?.title,"other healthy authority");
        let review=lib.review_pending_import(&id)?;
        assert!(lib.accept_reviewed_pending_import(&id,&"0".repeat(64)).is_err());
        assert_eq!(lib.accept_reviewed_pending_import(&id,&review.inventory_sha256)?,review);
        assert_eq!(lib.load(&id)?.title,"reviewed different legal version");
        assert_eq!(lib.list_unit_ids()?.len(),2);
        assert_eq!(verify_directory(&unit)?,expected);
        assert_eq!(fs::read(txn.join("owner-verified-quarantine.json"))?,retained_receipt);
        assert!(!txn.join("quarantined.json").exists());
        assert_eq!(fs::read(isolated.join(&attachment.relative_path))?,corrupt);
        Ok(())
    }

    #[test]
    fn pending_import_same_id_valid_collision_blocks_only_target_until_explicit_review() -> Result<()>{
        let td=tempfile::tempdir()?;
        let (root,id,other,source)=crash_fixture(td.path(),"import_intent_durable")?;
        // Simulate a different valid authority with the same ID arriving
        // after the receipt was persisted but before the private rename.
        let foreign=td.path().join("foreign");
        let mut other_lib=Library::open(&foreign)?;
        other_lib.create_with_metadata_and_id("different legitimate same ID",Metadata::default(),&id)?;
        other_lib.add_note(&id,"valid existing version")?;
        let foreign_unit=other_lib.unit_path(&id)?;
        let expected=verify_directory(&foreign_unit)?;
        drop(other_lib);
        fs::rename(&foreign_unit,root.join("units").join(&id))?;
        let mut lib=Library::open(&root)?;
        assert_eq!(lib.list()?.len(),1);
        assert_eq!(lib.load(&other)?.title,"other healthy authority");
        assert!(lib.load(&id).is_err());
        assert!(lib.unit_path(&id).is_err());
        assert!(lib.list_unit_ids().is_err());
        assert_eq!(verify_directory(&root.join("units").join(&id))?,expected);
        assert!(!root.join("recovery/import-verification").join(&id).join("quarantined-unit").exists());
        lib.add_note(&other,"unrelated write during conflict")?;
        assert_eq!(lib.search("unrelated write during conflict")?.len(),1);
        // Real explicit owner operation verifies both intact source stage and
        // existing authority, then archives only the unpublished intent.
        lib.resolve_unpublished_import_collision(&id)?;
        assert_eq!(lib.load(&id)?.title,"different legitimate same ID");
        assert_eq!(verify_directory(&root.join("units").join(&id))?,expected);
        assert_eq!(lib.list()?.len(),2);
        assert_eq!(lib.list_unit_ids()?.len(),2);
        assert_eq!(fs::read(&source)?,b"owned original opaque payload");
        Ok(())
    }

    #[test]
    fn pending_import_malformed_receipt_owner_review_archives_raw_bytes() -> Result<()>{
        let td=tempfile::tempdir()?;
        let (root,id,other,source)=crash_fixture(td.path(),"import_authority_renamed")?;
        let unit=root.join("units").join(&id);
        let expected=verify_directory(&unit)?;
        let txn=root.join("recovery/import-verification").join(&id);
        let malformed=b"{not a trustworthy receipt\n";
        fs::write(txn.join("pending.json"),malformed)?;
        let mut lib=Library::open(&root)?;
        assert_eq!(lib.list()?.len(),1);
        assert!(lib.load(&id).is_err());
        assert!(lib.list_unit_ids().is_err());
        assert_eq!(verify_directory(&unit)?,expected);
        assert!(!txn.join("quarantined-unit").exists());
        let review=lib.review_pending_import(&id)?;
        assert_eq!(review.unit_id,id);
        assert!(lib.accept_reviewed_pending_import(&id,&"0".repeat(64)).is_err());
        assert_eq!(fs::read(txn.join("pending.json"))?,malformed);
        assert_eq!(lib.search("other healthy authority")?.len(),1);
        lib.add_note(&other,"other unit writable despite malformed marker")?;
        let accepted=lib.accept_reviewed_pending_import(&id,&review.inventory_sha256)?;
        assert_eq!(accepted,review);
        assert!(!txn.join("pending.json").exists());
        assert_eq!(fs::read(txn.join("owner-verified.json"))?,malformed);
        assert_eq!(verify_directory(&unit)?,expected);
        assert_eq!(lib.list_unit_ids()?.len(),2);
        assert_eq!(fs::read(&source)?,b"owned original opaque payload");
        Ok(())
    }

    #[test]
    fn owner_exact_import_review_binds_receipt_and_current_inventory() -> Result<()>{
        let td=tempfile::tempdir()?;
        let (root,id,other,_)=crash_fixture(td.path(),"import_authority_renamed")?;
        let txn=root.join("recovery/import-verification").join(&id);
        fs::write(txn.join("pending.json"),b"first malformed marker with private detail")?;
        let mut lib=Library::open(&root)?;
        let summary=lib.import_recovery_summary()?;
        let row=summary.items.iter().find(|row|row.unit_id==id).context("missing recovery row")?;
        assert_eq!(row.state,ImportRecoveryState::Malformed);
        assert!(row.current_present&&row.current_safe&&row.can_review_current);
        assert!(!serde_json::to_string(&summary)?.contains("private detail"));
        let review=lib.review_pending_import(&id)?;
        assert_eq!(review.receipt_kind,ImportRecoveryReceiptKind::Pending);
        fs::write(txn.join("pending.json"),b"replacement malformed marker")?;
        assert!(lib.accept_import_recovery_review(&review).is_err());
        assert_eq!(fs::read(txn.join("pending.json"))?,b"replacement malformed marker");
        assert_eq!(lib.load(&other)?.title,"other healthy authority");
        let fresh=lib.review_pending_import(&id)?;
        assert_eq!(fresh.inventory_sha256,review.inventory_sha256);
        assert_ne!(fresh.receipt_sha256,review.receipt_sha256);
        assert_eq!(lib.accept_import_recovery_review(&fresh)?,fresh);
        assert_eq!(fs::read(txn.join("owner-verified.json"))?,b"replacement malformed marker");
        assert!(lib.import_recovery_summary()?.items.is_empty());
        assert_eq!(lib.list_unit_ids()?.len(),2);
        Ok(())
    }

    #[test]
    fn import_recovery_diagnostics_are_bounded_and_never_expose_raw_receipts() -> Result<()>{
        let td=tempfile::tempdir()?;
        let lib=Library::open(td.path().join("lib"))?;
        let journal=lib.root().join("recovery/import-verification");
        fs::create_dir_all(&journal)?;
        for _ in 0..300{
            let txn=journal.join(Uuid::new_v4().to_string());
            fs::create_dir(&txn)?;
            fs::write(txn.join("pending.json"),b"untrusted path /private/source and credential-like data")?;
        }
        fs::write(journal.join("unrecognized-name"),b"untrusted content")?;
        let summary=lib.import_recovery_summary()?;
        assert_eq!(summary.items.len(),256);
        assert_eq!(summary.scanned,301);
        assert_eq!(summary.unrecognized,1);
        assert!(summary.truncated);
        assert!(!summary.unsafe_journal);
        assert!(summary.items.iter().all(|row|row.state==ImportRecoveryState::Malformed&&!row.current_present&&!row.can_review_current));
        let raw=serde_json::to_string(&summary)?;
        assert!(!raw.contains("/private/source")&&!raw.contains("credential")&&!raw.contains("unrecognized-name"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn pending_import_symlink_receipt_is_never_followed_or_archived() -> Result<()>{
        let td=tempfile::tempdir()?;
        let (root,id,other,_)=crash_fixture(td.path(),"import_authority_renamed")?;
        let unit=root.join("units").join(&id);
        let expected=verify_directory(&unit)?;
        let victim=td.path().join("external-untouched");
        fs::write(&victim,b"external unrelated evidence")?;
        let txn=root.join("recovery/import-verification").join(&id);
        let pending=txn.join("pending.json");
        fs::remove_file(&pending)?;
        std::os::unix::fs::symlink(&victim,&pending)?;
        let mut lib=Library::open(&root)?;
        assert!(lib.load(&id).is_err());
        assert!(lib.review_pending_import(&id).is_err());
        assert!(lib.accept_reviewed_pending_import(&id,&"0".repeat(64)).is_err());
        assert_eq!(lib.load(&other)?.title,"other healthy authority");
        assert_eq!(verify_directory(&unit)?,expected);
        assert_eq!(fs::read(&victim)?,b"external unrelated evidence");
        assert!(fs::symlink_metadata(&pending)?.file_type().is_symlink());
        assert!(!txn.join("owner-verified.json").exists());
        let summary=lib.import_recovery_summary()?;
        let entry=summary.items.iter().find(|entry|entry.unit_id==id).context("missing unsafe receipt")?;
        assert_eq!(entry.state,ImportRecoveryState::Unsafe);
        assert!(!entry.can_review_current);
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
