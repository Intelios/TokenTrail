//! Small marks shared by the model pages: a family's fill, the rank tile and
//! a harness's capsule.

use std::collections::HashMap;
use std::f32::consts::PI;

use rune::{Color, El, TextStyle, col, el, row, text};
use tt_core::families;

use crate::format;
use crate::theme;

/// Fills `el` with a family's brand colour, or its gradient (Gemini's sweep).
pub fn family_fill(el: El, family: &str, rank: usize) -> El {
    let stops = theme::family_stops(family, rank);
    if stops.len() == 1 {
        return el.fill(stops[0]);
    }
    let n = (stops.len() - 1) as f32;
    el.linear_gradient(PI / 2.0, stops.iter().enumerate().map(|(i, c)| (i as f32 / n, *c)).collect::<Vec<_>>())
}

/// How models are coloured across a page: by family, with unbranded models
/// taking the palette by their rank in the page's token order, so a model
/// keeps its colour wherever it appears.
pub struct Tints<'a> {
    rank: HashMap<&'a str, usize>,
}

impl<'a> Tints<'a> {
    pub fn new(models: impl IntoIterator<Item = &'a str>) -> Self {
        Tints { rank: models.into_iter().enumerate().map(|(i, m)| (m, i)).collect() }
    }

    /// The model's family and the rank its colour is picked by.
    pub fn of(&self, model: &str) -> (&'static str, usize) {
        (families::family_for(model), self.rank.get(model).copied().unwrap_or(0))
    }

    pub fn color(&self, model: &str) -> Color {
        let (f, r) = self.of(model);
        theme::family_color(f, r)
    }

    pub fn text(&self, model: &str) -> Color {
        let (f, r) = self.of(model);
        theme::family_text(f, r)
    }
}

/// A rank in a small rounded tile of the model's colour, glowing.
pub fn rank_tile(n: usize, family: &str, rank: usize) -> El {
    tile(n, family, rank, 22.0, theme::RANK)
}

/// The larger tile that leads one of the top six bars.
pub fn rank_tile_lg(n: usize, family: &str, rank: usize) -> El {
    tile(n, family, rank, 26.0, theme::RANK_LG)
}

fn tile(n: usize, family: &str, rank: usize, size: f32, font: TextStyle) -> El {
    let color = theme::family_color(family, rank);
    family_fill(el(), family, rank)
        .size(size, size)
        .radius(size * 0.32)
        .drop_shadow(0.0, 0.0, 14.0, color.alpha(0.55))
        .child(
            col()
                .absolute(0.0, 0.0)
                .size(size, size)
                .center()
                .child(text(n.to_string()).font(font).color(theme::ink_on(color))),
        )
}

/// A harness with its share of a model: a glowing dot, its name in its colour
/// and the share, on a tint of that colour.
pub fn capsule(source: &str, share: Option<f64>) -> El {
    let color = theme::source_color(source);
    let dot = if source == "antigravity" {
        let [a, b, c] = theme::gemini_stops();
        el().linear_gradient(PI / 2.0, [(0.0, a), (0.5, b), (1.0, c)])
    } else {
        el().fill(color)
    };
    let mut cap = row()
        .items_center()
        .gap(6.0)
        .pl(7.0)
        .pr(9.0)
        .py(4.0)
        .radius(999.0)
        .fill(color.alpha(0.15))
        .child(theme::glow(dot.size(6.0, 6.0).radius(3.0), color, 8.0))
        .child(text(theme::source_label(source)).font(theme::CAPSULE).color(theme::source_text(source)));
    if let Some(share) = share {
        cap = cap.child(text(format::share(share)).font(theme::MONO_XXS).color(theme::source_text(source).alpha(0.75)));
    }
    cap
}

/// A model on a tint of its family's colour, with its family's dot: the
/// Projects table's and a project card's capsule.
pub fn model_capsule(model: &str, tints: &Tints<'_>) -> El {
    let (family, rank) = tints.of(model);
    let color = theme::family_color(family, rank);
    row()
        .items_center()
        .gap(6.0)
        .pl(7.0)
        .pr(9.0)
        .py(4.0)
        .radius(999.0)
        .fill(color.alpha(0.15))
        .child(theme::glow(family_fill(el(), family, rank).size(6.0, 6.0).radius(3.0), color, 8.0))
        .child(text(model.to_string()).font(theme::CAPSULE).color(theme::family_text(family, rank)))
}
