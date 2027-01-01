use super::*;
use crate::notify::{Severity, Source};

const FOOTER_HEIGHT: f32 = 30.;
const BELL_WIDTH: f32 = 28.;
const INSET: f32 = 4.;
const INBOX_WIDTH: f32 = 420.;
const INBOX_HEIGHT: f32 = 196.;
const INBOX_HEADER_HEIGHT: f32 = 34.;

fn color(severity: Severity) -> u32 {
    // All three are semantic chrome keys, including for dark appearance.
    match severity {
        Severity::Normal => 0x177245,
        Severity::Warning => 0x905a14,
        Severity::Error => 0xb83f36,
    }
}

fn source_label(source: Source) -> &'static str {
    i18n::text(match source {
        Source::Workbench => "notify.source-workbench",
        Source::Library => "notify.source-library",
        Source::Research => "notify.source-research",
        Source::Index => "notify.source-index",
    })
}

impl Workbench {
    pub(super) fn notification_footer(&self, cx: &mut Context<Self>) -> Div {
        let library = self.mode == WorkbenchMode::Library && self.profiles.superseded_target().is_none();
        let live = self.notifications.transient(Instant::now())
            .filter(|_| self.desktop.operation.is_none() && !self.notifications.open);
        // The bell sits outside the shrinkable content. Neither a long path nor
        // an active operation can push it beyond the right edge of the window.
        let mut content = div().flex_1().min_w_0().overflow_hidden().flex().items_center().gap_2();
        if library {
            content = content.child(div().flex().min_w_0().items_center().gap_1().text_color(rgb(MUTED))
                .child(design_system::icon("library", ACCENT, 13.))
                .child(div().truncate().child(format!("{} · {}",
                    self.root.file_name().and_then(|n| n.to_str()).unwrap_or(i18n::text("footer.library")),
                    self.visible_unit_count_label()))));
        }
        // Keep the open-document total distinct from the existing library /
        // search total. Actual tabs survive library/research mode switches.
        content = content.child(div().id("footer-open-literature").flex_shrink_0()
            .text_color(rgb(MUTED)).child(i18n::format_text("footer.open-literature",
                &[("count", self.tabs.open_literature_count().to_string())])));
        content = content.child(div().flex_1().min_w_0())
            .children(self.background_import_button(cx)).children(self.operation_review_button(cx));

        // Never paint a terminal index snapshot as a persistent status.
        // Running operations replace a single progress line; terminal messages
        // are timed and stay in the inbox after their toast disappears.
        let job = self.job.as_ref().filter(|job| !self.package_panel.owns_job(&job.control)
            && (self.desktop.operation.is_none() || self.pending_native_review() || !self.research_writes.is_empty()));
        if let Some((message, severity)) = live.map(|n| (n.message.as_str(), n.severity))
            .or_else(|| job.map(|j| (j.last_progress.as_str(), Severity::Normal))) {
            content = content.child(div().id("notify-transient").min_w_0().max_w(gpui::relative(0.56))
                .truncate().text_color(rgb(if severity == Severity::Normal { MUTED } else { color(severity) }))
                .child(message.to_owned()));
        }
        if job.is_some_and(|j| j.cancellable) {
            content = content.child(button("cancel-job", i18n::action("cancel-job"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(job) = &this.job {
                        job.control.cancel();
                        if job.last_progress.contains("后台补全索引") { this.index_autocomplete = false; }
                    }
                    cx.notify();
                })));
        }
        let badge = self.notifications.badge().unwrap_or(Severity::Normal);
        let bell = design_system::action("notify-bell", if self.notifications.muted { "bell-off" } else { "bell" },
            i18n::selected(i18n::action("notify.history"), self.notifications.open), false)
            .size(px(BELL_WIDTH)).min_w(px(BELL_WIDTH)).p_0().relative().flex_shrink_0()
            .child(div().absolute().top(px(2.)).right(px(2.)).size(px(8.)).rounded_full()
                .border_1().border_color(rgb(0xffffff)).bg(rgb(color(badge))))
            .on_click(cx.listener(|this, _, _, cx| { this.notifications.toggle(); cx.notify(); }));
        // Full-width in the outer column, with exactly one fixed right slot.
        div().w_full().min_w_0().h(px(FOOTER_HEIGHT)).flex_shrink_0().child(
            div().id("workbench-statusbar").size_full().min_w_0().pl_2().pr(px(INSET))
                .flex().items_center().gap(px(INSET))
                .border_t_1().border_color(rgb(BORDER)).bg(rgb(0xffffff)).text_xs()
                .child(content).children(self.editable_text_status(cx).or_else(||self.reader_text_status()).map(|status|status.mr(px(40.)))).child(bell))
    }

    pub(super) fn notification_history(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.notifications.open { return None; }
        let history = self.notifications.history();
        let count = history.len();
        let empty = count == 0;
        let mute_label = i18n::selected(i18n::action(
            if self.notifications.muted { "notify.unmute" } else { "notify.mute" }),
            self.notifications.muted);
        let rows = div().id("notify-history-list").flex().flex_col().flex_1().min_h_0().min_w_0().w_full()
            .overflow_y_scroll()
            .children(empty.then(|| div().p_2().text_color(rgb(MUTED)).child(i18n::text("notify.empty"))))
            .children(history.map(|n| {
                let id = n.id;
                let timestamp: chrono::DateTime<chrono::Local> = n.timestamp.into();
                div().id(("notify-row", id)).w_full().min_w_0().flex_shrink_0().px_2().py_2()
                    .border_b_1().border_color(rgb(BORDER)).flex().items_start().gap_2()
                    .child(div().mt(px(6.)).size(px(7.)).flex_shrink_0().rounded_full()
                        .bg(rgb(color(n.severity))))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                        .child(div().w_full().min_w_0().whitespace_normal().line_height(px(18.))
                            .child(n.message.clone()))
                        .child(div().flex().items_center().min_w_0().gap_2().text_xs().text_color(rgb(MUTED))
                            .child(div().flex_1().min_w_0().truncate().child(source_label(n.source)))
                            .child(div().flex_shrink_0().font_family("monospace")
                                .child(timestamp.format("%m-%d %H:%M:%S").to_string()))))
                    .child(design_system::action(("notify-remove", id), "close", i18n::action("notify.remove"), false)
                        .size(px(24.)).min_w(px(24.)).p_0().flex_shrink_0()
                        .on_click(cx.listener(move |this, _, _, cx| { this.notifications.remove(id); cx.notify(); })))
            }));
        Some(div().id("notify-history").absolute().bottom(px(0.)).right(px(INSET))
            .w(px(INBOX_WIDTH)).h(px(INBOX_HEIGHT)).max_w(gpui::relative(0.95)).max_h(gpui::relative(0.8))
            .overflow_hidden().flex().flex_col().border_1().border_color(rgb(BORDER)).rounded_md()
            .bg(rgb(0xffffff)).block_mouse_except_scroll().text_sm()
            .child(div().px_2().h(px(INBOX_HEADER_HEIGHT)).flex_shrink_0().flex().items_center().gap_1()
                .border_b_1().border_color(rgb(BORDER))
                .child(design_system::icon("bell", MUTED, 16.))
                .child(div().flex_1().min_w_0().truncate()
                    .child(format!("{} ({count})", i18n::text("notify.history"))))
                .child(design_system::action("notify-mute", "bell-off", mute_label, false)
                    .size(px(26.)).min_w(px(26.)).p_0().flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| { this.notifications.toggle_mute(); cx.notify(); })))
                .child(design_system::chat_action("notify-clear", "trash", i18n::action("notify.clear-all"), !empty)
                    .size(px(26.)).min_w(px(26.)).p_0().flex_shrink_0()
                    .when(!empty, |d| d.on_click(cx.listener(|this, _, _, cx| { this.notifications.clear(); cx.notify(); }))))
                .child(design_system::action("notify-history-close", "close", i18n::action("feedback.dismiss"), false)
                    .size(px(26.)).min_w(px(26.)).p_0().flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| { this.notifications.open = false; cx.notify(); }))))
            .child(rows))
    }
}
