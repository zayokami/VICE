//! Motion policy for the workbench. Motion shows where something came from and
//! where it went, never for its own sake. Every curve is non-linear, durations
//! stay in the 120–220 ms band, and GPUI finishes instantly when the system asks
//! for reduced motion.
//!
//! - Enter: fast start, long deceleration (emphasized decelerate).
//! - Exit: slow start, quick finish (emphasized accelerate).
//!
//! Panels rise and fade in by a few pixels; nothing scales or bounces.

use gpui_kit::{
    AnyElement, App, Hsla, IntoElement, Pixels, Styled, Window,
    base::motion::{Easing, Presence, PresencePhase, PresenceSample, Transition, TransitionId},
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
        .opacity(0.2 + 0.8 * progress)
        .relative()
        .top(px(rise * (1.0 - progress)))
        .into_any_element()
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
