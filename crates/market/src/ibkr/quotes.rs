//! Watchlist prices: the program's latest trade of each share and the close before it, one call
//! for a round. A trade outside the regular session also carries the extended-hours quote against
//! the last regular-hours trade. A share it has no price for (not listed, or no subscription) is
//! left out of the answer, so it is shown as having none.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::error::{ProviderError, Scope};
use crate::ports::gateway::Price;
use crate::venue::quotes::{Fetched, Outcome, QuoteRequest, QuoteSource};
use degenview_market_core::DataSource;
use degenview_market_core::exchange::Market;
use degenview_market_core::market::option::OptionContract;
use degenview_market_core::market::quote::{ExtendedQuote, ExtendedSession, SourceQuote};
use degenview_market_core::market::session;
use std::collections::HashMap;

/// The most shares priced in one round: the program lets a connection hold some 100 prices.
const BATCH: usize = 50;

impl QuoteSource for Ibkr {
    fn batch_size(&self, _market: Market) -> usize {
        BATCH
    }

    fn fetch_quotes(
        &self,
        _market: Market,
        requests: &[QuoteRequest],
    ) -> Result<Fetched, ProviderError> {
        let (contracts, shares): (Vec<&QuoteRequest>, Vec<&QuoteRequest>) = requests
            .iter()
            .partition(|request| DataSource::Ibkr.option(request.symbol.as_str()).is_some());
        if shares.is_empty() {
            return Ok(Fetched::from_quotes(self.option_quotes(&contracts)?));
        }
        if contracts.is_empty() {
            return Ok(Fetched::from_quotes(self.share_quotes(&shares)?));
        }
        let mut outcome = Outcome::default();
        let answers = [
            (&contracts, self.option_quotes(&contracts)),
            (&shares, self.share_quotes(&shares)),
        ];
        for (asked, answer) in answers {
            match answer {
                Ok(quotes) => outcome.quotes.extend(quotes),
                Err(failure) if failure.kind.scope() == Scope::Symbol => return Err(failure),
                Err(failure) => {
                    let symbols = asked
                        .iter()
                        .map(|request| request.symbol.as_str().to_owned())
                        .collect();
                    outcome.absorb(Outcome::failing(symbols, failure));
                }
            }
        }
        Ok(outcome.into())
    }
}

impl Ibkr {
    fn share_quotes(
        &self,
        requests: &[&QuoteRequest],
    ) -> Result<HashMap<String, SourceQuote>, ProviderError> {
        let tickers: Vec<String> = requests
            .iter()
            .map(|request| wire::ticker(request.symbol.as_str()))
            .collect();
        let asked: Vec<&str> = tickers.iter().map(String::as_str).collect();
        let prices = self.gateway.prices(&asked).map_err(provider_error)?;
        let by_ticker: HashMap<String, _> = prices
            .into_iter()
            .map(|price| (price.ticker.clone(), price))
            .collect();
        let now_ms = self.clock.now_ms();
        Ok(requests
            .iter()
            .zip(&tickers)
            .filter_map(|(request, ticker)| {
                let price = by_ticker.get(ticker)?;
                Some((
                    request.symbol.as_str().to_owned(),
                    SourceQuote {
                        price: price.last,
                        previous_day_price: price.previous_close,
                        timestamp_ms: Some(price.at_ms),
                        market_closed: price.closed,
                        extended: extended_quote(price, now_ms),
                        ..SourceQuote::default()
                    },
                ))
            })
            .collect())
    }

    fn option_quotes(
        &self,
        requests: &[&QuoteRequest],
    ) -> Result<HashMap<String, SourceQuote>, ProviderError> {
        let contracts: Vec<(String, OptionContract)> = requests
            .iter()
            .filter_map(|request| {
                let symbol = request.symbol.as_str().to_owned();
                let contract = DataSource::Ibkr.option(&symbol)?;
                Some((symbol, contract))
            })
            .collect();
        let pairs: Vec<(&str, &OptionContract)> = contracts
            .iter()
            .map(|(symbol, contract)| (symbol.as_str(), contract))
            .collect();
        let prices = self.gateway.option_prices(&pairs).map_err(provider_error)?;
        let by_symbol: HashMap<String, _> = prices
            .into_iter()
            .map(|price| (price.symbol.clone(), price))
            .collect();
        Ok(contracts
            .into_iter()
            .filter_map(|(symbol, _)| {
                let price = by_symbol.get(&symbol)?;
                Some((
                    symbol,
                    SourceQuote {
                        price: price.last,
                        previous_day_price: price.previous_close,
                        bid: price.bid,
                        ask: price.ask,
                        timestamp_ms: Some(price.at_ms),
                        market_closed: price.closed,
                        ..SourceQuote::default()
                    },
                ))
            })
            .collect())
    }
}

/// The pre or post market price a share last traded at, when the last trade is outside the regular
/// session. The program's last regular-hours trade (`LastRthTrade`) is the close the extended
/// price moves from; its `Close` tick is the close before that one where they differ.
fn extended_quote(price: &Price, now_ms: i64) -> Option<ExtendedQuote> {
    let clock = session::extended_session(now_ms)?;
    let session = match clock {
        ExtendedSession::Pre => ExtendedSession::Pre,
        ExtendedSession::Post | ExtendedSession::Overnight => ExtendedSession::Post,
    };
    let regular_close = match clock {
        // After the close only today's last regular-hours trade is the close the extended trade
        // moved from; before the open or in the night, the previous close is the same close.
        ExtendedSession::Post => price.rth_last,
        ExtendedSession::Pre | ExtendedSession::Overnight => {
            price.rth_last.or(price.previous_close)
        }
    }?;
    let last = price.last;
    if !last.is_finite() || last <= 0.0 || !regular_close.is_finite() || regular_close <= 0.0 {
        return None;
    }
    // No extended trade since the regular close: the quote is the regular session's price.
    if (last - regular_close).abs() < 1e-9 {
        return None;
    }
    let date = session::trade_date(now_ms);
    let close_day = match (session, clock) {
        (ExtendedSession::Pre, _) | (_, ExtendedSession::Overnight) => previous_trading_day(date),
        _ => date,
    };
    let quote = ExtendedQuote {
        session,
        price: last,
        timestamp_ms: now_ms,
        regular_close,
        previous_close: price
            .previous_close
            .filter(|close| (close - regular_close).abs() > 1e-9),
        regular_close_ms: session::close_ms(close_day),
    };
    quote.holds_at(now_ms).then_some(quote)
}

fn previous_trading_day(mut day: i64) -> i64 {
    loop {
        day -= 1;
        if session::is_trading_day(day) {
            return day;
        }
    }
}
