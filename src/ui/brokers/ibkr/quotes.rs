//! The app's quote feed on the IBKR page: which option underlyings the statement does not price,
//! the Yahoo ticker each is asked under, and the live marks the option cards read.
//!
//! A statement is a snapshot, and it often holds no price for an underlying it sold an option
//! against (ORCL with no ORCL shares; an index or a ticker the query leaves out). Moneyness is the
//! one figure that may use a live price without turning the page into a live account, so it does,
//! and says so. Option last price, P&L, account value and assignment stay the statement's.
//!
//! The page asks the coordinator for those underlyings on every frame it draws. The demand is
//! leased (`set_sidebar_demand`), so a tab that stops drawing — a background tab, a hidden or
//! covered window — stops costing requests by itself.

use super::derive;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::ui::brokers::BrokerQuotes;
use degenview_broker_core::option::parse_occ;
use degenview_broker_core::{ParsedPositions, market_key};
use degenview_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;

/// The source the page asks for an underlying the statement does not price: Yahoo's keyless stock
/// feed, which the app's stock charts fall back on without an Alpaca key. Only a USD option is asked
/// about, so the quote is in the option's own currency.
const SOURCE: DataSource = DataSource::Yahoo;

/// The quote-demand owner of the IBKR page: clear of the tab ids the sidebars use, the tab strips
/// (`1 << 60`), the portfolio cards (`1 << 61`), the alert sheet (`1 << 62`) and the symbol picker
/// (`1 << 61` plus a tab). Leased, so it lapses when the page stops drawing.
const OWNER: u64 = u64::MAX - 3;

/// The ticker Yahoo knows an IBKR underlying by: upper-cased, the space in a share class written as
/// a dash (`BRK B` is `BRK-B`, `grab` is `GRAB`).
pub(super) fn yahoo_symbol(underlying: &str) -> String {
    underlying.trim().to_ascii_uppercase().replace(' ', "-")
}

/// The underlyings whose option cards have no statement price to read moneyness from, as the quote
/// feed names them, keyed by [`market_key`]. Only USD options: another currency's price is not a
/// dollar quote.
pub(super) fn instruments(report: &ParsedPositions) -> Vec<(String, InstrumentId)> {
    let priced = derive::marks(report);
    let mut wanted: Vec<(String, InstrumentId)> = Vec::new();
    let mut want = |underlying: &str, currency: &str| {
        if !currency.eq_ignore_ascii_case("USD") {
            return;
        }
        let key = market_key(underlying);
        if key.is_empty()
            || priced.contains_key(&key)
            || wanted.iter().any(|(seen, _)| *seen == key)
        {
            return;
        }
        wanted.push((key, InstrumentId::new(SOURCE, yahoo_symbol(underlying))));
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

/// The live marks to hand the option legs: each unpriced underlying's latest quote, by
/// [`market_key`]. A quote with no price is no mark, never a zero.
pub(super) fn live_marks(
    report: &ParsedPositions,
    book: &WatchlistQuoteBook,
) -> HashMap<String, f64> {
    instruments(report)
        .into_iter()
        .filter_map(|(key, instrument)| {
            book.get(&instrument)
                .and_then(|quote| quote.last)
                .map(|last| (key, last))
        })
        .collect()
}

/// Asks the coordinator for the underlyings the statement does not price while the page draws. A
/// page with no statement asks for none, which drops any demand the previous one held. No
/// coordinator (a test, a gallery) means no quote access: the cards read the statement alone.
pub(super) fn demand(report: Option<&ParsedPositions>, quotes: &BrokerQuotes) {
    let Some(coordinator) = quotes.coordinator() else {
        return;
    };
    let instruments = report.map_or_else(Vec::new, |report| {
        instruments(report)
            .into_iter()
            .map(|(_, instrument)| instrument)
            .collect()
    });
    coordinator.set_sidebar_demand(OWNER, instruments, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
    use degenview_broker_core::{OptionRight, SoldOption};
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;

    fn at(days: i64) -> i64 {
        session::at_local(days_from_civil(2027, 1, 1) + days, session::OPEN_MS)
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

    fn quote(last: f64) -> WatchlistQuote {
        WatchlistQuote {
            last: Some(last),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        }
    }

    /// The ticker Yahoo knows: upper-cased, with the space of a share class as a dash.
    #[test]
    fn an_ibkr_ticker_is_written_the_way_yahoo_names_it() {
        assert_eq!(yahoo_symbol("grab"), "GRAB");
        assert_eq!(yahoo_symbol(" BRK B "), "BRK-B");
        assert_eq!(yahoo_symbol("ORCL"), "ORCL");
    }

    /// Only a USD option for an underlying the statement does not price is asked about, and a
    /// second contract on the same ticker asks once.
    #[test]
    fn only_unpriced_usd_underlyings_are_asked_about() {
        let report = ParsedPositions {
            options: vec![
                put("ORCL", "USD"),
                put("ORCL", "USD"),
                put("SAP", "EUR"),
                put("", "USD"),
            ],
            ..ParsedPositions::default()
        };
        let wanted = instruments(&report);
        assert_eq!(wanted.len(), 1, "{wanted:#?}");
        assert_eq!(wanted[0].0, "ORCL");
        assert_eq!(wanted[0].1, InstrumentId::new(DataSource::Yahoo, "ORCL"));
    }

    /// An underlying the statement prices is not asked about: the statement's own mark is the one
    /// the cards read.
    #[test]
    fn an_underlying_the_statement_prices_is_not_asked_about() {
        let report = ParsedPositions {
            positions: vec![degenview_broker_core::Position {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "ORCL".to_owned(),
                description: "Oracle".to_owned(),
                category: degenview_broker_core::AssetCategory::Stock,
                listing_exchange: "NYSE".to_owned(),
                currency: "USD".to_owned(),
                fx_rate_to_base: None,
                quantity: 10.0,
                cost_basis_price: 90.0,
                cost_basis_money: Some(900.0),
                mark_price: Some(150.0),
                position_value: Some(1_500.0),
                report_date: None,
            }],
            options: vec![put("ORCL", "USD")],
            ..ParsedPositions::default()
        };
        assert!(instruments(&report).is_empty());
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
        let marks = live_marks(&report, &book);
        assert_eq!(marks.get("BRKB"), Some(&420.0), "{marks:#?}");

        book.apply(HashMap::from([(
            ticker.key(),
            WatchlistQuote {
                last: None,
                freshness: Freshness::Unavailable,
                ..WatchlistQuote::default()
            },
        )]));
        assert!(live_marks(&report, &book).is_empty());
    }
}
