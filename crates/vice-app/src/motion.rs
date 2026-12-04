//! Motion policy for the workbench. Motion shows where something came from and
//! where it went, never for its own sake. Every curve is non-linear, durations
//! stay in the 120–220 ms band, and GPUI finishes instantly when the system asks
//! for reduced motion.
//!
//! - Enter: fast start, long deceleration (emphasized decelerate).
//! - Exit: slow start, quick finish (emphasized accelerate).
//!
//! Panels rise and fade in by a few pixels; nothing scales or bounces.

#[cfg(test)]
use gpui_kit::base::motion::PresencePhase;
use gpui_kit::{
    AnyElement, App, Hsla, IntoElement, Pixels, Styled, Window,
    base::motion::{Easing, Presence, PresenceSample, Transition, TransitionId},
    px,
};
use std::time::Duration;

pub const ENTER_MS: u64 = 180;
pub const EXIT_MS: u64 = 130;
/// How far a surface rises while it appears.
pub const RISE: f32 = 6.;

/// Emphasized decelerate, the standard "arrive" curve.
pub fn enter_transition() -> Transition {
    Transition::new(Duration::from_millis(ENTER_MS)).easing(Easing::CubicBezier {
        x1: 0.05,
        y1: 0.7,
        x2: 0.1,
        y2: 1.0,
    })
}

/// Emphasized accelerate, the standard "leave" curve.
pub fn exit_transition() -> Transition {
    Transition::new(Duration::from_millis(EXIT_MS)).easing(Easing::CubicBezier {
        x1: 0.3,
        y1: 0.0,
        x2: 0.8,
        y2: 0.15,
    })
}

/// Fades and lifts an element as it first renders. Its layout box does not move,
/// so surrounding content and hit testing are unaffected.
pub fn reveal(
    id: impl Into<TransitionId>,
    element: impl IntoElement + Styled,
    rise: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let sample = Presence::new(id, true)
        .transition(enter_transition())
        .sample(window, cx);
    let progress = sample.progress;
    element
        .opacity(reveal_opacity(progress))
        .relative()
        .top(px(reveal_offset(rise, progress)))
        .into_any_element()
}

/// Starts at 20% opacity so the first frame is visible.
fn reveal_opacity(progress: f32) -> f32 {
    0.2 + 0.8 * progress
}

/// The remaining rise as the panel settles.
fn reveal_offset(rise: f32, progress: f32) -> f32 {
    rise * (1.0 - progress)
}

/// Samples a mount/unmount animation. When `present` turns false the sample keeps
/// `should_render` true until the exit curve finishes, so the caller can paint the
/// leaving element.
pub fn presence(
    id: impl Into<TransitionId>,
    present: bool,
    window: &mut Window,
    cx: &mut App,
) -> PresenceSample {
    Presence::new(id, present)
        .transition(if present {
            enter_transition()
        } else {
            exit_transition()
        })
        .sample(window, cx)
}

#[cfg(test)]
pub fn is_leaving(sample: PresenceSample) -> bool {
    sample.phase == PresencePhase::Exiting
}

/// The dim amount behind a modal, scaled by the panel's progress.
pub fn scrim(color: Hsla, progress: f32) -> Hsla {
    color.opacity(color.a * progress)
}

/// How far a leaving panel has settled, in pixels.
pub fn leaving_offset(sample: PresenceSample, rise: f32) -> Pixels {
    px(rise * (1.0 - sample.progress))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::motion::{MotionStatus, PresencePhase};

    fn sample(phase: PresencePhase, progress: f32) -> PresenceSample {
        PresenceSample {
            phase,
            progress,
            status: MotionStatus::Running,
        }
    }

    #[test]
    fn reveal_fades_in_and_rises_into_place() {
        assert_eq!(reveal_opacity(0.0), 0.2);
        assert_eq!(reveal_opacity(1.0), 1.0);
        assert_eq!(reveal_offset(6.0, 0.0), 6.0);
        assert_eq!(reveal_offset(6.0, 1.0), 0.0);
        assert_eq!(reveal_offset(6.0, 0.25), 4.5);
    }

    #[test]
    fn only_exiting_samples_count_as_leaving() {
        assert!(is_leaving(sample(PresencePhase::Exiting, 0.5)));
        for phase in [
            PresencePhase::Entering,
            PresencePhase::Present,
            PresencePhase::Absent,
        ] {
            assert!(!is_leaving(sample(phase, 0.5)));
        }
    }

    #[test]
    fn the_scrim_scales_its_alpha_by_progress() {
        let color: Hsla = gpui_kit::rgb(0xff0000).into();
        assert_eq!(scrim(color, 0.25).a, 0.25);
        assert_eq!(scrim(color, 0.0).a, 0.0);
    }

    #[test]
    fn leaving_panels_settle_back_to_their_slot() {
        assert_eq!(
            leaving_offset(sample(PresencePhase::Exiting, 0.25), 6.0),
            px(4.5)
        );
        assert_eq!(
            leaving_offset(sample(PresencePhase::Exiting, 1.0), 6.0),
            px(0.)
        );
    }
}
