//! When you work: a dot per local weekday × hour, brighter where more tokens
//! went, the hottest ones glowing.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Color, El, col, row, text};

use crate::format;
use crate::shell::dot;
use crate::theme;

pub fn view(work: &[[i64; 24]; 7]) -> El {
    let mut h = DefaultHasher::new();
    work.hash(&mut h);
    rune::memo("overview/work_grid", h.finish(), || {
        let max = work.iter().flatten().copied().max().unwrap_or(0).max(1) as f32;
        let rows = (0..7).map(|d| {
            row()
                .key(format!("work/{d}"))
                .items_center()
                .gap(10.0)
                .child(text(format::weekday_short(d)).font(theme::MONO_XS).color(theme::axis()).w(26.0))
                .child(row().grow(1.0).justify_between().children((0..24).map(|h| {
                    let v = work[d][h] as f32 / max;
                    let o = if work[d][h] == 0 { 0.06 } else { 0.1 + 0.9 * v };
                    // Dim by colour: an `opacity` would draw each dot apart.
                    let cell = dot(7.0, Color::WHITE.alpha(o));
                    if o > 0.6 { theme::halo(cell, Color::WHITE.alpha(0.6 * o), 8.0) } else { cell }
                })))
        });
        let ticks = row()
            .justify_between()
            .pl(36.0)
            .mt(4.0)
            .children(["00", "06", "12", "18", "23"].map(|t| text(t).font(theme::MONO_XS).color(theme::axis())));
        col().gap(4.0).children(rows).child(ticks)
    })
}
