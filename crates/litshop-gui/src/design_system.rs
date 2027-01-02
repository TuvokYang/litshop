//! litshop native design system; independently authored embedded vector assets.
use gpui::{div, px, svg, AssetSource, Div, ElementId, SharedString, Stateful, Styled, InteractiveElement, StatefulInteractiveElement, ParentElement};
use crate::native_theme::rgb;
use gpui::prelude::FluentBuilder;
use std::borrow::Cow;

pub const APP_BG: u32 = 0xF5F5F5;
pub const SURFACE: u32 = 0xFFFFFF;
pub const SIDEBAR: u32 = 0xF0F0F0;
pub const LINE: u32 = 0xD9D9D9;
pub const INK: u32 = 0x303038;
pub const MUTED: u32 = 0x707070;
pub const ACCENT: u32 = 0x327BD0;
pub const ACCENT_HOVER: u32 = 0xE8F0FA;
pub const SELECTED: u32 = 0xD8D8D8;
pub const DANGER: u32 = 0xB03A3A;
pub const WARN: u32 = 0x905A14;
pub const HOVER: u32 = 0xE5E5E5;
pub const CONTROL_HEIGHT: f32 = 28.;
pub const ROW_HEIGHT: f32 = 28.;
pub const TOOLBAR_HEIGHT: f32 = 40.;
pub const LEFT_WIDTH: f32 = 200.;
pub const INSPECTOR_WIDTH: f32 = 320.;

const ASSETS: &[(&str, &[u8])] = &[
    // Same confirmed WebView statistics glyph; do not redraw separate native artwork.
    ("lit/icons/chart.svg", include_bytes!("../../../ui/webview/static/icons/chart.svg")),
    ("lit/icons/quick-assistant.svg", include_bytes!("design/icons/quick-assistant.svg")),
    ("lit/icons/agent-coordinator.svg", include_bytes!("design/icons/agent-coordinator.svg")),
    ("lit/icons/agent-translator.svg", include_bytes!("design/icons/agent-translator.svg")),
    ("lit/icons/agent-assistant.svg", include_bytes!("design/icons/agent-assistant.svg")),
    ("lit/icons/agent-executor.svg", include_bytes!("design/icons/agent-executor.svg")),
    ("lit/icons/agent-verifier.svg", include_bytes!("design/icons/agent-verifier.svg")),
    ("lit/icons/agent-writer.svg", include_bytes!("design/icons/agent-writer.svg")),
    ("lit/icons/agent-reviewer.svg", include_bytes!("design/icons/agent-reviewer.svg")),
    ("lit/icons/agent-researcher.svg", include_bytes!("design/icons/agent-researcher.svg")),
    ("lit/icons/at-sign.svg", include_bytes!("design/icons/at-sign.svg")),
    ("lit/icons/mic.svg", include_bytes!("design/icons/mic.svg")),
    ("lit/icons/agent.svg", include_bytes!("design/icons/agent.svg")),
    ("lit/icons/app-mark.svg", include_bytes!("design/icons/app-mark.svg")),
    ("lit/icons/chat.svg", include_bytes!("design/icons/chat.svg")),
    ("lit/icons/compose.svg", include_bytes!("design/icons/compose.svg")),
    ("lit/icons/copy.svg", include_bytes!("design/icons/copy.svg")),
    ("lit/icons/disconnect.svg", include_bytes!("design/icons/disconnect.svg")),
    ("lit/icons/download.svg", include_bytes!("design/icons/download.svg")),
    ("lit/icons/history.svg", include_bytes!("design/icons/history.svg")),
    ("lit/icons/message.svg", include_bytes!("design/icons/message.svg")),
    ("lit/icons/panel-left.svg", include_bytes!("design/icons/panel-left.svg")),
    ("lit/icons/panel-right.svg", include_bytes!("design/icons/panel-right.svg")),
    ("lit/icons/research.svg", include_bytes!("design/icons/research.svg")),
    ("lit/icons/popout.svg", include_bytes!("design/icons/popout.svg")),
    ("lit/icons/pin.svg", include_bytes!("design/icons/pin.svg")),
    ("lit/icons/send.svg", include_bytes!("design/icons/send.svg")),
    ("lit/icons/sidebar.svg", include_bytes!("design/icons/sidebar.svg")),
    ("lit/icons/stop.svg", include_bytes!("design/icons/stop.svg")),
    ("lit/icons/play.svg", include_bytes!("design/icons/play.svg")),
    ("lit/icons/pause.svg", include_bytes!("design/icons/pause.svg")),
    ("lit/icons/upload.svg", include_bytes!("design/icons/upload.svg")),
    ("lit/icons/add.svg", include_bytes!("design/icons/add.svg")),
    ("lit/icons/agent-profile-add.svg", include_bytes!("design/icons/agent-profile-add.svg")),
    ("lit/icons/attachment.svg", include_bytes!("design/icons/attachment.svg")),
    ("lit/icons/backlink.svg", include_bytes!("design/icons/backlink.svg")),
    ("lit/icons/book.svg", include_bytes!("design/icons/book.svg")),
    ("lit/icons/bookmark.svg", include_bytes!("design/icons/bookmark.svg")),
    ("lit/icons/check.svg", include_bytes!("design/icons/check.svg")),
    ("lit/icons/chevron-up.svg", include_bytes!("design/icons/chevron-up.svg")),
    ("lit/icons/chevron-down.svg", include_bytes!("design/icons/chevron-down.svg")),
    ("lit/icons/chevron-left.svg", include_bytes!("design/icons/chevron-left.svg")),
    ("lit/icons/chevron-right.svg", include_bytes!("design/icons/chevron-right.svg")),
    ("lit/icons/clock.svg", include_bytes!("design/icons/clock.svg")),
    ("lit/icons/close.svg", include_bytes!("design/icons/close.svg")),
    ("lit/icons/collapse.svg", include_bytes!("design/icons/collapse.svg")),
    ("lit/icons/document.svg", include_bytes!("design/icons/document.svg")),
    ("lit/icons/code-file.svg", include_bytes!("design/icons/code-file.svg")),
    ("lit/icons/publication-code.svg", include_bytes!("design/icons/publication-code.svg")),
    ("lit/icons/publication-preview.svg", include_bytes!("design/icons/publication-preview.svg")),
    ("lit/icons/vector-file.svg", include_bytes!("design/icons/vector-file.svg")),
    ("lit/icons/diff.svg", include_bytes!("design/icons/diff.svg")),
    ("lit/icons/lit-unit.svg", include_bytes!("design/icons/lit-unit.svg")),
    ("lit/icons/expand.svg", include_bytes!("design/icons/expand.svg")),
    ("lit/icons/export.svg", include_bytes!("design/icons/export.svg")),
    ("lit/icons/filter.svg", include_bytes!("design/icons/filter.svg")),
    ("lit/icons/folder.svg", include_bytes!("design/icons/folder.svg")),
    ("lit/icons/folder-open.svg", include_bytes!("design/icons/folder-open.svg")),
    ("lit/icons/folder-add.svg", include_bytes!("design/icons/folder-add.svg")),
    ("lit/icons/grid.svg", include_bytes!("design/icons/grid.svg")),
    ("lit/icons/highlight.svg", include_bytes!("design/icons/highlight.svg")),
    ("lit/icons/underline.svg", include_bytes!("design/icons/underline.svg")),
    ("lit/icons/strikeout.svg", include_bytes!("design/icons/strikeout.svg")),
    ("lit/icons/region.svg", include_bytes!("design/icons/region.svg")),
    ("lit/icons/import.svg", include_bytes!("design/icons/import.svg")),
    ("lit/icons/library-import.svg", include_bytes!("design/icons/library-import.svg")),
    ("lit/icons/bell.svg", include_bytes!("design/icons/bell.svg")),
    ("lit/icons/bell-off.svg", include_bytes!("design/icons/bell-off.svg")),
    ("lit/icons/info.svg", include_bytes!("design/icons/info.svg")),
    ("lit/icons/layout.svg", include_bytes!("design/icons/layout.svg")),
    ("lit/icons/library.svg", include_bytes!("design/icons/library.svg")),
    ("lit/icons/literature-collection.svg", include_bytes!("design/icons/literature-collection.svg")),
    ("lit/icons/link.svg", include_bytes!("design/icons/link.svg")),
    ("lit/icons/browser.svg", include_bytes!("design/icons/browser.svg")),
    ("lit/icons/list.svg", include_bytes!("design/icons/list.svg")),
    ("lit/icons/more.svg", include_bytes!("design/icons/more.svg")),
    ("lit/icons/note.svg", include_bytes!("design/icons/note.svg")),
    ("lit/icons/pdf.svg", include_bytes!("design/icons/pdf.svg")),
    ("lit/icons/plug.svg", include_bytes!("design/icons/plug.svg")),
    ("lit/icons/quote.svg", include_bytes!("design/icons/quote.svg")),
    ("lit/icons/redo.svg", include_bytes!("design/icons/redo.svg")),
    ("lit/icons/refresh.svg", include_bytes!("design/icons/refresh.svg")),
    ("lit/icons/zoom-in.svg", include_bytes!("design/icons/zoom-in.svg")),
    ("lit/icons/zoom-out.svg", include_bytes!("design/icons/zoom-out.svg")),
    ("lit/icons/search.svg", include_bytes!("design/icons/search.svg")),
    ("lit/icons/settings.svg", include_bytes!("design/icons/settings.svg")),
    ("lit/icons/shield.svg", include_bytes!("design/icons/shield.svg")),
    ("lit/icons/sort.svg", include_bytes!("design/icons/sort.svg")),
    ("lit/icons/sync.svg", include_bytes!("design/icons/sync.svg")),
    ("lit/icons/trash.svg", include_bytes!("design/icons/trash.svg")),
    ("lit/icons/undo.svg", include_bytes!("design/icons/undo.svg")),
    ("lit/icons/window-minimize.svg", include_bytes!("design/icons/window-minimize.svg")),
    ("lit/icons/window-maximize.svg", include_bytes!("design/icons/window-maximize.svg")),
    ("lit/icons/window-restore.svg", include_bytes!("design/icons/window-restore.svg")),
    ("lit/icons/window-close.svg", include_bytes!("design/icons/window-close.svg")),
    ("lit/icons/warning.svg", include_bytes!("design/icons/warning.svg")),
];

/// Static assets only: no absolute paths, no filesystem access, no runtime downloads.
pub struct DesignAssets;
impl AssetSource for DesignAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ASSETS.iter().find(|(name, _)| *name == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }
    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ASSETS.iter().filter(|(name, _)| name.starts_with(path)).map(|(name, _)| SharedString::from(*name)).collect())
    }
}

/// Neutral foreground for ordinary glyphs. Accent remains a focus/selection
/// background and interactive border token, not a category/type icon color.
/// Keep requested muted, white-on-selected and existing neutral contrast.
pub(super) const fn glyph_color(requested:u32)->u32 {
    if requested==ACCENT { INK } else { requested }
}
pub fn icon(name: &'static str, color: u32, size: f32) -> gpui::Svg {
    svg().path(SharedString::from(format!("lit/icons/{name}.svg")))
        .size(px(size)).flex_shrink_0().text_color(rgb(glyph_color(color)))
}
/// Explicitly preserve the measured state or the user's annotation color.
/// Use only for a status/annotation indicator, never for category decoration.
pub fn state_icon(name: &'static str, color: u32, size: f32) -> gpui::Svg {
    svg().path(SharedString::from(format!("lit/icons/{name}.svg")))
        .size(px(size)).flex_shrink_0().text_color(gpui::rgb(color))
}
/// Platform-native checkbox visual. The embedded check glyph avoids
/// relying on external component assets which may be absent in our AssetSource.
/// Native GPUI click handling also dispatches Space/Enter when tab-focused.
pub fn neutral_checkbox(id:impl Into<ElementId>,checked:bool,enabled:bool,tip:SharedString,cx:&gpui::App)->Stateful<Div>{
    use gpui_component::ActiveTheme;
    let dark=cx.theme().mode.is_dark();
    let (base,selected,border,ink,disabled,hover,focus)=if dark{
        (0x25272A,0x44484E,0x777C84,0xF1F2F3,0xA4A8AF,0x53575D,0xBBC2CB)
    }else{
        (0xFFFFFF,0xE7E8EA,0x9CA1A8,0x303238,0x777C84,0xF0F1F2,0x60656D)
    };
    let control=div().id(id).size(px(20.)).flex_shrink_0().flex().items_center().justify_center()
        .rounded(px(4.)).border_1().border_color(rgb(border)).bg(rgb(if checked{selected}else{base}))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .children(checked.then(||state_icon("check",if enabled{ink}else{disabled},16.)));
    if enabled{control.tab_index(0).cursor_pointer().hover(|s|s.bg(rgb(hover))).focus(|s|s.border_color(rgb(focus)))}else{control}
}
/// A compact native action uses exactly one visible affordance: text for a
/// named action, or an icon for a toolbar action. Both retain the full tooltip
/// and keyboard focus. Never put both inside an action button.
pub fn action(
    id: impl Into<ElementId>,
    name: &'static str,
    label: crate::i18n::ActionText,
    show_label: bool,
) -> Stateful<Div> {
    let tip = label.full.clone();
    let selected = label.selected;
    let label = label.label;
    let base = div().id(id).tab_index(0)
        .h(px(CONTROL_HEIGHT)).min_w(px(CONTROL_HEIGHT))
        .flex().items_center().justify_center().gap_1().px_2()
        .rounded_md().cursor_pointer().text_sm().text_color(rgb(INK))
        .when(selected,|el|el.bg(rgb(SELECTED)))
        .hover(|s| s.bg(rgb(HOVER)))
        .focus(|s| s.border_1().border_color(rgb(ACCENT)).bg(rgb(ACCENT_HOVER)))
        .tooltip(move |window,cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx));
    if show_label { base.child(label) } else { base.child(icon(name, MUTED, 17.)) }
}
/// Tree disclosure and selection are separate sibling hit targets. The
/// caret never paints its own hover/fill; the owning row paints that state.
pub(super) const TREE_ROW_HEIGHT:f32=26.;
pub(super) const TREE_CARET_WIDTH:f32=20.;
pub(super) fn tree_caret(id:impl Into<ElementId>,open:bool,color:u32,tip:SharedString)->Stateful<Div>{
    div().id(id).w(px(TREE_CARET_WIDTH)).h_full().flex_shrink_0().tab_index(0)
        .flex().items_center().justify_center().cursor_pointer()
        // Native GPUI assigns focus on mouse-down unless default is
        // prevented before its bubble handler. Click routing is separate;
        // leave the keyboard Tab/Enter/Space path and a neutral underline.
        .capture_any_mouse_down(|event,window,_|{
            if event.button==gpui::MouseButton::Left{window.blur();window.prevent_default();}
        })
        .focus(|s|s.border_b_1().border_color(rgb(MUTED)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(icon(if open{"chevron-down"}else{"chevron-right"},color,14.))
}
pub(super) fn tree_row_shell(active:bool)->Div{
    div().h(px(TREE_ROW_HEIGHT)).w_full().min_w_0().flex_shrink_0()
        .flex().items_center().overflow_hidden().cursor_pointer().text_color(rgb(INK))
        .bg(rgb(if active{SELECTED}else{SIDEBAR}))
        .hover(move|s|s.bg(rgb(if active{SELECTED}else{HOVER})))
}
/// Selection/hover belongs to the full row, not a blue focus rectangle
/// on its title child. Mouse selection retains its neutral row fill. Keyboard
/// focus is still distinguishable by text decoration without adding geometry.
pub(super) fn tree_row_focus(row:Stateful<Div>)->Stateful<Div>{
    row.capture_any_mouse_down(|event,window,_|{
        if event.button==gpui::MouseButton::Left{window.blur();window.prevent_default();}
    }).focus(|s|s.underline())
}
pub(super) fn tree_row_body(id:impl Into<ElementId>)->Stateful<Div>{
    tree_row_focus(div().id(id).tab_index(0).h_full().flex_1().min_w_0()
        .flex().items_center().gap_1().pr_1().cursor_pointer().text_sm())
}
/// A sidebar section header is itself a single keyboard-operable disclosure;
/// actions like Add/Reset are separate siblings, never nested click handlers.
pub(super) fn section_title(id:impl Into<ElementId>,label:crate::i18n::ActionText,open:bool,show_tooltip:bool)->Stateful<Div>{
    let tip=label.full;
    tree_row_focus(div().id(id).tab_index(0).h_full().flex_1().min_w_0().flex().items_center().gap_1()
        .cursor_pointer().text_sm().text_color(rgb(INK))
        .hover(|s|s.bg(rgb(HOVER))))
        // The library root has a native context menu of its own; no delayed
        // tooltip may cover that actual interaction.
        .when(show_tooltip,|d|d.tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)))
        .child(div().w(px(TREE_CARET_WIDTH)).h_full().flex_shrink_0().flex().items_center().justify_center()
            .child(icon(if open{"chevron-down"}else{"chevron-right"},MUTED,14.)))
        .child(div().flex_1().min_w_0().truncate().child(label.label))
}
/// Bordered, text-only actions for an owned dialog's content/footer.
pub fn dialog_button(id: impl Into<ElementId>, label: crate::i18n::ActionText) -> Stateful<Div> {
    crate::button(id, label).h(px(CONTROL_HEIGHT)).min_w(px(64.))
        .flex_shrink_0().flex().items_center().justify_center().px_3().py_0()
}
/// An icon-only field companion matches a GPUI Medium Input's 32px height.
/// It intentionally remains distinct from unbordered 28px toolbar actions.
pub fn dialog_field_icon(id: impl Into<ElementId>, name: &'static str, label: crate::i18n::ActionText) -> Stateful<Div> {
    // action() already supplies the identical hover style. GPUI permits
    // only one hover registration on a div.
    action(id,name,label,false).size(px(32.)).flex_shrink_0().px_0()
        .border_1().border_color(rgb(LINE)).bg(rgb(SURFACE))
}

/// Compact conversation controls share the same embedded icon system as the
/// literature workbench. The full localized action remains the tooltip; enabled
/// controls can be activated with mouse or the standard GPUI keyboard click.
/// Call sites must not attach a click callback to a disabled control.
pub fn chat_action(
    id: impl Into<ElementId>,
    name: &'static str,
    label: crate::i18n::ActionText,
    enabled: bool,
) -> Stateful<Div> {
    let tip = label.full;
    let selected = label.selected;
    let control = div().id(id)
        .size(px(34.)).flex_shrink_0().flex().items_center().justify_center()
        .rounded_md().border_1().border_color(rgb(SURFACE))
        .tooltip(move |window,cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(icon(name, if enabled { INK } else { 0xB6B6B6 }, 19.))
        .when(selected && enabled, |el| el.bg(rgb(0xE8E8E8)));
    if enabled {
        control.tab_index(0).cursor_pointer()
            .hover(|s| s.bg(rgb(0xF1F1F1)))
            .focus(|s| s.border_color(rgb(ACCENT)).bg(rgb(ACCENT_HOVER)))
    } else { control }
}

/// Distinguishes send/stop from inconspicuous secondary actions without adding
/// another heading or long button label to the composer.
pub fn chat_primary_action(
    id: impl Into<ElementId>,
    name: &'static str,
    label: crate::i18n::ActionText,
    enabled: bool,
) -> Stateful<Div> {
    let tip = label.full;
    let control = div().id(id)
        .size(px(34.)).flex_shrink_0().flex().items_center().justify_center()
        .rounded_full().border_1()
        .border_color(rgb(if enabled { 0x242424 } else { 0xDFDFDF }))
        .bg(rgb(if enabled { 0x242424 } else { 0xDFDFDF }))
        .tooltip(move |window,cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(icon(name, if enabled { SURFACE } else { 0x999999 }, 19.));
    if enabled {
        control.tab_index(0).cursor_pointer()
            .hover(|s| s.bg(rgb(0x444444)))
            .focus(|s| s.border_color(rgb(ACCENT)).bg(rgb(0x444444)))
    } else { control }
}

/// Icon-only top-level destination tab. Preserve the full localized tooltip,
/// selected state and keyboard focus without a duplicate visible caption.
pub fn nav_action(
    id: impl Into<ElementId>,
    name: &'static str,
    label: crate::i18n::ActionText,
) -> Stateful<Div> {
    let tip = label.full;
    let selected = label.selected;
    let foreground = crate::native_theme::workbench_nav_ink_key(selected);
    div().id(id).tab_index(0).w(px(56.)).h(px(52.)).flex_shrink_0()
        .flex().flex_col().items_center().justify_center().gap_1()
        .rounded_lg().border_1().border_color(rgb(SIDEBAR))
        .text_xs().text_color(rgb(foreground)).cursor_pointer()
        .when(selected, |el| el.bg(crate::native_theme::workbench_nav_active()))
        .hover(move|s| s.bg(crate::native_theme::workbench_nav_hover(selected)))
        .focus(|s| s.border_color(rgb(ACCENT)).bg(rgb(ACCENT_HOVER)))
        .tooltip(move |window,cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(icon(name, foreground, 20.))
}

pub fn section_label(label: impl Into<SharedString>) -> Div {
    div().px_2().pt_3().pb_1().text_xs().font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED)).child(label.into())
}
pub fn divider() -> Div { div().h(px(1.)).bg(rgb(LINE)).w_full().flex_shrink_0() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owned_dialog_action_and_field_companion_have_fixed_geometry() {
        let label=crate::i18n::data("Apply");
        let mut action=dialog_button("dialog-geometry-action",label.clone());
        let mut field=dialog_field_icon("dialog-geometry-field","folder",label);
        assert_eq!(action.style().size.height,Some(px(CONTROL_HEIGHT).into()));
        assert_eq!(field.style().size.height,Some(px(32.).into()));
        assert_eq!(field.style().size.width,Some(px(32.).into()));
        assert_eq!(action.style().align_items,Some(gpui::AlignItems::Center));
        assert_eq!(field.style().align_items,Some(gpui::AlignItems::Center));
    }
    #[test]
    fn normal_glyphs_are_monochrome_and_contrast_remains() {
        assert_eq!(glyph_color(ACCENT),INK);
        assert_eq!(glyph_color(MUTED),MUTED);
        assert_eq!(glyph_color(SURFACE),SURFACE);
        assert_eq!(glyph_color(0x278757),0x278757);
        assert_eq!(glyph_color(DANGER),DANGER);
        assert_eq!(glyph_color(WARN),WARN);
        let agent=include_str!("design/icons/agent.svg");
        assert!(agent.contains("<rect")&&agent.contains("currentColor"));
        assert!(!agent.contains("M12 3.5 14.7 9"));
    }
    #[test]
    fn shared_native_command_glyphs_are_exact_webview_assets(){
        // Byte identity is stronger than path/name or visual similarity.
        // Native-only reader, annotation, model-add and window icons are
        // deliberately not substituted by the shared command assets.
        macro_rules! same {
            ($($name:literal),+ $(,)?) => {$(
                let path=concat!("lit/icons/",$name,".svg");
                let embedded=gpui::AssetSource::load(&DesignAssets,path).unwrap().unwrap();
                let canonical=include_bytes!(concat!("../../../ui/webview/static/icons/",$name,".svg"));
                assert_eq!(embedded.as_ref(),&canonical[..],"{path}");
            )+};
        }
        same!("add","agent-coordinator","agent-executor","agent-researcher",
            "agent-reviewer","agent-verifier","agent-writer","agent","app-mark",
            "at-sign","attachment","bell-off","bell","chat","check","chevron-down",
            "chevron-right","clock","close","code-file","compose","copy","document",
            "folder","grid","highlight","info","library","list","lit-unit","mic",
            "more","note","pdf","quick-assistant","refresh","region","research",
            "search","send","settings","shield","stop","trash");
        use sha2::{Digest,Sha256};
        for (name,sha) in [
            ("bell","4c14c1666090e9b42637173ed853f85d8ef4c37d9809c6955b23a15a6f980ab2"),
            ("copy","5ea997512e0f55795f7b4919df90fda23f1e83ba266420f49918250545f20268"),
            ("refresh","a0e44f7133d7f13d7909dbf1afeff7cb4dd920e328e2ea7ecc5d0f996402ad00"),
            ("trash","ef779d758367c1a7facc67644f3ce9f83b3fac05179f310dd8506f5b5cd99220"),
        ]{
            let path=format!("lit/icons/{name}.svg");
            let embedded=gpui::AssetSource::load(&DesignAssets,&path).unwrap().unwrap();
            assert_eq!(format!("{:x}",Sha256::digest(embedded.as_ref())),sha,"confirmed {name}");
        }
    }
    #[test]
    fn icon_bundle_is_unique_embedded_vector_only() {
        let mut seen = std::collections::BTreeSet::new();
        for (path,bytes) in ASSETS {
            assert!(seen.insert(*path));
            assert!(path.starts_with("lit/icons/") && path.ends_with(".svg"));
            let text=std::str::from_utf8(bytes).unwrap();
            // Only the confirmed original Quick Assistant avatar is 40x40.
            // Bind the exception to the exact canonical WebView asset bytes;
            // all other glyphs, including the shared chart, stay 24x24.
            let expected_viewbox=if *path=="lit/icons/quick-assistant.svg"{
                let canonical=include_bytes!("../../../ui/webview/static/icons/quick-assistant.svg");
                assert_eq!(*bytes,&canonical[..],"{path}");
                "viewBox=\"0 0 40 40\""
            }else{"viewBox=\"0 0 24 24\""};
            assert!(text.contains(expected_viewbox) && !text.contains("<script") && !text.contains("href="),"{path}");
        }
        assert!(ASSETS.len()>=58);
        let conversational = ["chat", "compose", "sidebar", "send", "stop",
            "history", "disconnect", "popout", "copy", "download", "upload",
            "message", "agent", "panel-left", "panel-right", "app-mark", "research"];
        for name in conversational {
            let path = format!("lit/icons/{name}.svg");
            let bytes = DesignAssets.load(&path).unwrap().expect("embedded conversation icon");
            let svg = std::str::from_utf8(&bytes).unwrap();
            assert!(svg.contains("stroke-width=\"1.7\""));
            assert!(svg.contains("currentColor"));
        }
        assert!(DesignAssets.load("../../etc/passwd").unwrap().is_none());
    }
}
