//! The void mockups' small drawn glyphs, in place of chips and badges: the
//! leader's crown, the leaderboard's five kinds of move, a card's record
//! facts, its share ring and its achievement medallions. Paths are the
//! mockups' own SVG paths, drawn with `canvas` in the model's colour.

use std::f32::consts::{FRAC_PI_2, TAU};

use rune::{Color, El, LineCap, LineJoin, Path, Shape, StrokeStyle, canvas, col, el};

use crate::theme;

fn round() -> StrokeStyle {
    StrokeStyle::new().with_cap(LineCap::Round).with_join(LineJoin::Round)
}

fn dashed(dashes: [f32; 2]) -> StrokeStyle {
    round().with_dash_array(dashes)
}

fn disc(shape: Shape, c: [f32; 2], r: f32, color: Color) -> Shape {
    shape.fill_path(&Path::arc(c, r, 0.0, TAU).close(), color)
}

/// `shape`, laid out in a `vw`×`vh` view box and drawn `w`×`h` points.
fn glyph(shape: Shape, vw: f32, vh: f32, w: f32, h: f32) -> El {
    canvas(shape.view_box(vw, vh)).size(w, h)
}

/// The leader's crown, `w` points wide.
pub fn crown(color: Color, w: f32) -> El {
    let shape = Shape::new().fill_svg("M1 12h14l1-8.5-4.5 3L8 1 4.5 6.5 0 3.5z", color);
    theme::glow(glyph(shape, 16.0, 13.0, w, w * 13.0 / 16.0), color, 4.0)
}

/// A model whose maker has no logo: a hexagon with a dot in it.
pub fn model(color: Color, size: f32) -> El {
    let shape = Shape::new().stroke_svg_styled("M12 2.5 L20.2 7.25 V16.75 L12 21.5 L3.8 16.75 V7.25 Z", 2.0, &round(), color);
    glyph(disc(shape, [12.0, 12.0], 3.2, color), 24.0, 24.0, size, size)
}

/// What a leaderboard line tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Overtake,
    Up,
    Down,
    Record,
    Seen,
}

/// A leaderboard move, 28×16: `a` is the model that moved, `b` the one it
/// moved past (only the overtake draws it).
pub fn feed(kind: Move, a: Color, b: Color) -> El {
    let rule = |s: Shape| s.stroke_svg_styled("M1 8 H27", 1.0, &dashed([2.0, 2.0]), Color::WHITE.alpha(0.3));
    let shape = match kind {
        Move::Overtake => {
            let s = Shape::new().stroke_svg_styled("M3 12 Q13 -1 21 6", 1.4, &dashed([2.0, 2.5]), a.alpha(0.75));
            disc(disc(s, [13.0, 11.0], 3.0, b.alpha(0.7)), [22.0, 6.5], 3.6, a)
        }
        Move::Up => disc(rule(Shape::new()).stroke_svg("M14 15 V7", 1.4, LineCap::Round, a.alpha(0.45)), [14.0, 4.2], 3.4, a),
        Move::Down => {
            disc(rule(Shape::new()).stroke_svg("M14 1 V9", 1.4, LineCap::Round, a.alpha(0.35)), [14.0, 12.4], 3.0, a.alpha(0.55))
        }
        Move::Record => {
            let s = Shape::new().stroke_svg_styled("M1 13 L6 10 L10 12 L15 3.5 L19 9 L23 8 L27 10", 1.4, &round(), a.alpha(0.7));
            disc(disc(s, [15.0, 3.5], 2.8, a), [15.0, 3.5], 1.1, Color::WHITE)
        }
        Move::Seen => {
            let ring = Path::arc([14.0, 8.0], 6.6, 0.0, TAU).close();
            disc(Shape::new().stroke_path(&ring, 1.0, LineCap::Round, a.alpha(0.45)), [14.0, 8.0], 3.0, a)
        }
    };
    theme::glow(glyph(shape, 28.0, 16.0, 28.0, 16.0), a, 4.0)
}

/// Which record fact a card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    FirstRecorded,
    LastUsed,
    Streak,
    /// Whether it holds a Big 6 seat now: the dot sits above the line if so.
    Big6(bool),
    PeakDay,
    LongestChat,
}

/// A record fact's glyph, 28×16: a stroke and a dot in the model's colour.
pub fn fact(kind: Fact, color: Color) -> El {
    let (d, dot) = match kind {
        Fact::FirstRecorded => ("M3 8 H11", [16.0, 8.0]),
        Fact::LastUsed => ("M1 8 H20", [24.0, 8.0]),
        Fact::Streak => ("M2 12 Q8 12 10 8 T18 6", [22.0, 5.0]),
        Fact::Big6(seated) => ("M1 8 H27", [14.0, if seated { 4.0 } else { 12.0 }]),
        Fact::PeakDay => ("M1 13 L6 10 L10 12 L15 4 L19 9 L23 8 L27 10", [15.0, 4.0]),
        Fact::LongestChat => ("M2 3 H16 M2 8 H25 M2 13 H11", [17.0, 13.0]),
    };
    let shape = disc(Shape::new().stroke_svg_styled(d, 1.5, &round(), color), dot, 3.0, color);
    theme::glow(glyph(shape, 28.0, 16.0, 28.0, 16.0), color, 4.0)
}

/// A small ring, 34 points, filled clockwise from the top to `share`.
pub fn share_ring(share: f64, color: Color) -> El {
    let c = [17.0, 17.0];
    let track = Path::arc(c, 14.0, 0.0, TAU).close();
    let mut shape = Shape::new().stroke_path(&track, 3.0, LineCap::Round, Color::WHITE.alpha(0.08));
    let sweep = (share.clamp(0.0, 1.0) as f32) * TAU;
    if sweep > 0.01 {
        shape = shape.stroke_path(&Path::arc(c, 14.0, -FRAC_PI_2, -FRAC_PI_2 + sweep), 3.0, LineCap::Round, color);
    }
    theme::glow(glyph(shape, 34.0, 34.0, 34.0, 34.0), color, 5.0)
}

/// An Activity record's icon (or the night-owl crescent), 24-point grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityIcon {
    Peak,
    Bars,
    Calendar,
    Zap,
    Layers,
    Wrench,
    Clock,
    Moon,
}

pub fn activity(kind: ActivityIcon, color: Color, size: f32) -> El {
    let d = match kind {
        ActivityIcon::Peak => "m8 3 4 8 5-5 5 15H2L8 3z",
        ActivityIcon::Bars => "M18 20V10 M12 20V4 M6 20v-6",
        ActivityIcon::Calendar => "M4 5h16v16H4z M4 10h16 M8 3v4 M16 3v4",
        ActivityIcon::Zap => "M13 2 3 14h9l-1 8 10-12h-9l1-8z",
        ActivityIcon::Layers => "m12 2 10 5-10 5L2 7z M2 17l10 5 10-5 M2 12l10 5 10-5",
        ActivityIcon::Wrench => "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z",
        ActivityIcon::Clock => "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0 M12 6v6l4 2",
        ActivityIcon::Moon => "M20.5 14.5A8.5 8.5 0 1 1 9.5 3.5a7 7 0 0 0 11 11z",
    };
    let shape = Shape::new().stroke_svg_styled(d, 1.7, &round(), color);
    theme::glow(glyph(shape, 24.0, 24.0, size, size), color, size * 0.3)
}

/// An achievement's icon path (24-point grid) and colour, by kind and tier.
fn achievement_icon(kind: &str, tier: Option<&str>) -> (&'static str, u32) {
    const ORG: u32 = 0xff4d00;
    const CYN: u32 = 0x00c2c2;
    const ACD: u32 = 0xc8e600;
    const MAG: u32 = 0xff1f6f;
    const VIO: u32 = 0x7c5cff;
    const BLU: u32 = 0x3d8eff;
    const DIM: u32 = 0xa3a3a3;
    match kind {
        "peak_day" => ("m8 3 4 8 5-5 5 15H2L8 3z M4.14 15.08 9.5 13l2.5 3.5", ORG),
        "longest_streak" => (
            "M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.38-.5-2-1-3-1.072-2.143-.224-4.054 2-6 .5 2.5 2 4.9 4 6.5 2 1.6 3 3.5 3 5.5a7 7 0 1 1-14 0c0-1.153.433-2.294 1-3a2.5 2.5 0 0 0 2.5 2.5z",
            ACD,
        ),
        "multi_harness" => (
            "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z",
            BLU,
        ),
        "family_champion" => ("m2 4 3 12h14l3-12-6 7-4-7-4 7-6-7z M5 20h14", MAG),
        "token_milestone" => (
            "M18 20V10 M12 20V4 M6 20v-6",
            match tier {
                Some("100m") => CYN,
                Some("500m") => VIO,
                _ => ORG,
            },
        ),
        "big_spender" => (
            "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0 M16 8h-6a2 2 0 1 0 0 4h4a2 2 0 1 1 0 4H8 M12 6v12",
            match tier {
                Some("100") => DIM,
                Some("500") => CYN,
                _ => ORG,
            },
        ),
        "project_explorer" => (
            "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0 M2 12h20 M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z",
            VIO,
        ),
        _ => ("M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z", CYN),
    }
}

/// An achievement medallion: its icon in a soft halo of its colour, 72 points.
pub fn medallion(kind: &str, tier: Option<&str>) -> El {
    let (d, hex) = achievement_icon(kind, tier);
    let color = Color::srgb(hex);
    let icon = theme::glow(glyph(Shape::new().stroke_svg_styled(d, 1.6, &round(), color), 24.0, 24.0, 28.0, 28.0), color, 6.0);
    col()
        .size(72.0, 72.0)
        .center()
        .child(
            el().absolute(0.0, 0.0)
                .size(72.0, 72.0)
                .radius(36.0)
                .radial_gradient([0.5, 0.5], 36.0, [(0.0, color.alpha(0.19)), (0.68, Color::TRANSPARENT)]),
        )
        .child(icon)
}

/// What Settings' buttons draw beside their words, on a 14-point grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Merge,
    Rename,
    Split,
    Hide,
    Show,
    Folder,
    Group,
}

pub fn act(kind: Act, color: Color) -> El {
    const EYE: &str = "M1.5 7 C3 4.5 5 3.3 7 3.3 C9 3.3 11 4.5 12.5 7 C11 9.5 9 10.7 7 10.7 C5 10.7 3 9.5 1.5 7";
    let shape = Shape::new();
    let line = |shape: Shape, d: &str| shape.stroke_svg_styled(d, 1.3, &round(), color);
    let shape = match kind {
        Act::Merge => line(shape, "M1.5 3 H4 C6.5 3 6 7 8.5 7 H12.5 M1.5 11 H4 C6.5 11 6 7 8.5 7 M10.3 4.8 L12.5 7 L10.3 9.2"),
        Act::Rename => line(shape, "M9 2.5 L11.5 5 L5 11.5 L2 12 L2.5 9 Z"),
        Act::Split => line(shape, "M7 1.5 V12.5 M4.5 4.5 L2 7 L4.5 9.5 M9.5 4.5 L12 7 L9.5 9.5"),
        Act::Hide => line(line(shape, EYE), "M2.5 12 L11.5 2"),
        Act::Show => line(shape, EYE).stroke_path(&Path::arc([7.0, 7.0], 1.4, 0.0, TAU).close(), 1.3, LineCap::Round, color),
        Act::Folder => line(shape, "M1.5 11.5 V3 H5.5 L7 4.8 H12.5 V11.5 Z"),
        Act::Group => line(shape, "M3 4.5 H11 M3 9.5 H11 M5 2.5 L3 4.5 L5 6.5 M9 7.5 L11 9.5 L9 11.5"),
    };
    glyph(shape, 14.0, 14.0, 14.0, 14.0)
}

/// The cross that takes a row out, 11 points.
pub fn cross(color: Color) -> El {
    glyph(Shape::new().stroke_svg_styled("M2.5 2.5 L9.5 9.5 M9.5 2.5 L2.5 9.5", 1.5, &round(), color), 12.0, 12.0, 11.0, 11.0)
}

/// The tick in a ticked box, 9 points.
pub fn tick(color: Color) -> El {
    glyph(Shape::new().stroke_svg_styled("M1.5 4.8 L3.6 6.8 L7.5 2.2", 1.7, &round(), color), 9.0, 9.0, 9.0, 9.0)
}

/// "More this way", 12 points.
pub fn chevron(color: Color) -> El {
    glyph(Shape::new().stroke_svg_styled("M4.5 2.5 L8 6 L4.5 9.5", 1.4, &round(), color), 12.0, 12.0, 12.0, 12.0)
}

/// Names running together into one: a curve from the middle of each `row`-high
/// line to the middle of them all, `w` wide, in each name's colour.
pub fn beams(colors: &[Color], row: f32, w: f32) -> El {
    let h = colors.len() as f32 * row;
    let mut shape = Shape::new();
    for (i, &color) in colors.iter().enumerate() {
        let y = (i as f32 + 0.5) * row;
        let d = format!("M4 {y} C{} {y} {} {m} {} {m}", w * 0.56, w * 0.4, w - 6.0, m = h / 2.0);
        shape = shape.stroke_svg(&d, 2.0, LineCap::Round, color);
    }
    glyph(shape, w, h, w, h)
}
