//! Every curve the app moves on, in one place.
//!
//! TT1 moved on CSS and ECharts tweens with ease-out curves: fast away, soft
//! landing. A spring starts from rest, so it spends its first frames barely
//! moving, which reads as a lag between input and answer. Everything that
//! answers the user here is a timed tween on TT1's curves, kept short;
//! hover answers land at once or glide for a few frames.

use rune::{Curve, Easing, Spring};

/// TT1's `.up` curve (`app.css`): most of the travel in the first third.
pub const EASE_OUT: Easing = Easing::cubic(0.2, 0.7, 0.3, 1.0);
/// ECharts' `cubicOut`, which TT1's charts animated on.
pub const CUBIC_OUT: Easing = Easing::cubic(0.33, 1.0, 0.68, 1.0);

/// A page's sections rising in (TT1: 0.55 s).
pub const RISE: Curve = Curve::tween(0.42, EASE_OUT);
/// Between one section's rise and the next.
pub const RISE_STAGGER: f32 = 0.04;
/// A chart's bars growing from the baseline (TT1: 0.7 s on cubicOut).
pub const GROW: Curve = Curve::tween(0.5, CUBIC_OUT);
/// The longest left-to-right sweep of a chart's bars, first to last.
pub const GROW_SPREAD: f32 = 0.25;
/// The hover band gliding to the pointer's column
/// (TT1's band: 0.32 s on cubicOut).
pub const GLIDE: Curve = Curve::tween(0.16, CUBIC_OUT);
/// A hovered bar lighting up, and going out, where it stands.
pub const LIGHT: Curve = Curve::tween(0.12, CUBIC_OUT);
/// A tooltip fading in. What it says and where it sits change at once.
pub const TIP_IN: Curve = Curve::tween(0.1, CUBIC_OUT);
/// The nav's lit bar growing under a word or gliding to the next one.
pub const NAV: Curve = Curve::tween(0.3, EASE_OUT);
/// A nav word's colour (colours move on springs only).
pub const NAV_COLOR: Spring = Spring::new(0.22, 0.0);
