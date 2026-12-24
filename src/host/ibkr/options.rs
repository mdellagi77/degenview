//! The option chains behind the IBKR option cards' greeks.
//!
//! A contract's implied volatility is the one figure the page needs from outside the statement, and
//! a chain answer carries it for every strike of one date. The page asks for the chains of the
//! contracts the account holds while it draws; each `(underlying, expiry)` is fetched once and held
//! for a quarter of an hour, so a frame that redraws does not ask again. A chain that fails costs
//! the greeks alone: the statement and every other figure stand.
//!
//! Interactive Brokers is asked first, through its Trader Workstation or IB Gateway connection;
//! when that is not reachable or lists no contracts for the date, Yahoo Finance, which needs no
//! key or program, answers instead. A share class is asked of each in the provider's own spelling
//! (`BRK.B` on IBKR, `BRK-B` on Yahoo; IBKR's options reader accepts Yahoo's spelling too).

use crate::model::statement::positions;
use crate::service::work_queue::{self, Pending};
use degenview_broker_core::option::parse_occ;
use degenview_broker_core::{ParsedPositions, market_key};
use degenview_market::error::ProviderError;
use degenview_market::venue::options::OptionChain;
use degenview_market_core::DataSource;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// How long one chain's answer is used before it is asked for again.
const CHAIN_TTL_MS: i64 = 15 * 60 * 1_000;
/// How long a chain that failed waits before it is asked for again.
const CHAIN_RETRY_MS: i64 = 5 * 60 * 1_000;

/// What one chain fetch asks for: the underlying as the provider writes it, and the day its
/// contracts expire (days since 1 January 1970).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct ChainKey {
    pub underlying: String,
    pub expiry: i64,
}

/// One contract the account holds, as the chain that carries its implied volatility: the
/// contract's market key — the statement's padded symbol, normalized — and the chain to read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct HeldContract {
    /// [`market_key`] of the contract's OCC symbol: what the cards look a volatility up by.
    pub market: String,
    pub key: ChainKey,
}

/// The chains the page's option cards read, held between frames.
pub(super) struct Chains {
    answers: HashMap<ChainKey, Answer>,
    pending: HashMap<ChainKey, Pending<Result<OptionChain, ProviderError>>>,
    /// The fetcher: the app's own, or a test's.
    lookup: ChainLookup,
    /// Bumped whenever an answer arrives or is dropped, so the pages rebuild their map once.
    version: u64,
}

/// How a chain is fetched, so a test can answer without a network.
pub(super) type ChainLookup = fn(&str, i64) -> Result<OptionChain, ProviderError>;

/// One chain answer and when it was asked for.
struct Answer {
    /// The chain, or `None` for a fetch that failed.
    chain: Option<Arc<OptionChain>>,
    asked_ms: i64,
}

impl Default for Chains {
    fn default() -> Self {
        Self {
            answers: HashMap::new(),
            pending: HashMap::new(),
            lookup: fetch,
            version: 0,
        }
    }
}

impl Chains {
    /// Asks for the chains the held contracts need, and lets go of the ones they no longer do. A
    /// chain still fresh is not asked for again; a failed one waits [`CHAIN_RETRY_MS`].
    pub(super) fn demand(&mut self, contracts: &[HeldContract], now_ms: i64) {
        let wanted: HashSet<&ChainKey> = contracts.iter().map(|contract| &contract.key).collect();
        let before = self.answers.len();
        self.answers.retain(|key, _| wanted.contains(key));
        self.pending.retain(|key, _| wanted.contains(key));
        if self.answers.len() != before {
            self.version = self.version.wrapping_add(1);
        }
        for key in wanted {
            if self.pending.contains_key(key) {
                continue;
            }
            if self.fresh(key, now_ms) {
                continue;
            }
            if self.answers.remove(key).is_some() {
                self.version = self.version.wrapping_add(1);
            }
            let lookup = self.lookup;
            let underlying = key.underlying.clone();
            let expiry = key.expiry;
            let pending = work_queue::start_search(DataSource::Ibkr, None, move || {
                lookup(&underlying, expiry)
            });
            self.pending.insert(key.clone(), pending);
        }
    }

    /// Reads the answers that arrived, keeping them for the map the page draws.
    pub(super) fn poll(&mut self, now_ms: i64) {
        let finished: Vec<(ChainKey, Result<OptionChain, ProviderError>)> = self
            .pending
            .iter_mut()
            .filter_map(|(key, pending)| pending.poll().map(|answer| (key.clone(), answer)))
            .collect();
        for (key, answer) in finished {
            self.pending.remove(&key);
            self.answers.insert(
                key,
                Answer {
                    chain: answer.ok().map(Arc::new),
                    asked_ms: now_ms,
                },
            );
            self.version = self.version.wrapping_add(1);
        }
    }

    /// What each held contract's chain says its implied volatility is, by the contract's market
    /// key. A contract the chain does not list, or lists without a volatility, is left out.
    pub(super) fn volatilities(&self, contracts: &[HeldContract]) -> HashMap<String, f64> {
        self.field(contracts, |quote| {
            quote
                .implied_volatility
                .filter(|volatility| volatility.is_finite() && *volatility > 0.0)
        })
    }

    /// The last price of each held contract, by the contract's market key: the figure the page's
    /// playbook reads a captured premium from. A contract with no trade is left out.
    pub(super) fn prices(&self, contracts: &[HeldContract]) -> HashMap<String, f64> {
        self.field(contracts, |quote| {
            quote.last.filter(|last| last.is_finite() && *last > 0.0)
        })
    }

    /// Each chain's underlying price, by [`market_key`] of the underlying. A chain that prices no
    /// underlying is left out.
    pub(super) fn underlyings(&self) -> HashMap<String, f64> {
        let mut found = HashMap::new();
        for answer in self.answers.values() {
            let Some(chain) = &answer.chain else {
                continue;
            };
            let Some(price) = chain
                .underlying_price
                .filter(|price| price.is_finite() && *price > 0.0)
            else {
                continue;
            };
            let key = market_key(&chain.underlying);
            if !key.is_empty() {
                found.entry(key).or_insert(price);
            }
        }
        found
    }

    /// One figure from each held contract's quote in its chain, by the contract's market key.
    fn field(
        &self,
        contracts: &[HeldContract],
        value: impl Fn(&degenview_market::venue::options::OptionQuote) -> Option<f64>,
    ) -> HashMap<String, f64> {
        let mut found = HashMap::new();
        for contract in contracts {
            let Some(chain) = self
                .answers
                .get(&contract.key)
                .and_then(|answer| answer.chain.as_deref())
            else {
                continue;
            };
            let Some(quote) = chain
                .calls
                .iter()
                .chain(chain.puts.iter())
                .find(|quote| market_key(&quote.symbol) == contract.market)
            else {
                continue;
            };
            if let Some(value) = value(quote) {
                found.insert(contract.market.clone(), value);
            }
        }
        found
    }

    /// Whether this chain's answer may still be used.
    fn fresh(&self, key: &ChainKey, now_ms: i64) -> bool {
        let Some(answer) = self.answers.get(key) else {
            return false;
        };
        let wait = if answer.chain.is_some() {
            CHAIN_TTL_MS
        } else {
            CHAIN_RETRY_MS
        };
        now_ms.saturating_sub(answer.asked_ms) < wait
    }

    /// Forgets every chain, so the next demand asks for all of them again: what a statement
    /// refresh does, whose figures the greeks and the playbook should follow.
    pub(super) fn clear(&mut self) {
        self.answers.clear();
        self.pending.clear();
        self.version = self.version.wrapping_add(1);
    }

    pub(super) fn version(&self) -> u64 {
        self.version
    }

    #[cfg(test)]
    pub(super) fn set_lookup(&mut self, lookup: ChainLookup) {
        self.lookup = lookup;
    }

    #[cfg(test)]
    pub(super) fn plant(&mut self, key: ChainKey, chain: Option<OptionChain>, asked_ms: i64) {
        self.answers.insert(
            key,
            Answer {
                chain: chain.map(Arc::new),
                asked_ms,
            },
        );
        self.version = self.version.wrapping_add(1);
    }

    #[cfg(test)]
    pub(super) fn pending_len(&self) -> usize {
        self.pending.len()
    }
}

/// The app's chain fetcher: Interactive Brokers' chain for one underlying and date, with Yahoo
/// Finance as the fallback when IBKR is unavailable or lists none.
fn fetch(underlying: &str, expiry: i64) -> Result<OptionChain, ProviderError> {
    fetch_chain(
        underlying,
        expiry,
        |underlying, expiry| crate::service::option_chain(DataSource::Ibkr, underlying, expiry),
        |underlying, expiry| crate::service::option_chain(DataSource::Yahoo, underlying, expiry),
    )
}

fn fetch_chain(
    underlying: &str,
    expiry: i64,
    ibkr: impl FnOnce(&str, Option<i64>) -> Result<OptionChain, ProviderError>,
    yahoo: impl FnOnce(&str, Option<i64>) -> Result<OptionChain, ProviderError>,
) -> Result<OptionChain, ProviderError> {
    if let Ok(chain) = ibkr(underlying, Some(expiry))
        && (!chain.calls.is_empty() || !chain.puts.is_empty())
    {
        return Ok(chain);
    }
    yahoo(underlying, Some(expiry))
}

/// Every option contract the account still holds, each once: the sold options, the long options,
/// and a long contract the typed reader kept among the positions. A closed trade is no holding,
/// and a contract that is not in dollars is on a venue this app has no chain for.
pub(super) fn held_contracts(report: &ParsedPositions) -> Vec<HeldContract> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut keep = |symbol: &str, underlying: &str, currency: &str| {
        if !currency.trim().eq_ignore_ascii_case("USD") {
            return;
        }
        let Some(contract) = parse_occ(symbol) else {
            return;
        };
        let underlying = positions::symbol_for(underlying, DataSource::Yahoo);
        let market = market_key(symbol);
        if underlying.is_empty() || !seen.insert(market.clone()) {
            return;
        }
        found.push(HeldContract {
            market,
            key: ChainKey {
                underlying,
                expiry: contract.expiry_day,
            },
        });
    };
    for option in report.options.iter().filter(|option| !option.is_closed()) {
        keep(&option.symbol, &option.underlying, &option.currency);
    }
    for position in &report.long_options {
        if let Some(contract) = parse_occ(&position.symbol) {
            keep(&position.symbol, &contract.underlying, &position.currency);
        }
    }
    for position in report
        .positions
        .iter()
        .filter(|position| position.category.is_option() && position.quantity > 0.0)
    {
        if let Some(contract) = parse_occ(&position.symbol) {
            keep(&position.symbol, &contract.underlying, &position.currency);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption};
    use degenview_market::venue::options::OptionQuote;
    use degenview_market_core::calendar::days_from_civil;

    fn expiry() -> i64 {
        days_from_civil(2027, 1, 15)
    }

    fn at(strike: f64, right: OptionRight) -> SoldOption {
        SoldOption {
            underlying: "NU".into(),
            symbol: format!("NU    270115{}{:08.0}", right.letter(), strike * 1000.0),
            conid: None,
            right,
            strike,
            expiry_ms: 0,
            contracts: 1.0,
            premium: 1.0,
            currency: "USD".into(),
            fx_rate_to_base: None,
            mark_price: None,
            sold_at_ms: None,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn long(symbol: &str, currency: &str) -> Position {
        Position {
            account: "U1234567".into(),
            conid: None,
            symbol: symbol.into(),
            description: String::new(),
            category: AssetCategory::Other("OPT".into()),
            listing_exchange: "NASDAQ".into(),
            currency: currency.into(),
            fx_rate_to_base: None,
            quantity: 1.0,
            cost_basis_price: 1.0,
            cost_basis_money: Some(1.0),
            mark_price: None,
            position_value: None,
            report_date: None,
        }
    }

    fn quote(symbol: &str, volatility: Option<f64>) -> OptionQuote {
        OptionQuote {
            symbol: symbol.into(),
            strike: 0.0,
            last: None,
            bid: Some(1.0),
            ask: Some(1.1),
            volume: None,
            open_interest: None,
            implied_volatility: volatility,
            in_the_money: false,
        }
    }

    fn chain(calls: Vec<OptionQuote>, puts: Vec<OptionQuote>) -> OptionChain {
        OptionChain {
            underlying: "NU".into(),
            underlying_price: Some(14.0),
            expiries: vec![expiry()],
            expiry: Some(expiry()),
            calls,
            puts,
        }
    }

    /// A sold call and a long put on the same underlying are two contracts of one chain; a second
    /// contract of the same symbol is the same holding, and a contract in another currency is on a
    /// venue the app cannot ask.
    #[test]
    fn the_held_contracts_are_each_asked_about_once() {
        let mut sold = at(18.0, OptionRight::Call);
        sold.symbol = "NU    270115C00018000".into();
        let mut report = ParsedPositions {
            options: vec![sold, at(18.0, OptionRight::Call)],
            long_options: vec![long("NU    270115P00015000", "USD")],
            ..ParsedPositions::default()
        };
        let mut euros = long("NU    270115P00016000", "EUR");
        euros.symbol = "NU    270115P00016000".into();
        report.long_options.push(euros);
        let held = held_contracts(&report);
        assert_eq!(held.len(), 2, "{held:#?}");
        assert_eq!(held[0].market, "NU270115C00018000");
        assert_eq!(held[0].key.underlying, "NU");
        assert_eq!(held[0].key.expiry, expiry());
        assert_eq!(held[1].market, "NU270115P00015000");
    }

    /// A share class loses its space for the provider the chain is asked of, and a position the
    /// typed reader kept among the shares is still a contract.
    #[test]
    fn a_share_class_is_asked_about_the_providers_way() {
        let mut sold = at(18.0, OptionRight::Call);
        sold.underlying = "BRK B".into();
        sold.symbol = "BRK B 270115C00018000".into();
        let mut typed = long("GRAB  271217C00004500", "USD");
        typed.category = AssetCategory::Other("OPT".into());
        let report = ParsedPositions {
            options: vec![sold],
            positions: vec![typed],
            ..ParsedPositions::default()
        };
        let held = held_contracts(&report);
        assert_eq!(held.len(), 2, "{held:#?}");
        assert_eq!(held[0].key.underlying, "BRK-B");
        assert_eq!(held[1].key.underlying, "GRAB");
    }

    /// The chain's contract is found by the normalized symbol, whether the statement padded it or
    /// not, and a contract the chain does not list carries no figure.
    #[test]
    fn a_contract_takes_its_volatility_from_its_own_quote() {
        let mut chains = Chains::default();
        let key = ChainKey {
            underlying: "NU".into(),
            expiry: expiry(),
        };
        chains.plant(
            key.clone(),
            Some(chain(
                vec![
                    quote("NU270115C00018000", Some(0.42)),
                    quote("NU270115C00020000", None),
                ],
                vec![quote("NU270115P00015000", Some(0.51))],
            )),
            0,
        );
        let contracts = [
            HeldContract {
                market: "NU270115C00018000".into(),
                key: key.clone(),
            },
            HeldContract {
                market: "NU270115C00020000".into(),
                key: key.clone(),
            },
            HeldContract {
                market: "NU270115P00015000".into(),
                key,
            },
            HeldContract {
                market: "NU270115C00099000".into(),
                key: ChainKey {
                    underlying: "NU".into(),
                    expiry: expiry(),
                },
            },
        ];
        let volatilities = chains.volatilities(&contracts);
        assert_eq!(volatilities.get("NU270115C00018000"), Some(&0.42));
        assert_eq!(volatilities.get("NU270115P00015000"), Some(&0.51));
        assert!(!volatilities.contains_key("NU270115C00020000"));
        assert!(!volatilities.contains_key("NU270115C00099000"));
    }

    /// The chain's last trade is the price the playbook reads a captured premium from; a contract
    /// with no trade, and one the chain does not list, has none.
    #[test]
    fn a_contract_takes_its_last_price_from_its_own_quote() {
        let mut chains = Chains::default();
        let key = ChainKey {
            underlying: "NU".into(),
            expiry: expiry(),
        };
        let mut traded = quote("NU270115C00018000", Some(0.42));
        traded.last = Some(1.25);
        chains.plant(
            key.clone(),
            Some(chain(
                vec![traded, quote("NU270115C00020000", None)],
                Vec::new(),
            )),
            0,
        );
        let contracts = [
            HeldContract {
                market: "NU270115C00018000".into(),
                key: key.clone(),
            },
            HeldContract {
                market: "NU270115C00020000".into(),
                key: key.clone(),
            },
            HeldContract {
                market: "NU270115C00099000".into(),
                key,
            },
        ];
        let prices = chains.prices(&contracts);
        assert_eq!(prices.get("NU270115C00018000"), Some(&1.25));
        assert!(!prices.contains_key("NU270115C00020000"));
        assert!(!prices.contains_key("NU270115C00099000"));
    }

    /// A chain's underlying price is published by the normalized ticker, between the live quote
    /// and the statement's mark.
    #[test]
    fn a_chain_publishes_its_underlying_price() {
        let mut chains = Chains::default();
        let key = ChainKey {
            underlying: "NU".into(),
            expiry: expiry(),
        };
        chains.plant(key, Some(chain(Vec::new(), Vec::new())), 0);
        let underlyings = chains.underlyings();
        assert_eq!(underlyings.get("NU"), Some(&14.0));
    }

    /// A chain is used for a quarter of an hour, a failed one is tried again after five minutes,
    /// and neither is asked for while it stands.
    #[test]
    fn a_chain_is_kept_until_its_answer_is_stale() {
        let mut chains = Chains::default();
        let key = ChainKey {
            underlying: "NU".into(),
            expiry: expiry(),
        };
        chains.plant(key.clone(), Some(chain(Vec::new(), Vec::new())), 1_000);
        assert!(chains.fresh(&key, 1_000 + CHAIN_TTL_MS - 1));
        assert!(!chains.fresh(&key, 1_000 + CHAIN_TTL_MS));

        chains.plant(key.clone(), None, 1_000);
        assert!(chains.fresh(&key, 1_000 + CHAIN_RETRY_MS - 1));
        assert!(!chains.fresh(&key, 1_000 + CHAIN_RETRY_MS));
    }

    /// A chain still within its quarter hour is not asked for again; after it, it is.
    #[test]
    fn a_fresh_chain_is_not_asked_for_again() {
        fn no_chain(_: &str, _: i64) -> Result<OptionChain, ProviderError> {
            Err(ProviderError::interrupted(DataSource::Yahoo))
        }
        let key = ChainKey {
            underlying: "NU".into(),
            expiry: expiry(),
        };
        let contracts = [HeldContract {
            market: "NU270115C00018000".into(),
            key: key.clone(),
        }];
        let mut chains = Chains::default();
        chains.set_lookup(no_chain);
        chains.plant(key, Some(chain(Vec::new(), Vec::new())), 0);
        chains.demand(&contracts, CHAIN_TTL_MS - 1);
        assert_eq!(chains.pending_len(), 0, "the answer is still fresh");
        chains.demand(&contracts, CHAIN_TTL_MS);
        assert_eq!(chains.pending_len(), 1, "the answer is stale");
    }

    /// An IBKR chain with contracts is used; an empty or failed one asks Yahoo instead.
    #[test]
    fn a_chain_prefers_ibkr_when_it_lists_contracts_and_falls_back_to_yahoo() {
        let chain = |mut calls: Vec<OptionQuote>| {
            if calls.is_empty() {
                calls.push(quote("NU270115C00018000", Some(0.42)));
            }
            OptionChain {
                underlying: "NU".into(),
                underlying_price: Some(14.0),
                expiries: vec![expiry()],
                expiry: Some(expiry()),
                calls,
                puts: Vec::new(),
            }
        };
        let mut asked_yahoo = false;
        let answer = fetch_chain(
            "NU",
            expiry(),
            |_, _| Ok(chain(Vec::new())),
            |_, _| {
                asked_yahoo = true;
                Ok(chain(Vec::new()))
            },
        )
        .expect("IBKR chain");
        assert!(!asked_yahoo);
        assert_eq!(answer.calls[0].symbol, "NU270115C00018000");

        let mut asked_yahoo = false;
        let answer = fetch_chain(
            "NU",
            expiry(),
            |_, _| Ok(OptionChain::default()),
            |_, _| {
                asked_yahoo = true;
                Ok(chain(Vec::new()))
            },
        )
        .expect("Yahoo fallback");
        assert!(asked_yahoo);
        assert_eq!(answer.calls.len(), 1);

        let mut asked_yahoo = false;
        fetch_chain(
            "NU",
            expiry(),
            |_, _| {
                Err(ProviderError::new(
                    DataSource::Ibkr,
                    degenview_market::error::ErrorKind::NotListening,
                ))
            },
            |_, _| {
                asked_yahoo = true;
                Ok(chain(Vec::new()))
            },
        )
        .expect("Yahoo fallback after error");
        assert!(asked_yahoo);
    }

    /// Only the chains the held contracts need are asked for, not one per contract.
    #[test]
    fn one_chain_is_asked_for_once_per_underlying_and_date() {
        fn no_chain(_: &str, _: i64) -> Result<OptionChain, ProviderError> {
            Err(ProviderError::interrupted(DataSource::Yahoo))
        }
        let mut chains = Chains::default();
        chains.set_lookup(no_chain);
        let contracts = [
            HeldContract {
                market: "NU270115C00018000".into(),
                key: ChainKey {
                    underlying: "NU".into(),
                    expiry: expiry(),
                },
            },
            HeldContract {
                market: "NU270115P00015000".into(),
                key: ChainKey {
                    underlying: "NU".into(),
                    expiry: expiry(),
                },
            },
        ];
        chains.demand(&contracts, 0);
        assert_eq!(chains.pending_len(), 1);
    }
}
