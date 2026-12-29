//! Painting the neutral marks a statement puts on a chart.
//!
//! A level is drawn by the cost-basis painter and a point by the fills painter, so moving each
//! kind from the chart card's old field to a mark changes no pixel. Later kinds get their painter
//! beside them.

use super::frame::FrameData;
use super::moment;
use super::*;
use crate::i18n::tr;
use crate::model::chart::events;
use crate::model::{MarkStyle, PointShape, PointStyle};
use eframe::egui::{pos2, vec2};

/// Paints the statement's marks over `plot`: the cost-basis level, then the fills. A hidden kind is
/// not drawn at all.
pub(in crate::ui) fn paint(
    card: &ChartCard,
    painter: &egui::Painter,
    data: &FrameData,
    view: &View,
    plot: Rect,
) {
    let format = card.appearance.price_format();
    // The options the account sold, behind the rest: a band and its levels to read, never targets
    // to point at.
    let bands = card.sold_bands(data, view, plot);
    if !bands.is_empty() {
        sold_options::paint(painter, plot, &bands);
    }
    // The levels, each in its own colour and under its own name.
    for mark in card.statement_marks() {
        if !card.shown(mark.rule()) {
            continue;
        }
        if let StatementMark::Level {
            price,
            label,
            style,
            ..
        } = mark
        {
            let label = label.as_deref().unwrap_or_else(|| tr!("IBKR cost basis"));
            cost_basis::paint(
                painter,
                plot,
                &view.scale,
                *price,
                label,
                level_colour(*style),
                format,
            );
        }
    }
    paint_band_ranges(card, painter, data, view, plot);
    paint_series(card, painter, data, view, plot);
    let arrows = card.trade_arrows(data, view, plot);
    if !arrows.is_empty() {
        ibkr_trades::paint(painter, plot, &arrows, format);
    }
    let markers = markers(card, data, view, plot);
    if !markers.is_empty() {
        paint_markers(painter, plot, &markers);
    }
}

/// Where a statement moment falls on the bars this chart draws, in points.
fn time_x(card: &ChartCard, data: &FrameData, view: &View, plot: Rect, at_ms: i64) -> Option<f32> {
    let calendar = card.data_calendar(data)?;
    let (source, inside) = moment::bar_of_moment(at_ms, data.candles, calendar)?;
    let by_price = data
        .constructed
        .filter(|built| !built.series.chart_type.is_time_based());
    let (bar, inside) = match by_price {
        Some(built) => (events::constructed_bar_of(source, &built.series.bars)?, 0.5),
        None => (source, inside),
    };
    Some(moment::x_of(plot, view, bar as f32 + inside))
}

/// Where a price falls on the plot, when the scale can place it.
fn price_y(view: &View, price: f64) -> Option<f32> {
    let y = view.scale.y(price);
    y.is_finite().then_some(y)
}

/// A moment and price as a point on the plot, when both are inside it.
fn place(
    card: &ChartCard,
    data: &FrameData,
    view: &View,
    plot: Rect,
    at_ms: i64,
    price: f64,
) -> Option<Pos2> {
    let x = time_x(card, data, view, plot, at_ms)?;
    let y = price_y(view, price)?;
    (plot.contains(pos2(x, y))).then_some(pos2(x, y))
}

/// A point a rule places, where it lies on this frame's plot.
struct Placed {
    at: Pos2,
    label: String,
    shape: PointShape,
}

/// The points whose rule places a mark, placed on the chart's own bars.
fn markers(card: &ChartCard, data: &FrameData, view: &View, plot: Rect) -> Vec<Placed> {
    card.statement_marks()
        .iter()
        .filter_map(|mark| {
            let StatementMark::Point {
                rule,
                at_ms,
                price,
                label: Some(label),
                style: PointStyle::Marker(shape),
            } = mark
            else {
                return None;
            };
            if !card.shown(*rule) {
                return None;
            }
            let at = place(card, data, view, plot, *at_ms, *price)?;
            Some(Placed {
                at,
                label: label.clone(),
                shape: *shape,
            })
        })
        .collect()
}

/// Draws each placed point: a dot or an arrow at the price, and its name beside it.
fn paint_markers(painter: &egui::Painter, plot: Rect, markers: &[Placed]) {
    let painter = painter.with_clip_rect(plot);
    let font = FontId::proportional(10.5);
    for marker in markers {
        let colour = match marker.shape {
            PointShape::Dot => theme::accent(),
            PointShape::Up => theme::up(),
            PointShape::Down => theme::down(),
        };
        match marker.shape {
            PointShape::Dot => painter.circle_filled(marker.at, 3.0, colour),
            PointShape::Up => painter.add(Shape::convex_polygon(
                vec![
                    marker.at,
                    marker.at + vec2(-4.0, 7.0),
                    marker.at + vec2(4.0, 7.0),
                ],
                colour,
                Stroke::NONE,
            )),
            PointShape::Down => painter.add(Shape::convex_polygon(
                vec![
                    marker.at,
                    marker.at + vec2(-4.0, -7.0),
                    marker.at + vec2(4.0, -7.0),
                ],
                colour,
                Stroke::NONE,
            )),
        };
        let galley = painter.layout_no_wrap(marker.label.clone(), font.clone(), colour);
        let size = galley.size() + vec2(10.0, 2.0);
        let pill = Rect::from_min_size(pos2(marker.at.x + 6.0, marker.at.y - size.y / 2.0), size);
        painter.rect_filled(pill, 3.0, theme::with_alpha(theme::surface(), 0.75));
        painter.galley(
            pos2(pill.left() + 5.0, pill.center().y - galley.size().y / 2.0),
            galley,
            colour,
        );
    }
}

/// What a level's style is drawn in.
fn level_colour(style: MarkStyle) -> egui::Color32 {
    match style {
        MarkStyle::Accent => theme::accent(),
        MarkStyle::Up => theme::up(),
        MarkStyle::Down => theme::down(),
    }
}

/// Draws each Series rule as a line through its points, in its style's colour.
fn paint_series(
    card: &ChartCard,
    painter: &egui::Painter,
    data: &FrameData,
    view: &View,
    plot: Rect,
) {
    let painter = painter.with_clip_rect(plot);
    for mark in card.statement_marks() {
        if !card.shown(mark.rule()) {
            continue;
        }
        if let StatementMark::Series { points, style, .. } = mark {
            let colour = level_colour(*style);
            let path: Vec<Pos2> = points
                .iter()
                .filter_map(|(at_ms, price)| place(card, data, view, plot, *at_ms, *price))
                .collect();
            if path.len() >= 2 {
                painter.add(Shape::line(path, Stroke::new(1.5, colour)));
            } else if let Some(point) = path.first() {
                painter.circle_filled(*point, 2.5, colour);
            }
        }
    }
}

/// Draws each Band rule as a shaded rectangle between its moments and prices, called by its name.
fn paint_band_ranges(
    card: &ChartCard,
    painter: &egui::Painter,
    data: &FrameData,
    view: &View,
    plot: Rect,
) {
    let painter = painter.with_clip_rect(plot);
    let font = FontId::proportional(10.5);
    for mark in card.statement_marks() {
        if !card.shown(mark.rule()) {
            continue;
        }
        let StatementMark::BandRange {
            start_ms,
            end_ms,
            low,
            high,
            label,
            style,
            ..
        } = mark
        else {
            continue;
        };
        let (Some(start), Some(end)) = (
            time_x(card, data, view, plot, *start_ms),
            time_x(card, data, view, plot, *end_ms),
        ) else {
            continue;
        };
        let (Some(low), Some(high)) = (price_y(view, *low), price_y(view, *high)) else {
            continue;
        };
        let rect = Rect::from_min_max(
            pos2(start.min(end), low.min(high)),
            pos2(start.max(end), low.max(high)),
        );
        if !rect.intersects(plot) {
            continue;
        }
        let colour = level_colour(*style);
        painter.rect_filled(rect, 0.0, theme::with_alpha(colour, 0.10));
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, theme::with_alpha(colour, 0.55)),
            egui::StrokeKind::Inside,
        );
        if let Some(label) = label {
            let galley = painter.layout_no_wrap(label.clone(), font.clone(), colour);
            let at = pos2(rect.left() + 4.0, rect.top() + 3.0);
            let pill = Rect::from_min_size(at, galley.size() + vec2(8.0, 2.0));
            painter.rect_filled(pill, 3.0, theme::with_alpha(theme::surface(), 0.75));
            painter.galley(at + vec2(4.0, 1.0), galley, colour);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::statement::mark::StatementSide;
    use crate::model::{ChartCanvas, MarkStyle, PointShape, PointStyle, RuleId, StatementBand};
    use crate::ui::chart::card::canvas_tests::{Harness, gather, series};
    use crate::ui::chart::card::snapshot_tests::{dumped, settled};

    /// The close the level sits at: on the plot, so a mistake cannot hide in an undrawn mark.
    fn price() -> f64 {
        series(300)[260].close
    }

    fn frame(setup: impl FnOnce(&mut ChartCard)) -> Vec<String> {
        let mut harness = Harness::new(ChartCanvas::default());
        setup(&mut harness.card);
        let (shapes, _) = settled(&mut harness);
        dumped(&shapes)
    }

    #[test]
    fn a_level_mark_draws_the_cost_basis_line() {
        let shapes = frame(|card| {
            card.set_statement_marks(Arc::from([StatementMark::Level {
                rule: RuleId::CostBasis,
                price: price(),
                label: None,
                style: MarkStyle::Accent,
            }]))
        });
        assert!(
            shapes.iter().any(|shape| shape.contains("IBKR cost basis")),
            "the level is on the chart"
        );
    }

    #[test]
    fn a_hidden_rule_is_not_painted() {
        let shapes = frame(|card| {
            card.set_statement_marks(Arc::from([StatementMark::Level {
                rule: RuleId::CostBasis,
                price: price(),
                label: None,
                style: MarkStyle::Accent,
            }]));
            card.toggle_rule(RuleId::CostBasis);
        });
        assert!(
            !shapes.iter().any(|shape| shape.contains("IBKR cost basis")),
            "a hidden level stays hidden"
        );
    }

    #[test]
    fn a_point_mark_draws_a_fill() {
        let candles = series(300);
        let price = candles[260].close;
        let at_ms = candles[260].open_time + 20 * 60_000;
        let shapes = frame(|card| {
            card.set_statement_marks(Arc::from([
                StatementMark::Level {
                    rule: RuleId::CostBasis,
                    price,
                    label: None,
                    style: MarkStyle::Accent,
                },
                StatementMark::Point {
                    rule: RuleId::Fills,
                    at_ms,
                    price,
                    label: None,
                    style: PointStyle::Fill {
                        quantity: 100.0,
                        side: StatementSide::Buy,
                    },
                },
            ]));
        });
        assert!(
            shapes.iter().any(|shape| shape.contains(" x ")),
            "the fill is on the chart"
        );
    }

    #[test]
    fn a_point_rule_draws_its_label() {
        let candles = series(300);
        let shapes = frame(|card| {
            card.set_statement_marks(Arc::from([StatementMark::Point {
                rule: RuleId::Custom(1),
                at_ms: candles[260].open_time + 20 * 60_000,
                price: candles[260].close,
                label: Some("Alert".to_owned()),
                style: PointStyle::Marker(PointShape::Dot),
            }]));
        });
        assert!(
            shapes.iter().any(|shape| shape.contains("Alert")),
            "the point's name is on the chart"
        );
    }

    #[test]
    fn a_series_rule_draws_a_line() {
        let candles = series(300);
        let shapes = {
            let mut harness = Harness::new(ChartCanvas::default());
            harness
                .card
                .set_statement_marks(Arc::from([StatementMark::Series {
                    rule: RuleId::Custom(2),
                    points: vec![
                        (candles[260].open_time + 20 * 60_000, candles[260].close),
                        (candles[265].open_time + 20 * 60_000, candles[265].close),
                        (candles[270].open_time + 20 * 60_000, candles[270].close),
                    ],
                    style: MarkStyle::Up,
                }]));
            let (shapes, _) = settled(&mut harness);
            gather(&shapes)
        };
        assert!(
            shapes.paths.iter().any(|path| path.len() >= 2),
            "the series is one line"
        );
    }

    #[test]
    fn a_band_rule_draws_its_name_between_its_moments() {
        let candles = series(300);
        let shapes = frame(|card| {
            card.set_statement_marks(Arc::from([StatementMark::BandRange {
                rule: RuleId::Custom(3),
                start_ms: candles[260].open_time + 20 * 60_000,
                end_ms: candles[270].open_time + 20 * 60_000,
                low: candles[260].close - 5.0,
                high: candles[260].close + 5.0,
                label: Some("Range".to_owned()),
                style: MarkStyle::Accent,
            }]));
        });
        assert!(
            shapes.iter().any(|shape| shape.contains("Range")),
            "the band's name is on the chart"
        );
    }

    #[test]
    fn a_band_mark_draws_the_sold_option() {
        use degenview_broker_core::{OptionRight, SoldOption};
        let candles = series(300);
        let price = candles[260].close;
        let option = SoldOption {
            underlying: "AAPL".to_owned(),
            symbol: "AAPL  270219C00265000".to_owned(),
            conid: None,
            right: OptionRight::Call,
            strike: 265.0,
            expiry_ms: candles[296].open_time,
            contracts: 3.0,
            premium: 6.5,
            currency: "USD".to_owned(),
            fx_rate_to_base: None,
            mark_price: None,
            sold_at_ms: Some(candles[270].open_time + 20 * 60_000),
            closed_at_ms: None,
            bought_back: None,
        };
        let shapes = frame(|card| {
            card.set_statement_marks(Arc::from([
                StatementMark::Level {
                    rule: RuleId::CostBasis,
                    price,
                    label: None,
                    style: MarkStyle::Accent,
                },
                StatementMark::Band(StatementBand::from(&option)),
            ]));
        });
        assert!(
            shapes.iter().any(|shape| shape.contains("265")),
            "the band is on the chart"
        );
    }
}
