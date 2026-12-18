//! The top six by the page's measure: a rank tile, the name (a crown on the
//! leader), a glowing bar of its share of the leader, the figure and its share
//! of the whole.

use rune::{Align, Color, Cursor, El, col, el, row, text};

use crate::state::State;
use crate::theme;
use crate::widgets::glyphs;
use crate::widgets::marks::{self, Tints};

/// One bar: the model, its value under the measure and that value as shown.
pub struct Bar<'a> {
    pub model: &'a str,
    pub value: f64,
    pub label: String,
}

pub fn view(bars: &[Bar], total: f64, tints: &Tints) -> El {
    let top = bars.first().map(|b| b.value).unwrap_or(0.0).max(f64::MIN_POSITIVE);
    col().key("share").w_full().gap(13.0).children(bars.iter().enumerate().map(|(i, b)| {
        let (family, rank) = tints.of(b.model);
        let color = theme::family_color(family, rank);
        let mut name = row()
            .w(148.0)
            .items_center()
            .gap(6.0)
            .child(text(b.model.to_string()).font(theme::BODY).color(theme::text()).truncate());
        if i == 0 {
            name = name.child(glyphs::crown(color, 12.0));
        }
        let share = (b.value / top).clamp(0.0, 1.0) as f32;
        let fill = marks::family_fill(el(), family, rank)
            .key(format!("share/{}/fill", b.model))
            .h(10.0)
            .radius(5.0)
            .w_frac(share.max(0.02))
            .drop_shadow(0.0, 0.0, 16.0, color.alpha(0.6));
        let pct = if total > 0.0 { format!("{}%", (b.value / total * 100.0).round() as i64) } else { "—".into() };
        let model = b.model.to_string();
        row()
            // Keyed by name, so a measure switch slides bars into their new order.
            .key(format!("share/{}", b.model))
            .w_full()
            .items_center()
            .gap(12.0)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.open_card(model.clone()))
            .child(marks::rank_tile(i + 1, family, rank))
            .child(name)
            .child(el().grow(1.0).h(10.0).radius(5.0).fill(Color::WHITE.alpha(0.04)).child(fill))
            .child(text(b.label.clone()).font(theme::MONO).color(theme::text()).w(56.0).align(Align::End))
            .child(text(pct).font(theme::MONO_SM).color(theme::dim()).w(30.0).align(Align::End))
    }))
}
