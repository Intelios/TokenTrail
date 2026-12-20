//! A row's last 90 days as a miniature of the app's daily columns: a slim
//! bar a day in the model's colour, scaled to its own busiest day. A day
//! with no usage leaves a faint dot on the baseline, so the whole stretch
//! reads even for a model gone quiet, and the past dims a little so the eye
//! lands on now. One canvas a row: a hundred rows are a hundred shapes.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Color, El, Shape, canvas};

use crate::theme;

/// The canvas's units: a slot a day, `SLOT` wide.
const SLOT: f32 = 10.0;
/// A bar's share of its slot.
const BAR: f32 = 7.0;
const VH: f32 = 24.0;
/// The shortest bar a day with any usage draws.
const MIN_H: f32 = 3.0;
/// How bright the oldest day is next to today.
const PAST: f32 = 0.5;

pub const HEIGHT: f32 = 26.0;
/// It stops widening here, so a wide window doesn't stretch days into slabs.
pub const MAX_W: f32 = 280.0;

pub fn view(key: &str, days: &[i64], color: Color) -> El {
    let mut h = DefaultHasher::new();
    days.hash(&mut h);
    [color.r, color.g, color.b, color.a].map(f32::to_bits).hash(&mut h);
    rune::memo(format!("spark/{key}"), h.finish(), || {
        let n = days.len().max(1);
        // Square-root scale: a single heavy day doesn't flatten the rest of the
        // rhythm into the baseline.
        let max = days.iter().copied().max().unwrap_or(0).max(1) as f32;
        let mut shape = Shape::new();
        for (d, &v) in days.iter().enumerate() {
            let x = d as f32 * SLOT + (SLOT - BAR) / 2.0;
            let age = PAST + (1.0 - PAST) * d as f32 / (n - 1).max(1) as f32;
            shape = if v > 0 {
                let h = MIN_H + (VH - MIN_H) * (v as f32 / max).sqrt();
                shape.rounded_rect_corners([x, VH - h, BAR, h], [1.5, 1.5, 0.0, 0.0], color.alpha(age))
            } else {
                shape.rect([x, VH - 1.6, BAR, 1.6], Color::WHITE.alpha(0.09))
            };
        }
        theme::glow(
            canvas(shape.view_box(n as f32 * SLOT, VH)).w_full().max_w(MAX_W).h(HEIGHT),
            color.alpha(0.6),
            5.0,
        )
    })
}
