//! One selected-tab position in logical tab coordinates. Retargeting belongs
//! to render; only actual canvas paint may advance the visible animation clock.
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(220);
// A lost frame or an expensive whole-reader layout must not consume the
// entire visible transition. At normal display rates this cap has no effect;
// after a long stall it deliberately takes more wall time to show movement.
const MAX_PAINT_STEP: Duration = Duration::from_millis(40);
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub position: f32,
    pub moving: bool,
}
#[derive(Clone, Copy, Debug)]
struct Motion {
    from: f32,
    to: f32,
    last_paint: Option<Instant>,
    elapsed: Duration,
}
impl Motion {
    fn paint(&mut self, now: Instant) -> Sample {
        if let Some(last) = self.last_paint {
            self.elapsed = (self.elapsed + now.saturating_duration_since(last).min(MAX_PAINT_STEP)).min(DURATION);
        }
        // First paint establishes time zero, even if the reader's layout or
        // background open consumed seconds after the render declaration.
        self.last_paint = Some(now);
        let t = self.elapsed.as_secs_f32() / DURATION.as_secs_f32();
        Sample { position: self.from + (self.to-self.from)*t, moving: self.elapsed < DURATION }
    }
}
#[derive(Default)]
pub(super) struct Transition {
    order: Vec<String>,
    current: Option<usize>,
    motion: Option<Motion>,
    last_painted: Option<f32>,
}
impl Transition {
    /// Record an actual selected tab. Rendering again (even due to a frame
    /// request) never advances the animation or recreates its origin.
    pub fn retarget(&mut self, order: &[String], selected: Option<usize>) {
        let Some(target) = selected.filter(|i| *i < order.len()) else {
            self.current = None;
            self.motion = None;
            self.last_painted = None;
            self.order = order.to_vec();
            return;
        };
        // Appending another document preserves all earlier coordinates. A
        // removal/reorder does not; snap rather than traverse a stale slot.
        let stable_order = order.starts_with(&self.order);
        if !stable_order {
            self.motion = None;
            self.last_painted = None;
        }
        let prior = self.current.filter(|i| stable_order && *i < self.order.len());
        if let Some(prior) = prior {
            if prior != target {
                // Rapid retargeting starts at the actually painted position,
                // not a future wall-clock estimate that was never displayed.
                self.motion = self.last_painted.filter(|from|(*from-target as f32).abs()>f32::EPSILON)
                    .map(|from| Motion {from,to:target as f32,last_paint:None,elapsed:Duration::ZERO});
            }
        } else { self.motion = None; }
        self.current = Some(target);
        if self.order != order { self.order = order.to_vec(); }
    }
    /// Called by the actual GPUI canvas paint callback, never by root render.
    pub fn paint(&mut self, now: Instant) -> Option<Sample> {
        let target = self.current?;
        let result = self.motion.as_mut().map_or(Sample {position:target as f32,moving:false},|m|m.paint(now));
        self.last_painted = Some(result.position);
        if !result.moving { self.motion = None; }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn keys(values: &[&str]) -> Vec<String> { values.iter().map(|x| x.to_string()).collect() }
    fn sample(position:f32,moving:bool)->Option<Sample>{Some(Sample{position,moving})}
    fn near(actual:f32,expected:f32){assert!((actual-expected).abs()<0.0001,"{actual} != {expected}");}
    #[test]
    fn reader_tab_motion_is_single_linear_and_only_on_actual_selection_change() {
        let mut t = Transition::default();
        let now = Instant::now();
        let order = keys(&["a", "b", "c"]);
        t.retarget(&order,Some(0));assert_eq!(t.paint(now),sample(0.,false));
        t.retarget(&order,Some(2));assert_eq!(t.paint(now),sample(0.,true));
        // Normal frame cadence consumes exact real elapsed time, no cap.
        for i in 1..=11 {
            t.retarget(&order,Some(2)); // each retained view rerender
            let p=t.paint(now+Duration::from_millis(i*20)).unwrap();
            near(p.position,2.*i as f32/11.);assert_eq!(p.moving,i<11);
        }
        assert_eq!(t.paint(now+DURATION*2),sample(2.,false));
    }
    #[test]
    fn first_actual_paint_starts_at_origin_despite_render_delay_and_lost_frames() {
        let mut t=Transition::default();let now=Instant::now();let order=keys(&["a","b","c"]);
        t.retarget(&order,Some(0));assert_eq!(t.paint(now),sample(0.,false));
        t.retarget(&order,Some(2));
        let delayed=now+Duration::from_secs(3);
        // Render-time delay does not consume the first visible frame.
        assert_eq!(t.paint(delayed),sample(0.,true));
        // Actual paints 500ms apart still show multiple linearly spaced
        // intermediate positions, not an old->new jump after a stall.
        let mut previous=0.;
        for i in 1..=6 {
            t.retarget(&order,Some(2));
            let p=t.paint(delayed+Duration::from_millis(i*500)).unwrap();
            let expected=2.*(i as f32*40./220.).min(1.);
            near(p.position,expected);assert!(p.position>previous);
            assert_eq!(p.moving,i<6);previous=p.position;
        }
    }
    #[test]
    fn rapid_retarget_moves_from_last_painted_position_and_append_preserves_origin() {
        let mut t = Transition::default();
        let now = Instant::now();
        let mut order = keys(&["a", "b"]);
        t.retarget(&order,Some(0));t.paint(now);
        order.push("c".into());t.retarget(&order,Some(2));t.paint(now);
        let painted=t.paint(now+Duration::from_millis(20)).unwrap().position;
        // No frame advanced during this long gap; retarget cannot jump to
        // an extrapolated location that the user has not actually seen.
        t.retarget(&order,Some(0));
        let later=now+Duration::from_secs(2);
        assert_eq!(t.paint(later),sample(painted,true));
        let next=t.paint(later+Duration::from_millis(20)).unwrap();
        near(next.position,painted*200./220.);
        assert!(next.moving);
    }
    #[test]
    fn close_reorder_and_library_roundtrip_snap_without_stale_selection() {
        let mut t = Transition::default();
        let now = Instant::now();
        let original = keys(&["a", "b", "c"]);
        t.retarget(&original,Some(0));t.paint(now);
        t.retarget(&original,Some(2));t.paint(now);
        let later=now+Duration::from_millis(20);
        let closed=keys(&["b", "c"]);
        t.retarget(&closed,Some(1));assert_eq!(t.paint(later),sample(1.,false));
        t.retarget(&closed,None);assert_eq!(t.paint(later),None);
        t.retarget(&closed,Some(0));assert_eq!(t.paint(later),sample(0.,false));
        t.retarget(&[],None);assert_eq!(t.paint(later),None);
    }
}
