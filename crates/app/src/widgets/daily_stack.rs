//! The Overview's daily tokens, as TT1 drew them: a column a day with every
//! harness stacked in its brand colour (the biggest lowest), quiet runs
//! folded, in the void's glow (`widgets/columns.rs`). Hovering a column opens
//! its day, harness by harness, in TT1's short figures ("211M", "4.2M"):
//! across ten harnesses the decimals were noise.

use rune::{Align, Color, El, col, el, row, text};
use tt_core::pages::Column;
use tt_core::pages::overview::OverviewPage;

use crate::format;
use crate::shell::dot;
use crate::state::State;
use crate::theme;
use crate::widgets::columns::{self, Geometry, Scale};

const H: f32 = 260.0;

fn set_hover(s: &mut State, k: Option<usize>) {
    if s.hover != k {
        s.hover = k;
    }
}

pub fn view(page: &OverviewPage, hover: Option<usize>) -> El {
    let geo = Geometry::new(page.columns());
    if geo.cols.is_empty() {
        return col()
            .key("chart")
            .w_full()
            .h(H)
            .mt(28.0)
            .center()
            .child(text("no usage in this range").font(theme::LABEL).color(theme::dim()));
    }
    let dates: Vec<String> = page.days.iter().map(|d| d.date.clone()).collect();
    let colors: Vec<Color> = page.sources.iter().map(|s| theme::source_color(&s.source)).collect();
    let max = geo.cols.iter().filter_map(|c| if let Column::Day(i) = c { Some(page.days[*i].total) } else { None }).max().unwrap_or(0);
    let scale = Scale::new(max as f64);
    let hover = hover.filter(|&k| k < geo.cols.len());
    let stack = |i: usize| -> Vec<(f64, Color)> {
        page.days[i].by_source.iter().zip(&colors).map(|(v, c)| (*v as f64, *c)).collect()
    };

    let mut plot = el().key("chart/plot").w_full().h(H).child(columns::grid("chart", &scale, H));
    if let Some(k) = hover {
        plot = plot.child(columns::band("chart", &geo, H, k));
    }
    plot = plot
        .children(columns::quiet("chart", &geo, H, &dates))
        .child(columns::bars("chart", &geo, H, &scale, &dates, &stack));
    if let Some(k) = hover {
        let total = if let Column::Day(i) = geo.cols[k] { page.days[i].total as f64 } else { 0.0 };
        plot = plot.child(columns::lit("chart", &geo, H, &scale, total, k)).child(tooltip(page, &geo, k, &colors));
    }
    plot = plot.child(columns::pointer("chart", &geo, H, set_hover));

    row()
        .key("chart")
        .w_full()
        .px(theme::GUTTER)
        .mt(28.0)
        .gap(12.0)
        .child(columns::ticks("chart", &scale, H, theme::axis(), Align::End))
        .child(col().grow(1.0).child(plot).child(columns::x_axis("chart", &geo, &dates)))
}

fn tooltip(page: &OverviewPage, geo: &Geometry, k: usize, colors: &[Color]) -> El {
    const W: f32 = 216.0;
    let tip = columns::tip("chart", W);
    let tip = match geo.cols[k] {
        Column::Quiet { first, days } => {
            let (from, to) = (&page.days[first].date, &page.days[first + days - 1].date);
            tip.child(text(format!("{} – {}", format::short_date(from), format::short_date(to))).font(theme::LABEL).color(theme::dim()))
                .child(text(format!("{days} quiet days")).font(theme::SMALL_STAT).color(theme::bright()).mt(6.0).mb(10.0))
                .child(text("no usage").font(theme::LABEL).color(theme::soft()))
        }
        Column::Day(i) => {
            let day = &page.days[i];
            let mut rows = col().gap(7.0);
            for (j, src) in page.sources.iter().enumerate() {
                let v = day.by_source.get(j).copied().unwrap_or(0);
                if v <= 0 {
                    continue;
                }
                rows = rows.child(
                    row()
                        .key(format!("chart/tip/{}", src.source))
                        .items_center()
                        .gap(10.0)
                        .child(theme::glow(dot(6.0, colors[j]), colors[j], 8.0))
                        .child(text(theme::source_label(&src.source)).font(theme::LABEL).color(theme::soft()).grow(1.0))
                        .child(text(format::tokens(v)).font(theme::MONO_SM).color(theme::text())),
                );
            }
            let tip = tip.child(text(format::day_label(&day.date)).font(theme::LABEL).color(theme::dim()));
            if day.total > 0 {
                tip.child(text(format::tokens(day.total)).font(theme::TIP_NUM).color(theme::bright()).mt(6.0).mb(12.0)).child(rows)
            } else {
                tip.child(text("no usage").font(theme::SMALL_STAT).color(theme::bright()).mt(5.0))
            }
        }
    };
    columns::place(tip, geo, k, W)
}
