//! The account's stock positions, as the tickers a watchlist can quote.
//!
//! A statement names each holding the way IBKR writes it (`BRK B` for a share class), while a
//! watchlist row is a market of one provider, whose ticker is written that provider's own way
//! (`BRK-B` on Yahoo Finance, `BRK.B` on Alpaca). Only US listings have a market in this app, so a
//! holding on any other exchange is left out rather than shown as a lookalike somewhere else.
//!
//! An option is no market of its own here: the row is the stock under it, which the provider then
//! confirms it lists.

use degenview_broker_core::{ParsedPositions, option};
use degenview_market_core::DataSource;
use degenview_market_core::market::venue;
use std::collections::HashSet;

/// One stock position, as the ticker the chosen provider lists it under.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    /// The ticker as the provider writes it.
    pub symbol: String,
    /// The company, as the statement names it; empty when it names none.
    pub name: String,
}

/// The stock positions of `positions` that a watchlist can quote — the shares held, and the shares
/// under the options held — in the order the statement lists them, each market once.
pub fn candidates(positions: &ParsedPositions, source: DataSource) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut keep = |ticker: &str, name: &str| {
        let symbol = symbol_for(ticker, source);
        if !symbol.is_empty() && seen.insert(symbol.clone()) {
            found.push(Candidate {
                symbol,
                name: name.trim().to_owned(),
            });
        }
    };
    for position in &positions.positions {
        if position.category.is_stock() && is_us_listing(&position.listing_exchange) {
            keep(&position.symbol, &position.description);
        }
    }
    // A long option's row says what the contract is, not what it is on: its underlying is in the
    // symbol. A short one names it, and only while it is still open.
    for position in &positions.long_options {
        if let Some(contract) = option::parse_occ(&position.symbol) {
            keep(&contract.underlying, "");
        }
    }
    for sold in positions
        .options
        .iter()
        .filter(|option| !option.is_closed())
    {
        keep(&sold.underlying, "");
    }
    found
}

/// Whether a stock on the exchange IBKR names is one the app has a market for: a US listing, which
/// Alpaca and Yahoo Finance serve. IBKR usually writes the exchange the way TradingView does and
/// `ISLAND` for a Nasdaq listing.
fn is_us_listing(exchange: &str) -> bool {
    let exchange = exchange.trim();
    venue::US_EXCHANGES
        .iter()
        .any(|known| known.eq_ignore_ascii_case(exchange))
        || exchange.eq_ignore_ascii_case("ISLAND")
}

/// `ticker` as `source` writes it: a share class's space becomes the separator its provider uses,
/// and a ticker that is no symbol at all (a foreign character, a stray mark) is empty.
fn symbol_for(ticker: &str, source: DataSource) -> String {
    let separator = if source == DataSource::Alpaca {
        '.'
    } else {
        '-'
    };
    let mut symbol = String::with_capacity(ticker.len());
    let mut after_separator = false;
    for character in ticker.trim().chars() {
        if character.is_ascii_alphanumeric() {
            symbol.push(character.to_ascii_uppercase());
            after_separator = false;
        } else if character.is_whitespace() || matches!(character, '/' | '.' | '-' | '_') {
            if !after_separator && !symbol.is_empty() {
                symbol.push(separator);
                after_separator = true;
            }
        } else {
            return String::new();
        }
    }
    let trimmed = symbol.trim_end_matches(separator);
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption};

    fn stock(symbol: &str, exchange: &str, description: &str) -> Position {
        Position {
            account: "U1234567".into(),
            conid: None,
            symbol: symbol.into(),
            description: description.into(),
            category: AssetCategory::Stock,
            listing_exchange: exchange.into(),
            currency: "USD".into(),
            fx_rate_to_base: None,
            quantity: 10.0,
            cost_basis_price: 100.0,
            cost_basis_money: Some(1_000.0),
            mark_price: None,
            position_value: None,
            report_date: None,
        }
    }

    fn option(underlying: &str) -> Position {
        Position {
            category: AssetCategory::Other("OPT".into()),
            symbol: format!("{underlying:<6}260116C00200000"),
            description: format!("{underlying} call"),
            ..stock("", "NASDAQ", "")
        }
    }

    fn sold(underlying: &str, closed: bool) -> SoldOption {
        SoldOption {
            underlying: underlying.into(),
            symbol: format!("{underlying:<6}260116C00200000"),
            conid: None,
            right: OptionRight::Call,
            strike: 200.0,
            expiry_ms: 1_768_521_600_000,
            contracts: 1.0,
            premium: 5.0,
            currency: "USD".into(),
            fx_rate_to_base: None,
            mark_price: None,
            sold_at_ms: None,
            closed_at_ms: closed.then_some(1_760_000_000_000),
            bought_back: None,
        }
    }

    fn statement(positions: Vec<Position>) -> ParsedPositions {
        ParsedPositions {
            positions,
            ..ParsedPositions::default()
        }
    }

    #[test]
    fn a_us_stock_is_a_candidate_named_by_its_company() {
        let parsed = statement(vec![stock("AAPL", "NASDAQ", "Apple Inc")]);
        assert_eq!(
            candidates(&parsed, DataSource::Yahoo),
            vec![Candidate {
                symbol: "AAPL".into(),
                name: "Apple Inc".into(),
            }]
        );
    }

    #[test]
    fn a_share_class_takes_the_separator_of_the_provider() {
        let parsed = statement(vec![stock("BRK B", "NYSE", "Berkshire Hathaway")]);
        assert_eq!(candidates(&parsed, DataSource::Yahoo)[0].symbol, "BRK-B");
        assert_eq!(candidates(&parsed, DataSource::Alpaca)[0].symbol, "BRK.B");
        // A class already written with a mark is read the same way.
        let dotted = statement(vec![stock("BRK.B", "NYSE", "Berkshire Hathaway")]);
        assert_eq!(candidates(&dotted, DataSource::Yahoo)[0].symbol, "BRK-B");
    }

    #[test]
    fn a_listing_outside_the_states_is_left_out() {
        let parsed = statement(vec![
            stock("SAP", "IBIS", "SAP SE"),
            stock("AAPL", "NASDAQ", "Apple Inc"),
        ]);
        let found = candidates(&parsed, DataSource::Yahoo);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].symbol, "AAPL");
    }

    #[test]
    fn a_bond_or_a_currency_is_not_a_row() {
        let mut bond = stock("US912828", "NASDAQ", "A treasury");
        bond.category = AssetCategory::Other("BOND".into());
        let mut cash = stock("EUR.USD", "IDEALPRO", "Euro");
        cash.category = AssetCategory::Other("CASH".into());
        let parsed = statement(vec![bond, cash]);
        assert!(candidates(&parsed, DataSource::Yahoo).is_empty());
    }

    #[test]
    fn a_long_option_adds_the_stock_under_it() {
        let parsed = ParsedPositions {
            long_options: vec![option("AAPL")],
            ..ParsedPositions::default()
        };
        let found = candidates(&parsed, DataSource::Yahoo);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].symbol, "AAPL");
        assert!(
            found[0].name.is_empty(),
            "a contract's description is not the company's name"
        );
        // A share class reads through the contract's padded ticker too.
        let class = ParsedPositions {
            long_options: vec![option("BRK B")],
            ..ParsedPositions::default()
        };
        assert_eq!(candidates(&class, DataSource::Yahoo)[0].symbol, "BRK-B");
        assert_eq!(candidates(&class, DataSource::Alpaca)[0].symbol, "BRK.B");
    }

    #[test]
    fn a_sold_option_adds_its_underlying_only_while_it_is_open() {
        let open = ParsedPositions {
            options: vec![sold("TSLA", false)],
            ..ParsedPositions::default()
        };
        assert_eq!(candidates(&open, DataSource::Yahoo)[0].symbol, "TSLA");
        let closed = ParsedPositions {
            options: vec![sold("TSLA", true)],
            ..ParsedPositions::default()
        };
        assert!(
            candidates(&closed, DataSource::Yahoo).is_empty(),
            "a closed trade is no holding"
        );
    }

    #[test]
    fn an_underlying_the_account_also_holds_is_one_row() {
        let parsed = ParsedPositions {
            positions: vec![stock("AAPL", "NASDAQ", "Apple Inc")],
            long_options: vec![option("AAPL")],
            options: vec![sold("AAPL", false)],
            ..ParsedPositions::default()
        };
        assert_eq!(candidates(&parsed, DataSource::Yahoo).len(), 1);
    }

    #[test]
    fn a_market_listed_twice_is_one_row() {
        let parsed = statement(vec![
            stock("AAPL", "NASDAQ", "Apple Inc"),
            stock("AAPL", "ISLAND", "Apple Inc"),
        ]);
        assert_eq!(candidates(&parsed, DataSource::Yahoo).len(), 1);
    }

    #[test]
    fn the_order_is_the_statement_s() {
        let parsed = statement(vec![
            stock("MSFT", "NASDAQ", "Microsoft"),
            stock("AAPL", "NASDAQ", "Apple Inc"),
        ]);
        let found: Vec<String> = candidates(&parsed, DataSource::Yahoo)
            .into_iter()
            .map(|candidate| candidate.symbol)
            .collect();
        assert_eq!(found, ["MSFT", "AAPL"]);
    }

    #[test]
    fn a_ticker_that_is_no_symbol_is_left_out() {
        let parsed = statement(vec![stock("BRK B€", "NYSE", "Berkshire")]);
        assert!(candidates(&parsed, DataSource::Yahoo).is_empty());
    }
}
