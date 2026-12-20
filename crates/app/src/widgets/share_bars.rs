//! The top six by the page's measure: a rank tile, the logo and name (a crown on the
//! leader), a glowing bar of its share of the leader, the figure and its share
//! of the whole.

use rune::{Align, Anim, Color, Cursor, El, Transition, col, el, row, text};
use tt_core::logos::Brand;

use crate::motion;
use crate::state::State;
use crate::theme;
use crate::widgets::{glyphs, logos};
use crate::widgets::marks::{self, Tints};

/// One bar: the model, its value under the measure, that value as shown
/// (counting, just after a measure switch) and in full for the hover.
pub struct Bar<'a> {
    pub model: &'a str,
    pub logo: Option<Brand>,
    pub value: f64,
    pub label: String,
    pub exact: String,
}

const ROW: f32 = 26.0;
const GAP: f32 = 12.0;
/// A bar's thickness.
const BAR: f32 = 16.0;
/// How tall six bars stand; the leaderboard beside them matches it.
pub const HEIGHT: f32 = 6.0 * ROW + 5.0 * GAP;

/// `roomy` is whether the window has the width for full-size names.
pub fn view(bars: &[Bar], total: f64, tints: &Tints, hover: Option<&str>, roomy: bool) -> El {
    let (name_font, name_w) = if roomy { (theme::BAR_NAME, 220.0) } else { (theme::BODY, 188.0) };
    let top = bars.first().map(|b| b.value).unwrap_or(0.0).max(f64::MIN_POSITIVE);
    col().key("share").w_full().gap(GAP).children(bars.iter().enumerate().map(|(i, b)| {
        let (family, rank) = tints.of(b.model);
        let color = theme::family_color(family, rank);
        let mut name = row()
            .w(name_w)
            .items_center()
            .gap(8.0)
            .child(logos::mark(b.logo, color, logos::SMALL))
            .child(text(b.model.to_string()).font(name_font).color(theme::text()).truncate());
        if i == 0 {
            name = name.child(glyphs::crown(color, 12.0));
        }
        let share = (b.value / top).clamp(0.0, 1.0) as f32;
        let fill = marks::family_fill(el(), family, rank)
            .key(format!("share/{}/fill", b.model))
            .h(BAR)
            .radius(BAR / 2.0)
            .w_frac(share)
            // The smallest share is still a whole round end.
            .min_w(BAR)
            .drop_shadow(0.0, 0.0, 18.0, color.alpha(0.6));
        let pct = if total > 0.0 { format!("{}%", (b.value / total * 100.0).round() as i64) } else { "—".into() };
        let model = b.model.to_string();
        let hovered = model.clone();
        let mut track = el()
            .key(format!("share/{}/track", b.model))
            .grow(1.0)
            .h(BAR)
            .radius(BAR / 2.0)
            .fill(Color::WHITE.alpha(0.04))
            .child(fill);
        // The hovered bar gives its figure in full, frosted, centred over the
        // track like TT1's, wherever its fill ends.
        if hover == Some(b.model) {
            track = track.child(
                el().key(format!("share/{}/tip", b.model))
                    .absolute_frac(0.5, 0.0)
                    .ml(-75.0)
                    .mt(-34.0)
                    .w(150.0)
                    .center()
                    .transition(Transition::opacity())
                    .transition_motion(motion::TIP_IN, Anim::INSTANT)
                    .child(
                        text(b.exact.clone())
                            .font(theme::MONO_SM)
                            .color(theme::bright())
                            .px(10.0)
                            .py(5.0)
                            .radius(10.0)
                            .fill(Color::srgba(0x0e0e0ed1))
                            .backdrop_blur(12.0)
                            .drop_shadow(0.0, 0.0, 24.0, Color::BLACK.alpha(0.9)),
                    ),
            );
        }
        row()
            // Keyed by name, so a measure switch slides bars into their new order.
            .key(format!("share/{}", b.model))
            .w_full()
            .h(ROW)
            .items_center()
            .gap(12.0)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.open_card(model.clone()))
            .on_hover_change(move |s: &mut State, inside, _tx| {
                if inside {
                    s.models.share_hover = Some(hovered.clone());
                } else if s.models.share_hover.as_deref() == Some(hovered.as_str()) {
                    s.models.share_hover = None;
                }
            })
            .child(marks::rank_tile_lg(i + 1, family, rank))
            .child(name)
            .child(track)
            // Mid-count a figure can run long (tokens falling to dollars pass
            // through the billions); a soft shade keeps it legible over the bar.
            .child(
                text(b.label.clone())
                    .font(theme::MONO_LEAD)
                    .color(theme::bright())
                    .w(68.0)
                    .align(Align::End)
                    .drop_shadow(0.0, 0.0, 8.0, Color::BLACK),
            )
            .child(text(pct).font(theme::MONO).color(theme::soft()).w(34.0).align(Align::End))
    }))
}
