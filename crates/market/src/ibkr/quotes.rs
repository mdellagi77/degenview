//! Watchlist prices: the program's latest trade of each share and the close before it, one call
//! for a round. A share it has no price for (not listed, or no subscription) is left out of the
//! answer, so it is shown as having none.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::error::{ProviderError, Scope};
use crate::venue::quotes::{Fetched, Outcome, QuoteRequest, QuoteSource};
use degenview_market_core::DataSource;
use degenview_market_core::exchange::Market;
use degenview_market_core::market::option::OptionContract;
use degenview_market_core::market::quote::SourceQuote;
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
