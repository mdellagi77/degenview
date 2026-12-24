//! Option chains on Interactive Brokers: the expiries and strikes the program lists for a US
//! share, and the quotes of one expiry's contracts.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::error::ProviderError;
use crate::venue::options::{OptionChain, OptionChains, OptionQuote};
use degenview_market_core::market::option_price::days_to_expiry;

impl OptionChains for Ibkr {
    fn fetch_option_chain(
        &self,
        underlying: &str,
        expiry: Option<i64>,
    ) -> Result<OptionChain, ProviderError> {
        let underlying = wire::id(&wire::typed(underlying));
        let data = self
            .gateway
            .option_chain(&underlying, expiry)
            .map_err(provider_error)?;
        // The program still names the date that ended the day before, which has no contracts.
        let now = self.clock.now_ms();
        let expiries: Vec<i64> = data
            .expiries
            .into_iter()
            .filter(|day| days_to_expiry(*day, now).is_some())
            .collect();
        let expiry = data.expiry.filter(|day| expiries.contains(day));
        let (calls, puts) = if expiry == data.expiry {
            (data.calls, data.puts)
        } else {
            (Vec::new(), Vec::new())
        };
        let quote = |quote: crate::ports::gateway::OptionChainQuote| OptionQuote {
            symbol: quote.symbol,
            strike: quote.strike,
            last: quote.last,
            bid: quote.bid,
            ask: quote.ask,
            volume: quote.volume,
            open_interest: quote.open_interest,
            implied_volatility: quote.implied_volatility,
            in_the_money: quote.in_the_money,
        };
        Ok(OptionChain {
            underlying: data.underlying,
            underlying_price: data.underlying_price,
            expiries,
            expiry,
            calls: calls.into_iter().map(quote).collect(),
            puts: puts.into_iter().map(quote).collect(),
        })
    }
}
