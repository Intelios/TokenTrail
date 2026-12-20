//! Model logos, beside a model's name: its maker's mark from WackCore, or a
//! small hexagon in the model's own colour when nobody's name is in it.

use std::sync::LazyLock;

use rune::{Color, El, Icon, icon};
use tt_core::logos::{Brand, Ground};

use crate::theme;
use crate::widgets::glyphs;

/// Beside a name in a list.
pub const SMALL: f32 = 16.0;

/// Every logo as Rune draws it, in `Brand`'s own order. Rune keeps what it
/// has drawn by the icon's address, so they live in one place for good.
static ICONS: LazyLock<Vec<Icon>> =
    LazyLock::new(|| Brand::ALL.iter().map(|b| Icon::svg(b.name(), b.svg(Ground::Dark))).collect());

/// The mark for a model, `size` points square. `color` is the model's, for
/// the hexagon; a plain black or white logo takes the text's.
pub fn mark(logo: Option<Brand>, color: Color, size: f32) -> El {
    match logo {
        Some(brand) => icon(&ICONS[brand as usize], size).color(theme::text()),
        None => glyphs::model(color, size),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brand_finds_its_own_icon() {
        for (i, brand) in Brand::ALL.into_iter().enumerate() {
            assert_eq!(brand as usize, i, "{}", brand.name());
            assert_eq!(ICONS[brand as usize].name, brand.name());
            assert!(ICONS[brand as usize].view_box().is_some(), "{}", brand.name());
        }
    }

    #[test]
    fn the_licence_shipped_is_the_one_the_logos_came_with() {
        assert_eq!(include_str!("../../assets/LICENSE.lobe-icons").replace("\r\n", "\n"), tt_core::logos::LICENSE.replace("\r\n", "\n"));
    }
}
