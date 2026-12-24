//! The shares and funds the program lists, found by the program's own symbol search, kept to those
//! listed in the US and priced in dollars: the markets this source charts.

use super::Ibkr;
use super::wire::{self, provider_error};
use crate::catalog::search::WIDE_HITS;
use crate::error::ProviderError;
use crate::ports::gateway::Share;
use crate::venue::search::{Cut, Found, NAME_SEPARATOR, SearchResult, StockListing, SymbolSearch};
use degenview_market_core::DataSource;
use degenview_market_core::market::asset_name::company_name;
use degenview_market_core::market::option;

/// The US exchanges the program names a share's primary listing by. The over-the-counter markets
/// (`PINK`, `OTC`) are left out: their shares trade on other hours and in other ways.
const US_EXCHANGES: [&str; 7] = ["NASDAQ", "NYSE", "AMEX", "ARCA", "NYSEARCA", "BATS", "IEX"];

/// Whether `share` is one this source charts.
fn is_listed_here(share: &Share) -> bool {
    share.currency.eq_ignore_ascii_case("USD")
        && US_EXCHANGES
            .iter()
            .any(|exchange| share.exchange.eq_ignore_ascii_case(exchange))
}

impl Ibkr {
    /// What the program lists `ticker` as, for a chart's header: the company and exchange it
    /// names. Only the US dollar shares and funds this source charts are listed; `None` for the
    /// rest.
    pub fn stock_listing(&self, ticker: &str) -> Result<Option<StockListing>, ProviderError> {
        let pattern = wire::typed(ticker);
        if pattern.is_empty() {
            return Ok(None);
        }
        let wanted = wire::ticker(&pattern);
        let shares = self.gateway.search(&wanted).map_err(provider_error)?;
        Ok(shares
            .iter()
            .filter(|share| is_listed_here(share))
            .find(|share| share.ticker.eq_ignore_ascii_case(&wanted))
            .map(|share| StockListing {
                company: company_name(&share.name),
                exchange: Some(share.exchange.clone()),
            }))
    }
}

impl SymbolSearch for Ibkr {
    fn search_tickers(&self, query: &str) -> Result<Found, ProviderError> {
        let pattern = wire::typed(query);
        if pattern.is_empty() {
            return Ok(Found::none());
        }
        // A whole contract symbol names its market itself; the program's symbol search knows no
        // options. Offered only with the program there to chart it.
        if let Some(contract) = option::parse(&pattern) {
            self.gateway.check().map_err(provider_error)?;
            let id = pattern.to_uppercase();
            let hit = SearchResult::new(
                DataSource::Ibkr,
                format!("{id}{NAME_SEPARATOR}{}", contract.name()),
                id.clone(),
            );
            return Ok(Found::ranked(vec![hit], id, Cut::First(WIDE_HITS)));
        }
        // The program knows a class share by its space (`BRK B`) and finds nothing for the dot.
        let shares = self
            .gateway
            .search(&wire::ticker(&pattern))
            .map_err(provider_error)?;
        let hits = shares
            .iter()
            .filter(|share| is_listed_here(share))
            .map(|share| {
                let id = wire::id(&share.ticker);
                SearchResult::new(
                    DataSource::Ibkr,
                    format!("{id}{NAME_SEPARATOR}{}", company_name(&share.name)),
                    id,
                )
                .fund(share.fund)
            })
            .collect();
        Ok(Found::ranked(
            hits,
            pattern.to_uppercase(),
            Cut::First(WIDE_HITS),
        ))
    }
}
