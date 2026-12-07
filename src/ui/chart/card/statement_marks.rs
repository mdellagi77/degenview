//! Painting the neutral marks a statement puts on a chart.
//!
//! A level is drawn by the cost-basis painter and a point by the fills painter, so moving each
//! kind from the chart card's old field to a mark changes no pixel. Later kinds get their painter
//! beside them.

use super::frame::FrameData;
use super::*;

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
    if let Some(price) = card.statement_level() {
        cost_basis::paint(painter, plot, &view.scale, price, format);
    }
    let arrows = card.trade_arrows(data, view, plot);
    if !arrows.is_empty() {
        ibkr_trades::paint(painter, plot, &arrows, format);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BrokerMark;
    use crate::model::ChartCanvas;
    use crate::model::StatementBand;
    use crate::model::StatementSide;
    use crate::ui::chart::card::canvas_tests::{Harness, series};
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
    fn a_level_mark_paints_what_the_old_field_painted() {
        let old = frame(|card| card.set_cost_basis(Some(price())));
        let marked = frame(|card| {
            card.set_statement_marks(Arc::from([StatementMark::Level { price: price() }]))
        });
        assert_eq!(marked, old);
        assert!(
            old.iter().any(|shape| shape.contains("IBKR cost basis")),
            "the level is on the chart"
        );
    }

    #[test]
    fn a_point_mark_paints_what_the_old_trades_painted() {
        use degenview_broker_core::{AssetCategory, Trade, TradeSide};
        let candles = series(300);
        let price = candles[260].close;
        let at_ms = candles[260].open_time + 20 * 60_000;
        let old = frame(|card| {
            card.set_cost_basis(Some(price));
            card.set_ibkr_trades(Arc::from(
                vec![Trade {
                    account: "U1234567".to_owned(),
                    conid: Some(26_576_808),
                    symbol: "AAPL".to_owned(),
                    category: AssetCategory::Stock,
                    currency: "USD".to_owned(),
                    side: TradeSide::Buy,
                    quantity: 100.0,
                    price,
                    at_ms,
                }]
                .into_boxed_slice(),
            ));
        });
        let marked = frame(|card| {
            card.set_statement_marks(Arc::from([
                StatementMark::Level { price },
                StatementMark::Point {
                    at_ms,
                    price,
                    quantity: 100.0,
                    side: StatementSide::Buy,
                },
            ]));
        });
        assert_eq!(marked, old);
        assert!(
            old.iter().any(|shape| shape.contains(" x ")),
            "the fill is on the chart"
        );
    }

    #[test]
    fn a_band_mark_paints_what_the_old_options_painted() {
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
            sold_at_ms: Some(candles[270].open_time + 20 * 60_000),
            closed_at_ms: None,
            bought_back: None,
        };
        let old = frame(|card| {
            card.set_cost_basis(Some(price));
            card.set_sold_options(Arc::from(vec![option.clone()].into_boxed_slice()));
        });
        let marked = frame(|card| {
            card.set_statement_marks(Arc::from([
                StatementMark::Level { price },
                StatementMark::Band(StatementBand::from(&option)),
            ]));
        });
        assert_eq!(marked, old);
        assert!(
            old.iter().any(|shape| shape.contains("265")),
            "the band is on the chart"
        );
    }

    #[test]
    fn a_hidden_level_is_not_painted_even_when_both_fields_hold_it() {
        let shapes = frame(|card| {
            card.set_cost_basis(Some(price()));
            card.set_statement_marks(Arc::from([StatementMark::Level { price: price() }]));
            let mut marks = card.broker_marks();
            marks.set(BrokerMark::CostBasis, false);
            card.set_broker_marks(marks);
        });
        assert!(
            !shapes.iter().any(|shape| shape.contains("IBKR cost basis")),
            "a hidden level stays hidden"
        );
    }
}
