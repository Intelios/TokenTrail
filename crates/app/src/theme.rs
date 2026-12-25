//! The void design tokens: OLED black, grey text steps, glows, and the
//! brand-locked maker colours every harness and model family wears.

use rune::{Color, El, TextStyle};

pub fn bg() -> Color { Color::BLACK }
/// Primary text.
pub fn text() -> Color { Color::srgb(0xe6e6e6) }
/// Headline numerals and the active nav word.
pub fn bright() -> Color { Color::WHITE }
/// Labels and captions.
pub fn dim() -> Color { Color::srgb(0x8a8a8a) }
/// Inactive nav words.
pub fn mute() -> Color { Color::srgb(0x7d7d7d) }
/// Secondary values in lists.
pub fn soft() -> Color { Color::srgb(0xb5b5b5) }
/// Mono figures beside names.
pub fn figure() -> Color { Color::srgb(0x9a9a9a) }
/// Axis labels.
pub fn axis() -> Color { Color::srgb(0x808080) }
/// The "synced" dot.
pub fn live() -> Color { Color::srgb(0x7cf0b4) }

// Type scale from the mockups (Geist, Geist Mono).
pub const BRAND: TextStyle = TextStyle::new(15.0, 500.0).tracking(-0.15);
pub const NAV: TextStyle = TextStyle::new(14.0, 400.0);
pub const NAV_SM: TextStyle = TextStyle::new(13.0, 400.0);
pub const HERO: TextStyle = TextStyle::new(132.0, 200.0).lh(121.0).tracking(-7.26).features("'tnum' 1");
pub const HERO_UNIT: TextStyle = TextStyle::new(52.0, 300.0);
pub const STAT: TextStyle = TextStyle::new(38.0, 300.0).lh(38.0).tracking(-1.14).features("'tnum' 1");
pub const LABEL: TextStyle = TextStyle::new(12.0, 400.0);
pub const CAPTION: TextStyle = TextStyle::new(13.0, 400.0);
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0);
pub const TIP_NUM: TextStyle = TextStyle::new(28.0, 300.0).lh(28.0).tracking(-0.56).features("'tnum' 1");
pub const RING_NUM: TextStyle = TextStyle::new(44.0, 200.0).lh(44.0);
pub const MONO: TextStyle = TextStyle::new(13.0, 400.0).mono();
pub const MONO_SM: TextStyle = TextStyle::new(12.0, 400.0).mono();
pub const MONO_XS: TextStyle = TextStyle::new(11.0, 400.0).mono();
/// A page's lowercase title ("models").
pub const TITLE: TextStyle = TextStyle::new(52.0, 200.0).lh(52.0).tracking(-2.34);
/// A short stat whose value is a name.
pub const NAME_STAT: TextStyle = TextStyle::new(22.0, 400.0).lh(24.0).tracking(-0.44);
/// A short stat's figure.
pub const SMALL_STAT: TextStyle = TextStyle::new(22.0, 300.0).lh(24.0).features("'tnum' 1");
/// A model card's tokens: the page's hero numeral, smaller than Overview's.
pub const CARD_HERO: TextStyle = TextStyle::new(68.0, 200.0).lh(62.0).tracking(-3.4).features("'tnum' 1");
pub const CARD_UNIT: TextStyle = TextStyle::new(30.0, 300.0);
/// A model card's other headline figures.
pub const CARD_STAT: TextStyle = TextStyle::new(28.0, 300.0).lh(28.0).features("'tnum' 1");
/// Activity's leading streak numeral and its "days" unit.
pub const ACT_LEAD: TextStyle = TextStyle::new(68.0, 200.0).lh(61.0).tracking(-3.4).features("'tnum' 1");
pub const ACT_LEAD_UNIT: TextStyle = TextStyle::new(30.0, 300.0);
/// A peak day's big token numeral, unit, and rank.
pub const PEAK_NUM: TextStyle = TextStyle::new(50.0, 200.0).lh(50.0).tracking(-2.25).features("'tnum' 1");
pub const PEAK_UNIT: TextStyle = TextStyle::new(22.0, 300.0);
pub const PEAK_RANK: TextStyle = TextStyle::new(24.0, 200.0).lh(24.0).features("'tnum' 1");
/// A personal record's figure and unit.
pub const RECORD_VALUE: TextStyle = TextStyle::new(30.0, 300.0).lh(30.0).tracking(-0.6).features("'tnum' 1");
pub const RECORD_UNIT: TextStyle = TextStyle::new(15.0, 400.0);
/// A card's name: the title style, with the model's colour beside it.
pub const CARD_TITLE: TextStyle = TextStyle::new(64.0, 200.0).lh(64.0).tracking(-2.88);
/// What Settings has open, by name.
pub const PANE_TITLE: TextStyle = TextStyle::new(38.0, 200.0).lh(44.0).tracking(-1.33);
/// The name a merge will show.
pub const PANE_NAME: TextStyle = TextStyle::new(16.0, 500.0).tracking(-0.16);
/// What a button that commits says.
pub const COMMIT: TextStyle = TextStyle::new(13.0, 500.0);
/// The rank in a tile.
pub const RANK: TextStyle = TextStyle::new(12.0, 600.0).mono();
/// The rank in one of the top six's larger tiles.
pub const RANK_LG: TextStyle = TextStyle::new(14.0, 600.0).mono();
/// The measure a table is sorted by stands out in its column.
pub const MONO_LEAD: TextStyle = TextStyle::new(15.0, 500.0).lh(18.0).mono();
/// A small table's lead figure.
pub const MONO_CELL: TextStyle = TextStyle::new(14.0, 500.0).lh(17.0).mono();
pub const CAPSULE: TextStyle = TextStyle::new(11.0, 500.0);
/// A project's name in its table row.
pub const ROW_NAME: TextStyle = TextStyle::new(13.5, 500.0).lh(16.0);
/// A stack tag: a word, no chip.
pub const TAG: TextStyle = TextStyle::new(11.0, 400.0);
/// A headline stat whose value is a name (the top project), beside figures.
pub const STAT_NAME: TextStyle = TextStyle::new(28.0, 300.0).lh(28.0).tracking(-0.3);
/// The Models page's leaders, beside `STAT` figures.
pub const LEAD_NAME: TextStyle = TextStyle::new(32.0, 300.0).lh(38.0).tracking(-0.64);
/// A name beside one of the Models page's top six bars.
pub const BAR_NAME: TextStyle = TextStyle::new(15.0, 400.0);
/// A seat's rank beside its lane on Trends.
pub const SEAT_RANK: TextStyle = TextStyle::new(20.0, 200.0).lh(20.0);
/// A model's name inside its seat run.
pub const SEAT_NAME: TextStyle = TextStyle::new(12.0, 600.0);
pub const MONO_XXS: TextStyle = TextStyle::new(10.0, 400.0).mono();
/// A soft green for gains (an overtake's lead).
pub fn gain() -> Color { Color::srgb(0x8fe8bc) }

/// The page's side margin.
pub const GUTTER: f32 = 56.0;

/// A soft glow of `color` around a solid box (a dot, a tile, a bar), worked out
/// in the box's own draw, so it costs next to nothing. A box that is see-through
/// anywhere, or anything that isn't a box, needs `glow`.
pub fn halo(el: El, color: Color, blur: f32) -> El {
    el.shadow(0.0, blur, color)
}

/// A soft glow of `color` around whatever `el` draws (lines, shapes, fading
/// bars). It follows every pixel drawn, at the price of a picture of its own and
/// its blur passes for each `el`, again on every frame it moves: give many
/// shapes one between them, and solid boxes a `halo`.
pub fn glow(el: El, color: Color, blur: f32) -> El {
    el.drop_shadow(0.0, 0.0, blur, color)
}

/// Gemini's sparkle sweep, shared by the Gemini family and Antigravity.
pub fn gemini_stops() -> [Color; 3] {
    [Color::srgb(0x4796e3), Color::srgb(0x9177c7), Color::srgb(0xca6673)]
}

/// A harness's brand colour (flat; Antigravity takes Gemini's middle stop).
pub fn source_color(source: &str) -> Color {
    Color::srgb(match source {
        "claude_code" => 0xd97757,
        "codex" => 0x10a37f,
        "zcode" => 0x7c5cff,
        "antigravity" => 0x9177c7,
        "opencode" => 0xff1f6f,
        "gemini" => 0x4796e3,
        "devin" => 0x5e6ad2,
        "deepseek_harness" => 0x4d6bfe,
        "vibe" => 0xcc5500,
        "wackchatter" => 0xc2ee4a,
        "wackcode" => 0x00c2c2,
        "workbuddy" => 0x2edb74,
        "grok_build" => 0xe8e8e8,
        _ => 0x8a8578,
    })
}

/// A harness's display name, lowercase as the void UI writes it.
pub fn source_label(source: &str) -> &'static str {
    match source {
        "claude_code" => "claude code",
        "codex" => "codex",
        "zcode" => "zcode",
        "antigravity" => "antigravity",
        "opencode" => "opencode",
        "gemini" => "gemini cli",
        "devin" => "devin cli",
        "deepseek_harness" => "deepseek harness",
        "vibe" => "vibe",
        "wackchatter" => "wackchatter",
        "wackcode" => "wackcode",
        "workbuddy" => "workbuddy",
        "grok_build" => "grok build",
        _ => "other",
    }
}

/// Unbranded models cycle TokenTrail's own accents by rank.
const MODEL_PALETTE: [u32; 6] = [0x00c2c2, 0xc8e600, 0xff1f6f, 0x7c5cff, 0x8a8578, 0x4a473e];

/// The stops a model family's fills run through: its maker's brand colour
/// (Gemini's sweep). Ink brands are inverted for a black ground.
pub fn family_stops(family: &str, rank: usize) -> Vec<Color> {
    let flat = |hex: u32| vec![Color::srgb(hex)];
    match family {
        "Claude" => flat(0xd97757),
        "GPT" => flat(0x10a37f),
        "Gemini" => gemini_stops().to_vec(),
        "DeepSeek" => flat(0x4d6bfe),
        "Meta" => flat(0x0064e0),
        "Mistral" => flat(0xcc5500),
        "Kimi" => flat(0x007cff),
        "Qwen" => flat(0x615ced),
        "GLM" => flat(0x6e6a5e),
        "Grok" => flat(0xe8e8e8),
        "MiMo" => flat(0xff6900),
        "SWE" => flat(0x5e6ad2),
        "Minimax" | "MiniMax" => flat(0xff3763),
        "Hunyuan" => flat(0x0052d9),
        "Ergo" => flat(0xff6200),
        _ => flat(MODEL_PALETTE[rank % MODEL_PALETTE.len()]),
    }
}

/// One colour for a family where a gradient can't go (a glow, a dot).
pub fn family_color(family: &str, rank: usize) -> Color {
    let stops = family_stops(family, rank);
    stops[stops.len() / 2]
}

/// A family's colour lightened for text on black (names read in their maker's
/// colour without going dark); ink brands lighten more.
pub fn family_text(family: &str, rank: usize) -> Color {
    let c = family_color(family, rank);
    c.mix(Color::WHITE, if c.luminance() < 0.15 { 0.4 } else { 0.15 })
}

/// The colour a figure drawn on `fill` reads in: black on bright fills, white
/// on ink ones.
pub fn ink_on(fill: Color) -> Color {
    if fill.luminance() < 0.15 { Color::WHITE } else { Color::BLACK }
}

/// A harness's colour lightened for its label.
pub fn source_text(source: &str) -> Color {
    source_color(source).mix(Color::WHITE, 0.15)
}

/// Projects with no pin take these by rank in the range (the void's eight:
/// TT1's palette with its two dark greys folded into one stone).
const PROJECT_AUTO: [u32; 8] = [0xd97757, 0x00c2c2, 0xc8e600, 0xff1f6f, 0x7c5cff, 0x4796e3, 0x10a37f, 0xb5b0a3];
/// TT1's clash rule: an auto colour this close to a pin in the range (redmean
/// distance; the orange preset sits at 164 from Claude orange) reads as the
/// same project in a stack, so it is skipped.
const CLASH: f64 = 175.0;

/// The swatches a project can be pinned to, with their names.
pub const PIN_SWATCHES: [(u32, &str); 8] = [
    (0xff4d00, "orange"),
    (0x00c2c2, "cyan"),
    (0xc8e600, "acid"),
    (0xff1f6f, "magenta"),
    (0x7c5cff, "violet"),
    (0x3d8eff, "blue"),
    (0x10a37f, "green"),
    (0xe8e8e8, "white"),
];

/// Projects past the named colours share one dim band.
pub fn project_other() -> Color { Color::srgb(0x3c3c3c) }
/// Calls with no project.
pub fn project_unknown() -> Color { Color::srgb(0x6a6a6a) }

fn hex_rgb(hex: &str) -> Option<u32> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 { u32::from_str_radix(h, 16).ok() } else { None }
}

/// "Redmean" weighted RGB distance, as TT1 measured clashes.
fn redmean(a: u32, b: u32) -> f64 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f64;
    let (r1, g1, b1, r2, g2, b2) = (ch(a, 16), ch(a, 8), ch(a, 0), ch(b, 16), ch(b, 8), ch(b, 0));
    let rm = (r1 + r2) / 2.0;
    let (dr, dg, db) = (r1 - r2, g1 - g2, b1 - b2);
    ((2.0 + rm / 256.0) * dr * dr + 4.0 * dg * dg + (2.0 + (255.0 - rm) / 256.0) * db * db).sqrt()
}

/// A pinned colour as it shows on black: one too dark to see (TT1's "ink")
/// is lifted to a readable lightness, keeping its hue. The stored pin is
/// never touched.
pub fn lift(c: Color) -> Color {
    const MIN_L: f32 = 0.5;
    let [l, a, b, alpha] = c.to_oklab();
    if l >= MIN_L { c } else { Color::from_oklab_mapped([MIN_L, a, b, alpha]) }
}

/// A pin's colour, lifted for black; `None` for a malformed value.
pub fn pin_color(pin: &str) -> Option<Color> {
    hex_rgb(pin).map(|rgb| lift(Color::srgb(rgb)))
}

/// How projects are coloured over one range: pins as pinned (lifted), the
/// rest by their auto slot from the colours no pin in the range clashes
/// with; past those, the shared "others" band. 'unknown' is grey.
pub struct ProjectColors {
    pool: Vec<Color>,
}

impl ProjectColors {
    pub fn new<'a>(pins: impl IntoIterator<Item = &'a str>) -> Self {
        let pins: Vec<u32> = pins.into_iter().filter_map(hex_rgb).collect();
        let free: Vec<u32> = PROJECT_AUTO.into_iter().filter(|&c| pins.iter().all(|&p| redmean(c, p) > CLASH)).collect();
        // As TT1: if every colour clashes, clashing beats none.
        let pool = if free.is_empty() { PROJECT_AUTO.to_vec() } else { free };
        ProjectColors { pool: pool.into_iter().map(Color::srgb).collect() }
    }

    /// The colour of a project with this pin or auto slot.
    pub fn color(&self, project: &str, pin: Option<&str>, slot: Option<usize>) -> Color {
        if project == "unknown" {
            return project_unknown();
        }
        if let Some(c) = pin.and_then(pin_color) {
            return c;
        }
        slot.and_then(|k| self.pool.get(k).copied()).unwrap_or_else(project_other)
    }

    /// Whether a project has a colour of its own, rather than the shared band.
    pub fn named(&self, project: &str, pin: Option<&str>, slot: Option<usize>) -> bool {
        project == "unknown" || pin.is_some() || slot.is_some_and(|k| k < self.pool.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_colours_keep_clear_of_the_ranges_pins() {
        // The orange preset rules out Claude orange; magenta, its own.
        let colors = ProjectColors::new(["#ff4d00", "#FF1F6F"]);
        assert_eq!(colors.pool.len(), 6);
        assert_eq!(colors.color("/a", None, Some(0)), Color::srgb(0x00c2c2));
        assert_eq!(colors.color("/a", None, Some(6)), project_other());
        assert!(!colors.named("/a", None, Some(6)) && colors.named("/a", Some("#ff4d00"), None));
        assert_eq!(colors.color("unknown", None, Some(0)), project_unknown());
        assert_eq!(colors.color("/a", Some("#ff1f6f"), None), Color::srgb(0xff1f6f));
    }

    #[test]
    fn ink_pins_lift_and_bright_ones_stay() {
        let ink = pin_color("#0d0d0b").unwrap();
        assert!((ink.to_oklab()[0] - 0.5).abs() < 0.01, "{:?}", ink.to_oklab());
        assert_eq!(pin_color("#ff4d00"), Some(Color::srgb(0xff4d00)));
        assert_eq!(pin_color("nope"), None);
    }
}
