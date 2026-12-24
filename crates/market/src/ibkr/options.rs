//! Option chains on Interactive Brokers: the expiries and strikes the program lists for a US
//! share, and the quotes of one expiry's contracts.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::error::ProviderError;
use crate::venue::options::{OptionChain, OptionChains, OptionQuote};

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
            expiries: data.expiries,
            expiry: data.expiry,
            calls: data.calls.into_iter().map(quote).collect(),
            puts: data.puts.into_iter().map(quote).collect(),
        })
    }
}
