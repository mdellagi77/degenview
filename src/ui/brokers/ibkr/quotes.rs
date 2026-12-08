//! The app's quote feed on the IBKR page: every USD option underlying, the Alpaca and Yahoo
//! tickers each is asked under, and the live marks the option cards read.
//!
//! A statement is a snapshot, and its own underlying mark can be hours old. Moneyness is the one
//! figure that may use a live price without turning the page into a live account, so it does: the
//! latest quote first, the statement's mark as the fallback, and the card says so. Alpaca's price
//! leads when its keys are saved, and Yahoo fills a gap; without an Alpaca key only Yahoo is asked.
//! Option last price, P&L, account value, cash, year to date and assignment stay the statement's.
//!
//! The page asks the coordinator for those underlyings on every frame it draws. The demand is
//! leased (`set_sidebar_demand`), so a tab that stops drawing — a background tab, a hidden or
//! covered window — stops costing requests by itself.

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

/// The ticker both stock feeds know an IBKR underlying by: upper-cased, the space in a share class
/// written as a dash (`BRK B` is `BRK-B`, `grab` is `GRAB`).
pub(super) fn feed_symbol(underlying: &str) -> String {
    underlying.trim().to_ascii_uppercase().replace(' ', "-")
}

/// Every USD option underlying, keyed by [`market_key`] and paired with the instruments to ask, in
/// the order their prices are preferred. One entry per underlying, however many contracts and legs
/// sit on it. Only USD options: another currency's price is not a dollar quote.
pub(super) fn instruments(
    report: &ParsedPositions,
    sources: QuoteSources,
) -> Vec<(String, InstrumentId)> {
    let mut wanted: Vec<(String, InstrumentId)> = Vec::new();
    let mut want = |underlying: &str, currency: &str| {
        if !currency.eq_ignore_ascii_case("USD") {
            return;
        }
        let key = market_key(underlying);
        if key.is_empty() || wanted.iter().any(|(seen, _)| *seen == key) {
            return;
        }
        let symbol = feed_symbol(underlying);
        for source in sources.all() {
            wanted.push((key.clone(), InstrumentId::new(*source, symbol.as_str())));
        }
    };
    for option in report.options.iter().filter(|option| !option.is_closed()) {
        want(&option.underlying, &option.currency);
    }
    for position in &report.long_options {
        if let Some(contract) = parse_occ(&position.symbol) {
            want(&contract.underlying, &position.currency);
        }
    }
    // A long option the typed reader kept among the positions instead of beside them.
    for position in report
        .positions
        .iter()
        .filter(|position| position.category.is_option() && position.quantity > 0.0)
    {
        if let Some(contract) = parse_occ(&position.symbol) {
            want(&contract.underlying, &position.currency);
        }
    }
    wanted
}

/// The live marks to hand the option legs: each underlying's latest price from the preferred
/// source that has one, by [`market_key`]. A quote with no price, or a zero, is no mark.
pub(super) fn live_marks(
    report: &ParsedPositions,
    book: &WatchlistQuoteBook,
    sources: QuoteSources,
) -> HashMap<String, f64> {
    let mut marks = HashMap::new();
    for (key, instrument) in instruments(report, sources) {
        let Some(last) = book
            .get(&instrument)
            .and_then(|quote| quote.last)
            .filter(|last| *last > 0.0)
        else {
            continue;
        };
        // The instruments are listed best source first, so the first price for a key wins.
        marks.entry(key).or_insert(last);
    }
    marks
}

/// Asks the coordinator for every USD option underlying while the page draws, in the sources the
/// page prefers. A page with no statement asks for none, which drops any demand the previous one
/// held. No coordinator (a test, a gallery) means no quote access: the cards read the statement
/// alone.
pub(super) fn demand(report: Option<&ParsedPositions>, quotes: &BrokerQuotes) {
    let Some(coordinator) = quotes.coordinator() else {
        return;
    };
    let mut seen = HashSet::new();
    let instruments = report.map_or_else(Vec::new, |report| {
        instruments(report, quotes.sources())
            .into_iter()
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

    /// The ticker both feeds know: upper-cased, with the space of a share class as a dash.
    #[test]
    fn an_ibkr_ticker_is_written_the_way_the_feeds_name_it() {
        assert_eq!(feed_symbol("grab"), "GRAB");
        assert_eq!(feed_symbol(" BRK B "), "BRK-B");
        assert_eq!(feed_symbol("ORCL"), "ORCL");
    }

    /// Every USD option underlying is asked about, held by the statement or not, and a second
    /// contract on the same ticker asks once. Another currency's underlying is not a dollar quote.
    #[test]
    fn every_usd_option_underlying_is_asked_about() {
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
        let wanted = instruments(&report, QuoteSources::Yahoo);
        assert_eq!(wanted.len(), 1, "{wanted:#?}");
        assert_eq!(wanted[0].0, "ORCL");
        assert_eq!(wanted[0].1, InstrumentId::new(DataSource::Yahoo, "ORCL"));
    }

    /// An underlying the statement does not hold is asked about as well, and a long option's
    /// underlying is asked once however it is held.
    #[test]
    fn an_unheld_underlying_is_asked_about() {
        let mut long = stock("GRAB  271217C00004500", 2.7);
        long.category = AssetCategory::Other("OPT".to_owned());
        long.quantity = 1.0;
        let report = ParsedPositions {
            long_options: vec![long],
            options: vec![put("ORCL", "USD")],
            ..ParsedPositions::default()
        };
        let wanted = instruments(&report, QuoteSources::Yahoo);
        let keys: Vec<&str> = wanted.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["ORCL", "GRAB"], "{wanted:#?}");
        assert!(
            wanted
                .iter()
                .all(|(_, instrument)| instrument.source == DataSource::Yahoo)
        );
    }

    /// With Alpaca's keys saved, both feeds are asked for each underlying, Alpaca first so its
    /// price wins and Yahoo fills a gap.
    #[test]
    fn an_alpaca_key_asks_both_feeds() {
        let report = ParsedPositions {
            options: vec![put("ORCL", "USD")],
            ..ParsedPositions::default()
        };
        let wanted = instruments(&report, QuoteSources::AlpacaThenYahoo);
        assert_eq!(
            wanted,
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
    }

    /// A book of prices without a coordinator — a test, a gallery — asks Yahoo alone, so no test
    /// depends on the developer's saved Alpaca keys.
    #[test]
    fn a_statement_only_page_asks_yahoo_alone() {
        let quotes = BrokerQuotes::from_book(WatchlistQuoteBook::default());
        assert_eq!(quotes.sources(), QuoteSources::Yahoo);
        assert_eq!(quotes.sources().all(), [DataSource::Yahoo]);
    }

    /// The Alpaca price leads where the book has one, and Yahoo's fills the underlyings it has
    /// none for. A quote with no price, or a zero, is no mark.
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
        let marks = live_marks(&report, &book, QuoteSources::AlpacaThenYahoo);
        assert_eq!(marks.get("ORCL"), Some(&140.0), "{marks:#?}");
        assert_eq!(marks.get("NU"), Some(&13.0), "{marks:#?}");
    }

    /// A quote in the book becomes the underlying's live mark, keyed the way the cards look it up;
    /// a quote with no price is no mark.
    #[test]
    fn the_books_quote_becomes_a_live_mark() {
        let report = ParsedPositions {
            options: vec![put("BRK B", "USD")],
            ..ParsedPositions::default()
        };
        let book = WatchlistQuoteBook::default();
        let ticker = InstrumentId::new(DataSource::Yahoo, "BRK-B");
        book.apply(HashMap::from([(ticker.key(), quote(420.0))]));
        let marks = live_marks(&report, &book, QuoteSources::Yahoo);
        assert_eq!(marks.get("BRKB"), Some(&420.0), "{marks:#?}");

        book.apply(HashMap::from([(
            ticker.key(),
            WatchlistQuote {
                last: None,
                freshness: Freshness::Unavailable,
                ..WatchlistQuote::default()
            },
        )]));
        assert!(live_marks(&report, &book, QuoteSources::Yahoo).is_empty());
    }
}
