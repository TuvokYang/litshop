//! A single OS appearance drives native controls and Litshop chrome.
//! GPUI paints on the UI thread; background jobs never mutate the palette.
use std::cell::Cell;
use gpui::{AnyView, App, Context, Rgba, Window, WindowAppearance};
use gpui_component::{ActiveTheme, Root, Theme, ThemeMode};
use crate::native_palette;

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(false) };
}

fn apply(appearance: WindowAppearance, cx: &mut App) {
    let mode = ThemeMode::from(appearance);
    let changed = DARK.replace(mode.is_dark()) != mode.is_dark();
    if cx.theme().mode != mode {
        Theme::change(mode, None, cx);
        cx.refresh_windows();
    } else if changed {
        cx.refresh_windows();
    }
}

pub fn init(cx: &mut App) {
    apply(cx.window_appearance(), cx);
}

/// Own the subscription with the window, including stand-alone pickers and
/// recovery windows. No polling, rebuild of documents, or duplicate listeners
/// on each render. Prefer the specific window's appearance (X11/Wayland).
pub fn root(view: impl Into<AnyView>, window: &mut Window, cx: &mut Context<Root>) -> Root {
    apply(window.appearance(), cx);
    window.observe_window_appearance(|window,cx| apply(window.appearance(),cx)).detach();
    Root::new(view, window, cx)
}

pub fn rgb(chrome_key: u32) -> Rgba {
    gpui::rgb(native_palette::chrome(chrome_key,DARK.get()))
}
/// Native takeover header/selected destination use the canonical shell's
/// semantic colors. Do not change the global palette or PDF rendering.
pub(super) fn workbench_header()->Rgba{gpui::rgb(native_palette::workbench_header(DARK.get()))}
pub(super) fn workbench_nav_active()->Rgba{gpui::rgb(native_palette::workbench_nav_active(DARK.get()))}
pub(super) fn workbench_nav_ink_key(selected:bool)->u32{native_palette::workbench_nav_ink_key(selected,DARK.get())}
pub(super) fn workbench_nav_hover(selected:bool)->Rgba{gpui::rgb(native_palette::workbench_nav_hover(selected,DARK.get()))}
pub fn pdf_surround() -> Rgba {
    gpui::rgb(native_palette::pdf_surround(DARK.get()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{PageImage, PageReply};

    #[test]
    fn paper_pixels_stay_identical_after_a_theme_change() {
        // The PDF worker supplies RGBA; GPUI stores BGRA. White paper,
        // colored image pixels, and transparency must survive either theme.
        let raw = vec![255, 255, 255, 255, 255, 0, 0, 255, 0, 0, 200, 144];
        let expected = [255, 255, 255, 255, 0, 0, 255, 255, 200, 0, 0, 144];
        let old = DARK.get();
        for dark in [false, true] {
            DARK.set(dark);
            let mut reply = PageReply {
                page: 1, pages: 1, width: 3, height: 1,
                rgba: raw.clone(), text: String::new(),
            };
            let page = PageImage::from_reply(&mut reply).unwrap();
            assert_eq!(page.image.as_bytes(0), Some(expected.as_slice()));
            assert_ne!(pdf_surround(), gpui::rgb(native_palette::PAPER));
        }
        DARK.set(old);
    }
}
