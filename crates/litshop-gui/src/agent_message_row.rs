//! Shared transcript text/structured-body layout for chat and task history.
//! The semantic origin controls width and anchoring, not tool grants.
use super::{
    CHAT_COLUMN_WIDTH,
    message_width::{self, MessageOrigin},
};
use gpui::{Div, SharedString, Window, div, prelude::*, px};
use crate::native_theme::rgb;

pub(super) use message_width::MessageOrigin as Origin;

/// The flex row is the actual conversation-column width; the relative
/// max_width follows that row on resize, including sidebar/artifact docks.
/// Shape with the same font and size as the drawn content; the fixed px
/// natural width is never the responsive cap.
pub(super) fn text(window: &Window, origin: Origin, text: &str) -> Div {
    let text = message_width::transcript_visible(text);
    let style = window.text_style();
    let font_size = window.rem_size();
    let bubble = origin.has_input_bubble();
    let padding = if bubble { f32::from(font_size) } else { 0. };
    let cap = origin.cap_for_column(CHAT_COLUMN_WIDTH, CHAT_COLUMN_WIDTH);
    let width = message_width::bubble_width(&text, padding, cap, |line| {
        if line.is_empty() {
            return 0.;
        }
        let shape = window.text_system().shape_line(
            SharedString::from(line.to_owned()),
            font_size,
            &[style.to_run(line.len())],
            None,
        );
        f32::from(shape.width)
    });
    let card = div()
        .min_w_0()
        .text_color(rgb(0x27272A))
        .font(style.font())
        .text_size(font_size)
        .flex_none()
        .w(px(width))
        .max_w(gpui::relative(origin.max_fraction()))
        .when(bubble, |d| {
            d.pl(px(padding))
                .pr(px(padding))
                .py_3()
                .rounded(px(18.))
                .bg(rgb(0xF0F1F2))
        })
        .child(text);
    div()
        .flex()
        .flex_none()
        .items_start()
        .when(origin.anchors_right(),|row|row.justify_end())
        .when(!origin.anchors_right(),|row|row.justify_start())
        .w_full()
        .min_w_0()
        .child(card)
}
/// Native report content needs an explicit measured pixel width on its
/// root as well as its wrapping text blocks. A percentage-only nested flex
/// wrapper collapsed to a single glyph at the actual 780px column.
pub(super) fn api_content(report: super::semantic_tool::Report, actual_column: f32) -> Div {
    let row = div().flex().flex_none().justify_start().w_full().min_w_0();
    if !actual_column.is_finite() || actual_column <= 0. {
        // Initial measurement repaints the next frame; never use a guessed
        // wide width while a narrow column is still being laid out.
        return row;
    }
    let width = MessageOrigin::ApiResponse.cap_for_column(actual_column, CHAT_COLUMN_WIDTH);
    row.child(
        report
            .render_transcript(width)
            .max_w(gpui::relative(MessageOrigin::ApiResponse.max_fraction())),
    )
}
