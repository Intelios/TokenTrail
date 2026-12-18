//! A row's trend: one glowing line in the model's colour, stretched across
//! its cell.

use rune::{Color, El, LineCap, Path, Shape, canvas};

use crate::theme;

const VW: f32 = 100.0;
const VH: f32 = 22.0;

pub fn view(points: &[i64], color: Color) -> El {
    let max = points.iter().copied().max().unwrap_or(0).max(1) as f32;
    let n = points.len().max(2) - 1;
    let mut path = Path::new();
    for (i, v) in points.iter().enumerate() {
        let p = [i as f32 * VW / n as f32, 20.0 - *v as f32 / max * 18.0];
        path = if i == 0 { path.move_to(p) } else { path.line_to(p) };
    }
    theme::glow(
        canvas(Shape::new().stroke_path(&path, 1.6, LineCap::Round, color).view_box(VW, VH)).w_full().h(20.0),
        color,
        3.0,
    )
}
