//! Compact read-only history inside the existing owned Recovery settings window.
//! Never restore live discovery, credentials or catalog-publish approval.
use super::*;
use litshop_sync_native::recovery_history::{
    self, History, HistoryRow, RemoteScope, ReportKind, ReportStatus, TargetScope,
};
#[derive(Default)]
pub(crate) struct HistoryState {
    root: Option<PathBuf>,
    remote: Option<recovery_history::RemoteLocator>,
    generation: u64,
    open: bool,
    pending: bool,
    result: Option<History>,
    failed: bool,
    selected: Option<usize>,
}
impl HistoryState {
    pub(crate) fn is_open_for(&self, root: &Path) -> bool {
        self.open && self.root.as_deref() == Some(root)
    }
    fn close(&mut self) {
        self.open = false;
        self.generation = self.generation.wrapping_add(1);
        self.result = None;
        self.pending = false;
        self.failed = false;
        self.selected = None;
    }
}
fn date(ns: u128) -> String {
    let secs = i64::try_from(ns / 1_000_000_000).ok();
    let nanos = (ns % 1_000_000_000) as u32;
    secs.and_then(|s| chrono::DateTime::<chrono::Utc>::from_timestamp(s, nanos))
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| ns.to_string())
}
fn row_text(row: &HistoryRow) -> Div {
    use crate::i18n::{compact, format_text, text};
    let st = match row.status {
        ReportStatus::Complete => "recovery-history.complete",
        ReportStatus::Paused => "recovery-history.paused",
        ReportStatus::Incomplete => "recovery-history.incomplete",
        ReportStatus::Damaged => "recovery-history.damaged",
        ReportStatus::Unavailable => "recovery-history.unavailable",
    };
    let target = match row.target {
        TargetScope::CurrentLocation => "recovery-history.current",
        TargetScope::OtherLocation => "recovery-history.other-location",
        TargetScope::Legacy => "recovery-history.legacy",
        TargetScope::Unknown => "recovery-history.unknown",
    };
    let remote = match row.remote {
        RemoteScope::SameOriginUnknownIdentity => "recovery-history.same-origin",
        RemoteScope::SameOriginMarker => "recovery-history.same-marker",
        RemoteScope::OtherOriginOrMarker => "recovery-history.other-remote",
        RemoteScope::Unknown => "recovery-history.remote-unknown",
        RemoteScope::LocalOnly => "recovery-history.local",
        RemoteScope::Legacy => "recovery-history.legacy-remote",
    };
    let kind = if row.kind == ReportKind::Independent {
        "recovery-history.receive"
    } else {
        "recovery-history.index"
    };
    div()
        .h(px(84.))
        .px_2()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("{} · {}", date(row.timestamp_ns), compact(kind))),
                )
                .child(div().text_sm().child(compact(st))),
        )
        .child(muted(format!(
            "{} · {}{}",
            text(target),
            text(remote),
            if row.checksum_matches {
                format!(" · {}", compact("recovery-history.checksum"))
            } else {
                String::new()
            }
        )))
        .children(row.counts.as_ref().map(|c| {
            muted(if row.kind == ReportKind::Independent {
                format_text(
                    "recovery-history.counts",
                    &[
                        ("restored", c.restored.to_string()),
                        ("same", c.unchanged.to_string()),
                        ("unstarted", c.unstarted.to_string()),
                        (
                            "failures",
                            (c.failures + c.discovery_errors + c.unpublished).to_string(),
                        ),
                        ("pending", c.pending_index.to_string()),
                    ],
                )
            } else {
                format_text(
                    "recovery-history.index-counts",
                    &[
                        ("pages", c.pdf_pages.to_string()),
                        ("pending", c.pending_index.to_string()),
                    ],
                )
            })
        }))
}
impl Workbench {
    fn begin_recovery_history(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let remote = self.services.recovery_history_locator(cx);
        let state = &mut self.services.recovery_history;
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        state.root = Some(root.clone());
        state.remote = remote.clone();
        state.open = true;
        state.pending = true;
        state.failed = false;
        state.result = None;
        state.selected = None;
        let request = root.clone();
        let locator = remote.clone();
        let task = cx
            .background_executor()
            .spawn(async move { recovery_history::list(&request, locator.as_ref()) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                let state = &mut this.services.recovery_history;
                if state.open
                    && state.generation == generation
                    && this.root == root
                    && state.remote == remote
                {
                    state.pending = false;
                    match result {
                        Ok(history) => state.result = Some(history),
                        Err(_) => state.failed = true,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn render_recovery_history_button(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        crate::services_ui::pref_button(
            "recovery-history-open",
            crate::i18n::action("recovery-history.open"),
        )
        .on_click(cx.listener(|this, _, _, cx| this.begin_recovery_history(cx)))
    }
    pub(super) fn render_recovery_history(&self, cx: &mut Context<Self>) -> Div {
        use crate::i18n::{action, text};
        let state = &self.services.recovery_history;
        let count = state.result.as_ref().map(|r| r.rows.len()).unwrap_or(0);
        crate::services_ui::pref_group(text("recovery-history.title"))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        crate::services_ui::pref_button(
                            "recovery-history-back",
                            action("recovery-history.back"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.services.recovery_history.close();
                            cx.notify();
                        })),
                    )
                    .child(
                        crate::services_ui::pref_button(
                            "recovery-history-refresh",
                            action("recovery-history.refresh"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.begin_recovery_history(cx))),
                    ),
            )
            .child(muted(text("recovery-history.historical-only")))
            .children(
                state
                    .pending
                    .then(|| muted(text("recovery-history.loading"))),
            )
            .children(
                state
                    .failed
                    .then(|| muted(text("recovery-history.read-failed"))),
            )
            .children(
                (state.result.is_some() && count == 0)
                    .then(|| muted(text("recovery-history.empty"))),
            )
            .children(
                state
                    .result
                    .as_ref()
                    .filter(|r| r.truncated)
                    .map(|_| muted(text("recovery-history.truncated"))),
            )
            .children((count > 0).then(|| {
                uniform_list(
                    "recovery-history-list",
                    count,
                    cx.processor(
                        |this: &mut Workbench, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|i| {
                                    let row = this
                                        .services
                                        .recovery_history
                                        .result
                                        .as_ref()?
                                        .rows
                                        .get(i)?;
                                    let selected =
                                        this.services.recovery_history.selected == Some(i);
                                    let element = div()
                                        .id(("recovery-history-row", i))
                                        .cursor_pointer()
                                        .child(row_text(row))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let state = &mut this.services.recovery_history;
                                            state.selected = if state.selected == Some(i) {
                                                None
                                            } else {
                                                Some(i)
                                            };
                                            cx.notify();
                                        }));
                                    Some(if selected {
                                        element.bg(rgb(crate::design_system::HOVER))
                                    } else {
                                        element
                                    })
                                })
                                .collect::<Vec<_>>()
                        },
                    ),
                )
                .h(px(252.))
            }))
            .children(
                state
                    .selected
                    .and_then(|i| state.result.as_ref()?.rows.get(i))
                    .map(|row| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(muted(row.report_name.clone()))
                            .children(row.candidate.as_ref().map(|candidate| {
                                muted(crate::i18n::format_text(
                                    "recovery-history.candidate",
                                    &[("candidate", candidate.clone())],
                                ))
                            }))
                            .children((!row.unstarted_ids.is_empty()).then(|| {
                                div()
                                    .id("recovery-history-unstarted")
                                    .max_h(px(95.))
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .child(muted(text("recovery-history.unstarted")))
                                    .children(row.unstarted_ids.iter().map(|id| muted(id.clone())))
                            }))
                            .children(
                                row.counts
                                    .as_ref()
                                    .filter(|c| c.unstarted > row.unstarted_ids.len())
                                    .map(|_| muted(text("recovery-history.detail-bound"))),
                            )
                    }),
            )
    }
}
