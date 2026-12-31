//! Native owner-bound operation windows backed by the existing Workbench.
//! No secondary library writer, cloned review plan, or mutation on open/close.
use super::*;
use crate::{
    desktop_ui::ServiceTab,
    owned_dialog::{self, DialogOwner, DialogSpec},
};
use gpui::AnyElement;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OperationKind {
    New,
    Search,
    Batch,
    Organization,
    Profiles,
    Services,
    SyncReview,
    Advanced,
}
impl OperationKind {
    fn title(self) -> &'static str {
        crate::i18n::text(match self {
            Self::New => "text.new-literature-item",
            Self::Search => "text.advanced-search",
            Self::Batch => "text.batch-edit",
            Self::Organization => "text.new-manage-collections",
            Self::Profiles => "text.library-configuration",
            Self::Services => "text.settings",
            Self::SyncReview => "sync.dialog.title",
            Self::Advanced => "text.advanced-operations",
        })
    }
    fn dimensions(self) -> (f32, f32) {
        match self {
            Self::New => (520., 180.),
            Self::Search => (610., 520.),
            Self::Profiles => (700., crate::profiles_ui::LOCATION_CHOOSER_HEIGHT),
            Self::Batch | Self::Organization => (760., 660.),
            Self::Advanced => (610., 420.),
            Self::Services => (900., 720.),
            Self::SyncReview => (640., 460.),
        }
    }
}

/// InputState owns per-window focus/IME listeners. Keep the authoritative
/// text in the Workbench and reconstruct the field for its actual window.
pub(super) fn rebind_input(
    input: &mut Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
    placeholder: &str,
    masked: bool,
) {
    let value = input.read(cx).value().to_string();
    let placeholder = placeholder.to_owned();
    *input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .masked(masked)
            .default_value(value)
    });
}

struct OperationDialog {
    owner: DialogOwner<Workbench>,
    kind: OperationKind,
    serial: u64,
    initialized: bool,
    closing: bool,
}
impl OperationDialog {
    fn new(
        owner: DialogOwner<Workbench>,
        kind: OperationKind,
        serial: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(model) = owner.weak_entity().upgrade() {
            cx.observe(&model, |_, _, cx| cx.notify()).detach();
        }
        let _ = owner.on_closed(cx, move |this, parent, cx| {
            this.finish_operation(kind, serial, parent, cx)
        });
        let close_owner = owner.clone();
        window.on_window_should_close(cx, move |window, cx| {
            // A library location transfer may already have crossed its
            // publication boundary. Do not dismiss that progress window on
            // a titlebar close while the exact transfer job is still active.
            // Unrelated indexing work does not veto closing Preferences.
            if kind == OperationKind::Profiles
                && close_owner
                    .update_entity(cx, |this, _| this.profiles.transfer_active())
                    .unwrap_or(false)
            {
                return false;
            }
            if kind == OperationKind::SyncReview
                && close_owner.update_entity(cx, |this, _| this.sync_modal_busy()).unwrap_or(false)
            {
                // The visible explicit cancellation action stops only at the
                // protocol's safe boundary. Never hide an active sync on X.
                return false;
            }
            crate::file_picker::cancel(window);
            owned_dialog::prepare_child_close(window, cx)
        });
        Self {
            owner,
            kind,
            serial,
            initialized: false,
            closing: false,
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let owner = self.owner.clone();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let kind = self.kind;
        window.defer(cx, move |window, cx| {
            if !owned_dialog::prepare_child_close(window, cx) {
                // Native owner could not be restored; leave the child live.
                // Its titlebar close callback can retry owner restoration.
                window.refresh();
                return;
            }
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            if owner.update_entity(cx, |this, _| {
                this.desktop.close_operation_for_review
                    && (kind == OperationKind::Profiles
                        || (this.desktop.pending_operation == Some(OperationKind::SyncReview)
                            && this.services.sync_review_open))
            }).unwrap_or(false) {
                owner.return_active_child_focus(window, cx);
            }
            crate::file_picker::cancel(window);
            window.remove_window();
        });
    }
}
impl gpui::Render for OperationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        let serial = self.serial;
        let result = self.owner.update_entity(cx, |this, cx| {
            if !this.operation_active(kind, serial) {
                return None;
            }
            if !self.initialized {
                this.rebind_operation_inputs(kind, window, cx);
                cx.notify();
            }
            Some(this.render_operation(kind, cx))
        });
        let body = match result {
            Ok(Some(body)) => {
                self.initialized = true;
                body
            }
            _ => {
                self.request_close(window, cx);
                div().into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(body),
            )
    }
}

impl Workbench {
    pub(super) fn open_operation(
        &mut self,
        kind: OperationKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            self.desktop.operation.is_none(),
            crate::i18n::text("operation.close-first")
        );
        anyhow::ensure!(
            !self.pending_native_review() && self.research_writes.is_empty(),
            crate::i18n::text("operation.review-first")
        );
        anyhow::ensure!(kind != OperationKind::Profiles || !self.profiles.transfer_active(),
            crate::i18n::text("library.transfer.applying"));
        self.clear_operation_feedback();
        self.desktop.operation_serial = self.desktop.operation_serial.wrapping_add(1);
        let serial = self.desktop.operation_serial;
        self.desktop.operation = Some(kind);
        self.desktop.close_operation_for_review = false;
        if kind == OperationKind::Search {
            self.desktop.parent_search_inputs =
                Some((self.filter_input.clone(), self.query_tags.clone()));
        }
        self.set_operation_flag(kind, true);
        let (width, height) = if kind == OperationKind::Profiles && self.profiles.has_transfer_review() {
            (700., crate::profiles_ui::LOCATION_REVIEW_HEIGHT)
        } else {
            kind.dimensions()
        };
        let spec = DialogSpec::new(kind.title(), width, height)
            .min_size(width.min(460.), height.min(340.));
        let opened = owned_dialog::open(window, cx, spec, move |owner, window, cx| {
            OperationDialog::new(owner, kind, serial, window, cx)
        });
        if let Err(error) = opened {
            self.desktop.operation = None;
            self.desktop.parent_search_inputs = None;
            self.set_operation_flag(kind, false);
            if kind==OperationKind::SyncReview{self.discard_sync_modal_review();}
            return Err(error);
        }
        cx.notify();
        Ok(())
    }
    pub(super) fn open_service_dialog(
        &mut self,
        tab: ServiceTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.desktop.operation == Some(OperationKind::Services) {
            self.desktop.service_tab = tab;
            self.services.output_open = false;
            cx.notify();
            return Ok(());
        }
        let old = self.desktop.service_tab;
        self.desktop.service_tab = tab;
        let result = self.open_operation(OperationKind::Services, window, cx);
        if result.is_err() {
            self.desktop.service_tab = old;
        }
        result
    }
    fn set_operation_flag(&mut self, kind: OperationKind, value: bool) {
        match kind {
            OperationKind::New => self.desktop.new_open = value,
            OperationKind::Search => {
                self.desktop.filter_open = value;
                if value {
                    self.search_advanced_open = true;
                }
            }
            OperationKind::Batch => self.batch_panel_open = value,
            OperationKind::Organization => self.organization.management = value,
            OperationKind::Profiles => self.profiles.show = value,
            OperationKind::Services => self.services.open = value,
            OperationKind::SyncReview => self.services.sync_review_open = value,
            OperationKind::Advanced => self.desktop.menu_open = value,
        }
    }
    fn operation_active(&self, kind: OperationKind, serial: u64) -> bool {
        if self.desktop.operation != Some(kind)
            || self.desktop.operation_serial != serial
            || self.desktop.close_operation_for_review
        {
            return false;
        }
        match kind {
            OperationKind::New => self.desktop.new_open,
            OperationKind::Search => self.desktop.filter_open,
            // The batch interaction has an intentional in-panel toggle.
            // It must not close the native window; its explicit close button does.
            OperationKind::Batch => true,
            OperationKind::Organization => self.organization.management,
            OperationKind::Profiles => self.profiles.show,
            OperationKind::Services => self.services.open,
            OperationKind::SyncReview => self.services.sync_review_open,
            OperationKind::Advanced => self.desktop.menu_open,
        }
    }
    fn finish_operation(
        &mut self,
        kind: OperationKind,
        serial: u64,
        parent: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.desktop.operation != Some(kind) || self.desktop.operation_serial != serial {
            return;
        }
        // Search fields are also rendered in the parent's normal quick-search
        // UI. Rebind before allowing them to be rendered there again.
        if kind == OperationKind::Search {
            if let Some((filter, tags)) = self.desktop.parent_search_inputs.take() {
                let filter_value = self.filter_input.read(cx).value().to_string();
                let tag_value = self.query_tags.read(cx).value().to_string();
                filter.update(cx, |s, cx| s.set_value(filter_value, parent, cx));
                tags.update(cx, |s, cx| s.set_value(tag_value, parent, cx));
                self.filter_input = filter;
                self.query_tags = tags;
            }
            // Only the two parent widgets are mounted there; nevertheless
            // return the remaining search value entities to the parent context.
            rebind_input(
                &mut self.query_collections,
                parent,
                cx,
                crate::i18n::text("ui.main.collections-semicolon-separated"),
                false,
            );
            rebind_input(
                &mut self.query_creators,
                parent,
                cx,
                crate::i18n::text("ui.main.creators-semicolon-separated"),
                false,
            );
            rebind_input(&mut self.query_limit, parent, cx, "", false);
        }
        if kind == OperationKind::Profiles
            && !self.desktop.close_operation_for_review
            && !self.profiles.transfer_active()
        {
            self.profiles.cancel_transfer_review();
        }
        if kind==OperationKind::SyncReview { self.discard_sync_modal_review(); }
        let preserve_feedback = kind == OperationKind::Profiles && self.desktop.close_operation_for_review;
        self.desktop.close_operation_for_review = false;
        self.set_operation_flag(kind, false);
        self.desktop.operation = None;
        if !preserve_feedback { self.clear_operation_feedback(); }
        self.picker_epoch = self.picker_epoch.wrapping_add(1);
        cx.notify();
    }
    fn rebind_operation_inputs(
        &mut self,
        kind: OperationKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = crate::i18n::text;
        match kind {
            OperationKind::New => rebind_input(
                &mut self.title_input,
                window,
                cx,
                text("ui.main.enter-literature-title"),
                false,
            ),
            OperationKind::Search => {
                rebind_input(
                    &mut self.filter_input,
                    window,
                    cx,
                    text("ui.main.search-literature-notes-and-annotations"),
                    false,
                );
                rebind_input(
                    &mut self.query_tags,
                    window,
                    cx,
                    text("ui.main.tags-semicolon-separated"),
                    false,
                );
                rebind_input(
                    &mut self.query_collections,
                    window,
                    cx,
                    text("ui.main.collections-semicolon-separated"),
                    false,
                );
                rebind_input(
                    &mut self.query_creators,
                    window,
                    cx,
                    text("ui.main.creators-semicolon-separated"),
                    false,
                );
                rebind_input(&mut self.query_limit, window, cx, "", false);
            }
            OperationKind::Batch => {
                rebind_input(
                    &mut self.batch_tags,
                    window,
                    cx,
                    text("ui.main.add-tags-to-selected-items"),
                    false,
                );
                rebind_input(
                    &mut self.batch_collections,
                    window,
                    cx,
                    text("ui.main.add-collections-to-selected-items"),
                    false,
                );
            }
            OperationKind::Organization => {
                self.organization.rebind_inputs(window, cx);
                self.stable_org.rebind_inputs(window, cx);
            }
            OperationKind::Profiles => self.profiles.rebind_inputs(window, cx),
            OperationKind::Services => {
                self.services.rebind_inputs(window, cx);
                self.browser_connector.rebind_inputs(window, cx);
                rebind_input(&mut self.mcp_port_input, window, cx, "", false);
            }
            _ => {}
        }
    }
    pub(super) fn queue_operation_review(&mut self, kind: OperationKind) {
        // An already open related native operation renders the authoritative
        // review below. Otherwise open it on the owner's next effect cycle.
        let related = match (self.desktop.operation, kind) {
            (Some(OperationKind::Organization), OperationKind::Batch) => true,
            (Some(open), requested) if open == requested => true,
            _ => false,
        };
        if !related {
            self.desktop.pending_operation = Some(kind);
        }
    }
    pub(super) fn yield_operation_for_native_review(&mut self, cx: &mut Context<Self>) {
        if self.desktop.operation==Some(OperationKind::SyncReview)&&self.sync_modal_busy(){return;}
        if self.desktop.operation.is_some() && !self.desktop.close_operation_for_review {
            self.desktop.close_operation_for_review = true;
            cx.notify();
        }
    }
    pub(super) fn maybe_open_operation_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.desktop.operation.is_some() {
            return;
        }
        if self.desktop.pending_operation.is_none() && self.profiles.has_transfer_review() {
            self.desktop.pending_operation = Some(OperationKind::Profiles);
        }
        // Linux floating transients select the currently keyboard-focused
        // parent. The native child-close and FocusIn events may be separate.
        // Keep the exact owner-bound Sync review pending until its own window
        // is active; never consume authorization or target another window.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if matches!(self.desktop.pending_operation, Some(OperationKind::SyncReview | OperationKind::Profiles))
            && !cx.active_window().is_some_and(|h| h.window_id() == window.window_handle().window_id())
        {
            return;
        }
        let Some(kind) = self.desktop.pending_operation.take() else {
            return;
        };
        cx.defer_in(window, move |this, window, cx| {
            if this.desktop.operation.is_some()
                || this.pending_native_review()
                || !this.research_writes.is_empty()
            {
                if kind == OperationKind::Profiles && this.profiles.has_transfer_review() {
                    this.desktop.pending_operation = Some(kind);
                }
                return;
            }
            if kind == OperationKind::Profiles && !this.profiles.has_transfer_review() { return; }
            if kind == OperationKind::Batch && this.batch_preview.is_none() {
                return;
            }
            if kind==OperationKind::SyncReview && !this.services.sync_review_open{return;}
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            if matches!(kind, OperationKind::SyncReview | OperationKind::Profiles)
                && !cx.active_window().is_some_and(|h| h.window_id() == window.window_handle().window_id())
            {
                this.desktop.pending_operation = Some(kind);
                return;
            }
            if kind == OperationKind::Services
                && this.plugin_menu_review.is_none()
                && this.plugin_run_review.is_none()
                && this.conflict.is_none()
            {
                return;
            }
            let result = if kind == OperationKind::Services {
                this.open_service_dialog(
                    if this.conflict.is_some() {
                        ServiceTab::Sync
                    } else {
                        ServiceTab::Plugins
                    },
                    window,
                    cx,
                )
            } else {
                this.open_operation(kind, window, cx)
            };
            if let Err(e) = result {
                if kind == OperationKind::Profiles && this.profiles.has_transfer_review() {
                    this.desktop.pending_operation = Some(kind);
                }
                this.report(Err(e), "");
            }
            cx.notify();
        });
    }
    pub(super) fn operation_review_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if self.desktop.operation.is_some() {
            return None;
        }
        let kind = if self.conflict.is_some()||self.services.sync_review_open{
            OperationKind::SyncReview
        } else if self.plugin_menu_review.is_some()||self.plugin_run_review.is_some(){
            OperationKind::Services
        } else if self.batch_preview.is_some() {
            OperationKind::Batch
        } else {
            return None;
        };
        Some(
            button(
                "pending-operation-review",
                crate::i18n::action("operation.review"),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                let result = if kind == OperationKind::Services {
                    this.open_service_dialog(
                        if this.conflict.is_some() || this.services.sync_review_open {
                            ServiceTab::Sync
                        } else {
                            ServiceTab::Plugins
                        },
                        window,
                        cx,
                    )
                } else {
                    this.open_operation(kind, window, cx)
                };
                if let Err(e) = result {
                    this.report(Err(e), "");
                }
                cx.notify();
            })),
        )
    }
    fn render_operation(&self, kind: OperationKind, cx: &mut Context<Self>) -> AnyElement {
        let body = match kind {
            OperationKind::New => self.desktop_new_panel(cx).into_any_element(),
            OperationKind::Search => div()
                .id("operation-search")
                .p_3()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(self.search_controls(cx))
                .into_any_element(),
            OperationKind::Batch if self.batch_preview.is_some() => self.render_batch_review(cx),
            OperationKind::Batch => self.desktop_batch_panel(cx).into_any_element(),
            OperationKind::Organization if self.batch_preview.is_some() => {
                self.render_batch_review(cx)
            }
            OperationKind::Organization => div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.organization_panel(cx))
                .child(self.render_organization_management(cx))
                .into_any_element(),
            OperationKind::Profiles => self
                .profiles_panel(cx)
                .map(|panel| {
                    div()
                        .id("operation-profile")
                        .p_3()
                        .flex_1()
                        .min_h_0()
                        .flex().flex_col()
                        .child(panel)
                        .into_any_element()
                })
                .unwrap_or_else(|| div().into_any_element()),
            OperationKind::Services if self.plugin_menu_review.is_some() => {
                self.render_plugin_menu_review(cx)
            }
            OperationKind::Services if self.plugin_run_review.is_some() => {
                self.render_plugin_run_review(cx)
            }
            OperationKind::Services => self.render_services(cx),
            OperationKind::SyncReview => self.render_sync_dialog(cx).into_any_element(),
            OperationKind::Advanced => self.render_advanced_operations(cx).into_any_element(),
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .children(
                (kind == OperationKind::Services
                    && self.desktop.service_tab == ServiceTab::Recovery
                    && self.plugin_run_review.is_none()
                    && self.plugin_menu_review.is_none()
                    && self.conflict.is_none()
                    && !self.services.sync_review_open)
                    .then(|| self.render_operation_diagnostics(cx)),
            )
            .children((!matches!(kind, OperationKind::SyncReview | OperationKind::Profiles)&&(self.job.is_some() || !self.status.is_empty())).then(|| self.render_operation_status(cx)))
            .into_any_element()
    }
    /// Render the sole Core writer's actual progress in the operation that
    /// initiated (or currently owns) the user's attention. The parent banner
    /// is hidden while this window is active, so no duplicate progress panels.
    pub(super) fn render_operation_status(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let job = self.job.as_ref();
        let message = job
            .map(|job| job.last_progress.clone())
            .unwrap_or_else(|| self.status.clone());
        let cancel = job
            .filter(|job| job.cancellable && !job.control.cancelled())
            .map(|job| job.control.flag());
        div()
            .id("operation-status")
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(if job.is_some() { 0xDDEEF8 } else { 0xffffff }))
            .child(
                div()
                    .id("operation-status-message")
                    .flex_1()
                    .min_w_0()
                    .max_h(px(136.))
                    .overflow_y_scroll()
                    .text_xs()
                    .text_color(rgb(if job.is_none() && self.error {
                        0xB42318
                    } else {
                        MUTED
                    }))
                    .child(message),
            )
            .children(cancel.map(|flag| {
                button("operation-cancel-job", crate::i18n::action("cancel-job")).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(job) = &this.job {
                            // A late click may not cancel a different job
                            // which started after this progress was rendered.
                            if job.cancellable && Arc::ptr_eq(&flag, &job.control.flag()) {
                                job.control.cancel();
                                if job.last_progress.contains("后台补全索引") {
                                    this.index_autocomplete = false;
                                }
                            }
                        }
                        cx.notify();
                    }),
                )
            }))
    }
    fn render_operation_diagnostics(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        div().id("operation-diagnostics").max_h(px(220.)).overflow_y_scroll().p_2().flex().flex_col().gap_1()
            .children(self.index_status.as_ref().filter(|s|!s.complete).map(|status|{
                div().p_2().bg(rgb(0xFFF6D9)).flex().gap_2().items_center()
                    .child(div().flex_1().child(if status.pending==0{crate::i18n::text("dynamic-label.index-warning-short").to_owned()}else{crate::i18n::format_text("dynamic.index.incomplete",&[("pending",status.pending.to_string()),("total",status.units.to_string())])})
                    .children((status.pending==0).then(||self.library.as_ref().map(|l|l.warnings().iter().take(3).map(|w|muted(w.clone())).collect::<Vec<_>>()).unwrap_or_default()).into_iter().flatten()))
                    .children((status.pending>0).then(||button("pause-index",if self.index_autocomplete{crate::i18n::action("pause-index-pause")}else{crate::i18n::action("pause-index")}).on_click(cx.listener(|this,_,_,cx|{this.index_autocomplete=!this.index_autocomplete;cx.notify();}))))
            }))
            .children(self.index_status.as_ref().filter(|s|s.complete&&!s.source_coverage_complete).map(|_|muted(crate::i18n::text("ui.main.the-derived-index-is-ready-but-some-original-text-coverage-is-incomplete"))))
            .children(self.render_plaintext_index(cx))
    }
}
