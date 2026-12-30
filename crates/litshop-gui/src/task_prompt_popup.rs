//! View-only full task instruction popup. The icon has its own hit target,
//! but the overlay's horizontal anchor comes from the actual study column.
use super::*;
use gpui::{Corner, FocusHandle, MouseButton, RenderOnce, anchored, canvas, deferred, point};

struct PromptPopupState {
    open: bool,
    trigger_bottom: Option<f32>,
    trigger_focus: FocusHandle,
    popup_focus: FocusHandle,
}
#[derive(gpui::IntoElement)]
pub(in crate::agent_ui) struct TaskPromptPopup {
    pub(super) id: SharedString,
    pub(super) title: String,
    pub(super) prompt: String,
    pub(super) tip: String,
    pub(super) column: research_column::ColumnMeasure,
}
impl RenderOnce for TaskPromptPopup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Keyed state exists only while this exact task's control is drawn.
        // Switching tasks cannot carry a stale open popup to another task.
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| PromptPopupState {
            open: false,
            trigger_bottom: None,
            trigger_focus: cx.focus_handle(),
            popup_focus: cx.focus_handle(),
        });
        let open = state.read(cx).open;
        let bottom = state.read(cx).trigger_bottom;
        let trigger_focus = state.read(cx).trigger_focus.clone();
        let popup_focus = state.read(cx).popup_focus.clone();
        let geometry = self.column.geometry();
        let tip = self.tip;
        let tip_width = geometry.width.clamp(1., 520.);
        let toggle = state.clone();
        let keyboard = state.clone();
        let observer = state.clone();
        let trigger = div()
            .id(self.id)
            .relative()
            .size(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .track_focus(&trigger_focus)
            .tab_index(0)
            .cursor_pointer()
            .when(open, |d| d.bg(rgb(ds::SELECTED)))
            .hover(|d| d.bg(rgb(ds::HOVER)))
            // Removing the tooltip builder clears its active tooltip when the
            // full popup is open, even if the cursor stays over the icon.
            .when(!open, |d| {
                d.tooltip(move |window, cx| {
                    let tip = tip.clone();
                    gpui_component::tooltip::Tooltip::element(move |_, _| {
                        div()
                            .w(px(tip_width))
                            .max_h(px(400.))
                            .overflow_hidden()
                            .text_xs()
                            .whitespace_normal()
                            .child(tip.clone())
                    })
                    .build(window, cx)
                })
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                toggle.update(cx, |s, cx| {
                    // Clicking the trigger while open may first run the
                    // outside-click handler. Use the rendered state.
                    s.open = !open;
                    if s.open {
                        s.popup_focus.focus(window);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            })
            .on_key_down(move |event, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    keyboard.update(cx, |s, cx| {
                        s.open = !open;
                        if s.open {
                            s.popup_focus.focus(window);
                        }
                        cx.notify();
                    });
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(ds::icon("document", ds::MUTED, 16.))
            .child(
                canvas(
                    move |bounds, _, app| {
                        let bottom = f32::from(bounds.origin.y + bounds.size.height);
                        let changed = observer.update(app, |s, _| {
                            let changed = s
                                .trigger_bottom
                                .is_none_or(|old| (old - bottom).abs() > 0.1);
                            s.trigger_bottom = Some(bottom);
                            changed && s.open
                        });
                        if changed {
                            let state = observer.clone();
                            app.defer(move |app| state.update(app, |_, cx| cx.notify()));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        if !open || !geometry.is_current() {
            return trigger;
        }
        let Some(bottom) = bottom.filter(|v| v.is_finite()) else {
            return trigger;
        };
        let close = state.clone();
        let escape = state.clone();
        let height = (f32::from(window.viewport_size().height) - 420.).clamp(48., 420.);
        let body = div()
            .id("study-task-text-scroll")
            .w(px(geometry.width))
            .max_h(px(height))
            .min_w_0()
            .rounded_lg()
            .border_1()
            .border_color(rgb(ds::LINE))
            .bg(rgb(ds::SURFACE))
            .shadow_md()
            .p_2()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .occlude()
            .track_focus(&popup_focus)
            .tab_index(0)
            .on_mouse_down_out(move |_, _, cx| {
                close.update(cx, |s, cx| {
                    s.open = false;
                    cx.notify();
                })
            })
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    escape.update(cx, |s, cx| {
                        s.open = false;
                        s.trigger_focus.focus(window);
                        cx.notify();
                    });
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_sm()
                    .child(self.title),
            )
            .children(super::prompt_lines(&self.prompt));
        trigger.child(
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(point(px(geometry.left), px(bottom + 4.)))
                    .snap_to_window()
                    .child(body),
            )
            .with_priority(1),
        )
    }
}
