//! The Projects page's daily tokens: TT1's columns (`widgets/columns.rs`)
//! with each day's projects stacked. Pinned projects sit on the baseline in
//! their own colours, then the projects with auto colours, then 'unknown';
//! every other project shares one dim band on top. "highlight pinned" greys
//! the rest; a row hovered in the table lights its project and dims the
//! others. Hovering a column lists its five biggest projects.

use rune::{Align, Color, El, col, el, row, text};
use tt_core::pages::Column;
use tt_core::pages::projects::ProjectsPage;

use crate::format;
use crate::shell::dot;
use crate::state::State;
use crate::theme;
use crate::widgets::columns::{self, Geometry, Scale};

const H: f32 = 200.0;
const TIP_ROWS: usize = 5;

/// How each row of the page draws, worked out by the page.
pub struct Look<'a> {
    pub page: &'a ProjectsPage,
    /// The rows the stack filter lets through.
    pub shown: &'a [bool],
    /// Each row's colour, and whether it is its own (not the shared band).
    pub colors: &'a [Color],
    pub named: &'a [bool],
    pub pinned: &'a [bool],
    pub names: &'a [String],
    pub highlight_pinned: bool,
    /// The row lit from the table.
    pub lit: Option<usize>,
}

fn set_hover(s: &mut State, k: Option<usize>) {
    if s.projects.hover != k {
        s.projects.hover = k;
    }
}

impl Look<'_> {
    /// A row's colour in the stack, as hover and highlighting leave it.
    fn paint(&self, r: usize) -> Color {
        let base = if self.named[r] { self.colors[r] } else { theme::project_other() };
        match self.lit {
            Some(l) if l == r => {
                if self.named[r] {
                    base
                } else {
                    Color::WHITE
                }
            }
            Some(_) => Color::WHITE.alpha(0.09),
            None if self.highlight_pinned && !self.pinned[r] => Color::WHITE.alpha(0.13),
            None => base,
        }
    }

    /// The shared band's colour.
    fn others(&self) -> Color {
        if self.lit.is_some() {
            Color::WHITE.alpha(0.09)
        } else if self.highlight_pinned {
            Color::WHITE.alpha(0.13)
        } else {
            theme::project_other()
        }
    }

    /// Where a row sits in the stack, lowest first: pins, auto colours,
    /// unknown, the lit row if it has no colour of its own, the band.
    fn tier(&self, r: usize) -> u8 {
        if self.pinned[r] {
            0
        } else if self.page.rows[r].project == "unknown" {
            2
        } else if self.named[r] {
            1
        } else if self.lit == Some(r) {
            3
        } else {
            4
        }
    }

    /// Day `i`'s parts, bottom first.
    fn stack(&self, i: usize) -> Vec<(f64, Color)> {
        let mut parts: Vec<(u8, usize, i64)> = self.page.days[i]
            .parts
            .iter()
            .filter(|&&(r, v)| v > 0 && self.shown[r as usize])
            .map(|&(r, v)| (self.tier(r as usize), r as usize, v))
            .collect();
        parts.sort_unstable_by_key(|&(tier, r, _)| (tier, r));
        let mut out = Vec::with_capacity(parts.len().min(16));
        let mut band = 0i64;
        for (tier, r, v) in parts {
            if tier == 4 {
                band += v;
            } else {
                out.push((v as f64, self.paint(r)));
            }
        }
        if band > 0 {
            out.push((band as f64, self.others()));
        }
        out
    }

    fn total(&self, i: usize) -> i64 {
        self.page.days[i].parts.iter().filter(|&&(r, _)| self.shown[r as usize]).map(|p| p.1).sum()
    }
}

pub fn view(look: &Look, hover: Option<usize>) -> El {
    let page = look.page;
    let geo = Geometry::new(page.columns_for(&|r| look.shown[r]));
    if geo.cols.is_empty() {
        return col()
            .key("pchart")
            .w_full()
            .h(H)
            .mt(18.0)
            .center()
            .child(text("no usage in this range").font(theme::LABEL).color(theme::dim()));
    }
    let dates: Vec<String> = page.days.iter().map(|d| d.date.clone()).collect();
    let max = geo.cols.iter().filter_map(|c| if let Column::Day(i) = c { Some(look.total(*i)) } else { None }).max().unwrap_or(0);
    let scale = Scale::new(max as f64);
    let hover = hover.filter(|&k| k < geo.cols.len());

    let mut plot = el().key("pchart/plot").w_full().h(H).child(columns::grid("pchart", &scale, H));
    if let Some(k) = hover {
        plot = plot.child(columns::band("pchart", &geo, H, k));
    }
    plot = plot.children(columns::quiet("pchart", &geo, H, &dates)).child(columns::bars("pchart", &geo, H, &scale, &dates, &|i| look.stack(i)));
    if let Some(k) = hover {
        let total = if let Column::Day(i) = geo.cols[k] { look.total(i) as f64 } else { 0.0 };
        plot = plot.child(columns::lit("pchart", &geo, H, &scale, total, k)).child(tooltip(look, &geo, k));
    }
    plot = plot.child(columns::pointer("pchart", &geo, H, set_hover));

    row()
        .key("pchart")
        .w_full()
        .mt(18.0)
        .gap(12.0)
        .child(columns::ticks("pchart", &scale, H, theme::axis(), Align::End))
        .child(col().grow(1.0).child(plot).child(columns::x_axis("pchart", &geo, &dates)))
}

/// The span the chart covers, for its heading: its first column's day to
/// its last day.
pub fn span(look: &Look) -> Option<String> {
    let page = look.page;
    let cols = page.columns_for(&|r| look.shown[r]);
    let first = match cols.first()? {
        Column::Day(i) => *i,
        Column::Quiet { first, .. } => *first,
    };
    let last = page.days.len().checked_sub(1)?;
    Some(format!("{} – {}", format::short_date(&page.days[first].date), format::short_date(&page.days[last].date)))
}

fn tooltip(look: &Look, geo: &Geometry, k: usize) -> El {
    const W: f32 = 230.0;
    let page = look.page;
    let tip = columns::tip("pchart", W);
    let tip = match geo.cols[k] {
        Column::Quiet { first, days } => {
            let (from, to) = (&page.days[first].date, &page.days[first + days - 1].date);
            tip.child(text(format!("{} – {}", format::short_date(from), format::short_date(to))).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{days} quiet days")).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(9.0))
                .child(text("no usage recorded").font(theme::LABEL).color(theme::soft()))
        }
        Column::Day(i) => {
            let day = &page.days[i];
            // The day's parts are biggest first already.
            let parts: Vec<(usize, i64)> =
                day.parts.iter().filter(|&&(r, v)| v > 0 && look.shown[r as usize]).map(|&(r, v)| (r as usize, v)).collect();
            let mut rows = col().gap(6.0);
            for &(r, v) in parts.iter().take(TIP_ROWS) {
                let c = if look.named[r] { look.colors[r] } else { theme::dim() };
                rows = rows.child(
                    row()
                        .key(format!("pchart/tip/{}", page.rows[r].project))
                        .items_center()
                        .gap(8.0)
                        .child(theme::glow(dot(6.0, c), c, 6.0))
                        .child(text(look.names[r].clone()).font(theme::LABEL).color(theme::soft()).grow(1.0).min_w(0.0).truncate())
                        .child(text(format::tokens(v)).font(theme::MONO_SM).color(theme::bright()).ml(12.0)),
                );
            }
            if parts.len() > TIP_ROWS {
                let more = parts.len() - TIP_ROWS;
                rows = rows.child(
                    text(format!("+{more} more project{}", if more == 1 { "" } else { "s" }))
                        .font(theme::LABEL)
                        .color(theme::axis())
                        .pl(14.0),
                );
            }
            let tip = tip.child(text(format::day_label(&day.date)).font(theme::LABEL).color(theme::dim()));
            let total = look.total(i);
            if total > 0 {
                tip.child(text(format!("{} tokens", format::tokens(total))).font(theme::SMALL_STAT).color(theme::bright()).mt(5.0).mb(10.0))
                    .child(rows)
            } else {
                tip.child(text("no usage").font(theme::SMALL_STAT).color(theme::bright()).mt(5.0))
            }
        }
    };
    columns::place(tip, geo, k, W)
}
