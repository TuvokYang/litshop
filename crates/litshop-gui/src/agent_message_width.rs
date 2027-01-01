//! Responsive width and semantic alignment for research message bubbles. Use actual
//! shaped text widths, not character counts; preserve an upper bound on
//! expensive measurement during transcript rendering.
/// Presentation origin is separate from execution/authorization. A
/// historical task instruction does not prove who authored it (owner or
/// coordinator); a provider response is never rendered as human input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MessageOrigin {
    ConversationUser,
    TaskInstruction,
    ApiResponse,
}
impl MessageOrigin {
    pub(super) const fn max_fraction(self) -> f32 {
        match self {
            Self::ConversationUser => 0.85,
            Self::TaskInstruction => 0.70,
            Self::ApiResponse => 0.90,
        }
    }
    pub(super) const fn anchors_right(self)->bool{matches!(self,Self::ConversationUser)}
    pub(super) const fn has_input_bubble(self) -> bool {
        !matches!(self, Self::ApiResponse)
    }
    pub(super) fn cap_for_column(self, available: f32, column_max: f32) -> f32 {
        available.max(0.).min(column_max.max(0.)) * self.max_fraction()
    }
}
/// The chat is not an authorization dialog. Preserve ordinary Markdown,
/// indentation, emoji and line breaks while escaping spoofing controls.
pub(super) fn transcript_visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' && chars.peek() == Some(&'\n') {
            continue;
        }
        if c != '\n'
            && c != '\t'
            && (c.is_control()
                || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "\\u{{{:04X}}}", c as u32);
        } else {
            out.push(c);
        }
    }
    out
}
const MAX_SHAPED_LINE_BYTES: usize = 512;
const MAX_SHAPED_MESSAGE_BYTES: usize = 4096;

/// `measure` returns the unwrapped pixel width of one complete logical
/// line, using the exact font and font size with which it will be drawn.
pub(super) fn bubble_width(
    text: &str,
    horizontal_padding: f32,
    max_width: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> f32 {
    let max_width = max_width.max(0.0);
    let padding = horizontal_padding.max(0.0) * 2.0;
    let mut natural = 0.0_f32;
    let mut total = 0;
    for line in text.lines() {
        total += line.len();
        if line.len() > MAX_SHAPED_LINE_BYTES || total > MAX_SHAPED_MESSAGE_BYTES {
            return max_width;
        }
        let width = measure(line);
        // Fail wide, rather than collapsing on an unavailable font metric.
        if !width.is_finite() || width < 0.0 {
            return max_width;
        }
        natural = natural.max(width);
        if natural + padding + 2.0 >= max_width {
            return max_width;
        }
    }
    // The two-pixel allowance avoids wrapping due to font/raster rounding,
    // while keeping a one-line short message naturally sized.
    (natural.ceil() + padding + 2.0).max(72.0).min(max_width)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_user_bubbles_anchor_right(){
        assert!(MessageOrigin::ConversationUser.anchors_right());
        assert!(!MessageOrigin::TaskInstruction.anchors_right());
        assert!(!MessageOrigin::ApiResponse.anchors_right());
    }
    #[test]
    fn origin_caps_track_the_real_conversation_column_in_narrow_and_wide_windows() {
        for available in [240.0_f32, 390., 580., 780., 1100.] {
            let actual = available.min(780.);
            assert!(
                (MessageOrigin::ConversationUser.cap_for_column(available, 780.) - actual * 0.85)
                    .abs()
                    < 0.001
            );
            assert!(
                (MessageOrigin::TaskInstruction.cap_for_column(available, 780.) - actual * 0.70)
                    .abs()
                    < 0.001
            );
            assert!(
                (MessageOrigin::ApiResponse.cap_for_column(available, 780.) - actual * 0.90).abs()
                    < 0.001
            );
        }
        assert!(MessageOrigin::ConversationUser.has_input_bubble());
        assert!(MessageOrigin::TaskInstruction.has_input_bubble());
        assert!(!MessageOrigin::ApiResponse.has_input_bubble());
    }
    #[test]
    fn transcript_preserves_code_newlines_and_escapes_only_unsafe_controls() {
        assert_eq!(transcript_visible("代码\r\n  a\tb\n👩‍🔬"), "代码\n  a\tb\n👩‍🔬");
        assert_eq!(transcript_visible("a\u{202e}b"), "a\\u{202E}b");
    }
    #[test]
    fn wide_ascii_glyphs_fit_with_actual_measurement() {
        let width = bubble_width("QUEUE-HOLD", 16.0, 663.0, |line| {
            assert_eq!(line, "QUEUE-HOLD");
            101.3
        });
        assert_eq!(width, 136.0);
        assert!(width - 32.0 >= 101.3);
    }
    #[test]
    fn multiline_unicode_uses_longest_shaped_line() {
        let width = bubble_width("短句\n科学研究🙂", 16.0, 663.0, |line| match line {
            "短句" => 30.0,
            "科学研究🙂" => 79.7,
            _ => unreachable!(),
        });
        assert_eq!(width, 114.0);
    }
    #[test]
    fn large_input_and_invalid_metrics_are_bounded_without_extra_work() {
        assert_eq!(
            bubble_width(&"x".repeat(10_000), 16.0, 663.0, |_| panic!(
                "long line need not shape"
            )),
            663.0
        );
        assert_eq!(bubble_width("hello", 16.0, 663.0, |_| f32::NAN), 663.0);
        assert_eq!(bubble_width("very wide", 16.0, 663.0, |_| 700.0), 663.0);
        assert_eq!(bubble_width("short", 16.0, 60.0, |_| 40.0), 60.0);
    }
}
