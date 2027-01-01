//! A single selected-tab position in logical tab coordinates. Scroll offset,
//! viewport bounds and paint geometry belong to the UI, not to this clock.
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(180);
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub position: f32,
    pub moving: bool,
}
#[derive(Clone, Copy, Debug)]
struct Motion {
    from: f32,
    to: f32,
    started: Instant,
}
impl Motion {
    fn sample(self, now: Instant) -> Sample {
        let t = (now.saturating_duration_since(self.started).as_secs_f32()
            / DURATION.as_secs_f32()).clamp(0., 1.);
        Sample { position: self.from + (self.to-self.from)*t, moving: t < 1. }
    }
}
#[derive(Default)]
pub(super) struct Transition {
    order: Vec<String>,
    current: Option<usize>,
    motion: Option<Motion>,
}
impl Transition {
    pub fn sample(&mut self, order: &[String], selected: Option<usize>, now: Instant) -> Option<Sample> {
        let Some(target) = selected.filter(|i| *i < order.len()) else {
            self.current = None;
            self.motion = None;
            self.order = order.to_vec();
            return None;
        };
        // Appending another document preserves all earlier coordinates. A
        // removal/reorder does not; snap rather than traverse a stale slot.
        let stable_order = order.starts_with(&self.order);
        if !stable_order { self.motion = None; }
        let prior = self.current.filter(|i| stable_order && *i < self.order.len());
        if let Some(prior) = prior {
            if prior != target {
                let from = self.motion.map_or(prior as f32, |m| m.sample(now).position);
                self.motion = ((from-target as f32).abs() > f32::EPSILON).then_some(Motion {
                    from, to: target as f32, started: now,
                });
            }
        } else { self.motion = None; }
        self.current = Some(target);
        if self.order != order { self.order = order.to_vec(); }
        let result = self.motion.map_or(Sample { position: target as f32, moving: false }, |m| m.sample(now));
        if !result.moving { self.motion = None; }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn keys(values: &[&str]) -> Vec<String> { values.iter().map(|x| x.to_string()).collect() }
    #[test]
    fn reader_tab_motion_is_single_linear_and_only_on_actual_selection_change() {
        let mut t = Transition::default();
        let now = Instant::now();
        let order = keys(&["a", "b", "c"]);
        assert_eq!(t.sample(&order, Some(0), now), Some(Sample {position:0., moving:false}));
        assert_eq!(t.sample(&order, Some(2), now), Some(Sample {position:0., moving:true}));
        assert_eq!(t.sample(&order, Some(2), now + DURATION/2), Some(Sample {position:1., moving:true}));
        assert_eq!(t.sample(&order, Some(2), now + DURATION), Some(Sample {position:2., moving:false}));
        assert_eq!(t.sample(&order, Some(2), now + DURATION*2), Some(Sample {position:2., moving:false}));
    }
    #[test]
    fn rapid_retarget_moves_from_one_current_position_and_appended_tab_preserves_origin() {
        let mut t = Transition::default();
        let now = Instant::now();
        let mut order = keys(&["a", "b"]);
        t.sample(&order, Some(0), now);
        order.push("c".into());
        t.sample(&order, Some(2), now);
        let half = now + DURATION/2;
        assert_eq!(t.sample(&order, Some(0), half), Some(Sample {position:1., moving:true}));
        assert_eq!(t.sample(&order, Some(0), half + DURATION/2), Some(Sample {position:0.5, moving:true}));
        assert_eq!(t.sample(&order, Some(0), half + DURATION), Some(Sample {position:0., moving:false}));
    }
    #[test]
    fn close_reorder_and_library_roundtrip_snap_without_stale_selection() {
        let mut t = Transition::default();
        let now = Instant::now();
        let original = keys(&["a", "b", "c"]);
        t.sample(&original, Some(0), now);
        t.sample(&original, Some(2), now);
        let half = now + DURATION/2;
        let closed = keys(&["b", "c"]);
        assert_eq!(t.sample(&closed, Some(1), half), Some(Sample {position:1., moving:false}));
        assert_eq!(t.sample(&closed, None, half), None);
        assert_eq!(t.sample(&closed, Some(0), half), Some(Sample {position:0., moving:false}));
        assert_eq!(t.sample(&[], None, half), None);
    }
}
