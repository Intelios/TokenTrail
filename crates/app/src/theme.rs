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

/// The page's side margin.
pub const GUTTER: f32 = 56.0;

/// A soft glow of `color` around whatever `el` draws (lines, dots, bars).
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
        _ => flat(MODEL_PALETTE[rank % MODEL_PALETTE.len()]),
    }
}

/// One colour for a family where a gradient can't go (a glow, a dot).
pub fn family_color(family: &str, rank: usize) -> Color {
    let stops = family_stops(family, rank);
    stops[stops.len() / 2]
}
