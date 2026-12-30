//! Width policy for right-aligned research message bubbles. Use actual
//! shaped text widths, not character counts; preserve an upper bound on
//! expensive measurement during transcript rendering.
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
        let width = bubble_width("短句\n科学研究🙂", 16.0, 663.0, |line| {
            match line {
                "短句" => 30.0,
                "科学研究🙂" => 79.7,
                _ => unreachable!(),
            }
        });
        assert_eq!(width, 114.0);
    }
    #[test]
    fn large_input_and_invalid_metrics_are_bounded_without_extra_work() {
        assert_eq!(bubble_width(&"x".repeat(10_000), 16.0, 663.0, |_| panic!("long line need not shape")),663.0);
        assert_eq!(bubble_width("hello",16.0,663.0, |_|f32::NAN),663.0);
        assert_eq!(bubble_width("very wide",16.0,663.0, |_|700.0),663.0);
        assert_eq!(bubble_width("short",16.0,60.0, |_|40.0),60.0);
    }
}
