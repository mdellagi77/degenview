//! IBKR on this tab's charts: the marks the statement's rules put on a market's chart — the
//! cost-basis level, an arrow at each fill, and the bands of the options the account sold.
//!
//! The statement is read once, by the IBKR host the window hands every tab (`set_ibkr`); each frame
//! a chart is told the marks its market's rules produce, or nothing — the account holds nothing
//! there, or no statement has been read yet. Nothing here asks IBKR anything: all of it moves when
//! the IBKR tab reads a new statement and nowhere else.

use super::ChartWorkspace;
use crate::host::ibkr::{IbkrHost, IbkrSnapshot};
use crate::model::StatementMark;
use degenview_broker_core::market_key;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A statement's marks by market, shared with the charts that draw them, keyed by [`market_key`].
#[derive(Clone, Default)]
pub(super) struct Marks {
    by_market: Arc<HashMap<String, Arc<[StatementMark]>>>,
}

impl ChartWorkspace {
    /// Gives this tab the account's positions. Cheap to call every frame.
    pub fn set_ibkr(&mut self, host: &Arc<Mutex<IbkrHost>>) {
        if self.ibkr.is_none() {
            self.ibkr = Some(Arc::clone(host));
        }
    }

    /// Hands each chart the marks its market's rules produce. A chart of anything but a market (an
    /// overlay card, a template) gets none: every rule is about a holding, and only a market is one.
    pub(in crate::workspace) fn sync_ibkr(&mut self) {
        let snapshot = self
            .ibkr
            .as_ref()
            .and_then(|host| Some(host.lock().ok()?.snapshot()));
        if let Some(snapshot) = &snapshot {
            self.rules = (*snapshot.rules).clone();
        }
        let marks = self.marks(snapshot.as_ref());
        for chart in &mut self.charts {
            let market = chart.is_market();
            let key = market_key(&chart.symbol);
            let statement_marks = market
                .then(|| marks.by_market.get(&key).cloned())
                .flatten()
                .unwrap_or_default();
            chart.chart.set_statement_marks(statement_marks);
        }
    }

    /// The statement's marks by market, gathered once per statement rather than once per chart and
    /// frame: a window redraws many times to the statement's one refresh.
    fn marks(&mut self, snapshot: Option<&IbkrSnapshot>) -> Marks {
        let revision = snapshot.map_or(0, |snapshot| snapshot.revision);
        if let Some((known, marks)) = &self.ibkr_marks
            && *known == revision
        {
            return marks.clone();
        }
        let by_market = snapshot
            .and_then(|snapshot| {
                snapshot
                    .positions
                    .as_ref()
                    .map(|typed| snapshot.rules.by_market(snapshot.report.as_deref(), typed))
            })
            .unwrap_or_default();
        let marks = Marks {
            by_market: Arc::new(
                by_market
                    .into_iter()
                    .map(|(market, marks)| {
                        let marks: Arc<[StatementMark]> = marks.into();
                        (market, marks)
                    })
                    .collect(),
            ),
        };
        self.ibkr_marks = Some((revision, marks.clone()));
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::ibkr::IbkrHost;
    use crate::service::keychain::api_keys::MemoryBackend;
    use crate::service::keychain::flex_token::FlexTokenStore;
    use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
    use crate::store::SharedStore;
    use crate::store::Store;
    use crate::store::watchlist::WatchlistStore;
    use degenview_broker_core::OptionRight;
    use degenview_broker_core::{
        AssetCategory, ParsedPositions, Position, SoldOption, Trade, TradeSide,
    };
    use degenview_market_core::{DataSource, InstrumentId, Timeframe};
    use eframe::egui;
    use std::sync::{Arc, Mutex};

    fn store() -> SharedStore {
        Arc::new(Mutex::new(
            Store::open_in_memory().expect("in-memory store"),
        ))
    }

    fn workspace(store: &SharedStore) -> ChartWorkspace {
        let book = WatchlistQuoteBook::default();
        ChartWorkspace::empty(
            1,
            Timeframe::DAY_1,
            Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
            book.clone(),
            WatchlistQuoteCoordinator::new(book, Arc::new(|| {})),
            store.clone(),
        )
    }

    /// A statement of one holding and the fill that opened it, as the host's does after a fetch.
    fn statement(symbol: &str, cost: f64, price: f64) -> ParsedPositions {
        ParsedPositions {
            positions: vec![Position {
                account: "U1234567".into(),
                conid: Some(265_598),
                symbol: symbol.into(),
                description: "Apple Inc".into(),
                category: AssetCategory::Stock,
                listing_exchange: "NASDAQ".into(),
                currency: "USD".into(),
                quantity: 10.0,
                cost_basis_price: cost,
                cost_basis_money: Some(cost * 10.0),
                mark_price: None,
                position_value: None,
                report_date: None,
            }],
            trades: vec![Trade {
                account: "U1234567".into(),
                conid: Some(265_598),
                symbol: symbol.into(),
                category: AssetCategory::Stock,
                currency: "USD".into(),
                side: TradeSide::Buy,
                quantity: 10.0,
                price,
                // Tue 3 Feb 2026, 10:00 in New York.
                at_ms: 1_770_126_000_000,
            }],
            ..ParsedPositions::default()
        }
    }

    fn host(store: &SharedStore, symbol: &str, cost: f64) -> Arc<Mutex<IbkrHost>> {
        // A memory secret store, leaked: the host takes one for the whole run, as the app's does.
        let tokens: &'static FlexTokenStore = Box::leak(Box::new(FlexTokenStore::with_backend(
            Box::new(MemoryBackend::default()),
        )));
        let mut host = IbkrHost::new(store.clone(), tokens, crate::host::ibkr::no_rates());
        host.plant_statement(statement(symbol, cost, cost));
        Arc::new(Mutex::new(host))
    }

    fn chart(workspace: &mut ChartWorkspace, source: DataSource, symbol: &str) -> u64 {
        let ctx = egui::Context::default();
        workspace
            .add_chart_for(&InstrumentId::new(source, symbol), &ctx)
            .chart_id
    }

    fn basis(workspace: &ChartWorkspace, id: u64) -> Option<f64> {
        workspace
            .charts
            .iter()
            .find(|chart| chart.id == id)
            .expect("chart")
            .chart
            .statement_marks()
            .iter()
            .find_map(|mark| match mark {
                StatementMark::Level { price, .. } => Some(*price),
                StatementMark::Point { .. } | StatementMark::Band(_) => None,
            })
    }

    #[test]
    fn a_chart_draws_the_basis_of_the_market_the_account_holds() {
        let store = store();
        let positions = host(&store, "AAPL", 187.4);
        let mut workspace = workspace(&store);
        let apple = chart(&mut workspace, DataSource::Alpaca, "AAPL");
        chart(&mut workspace, DataSource::Binance, "BTCUSDT");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        assert_eq!(basis(&workspace, apple), Some(187.4));
        assert_eq!(levels(&workspace, apple), vec![187.4]);
    }

    #[test]
    fn a_market_the_account_holds_nothing_in_has_no_line() {
        let store = store();
        let positions = host(&store, "AAPL", 187.4);
        let mut workspace = workspace(&store);
        let bitcoin = chart(&mut workspace, DataSource::Binance, "BTCUSDT");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        assert_eq!(basis(&workspace, bitcoin), None);
        assert!(levels(&workspace, bitcoin).is_empty());
    }

    #[test]
    fn a_share_class_the_statement_spaces_is_the_chart_s_dotted_one() {
        let store = store();
        let positions = host(&store, "BRK B", 402.5);
        let mut workspace = workspace(&store);
        let berkshire = chart(&mut workspace, DataSource::Alpaca, "BRK.B");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        assert_eq!(basis(&workspace, berkshire), Some(402.5));
        assert_eq!(levels(&workspace, berkshire), vec![402.5]);
    }

    #[test]
    fn without_a_host_no_chart_draws_a_line() {
        let store = store();
        let mut workspace = workspace(&store);
        let apple = chart(&mut workspace, DataSource::Alpaca, "AAPL");
        workspace.sync_ibkr();
        assert_eq!(basis(&workspace, apple), None);
        assert!(levels(&workspace, apple).is_empty());
    }

    /// The level marks each chart was told the statement puts on it.
    fn levels(workspace: &ChartWorkspace, id: u64) -> Vec<f64> {
        workspace
            .charts
            .iter()
            .find(|chart| chart.id == id)
            .expect("chart")
            .chart
            .statement_marks()
            .iter()
            .filter_map(|mark| match mark {
                StatementMark::Level { price, .. } => Some(*price),
                StatementMark::Point { .. } | StatementMark::Band(_) => None,
            })
            .collect()
    }

    /// The point marks each chart was told the statement puts on it, by price.
    fn points(workspace: &ChartWorkspace, id: u64) -> Vec<f64> {
        workspace
            .charts
            .iter()
            .find(|chart| chart.id == id)
            .expect("chart")
            .chart
            .statement_marks()
            .iter()
            .filter_map(|mark| match mark {
                StatementMark::Point { price, .. } => Some(*price),
                StatementMark::Level { .. } | StatementMark::Band(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_chart_draws_the_fills_the_account_made_in_its_market() {
        let store = store();
        let positions = host(&store, "AAPL", 187.4);
        let mut workspace = workspace(&store);
        let apple = chart(&mut workspace, DataSource::Alpaca, "AAPL");
        let bitcoin = chart(&mut workspace, DataSource::Binance, "BTCUSDT");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        assert_eq!(points(&workspace, apple), vec![187.4]);
        assert!(
            points(&workspace, bitcoin).is_empty(),
            "a market not traded"
        );
    }

    #[test]
    fn a_new_statement_replaces_the_fills_the_charts_draw() {
        let store = store();
        let positions = host(&store, "AAPL", 187.4);
        let mut workspace = workspace(&store);
        let apple = chart(&mut workspace, DataSource::Alpaca, "AAPL");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        assert_eq!(points(&workspace, apple), vec![187.4]);
        positions
            .lock()
            .expect("the host")
            .plant_statement(statement("AAPL", 190.0, 190.0));
        workspace.sync_ibkr();
        assert_eq!(points(&workspace, apple), vec![190.0]);
    }

    /// The charts are handed the same allocation for as long as the statement stands, so a frame in
    /// between costs a pointer compare rather than a copy of every fill.
    #[test]
    fn the_marks_of_one_statement_are_gathered_once() {
        let store = store();
        let positions = host(&store, "AAPL", 187.4);
        let mut workspace = workspace(&store);
        chart(&mut workspace, DataSource::Alpaca, "AAPL");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        let snapshot = positions.lock().expect("the host").snapshot();
        let first = workspace.marks(Some(&snapshot));
        let second = workspace.marks(Some(&snapshot));
        assert!(Arc::ptr_eq(&first.by_market, &second.by_market));
    }
    /// A statement of one short call of `symbol`: no shares, no fills, one band on the chart.
    fn sold(symbol: &str, strike: f64) -> ParsedPositions {
        ParsedPositions {
            options: vec![SoldOption {
                underlying: symbol.into(),
                symbol: format!("{symbol:<6}260116C{:08.0}", strike * 1000.0),
                conid: Some(903_740_192),
                right: OptionRight::Call,
                strike,
                expiry_ms: 1_800_029_000_000,
                contracts: 1.0,
                premium: 4.5,
                currency: "USD".into(),
                sold_at_ms: Some(1_770_126_000_000),
                closed_at_ms: None,
                bought_back: None,
            }],
            ..ParsedPositions::default()
        }
    }

    /// The strikes of the options each chart was told the account sold of its market.
    /// The strikes of the band marks each chart was told the account sold of its market.
    fn band_strikes(workspace: &ChartWorkspace, id: u64) -> Vec<f64> {
        workspace
            .charts
            .iter()
            .find(|chart| chart.id == id)
            .expect("chart")
            .chart
            .statement_marks()
            .iter()
            .filter_map(|mark| match mark {
                StatementMark::Band(band) => Some(band.strike),
                StatementMark::Level { .. } | StatementMark::Point { .. } => None,
            })
            .collect()
    }

    #[test]
    fn a_chart_draws_the_options_the_account_sold_of_its_market() {
        let store = store();
        let positions = host(&store, "AAPL", 187.4);
        positions
            .lock()
            .expect("the host")
            .plant_statement(sold("AAPL", 210.0));
        let mut workspace = workspace(&store);
        let apple = chart(&mut workspace, DataSource::Alpaca, "AAPL");
        let bitcoin = chart(&mut workspace, DataSource::Binance, "BTCUSDT");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        assert_eq!(band_strikes(&workspace, apple), vec![210.0]);
        assert!(
            band_strikes(&workspace, bitcoin).is_empty(),
            "nothing sold there"
        );
    }

    #[test]
    fn a_new_statement_replaces_the_options_the_charts_draw() {
        let store = store();
        let positions = host(&store, "AAPL", 187.4);
        positions
            .lock()
            .expect("the host")
            .plant_statement(sold("AAPL", 210.0));
        let mut workspace = workspace(&store);
        let apple = chart(&mut workspace, DataSource::Alpaca, "AAPL");
        workspace.set_ibkr(&positions);
        workspace.sync_ibkr();
        assert_eq!(band_strikes(&workspace, apple), vec![210.0]);
        // A statement that holds the shares and no longer the option: the band goes with it.
        positions
            .lock()
            .expect("the host")
            .plant_statement(statement("AAPL", 190.0, 190.0));
        workspace.sync_ibkr();
        assert!(band_strikes(&workspace, apple).is_empty());
    }
}
