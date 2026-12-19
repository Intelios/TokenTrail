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
/// The list beside the ring keeps within the ring's own height: eight rows fit;
/// beyond that the last row folds the smaller harnesses into "N others" (their
/// arcs stay on the ring and their names in the legend).
const LIST_GAP: f32 = 4.0;
const LIST_MAX: usize = 8;

/// The shortest arc a sliver of a share still draws: a dash past its gaps.
const MIN_SWEEP: f32 = GAP + 0.07;

/// Each share's sweep, closing the circle: every active harness gets an arc,
/// slivers the shortest one, and the rest share what is left in proportion.
fn sweeps(shares: &[f64]) -> Vec<f32> {
    let total: f64 = shares.iter().sum();
    if total <= 0.0 {
        return vec![0.0; shares.len()];
    }
    let raw: Vec<f32> = shares.iter().map(|s| (s / total) as f32 * TAU).collect();
    let floor = if shares.len() > 1 { MIN_SWEEP } else { 0.0 };
    let small: f32 = raw.iter().filter(|&&r| r < floor).map(|_| floor).sum();
    let rest: f32 = raw.iter().filter(|&&r| r >= floor).sum();
    let scale = if rest > 0.0 { (TAU - small) / rest } else { 1.0 };
    raw.iter().map(|&r| if r < floor { floor } else { r * scale }).collect()
}

pub fn view(sources: &[SourceShare], st: &crate::state::State) -> El {
    let shown: Vec<&SourceShare> = sources.iter().filter(|s| s.share > 0.0).collect();
    let gap = if shown.len() > 1 { GAP } else { 0.0 };
    let mut ring = el().key("ring").size(SIZE, SIZE);
    let mut a = -FRAC_PI_2;
    let sweeps = sweeps(&shown.iter().map(|s| s.share).collect::<Vec<_>>());
    for (s, sweep) in shown.iter().zip(sweeps) {
        let (from, to) = (a + gap / 2.0, a + sweep - gap / 2.0);
        a += sweep;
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

    let share_row = |key: String, label: String, value: String| {
        row()
            .key(key)
            .justify_between()
            .gap(12.0)
            .child(text(label).font(theme::CAPTION).color(theme::soft()).truncate())
            .child(text(value).font(theme::MONO).color(theme::text()))
    };
    let (named, others) = if shown.len() <= LIST_MAX { (shown.len(), &[][..]) } else { (LIST_MAX - 1, &shown[LIST_MAX - 1..]) };
    let mut list = col().gap(LIST_GAP).grow(1.0).children(shown[..named].iter().map(|s| {
        share_row(
            format!("share/{}", s.source),
            theme::source_label(&s.source).to_string(),
            format::share(st.counted(&format!("source/{}", s.source), s.share)),
        )
    }));
    if !others.is_empty() {
        let share: f64 = others.iter().map(|s| s.share).sum();
        list = list.child(share_row("share/others".into(), format!("{} others", others.len()), format::share(share)));
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_always_closes_and_slivers_still_show() {
        let shares = [0.56, 0.19, 0.11, 0.08, 0.05, 0.008, 0.002];
        let s = sweeps(&shares);
        assert!((s.iter().sum::<f32>() - TAU).abs() < 1e-4);
        assert!(s.iter().all(|&x| x >= MIN_SWEEP - 1e-6));
        assert!(s[0] > s[1] && s[1] > s[2]);
        assert_eq!(sweeps(&[1.0]), vec![TAU]);
    }
}
