//! Compact owned sync operation. UI receives the coordinator's real phase /
//! unit counts and committed outcome; the sole Workbench writer and existing
//! preview/config/conflict authorization remain the only mutation path.
use super::*;
use crate::{i18n, operation_dialog::OperationKind};
use litshop_sync::{LibrarySyncOutcome, SyncPhase, SyncProgress};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SyncRun {
    Preview,
    Execute,
    Review,
    Release,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    Preview,
    Execute,
    Cancelled,
    PreviewCancelled,
    Worker,
    Review,
}
#[derive(Default)]
pub(crate) struct SyncDialogState {
    run: Option<SyncRun>,
    active: Option<Arc<AtomicBool>>,
    progress: Option<Arc<Mutex<Option<SyncProgress>>>>,
    result: Option<LibrarySyncOutcome>,
    status_unavailable: bool,
    failure: Option<Failure>,
    error_detail: Option<String>,
    details_open: bool,
    pub(super) preview_details_open: bool,
}
impl SyncDialogState {
    fn owns(&self, control: &jobs::Control) -> bool {
        self.active
            .as_ref()
            .is_some_and(|flag| Arc::ptr_eq(flag, &control.flag()))
    }
    fn progress(&self) -> Option<SyncProgress> {
        self.progress.as_ref()?.lock().ok()?.clone()
    }
}
fn phase_key(phase: SyncPhase) -> &'static str {
    match phase {
        SyncPhase::StagingPulls => "sync.dialog.stage-pulls",
        SyncPhase::UploadingUnits => "sync.dialog.upload-units",
        SyncPhase::PublishingCatalog => "sync.dialog.publish-catalog",
        SyncPhase::ApplyingPulls => "sync.dialog.apply-pulls",
        SyncPhase::Complete => "sync.dialog.commit-baseline",
    }
}
fn phase_counts(p: &SyncProgress) -> Option<(usize, usize)> {
    // Preparing/validating unit candidates and installing pulled units are
    // separate measured phases, not an invented overall completion rate.
    (matches!(
        p.phase,
        SyncPhase::StagingPulls | SyncPhase::UploadingUnits | SyncPhase::ApplyingPulls
    ) && p.total_units > 0
        && p.completed_units <= p.total_units)
        .then_some((p.completed_units, p.total_units))
}
pub(super) fn progress_message(p: &SyncProgress) -> String {
    let mut message = i18n::text(phase_key(p.phase)).to_owned();
    if let Some((done, total)) = phase_counts(p) {
        message.push_str(&format!(" · {done}/{total}"));
    }
    if let Some(chunk) = crate::services_ui::adaptive_chunk_summary(&p.chunk_adaptation) {
        message.push_str(" · ");
        message.push_str(&chunk);
    }
    message
}
pub(super) fn result_message(result: &LibrarySyncOutcome) -> String {
    let mut message = i18n::format_text(
        "sync.dialog.result",
        &[
            ("pushed", result.pushed.len().to_string()),
            ("pulled", result.pulled.len().to_string()),
        ],
    );
    if let Some(chunk) = crate::services_ui::adaptive_chunk_summary(&result.chunk_adaptation) {
        message.push_str(" · ");
        message.push_str(&chunk);
    }
    message
}
impl Workbench {
    pub(super) fn sync_modal_busy(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|j| self.services.sync_dialog.owns(&j.control))
    }
    pub(super) fn request_sync_dialog(&mut self, cx: &mut Context<Self>) {
        self.services.sync_review_open = true;
        if self.desktop.operation != Some(OperationKind::SyncReview) {
            self.queue_operation_review(OperationKind::SyncReview);
            self.yield_operation_for_native_review(cx);
        }
        cx.notify();
    }
    /// All mutable approvals and the exact preview binding are volatile. A
    /// close or failed executable attempt never resurrects them from history.
    /// The Core's durable transaction and retained candidate files are untouched.
    pub(super) fn discard_sync_preview_authority(&mut self) {
        self.services.sync_preview = None;
        self.services.sync_dialog.preview_details_open = false;
        self.services.sync_binding = None;
        self.services.pending_abandon = None;
        self.services.merged_approvals.clear();
        self.services.metadata_choice = None;
        self.services.organization_review = None;
        self.services.organization_approval = None;
        self.services.organization_review_offset = 0;
    }
    pub(super) fn discard_sync_modal_review(&mut self) {
        self.discard_sync_preview_authority();
        self.services.last_local_merge = None;
        self.conflict = None;
        self.services.sync_dialog = Default::default();
        self.services.sync_review_open = false;
    }
    pub(super) fn begin_sync_modal_job(
        &mut self,
        run: SyncRun,
        progress: Option<Arc<Mutex<Option<SyncProgress>>>>,
    ) {
        // Called only after start_job succeeded. Bind to exact job identity,
        // not a generic running flag; delayed cancel/results cannot affect a
        // different job and the main writer remains sole owner.
        self.services.sync_dialog = SyncDialogState {
            run: Some(run),
            active: self.job.as_ref().map(|job| job.control.flag()),
            progress,
            ..Default::default()
        };
    }
    pub(super) fn finish_sync_modal_job(
        &mut self,
        control: &jobs::Control,
        result: &Result<jobs::Outcome>,
    ) {
        if !self.services.sync_dialog.owns(control) {
            return;
        }
        let state = &mut self.services.sync_dialog;
        let run = state.run.take();
        state.active = None;
        state.progress = None;
        match result {
            Ok(outcome) => {
                if let Some(committed) = outcome.sync_result.as_ref() {
                    state.result = Some(committed.clone());
                    state.status_unavailable = outcome.sync_status_unavailable;
                    if outcome.sync_status_unavailable {
                        self.services.sync_status = None;
                    }
                }
            }
            Err(error) => {
                let detail = format!("{error:#}");
                // Coordinator's existing safe-boundary cancellation reason,
                // not simply a clicked flag (which may lose to a real commit).
                let kind = if run == Some(SyncRun::Preview) && jobs::is_cancelled_error(error) {
                    Failure::PreviewCancelled
                } else if detail.contains(
                    "sync cancelled at safe boundary; device transaction retained for resume",
                ) {
                    Failure::Cancelled
                } else if run == Some(SyncRun::Preview) {
                    Failure::Preview
                } else if run == Some(SyncRun::Review) {
                    Failure::Review
                } else {
                    Failure::Execute
                };
                state.failure = Some(kind);
                state.error_detail = Some(detail);
                if run != Some(SyncRun::Review) {
                    self.discard_sync_preview_authority();
                }
            }
        }
    }
    pub(super) fn sync_modal_worker_disconnected(&mut self, control: &jobs::Control) {
        if !self.services.sync_dialog.owns(control) {
            return;
        }
        let state = &mut self.services.sync_dialog;
        state.active = None;
        state.run = None;
        state.progress = None;
        state.failure = Some(Failure::Worker);
        self.discard_sync_preview_authority();
    }
    fn sync_diagnostic_detail(&self, detail: &str, cx: &mut Context<Self>) -> Div {
        use crate::services_ui::pref_button;
        let open = self.services.sync_dialog.details_open;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div().flex().child(
                    pref_button(
                        "sync-diagnostic-details",
                        i18n::action(if open {
                            "sync.dialog.hide"
                        } else {
                            "sync.dialog.details"
                        }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.services.sync_dialog.details_open =
                            !this.services.sync_dialog.details_open;
                        cx.notify();
                    })),
                ),
            )
            .children(open.then(|| {
                div()
                    .id("sync-diagnostic-raw")
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .text_sm()
                    .child(crate::display_untrusted(detail, 2048))
            }))
    }
    pub(super) fn render_sync_dialog(&self, cx: &mut Context<Self>) -> Div {
        use crate::services_ui::pref_button;
        let state = &self.services.sync_dialog;
        let busy = self.job.is_some();
        let own_busy = self.sync_modal_busy();
        let mut body = div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_4();
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(heading(i18n::text("sync.dialog.title")))
                .children((!own_busy).then(|| {
                    pref_button("sync-dialog-close", i18n::action("sync.dialog.close")).on_click(
                        cx.listener(|this, _, _, cx| {
                            if !this.sync_modal_busy() {
                                this.services.sync_review_open = false;
                            }
                            cx.notify();
                        }),
                    )
                })),
        );
        // Everything below is bounded and scrollable in this dedicated modal.
        let mut content = div()
            .id("sync-dialog-content")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3();
        if busy {
            let job = self.job.as_ref().unwrap();
            let owns = state.owns(&job.control);
            if let Some(p) = state.progress().filter(|_| owns) {
                content = content.child(
                    card()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(i18n::text(phase_key(p.phase))),
                        )
                        .children(phase_counts(&p).map(|(done, total)| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(muted(i18n::format_text(
                                    "sync.dialog.counts",
                                    &[("done", done.to_string()), ("total", total.to_string())],
                                )))
                                .child(
                                    div()
                                        .h(px(8.))
                                        .rounded_md()
                                        .bg(rgb(BORDER))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .rounded_md()
                                                .w(gpui::relative(done as f32 / total as f32))
                                                .bg(rgb(0x3176c9)),
                                        ),
                                )
                        }))
                        .children(
                            crate::services_ui::adaptive_chunk_summary(&p.chunk_adaptation)
                                .map(muted),
                        ),
                );
            } else {
                let key = if owns && state.run == Some(SyncRun::Preview) {
                    "sync.dialog.previewing"
                } else if owns && state.run == Some(SyncRun::Execute) {
                    "sync.dialog.syncing"
                } else if owns && state.run == Some(SyncRun::Review) {
                    "sync.dialog.reviewing"
                } else if owns && state.run == Some(SyncRun::Release) {
                    "sync.dialog.releasing"
                } else {
                    "sync.dialog.waiting"
                };
                content = content.child(card().child(muted(i18n::text(key))));
            }
            if owns && job.cancellable {
                if job.control.cancelled() {
                    content =
                        content.child(muted(i18n::text(if state.run == Some(SyncRun::Preview) {
                            "sync.dialog.preview-stopping"
                        } else {
                            "sync.dialog.stopping"
                        })));
                } else {
                    let flag = job.control.flag();
                    content = content.child(div().flex().justify_end().child(
                        pref_button("sync-dialog-cancel", i18n::action("cancel-job")).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Some(job) = this.job.as_ref() {
                                    if job.cancellable
                                        && this.services.sync_dialog.owns(&job.control)
                                        && Arc::ptr_eq(&flag, &job.control.flag())
                                    {
                                        job.control.cancel();
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                    ));
                }
            }
        } else if let Some(conflict) = self.render_conflict(cx) {
            if state.failure == Some(Failure::Review) || self.error {
                content = content.child(
                    card()
                        .child(heading(i18n::text("sync.dialog.review-failed")))
                        .children(
                            state
                                .error_detail
                                .as_deref()
                                .or_else(|| {
                                    (!self.status.is_empty()).then_some(self.status.as_str())
                                })
                                .map(|detail| self.sync_diagnostic_detail(detail, cx)),
                        ),
                );
            }
            content = content.child(conflict);
        } else if let Some(result) = state.result.as_ref() {
            content = content.child(
                card()
                    .child(heading(i18n::text("sync.dialog.done")))
                    .child(muted(result_message(result)))
                    .child(muted(i18n::text(if result.baseline_updated {
                        "sync.dialog.baseline-updated"
                    } else {
                        "sync.dialog.baseline-not-updated"
                    })))
                    .children(
                        state
                            .status_unavailable
                            .then(|| muted(i18n::text("sync.dialog.status-unavailable"))),
                    )
                    .children(
                        self.error
                            .then(|| muted(i18n::text("sync.dialog.local-refresh-warning"))),
                    ),
            );
            content = content.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        pref_button(
                            "sync-dialog-result-details",
                            i18n::action(if state.details_open {
                                "sync.dialog.hide"
                            } else {
                                "sync.dialog.details"
                            }),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.services.sync_dialog.details_open =
                                !this.services.sync_dialog.details_open;
                            cx.notify();
                        })),
                    )
                    .child(
                        pref_button(
                            "sync-dialog-new-preview",
                            i18n::action("coordinator-preview"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Err(e) = this.coordinated_preview(cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        })),
                    ),
            );
            if state.details_open {
                let json = serde_json::to_string_pretty(result).unwrap_or_default();
                let copy = json.clone();
                content = content.child(
                    card()
                        .child(
                            div()
                                .id("sync-dialog-receipt")
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .text_sm()
                                .child(json),
                        )
                        .child(
                            div().flex().justify_end().child(
                                pref_button(
                                    "sync-dialog-copy",
                                    i18n::action("copy-service-output"),
                                )
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            copy.clone(),
                                        ))
                                    },
                                )),
                            ),
                        ),
                );
            }
        } else {
            if let Some(failure) = state.failure {
                let key = match failure {
                    Failure::Preview => "sync.dialog.preview-failed",
                    Failure::Execute => "sync.dialog.incomplete",
                    Failure::Cancelled => "sync.dialog.paused",
                    Failure::PreviewCancelled => "sync.dialog.preview-cancelled",
                    Failure::Worker => "sync.dialog.interrupted",
                    Failure::Review => "sync.dialog.review-failed",
                };
                content = content.child(card().child(heading(i18n::text(key))).children(
                    state.error_detail.as_ref().map(|detail| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div().flex().child(
                                    pref_button(
                                        "sync-dialog-error-details",
                                        i18n::action(if state.details_open {
                                            "sync.dialog.hide"
                                        } else {
                                            "sync.dialog.details"
                                        }),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.services.sync_dialog.details_open =
                                                !this.services.sync_dialog.details_open;
                                            cx.notify();
                                        },
                                    )),
                                ),
                            )
                            .children(state.details_open.then(|| {
                                div()
                                    .id("sync-dialog-error")
                                    .max_h(px(120.))
                                    .overflow_y_scroll()
                                    .text_sm()
                                    .child(crate::display_untrusted(detail, 2048))
                            }))
                    }),
                ));
            } else if self.error && !self.status.is_empty() {
                content = content.child(
                    card()
                        .child(heading(i18n::text("sync.dialog.request-denied")))
                        .child(self.sync_diagnostic_detail(&self.status, cx)),
                );
            } else if self.services.sync_preview.is_none()
                && self.services.last_local_merge.is_none()
                && !self.status.is_empty()
            {
                content = content.child(muted(self.status.clone()));
            }
            if let Some(msg) = self.services.last_local_merge.as_ref() {
                content = content.child(
                    card()
                        .child(heading(i18n::text(
                            "ui.services-ui.local-merge-committed-not-uploaded",
                        )))
                        .child(muted(msg.clone()))
                        .child(muted(i18n::text("ui.services-ui.preview-required"))),
                );
            }
            content = content.child(self.render_coordinated_sync(cx));
        }
        body.child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(phase: SyncPhase, done: usize, total: usize) -> SyncProgress {
        SyncProgress {
            transaction_id: "fixture".into(),
            phase,
            unit_id: None,
            completed_units: done,
            total_units: total,
            message: "unlocalized provider detail".into(),
            chunk_adaptation: Default::default(),
        }
    }
    #[test]
    fn sync_dialog_counts_only_real_unit_boundaries() {
        assert_eq!(
            phase_counts(&fixture(SyncPhase::UploadingUnits, 1, 2)),
            Some((1, 2))
        );
        assert_eq!(
            phase_counts(&fixture(SyncPhase::ApplyingPulls, 0, 1)),
            Some((0, 1))
        );
        assert_eq!(
            phase_counts(&fixture(SyncPhase::PublishingCatalog, 2, 2)),
            None
        );
        assert_eq!(phase_counts(&fixture(SyncPhase::Complete, 2, 2)), None);
        assert_eq!(phase_counts(&fixture(SyncPhase::StagingPulls, 0, 0)), None);
        assert_eq!(
            phase_counts(&fixture(SyncPhase::UploadingUnits, 3, 2)),
            None
        );
        assert!(!progress_message(&fixture(SyncPhase::UploadingUnits, 1, 2))
            .contains("unlocalized provider detail"));
    }
}
