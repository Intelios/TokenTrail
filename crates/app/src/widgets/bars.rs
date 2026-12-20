//! Top models: a name, its tokens, and a glowing bar in its maker's colour
//! fading out to the right.

use std::f32::consts::PI;

use rune::{Color, El, col, el, row, text};
use tt_core::pages::overview::ModelShare;

use crate::format;
use crate::theme;

pub fn view(models: &[ModelShare], s: &crate::state::State) -> El {
    let max = models.iter().map(|m| m.tokens).max().unwrap_or(0).max(1) as f32;
    col().gap(10.0).children(models.iter().enumerate().map(|(rank, m)| {
        let mut stops: Vec<(f32, Color)> = Vec::new();
        let brand = theme::family_stops(m.family, rank);
        let k = brand.len().max(1);
        for (i, c) in brand.iter().enumerate() {
            stops.push((0.6 * i as f32 / (k.max(2) - 1) as f32, *c));
        }
        stops.push((1.0, Color::TRANSPARENT));
        let glow_color = theme::family_color(m.family, rank);
        let model = m.model.clone();
        col()
            .key(format!("model/{}", m.model))
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .on_press(move |s: &mut crate::state::State| s.open_card(model.clone()))
            .child(
                row()
                    .justify_between()
                    .gap(12.0)
                    .child(text(m.model.clone()).font(theme::BODY).color(theme::text()).truncate())
                    .child(
                        text(format::tokens(s.counted(&format!("model/{}", m.model), m.tokens as f64).round() as i64))
                            .font(theme::MONO)
                            .color(theme::figure()),
                    ),
            )
            .child(theme::glow(
                el().key(format!("model/{}/bar", m.model))
                    .mt(6.0)
                    .h(3.0)
                    .radius(3.0)
                    .w_frac((m.tokens as f32 / max).clamp(0.02, 1.0))
                    .linear_gradient(PI / 2.0, stops),
                glow_color.alpha(0.6),
                12.0,
            ))
    }))
}
