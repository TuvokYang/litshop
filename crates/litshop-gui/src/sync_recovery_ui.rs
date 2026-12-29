//! Distinguish independently authenticated literature units, recoverable
//! organization control, a new catalog and derived searchable indexes.
use super::*;
use litshop_sync::SyncLibrary;
use std::collections::BTreeMap;

#[derive(Clone)]
pub struct GateRepairReview {
    binding: [u8; 32],
    plan: litshop_sync::DirectGateRepairPlan,
    old_clients_isolated: bool,
}
#[derive(Clone)]
pub struct IndependentDiscoveryView {
    binding: [u8; 32],
    pub discovery: litshop_sync::RemoteUnitDiscovery,
}
#[derive(Clone, Debug, Default)]
pub struct FullTextRecovery {
    pub indexed_pdf_attachments: usize,
    pub indexed_pages: usize,
    pub pending: BTreeMap<String, String>,
    pub cancelled: bool,
    pub index_verified: bool,
    pub source_coverage_complete: bool,
    report_path: Option<PathBuf>,
    report_issue: Option<String>,
}
impl FullTextRecovery {
    pub(super) fn summary(&self) -> String {
        format!(
            "PDF 正文：{} 份附件、{} 页已投影；{} 项待处理{}；索引投影校验 {}；支持的原件正文覆盖 {}。",
            self.indexed_pdf_attachments,
            self.indexed_pages,
            self.pending.len(),
            if self.cancelled {
                "（已取消剩余提取）"
            } else {
                ""
            },
            if self.index_verified {
                "通过"
            } else {
                "未通过"
            },
            if self.source_coverage_complete {
                "完整"
            } else {
                "未完成"
            }
        )
    }
    pub(super) fn details(&self) -> String {
        let mut s = self.summary();
        if let Some(path) = self.report_path.as_ref() {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.report-path",&[("path",crate::path_display::visible_path(path))]));
        }
        if let Some(issue) = self.report_issue.as_ref() {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.report-unsaved",&[("error",format!("{issue}"))]));
        }
        for (id, reason) in self.pending.iter().take(2000) {
            s.push_str(&format!("\n{id}: {reason}"));
        }
        if self.pending.len() > 2000 {
            s.push_str("\n报告预览截断；待处理数见摘要。");
        }
        s
    }
}

#[derive(Clone)]
pub struct IndependentRecoveryView {
    binding: [u8; 32],
    pub authority: litshop_sync_native::IndependentRecoveryReport,
    pub text: FullTextRecovery,
    report_path: Option<PathBuf>,
    report_issue: Option<String>,
}
impl IndependentRecoveryView {
    fn authority_complete(&self) -> bool {
        let r = &self.authority;
        !r.cancelled
            && r.unprocessed.is_empty()
            && r.failures.is_empty()
            && r.discovery_errors.is_empty()
            && r.unpublished.is_empty()
            && r.organization_restored
            && r.index_warnings.is_empty()
            && r.index_verified
    }
    fn can_publish_catalog(&self)->bool{
        self.authority_complete()&&!self.text.cancelled&&!self.text.pending.contains_key("pdf-queue")
    }
    fn complete_discovered_index(&self) -> bool {
        self.authority_complete()
            && self.text.index_verified
            && self.text.source_coverage_complete
            && self.text.pending.is_empty()
            && !self.text.cancelled
    }
    fn summary(&self) -> String {
        let r = &self.authority;
        let mut summary=format!(
            "本次独立恢复：新增 {} · 已相同 {} · 文献失败 {} · 未提交 {} · 发现错误 {} · 组织定义 {} · 原生索引投影（含 HTML / EPUB / 纯文本 / 字幕） {} · 索引警告 {}。已发现范围原生及 PDF/OCR 索引验收 {}；不等同于旧全库原子快照。",
            r.restored.len(),
            r.unchanged.len(),
            r.failures.len(),
            r.unpublished.len(),
            r.discovery_errors.len(),
            if r.organization_restored {
                "已恢复"
            } else {
                "不完整"
            },
            if r.index_verified {
                "校验通过"
            } else {
                "未校验"
            },
            r.index_warnings.len(),
            if self.complete_discovered_index() {
                "通过"
            } else {
                "未完成"
            }
        );
        if r.cancelled {
            summary.push_str(" · ");
            summary.push_str(&crate::i18n::format_text("dynamic.recovery.receive-paused",&[("remaining",r.unprocessed.len().to_string())]));
        }
        summary
    }
    fn details(&self) -> String {
        let mut s = self.summary();
        if let Some(path) = self.report_path.as_ref() {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.report-path",&[("path",crate::path_display::visible_path(path))]));
        }
        if let Some(issue) = self.report_issue.as_ref() {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.report-unsaved",&[("error",format!("{issue}"))]));
        }

        s.push_str(&format!(
            "\n保留候选：{}",
            crate::path_display::visible_path(&self.authority.recovery_directory)
        ));
        if let Some(issue) = self.authority.organization_issue.as_ref() {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.organization-issue",&[("error",format!("{issue}"))]));
        }
        if let Some(evidence)=self.authority.historical_membership_evidence.as_ref() {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.membership-evidence",&[
                ("groups",evidence.groups.len().to_string()),
                ("items",evidence.verified_live_units.to_string()),
            ]));
            if !evidence.evidence_complete {
                s.push_str(crate::i18n::text("recovery.membership-evidence-incomplete"));
            }
        }
        for id in self.authority.unprocessed.iter().take(2000){
            s.push_str(&format!("\n{}: {id}",crate::i18n::text("recovery.not-started")));
        }
        if self.authority.unprocessed.len()>2000 {s.push_str(crate::i18n::text("recovery.unprocessed-report"));}
        for (id, issue) in self.authority.failures.iter().take(2000) {
            s.push_str(&format!("\n{id}: {issue}"));
        }
        for issue in self.authority.discovery_errors.iter().take(2000) {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.discovered-issue",&[("id",format!("{:?}",issue.unit_id)),("reason",format!("{}",issue.reason))]));
        }
        for issue in self.authority.index_warnings.iter().take(2000) {
            s.push_str(&crate::i18n::format_text("dynamic.recovery.index-warning",&[("warning",format!("{issue}"))]));
        }
        if self.authority.index_warnings.len() > 2000 {
            s.push_str("\n索引警告预览截断；详见完整本机报告。");
        }
        s.push_str("\n");
        s.push_str(&self.text.details());
        s
    }
}

/// Persist exact diagnostics locally without any WebDAV credentials or keys.
fn persist_local_report(lib: &Library, kind: &str, value: &serde_json::Value) -> Result<PathBuf> {
    use std::io::Write;
    let dir = lib.root().join("device").join("recovery-reports");
    std::fs::create_dir_all(&dir)?;
    let canonical = dir.canonicalize()?;
    let root = lib.root().canonicalize()?;
    anyhow::ensure!(
        canonical.starts_with(&root) && !canonical.starts_with(root.join("units")),
        "报告必须位于本机非文献设备目录"
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let path = canonical.join(format!("{kind}-{now}.json"));
    let mut temp = tempfile::NamedTempFile::new_in(&canonical)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), value)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(&path).context("发布独立恢复报告")?;
    Ok(path)
}
fn text_value(text: &FullTextRecovery) -> serde_json::Value {
    serde_json::json!({"indexed_pdf_attachments":text.indexed_pdf_attachments,
        "indexed_pages":text.indexed_pages,"pending":text.pending,"cancelled":text.cancelled,
        "index_verified":text.index_verified,"source_coverage_complete":text.source_coverage_complete,"scope":"native metadata, notes, annotations, HTML sections, UTF8 text, supplied caption cues, EPUB chapters and current verified PDF/OCR pages; no inferred media transcript"})
}
fn verify_projection_report(lib: &Library, report: &mut FullTextRecovery) {
    if let Err(e) = lib.verify_index() {
        report
            .pending
            .insert("index-verification".into(), format!("{e:#}"));
        return;
    }
    match lib.index_status() {
        Ok(status) => {
            if status.pending > 0 {
                report.pending.insert(
                    "native-pending-index".into(),
                    crate::i18n::format_text("dynamic.recovery.index-pending",&[("count",format!("{}",status.pending))]),
                );
            }
            for (i, warning) in lib.warnings().iter().enumerate() {
                report
                    .pending
                    .insert(format!("native-index-warning-{i}"), warning.clone());
            }
            report.index_verified = status.complete && lib.warnings().is_empty();
            report.source_coverage_complete = status.source_coverage_complete;
            if !status.source_coverage_complete {
                let detail = match lib.index_source_coverage_summary() {
                    Ok(s) => format!(
                        "{} 项预期正文覆盖未完成；{} 项损坏，{} 项仅元数据（不推断音视频转录）",
                        s.expected_incomplete, s.source_corrupt, s.metadata_only
                    ),
                    Err(e) => crate::i18n::format_text("dynamic.recovery.coverage-unavailable",&[("error",format!("{e:#}"))]),
                };
                report
                    .pending
                    .insert("native-source-coverage-incomplete".into(), detail);
            }
            if !report.index_verified && status.pending == 0 && lib.warnings().is_empty() {
                report.pending.insert(
                    "native-index-incomplete".into(),
                    "原生全文投影未完整".into(),
                );
            }
        }
        Err(e) => {
            report
                .pending
                .insert("index-status".into(), format!("{e:#}"));
        }
    }
}
fn all_pdf_index(
    lib: &mut Library,
    scope: Option<&[String]>,
    ocr_exe: Option<PathBuf>,
    languages: Vec<String>,
    control: &jobs::Control,
) -> FullTextRecovery {
    // Same durable exact-source scheduler as the CLI and per-reader actions.
    // Recovery never writes the old all-pages cache or silently overwrites a
    // typed cursor. A bounded run can be continued after restart.
    let mut report = FullTextRecovery::default();
    let ids = match scope {
        Some(ids) => ids.to_vec(),
        None => match lib.list_unit_ids() {
            Ok(ids) => ids,
            Err(e) => {
                report
                    .pending
                    .insert("native-enumeration".into(), format!("{e:#}"));
                return report;
            }
        },
    };
    let runtime = env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from);
    let (pdf, pdf_issue) = match litshop_pdf::PdfEngine::bind(runtime.as_deref()) {
        Ok(pdf) => (Some(pdf), None),
        Err(e) => (None, Some(crate::i18n::format_text("dynamic.recovery.pdfium-unavailable",&[("error",format!("{e:#}"))]))),
    };
    let (ocr, ocr_issue) = match ocr_exe {
        Some(path) => match litshop_pdf::ocr::OcrEngine::new(litshop_pdf::ocr::OcrConfig::new(path)) {
            Ok(engine) => (Some(engine), None),
            Err(e) => (None, Some(crate::i18n::format_text("dynamic.recovery.ocr-unavailable",&[("error",format!("{e:#}"))]))),
        },
        None => (None, None),
    };
    let opts = litshop_pdf::ocr::OcrOptions {
        languages,
        ..Default::default()
    };
    let cancel = litshop_pdf::ocr::OcrCancellation::default();
    let _watch = crate::pdf_index_ui::CancelWatch::start(control.clone(), cancel.clone());
    let result = litshop_index_native::pdf::recover(
        lib,
        &ids,
        pdf.as_ref(),
        ocr.as_ref().map(|e| (e, &opts)),
        32,
        if ocr.is_some() { 1 } else { 16 },
        Some(&cancel),
        |id, attachment, page, total| {
            control.check()?;
            control.report(format!(
                "PDF 恢复 {id}/{attachment} · 第 {page}/{total} 页（已提交收据保留）"
            ));
            Ok(())
        },
    );
    match result {
        Ok(r) => {
            report.indexed_pdf_attachments = r.indexed_pdf_attachments;
            report.indexed_pages = r.indexed_pages;
            report.pending.extend(r.pending);
            report.cancelled = r.cancelled;
            // A library without pending PDF sources does not need a reader
            // or OCR runtime merely to verify its non-PDF projection.
            if !report.pending.is_empty() {
                if let Some(issue) = pdf_issue {
                    report.pending.insert("pdf-runtime".into(), issue);
                }
                if let Some(issue) = ocr_issue {
                    report.pending.insert("ocr-runtime".into(), issue);
                }
            }
        }
        Err(e) => {
            if !control.cancelled() {
                report.pending.insert("pdf-task".into(), format!("{e:#}"));
            }
        }
    }
    report.cancelled |= control.cancelled();
    if report.cancelled {
        report.pending.insert(
            "paused".into(),
            "正文恢复已暂停；跨重启保留已提交页，可继续。".into(),
        );
    }
    verify_projection_report(lib, &mut report);
    report
}

pub(super) fn rebuild_fulltext_report(
    lib: &mut Library,
    ocr: Option<PathBuf>,
    languages: Vec<String>,
    control: &jobs::Control,
) -> FullTextRecovery {
    rebuild_fulltext_scope_report(lib, None, ocr, languages, control)
}
pub(super) fn rebuild_fulltext_scope_report(
    lib: &mut Library,
    scope: Option<&[String]>,
    ocr: Option<PathBuf>,
    languages: Vec<String>,
    control: &jobs::Control,
) -> FullTextRecovery {
    let mut report = all_pdf_index(lib, scope, ocr, languages, control);
    match persist_local_report(lib, "local-index", &text_value(&report)) {
        Ok(path) => report.report_path = Some(path),
        Err(e) => report.report_issue = Some(format!("{e:#}")),
    }
    report
}
impl Workbench {
    pub(super) fn recovery_ocr_config(&self, cx: &App) -> (Option<PathBuf>, Vec<String>) {
        let languages = self
            .ocr_languages
            .read(cx)
            .value()
            .split(|c: char| c == '+' || c == ',' || c.is_whitespace())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        (self.ocr_exe.clone(), languages)
    }
    pub fn rebuild_fulltext_from_local(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let (ocr, languages) = self.recovery_ocr_config(cx);
        self.start_job(
            "检查原生索引并继续有界 PDF/OCR 正文恢复",
            true,
            move |lib, control| {
                // Do not discard durable tasks when this is a continuation.
                // Explicit reset remains a separate reviewed operation.
                lib.refresh_projection(false)?;
                let report = rebuild_fulltext_report(lib, ocr, languages, &control);
                Ok(jobs::Outcome {
                    message: report.summary(),
                    service_output: Some(report.details()),
                    fulltext_recovery: Some(report),
                    pdf_index_queue: Some(lib.pending_pdf_indexes()?),
                    index_changed: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn discover_independent(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        self.services.independent_discovery = None;
        self.services.independent_recovery = None;
        self.start_job("独立发现并逐单元认证（不依赖库目录）",false,move|_,_|{
            let discovery=cfg.client()?.list_remote_units(&cfg.key)?;
            let msg=crate::i18n::format_text("dynamic.recovery.discovery",&[("verified",format!("{}",discovery.units.len())),("unpublished",format!("{}",discovery.unpublished.len())),("issues",format!("{}",discovery.errors.len())),("organization",format!("{}",crate::i18n::text(if discovery.organization_control.is_some(){"dynamic-label.verified"}else{"dynamic-label.missing"})))]);
            let mut details=msg.clone();
            for issue in discovery.errors.iter().take(2000){details.push_str(&format!("\n{:?}: {}",issue.unit_id,issue.reason));}
            for id in discovery.unpublished.iter().take(2000){details.push_str(&crate::i18n::format_text("dynamic.recovery.unpublished",&[("id",format!("{id}"))]));}
            Ok(jobs::Outcome{message:msg,service_output:Some(details),independent_discovery:Some(IndependentDiscoveryView{binding:cfg.binding(),discovery}),skip_refresh:true,..Default::default()})
        },cx)
    }
    fn recover_independent_reviewed(
        &mut self,
        allow_partial: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(self.guard_switch(cx), "先处理当前草稿");
        let cfg = self.services.config(Some("catalog"), cx)?;
        let view = self
            .services
            .independent_discovery
            .clone()
            .context("先独立发现并审阅认证文献")?;
        anyhow::ensure!(
            cfg.binding() == view.binding,
            "远端配置或密钥改变；请重新独立发现"
        );
        let incomplete =
            !view.discovery.errors.is_empty() || !view.discovery.unpublished.is_empty();
        anyhow::ensure!(
            !incomplete || allow_partial,
            "发现不完整；仅通过明确的部分恢复按钮执行"
        );
        let (ocr, languages) = self.recovery_ocr_config(cx);
        // A fresh attempt supersedes the old completion display. Failed or
        // paused attempts cannot inherit an earlier catalog-publish approval.
        self.services.independent_recovery=None;
        self.services.fulltext_recovery=None;
        self.start_job(crate::i18n::text("recovery.receive-job"),true,move|lib,control|{
            use litshop_sync_native::IndependentRecoveryProgress as Stage;
            control.report(crate::i18n::text("recovery.receive-boundary"));
            let client=cfg.client()?;
            let authority=litshop_sync_native::recover_independent_units_with_progress(&client,lib,&cfg.key,&view.discovery,allow_partial,|stage|{
                let message=match stage{
                    Stage::Organization{..}=>crate::i18n::text("recovery.receive-organization").to_owned(),
                    Stage::Unit{id,completed,total}=>crate::i18n::format_text("dynamic.recovery.receive-unit",&[
                        ("completed",completed.to_string()),("total",total.to_string()),("id",id)]),
                    Stage::Reconcile{completed,total}=>crate::i18n::format_text("dynamic.recovery.reconcile-units",&[
                        ("completed",completed.to_string()),("total",total.to_string())]),
                    Stage::Finished{completed,total}=>crate::i18n::format_text("dynamic.recovery.finished-units",&[
                        ("completed",completed.to_string()),("total",total.to_string())]),
                };
                control.report(message);
                !control.cancelled()
            }).context("独立恢复或派生索引校验异常；既有和已成功恢复文献不删除，请检查保留候选和重建索引")?;
            let recovered_ids=authority.restored.iter().chain(authority.unchanged.iter()).cloned().collect::<Vec<_>>();
            let mut text=if authority.cancelled||control.cancelled(){
                // Do not bind optional PDF/OCR engines or launch extraction
                // after the owner stopped receive. The structural index
                // outcome already belongs to the actual authority report.
                FullTextRecovery{cancelled:true,index_verified:authority.index_verified,
                    pending:BTreeMap::from([("paused".into(),crate::i18n::text("recovery.receive-text-paused").into())]),
                    ..Default::default()}
            }else{all_pdf_index(lib,Some(&recovered_ids),ocr,languages,&control)};
            // A queue read is secondary derived state. If it fails after
            // native recovery, retain and deliver the exact completed report
            // rather than discarding it by returning an error from Outcome.
            let pdf_queue=match lib.pending_pdf_indexes(){
                Ok(queue)=>Some(queue),
                Err(error)=>{
                    text.index_verified=false;
                    text.pending.insert("pdf-queue".into(),crate::i18n::format_text("dynamic.recovery.pdf-queue-unavailable",&[("error",format!("{error:#}"))]));
                    None
                }
            };
            let mut report=IndependentRecoveryView{binding:cfg.binding(),authority,text:text.clone(),report_path:None,report_issue:None};
            let value=serde_json::json!({"recovery":report.authority,"text":text_value(&report.text),"complete_discovered_native_pdf_index":report.complete_discovered_index(),"atomic_library_snapshot":false});
            match persist_local_report(lib,"independent-recovery",&value){
                Ok(p)=>report.report_path=Some(p),Err(e)=>report.report_issue=Some(format!("{e:#}")),
            }
            Ok(jobs::Outcome{message:report.summary(),service_output:Some(report.details()),independent_recovery:Some(report),fulltext_recovery:Some(text),pdf_index_queue:pdf_queue,index_changed:true,clear_sync_preview:true,..Default::default()})
        },cx)
    }
    fn publish_recovered_catalog(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(Some("catalog"), cx)?;
        let view = self
            .services
            .independent_discovery
            .clone()
            .context("先独立发现")?;
        let report = self
            .services
            .independent_recovery
            .clone()
            .context("先执行独立恢复")?;
        anyhow::ensure!(
            view.binding == cfg.binding()
                && report.binding == cfg.binding()
                && report.can_publish_catalog(),
            "恢复未完成或配置改变，不允许发布新目录"
        );
        self.start_job(
            "重新认证全部独立头并创建新目录（非旧原子历史）",
            false,
            move |lib, control| {
                let client = cfg.client()?;
                anyhow::ensure!(
                    client.read_library_catalog(&cfg.key)?.is_none(),
                    "已经存在认证目录；禁止替换，使用正常全库协调器"
                );
                let fresh = client.list_remote_units(&cfg.key)?;
                anyhow::ensure!(
                    fresh == view.discovery
                        && fresh.errors.is_empty()
                        && fresh.unpublished.is_empty(),
                    "独立发现结果已变化或不完整；重新审阅"
                );
                let organization_control = fresh
                    .organization_control
                    .as_ref()
                    .context("缺少独立组织控制；不能恢复完整目录")?;
                let org = lib.organization_snapshot()?;
                let tmp = tempfile::tempdir_in(lib.root())?;
                let dest = tmp.path().join("control");
                let fetched = client.download_unit_revision(
                    &organization_control.unit_id,
                    &organization_control.plan_id,
                    &dest,
                    &cfg.key,
                )?;
                anyhow::ensure!(
                    &fetched == organization_control
                        && litshop_core::inspect_organization_control(
                            &dest.join("organization.control")
                        )?
                        .current
                            == org,
                    "组织控制与本地恢复定义不匹配"
                );
                let ids = lib.list_unit_ids()?;
                for (i, id) in ids.iter().enumerate() {
                    control.report(crate::i18n::format_text("dynamic.recovery.prepublish-progress",&[("current",format!("{}",i + 1)),("total",format!("{}",ids.len()))]));
                    lib.verify_unit(id)?;
                }
                let adapter = litshop_sync_native::NativeSyncLibrary::new(lib)?;
                let locals = adapter
                    .list_units()?
                    .into_iter()
                    .map(|u| (u.unit_id.clone(), u))
                    .collect::<BTreeMap<_, _>>();
                anyhow::ensure!(
                    locals.len() == fresh.units.len(),
                    "本地集合与认证独立头不完全相同；不会排除本地独有文献"
                );
                let mut tombstones = Vec::new();
                for manifest in &fresh.units {
                    let local = locals.get(&manifest.unit_id).context("缺少已恢复文献")?;
                    anyhow::ensure!(
                        litshop_sync::inventory_tree_sha256(&local.inventory)? == manifest.tree_sha256
                            && adapter.unit_transport_descriptor(&manifest.unit_id)?
                                == manifest.transport,
                        "本地树或传输布局不同；重新审阅"
                    );
                    if local.tombstone {
                        tombstones.push(local.unit_id.clone());
                    }
                }
                let metadata = litshop_sync_native::encode_organization(&org)?;
                let catalog = client.publish_library_catalog_with_control(
                    &cfg.key,
                    None,
                    &fresh.units,
                    &tombstones,
                    &metadata,
                    organization_control,
                )?;
                Ok(jobs::Outcome {
                    message: format!(
                        "已发布新认证目录 {}；旧原子目录历史不可由单元重建。",
                        catalog.catalog_id
                    ),
                    service_output: Some(format!(
                        "新的目录 {} · {} 个文献单元（含删除标记） · 旧原子历史未恢复",
                        catalog.catalog_id,
                        catalog.entries.len()
                    )),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub fn preview_direct_gate_repair(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        let id = cfg.unit_id.clone();
        crate::native_sync_ui::native_id(&id)?;
        self.services.gate_repair_review = None;
        self.start_job("只读验证异常直连存储门控修复证明（不会写入）", false, move |_, _| {
            let plan = cfg.client()?.plan_direct_gate_repair(&id, &cfg.key)?;
            let details = crate::i18n::format_text("dynamic.recovery.read-only-proof",&[("proof",format!("{}",serde_json::to_string_pretty(&plan)?))]);
            Ok(jobs::Outcome { message: crate::i18n::format_text("dynamic.recovery.proof-summary",&[("revisions",format!("{}",plan.verified_revisions)),("objects",format!("{}",plan.verified_objects))]), service_output: Some(details), gate_repair_review:Some(GateRepairReview{binding:cfg.binding(),plan,old_clients_isolated:false}), skip_refresh: true, ..Default::default() })
        }, cx)
    }
    fn execute_reviewed_gate_repair(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let review = self
            .services
            .gate_repair_review
            .clone()
            .context("先审阅门控修复证明")?;
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        anyhow::ensure!(
            cfg.binding() == review.binding && cfg.unit_id == review.plan.unit_id,
            "远端配置或文献身份已变化；必须重新生成证明"
        );
        anyhow::ensure!(
            review.old_clients_isolated,
            "须先明确确认旧客户端已独立隔离"
        );
        // Consume attestation, retain exact plan for explicit retry after lost ACK.
        // Core re-proves exact roots and recognizes already-completed CAS.
        if let Some(r) = self.services.gate_repair_review.as_mut() {
            r.old_clients_isolated = false;
        }
        self.start_job(
            "重新获取排他锁并验证已审阅门控证明；仅条件提交 DIRHEAD",
            false,
            move |_, _| {
                let r = cfg
                    .client()?
                    .execute_direct_gate_repair(&review.plan, &cfg.key, true)?;
                anyhow::ensure!(
                    r.deleted_objects == 0,
                    "门控修复报告出现异常删除数，请人工审查"
                );
                Ok(jobs::Outcome {
                    message: format!(
                        "已验证门控格式 {}；删除对象 0；{}",
                        r.directory_format_version,
                        if r.already_completed {
                            "已完成状态"
                        } else {
                            "条件提交完成"
                        }
                    ),
                    service_output: Some(serde_json::to_string_pretty(&r)?),
                    clear_sync_preview: true,
                    clear_gate_repair_review: true,
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    pub(super) fn render_gate_repair_review(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.services.gate_repair_review.as_ref()?;
        let p = &review.plan;
        let fresh = self
            .services
            .config(self.selected.as_deref(), cx)
            .is_ok_and(|cfg| cfg.binding() == review.binding && cfg.unit_id == p.unit_id);
        Some(card().child(heading(crate::i18n::text("ui.sync-recovery-ui.abnormal-gate-repair-exact-proof-review")))
            .child(muted(crate::i18n::text("ui.sync-recovery-ui.only-authenticated-gate3-root3-abnormal-gates-qualify-before-commit-reac")))
            .child(muted(crate::i18n::format_text("dynamic.recovery.generation",&[("id",format!("{}",p.unit_id)),("plan",format!("{}",p.directory_plan_id)),("generation",format!("{}",p.storage_generation)),("parent",format!("{}",p.parent_storage_generation))])))
            .child(muted(crate::i18n::format_text("dynamic.recovery.digests",&[("catalog",format!("{}",p.directory_manifest_sha256)),("storage",format!("{}",p.storage_map_sha256)),("parent",format!("{}",p.parent_storage_sha256)),("history",format!("{}",p.history_inventory_sha256))])))
            .child(muted(crate::i18n::format_text("dynamic.recovery.verified-counts",&[("revisions",format!("{}",p.verified_revisions)),("objects",format!("{}",p.verified_objects)),("bytes",format!("{}",p.verified_ciphertext_bytes)),("direct",format!("{}",p.verified_direct_sources)),("mapped",format!("{}",p.mapped_direct_sources)),("present",format!("{}",p.verified_legacy_originals)),("absent",format!("{}",p.absent_legacy_originals)),("pages",format!("{}",p.map_pages))])))
            .children((!fresh).then(||muted(crate::i18n::text("ui.sync-recovery-ui.configuration-or-literature-changed-the-old-proof-cannot-commit-preview-"))))
            .child(button("gate-review-cancel",crate::i18n::action("gate-review-cancel")).on_click(cx.listener(|this,_,_,cx|{this.services.gate_repair_review=None;cx.notify();})))
            .children((fresh&&self.job.is_none()).then(||button("gate-old-client-attestation",if review.old_clients_isolated{crate::i18n::action("gate-old-client-attestation-isolate")}else{crate::i18n::action("gate-old-client-attestation")}).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.services.gate_repair_review.as_mut(){r.old_clients_isolated=!r.old_clients_isolated;}cx.notify();}))))
            .children((fresh&&review.old_clients_isolated&&self.job.is_none()).then(||button("gate-confirm-repair",crate::i18n::action("gate-confirm-repair")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.execute_reviewed_gate_repair(cx){this.report(Err(e),"");}cx.notify();}))))
        )
    }
    pub fn inspect_compaction_status(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let cfg = self.services.config(self.selected.as_deref(), cx)?;
        let id = cfg.unit_id.clone();
        crate::native_sync_ui::native_id(&id)?;
        self.start_job(
            "只读校验远端小对象存储映射（不删除或重写）",
            false,
            move |_, _| {
                let r = cfg.client()?.inspect_unit_compaction(&id, &cfg.key)?;
                let message = format!(
                    "远端映射 {} · {} 容器 · {} 对象 · 原始对象 {}；此操作无远端写入。",
                    if r.map_and_containers_healthy {
                        "健康"
                    } else {
                        "存在异常"
                    },
                    r.containers,
                    r.mapped_objects,
                    if r.originals_intact {
                        "保留且完好"
                    } else {
                        "缺失或异常"
                    }
                );
                Ok(jobs::Outcome {
                    message,
                    service_output: Some(serde_json::to_string_pretty(&r)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }

    pub fn render_independent_recovery(&self, cx: &mut Context<Self>) -> Div {
        let view = self.services.independent_discovery.as_ref();
        let recovery = self.services.independent_recovery.as_ref();
        crate::services_ui::pref_group(crate::i18n::text("text.independent-literature-recovery"))

            .child(div().flex().child(crate::services_ui::pref_button("independent-discover",crate::i18n::action("independent-discover")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.discover_independent(cx){this.report(Err(e),"");}cx.notify();}))))
            .children(view.map(|v|{
                let d=&v.discovery;let n=d.units.len();let incomplete=!d.errors.is_empty()||!d.unpublished.is_empty();
                div().flex().flex_col().gap_1()
                    .child(muted(crate::i18n::format_text("dynamic.recovery.discovery-summary",&[("verified",format!("{n}")),("unpublished",format!("{}",d.unpublished.len())),("issues",format!("{}",d.errors.len())),("organization",format!("{}",crate::i18n::text(if d.organization_control.is_some(){"dynamic-label.present"}else{"dynamic-label.organization-missing"})))])))
                    .child(uniform_list("independent-recovery-units",n,cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,_|{
                        range.filter_map(|i|this.services.independent_discovery.as_ref()?.discovery.units.get(i))
                            .map(|m|div().h(px(46.)).flex().flex_col().child(muted(format!("{} · {}",m.unit_id,if m.transport.as_ref().is_some_and(|d|d.tombstone){"删除标记历史"}else{"已认证文献"}))).child(muted(crate::i18n::format_text("dynamic.recovery.plan-files",&[("plan",format!("{}",m.plan_id)),("files",format!("{}",m.files.len()))])))).collect::<Vec<_>>()
                    })).h(px(150.)))
                    .children((!d.errors.is_empty()).then(||div().id("independent-errors").max_h(px(90.)).overflow_y_scroll().flex().flex_col().children(d.errors.iter().take(100).map(|e|muted(format!("{:?}：{}",e.unit_id,e.reason))))))
                    .child(muted(if incomplete{"仅可恢复已认证部分。"}else{"已认证，等待恢复。"}))
                    .child(crate::services_ui::pref_button("independent-recover",if incomplete{crate::i18n::action("independent-recover-restore")}else if recovery.is_some_and(|r|r.authority.cancelled&&r.binding==v.binding){crate::i18n::action("recovery.receive-resume")}else{crate::i18n::action("independent-recover")}).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.recover_independent_reviewed(incomplete,cx){this.report(Err(e),"");}cx.notify();})))
            }))
            .children(recovery.map(|r|{
                div().flex().flex_col().gap_1().child(muted(r.summary())).child(muted(r.text.summary()))
                    .children(r.authority.index_warnings.iter().take(3).map(|issue|muted(crate::i18n::format_text("dynamic.recovery.index-incomplete",&[("warning",format!("{}",issue))]))))
                    .children(r.report_path.as_ref().map(|path|{
                        let path=path.clone();crate::services_ui::pref_button("open-independent-report",crate::i18n::action("open-independent-report")).on_click(cx.listener(move|_,_,_,cx|cx.open_with_system(&path)))
                    }))
                    .children(r.report_issue.as_ref().map(|e|muted(crate::i18n::format_text("dynamic.recovery.report-failed",&[("error",format!("{e}"))]))))
                    .children(r.can_publish_catalog().then(||div().child(muted(crate::i18n::text("ui.sync-recovery-ui.if-the-old-catalog-is-missing-a-new-one-can-be-created")))
                        .child(crate::services_ui::pref_button("independent-create-new-catalog",crate::i18n::action("independent-create-new-catalog")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.publish_recovered_catalog(cx){this.report(Err(e),"");}cx.notify();})))))
            }))
            .child(crate::services_ui::pref_group(crate::i18n::text("text.local-index"))

                .child(div().flex().child(crate::services_ui::pref_button("rebuild-native-fulltext",crate::i18n::action("rebuild-native-fulltext")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.rebuild_fulltext_from_local(cx){this.report(Err(e),"");}cx.notify();}))))
                .children(self.services.fulltext_recovery.as_ref().map(|r|div().child(muted(crate::i18n::format_text("dynamic.recovery.last-rebuild",&[("summary",format!("{}",r.summary()))])))
                    .children(r.report_path.as_ref().map(|path|{let path=path.clone();crate::services_ui::pref_button("open-fulltext-report",crate::i18n::action("open-fulltext-report")).on_click(cx.listener(move|_,_,_,cx|cx.open_with_system(&path)))}))
                    .children(r.report_issue.as_ref().map(|e|muted(crate::i18n::format_text("dynamic.recovery.report-failed",&[("error",format!("{e}"))])))))))
    }
}
