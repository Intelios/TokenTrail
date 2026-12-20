//! The moving colour behind a page: soft spots of the colours it is led by,
//! going round the whole window, out to its edges and corners.
//!
//! It is the window's last pass (`pass::Aurora`), not an element, because an
//! element that moves has Rune lay out and draw the whole page under it again
//! at every step. The pass keeps the page's picture and only draws the colour
//! over it. It is screened on: black takes the tint, white stays white, and
//! whatever scrolls or pins is tinted alike, so no band ever shows an edge.

mod pass;

use std::cell::Cell;
use std::time::{Duration, Instant};

use rune::{Color, Tx, WakeKey};

use crate::theme;

pub use pass::Aurora;

/// How long the whole loop takes, in seconds. The shader's speeds are whole
/// turns of it: the spots go round in 40 seconds, and bend faster.
const LOOP_SECS: f64 = 480.0;
/// Between one step and the next. Each costs a frame of the window, and the
/// spots are so soft and slow that at ten a second a step changes a pixel by
/// one level of 255 or not at all, so more would cost more and look the same.
const STEP_SECS: f64 = 1.0 / 10.0;
/// Where in the loop it starts (and stays, under Reduce Motion).
const START: f64 = 0.04;
/// A frame this much early is the one the step was due on.
const EARLY_SECS: f64 = 0.002;
const WAKE: WakeKey = WakeKey::new(0x6175_726f_7261);

/// What a page's background is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    spots: [Spot; 3],
    /// How far each goes from its home, as a part of the window.
    reach: [f32; 2],
    /// How far round behind a spot's head its tail is, in radians: close, it
    /// keeps several colours apart; across, it spreads one over more.
    trail: f32,
    /// Whether the middle of the window twists, mixing them.
    twists: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    color: Color,
    weight: f32,
    /// What it goes round: from the middle, as a part of the window.
    home: [f32; 2],
}

impl Palette {
    /// One colour, in lighter and darker patches.
    pub fn one(color: Color) -> Self {
        Self::mix([color; 3])
    }

    /// The first three different colours down a ranking, the leader strongest.
    pub fn ranked(colors: impl IntoIterator<Item = Color>) -> Option<Self> {
        let mut top: Vec<Color> = Vec::with_capacity(3);
        for c in colors {
            if !top.contains(&c) {
                top.push(c);
            }
            if top.len() == 3 {
                break;
            }
        }
        let (&lead, &last) = (top.first()?, top.last()?);
        Some(Self::mix([lead, top.get(1).copied().unwrap_or(lead), if top.len() == 2 { lead } else { last }]))
    }

    /// `ranked` by model family and colour rank. A leader whose maker has a
    /// sweep (Gemini) brings all of it and leaves no room for others.
    pub fn families<'a>(ranking: impl IntoIterator<Item = (&'a str, usize)>) -> Option<Self> {
        let mut ranking = ranking.into_iter().peekable();
        let &(family, rank) = ranking.peek()?;
        if let [a, b, c] = theme::family_stops(family, rank)[..] {
            return Some(Self::mix([a, b, c]));
        }
        Self::ranked(ranking.map(|(f, r)| theme::family_color(f, r)))
    }

    /// Two colours, each keeping to its own side, from top to bottom of it.
    pub fn sides(left: Color, right: Color) -> Self {
        let spot = |color, x| Spot { color, weight: 0.8, home: [x, 0.0] };
        let none = Spot { color: Color::BLACK, weight: 0.0, home: [0.0; 2] };
        Palette { spots: [spot(left, -0.32), spot(right, 0.32), none], reach: [0.12, 0.46], trail: 2.7, twists: false }
    }

    fn mix([a, b, c]: [Color; 3]) -> Self {
        let spot = |color, weight| Spot { color, weight, home: [0.0; 2] };
        Palette { spots: [spot(a, 1.0), spot(b, 0.75), spot(c, 0.75)], reach: [0.58; 2], trail: 0.9, twists: true }
    }

    #[cfg(test)]
    pub fn colors(&self) -> [Color; 3] {
        self.spots.map(|s| s.color)
    }
}

/// What the app tells the pass. Cells, because the view sets the palette and
/// `poll` the rest, and a step must not look like a change to either.
pub struct Swirl {
    palette: Cell<Option<Palette>>,
    /// Through the loop, 0 to 1.
    at: Cell<f64>,
    /// A step the pass has yet to draw.
    due: Cell<bool>,
    last: Cell<Option<f64>>,
    /// When the next step may be taken, while it moves.
    next: Cell<Option<Instant>>,
    focused: Cell<bool>,
}

impl Default for Swirl {
    fn default() -> Self {
        Swirl {
            palette: Cell::new(None),
            at: Cell::new(START),
            due: Cell::new(false),
            last: Cell::new(None),
            next: Cell::new(None),
            focused: Cell::new(true),
        }
    }
}

impl Swirl {
    /// The colours behind what the view is drawing.
    pub fn show(&self, palette: Option<Palette>) {
        self.palette.set(palette);
    }

    /// From `poll`: step it when a step is due and ask for the next, or stop.
    /// It moves only while the window has focus, and picks up where it
    /// stopped. Nothing the view reads changes, so `poll` reports nothing.
    pub fn step(&self, moves: bool, t: f64, tx: &mut Tx) {
        if !(moves && self.focused.get() && self.palette.get().is_some()) {
            self.next.set(None);
            if self.last.take().is_some() {
                tx.cancel_wake(WAKE);
            }
            return;
        }
        let Some(last) = self.last.get() else {
            self.arm(t, tx);
            return;
        };
        if t - last < STEP_SECS - EARLY_SECS {
            return;
        }
        // A stall is skipped, not caught up.
        self.at.set((self.at.get() + (t - last).min(2.0 * STEP_SECS) / LOOP_SECS).fract());
        self.due.set(true);
        self.arm(t, tx);
    }

    /// Wake for the step after the one at `t`.
    fn arm(&self, t: f64, tx: &mut Tx) {
        self.last.set(Some(t));
        self.next.set(Some(Instant::now() + Duration::from_secs_f64(STEP_SECS - EARLY_SECS)));
        tx.wake_at_key(WAKE, t + STEP_SECS);
    }

    /// Whether the pass has a step to draw, or is about to: a wake asks this
    /// before it calls `poll`, and one answered no draws nothing until the next.
    fn wants_frame(&self) -> bool {
        self.due.get() || self.next.get().is_some_and(|at| Instant::now() >= at)
    }

    /// The window gained or lost focus; `poll` starts or stops it.
    pub fn focus(&self, on: bool, tx: &mut Tx) {
        self.focused.set(on);
        tx.wake_at_key(WAKE, tx.clock());
    }

    #[cfg(test)]
    pub fn at(&self) -> f64 {
        self.at.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = "Claude";

    fn hex(v: u32) -> Color {
        Color::srgb(v)
    }

    #[test]
    fn a_ranking_gives_its_first_three_different_colours() {
        let [a, b, c, d] = [0xd97757, 0x10a37f, 0x4d6bfe, 0x007cff].map(hex);
        let colors = |list: &[Color]| Palette::ranked(list.iter().copied()).map(|p| p.colors());
        assert_eq!(colors(&[a, a, b, a, c, d]), Some([a, b, c]));
        assert_eq!(colors(&[a, b, b]), Some([a, b, a]), "two share three spots");
        assert_eq!(colors(&[a, a]), Some([a; 3]));
        assert_eq!(Palette::ranked([a]), Some(Palette::one(a)));
        assert_eq!(colors(&[]), None);
    }

    #[test]
    fn a_gemini_leader_brings_its_sweep_and_one_lower_down_does_not() {
        let sweep: [Color; 3] = theme::family_stops("Gemini", 0).try_into().unwrap();
        let led = Palette::families([("Gemini", 0), (CLAUDE, 1), ("GPT", 2)]).unwrap();
        assert_eq!(led.colors(), sweep);
        let below = Palette::families([(CLAUDE, 0), (CLAUDE, 1), ("Gemini", 2), ("GPT", 3)]).unwrap();
        assert_eq!(
            below.colors(),
            [theme::family_color(CLAUDE, 0), theme::family_color("Gemini", 2), theme::family_color("GPT", 3)]
        );
    }

    /// Poll `swirl` at `fps` from `from` for `secs`.
    fn run(swirl: &Swirl, moves: bool, from: f64, secs: f64, fps: f64) {
        for i in 0..(secs * fps) as usize {
            let t = from + i as f64 / fps;
            swirl.step(moves, t, &mut Tx::at(t));
        }
    }

    #[test]
    fn it_moves_with_the_clock_at_ten_steps_a_second() {
        let swirl = Swirl::default();
        swirl.show(Some(Palette::one(hex(0xd97757))));
        let mut steps = 0;
        for i in 0..=600 {
            let t = i as f64 / 60.0;
            swirl.step(true, t, &mut Tx::at(t));
            steps += swirl.due.replace(false) as usize;
        }
        assert_eq!(steps, 100, "ten seconds of frames at 60 a second");
        assert!((swirl.at() - START - 10.0 / LOOP_SECS).abs() < 1e-9);
    }

    #[test]
    fn it_holds_behind_another_window_and_goes_on_from_there() {
        let swirl = Swirl::default();
        swirl.show(Some(Palette::one(hex(0xd97757))));
        run(&swirl, true, 0.0, 2.0, 60.0);
        let held = swirl.at();
        swirl.focus(false, &mut Tx::at(2.0));
        run(&swirl, true, 2.0, 60.0, 4.0);
        assert_eq!(swirl.at(), held);
        swirl.focus(true, &mut Tx::at(62.0));
        run(&swirl, true, 62.0, 0.2, 60.0);
        let on = swirl.at() - held;
        assert!(on > 0.0 && on <= 0.2 / LOOP_SECS, "a minute away is not caught up");
    }

    /// Rune asks the pass before it calls `poll`, so a step has to be wanted
    /// by the clock alone, or every other one is never drawn.
    #[test]
    fn a_step_is_wanted_from_when_it_falls_due() {
        let swirl = Swirl::default();
        swirl.show(Some(Palette::one(hex(0xd97757))));
        assert!(!swirl.wants_frame());
        swirl.step(true, 0.0, &mut Tx::at(0.0));
        std::thread::sleep(Duration::from_secs_f64(STEP_SECS));
        assert!(swirl.wants_frame(), "before poll has taken it");
        swirl.step(true, STEP_SECS, &mut Tx::at(STEP_SECS));
        assert!(swirl.due.replace(false), "taken, and drawn");
        assert!(!swirl.wants_frame(), "the window rests until the next");
        swirl.step(false, 2.0 * STEP_SECS, &mut Tx::at(2.0 * STEP_SECS));
        std::thread::sleep(Duration::from_secs_f64(STEP_SECS));
        assert!(!swirl.wants_frame(), "stopped, it wants nothing");
    }

    #[test]
    fn it_never_moves_under_reduce_motion_or_without_colours() {
        let swirl = Swirl::default();
        run(&swirl, true, 0.0, 2.0, 60.0);
        swirl.show(Some(Palette::one(hex(0xd97757))));
        run(&swirl, false, 2.0, 2.0, 60.0);
        assert_eq!(swirl.at(), START);
        assert!(!swirl.due.get());
    }
}
