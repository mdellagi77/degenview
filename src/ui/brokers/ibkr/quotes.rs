//! The app's quote feed on the IBKR page: every stock holding, every USD option underlying and
//! every open option contract, the provider tickers each is asked under, and the live prices the
//! cards read.
//!
//! A statement is a snapshot, and its own prices can be hours old. The page divides every market
//! figure into live, chain and statement: a live quote leads, the option chain's own last trade and
//! underlying price follow, and the statement's mark is the last resort, marked stale where it is
//! used. Interactive Brokers' price leads for shares, their option underlyings and option
//! contracts; Alpaca's follows when its keys are saved, and Yahoo fills a gap.
//!
//! The page asks the coordinator for those markets on every frame it draws. The demand is leased
//! (`set_sidebar_demand`), so a tab that stops drawing — a background tab, a hidden or covered
//! window — stops costing requests by itself.

use crate::model::statement::positions;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::ui::brokers::{BrokerQuotes, QuoteSources};
use degenview_broker_core::option::parse_occ;
use degenview_broker_core::{ParsedPositions, market_key};
use degenview_market_core::InstrumentId;
use std::collections::{HashMap, HashSet};

/// The quote-demand owner of the IBKR page: clear of the tab ids the sidebars use, the tab strips
/// (`1 << 60`), the portfolio cards (`1 << 61`), the alert sheet (`1 << 62`) and the symbol picker
/// (`1 << 61` plus a tab). Leased, so it lapses when the page stops drawing.
const OWNER: u64 = u64::MAX - 3;

/// The markets the page asks for, by the key the cards read them under, in the order their prices
/// are preferred: each ticker (a stock, or the stock under an option) and each open option
/// contract.
#[derive(Clone, Debug, Default)]
pub(super) struct Wanted {
    pub tickers: Vec<(String, InstrumentId)>,
    pub contracts: Vec<(String, InstrumentId)>,
}

/// The latest live price of each market the page asked for, by the same key. A quote with no
/// price, or a zero, is no price.
#[derive(Clone, Debug, Default)]
pub(super) struct Live {
    pub tickers: HashMap<String, f64>,
    pub contracts: HashMap<String, f64>,
}

/// Every stock holding and option underlying the app can quote, and every open option contract,
/// with the provider tickers to ask, best source first. A stock or contract the provider does not
/// list is left out; the statement's mark is its fallback.
pub(super) fn wanted(report: &ParsedPositions, sources: QuoteSources) -> Wanted {
    let mut tickers = Vec::new();
    for source in sources.all() {
        for candidate in positions::candidates(report, *source) {
            let key = market_key(&candidate.symbol);
            tickers.push((key, InstrumentId::new(*source, candidate.symbol.as_str())));
        }
    }
    let mut symbols: Vec<String> = positions::contracts(report)
        .into_iter()
        .map(|contract| contract.symbol)
        .collect();
    let mut seen: HashSet<String> = symbols.iter().map(|symbol| market_key(symbol)).collect();
    // A long option the typed reader kept among the positions instead of beside them.
    for position in report
        .positions
        .iter()
        .filter(|position| position.category.is_option() && position.quantity > 0.0)
    {
        if !position.currency.trim().eq_ignore_ascii_case("USD")
            || parse_occ(&position.symbol).is_none()
        {
            continue;
        }
        let symbol = market_key(&position.symbol);
        if seen.insert(symbol.clone()) {
            symbols.push(symbol);
        }
    }
    let mut contracts = Vec::new();
    for symbol in symbols {
        let key = market_key(&symbol);
        for source in sources.contracts() {
            contracts.push((key.clone(), InstrumentId::new(*source, symbol.as_str())));
        }
    }
    Wanted { tickers, contracts }
}

/// The latest price of each wanted market from the preferred source that has one, by its key.
pub(super) fn live(
    report: &ParsedPositions,
    book: &WatchlistQuoteBook,
    sources: QuoteSources,
) -> Live {
    let wanted = wanted(report, sources);
    let mut live = Live::default();
    for (key, instrument) in wanted.tickers {
        if let Some(last) = last(book, &instrument) {
            live.tickers.entry(key).or_insert(last);
        }
    }
    for (key, instrument) in wanted.contracts {
        if let Some(last) = last(book, &instrument) {
            live.contracts.entry(key).or_insert(last);
        }
    }
    live
}

/// The price a quote carries, when it has one above zero.
fn last(book: &WatchlistQuoteBook, instrument: &InstrumentId) -> Option<f64> {
    book.get(instrument)
        .and_then(|quote| quote.last)
        .filter(|last| *last > 0.0)
}

/// Asks the coordinator for every wanted market while the page draws, in the sources the page
/// prefers. A page with no statement asks for none, which drops any demand the previous one held.
/// No coordinator (a test, a gallery) means no quote access: the cards read the chain and the
/// statement.
pub(super) fn demand(report: Option<&ParsedPositions>, quotes: &BrokerQuotes) {
    let Some(coordinator) = quotes.coordinator() else {
        return;
    };
    let mut seen = HashSet::new();
    let instruments = report.map_or_else(Vec::new, |report| {
        let wanted = wanted(report, quotes.sources());
        wanted
            .tickers
            .into_iter()
            .chain(wanted.contracts)
            .map(|(_, instrument)| instrument)
            .filter(|instrument| seen.insert(instrument.key()))
            .collect()
    });
    coordinator.set_sidebar_demand(OWNER, instruments, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption};
    use degenview_market_core::DataSource;
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;

    fn at(days: i64) -> i64 {
        session::local_instant(days_from_civil(2027, 1, 1) + days, session::OPEN_MS)
    }

    fn put(underlying: &str, currency: &str) -> SoldOption {
        SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!("{underlying:<6}270115P00100000"),
            conid: None,
            right: OptionRight::Put,
            strike: 100.0,
            expiry_ms: at(40),
            contracts: 1.0,
            premium: 3.0,
            currency: currency.to_owned(),
            fx_rate_to_base: None,
            mark_price: None,
            sold_at_ms: None,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn stock(symbol: &str, mark: f64) -> Position {
        Position {
            account: "U1234567".to_owned(),
            conid: None,
            symbol: symbol.to_owned(),
            description: format!("{symbol} Inc"),
            category: AssetCategory::Stock,
            listing_exchange: "NYSE".to_owned(),
            currency: "USD".to_owned(),
            fx_rate_to_base: None,
            quantity: 10.0,
            cost_basis_price: 90.0,
            cost_basis_money: Some(900.0),
            mark_price: Some(mark),
            position_value: Some(mark * 10.0),
            report_date: None,
        }
    }

    fn quote(last: f64) -> WatchlistQuote {
        WatchlistQuote {
            last: Some(last),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        }
    }

    /// Every stock holding and option underlying is asked about, each ticker once, and every open
    /// option contract as a market of its own. Another currency's underlying is not a dollar quote.
    #[test]
    fn every_stock_and_option_underlying_is_asked_about() {
        let report = ParsedPositions {
            positions: vec![stock("ORCL", 150.0)],
            options: vec![
                put("ORCL", "USD"),
                put("ORCL", "USD"),
                put("SAP", "EUR"),
                put("", "USD"),
            ],
            ..ParsedPositions::default()
        };
        let wanted = wanted(&report, QuoteSources::Yahoo);
        assert_eq!(
            wanted.tickers,
            [(
                "ORCL".to_owned(),
                InstrumentId::new(DataSource::Yahoo, "ORCL")
            )],
            "{wanted:#?}"
        );
        assert_eq!(wanted.contracts.len(), 1, "{wanted:#?}");
        assert_eq!(wanted.contracts[0].0, "ORCL270115P00100000");
    }

    /// A share class is asked under each provider's own spelling, and an underlying the statement
    /// does not hold is asked about as well.
    #[test]
    fn a_share_class_and_an_unheld_underlying_are_asked_about() {
        let mut long = stock("GRAB  271217C00004500", 2.7);
        long.category = AssetCategory::Other("OPT".to_owned());
        long.quantity = 1.0;
        let report = ParsedPositions {
            long_options: vec![long],
            options: vec![put("BRK B", "USD")],
            ..ParsedPositions::default()
        };
        let wanted = wanted(&report, QuoteSources::AlpacaThenYahoo);
        let keys: Vec<&str> = wanted.tickers.iter().map(|(key, _)| key.as_str()).collect();
        assert!(keys.contains(&"BRKB"), "{wanted:#?}");
        assert!(keys.contains(&"GRAB"), "{wanted:#?}");
        assert!(
            wanted.tickers.iter().any(|(key, instrument)| key == "BRKB"
                && instrument.source == DataSource::Yahoo
                && instrument.symbol == "BRK-B"),
            "{wanted:#?}"
        );
        assert!(
            wanted.tickers.iter().any(|(key, instrument)| key == "BRKB"
                && instrument.source == DataSource::Alpaca
                && instrument.symbol == "BRK.B"),
            "{wanted:#?}"
        );
    }

    /// With Alpaca's keys saved, both feeds are asked for each ticker, Alpaca first so its price
    /// wins and Yahoo fills a gap.
    #[test]
    fn an_alpaca_key_asks_both_feeds() {
        let report = ParsedPositions {
            options: vec![put("ORCL", "USD")],
            ..ParsedPositions::default()
        };
        let wanted = wanted(&report, QuoteSources::AlpacaThenYahoo);
        assert_eq!(
            wanted.tickers,
            [
                (
                    "ORCL".to_owned(),
                    InstrumentId::new(DataSource::Alpaca, "ORCL")
                ),
                (
                    "ORCL".to_owned(),
                    InstrumentId::new(DataSource::Yahoo, "ORCL")
                ),
            ]
        );
        assert_eq!(wanted.contracts.len(), 2, "the contract is asked of both");
    }

    /// A book of prices without a coordinator — a test, a gallery — asks Yahoo alone, so no test
    /// depends on the developer's saved Alpaca keys.
    #[test]
    fn a_statement_only_page_asks_yahoo_alone() {
        let quotes = BrokerQuotes::from_book(WatchlistQuoteBook::default());
        assert_eq!(quotes.sources(), QuoteSources::Yahoo);
        assert_eq!(quotes.sources().all(), [DataSource::Yahoo]);
    }

    /// The Alpaca price leads where the book has one, and Yahoo's fills the tickers it has none
    /// for. A quote with no price, or a zero, is no price.
    #[test]
    fn the_alpaca_price_wins_and_yahoo_fills_a_gap() {
        let report = ParsedPositions {
            options: vec![put("ORCL", "USD"), put("NU", "USD")],
            ..ParsedPositions::default()
        };
        let book = WatchlistQuoteBook::default();
        book.apply(HashMap::from([
            (
                InstrumentId::new(DataSource::Alpaca, "ORCL").key(),
                quote(140.0),
            ),
            (
                InstrumentId::new(DataSource::Yahoo, "ORCL").key(),
                quote(150.0),
            ),
            (
                InstrumentId::new(DataSource::Alpaca, "NU").key(),
                quote(0.0),
            ),
            (
                InstrumentId::new(DataSource::Yahoo, "NU").key(),
                quote(13.0),
            ),
        ]));
        let prices = live(&report, &book, QuoteSources::AlpacaThenYahoo);
        assert_eq!(prices.tickers.get("ORCL"), Some(&140.0), "{prices:#?}");
        assert_eq!(prices.tickers.get("NU"), Some(&13.0), "{prices:#?}");
    }

    /// A stock position with no option is quoted for its card, and a quote in the book becomes the
    /// live price keyed the way the card looks it up; a quote with no price is no price.
    #[test]
    fn a_stock_position_is_quoted_for_its_card() {
        let report = ParsedPositions {
            positions: vec![stock("ORCL", 150.0)],
            ..ParsedPositions::default()
        };
        let book = WatchlistQuoteBook::default();
        let ticker = InstrumentId::new(DataSource::Yahoo, "ORCL");
        book.apply(HashMap::from([(ticker.key(), quote(151.0))]));
        let prices = live(&report, &book, QuoteSources::Yahoo);
        assert_eq!(prices.tickers.get("ORCL"), Some(&151.0), "{prices:#?}");

        book.apply(HashMap::from([(
            ticker.key(),
            WatchlistQuote {
                last: None,
                freshness: Freshness::Unavailable,
                ..WatchlistQuote::default()
            },
        )]));
        assert!(live(&report, &book, QuoteSources::Yahoo).tickers.is_empty());
    }

    /// An option contract is a market of its own: its price is read by the contract's key, and the
    /// underlying's quote stays a separate entry.
    #[test]
    fn an_option_contract_is_quoted_for_its_card() {
        let report = ParsedPositions {
            options: vec![put("ORCL", "USD")],
            ..ParsedPositions::default()
        };
        let book = WatchlistQuoteBook::default();
        let contract = InstrumentId::new(DataSource::Yahoo, "ORCL270115P00100000");
        book.apply(HashMap::from([(contract.key(), quote(0.75))]));
        let prices = live(&report, &book, QuoteSources::Yahoo);
        assert_eq!(
            prices.contracts.get("ORCL270115P00100000"),
            Some(&0.75),
            "{prices:#?}"
        );
        assert!(
            prices.tickers.is_empty(),
            "the underlying has no quote in this book"
        );
    }

    /// A share-class underlying is keyed by its normalized ticker even when the provider spells it
    /// with a dash or a dot.
    #[test]
    fn the_books_quote_becomes_a_live_price() {
        let report = ParsedPositions {
            options: vec![put("BRK B", "USD")],
            ..ParsedPositions::default()
        };
        let book = WatchlistQuoteBook::default();
        let ticker = InstrumentId::new(DataSource::Yahoo, "BRK-B");
        book.apply(HashMap::from([(ticker.key(), quote(420.0))]));
        let prices = live(&report, &book, QuoteSources::Yahoo);
        assert_eq!(prices.tickers.get("BRKB"), Some(&420.0), "{prices:#?}");
    }
    /// Interactive Brokers leads the share and option-contract quotes, Alpaca follows when its
    /// keys are saved, and Yahoo fills a gap.
    #[test]
    fn ibkr_leads_shares_and_option_contracts() {
        let report = ParsedPositions {
            positions: vec![stock("ORCL", 150.0)],
            options: vec![put("ORCL", "USD")],
            ..ParsedPositions::default()
        };
        let first = wanted(&report, QuoteSources::IbkrThenAlpacaThenYahoo);
        let ticker_sources: Vec<DataSource> =
            first.tickers.iter().map(|(_, id)| id.source).collect();
        assert_eq!(
            ticker_sources,
            [DataSource::Ibkr, DataSource::Alpaca, DataSource::Yahoo]
        );
        let contract_sources: Vec<DataSource> =
            first.contracts.iter().map(|(_, id)| id.source).collect();
        assert_eq!(
            contract_sources,
            [DataSource::Ibkr, DataSource::Alpaca, DataSource::Yahoo]
        );

        let second = wanted(&report, QuoteSources::IbkrThenYahoo);
        let contract_sources: Vec<DataSource> =
            second.contracts.iter().map(|(_, id)| id.source).collect();
        assert_eq!(contract_sources, [DataSource::Ibkr, DataSource::Yahoo]);
    }
}
