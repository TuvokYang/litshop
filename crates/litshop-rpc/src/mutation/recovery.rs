//! Recovery is a distinct, explicitly reviewed operation on existing Core
//! native journals. Neither inspecting nor reviewing performs a mutation.
//! A recovery token names one exact state, not permission to replay a plan.
use super::*;
pub(super) struct PendingRecovery {
    operation_id: String,
    inspect: InspectMetadataRecovery,
    state_sha256: String,
}
impl PendingRecovery {
    pub(super) fn operation_id(&self) -> &str {
        &self.operation_id
    }
}

#[derive(Clone)]
enum RecoveryPlan {
    Create {
        record: MetadataBatchRecord,
        origin: MetadataBatchOrigin,
    },
    Edit {
        core_digest: String,
    },
}
struct Inspected {
    status: RecoveryStatus,
    plan: Option<RecoveryPlan>,
}
fn set_state(s: &mut RecoveryStatus, state: RecoveryState, action: RecoveryAction) {
    s.state = state as i32;
    s.action = action as i32;
}
fn no_action() -> RecoveryAction {
    RecoveryAction::None
}
fn state_sha(status: &RecoveryStatus) -> String {
    let mut value = status.clone();
    value.state_sha256.clear();
    let mut h = Sha256::new();
    h.update(b"litshop-metadata-recovery-state-v1\0");
    h.update(value.encode_to_vec());
    hex::encode(h.finalize())
}
fn seal_status(mut status: RecoveryStatus) -> Wire<RecoveryStatus> {
    // Keep the exact current SHA even when the optional current metadata
    // projection cannot fit beside before/after and the response envelope.
    if status.encoded_len() > MAX_FRAME_BYTES - 2048 {
        status.current = None;
    }
    if status.encoded_len() > MAX_FRAME_BYTES - 2048 {
        return Err(RpcError::new(
            -32012,
            "Recovery metadata exceeds RPC representation limits",
        ));
    }
    status.state_sha256 = state_sha(&status);
    Ok(status)
}
impl Engine {
    fn current_recovery_head(&self, id: &str, status: &mut RecoveryStatus) -> Wire<()> {
        // The native journal verifies physical revision history. Also bind
        // the latest logical head, even if a newer edit or tombstone exists.
        let m = self.library.load(id).map_err(|_| conflict())?;
        status.current_deleted = m.deleted;
        status.current_manifest_sha256 = manifest_digest(&m)?;
        let v = editable(&m);
        // An oversized or legacy-unrepresentable current projection does not
        // invalidate the exact head digest; omit its value rather than truncate.
        if validate(&v).is_ok() && status.encoded_len() + v.encoded_len() + 8192 < MAX_FRAME_BYTES {
            status.current = Some(v);
        }
        status.current_item = Some(summary(m));
        Ok(())
    }
    /// The frontend may keep only the operation UUID and review hash. A
    /// native edit journal retains exact changes; a published create has
    /// the original historical rev1. An unpublished create only has a plan
    /// hash and assigned identity, so it cannot be reconstructed.
    fn resolve_recovery_proposal(
        &self,
        root: &RootBinding,
        req: &InspectMetadataRecovery,
    ) -> Wire<Result<ReviewMetadataMutation, RecoveryStatus>> {
        if let Some(original) = req.original.as_ref() {
            self.authorize(&original.owner_session)?;
            if (!req.owner_session.is_empty() && req.owner_session != original.owner_session)
                || (!req.operation_id.is_empty() && req.operation_id != original.operation_id)
            {
                return Err(conflict());
            }
            return Ok(Ok(original.clone()));
        }
        self.authorize(&req.owner_session)?;
        self.proof.verify(root).map_err(|_| unavailable())?;
        let id = &req.operation_id;
        let d = &req.expected_review_sha256;
        if !uuid(id) || !hash_value(d) {
            return Err(invalid());
        }
        let created = present(&root.path().join("metadata-ingest").join(id))?;
        let edited = present(&root.path().join("metadata-edit-batches").join(id))?;
        if created && edited {
            return Err(conflict());
        }
        let make = |op| ReviewMetadataMutation {
            owner_session: req.owner_session.clone(),
            operation_id: id.clone(),
            operation: Some(op),
        };
        let mut status = RecoveryStatus {
            operation_id: id.clone(),
            review_sha256: d.clone(),
            ..Default::default()
        };
        if created {
            let native = self
                .library
                .inspect_metadata_batch(id)
                .map_err(|_| conflict())?;
            let origin = MetadataBatchOrigin {
                source_sha256: d.clone(),
                start_ordinal: 0,
            };
            if native.receipt.origin.as_ref() != Some(&origin)
                || native.receipt.entries.len() != 1
                || native.states.len() != 1
            {
                return Err(conflict());
            }
            let unit = &native.receipt.entries[0].unit_id;
            match native.states[0] {
                MetadataBatchEntryState::Published => {
                    self.library.verify_unit(unit).map_err(|_| conflict())?;
                    let first = self
                        .library
                        .load_revision(unit, 1)
                        .map_err(|_| conflict())?;
                    let after = editable(&first);
                    validate(&after)?;
                    let op = Operation::Create(CreateMetadata { after: Some(after) });
                    if operation_digest(id, &op) != *d {
                        return Err(conflict());
                    }
                    return Ok(Ok(make(op)));
                }
                MetadataBatchEntryState::Unpublished if !native.receipt.complete => {
                    set_state(&mut status, RecoveryState::Pending, no_action());
                    status.requires_original_proposal = true;
                }
                _ => set_state(&mut status, RecoveryState::Conflict, no_action()),
            }
            status.native_journal_sha256 = serde_json::to_vec(&native)
                .map(|v| digest(&v))
                .map_err(|_| unavailable())?;
            status.planned_item_id = unit.clone();
        } else if edited {
            let reader = LibraryReader::open(root.path()).map_err(|_| unavailable())?;
            let (_, changes) = reader
                .review_metadata_edit_batch(id)
                .map_err(|_| conflict())?;
            if changes.len() != 1 {
                return Err(conflict());
            }
            let change = &changes[0];
            self.library
                .verify_unit(&change.id)
                .map_err(|_| conflict())?;
            let before = self
                .library
                .load_revision(&change.id, change.expected_revision)
                .map_err(|_| conflict())?;
            if before.deleted
                || change.before != before.metadata
                || change.before_title != before.title
            {
                return Err(conflict());
            }
            let sha = manifest_digest(&before)?;
            let mut proposed = before;
            proposed.title = change.after_title.clone();
            proposed.metadata = change.after.clone();
            let after = editable(&proposed);
            validate(&after)?;
            let op = Operation::Edit(EditMetadata {
                item_id: change.id.clone(),
                expected_revision: change.expected_revision,
                expected_manifest_sha256: sha,
                after: Some(after),
            });
            if operation_digest(id, &op) != *d {
                return Err(conflict());
            }
            // The ordinary inspector below also reconstructs MetadataChange
            // from the proposal and compares the complete native plan,
            // including extra fields which cannot be edited over RPC.
            return Ok(Ok(make(op)));
        } else {
            set_state(&mut status, RecoveryState::NoJournal, no_action());
        }
        self.proof.verify(root).map_err(|_| unavailable())?;
        Ok(Err(seal_status(status)?))
    }
    fn inspect_recovery_inner(
        &self,
        root: &RootBinding,
        req: &InspectMetadataRecovery,
    ) -> Wire<Inspected> {
        let original = match self.resolve_recovery_proposal(root, req)? {
            Ok(original) => original,
            Err(status) => return Ok(Inspected { status, plan: None }),
        };
        self.authorize(&original.owner_session)?;
        self.proof.verify(root).map_err(|_| unavailable())?;
        if !uuid(&original.operation_id) || !hash_value(&req.expected_review_sha256) {
            return Err(invalid());
        }
        let op = original.operation.as_ref().ok_or_else(invalid)?;
        let id = &original.operation_id;
        let d = operation_digest(id, op);
        if d != req.expected_review_sha256 {
            return Err(conflict());
        }
        let mut status = RecoveryStatus {
            operation_id: id.clone(),
            review_sha256: d.clone(),
            ..Default::default()
        };
        let mut plan = None;
        match op {
            Operation::Create(req) => {
                let after = req.after.as_ref().ok_or_else(invalid)?;
                validate(after)?;
                status.after = Some(after.clone());
                if present(&root.path().join("metadata-edit-batches").join(id))? {
                    return Err(conflict());
                }
                if !present(&root.path().join("metadata-ingest").join(id))? {
                    set_state(&mut status, RecoveryState::NoJournal, no_action());
                } else {
                    let native = self
                        .library
                        .inspect_metadata_batch(id)
                        .map_err(|_| conflict())?;
                    let origin = MetadataBatchOrigin {
                        source_sha256: d.clone(),
                        start_ordinal: 0,
                    };
                    if native.receipt.origin.as_ref() != Some(&origin)
                        || native.receipt.entries.len() != 1
                        || native.states.len() != 1
                    {
                        return Err(conflict());
                    }
                    status.native_journal_sha256 = serde_json::to_vec(&native)
                        .map(|v| digest(&v))
                        .map_err(|_| unavailable())?;
                    let unit = &native.receipt.entries[0].unit_id;
                    status.planned_item_id = unit.clone();
                    match native.states[0] {
                        MetadataBatchEntryState::Unpublished if !native.receipt.complete => {
                            set_state(
                                &mut status,
                                RecoveryState::Pending,
                                RecoveryAction::ResumeCreate,
                            );
                            plan = Some(RecoveryPlan::Create {
                                record: MetadataBatchRecord {
                                    title: after.title.clone(),
                                    metadata: after_metadata(after, None),
                                },
                                origin,
                            });
                        }
                        MetadataBatchEntryState::Published => {
                            self.current_recovery_head(unit, &mut status)?;
                            let item = self.historical(unit, 1)?;
                            if native.receipt.complete {
                                set_state(&mut status, RecoveryState::Committed, no_action());
                                status.existing = Some(self.receipt(
                                    id,
                                    &d,
                                    MutationDisposition::AlreadyCommitted,
                                    Some(item),
                                ));
                            } else {
                                set_state(
                                    &mut status,
                                    RecoveryState::AuthorityProjectionPending,
                                    RecoveryAction::ReconcileCreatedProjection,
                                );
                                status.existing = Some(self.receipt(
                                    id,
                                    &d,
                                    MutationDisposition::AuthorityProjectionPending,
                                    Some(item),
                                ));
                                plan = Some(RecoveryPlan::Create {
                                    record: MetadataBatchRecord {
                                        title: after.title.clone(),
                                        metadata: after_metadata(after, None),
                                    },
                                    origin,
                                });
                            }
                        }
                        _ => set_state(&mut status, RecoveryState::Conflict, no_action()),
                    }
                }
            }
            Operation::Edit(req) => {
                let after = req.after.as_ref().ok_or_else(invalid)?;
                validate(after)?;
                if !uuid(&req.item_id)
                    || req.expected_revision == 0
                    || req.expected_revision == u64::MAX
                    || !hash_value(&req.expected_manifest_sha256)
                {
                    return Err(invalid());
                }
                status.after = Some(after.clone());
                status.planned_item_id = req.item_id.clone();
                if present(&root.path().join("metadata-ingest").join(id))? {
                    return Err(conflict());
                }
                let reader = LibraryReader::open(root.path()).map_err(|_| unavailable())?;
                if !reader
                    .metadata_edit_batch_exists(id)
                    .map_err(|_| conflict())?
                {
                    set_state(&mut status, RecoveryState::NoJournal, no_action());
                } else {
                    self.library
                        .verify_unit(&req.item_id)
                        .map_err(|_| conflict())?;
                    let before = self
                        .library
                        .load_revision(&req.item_id, req.expected_revision)
                        .map_err(|_| conflict())?;
                    if before.deleted || manifest_digest(&before)? != req.expected_manifest_sha256 {
                        return Err(conflict());
                    }
                    let bv = editable(&before);
                    validate(&bv)?;
                    status.before = Some(bv);
                    let change = MetadataChange {
                        id: before.id.clone(),
                        expected_revision: before.revision,
                        before_title: before.title.clone(),
                        after_title: after.title.clone(),
                        before: before.metadata.clone(),
                        after: after_metadata(after, Some(&before.metadata)),
                    };
                    let (native, changes) = reader
                        .review_metadata_edit_batch(id)
                        .map_err(|_| conflict())?;
                    if changes.as_slice() != std::slice::from_ref(&change)
                        || native.entries.len() != 1
                    {
                        return Err(conflict());
                    }
                    status.native_plan_sha256 = native.plan_sha256.clone();
                    status.native_journal_sha256 = serde_json::to_vec(&native)
                        .map(|v| digest(&v))
                        .map_err(|_| unavailable())?;
                    self.current_recovery_head(&req.item_id, &mut status)?;
                    let open = native.terminal.is_none();
                    match native.entries[0].state {
                        MetadataEditState::Pending if open => {
                            set_state(
                                &mut status,
                                RecoveryState::Pending,
                                RecoveryAction::ResumeEdit,
                            );
                        }
                        MetadataEditState::Committed => {
                            set_state(
                                &mut status,
                                RecoveryState::Committed,
                                if open {
                                    RecoveryAction::FinalizeEditReceipt
                                } else {
                                    no_action()
                                },
                            );
                            status.existing = Some(self.receipt(
                                id,
                                &d,
                                MutationDisposition::AlreadyCommitted,
                                Some(self.historical(&req.item_id, req.expected_revision + 1)?),
                            ));
                        }
                        MetadataEditState::ObservedExactAfter => {
                            // The exact historical revision is present without
                            // the native commit receipt. Recognizing equivalence
                            // is not proof this operation authored the revision.
                            set_state(
                                &mut status,
                                RecoveryState::ObservedEquivalent,
                                if open {
                                    RecoveryAction::AcknowledgeEquivalentEdit
                                } else {
                                    no_action()
                                },
                            );
                            status.existing = Some(self.receipt(
                                id,
                                &d,
                                MutationDisposition::ObservedEquivalent,
                                Some(self.historical(&req.item_id, req.expected_revision + 1)?),
                            ));
                        }
                        MetadataEditState::AuthorityCommittedProjectionPending => {
                            // Core permits finalization only if the current index
                            // is already complete. Do not perform an unreviewed
                            // broad repair or invent a successful projection.
                            let ready = self.library.index_status().is_ok_and(|s| s.complete);
                            let action = if open && ready {
                                RecoveryAction::FinalizeEditReceipt
                            } else {
                                no_action()
                            };
                            let finalized =
                                matches!(native.terminal, Some(MetadataEditTerminal::Completed))
                                    && ready;
                            set_state(
                                &mut status,
                                if finalized {
                                    RecoveryState::Committed
                                } else {
                                    RecoveryState::AuthorityProjectionPending
                                },
                                action,
                            );
                            status.existing = Some(self.receipt(
                                id,
                                &d,
                                if finalized {
                                    MutationDisposition::AlreadyCommitted
                                } else {
                                    MutationDisposition::AuthorityProjectionPending
                                },
                                Some(self.historical(&req.item_id, req.expected_revision + 1)?),
                            ));
                        }
                        MetadataEditState::AbortedPending => {
                            set_state(&mut status, RecoveryState::Aborted, no_action())
                        }
                        _ => set_state(&mut status, RecoveryState::Conflict, no_action()),
                    }
                    if status.action != no_action() as i32 {
                        plan = Some(RecoveryPlan::Edit {
                            core_digest: native.plan_sha256,
                        });
                    }
                }
            }
        }
        self.proof.verify(root).map_err(|_| unavailable())?;
        Ok(Inspected {
            status: seal_status(status)?,
            plan,
        })
    }
    pub(crate) fn inspect_recovery(
        &self,
        root: &RootBinding,
        req: InspectMetadataRecovery,
    ) -> Wire<RecoveryStatus> {
        self.inspect_recovery_inner(root, &req).map(|x| x.status)
    }
    pub(crate) fn review_recovery(
        &mut self,
        root: &RootBinding,
        req: ReviewMetadataRecovery,
    ) -> Wire<RecoveryReview> {
        let inspect = req.inspect.ok_or_else(invalid)?;
        let inspected = self.inspect_recovery_inner(root, &inspect)?;
        let status = inspected.status;
        if status.state_sha256 != req.expected_state_sha256 {
            return Err(stale());
        }
        if inspected.plan.is_none() {
            return Err(RpcError::new(
                -32024,
                "Native journal has no safe recovery action",
            ));
        }
        if self.reviews.len() + self.recovery_reviews.len() >= MAX_REVIEWS
            || self
                .reviews
                .values()
                .any(|p| p.operation_id == status.operation_id)
            || self
                .recovery_reviews
                .values()
                .any(|p| p.operation_id == status.operation_id)
        {
            return Err(RpcError::new(
                -32023,
                "Pending metadata review limit or duplicate operation",
            ));
        }
        let recovery_id = Uuid::new_v4().to_string();
        self.recovery_reviews.insert(
            recovery_id.clone(),
            PendingRecovery {
                operation_id: status.operation_id.clone(),
                inspect,
                state_sha256: status.state_sha256.clone(),
            },
        );
        Ok(RecoveryReview {
            status: Some(status),
            recovery_id,
        })
    }
    pub(crate) fn commit_recovery(
        &mut self,
        root: &RootBinding,
        req: CommitMetadataRecovery,
    ) -> Wire<RecoveryOutcome> {
        self.authorize(&req.owner_session)?;
        let pending = self
            .recovery_reviews
            .remove(&req.recovery_id)
            .ok_or_else(stale)?;
        if pending.state_sha256 != req.state_sha256 {
            return Err(stale());
        }
        let checked = self.inspect_recovery_inner(root, &pending.inspect)?;
        if checked.status.state_sha256 != pending.state_sha256 {
            return Err(stale());
        }
        let action = RecoveryAction::try_from(checked.status.action).map_err(|_| stale())?;
        let plan = checked.plan.ok_or_else(stale)?;
        let id = &checked.status.operation_id;
        let d = &checked.status.review_sha256;
        let uncertain = || {
            RpcError::new(
                -32025,
                "Recovery outcome uncertain; inspect the same operation before retry",
            )
        };
        // Exact state was freshly revalidated above. Native operations also
        // check their immutable plan and authority at their own publication
        // boundary. A nonpublishing action is never allowed to become a write.
        let newly_published = match plan {
            RecoveryPlan::Create { record, origin } => {
                let check = || self.proof.verify(root);
                match action {
                    RecoveryAction::ResumeCreate => {
                        let (receipt, published) = self
                            .library
                            .resume_reviewed_metadata_batch(id, &record, &origin, &check)
                            .map_err(|_| uncertain())?;
                        if !receipt.complete {
                            return Err(uncertain());
                        }
                        published
                    }
                    RecoveryAction::ReconcileCreatedProjection => {
                        let receipt = self
                            .library
                            .reconcile_published_metadata_batch(id, &record, &origin, &check)
                            .map_err(|_| uncertain())?;
                        if !receipt.complete {
                            return Err(uncertain());
                        }
                        false
                    }
                    _ => return Err(stale()),
                }
            }
            RecoveryPlan::Edit { core_digest } => {
                if !matches!(
                    action,
                    RecoveryAction::ResumeEdit
                        | RecoveryAction::AcknowledgeEquivalentEdit
                        | RecoveryAction::FinalizeEditReceipt
                ) {
                    return Err(stale());
                }
                let pending_edit = action == RecoveryAction::ResumeEdit;
                let accept_equivalent = action == RecoveryAction::AcknowledgeEquivalentEdit;
                let mut write_checks = 0usize;
                let recovered = self
                    .library
                    .resume_metadata_edit_batch_guarded(
                        id,
                        &core_digest,
                        accept_equivalent,
                        |change| {
                            self.proof.verify(root)?;
                            if change.is_some() {
                                anyhow::ensure!(
                                    pending_edit,
                                    "Acknowledgement cannot publish a new revision"
                                );
                                write_checks += 1;
                            }
                            Ok(())
                        },
                    )
                    .map_err(|_| uncertain())?;
                pending_edit
                    && write_checks == 2
                    && recovered.entries.len() == 1
                    && recovered.entries[0].state == MetadataEditState::Committed
                    && recovered.terminal == Some(MetadataEditTerminal::Completed)
            }
        };
        self.proof.verify(root).map_err(|_| {
            RpcError::new(
                -32025,
                "Recovery outcome uncertain; inspect the same operation before retry",
            )
        })?;
        let after = self.inspect_recovery_inner(root, &pending.inspect)?.status;
        let mut receipt = after.existing.clone().ok_or_else(|| {
            RpcError::new(
                -32025,
                "Recovery outcome uncertain; inspect the same operation before retry",
            )
        })?;
        if newly_published
            && after.state == RecoveryState::Committed as i32
            && receipt.disposition == MutationDisposition::AlreadyCommitted as i32
        {
            // This verified recovery actually moved an unpublished/pending
            // native journal to committed authority. Emit one event only.
            receipt.disposition = MutationDisposition::Committed as i32;
            self.record_committed(&receipt)?;
        }
        // Reconciliation/acknowledgement of preexisting authority never emits
        // another publication event, even if its derived projection changed.
        Ok(RecoveryOutcome {
            status: Some(after),
            receipt: Some(receipt),
        })
    }
}
