//! Independently owned local voice settings. Save only validates owner-picked
//! files; opening or closing this window does not run an executable or record.
use super::agent_voice_ui::VoicePaths;
use super::*;
use gpui_component::Disableable;
use gpui_component::Sizable;
use gpui_component::button::{Button, ButtonVariants};

pub(super) fn open_voice_settings(
    window: &mut Window,
    cx: &mut Context<AgentWindow>,
) -> Result<()> {
    let spec = crate::owned_dialog::DialogSpec::new(
        i18n::text("agent.voice.setup"),
        620.,
        if cfg!(any(windows, target_os = "macos")) {
            395.
        } else {
            345.
        },
    )
    .min_size(440., 300.);
    crate::owned_dialog::open(window, cx, spec, move |_, window, cx| {
        VoiceSettings::new(window, cx)
    })
    .map(|_| ())
}
struct VoiceSettings {
    inputs: [Entity<InputState>; 4],
    pending: bool,
    error: Option<String>,
}
impl VoiceSettings {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let paths = VoicePaths::load();
        let error = paths.as_ref().err().cloned();
        let paths = paths.unwrap_or_default();
        let inputs = std::array::from_fn(|i| {
            cx.new(|cx| InputState::new(window, cx).default_value(paths.0[i].clone()))
        });
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            if weak.update(cx, |this, _| this.pending).unwrap_or(false) {
                return false;
            }
            crate::file_picker::cancel(window);
            true
        });
        Self {
            inputs,
            pending: false,
            error,
        }
    }
    fn browse(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let original = self.inputs[index].read(cx).value().to_string();
        let result = crate::file_picker::request(
            crate::file_picker::Request::file(),
            window,
            cx,
            move |this, result, window, cx| {
                match result {
                    Ok(Some(paths))
                        if paths.len() == 1
                            && !this.pending
                            && this.inputs[index].read(cx).value().as_str() == original =>
                    {
                        this.inputs[index].update(cx, |input, cx| {
                            input.set_value(
                                crate::path_display::visible_path(&paths[0]),
                                window,
                                cx,
                            )
                        });
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                    _ => {}
                }
                cx.notify();
            },
        );
        if let Err(e) = result {
            self.error = Some(format!("{e:#}"));
            cx.notify();
        }
    }
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let settings = VoicePaths(
            self.inputs
                .each_ref()
                .map(|input| input.read(cx).value().trim().to_owned()),
        );
        self.pending = true;
        self.error = None;
        let job = cx
            .background_executor()
            .spawn(async move { settings.persist() });
        cx.spawn_in(window, async move |weak, cx| {
            let result = job.await;
            let _ = cx.update(|window, app| {
                let _ = weak.update(app, |this, cx| {
                    this.pending = false;
                    match result {
                        Ok(()) => {
                            crate::file_picker::cancel(window);
                            window.remove_window();
                        }
                        Err(e) => {
                            this.error = Some(e);
                            cx.notify();
                        }
                    }
                });
            });
        })
        .detach();
        cx.notify();
    }
}
impl gpui::Render for VoiceSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = [
            "FFmpeg",
            "whisper-cli",
            i18n::text("agent.voice.model"),
            i18n::text("agent.voice.device"),
        ];
        let fields = if cfg!(any(windows, target_os = "macos")) {
            4
        } else {
            3
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(rgb(ds::SURFACE))
            .child(
                div()
                    .id("voice-config-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .child(muted(i18n::text("agent.voice.local-config")))
                    .children((0..fields).map(|i| {
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(106.)).flex_shrink_0().text_sm().child(labels[i]))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(Input::new(&self.inputs[i]).disabled(self.pending)),
                            )
                            .children((i < 3).then(|| {
                                Button::new(("voice-browse", i))
                                    .small()
                                    .ghost()
                                    .disabled(self.pending)
                                    .label(i18n::compact("agent.browse"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.browse(i, window, cx)
                                    }))
                            }))
                    }))
                    .children((fields == 4).then(|| {
                        muted(i18n::text(if cfg!(windows) {
                            "agent.voice.dshow"
                        } else {
                            "agent.voice.avf"
                        }))
                    }))
                    .children(
                        self.error
                            .as_ref()
                            .map(|e| div().text_sm().text_color(rgb(ds::DANGER)).child(e.clone())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(rgb(ds::LINE))
                    .child(
                        Button::new("voice-config-cancel")
                            .small()
                            .disabled(self.pending)
                            .label(i18n::compact("agent.cancel"))
                            .on_click(|_, window, _| {
                                crate::file_picker::cancel(window);
                                window.remove_window();
                            }),
                    )
                    .child(
                        Button::new("voice-config-save")
                            .small()
                            .disabled(self.pending)
                            .label(i18n::compact("agent.save"))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
