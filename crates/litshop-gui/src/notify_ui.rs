use super::*;

const ERROR_DOT: u32 = 0xB83F36;
const NORMAL_DOT: u32 = 0x47805A;

impl Workbench {
    /// The footer has a stable height. Feedback is a single line on its right;
    /// it never replaces a document, overlays a PDF, or moves the panels.
    pub(super) fn notification_footer(&self, cx: &mut Context<Self>) -> Div {
        let library = self.mode == WorkbenchMode::Library && self.profiles.superseded_target().is_none();
        let live = self.notifications.transient(Instant::now())
            .filter(|_| self.desktop.operation.is_none() && !self.notifications.open);
        let mut footer = div().id("workbench-statusbar")
            .h(px(30.)).flex_shrink_0().px_2().flex().items_center().gap_2()
            .border_t_1().border_color(rgb(BORDER)).bg(rgb(0xffffff)).text_xs();
        if library {
            footer = footer.child(div().flex().min_w_0().items_center().gap_1().text_color(rgb(MUTED))
                .child(design_system::icon("library", ACCENT, 13.))
                .child(div().truncate().child(format!("{} · {}",
                    self.root.file_name().and_then(|n| n.to_str()).unwrap_or(i18n::text("footer.library")),
                    self.visible_unit_count_label()))));
        }
        let mut footer = footer.child(div().flex_1().min_w_0());
        footer = footer.children(self.background_import_button(cx)).children(self.operation_review_button(cx));
        if library {
            footer = footer.children(self.index_status.as_ref().map(|s| {
                let ok = s.complete && s.source_coverage_complete;
                div().flex_shrink_0().text_color(rgb(if ok { ACCENT } else { design_system::WARN }))
                    .child(i18n::text(if ok { "footer.index-ready" } else if s.pending > 0 { "footer.indexing" } else { "footer.coverage-incomplete" }))
            }));
        }
        // In-flight operations own one replaceable progress line, not an inbox
        // record per tick. Their terminal outcome goes through Workbench::report.
        let job = self.job.as_ref().filter(|job| !self.package_panel.owns_job(&job.control)
            && (self.desktop.operation.is_none() || self.pending_native_review() || !self.research_writes.is_empty()));
        if let Some((message, error)) = live.map(|n| (n.message.as_str(), n.error))
            .or_else(|| job.map(|j| (j.last_progress.as_str(), false))) {
            footer = footer.child(div().id("notify-transient").min_w_0().max_w(gpui::relative(0.56))
                .truncate().text_color(rgb(if error { ERROR_DOT } else { MUTED }))
                .child(message.to_owned()));
        }
        if job.is_some_and(|j| j.cancellable) {
            footer = footer.child(button("cancel-job", i18n::action("cancel-job"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(job) = &this.job {
                        job.control.cancel();
                        if job.last_progress.contains("后台补全索引") { this.index_autocomplete = false; }
                    }
                    cx.notify();
                })));
        }
        let bell = design_system::action("notify-bell", "bell",
            i18n::selected(i18n::action("notify.history"), self.notifications.open), false)
            .size(px(26.)).min_w(px(26.)).p_0().relative().flex_shrink_0()
            .children(self.notifications.badge().map(|error| div().absolute().top(px(2.)).right(px(2.))
                .size(px(6.)).rounded_full().bg(rgb(if error { ERROR_DOT } else { NORMAL_DOT }))))
            .on_click(cx.listener(|this, _, _, cx| { this.notifications.toggle(); cx.notify(); }));
        div().child(footer.child(bell)).flex_shrink_0()
    }

    /// Only explicit interaction with the bell opens a panel above the footer.
    pub(super) fn notification_history(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.notifications.open { return None; }
        let history = self.notifications.history();
        let empty = history.len() == 0;
        let rows = div().id("notify-history-list").min_h_0().overflow_y_scroll()
            .children(empty.then(|| div().p_2().text_color(rgb(MUTED)).child(i18n::text("notify.empty"))))
            .children(history.map(|n| div().px_2().py_1().flex().items_start().gap_2()
                .child(div().mt(px(6.)).size(px(5.)).flex_shrink_0().rounded_full()
                    .bg(rgb(if n.error { ERROR_DOT } else { NORMAL_DOT })))
                .child(div().flex_1().min_w_0().child(n.message.clone()))));
        Some(div().id("notify-history").absolute().bottom(px(0.)).right(px(4.))
            .w(px(380.)).max_w(gpui::relative(0.95)).max_h(gpui::relative(0.8))
            .flex().flex_col().border_1().border_color(rgb(BORDER)).rounded_md()
            .bg(rgb(0xffffff)).block_mouse_except_scroll().text_sm()
            .child(div().px_2().flex().items_center().child(i18n::text("notify.history"))
                .child(div().flex_1())
                .child(design_system::action("notify-history-close", "close", i18n::action("feedback.dismiss"), false)
                    .on_click(cx.listener(|this, _, _, cx| { this.notifications.open = false; cx.notify(); }))))
            .child(rows))
    }
}
