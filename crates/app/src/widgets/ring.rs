//! Harness shares as a glowing ring of brand-coloured arcs, the number of
//! active harnesses in its middle and the percentages beside it.

use std::f32::consts::{FRAC_PI_2, TAU};

use rune::{El, LineCap, Path, Shape, canvas, col, el, row, text};
use tt_core::pages::overview::SourceShare;

use crate::format;
use crate::theme;

const SIZE: f32 = 168.0;
const R: f32 = 64.0;
const STROKE: f32 = 7.0;
/// Room between arcs, so round caps don't run into each other.
const GAP: f32 = 0.16;

pub fn view(sources: &[SourceShare]) -> El {
    let shown: Vec<&SourceShare> = sources.iter().filter(|s| s.share >= 0.005).collect();
    let gap = if shown.len() > 1 { GAP } else { 0.0 };
    let mut ring = el().key("ring").size(SIZE, SIZE);
    let mut a = -FRAC_PI_2;
    for s in &shown {
        let sweep = s.share as f32 * TAU;
        let (from, to) = (a + gap / 2.0, a + sweep - gap / 2.0);
        a += sweep;
        if to <= from {
            continue;
        }
        let color = theme::source_color(&s.source);
        ring = ring.child(theme::glow(
            canvas(Shape::new().stroke_path(&arc(from, to), STROKE, LineCap::Round, color))
                .key(format!("ring/{}", s.source))
                .absolute(0.0, 0.0)
                .size(SIZE, SIZE),
            color.alpha(0.8),
            6.0,
        ));
    }
    ring = ring.child(
        col()
            .absolute(0.0, 0.0)
            .size(SIZE, SIZE)
            .center()
            .child(text(shown.len().to_string()).font(theme::RING_NUM).color(theme::bright()))
            .child(text("active").font(theme::LABEL).color(theme::dim()).mt(6.0)),
    );

    let list = col().gap(12.0).grow(1.0).children(shown.iter().map(|s| {
        row()
            .key(format!("share/{}", s.source))
            .justify_between()
            .gap(12.0)
            .child(text(theme::source_label(&s.source)).font(theme::CAPTION).color(theme::soft()).truncate())
            .child(text(format::percent(s.share)).font(theme::MONO).color(theme::text()))
    }));

    row().items_center().gap(32.0).child(ring).child(list)
}

fn arc(from: f32, to: f32) -> Path {
    let c = SIZE / 2.0;
    let steps = ((to - from) / 0.04).ceil().max(2.0) as usize;
    let mut p = Path::new();
    for k in 0..=steps {
        let t = from + (to - from) * k as f32 / steps as f32;
        let pt = [c + R * t.cos(), c + R * t.sin()];
        p = if k == 0 { p.move_to(pt) } else { p.line_to(pt) };
    }
    p
}
