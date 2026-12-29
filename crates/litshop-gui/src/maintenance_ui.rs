//! Explicit per-unit maintenance, never part of ordinary synchronization.
//! All network writes go through the existing reviewed protocol and its
//! separate durable journals. No UI-side DELETE or unknown-object inventory.
use super::*;
use crate::services_ui::{SyncConfig, pref_button};
use litshop_sync::{UnitCompactionPlan, UnitReclaimBackup, UnitReclaimPlan, UnitReclaimReport};
use sha2::{Digest, Sha256};

#[derive(Clone)]
enum Stage {
    Copy(UnitCompactionPlan),
    Backup(UnitReclaimPlan),
    Verified {
        plan: UnitReclaimPlan,
        path: PathBuf,
        receipt: UnitReclaimBackup,
    },
    Done(UnitReclaimReport),
    Empty,
}
#[derive(Clone)]
pub struct MaintenanceReview {
    binding: [u8; 32],
    library: PathBuf,
    unit: String,
    stage: Stage,
    isolated: bool,
    details_seen: bool,
    details: String,
}
fn digest(value: &UnitReclaimPlan) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn receipt_matches(plan: &UnitReclaimPlan, receipt: &UnitReclaimBackup) -> Result<bool> {
    Ok(receipt.unit_id == plan.unit_id
        && receipt.plan_sha256 == digest(plan)?
        && receipt.verified_revisions > 0
        && receipt.verified_objects >= plan.candidates.len())
}
fn same_heads(a: &UnitReclaimPlan, b: &UnitReclaimPlan) -> bool {
    a.unit_id == b.unit_id
        && a.server_sha256 == b.server_sha256
        && a.directory_plan_id == b.directory_plan_id
        && a.directory_manifest_sha256 == b.directory_manifest_sha256
        && a.directory_etag == b.directory_etag
        && a.storage_generation == b.storage_generation
        && a.storage_map_sha256 == b.storage_map_sha256
        && a.storage_etag == b.storage_etag
}
impl MaintenanceReview {
    fn fresh(&self, library: &std::path::Path, cfg: &SyncConfig) -> bool {
        self.library == library && self.unit == cfg.unit_id && self.binding == cfg.binding()
    }
    fn scoped(cfg: &SyncConfig, library: &std::path::Path, stage: Stage, details: String) -> Self {
        Self {
            binding: cfg.binding(),
            library: library.to_owned(),
            unit: cfg.unit_id.clone(),
            stage,
            isolated: false,
            details_seen: false,
            details,
        }
    }
}
// Refuse local pending synchronization during maintenance writes. Other
// devices' writes are fenced/revalidated by the real backend, not by this UI.
fn no_pending(lib: &mut Library, client: &litshop_sync::DavClient, cfg: &SyncConfig) -> Result<()> {
    let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
    let status = client.read_sync_status(&adapter.state_dir(), adapter.identity(), &cfg.key)?;
    anyhow::ensure!(
        status.pending_transaction_id.is_none(),
        "{}",
        crate::i18n::text("maintenance.pending")
    );
    Ok(())
}
impl Workbench {
    fn maintenance_cfg(&self, cx: &App) -> Result<SyncConfig> {
        let unit = self
            .selected
            .as_deref()
            .context(crate::i18n::text("maintenance.select"))?;
        let cfg = self.services.config(Some(unit), cx)?;
        // Diagnostics may target a different remote UUID; this action must
        // never silently compact that rather than the displayed selected item.
        anyhow::ensure!(
            cfg.unit_id == unit,
            "{}",
            crate::i18n::text("maintenance.select")
        );
        crate::native_sync_ui::native_id(unit)?;
        Ok(cfg)
    }
    fn maintenance_review(&self, cx: &App) -> Result<(SyncConfig, MaintenanceReview)> {
        anyhow::ensure!(
            self.job.is_none(),
            "{}",
            crate::i18n::text("maintenance.pending")
        );
        let cfg = self.maintenance_cfg(cx)?;
        let review = self
            .services
            .maintenance_review
            .clone()
            .context(crate::i18n::text("maintenance.check-first"))?;
        anyhow::ensure!(
            review.fresh(&self.root, &cfg),
            "{}",
            crate::i18n::text("maintenance.stale")
        );
        Ok((cfg, review))
    }
    fn maintenance_check(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            self.job.is_none(),
            "{}",
            crate::i18n::text("maintenance.pending")
        );
        let cfg = self.maintenance_cfg(cx)?;
        let root = self.root.clone();
        self.services.maintenance_review = None;
        self.start_job(
            crate::i18n::text("maintenance.checking"),
            false,
            move |_, _| {
                let client = cfg.client()?;
                let plan =
                    client.plan_unit_paged_compaction(&cfg.unit_id, &cfg.key, 64 * 1024 * 1024)?;
                let (stage, summary, details) = if !plan.candidates.is_empty() {
                    let summary = crate::i18n::format_text(
                        "dynamic.maintenance.copy-summary",
                        &[
                            ("count", plan.candidates.len().to_string()),
                            ("media", plan.untouched_media_objects.to_string()),
                            ("revisions", plan.historical_manifests.to_string()),
                            ("packs", plan.estimated_new_containers.to_string()),
                        ],
                    );
                    let details = serde_json::to_string_pretty(&plan)?;
                    (Stage::Copy(plan), summary, details)
                } else if plan.storage_generation.is_some() {
                    // Do not manufacture a plan for unsupported/incomplete gates.
                    let plan = client.plan_unit_reclaim(&cfg.unit_id, &cfg.key)?;
                    let details = serde_json::to_string_pretty(&plan)?;
                    if plan.candidates.is_empty() {
                        (
                            Stage::Empty,
                            crate::i18n::text("maintenance.empty").into(),
                            details,
                        )
                    } else {
                        let summary = crate::i18n::format_text(
                            "dynamic.maintenance.reclaim-summary",
                            &[
                                ("count", plan.candidates.len().to_string()),
                                ("bytes", plan.candidate_wire_bytes.to_string()),
                            ],
                        );
                        (Stage::Backup(plan), summary, details)
                    }
                } else {
                    (
                        Stage::Empty,
                        crate::i18n::text("maintenance.empty").into(),
                        serde_json::to_string_pretty(&plan)?,
                    )
                };
                Ok(jobs::Outcome {
                    message: summary,
                    maintenance_review: Some(MaintenanceReview::scoped(
                        &cfg, &root, stage, details,
                    )),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn maintenance_copy(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let (cfg, review) = self.maintenance_review(cx)?;
        anyhow::ensure!(
            review.isolated && review.details_seen,
            "{}",
            crate::i18n::text("maintenance.isolate-required")
        );
        let Stage::Copy(plan) = review.stage else {
            anyhow::bail!("{}", crate::i18n::text("maintenance.check-first"))
        };
        let msg = crate::i18n::format_text(
            "dynamic.maintenance.copy-confirm",
            &[("count", plan.candidates.len().to_string())],
        );
        if MessageDialog::new()
            .set_title(crate::i18n::text("maintenance.copy"))
            .set_description(msg)
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        if let Some(r) = self.services.maintenance_review.as_mut() {
            r.isolated = false;
            r.details_seen = false;
        }
        let root = self.root.clone();
        self.start_job(
            crate::i18n::text("maintenance.copying"),
            false,
            move |lib, _| {
                let client = cfg.client()?;
                no_pending(lib, &client, &cfg)?;
                let identity = litshop_sync_native::maintenance_server_identity(&cfg.server, &cfg.key);
                let journal = litshop_sync_native::unit_compaction_journal(lib, &plan, &identity)?;
                // Protocol rechecks fresh exact plan and validators, recognizes
                // only its exact durable ACK-loss journal, and fences publication.
                let result = client.execute_unit_compaction(&plan, &cfg.key, &journal)?;
                anyhow::ensure!(
                    result.deleted_objects == 0,
                    "{}",
                    crate::i18n::text("maintenance.invalid")
                );
                let mut details = serde_json::to_string_pretty(&result)?;
                let stage = match client.plan_unit_reclaim(&cfg.unit_id, &cfg.key) {
                    Ok(p) if !p.candidates.is_empty() => {
                        details.push('\n');
                        details.push_str(&serde_json::to_string_pretty(&p)?);
                        Stage::Backup(p)
                    }
                    Ok(_) => Stage::Empty,
                    Err(e) => {
                        details.push('\n');
                        details.push_str(&format!("{e:#}"));
                        Stage::Empty
                    }
                };
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text(
                        "dynamic.maintenance.copied",
                        &[("count", result.relocated_objects.to_string())],
                    ),
                    maintenance_review: Some(MaintenanceReview::scoped(
                        &cfg, &root, stage, details,
                    )),
                    clear_sync_preview: true,
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn maintenance_backup(&mut self,window:&mut Window,cx: &mut Context<Self>) -> Result<()> {
        let (cfg,review)=self.maintenance_review(cx)?;
        let Stage::Backup(plan)=review.stage else {anyhow::bail!("{}",crate::i18n::text("maintenance.check-first"))};
        let request=crate::file_picker::Request::save().title(crate::i18n::text("maintenance.new-backup")).name("Literature-history.litbackup");
        self.pick_path(request,window,cx,move|this,path,_,cx|{
            let (current,review)=this.maintenance_review(cx)?;
            anyhow::ensure!(current.binding()==cfg.binding()&&matches!(review.stage,Stage::Backup(ref p) if p==&plan),"{}",crate::i18n::text("maintenance.stale"));
            this.maintenance_backup_at(cfg,plan,path,cx)
        })
    }
    fn maintenance_backup_at(&mut self,cfg:SyncConfig,plan:UnitReclaimPlan,path:PathBuf,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!(
            !path.exists(),
            "{}",
            crate::i18n::text("maintenance.new-backup")
        );
        let root = self.root.clone();
        self.start_job(
            crate::i18n::text("maintenance.backing-up"),
            false,
            move |lib, _| {
                let path = litshop_sync_native::independent_reclaim_location(lib.root(), &path)?;
                let client = cfg.client()?;
                anyhow::ensure!(
                    client.plan_unit_reclaim(&cfg.unit_id, &cfg.key)? == plan,
                    "{}",
                    crate::i18n::text("maintenance.stale")
                );
                let receipt = client.create_unit_reclaim_backup(&plan, &cfg.key, &path)?;
                // Separate independent read of backup bytes, with no remote access.
                let reread = litshop_sync::read_unit_reclaim_backup_plan(&cfg.key, &path)?;
                let checked = litshop_sync::verify_unit_reclaim_backup(&plan, &cfg.key, &path)?;
                anyhow::ensure!(
                    reread == plan && checked == receipt && receipt_matches(&plan, &receipt)?,
                    "{}",
                    crate::i18n::text("maintenance.invalid")
                );
                let details = serde_json::to_string_pretty(&(&plan, &receipt, &path))?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text(
                        "dynamic.maintenance.verified",
                        &[("count", receipt.verified_revisions.to_string())],
                    ),
                    maintenance_review: Some(MaintenanceReview::scoped(
                        &cfg,
                        &root,
                        Stage::Verified {
                            plan,
                            path,
                            receipt,
                        },
                        details,
                    )),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn maintenance_load_backup(&mut self,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.job.is_none(),"{}",crate::i18n::text("maintenance.pending"));
        let cfg=self.maintenance_cfg(cx)?;
        let request=crate::file_picker::Request::folder().title(crate::i18n::text("maintenance.open-backup"));
        self.pick_path(request,window,cx,move|this,path,_,cx|{
            anyhow::ensure!(this.job.is_none()&&this.maintenance_cfg(cx)?.binding()==cfg.binding(),"{}",crate::i18n::text("maintenance.stale"));
            this.maintenance_load_backup_at(cfg,path,cx)
        })
    }
    fn maintenance_load_backup_at(&mut self,cfg:SyncConfig,path:PathBuf,cx:&mut Context<Self>)->Result<()>{
        let root = self.root.clone();
        self.services.maintenance_review = None;
        self.start_job(
            crate::i18n::text("maintenance.verifying"),
            false,
            move |lib, _| {
                let path = litshop_sync_native::independent_reclaim_location(lib.root(), &path)?;
                let plan = litshop_sync::read_unit_reclaim_backup_plan(&cfg.key, &path)?;
                anyhow::ensure!(
                    plan.unit_id == cfg.unit_id && !plan.candidates.is_empty(),
                    "{}",
                    crate::i18n::text("maintenance.stale")
                );
                let receipt = litshop_sync::verify_unit_reclaim_backup(&plan, &cfg.key, &path)?;
                anyhow::ensure!(
                    receipt_matches(&plan, &receipt)?,
                    "{}",
                    crate::i18n::text("maintenance.invalid")
                );
                let client = cfg.client()?;
                let fresh = client.plan_unit_reclaim(&cfg.unit_id, &cfg.key)?;
                anyhow::ensure!(
                    same_heads(&plan, &fresh),
                    "{}",
                    crate::i18n::text("maintenance.stale")
                );
                // An already-partial reclaim is allowed only if this device has
                // the exact original durable journal, and remaining sources are
                // a subset. The backend then verifies the journal and remote
                // intent ledger before proceeding, not UI assumptions.
                if fresh != plan {
                    let identity =
                        litshop_sync_native::maintenance_server_identity(&cfg.server, &cfg.key);
                    let journal = litshop_sync_native::unit_reclaim_journal(lib, &plan, &identity)?;
                    anyhow::ensure!(
                        journal.is_file()
                            && fresh.candidates.iter().all(|x| plan.candidates.contains(x)),
                        "{}",
                        crate::i18n::text("maintenance.stale")
                    );
                }
                let details = serde_json::to_string_pretty(&(&plan, &receipt, &path))?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text(
                        "dynamic.maintenance.verified",
                        &[("count", receipt.verified_revisions.to_string())],
                    ),
                    maintenance_review: Some(MaintenanceReview::scoped(
                        &cfg,
                        &root,
                        Stage::Verified {
                            plan,
                            path,
                            receipt,
                        },
                        details,
                    )),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn maintenance_reclaim(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let (cfg, review) = self.maintenance_review(cx)?;
        anyhow::ensure!(
            review.isolated && review.details_seen,
            "{}",
            crate::i18n::text("maintenance.isolate-required")
        );
        let Stage::Verified {
            plan,
            path,
            receipt,
        } = review.stage
        else {
            anyhow::bail!("{}", crate::i18n::text("maintenance.check-first"))
        };
        anyhow::ensure!(
            !plan.candidates.is_empty() && receipt_matches(&plan, &receipt)?,
            "{}",
            crate::i18n::text("maintenance.invalid")
        );
        let msg = crate::i18n::format_text(
            "dynamic.maintenance.reclaim-confirm",
            &[
                ("count", plan.candidates.len().to_string()),
                ("revisions", receipt.verified_revisions.to_string()),
                ("path", crate::path_display::visible_path(&path)),
            ],
        );
        if MessageDialog::new()
            .set_title(crate::i18n::text("maintenance.reclaim"))
            .set_description(msg)
            .set_buttons(MessageButtons::YesNo)
            .show()
            != MessageDialogResult::Yes
        {
            return Ok(());
        }
        if let Some(r) = self.services.maintenance_review.as_mut() {
            r.isolated = false;
            r.details_seen = false;
        }
        let root = self.root.clone();
        self.start_job(
            crate::i18n::text("maintenance.reclaiming"),
            false,
            move |lib, _| {
                let path = litshop_sync_native::independent_reclaim_location(lib.root(), &path)?;
                let client = cfg.client()?;
                no_pending(lib, &client, &cfg)?;
                anyhow::ensure!(
                    litshop_sync::read_unit_reclaim_backup_plan(&cfg.key, &path)? == plan
                        && litshop_sync::verify_unit_reclaim_backup(&plan, &cfg.key, &path)? == receipt,
                    "{}",
                    crate::i18n::text("maintenance.invalid")
                );
                let fresh = client.plan_unit_reclaim(&cfg.unit_id, &cfg.key)?;
                anyhow::ensure!(
                    same_heads(&plan, &fresh),
                    "{}",
                    crate::i18n::text("maintenance.stale")
                );
                let identity = litshop_sync_native::maintenance_server_identity(&cfg.server, &cfg.key);
                let journal = litshop_sync_native::unit_reclaim_journal(lib, &plan, &identity)?;
                anyhow::ensure!(
                    fresh == plan
                        || (journal.is_file()
                            && fresh.candidates.iter().all(|x| plan.candidates.contains(x))),
                    "{}",
                    crate::i18n::text("maintenance.stale")
                );
                let report = client.execute_unit_reclaim(&plan, &cfg.key, &path, &journal, true)?;
                anyhow::ensure!(
                    report.backup == receipt && report.deleted_objects == plan.candidates.len(),
                    "{}",
                    crate::i18n::text("maintenance.invalid")
                );
                let details = serde_json::to_string_pretty(&report)?;
                Ok(jobs::Outcome {
                    message: crate::i18n::format_text(
                        "dynamic.maintenance.reclaimed",
                        &[("count", report.deleted_objects.to_string())],
                    ),
                    maintenance_review: Some(MaintenanceReview::scoped(
                        &cfg,
                        &root,
                        Stage::Done(report),
                        details,
                    )),
                    clear_sync_preview: true,
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn render_maintenance(&self, cx: &mut Context<Self>) -> Div {
        let selected = self
            .item
            .as_ref()
            .filter(|m| self.selected.as_deref() == Some(m.id.as_str()));
        let enabled = self.job.is_none() && selected.is_some() && self.maintenance_cfg(cx).is_ok();
        let review = self.services.maintenance_review.as_ref();
        let fresh = enabled
            && review.is_some_and(|r| {
                self.maintenance_cfg(cx)
                    .is_ok_and(|c| r.fresh(&self.root, &c))
            });
        let name = selected
            .map(|m| m.title.clone())
            .unwrap_or_else(|| crate::i18n::text("maintenance.select").to_owned());
        let mut row = div().flex().flex_wrap().gap_2();
        if enabled {
            row = row
                .child(
                    pref_button(
                        "maintenance-check",
                        crate::i18n::action("maintenance.check"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let r = this.maintenance_check(cx);
                        this.report(r, "");
                        cx.notify();
                    })),
                )
                .child(
                    pref_button(
                        "maintenance-load-backup",
                        crate::i18n::action("maintenance.verify"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        let r = this.maintenance_load_backup(window,cx);
                        this.report(r, "");
                        cx.notify();
                    })),
                );
        }
        let mut view = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(muted(name))
            .child(row);
        if let Some(r) = review.filter(|_| fresh) {
            let summary = match &r.stage {
                Stage::Copy(p) => crate::i18n::format_text(
                    "dynamic.maintenance.copy-summary",
                    &[
                        ("count", p.candidates.len().to_string()),
                        ("media", p.untouched_media_objects.to_string()),
                        ("revisions", p.historical_manifests.to_string()),
                        ("packs", p.estimated_new_containers.to_string()),
                    ],
                ),
                Stage::Backup(p) => crate::i18n::format_text(
                    "dynamic.maintenance.reclaim-summary",
                    &[
                        ("count", p.candidates.len().to_string()),
                        ("bytes", p.candidate_wire_bytes.to_string()),
                    ],
                ),
                Stage::Verified { plan, receipt, .. } => crate::i18n::format_text(
                    "dynamic.maintenance.ready",
                    &[
                        ("count", plan.candidates.len().to_string()),
                        ("revisions", receipt.verified_revisions.to_string()),
                    ],
                ),
                Stage::Done(report) => crate::i18n::format_text(
                    "dynamic.maintenance.reclaimed",
                    &[("count", report.deleted_objects.to_string())],
                ),
                Stage::Empty => crate::i18n::text("maintenance.empty").into(),
            };
            let isolated = r.isolated;
            let details_seen = r.details_seen;
            let mut actions = div().flex().flex_wrap().gap_2().child(
                pref_button(
                    "maintenance-details",
                    crate::i18n::action("maintenance.details"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Ok((_, r)) = this.maintenance_review(cx) {
                        this.services.output = r.details;
                        this.services.output_open = true;
                        if let Some(r) = this.services.maintenance_review.as_mut() {
                            r.details_seen = true;
                        }
                    }
                    cx.notify();
                })),
            );
            if matches!(&r.stage, Stage::Copy(_) | Stage::Verified { .. }) {
                actions = actions.child(
                    pref_button(
                        "maintenance-isolate",
                        crate::i18n::selected(crate::i18n::action("maintenance.isolate"), isolated),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Ok((_, r)) = this.maintenance_review(cx) {
                            let next = r.isolated
                                || MessageDialog::new()
                                    .set_title(crate::i18n::text("maintenance.isolate"))
                                    .set_description(crate::i18n::text(
                                        "maintenance.isolate-confirm",
                                    ))
                                    .set_buttons(MessageButtons::YesNo)
                                    .show()
                                    == MessageDialogResult::Yes;
                            if next {
                                if let Some(r) = this.services.maintenance_review.as_mut() {
                                    r.isolated = !r.isolated;
                                }
                            }
                        }
                        cx.notify();
                    })),
                );
            }
            match &r.stage {
                Stage::Copy(_) if isolated && details_seen => {
                    actions = actions.child(
                        pref_button("maintenance-copy", crate::i18n::action("maintenance.copy"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let r = this.maintenance_copy(cx);
                                this.report(r, "");
                                cx.notify();
                            })),
                    )
                }
                Stage::Backup(_) => {
                    actions = actions.child(
                        pref_button(
                            "maintenance-backup",
                            crate::i18n::action("maintenance.backup"),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            let r = this.maintenance_backup(window,cx);
                            this.report(r, "");
                            cx.notify();
                        })),
                    )
                }
                Stage::Verified { .. } if isolated && details_seen => {
                    actions = actions.child(
                        pref_button(
                            "maintenance-reclaim",
                            crate::i18n::action("maintenance.reclaim"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let r = this.maintenance_reclaim(cx);
                            this.report(r, "");
                            cx.notify();
                        })),
                    )
                }
                _ => {}
            }
            view = view.child(muted(summary)).child(actions);
        } else if review.is_some() && enabled {
            view = view.child(muted(crate::i18n::text("maintenance.stale")));
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receipt_must_bind_exact_plan_and_history() {
        let p = UnitReclaimPlan {
            unit_id: "unit".into(),
            server_sha256: "server".into(),
            directory_plan_id: "revision".into(),
            directory_manifest_sha256: "manifest".into(),
            directory_etag: "dir-tag".into(),
            storage_generation: "gen".into(),
            storage_map_sha256: "map".into(),
            storage_etag: "storage-tag".into(),
            candidates: vec![],
            candidate_wire_bytes: 0,
        };
        let mut receipt = UnitReclaimBackup {
            unit_id: p.unit_id.clone(),
            plan_sha256: digest(&p).unwrap(),
            verified_revisions: 1,
            verified_objects: 0,
            verified_ciphertext_bytes: 0,
            inventory_sha256: "inventory".into(),
        };
        assert!(receipt_matches(&p, &receipt).unwrap());
        let mut changed = p.clone();
        changed.storage_etag.push('x');
        assert!(!same_heads(&p, &changed));
        assert!(!receipt_matches(&changed, &receipt).unwrap());
        receipt.verified_revisions = 0;
        assert!(!receipt_matches(&p, &receipt).unwrap());
    }
}
